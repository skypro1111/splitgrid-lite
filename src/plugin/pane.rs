//! [`PluginPane`]: one plugin pane. It runs the plugin's process (`sg_plugin::host::Session`), shows the frames it
//! sends scaled into the pane, forwards size, mouse, keys and focus, draws the manifest's toolbar, and offers the
//! agent bridge `command`, readiness, the title and a PNG of the latest frame.
//!
//! Frames: each one becomes its own `RenderImage` (BGRA as sent, no conversion), and the previous one is removed
//! from the sprite atlas at once (`cx.drop_image(old, Some(window))`), or the atlas grows by a frame per frame. The
//! last one is freed when the pane shuts down (with the window when there is one, else on release).
//!
//! Input: the surface is a canvas with its own hitbox and window-level mouse listeners, so a drag that started on
//! it keeps getting moves and the final up wherever the pointer goes (it also captures the pointer for gpui's
//! hover logic). Keys go to the plugin while the pane has focus; app shortcuts are bindings and run first, so they
//! keep working.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use sg_plugin::host::{Event, Manifest, Session, ToolbarItem};
use sg_plugin::proto::{self, HostMsg, Init, Source};
// Zoom-aware: the toolbar and the placeholders scale with the whole-window UI zoom (crate::ui).
use crate::ui::px;

use super::input;
use super::phase::{HANDSHAKE_TIMEOUT, Input, Phase};
use crate::theme::*;

/// Resizes wait this long for the size to settle (a divider drag sends one per frame).
const RESIZE_DEBOUNCE: Duration = Duration::from_millis(50);
/// Toolbar buttons wait this long for the plugin's reply before it is logged as a timeout.
const TOOLBAR_TIMEOUT: Duration = Duration::from_secs(30);
/// The size `init` carries when the pane hasn't been laid out yet.
const DEFAULT_SIZE: (f32, f32) = (640., 480.);
/// Stderr lines shown under a stopped plugin's reason.
const STDERR_SHOWN: usize = 8;

/// What a plugin pane tells the app.
#[derive(Clone, Debug)]
pub enum PluginPaneEvent {
    /// The plugin set a title: redraw the header.
    Title,
    /// The plugin's state to persist as `pluginState`.
    State(Value),
    /// The user clicked into the pane: it becomes the workspace's focused pane.
    Focused,
}

/// The pointer as the plugin last saw it.
#[derive(Default)]
struct Pointer {
    /// The button held since a down on the surface; while set, moves and the up are the plugin's wherever they are.
    pressed: Option<MouseButton>,
    /// Inside the surface at the last move (to send `leave` when it goes out).
    inside: bool,
}

pub struct PluginPane {
    container_id: String,
    manifest: Manifest,
    data_dir: PathBuf,
    session: Option<Session>,
    /// Forwards the session's events to [`PluginPane::on_event`]; dropped with the session it serves, so a
    /// replaced session's late `Exited` never reaches the pane.
    pump: Option<Task<()>>,
    handshake: Option<Task<()>>,
    phase: Phase,
    /// The plugin's persisted state: from the container at start, then what it sends. Given back on a restart.
    state: Value,
    title: Option<String>,
    cursor: proto::CursorStyle,
    /// The latest frame, as drawn.
    image: Option<Arc<RenderImage>>,
    focus: FocusHandle,
    /// The surface's bounds and the window's scale factor at the last layout.
    surface: Option<(Bounds<Pixels>, f32)>,
    /// What the plugin was last told: (w, h) in logical px, and the scale.
    told: Option<((f32, f32), f32)>,
    /// A size hint for `init` before the first layout.
    size_hint: Option<(f32, f32)>,
    resize_task: Option<Task<()>>,
    ready_waiters: Vec<oneshot::Sender<bool>>,
    pointer: Pointer,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PluginPaneEvent> for PluginPane {}

// The agent bridge's API (plugin_id, manifest, title, is_ready, wait_ready, command, frame_png…), used by
// agent::plugin_cmd; container_id and frame_png have no caller yet.
#[allow(dead_code)]
impl PluginPane {
    /// A pane for container `container_id` running `manifest`'s plugin, started at once (so an agent can drive a
    /// pane that isn't on screen). `state` is the container's `pluginState`; `size_hint` the body size in logical px
    /// if known; `data_dir` the app's data dir.
    pub fn new(
        container_id: String,
        manifest: Manifest,
        state: Option<Value>,
        size_hint: Option<(f32, f32)>,
        data_dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus_in(&focus, window, |this, _, _| this.send(HostMsg::Focus { focused: true })),
            cx.on_focus_out(&focus, window, |this, _, _, _| this.send(HostMsg::Focus { focused: false })),
        ];
        // The last frame, if the pane goes without `shutdown` (its window closing, say). Outside any window update
        // here, so `None` reaches every window's atlas.
        cx.on_release(|this, cx| {
            if let Some(image) = this.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let mut this = Self {
            container_id,
            data_dir: super::plugin_data_dir(&data_dir, &manifest.id),
            manifest,
            session: None,
            pump: None,
            handshake: None,
            phase: Phase::Starting,
            state: state.unwrap_or(Value::Null),
            title: None,
            cursor: proto::CursorStyle::Default,
            image: None,
            focus,
            surface: None,
            told: None,
            size_hint,
            resize_task: None,
            ready_waiters: Vec::new(),
            pointer: Pointer::default(),
            _subscriptions: subscriptions,
        };
        this.start(window, cx);
        this
    }

    /// The plugin's id.
    pub fn plugin_id(&self) -> &str {
        &self.manifest.id
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The container (pane) this plugin serves.
    pub fn container_id(&self) -> &str {
        &self.container_id
    }

    /// The title the plugin set, if any.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The plugin answered `init` and is running.
    pub fn is_ready(&self) -> bool {
        self.phase.is_running()
    }

    /// Why the plugin isn't running, once it has stopped.
    pub fn stopped_reason(&self) -> Option<&str> {
        match &self.phase {
            Phase::Stopped { reason, .. } => Some(reason),
            _ => None,
        }
    }

    /// Resolves to true once the plugin is ready, false if it stops first or `timeout` passes. At once when it
    /// has settled already.
    pub fn wait_ready(&mut self, timeout: Duration, cx: &mut Context<Self>) -> Task<bool> {
        if self.phase.is_settled() {
            return Task::ready(self.phase.is_running());
        }
        let (tx, rx) = oneshot::channel();
        self.ready_waiters.push(tx);
        let timer = cx.background_executor().timer(timeout);
        cx.spawn(async move |_, _| match futures::future::select(rx, timer).await {
            futures::future::Either::Left((Ok(ready), _)) => ready,
            _ => false,
        })
    }

    /// Send the plugin a command; the task resolves to its reply body (`{"ok": true, …}` or
    /// `{"ok": false, "error": "<code>", "message": …}`; `timeout` and `plugin_exited` come from the session,
    /// `not_running` when there is no process). Never blocks the UI thread. Sent before `ready`, it waits in the
    /// session's queue.
    pub fn command(&self, argv: Vec<String>, cwd: Option<PathBuf>, source: Source, timeout: Duration, cx: &App) -> Task<Value> {
        let Some(session) = &self.session else {
            let why = self.stopped_reason().unwrap_or("The plugin is not running.").to_owned();
            return Task::ready(proto::error_reply("not_running", why));
        };
        let (tx, rx) = oneshot::channel();
        session.command_with(argv, cwd, source, timeout, move |body| {
            let _ = tx.send(body);
        });
        cx.background_executor().spawn(async move { rx.await.unwrap_or_else(|_| proto::error_reply("plugin_exited", "the plugin is not running")) })
    }

    /// The latest frame as a PNG, at the frame's own resolution. Encodes on the calling thread; see
    /// [`PluginPane::frame_png_task`] for large frames.
    pub fn frame_png(&self) -> Option<Vec<u8>> {
        input::image_png(self.image.as_deref()?)
    }

    /// [`PluginPane::frame_png`] on a background thread.
    pub fn frame_png_task(&self, cx: &App) -> Task<Option<Vec<u8>>> {
        let image = self.image.clone();
        cx.background_executor().spawn(async move { input::image_png(image.as_deref()?) })
    }

    /// Stop the plugin (if running) and start it again, with its last state.
    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start(window, cx);
    }

    /// The pane is going away: stop the process and free the last frame from the atlas.
    pub fn shutdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_session();
        self.release_image(window, cx);
        self.phase = self.phase.step(Input::Exited { status: None, error: Some("the pane was closed".into()), stderr: Vec::new() });
        self.settle_waiters();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }
}

impl PluginPane {
    // ── Session ─────────────────────────────────────────────────────────────

    fn stop_session(&mut self) {
        self.pump = None;
        self.handshake = None;
        self.resize_task = None;
        self.session = None;
        self.pointer = Pointer::default();
    }

    fn release_image(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(old) = self.image.take() {
            cx.drop_image(old, Some(window));
        }
    }

    /// The body size and scale to tell the plugin now.
    fn current_size(&self, window: &Window) -> ((f32, f32), f32) {
        match self.surface {
            Some((b, scale)) => ((f32::from(b.size.width), f32::from(b.size.height)), scale),
            None => (self.size_hint.unwrap_or(DEFAULT_SIZE), window.scale_factor()),
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_session();
        self.release_image(window, cx);
        self.phase = Phase::Starting;
        self.title = None;
        self.cursor = proto::CursorStyle::Default;
        let ((w, h), scale) = self.current_size(window);
        let init = Init {
            pane: self.container_id.clone(),
            state: self.state.clone(),
            size: proto::Size::new(w, h),
            scale,
            data_dir: self.data_dir.clone(),
            theme: input::theme(),
            ..Init::default()
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
        let session = match Session::spawn(&self.manifest, init, move |ev| {
            let _ = tx.unbounded_send(ev);
        }) {
            Ok(s) => s,
            Err(e) => {
                log::error!("[plugin {}] starting {}: {e}", self.manifest.id, self.manifest.exec_path().display());
                self.phase = self.phase.step(Input::SpawnFailed(e.to_string()));
                self.settle_waiters();
                cx.notify();
                return;
            }
        };
        self.session = Some(session);
        self.told = Some(((w, h), scale));
        self.pump = Some(cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(ev) = rx.next().await {
                if this.update_in(cx, |pane, window, cx| pane.on_event(ev, window, cx)).is_err() {
                    break;
                }
            }
        }));
        self.handshake = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HANDSHAKE_TIMEOUT).await;
            let _ = this.update(cx, |pane, cx| pane.on_handshake_timeout(cx));
        }));
        cx.notify();
    }

    fn on_handshake_timeout(&mut self, cx: &mut Context<Self>) {
        self.handshake = None;
        if self.phase != Phase::Starting {
            return;
        }
        log::warn!("[plugin {}] no ready within {:?}; stopping it", self.manifest.id, HANDSHAKE_TIMEOUT);
        self.phase = self.phase.step(Input::HandshakeTimeout);
        // The pump stays: the dropped session's `Exited` brings the plugin's last stderr lines.
        self.session = None;
        self.settle_waiters();
        cx.notify();
    }

    fn settle_waiters(&mut self) {
        if !self.phase.is_settled() {
            return;
        }
        let ready = self.phase.is_running();
        for w in self.ready_waiters.drain(..) {
            let _ = w.send(ready);
        }
    }

    fn send(&self, msg: HostMsg) {
        if let Some(s) = &self.session {
            let _ = s.send(msg);
        }
    }

    fn on_event(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            Event::Ready => {
                self.handshake = None;
                self.phase = self.phase.step(Input::Ready);
                self.settle_waiters();
                // Laid out (or resized) since `init`: tell it now.
                self.schedule_resize(cx);
                cx.notify();
            }
            Event::Frame => {
                let Some(frame) = self.session.as_ref().and_then(Session::take_frame) else { return };
                let Some(new) = input::render_image(frame.width, frame.height, frame.pixels) else { return };
                let new = Arc::new(new);
                if let Some(old) = self.image.replace(new) {
                    cx.drop_image(old, Some(window));
                }
                cx.notify();
            }
            Event::Title(text) => {
                self.title = Some(text).filter(|t| !t.trim().is_empty());
                cx.emit(PluginPaneEvent::Title);
            }
            Event::State(value) => {
                self.state = value.clone();
                cx.emit(PluginPaneEvent::State(value));
            }
            Event::Cursor(style) => {
                self.cursor = style;
                cx.notify();
            }
            Event::Log { level, message, stderr } => {
                let level = match level {
                    proto::LogLevel::Error => log::Level::Error,
                    proto::LogLevel::Warn => log::Level::Warn,
                    proto::LogLevel::Info => log::Level::Info,
                    proto::LogLevel::Debug => log::Level::Debug,
                    proto::LogLevel::Trace => log::Level::Trace,
                };
                let from = if stderr { " stderr" } else { "" };
                log::log!(level, "[plugin {}{from}] {message}", self.manifest.id);
            }
            Event::Exited { status, error, stderr_tail } => {
                log::info!("[plugin {}] exited: {status:?} {}", self.manifest.id, error.as_deref().unwrap_or(""));
                self.session = None;
                self.handshake = None;
                self.resize_task = None;
                self.pointer = Pointer::default();
                self.phase = self.phase.step(Input::Exited { status, error, stderr: stderr_tail });
                self.settle_waiters();
                cx.notify();
            }
        }
    }

    // ── Size ────────────────────────────────────────────────────────────────

    /// From the surface's prepaint: where it is now. A changed size reaches the plugin once it settles.
    fn on_surface(&mut self, bounds: Bounds<Pixels>, scale: f32, cx: &mut Context<Self>) {
        if self.surface == Some((bounds, scale)) {
            return;
        }
        self.surface = Some((bounds, scale));
        self.schedule_resize(cx);
    }

    fn schedule_resize(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() || self.resize_task.is_some() {
            return;
        }
        let Some((b, scale)) = self.surface else { return };
        if self.told == Some(((f32::from(b.size.width), f32::from(b.size.height)), scale)) {
            return;
        }
        self.resize_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESIZE_DEBOUNCE).await;
            let _ = this.update(cx, |pane, _| pane.send_resize());
        }));
    }

    fn send_resize(&mut self) {
        self.resize_task = None;
        let Some((b, scale)) = self.surface else { return };
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if self.told == Some(((w, h), scale)) || w <= 0. || h <= 0. {
            return;
        }
        self.told = Some(((w, h), scale));
        self.send(HostMsg::Resize { size: proto::Size::new(w, h), scale });
    }

    // ── Input ───────────────────────────────────────────────────────────────

    fn mouse(&self, kind: proto::MouseKind, position: Point<Pixels>, origin: Point<Pixels>, button: proto::MouseButton, clicks: usize, m: &Modifiers) {
        let (x, y) = input::local(position, origin);
        let modifiers = input::modifiers(m);
        self.send(HostMsg::Mouse(proto::Mouse { kind, x, y, button, clicks: clicks as u32, dx: 0., dy: 0., modifiers }));
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, origin: Point<Pixels>, hitbox: HitboxId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            self.focus.focus(window, cx);
        }
        cx.emit(PluginPaneEvent::Focused);
        if self.session.is_none() {
            return;
        }
        if self.pointer.pressed.is_none() {
            self.pointer.pressed = Some(ev.button);
            window.capture_pointer(hitbox);
        }
        self.pointer.inside = true;
        self.mouse(proto::MouseKind::Down, ev.position, origin, input::button(ev.button), ev.click_count, &ev.modifiers);
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, origin: Point<Pixels>, inside: bool) {
        let dragged = self.pointer.pressed == Some(ev.button);
        if !dragged && !inside {
            return;
        }
        if dragged {
            self.pointer.pressed = None;
        }
        self.mouse(proto::MouseKind::Up, ev.position, origin, input::button(ev.button), ev.click_count, &ev.modifiers);
        // Released outside after a drag: the pointer has left too.
        if dragged && !inside && self.pointer.inside {
            self.pointer.inside = false;
            self.mouse(proto::MouseKind::Leave, ev.position, origin, proto::MouseButton::None, 0, &ev.modifiers);
        }
    }

    /// True when this move finished a drag whose up never arrived.
    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, origin: Point<Pixels>, inside: bool) -> bool {
        let mut ended = false;
        if let Some(held) = self.pointer.pressed {
            if ev.pressed_button.is_none() {
                // Released where no up reached the window (outside it): finish the drag here.
                self.pointer.pressed = None;
                self.mouse(proto::MouseKind::Up, ev.position, origin, input::button(held), 1, &ev.modifiers);
                ended = true;
            } else {
                self.pointer.inside = inside;
                self.mouse(proto::MouseKind::Move, ev.position, origin, input::button(held), 0, &ev.modifiers);
                return false;
            }
        }
        if inside {
            self.pointer.inside = true;
            self.mouse(proto::MouseKind::Move, ev.position, origin, proto::MouseButton::None, 0, &ev.modifiers);
        } else if self.pointer.inside {
            self.pointer.inside = false;
            self.mouse(proto::MouseKind::Leave, ev.position, origin, proto::MouseButton::None, 0, &ev.modifiers);
        }
        ended
    }

    fn on_scroll(&self, ev: &ScrollEvent, origin: Point<Pixels>) {
        let (x, y) = input::local(ev.position, origin);
        let (dx, dy) = input::scroll(&ev.delta);
        if dx == 0. && dy == 0. {
            return;
        }
        let modifiers = input::modifiers(&ev.modifiers);
        self.send(HostMsg::Mouse(proto::Mouse { kind: proto::MouseKind::Scroll, x, y, button: proto::MouseButton::None, clicks: 0, dx, dy, modifiers }));
    }

    fn on_key(&mut self, kind: proto::KeyKind, ks: &Keystroke, repeat: bool, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        let text = if kind == proto::KeyKind::Down { input::typed_text(ks.key_char.as_deref(), &ks.modifiers) } else { None };
        self.send(HostMsg::Key(proto::Key { kind, key: input::key_name(&ks.key), text, modifiers: input::modifiers(&ks.modifiers), repeat }));
        cx.stop_propagation();
    }

    fn run_toolbar(&mut self, argv: Vec<String>, cx: &mut Context<Self>) {
        let reply = self.command(argv.clone(), None, Source::Toolbar, TOOLBAR_TIMEOUT, cx);
        let id = self.manifest.id.clone();
        cx.spawn(async move |_, _| {
            let body = reply.await;
            if body.get("ok").and_then(Value::as_bool) != Some(true) {
                log::warn!("[plugin {id}] toolbar {argv:?}: {body}");
            }
        })
        .detach();
    }

    // ── Drawing ─────────────────────────────────────────────────────────────

    fn render_toolbar(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.manifest.toolbar.is_empty() {
            return None;
        }
        let enabled = self.session.is_some();
        let mut strip = div()
            .flex_none()
            .h(px(28.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(2.))
            .overflow_hidden()
            .border_b_1()
            .border_color(border())
            .bg(bg_primary());
        for item in &self.manifest.toolbar {
            strip = match item {
                ToolbarItem::Separator => strip.child(div().flex_none().mx(px(4.)).w(px(1.)).h(px(14.)).bg(border())),
                ToolbarItem::Button { id, label, tooltip, command } => {
                    let argv = command.clone();
                    let tip = tooltip.clone().map(SharedString::from);
                    strip.child(
                        div()
                            .id(SharedString::from(format!("plugin-tool-{id}")))
                            .flex_none()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(4.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(TEXT_PRIMARY)
                            .when(!enabled, |d| d.opacity(0.4))
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .hover(|d| d.bg(bg_hover()))
                                    .on_click(cx.listener(move |this, _, _, cx| this.run_toolbar(argv.clone(), cx)))
                            })
                            .when_some(tip, |d, tip| d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)))
                            .child(label.clone()),
                    )
                }
            };
        }
        Some(strip)
    }

    /// The frame and the input: a canvas with its own hitbox and window-level mouse listeners.
    fn render_surface(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        let image = self.image.clone();
        let cursor = input::cursor(self.cursor);
        let dragging = self.pointer.pressed.is_some();
        let active = Rc::new(Cell::new(self.pointer.inside || dragging));
        canvas(
            {
                let entity = entity.clone();
                move |bounds, window, cx| {
                    let scale = window.scale_factor();
                    let _ = entity.update(cx, |pane, cx| pane.on_surface(bounds, scale, cx));
                    window.insert_hitbox(bounds, HitboxBehavior::Normal)
                }
            },
            move |bounds, hitbox, window, _| {
                window.set_cursor_style(cursor, &hitbox);
                if let Some(image) = image {
                    let size = image.size(0);
                    let fit = input::fit_contain(size.width.0 as u32, size.height.0 as u32, bounds);
                    let _ = window.paint_image(bounds, fit, Corners::default(), image, 0, false);
                }
                // Hitbox ids change every frame: a drag in progress follows the surface's new one.
                if dragging {
                    window.capture_pointer(hitbox.id);
                }
                let origin = bounds.origin;
                let id = hitbox.id;
                let (e, h, a) = (entity.clone(), hitbox.clone(), active.clone());
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    // Geometry too: a capture left over from a drag makes the surface "hovered" everywhere.
                    if phase == DispatchPhase::Bubble && bounds.contains(&ev.position) && h.is_hovered(window) {
                        a.set(true);
                        let _ = e.update(cx, |pane, cx| pane.on_mouse_down(ev, origin, id, window, cx));
                    }
                });
                let (e, h, a) = (entity.clone(), hitbox.clone(), active.clone());
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        // Hover too: an up over Settings or a popover covering the pane isn't the plugin's.
                        let inside = bounds.contains(&ev.position) && h.is_hovered(window);
                        if !inside && !a.get() {
                            return;
                        }
                        if let Ok(still_active) = e.update(cx, |pane, _| {
                            pane.on_mouse_up(ev, origin, inside);
                            pane.pointer.inside || pane.pointer.pressed.is_some()
                        }) {
                            a.set(still_active);
                        }
                    }
                });
                let (e, h, a) = (entity.clone(), hitbox.clone(), active);
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        // Geometry too: while the pointer is captured the surface counts as hovered everywhere.
                        let inside = bounds.contains(&ev.position) && h.is_hovered(window);
                        if !inside && !a.get() {
                            return;
                        }
                        let (ended, still_active) = e
                            .update(cx, |pane, _| {
                                let ended = pane.on_mouse_move(ev, origin, inside);
                                (ended, pane.pointer.inside || pane.pointer.pressed.is_some())
                            })
                            .unwrap_or((false, false));
                        a.set(still_active);
                        // The up never reached the window, so gpui keeps the capture: let it go.
                        if ended && window.captured_hitbox() == Some(h.id) {
                            window.release_pointer();
                        }
                    }
                });
                let (e, h) = (entity, hitbox);
                window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && h.should_handle_scroll(window) {
                        let _ = e.update(cx, |pane, _| pane.on_scroll(ev, origin));
                    }
                });
            },
        )
        .size_full()
    }

    /// Over the surface while there is nothing to show: "Starting…", or why it stopped with Restart.
    fn render_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        let base = || div().absolute().inset_0().flex().flex_col().items_center().justify_center().gap(px(10.)).p(px(16.)).bg(bg_primary());
        match &self.phase {
            Phase::Running => None,
            Phase::Starting if self.image.is_some() => None,
            Phase::Starting => Some(base().text_size(px(12.)).text_color(TEXT_MUTED).child(format!("Starting {}…", self.manifest.name))),
            Phase::Stopped { reason, stderr } => {
                let tail: Vec<String> = stderr.iter().rev().take(STDERR_SHOWN).rev().cloned().collect();
                Some(
                    base()
                        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(TEXT_PRIMARY).child(self.manifest.name.clone()))
                        .child(div().max_w(px(520.)).text_size(px(12.)).text_color(TEXT_MUTED).text_center().child(reason.clone()))
                        .when(!tail.is_empty(), |d| {
                            d.child(
                                div()
                                    .max_w(px(560.))
                                    .max_h(px(160.))
                                    .overflow_hidden()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .bg(bg_surface())
                                    .border_1()
                                    .border_color(border())
                                    .font_family("JetBrains Mono")
                                    .text_size(px(10.))
                                    .text_color(TEXT_MUTED)
                                    .children(tail.into_iter().map(|l| div().truncate().child(l))),
                            )
                        })
                        .child(
                            div()
                                .id("plugin-restart")
                                .px(px(14.))
                                .py(px(6.))
                                .rounded(px(5.))
                                .bg(ACCENT)
                                .text_color(bg_primary())
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(|d| d.opacity(0.85))
                                .child("Restart")
                                .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
                        ),
                )
            }
        }
    }
}

impl Render for PluginPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = self.render_toolbar(cx);
        let overlay = self.render_overlay(cx);
        div()
            .id("plugin-pane")
            .key_context("PluginPane")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(bg_primary())
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_key(proto::KeyKind::Down, &ev.keystroke, ev.is_held, cx)))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, cx| this.on_key(proto::KeyKind::Up, &ev.keystroke, false, cx)))
            .children(toolbar)
            .child(div().relative().flex_1().min_h_0().overflow_hidden().child(self.render_surface(cx)).children(overlay))
    }
}
