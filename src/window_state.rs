//! The open windows as `native-settings.json` remembers them (`openWindows`), without gpui:
//! what to save as windows open, switch environment, move, come forward and close, and which
//! of the saved windows to reopen at startup and where. `crate::windows` does the gpui side.
//!
//! The saved list describes the windows that were open when Lite went away, however it went
//! (a scripted quit, a signal, a crash, the last window closing):
//! - a window closed while the app goes on (others are left) loses its entry at once;
//! - the window whose closing quits the app keeps it, and so does every window at a quit:
//!   from then on nothing is saved, so the windows being torn down don't empty the list.

use crate::model::store::{SavedBounds, SavedWindow, WindowMode};

/// Where a window is: its frame (relative to its display), mode and display.
#[derive(Clone, Debug, PartialEq)]
pub struct Geometry {
    pub bounds: SavedBounds,
    pub mode: WindowMode,
    pub display: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tracked<K> {
    pub key: K,
    pub env: String,
    /// None until the window's frame is first read (such a window isn't saved yet).
    pub geometry: Option<Geometry>,
}

/// The live windows, frontmost first, and what was last saved of them. `K` is the window
/// handle (plain numbers in tests).
pub struct Tracker<K> {
    windows: Vec<Tracked<K>>,
    saved: Option<Vec<SavedWindow>>,
    quitting: bool,
    held: bool,
}

impl<K> Default for Tracker<K> {
    fn default() -> Self {
        Self { windows: Vec::new(), saved: None, quitting: false, held: false }
    }
}

impl<K: Copy + PartialEq> Tracker<K> {
    /// The windows and their environments, frontmost first.
    pub fn iter(&self) -> impl Iterator<Item = (K, &str)> {
        self.windows.iter().map(|w| (w.key, w.env.as_str()))
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// A window opened on `env` (it comes in front) or switched to it.
    pub fn set_env(&mut self, key: K, env: &str) {
        match self.windows.iter_mut().find(|w| w.key == key) {
            Some(w) => w.env = env.to_owned(),
            None => self.windows.insert(0, Tracked { key, env: env.to_owned(), geometry: None }),
        }
    }

    pub fn set_geometry(&mut self, key: K, geometry: Geometry) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.key == key) {
            w.geometry = Some(geometry);
        }
    }

    /// The window became the active one: it is the frontmost now.
    pub fn activated(&mut self, key: K) {
        if let Some(i) = self.windows.iter().position(|w| w.key == key) {
            let w = self.windows.remove(i);
            self.windows.insert(0, w);
        }
    }

    /// The window's view is gone (after [`closed`](Self::closed), or as the app tears its
    /// windows down at a quit): drop it, never saving.
    pub fn forget(&mut self, key: K) {
        self.windows.retain(|w| w.key != key);
    }

    /// The window was closed; `app_quits`: no window is left, so the app quits now. Returns
    /// the list to write, if it changed.
    pub fn closed(&mut self, key: K, app_quits: bool) -> Option<Vec<SavedWindow>> {
        if self.quitting {
            return None;
        }
        if app_quits {
            // Keep it: it is what reopens next time. Write its latest frame (a move still
            // waiting for the debounce), then nothing more.
            let last = self.pending();
            self.quitting = true;
            return last;
        }
        self.forget(key);
        self.pending()
    }

    /// The app quits (any way): the final list, if it changed, then nothing more.
    pub fn quit(&mut self) -> Option<Vec<SavedWindow>> {
        let last = self.pending();
        self.quitting = true;
        last
    }

    /// Hold writes back (while the saved windows reopen one by one), or let them through again.
    pub fn hold(&mut self, on: bool) {
        self.held = on;
    }

    /// The list to write now, if it differs from what was last written (None once quitting
    /// or while held).
    pub fn pending(&mut self) -> Option<Vec<SavedWindow>> {
        if self.quitting || self.held {
            return None;
        }
        let now = self.snapshot();
        if self.saved.as_ref() == Some(&now) {
            return None;
        }
        self.saved = Some(now.clone());
        Some(now)
    }

    /// What was last written (or read at startup): later writes are only made on a change.
    pub fn mark_saved(&mut self, list: Vec<SavedWindow>) {
        self.saved = Some(list);
    }

    fn snapshot(&self) -> Vec<SavedWindow> {
        self.windows
            .iter()
            .filter_map(|w| {
                let g = w.geometry.as_ref()?;
                Some(SavedWindow { env: w.env.clone(), bounds: g.bounds, mode: g.mode, display: g.display.clone() })
            })
            .collect()
    }
}

/// A connected display: its UUID and size (window frames are relative to their display).
#[derive(Clone, Debug)]
pub struct Display {
    pub uuid: Option<String>,
    pub width: f32,
    pub height: f32,
}

/// A saved window to reopen, and where: None is the default placement.
#[derive(Clone, Debug, PartialEq)]
pub struct Planned {
    pub env: String,
    pub placement: Option<Placement>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub bounds: SavedBounds,
    pub mode: WindowMode,
    /// Index into the displays given to [`plan`].
    pub display: usize,
}

/// The saved windows to reopen, back to front (open them in this order; the last one is the
/// frontmost). Skipped: environments that no longer exist, and a second window on one
/// environment (the frontmost wins). A frame goes back on its display when that display is
/// still connected and the frame is usably on it; otherwise the window gets the default place.
pub fn plan(saved: &[SavedWindow], envs: &[String], displays: &[Display]) -> Vec<Planned> {
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for w in saved {
        if seen.contains(&w.env.as_str()) || !envs.contains(&w.env) {
            continue;
        }
        seen.push(&w.env);
        let display = w.display.as_deref().and_then(|id| displays.iter().position(|d| d.uuid.as_deref() == Some(id)));
        let placement = display
            .filter(|&i| usable_on(&w.bounds, displays[i].width, displays[i].height))
            .map(|display| Placement { bounds: w.bounds, mode: w.mode, display });
        out.push(Planned { env: w.env.clone(), placement });
    }
    out.reverse();
    out
}

/// Whether `b` (relative to a `width`×`height` display, y down from its top) can be used as is:
/// a real size that fits the display, the title strip on screen (so it can be dragged), and
/// enough of the window showing to find it.
pub fn usable_on(b: &SavedBounds, width: f32, height: f32) -> bool {
    const TITLE: f32 = 36.;
    const SHOWING: f32 = 100.;
    let finite = [b.x, b.y, b.w, b.h, width, height].iter().all(|v| v.is_finite());
    if !finite || b.w < 1. || b.h < 1. || b.w > width + 1. || b.h > height + 1. {
        return false;
    }
    let shown_w = (b.x + b.w).min(width) - b.x.max(0.);
    let shown_h = (b.y + b.h).min(height) - b.y.max(0.);
    b.y >= -1. && b.y <= height - TITLE && shown_w >= SHOWING.min(b.w) && shown_h >= TITLE.min(b.h)
}

#[cfg(test)]
mod tests {
    use super::{Display, Geometry, Placement, Planned, Tracker, plan, usable_on};
    use crate::model::store::{SavedBounds, SavedWindow, WindowMode};

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> SavedBounds {
        SavedBounds { x, y, w, h }
    }

    fn geo(x: f32) -> Geometry {
        Geometry { bounds: bounds(x, 50., 1200., 800.), mode: WindowMode::Windowed, display: Some("D1".into()) }
    }

    fn envs(list: &Option<Vec<SavedWindow>>) -> Vec<String> {
        list.as_ref().expect("a write").iter().map(|w| w.env.clone()).collect()
    }

    /// Windows 1 (env a), 2 (b), 3 (c) opened in that order, each with a frame: 3 is in front.
    fn three() -> Tracker<u32> {
        let mut t = Tracker::default();
        for (k, env) in [(1, "a"), (2, "b"), (3, "c")] {
            t.set_env(k, env);
            t.set_geometry(k, geo(k as f32));
        }
        assert_eq!(envs(&t.pending()), ["c", "b", "a"], "frontmost first");
        t
    }

    #[test]
    fn opening_switching_moving_and_activating_are_saved() {
        let mut t = Tracker::default();
        t.set_env(1, "a");
        assert_eq!(t.pending(), Some(vec![]), "no frame yet: not listed");
        t.set_geometry(1, geo(10.));
        let saved = t.pending().unwrap();
        assert_eq!((saved[0].env.as_str(), saved[0].bounds.x, saved[0].display.as_deref()), ("a", 10., Some("D1")));
        assert_eq!(t.pending(), None, "unchanged: nothing to write");
        t.set_env(1, "b");
        assert_eq!(envs(&t.pending()), ["b"], "a switch replaces the environment");
        t.set_geometry(1, Geometry { mode: WindowMode::Fullscreen, ..geo(20.) });
        assert_eq!(t.pending().unwrap()[0].mode, WindowMode::Fullscreen);

        let mut t = three();
        t.activated(1);
        assert_eq!(envs(&t.pending()), ["a", "c", "b"]);
        t.activated(1);
        assert_eq!(t.pending(), None, "already in front");
    }

    #[test]
    fn closing_one_of_several_removes_it() {
        let mut t = three();
        assert_eq!(envs(&t.closed(2, false)), ["c", "a"]);
        t.forget(2);
        assert_eq!(t.pending(), None, "the release after the close changes nothing");
        assert_eq!(envs(&t.closed(3, false)), ["a"]);
    }

    #[test]
    fn closing_the_last_window_keeps_it_and_nothing_after() {
        let mut t = three();
        t.closed(3, false);
        t.closed(2, false);
        // A move not written yet (debounced) is written as the last window closes.
        t.set_geometry(1, geo(99.));
        let last = t.closed(1, true).expect("its latest frame");
        assert_eq!((last.len(), last[0].env.as_str(), last[0].bounds.x), (1, "a", 99.));
        // The quit that follows, and the window's release, write nothing.
        t.forget(1);
        assert_eq!(t.quit(), None);
        assert_eq!(t.pending(), None);
    }

    #[test]
    fn a_quit_keeps_every_window() {
        let mut t = three();
        t.set_geometry(2, geo(42.));
        let last = t.quit().expect("the pending move");
        assert_eq!(last.iter().map(|w| w.env.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        assert_eq!(last[1].bounds.x, 42.);
        // gpui then drops every window: their releases and any late event save nothing.
        for k in [3, 2, 1] {
            t.forget(k);
        }
        t.set_env(4, "d");
        assert_eq!(t.pending(), None);
        assert_eq!(t.closed(4, false), None);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn a_quit_with_nothing_new_writes_nothing() {
        let mut t = three();
        assert_eq!(t.quit(), None, "the file already says it");
    }

    #[test]
    fn closing_the_last_app_window_while_another_kind_stays_removes_it() {
        // SPLITGRID_DEBUG_IDE's window keeps the app running: this close doesn't quit.
        let mut t = Tracker::default();
        t.set_env(1, "a");
        t.set_geometry(1, geo(1.));
        t.pending();
        assert_eq!(t.closed(1, false), Some(vec![]));
    }

    #[test]
    fn reopening_writes_once_the_whole_set_is_open() {
        let mut t = Tracker::default();
        t.mark_saved(vec![saved("a", 1., Some("D1"), WindowMode::Windowed)]);
        t.hold(true);
        t.set_env(1, "a");
        t.set_geometry(1, geo(1.));
        assert_eq!(t.pending(), None, "held: one window of several isn't the list");
        t.set_env(2, "b");
        t.set_geometry(2, geo(2.));
        t.hold(false);
        assert_eq!(envs(&t.pending()), ["b", "a"]);
        // Startup's file as the baseline: the same set reopened writes nothing.
        let mut same = Tracker::default();
        same.mark_saved(vec![SavedWindow { env: "a".into(), bounds: geo(1.).bounds, mode: WindowMode::Windowed, display: Some("D1".into()) }]);
        same.set_env(1, "a");
        same.set_geometry(1, geo(1.));
        assert_eq!(same.pending(), None);
    }

    fn saved(env: &str, x: f32, display: Option<&str>, mode: WindowMode) -> SavedWindow {
        SavedWindow { env: env.into(), bounds: bounds(x, 40., 1200., 800.), mode, display: display.map(str::to_owned) }
    }

    fn displays() -> Vec<Display> {
        vec![Display { uuid: Some("D1".into()), width: 1512., height: 982. }, Display { uuid: Some("D2".into()), width: 2560., height: 1440. }]
    }

    #[test]
    fn plan_reopens_back_to_front_and_skips_missing_and_duplicate_environments() {
        let list = vec![
            saved("c", 10., Some("D2"), WindowMode::Fullscreen),
            saved("gone", 10., Some("D1"), WindowMode::Windowed),
            saved("a", 20., Some("D1"), WindowMode::Windowed),
            saved("c", 30., Some("D1"), WindowMode::Windowed),
        ];
        let existing = vec!["a".to_owned(), "c".to_owned(), "default".to_owned()];
        let p = plan(&list, &existing, &displays());
        assert_eq!(
            p,
            vec![
                Planned { env: "a".into(), placement: Some(Placement { bounds: bounds(20., 40., 1200., 800.), mode: WindowMode::Windowed, display: 0 }) },
                Planned { env: "c".into(), placement: Some(Placement { bounds: bounds(10., 40., 1200., 800.), mode: WindowMode::Fullscreen, display: 1 }) },
            ],
            "the frontmost (c, first saved) opens last; its later duplicate is dropped"
        );
        assert!(plan(&[], &existing, &displays()).is_empty());
        assert!(plan(&[saved("gone", 0., None, WindowMode::Windowed)], &existing, &displays()).is_empty(), "nothing usable: start as before");
    }

    #[test]
    fn plan_uses_the_default_place_off_its_display() {
        let existing = vec!["a".to_owned()];
        for w in [
            saved("a", 10., Some("unplugged"), WindowMode::Windowed),
            saved("a", 10., None, WindowMode::Windowed),
            saved("a", 2000., Some("D1"), WindowMode::Windowed),
        ] {
            assert_eq!(plan(&[w], &existing, &displays()), vec![Planned { env: "a".into(), placement: None }]);
        }
    }

    #[test]
    fn usable_on_a_display() {
        let (w, h) = (1512., 982.);
        assert!(usable_on(&bounds(0., 0., 1512., 982.), w, h), "exactly the display");
        assert!(usable_on(&bounds(100., 38., 1200., 800.), w, h));
        assert!(usable_on(&bounds(-1100., 100., 1200., 800.), w, h), "100px still showing on the left");
        assert!(usable_on(&bounds(1400., 100., 1200., 800.), w, h), "112px showing on the right");
        assert!(!usable_on(&bounds(1450., 100., 1200., 800.), w, h), "62px showing: lost off the right edge");
        assert!(!usable_on(&bounds(-1150., 100., 1200., 800.), w, h), "lost off the left edge");
        assert!(!usable_on(&bounds(100., 960., 1200., 800.), w, h), "title strip below the bottom");
        assert!(!usable_on(&bounds(100., -40., 1200., 800.), w, h), "title strip above the top");
        assert!(!usable_on(&bounds(0., 0., 2560., 1440.), w, h), "from a larger display: doesn't fit");
        assert!(!usable_on(&bounds(0., 0., 0., 800.), w, h), "no size");
        assert!(!usable_on(&bounds(f32::NAN, 0., 1200., 800.), w, h));
        assert!(usable_on(&bounds(0., 0., 2560., 1440.), 2560., 1440.), "on the larger display itself");
    }
}
