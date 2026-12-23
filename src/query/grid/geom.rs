//! The grid's layout in unzoomed units relative to its top-left corner: the sticky header row, the
//! row-number gutter, the cell body and the overlay scrollbars, and what the pointer is over.

use super::model::{self, ROW_H};

pub const HEADER_H: f32 = 26.;
/// Scrollbar thickness (the thumb is drawn a little thinner, inside it).
pub const SCROLLBAR: f32 = 10.;
/// Grab width of a header's resize edge, centred on the column's right edge.
pub const RESIZE_GRAB: f32 = 7.;
/// The sort glyph's zone at a header's right end.
pub const SORT_ZONE: f32 = 16.;
/// The foreign-key arrow's zone at a cell's right end.
pub const LINK_ZONE: f32 = 18.;
const MIN_THUMB: f32 = 24.;

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    /// The top-left corner: select all.
    Corner,
    /// A header's right edge: drag to resize, double-click to fit.
    Resize(usize),
    /// A header's sort glyph.
    Sort(usize),
    Header(usize),
    Gutter(usize),
    /// `x_in`: the pointer's x inside the cell.
    Cell { row: usize, col: usize, x_in: f32 },
    /// On a scrollbar thumb, `grab` from its start.
    VThumb { grab: f32 },
    /// On a scrollbar track, `at` along the track.
    VTrack { at: f32 },
    HThumb { grab: f32 },
    HTrack { at: f32 },
    /// Below the last row or right of the last column.
    Empty,
}

/// The grid's layout for one frame.
#[derive(Clone, Copy, Debug)]
pub struct Geom<'a> {
    pub w: f32,
    pub h: f32,
    pub gutter: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub rows: usize,
    /// Column left edges plus the total width (`model::offsets`).
    pub offsets: &'a [f32],
}

impl Geom<'_> {
    pub fn body_w(&self) -> f32 {
        (self.w - self.gutter).max(0.)
    }

    pub fn body_h(&self) -> f32 {
        (self.h - HEADER_H).max(0.)
    }

    pub fn cols_w(&self) -> f32 {
        self.offsets.last().copied().unwrap_or(0.)
    }

    pub fn rows_h(&self) -> f32 {
        self.rows as f32 * ROW_H
    }

    /// The body's width not under the vertical scrollbar (for scrolling a cell into view).
    pub fn view_w(&self) -> f32 {
        (self.body_w() - if self.rows_h() > self.body_h() { SCROLLBAR } else { 0. }).max(0.)
    }

    pub fn view_h(&self) -> f32 {
        (self.body_h() - if self.cols_w() > self.body_w() { SCROLLBAR } else { 0. }).max(0.)
    }

    /// The scrollable width: the columns, plus room for the vertical scrollbar when the rows
    /// overflow, so the last column's end isn't under it.
    pub fn content_w(&self) -> f32 {
        self.cols_w() + if self.rows_h() > self.body_h() { SCROLLBAR } else { 0. }
    }

    /// The scrollable height: the rows, plus room for the horizontal scrollbar when the columns overflow.
    pub fn content_h(&self) -> f32 {
        self.rows_h() + if self.cols_w() > self.body_w() { SCROLLBAR } else { 0. }
    }

    pub fn max_scroll(&self) -> (f32, f32) {
        (model::max_scroll(self.content_w(), self.body_w()), model::max_scroll(self.content_h(), self.body_h()))
    }

    /// The vertical thumb's (top within the body, length), when the rows overflow.
    pub fn vthumb(&self) -> Option<(f32, f32)> {
        thumb(self.scroll_y, self.body_h(), self.content_h())
    }

    /// The horizontal thumb's (left within the body, length), when the columns overflow.
    pub fn hthumb(&self) -> Option<(f32, f32)> {
        thumb(self.scroll_x, self.body_w(), self.content_w())
    }

    /// The vertical scroll that puts the thumb's top at `pos` along the track.
    pub fn scroll_y_for(&self, pos: f32) -> f32 {
        scroll_for(pos, self.body_h(), self.content_h())
    }

    pub fn scroll_x_for(&self, pos: f32) -> f32 {
        scroll_for(pos, self.body_w(), self.content_w())
    }

    /// Window-local (x, y) → content coordinates (from the first cell, scroll applied).
    pub fn content_at(&self, x: f32, y: f32) -> (f32, f32) {
        (x - self.gutter + self.scroll_x, y - HEADER_H + self.scroll_y)
    }

    /// The cell at content (x, y), clamped into the grid (drags past its edges).
    pub fn cell_clamped(&self, (x, y): (f32, f32)) -> Option<(usize, usize)> {
        let cols = self.offsets.len().checked_sub(1)?;
        if self.rows == 0 || cols == 0 {
            return None;
        }
        let row = ((y.max(0.) / ROW_H) as usize).min(self.rows - 1);
        let col = model::col_at(self.offsets, x).unwrap_or(if x < 0. { 0 } else { cols - 1 });
        Some((row, col))
    }

    pub fn hit(&self, x: f32, y: f32) -> Hit {
        if x < 0. || y < 0. || x >= self.w || y >= self.h {
            return Hit::Empty;
        }
        if y < HEADER_H {
            if x < self.gutter {
                return Hit::Corner;
            }
            let cx = x - self.gutter + self.scroll_x;
            // Resize edges win over the cells they straddle.
            let n = self.offsets.len().saturating_sub(1);
            let near = self.offsets[1..].partition_point(|&r| r < cx - RESIZE_GRAB / 2.);
            if near < n && (self.offsets[near + 1] - cx).abs() <= RESIZE_GRAB / 2. {
                return Hit::Resize(near);
            }
            return match model::col_at(self.offsets, cx) {
                Some(c) if self.offsets[c + 1] - cx <= SORT_ZONE + RESIZE_GRAB / 2. => Hit::Sort(c),
                Some(c) => Hit::Header(c),
                None => Hit::Empty,
            };
        }
        let by = y - HEADER_H;
        if let Some((top, len)) = self.vthumb()
            && x >= self.w - SCROLLBAR
        {
            return if by >= top && by < top + len { Hit::VThumb { grab: by - top } } else { Hit::VTrack { at: by } };
        }
        if let Some((left, len)) = self.hthumb()
            && y >= self.h - SCROLLBAR
            && x >= self.gutter
        {
            let bx = x - self.gutter;
            return if bx >= left && bx < left + len { Hit::HThumb { grab: bx - left } } else { Hit::HTrack { at: bx } };
        }
        let (cx, cy) = self.content_at(x, y);
        let row = (cy / ROW_H) as usize;
        if row >= self.rows {
            return Hit::Empty;
        }
        if x < self.gutter {
            return Hit::Gutter(row);
        }
        match model::col_at(self.offsets, cx) {
            Some(col) => Hit::Cell { row, col, x_in: cx - self.offsets[col] },
            None => Hit::Empty,
        }
    }
}

/// (start, length) of a scrollbar thumb for a viewport of `view` over `content`, scrolled to `scroll`.
pub fn thumb(scroll: f32, view: f32, content: f32) -> Option<(f32, f32)> {
    if content <= view || view <= 0. {
        return None;
    }
    let len = (view * view / content).clamp(MIN_THUMB.min(view), view);
    let range = model::max_scroll(content, view);
    Some(((scroll / range).clamp(0., 1.) * (view - len), len))
}

/// The scroll that puts the thumb's start at `pos` (inverse of [`thumb`]).
pub fn scroll_for(pos: f32, view: f32, content: f32) -> f32 {
    let Some((_, len)) = thumb(0., view, content) else { return 0. };
    let range = model::max_scroll(content, view);
    ((pos / (view - len).max(1.)) * range).clamp(0., range)
}

/// Autoscroll speed (units per frame) for a drag `d` units past an edge (0 inside).
pub fn edge_speed(d: f32) -> f32 {
    if d <= 0. { 0. } else { (d * 0.5).clamp(4., 60.) }
}

/// Gutter width for a row count: room for its digits.
pub fn gutter_width(rows: usize) -> f32 {
    let digits = rows.max(1).ilog10() + 1;
    (digits as f32 * 7.5 + 18.).max(36.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geom(offsets: &[f32]) -> Geom<'_> {
        Geom { w: 400., h: 26. + 10. * ROW_H, gutter: 40., scroll_x: 0., scroll_y: 0., rows: 100, offsets }
    }

    #[test]
    fn regions() {
        let o = [0., 100., 150., 350., 600.];
        let g = geom(&o);
        assert_eq!(g.hit(10., 10.), Hit::Corner);
        assert_eq!(g.hit(60., 10.), Hit::Header(0));
        assert_eq!(g.hit(40. + 100., 10.), Hit::Resize(0), "on the edge");
        assert_eq!(g.hit(40. + 97., 10.), Hit::Resize(0), "within the grab");
        assert_eq!(g.hit(40. + 90., 10.), Hit::Sort(0));
        assert_eq!(g.hit(40. + 104., 10.), Hit::Header(1));
        assert_eq!(g.hit(10., 26. + 30.), Hit::Gutter(1));
        assert_eq!(g.hit(40. + 120., 26. + 5.), Hit::Cell { row: 0, col: 1, x_in: 20. });
        assert_eq!(g.hit(-1., 5.), Hit::Empty);
    }

    #[test]
    fn scroll_moves_hits() {
        let o = [0., 100., 150., 350., 600.];
        let g = Geom { scroll_x: 100., scroll_y: 48., ..geom(&o) };
        assert_eq!(g.hit(40. + 10., 26. + 1.), Hit::Cell { row: 2, col: 1, x_in: 10. });
        assert_eq!(g.hit(40. + 50., 10.), Hit::Resize(1));
        assert_eq!(g.content_at(40., 26.), (100., 48.));
    }

    #[test]
    fn past_the_content_is_empty() {
        let o = [0., 100.];
        let g = Geom { rows: 2, ..geom(&o) };
        assert_eq!(g.hit(40. + 50., 26. + 3. * ROW_H), Hit::Empty, "below the last row");
        assert_eq!(g.hit(40. + 150., 26. + 5.), Hit::Empty, "right of the last column");
        assert_eq!(g.hit(40. + 150., 10.), Hit::Empty);
        assert_eq!(g.cell_clamped((500., -40.)), Some((0, 0)));
        assert_eq!(g.cell_clamped((-5., 9999.)), Some((1, 0)));
    }

    #[test]
    fn scrollbars_take_their_edge_strips() {
        let o = [0., 300., 600.];
        let g = geom(&o);
        let (top, len) = g.vthumb().unwrap();
        assert_eq!(top, 0.);
        assert!(len >= 24.);
        assert_eq!(g.hit(395., 26. + 2.), Hit::VThumb { grab: 2. });
        assert!(matches!(g.hit(395., 26. + 200.), Hit::VTrack { .. }));
        assert!(matches!(g.hit(45., g.h - 3.), Hit::HThumb { .. }));
        assert_eq!(g.hit(10., g.h - 3.), Hit::Gutter(9), "the gutter has no scrollbar");
        let small = Geom { rows: 3, ..geom(&[0., 100.]) };
        assert_eq!(small.vthumb(), None);
        assert!(matches!(small.hit(395., 26. + 2.), Hit::Empty));
    }

    #[test]
    fn the_last_row_and_column_clear_the_other_scrollbar() {
        let o = [0., 300., 600.];
        let g = geom(&o);
        assert_eq!(g.max_scroll(), (600. + SCROLLBAR - g.body_w(), 100. * ROW_H + SCROLLBAR - g.body_h()));
        let narrow = Geom { rows: 3, ..geom(&[0., 100.]) };
        assert_eq!(narrow.max_scroll(), (0., 0.), "nothing overflows: no padding");
    }

    #[test]
    fn thumb_round_trips() {
        let (view, content) = (240., 2400.);
        for scroll in [0., 500., 2160.] {
            let (pos, _) = thumb(scroll, view, content).unwrap();
            assert!((scroll_for(pos, view, content) - scroll).abs() < 0.01);
        }
        assert_eq!(scroll_for(-50., view, content), 0.);
        assert_eq!(scroll_for(1e6, view, content), 2160.);
        assert_eq!(thumb(0., 300., 200.), None);
    }

    #[test]
    fn helpers() {
        assert_eq!(edge_speed(0.), 0.);
        assert_eq!(edge_speed(2.), 4.);
        assert_eq!(edge_speed(1000.), 60.);
        assert_eq!(gutter_width(5), 36.);
        assert_eq!(gutter_width(50_000), 5. * 7.5 + 18.);
    }
}
