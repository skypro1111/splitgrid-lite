//! How the empty container's type picker lays out its tiles in the space it has: a pure function of the
//! available size and the number of items, so every pane size can be tested without drawing.
//!
//! In order of preference: full tiles (glyph and label) in one centred column, then in more columns; compact
//! tiles (the glyph alone, the label as a tooltip) in as few columns as fit; and only when even those don't fit,
//! compact tiles that scroll. Sizes are unscaled px (crate::ui): the caller measures, unscales, lays out, and
//! scales back with `crate::ui::px`.

/// Room around the tiles when there is space for it.
pub const PAD: f32 = 12.;
/// Room around the tiles in a cramped pane.
pub const PAD_TIGHT: f32 = 4.;
pub const GAP: f32 = 4.;
/// A full tile's height, and its width range (it shrinks to share a row, never below the minimum).
pub const FULL_H: f32 = 30.;
pub const FULL_MIN_W: f32 = 118.;
pub const FULL_MAX_W: f32 = 160.;
/// A compact tile is a square.
pub const COMPACT: f32 = 30.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickerLayout {
    pub columns: usize,
    pub rows: usize,
    pub tile_w: f32,
    pub tile_h: f32,
    pub gap: f32,
    /// Padding on every side of the tile block.
    pub pad: f32,
    /// Glyphs only, the label in a tooltip.
    pub compact: bool,
    /// Nothing fits: the tiles scroll (the only mode allowed to exceed the area).
    pub scroll: bool,
}

#[cfg(test)]
impl PickerLayout {
    /// The tile block's size, without the padding.
    pub fn content_size(&self) -> (f32, f32) {
        let span = |n: usize, tile: f32| if n == 0 { 0. } else { n as f32 * tile + (n - 1) as f32 * self.gap };
        (span(self.columns, self.tile_w), span(self.rows, self.tile_h))
    }

    /// The tile block with its padding: what has to fit in the area.
    pub fn outer_size(&self) -> (f32, f32) {
        let (w, h) = self.content_size();
        (w + 2. * self.pad, h + 2. * self.pad)
    }
}

fn rows_for(n: usize, columns: usize) -> usize {
    n.div_ceil(columns.max(1))
}

fn span(n: usize, tile: f32) -> f32 {
    if n == 0 { 0. } else { n as f32 * tile + (n - 1) as f32 * GAP }
}

/// The layout for `n` items in a `width`×`height` area (unscaled px).
pub fn layout(width: f32, height: f32, n: usize) -> PickerLayout {
    let (width, height) = (width.max(0.), height.max(0.));
    let n = n.max(1);
    for pad in [PAD, PAD_TIGHT, 0.] {
        let (aw, ah) = (width - 2. * pad, height - 2. * pad);
        if aw <= 0. || ah <= 0. {
            continue;
        }
        // Full tiles: the fewest columns whose rows fit the height.
        for columns in 1..=n {
            if span(columns, FULL_MIN_W) > aw {
                break;
            }
            let rows = rows_for(n, columns);
            if span(rows, FULL_H) <= ah {
                let tile_w = ((aw - (columns - 1) as f32 * GAP) / columns as f32).min(FULL_MAX_W);
                return PickerLayout { columns, rows, tile_w, tile_h: FULL_H, gap: GAP, pad, compact: false, scroll: false };
            }
        }
        // Compact tiles, the same way.
        for columns in 1..=n {
            if span(columns, COMPACT) > aw {
                break;
            }
            let rows = rows_for(n, columns);
            if span(rows, COMPACT) <= ah {
                return PickerLayout { columns, rows, tile_w: COMPACT, tile_h: COMPACT, gap: GAP, pad, compact: true, scroll: false };
            }
        }
    }
    // Last resort: compact tiles in as many columns as the width takes, scrolling.
    let columns = (((width - 2. * PAD_TIGHT + GAP) / (COMPACT + GAP)).floor().max(1.) as usize).min(n);
    PickerLayout { columns, rows: rows_for(n, columns), tile_w: COMPACT, tile_h: COMPACT, gap: GAP, pad: PAD_TIGHT, compact: true, scroll: true }
}

#[cfg(test)]
mod tests {
    use super::{COMPACT, FULL_H, FULL_MAX_W, FULL_MIN_W, PAD, layout};

    const EPS: f32 = 0.01;

    #[test]
    fn never_exceeds_the_area_unless_scrolling() {
        for n in 6..=12 {
            let mut w = 0.;
            while w <= 700. {
                let mut h = 0.;
                while h <= 600. {
                    let l = layout(w, h, n);
                    assert!(l.columns * l.rows >= n, "{w}x{h} n={n}: {l:?} holds fewer tiles");
                    assert!(l.columns >= 1 && l.rows >= 1);
                    if !l.scroll {
                        let (ow, oh) = l.outer_size();
                        assert!(ow <= w + EPS && oh <= h + EPS, "{w}x{h} n={n}: {l:?} is {ow}x{oh}");
                    }
                    if !l.compact {
                        assert!(l.tile_w >= FULL_MIN_W - EPS && l.tile_w <= FULL_MAX_W + EPS, "{l:?}");
                    }
                    h += 7.;
                }
                w += 7.;
            }
        }
    }

    #[test]
    fn scrolls_only_when_compact_tiles_cannot_fit() {
        for n in 6..=12 {
            for (w, h) in [(20., 300.), (300., 20.), (10., 10.), (0., 0.)] {
                assert!(layout(w, h, n).scroll, "{w}x{h} n={n}");
            }
            // Room for one row of compact tiles, tight: no scrolling.
            let w = n as f32 * (COMPACT + 4.) + 8.;
            assert!(!layout(w, COMPACT + 8., n).scroll, "n={n}");
        }
    }

    #[test]
    fn prefers_one_full_column_then_more_columns_then_compact() {
        // A roomy pane: the familiar centred column.
        let l = layout(600., 500., 6);
        assert_eq!((l.columns, l.rows, l.compact, l.scroll), (1, 6, false, false));
        assert_eq!(l.tile_w, FULL_MAX_W);
        assert_eq!(l.pad, PAD);
        // Short and wide: full tiles in more columns.
        let l = layout(600., 120., 6);
        assert!(!l.compact && l.columns > 1, "{l:?}");
        assert!(l.outer_size().1 <= 120.);
        // Small: glyphs only.
        let l = layout(150., 120., 12);
        assert!(l.compact && !l.scroll, "{l:?}");
        // With plugins, a tall pane still fits a full column.
        let l = layout(300., 12. * (FULL_H + 4.) + 2. * PAD, 12);
        assert_eq!((l.columns, l.compact), (1, false));
    }
}
