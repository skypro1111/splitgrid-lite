//! The find widget (⌘F, ⌥⌘F replace): an overlay at the editor's top-right with the query, the Aa / ab| / .*
//! toggles, "n of m" (a capped count, computed off the UI thread and cancelled when the text or the query
//! changes), previous / next, and the replace row. Matches in view are drawn by the element.

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use sg_editor::find::{self, MATCH_CAP};
use sg_editor::{CancelToken, Query, Searcher, Selection, Selections};

use crate::theme::*;
use crate::ui::px;

use super::CodeEditor;

/// Documents up to this size search next / previous on the UI thread; larger ones in the background.
const SYNC_FIND: usize = 4 * 1024 * 1024;

pub(crate) struct FindBar {
    pub query: Entity<InputState>,
    pub replace: Entity<InputState>,
    pub show_replace: bool,
    /// Aa, ab|, .*
    pub opts: [bool; 3],
    searcher: Option<Result<Searcher, String>>,
    /// Every match (capped) of the buffer version, for "n of m".
    matches: Option<(u64, Vec<Range<usize>>)>,
    cancel: CancelToken,
    _count: Option<Task<()>>,
    _step: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl FindBar {
    /// The compiled query when it can match.
    pub fn searcher(&self) -> Option<&Searcher> {
        self.searcher.as_ref()?.as_ref().ok().filter(|s| !s.is_empty())
    }

    pub fn text_changed(&mut self) {
        self.cancel.cancel();
    }

    fn rebuild(&mut self, cx: &App) {
        let pattern = self.query.read(cx).value().to_string();
        let q = Query { pattern, case_sensitive: self.opts[0], whole_word: self.opts[1], regex: self.opts[2] };
        self.searcher = Some(Searcher::new(&q).map_err(|e| e.to_string()));
        self.matches = None;
    }
}

/// "3 of 12", "1 of 20000+", "? of 5", "No results".
pub fn count_label(matches: &[Range<usize>], current: &Range<usize>) -> String {
    if matches.is_empty() {
        return "No results".into();
    }
    let total = if matches.len() >= MATCH_CAP { format!("{MATCH_CAP}+") } else { matches.len().to_string() };
    match matches.binary_search_by(|m| m.start.cmp(&current.start).then(m.end.cmp(&current.end))) {
        Ok(i) => format!("{} of {total}", i + 1),
        Err(_) => format!("? of {total}"),
    }
}

impl CodeEditor {
    /// The query seeded from the selection (one line) or the word at the caret.
    fn seed_query(&self) -> Option<String> {
        let buf = self.ed.buffer();
        let p = self.ed.selections().primary();
        let r = if p.is_empty() { buf.word_at(p.head)? } else { p.range() };
        let text = buf.slice(r);
        (!text.contains('\n') && !text.is_empty() && text.len() <= 200).then_some(text)
    }

    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let seed = self.seed_query();
        if self.find.is_none() {
            let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
            let repl = cx.new(|cx| InputState::new(window, cx).placeholder("Replace"));
            let subs = vec![
                cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, window, cx| match ev {
                    InputEvent::Change => {
                        if let Some(f) = this.find.as_mut() {
                            f.rebuild(cx);
                        }
                        this.find_from_selection_start(cx);
                        this.refresh_find(cx);
                    }
                    InputEvent::PressEnter { .. } => this.find_step(!window.modifiers().shift, cx),
                    _ => {}
                }),
                cx.subscribe_in(&repl, window, |this, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        if window.modifiers().alt || window.modifiers().platform {
                            this.replace_all(cx);
                        } else {
                            this.replace_one(cx);
                        }
                    }
                }),
            ];
            self.find = Some(FindBar {
                query,
                replace: repl,
                show_replace: replace,
                opts: [false, false, false],
                searcher: None,
                matches: None,
                cancel: CancelToken::new(),
                _count: None,
                _step: None,
                _subs: subs,
            });
        }
        let f = self.find.as_mut().unwrap();
        f.show_replace = replace || f.show_replace;
        let query = f.query.clone();
        if let Some(seed) = seed {
            query.update(cx, |i, cx| i.set_value(seed, window, cx));
        }
        if let Some(f) = self.find.as_mut() {
            f.rebuild(cx);
        }
        query.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.refresh_find(cx);
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.find.take() {
            f.cancel.cancel();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_find_option(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            self.open_find(false, window, cx);
        }
        if let Some(f) = self.find.as_mut() {
            f.opts[i] = !f.opts[i];
            f.rebuild(cx);
        }
        self.refresh_find(cx);
        cx.notify();
    }

    /// While typing a query, the match at or after the selection's start is selected.
    fn find_from_selection_start(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.find.as_ref().and_then(|f| f.searcher()).cloned() else { return };
        if self.ed.buffer().len() > SYNC_FIND {
            return;
        }
        let from = self.ed.selections().primary().start();
        if let Some(r) = find::find_next(self.ed.rope(), &s, from, &CancelToken::new()) {
            let out = self.ed.set_selections(Selections::single(Selection::new(r.start, r.end)));
            self.apply(out, cx);
        }
    }

    /// Counts the matches off the UI thread (debounced, cancelled by the next change).
    pub(super) fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_mut() else { return };
        f.cancel.cancel();
        let cancel = CancelToken::new();
        f.cancel = cancel.clone();
        let Some(s) = f.searcher().cloned() else {
            f.matches = None;
            f._count = None;
            return;
        };
        let rope = self.ed.rope().clone();
        let version = self.ed.version();
        let delay = if rope.len() > SYNC_FIND { 250 } else { 60 };
        f._count = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            if cancel.is_cancelled() {
                return;
            }
            let found = cx.background_executor().spawn(async move { find::find_all(&rope, &s, MATCH_CAP, &cancel) }).await;
            let Some(found) = found else { return };
            let _ = this.update(cx, |this, cx| {
                if this.ed.version() == version
                    && let Some(f) = this.find.as_mut()
                {
                    f.matches = Some((version, found));
                    cx.notify();
                }
            });
        }));
    }

    /// ⌘G / ⇧⌘G / Enter / ⇧Enter: selects the next or previous match (wrapping).
    pub(super) fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        let Some(s) = self.find.as_ref().and_then(|f| f.searcher()).cloned() else { return };
        if self.ed.buffer().len() <= SYNC_FIND {
            let cancel = CancelToken::new();
            let out = if forward { self.ed.find_next(&s, &cancel) } else { self.ed.find_prev(&s, &cancel) };
            self.apply(out, cx);
            return;
        }
        let rope = self.ed.rope().clone();
        let version = self.ed.version();
        let p = self.ed.selections().primary();
        let from = if forward { p.end() } else { p.start() };
        let cancel = CancelToken::new();
        let f = self.find.as_mut().unwrap();
        f._step = Some(cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { if forward { find::find_next(&rope, &s, from, &cancel) } else { find::find_prev(&rope, &s, from, &cancel) } })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(r) = r
                    && this.ed.version() == version
                {
                    this.select(Selections::single(Selection::new(r.start, r.end)), cx);
                }
            });
        }));
    }

    fn replace_one(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_ref() else { return };
        let Some(s) = f.searcher().cloned() else { return };
        let repl = f.replace.read(cx).value().to_string();
        let out = self.ed.replace_current(&s, &repl, &CancelToken::new());
        self.apply(out, cx);
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(f) = self.find.as_ref() else { return };
        let Some(s) = f.searcher().cloned() else { return };
        let repl = f.replace.read(cx).value().to_string();
        if let Some(out) = self.ed.replace_all(&s, &repl, &CancelToken::new()) {
            self.apply(out, cx);
        }
    }

    pub(super) fn render_find(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let f = self.find.as_ref().unwrap();
        let label = match (&f.searcher, &f.matches) {
            (Some(Err(e)), _) => e.lines().last().unwrap_or("Invalid").trim().to_string(),
            (_, Some((v, m))) if *v == self.ed.version() => count_label(m, &self.ed.selections().primary().range()),
            (Some(Ok(s)), _) if !s.is_empty() => "…".into(),
            _ => "No results".into(),
        };
        let error = matches!(f.searcher, Some(Err(_)));
        let toggle = |id: &'static str, text: &'static str, on: bool, i: usize, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(4.))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .text_size(px(11.))
                .cursor_pointer()
                .when(on, |d| d.bg(hexa(0x228df2, 0.35)).text_color(TEXT_PRIMARY))
                .when(!on, |d| d.text_color(TEXT_MUTED).hover(|d| d.bg(bg_hover())))
                .child(text)
                .on_click(cx.listener(move |this, _, window, cx| this.toggle_find_option(i, window, cx)))
        };
        let button = |id: &'static str, text: &'static str, cx: &mut Context<Self>, f: fn(&mut CodeEditor, &mut Window, &mut Context<CodeEditor>)| {
            div()
                .id(id)
                .px(px(5.))
                .h(px(20.))
                .flex()
                .items_center()
                .rounded(px(3.))
                .text_size(px(12.))
                .text_color(TEXT_MUTED)
                .cursor_pointer()
                .hover(|d| d.bg(bg_hover()).text_color(TEXT_PRIMARY))
                .child(text)
                .on_click(cx.listener(move |this, _, window, cx| f(this, window, cx)))
        };
        let show_replace = f.show_replace;
        div()
            .id("code-find")
            .key_context("CodeFind")
            .absolute()
            .top(px(0.))
            .right(px(110.))
            .w(px(380.))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(5.))
            .bg(bg_surface())
            .border_1()
            .border_color(border())
            .rounded_b(px(4.))
            .shadow_md()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(button("find-expand", if show_replace { "⌄" } else { "›" }, cx, |this, window, cx| {
                        if let Some(f) = this.find.as_mut() {
                            f.show_replace = !f.show_replace;
                        }
                        let _ = window;
                        cx.notify();
                    }))
                    .child(div().flex_1().min_w_0().h(px(22.)).px(px(4.)).bg(editor_bg()).rounded(px(3.)).child(Input::new(&f.query).appearance(false).xsmall()))
                    .child(toggle("find-case", "Aa", f.opts[0], 0, cx))
                    .child(toggle("find-word", "ab|", f.opts[1], 1, cx))
                    .child(toggle("find-regex", ".*", f.opts[2], 2, cx))
                    .child(div().w(px(72.)).text_size(px(11.)).text_color(if error { ACCENT_RED } else { TEXT_MUTED }).truncate().child(label))
                    .child(button("find-prev", "↑", cx, |this, _, cx| this.find_step(false, cx)))
                    .child(button("find-next", "↓", cx, |this, _, cx| this.find_step(true, cx)))
                    .child(button("find-close", "×", cx, |this, window, cx| this.close_find(window, cx))),
            )
            .when(show_replace, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .pl(px(18.))
                        .child(div().flex_1().min_w_0().h(px(22.)).px(px(4.)).bg(editor_bg()).rounded(px(3.)).child(Input::new(&f.replace).appearance(false).xsmall()))
                        .child(button("find-replace", "Replace", cx, |this, _, cx| this.replace_one(cx)))
                        .child(button("find-replace-all", "All", cx, |this, _, cx| this.replace_all(cx))),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{MATCH_CAP, Range, count_label};

    #[test]
    fn the_count_label_finds_the_current_match() {
        let m = vec![0..2, 5..7, 9..11];
        assert_eq!(count_label(&m, &(5..7)), "2 of 3");
        assert_eq!(count_label(&m, &(6..6)), "? of 3");
        assert_eq!(count_label(&[], &(0..0)), "No results");
        let many: Vec<Range<usize>> = (0..MATCH_CAP).map(|i| i * 2..i * 2 + 1).collect();
        assert_eq!(count_label(&many, &(0..1)), format!("1 of {MATCH_CAP}+"));
    }
}
