//! The grid as one element: prepaint lays out only the visible rows × columns (cell text, row
//! states, staged edits, selection rects, grid lines), the sticky header and row-number gutter,
//! and the scrollbar thumbs; paint draws them under content masks. Per-frame work follows the
//! visible cells; shaped text is cached by its text and style across frames.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use gpui_kit::*;
use sql_core::Value;

use super::geom::{HEADER_H, LINK_ZONE, RESIZE_GRAB, SCROLLBAR, SORT_ZONE};
use super::model::{self, CELL_PAD_X, ROW_H, RowState};
use super::sort::Dir;
use super::{Drag, Hover, ResultGrid};
use crate::theme::*;

pub const FONT_SIZE: f32 = 12.;
pub const TYPE_FONT_SIZE: f32 = 10.5;
pub const ICON: f32 = 11.;

const ZEBRA: Rgba = hexa(0xffffff, 0.022);
const SELECTED: Rgba = hexa(0x228df2, 0.26);
const HEAD_TOUCHED: Rgba = hexa(0xffffff, 0.05);
const GUTTER_SELECTED: Rgba = hexa(0x228df2, 0.4);
const MODIFIED: Rgba = hexa(0xe0a23a, 0.24);
const INSERTED: Rgba = hexa(0x15ac91, 0.12);
const DELETED: Rgba = hexa(0xf14c4c, 0.14);
const THUMB: Rgba = hexa(0xffffff, 0.2);
const THUMB_HOT: Rgba = hexa(0xffffff, 0.34);

fn h(c: Rgba) -> Hsla {
    c.into()
}

fn upx(v: f32) -> Pixels {
    crate::ui::px(v)
}

/// How a piece of text is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Ink {
    Cell,
    /// NULL and DEFAULT: dimmed italic.
    Null,
    /// A cell of a row staged for deletion: red, struck through.
    Deleted,
    Header,
    Type,
    Number,
    NumberActive,
    NumberInserted,
    NumberDeleted,
    Glyph,
    GlyphFaint,
}

impl Ink {
    fn spec(self) -> (Font, Hsla, f32, bool) {
        let base = Font { family: crate::theme::ui_font(), ..Font::default() };
        let (font, color, size, strike) = match self {
            Ink::Cell => (base, h(TEXT_PRIMARY), FONT_SIZE, false),
            Ink::Null => (Font { style: FontStyle::Italic, ..base }, h(TEXT_MUTED).opacity(0.7), FONT_SIZE, false),
            Ink::Deleted => (base, h(ACCENT_RED), FONT_SIZE, true),
            Ink::Header => (Font { weight: FontWeight::SEMIBOLD, ..base }, h(TEXT_PRIMARY), FONT_SIZE, false),
            Ink::Type => (base, h(TEXT_MUTED), TYPE_FONT_SIZE, false),
            Ink::Number => (base, h(TEXT_MUTED), FONT_SIZE, false),
            Ink::NumberActive => (base, h(TEXT_PRIMARY), FONT_SIZE, false),
            Ink::NumberInserted => (base, h(ACCENT_GREEN), FONT_SIZE, false),
            Ink::NumberDeleted => (base, h(ACCENT_RED), FONT_SIZE, false),
            Ink::Glyph => (Font { weight: FontWeight::BOLD, ..base }, h(ACCENT), FONT_SIZE, false),
            Ink::GlyphFaint => (base, h(TEXT_MUTED).opacity(0.6), FONT_SIZE, false),
        };
        (font, color, size, strike)
    }
}

/// Shaped lines kept between frames: those not used in a frame are dropped after the next.
#[derive(Default)]
pub(super) struct TextCache {
    cur: HashMap<u64, ShapedLine>,
    prev: HashMap<u64, ShapedLine>,
}

impl TextCache {
    fn get(&mut self, key: u64, make: impl FnOnce() -> ShapedLine) -> ShapedLine {
        if let Some(l) = self.cur.get(&key) {
            return l.clone();
        }
        let l = self.prev.remove(&key).unwrap_or_else(make);
        self.cur.insert(key, l.clone());
        l
    }

    fn end_frame(&mut self) {
        self.prev = std::mem::take(&mut self.cur);
    }

    /// `text` in `style`, cut with an ellipsis to fit `max_w` (window pixels) when given.
    fn shape(&mut self, window: &Window, text: &str, style: Ink, max_w: Option<Pixels>) -> ShapedLine {
        let (font, color, size, strike) = style.spec();
        let size = upx(size);
        let run = |len: usize| TextRun {
            len,
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(color) }),
        };
        let key = |extra: Option<u32>| {
            let mut s = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut s);
            style.hash(&mut s);
            f32::from(size).to_bits().hash(&mut s);
            extra.hash(&mut s);
            s.finish()
        };
        let full = self.get(key(None), || window.text_system().shape_line(SharedString::from(text.to_owned()), size, &[run(text.len())], None));
        let Some(max_w) = max_w.filter(|m| full.width() > *m + px(0.5)) else { return full };
        // Whole pixels, so a dragged column re-shapes at most once per pixel.
        let max_w = max_w.floor();
        let ell = self.get(key(Some(u32::MAX)), || window.text_system().shape_line("…".into(), size, &[run("…".len())], None));
        self.get(key(Some(f32::from(max_w).to_bits())), || {
            let cut = full.index_for_x((max_w - ell.width()).max(px(0.))).unwrap_or(text.len());
            let cut = floor_boundary(text, cut);
            let s = format!("{}…", text[..cut].trim_end());
            window.text_system().shape_line(SharedString::from(s.clone()), size, &[run(s.len())], None)
        })
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

type Texts = Vec<(Point<Pixels>, ShapedLine)>;
type Icons = Vec<(Bounds<Pixels>, SharedString, Hsla)>;

/// What prepaint computed for paint.
pub(super) struct Paint {
    body: Bounds<Pixels>,
    header: Bounds<Pixels>,
    gutter: Bounds<Pixels>,
    line_h: Pixels,
    head_line_h: Pixels,
    under: Vec<PaintQuad>,
    /// Per visible column: its clip and its cells' text.
    cols: Vec<(Bounds<Pixels>, Texts)>,
    over: Vec<PaintQuad>,
    icons: Icons,
    head_quads: Vec<PaintQuad>,
    heads: Vec<(Bounds<Pixels>, Texts)>,
    head_icons: Icons,
    gutter_quads: Vec<PaintQuad>,
    numbers: Texts,
    frame_quads: Vec<PaintQuad>,
    bars: Vec<PaintQuad>,
    resize: Vec<Hitbox>,
    whole: Hitbox,
    dragging: bool,
    drag_cursor: Option<CursorStyle>,
}

pub(super) struct GridElement {
    pub view: Entity<ResultGrid>,
}

impl Element for GridElement {
    type RequestLayoutState = ();
    type PrepaintState = Paint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = gpui_kit::Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Paint {
        let focused = self.view.read(cx).focus.contains_focused(window, cx);
        self.view.update(cx, |v, _| v.layout(bounds, focused, window))
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), p: &mut Paint, window: &mut Window, cx: &mut App) {
        window.paint_quad(fill(bounds, h(editor_bg())));
        window.with_content_mask(Some(ContentMask { bounds: p.body }), |window| {
            for q in p.under.drain(..) {
                window.paint_quad(q);
            }
            for (clip, texts) in &p.cols {
                window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
                    for (at, line) in texts {
                        let _ = line.paint(*at, p.line_h, TextAlign::Left, None, window, cx);
                    }
                });
            }
            for (b, path, color) in p.icons.drain(..) {
                let _ = window.paint_svg(b, path, None, TransformationMatrix::unit(), color, cx);
            }
            for q in p.over.drain(..) {
                window.paint_quad(q);
            }
        });
        window.with_content_mask(Some(ContentMask { bounds: p.gutter }), |window| {
            for q in p.gutter_quads.drain(..) {
                window.paint_quad(q);
            }
            for (at, line) in &p.numbers {
                let _ = line.paint(*at, p.line_h, TextAlign::Left, None, window, cx);
            }
        });
        window.with_content_mask(Some(ContentMask { bounds: p.header }), |window| {
            for q in p.head_quads.drain(..) {
                window.paint_quad(q);
            }
            for (clip, texts) in &p.heads {
                window.with_content_mask(Some(ContentMask { bounds: *clip }), |window| {
                    for (at, line) in texts {
                        let _ = line.paint(*at, p.head_line_h, TextAlign::Left, None, window, cx);
                    }
                });
            }
            for (b, path, color) in p.head_icons.drain(..) {
                let _ = window.paint_svg(b, path, None, TransformationMatrix::unit(), color, cx);
            }
        });
        for q in p.frame_quads.drain(..) {
            window.paint_quad(q);
        }
        window.with_content_mask(Some(ContentMask { bounds: p.body }), |window| {
            for q in p.bars.drain(..) {
                window.paint_quad(q);
            }
        });
        for hb in &p.resize {
            window.set_cursor_style(CursorStyle::ResizeColumn, hb);
        }
        if let Some(c) = p.drag_cursor {
            window.set_cursor_style(c, &p.whole);
        }
        // A drag follows the pointer anywhere in the window until the button comes up.
        if p.dragging {
            let view = self.view.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, |v, cx| v.drag_move(ev.position, ev.pressed_button, cx));
                }
            });
            let view = self.view.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, |v, cx| v.end_drag(cx));
                }
            });
        }
    }
}

impl ResultGrid {
    /// Records the frame, clamps the scroll and lays out everything visible.
    fn layout(&mut self, bounds: Bounds<Pixels>, focused: bool, window: &mut Window) -> Paint {
        let started = super::perf_debug().then(std::time::Instant::now);
        let z = crate::ui::zoom();
        self.frame = super::Frame { origin: bounds.origin, w: f32::from(bounds.size.width) / z, h: f32::from(bounds.size.height) / z };
        self.clamp_scroll();
        let offsets = std::mem::take(&mut self.offsets);
        let g = self.geom_with(&offsets);
        let (gutter, sx, sy) = (g.gutter, g.scroll_x, g.scroll_y);
        let (bw, bh) = (g.body_w(), g.body_h());
        let rows = model::visible_rows(sy, bh, g.rows);
        let cols = model::visible_cols(&offsets, sx, bw);
        let ncols = offsets.len().saturating_sub(1);
        let nrows = g.rows;
        let at = |x: f32, y: f32| point(bounds.origin.x + upx(x), bounds.origin.y + upx(y));
        let rect = |x: f32, y: f32, w: f32, hh: f32| Bounds::new(at(x, y), size(upx(w.max(0.)), upx(hh.max(0.))));
        let body = rect(gutter, HEADER_H, bw, bh);
        let header = rect(gutter, 0., bw, HEADER_H);
        let gutter_b = rect(0., HEADER_H, gutter, bh);
        let col_x = |c: usize| gutter + offsets[c] - sx;
        let row_y = |r: usize| HEADER_H + r as f32 * ROW_H - sy;
        // How far the content reaches inside the body.
        let content_right = (gutter + g.cols_w() - sx).min(gutter + bw);
        let content_bottom = (HEADER_H + g.rows_h() - sy).min(HEADER_H + bh);

        let mut under = Vec::new();
        let mut over = Vec::new();
        let mut icons = Vec::new();

        // Row backgrounds: zebra, new and deleted rows; then staged cells.
        let mut models = Vec::with_capacity(rows.len());
        for r in rows.clone() {
            let m = self.model_row(r);
            models.push(m);
            let bg = match self.model.row_state(m) {
                RowState::Inserted => Some(INSERTED),
                RowState::Deleted => Some(DELETED),
                RowState::Base => (r % 2 == 1).then_some(ZEBRA),
            };
            if let Some(bg) = bg {
                under.push(fill(rect(gutter, row_y(r), content_right - gutter, ROW_H), h(bg)));
            }
            if self.model.has_staged() {
                for c in cols.clone() {
                    if self.model.is_modified(m, c) {
                        under.push(fill(rect(col_x(c), row_y(r), self.widths[c], ROW_H), h(MODIFIED)));
                    }
                }
            }
        }

        // Selection rects, clipped to the visible window.
        if let Some(sel) = &self.selection
            && !rows.is_empty()
            && !cols.is_empty()
        {
            let single = sel.all().len() == 1 && sel.primary().anchor == sel.primary().active;
            if !single {
                for s in sel.all() {
                    let (r0, r1) = ((*s.rows().start()).max(rows.start), (*s.rows().end()).min(rows.end - 1));
                    let (c0, c1) = ((*s.cols().start()).max(cols.start), (*s.cols().end()).min(cols.end - 1));
                    if r0 <= r1 && c0 <= c1 {
                        under.push(fill(rect(col_x(c0), row_y(r0), offsets[c1 + 1] - offsets[c0], (r1 - r0 + 1) as f32 * ROW_H), h(SELECTED)));
                    }
                }
            }
            let (ar, ac) = sel.active();
            if ar < nrows && ac < ncols && self.editor.is_none() {
                let color = if focused { h(ACCENT) } else { h(TEXT_MUTED).opacity(0.6) };
                over.push(outline(rect(col_x(ac), row_y(ar), self.widths[ac], ROW_H), color, BorderStyle::Solid));
            }
        }

        // Grid lines.
        let line = h(BORDER_SUBTLE);
        for r in rows.clone() {
            under.push(fill(rect(gutter, row_y(r) + ROW_H - 1., content_right - gutter, 1.), line));
        }
        for c in cols.clone() {
            under.push(fill(rect(col_x(c) + self.widths[c] - 1., HEADER_H, 1., content_bottom - HEADER_H), line));
        }

        // Cell text, one clip per column.
        let mut col_texts = Vec::with_capacity(cols.len());
        for c in cols.clone() {
            let (x, w) = (col_x(c), self.widths[c]);
            let fk = self.model.foreign_key(c).is_some();
            let kind = self.kinds[c];
            let mut texts = Vec::with_capacity(rows.len());
            for (r, &m) in rows.clone().zip(&models) {
                let value = self.model.cell(m, c);
                let deleted = self.model.row_state(m) == RowState::Deleted;
                let (text, style) = match value {
                    None => ("<default>".to_owned(), Ink::Null),
                    Some(Value::Null) => ("NULL".to_owned(), Ink::Null),
                    Some(v) => (model::cell_text(v), if deleted { Ink::Deleted } else { Ink::Cell }),
                };
                let link = fk && value.is_some_and(|v| !v.is_null());
                let reserve = if link { LINK_ZONE } else { 0. };
                let avail = upx(w - 2. * CELL_PAD_X - reserve);
                let shaped = self.text.shape(window, &text, style, Some(avail));
                let left = if value.is_some_and(|v| model::right_aligned(v, kind)) {
                    at(x + w - CELL_PAD_X - reserve, 0.).x - shaped.width()
                } else {
                    at(x + CELL_PAD_X, 0.).x
                };
                texts.push((point(left, at(0., row_y(r)).y), shaped));
                if link && self.hover == Hover::Cell(r, c) {
                    icons.push((rect(x + w - CELL_PAD_X - ICON, row_y(r) + (ROW_H - ICON) / 2., ICON, ICON), crate::assets::icon("sql-arrow-right"), h(ACCENT_BLUE)));
                }
            }
            col_texts.push((rect(x, HEADER_H, w, bh), texts));
        }

        // Header.
        let mut head_quads = vec![fill(header, h(bg_input()))];
        let mut heads = Vec::with_capacity(cols.len());
        let mut head_icons = Vec::new();
        let mut resize = Vec::with_capacity(cols.len());
        for c in cols.clone() {
            let (x, w) = (col_x(c), self.widths[c]);
            let column = &self.model.columns()[c];
            if let Some(sel) = &self.selection {
                if sel.whole_col(c, nrows) {
                    head_quads.push(fill(rect(x, 0., w, HEADER_H), h(SELECTED)));
                } else if sel.col_touched(c) {
                    head_quads.push(fill(rect(x, 0., w, HEADER_H), h(HEAD_TOUCHED)));
                }
            }
            head_quads.push(fill(rect(x + w - 1., 0., 1., HEADER_H), h(BORDER_SUBTLE)));
            let mut cursor = x + CELL_PAD_X;
            let icon_y = (HEADER_H - ICON) / 2.;
            for (on, name, color) in [(self.model.is_key_column(c), "sql-key", ACCENT_YELLOW), (self.model.foreign_key(c).is_some(), "sql-link", ACCENT_BLUE)] {
                if on {
                    head_icons.push((rect(cursor, icon_y, ICON, ICON), crate::assets::icon(name), h(color)));
                    cursor += ICON + 4.;
                }
            }
            let right = x + w - CELL_PAD_X - SORT_ZONE;
            let mut texts = Vec::new();
            let name = self.text.shape(window, &column.name, Ink::Header, Some(upx(right - cursor)));
            let name_w = f32::from(name.width()) / z;
            texts.push((at(cursor, 0.), name));
            let type_x = cursor + name_w + 6.;
            if right - type_x > 16. && !column.type_name.is_empty() {
                texts.push((at(type_x, 0.), self.text.shape(window, &column.type_name, Ink::Type, Some(upx(right - type_x)))));
            }
            let glyph = match self.sort {
                Some(s) if s.col == c => Some((if s.dir == Dir::Asc { "↑" } else { "↓" }, Ink::Glyph)),
                _ if matches!(self.hover, Hover::Header(hc) if hc == c) => Some(("↑", Ink::GlyphFaint)),
                _ => None,
            };
            if let Some((g, style)) = glyph {
                let shaped = self.text.shape(window, g, style, None);
                let gx = x + w - SORT_ZONE - RESIZE_GRAB / 2. + (SORT_ZONE - f32::from(shaped.width()) / z) / 2.;
                texts.push((at(gx, 0.), shaped));
            }
            heads.push((rect(x, 0., w, HEADER_H).intersect(&header), texts));
            resize.push(window.insert_hitbox(rect(x + w - RESIZE_GRAB / 2., 0., RESIZE_GRAB, HEADER_H).intersect(&rect(gutter, 0., bw, HEADER_H)), HitboxBehavior::Normal));
        }

        // Gutter.
        let mut gutter_quads = vec![fill(gutter_b, h(editor_bg()))];
        let mut numbers = Vec::with_capacity(rows.len());
        for (r, &m) in rows.clone().zip(&models) {
            let (touched, whole) = self.selection.as_ref().map_or((false, false), |s| (s.row_touched(r), s.whole_row(r, ncols)));
            if whole {
                gutter_quads.push(fill(rect(0., row_y(r), gutter, ROW_H), h(GUTTER_SELECTED)));
            } else if touched {
                gutter_quads.push(fill(rect(0., row_y(r), gutter, ROW_H), h(bg_hover())));
            }
            gutter_quads.push(fill(rect(0., row_y(r) + ROW_H - 1., gutter, 1.), line));
            let style = match self.model.row_state(m) {
                RowState::Inserted => Ink::NumberInserted,
                RowState::Deleted => Ink::NumberDeleted,
                RowState::Base if touched => Ink::NumberActive,
                RowState::Base => Ink::Number,
            };
            let shaped = self.text.shape(window, &(r + 1).to_string(), style, None);
            numbers.push((point(at(gutter - 6., 0.).x - shaped.width(), at(0., row_y(r)).y), shaped));
        }

        // Borders: under the header, right of the gutter; the corner.
        let border_c = h(border());
        let frame_quads = vec![
            fill(rect(0., 0., gutter, HEADER_H), h(bg_input())),
            fill(rect(0., HEADER_H - 1., self.frame.w, 1.), border_c),
            fill(rect(gutter - 1., 0., 1., self.frame.h), border_c),
        ];

        // Scrollbar thumbs.
        let mut bars = Vec::new();
        let hot = |b: bool| h(if b { THUMB_HOT } else { THUMB });
        if let Some((top, len)) = g.vthumb() {
            let on = matches!(self.drag, Some(Drag::VBar { .. })) || self.hover == Hover::VBar;
            let b = rect(self.frame.w - SCROLLBAR + 2., HEADER_H + top, SCROLLBAR - 4., len);
            bars.push(quad(b, upx((SCROLLBAR - 4.) / 2.), hot(on), px(0.), transparent_black(), BorderStyle::Solid));
        }
        if let Some((left, len)) = g.hthumb() {
            let on = matches!(self.drag, Some(Drag::HBar { .. })) || self.hover == Hover::HBar;
            let b = rect(gutter + left, self.frame.h - SCROLLBAR + 2., len, SCROLLBAR - 4.);
            bars.push(quad(b, upx((SCROLLBAR - 4.) / 2.), hot(on), px(0.), transparent_black(), BorderStyle::Solid));
        }

        let whole = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let drag_cursor = match self.drag {
            Some(Drag::Resize { .. }) => Some(CursorStyle::ResizeColumn),
            _ => None,
        };
        self.text.end_frame();
        if let Some(t) = started {
            eprintln!("query-grid: prepaint {}×{} cells in {:?}", rows.len(), cols.len(), t.elapsed());
        }
        self.offsets = offsets;
        Paint {
            body,
            header,
            gutter: gutter_b,
            line_h: upx(ROW_H),
            head_line_h: upx(HEADER_H),
            under,
            cols: col_texts,
            over,
            icons,
            head_quads,
            heads,
            head_icons,
            gutter_quads,
            numbers,
            frame_quads,
            bars,
            resize,
            whole,
            dragging: self.drag.is_some(),
            drag_cursor,
        }
    }
}
