//! Cell selection in display coordinates: one or more rectangles (⌘-click adds one), the last of
//! them primary (its anchor stays put while shift-moves move its active cell), and keyboard
//! navigation as plain arithmetic.

use std::ops::RangeInclusive;

use super::model::Selection;

/// One or more cell rectangles; never empty. The last is primary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ranges {
    ranges: Vec<Selection>,
}

impl Ranges {
    pub fn single(sel: Selection) -> Self {
        Ranges { ranges: vec![sel] }
    }

    pub fn cell(row: usize, col: usize) -> Self {
        Ranges::single(Selection::cell(row, col))
    }

    pub fn primary(&self) -> Selection {
        *self.ranges.last().expect("a selection has a range")
    }

    pub fn all(&self) -> &[Selection] {
        &self.ranges
    }

    /// The active cell of the primary range.
    pub fn active(&self) -> (usize, usize) {
        self.primary().active
    }

    /// ⌘-click: another range, which becomes primary.
    pub fn add(&mut self, sel: Selection) {
        self.ranges.push(sel);
    }

    /// Replaces the primary range (shift-extends and drags).
    pub fn set_primary(&mut self, sel: Selection) {
        *self.ranges.last_mut().expect("a selection has a range") = sel;
    }

    pub fn contains(&self, row: usize, col: usize) -> bool {
        self.ranges.iter().any(|s| s.contains(row, col))
    }

    pub fn row_touched(&self, row: usize) -> bool {
        self.ranges.iter().any(|s| s.rows().contains(&row))
    }

    pub fn col_touched(&self, col: usize) -> bool {
        self.ranges.iter().any(|s| s.cols().contains(&col))
    }

    /// The row is wholly selected (some range spans every column).
    pub fn whole_row(&self, row: usize, cols: usize) -> bool {
        self.ranges.iter().any(|s| s.rows().contains(&row) && s.all_cols(cols))
    }

    pub fn whole_col(&self, col: usize, rows: usize) -> bool {
        self.ranges.iter().any(|s| s.cols().contains(&col) && s.all_rows(rows))
    }

    /// Clamped into a grid of `rows` × `cols`; None when the grid is empty.
    pub fn clamp(&self, rows: usize, cols: usize) -> Option<Self> {
        let ranges: Vec<Selection> = self.ranges.iter().filter_map(|s| s.clamp(rows, cols)).collect();
        (!ranges.is_empty()).then_some(Ranges { ranges })
    }

    /// The rows any range covers, ascending, each once (merged intervals, not per-row sets:
    /// a select-all spans every row).
    pub fn rows(&self) -> Vec<usize> {
        merged(self.ranges.iter().map(Selection::rows))
    }

    pub fn cols(&self) -> Vec<usize> {
        merged(self.ranges.iter().map(Selection::cols))
    }
}

fn merged(ranges: impl Iterator<Item = RangeInclusive<usize>>) -> Vec<usize> {
    let mut rs: Vec<(usize, usize)> = ranges.map(|r| (*r.start(), *r.end())).collect();
    rs.sort_unstable();
    let mut out = Vec::new();
    let mut next = 0usize;
    for (a, b) in rs {
        let from = a.max(next);
        if from <= b {
            out.extend(from..=b);
            next = b + 1;
        }
    }
    out
}

/// A keyboard move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    /// ⌘↑ / ⌘↓ / ⌘← / ⌘→: to the first / last row or column.
    Top,
    Bottom,
    RowStart,
    RowEnd,
    /// ⌘Home / ⌘End: the first / last cell.
    First,
    Last,
    PageUp,
    PageDown,
    /// Tab / ⇧Tab: across the row, wrapping to the next / previous row.
    Next,
    Prev,
}

/// Where `nav` takes the active cell in a grid of `rows` × `cols` (both > 0); `page` rows per page.
pub fn step(at: (usize, usize), nav: Nav, rows: usize, cols: usize, page: usize) -> (usize, usize) {
    let (r, c) = (at.0.min(rows - 1), at.1.min(cols - 1));
    let (last_r, last_c) = (rows - 1, cols - 1);
    match nav {
        Nav::Up => (r.saturating_sub(1), c),
        Nav::Down => ((r + 1).min(last_r), c),
        Nav::Left => (r, c.saturating_sub(1)),
        Nav::Right => (r, (c + 1).min(last_c)),
        Nav::Top => (0, c),
        Nav::Bottom => (last_r, c),
        Nav::RowStart => (r, 0),
        Nav::RowEnd => (r, last_c),
        Nav::First => (0, 0),
        Nav::Last => (last_r, last_c),
        Nav::PageUp => (r.saturating_sub(page.max(1)), c),
        Nav::PageDown => ((r + page.max(1)).min(last_r), c),
        Nav::Next if c < last_c => (r, c + 1),
        Nav::Next if r < last_r => (r + 1, 0),
        Nav::Next => (r, c),
        Nav::Prev if c > 0 => (r, c - 1),
        Nav::Prev if r > 0 => (r - 1, last_c),
        Nav::Prev => (r, c),
    }
}

/// The move a key makes: (key, ⌘, ctrl, shift) → Nav. None for keys that don't navigate.
pub fn nav_for(key: &str, cmd: bool, ctrl: bool, shift: bool) -> Option<Nav> {
    Some(match key {
        "up" if cmd => Nav::Top,
        "down" if cmd => Nav::Bottom,
        "left" if cmd => Nav::RowStart,
        "right" if cmd => Nav::RowEnd,
        "up" => Nav::Up,
        "down" => Nav::Down,
        "left" => Nav::Left,
        "right" => Nav::Right,
        "home" if cmd || ctrl => Nav::First,
        "end" if cmd || ctrl => Nav::Last,
        "home" => Nav::RowStart,
        "end" => Nav::RowEnd,
        "pageup" => Nav::PageUp,
        "pagedown" => Nav::PageDown,
        "tab" if shift => Nav::Prev,
        "tab" => Nav::Next,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(a: (usize, usize), b: (usize, usize)) -> Selection {
        Selection { anchor: a, active: b }
    }

    #[test]
    fn several_ranges_union_rows_and_cols_once() {
        let mut r = Ranges::single(sel((5, 1), (2, 1)));
        r.add(sel((4, 3), (8, 3)));
        assert_eq!(r.rows(), vec![2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(r.cols(), vec![1, 3]);
        assert!(r.contains(3, 1) && r.contains(8, 3) && !r.contains(8, 1) && !r.contains(3, 2));
        assert_eq!(r.active(), (8, 3), "the last range is primary");
    }

    #[test]
    fn set_primary_only_touches_the_last_range() {
        let mut r = Ranges::cell(0, 0);
        r.add(Selection::cell(5, 5));
        r.set_primary(sel((5, 5), (7, 6)));
        assert_eq!(r.all(), &[Selection::cell(0, 0), sel((5, 5), (7, 6))]);
    }

    #[test]
    fn whole_rows_and_cols() {
        let mut r = Ranges::single(sel((2, 0), (3, 4)));
        r.add(sel((0, 1), (9, 1)));
        assert!(r.whole_row(2, 5) && r.whole_row(3, 5) && !r.whole_row(4, 5));
        assert!(r.whole_col(1, 10) && !r.whole_col(0, 10));
        assert!(r.row_touched(9) && r.col_touched(4) && !r.col_touched(5));
    }

    #[test]
    fn clamp_drops_nothing_until_the_grid_is_empty() {
        let mut r = Ranges::single(sel((1, 0), (9, 3)));
        r.add(Selection::cell(20, 1));
        assert_eq!(r.clamp(5, 2).unwrap().all(), &[sel((1, 0), (4, 1)), Selection::cell(4, 1)]);
        assert_eq!(r.clamp(0, 2), None);
    }

    #[test]
    fn steps_stay_inside_and_tab_wraps() {
        let (rows, cols) = (10, 3);
        assert_eq!(step((0, 0), Nav::Up, rows, cols, 4), (0, 0));
        assert_eq!(step((9, 2), Nav::Down, rows, cols, 4), (9, 2));
        assert_eq!(step((5, 1), Nav::Top, rows, cols, 4), (0, 1));
        assert_eq!(step((5, 1), Nav::Bottom, rows, cols, 4), (9, 1));
        assert_eq!(step((5, 1), Nav::RowEnd, rows, cols, 4), (5, 2));
        assert_eq!(step((5, 1), Nav::First, rows, cols, 4), (0, 0));
        assert_eq!(step((5, 1), Nav::Last, rows, cols, 4), (9, 2));
        assert_eq!(step((5, 1), Nav::PageDown, rows, cols, 4), (9, 1));
        assert_eq!(step((5, 1), Nav::PageUp, rows, cols, 4), (1, 1));
        assert_eq!(step((2, 1), Nav::PageUp, rows, cols, 4), (0, 1));
        assert_eq!(step((5, 2), Nav::Next, rows, cols, 4), (6, 0));
        assert_eq!(step((9, 2), Nav::Next, rows, cols, 4), (9, 2));
        assert_eq!(step((6, 0), Nav::Prev, rows, cols, 4), (5, 2));
        assert_eq!(step((0, 0), Nav::Prev, rows, cols, 4), (0, 0));
        assert_eq!(step((50, 9), Nav::Left, rows, cols, 4), (9, 1), "a stale cell is clamped first");
    }

    #[test]
    fn keys_map_to_moves() {
        assert_eq!(nav_for("up", true, false, false), Some(Nav::Top));
        assert_eq!(nav_for("up", false, false, true), Some(Nav::Up));
        assert_eq!(nav_for("home", false, false, false), Some(Nav::RowStart));
        assert_eq!(nav_for("end", false, true, false), Some(Nav::Last));
        assert_eq!(nav_for("tab", false, false, true), Some(Nav::Prev));
        assert_eq!(nav_for("a", false, false, false), None);
    }
}
