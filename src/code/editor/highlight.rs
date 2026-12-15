//! Syntax highlighting for the Code pane's editor: gpui-component's tree-sitter `SyntaxHighlighter`, used on its
//! own (it is incremental, takes the edits as `InputEdit`s and a parse budget), over the same ropey `Rope` the
//! editor model (`sg-editor`) holds.
//!
//! Edits go in with a small budget on the UI thread ([`SYNC_BUDGET`]). When a parse runs out of it, the old tree
//! (moved along by the edits) keeps colouring, and the view parses the text again in the background with
//! [`parse`]; the result is swapped in after the edits made meanwhile are replayed onto it ([`Highlight::adopt`]).

use std::time::Duration;

use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::Rope;
use tree_sitter::{InputEdit, Point as TsPoint};
use sg_editor::ChangeEdit;

/// The parse budget of one edit on the UI thread.
pub const SYNC_BUDGET: Duration = Duration::from_millis(5);
/// More edits than this in one step (replace-all) reparse from scratch instead of moving the tree.
const MAX_TREE_EDITS: usize = 256;

// The model hands the highlighter its own rope: the types must be one and the same.
const _: fn(&sg_editor::Buffer) -> &Rope = sg_editor::Buffer::rope;
// Background parses move a highlighter across threads.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<SyntaxHighlighter>();
};

/// tree-sitter's view of one applied edit.
pub fn input_edit(e: &ChangeEdit) -> InputEdit {
    let p = |p: sg_editor::Point| TsPoint { row: p.row, column: p.column };
    InputEdit {
        start_byte: e.start_byte,
        old_end_byte: e.old_end_byte,
        new_end_byte: e.new_end_byte,
        start_position: p(e.start_pos),
        old_end_position: p(e.old_end_pos),
        new_end_position: p(e.new_end_pos),
    }
}

/// Feeds applied edits (in order) to `h`, whose text is the one before them, and reparses `rope` within
/// `budget`. `false` when the parse ran out of it (the tree is stale but moved along: reparse in the
/// background).
pub fn apply(h: &mut SyntaxHighlighter, edits: &[ChangeEdit], rope: &Rope, budget: Option<Duration>) -> bool {
    match edits {
        [] => h.update(None, rope, budget),
        _ if edits.len() > MAX_TREE_EDITS => h.update(None, rope, budget),
        [rest @ .., last] => {
            // `update` takes one edit; the others move the tree first. Passing the highlighter's own (old) text
            // keeps `update` from seeing the new text as already parsed.
            for e in rest {
                let old = h.text().clone();
                h.edit_tree(Some(input_edit(e)), &old);
            }
            h.update(Some(input_edit(last)), rope, budget)
        }
    }
}

/// A full parse of `rope` with no budget (for a background thread).
pub fn parse(language: &str, rope: &Rope) -> SyntaxHighlighter {
    let mut h = SyntaxHighlighter::new(language);
    h.update(None, rope, None);
    h
}

/// The editor's highlighter and its background-parse bookkeeping.
pub struct Highlight {
    pub language: String,
    pub h: SyntaxHighlighter,
    /// Changes whenever the colours may have changed (the views' style caches key on it).
    pub generation: u64,
    /// A background parse is running for this buffer version; edits since are kept to replay onto it.
    pub pending: Option<u64>,
    pub since: Vec<ChangeEdit>,
}

impl Highlight {
    pub fn new(language: &str, h: SyntaxHighlighter) -> Highlight {
        Highlight { language: language.to_owned(), h, generation: 0, pending: None, since: Vec::new() }
    }

    /// Follows applied edits within the sync budget; `true` when a background parse is due. While one runs, the
    /// edits only move the old tree along (no parse: it would run out of budget again on every keystroke) and
    /// are kept to replay onto the background result.
    pub fn edit(&mut self, edits: &[ChangeEdit], rope: &Rope) -> bool {
        self.generation += 1;
        if self.pending.is_some() {
            self.since.extend_from_slice(edits);
            for e in edits {
                self.h.edit_tree(Some(input_edit(e)), rope);
            }
            return false;
        }
        !apply(&mut self.h, edits, rope, Some(SYNC_BUDGET))
    }

    /// Starts tracking a background parse of buffer `version`.
    pub fn start_background(&mut self, version: u64) {
        self.pending = Some(version);
        self.since.clear();
    }

    /// Takes a background parse of `version`: the edits made since are replayed onto it. `true` when it was
    /// taken and is current (else another background parse is due, unless a newer one is already running).
    pub fn adopt(&mut self, version: u64, mut parsed: SyntaxHighlighter, rope: &Rope) -> bool {
        if self.pending != Some(version) {
            return false;
        }
        self.pending = None;
        let since = std::mem::take(&mut self.since);
        let done = since.is_empty() || apply(&mut parsed, &since, rope, Some(SYNC_BUDGET));
        self.h = parsed;
        self.generation += 1;
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::highlighter::HighlightTheme;
    use sg_editor::{Buffer, Edit};

    #[test]
    fn the_highlighter_works_without_the_editor() {
        let code = "fn main() {\n    let x = \"hi\";\n}\n";
        let rope = Rope::from_str(code);
        let mut h = SyntaxHighlighter::new("rust");
        assert!(h.update(None, &rope, None));
        let theme = HighlightTheme::default_dark();
        let styles = h.styles(&(0..code.len()), &*theme);
        let colored: Vec<&str> = styles.iter().filter(|(_, s)| s.color.is_some()).map(|(r, _)| &code[r.clone()]).collect();
        assert!(colored.contains(&"fn") && colored.contains(&"\"hi\""), "{colored:?}");
    }

    fn colours(h: &SyntaxHighlighter, len: usize) -> Vec<(std::ops::Range<usize>, Option<gpui_kit::Hsla>)> {
        let theme = HighlightTheme::default_dark();
        h.styles(&(0..len), &*theme).into_iter().map(|(r, s)| (r, s.color)).collect()
    }

    #[test]
    fn input_edits_carry_bytes_and_points() {
        let mut buf = Buffer::new("ab\ncd");
        let (changes, _) = buf.apply(&[Edit::new(3..4, "xy\nz")]);
        let e = input_edit(&changes[0]);
        assert_eq!((e.start_byte, e.old_end_byte, e.new_end_byte), (3, 4, 7));
        assert_eq!((e.start_position.row, e.start_position.column), (1, 0));
        assert_eq!((e.old_end_position.row, e.old_end_position.column), (1, 1));
        assert_eq!((e.new_end_position.row, e.new_end_position.column), (2, 1));
    }

    #[test]
    fn several_edits_at_once_colour_like_a_fresh_parse() {
        // Two cursors type at once: one step with two edits.
        let mut buf = Buffer::new("fn a() {}\nfn b() {}\n");
        let mut h = parse("rust", buf.rope());
        let (changes, _) = buf.apply(&[Edit::new(0..0, "// c\n"), Edit::new(18..18, "let q = \"s\"; ")]);
        assert!(changes.len() >= 2);
        assert!(apply(&mut h, &changes, buf.rope(), None));
        let fresh = parse("rust", buf.rope());
        assert_eq!(colours(&h, buf.len()), colours(&fresh, buf.len()));
    }

    #[test]
    fn a_background_parse_takes_the_edits_made_meanwhile() {
        let mut buf = Buffer::new("fn a() {}\n");
        let mut hl = Highlight::new("rust", parse("rust", buf.rope()));
        hl.start_background(buf.version());
        let (v, snapshot) = (buf.version(), buf.rope().clone());
        let (changes, _) = buf.apply(&[Edit::new(0..0, "/* x */ ")]);
        hl.edit(&changes, buf.rope());
        assert_eq!(hl.since.len(), 1);
        assert!(hl.adopt(v, parse("rust", &snapshot), buf.rope()));
        assert_eq!(colours(&hl.h, buf.len()), colours(&parse("rust", buf.rope()), buf.len()));
        // A stale result for another version is dropped.
        assert!(!hl.adopt(v, parse("rust", &snapshot), buf.rope()));
    }
}
