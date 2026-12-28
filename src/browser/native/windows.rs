//! The WebView2 behind a browser pane on Windows: built by wry as a child HWND
//! of the gpui window, then driven through `wry` + `ICoreWebView2` for bounds,
//! visibility, navigation, DevTools, async JS eval (via IPC bridge), edit actions,
//! and native PNG screenshots (`CapturePreview`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::anyhow;
use futures::channel::{mpsc, oneshot};
use raw_window_handle::RawWindowHandle;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, ICoreWebView2, ICoreWebView2Controller,
};
use webview2_com::{CapturePreviewCompletedHandler, take_pwstr};
use windows::Win32::Foundation::{HGLOBAL, HWND};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::core::{BOOL, PWSTR};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebViewBuilder, WebViewExtWindows as _};

use super::{EditAction, Options, PANE_IPC_PREFIX, Signal, URL_HOOK_SCRIPT};

/// Prefix for async `eval()` replies routed back over `window.ipc.postMessage`.
const EVAL_IPC_PREFIX: &str = "__sg_pane:eval:";

/// Reports pointer clicks inside the WebView2 page so SplitGrid focuses this pane.
const FOCUS_HOOK_SCRIPT: &str = r#"(function () {
  if (window.__sgFocusHook) return;
  window.__sgFocusHook = true;
  addEventListener('pointerdown', function () {
    try { window.ipc.postMessage('__sg_pane:focus'); } catch (e) {}
  }, true);
})();"#;

type EvalMap = Arc<Mutex<HashMap<u64, oneshot::Sender<anyhow::Result<serde_json::Value>>>>>;
static NEXT_EVAL_ID: AtomicU64 = AtomicU64::new(1);

pub(in crate::browser) struct Native {
    webview: wry::WebView,
    _web_context: WebContext,
    core: ICoreWebView2,
    controller: ICoreWebView2Controller,
    parent_hwnd: Option<HWND>,
    loading: Arc<AtomicBool>,
    pending_evals: EvalMap,
    page_focused: Cell<bool>,
    shown: Cell<bool>,
    visible: Cell<bool>,
    size: Cell<(f64, f64)>,
    last_frame: Cell<Option<(f64, f64, f64, f64)>>,
    zoom: Cell<f64>,
    destroyed: Cell<bool>,
}

impl Native {
    pub fn new(window: &gpui_kit::Window, opts: Options<'_>, tx: mpsc::UnboundedSender<Signal>) -> anyhow::Result<Self> {
        let parent_hwnd = raw_window_handle::HasWindowHandle::window_handle(window).ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(HWND(w.hwnd.get() as *mut _)),
            _ => None,
        });

        let store_hex: String = opts.store_id.iter().map(|b| format!("{b:02x}")).collect();
        let data_dir = crate::platform::app_support_dir("SplitGrid").join("webview2").join(store_hex);
        let _ = std::fs::create_dir_all(&data_dir);
        let mut web_context = WebContext::new(Some(data_dir));

        let loading = Arc::new(AtomicBool::new(false));
        let pending_evals: EvalMap = Arc::new(Mutex::new(HashMap::new()));

        let (t_ipc, t_load, t_title, t_new, t_nav) = (tx.clone(), tx.clone(), tx.clone(), tx.clone(), tx);
        let loading_cb = loading.clone();
        let evals_cb = pending_evals.clone();

        let mut builder = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_url(if opts.url.is_empty() { "about:blank" } else { opts.url })
            .with_bounds(wry::Rect { position: LogicalPosition::new(0., 0.).into(), size: LogicalSize::new(1., 1.).into() })
            .with_visible(false)
            .with_focused(false)
            .with_devtools(true)
            .with_background_color((0x14, 0x14, 0x14, 0xff))
            .with_initialization_script(URL_HOOK_SCRIPT)
            .with_initialization_script(FOCUS_HOOK_SCRIPT)
            .with_ipc_handler(move |req| {
                let body = req.into_body();
                if let Some(rest) = body.strip_prefix(EVAL_IPC_PREFIX) {
                    if let Some((id_s, json)) = rest.split_once(':')
                        && let Ok(id) = id_s.parse::<u64>()
                        && let Some(sender) = evals_cb.lock().unwrap_or_else(|e| e.into_inner()).remove(&id)
                    {
                        let parsed = match serde_json::from_str::<serde_json::Value>(json) {
                            Ok(serde_json::Value::Object(mut obj)) => {
                                if obj.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
                                    Ok(obj.remove("value").unwrap_or(serde_json::Value::Null))
                                } else {
                                    let msg = obj.get("error").and_then(serde_json::Value::as_str).unwrap_or("script error");
                                    Err(anyhow!("{msg}"))
                                }
                            }
                            Ok(v) => Ok(v),
                            Err(e) => Err(anyhow!("bad JSON from the page: {e}")),
                        };
                        let _ = sender.send(parsed);
                    }
                    return;
                }
                let sig = match body.strip_prefix(PANE_IPC_PREFIX) {
                    Some("focus") => Signal::Focus,
                    Some(_) => Signal::Sync,
                    None => Signal::Ipc(body),
                };
                let _ = t_ipc.unbounded_send(sig);
            })
            .with_on_page_load_handler(move |ev, _url| {
                let sig = match ev {
                    PageLoadEvent::Started => {
                        loading_cb.store(true, Ordering::Relaxed);
                        Signal::LoadStarted
                    }
                    PageLoadEvent::Finished => {
                        loading_cb.store(false, Ordering::Relaxed);
                        Signal::LoadFinished
                    }
                };
                let _ = t_load.unbounded_send(sig);
            })
            .with_document_title_changed_handler(move |_| {
                let _ = t_title.unbounded_send(Signal::Sync);
            })
            .with_navigation_handler(move |_| {
                let _ = t_nav.unbounded_send(Signal::Sync);
                true
            })
            .with_new_window_req_handler(move |url, _features| {
                let _ = t_new.unbounded_send(Signal::OpenExternal(url));
                NewWindowResponse::Deny
            });

        for script in opts.scripts {
            builder = builder.with_initialization_script(script.as_str());
        }

        let webview = builder.build_as_child(window).map_err(|e| anyhow!("creating WebView2: {e}"))?;
        let core = webview.webview();
        let controller = webview.controller();
        let _ = webview.set_visible(false);

        Ok(Self {
            webview,
            _web_context: web_context,
            core,
            controller,
            parent_hwnd,
            loading,
            pending_evals,
            page_focused: Cell::new(false),
            shown: Cell::new(false),
            visible: Cell::new(false),
            size: Cell::new((1024., 768.)),
            last_frame: Cell::new(None),
            zoom: Cell::new(1.0),
            destroyed: Cell::new(false),
        })
    }

    // ── Geometry & visibility ───────────────────────────────────────────────

    pub fn set_shown(&self, shown: bool) {
        if self.destroyed.get() {
            return;
        }
        if !shown && self.shown.get() {
            self.last_frame.set(None);
            self.release_keyboard();
            let _ = self.webview.set_visible(false);
            self.visible.set(false);
        }
        self.shown.set(shown);
    }

    pub fn set_dimmed(&self, _dimmed: bool) {
        // WebView2 child HWNDs don't support per-control alpha; focus indicator is drawn on the pane frame.
    }

    pub fn place(&self, x: f64, y: f64, w: f64, h: f64) {
        if self.destroyed.get() {
            return;
        }
        self.size.set((w, h));
        if !self.shown.get() || w < 2. || h < 2. {
            self.last_frame.set(None);
            if self.visible.get() {
                self.release_keyboard();
                let _ = self.webview.set_visible(false);
                self.visible.set(false);
            }
            return;
        }
        if let Some((lx, ly, lw, lh)) = self.last_frame.get()
            && (lx - x).abs() < 0.25
            && (ly - y).abs() < 0.25
            && (lw - w).abs() < 0.25
            && (lh - h).abs() < 0.25
            && self.visible.get()
        {
            return;
        }
        let bounds = wry::Rect { position: LogicalPosition::new(x, y).into(), size: LogicalSize::new(w, h).into() };
        if let Err(e) = self.webview.set_bounds(bounds) {
            log::debug!("browser: set_bounds failed: {e}");
        }
        if !self.visible.get() {
            let _ = self.webview.set_visible(true);
            self.visible.set(true);
        }
        self.last_frame.set(Some((x, y, w, h)));
    }

    pub fn debug_frame(&self) -> String {
        let f = self.last_frame.get();
        format!("WebView2 frame={f:?} visible={}", self.visible.get())
    }

    pub fn viewport(&self) -> (f32, f32) {
        let (w, h) = self.size.get();
        let zoom = self.zoom.get().max(0.01);
        ((w / zoom) as f32, (h / zoom) as f32)
    }

    // ── Keyboard focus ──────────────────────────────────────────────────────

    pub fn set_page_focused(&self, focused: bool) {
        self.page_focused.set(focused);
        if !focused {
            self.release_keyboard();
        }
    }

    pub fn focus(&self) {
        if self.destroyed.get() || !self.visible.get() {
            return;
        }
        let _ = self.webview.focus();
    }

    pub fn release_keyboard(&self) {
        if self.webview.focus_parent().is_err()
            && let Some(parent) = self.parent_hwnd
        {
            // SAFETY: restoring Win32 focus to our own GPUI parent HWND.
            unsafe {
                let _ = SetFocus(Some(parent));
            }
        }
    }

    pub fn edit_command(&self, action: EditAction) -> bool {
        if self.destroyed.get() || !self.page_focused.get() {
            return false;
        }
        let cmd = match action {
            EditAction::Copy => "copy",
            EditAction::Cut => "cut",
            EditAction::Paste => "paste",
            EditAction::SelectAll => "selectAll",
            EditAction::Undo => "undo",
            EditAction::Redo => "redo",
        };
        let js = format!("try {{ document.execCommand('{cmd}'); }} catch (e) {{}}");
        self.webview.evaluate_script(&js).is_ok()
    }

    // ── Page ────────────────────────────────────────────────────────────────

    pub fn url(&self) -> String {
        let mut raw = PWSTR::null();
        // SAFETY: WebView2 allocates `raw` with CoTaskMemAlloc; `take_pwstr` converts and frees it.
        if unsafe { self.core.Source(&mut raw) }.is_ok() { take_pwstr(raw) } else { String::new() }
    }

    pub fn title(&self) -> String {
        let mut raw = PWSTR::null();
        // SAFETY: as in `url()`.
        if unsafe { self.core.DocumentTitle(&mut raw) }.is_ok() { take_pwstr(raw) } else { String::new() }
    }

    pub fn is_loading(&self) -> bool {
        self.loading.load(Ordering::Relaxed)
    }

    pub fn can_go_back(&self) -> bool {
        let mut b = BOOL(0);
        // SAFETY: COM getter writing to stack BOOL.
        unsafe { self.core.CanGoBack(&mut b) }.is_ok() && b.as_bool()
    }

    pub fn can_go_forward(&self) -> bool {
        let mut b = BOOL(0);
        // SAFETY: COM getter writing to stack BOOL.
        unsafe { self.core.CanGoForward(&mut b) }.is_ok() && b.as_bool()
    }

    pub fn load(&self, url: &str) {
        if let Err(e) = self.webview.load_url(url) {
            log::error!("browser: loading {url}: {e}");
        }
    }

    pub fn back(&self) {
        // SAFETY: COM call on live ICoreWebView2.
        let _ = unsafe { self.core.GoBack() };
    }

    pub fn forward(&self) {
        // SAFETY: COM call on live ICoreWebView2.
        let _ = unsafe { self.core.GoForward() };
    }

    pub fn reload(&self, _from_origin: bool) {
        // SAFETY: COM call on live ICoreWebView2.
        let _ = unsafe { self.core.Reload() };
    }

    pub fn stop(&self) {
        // SAFETY: COM call on live ICoreWebView2.
        let _ = unsafe { self.core.Stop() };
    }

    pub fn set_zoom(&self, factor: f64) {
        if self.destroyed.get() || (self.zoom.get() - factor).abs() < 1e-6 {
            return;
        }
        self.zoom.set(factor);
        let _ = self.webview.zoom(factor);
    }

    pub fn devtools_open(&self) -> bool {
        self.webview.is_devtools_open()
    }

    pub fn toggle_devtools(&self) {
        self.webview.open_devtools();
    }

    pub fn undock_devtools(&self) -> bool {
        // WebView2 DevTools always opens in its own detached window.
        true
    }

    /// Run `script` in the page (awaiting Promises) and resolve with its JSON value over IPC.
    pub fn eval(&self, script: &str) -> oneshot::Receiver<anyhow::Result<serde_json::Value>> {
        let (tx, rx) = oneshot::channel();
        if self.destroyed.get() {
            let _ = tx.send(Err(anyhow!("webview destroyed")));
            return rx;
        }
        let id = NEXT_EVAL_ID.fetch_add(1, Ordering::Relaxed);
        self.pending_evals.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        let src_json = serde_json::to_string(script).unwrap_or_else(|_| "\"\"".into());
        let wrapper = format!(
            "(async function(){{\
               try {{\
                 const __v = await (0, eval)({src_json});\
                 let __out;\
                 try {{ __out = JSON.stringify({{ ok: true, value: __v === undefined ? null : __v }}); }}\
                 catch (e) {{ __out = JSON.stringify({{ ok: true, value: String(__v) }}); }}\
                 window.ipc.postMessage('{EVAL_IPC_PREFIX}{id}:' + __out);\
               }} catch (err) {{\
                 const __msg = err && err.message ? String(err.message) : String(err);\
                 window.ipc.postMessage('{EVAL_IPC_PREFIX}{id}:' + JSON.stringify({{ ok: false, error: __msg }}));\
               }}\
             }})();"
        );
        if let Err(e) = self.webview.evaluate_script(&wrapper)
            && let Some(sender) = self.pending_evals.lock().unwrap_or_else(|e| e.into_inner()).remove(&id)
        {
            let _ = sender.send(Err(anyhow!("evaluate_script failed: {e}")));
        }
        rx
    }

    /// Native PNG screenshot via `ICoreWebView2::CapturePreview` into an in-memory COM `IStream`.
    pub fn snapshot(&self) -> oneshot::Receiver<anyhow::Result<Vec<u8>>> {
        let (tx, rx) = oneshot::channel();
        if self.destroyed.get() {
            let _ = tx.send(Err(anyhow!("webview destroyed")));
            return rx;
        }
        let stream = match unsafe { CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()), true) } {
            Ok(s) => s,
            Err(e) => {
                let _ = tx.send(Err(anyhow!("CreateStreamOnHGlobal failed: {e}")));
                return rx;
            }
        };
        let stream_cb = stream.clone();
        let tx = Rc::new(RefCell::new(Some(tx)));
        let tx_cb = tx.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |hr| {
            let Some(tx) = tx_cb.borrow_mut().take() else { return Ok(()) };
            if let Err(e) = hr {
                let _ = tx.send(Err(anyhow!("CapturePreview failed: {e}")));
                return Ok(());
            }
            let bytes = read_com_stream(&stream_cb);
            let _ = tx.send(bytes);
            Ok(())
        }));
        // SAFETY: COM call on live ICoreWebView2 with valid IStream and completion handler.
        if let Err(e) = unsafe { self.core.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler) }
            && let Some(tx) = tx.borrow_mut().take()
        {
            let _ = tx.send(Err(anyhow!("CapturePreview failed: {e}")));
        }
        rx
    }

    pub fn destroy(&self) {
        if self.destroyed.replace(true) {
            return;
        }
        self.release_keyboard();
        let _ = self.webview.set_visible(false);
        self.visible.set(false);
        // SAFETY: closing the WebView2 controller on teardown.
        let _ = unsafe { self.controller.Close() };
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.destroy();
    }
}

fn read_com_stream(stream: &windows::Win32::System::Com::IStream) -> anyhow::Result<Vec<u8>> {
    // SAFETY: Stat + Seek + Read on a valid COM IStream returned by CreateStreamOnHGlobal.
    unsafe {
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).map_err(|e| anyhow!("IStream::Stat: {e}"))?;
        let total = stat.cbSize as usize;
        stream.Seek(0, STREAM_SEEK_SET, None).map_err(|e| anyhow!("IStream::Seek: {e}"))?;
        let mut out = vec![0u8; total];
        let mut offset = 0usize;
        while offset < total {
            let mut read_now = 0u32;
            let chunk = (total - offset).min(u32::MAX as usize) as u32;
            let hr = stream.Read(out[offset..].as_mut_ptr().cast(), chunk, Some(&mut read_now));
            if hr.is_err() || read_now == 0 {
                break;
            }
            offset += read_now as usize;
        }
        out.truncate(offset);
        Ok(out)
    }
}
