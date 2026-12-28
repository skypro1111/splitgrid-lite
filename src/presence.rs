//! Is the user looking at a pane right now? Its window is in front, the pane is its shown workspace's focused
//! one, and the Mac had input lately. Alerts from that pane are left out (no banner, no push): the user sees it.
//! Nothing runs to track this: macOS counts the time since the last input, read only when it is needed.
//!
//! Independently, any user interaction inside SplitGrid Lite within [`ACTIVE_LITE_PUSH_GATE_SECS`] suppresses
//! mobile push notifications (iOS/Android) across all windows and workspaces: the user is actively using Lite.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Input within this long counts as the user being there.
pub const PRESENT_SECS: f64 = 30.0;

/// User interaction inside SplitGrid Lite within this long suppresses iOS/Android push alerts.
pub const ACTIVE_LITE_PUSH_GATE_SECS: f64 = 15.0;

static EPOCH: OnceLock<Instant> = OnceLock::new();
/// Milliseconds since `EPOCH` + 1 of the latest interaction inside SplitGrid Lite (`0` = none yet).
static LAST_LITE_INTERACTION_MS: AtomicU64 = AtomicU64::new(0);

fn monotonic_ms() -> u64 {
    let origin = EPOCH.get_or_init(Instant::now);
    origin.elapsed().as_millis().min(u64::MAX as u128 - 1) as u64 + 1
}

fn advance_max(slot: &AtomicU64, value: u64) {
    let mut cur = slot.load(Ordering::Relaxed);
    while value > cur {
        match slot.compare_exchange_weak(cur, value, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(next) => cur = next,
        }
    }
}

/// Record a direct user interaction (key, click, scroll, window activation) inside SplitGrid Lite.
pub fn record_lite_interaction() {
    advance_max(&LAST_LITE_INTERACTION_MS, monotonic_ms());
}

/// Called periodically (e.g. from `refresh_attention`) with whether a Lite window is currently active.
/// While a Lite window is frontmost and OS input was within [`ACTIVE_LITE_PUSH_GATE_SECS`], advance the
/// interaction timestamp to `now - idle` so input inside native child views (WKWebView/WebView2) counts too.
pub fn note_lite_window_active(window_active: bool) {
    if !window_active {
        return;
    }
    let idle = idle_secs();
    if idle.is_finite() && (0.0..ACTIVE_LITE_PUSH_GATE_SECS).contains(&idle) {
        let now = monotonic_ms();
        let back_ms = (idle * 1000.0) as u64;
        let at = now.saturating_sub(back_ms).max(1);
        advance_max(&LAST_LITE_INTERACTION_MS, at);
    }
}

/// Pure check for whether an interaction `since_secs` ago falls within [`ACTIVE_LITE_PUSH_GATE_SECS`].
pub fn is_recently_active(since_secs: Option<f64>) -> bool {
    since_secs.is_some_and(|s| (0.0..ACTIVE_LITE_PUSH_GATE_SECS).contains(&s))
}

/// True if the user interacted with SplitGrid Lite less than [`ACTIVE_LITE_PUSH_GATE_SECS`] ago.
pub fn lite_recently_active() -> bool {
    let last = LAST_LITE_INTERACTION_MS.load(Ordering::Relaxed);
    if last == 0 {
        return false;
    }
    let now = monotonic_ms();
    let since_secs = now.saturating_sub(last) as f64 / 1000.0;
    is_recently_active(Some(since_secs))
}

/// Seconds since the last keyboard, mouse or trackpad input in this login session.
pub fn idle_secs() -> f64 {
    crate::platform::idle_secs()
}

/// The pane the user is looking at: `focused` (its shown workspace's focused pane) while the window is in front
/// and the user was active within [`PRESENT_SECS`].
pub fn watched(window_active: bool, focused: Option<&str>, idle_secs: f64) -> Option<&str> {
    focused.filter(|_| window_active && idle_secs < PRESENT_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_needs_the_window_in_front_the_focused_pane_and_recent_input() {
        assert_eq!(watched(true, Some("c1"), 2.0), Some("c1"));
        assert_eq!(watched(false, Some("c1"), 2.0), None, "window in the background");
        assert_eq!(watched(true, Some("c1"), 31.0), None, "no input for over 30 s");
        assert_eq!(watched(true, None, 2.0), None);
        assert!(idle_secs() >= 0.0);
    }

    #[test]
    fn active_lite_gate_uses_15_second_window() {
        assert!(!is_recently_active(None));
        assert!(is_recently_active(Some(0.0)));
        assert!(is_recently_active(Some(14.99)));
        assert!(!is_recently_active(Some(15.0)));
        assert!(!is_recently_active(Some(60.0)));
    }

    #[test]
    fn advance_max_never_moves_backwards() {
        let slot = AtomicU64::new(0);
        advance_max(&slot, 100);
        assert_eq!(slot.load(Ordering::Relaxed), 100);
        advance_max(&slot, 50);
        assert_eq!(slot.load(Ordering::Relaxed), 100);
        advance_max(&slot, 250);
        assert_eq!(slot.load(Ordering::Relaxed), 250);
    }
}
