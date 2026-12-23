//! The text the editor shapes for one display row, cut to the visible columns, and the column index of long
//! lines. Pure functions: no GPUI.
//!
//! Text is drawn on a monospace grid: every glyph is forced into one cell (`shape_line`'s `force_width`), so
//! column → x is `col * cell`. To keep the grid true, tabs become spaces, a wide char (2 columns, as the model
//! counts them) is followed by a filler space for its second cell, and control chars show as `·`.

use std::ops::Range;

use sg_editor::buffer::text_width;
use unicode_segmentation::UnicodeSegmentation;

/// Rows whose text is longer than this (bytes) go through a [`LongLine`] index instead of a full slice.
pub const LONG_ROW: usize = 4096;
/// Bytes between two checkpoints of a [`LongLine`].
pub const STRIDE: usize = 1024;

/// The shaped text of a row window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowText<S> {
    pub text: String,
    /// Runs over `text`: (byte length, style).
    pub runs: Vec<(usize, S)>,
    /// The display column `text` starts at.
    pub start_col: usize,
}

/// The column after grapheme `g` drawn at `col` (the model's rule: tabs to the next stop, wide chars 2).
pub fn advance(col: usize, g: &str, tab_size: usize) -> usize {
    col + text_width(g, col, tab_size)
}

/// Builds the text of columns `window` of a row. `seg` is the row's text from a grapheme boundary at buffer
/// offset `base` and display column `seg_col` (at or before the window). `styles` are sorted, non-overlapping
/// buffer byte ranges; text outside them gets `default`.
pub fn build_row<S: Copy + PartialEq>(
    seg: &str,
    base: usize,
    seg_col: usize,
    window: Range<usize>,
    tab_size: usize,
    styles: &[(Range<usize>, S)],
    default: S,
) -> RowText<S> {
    let mut out = RowText { text: String::new(), runs: Vec::new(), start_col: seg_col.max(window.start) };
    let mut col = seg_col;
    let mut si = styles.partition_point(|(r, _)| r.end <= base);
    let push = |out: &mut RowText<S>, s: &str, style: S| {
        out.text.push_str(s);
        match out.runs.last_mut() {
            Some((len, st)) if *st == style => *len += s.len(),
            _ => out.runs.push((s.len(), style)),
        }
    };
    for (i, g) in seg.grapheme_indices(true) {
        if col >= window.end {
            break;
        }
        let next = advance(col, g, tab_size);
        if next <= window.start {
            col = next;
            continue;
        }
        let at = base + i;
        while si < styles.len() && styles[si].0.end <= at {
            si += 1;
        }
        let style = styles.get(si).filter(|(r, _)| r.start <= at).map_or(default, |(_, s)| *s);
        let from = col.max(window.start);
        let to = next.min(window.end);
        if g == "\t" || col < window.start {
            // A tab, or a wide char cut by the window's left edge: blank cells.
            for _ in from..to {
                push(&mut out, " ", style);
            }
        } else if g.chars().all(|c| c.is_control()) {
            push(&mut out, "·", style);
        } else {
            push(&mut out, g, style);
            for _ in from + 1..to {
                push(&mut out, " ", style);
            }
        }
        col = next;
    }
    out
}

/// The byte offset in `text` (drawn from display column `start_col`) of the boundary at display column `col`:
/// the last one at or before it, or the nearest one when `nearest` (as the model does).
pub fn offset_at_col(text: &str, start_col: usize, col: usize, tab_size: usize, nearest: bool) -> usize {
    let mut cur = start_col;
    for (i, g) in text.grapheme_indices(true) {
        if cur >= col {
            return i;
        }
        let next = advance(cur, g, tab_size);
        if next > col {
            return if nearest && next - col < col - cur { i + g.len() } else { i };
        }
        cur = next;
    }
    text.len()
}

/// The display width of a line's leading whitespace, `None` for a blank line (only whitespace).
pub fn indent_width(line: &str, tab_size: usize) -> Option<usize> {
    let body = line.trim_start_matches([' ', '\t']);
    if body.trim_end_matches(['\n', '\r']).is_empty() {
        return None;
    }
    Some(text_width(&line[..line.len() - body.len()], 0, tab_size))
}

/// Column checkpoints of one long line, so the view can find the bytes of a column window without walking
/// the line from its start every frame. Built once per line and buffer version (O(line)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LongLine {
    /// The line's start in the buffer.
    pub start: usize,
    pub len: usize,
    /// (byte in the line, display column) at grapheme boundaries about every [`STRIDE`] bytes; starts at (0, 0).
    pub cps: Vec<(usize, usize)>,
    /// The line's display width.
    pub width: usize,
}

impl LongLine {
    pub fn build(text: &str, start: usize, tab_size: usize) -> LongLine {
        let mut cps = vec![(0, 0)];
        let mut col = 0;
        let mut last = 0;
        for (i, g) in text.grapheme_indices(true) {
            if i - last >= STRIDE {
                cps.push((i, col));
                last = i;
            }
            col = advance(col, g, tab_size);
        }
        LongLine { start, len: text.len(), cps, width: col }
    }

    /// The last checkpoint at or before byte `b` of the line.
    pub fn cp_at_byte(&self, b: usize) -> (usize, usize) {
        self.cps[self.cps.partition_point(|&(cb, _)| cb <= b).saturating_sub(1)]
    }

    /// The last checkpoint at or before column `col`.
    pub fn cp_at_col(&self, col: usize) -> (usize, usize) {
        self.cps[self.cps.partition_point(|&(_, cc)| cc <= col).saturating_sub(1)]
    }

    /// The byte (in the line) of the first checkpoint past column `col`, or the line's end.
    pub fn byte_after_col(&self, col: usize) -> usize {
        let i = self.cps.partition_point(|&(_, cc)| cc <= col);
        self.cps.get(i).map_or(self.len, |&(b, _)| b)
    }

    /// The byte range (in the line) to slice for columns `window`: from the checkpoint at or before its start
    /// to the checkpoint after its end. Returns the range and the column it starts at.
    pub fn window_bytes(&self, window: Range<usize>) -> (Range<usize>, usize) {
        let (b0, c0) = self.cp_at_col(window.start);
        (b0..self.byte_after_col(window.end), c0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: &RowText<u8>) -> &str {
        &r.text
    }

    #[test]
    fn tabs_become_spaces_and_wide_chars_take_two_cells() {
        let r = build_row("\tа中b", 0, 0, 0..100, 4, &[], 0u8);
        assert_eq!(text(&r), "    а中 b");
        assert_eq!(r.start_col, 0);
        // Every cell is one char of the shaped text (the grid force_width keeps).
        assert_eq!(r.text.chars().count(), text_width("\tа中b", 0, 4));
    }

    #[test]
    fn a_window_cuts_cells_and_keeps_styles_on_buffer_bytes() {
        // "ab\tc": a=0 b=1 tab=2..4 c=4; styles: "ab" style 1, tab+c style 2 (bytes 2..4).
        let styles = [(10..12, 1u8), (12..14, 2u8)];
        let r = build_row("ab\tc", 10, 0, 1..5, 4, &styles, 0u8);
        assert_eq!(text(&r), "b  c");
        assert_eq!(r.start_col, 1);
        assert_eq!(r.runs, vec![(1, 1), (3, 2)]);
        // A wide char cut by the left edge is a blank cell.
        let r = build_row("中x", 0, 0, 1..3, 4, &[], 0u8);
        assert_eq!(text(&r), " x");
    }

    #[test]
    fn runs_count_bytes_of_cyrillic() {
        let styles = [(0..4, 1u8)];
        let r = build_row("пр ив", 0, 0, 0..10, 4, &styles, 0u8);
        assert_eq!(r.runs, vec![(4, 1), (5, 0)]);
        assert_eq!(r.runs.iter().map(|r| r.0).sum::<usize>(), r.text.len());
    }

    #[test]
    fn continuation_rows_start_at_their_indent() {
        let r = build_row("xyz", 0, 4, 0..10, 4, &[], 0u8);
        assert_eq!((text(&r), r.start_col), ("xyz", 4));
        let r = build_row("a\u{1}b", 0, 0, 0..10, 4, &[], 0u8);
        assert_eq!(text(&r), "a·b");
    }

    #[test]
    fn indents_count_columns_and_skip_blank_lines() {
        assert_eq!(indent_width("    x", 4), Some(4));
        assert_eq!(indent_width("\t  x", 4), Some(6));
        assert_eq!(indent_width("x", 4), Some(0));
        assert_eq!(indent_width("   ", 4), None);
        assert_eq!(indent_width("", 4), None);
    }

    #[test]
    fn offsets_at_columns_match_the_model() {
        assert_eq!(offset_at_col("a\tb", 0, 3, 4, false), 1);
        assert_eq!(offset_at_col("a\tb", 0, 3, 4, true), 2);
        assert_eq!(offset_at_col("a\tb", 0, 9, 4, false), 3);
        assert_eq!(offset_at_col("中x", 0, 1, 4, false), 0);
        assert_eq!(offset_at_col("пр", 0, 1, 4, false), 2);
    }

    #[test]
    fn long_lines_find_windows_from_checkpoints() {
        let line: String = "ab\t".repeat(2000); // 6000 bytes, 4 columns per "ab\t"
        let ll = LongLine::build(&line, 100, 4);
        assert_eq!(ll.width, 8000);
        assert!(ll.cps.len() > 3);
        for &(b, c) in &ll.cps {
            assert_eq!(text_width(&line[..b], 0, 4), c);
        }
        let (bytes, c0) = ll.window_bytes(5000..5100);
        assert!(c0 <= 5000 && bytes.end - bytes.start <= 3 * STRIDE);
        let seg = &line[bytes.clone()];
        let r = build_row(seg, 100 + bytes.start, c0, 5000..5100, 4, &[], 0u8);
        let whole = build_row(&line, 100, 0, 5000..5100, 4, &[], 0u8);
        assert_eq!(r, whole);
        assert_eq!(ll.cp_at_byte(0), (0, 0));
        assert!(ll.cp_at_byte(5999).0 <= 5999);
    }
}
