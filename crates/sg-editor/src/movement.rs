//! Cursor movement: pure functions from a buffer and selections to new selections.
//!
//! Horizontal moves work on the buffer (graphemes, VS Code words, smart home). Vertical moves go through a
//! [`LineLayout`], so the view can hand in its display rows (soft wrap, folds: [`crate::DisplayMap`]
//! implements it); [`PlainLayout`] is one row per buffer line. Each move costs O(log n) plus the length of
//! the lines involved.

use crate::buffer::{Buffer, CharClass, char_class};
use crate::selection::{Selection, Selections};

/// Display rows as the view lays them out, for up/down and page moves.
pub trait LineLayout {
    /// Number of display rows.
    fn row_count(&self, buf: &Buffer) -> usize;
    /// The display row `offset` is drawn on and its display column within that row.
    fn row_col(&self, buf: &Buffer, offset: usize) -> (usize, usize);
    /// The offset in display `row` at display column `col`: the last grapheme boundary at or before it,
    /// the row's end past it.
    fn offset_at(&self, buf: &Buffer, row: usize, col: usize) -> usize;
}

/// One display row per buffer line, no wrap, no folds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlainLayout {
    pub tab_size: usize,
}

impl Default for PlainLayout {
    fn default() -> Self {
        PlainLayout { tab_size: 4 }
    }
}

impl LineLayout for PlainLayout {
    fn row_count(&self, buf: &Buffer) -> usize {
        buf.line_count()
    }

    fn row_col(&self, buf: &Buffer, offset: usize) -> (usize, usize) {
        (buf.line_of(offset), buf.display_col(offset, self.tab_size))
    }

    fn offset_at(&self, buf: &Buffer, row: usize, col: usize) -> usize {
        buf.offset_at_display_col(row, col, self.tab_size)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// Smart home: the first non-whitespace char, then column 0.
    LineStart,
    LineEnd,
    Up,
    Down,
    /// Up or down by this many display rows.
    PageUp(usize),
    PageDown(usize),
    DocStart,
    DocEnd,
}

/// Moves every selection; `extend` keeps the anchors (the shift variants).
pub fn move_selections(buf: &Buffer, sels: &Selections, m: Movement, extend: bool, layout: &dyn LineLayout) -> Selections {
    sels.map(|s| move_selection(buf, *s, m, extend, layout))
}

pub fn move_selection(buf: &Buffer, sel: Selection, m: Movement, extend: bool, layout: &dyn LineLayout) -> Selection {
    let head = sel.head;
    let to = |h: usize| sel.moved_to(h, extend, None);
    match m {
        Movement::Left if !extend && !sel.is_empty() => Selection::caret(sel.start()),
        Movement::Right if !extend && !sel.is_empty() => Selection::caret(sel.end()),
        Movement::Left => to(buf.prev_grapheme(head)),
        Movement::Right => to(buf.next_grapheme(head)),
        Movement::WordLeft => to(word_left(buf, head)),
        Movement::WordRight => to(word_right(buf, head)),
        Movement::LineStart => to(smart_home(buf, head)),
        Movement::LineEnd => to(buf.line_end(buf.line_of(head))),
        Movement::DocStart => to(0),
        Movement::DocEnd => to(buf.len()),
        Movement::Up => vertical(buf, sel, -1, extend, layout),
        Movement::Down => vertical(buf, sel, 1, extend, layout),
        Movement::PageUp(n) => vertical(buf, sel, -(n.max(1) as isize), extend, layout),
        Movement::PageDown(n) => vertical(buf, sel, n.max(1) as isize, extend, layout),
    }
}

/// Moves `rows` display rows, keeping the goal column. Without `extend` a selection moves from its start (up)
/// or its end (down). Past the first row it goes to the text's start, past the last to its end.
pub fn vertical(buf: &Buffer, sel: Selection, rows: isize, extend: bool, layout: &dyn LineLayout) -> Selection {
    let from = match (extend, sel.is_empty()) {
        (false, false) if rows < 0 => sel.start(),
        (false, false) => sel.end(),
        _ => sel.head,
    };
    let (row, col) = layout.row_col(buf, from);
    let goal = if extend || sel.is_empty() { sel.goal.unwrap_or(col) } else { col };
    let target = row as isize + rows;
    let head = if target < 0 {
        0
    } else if target as usize >= layout.row_count(buf) {
        buf.len()
    } else {
        layout.offset_at(buf, target as usize, goal)
    };
    Selection { anchor: if extend { sel.anchor } else { head }, head, goal: Some(goal) }
}

/// Smart home: from anywhere but the first non-whitespace char go there; from there go to column 0.
pub fn smart_home(buf: &Buffer, offset: usize) -> usize {
    let line = buf.line_of(offset);
    let first = buf.first_non_ws(line);
    if offset == first { buf.line_start(line) } else { first }
}

/// VS Code's word end to the right: skip whitespace, then a word or a separator run (a single separator glued to a
/// word is skipped with the word: `foo|.bar` → `foo.bar|`). At a line end: the next line's start.
pub fn word_right(buf: &Buffer, offset: usize) -> usize {
    let line = buf.line_of(offset);
    let end = buf.line_end(line);
    if offset >= end {
        return if line < buf.max_line() { buf.line_start(line + 1) } else { buf.len() };
    }
    let mut chars = buf.rope().chars_at(offset).peekable();
    let mut o = offset;
    while let Some(&c) = chars.peek() {
        if o >= end || char_class(c) != CharClass::Whitespace {
            break;
        }
        o += c.len_utf8();
        chars.next();
    }
    let Some(&first) = chars.peek().filter(|_| o < end) else { return o };
    let class = char_class(first);
    let mut run_chars = 0;
    while let Some(&c) = chars.peek() {
        if o >= end || char_class(c) != class {
            break;
        }
        o += c.len_utf8();
        run_chars += 1;
        chars.next();
    }
    if class == CharClass::Separator && run_chars == 1 && o < end && chars.peek().is_some_and(|&c| char_class(c) == CharClass::Regular) {
        while let Some(&c) = chars.peek() {
            if o >= end || char_class(c) != CharClass::Regular {
                break;
            }
            o += c.len_utf8();
            chars.next();
        }
    }
    o
}

/// VS Code's word start to the left, the mirror of [`word_right`]. At a line start: the previous line's end.
pub fn word_left(buf: &Buffer, offset: usize) -> usize {
    let line = buf.line_of(offset);
    let start = buf.line_start(line);
    if offset <= start {
        return if line > 0 { buf.line_end(line - 1) } else { 0 };
    }
    let mut chars = buf.rope().chars_at(offset);
    let mut o = offset;
    let mut prev = chars.prev();
    while let Some(c) = prev {
        if o <= start || char_class(c) != CharClass::Whitespace {
            break;
        }
        o -= c.len_utf8();
        prev = chars.prev();
    }
    let Some(first) = prev.filter(|_| o > start) else { return o };
    let class = char_class(first);
    let mut run_chars = 0;
    while let Some(c) = prev {
        if o <= start || char_class(c) != class {
            break;
        }
        o -= c.len_utf8();
        run_chars += 1;
        prev = chars.prev();
    }
    if class == CharClass::Separator && run_chars == 1 && o > start && prev.is_some_and(|c| char_class(c) == CharClass::Regular) {
        while let Some(c) = prev {
            if o <= start || char_class(c) != CharClass::Regular {
                break;
            }
            o -= c.len_utf8();
            prev = chars.prev();
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mv(text: &str, at: usize, m: Movement) -> usize {
        let b = Buffer::new(text);
        move_selection(&b, Selection::caret(at), m, false, &PlainLayout::default()).head
    }

    #[test]
    fn left_right_by_grapheme_and_collapse() {
        let t = "ae\u{301}b";
        assert_eq!(mv(t, 1, Movement::Right), 4);
        assert_eq!(mv(t, 4, Movement::Left), 1);
        assert_eq!(mv(t, 0, Movement::Left), 0);
        let b = Buffer::new(t);
        let l = PlainLayout::default();
        assert_eq!(move_selection(&b, Selection::new(4, 1), Movement::Right, false, &l), Selection::caret(4));
        assert_eq!(move_selection(&b, Selection::new(4, 1), Movement::Left, false, &l), Selection::caret(1));
        assert_eq!(move_selection(&b, Selection::new(1, 4), Movement::Right, true, &l), Selection::new(1, 5));
        // Across a line break.
        assert_eq!(mv("a\nb", 1, Movement::Right), 2);
        assert_eq!(mv("a\nb", 2, Movement::Left), 1);
    }

    #[test]
    fn word_right_like_vscode() {
        let t = "foo.bar  baz(qux) == x\nnext";
        assert_eq!(mv(t, 0, Movement::WordRight), 3);
        assert_eq!(mv(t, 3, Movement::WordRight), 7, "a single separator goes with the next word");
        assert_eq!(mv(t, 7, Movement::WordRight), 12);
        assert_eq!(mv(t, 12, Movement::WordRight), 16, "( then qux");
        assert_eq!(mv(t, 16, Movement::WordRight), 17, ") followed by a space stops after it");
        assert_eq!(mv(t, 17, Movement::WordRight), 20, "a run of separators");
        assert_eq!(mv(t, 22, Movement::WordRight), 23, "line end → next line start");
        assert_eq!(mv(t, t.len(), Movement::WordRight), t.len());
    }

    #[test]
    fn word_left_like_vscode() {
        let t = "x\nfoo.bar  baz";
        assert_eq!(mv(t, t.len(), Movement::WordLeft), 11);
        assert_eq!(mv(t, 11, Movement::WordLeft), 6);
        assert_eq!(mv(t, 6, Movement::WordLeft), 2, ". glued to foo goes with it");
        assert_eq!(mv(t, 2, Movement::WordLeft), 1, "line start → previous line end");
        assert_eq!(mv(t, 0, Movement::WordLeft), 0);
        assert_eq!(mv("a == b", 5, Movement::WordLeft), 2);
    }

    #[test]
    fn smart_home_toggles() {
        let t = "    let x;";
        assert_eq!(mv(t, 8, Movement::LineStart), 4);
        assert_eq!(mv(t, 4, Movement::LineStart), 0);
        assert_eq!(mv(t, 0, Movement::LineStart), 4);
        assert_eq!(mv(t, 2, Movement::LineEnd), t.len());
    }

    #[test]
    fn up_down_keep_the_goal_column() {
        let t = "abcdef\nab\nabcdef";
        let b = Buffer::new(t);
        let l = PlainLayout::default();
        let s = move_selection(&b, Selection::caret(5), Movement::Down, false, &l);
        assert_eq!(s.head, 9, "clamped to the short line's end");
        assert_eq!(s.goal, Some(5));
        let s = move_selection(&b, s, Movement::Down, false, &l);
        assert_eq!(s.head, 15, "the goal column comes back");
        let s = move_selection(&b, s, Movement::Down, false, &l);
        assert_eq!(s.head, t.len(), "past the last line: the end");
        let s = move_selection(&b, Selection::caret(3), Movement::Up, false, &l);
        assert_eq!(s.head, 0, "past the first line: the start");
        let s = move_selection(&b, Selection::caret(2), Movement::PageDown(5), true, &l);
        assert_eq!((s.anchor, s.head), (2, t.len()));
        let s = move_selection(&b, Selection::caret(12), Movement::PageUp(2), false, &l);
        assert_eq!(s.head, 2);
    }

    #[test]
    fn up_down_with_tabs_and_wide_chars_use_display_columns() {
        let t = "\tx\n中文ab\nabcdefgh";
        let b = Buffer::new(t);
        let l = PlainLayout::default();
        let s = move_selection(&b, Selection::caret(1), Movement::Down, false, &l); // after the tab: col 4
        assert_eq!(s.head, b.line_start(1) + 6, "col 4 is after 中文");
        let s = move_selection(&b, s, Movement::Down, false, &l);
        assert_eq!(s.head, b.line_start(2) + 4);
    }

    #[test]
    fn vertical_moves_collapse_a_selection_from_its_edge() {
        let t = "abc\nabc\nabc";
        let b = Buffer::new(t);
        let l = PlainLayout::default();
        let s = move_selection(&b, Selection::new(5, 1), Movement::Down, false, &l);
        assert_eq!(s.head, 9, "from the end (5, col 1) down");
        let s = move_selection(&b, Selection::new(5, 1), Movement::Up, false, &l);
        assert_eq!(s.head, 0, "from the start (line 0) up");
    }

    #[test]
    fn doc_moves_and_merging() {
        let b = Buffer::new("ab\ncd");
        let sels = Selections::new(vec![Selection::caret(1), Selection::caret(4)], 1);
        let moved = move_selections(&b, &sels, Movement::DocEnd, false, &PlainLayout::default());
        assert_eq!(moved.all(), &[Selection::caret(5)]);
        let moved = move_selections(&b, &sels, Movement::DocStart, true, &PlainLayout::default());
        assert_eq!(moved.len(), 1);
        assert_eq!(moved.primary().range(), 0..4);
    }
}
