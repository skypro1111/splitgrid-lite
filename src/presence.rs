//! Is the user looking at a pane right now? Its window is in front, the pane is its shown workspace's focused
//! one, and the Mac had input lately. Alerts from that pane are left out (no banner, no push): the user sees it.
//! Nothing runs to track this: macOS counts the time since the last input, read only when it is needed.

/// Input within this long counts as the user being there.
pub const PRESENT_SECS: f64 = 30.0;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

/// Seconds since the last keyboard, mouse or trackpad input in this login session.
pub fn idle_secs() -> f64 {
    // kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType.
    unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) }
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
}
