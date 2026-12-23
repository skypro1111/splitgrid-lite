//! Editor geometry as plain numbers (pixels as `f32`, scroll positions in rows and columns as `f64`, so a
//! 50 MB file's height never has to fit an `f32`): visible rows, pixel ↔ (row, column), the gutter, scrolling
//! a position into view, the scrollbar thumb and the minimap.

use std::ops::Range;

/// Width of the minimap and its gap to the scrollbar, in pixels at zoom 1.
pub const MINIMAP_WIDTH: f32 = 90.;
/// The minimap draws a display row this tall, and a column this wide.
pub const MINIMAP_ROW: f32 = 2.;
pub const MINIMAP_COL: f32 = 1.;
/// The vertical scrollbar's width.
pub const SCROLLBAR_WIDTH: f32 = 12.;
/// Shortest scrollbar thumb.
pub const MIN_THUMB: f32 = 24.;

/// Where the gutter's parts sit (x from the gutter's left edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gutter {
    /// Line numbers are right-aligned to this x.
    pub numbers_right: f32,
    /// The fold chevron's cell starts here.
    pub fold_x: f32,
    pub width: f32,
}

/// The gutter for a document of `line_count` lines with cells `cell` wide: at least 3 digits, a cell of
/// padding each side, then the fold chevrons, then a gap before the text.
pub fn gutter(line_count: usize, cell: f32) -> Gutter {
    let digits = line_count.max(1).ilog10() as usize + 1;
    let numbers_right = (digits.max(3) as f32 + 1.5) * cell;
    let fold_x = numbers_right + cell * 0.6;
    Gutter { numbers_right, fold_x, width: fold_x + cell * 2.2 }
}

/// The display rows a viewport `height` px tall shows from `scroll_row` (fractional), one extra for the partly
/// visible bottom row.
pub fn visible_rows(scroll_row: f64, height: f32, line_height: f32, row_count: usize) -> Range<usize> {
    let first = scroll_row.max(0.).floor() as usize;
    let count = (height / line_height.max(1.)).ceil() as usize + 1;
    first.min(row_count)..(first + count).min(row_count)
}

/// The y of `row`'s top relative to the text area's top.
pub fn row_y(row: usize, scroll_row: f64, line_height: f32) -> f32 {
    ((row as f64 - scroll_row) * line_height as f64) as f32
}

/// The x of display column `col` relative to the text area's left edge.
pub fn col_x(col: usize, scroll_col: f64, cell: f32) -> f32 {
    ((col as f64 - scroll_col) * cell as f64) as f32
}

/// The display row under `y` (relative to the text area's top; negative above it), clamped to the document.
pub fn row_at(y: f32, scroll_row: f64, line_height: f32, row_count: usize) -> usize {
    let row = (scroll_row + y as f64 / line_height.max(1.) as f64).floor();
    (row.max(0.) as usize).min(row_count.saturating_sub(1))
}

/// The display column nearest to `x` (relative to the text area's left edge): a click between two chars
/// lands on the nearer boundary.
pub fn col_at(x: f32, scroll_col: f64, cell: f32) -> usize {
    (scroll_col + x as f64 / cell.max(0.1) as f64).round().max(0.) as usize
}

/// The display column `x` falls in (for column selections: the cell under the pointer).
pub fn cell_at(x: f32, scroll_col: f64, cell: f32) -> usize {
    (scroll_col + x as f64 / cell.max(0.1) as f64).max(0.).floor() as usize
}

/// Largest scroll row: the last row may scroll up to the top (VS Code's `scrollBeyondLastLine`).
pub fn max_scroll_row(row_count: usize) -> f64 {
    row_count.saturating_sub(1) as f64
}

/// Largest scroll column: the widest line's end shows at the right edge, plus a few columns.
pub fn max_scroll_col(widest: usize, visible_cols: f64) -> f64 {
    (widest as f64 + 4. - visible_cols).max(0.)
}

/// The scroll row that brings `row` into view with `margin` rows around it (unchanged when it is in view).
pub fn reveal_row(scroll_row: f64, row: usize, visible: f64, margin: f64) -> f64 {
    let row = row as f64;
    let margin = margin.min(((visible - 1.) / 2.).max(0.).floor());
    if row < scroll_row + margin {
        (row - margin).max(0.)
    } else if row + 1. > scroll_row + visible - margin {
        row + 1. + margin - visible
    } else {
        scroll_row
    }
}

/// The scroll column that brings `col` into view with `margin` columns around it.
pub fn reveal_col(scroll_col: f64, col: usize, visible: f64, margin: f64) -> f64 {
    let col = col as f64;
    if col < scroll_col + margin {
        (col - margin).max(0.)
    } else if col + 1. > scroll_col + visible - margin {
        (col + 1. + margin - visible).max(0.)
    } else {
        scroll_col
    }
}

/// Columns of `cell` that fit `width` (the soft-wrap width), at least 10.
pub fn columns_fit(width: f32, cell: f32) -> usize {
    ((width / cell.max(0.1)).floor() as usize).max(10)
}

/// The scrollbar thumb as (top, height) in a track `track` px tall, for `visible` of `total_rows + visible`
/// rows (the content scrolls past its end by a screen) scrolled to `scroll_row`.
pub fn thumb(scroll_row: f64, visible: f64, row_count: usize, track: f32) -> (f32, f32) {
    let max = max_scroll_row(row_count);
    let content = max + visible;
    let h = ((visible / content.max(1.)) as f32 * track).clamp(MIN_THUMB.min(track), track);
    let top = if max > 0. { ((scroll_row / max) as f32).clamp(0., 1.) * (track - h) } else { 0. };
    (top, h)
}

/// The scroll row that puts the thumb's top at `top` (the inverse of [`thumb`]).
pub fn scroll_for_thumb(top: f32, visible: f64, row_count: usize, track: f32) -> f64 {
    let (_, h) = thumb(0., visible, row_count, track);
    let free = (track - h).max(1.);
    ((top / free).clamp(0., 1.) as f64) * max_scroll_row(row_count)
}

/// The minimap's view of the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Minimap {
    /// The display row (fractional) at the minimap's top.
    pub first_row: f64,
    /// The slider over the editor's viewport: top and height in px.
    pub slider_top: f32,
    pub slider_height: f32,
}

/// VS Code's minimap scrolling: when the document fits, it is drawn from the top and the slider moves over
/// it; otherwise the minimap scrolls in proportion to the editor, so its top and bottom line up with the
/// document's.
pub fn minimap(scroll_row: f64, visible: f64, row_count: usize, height: f32) -> Minimap {
    let row_px = MINIMAP_ROW as f64;
    let content = row_count as f64 * row_px;
    let max_scroll = max_scroll_row(row_count);
    let minimap_scroll = if content <= height as f64 || max_scroll <= 0. {
        0.
    } else {
        (scroll_row / max_scroll).clamp(0., 1.) * (content - height as f64)
    };
    Minimap {
        first_row: minimap_scroll / row_px,
        slider_top: (scroll_row * row_px - minimap_scroll) as f32,
        slider_height: ((visible * row_px) as f32).max(MINIMAP_ROW),
    }
}

/// The scroll row a click at `y` in the minimap asks for: that row in the middle of the viewport.
pub fn minimap_scroll_to(y: f32, map: &Minimap, visible: f64, row_count: usize) -> f64 {
    let row = map.first_row + y as f64 / MINIMAP_ROW as f64;
    (row - visible / 2.).clamp(0., max_scroll_row(row_count))
}

/// The rows the minimap draws: those under its height from `first_row`, clamped.
pub fn minimap_rows(map: &Minimap, height: f32, row_count: usize) -> Range<usize> {
    let first = map.first_row.floor() as usize;
    let count = (height / MINIMAP_ROW).ceil() as usize + 1;
    first.min(row_count)..(first + count).min(row_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_and_pixels_round_trip() {
        assert_eq!(visible_rows(10.5, 100., 20., 1000), 10..16);
        assert_eq!(visible_rows(998., 100., 20., 1000), 998..1000);
        assert_eq!(row_y(12, 10.5, 20.), 30.);
        assert_eq!(row_at(30., 10.5, 20., 1000), 12);
        assert_eq!(row_at(-50., 0., 20., 1000), 0);
        assert_eq!(row_at(1e6, 0., 20., 1000), 999);
        assert_eq!(col_at(14., 0., 10.), 1);
        assert_eq!(col_at(16., 0., 10.), 2);
        assert_eq!(col_at(16., 3., 10.), 5);
        assert_eq!(cell_at(19., 0., 10.), 1);
        assert_eq!(col_x(5, 2., 10.), 30.);
    }

    #[test]
    fn a_huge_document_keeps_row_precision() {
        // 1.5 M rows of 20 px is past f32's exact integers; relative positions stay exact.
        let scroll = 1_500_000.25;
        assert_eq!(row_y(1_500_001, scroll, 20.), 15.);
        assert_eq!(row_at(15., scroll, 20., 2_000_000), 1_500_001);
    }

    #[test]
    fn the_gutter_grows_with_digits() {
        let small = gutter(9, 10.);
        let big = gutter(123_456, 10.);
        assert_eq!(small.numbers_right, 45.);
        assert_eq!(big.numbers_right, 75.);
        assert!(small.fold_x > small.numbers_right && small.width > small.fold_x);
    }

    #[test]
    fn revealing_scrolls_only_when_needed() {
        assert_eq!(reveal_row(10., 15, 20., 2.), 10.);
        assert_eq!(reveal_row(10., 10, 20., 2.), 8.);
        assert_eq!(reveal_row(10., 29, 20., 2.), 12.);
        assert_eq!(reveal_row(0., 0, 20., 2.), 0.);
        assert_eq!(reveal_col(0., 50, 40., 3.), 14.);
        assert_eq!(reveal_col(20., 5, 40., 3.), 2.);
        assert_eq!(reveal_col(20., 30, 40., 3.), 20.);
    }

    #[test]
    fn the_thumb_tracks_the_scroll() {
        let (top, h) = thumb(0., 100., 1000, 500.);
        assert_eq!(top, 0.);
        assert!((h - 500. * 100. / 1099.).abs() < 0.01);
        let (top, h) = thumb(999., 100., 1000, 500.);
        assert!((top + h - 500.).abs() < 0.01);
        assert!((scroll_for_thumb(top, 100., 1000, 500.) - 999.).abs() < 0.01);
        // A huge document still gets a thumb you can grab.
        assert_eq!(thumb(0., 50., 5_000_000, 500.).1, MIN_THUMB);
    }

    #[test]
    fn the_minimap_scrolls_in_proportion() {
        // Fits: no minimap scrolling, the slider follows the editor.
        let m = minimap(10., 30., 100, 400.);
        assert_eq!((m.first_row, m.slider_top, m.slider_height), (0., 20., 60.));
        // Taller than the minimap: top and bottom line up.
        let m = minimap(0., 30., 10_000, 400.);
        assert_eq!((m.first_row, m.slider_top), (0., 0.));
        let m = minimap(9_999., 30., 10_000, 400.);
        assert!((m.first_row - (10_000. - 200.)).abs() < 1e-6);
        assert_eq!(minimap_rows(&m, 400., 10_000), 9_800..10_000);
        let to = minimap_scroll_to(200., &minimap(0., 30., 10_000, 400.), 30., 10_000);
        assert_eq!(to, 85.);
    }
}
