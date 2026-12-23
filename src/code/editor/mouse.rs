//! The text area's mouse: clicks, drags (with autoscroll past the edges), the gutter, the scrollbar, the
//! minimap and the wheel.

use std::time::Duration;

use gpui_kit::*;
use sg_editor::{Selection, Selections};

use super::element::EditorElement;
use super::layout;
use super::{CONTEXT, CodeEditor, Drag};

/// What the pointer is over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Hit {
    /// Display row, nearest column boundary, the cell under the pointer.
    Text { row: usize, col: usize, cell: usize },
    Gutter { row: usize, chevron: bool },
    Minimap { y: f32 },
    Scrollbar { y: f32 },
    Outside,
}

fn f(p: Pixels) -> f32 {
    f32::from(p)
}

impl CodeEditor {
    pub(super) fn hit(&self, p: Point<Pixels>) -> Hit {
        let fr = &self.frame;
        if fr.line_height <= 0. || !fr.bounds.contains(&p) {
            return Hit::Outside;
        }
        if fr.scrollbar.contains(&p) {
            return Hit::Scrollbar { y: f(p.y - fr.scrollbar.origin.y) };
        }
        if let Some(m) = fr.minimap
            && m.contains(&p)
        {
            return Hit::Minimap { y: f(p.y - m.origin.y) };
        }
        let rows = self.map.row_count();
        let row = layout::row_at(f(p.y - fr.text.origin.y), self.scroll_row, fr.line_height, rows);
        if fr.gutter.contains(&p) {
            let chevron = fr.gutter_info.is_some_and(|g| f(p.x - fr.gutter.origin.x) >= g.fold_x - fr.cell * 0.3);
            return Hit::Gutter { row, chevron };
        }
        let x = f(p.x - fr.text.origin.x);
        Hit::Text { row, col: layout::col_at(x, self.scroll_col, fr.cell), cell: layout::cell_at(x, self.scroll_col, fr.cell) }
    }

    /// The text position under `p`, clamped to the text area (drags past its edges).
    fn clamped_text_pos(&self, p: Point<Pixels>) -> (usize, usize, usize) {
        let fr = &self.frame;
        let x = f(p.x - fr.text.origin.x).max(0.);
        let y = f(p.y - fr.text.origin.y);
        let row = layout::row_at(y, self.scroll_row, fr.line_height, self.map.row_count());
        (row, layout::col_at(x, self.scroll_col, fr.cell), layout::cell_at(x, self.scroll_col, fr.cell))
    }

    /// The (line, column in the unwrapped line) of the cell at display (row, cell), past the line's end too.
    fn line_col(&mut self, row: usize, cell: usize) -> (usize, usize) {
        let line = self.map.row_to_line(row).0;
        let at = self.offset_at(row, cell, false);
        let in_row = self.row_col(at).1;
        let base = if self.map.wrap_width().is_none() { in_row } else { self.ed.buffer().display_col(at, self.ed.settings.tab_size) };
        (line, base + cell.saturating_sub(in_row))
    }

    fn line_range_sel(&self, a: usize, b: usize) -> Selection {
        let buf = self.ed.buffer();
        let (lo, hi) = (a.min(b), a.max(b));
        let end = if hi < buf.max_line() { buf.line_start(hi + 1) } else { buf.len() };
        if b < a { Selection::new(end, buf.line_start(lo)) } else { Selection::new(buf.line_start(lo), end) }
    }

    fn on_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.button != MouseButton::Left {
            return;
        }
        self.focus.focus(window, cx);
        match self.hit(ev.position) {
            Hit::Outside => {}
            Hit::Scrollbar { y } => {
                let fr = self.frame;
                let track = f(fr.scrollbar.size.height);
                let (top, h) = layout::thumb(self.scroll_row, fr.rows, self.map.row_count(), track);
                let grab = if y >= top && y <= top + h { y - top } else { h / 2. };
                self.scroll_row = layout::scroll_for_thumb(y - grab, fr.rows, self.map.row_count(), track);
                self.clamp_scroll();
                self.drag = Some(Drag::Scrollbar { grab });
                cx.notify();
            }
            Hit::Minimap { y } => {
                self.minimap_to(y);
                self.drag = Some(Drag::Minimap);
                cx.notify();
            }
            Hit::Gutter { row, chevron } => {
                let line = self.map.row_to_line(row).0;
                let is_header = self.ed.fold_ranges().ranges.binary_search_by_key(&line, |r| r.start_line).is_ok();
                if chevron && (is_header || self.ed.folds().is_folded(line)) {
                    let out = self.ed.toggle_fold_line(line);
                    self.apply(out, cx);
                    return;
                }
                let anchor_line = if ev.modifiers.shift { self.ed.buffer().line_of(self.ed.selections().primary().anchor) } else { line };
                let sel = self.line_range_sel(anchor_line, line);
                self.select(Selections::single(sel), cx);
                self.drag = Some(Drag::Gutter { line: anchor_line, last: ev.position });
            }
            Hit::Text { row, col, cell } => {
                let offset = self.offset_at(row, col, true);
                let sels = self.ed.selections().clone();
                if ev.modifiers.alt && ev.click_count == 1 {
                    let (line, col) = self.line_col(row, cell);
                    self.select(sels.with_added(Selection::caret(offset)), cx);
                    self.drag = Some(Drag::Column { from: (line, col), last: ev.position });
                    return;
                }
                let buf = self.ed.buffer();
                let (origin, unit) = match ev.click_count {
                    1 => (offset..offset, 1),
                    2 => (buf.word_at(offset).unwrap_or(offset..offset), 2),
                    _ => {
                        let line = buf.line_of(offset);
                        let s = self.line_range_sel(line, line);
                        (s.start()..s.end(), 3)
                    }
                };
                let sel = if ev.modifiers.shift && ev.click_count == 1 {
                    Selection::new(sels.primary().anchor, offset)
                } else {
                    Selection::new(origin.start, origin.end)
                };
                let origin = if ev.modifiers.shift && ev.click_count == 1 { sels.primary().anchor..sels.primary().anchor } else { origin };
                self.select(Selections::single(sel), cx);
                self.drag = Some(Drag::Select { origin, unit, keep: None, last: ev.position });
            }
        }
    }

    fn minimap_to(&mut self, y: f32) {
        let fr = self.frame;
        let Some(m) = fr.minimap else { return };
        let map = layout::minimap(self.scroll_row, fr.rows, self.map.row_count(), f(m.size.height));
        self.scroll_row = layout::minimap_scroll_to(y, &map, fr.rows, self.map.row_count());
        self.clamp_scroll();
    }

    /// Follows a drag to `p`.
    fn drag_to(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.clone() else { return };
        match drag {
            Drag::Scrollbar { grab } => {
                let fr = self.frame;
                let y = f(p.y - fr.scrollbar.origin.y) - grab;
                self.scroll_row = layout::scroll_for_thumb(y, fr.rows, self.map.row_count(), f(fr.scrollbar.size.height));
                self.clamp_scroll();
                cx.notify();
            }
            Drag::Minimap => {
                if let Some(m) = self.frame.minimap {
                    self.minimap_to(f(p.y - m.origin.y));
                    cx.notify();
                }
            }
            Drag::Select { origin, unit, keep, .. } => {
                self.drag = Some(Drag::Select { origin: origin.clone(), unit, keep: keep.clone(), last: p });
                let (row, col, _) = self.clamped_text_pos(p);
                let offset = self.offset_at(row, col, true);
                let buf = self.ed.buffer();
                let sel = match unit {
                    1 => Selection::new(origin.start, offset),
                    2 => {
                        let w = buf.word_at(offset).unwrap_or(offset..offset);
                        if w.start < origin.start { Selection::new(origin.end, w.start) } else { Selection::new(origin.start, w.end.max(origin.end)) }
                    }
                    _ => {
                        let (a, b) = (buf.line_of(origin.start), buf.line_of(offset));
                        self.line_range_sel(a, b)
                    }
                };
                let sels = match keep {
                    Some(k) => k.with_added(sel),
                    None => Selections::single(sel),
                };
                if sels != *self.ed.selections() {
                    self.select(sels, cx);
                }
            }
            Drag::Column { from, .. } => {
                self.drag = Some(Drag::Column { from, last: p });
                let (row, _, cell) = self.clamped_text_pos(p);
                let to = self.line_col(row, cell);
                let out = self.ed.column_select(from, to);
                self.apply(out, cx);
            }
            Drag::Gutter { line, .. } => {
                self.drag = Some(Drag::Gutter { line, last: p });
                let (row, _, _) = self.clamped_text_pos(p);
                let to = self.map.row_to_line(row).0;
                let sel = self.line_range_sel(line, to);
                self.select(Selections::single(sel), cx);
            }
        }
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let over_gutter = matches!(self.hit(ev.position), Hit::Gutter { .. });
        if over_gutter != self.gutter_hover {
            self.gutter_hover = over_gutter;
            cx.notify();
        }
        if self.drag.is_none() {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.end_drag();
            return;
        }
        self.drag_to(ev.position, cx);
        self.autoscroll(ev.position, cx);
    }

    fn end_drag(&mut self) {
        self.drag = None;
        self._autoscroll = None;
    }

    /// While a selection drag is past the text area's top or bottom (or sides), scrolls toward it.
    fn autoscroll(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) {
        if !matches!(self.drag, Some(Drag::Select { .. } | Drag::Column { .. } | Drag::Gutter { .. })) {
            return;
        }
        let t = self.frame.text;
        let outside = p.y < t.origin.y || p.y > t.origin.y + t.size.height || p.x < t.origin.x || p.x > t.origin.x + t.size.width;
        if !outside {
            self._autoscroll = None;
            return;
        }
        if self._autoscroll.is_some() {
            return;
        }
        self._autoscroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let go = this
                    .update(cx, |this, cx| {
                        let last = match &this.drag {
                            Some(Drag::Select { last, .. } | Drag::Column { last, .. } | Drag::Gutter { last, .. }) => *last,
                            _ => return false,
                        };
                        let fr = this.frame;
                        let (t, lh) = (fr.text, fr.line_height.max(1.));
                        let above = f(t.origin.y - last.y);
                        let below = f(last.y - (t.origin.y + t.size.height));
                        let left = f(t.origin.x - last.x);
                        let right = f(last.x - (t.origin.x + t.size.width));
                        // Faster the farther out the pointer is.
                        let speed = |d: f32| if d > 0. { (d / lh).clamp(0.25, 8.) as f64 * 0.5 } else { 0. };
                        let rows = speed(below) - speed(above);
                        let cols = (speed(right) - speed(left)) * 2.;
                        if rows == 0. && cols == 0. {
                            return false;
                        }
                        this.scroll_by(rows, cols, cx);
                        this.drag_to(last, cx);
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    let _ = this.update(cx, |this, _| this._autoscroll = None);
                    return;
                }
            }
        }));
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        let fr = self.frame;
        if fr.line_height <= 0. {
            return;
        }
        let d = ev.delta.pixel_delta(px(fr.line_height));
        let (mut dx, dy) = (f(d.x), f(d.y));
        if ev.modifiers.shift && dx == 0. {
            dx = dy;
            self.scroll_by(0., -(dx / fr.cell) as f64, cx);
            return;
        }
        self.scroll_by(-(dy / fr.line_height) as f64, -(dx / fr.cell.max(1.)) as f64, cx);
        if let Some(Drag::Select { last, .. } | Drag::Column { last, .. } | Drag::Gutter { last, .. }) = self.drag.clone() {
            self.drag_to(last, cx);
        }
    }

    /// The focusable text area: key context, mouse listeners and the element.
    pub(super) fn render_text_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id("code-editor")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .cursor(if self.gutter_hover { CursorStyle::Arrow } else { CursorStyle::IBeam })
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.on_down(ev, window, cx)))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_move(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.end_drag()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, _| this.end_drag()))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.on_scroll(ev, cx)))
            .child(EditorElement { view })
    }
}
