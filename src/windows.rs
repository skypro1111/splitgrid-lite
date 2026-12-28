//! One window per environment (as in the Electron app): what the windows
//! share, which environment each one shows, and opening a new one.
//!
//! Two windows on the same environment would overwrite each other's state
//! file, so opening an environment that is already open brings its window
//! forward instead.
//!
//! The open windows (environment, frame, mode, display, which is in front) are
//! kept in `native-settings.json` and reopened at startup; the rules for what
//! is saved when are in `crate::window_state`.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::*;
use serde_json::json;

use crate::agent::AgentConfig;
use crate::agent::server::Request;
use crate::app::AppView;
use crate::model::connections::ConnectionStore;
use crate::model::store::{Store, WindowMode};
use crate::window_state::{Geometry, Planned, Tracker};

/// A move or resize is saved once the window stays put this long.
const BOUNDS_SAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// What every window shares: the data directory, the saved connections, the agent bridge.
#[derive(Clone)]
pub struct Shared {
    pub store: Store,
    pub connections: Arc<Mutex<ConnectionStore>>,
    pub agent: Option<Rc<AgentConfig>>,
}

impl Global for Shared {}

/// The open windows and the environment each shows, frontmost first. Any handle: the first
/// window's root is gpui-kit's `Root` wrapping the AppView (see [`app_view`]).
#[derive(Default)]
struct EnvWindows {
    tracker: Tracker<AnyWindowHandle>,
    /// The debounced save after a move or resize.
    save_task: Option<Task<()>>,
}

impl Global for EnvWindows {}

pub fn init(shared: Shared, requests: Option<UnboundedReceiver<Request>>, cx: &mut App) {
    cx.set_global(shared);
    let mut windows = EnvWindows::default();
    windows.tracker.mark_saved(cx.global::<Shared>().store.settings().open_windows);
    cx.set_global(windows);
    // However the app quits (the last window closing, a signal, an AppleEvent, logout): the
    // list as it is now. gpui runs this before it drops the windows, whose releases then save nothing.
    cx.on_app_quit(|cx| {
        let w = cx.global_mut::<EnvWindows>();
        w.save_task = None;
        let last = w.tracker.quit();
        write(last, cx);
        async {}
    })
    .detach();
    // Agents' requests go to the window that holds the calling terminal.
    if let Some(mut requests) = requests {
        cx.spawn(async move |cx| {
            while let Some(req) = requests.next().await {
                cx.update(|cx| dispatch(req, cx));
            }
        })
        .detach();
    }
}

fn dispatch(req: Request, cx: &mut App) {
    let terminal = req.body["terminal"].as_str().or_else(|| req.query("terminal")).map(str::to_owned).unwrap_or_default();
    let handles: Vec<AnyWindowHandle> = cx.global::<EnvWindows>().tracker.iter().map(|(h, _)| h).collect();
    let owner = handles.into_iter().find_map(|h| app_view(h, cx).filter(|v| v.read(cx).owns_terminal(&terminal)).map(|v| (h, v)));
    match owner {
        Some((handle, view)) => {
            let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.handle_agent_request(req, window, cx)));
        }
        // Hooks from a terminal that's gone: nothing to do. Commands: say so.
        None if req.kind == "hook" => req.respond(json!({})),
        // History is gated before anything else, even for a terminal no window holds.
        None if req.kind == "history" => crate::agent::history_cmd::handle_unowned(req, cx),
        None => req.respond(json!({ "ok": false, "error": "unknown_terminal", "message": "cannot locate the calling terminal's workspace" })),
    }
}

/// The AppView a window shows: its root, or the root inside gpui-kit's `Root`.
pub(crate) fn app_view(handle: AnyWindowHandle, cx: &mut App) -> Option<Entity<AppView>> {
    let root = handle.update(cx, |root, _, _| root).ok()?;
    if let Ok(view) = root.clone().downcast::<AppView>() {
        return Some(view);
    }
    root.downcast::<gpui_kit::base::Root>().ok()?.read(cx).view().clone().downcast::<AppView>().ok()
}

/// The window showing `env`, if any.
pub fn window_for(env: &str, cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<EnvWindows>()?.tracker.iter().find(|(_, e)| *e == env).map(|(h, _)| h)
}

/// Environments open in windows other than `except`.
pub fn open_elsewhere(except: AnyWindowHandle, cx: &App) -> Vec<String> {
    cx.try_global::<EnvWindows>()
        .map(|w| w.tracker.iter().filter(|(h, _)| *h != except).map(|(_, e)| e.to_owned()).collect())
        .unwrap_or_default()
}

/// Redraw every open window (e.g. after a shared app-setting like `muteAll` changed remotely).
pub fn notify_all(cx: &mut App) {
    let handles: Vec<AnyWindowHandle> = cx.try_global::<EnvWindows>().map(|w| w.tracker.iter().map(|(h, _)| h).collect()).unwrap_or_default();
    for h in handles {
        if let Some(v) = app_view(h, cx) {
            let _ = h.update(cx, |_, _, cx| v.update(cx, |_, cx| cx.notify()));
        }
    }
}

/// Propagate a local `muteAll` toggle from `source_env` to every other open window:
/// redraw its UI immediately and forward `ToProducer::MuteAll` to its remote producer if streaming.
pub fn sync_local_mute_all(source_env: &str, muted: bool, cx: &mut App) {
    let handles: Vec<(AnyWindowHandle, String)> =
        cx.try_global::<EnvWindows>().map(|w| w.tracker.iter().map(|(h, e)| (h, e.to_owned())).collect()).unwrap_or_default();
    for (h, env) in handles {
        if env == source_env {
            continue;
        }
        if let Some(v) = app_view(h, cx) {
            let _ = h.update(cx, |_, _, cx| {
                v.update(cx, |view, cx| {
                    view.manager.draft.remove("muteAll");
                    view.remote_send_mute_all(muted);
                    cx.notify();
                })
            });
        }
    }
}

/// Record which environment a window shows (on open and on every switch), and save the list.
pub fn set_env(handle: AnyWindowHandle, env: &str, cx: &mut App) {
    let w = cx.global_mut::<EnvWindows>();
    w.tracker.set_env(handle, env);
    let list = w.tracker.pending();
    write(list, cx);
}

/// The window's view is gone. Saves nothing: a window the user closed was taken off the
/// list by [`closed`] already, and at a quit every window goes but the list must stay.
pub fn forget(handle: AnyWindowHandle, cx: &mut App) {
    if let Some(w) = cx.try_global::<EnvWindows>().is_some().then(|| cx.global_mut::<EnvWindows>()) {
        w.tracker.forget(handle);
    }
}

/// A window was closed (gpui's `on_window_closed`, which runs before the window's view is
/// released); `app_quits`: it was the last window, and main.rs quits next. Closing one of
/// several takes it off the saved list; the last one stays on it.
pub fn closed(id: WindowId, app_quits: bool, cx: &mut App) {
    let Some(w) = cx.try_global::<EnvWindows>().is_some().then(|| cx.global_mut::<EnvWindows>()) else { return };
    let Some(handle) = w.tracker.iter().map(|(h, _)| h).find(|h| h.window_id() == id) else { return };
    w.save_task = None;
    let list = w.tracker.closed(handle, app_quits);
    write(list, cx);
}

/// Follow a window's frame, mode, display and activation (from `AppView::new`).
pub fn watch(window: &mut Window, cx: &mut Context<AppView>) -> Vec<Subscription> {
    let handle = window.window_handle();
    let g = geometry(window, cx);
    cx.global_mut::<EnvWindows>().tracker.set_geometry(handle, g);
    write_pending(cx);
    vec![
        // Moves, resizes, zoom and fullscreen: saved once the window stays put.
        cx.observe_window_bounds(window, move |_, window, cx| {
            let g = geometry(window, cx);
            let task = cx.spawn(async move |_, cx| {
                cx.background_executor().timer(BOUNDS_SAVE_DELAY).await;
                cx.update(write_pending);
            });
            let w = cx.global_mut::<EnvWindows>();
            w.tracker.set_geometry(handle, g);
            w.save_task = Some(task);
        }),
        // Fires on deactivation too: only the window becoming active comes in front.
        cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                crate::presence::record_lite_interaction();
                cx.global_mut::<EnvWindows>().tracker.activated(handle);
                write_pending(cx);
            }
        }),
    ]
}

fn geometry(window: &Window, cx: &App) -> Geometry {
    // macOS reports Windowed or Fullscreen (with the frame it returns to); a zoomed
    // window is Windowed with the zoomed frame, so look at is_maximized as well.
    let (mode, b) = match window.window_bounds() {
        WindowBounds::Fullscreen(b) => (WindowMode::Fullscreen, b),
        WindowBounds::Maximized(b) => (WindowMode::Maximized, b),
        WindowBounds::Windowed(b) if window.is_maximized() => (WindowMode::Maximized, b),
        WindowBounds::Windowed(b) => (WindowMode::Windowed, b),
    };
    let bounds = crate::model::store::SavedBounds {
        x: b.origin.x.as_f32(),
        y: b.origin.y.as_f32(),
        w: b.size.width.as_f32(),
        h: b.size.height.as_f32(),
    };
    Geometry { bounds, mode, display: window.display(cx).and_then(|d| d.uuid().ok()).map(|u| u.to_string()) }
}

fn write_pending(cx: &mut App) {
    let list = cx.global_mut::<EnvWindows>().tracker.pending();
    write(list, cx);
}

fn write(list: Option<Vec<crate::model::store::SavedWindow>>, cx: &App) {
    if let Some(list) = list {
        let store = cx.global::<Shared>().store.clone();
        crate::model::store::enqueue_io(move || {
            if let Err(e) = store.save_open_windows(&list) {
                log::error!("saving the open windows: {e:#}");
            }
        });
    }
}

/// Reopen the windows open when Lite last went away (`openWindows`), each on its environment,
/// frame and display, and bring the frontmost forward. False: none could be, open as before.
pub fn restore(cx: &mut App) -> bool {
    let store = cx.global::<Shared>().store.clone();
    let saved = store.settings().open_windows;
    if saved.is_empty() {
        return false;
    }
    let envs: Vec<String> = store.list_envs().into_iter().map(|e| e.id).collect();
    let displays = cx.displays();
    let info: Vec<crate::window_state::Display> = displays
        .iter()
        .map(|d| {
            let size = d.bounds().size;
            crate::window_state::Display { uuid: d.uuid().ok().map(|u| u.to_string()), width: size.width.as_f32(), height: size.height.as_f32() }
        })
        .collect();
    // Nothing is written while the windows open one by one (a crash halfway would shorten
    // the list); the whole set is written once they are all open.
    cx.global_mut::<EnvWindows>().tracker.hold(true);
    let mut front = None;
    for Planned { env, placement } in crate::window_state::plan(&saved, &envs, &info) {
        let mut opts = options(cx);
        if let Some(p) = placement {
            let b = Bounds::new(point(px(p.bounds.x), px(p.bounds.y)), size(px(p.bounds.w), px(p.bounds.h)));
            // Maximized (zoomed) goes back as a plain window at the zoomed frame: macOS keeps no
            // smaller frame to return to, and gpui's `zoom:` on a window already at that frame toggles it out.
            opts.window_bounds = Some(if p.mode == WindowMode::Fullscreen { WindowBounds::Fullscreen(b) } else { WindowBounds::Windowed(b) });
            opts.display_id = Some(displays[p.display].id());
        }
        // The first window as main.rs always opened it (inside gpui-kit's Root), the others as open_env does.
        let opened = if front.is_none() {
            gpui_kit::open_window(opts, cx, |window, cx| cx.new(|cx| AppView::new(Some(env), window, cx))).map(|(h, _)| h)
        } else {
            cx.open_window(opts, |window, cx| cx.new(|cx| AppView::new(Some(env), window, cx))).map(Into::into)
        };
        match opened {
            Ok(h) => front = Some(h),
            Err(e) => log::error!("reopening a window: {e:#}"),
        }
    }
    cx.global_mut::<EnvWindows>().tracker.hold(false);
    let Some(front) = front else { return false };
    let _ = front.update(cx, |_, window, _| window.activate_window());
    cx.global_mut::<EnvWindows>().tracker.activated(front);
    write_pending(cx);
    true
}

pub fn options(cx: &App) -> WindowOptions {
    // Each new window a little down and right of the last, like macOS cascades.
    let n = cx.try_global::<EnvWindows>().map_or(0, |w| w.tracker.len()) as f32;
    let mut bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
    bounds.origin += point(px(28. * n), px(28. * n));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // Like Electron's `hiddenInset`: the traffic lights sit inside our title strip.
        titlebar: Some(TitlebarOptions {
            title: Some("SplitGrid".into()),
            appears_transparent: true,
            // 14px lights with 10px above: their centre is 17px down, the middle of the 34px strip
            // (chrome::TITLE_H), as far from the window's top edge as from the strip's bottom line.
            traffic_light_position: Some(point(px(14.), px(10.))),
        }),
        window_min_size: Some(size(px(900.), px(600.))),
        ..Default::default()
    }
}

/// Show `env` in its own window: bring its window forward when it has one,
/// else open one. `None` creates a new environment for the new window.
pub fn open_env(env: Option<String>, cx: &mut App) {
    if let Some(handle) = env.as_deref().and_then(|e| window_for(e, cx)) {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let env = match env {
        Some(e) => e,
        None => {
            let store = &cx.global::<Shared>().store;
            let name = format!("Environment {}", store.list_envs().len() + 1);
            match store.create_env(&name) {
                Ok(id) => id,
                Err(e) => {
                    log::error!("creating an environment: {e:#}");
                    return;
                }
            }
        }
    };
    if let Err(e) = cx.open_window(options(cx), |window, cx| cx.new(|cx| AppView::new(Some(env), window, cx))) {
        log::error!("opening a window: {e:#}");
    }
}

/// A clicked agent notification: bring the app and its environment's window
/// forward (reopening it if it was closed), then show the workspace and terminal.
pub fn reveal_terminal(target: crate::agent::notify::Target, cx: &mut App) {
    cx.activate(true);
    if window_for(&target.env, cx).is_none() {
        if !cx.global::<Shared>().store.list_envs().iter().any(|e| e.id == target.env) {
            return;
        }
        open_env(Some(target.env.clone()), cx);
    }
    let Some(handle) = window_for(&target.env, cx) else { return };
    let Some(view) = app_view(handle, cx) else { return };
    let _ = handle.update(cx, |_, window, cx| {
        window.activate_window();
        view.update(cx, |view, cx| view.reveal_terminal(&target.workspace, &target.terminal, window, cx));
    });
}
