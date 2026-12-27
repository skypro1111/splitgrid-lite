//! The terminal pane: paints the `Term` grid and turns input into PTY bytes.
//!
//! Each frame locks the `Term` once, copies the visible cells into rows of
//! (text, style runs, background spans), unlocks, and paints: background
//! rectangles, one shaped line per row with glyphs snapped to the cell grid
//! (`force_width`), then the cursor. gpui caches shaped lines across frames,
//! so rows that didn't change cost almost nothing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use futures::StreamExt;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
// Zoom-aware: scales with the whole-window UI zoom (crate::ui).
use crate::ui::px;

use super::colors;
use super::keys::{self, Mods};
use super::mouse::{self, Action, Button, CellPos, MouseMods};
use super::{GridSize, RemoteStatus, TermEvent, Terminal};

/// The terminal font, as Settings → Appearance names it (Menlo by default).
fn font_family() -> SharedString {
    crate::theme::fonts().terminal
}
/// SplitGrid's default terminal size before Settings → Appearance changes it; each pane can zoom (8–28).
pub const DEFAULT_FONT_SIZE: f32 = 13.;
pub const MIN_FONT_SIZE: f32 = 8.;
pub const MAX_FONT_SIZE: f32 = 28.;
/// How long a "paste saved password" offer stands.
const OFFER_TTL: std::time::Duration = std::time::Duration::from_secs(30);
/// xterm's `lineHeight: 1`: a row is the font's own height (ascent + descent), rounded up.
const PADDING: f32 = 0.;

/// What the pane's owner hears about.
pub enum TerminalEvent {
    /// The shell exited: the pane can close.
    Exited,
    /// The program set a new window title.
    TitleChanged,
    /// A remote shell's connection state changed.
    Remote(RemoteStatus),
    /// A command was typed at the prompt and submitted (crate::commands::capture).
    Command(String),
    /// A link was ⌘-clicked (super::links): crate::open_link previews or
    /// reveals it.
    OpenLink(super::links::Target),
}

impl EventEmitter<TerminalEvent> for TerminalView {}

/// A shell that is running, waiting for its view.
pub struct Spawned {
    terminal: Terminal,
    events: futures::channel::mpsc::UnboundedReceiver<TermEvent>,
}

pub struct TerminalView {
    terminal: Terminal,
    focus: FocusHandle,
    title: SharedString,
    exited: bool,
    /// Fractional scroll not yet worth a whole line.
    scroll_rem: f32,
    /// A remote shell's connection state (None for a local shell).
    remote: Option<RemoteStatus>,
    /// The connection's label and whether its offer is the sudo password,
    /// when it offers a saved password at prompts.
    offer: Option<(SharedString, bool)>,
    /// A password prompt is showing and the offer stands (since when).
    offer_since: Option<Instant>,
    /// Show the last frame's build+paint time in the corner (SPLITGRID_HUD=1).
    hud: bool,
    font_size: f32,
    /// Where the grid was painted last frame and with what cell size, for
    /// turning pointer positions into cells.
    layout: Rc<Cell<Option<Layout>>>,
    /// A left-button drag is extending the selection.
    selecting: bool,
    /// Last selection endpoint sent during drag, to avoid redundant repaints on sub-cell moves.
    last_sel_point: Option<(GridPoint, Side)>,
    /// The button a mouse-reporting program saw pressed, for drag/release reports.
    reported_button: Option<Button>,
    /// Last cell reported for mouse motion/drag, to avoid flooding the PTY on sub-cell moves.
    last_mouse_cell: Option<(usize, usize)>,
    /// Last grid point inspected for ⌘-hover links, to avoid re-snapshotting within the same cell.
    last_hover_cell: Option<GridPoint>,
    /// A layout tween is running: don't resize the terminal until it settles.
    resize_hold: bool,
    /// The Mac pane's own GPUI grid size, remembered while a remote viewer overrides the PTY size.
    mac_size: Option<GridSize>,
    /// Active remote viewer PTY size override (Fit phone mode); None uses `mac_size`.
    remote_size: Option<(u16, u16)>,
    /// The line being typed, for the sidebar's recent-command feed.
    capture: std::cell::RefCell<crate::commands::capture::LineCapture>,
    /// The link under the pointer while ⌘ is held: underlined, and the pointer is a hand.
    hover_link: Option<super::links::Link>,
    /// The folder relative paths are looked up from, and when it was asked for.
    link_cwd: RefCell<Option<(Instant, Option<String>)>>,
    /// Text links worked out off the main thread (super::links::Snapshot).
    lookup: LinkLookup,
}

/// What a text link lookup is for: the text around the pointer and the folder
/// relative paths start from.
type LookupKey = (super::links::Snapshot, Option<String>);

/// ⌘-hover and ⌘-click links in the text, which take the disk to tell from
/// words: looked up in the background, one at a time, so a stalled disk (a
/// network mount) holds one thread and never the window.
#[derive(Default)]
struct LinkLookup {
    /// The last answer (None: no link there).
    done: Option<(LookupKey, Option<super::links::Link>)>,
    /// The lookup running.
    running: Option<(LookupKey, Task<()>)>,
    /// The one to run when it ends: where the pointer is now.
    wanted: Option<LookupKey>,
    /// What the pointer is over, to show its link once known.
    hovering: Option<LookupKey>,
    /// A ⌘-click that came before its answer: opened when it arrives.
    open: Option<LookupKey>,
}

impl LinkLookup {
    /// The known answer for `key`: its own, or the last link's if `key` is
    /// another cell of the same text inside it (moving along a word asks nothing).
    fn known(&self, key: &LookupKey) -> Option<Option<super::links::Link>> {
        let ((snap, cwd), link) = self.done.as_ref()?;
        if snap == &key.0 && cwd == &key.1 {
            return Some(link.clone());
        }
        let same_text = snap.same_text(&key.0) && cwd == &key.1;
        link.as_ref().filter(|l| same_text && l.covers(key.0.point())).map(|l| Some(l.clone()))
    }
}

/// The grid's bounds on screen, cell size, and dimensions as of the last frame.
#[derive(Clone, Copy)]
struct Layout {
    bounds: Bounds<Pixels>,
    metrics: Metrics,
    cols: usize,
    rows: usize,
}

#[derive(Clone, Copy)]
struct Metrics {
    font_size: Pixels,
    cell_width: Pixels,
    line_height: Pixels,
}

struct Row {
    text: String,
    runs: Vec<TextRun>,
    /// (first column, columns, colour) of every cell run whose background isn't the default.
    bgs: Vec<(usize, usize, Hsla)>,
}

struct Frame {
    rows: Vec<Row>,
    /// (row, column, shape, colour).
    cursor: Option<(usize, usize, CursorShape, Hsla)>,
    metrics: Metrics,
    built_in: std::time::Duration,
}

impl TerminalView {
    /// Start the user's shell in `cwd` (home when None or missing). Spawning
    /// can fail, building the view can't: hand the result to [`Self::new`].
    /// A local shell; `env` is added to the inherited environment.
    pub fn spawn(cwd: Option<std::path::PathBuf>, env: std::collections::HashMap<String, String>) -> anyhow::Result<Spawned> {
        let initial = GridSize { cols: 80, rows: 24, cell_width: 8., cell_height: 17. };
        let (terminal, events) = Terminal::spawn(initial, cwd.filter(|p| p.is_dir()), env)?;
        Ok(Spawned { terminal, events })
    }

    /// A local shell for container `id`: its persistent session when it has
    /// one or the option is on (crate::ptyd), else an in-process PTY.
    pub fn spawn_local(id: &str, cwd: Option<std::path::PathBuf>, env: std::collections::HashMap<String, String>, meta: sg_ptyd::Meta) -> anyhow::Result<Spawned> {
        let cwd = cwd.filter(|p| p.is_dir());
        if let Some((terminal, events)) = crate::ptyd::open(id, cwd.clone(), env.clone(), meta) {
            return Ok(Spawned { terminal, events });
        }
        Self::spawn(cwd, env)
    }

    /// Attach container `id`'s already-running persistent session (crate::ptyd), if any; never spawns a shell.
    pub fn attach_persistent(id: &str) -> Option<Spawned> {
        let (terminal, events) = crate::ptyd::attach_existing(id)?;
        Some(Spawned { terminal, events })
    }

    /// The persistent session behind this pane, if it runs in one.
    pub fn daemon_session(&self) -> Option<&crate::ptyd::Session> {
        self.terminal.daemon_session()
    }

    /// Open an SSH shell; the view shows "connecting" until the server answers.
    pub fn connect_ssh(params: crate::ssh::SshParams, check: crate::ssh::HostKeyChecker) -> Spawned {
        let initial = GridSize { cols: 80, rows: 24, cell_width: 8., cell_height: 17. };
        let (terminal, events, ends) = Terminal::remote(initial);
        crate::ssh::start(params, check, ends);
        Spawned { terminal, events }
    }

    pub fn new(spawned: Spawned, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Spawned { terminal, mut events } = spawned;
        let terminal_is_remote = terminal.is_remote();

        // Drain the I/O thread's events. A burst of output sends many wakeups;
        // they collapse into one notify, and gpui renders at most once a frame.
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                while let Ok(ev) = events.try_recv() {
                    batch.push(ev);
                }
                let alive = this.update(cx, |this, cx| {
                    for ev in batch {
                        this.handle_event(ev, cx);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            terminal,
            focus: cx.focus_handle(),
            title: "shell".into(),
            exited: false,
            scroll_rem: 0.,
            hud: std::env::var_os("SPLITGRID_HUD").is_some(),
            font_size: crate::theme::fonts().terminal_size,
            layout: Rc::new(Cell::new(None)),
            remote: terminal_is_remote.then_some(RemoteStatus::Connecting),
            offer: None,
            offer_since: None,
            selecting: false,
            last_sel_point: None,
            reported_button: None,
            last_mouse_cell: None,
            last_hover_cell: None,
            resize_hold: false,
            mac_size: None,
            remote_size: None,
            capture: Default::default(),
            hover_link: None,
            link_cwd: RefCell::new(None),
            lookup: LinkLookup::default(),
        }
    }

    /// Keep the grid (and the shell's window size) as it is while the pane's
    /// bounds tween (layout_anim.rs); released, the next frame resizes once.
    pub fn set_resize_hold(&mut self, hold: bool) {
        self.resize_hold = hold;
    }

    /// Raw VT output tap for a remote (SSH) terminal.
    pub fn ssh_tap(&self) -> Option<std::sync::Arc<super::SshTap>> {
        self.terminal.ssh_tap()
    }

    /// Active terminal dimensions `(cols, rows)`.
    pub fn grid_dims(&self) -> (usize, usize) {
        self.terminal.grid_dims()
    }

    /// The Mac pane's own layout dimensions `(cols, rows)` (ignoring any remote phone override).
    pub fn mac_grid_dims(&self) -> (usize, usize) {
        self.mac_size.map(|g| (g.cols as usize, g.rows as usize)).unwrap_or_else(|| self.terminal.grid_dims())
    }

    /// Override the PTY dimensions for a remote viewer (`Some((cols, rows))`), or restore the Mac's own size (`None`).
    pub fn set_remote_size(&mut self, size: Option<(u16, u16)>, cx: &mut Context<Self>) {
        if self.remote_size == size {
            return;
        }
        self.remote_size = size;
        match size {
            Some((cols, rows)) => {
                let (cw, ch) = self.mac_size.map(|g| (g.cell_width, g.cell_height)).unwrap_or((8., 17.));
                self.terminal.resize(GridSize { cols: cols.max(10), rows: rows.max(4), cell_width: cw, cell_height: ch });
            }
            None => {
                if let Some(mac) = self.mac_size {
                    self.terminal.resize(mac);
                }
            }
        }
        cx.notify();
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// Zoom the pane (clamped to 8–28pt). The grid follows on the next frame.
    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        if size != self.font_size {
            self.font_size = size;
            cx.notify();
        }
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The job in the foreground (name, cwd).
    pub fn foreground(&self) -> Option<super::procinfo::Process> {
        self.terminal.foreground()
    }

    /// Type text into the terminal as a paste (bracketed when the program asked for it).
    pub fn paste_text(&self, text: &str) {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        let bytes = keys::paste(text, bracketed);
        self.keep_capture_in_step(&bytes);
        self.scroll_to_bottom();
        self.terminal.write(bytes);
    }

    pub fn set_password_offer(&mut self, label: SharedString, sudo: bool) {
        self.offer = Some((label, sudo));
    }

    fn dismiss_offer(&mut self, cx: &mut Context<Self>) {
        if self.offer_since.take().is_some() {
            cx.notify();
        }
    }

    /// Type `text` raw, as if from the keyboard, and let the command capture
    /// see it (the Commands / Prompts popovers).
    pub fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.note_user_input(text.as_bytes(), cx);
        self.scroll_to_bottom();
        self.terminal.write(text.as_bytes().to_vec());
    }

    /// Input the user typed: feed it to the command capture, with the visible
    /// prompt line (a password prompt there keeps the line out of the feed).
    fn note_user_input(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let line = prompt_line(&self.terminal.term.lock());
        let capture = self.capture.get_mut();
        capture.note_prompt_line(&line);
        for command in capture.feed_input(&String::from_utf8_lossy(bytes)) {
            cx.emit(TerminalEvent::Command(command));
        }
    }

    /// Text typed for the user (a todo's Run, an agent's `sg-terminal send`):
    /// the capture follows the line, but nothing it completes is recorded.
    fn keep_capture_in_step(&self, bytes: &[u8]) {
        let line = prompt_line(&self.terminal.term.lock());
        let mut capture = self.capture.borrow_mut();
        capture.note_prompt_line(&line);
        capture.feed_input(&String::from_utf8_lossy(bytes));
    }

    /// Write raw bytes (typed text, a key) as if from the keyboard.
    pub fn write_input(&self, bytes: Vec<u8>) {
        self.keep_capture_in_step(&bytes);
        self.scroll_to_bottom();
        self.terminal.write(bytes);
    }

    /// The last line submitted in this terminal (crate::commands::capture), if readable.
    pub fn last_submitted(&self) -> Option<String> {
        self.capture.borrow().last_submitted().map(str::to_owned)
    }

    /// The shell's pid; None for a remote shell.
    pub fn shell_pid(&self) -> Option<i32> {
        self.terminal.session_leader()
    }

    /// The grid's (columns, rows).
    pub fn grid_size(&self) -> (usize, usize) {
        let term = self.terminal.term.lock();
        (term.columns(), term.screen_lines())
    }

    /// The screen as it shows now, row by row (a collapsed pane's preview),
    /// with its width in columns; blank rows at the bottom are left out.
    pub fn screen_rows(&self) -> (usize, Vec<String>) {
        let term = self.terminal.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let mut rows: Vec<String> = (0..grid.screen_lines() as i32)
            .map(|line| {
                let row = &grid[Line(line)];
                let text: String = (0..cols).map(|c| &row[Column(c)]).filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER)).map(|cell| cell.c).collect();
                text.trim_end().to_owned()
            })
            .collect();
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
        (cols, rows)
    }

    /// Only the visible screen as text, one line per row (no scrollback): cheap enough to scrape a dialog from
    /// on every poll.
    pub fn screen_text(&self) -> String {
        self.screen_rows().1.join("\n")
    }

    /// The last `max_lines` logical lines of scrollback + screen, scanning
    /// backwards from the bottom so large scrollbacks aren't allocated whole.
    /// Returns `(output, line_count, truncated)`.
    pub fn text_tail(&self, max_lines: usize) -> (String, usize, bool) {
        let term = self.terminal.term.lock();
        let grid = term.grid();
        let cols = grid.columns();
        let top = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32 - 1;
        if bottom < top || cols == 0 {
            return (String::new(), 1, false);
        }

        let mut row_buf = String::with_capacity(cols);
        let read_row = |line_idx: i32, buf: &mut String| {
            buf.clear();
            let row = &grid[Line(line_idx)];
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                buf.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    buf.extend(zw.iter());
                }
            }
        };

        // Find the last non-empty logical line (mirrors `trim_end_matches('\n')`).
        let mut cursor = bottom;
        while cursor >= top {
            let wrapped = grid[Line(cursor)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
            if wrapped {
                break;
            }
            read_row(cursor, &mut row_buf);
            if !row_buf.trim_end().is_empty() {
                break;
            }
            cursor -= 1;
        }
        if cursor < top {
            return (String::new(), 1, false);
        }

        // Walk backwards assembling logical lines until we have `max_lines` (and detect truncation).
        let mut logical: Vec<String> = Vec::with_capacity(max_lines.min(512));
        let mut truncated = false;
        while cursor >= top {
            // Find the start row of this logical line (previous rows with WRAPLINE).
            let mut start = cursor;
            while start > top && grid[Line(start - 1)][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
                start -= 1;
            }
            if logical.len() >= max_lines {
                truncated = true;
                break;
            }
            let mut line_out = String::with_capacity(cols * ((cursor - start + 1) as usize));
            for r in start..=cursor {
                read_row(r, &mut row_buf);
                if r < cursor {
                    line_out.push_str(&row_buf);
                } else {
                    line_out.push_str(row_buf.trim_end());
                }
            }
            logical.push(line_out);
            cursor = start - 1;
        }
        drop(term);

        logical.reverse();
        let count = logical.len();
        (logical.join("\n"), count, truncated)
    }

    /// A remote shell's last reported state; None for a local one.
    pub fn remote_status(&self) -> Option<&RemoteStatus> {
        self.remote.as_ref()
    }

    fn handle_event(&mut self, ev: TermEvent, cx: &mut Context<Self>) {
        let ev = match ev {
            TermEvent::Term(e) => e,
            TermEvent::PasswordPrompt(visible) => {
                if visible && self.offer.is_some() {
                    self.offer_since = Some(Instant::now());
                    // The offer lapses after 30s, as in SplitGrid.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(OFFER_TTL).await;
                        let _ = this.update(cx, |this, cx| {
                            if this.offer_since.is_some_and(|t| t.elapsed() >= OFFER_TTL) {
                                this.dismiss_offer(cx);
                            }
                        });
                    })
                    .detach();
                } else {
                    self.offer_since = None;
                }
                cx.notify();
                return;
            }
            TermEvent::Remote(status) => {
                let clean_exit = status == RemoteStatus::Closed { clean: true };
                self.remote = Some(status.clone());
                cx.emit(TerminalEvent::Remote(status));
                if clean_exit && !self.exited {
                    self.exited = true;
                    cx.emit(TerminalEvent::Exited);
                }
                return;
            }
        };
        match ev {
            Event::Title(t) => {
                if self.title.as_ref() != t.as_str() {
                    self.title = t.into();
                    cx.emit(TerminalEvent::TitleChanged);
                }
            }
            Event::ResetTitle => {
                if self.title.as_ref() != "shell" {
                    self.title = "shell".into();
                    cx.emit(TerminalEvent::TitleChanged);
                }
            }
            // Replies the terminal owes the program (DA, DSR, colour queries…).
            Event::PtyWrite(s) => self.terminal.write(s.into_bytes()),
            Event::ColorRequest(i, fmt) => {
                let colors = *self.terminal.term.lock().colors();
                let rgb = colors[i].unwrap_or_else(|| match i {
                    256 => colors::resolve(Color::Named(NamedColor::Foreground), &colors),
                    257 => colors::resolve(Color::Named(NamedColor::Background), &colors),
                    258 => colors::resolve(Color::Named(NamedColor::Cursor), &colors),
                    i => colors::indexed(i.min(255) as u8),
                });
                self.terminal.write(fmt(rgb).into_bytes());
            }
            Event::TextAreaSizeRequest(fmt) => {
                let size = self.terminal.size.window_size();
                self.terminal.write(fmt(size).into_bytes());
            }
            Event::ClipboardStore(_, text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            // OSC 52 reads are refused: any program's output (a remote host over
            // SSH, a `cat` of a crafted file) could otherwise read the clipboard.
            // Writes (OSC 52 copy) stay allowed.
            Event::ClipboardLoad(..) => {}
            Event::Exit | Event::ChildExit(_) if !self.exited => {
                self.exited = true;
                cx.emit(TerminalEvent::Exited);
            }
            _ => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        // The saved-password offer: Enter takes it, Escape dismisses it, any other key dismisses it and types.
        if self.offer_since.is_some() && !matches!(ks.key.as_str(), "shift" | "control" | "alt" | "platform" | "function") {
            let plain = !(m.shift || m.alt || m.control || m.platform);
            match ks.key.as_str() {
                "enter" if plain => {
                    self.offer_since = None;
                    self.terminal.apply_password();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "escape" => {
                    self.dismiss_offer(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => self.dismiss_offer(cx),
            }
        }
        let mods = Mods { shift: m.shift, alt: m.alt, ctrl: m.control, cmd: m.platform };

        if mods.cmd {
            // ⌘ with arrows and ⌫ edit the shell's line, like the Electron app
            // (GridTerminal): to its start/end, a word-jump up/down, delete it all.
            let line_edit: Option<&'static [u8]> = if mods.ctrl || mods.alt {
                None
            } else {
                match ks.key.as_str() {
                    "left" => Some(b"\x01"),
                    "right" => Some(b"\x05"),
                    "up" => Some(b"\x1b[1;5A"),
                    "down" => Some(b"\x1b[1;5B"),
                    "backspace" => Some(b"\x15"),
                    _ => None,
                }
            };
            if let Some(bytes) = line_edit {
                self.note_user_input(bytes, cx);
                self.scroll_to_bottom();
                self.terminal.write(bytes);
                cx.stop_propagation();
                return;
            }
            match ks.key.as_str() {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
                        let bytes = keys::paste(&text, bracketed);
                        self.note_user_input(&bytes, cx);
                        self.scroll_to_bottom();
                        self.terminal.write(bytes);
                    }
                    cx.stop_propagation();
                }
                "c" => {
                    // Copy the selection; with nothing selected, interrupt (Electron does the same).
                    let selection = self.terminal.term.lock().selection_to_string().filter(|t| !t.is_empty());
                    match selection {
                        Some(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        None => {
                            self.note_user_input(b"\x03", cx);
                            self.terminal.write(&b"\x03"[..]);
                        }
                    }
                    cx.stop_propagation();
                }
                "a" => {
                    let mut term = self.terminal.term.lock();
                    let start = GridPoint::new(Line(-(term.history_size() as i32)), Column(0));
                    let end = GridPoint::new(Line(term.screen_lines() as i32 - 1), Column(term.columns() - 1));
                    let mut sel = Selection::new(SelectionType::Simple, start, Side::Left);
                    sel.update(end, Side::Right);
                    term.selection = Some(sel);
                    drop(term);
                    cx.notify();
                    cx.stop_propagation();
                }
                "k" => {
                    // Like Terminal.app: clear scrollback, then ask the shell to redraw.
                    self.terminal.term.lock().grid_mut().clear_history();
                    self.terminal.write(&b"\x0c"[..]);
                    cx.stop_propagation();
                }
                _ => {}
            }
            return;
        }

        let mut term = self.terminal.term.lock();
        let app_cursor = term.mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::encode(&ks.key, ks.key_char.as_deref(), mods, app_cursor) {
            let line = prompt_line(&term);
            term.selection = None;
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            drop(term);
            let capture = self.capture.get_mut();
            capture.note_prompt_line(&line);
            for command in capture.feed_input(&String::from_utf8_lossy(&bytes)) {
                cx.emit(TerminalEvent::Command(command));
            }
            self.terminal.write(bytes);
            cx.stop_propagation();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let line_height = metrics(cx, self.font_size).line_height;
        let dy = event.delta.pixel_delta(line_height).y / line_height;
        self.scroll_rem += dy;
        let lines = self.scroll_rem.trunc() as i32;
        if lines == 0 {
            return;
        }
        self.scroll_rem -= lines as f32;

        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
            // The program tracks the mouse: it gets wheel events, one per line.
            if let Some(pos) = self.cell_at(event.position) {
                let button = if lines > 0 { Button::WheelUp } else { Button::WheelDown };
                let mods = mouse_mods(&event.modifiers);
                let sgr = mode.contains(TermMode::SGR_MOUSE);
                for _ in 0..lines.unsigned_abs() {
                    if let Some(bytes) = mouse::report(button, Action::Press, pos, mods, sgr) {
                        self.terminal.write(bytes);
                    }
                }
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // Full-screen apps (less, vim) get arrow keys instead of scrollback.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.terminal.write(key.repeat(lines.unsigned_abs() as usize));
        } else {
            self.terminal.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }

    fn mode(&self) -> TermMode {
        *self.terminal.term.lock().mode()
    }

    /// The viewport cell under a window position, from last frame's layout (zero `Term` lock).
    fn cell_at(&self, pos: Point<Pixels>) -> Option<CellPos> {
        let Layout { bounds, metrics: m, cols, rows } = self.layout.get()?;
        let rel = pos - bounds.origin - point(px(PADDING), px(PADDING));
        Some(mouse::cell_at(rel.x.into(), rel.y.into(), m.cell_width.into(), m.line_height.into(), cols, rows))
    }

    /// A viewport cell as a grid point (scrollback lines are negative).
    fn grid_point(&self, pos: CellPos) -> (GridPoint, Side) {
        let offset = self.terminal.term.lock().grid().display_offset() as i32;
        let side = if pos.right_half { Side::Right } else { Side::Left };
        (GridPoint::new(Line(pos.row as i32 - offset), Column(pos.col)), side)
    }

    /// Mouse reporting applies when the program asked for it and Shift isn't held
    /// (Shift always selects, as in every terminal).
    fn reports_mouse(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn send_mouse(&self, button: Button, action: Action, pos: CellPos, mods: MouseMods) {
        let sgr = self.mode().contains(TermMode::SGR_MOUSE);
        if let Some(bytes) = mouse::report(button, action, pos, mods, sgr) {
            self.terminal.write(bytes);
        }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(pos) = self.cell_at(ev.position) else { return };
        let button = match ev.button {
            MouseButton::Left => Button::Left,
            MouseButton::Middle => Button::Middle,
            MouseButton::Right => Button::Right,
            _ => return,
        };
        // ⌘-click opens a link, before a mouse-reporting program (Claude Code's
        // fullscreen UI, vim) can take the click.
        if button == Button::Left && ev.modifiers.platform {
            let (point, _) = self.grid_point(pos);
            if self.click_link(point, cx) {
                self.hover_link = None;
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if self.reports_mouse(ev.modifiers.shift) {
            self.reported_button = Some(button);
            self.last_mouse_cell = Some((pos.col, pos.row));
            self.send_mouse(button, Action::Press, pos, mouse_mods(&ev.modifiers));
            return;
        }
        if button != Button::Left {
            return;
        }
        let (point, side) = self.grid_point(pos);
        let ty = match ev.click_count {
            2 => SelectionType::Semantic,
            n if n >= 3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let mut term = self.terminal.term.lock();
        // Shift-click extends the existing selection.
        match term.selection.as_mut() {
            Some(sel) if ev.modifiers.shift && ev.click_count == 1 => sel.update(point, side),
            _ => term.selection = Some(Selection::new(ty, point, side)),
        }
        drop(term);
        self.selecting = true;
        self.last_sel_point = Some((point, side));
        cx.notify();
    }

    /// Where relative paths in this terminal's output are looked up from: asked
    /// of the foreground job at most once a second, not on every ⌘-held mouse
    /// move. Nowhere while it is a remote session (`ssh host`): its paths are
    /// the server's, and this Mac's files of the same name aren't them.
    fn link_cwd(&self) -> Option<String> {
        let mut cached = self.link_cwd.borrow_mut();
        if let Some((at, cwd)) = cached.as_ref()
            && at.elapsed() < Duration::from_secs(1)
        {
            return cwd.clone();
        }
        let cwd = self.foreground().filter(|p| !super::links::is_remote_client(&p.name)).and_then(|p| p.cwd);
        *cached = Some((Instant::now(), cwd.clone()));
        cwd
    }

    /// The text link lookup for `point` (None on a blank).
    fn lookup_key(&self, point: alacritty_terminal::index::Point) -> Option<LookupKey> {
        let snap = super::links::snapshot(&self.terminal.term.lock(), point)?;
        Some((snap, self.link_cwd()))
    }

    /// Look `key` up in the background, after the one running.
    fn request_lookup(&mut self, key: LookupKey, cx: &mut Context<Self>) {
        let lookup = &mut self.lookup;
        if lookup.running.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        if lookup.running.is_some() {
            lookup.wanted = Some(key);
            return;
        }
        let (snap, cwd) = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let link = cx.background_executor().spawn(async move { snap.resolve(&super::links::bases(cwd.as_deref())) }).await;
            let _ = this.update(cx, |this, cx| this.lookup_done(link, cx));
        });
        lookup.running = Some((key, task));
    }

    fn lookup_done(&mut self, link: Option<super::links::Link>, cx: &mut Context<Self>) {
        let Some((key, _)) = self.lookup.running.take() else { return };
        self.lookup.done = Some((key.clone(), link));
        // The answer may cover a click waiting elsewhere on the same text too.
        if let Some(open) = self.lookup.open.clone()
            && let Some(known) = self.lookup.known(&open)
        {
            self.lookup.open = None;
            if let Some(l) = known {
                cx.emit(TerminalEvent::OpenLink(l.target));
            }
        }
        if let Some(hovering) = self.lookup.hovering.clone()
            && let Some(known) = self.lookup.known(&hovering)
            && known != self.hover_link
        {
            self.hover_link = known;
            cx.notify();
        }
        // A click still waiting goes first: the pointer may have moved on since.
        let next = self.lookup.open.clone().or_else(|| self.lookup.wanted.take());
        if let Some(next) = next.filter(|k| *k != key && self.lookup.known(k).is_none()) {
            self.request_lookup(next, cx);
        }
    }

    /// Track the link under the pointer while ⌘ is held (None clears it). An
    /// OSC 8 link is known at once; one in the text once the lookup answers.
    fn update_hover_link(&mut self, at: Point<Pixels>, cmd: bool, cx: &mut Context<Self>) {
        // Fast path: without ⌘ (or while dragging a selection) avoid locking `Term`.
        if !cmd || self.selecting {
            self.last_hover_cell = None;
            self.lookup.hovering = None;
            self.lookup.wanted = None;
            if self.hover_link.take().is_some() {
                cx.notify();
            }
            return;
        }
        // Only over this pane's grid: cell_at clamps a point outside it to the edge.
        let inside = self.layout.get().is_some_and(|l| l.bounds.contains(&at));
        if !inside {
            self.last_hover_cell = None;
            self.lookup.hovering = None;
            self.lookup.wanted = None;
            if self.hover_link.take().is_some() {
                cx.notify();
            }
            return;
        }
        let Some(pos) = self.cell_at(at) else { return };
        let point = self.grid_point(pos).0;
        if self.last_hover_cell == Some(point) {
            return;
        }
        self.last_hover_cell = Some(point);
        let hyperlink = super::links::hyperlink_at(&self.terminal.term.lock(), point);
        let key = if hyperlink.is_none() { self.lookup_key(point) } else { None };
        let link = match &key {
            _ if hyperlink.is_some() => hyperlink,
            None => None,
            Some(key) => match self.lookup.known(key) {
                Some(known) => known,
                None => {
                    self.request_lookup(key.clone(), cx);
                    // Meanwhile the link shown stays while the pointer is still on it.
                    self.hover_link.clone().filter(|l| l.covers(key.0.point()))
                }
            },
        };
        self.lookup.hovering = key;
        if self.lookup.hovering.is_none() {
            self.lookup.wanted = None;
        }
        if link != self.hover_link {
            self.hover_link = link;
            cx.notify();
        }
    }

    /// A ⌘-click: the link under it, opened now if known, else once looked up.
    /// True when the click was a link's (and not the program's).
    fn click_link(&mut self, point: alacritty_terminal::index::Point, cx: &mut Context<Self>) -> bool {
        if let Some(link) = super::links::hyperlink_at(&self.terminal.term.lock(), point) {
            cx.emit(TerminalEvent::OpenLink(link.target));
            return true;
        }
        let Some(key) = self.lookup_key(point) else { return false };
        match self.lookup.known(&key) {
            Some(Some(link)) => {
                cx.emit(TerminalEvent::OpenLink(link.target));
                true
            }
            Some(None) => false,
            // Text that may be a path: taken as the link's click, opened when known.
            None if key.0.has_candidate() => {
                self.lookup.open = Some(key.clone());
                self.request_lookup(key, cx);
                true
            }
            None => false,
        }
    }

    fn on_modifiers_changed(&mut self, ev: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.update_hover_link(window.mouse_position(), ev.modifiers.platform, cx);
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.update_hover_link(ev.position, ev.modifiers.platform, cx);
        let Some(pos) = self.cell_at(ev.position) else { return };
        if self.selecting && ev.pressed_button == Some(MouseButton::Left) {
            let mut term = self.terminal.term.lock();
            let offset = term.grid().display_offset() as i32;
            let side = if pos.right_half { Side::Right } else { Side::Left };
            let point = GridPoint::new(Line(pos.row as i32 - offset), Column(pos.col));
            if self.last_sel_point == Some((point, side)) {
                return;
            }
            self.last_sel_point = Some((point, side));
            if let Some(sel) = term.selection.as_mut() {
                sel.update(point, side);
            }
            drop(term);
            cx.notify();
            return;
        }
        if ev.modifiers.shift {
            return;
        }
        let cell = (pos.col, pos.row);
        if self.last_mouse_cell == Some(cell) {
            return;
        }
        self.last_mouse_cell = Some(cell);
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
            return;
        }
        let sgr = mode.contains(TermMode::SGR_MOUSE);
        let button = match (self.reported_button, mode.contains(TermMode::MOUSE_MOTION)) {
            (Some(b), _) if ev.pressed_button.is_some() => Some(b),
            (_, true) if ev.pressed_button.is_none() => Some(Button::None),
            _ => None,
        };
        if let Some(b) = button
            && let Some(bytes) = mouse::report(b, Action::Motion, pos, mouse_mods(&ev.modifiers), sgr)
        {
            self.terminal.write(bytes);
        }
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.selecting {
            self.selecting = false;
            self.last_sel_point = None;
            // A plain click without a drag leaves no selection behind.
            let mut term = self.terminal.term.lock();
            if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                term.selection = None;
            }
            drop(term);
            cx.notify();
        }
        self.last_mouse_cell = None;
        if let Some(button) = self.reported_button.take()
            && let Some(pos) = self.cell_at(ev.position)
        {
            self.send_mouse(button, Action::Release, pos, mouse_mods(&ev.modifiers));
        }
    }

    fn scroll_to_bottom(&self) {
        let mut term = self.terminal.term.lock();
        if term.grid().display_offset() != 0 {
            term.scroll_display(Scroll::Bottom);
        }
    }
}

fn metrics(cx: &App, font_size: f32) -> Metrics {
    let text = cx.text_system();
    let font_id = text.resolve_font(&font(font_family()));
    let size = px(font_size);
    let cell_width = text.advance(font_id, size, 'm').map(|s| s.width).unwrap_or(px(font_size * 0.6));
    let natural = text.ascent(font_id, size) + text.descent(font_id, size).abs();
    Metrics { font_size: size, cell_width, line_height: gpui_kit::px(f32::from(natural).ceil()) }
}

/// Copy the visible grid into paintable rows. Runs under the `Term` lock: keep it lean.
fn build_frame(view: &TerminalView, metrics: Metrics, focused: bool) -> Frame {
    let started = Instant::now();
    // Snapshot theme palette and the 4 font variants once outside the `Term` lock
    // so the per-cell loop acquires zero global RwLocks and never clones `Font`
    // unless starting a new styled run.
    let palette = colors::FramePalette::snapshot();
    let base = font(font_family());
    let fonts = [
        base.clone(),
        Font { weight: FontWeight::BOLD, ..base.clone() },
        Font { style: FontStyle::Italic, ..base.clone() },
        Font { weight: FontWeight::BOLD, style: FontStyle::Italic, ..base },
    ];

    let term = view.terminal.term.lock();
    let content = term.renderable_content();
    let colors = content.colors;
    let offset = content.display_offset as i32;
    let rows_n = term.screen_lines();
    let cols_n = term.columns();
    let default_bg = palette.resolve(Color::Named(NamedColor::Background), colors);

    // The cursor, when it is on screen and the program shows it.
    let cur = content.cursor;
    let cursor_row = cur.point.line.0 + offset;
    let cursor = (cur.shape != CursorShape::Hidden && (0..rows_n as i32).contains(&cursor_row)).then(|| {
        let shape = if focused { cur.shape } else { CursorShape::HollowBlock };
        let color = colors::hsla(palette.resolve(Color::Named(NamedColor::Cursor), colors));
        (cursor_row as usize, cur.point.column.0, shape, color)
    });

    // Under a block cursor the glyph takes the cell's background colour.
    let selection = content.selection;
    // xterm theme selectionBackground #E4E4E41E.
    let selection_bg = Hsla::from(Rgba { r: 0xe4 as f32 / 255., g: 0xe4 as f32 / 255., b: 0xe4 as f32 / 255., a: 0x1e as f32 / 255. });
    let block_at = cursor.and_then(|(r, c, shape, _)| (shape == CursorShape::Block).then_some((r, c)));

    let mut rows: Vec<Row> = (0..rows_n)
        .map(|_| Row { text: String::with_capacity(cols_n), runs: Vec::new(), bgs: Vec::new() })
        .collect();
    // Per-row font index of the active TextRun and the byte offset after the
    // last visible (non-blank or decorated) glyph so trailing blanks are trimmed.
    let mut row_font_idx = vec![u8::MAX; rows_n];
    let mut row_visible_len = vec![0usize; rows_n];
    let hover_link = view.hover_link.as_ref();

    for indexed in content.display_iter {
        let row_ix = (indexed.point.line.0 + offset) as usize;
        let Some(row) = rows.get_mut(row_ix) else { continue };
        let cell = indexed.cell;
        let col = indexed.point.column.0;
        let flags = cell.flags;

        let bold = flags.contains(Flags::BOLD);
        let (mut fg_c, mut bg_c) = (cell.fg, cell.bg);
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg_c, &mut bg_c);
        }
        let bg = palette.resolve(bg_c, colors);
        let mut fg_h = palette.paint(fg_c, colors, bold);
        if flags.intersects(Flags::DIM) {
            fg_h.a *= 0.5;
        }
        if flags.contains(Flags::HIDDEN) || block_at == Some((row_ix, col)) {
            fg_h = colors::hsla(bg);
        }

        let selected = selection.is_some_and(|s| s.contains(indexed.point));
        if bg != default_bg || selected {
            let bg_h = if selected { selection_bg } else { palette.paint(bg_c, colors, false) };
            match row.bgs.last_mut() {
                Some((start, len, c)) if *start + *len == col && *c == bg_h => *len += 1,
                _ => row.bgs.push((col, 1, bg_h)),
            }
        }

        // A wide glyph's spacer stays a space so every column keeps its slot.
        let ch = if flags.contains(Flags::WIDE_CHAR_SPACER) || cell.c == '\0' { ' ' } else { cell.c };
        let start = row.text.len();
        row.text.push(ch);
        let len = row.text.len() - start;

        let font_idx = (u8::from(bold)) | (u8::from(flags.contains(Flags::ITALIC)) << 1);
        let hovered_link = hover_link.is_some_and(|l| l.covers(indexed.point));
        let underline = (hovered_link || flags.intersects(Flags::ALL_UNDERLINES)).then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(fg_h),
            wavy: !hovered_link && flags.contains(Flags::UNDERCURL),
        });
        let strike = flags.contains(Flags::STRIKEOUT).then(|| StrikethroughStyle { thickness: px(1.), color: Some(fg_h) });

        if ch != ' ' || underline.is_some() || strike.is_some() {
            row_visible_len[row_ix] = row.text.len();
        }

        match row.runs.last_mut() {
            Some(run)
                if row_font_idx[row_ix] == font_idx
                    && run.color == fg_h
                    && run.underline == underline
                    && run.strikethrough == strike =>
            {
                run.len += len
            }
            _ => {
                row_font_idx[row_ix] = font_idx;
                row.runs.push(TextRun {
                    len,
                    font: fonts[font_idx as usize].clone(),
                    color: fg_h,
                    background_color: None,
                    underline,
                    strikethrough: strike,
                });
            }
        }
    }

    drop(term);

    // Trim trailing undecorated spaces from each row so GPUI doesn't shape,
    // hash, or paint 50–80% blank cells on every frame.
    for (row, &keep) in rows.iter_mut().zip(&row_visible_len) {
        if keep == 0 {
            row.text.clear();
            row.runs.clear();
        } else if keep < row.text.len() {
            let mut drop_bytes = row.text.len() - keep;
            row.text.truncate(keep);
            while drop_bytes > 0 {
                if let Some(last) = row.runs.last_mut() {
                    if last.len <= drop_bytes {
                        drop_bytes -= last.len;
                        row.runs.pop();
                    } else {
                        last.len -= drop_bytes;
                        drop_bytes = 0;
                    }
                } else {
                    break;
                }
            }
        }
    }

    Frame { rows, cursor, metrics, built_in: started.elapsed() }
}

fn paint_frame(bounds: Bounds<Pixels>, frame: Frame, hud: bool, window: &mut Window, cx: &mut App) {
    let started = Instant::now();
    let Metrics { cell_width, line_height, .. } = frame.metrics;
    let origin = bounds.origin + point(px(PADDING), px(PADDING));
    let cell_origin = |row: usize, col: usize| origin + point(cell_width * col as f32, line_height * row as f32);

    for (r, row) in frame.rows.iter().enumerate() {
        for &(col, len, color) in &row.bgs {
            window.paint_quad(fill(Bounds::new(cell_origin(r, col), size(cell_width * len as f32, line_height)), color));
        }
    }

    // The cursor block goes under the text so the glyph stays readable on top.
    if let Some((line, column, shape, color)) = frame.cursor {
        let at = cell_origin(line, column);
        let block = Bounds::new(at, size(cell_width, line_height));
        match shape {
            CursorShape::Block => window.paint_quad(fill(block, color)),
            CursorShape::Underline => {
                window.paint_quad(fill(Bounds::new(at + point(px(0.), line_height - px(2.)), size(cell_width, px(2.))), color))
            }
            CursorShape::Beam => window.paint_quad(fill(Bounds::new(at, size(px(2.), line_height)), color)),
            _ => window.paint_quad(outline(block, color, BorderStyle::Solid)),
        }
    }

    let font_size = frame.metrics.font_size;
    for (r, row) in frame.rows.into_iter().enumerate() {
        if row.text.is_empty() {
            continue;
        }
        let shaped = window.text_system().shape_line(row.text.into(), font_size, &row.runs, Some(cell_width));
        let _ = shaped.paint(cell_origin(r, 0), line_height, TextAlign::Left, None, window, cx);
    }

    if hud {
        let total = frame.built_in + started.elapsed();
        let label = format!("{:.2} ms", total.as_secs_f64() * 1000.);
        let run = TextRun {
            len: label.len(),
            font: font(font_family()),
            color: hsla(0.33, 0.8, 0.6, 1.),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(label.into(), px(11.), &[run], None);
        let at = point(bounds.right() - shaped.width - px(8.), bounds.top() + px(4.));
        let _ = shaped.paint(at, px(14.), TextAlign::Left, None, window, cx);
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let hud = self.hud;
        let font_size = self.font_size;
        let focused = self.focus.is_focused(window);

        let body = canvas(
            move |bounds, window, cx| {
                let m = metrics(cx, font_size);
                let inner = bounds.size - size(px(PADDING * 2.), px(PADDING * 2.));
                let cols = (inner.width / m.cell_width).floor().max(2.) as u16;
                let rows = (inner.height / m.line_height).floor().max(1.) as u16;
                let grid = GridSize { cols, rows, cell_width: m.cell_width.into(), cell_height: m.line_height.into() };
                entity.update(cx, |view, _| {
                    view.mac_size = Some(grid);
                    if !view.resize_hold && view.remote_size.is_none() {
                        view.terminal.resize(grid);
                    }
                    let (term_cols, term_rows) = view.terminal.grid_dims();
                    view.layout.set(Some(Layout { bounds, metrics: m, cols: term_cols, rows: term_rows }));
                });
                let _ = window;
                build_frame(entity.read(cx), m, focused)
            },
            move |bounds, frame, window, cx| paint_frame(bounds, frame, hud, window, cx),
        )
        .size_full();

        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .bg(colors::hsla(colors::resolve(Color::Named(NamedColor::Background), &Default::default())))
            .when(self.exited, |d| d.opacity(0.6))
            .when(self.hover_link.is_some(), |d| d.cursor_pointer())
            .on_modifiers_changed(cx.listener(Self::on_modifiers_changed))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(body)
            .children(self.render_offer(cx))
    }
}

impl TerminalView {
    /// The "↵ Enter to paste saved password" chip, at the cursor (SshPasswordHint).
    fn render_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.offer_since?;
        let (label, sudo) = self.offer.clone()?;
        let m = self.layout.get()?.metrics;
        let term = self.terminal.term.lock();
        let cursor = term.grid().cursor.point;
        let offset = term.grid().display_offset() as i32;
        drop(term);
        let row = (cursor.line.0 + offset).max(0) as f32;
        let top = m.line_height * row + px(PADDING);
        let left = m.cell_width * cursor.column.0 as f32 + px(PADDING + 8.);
        let gray = |a: f32| Hsla::from(Rgba { r: 1., g: 1., b: 1., a });
        Some(
            div()
                .absolute()
                .top(top)
                .left(left)
                .h(m.line_height)
                .max_w(relative(0.9))
                .px(px(7.))
                .rounded(px(5.))
                .bg(Hsla::from(Rgba { r: 20. / 255., g: 20. / 255., b: 20. / 255., a: 0.82 }))
                .border_1()
                .border_color(gray(0.06))
                .flex()
                .items_center()
                .gap(px(7.))
                .text_size(px(11.))
                .font_family(crate::theme::ui_font())
                .child(
                    div()
                        .px(px(7.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(gray(0.13))
                        .max_w(px(180.))
                        .truncate()
                        .text_color(Hsla::from(Rgba { r: 0.83, g: 0.83, b: 0.83, a: 1. }))
                        .child(label),
                )
                .child(
                    div()
                        .id("offer-apply")
                        .flex()
                        .cursor_pointer()
                        .text_color(Hsla::from(Rgba { r: 0.478, g: 0.475, b: 0.478, a: 1. }))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(Hsla::from(Rgba { r: 0.83, g: 0.83, b: 0.83, a: 1. })).child("↵ Enter"))
                        .child(if sudo { " to paste saved sudo password" } else { " to paste saved password" })
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            // Keep the terminal focused.
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.offer_since = None;
                            this.terminal.apply_password();
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

/// The prompt line the user is typing at: the cursor's row up to the cursor,
/// with the rows it soft-wraps from (a long `Enter passphrase for key …:` in a
/// narrow pane), up to the 160 characters the capture looks at.
fn prompt_line<T: alacritty_terminal::event::EventListener>(term: &alacritty_terminal::Term<T>) -> String {
    let grid = term.grid();
    let cols = grid.columns();
    let row_text = |line: Line, upto: usize| -> String {
        let row = &grid[line];
        (0..upto.min(cols))
            .map(|col| &row[Column(col)])
            .filter(|cell| !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER))
            .map(|cell| cell.c)
            .collect()
    };
    let cursor = grid.cursor.point;
    let top = Line(-(grid.history_size() as i32));
    let mut text = row_text(cursor.line, cursor.column.0);
    let mut line: Line = cursor.line;
    while line > top && cols > 0 && text.chars().count() < 160 {
        let prev: Line = line - 1;
        if !grid[prev][Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            break;
        }
        text.insert_str(0, &row_text(prev, cols));
        line = prev;
    }
    text
}

fn mouse_mods(m: &Modifiers) -> MouseMods {
    MouseMods { shift: m.shift, alt: m.alt, ctrl: m.control }
}

#[cfg(test)]
mod tests {
    use super::prompt_line;
    use crate::commands::capture::LineCapture;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::Processor;

    fn term(cols: usize, output: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(cols, 6), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.as_bytes());
        term
    }

    /// Would the line typed now be kept out of the feed?
    fn suppressed(term: &Term<VoidListener>) -> bool {
        let mut c = LineCapture::default();
        c.note_prompt_line(&prompt_line(term));
        c.feed_input("s3cret\r").is_empty()
    }

    #[test]
    fn reads_the_line_up_to_the_cursor() {
        let t = term(40, "old output\r\n[sudo] password for me: ");
        assert_eq!(prompt_line(&t), "[sudo] password for me: ");
        assert!(suppressed(&t));
    }

    #[test]
    fn a_soft_wrapped_passphrase_prompt_still_arms() {
        let t = term(16, "$ ssh host\r\nEnter passphrase for key '/home/me/.ssh/id_ed25519': ");
        assert!(prompt_line(&t).starts_with("Enter passphrase"), "{:?}", prompt_line(&t));
        assert!(suppressed(&t));
    }

    #[test]
    fn an_ordinary_prompt_does_not_arm() {
        let t = term(16, "Password: ok\r\nuser@host:~/src/project $ ");
        assert!(!prompt_line(&t).contains("Password"), "a hard newline ends the line");
        assert!(!suppressed(&t));
    }
}
