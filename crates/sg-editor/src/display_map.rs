//! Display rows: buffer lines mapped to the rows the view draws, through folds and monospace soft wrap.
//!
//! - Wrap off: nothing is stored per line. Line ↔ row goes through the merged hidden intervals of the fold
//!   state with a binary search, so it is O(log folds) on a 50 MB file (O(1) without folds).
//! - Wrap on (the large-file rules allow it only up to 2 MB): the row count of every line sits in a `Vec` and
//!   a Fenwick tree (hidden lines count 0), so line ↔ row is O(log lines). Turning wrap on or changing the
//!   width rebuilds in O(document); an edit re-wraps only the lines it touched (plus an O(lines) splice and
//!   tree rebuild, cheap at that size).
//!
//! Wrapping prefers to break after whitespace, else breaks where the row is full. Continuation rows are
//! indented like the line (VS Code's `wrappingIndent: same`), unless the indent takes half the width or
//! more. Within a continuation row, tab stops count from the row's indent column.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::buffer::{Buffer, ChangeEdit, advance_col, offset_in_text_at_col, text_width};
use crate::folding::FoldState;
use crate::movement::LineLayout;

/// Where the rows of one wrapped line break.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineWrap {
    /// Byte offsets (within the line) where continuation rows start.
    pub breaks: Vec<usize>,
    /// The display column continuation rows start at.
    pub indent: usize,
}

impl LineWrap {
    pub fn rows(&self) -> usize {
        self.breaks.len() + 1
    }

    /// The byte range (within a line of `len` bytes) of sub-row `sub`.
    pub fn row_range(&self, sub: usize, len: usize) -> Range<usize> {
        let start = if sub == 0 { 0 } else { self.breaks[sub - 1] };
        let end = self.breaks.get(sub).copied().unwrap_or(len);
        start..end
    }

    /// The sub-row an offset within the line is drawn on (a break offset starts the next row).
    pub fn sub_row_of(&self, at: usize) -> usize {
        self.breaks.partition_point(|&b| b <= at)
    }

    /// The display column sub-row `sub` starts at.
    pub fn start_col(&self, sub: usize) -> usize {
        if sub == 0 { 0 } else { self.indent }
    }
}

/// Wraps one line's text (no `\n`) at `width` columns.
pub fn wrap_line(text: &str, width: usize, tab_size: usize) -> LineWrap {
    let width = width.max(1);
    let lead = text.len() - text.trim_start_matches([' ', '\t']).len();
    let mut indent = text_width(&text[..lead], 0, tab_size);
    if indent * 2 >= width {
        indent = 0;
    }
    let mut breaks = Vec::new();
    let mut row_start = 0;
    let mut col = 0;
    let mut candidate: Option<usize> = None;
    for (i, g) in text.grapheme_indices(true) {
        let mut next = advance_col(col, g, tab_size);
        // Whitespace after the indent may hang past the width: the break goes after it.
        let hangs = i >= lead && (g == " " || g == "\t");
        if next > width && i > row_start && !hangs {
            let at = candidate.filter(|&c| c > row_start && c <= i).unwrap_or(i);
            breaks.push(at);
            row_start = at;
            candidate = None;
            col = indent + text_width(&text[at..i], indent, tab_size);
            next = advance_col(col, g, tab_size);
            // A run longer than a row after the break point: break again right here.
            if next > width && i > row_start {
                breaks.push(i);
                row_start = i;
                col = indent;
                next = advance_col(col, g, tab_size);
            }
        }
        col = next;
        if i >= lead && (g == " " || g == "\t") {
            candidate = Some(i + g.len());
        }
    }
    LineWrap { breaks, indent }
}

/// A Fenwick tree of row counts per line.
#[derive(Clone, Debug, Default)]
struct Fenwick {
    tree: Vec<usize>,
}

impl Fenwick {
    fn from_counts(counts: impl Iterator<Item = usize>) -> Fenwick {
        let mut tree: Vec<usize> = counts.collect();
        let n = tree.len();
        for i in 0..n {
            let j = i | (i + 1);
            if j < n {
                tree[j] += tree[i];
            }
        }
        Fenwick { tree }
    }

    /// The sum of counts of lines `0..i`.
    fn prefix(&self, i: usize) -> usize {
        let mut i = i.min(self.tree.len());
        let mut sum = 0;
        while i > 0 {
            sum += self.tree[i - 1];
            i &= i - 1;
        }
        sum
    }

    fn total(&self) -> usize {
        self.prefix(self.tree.len())
    }

    /// The line whose rows contain `row`: the largest i with prefix(i) <= row.
    fn line_of_row(&self, row: usize) -> usize {
        let n = self.tree.len();
        let mut pos = 0;
        let mut rem = row;
        let mut step = n.next_power_of_two();
        while step > 0 {
            let next = pos + step;
            if next <= n && self.tree[next - 1] <= rem {
                pos = next;
                rem -= self.tree[next - 1];
            }
            step >>= 1;
        }
        pos.min(n.saturating_sub(1))
    }
}

#[derive(Clone, Debug)]
struct WrapState {
    width: usize,
    /// Rows of each line when visible (≥ 1).
    rows: Vec<u32>,
    tree: Fenwick,
}

/// A row as the view draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayRow {
    pub row: usize,
    pub line: usize,
    /// Which row of its line (0 for the first).
    pub sub_row: usize,
    /// Byte range of the row's text in the buffer.
    pub range: Range<usize>,
    /// The display column the text starts at (the wrap indent on continuation rows).
    pub start_col: usize,
    /// Whether the row's line heads a fold.
    pub folded: bool,
}

/// See the module docs.
#[derive(Clone, Debug)]
pub struct DisplayMap {
    tab_size: usize,
    line_count: usize,
    hidden: Vec<(usize, usize)>,
    /// Hidden lines before interval i.
    hidden_before: Vec<usize>,
    /// With wrap off: the row of the first line after interval i's header (`start - hidden_before`), increasing.
    hidden_row_at: Vec<usize>,
    /// Fold headers, sorted (for `DisplayRow::folded`).
    headers: Vec<usize>,
    wrap: Option<WrapState>,
}

impl DisplayMap {
    /// Wrap off, no folds.
    pub fn new(buf: &Buffer, tab_size: usize) -> DisplayMap {
        DisplayMap {
            tab_size: tab_size.max(1),
            line_count: buf.line_count(),
            hidden: Vec::new(),
            hidden_before: Vec::new(),
            hidden_row_at: Vec::new(),
            headers: Vec::new(),
            wrap: None,
        }
    }

    pub fn tab_size(&self) -> usize {
        self.tab_size
    }

    /// The wrap width in columns, when wrapping.
    pub fn wrap_width(&self) -> Option<usize> {
        self.wrap.as_ref().map(|w| w.width)
    }

    /// Turns wrap on at `width` columns (re-wrapping every line: O(document)) or off.
    pub fn set_wrap(&mut self, buf: &Buffer, width: Option<usize>, tab_size: usize) {
        self.tab_size = tab_size.max(1);
        self.line_count = buf.line_count();
        self.wrap = width.map(|width| {
            let width = width.max(1);
            let rows = (0..self.line_count).map(|l| wrap_line(&buf.line_text(l), width, self.tab_size).rows() as u32).collect();
            WrapState { width, rows, tree: Fenwick::default() }
        });
        self.rebuild_tree();
    }

    /// Takes the fold state's hidden lines.
    pub fn set_folds(&mut self, folds: &FoldState) {
        self.hidden = folds.hidden_intervals().to_vec();
        let mut acc = 0;
        self.hidden_before = self
            .hidden
            .iter()
            .map(|&(a, b)| {
                let before = acc;
                acc += b - a + 1;
                before
            })
            .collect();
        self.hidden_row_at = self.hidden.iter().zip(&self.hidden_before).map(|(&(a, _), &hb)| a - hb).collect();
        self.headers = folds.folded().map(|r| r.start_line).collect();
        self.rebuild_tree();
    }

    /// Follows applied edits (in order), re-wrapping only the lines they touched; then call [`Self::set_folds`]
    /// with the fold state that followed the same edits.
    pub fn apply_edits(&mut self, buf: &Buffer, edits: &[ChangeEdit]) {
        self.line_count = buf.line_count();
        let Some(w) = self.wrap.as_mut() else { return };
        for e in edits {
            let (start, old_n, new_n) = e.line_delta();
            let end = (start + old_n + 1).min(w.rows.len());
            w.rows.splice(start.min(end)..end, std::iter::repeat_n(0, new_n + 1));
        }
        w.rows.resize(self.line_count, 0);
        let width = w.width;
        for (line, r) in w.rows.iter_mut().enumerate() {
            if *r == 0 {
                *r = wrap_line(&buf.line_text(line), width, self.tab_size).rows() as u32;
            }
        }
        self.rebuild_tree();
    }

    fn rebuild_tree(&mut self) {
        let hidden = &self.hidden;
        if let Some(w) = self.wrap.as_mut() {
            let mut k = 0;
            let counts = w.rows.iter().enumerate().map(|(line, &r)| {
                while k < hidden.len() && hidden[k].1 < line {
                    k += 1;
                }
                if k < hidden.len() && hidden[k].0 <= line { 0 } else { r as usize }
            });
            w.tree = Fenwick::from_counts(counts);
        }
    }

    /// Hidden lines before `line` (exclusive), and whether `line` is hidden.
    fn hidden_before_line(&self, line: usize) -> (usize, Option<usize>) {
        let i = self.hidden.partition_point(|&(a, _)| a <= line);
        if i == 0 {
            return (0, None);
        }
        let (a, b) = self.hidden[i - 1];
        if line <= b { (self.hidden_before[i - 1], Some(a - 1)) } else { (self.hidden_before[i - 1] + b - a + 1, None) }
    }

    /// The visible line standing for `line` (the fold header when it is hidden).
    pub fn visible_line(&self, line: usize) -> usize {
        self.hidden_before_line(line).1.unwrap_or(line)
    }

    pub fn is_line_hidden(&self, line: usize) -> bool {
        self.hidden_before_line(line).1.is_some()
    }

    pub fn row_count(&self) -> usize {
        match &self.wrap {
            Some(w) => w.tree.total(),
            None => self.line_count - self.hidden_before_line(self.line_count).0,
        }
    }

    /// The first row of `line` (of its fold header when hidden).
    pub fn line_to_row(&self, line: usize) -> usize {
        let line = self.visible_line(line.min(self.line_count.saturating_sub(1)));
        match &self.wrap {
            Some(w) => w.tree.prefix(line),
            None => line - self.hidden_before_line(line).0,
        }
    }

    /// The line drawn on `row` and which of its rows it is (clamped to the last row).
    pub fn row_to_line(&self, row: usize) -> (usize, usize) {
        let row = row.min(self.row_count().saturating_sub(1));
        match &self.wrap {
            Some(w) => {
                let line = w.tree.line_of_row(row);
                (line, row - w.tree.prefix(line))
            }
            None => {
                // The intervals whose hidden lines come before the row's line.
                let i = self.hidden_row_at.partition_point(|&r| r <= row);
                let line = if i == 0 { row } else { row + self.hidden_before[i - 1] + self.hidden[i - 1].1 - self.hidden[i - 1].0 + 1 };
                (line, 0)
            }
        }
    }

    /// How `line` wraps (one row when wrap is off).
    pub fn line_wrap(&self, buf: &Buffer, line: usize) -> LineWrap {
        match &self.wrap {
            Some(w) => wrap_line(&buf.line_text(line), w.width, self.tab_size),
            None => LineWrap::default(),
        }
    }

    /// The rows in `rows` (clamped), for drawing. Proportional to the rows asked for.
    pub fn rows(&self, buf: &Buffer, rows: Range<usize>) -> Vec<DisplayRow> {
        let mut out = Vec::new();
        let end = rows.end.min(self.row_count());
        if rows.start >= end {
            return out;
        }
        let (mut line, mut sub) = self.row_to_line(rows.start);
        let mut wrap = self.line_wrap(buf, line);
        let mut row = rows.start;
        while row < end && line < self.line_count {
            let ls = buf.line_start(line);
            let r = wrap.row_range(sub, buf.line_len(line));
            out.push(DisplayRow {
                row,
                line,
                sub_row: sub,
                range: ls + r.start..ls + r.end,
                start_col: wrap.start_col(sub),
                folded: self.headers.binary_search(&line).is_ok(),
            });
            row += 1;
            sub += 1;
            if sub >= wrap.rows() {
                sub = 0;
                line += 1;
                // Skip hidden lines.
                let (_, hidden_header) = self.hidden_before_line(line);
                if hidden_header.is_some() {
                    let i = self.hidden.partition_point(|&(a, _)| a <= line);
                    line = self.hidden[i - 1].1 + 1;
                }
                if line < self.line_count {
                    wrap = self.line_wrap(buf, line);
                }
            }
        }
        out
    }
}

impl LineLayout for DisplayMap {
    fn row_count(&self, _buf: &Buffer) -> usize {
        DisplayMap::row_count(self)
    }

    fn row_col(&self, buf: &Buffer, offset: usize) -> (usize, usize) {
        let line = buf.line_of(offset);
        if self.is_line_hidden(line) {
            return (self.line_to_row(line), 0);
        }
        let row = self.line_to_row(line);
        if self.wrap.is_none() {
            return (row, buf.display_col(offset, self.tab_size));
        }
        let ls = buf.line_start(line);
        let text = buf.line_text(line);
        let wrap = self.line_wrap(buf, line);
        let at = offset - ls;
        let sub = wrap.sub_row_of(at);
        let r = wrap.row_range(sub, text.len());
        (row + sub, text_width(&text[r.start..at], wrap.start_col(sub), self.tab_size) + wrap.start_col(sub))
    }

    fn offset_at(&self, buf: &Buffer, row: usize, col: usize) -> usize {
        let (line, sub) = self.row_to_line(row);
        if self.wrap.is_none() {
            return buf.offset_at_display_col(line, col, self.tab_size);
        }
        let ls = buf.line_start(line);
        let text = buf.line_text(line);
        let wrap = self.line_wrap(buf, line);
        let r = wrap.row_range(sub, text.len());
        let seg = &text[r.clone()];
        let mut at = r.start + offset_in_text_at_col(seg, wrap.start_col(sub), col, self.tab_size, false);
        // The end of a row that continues belongs to the next row: stay before its last grapheme.
        if at == r.end && sub + 1 < wrap.rows() && r.end > r.start {
            at = r.start + seg.grapheme_indices(true).next_back().map_or(0, |(i, _)| i);
        }
        ls + at
    }
}

#[cfg(test)]
#[path = "display_map_tests.rs"]
mod tests;
