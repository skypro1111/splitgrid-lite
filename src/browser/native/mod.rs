//! Platform-neutral embedded browser surface (`WKWebView` on macOS, `WebView2` via `wry` on Windows).

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(super) use macos::Native;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(super) use windows::Native;

/// Page → pane notifications, posted from WebView callbacks (main thread) and
/// drained by the pane's task, outside any entity update.
#[derive(Debug)]
pub(super) enum Signal {
    /// Something may have changed (URL, title, history): re-read the page state.
    Sync,
    LoadStarted,
    LoadFinished,
    Ipc(String),
    /// window.open / target=_blank: Electron hands web links to the OS browser.
    OpenExternal(String),
    /// A click landed in the page.
    Focus,
}

/// Standard edit commands routed to the focused web page (no `objc2` in `browser/mod.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditAction {
    Copy,
    Cut,
    Paste,
    SelectAll,
    Undo,
    Redo,
}

/// What a page posts through `window.ipc` for the pane itself, not the bridge.
pub(super) const PANE_IPC_PREFIX: &str = "__sg_pane:";

/// Tells the pane about SPA navigations (history API, hash changes), which
/// WebKit / WebView2 navigation delegates may not report.
pub(super) const URL_HOOK_SCRIPT: &str = r#"(function () {
  if (window.__sgPaneHooks) return;
  window.__sgPaneHooks = true;
  var post = function () { try { window.ipc.postMessage('__sg_pane:url'); } catch (e) {} };
  ['pushState', 'replaceState'].forEach(function (k) {
    var orig = history[k];
    history[k] = function () { var r = orig.apply(this, arguments); post(); return r; };
  });
  addEventListener('popstate', post);
  addEventListener('hashchange', post);
})();"#;

pub(super) struct Options<'a> {
    pub url: &'a str,
    pub store_id: [u8; 16],
    pub scripts: &'a [String],
}
