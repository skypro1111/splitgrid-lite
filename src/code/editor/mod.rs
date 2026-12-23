//! The Code pane's text editor view: a GPUI entity ([`CodeEditor`]) over the `sg-editor` model, drawn by its own
//! element (`element.rs`). The model does the editing; this view maps keys, the mouse and IME to it, keeps the
//! display map, highlighter, fold ranges and find results in step with its edits, and draws only what is
//! visible.
//!
//! Every change to the text goes through [`CodeEditor::apply`], so the display map, the highlighter, folds,
//! caches and the owner all hear of it the same way.

pub mod completion;
mod element;
mod find;
mod highlight;
mod input;
pub mod keymap;
pub mod layout;
mod mouse;
pub mod row_text;

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::*;
use serde::Deserialize;
use sg_editor::{Buffer, CancelToken, Command, DisplayMap, Editor, LineLayout, Outcome, Selection, Selections, Settings};

use self::find::FindBar;
use self::highlight::Highlight;
use self::keymap::Key;
use self::layout::Gutter;
use self::row_text::{LONG_ROW, LongLine};

/// One key of the editor's keymap ([`keymap::KEYMAP`]).
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = code_editor, no_json)]
pub struct RunKey {
    pub key: Key,
}

actions!(code_editor, [CloseFind, ToggleCase, ToggleWord, ToggleRegex]);

/// `SPLITGRID_DEBUG_CODE_PERF=1` prints each frame's layout time and each edit's apply time to stderr.
pub(super) fn perf_debug() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("SPLITGRID_DEBUG_CODE_PERF").is_ok_and(|v| v == "1"));
    *ON
}

/// The key context of the text area (the find widget's inputs are outside it).
pub const CONTEXT: &str = "CodeEditor";

pub fn bind_keys(cx: &mut App) {
    let mut bindings: Vec<KeyBinding> = keymap::KEYMAP.iter().map(|&(ks, key)| KeyBinding::new(ks, RunKey { key }, Some(CONTEXT))).collect();
    // The find widget: its own keys, and the editor's find keys while typing a query.
    for (ks, key) in [("cmd-g", Key::FindNext), ("cmd-shift-g", Key::FindPrev), ("cmd-f", Key::Find), ("alt-cmd-f", Key::Replace)] {
        bindings.push(KeyBinding::new(ks, RunKey { key }, Some("CodeFind")));
    }
    bindings.push(KeyBinding::new("escape", CloseFind, Some("CodeFind")));
    for ctx in [CONTEXT, "CodeFind"] {
        bindings.push(KeyBinding::new("alt-cmd-c", ToggleCase, Some(ctx)));
        bindings.push(KeyBinding::new("alt-cmd-w", ToggleWord, Some(ctx)));
        bindings.push(KeyBinding::new("alt-cmd-r", ToggleRegex, Some(ctx)));
    }
    cx.bind_keys(bindings);
}

/// What the owner hears.
pub enum EditorEvent {
    /// The text changed.
    Edited,
    /// The selections moved.
    Cursor,
}

impl EventEmitter<EditorEvent> for CodeEditor {}

/// How a file opens (the pane's large-file rules decide).
pub struct Options {
    pub language: String,
    pub wrap: bool,
    /// No highlighter (huge files).
    pub plain: bool,
    pub read_only: bool,
    /// Already parsed (off the UI thread); else the editor parses in the background.
    pub highlighter: Option<SyntaxHighlighter>,
    /// The widest line's length in bytes, until the real width is measured.
    pub widest_hint: usize,
}

/// The last frame's geometry, for the mouse, IME and scrolling (in window pixels).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Frame {
    pub bounds: Bounds<Pixels>,
    /// The text area (clipped), left of the minimap.
    pub text: Bounds<Pixels>,
    pub gutter: Bounds<Pixels>,
    pub minimap: Option<Bounds<Pixels>>,
    pub scrollbar: Bounds<Pixels>,
    pub line_height: f32,
    pub cell: f32,
    pub gutter_info: Option<Gutter>,
    /// Rows and columns that fit.
    pub rows: f64,
    pub cols: f64,
}

/// A mouse drag in progress.
#[derive(Clone, Debug)]
pub(super) enum Drag {
    /// Text selection by char (1), word (2) or line (3); `origin` is the range first selected; `added` keeps the
    /// other cursors (⌥-click).
    Select { origin: Range<usize>, unit: u8, keep: Option<Selections>, last: Point<Pixels> },
    /// ⌥-drag: a box from (line, column).
    Column { from: (usize, usize), last: Point<Pixels> },
    /// Line selection from the gutter, from this line.
    Gutter { line: usize, last: Point<Pixels> },
    /// The scrollbar thumb, grabbed `grab` px below its top.
    Scrollbar { grab: f32 },
    Minimap,
}

pub struct CodeEditor {
    pub(super) ed: Editor,
    pub(super) map: DisplayMap,
    pub(super) focus: FocusHandle,
    pub(super) font_size: f32,
    wrap_allowed: bool,
    pub(super) plain: bool,
    pub(super) hl: Option<Highlight>,
    _hl_task: Option<Task<()>>,
    pub(super) scroll_row: f64,
    pub(super) scroll_col: f64,
    pub(super) widest: usize,
    widest_cancel: CancelToken,
    _widest_task: Option<Task<()>>,
    fold_cancel: CancelToken,
    _fold_task: Option<Task<()>>,
    /// Column indexes of long lines for the current buffer version.
    long_lines: HashMap<usize, Rc<LongLine>>,
    long_version: u64,
    pub(super) frame: Frame,
    pub(super) blink_on: bool,
    blink_epoch: usize,
    _blink: Option<Task<()>>,
    pub(super) drag: Option<Drag>,
    _autoscroll: Option<Task<()>>,
    /// The pointer is over the gutter (fold chevrons show).
    pub(super) gutter_hover: bool,
    pub(super) find: Option<FindBar>,
    /// Scroll the primary cursor into view on the next frame (when the frame's size is known).
    reveal: bool,
    pub(super) element_cache: element::Cache,
    /// The caret the IME panel was last told about.
    pub(super) ime_anchor: Option<Option<Bounds<Pixels>>>,
    /// Completion: the provider (none: no popup), the open popup and the request being computed.
    completion: Option<Rc<dyn completion::Provider>>,
    pub(super) popup: Option<completion::Popup>,
    _complete_task: Option<Task<()>>,
    /// The minimap shows (when the editor is wide enough).
    pub(super) minimap: bool,
    /// Background marks over text ranges (the owner's, e.g. a statement being run); cleared by an edit.
    pub(super) marks: Vec<(Range<usize>, Hsla)>,
    _subs: Vec<Subscription>,
}

impl CodeEditor {
    pub fn new(buffer: Buffer, opts: Options, font_size: f32, window: &mut Window, cx: &mut Context<Self>) -> CodeEditor {
        let mut settings = Settings::for_language(&opts.language);
        if let Some(ind) = sg_editor::detect_indentation(buffer.rope()) {
            settings = settings.with_indentation(ind);
        }
        let tab = settings.tab_size;
        let map = DisplayMap::new(&buffer, tab);
        let mut ed = Editor::from_buffer(buffer, settings);
        ed.set_read_only(opts.read_only);
        let focus = cx.focus_handle();
        let subs = vec![
            cx.on_focus(&focus, window, |this, _, cx| this.restart_blink(cx)),
            cx.on_blur(&focus, window, |this, _, cx| {
                this._blink = None;
                this.blink_on = false;
                this.close_completion();
                cx.notify();
            }),
        ];
        let mut this = CodeEditor {
            ed,
            map,
            focus,
            font_size,
            wrap_allowed: opts.wrap,
            plain: opts.plain,
            hl: None,
            _hl_task: None,
            scroll_row: 0.,
            scroll_col: 0.,
            widest: opts.widest_hint,
            widest_cancel: CancelToken::new(),
            _widest_task: None,
            fold_cancel: CancelToken::new(),
            _fold_task: None,
            long_lines: HashMap::new(),
            long_version: 0,
            frame: Frame::default(),
            blink_on: false,
            blink_epoch: 0,
            _blink: None,
            drag: None,
            _autoscroll: None,
            gutter_hover: false,
            find: None,
            reveal: false,
            element_cache: element::Cache::default(),
            ime_anchor: None,
            completion: None,
            popup: None,
            _complete_task: None,
            minimap: true,
            marks: Vec::new(),
            _subs: subs,
        };
        if !opts.plain && opts.language != "text" {
            match opts.highlighter {
                Some(h) => this.hl = Some(Highlight::new(&opts.language, h)),
                None => {
                    this.hl = Some(Highlight::new(&opts.language, SyntaxHighlighter::new(&opts.language)));
                    this.parse_in_background(cx);
                }
            }
        }
        this.measure_widest(cx);
        this.schedule_folds(Duration::ZERO, cx);
        this
    }

    // ── State for the owner ────────────────────────────────────────────────

    pub fn buffer(&self) -> &Buffer {
        self.ed.buffer()
    }

    pub fn is_dirty(&self) -> bool {
        self.ed.is_dirty()
    }

    /// Marks the text saved when it is still the saved `version` (edits made during an async save stay dirty).
    pub fn mark_saved(&mut self, version: u64, cx: &mut Context<Self>) {
        if self.ed.version() == version {
            self.ed.mark_saved();
            cx.notify();
        }
    }

    /// The primary cursor as (line, column) from zero; the column counts chars.
    pub fn cursor_position(&self) -> (usize, usize) {
        let buf = self.ed.buffer();
        let head = self.ed.selections().primary().head;
        (buf.line_of(head), buf.char_col(head))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        if self.font_size != size {
            self.font_size = size;
            self.element_cache.clear();
            cx.notify();
        }
    }

    /// The whole text (LF line breaks; offsets into it are the editor's byte offsets).
    pub fn text(&self) -> String {
        self.ed.buffer().to_string()
    }

    /// The primary selection as a byte range (empty at the caret).
    pub fn selected_range(&self) -> Range<usize> {
        self.ed.selections().primary().range()
    }

    /// The primary caret's byte offset.
    pub fn cursor(&self) -> usize {
        self.ed.selections().primary().head
    }

    /// Inserts `text` at the caret (replacing the selection), as one undoable edit.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.ed.is_read_only() {
            return;
        }
        self.close_completion();
        let out = self.ed.paste(text);
        self.apply(out, cx);
    }

    /// Completion from `provider` (typing and ctrl-space open its popup).
    pub fn set_completion_provider(&mut self, provider: Option<Rc<dyn completion::Provider>>) {
        self.completion = provider;
        self.popup = None;
    }

    /// Whether the minimap shows (on by default).
    pub fn set_minimap(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.minimap != on {
            self.minimap = on;
            cx.notify();
        }
    }

    /// Background marks over byte ranges (clamped to the text); an edit clears them.
    pub fn set_marks(&mut self, marks: Vec<(Range<usize>, Hsla)>, cx: &mut Context<Self>) {
        let len = self.ed.buffer().len();
        self.marks = marks.into_iter().map(|(r, c)| (r.start.min(len)..r.end.min(len), c)).filter(|(r, _)| !r.is_empty()).collect();
        cx.notify();
    }

    /// Replaces the text with what is on disk (no undo; it counts as saved).
    pub fn reload(&mut self, text: &str, cx: &mut Context<Self>) {
        let out = self.ed.reload(text);
        self.apply(out, cx);
    }

    /// Runs a model command (the pane's ⌘/ and ⌘⇧D).
    pub fn run(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let out = self.ed.handle(cmd, &self.map);
        self.apply(out, cx);
    }

    // ── Applying changes ───────────────────────────────────────────────────

    /// Brings everything in step with a model outcome: display rows, folds, highlighting, caches, the owner.
    pub(super) fn apply(&mut self, out: Outcome, cx: &mut Context<Self>) {
        let started = perf_debug().then(std::time::Instant::now);
        if out.text_changed() {
            self.map.apply_edits(self.ed.buffer(), &out.edits);
            self.map.set_folds(self.ed.folds());
            self.grow_widest(&out);
            let t_hl = std::time::Instant::now();
            if let Some(hl) = self.hl.as_mut()
                && hl.edit(&out.edits, self.ed.rope())
                && hl.pending.is_none()
            {
                self.parse_in_background(cx);
            }
            if perf_debug() {
                eprintln!("code-editor: highlight {:?}", t_hl.elapsed());
            }
            self.schedule_folds(Duration::from_millis(400), cx);
            if let Some(f) = self.find.as_mut() {
                f.text_changed();
            }
            self.refresh_find(cx);
            self.marks.clear();
            cx.emit(EditorEvent::Edited);
        } else if out.folds_changed {
            self.map.set_folds(self.ed.folds());
        }
        if out.selections_changed || out.text_changed() {
            cx.emit(EditorEvent::Cursor);
            self.restart_blink(cx);
        }
        if out.scroll_to_cursor {
            self.reveal = true;
            self.reveal_cursor();
        }
        if let Some(t) = started {
            eprintln!("code-editor: apply {} edits in {:?}", out.edits.len(), t.elapsed());
        }
        cx.notify();
    }

    /// Sets the selections (mouse).
    pub(super) fn select(&mut self, sels: Selections, cx: &mut Context<Self>) {
        self.close_completion();
        let out = self.ed.set_selections(sels);
        self.apply(out, cx);
    }

    /// Scrolls the primary cursor into view with the last frame's size.
    pub(super) fn reveal_cursor(&mut self) {
        let f = self.frame;
        if f.rows <= 0. {
            return;
        }
        let head = self.ed.selections().primary().head;
        let (row, col) = self.row_col(head);
        self.scroll_row = layout::reveal_row(self.scroll_row, row, f.rows.floor().max(1.), 2.);
        if self.map.wrap_width().is_none() {
            self.scroll_col = layout::reveal_col(self.scroll_col, col, f.cols.floor().max(1.), 4.);
        }
        self.clamp_scroll();
        self.reveal = false;
    }

    pub(super) fn clamp_scroll(&mut self) {
        self.scroll_row = self.scroll_row.clamp(0., layout::max_scroll_row(self.map.row_count()));
        let max_col = if self.map.wrap_width().is_some() { 0. } else { layout::max_scroll_col(self.widest, self.frame.cols) };
        self.scroll_col = self.scroll_col.clamp(0., max_col);
    }

    pub(super) fn scroll_by(&mut self, rows: f64, cols: f64, cx: &mut Context<Self>) {
        self.scroll_row += rows;
        if self.map.wrap_width().is_none() {
            self.scroll_col += cols;
        }
        self.clamp_scroll();
        cx.notify();
    }

    /// Called each frame by the element with the new geometry: re-wraps on a width change and runs a pending
    /// reveal.
    pub(super) fn set_frame(&mut self, frame: Frame) {
        let old = self.frame;
        self.frame = frame;
        if self.wrap_allowed {
            let cols = layout::columns_fit(f32::from(frame.text.size.width) - frame.cell, frame.cell);
            if self.map.wrap_width() != Some(cols) {
                // Keep the top line in place across the re-wrap.
                let (top_line, _) = self.map.row_to_line(self.scroll_row as usize);
                self.map.set_wrap(self.ed.buffer(), Some(cols), self.ed.settings.tab_size);
                self.scroll_row = self.map.line_to_row(top_line) as f64;
                self.element_cache.clear();
            }
        }
        if self.reveal || old.rows != frame.rows {
            if self.reveal {
                self.reveal_cursor();
            }
            self.clamp_scroll();
        }
    }

    // ── Rows and columns ───────────────────────────────────────────────────

    /// The long-line index of `line`, built once per buffer version.
    pub(super) fn long_line(&mut self, line: usize) -> Rc<LongLine> {
        let v = self.ed.version();
        if self.long_version != v {
            self.long_lines.clear();
            self.long_version = v;
        }
        let buf = self.ed.buffer();
        let tab = self.ed.settings.tab_size;
        self.long_lines.entry(line).or_insert_with(|| Rc::new(LongLine::build(&buf.line_text(line), buf.line_start(line), tab))).clone()
    }

    /// The display row and column of a buffer offset (long lines through their index).
    pub(super) fn row_col(&mut self, offset: usize) -> (usize, usize) {
        let buf = self.ed.buffer();
        let line = buf.line_of(offset);
        if self.map.wrap_width().is_none() && buf.line_len(line) > LONG_ROW && !self.map.is_line_hidden(line) {
            let row = self.map.line_to_row(line);
            let ll = self.long_line(line);
            let (b, c) = ll.cp_at_byte(offset - ll.start);
            let text = self.ed.buffer().slice(ll.start + b..offset);
            return (row, c + sg_editor::buffer::text_width(&text, c, self.ed.settings.tab_size));
        }
        self.map.row_col(buf, offset)
    }

    /// The buffer offset at display (row, column): the nearest boundary when `nearest`.
    pub(super) fn offset_at(&mut self, row: usize, col: usize, nearest: bool) -> usize {
        let (line, sub) = self.map.row_to_line(row);
        let buf = self.ed.buffer();
        let tab = self.ed.settings.tab_size;
        if self.map.wrap_width().is_none() {
            if buf.line_len(line) > LONG_ROW {
                let ll = self.long_line(line);
                let (b0, c0) = ll.cp_at_col(col);
                let b1 = ll.byte_after_col(col + 1);
                let seg = self.ed.buffer().slice(ll.start + b0..ll.start + b1);
                return ll.start + b0 + row_text::offset_at_col(&seg, c0, col, tab, nearest);
            }
            return if nearest { buf.offset_nearest_display_col(line, col, tab) } else { buf.offset_at_display_col(line, col, tab) };
        }
        if !nearest {
            return self.map.offset_at(buf, row, col);
        }
        let wrap = self.map.line_wrap(buf, line);
        let ls = buf.line_start(line);
        let r = wrap.row_range(sub, buf.line_len(line));
        let seg = buf.slice(ls + r.start..ls + r.end);
        let mut at = row_text::offset_at_col(&seg, wrap.start_col(sub), col, tab, true);
        // The end of a row that continues belongs to the next row.
        if at == seg.len() && sub + 1 < wrap.rows() && !seg.is_empty() {
            at = self.map.offset_at(buf, row, col) - ls - r.start;
        }
        ls + r.start + at
    }

    /// The text of a display row's columns `window`: (text from a grapheme boundary, its buffer offset, its
    /// display column). Long rows are cut through their line index; others are sliced whole.
    pub(super) fn row_segment(&mut self, row: &sg_editor::DisplayRow, window: Range<usize>) -> (String, usize, usize) {
        if row.range.len() > LONG_ROW && self.map.wrap_width().is_none() {
            let ll = self.long_line(row.line);
            let (bytes, c0) = ll.window_bytes(window);
            return (self.ed.buffer().slice(ll.start + bytes.start..ll.start + bytes.end), ll.start + bytes.start, c0);
        }
        (self.ed.buffer().slice(row.range.clone()), row.range.start, row.start_col)
    }

    // ── Keys ───────────────────────────────────────────────────────────────

    fn on_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let page = (self.frame.rows.floor() as usize).saturating_sub(1).max(1);
        if self.popup_key(key, cx) {
            return;
        }
        if self.ed.is_read_only() && keymap::edits_text(key) && key != Key::Copy {
            return;
        }
        // Backspace and Delete keep the popup and ask again; any other key closes it.
        if self.popup.is_some() {
            if matches!(key, Key::Backspace | Key::Delete) {
                if let Some(cmd) = keymap::command(key, page) {
                    self.run(cmd, cx);
                }
                self.request_completion(cx);
                return;
            }
            self.close_completion();
        }
        if key == Key::Complete {
            self.request_completion(cx);
            return;
        }
        if let Some(cmd) = keymap::command(key, page) {
            if matches!(cmd, Command::Move { movement: sg_editor::Movement::PageUp(_) | sg_editor::Movement::PageDown(_), .. }) {
                let up = matches!(cmd, Command::Move { movement: sg_editor::Movement::PageUp(_), .. });
                self.scroll_by(if up { -(page as f64) } else { page as f64 }, 0., cx);
            }
            self.run(cmd, cx);
            return;
        }
        match key {
            Key::Copy => cx.write_to_clipboard(ClipboardItem::new_string(self.ed.copy_text())),
            Key::Cut => {
                let out = self.ed.handle(Command::Cut, &self.map);
                if let Some(text) = out.clipboard.clone() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                self.apply(out, cx);
            }
            Key::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let out = self.ed.paste(&text);
                    self.apply(out, cx);
                }
            }
            Key::Escape => {
                if self.find.is_some() {
                    self.close_find(window, cx);
                } else {
                    self.run(Command::Collapse, cx);
                }
            }
            Key::Fold | Key::Unfold => {
                let line = self.ed.buffer().line_of(self.ed.selections().primary().head);
                if self.ed.folds().is_folded(line) == (key == Key::Unfold) {
                    self.run(Command::ToggleFold, cx);
                }
            }
            Key::Find => self.open_find(false, window, cx),
            Key::Replace => self.open_find(true, window, cx),
            Key::FindNext => self.find_step(true, cx),
            Key::FindPrev => self.find_step(false, cx),
            _ => {}
        }
    }

    // ── Completion ─────────────────────────────────────────────────────────

    /// The popup's own keys while it is open; whether the key was taken.
    fn popup_key(&mut self, key: Key, cx: &mut Context<Self>) -> bool {
        use keymap::Mv;
        let Some(p) = self.popup.as_mut() else { return false };
        match key {
            Key::Move(Mv::Up, false) => p.move_by(-1),
            Key::Move(Mv::Down, false) => p.move_by(1),
            Key::Move(Mv::PageUp, false) => p.move_by(-(completion::VISIBLE as isize)),
            Key::Move(Mv::PageDown, false) => p.move_by(completion::VISIBLE as isize),
            Key::Newline | Key::Tab => self.accept_completion(cx),
            Key::Escape => self.close_completion(),
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn close_completion(&mut self) {
        self.popup = None;
        self._complete_task = None;
    }

    /// After text was typed: open (or refresh) the popup after a trigger character, close it after another.
    pub(super) fn after_typing(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(provider) = self.completion.clone() else { return };
        let Some(last) = text.chars().last() else { return };
        if !provider.is_trigger(last) {
            self.close_completion();
            return;
        }
        // Narrow what is shown until the fresh answer comes.
        if let Some(p) = self.popup.as_mut() {
            let head = self.ed.selections().primary().head;
            let prefix = if head >= p.replace.start && head - p.replace.start <= 256 { self.ed.buffer().slice(p.replace.start..head) } else { String::new() };
            if !p.narrow(&prefix) {
                self.popup = None;
            }
        }
        self.request_completion(cx);
    }

    /// Ask the provider for the completions at the caret (in the background).
    fn request_completion(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.completion.clone() else { return };
        // One caret and no composition: completion inserts in one place.
        if self.ed.selections().len() > 1 || self.ed.marked_range().is_some() || self.ed.is_read_only() {
            self.close_completion();
            return;
        }
        let sel = self.ed.selections().primary();
        if !sel.is_empty() {
            self.close_completion();
            return;
        }
        let (offset, version) = (sel.head, self.ed.version());
        let job = provider.complete(self.ed.rope(), offset);
        self._complete_task = Some(cx.spawn(async move |this, cx| {
            let mut answer = cx.background_executor().spawn(async move { job() }).await;
            answer.items.truncate(completion::MAX_ITEMS);
            let _ = this.update(cx, |this, cx| {
                // Typed on meanwhile: the next request answers.
                if this.ed.version() != version || this.ed.selections().primary().head != offset {
                    return;
                }
                match this.popup.as_mut() {
                    Some(p) => {
                        if !p.update(answer) {
                            this.popup = None;
                        }
                    }
                    // (Closing the popup drops this task, so a closed one doesn't come back.)
                    None => this.popup = completion::Popup::new(answer),
                }
                cx.notify();
            });
        }));
    }

    /// Replace the word being completed with the selected item.
    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.popup.take() else { return };
        self._complete_task = None;
        let Some(item) = p.items.get(p.selected).cloned() else { return };
        let head = self.ed.selections().primary().head;
        let len = self.ed.buffer().len();
        let start = p.replace.start.min(head);
        let end = p.replace.end.clamp(head, len);
        let out = self.ed.set_selections(Selections::single(Selection::new(start, end)));
        self.apply(out, cx);
        let out = self.ed.paste(&item.insert);
        self.apply(out, cx);
    }

    // ── Caret blinking ─────────────────────────────────────────────────────

    /// Shows the caret and blinks again after a pause (typing keeps it steady).
    pub(super) fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_on = true;
        self.blink_epoch += 1;
        let epoch = self.blink_epoch;
        self._blink = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(600)).await;
            loop {
                let alive = this
                    .update(cx, |this, cx| {
                        if this.blink_epoch != epoch {
                            return false;
                        }
                        this.blink_on = !this.blink_on;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(530)).await;
            }
        }));
    }

    // ── Background work ────────────────────────────────────────────────────

    /// Parses the whole text off the UI thread and swaps the result in (edits made meanwhile are replayed).
    fn parse_in_background(&mut self, cx: &mut Context<Self>) {
        let Some(hl) = self.hl.as_mut() else { return };
        let version = self.ed.version();
        hl.start_background(version);
        let lang = hl.language.clone();
        let rope = self.ed.rope().clone();
        self._hl_task = Some(cx.spawn(async move |this, cx| {
            // Coalesce bursts of typing.
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let parsed = cx.background_executor().spawn(async move { highlight::parse(&lang, &rope) }).await;
            let _ = this.update(cx, |this, cx| {
                let rope = this.ed.rope().clone();
                let Some(hl) = this.hl.as_mut() else { return };
                if !hl.adopt(version, parsed, &rope) && hl.pending.is_none() {
                    this.parse_in_background(cx);
                }
                this.element_cache.clear();
                cx.notify();
            });
        }));
    }

    /// Recomputes the fold ranges after `delay` (cancelling a running computation).
    fn schedule_folds(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.fold_cancel.cancel();
        let cancel = CancelToken::new();
        self.fold_cancel = cancel.clone();
        let rope = self.ed.rope().clone();
        let version = self.ed.version();
        let tab = self.ed.settings.tab_size;
        let off_side = sg_editor::folding::is_off_side(&self.ed.settings.language);
        self._fold_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            if cancel.is_cancelled() {
                return;
            }
            let ranges = cx.background_executor().spawn(async move { sg_editor::compute_fold_ranges(&rope, version, tab, off_side, &cancel) }).await;
            let Some(ranges) = ranges else { return };
            let _ = this.update(cx, |this, cx| {
                if this.ed.set_fold_ranges(ranges) {
                    this.map.set_folds(this.ed.folds());
                }
                cx.notify();
            });
        }));
    }

    /// Measures the widest line off the UI thread (horizontal scrolling's extent).
    fn measure_widest(&mut self, cx: &mut Context<Self>) {
        self.widest_cancel.cancel();
        let cancel = CancelToken::new();
        self.widest_cancel = cancel.clone();
        let rope = self.ed.rope().clone();
        let tab = self.ed.settings.tab_size;
        self._widest_task = Some(cx.spawn(async move |this, cx| {
            let widest = cx
                .background_executor()
                .spawn(async move {
                    let buf = Buffer::from_rope(rope, sg_editor::LineEnding::Lf);
                    let mut widest = 0;
                    for line in 0..buf.line_count() {
                        if line % 4096 == 0 && cancel.is_cancelled() {
                            return None;
                        }
                        widest = widest.max(sg_editor::buffer::text_width(&buf.line_text(line), 0, tab));
                    }
                    Some(widest)
                })
                .await;
            if let Some(w) = widest {
                let _ = this.update(cx, |this, cx| {
                    this.widest = w;
                    cx.notify();
                });
            }
        }));
    }

    /// Widens the horizontal extent for edited lines (it shrinks on the next full measure).
    fn grow_widest(&mut self, out: &Outcome) {
        let buf = self.ed.buffer();
        let tab = self.ed.settings.tab_size;
        for e in &out.edits {
            let first = e.start_pos.row;
            let last = e.new_end_pos.row.min(buf.max_line());
            for line in first..=last.min(first + 1000) {
                let len = buf.line_len(line);
                let w = if len > LONG_ROW { len } else { sg_editor::buffer::text_width(&buf.line_text(line), 0, tab) };
                self.widest = self.widest.max(w);
            }
        }
    }

    /// Selections in the visible byte range (sorted by start), for drawing.
    pub(super) fn visible_selections(&self, range: Range<usize>) -> &[Selection] {
        let all = self.ed.selections().all();
        let start = all.partition_point(|s| s.end() < range.start);
        let end = all.partition_point(|s| s.start() <= range.end);
        &all[start..end.max(start)]
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find = self.find.as_ref().map(|_| self.render_find(window, cx));
        let popup = self.render_popup(window, cx);
        div()
            .size_full()
            .relative()
            .on_action(cx.listener(|this, a: &RunKey, window, cx| this.on_key(a.key, window, cx)))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| this.close_find(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleCase, window, cx| this.toggle_find_option(0, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleWord, window, cx| this.toggle_find_option(1, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleRegex, window, cx| this.toggle_find_option(2, window, cx)))
            .child(self.render_text_area(cx))
            .children(find)
            .children(popup)
    }
}
