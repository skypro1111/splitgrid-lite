//! Live interactive mirror of embedded `BrowserPane`s for SplitGrid Remote.
//!
//! Captures PNG snapshots from `WKWebView` / `WebView2`, downscales and encodes
//! them to JPEG off the UI thread, skips unchanged frames via SHA-256 hash so
//! idle pages consume zero bandwidth, and translates remote click/scroll/type/
//! key/navigation actions back into the live pane.

use std::io::Cursor;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui_kit::*;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use sha2::{Digest as _, Sha256};

use super::client::ToProducer;
use super::messages::{self, BrowserAction, BrowserReq};
use crate::app::AppView;
use crate::model::workspace::ContentType;

/// Capture cadence while at least one viewer has a browser pane open.
const MIRROR_TICK: Duration = Duration::from_millis(350);
/// Short settle delay after an interactive click/scroll/type before pushing a fresh frame.
const ACTION_REFRESH_DELAY: Duration = Duration::from_millis(140);
/// Default maximum encoded JPEG width (in pixels) when the viewer omits `maxWidth`.
const DEFAULT_MAX_WIDTH: u32 = 1024;
const MIN_MAX_WIDTH: u32 = 240;
const MAX_MAX_WIDTH: u32 = 1440;
/// Raw JPEG byte budget (≤ 480 KiB raw keeps base64 safely below the 720 KiB protocol cap).
const MAX_RAW_JPEG_BYTES: usize = 480 * 1024;

pub(crate) struct EncodedFrame {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Decode a native PNG snapshot, downscale to at most `max_width` preserving aspect ratio,
/// and encode as JPEG within [`MAX_RAW_JPEG_BYTES`].
pub(crate) fn encode_jpeg_frame(png_bytes: &[u8], max_width: u32) -> Result<EncodedFrame> {
    let max_w = max_width.clamp(MIN_MAX_WIDTH, MAX_MAX_WIDTH);
    let img = image::load_from_memory(png_bytes).context("decoding browser snapshot")?;
    let resized = if img.width() > max_w {
        let new_h = ((img.height() as u64 * max_w as u64) / img.width().max(1) as u64).max(1) as u32;
        img.resize_exact(max_w, new_h, FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let (mut width, mut height) = (rgb.width(), rgb.height());
    let mut jpeg = encode_rgb_jpeg(&rgb, 78)?;
    if jpeg.len() > MAX_RAW_JPEG_BYTES {
        jpeg = encode_rgb_jpeg(&rgb, 56)?;
    }
    if jpeg.len() > MAX_RAW_JPEG_BYTES && width > 720 {
        let new_w = 720u32;
        let new_h = ((height as u64 * new_w as u64) / width.max(1) as u64).max(1) as u32;
        let smaller = image::DynamicImage::ImageRgb8(rgb).resize_exact(new_w, new_h, FilterType::Triangle).to_rgb8();
        width = smaller.width();
        height = smaller.height();
        jpeg = encode_rgb_jpeg(&smaller, 54)?;
    }
    Ok(EncodedFrame { jpeg, width, height })
}

fn encode_rgb_jpeg(rgb: &image::RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(64 * 1024);
    let mut enc = JpegEncoder::new_with_quality(Cursor::new(&mut out), quality);
    enc.encode_image(rgb).context("encoding browser JPEG")?;
    Ok(out)
}

fn hash_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// JS snippet that clicks the element at normalized viewport coordinates `(x_frac, y_frac)`,
/// walking into open shadow roots and focusing editable targets when clicked.
pub(crate) fn point_click_script(x_frac: f64, y_frac: f64) -> String {
    let xf = x_frac.clamp(0.0, 1.0);
    let yf = y_frac.clamp(0.0, 1.0);
    format!(
        r#"(() => {{
  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 1);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 1);
  const x = Math.max(0, Math.min(vw - 1, Math.round(vw * {xf})));
  const y = Math.max(0, Math.min(vh - 1, Math.round(vh * {yf})));
  let el = document.elementFromPoint(x, y);
  while (el && el.shadowRoot) {{
    const inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }}
  if (!el) return false;
  const opts = {{ bubbles: true, cancelable: true, composed: true, view: window, clientX: x, clientY: y, button: 0, buttons: 1 }};
  try {{ el.dispatchEvent(new PointerEvent('pointerdown', {{ ...opts, pointerId: 1, pointerType: 'mouse', isPrimary: true }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mousedown', opts));
  const target = (el.closest && el.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], button, a, [role="button"], [tabindex]')) || el;
  if (target && typeof target.focus === 'function') {{
    try {{ target.focus({{ preventScroll: true }}); }} catch {{ try {{ target.focus(); }} catch {{}} }}
  }}
  try {{ el.dispatchEvent(new PointerEvent('pointerup', {{ ...opts, buttons: 0, pointerId: 1, pointerType: 'mouse', isPrimary: true }})); }} catch {{}}
  el.dispatchEvent(new MouseEvent('mouseup', {{ ...opts, buttons: 0 }}));
  el.dispatchEvent(new MouseEvent('click', {{ ...opts, buttons: 0 }}));
  return true;
}})()"#
    )
}

/// JS snippet that scrolls the nearest scrollable container under `(x_frac, y_frac)`,
/// falling back to `window.scrollBy(dx, dy)`.
pub(crate) fn point_scroll_script(x_frac: f64, y_frac: f64, dx: f64, dy: f64) -> String {
    let xf = x_frac.clamp(0.0, 1.0);
    let yf = y_frac.clamp(0.0, 1.0);
    let dx = dx.clamp(-10_000.0, 10_000.0);
    let dy = dy.clamp(-10_000.0, 10_000.0);
    format!(
        r#"(() => {{
  const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 1);
  const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 1);
  const x = Math.max(0, Math.min(vw - 1, Math.round(vw * {xf})));
  const y = Math.max(0, Math.min(vh - 1, Math.round(vh * {yf})));
  const dx = {dx};
  const dy = {dy};
  let el = document.elementFromPoint(x, y);
  while (el && el !== document.body && el !== document.documentElement) {{
    const st = window.getComputedStyle(el);
    const canY = Math.abs(dy) > 0.1 && (st.overflowY === 'auto' || st.overflowY === 'scroll' || st.overflowY === 'overlay') && el.scrollHeight > el.clientHeight + 1;
    const canX = Math.abs(dx) > 0.1 && (st.overflowX === 'auto' || st.overflowX === 'scroll' || st.overflowX === 'overlay') && el.scrollWidth > el.clientWidth + 1;
    if (canY || canX) {{
      el.scrollBy(dx, dy);
      return true;
    }}
    el = el.parentElement;
  }}
  window.scrollBy(dx, dy);
  return true;
}})()"#
    )
}

impl AppView {
    /// Called by `src/browser/panes.rs` when a browser pane navigates, finishes loading, or changes title.
    pub(crate) fn remote_on_browser_event(&mut self, pane_id: &str, capture_now: bool, cx: &mut Context<Self>) {
        if self.remote.running.is_none() {
            return;
        }
        self.remote_sync(cx);
        if capture_now && self.remote.browser_viewers.contains_key(pane_id) {
            self.capture_browser_frame(pane_id.to_owned(), None, cx);
        }
    }

    /// Handle interactive browser mirror control frames from the relay.
    pub(super) fn remote_browser(&mut self, req: BrowserReq, window: &mut Window, cx: &mut Context<Self>) {
        let control = self.remote.cfg.env(&self.env_id).control;
        let is_browser = |this: &Self, pane_id: &str| {
            this.state.workspaces.iter().any(|w| w.container(pane_id).is_some_and(|c| c.content.kind == ContentType::Browser))
        };
        match req {
            BrowserReq::Open { viewer_id, pane_id, max_width } => {
                if !is_browser(self, &pane_id) {
                    return;
                }
                // Ensure the WebView entity exists even if the browser lives in an inactive workspace.
                let _ = self.open_browser_pane(&pane_id, window, cx);
                let width = max_width.unwrap_or(DEFAULT_MAX_WIDTH).clamp(MIN_MAX_WIDTH, MAX_MAX_WIDTH);
                self.remote.browser_viewers.entry(pane_id.clone()).or_default().insert(viewer_id.clone(), width);
                self.ensure_browser_mirror_ticker(cx);
                self.capture_browser_frame(pane_id, Some(viewer_id), cx);
            }
            BrowserReq::Close { viewer_id, pane_id } => {
                let empty = if let Some(vs) = self.remote.browser_viewers.get_mut(&pane_id) {
                    vs.remove(&viewer_id);
                    vs.is_empty()
                } else {
                    true
                };
                if empty {
                    self.remote.browser_viewers.remove(&pane_id);
                    self.remote.browser_last_frame.remove(&pane_id);
                    self.remote.browser_in_flight.remove(&pane_id);
                }
                if self.remote.browser_viewers.is_empty() {
                    self.remote.browser_ticker = None;
                }
            }
            BrowserReq::Action { pane_id, action } => {
                if !control || !is_browser(self, &pane_id) || !self.remote.browser_viewers.contains_key(&pane_id) {
                    return;
                }
                let Some(pane) = self.browser_pane(&pane_id) else { return };
                match action {
                    BrowserAction::Click { x, y } => {
                        let script = point_click_script(x, y);
                        pane.update(cx, |p, cx| p.eval(&script, cx)).detach();
                    }
                    BrowserAction::Scroll { x, y, dx, dy } => {
                        let script = point_scroll_script(x, y, dx, dy);
                        pane.update(cx, |p, cx| p.eval(&script, cx)).detach();
                    }
                    BrowserAction::Type { text } => {
                        let script = crate::browser::bridge::type_script(&text);
                        pane.update(cx, |p, cx| p.eval(&script, cx)).detach();
                    }
                    BrowserAction::Key { key } => {
                        let (k, mods) = crate::browser::bridge::parse_key_combo(&key).unwrap_or((key, Vec::new()));
                        let script = crate::browser::bridge::press_script(&k, &mods);
                        pane.update(cx, |p, cx| p.eval(&script, cx)).detach();
                    }
                    BrowserAction::Navigate { url } => {
                        pane.update(cx, |p, cx| p.navigate(&url, cx));
                    }
                    BrowserAction::Back => {
                        pane.update(cx, |p, cx| p.back(cx));
                    }
                    BrowserAction::Forward => {
                        pane.update(cx, |p, cx| p.forward(cx));
                    }
                    BrowserAction::Reload => {
                        pane.update(cx, |p, cx| p.reload(cx));
                    }
                }
                // Schedule a quick follow-up frame so the user sees the click/scroll/type result promptly.
                let pid = pane_id.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(ACTION_REFRESH_DELAY).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.remote.browser_viewers.contains_key(&pid) {
                            this.capture_browser_frame(pid, None, cx);
                        }
                    });
                })
                .detach();
            }
            BrowserReq::ResetAll => {
                self.remote_clear_browser_mirrors();
            }
        }
    }

    pub(super) fn remote_clear_browser_mirrors(&mut self) {
        self.remote.browser_viewers.clear();
        self.remote.browser_last_frame.clear();
        self.remote.browser_in_flight.clear();
        self.remote.browser_ticker = None;
    }

    fn ensure_browser_mirror_ticker(&mut self, cx: &mut Context<Self>) {
        if self.remote.browser_ticker.is_some() {
            return;
        }
        self.remote.browser_ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MIRROR_TICK).await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.remote.running.is_none() || this.remote.browser_viewers.is_empty() {
                        this.remote.browser_ticker = None;
                        return false;
                    }
                    let panes: Vec<String> = this.remote.browser_viewers.keys().cloned().collect();
                    for pid in panes {
                        this.capture_browser_frame(pid, None, cx);
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Capture one frame of `pane_id`, encode it off the UI thread, and send `browserFrame` if changed (or forced).
    fn capture_browser_frame(&mut self, pane_id: String, force_viewer: Option<String>, cx: &mut Context<Self>) {
        let Some(run) = &self.remote.running else { return };
        let Some(viewers) = self.remote.browser_viewers.get(&pane_id) else { return };
        let Some(pane) = self.browser_pane(&pane_id) else { return };
        if force_viewer.is_none() && self.remote.browser_in_flight.contains(&pane_id) {
            return;
        }

        let max_width = viewers.values().copied().max().unwrap_or(DEFAULT_MAX_WIDTH);
        let (url, title, loading, can_back, can_forward, vw, vh, shot_task) = pane.update(cx, |p, cx| {
            let url = p.url();
            let t = p.title();
            let title = if t.is_empty() { url.clone() } else { t };
            let (vw, vh) = p.viewport();
            (url, title, p.is_loading(), p.can_back(), p.can_forward(), vw, vh, p.screenshot(cx))
        });
        let tx = run.tx.clone();
        let prev_sig = self.remote.browser_last_frame.get(&pane_id).cloned();
        let meta = (url.clone(), title.clone(), loading, can_back, can_forward);

        self.remote.browser_in_flight.insert(pane_id.clone());
        cx.spawn(async move |this, cx| {
            let shot = shot_task.await;
            let result = match shot {
                Ok(png) if !png.is_empty() => {
                    let meta_for_bg = meta.clone();
                    let force = force_viewer.is_some();
                    cx.background_executor()
                        .spawn(async move {
                            let png_hash = hash_bytes(&png);
                            if !force && prev_sig.as_ref().is_some_and(|(h, m)| *h == png_hash && *m == meta_for_bg) {
                                return Ok(None);
                            }
                            let encoded = encode_jpeg_frame(&png, max_width)?;
                            Ok(Some((png_hash, encoded)))
                        })
                        .await
                }
                Ok(_) => Ok(None),
                Err(e) => Err(e),
            };

            let _ = this.update(cx, |this, _| {
                this.remote.browser_in_flight.remove(&pane_id);
                if !this.remote.browser_viewers.contains_key(&pane_id) {
                    return;
                }
                match result {
                    Ok(Some((png_hash, encoded))) => {
                        this.remote.browser_last_frame.insert(pane_id.clone(), (png_hash, meta));
                        let frame = messages::browser_frame(
                            &pane_id,
                            force_viewer.as_deref(),
                            &url,
                            &title,
                            loading,
                            can_back,
                            can_forward,
                            (vw.round().max(0.) as u32).clamp(1, 8192),
                            (vh.round().max(0.) as u32).clamp(1, 8192),
                            encoded.width,
                            encoded.height,
                            &encoded.jpeg,
                        );
                        let _ = tx.send(ToProducer::BrowserFrame(frame));
                    }
                    Ok(None) => {}
                    Err(e) => log::debug!("[remote] browser mirror snapshot {pane_id}: {e:#}"),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{MAX_RAW_JPEG_BYTES, encode_jpeg_frame, point_click_script, point_scroll_script};
    use image::{ImageFormat, Rgba, RgbaImage};

    #[test]
    fn encodes_and_downscales_png_snapshot_to_jpeg() {
        let mut src = RgbaImage::new(2000, 1200);
        for (x, y, px) in src.enumerate_pixels_mut() {
            *px = Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
        }
        let mut png = Vec::new();
        src.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();

        let encoded = encode_jpeg_frame(&png, 800).unwrap();
        assert_eq!(encoded.width, 800);
        assert_eq!(encoded.height, 480);
        assert!(encoded.jpeg.starts_with(&[0xff, 0xd8]), "valid JPEG SOI marker");
        assert!(encoded.jpeg.len() <= MAX_RAW_JPEG_BYTES);
    }

    #[test]
    fn point_click_and_scroll_scripts_clamp_coordinates() {
        let click = point_click_script(1.5, -0.2);
        assert!(click.contains("vw * 1") && click.contains("vh * 0"));
        assert!(click.contains("elementFromPoint"));

        let scroll = point_scroll_script(0.5, 0.5, 0.0, 240.0);
        assert!(scroll.contains("const dy = 240;"));
        assert!(scroll.contains("scrollBy"));
    }
}
