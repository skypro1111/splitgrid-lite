//! The facade a GPUI view drives: [`Editor`] ties the buffer, selections, undo history, settings, auto-closed
//! pairs, IME marked text and fold state together. The view sends a [`Command`] (or calls the IME, find and
//! clipboard methods) and gets an [`Outcome`]: the [`ChangeEdit`]s to feed the highlighter and the
//! [`crate::DisplayMap`], whether the selections or folds changed, and whether to scroll to the cursor.
//!
//! Every method is proportional to the cursors and the lines they touch, except the documented whole-document
//! ones: select-all-occurrences (capped at [`MATCH_CAP`]), select-next-occurrence and find next/prev (one
//! wrapped scan at most), replace-all (cancellable), trim-trailing-whitespace and `text_for_save`.

use std::ops::Range;
use std::time::Instant;

use crate::brackets;
use crate::buffer::{Buffer, ChangeEdit, Edit, is_word_char, normalize_newlines};
use crate::comment;
use crate::find::{self, CancelToken, MATCH_CAP, Query, Searcher};
use crate::folding::{FoldRanges, FoldState};
use crate::history::{EditKind, History};
use crate::lines;
use crate::movement::{self, LineLayout, Movement};
use crate::selection::{Selection, Selections};
use crate::settings::Settings;
use crate::transaction::EditBatch;
use crate::typing::{self, AutoClosed, Plan};

/// Lines a column (box) selection spans, at most.
pub const MAX_COLUMN_LINES: usize = 10_000;

/// Everything the view can ask the editor to do from a key binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Cursor movement; `select` is the shift variant.
    Move { movement: Movement, select: bool },
    AddCursorAbove,
    AddCursorBelow,
    /// ⌘D: the word under the caret first, then the next occurrence of the newest selection (wrapping).
    SelectNextOccurrence,
    /// ⇧⌘L: every occurrence of the newest selection's text (at most [`MATCH_CAP`]).
    SelectAllOccurrences,
    SelectAll,
    /// ⌘L.
    SelectLine,
    /// Esc: several cursors become the primary one; a selection becomes a caret at its head.
    Collapse,
    /// ⇧⌘\.
    JumpToBracket,
    /// Typed text (a key press or committed IME text).
    Type(String),
    Paste(String),
    /// Deletes the selections (whole lines for carets); [`Outcome::clipboard`] has the text.
    Cut,
    Newline,
    Tab,
    /// ⌘]: indents every touched line by one level, also from a caret.
    Indent,
    Outdent,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteWordRight,
    DeleteToLineStart,
    DeleteToLineEnd,
    MoveLinesUp,
    MoveLinesDown,
    CopyLinesUp,
    CopyLinesDown,
    DeleteLines,
    JoinLines,
    Duplicate,
    ToggleLineComment,
    ToggleBlockComment,
    TrimTrailingWhitespace,
    Undo,
    Redo,
    /// Folds or unfolds the innermost range around the primary cursor's line.
    ToggleFold,
    FoldAll,
    UnfoldAll,
}

/// What a command changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Applied edits, in order (see [`ChangeEdit`]). Empty when the text didn't change.
    pub edits: Vec<ChangeEdit>,
    pub selections_changed: bool,
    pub folds_changed: bool,
    /// The view should scroll the primary cursor into view.
    pub scroll_to_cursor: bool,
    /// Text for the clipboard (from [`Command::Cut`]).
    pub clipboard: Option<String>,
}

impl Outcome {
    pub fn text_changed(&self) -> bool {
        !self.edits.is_empty()
    }

    fn merge(mut self, other: Outcome) -> Outcome {
        self.edits.extend(other.edits);
        self.selections_changed |= other.selections_changed;
        self.folds_changed |= other.folds_changed;
        self.scroll_to_cursor |= other.scroll_to_cursor;
        self.clipboard = self.clipboard.or(other.clipboard);
        self
    }
}

/// See the module docs.
#[derive(Clone, Debug)]
pub struct Editor {
    buffer: Buffer,
    selections: Selections,
    history: History,
    pub settings: Settings,
    folds: FoldState,
    fold_ranges: FoldRanges,
    auto: AutoClosed,
    /// The IME composition: one marked range per cursor.
    marked: Option<Vec<Range<usize>>>,
    read_only: bool,
    /// ⌘D searches whole words when it started from a caret.
    next_whole_word: bool,
    /// A fixed clock for tests.
    fake_now: Option<Instant>,
}

impl Editor {
    pub fn new(text: &str, settings: Settings) -> Editor {
        Editor::from_buffer(Buffer::new(text), settings)
    }

    pub fn from_buffer(buffer: Buffer, settings: Settings) -> Editor {
        Editor {
            buffer,
            selections: Selections::default(),
            history: History::new(),
            settings,
            folds: FoldState::new(),
            fold_ranges: FoldRanges::default(),
            auto: AutoClosed::default(),
            marked: None,
            read_only: false,
            next_whole_word: false,
            fake_now: None,
        }
    }

    // ---- state ----

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// The rope to hand to the highlighter (clone it for background work: O(1)).
    pub fn rope(&self) -> &ropey::Rope {
        self.buffer.rope()
    }

    pub fn version(&self) -> u64 {
        self.buffer.version()
    }

    pub fn selections(&self) -> &Selections {
        &self.selections
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn folds(&self) -> &FoldState {
        &self.folds
    }

    /// The last fold ranges handed in with [`Self::set_fold_ranges`].
    pub fn fold_ranges(&self) -> &FoldRanges {
        &self.fold_ranges
    }

    pub fn auto_closed(&self) -> &AutoClosed {
        &self.auto
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    /// Call after the text was written to disk.
    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
    }

    /// The text to write, with the file's line ending. O(document).
    pub fn text_for_save(&self) -> String {
        self.buffer.text_for_save()
    }

    /// Fixes the clock (tests); `None` goes back to the real one.
    pub fn set_now(&mut self, now: Option<Instant>) {
        self.fake_now = now;
    }

    fn now(&self) -> Instant {
        self.fake_now.unwrap_or_else(Instant::now)
    }

    /// Replaces the whole text (a reload from disk): no undo, the new text counts as saved, carets kept where
    /// they still fit.
    pub fn reload(&mut self, text: &str) -> Outcome {
        let ending = crate::buffer::LineEnding::detect(text);
        let text = normalize_newlines(text);
        let (changes, _) = self.buffer.apply(&[Edit::new(0..self.buffer.len(), text.into_owned())]);
        self.buffer.set_line_ending(ending);
        self.history.clear(true);
        self.auto.clear();
        self.marked = None;
        let folds_changed = !self.folds.is_empty();
        self.folds.unfold_all();
        let buf = &self.buffer;
        let sels = self.selections.map(|s| Selection::new(buf.clamp(s.anchor), buf.clamp(s.head)));
        self.selections = sels;
        Outcome { edits: changes, selections_changed: true, folds_changed, scroll_to_cursor: false, clipboard: None }
    }

    // ---- selections ----

    /// Sets the selections (mouse clicks, drags). Closes the open undo group and unfolds around the cursors.
    pub fn set_selections(&mut self, sels: Selections) -> Outcome {
        let buf = &self.buffer;
        let sels = sels.map(|s| Selection { anchor: buf.clamp(s.anchor), head: buf.clamp(s.head), goal: s.goal });
        self.history.break_group();
        self.marked = None;
        self.next_whole_word = false;
        self.replace_selections(sels, true)
    }

    fn replace_selections(&mut self, sels: Selections, scroll: bool) -> Outcome {
        let changed = sels != self.selections;
        self.selections = sels;
        self.auto.retain_around(&self.selections);
        let folds_changed = self.unfold_around_cursors();
        Outcome { selections_changed: changed, folds_changed, scroll_to_cursor: scroll && changed, ..Outcome::default() }
    }

    fn unfold_around_cursors(&mut self) -> bool {
        if self.folds.is_empty() {
            return false;
        }
        let mut changed = false;
        for s in self.selections.all().to_vec() {
            changed |= self.folds.unfold_containing(self.buffer.line_of(s.head));
        }
        changed
    }

    /// ⌥-drag: one selection per line between two (line, display column) points; lines too short to reach the
    /// left column are skipped unless all are. At most [`MAX_COLUMN_LINES`] lines.
    pub fn column_select(&mut self, from: (usize, usize), to: (usize, usize)) -> Outcome {
        let buf = &self.buffer;
        let tab = self.settings.tab_size;
        let (l0, l1) = (from.0.min(buf.max_line()), to.0.min(buf.max_line()));
        let lines: Vec<usize> = if l0 <= l1 { (l0..=l1).take(MAX_COLUMN_LINES).collect() } else { (l1..=l0).rev().take(MAX_COLUMN_LINES).collect() };
        let min_col = from.1.min(to.1);
        let make = |line: usize| Selection::new(buf.offset_at_display_col(line, from.1, tab), buf.offset_at_display_col(line, to.1, tab));
        let long: Vec<Selection> =
            lines.iter().filter(|&&l| min_col == 0 || buf.display_col(buf.line_end(l), tab) >= min_col).map(|&l| make(l)).collect();
        let list = if long.is_empty() { lines.iter().map(|&l| make(l)).collect() } else { long };
        let n = list.len().saturating_sub(1);
        // The primary one is on the `to` line: last in drag order.
        let sels = Selections::new(list, n);
        self.set_selections(sels)
    }

    /// The text of the selections for the clipboard: non-empty selections joined by newlines; carets copy their
    /// whole line (with its line break), once per line.
    pub fn copy_text(&self) -> String {
        let buf = &self.buffer;
        if self.selections.all_empty() {
            let mut out = String::new();
            let mut last_line = None;
            for s in self.selections.iter() {
                let line = buf.line_of(s.head);
                if last_line == Some(line) {
                    continue;
                }
                last_line = Some(line);
                out.push_str(&buf.line_text(line));
                out.push('\n');
            }
            return out;
        }
        self.selections.iter().filter(|s| !s.is_empty()).map(|s| buf.slice(s.range())).collect::<Vec<_>>().join("\n")
    }

    // ---- commands ----

    /// Runs a command. Vertical moves go through `layout` (the view's [`crate::DisplayMap`], or
    /// [`crate::PlainLayout`]).
    pub fn handle(&mut self, cmd: Command, layout: &dyn LineLayout) -> Outcome {
        if self.marked.is_some() && !matches!(cmd, Command::Type(_)) {
            self.marked = None;
            self.history.break_group();
        }
        let buf = &self.buffer;
        let sels = &self.selections;
        let st = &self.settings;
        match cmd {
            Command::Move { movement, select } => {
                let new = movement::move_selections(buf, sels, movement, select, layout);
                self.history.break_group();
                self.replace_selections(new, true)
            }
            Command::AddCursorAbove | Command::AddCursorBelow => {
                let up = cmd == Command::AddCursorAbove;
                let mut list = sels.all().to_vec();
                let mut added: Option<Selection> = None;
                let rows = layout.row_count(buf);
                for s in sels.iter() {
                    let (row, _) = layout.row_col(buf, s.head);
                    if (up && row == 0) || (!up && row + 1 >= rows) {
                        continue;
                    }
                    let moved = movement::vertical(buf, Selection { anchor: s.head, ..*s }, if up { -1 } else { 1 }, false, layout);
                    list.push(moved);
                    added = Some(match added {
                        None => moved,
                        Some(a) if (up && moved.head < a.head) || (!up && moved.head > a.head) => moved,
                        Some(a) => a,
                    });
                }
                let Some(primary) = added else { return Outcome::default() };
                let idx = list.iter().rposition(|s| *s == primary).unwrap_or(0);
                self.history.break_group();
                self.replace_selections(Selections::new(list, idx), true)
            }
            Command::SelectNextOccurrence => self.select_next_occurrence(&CancelToken::new()),
            Command::SelectAllOccurrences => self.select_all_occurrences(&CancelToken::new()),
            Command::SelectAll => self.set_selections(Selections::single(Selection::new(0, buf.len()))),
            Command::SelectLine => {
                let new = lines::select_lines(buf, sels);
                self.set_selections(new)
            }
            Command::Collapse => {
                let new = if sels.len() > 1 { sels.collapse_to_primary() } else { Selections::caret(sels.primary().head) };
                self.set_selections(new)
            }
            Command::JumpToBracket => {
                let new = brackets::jump_to_bracket(buf, sels);
                self.set_selections(new)
            }
            Command::Type(text) => self.insert_text(&text),
            Command::Paste(text) => self.paste(&text),
            Command::Cut => self.cut(),
            Command::Newline => {
                let plan = typing::newline(buf, sels, st);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::Tab => {
                let plan = typing::tab(buf, sels, st);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::Indent => {
                let plan = typing::indent_lines(buf, sels, st);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::Outdent => {
                let plan = typing::outdent_lines(buf, sels, st);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::Backspace => {
                let plan = typing::backspace(buf, sels, st, &self.auto);
                self.commit_plan(plan, EditKind::Backspace)
            }
            Command::Delete => {
                let plan = typing::delete_forward(buf, sels);
                self.commit_plan(plan, EditKind::DeleteForward)
            }
            Command::DeleteWordLeft => {
                let plan = typing::delete_word_left(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::DeleteWordRight => {
                let plan = typing::delete_word_right(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::DeleteToLineStart => {
                let plan = typing::delete_to_line_start(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::DeleteToLineEnd => {
                let plan = typing::delete_to_line_end(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::MoveLinesUp | Command::MoveLinesDown => {
                let plan = lines::move_lines(buf, sels, cmd == Command::MoveLinesUp);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::CopyLinesUp | Command::CopyLinesDown => {
                let plan = lines::copy_lines(buf, sels, cmd == Command::CopyLinesUp);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::DeleteLines => {
                let plan = lines::delete_lines(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::JoinLines => {
                let plan = lines::join_lines(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::Duplicate => {
                let plan = lines::duplicate(buf, sels);
                self.commit_plan(plan, EditKind::Other)
            }
            Command::ToggleLineComment => match comment::toggle_line_comment(buf, sels, &st.language) {
                Some(plan) => self.commit_plan(plan, EditKind::Other),
                None => Outcome::default(),
            },
            Command::ToggleBlockComment => match comment::toggle_block_comment(buf, sels, &st.language) {
                Some(plan) => self.commit_plan(plan, EditKind::Other),
                None => Outcome::default(),
            },
            Command::TrimTrailingWhitespace => {
                let batch = lines::trim_trailing_whitespace(buf);
                let edits = batch.edits().to_vec();
                let mapped = sels.map(|s| {
                    let f = |o| crate::transaction::map_offset(&edits, o, crate::transaction::Bias::Left);
                    Selection { anchor: f(s.anchor), head: f(s.head), goal: None }
                });
                self.commit(batch, mapped, EditKind::Other)
            }
            Command::Undo => self.undo(),
            Command::Redo => self.redo(),
            Command::ToggleFold => {
                let line = buf.line_of(sels.primary().head);
                self.toggle_fold_line(line)
            }
            Command::FoldAll => {
                let ranges = self.current_fold_ranges();
                self.folds.fold_all(&ranges);
                self.after_folding(true)
            }
            Command::UnfoldAll => {
                let changed = !self.folds.is_empty();
                self.folds.unfold_all();
                Outcome { folds_changed: changed, ..Outcome::default() }
            }
        }
    }

    /// Typed text at every cursor (with auto-closing, overtype and surround for single chars). Replaces the IME
    /// composition when there is one, as the commit of that composition.
    pub fn insert_text(&mut self, text: &str) -> Outcome {
        let text = normalize_newlines(text);
        if let Some(marked) = self.marked.take() {
            let out = self.replace_marked(&marked, &text, None);
            self.marked = None;
            self.history.break_group();
            return out;
        }
        if text == "\n" {
            return self.handle(Command::Newline, &movement::PlainLayout { tab_size: self.settings.tab_size });
        }
        let plan = typing::type_text(&self.buffer, &self.selections, &text, &self.settings, &self.auto);
        let mut chars = text.chars();
        let kind = match (chars.next(), chars.next()) {
            (Some(c), None) => EditKind::Typing { word: is_word_char(c) },
            _ => EditKind::Other,
        };
        self.commit_plan(plan, kind)
    }

    /// Pastes `text`; with as many cursors as the text has lines, each cursor gets one line.
    pub fn paste(&mut self, text: &str) -> Outcome {
        self.marked = None;
        let text = normalize_newlines(text);
        let n = self.selections.len();
        let parts: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
        let mut batch = EditBatch::new();
        let mut out = Vec::with_capacity(n);
        for (i, s) in self.selections.iter().enumerate() {
            let piece = if n > 1 && parts.len() == n { parts[i] } else { &text };
            let at = batch.replace(s.range(), piece);
            out.push(Selection::caret(at + piece.len()));
        }
        let sels = Selections::new(out, self.selections.primary_index());
        self.commit(batch, sels, EditKind::Other)
    }

    fn cut(&mut self) -> Outcome {
        let clipboard = self.copy_text();
        let buf = &self.buffer;
        let plan = typing::delete_ranges(&self.selections, |s| {
            if !s.is_empty() {
                return s.range();
            }
            let line = buf.line_of(s.head);
            let end = if line < buf.max_line() { buf.line_start(line + 1) } else { buf.len() };
            let start = if line == buf.max_line() && line > 0 { buf.line_end(line - 1) } else { buf.line_start(line) };
            start..end
        });
        let out = self.commit_plan(plan, EditKind::Other);
        Outcome { clipboard: Some(clipboard), ..out }
    }

    /// Folds or unfolds the innermost range around `line` (a click on a gutter chevron).
    pub fn toggle_fold_line(&mut self, line: usize) -> Outcome {
        let ranges = self.current_fold_ranges();
        let changed = self.folds.toggle_fold_at(line, &ranges);
        self.after_folding(changed)
    }

    fn after_folding(&mut self, changed: bool) -> Outcome {
        if !changed {
            return Outcome::default();
        }
        // Cursors that ended up inside a fold move to its header's end.
        let buf = &self.buffer;
        let folds = &self.folds;
        let sels = self.selections.map(|s| {
            let line = buf.line_of(s.head);
            if folds.is_line_hidden(line) { Selection::caret(buf.line_end(folds.visible_line(line))) } else { *s }
        });
        let sel_changed = sels != self.selections;
        self.selections = sels;
        Outcome { folds_changed: true, selections_changed: sel_changed, scroll_to_cursor: sel_changed, ..Outcome::default() }
    }

    /// The cached fold ranges when they match the text (none while a recomputation is due).
    fn current_fold_ranges(&self) -> Vec<crate::folding::FoldRange> {
        if self.fold_ranges.version == self.buffer.version() { self.fold_ranges.ranges.clone() } else { Vec::new() }
    }

    /// Takes fold ranges computed in the background; ignored when they are for another buffer version.
    pub fn set_fold_ranges(&mut self, ranges: FoldRanges) -> bool {
        if ranges.version != self.buffer.version() {
            return false;
        }
        let changed = self.folds.sync(&ranges.ranges);
        self.fold_ranges = ranges;
        changed
    }

    // ---- ⌘D and ⇧⌘L ----

    /// The text ⌘D and ⇧⌘L look for: the newest selection's, or the word at its caret (whole-word mode).
    fn occurrence_needle(&mut self) -> Option<(String, bool)> {
        let p = self.selections.primary();
        if !p.is_empty() {
            return Some((self.buffer.slice(p.range()), self.next_whole_word));
        }
        let w = self.buffer.word_at(p.head)?;
        Some((self.buffer.slice(w), true))
    }

    /// ⌘D ([`Command::SelectNextOccurrence`]) with a token: one wrapped scan of the document at most.
    pub fn select_next_occurrence(&mut self, cancel: &CancelToken) -> Outcome {
        if self.selections.all_empty() {
            let buf = &self.buffer;
            let sels = self.selections.map(|s| buf.word_at(s.head).map_or(*s, |w| Selection::new(w.start, w.end)));
            let out = self.set_selections(sels);
            self.next_whole_word = true;
            return out;
        }
        let Some((needle, whole_word)) = self.occurrence_needle() else { return Outcome::default() };
        let Ok(searcher) = Searcher::new(&Query { pattern: needle, regex: false, case_sensitive: true, whole_word }) else {
            return Outcome::default();
        };
        let mut from = self.selections.primary().end();
        for _ in 0..=self.selections.len() {
            let Some(r) = find::find_next(self.buffer.rope(), &searcher, from, cancel) else { break };
            if !self.selections.contains_range(&r) {
                let reversed = self.selections.primary().is_reversed();
                let sels = self.selections.with_added(Selection::from_range(r, reversed));
                let keep = self.next_whole_word;
                let out = self.set_selections(sels);
                self.next_whole_word = keep;
                return out;
            }
            from = r.end;
        }
        Outcome::default()
    }

    /// ⇧⌘L ([`Command::SelectAllOccurrences`]) with a token: one scan, at most [`MATCH_CAP`] selections.
    pub fn select_all_occurrences(&mut self, cancel: &CancelToken) -> Outcome {
        let Some((needle, whole_word)) = self.occurrence_needle() else { return Outcome::default() };
        let Ok(searcher) = Searcher::new(&Query { pattern: needle, regex: false, case_sensitive: true, whole_word }) else {
            return Outcome::default();
        };
        let Some(found) = find::find_all(self.buffer.rope(), &searcher, MATCH_CAP, cancel) else { return Outcome::default() };
        if found.is_empty() {
            return Outcome::default();
        }
        let head = self.selections.primary().head;
        let primary = found.iter().position(|r| r.start <= head && head <= r.end).unwrap_or(0);
        let sels = Selections::new(found.into_iter().map(|r| Selection::new(r.start, r.end)).collect(), primary);
        self.set_selections(sels)
    }

    // ---- find and replace ----

    /// Selects the next match after the primary selection (wrapping). O(document) at worst.
    pub fn find_next(&mut self, searcher: &Searcher, cancel: &CancelToken) -> Outcome {
        let from = self.selections.primary().end();
        match find::find_next(self.buffer.rope(), searcher, from, cancel) {
            Some(r) => self.set_selections(Selections::single(Selection::new(r.start, r.end))),
            None => Outcome::default(),
        }
    }

    /// Selects the previous match before the primary selection (wrapping). O(document) at worst.
    pub fn find_prev(&mut self, searcher: &Searcher, cancel: &CancelToken) -> Outcome {
        let from = self.selections.primary().start();
        match find::find_prev(self.buffer.rope(), searcher, from, cancel) {
            Some(r) => self.set_selections(Selections::single(Selection::new(r.start, r.end))),
            None => Outcome::default(),
        }
    }

    /// Replaces the primary selection when it is a match, then selects the next match.
    pub fn replace_current(&mut self, searcher: &Searcher, replacement: &str, cancel: &CancelToken) -> Outcome {
        let p = self.selections.primary();
        let mut out = Outcome::default();
        if !p.is_empty() && find::find_in_range(self.buffer.rope(), searcher, p.range()).contains(&p.range()) {
            let line = self.buffer.line_of(p.start());
            let ls = self.buffer.line_start(line);
            let text = self.buffer.line_text(line).into_owned();
            let new = searcher.expand(&text, p.start() - ls..p.end() - ls, &normalize_newlines(replacement));
            let mut batch = EditBatch::new();
            let at = batch.replace(p.range(), new.clone());
            self.history.break_group();
            out = self.commit(batch, Selections::caret(at + new.len()), EditKind::Other);
        }
        out.merge(self.find_next(searcher, cancel))
    }

    /// Replaces every match as one undo step. `None` when cancelled. O(document).
    pub fn replace_all(&mut self, searcher: &Searcher, replacement: &str, cancel: &CancelToken) -> Option<Outcome> {
        let batch = find::replace_all(self.buffer.rope(), searcher, replacement, cancel)?;
        let edits = batch.edits().to_vec();
        let sels = self.selections.map(|s| {
            let f = |o| crate::transaction::map_offset(&edits, o, crate::transaction::Bias::Left);
            Selection { anchor: f(s.anchor), head: f(s.head), goal: None }
        });
        Some(self.commit(batch, sels, EditKind::Other))
    }

    // ---- IME ----

    /// The primary cursor's marked (composing) range.
    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| m[self.selections.primary_index().min(m.len() - 1)].clone())
    }

    /// Sets the composing text at every cursor (replacing the previous composition, or the selections when
    /// there is none). `selected` is the caret/selection within `text`. All steps of a composition and its
    /// commit form one undo entry.
    pub fn set_marked_text(&mut self, text: &str, selected: Option<Range<usize>>) -> Outcome {
        let text = normalize_newlines(text);
        let targets = match self.marked.take() {
            Some(m) => m,
            None => {
                self.history.break_group();
                self.selections.iter().map(|s| s.range()).collect()
            }
        };
        self.replace_marked(&targets, &text, selected.filter(|r| r.end <= text.len()))
    }

    /// Ends the composition, keeping its text.
    pub fn unmark_text(&mut self) {
        if self.marked.take().is_some() {
            self.history.break_group();
        }
    }

    /// The input handler's `replace_text_in_range`: with a `range` and no composition, that range (one cursor)
    /// is replaced; otherwise like [`Self::insert_text`].
    pub fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str) -> Outcome {
        if let (Some(r), None) = (range, &self.marked) {
            let r = self.buffer.clamp(r.start)..self.buffer.clamp(r.end);
            self.selections = Selections::single(Selection::new(r.start, r.end.max(r.start)));
        }
        self.insert_text(text)
    }

    /// The input handler's `replace_and_mark_text_in_range`.
    pub fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>) -> Outcome {
        if let (Some(r), None) = (range, &self.marked) {
            let r = self.buffer.clamp(r.start)..self.buffer.clamp(r.end);
            self.history.break_group();
            self.selections = Selections::single(Selection::new(r.start, r.end.max(r.start)));
        }
        self.set_marked_text(text, selected)
    }

    fn replace_marked(&mut self, targets: &[Range<usize>], text: &str, selected: Option<Range<usize>>) -> Outcome {
        if self.read_only {
            return Outcome::default();
        }
        let mut batch = EditBatch::new();
        let mut marked = Vec::with_capacity(targets.len());
        let mut sels = Vec::with_capacity(targets.len());
        let sel = selected.unwrap_or(text.len()..text.len());
        for r in targets {
            let at = batch.replace(r.clone(), text);
            marked.push(at..at + text.len());
            sels.push(Selection::new(at + sel.start, at + sel.end));
        }
        let sels = Selections::new(sels, self.selections.primary_index());
        let out = self.commit(batch, sels, EditKind::Ime);
        self.marked = (!text.is_empty()).then_some(marked);
        out
    }

    // ---- applying ----

    fn commit_plan(&mut self, plan: Plan, kind: EditKind) -> Outcome {
        let sels = plan.selections();
        let new_pairs = plan.new_pairs;
        let out = self.commit(plan.batch, sels, kind);
        for (o, c) in new_pairs {
            self.auto.add(o, c);
        }
        self.auto.retain_around(&self.selections);
        out
    }

    /// Applies a batch as one step, records it, moves the pairs and folds along, and sets the selections.
    fn commit(&mut self, batch: EditBatch, sels: Selections, kind: EditKind) -> Outcome {
        if self.read_only {
            return Outcome::default();
        }
        let edits = batch.into_edits();
        if edits.is_empty() {
            if kind != EditKind::Ime {
                self.history.break_group();
            }
            return self.replace_selections(sels, true);
        }
        let before = self.selections.clone();
        let version_before = self.buffer.version();
        let (changes, removed) = self.buffer.apply(&edits);
        self.follow_fold_ranges(version_before, &changes);
        let now = self.now();
        self.history.record(&edits, removed, &before, &sels, kind, now);
        self.auto.map(&edits);
        if kind != EditKind::Ime {
            self.marked = None;
        }
        let folds_changed = self.folds.apply_edits(&changes);
        let mut out = self.replace_selections(sels, true);
        out.edits = changes;
        out.folds_changed |= folds_changed;
        out.selections_changed = true;
        out.scroll_to_cursor = true;
        out
    }

    /// Keeps the cached fold ranges current through an edit when they were current before it.
    fn follow_fold_ranges(&mut self, version_before: u64, changes: &[ChangeEdit]) {
        if self.fold_ranges.version == version_before {
            crate::folding::shift_ranges(&mut self.fold_ranges, changes, self.buffer.version());
        }
    }

    fn replay(&mut self, replay: Option<crate::history::Replay>) -> Outcome {
        let Some(replay) = replay else { return Outcome::default() };
        let mut changes = Vec::new();
        let mut folds_changed = false;
        for step in &replay.steps {
            let version_before = self.buffer.version();
            let (c, _) = self.buffer.apply(step);
            self.follow_fold_ranges(version_before, &c);
            folds_changed |= self.folds.apply_edits(&c);
            changes.extend(c);
        }
        self.auto.clear();
        self.marked = None;
        let buf = &self.buffer;
        let sels = replay.selections.map(|s| Selection { anchor: buf.clamp(s.anchor), head: buf.clamp(s.head), goal: None });
        let mut out = self.replace_selections(sels, true);
        out.edits = changes;
        out.folds_changed |= folds_changed;
        out.selections_changed = true;
        out.scroll_to_cursor = true;
        out
    }

    pub fn undo(&mut self) -> Outcome {
        if self.read_only {
            return Outcome::default();
        }
        let r = self.history.undo();
        self.replay(r)
    }

    pub fn redo(&mut self) -> Outcome {
        if self.read_only {
            return Outcome::default();
        }
        let r = self.history.redo();
        self.replay(r)
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
