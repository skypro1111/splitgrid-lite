//! Folding: indentation-based ranges (VS Code's `indentRangeProvider`, without region markers) and the fold
//! state (which ranges are folded), kept stable across edits.
//!
//! [`indent_ranges`] is O(document): run it on a background thread over a cloned `Rope` (cloning is O(1)) and
//! hand the [`FoldRanges`] back; they carry the buffer version they were computed for, so a stale result can be
//! told apart. Everything on [`FoldState`] is O(log folds) or O(folds) per call.

use std::collections::BTreeMap;

use ropey::Rope;

use crate::buffer::{ChangeEdit, LF};
use crate::find::CancelToken;

/// VS Code's `editor.foldingMaximumRegions`.
pub const MAX_FOLD_RANGES: usize = 5000;

/// A foldable range: `start_line` is the header that stays visible; lines `start_line + 1 ..= end_line` hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
}

impl FoldRange {
    pub fn new(start_line: usize, end_line: usize) -> FoldRange {
        FoldRange { start_line, end_line }
    }

    pub fn contains_line(&self, line: usize) -> bool {
        self.start_line <= line && line <= self.end_line
    }
}

/// Ranges computed for one version of the buffer, sorted by start line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldRanges {
    pub version: u64,
    pub ranges: Vec<FoldRange>,
}

/// The indent level of each line (tabs advance to the next stop), `None` for a blank line. Reads each line only
/// up to its first non-whitespace char.
fn indent_levels(rope: &Rope, tab_size: usize, cancel: &CancelToken) -> Option<Vec<Option<usize>>> {
    let tab = tab_size.max(1);
    let mut out = Vec::with_capacity(rope.len_lines(LF));
    let mut lines = rope.lines(LF);
    while let Some(line) = lines.next() {
        if out.len() % 4096 == 0 && cancel.is_cancelled() {
            return None;
        }
        let mut col = 0;
        let mut level = None;
        for c in line.chars() {
            match c {
                ' ' => col += 1,
                '\t' => col = (col / tab + 1) * tab,
                '\n' | '\r' => break,
                _ => {
                    level = Some(col);
                    break;
                }
            }
        }
        out.push(level);
    }
    Some(out)
}

/// Indentation folding ranges, as VS Code computes them. A range starts at a line followed by more indented
/// lines and ends before the next line indented as much or less (so a closing `}` stays visible). With
/// `off_side` (Python, YAML) trailing blank lines are left out of a range. At most [`MAX_FOLD_RANGES`] ranges
/// are kept, the outermost first. `None` when cancelled. O(document).
pub fn indent_ranges(rope: &Rope, tab_size: usize, off_side: bool, cancel: &CancelToken) -> Option<Vec<FoldRange>> {
    let levels = indent_levels(rope, tab_size, cancel)?;
    let n = levels.len();
    struct Region {
        indent: isize,
        end_above: usize,
    }
    // Bottom-up, with a stack of open regions; a sentinel below everything.
    let mut stack = vec![Region { indent: -1, end_above: n }];
    let mut found: Vec<(FoldRange, usize)> = Vec::new();
    for line in (0..n).rev() {
        if line % 4096 == 0 && cancel.is_cancelled() {
            return None;
        }
        let Some(indent) = levels[line] else {
            if off_side {
                stack.last_mut().expect("sentinel").end_above = line;
            }
            continue;
        };
        let indent = indent as isize;
        if stack.last().expect("sentinel").indent > indent {
            while stack.last().expect("sentinel").indent > indent {
                stack.pop();
            }
            let end = stack.last().expect("sentinel").end_above - 1;
            if end > line {
                found.push((FoldRange::new(line, end), indent as usize));
            }
        }
        let top = stack.last_mut().expect("sentinel");
        if top.indent == indent {
            top.end_above = line;
        } else {
            stack.push(Region { indent, end_above: line });
        }
    }
    if found.len() > MAX_FOLD_RANGES {
        found.sort_by_key(|(r, indent)| (*indent, r.start_line));
        found.truncate(MAX_FOLD_RANGES);
    }
    let mut ranges: Vec<FoldRange> = found.into_iter().map(|(r, _)| r).collect();
    ranges.sort();
    Some(ranges)
}

/// [`indent_ranges`] tagged with the buffer version they belong to.
pub fn compute_fold_ranges(rope: &Rope, version: u64, tab_size: usize, off_side: bool, cancel: &CancelToken) -> Option<FoldRanges> {
    Some(FoldRanges { version, ranges: indent_ranges(rope, tab_size, off_side, cancel)? })
}

/// Moves cached ranges through edits, so the line numbers stay right until a fresh computation lands: lines
/// below an edit shift, ranges starting on replaced lines drop, ends on replaced lines clamp. Edits that keep
/// the line count change nothing. Then the ranges count as computed for `version`.
pub fn shift_ranges(ranges: &mut FoldRanges, edits: &[ChangeEdit], version: u64) {
    for mut run in RowEdits::runs(edits) {
        // Edits that keep the line count move nothing.
        run.keep_line_changes();
        let n = run.rows.len();
        if n == 0 {
            continue;
        }
        ranges.ranges.retain_mut(|r| {
            let i = run.rows.partition_point(|x| x.1 < r.start_line);
            if i < n && run.rows[i].0 < r.start_line {
                return false;
            }
            let s = (r.start_line as isize + run.before[i]) as usize;
            let j = run.rows.partition_point(|x| x.1 < r.end_line);
            let end = if j < n && run.rows[j].0 < r.end_line {
                ((run.rows[j].2 as isize + run.before[j]) as usize).max(s)
            } else {
                (r.end_line as isize + run.before[j]) as usize
            };
            *r = FoldRange::new(s, end);
            end > s
        });
    }
    ranges.version = version;
}

/// A run of edits applied back to front (each ends at or before the previous one's start), so all their rows are
/// in the coordinates from before the run; kept ascending, with the line delta of the edits before each.
struct RowEdits {
    /// (start row, old end row, new end row) per edit, ascending.
    rows: Vec<(usize, usize, usize)>,
    /// `before[i]`: the summed line delta of edits `0..i` (`before[n]`: of all).
    before: Vec<isize>,
}

impl RowEdits {
    fn runs(edits: &[ChangeEdit]) -> Vec<RowEdits> {
        let mut runs = Vec::new();
        let mut cur: Vec<&ChangeEdit> = Vec::new();
        for e in edits {
            if cur.last().is_some_and(|p| e.old_end_byte > p.start_byte) {
                runs.push(RowEdits::from_desc(&cur));
                cur.clear();
            }
            cur.push(e);
        }
        if !cur.is_empty() {
            runs.push(RowEdits::from_desc(&cur));
        }
        runs
    }

    fn from_desc(desc: &[&ChangeEdit]) -> RowEdits {
        RowEdits::from_rows(desc.iter().rev().map(|e| (e.start_pos.row, e.old_end_pos.row, e.new_end_pos.row)).collect())
    }

    /// Drops the edits that keep the line count (their deltas are 0, so the sums stay right).
    fn keep_line_changes(&mut self) {
        let rows = std::mem::take(&mut self.rows).into_iter().filter(|r| r.1 != r.2).collect();
        *self = RowEdits::from_rows(rows);
    }

    fn from_rows(rows: Vec<(usize, usize, usize)>) -> RowEdits {
        let mut before = Vec::with_capacity(rows.len() + 1);
        let mut acc = 0isize;
        before.push(0);
        for &(_, r1, r2) in &rows {
            acc += r2 as isize - r1 as isize;
            before.push(acc);
        }
        RowEdits { rows, before }
    }
}

/// Whether a language folds off-side (blank lines at a block's end don't belong to it).
pub fn is_off_side(language: &str) -> bool {
    matches!(language, "python" | "yaml" | "graphql" | "markdown")
}

/// Which ranges are folded, and the hidden lines they make.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldState {
    /// start line → end line.
    folded: BTreeMap<usize, usize>,
    /// Merged hidden line intervals, inclusive, sorted.
    hidden: Vec<(usize, usize)>,
}

impl FoldState {
    pub fn new() -> FoldState {
        FoldState::default()
    }

    pub fn is_empty(&self) -> bool {
        self.folded.is_empty()
    }

    /// The folded ranges, by start line.
    pub fn folded(&self) -> impl Iterator<Item = FoldRange> + '_ {
        self.folded.iter().map(|(&s, &e)| FoldRange::new(s, e))
    }

    pub fn is_folded(&self, start_line: usize) -> bool {
        self.folded.contains_key(&start_line)
    }

    /// Merged hidden line intervals (inclusive), for the display map.
    pub fn hidden_intervals(&self) -> &[(usize, usize)] {
        &self.hidden
    }

    /// Whether `line` is inside a folded range (not its header). O(log folds).
    pub fn is_line_hidden(&self, line: usize) -> bool {
        let i = self.hidden.partition_point(|&(s, _)| s <= line);
        i > 0 && line <= self.hidden[i - 1].1
    }

    /// The visible line that stands for `line`: itself, or the header of the fold hiding it.
    pub fn visible_line(&self, line: usize) -> usize {
        let i = self.hidden.partition_point(|&(s, _)| s <= line);
        if i > 0 && line <= self.hidden[i - 1].1 { self.hidden[i - 1].0 - 1 } else { line }
    }

    pub fn fold(&mut self, range: FoldRange) {
        if range.end_line > range.start_line {
            self.folded.insert(range.start_line, range.end_line);
            self.rebuild();
        }
    }

    pub fn unfold(&mut self, start_line: usize) -> bool {
        let changed = self.folded.remove(&start_line).is_some();
        if changed {
            self.rebuild();
        }
        changed
    }

    /// Folds the innermost range around `line` (a range starting on it first), or unfolds it when it is folded.
    /// Returns whether anything changed.
    pub fn toggle_fold_at(&mut self, line: usize, ranges: &[FoldRange]) -> bool {
        if self.unfold(line) {
            return true;
        }
        let innermost = ranges
            .iter()
            .filter(|r| r.contains_line(line))
            .max_by_key(|r| (r.start_line == line, r.start_line))
            .copied();
        match innermost {
            Some(r) if self.is_folded(r.start_line) => self.unfold(r.start_line),
            Some(r) => {
                self.fold(r);
                true
            }
            None => false,
        }
    }

    pub fn fold_all(&mut self, ranges: &[FoldRange]) {
        for r in ranges {
            if r.end_line > r.start_line {
                self.folded.insert(r.start_line, r.end_line);
            }
        }
        self.rebuild();
    }

    pub fn unfold_all(&mut self) {
        self.folded.clear();
        self.hidden.clear();
    }

    /// Unfolds every fold that hides `line` (a cursor moved there). Returns whether anything changed.
    pub fn unfold_containing(&mut self, line: usize) -> bool {
        if !self.is_line_hidden(line) {
            return false;
        }
        self.folded.retain(|&s, &mut e| !(s < line && line <= e));
        self.rebuild();
        true
    }

    /// Follows edits (in the order they were applied): folds below an edit shift with it, folds an edit touches
    /// open (except edits that stay on a fold's header line), folds above stay. Returns whether anything changed.
    /// Edits within visible lines cost O(log folds) each; a batch that adds or removes lines costs
    /// O(folds × log edits) once.
    pub fn apply_edits(&mut self, edits: &[ChangeEdit]) -> bool {
        if self.folded.is_empty() {
            return false;
        }
        let mut changed = false;
        for run in RowEdits::runs(edits) {
            if run.rows.iter().all(|&(r0, r1, r2)| r0 == r1 && r1 == r2 && !self.is_line_hidden(r0)) {
                continue;
            }
            let before = self.folded.len();
            let mut moved = false;
            self.folded = std::mem::take(&mut self.folded)
                .into_iter()
                .filter_map(|(s, end)| {
                    let i = run.rows.partition_point(|r| r.1 < s);
                    let touched = run.rows[i..].iter().take_while(|r| r.0 <= end).any(|&(r0, r1, r2)| !(r0 == s && r1 == s && r2 == s));
                    if touched {
                        return None;
                    }
                    let d = run.before[i];
                    moved |= d != 0;
                    Some(((s as isize + d) as usize, (end as isize + d) as usize))
                })
                .collect();
            if moved || self.folded.len() != before {
                changed = true;
                self.rebuild();
            }
        }
        changed
    }

    /// Takes freshly computed ranges: folds whose header still starts a range follow its new end, others open.
    pub fn sync(&mut self, ranges: &[FoldRange]) -> bool {
        let before = self.folded.clone();
        self.folded = self
            .folded
            .keys()
            .filter_map(|&s| {
                let i = ranges.partition_point(|r| r.start_line < s);
                // Several ranges can start on one line only in odd input; take the outermost.
                ranges[i..].iter().take_while(|r| r.start_line == s).map(|r| r.end_line).max().map(|e| (s, e))
            })
            .collect();
        let changed = before != self.folded;
        if changed {
            self.rebuild();
        }
        changed
    }

    fn rebuild(&mut self) {
        self.hidden.clear();
        for (&s, &e) in &self.folded {
            let (a, b) = (s + 1, e);
            if a > b {
                continue;
            }
            match self.hidden.last_mut() {
                Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
                _ => self.hidden.push((a, b)),
            }
        }
    }
}

#[cfg(test)]
#[path = "folding_tests.rs"]
mod tests;
