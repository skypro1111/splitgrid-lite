//! A completion popup for the editor, for any language that brings a [`Provider`] (the Query pane's console uses
//! it for schema-aware SQL). The provider computes the items off the UI thread; the editor shows them at the
//! caret, re-asks on every keystroke while the popup is open, and keeps the last list filtered meanwhile so the
//! popup doesn't flicker. ↑/↓/PgUp/PgDn move, Enter and Tab accept, Esc closes; ctrl-space opens it by hand.
//!
//! The model here is plain data (tested below); the view's side is in `mod.rs` (requests, keys) and
//! [`render_popup`].

use std::ops::Range;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::CodeEditor;

/// Rows the popup shows at once.
pub const VISIBLE: usize = 10;
/// Items kept of a provider's answer.
pub const MAX_ITEMS: usize = 250;

/// What an item is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Keyword,
    Schema,
    Table,
    View,
    Column,
    Function,
    Variable,
    Reference,
    Snippet,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// What the list shows.
    pub label: String,
    pub kind: ItemKind,
    /// Shown dim on the right.
    pub detail: Option<String>,
    /// What replaces the word being typed.
    pub insert: String,
}

/// A provider's answer: the byte range the chosen item replaces (the partial word at the caret) and the items,
/// in the order to show them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completions {
    pub replace: Range<usize>,
    pub items: Vec<Item>,
}

/// Work that computes completions, run on the background executor.
pub type Job = Box<dyn FnOnce() -> Completions + Send>;

pub trait Provider {
    /// The completions at `offset` of the text (LF line breaks, byte offsets). Called on the UI thread: take what
    /// is needed and do the work in the returned job.
    fn complete(&self, text: &gpui_kit::component::Rope, offset: usize) -> Job;

    /// Whether typing `ch` opens the popup.
    fn is_trigger(&self, ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_' || ch == '.'
    }
}

/// The open popup.
#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub replace: Range<usize>,
    pub items: Vec<Item>,
    pub selected: usize,
    /// The first row shown.
    pub scroll: usize,
}

impl Popup {
    pub fn new(c: Completions) -> Option<Popup> {
        if c.items.is_empty() { None } else { Some(Popup { replace: c.replace, items: c.items, selected: 0, scroll: 0 }) }
    }

    /// A new answer for the same popup: the selected label stays selected when it is still there.
    pub fn update(&mut self, c: Completions) -> bool {
        if c.items.is_empty() {
            return false;
        }
        let label = self.items.get(self.selected).map(|i| i.label.clone());
        let at = label.and_then(|l| c.items.iter().position(|i| i.label == l)).unwrap_or(0);
        self.replace = c.replace;
        self.items = c.items;
        self.selected = 0;
        self.scroll = 0;
        self.select(at);
        true
    }

    /// Move by `delta` rows: single steps wrap around, pages stop at the ends.
    pub fn move_by(&mut self, delta: isize) {
        let n = self.items.len() as isize;
        if n == 0 {
            return;
        }
        let cur = self.selected as isize;
        let to = if delta.abs() == 1 { (cur + delta).rem_euclid(n) } else { (cur + delta).clamp(0, n - 1) };
        self.select(to as usize);
    }

    /// Select row `i`, scrolling it into view.
    pub fn select(&mut self, i: usize) {
        self.selected = i.min(self.items.len().saturating_sub(1));
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + VISIBLE {
            self.scroll = self.selected + 1 - VISIBLE;
        }
    }

    /// The rows shown.
    pub fn visible(&self) -> Range<usize> {
        self.scroll..(self.scroll + VISIBLE).min(self.items.len())
    }

    /// While a fresh answer is computed: keep the items that still match what is typed (`prefix`); false when none
    /// do (the popup closes).
    pub fn narrow(&mut self, prefix: &str) -> bool {
        let label = self.items.get(self.selected).map(|i| i.label.clone());
        self.items.retain(|i| matches_prefix(&i.label, prefix));
        let at = label.and_then(|l| self.items.iter().position(|i| i.label == l)).unwrap_or(0);
        self.scroll = 0;
        self.select(at);
        !self.items.is_empty()
    }
}

/// Whether `label` contains `prefix`, case-insensitively.
pub fn matches_prefix(label: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let (l, p) = (label.to_lowercase(), prefix.to_lowercase());
    l.contains(&p)
}

/// The bytes of `label` to mark for `prefix` (case-insensitive): where it first occurs.
pub fn match_range(label: &str, prefix: &str) -> Option<Range<usize>> {
    if prefix.is_empty() {
        return None;
    }
    let p: Vec<char> = prefix.chars().collect();
    let chars: Vec<(usize, char)> = label.char_indices().collect();
    (0..chars.len()).find_map(|s| {
        let ok = chars.len() - s >= p.len() && p.iter().enumerate().all(|(k, c)| chars[s + k].1.to_lowercase().eq(c.to_lowercase()));
        ok.then(|| chars[s].0..chars.get(s + p.len()).map_or(label.len(), |c| c.0))
    })
}

/// The icon of a kind: a glyph and its colour (VS Code's symbol colours).
fn glyph(kind: ItemKind) -> (&'static str, u32) {
    match kind {
        ItemKind::Keyword => ("K", 0x569cd6),
        ItemKind::Schema => ("S", 0xd7ba7d),
        ItemKind::Table => ("T", 0x4ec9b0),
        ItemKind::View => ("V", 0x569cd6),
        ItemKind::Column => ("C", 0x75beff),
        ItemKind::Function => ("ƒ", 0xb180d7),
        ItemKind::Variable => ("a", 0x75beff),
        ItemKind::Reference => ("⋈", 0xee9d28),
        ItemKind::Snippet => ("{}", 0xc5c5c5),
    }
}

const ROW_H: f32 = 22.;
const WIDTH: f32 = 380.;

impl CodeEditor {
    /// The popup, anchored at the start of the word being completed (above it when there's no room below).
    pub(super) fn render_popup(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let fr = self.frame;
        if self.popup.is_none() || fr.line_height <= 0. || !self.focus.is_focused(window) {
            return None;
        }
        let start = self.popup.as_ref()?.replace.start.min(self.ed.buffer().len());
        let (row, col) = self.row_col(start);
        let popup = self.popup.as_ref()?;
        let buf = self.ed.buffer();
        let scroll_col = if self.map.wrap_width().is_some() { 0. } else { self.scroll_col };
        let x = fr.text.left() + gpui_kit::px(super::layout::col_x(col, scroll_col, fr.cell)) - crate::ui::px(22.);
        let top = fr.text.top() + gpui_kit::px(super::layout::row_y(row, self.scroll_row, fr.line_height));
        let rows = popup.visible().len();
        let height = crate::ui::px(ROW_H * rows as f32 + 2.);
        let below = top + gpui_kit::px(fr.line_height);
        let room_below = window.viewport_size().height - below;
        let (pos, corner) = if room_below >= height || top < height { (point(x, below), Anchor::TopLeft) } else { (point(x, top), Anchor::BottomLeft) };
        let prefix: String = {
            let head = self.ed.selections().primary().head;
            if head >= start && head - start <= 256 { buf.slice(start..head) } else { String::new() }
        };
        let font = crate::theme::fonts().editor;
        let fs = (self.font_size - 1.).max(9.);
        let list: Vec<AnyElement> = popup
            .visible()
            .map(|i| {
                let item = &popup.items[i];
                let selected = i == popup.selected;
                let (g, color) = glyph(item.kind);
                let marks: Vec<(Range<usize>, HighlightStyle)> = match_range(&item.label, &prefix)
                    .map(|r| (r, HighlightStyle { color: Some(rgb(0x2aaaff).into()), font_weight: Some(FontWeight::BOLD), ..Default::default() }))
                    .into_iter()
                    .collect();
                div()
                    .id(("code-completion", i))
                    .h(crate::ui::px(ROW_H))
                    .px(crate::ui::px(6.))
                    .flex()
                    .items_center()
                    .gap(crate::ui::px(6.))
                    .when(selected, |d| d.bg(rgba(0x04395eff)).text_color(rgb(0xffffff)))
                    .when(!selected, |d| d.hover(|d| d.bg(rgba(0x2a2d2eff))))
                    .child(
                        div()
                            .w(crate::ui::px(16.))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .text_size(crate::ui::px(fs - 1.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(color))
                            .child(g),
                    )
                    .child(div().flex_none().max_w(relative(0.6)).truncate().child(StyledText::new(item.label.clone()).with_highlights(marks)))
                    .child(div().flex_1().min_w_0().truncate().text_right().text_size(crate::ui::px(fs - 1.)).text_color(rgb(0x8b8b8b)).children(item.detail.clone()))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(p) = this.popup.as_mut() {
                            p.select(i);
                        }
                        this.accept_completion(cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let body = div()
            .id("code-completion-popup")
            .occlude()
            .w(crate::ui::px(WIDTH))
            .py(crate::ui::px(1.))
            .bg(rgb(0x252526))
            .border_1()
            .border_color(rgb(0x454545))
            .rounded(crate::ui::px(3.))
            .shadow_lg()
            .font_family(font)
            .text_size(crate::ui::px(fs))
            .text_color(rgb(0xcccccc))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let dy = f32::from(ev.delta.pixel_delta(gpui_kit::px(ROW_H)).y);
                if let Some(p) = this.popup.as_mut() {
                    let max = p.items.len().saturating_sub(VISIBLE);
                    let steps = (dy.abs() / ROW_H).ceil().max(1.) as usize;
                    p.scroll = if dy > 0. { p.scroll.saturating_sub(steps) } else { (p.scroll + steps).min(max) };
                    cx.notify();
                }
            }))
            .children(list);
        Some(deferred(anchored().position(pos).anchor(corner).snap_to_window_with_margin(crate::ui::px(4.)).child(body)).with_priority(2).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{Completions, Item, ItemKind, Popup, VISIBLE, match_range, matches_prefix};

    fn items(labels: &[&str]) -> Vec<Item> {
        labels.iter().map(|l| Item { label: (*l).into(), kind: ItemKind::Table, detail: None, insert: (*l).into() }).collect()
    }

    fn popup(n: usize) -> Popup {
        let labels: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        Popup::new(Completions { replace: 0..1, items: items(&refs) }).unwrap()
    }

    #[test]
    fn no_items_no_popup() {
        assert!(Popup::new(Completions::default()).is_none());
    }

    #[test]
    fn arrows_wrap_pages_stop_and_the_selection_stays_visible() {
        let mut p = popup(25);
        p.move_by(-1);
        assert_eq!((p.selected, p.visible()), (24, 15..25), "up from the top wraps to the end");
        p.move_by(1);
        assert_eq!((p.selected, p.visible()), (0, 0..VISIBLE), "and down wraps back");
        p.move_by(VISIBLE as isize);
        assert_eq!((p.selected, p.visible()), (10, 1..11));
        p.move_by(100);
        assert_eq!(p.selected, 24, "a page stops at the end");
        p.move_by(-100);
        assert_eq!((p.selected, p.scroll), (0, 0));
        let mut short = popup(3);
        assert_eq!(short.visible(), 0..3);
        short.move_by(1);
        short.move_by(1);
        short.move_by(1);
        assert_eq!(short.selected, 0);
    }

    #[test]
    fn narrowing_keeps_matches_and_the_selected_label() {
        let mut p = Popup::new(Completions { replace: 5..6, items: items(&["orders", "order_items", "users", "ORDINAL"]) }).unwrap();
        p.select(1);
        assert!(p.narrow("ord"));
        assert_eq!(p.items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["orders", "order_items", "ORDINAL"]);
        assert_eq!(p.items[p.selected].label, "order_items");
        assert!(!p.narrow("zz"), "nothing left: the popup closes");
    }

    #[test]
    fn a_fresh_answer_keeps_the_selected_label() {
        let mut p = Popup::new(Completions { replace: 0..1, items: items(&["a", "b", "c"]) }).unwrap();
        p.select(2);
        assert!(p.update(Completions { replace: 0..2, items: items(&["c", "cc"]) }));
        assert_eq!((p.selected, p.replace.clone()), (0, 0..2));
        assert!(!p.update(Completions::default()), "an empty answer closes it");
    }

    #[test]
    fn matching_marks_the_typed_part() {
        assert!(matches_prefix("users", "") && matches_prefix("Users", "us") && matches_prefix("app_users", "USE"));
        assert!(!matches_prefix("orders", "us"));
        assert_eq!(match_range("app_users", "USE"), Some(4..7));
        assert_eq!(match_range("Київ", "ки"), Some(0..4));
        assert_eq!(match_range("x", ""), None);
    }
}
