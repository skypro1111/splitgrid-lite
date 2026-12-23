//! Undo and redo.
//!
//! Every applied batch is a *step*: its edits with the text they removed. Steps are grouped into *entries*;
//! undo and redo work on whole entries and restore the selections from before (or after) the entry.
//!
//! Grouping, VS Code style: typing word chars joins the open typing entry when nothing happened in between
//! (the selections before the new step are the ones the entry ended with) and less than the group timeout
//! has passed. A non-word char starts a new typing entry that later word chars join (`foo bar` undoes as
//! ` bar`, then `foo`). Runs of backspaces or forward deletes group the same way. IME composition steps
//! join their entry however slowly they come. Anything else (newline, paste, line commands, …) is an entry of its own, and
//! [`History::break_group`] closes the open entry (the editor calls it on cursor jumps and saves).
//! The clock is passed in, so tests never sleep.

use std::time::{Duration, Instant};

use crate::buffer::Edit;
use crate::selection::Selections;

/// What produced a step; decides grouping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Typed text; `word` when it is a single word char.
    Typing { word: bool },
    Backspace,
    DeleteForward,
    /// Marked-text (IME) updates and their commit.
    Ime,
    /// Newline, paste, line commands, replace, … — always an entry of its own.
    Other,
}

impl EditKind {
    fn joins(self, open: EditKind) -> bool {
        match (open, self) {
            (EditKind::Typing { .. }, EditKind::Typing { word }) => word,
            (EditKind::Backspace, EditKind::Backspace) | (EditKind::DeleteForward, EditKind::DeleteForward) => true,
            (EditKind::Ime, EditKind::Ime) => true,
            _ => false,
        }
    }
}

/// One applied edit with what it replaced, in both coordinate systems.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Change {
    old_start: usize,
    new_start: usize,
    removed: String,
    inserted: String,
}

#[derive(Clone, Debug)]
struct Entry {
    id: u64,
    steps: Vec<Vec<Change>>,
    before: Selections,
    after: Selections,
    kind: EditKind,
    at: Instant,
    open: bool,
}

/// What to apply for an undo or a redo: batches in order, then the selections to restore.
#[derive(Clone, Debug)]
pub struct Replay {
    pub steps: Vec<Vec<Edit>>,
    pub selections: Selections,
}

#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    next_id: u64,
    /// The entry id the saved text ends with (0: the initial text).
    saved: Option<u64>,
    pub group_timeout: Duration,
}

impl Default for History {
    fn default() -> Self {
        History { undo: Vec::new(), redo: Vec::new(), next_id: 1, saved: Some(0), group_timeout: Duration::from_millis(1000) }
    }
}

impl History {
    pub fn new() -> History {
        History::default()
    }

    /// Records an applied batch: `edits` as given to [`crate::Buffer::apply`] and the texts it returned.
    pub fn record(&mut self, edits: &[Edit], removed: Vec<String>, before: &Selections, after: &Selections, kind: EditKind, now: Instant) {
        if edits.is_empty() {
            return;
        }
        let mut delta: isize = 0;
        let changes: Vec<Change> = edits
            .iter()
            .zip(removed)
            .map(|(e, removed)| {
                let new_start = (e.range.start as isize + delta) as usize;
                delta += e.text.len() as isize - removed.len() as isize;
                Change { old_start: e.range.start, new_start, removed, inserted: e.text.clone() }
            })
            .collect();
        self.redo.clear();
        if let Some(top) = self.undo.last_mut()
            && top.open
            && kind.joins(top.kind)
            && top.after == *before
            && (kind == EditKind::Ime || now.saturating_duration_since(top.at) <= self.group_timeout)
        {
            top.steps.push(changes);
            top.after = after.clone();
            top.at = now;
            return;
        }
        if let Some(top) = self.undo.last_mut() {
            top.open = false;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Entry { id, steps: vec![changes], before: before.clone(), after: after.clone(), kind, at: now, open: kind != EditKind::Other });
    }

    /// Closes the open entry: the next step starts a new one.
    pub fn break_group(&mut self) {
        if let Some(top) = self.undo.last_mut() {
            top.open = false;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The batches that undo the last entry (apply them in order), and the selections from before it.
    pub fn undo(&mut self) -> Option<Replay> {
        let mut entry = self.undo.pop()?;
        entry.open = false;
        let steps = entry
            .steps
            .iter()
            .rev()
            .map(|step| step.iter().map(|c| Edit { range: c.new_start..c.new_start + c.inserted.len(), text: c.removed.clone() }).collect())
            .collect();
        let selections = entry.before.clone();
        self.redo.push(entry);
        Some(Replay { steps, selections })
    }

    /// The batches that redo the last undone entry, and the selections from after it.
    pub fn redo(&mut self) -> Option<Replay> {
        let entry = self.redo.pop()?;
        let steps = entry
            .steps
            .iter()
            .map(|step| step.iter().map(|c| Edit { range: c.old_start..c.old_start + c.removed.len(), text: c.inserted.clone() }).collect())
            .collect();
        let selections = entry.after.clone();
        self.undo.push(entry);
        Some(Replay { steps, selections })
    }

    /// Marks the current text as saved (and closes the open entry, so later typing can't join it).
    pub fn mark_saved(&mut self) {
        self.break_group();
        self.saved = Some(self.current_id());
    }

    /// Whether the text differs from the saved one, as far as the history knows.
    pub fn is_dirty(&self) -> bool {
        self.saved != Some(self.current_id())
    }

    /// Forgets everything; the current text counts as saved when `saved`.
    pub fn clear(&mut self, saved: bool) {
        self.undo.clear();
        self.redo.clear();
        self.saved = if saved { Some(0) } else { None };
    }

    fn current_id(&self) -> u64 {
        self.undo.last().map_or(0, |e| e.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use crate::selection::Selections;

    struct Fixture {
        buf: Buffer,
        h: History,
        t0: Instant,
    }

    impl Fixture {
        fn new(text: &str) -> Fixture {
            Fixture { buf: Buffer::new(text), h: History::new(), t0: Instant::now() }
        }

        fn edit(&mut self, edits: Vec<Edit>, kind: EditKind, ms: u64) {
            let before = Selections::caret(edits[0].range.start);
            let (_, removed) = self.buf.apply(&edits);
            let end = edits.last().map(|e| e.range.start + e.text.len()).unwrap();
            self.h.record(&edits, removed, &before, &Selections::caret(end), kind, self.t0 + Duration::from_millis(ms));
        }

        fn typed(&mut self, at: usize, s: &str, ms: u64) {
            let word = s.chars().all(crate::buffer::is_word_char);
            self.edit(vec![Edit::new(at..at, s)], EditKind::Typing { word }, ms);
        }

        fn undo(&mut self) -> Option<Selections> {
            let r = self.h.undo()?;
            for step in &r.steps {
                self.buf.apply(step);
            }
            Some(r.selections)
        }

        fn redo(&mut self) -> Option<Selections> {
            let r = self.h.redo()?;
            for step in &r.steps {
                self.buf.apply(step);
            }
            Some(r.selections)
        }
    }

    #[test]
    fn word_typing_groups_and_a_space_starts_a_new_group() {
        let mut f = Fixture::new("");
        for (i, s) in ["f", "o", "o", " ", "b", "a", "r"].iter().enumerate() {
            f.typed(i, s, i as u64 * 100);
        }
        assert_eq!(f.buf.to_string(), "foo bar");
        assert_eq!(f.undo(), Some(Selections::caret(3)));
        assert_eq!(f.buf.to_string(), "foo");
        f.undo();
        assert_eq!(f.buf.to_string(), "");
        assert!(f.undo().is_none());
        assert_eq!(f.redo(), Some(Selections::caret(3)));
        assert_eq!(f.buf.to_string(), "foo");
        f.redo();
        assert_eq!(f.buf.to_string(), "foo bar");
    }

    #[test]
    fn a_pause_or_a_jump_breaks_the_group() {
        let mut f = Fixture::new("");
        f.typed(0, "a", 0);
        f.typed(1, "b", 1500); // too late
        f.undo();
        assert_eq!(f.buf.to_string(), "a");
        f.redo();
        f.typed(0, "c", 1600); // the caret jumped to 0: selections don't line up
        assert_eq!(f.buf.to_string(), "cab");
        f.undo();
        assert_eq!(f.buf.to_string(), "ab");
    }

    #[test]
    fn other_edits_are_entries_of_their_own() {
        let mut f = Fixture::new("x");
        f.edit(vec![Edit::new(1..1, "\n")], EditKind::Other, 0);
        f.edit(vec![Edit::new(2..2, "\n")], EditKind::Other, 1);
        f.undo();
        assert_eq!(f.buf.to_string(), "x\n");
    }

    #[test]
    fn multi_edit_steps_undo_and_redo_exactly() {
        let mut f = Fixture::new("one two three");
        let edits = vec![Edit::new(0..3, "1"), Edit::new(4..7, "deux"), Edit::new(8..13, "")];
        f.edit(edits, EditKind::Other, 0);
        assert_eq!(f.buf.to_string(), "1 deux ");
        f.undo();
        assert_eq!(f.buf.to_string(), "one two three");
        f.redo();
        assert_eq!(f.buf.to_string(), "1 deux ");
    }

    #[test]
    fn backspaces_group_and_a_new_edit_clears_redo() {
        let mut f = Fixture::new("abc");
        f.edit(vec![Edit::new(2..3, "")], EditKind::Backspace, 0);
        // The second backspace starts where the first one left the caret.
        let before = Selections::caret(2);
        let (_, removed) = f.buf.apply(&[Edit::new(1..2, "")]);
        f.h.record(&[Edit::new(1..2, "")], removed, &before, &Selections::caret(1), EditKind::Backspace, f.t0);
        assert_eq!(f.buf.to_string(), "a");
        f.undo();
        assert_eq!(f.buf.to_string(), "abc");
        f.typed(3, "d", 10);
        assert!(!f.h.can_redo());
    }

    #[test]
    fn dirty_tracking_follows_undo_and_save() {
        let mut f = Fixture::new("");
        assert!(!f.h.is_dirty());
        f.typed(0, "a", 0);
        assert!(f.h.is_dirty());
        f.undo();
        assert!(!f.h.is_dirty());
        f.redo();
        f.h.mark_saved();
        assert!(!f.h.is_dirty());
        f.typed(1, "b", 1); // would join, but the save closed the group
        assert!(f.h.is_dirty());
        f.undo();
        assert!(!f.h.is_dirty());
        assert_eq!(f.buf.to_string(), "a");
        f.h.clear(false);
        assert!(f.h.is_dirty());
    }
}
