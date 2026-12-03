//! Dragging a workspace row to a new place in the sidebar, the way sortable lists on the web do it: the row
//! follows the pointer (up and down only), the rows it passes slide out of its way, and on release everything
//! glides into place.
//!
//! It is all drawing until the release: the workspace order changes once, when the drag ends. The maths works
//! on the rows' places as they were when the row was picked up (`Slot`s, in pixels down the list's content,
//! so scrolling doesn't move them); what is drawn since then is those places plus an offset per row, so a row
//! that has slid away doesn't move the target under the pointer. On release the order changes and every offset
//! is re-based onto the new places in the same frame (the row is drawn where it was), then eases to nothing.
//!
//! The row can go anywhere from the first row's place to the last one's, also where the list is scrolled out
//! of view: held near the list's top or bottom edge it scrolls the list ([`edge_scroll`]).

use std::time::{Duration, Instant};

/// How long a row takes to slide aside, and to settle after the release.
pub const SORT_ANIM: Duration = Duration::from_millis(200);

/// The curve sortable lists on the web use (`cubic-bezier(0.2, 0, 0, 1)`).
fn curve(t: f32) -> f32 {
    crate::anim::cubic_bezier(0.2, 0., 0., 1., t)
}

/// A row's place in the list when the drag began.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub top: f32,
    pub height: f32,
}

impl Slot {
    fn bottom(&self) -> f32 {
        self.top + self.height
    }

    fn mid(&self) -> f32 {
        self.top + self.height / 2.
    }
}

/// The space between two rows of the list (their margin), read off the dragged row's neighbours.
fn gap(slots: &[Slot], from: usize) -> f32 {
    let after = slots.get(from + 1).map(|next| next.top - slots[from].bottom());
    let before = from.checked_sub(1).map(|prev| slots[from].top - slots[prev].bottom());
    after.or(before).unwrap_or(0.).max(0.)
}

/// How far the dragged row may be from its own place: from the first row's place to the last one's, so every
/// place can be reached (also by a tall row past a short one) and none beyond them.
fn follow_range(slots: &[Slot], from: usize) -> (f32, f32) {
    let (first, last, own) = (slots[0], slots[slots.len() - 1], slots[from]);
    (first.top - own.top, last.bottom() - own.bottom())
}

/// How near the list's top or bottom edge the pointer starts to scroll it.
const EDGE_ZONE: f32 = 40.;
/// The scroll speed at the edge of the zone and at the list's edge (and beyond), pixels a second.
const EDGE_SPEED: (f32, f32) = (90., 900.);

/// How fast the list scrolls with a row held and the pointer at `y`, the list showing between `top` and
/// `bottom` (all in window pixels): nothing in the middle, faster the nearer the pointer is to an edge, and
/// fastest at the edge and past it. Negative scrolls towards the list's start.
pub fn edge_scroll(y: f32, top: f32, bottom: f32) -> f32 {
    let zone = EDGE_ZONE.min((bottom - top) / 3.);
    if zone <= 0. {
        return 0.;
    }
    let speed = |depth: f32| EDGE_SPEED.0 + (EDGE_SPEED.1 - EDGE_SPEED.0) * (depth / zone).clamp(0., 1.);
    if y < top + zone {
        -speed(top + zone - y)
    } else if y > bottom - zone {
        speed(y - (bottom - zone))
    } else {
        0.
    }
}

/// Where the row from `from` lands when its top edge is at `top`: it takes the place of each row whose middle
/// its leading edge has passed (the bottom edge going down, the top edge going up).
pub fn target_index(slots: &[Slot], from: usize, top: f32) -> usize {
    let bottom = top + slots[from].height;
    let down = slots[from + 1..].iter().take_while(|s| bottom > s.mid()).count();
    let up = slots[..from].iter().rev().take_while(|s| top < s.mid()).count();
    from + down - up
}

/// How far row `i` stands from its own place while the row from `from` is headed for `to`: the rows between
/// the two make room by the dragged row's height (and the gap), whatever their own height.
pub fn shift(slots: &[Slot], from: usize, to: usize, i: usize) -> f32 {
    let step = slots[from].height + gap(slots, from);
    if from < to && i > from && i <= to {
        -step
    } else if to < from && i >= to && i < from {
        step
    } else {
        0.
    }
}

/// How far from its own place the dragged row rests once it is at `to`.
pub fn landing(slots: &[Slot], from: usize, to: usize) -> f32 {
    match to.cmp(&from) {
        std::cmp::Ordering::Greater => slots[to].bottom() - slots[from].bottom(),
        std::cmp::Ordering::Less => slots[to].top - slots[from].top,
        std::cmp::Ordering::Equal => 0.,
    }
}

/// An offset easing to a value; a new target starts from wherever it is now.
#[derive(Clone, Copy, Debug)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
}

impl Tween {
    fn still(v: f32, now: Instant) -> Self {
        Tween { from: v, to: v, start: now }
    }

    fn value(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.start).as_secs_f32() / SORT_ANIM.as_secs_f32();
        // Exact at the end (the bisected curve is only close to 1).
        if t >= 1. { self.to } else { self.from + (self.to - self.from) * curve(t) }
    }

    fn done(&self, now: Instant) -> bool {
        self.from == self.to || now.saturating_duration_since(self.start) >= SORT_ANIM
    }

    fn retarget(&mut self, to: f32, now: Instant) {
        if to != self.to {
            *self = Tween { from: self.value(now), to, start: now };
        }
    }
}

/// How a row of the list is drawn while a sort is on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    /// The dragged row: its place in the list is kept empty, the row itself is drawn above the list.
    Lifted,
    /// Another row, this far below its own place (negative: above).
    Shifted(f32),
}

/// The reorder to make when a drag ends: move `id` to where `onto` is (`WorkspaceState::move_workspace`).
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub id: String,
    pub onto: String,
}

/// A workspace row being dragged, or settling after its release.
pub struct WsSort {
    /// The dragged workspace.
    pub id: String,
    /// The dragged row's left edge (from the list's) and width, for drawing it above the rows.
    pub left: f32,
    pub width: f32,
    /// The list's order the offsets are for: as picked up, then (after the release) as reordered.
    order: Vec<String>,
    /// The ids in the order `slots` and `offsets` are in (as picked up).
    ids: Vec<String>,
    slots: Vec<Slot>,
    from: usize,
    to: usize,
    /// The pointer's distance below the row's top edge when it was picked up.
    grab: f32,
    /// The dragged row's offset from the place it is drawn relative to (its own; after the release, its new one).
    lift: Tween,
    /// Every other row's offset, by index.
    offsets: Vec<Tween>,
    /// When the drag ended; the offsets ease to nothing from then.
    released: Option<Instant>,
    /// The last frame the list was scrolled by the held row.
    scrolled: Option<Instant>,
}

impl WsSort {
    /// Pick up row `id`: `rows` is the list in order with each row's place (down the list's content), `grab` how
    /// far below the row's top edge the pointer is. None when `id` isn't in the list or there is nothing to reorder.
    pub fn begin(id: &str, rows: Vec<(String, Slot)>, left: f32, width: f32, grab: f32, now: Instant) -> Option<Self> {
        let from = rows.iter().position(|(r, _)| r == id)?;
        if rows.len() < 2 {
            return None;
        }
        let (ids, slots): (Vec<String>, Vec<Slot>) = rows.into_iter().unzip();
        let offsets = vec![Tween::still(0., now); ids.len()];
        Some(WsSort { id: id.to_owned(), left, width, order: ids.clone(), ids, slots, from, to: from, grab, lift: Tween::still(0., now), offsets, released: None, scrolled: None })
    }

    /// The pointer is at `y` down the list's content: the row follows it, and the rows it has passed start to
    /// make room.
    pub fn pointer(&mut self, y: f32, now: Instant) {
        if self.released.is_some() {
            return;
        }
        let (min, max) = follow_range(&self.slots, self.from);
        let dy = (y - self.grab - self.slots[self.from].top).clamp(min, max);
        self.lift = Tween::still(dy, now);
        self.to = target_index(&self.slots, self.from, self.slots[self.from].top + dy);
        for i in 0..self.offsets.len() {
            let to = shift(&self.slots, self.from, self.to, i);
            self.offsets[i].retarget(to, now);
        }
    }

    /// How far to scroll the list this frame at `speed` pixels a second ([`edge_scroll`]): the time since the
    /// last frame that scrolled, nothing on the first one.
    pub fn scroll_step(&mut self, speed: f32, now: Instant) -> f32 {
        if speed == 0. || self.released.is_some() {
            self.scrolled = None;
            return 0.;
        }
        let dt = self.scrolled.map_or(0., |at| now.saturating_duration_since(at).as_secs_f32().min(0.05));
        self.scrolled = Some(now);
        speed * dt
    }

    /// Whether the row is still held (the drag hasn't ended).
    pub fn held(&self) -> bool {
        self.released.is_none()
    }

    /// The drag ended: the reorder to make now, if the row moved. From here the offsets are relative to the
    /// rows' places in the new order, and ease to nothing; each row is drawn where it was a frame ago.
    pub fn release(&mut self, now: Instant) -> Option<Move> {
        if self.released.is_some() {
            return None;
        }
        self.released = Some(now);
        let rest = landing(&self.slots, self.from, self.to);
        self.lift = Tween { from: self.lift.value(now) - rest, to: 0., start: now };
        for i in 0..self.offsets.len() {
            let moved = shift(&self.slots, self.from, self.to, i);
            self.offsets[i] = Tween { from: self.offsets[i].value(now) - moved, to: 0., start: now };
        }
        if self.to == self.from {
            return None;
        }
        let onto = self.ids[self.to].clone();
        let id = self.order.remove(self.from);
        self.order.insert(self.to, id);
        Some(Move { id: self.id.clone(), onto })
    }

    /// Whether the list is still the one this sort is about (the same workspaces in the order it expects).
    pub fn matches<'a>(&self, list: impl Iterator<Item = &'a str>) -> bool {
        list.eq(self.order.iter().map(String::as_str))
    }

    /// How workspace `id`'s row is drawn now; None for a workspace this sort doesn't know.
    pub fn row(&self, id: &str, now: Instant) -> Option<Row> {
        let i = self.ids.iter().position(|r| r == id)?;
        Some(if i == self.from { Row::Lifted } else { Row::Shifted(self.offsets[i].value(now).round()) })
    }

    /// The top edge of the dragged row as drawn above the list.
    pub fn lift_top(&self, now: Instant) -> f32 {
        let rest = if self.released.is_some() { landing(&self.slots, self.from, self.to) } else { 0. };
        (self.slots[self.from].top + rest + self.lift.value(now)).round()
    }

    /// The dragged row's height.
    pub fn lift_height(&self) -> f32 {
        self.slots[self.from].height
    }

    /// Whether anything is still moving on its own (frames must keep coming).
    pub fn moving(&self, now: Instant) -> bool {
        !self.offsets.iter().all(|t| t.done(now)) || !self.lift.done(now)
    }

    /// Whether the released row has settled: the sort is over.
    pub fn settled(&self, now: Instant) -> bool {
        self.released.is_some_and(|at| now.saturating_duration_since(at) >= SORT_ANIM)
    }
}

#[cfg(test)]
mod tests {
    use super::{Move, Row, SORT_ANIM, Slot, WsSort, edge_scroll, landing, shift, target_index};
    use std::time::{Duration, Instant};

    /// Rows of the given heights from `top` down, `gap` apart.
    fn column(top: f32, gap: f32, heights: &[f32]) -> Vec<Slot> {
        let mut y = top;
        heights
            .iter()
            .map(|&height| {
                let slot = Slot { top: y, height };
                y += height + gap;
                slot
            })
            .collect()
    }

    fn named(slots: &[Slot]) -> Vec<(String, Slot)> {
        slots.iter().enumerate().map(|(i, s)| (format!("w{i}"), *s)).collect()
    }

    /// What `move_workspace(id, onto)` does to an order.
    fn moved(order: &[&str], mv: &Move) -> Vec<String> {
        let mut order: Vec<String> = order.iter().map(|s| s.to_string()).collect();
        let from = order.iter().position(|w| *w == mv.id).unwrap();
        let to = order.iter().position(|w| *w == mv.onto).unwrap();
        let ws = order.remove(from);
        order.insert(to, ws);
        order
    }

    #[test]
    fn the_target_follows_the_leading_edge_past_each_rows_middle() {
        // Four 40px rows 3px apart from y=100: tops 100, 143, 186, 229; middles 120, 163, 206, 249.
        let slots = column(100., 3., &[40., 40., 40., 40.]);
        assert_eq!(target_index(&slots, 1, 143.), 1, "at rest");
        // Going down, the bottom edge (top + 40) decides.
        assert_eq!(target_index(&slots, 1, 165.), 1, "bottom at 205: not past row 2's middle (206)");
        assert_eq!(target_index(&slots, 1, 167.), 2);
        assert_eq!(target_index(&slots, 1, 210.), 3);
        assert_eq!(target_index(&slots, 1, 900.), 3, "never past the last row");
        // Going up, the top edge decides.
        assert_eq!(target_index(&slots, 1, 121.), 1);
        assert_eq!(target_index(&slots, 1, 119.), 0);
        assert_eq!(target_index(&slots, 3, 100.), 0);
        assert_eq!(target_index(&slots, 0, -50.), 0);
    }

    #[test]
    fn rows_in_between_make_room_by_the_dragged_rows_height() {
        // The dragged row (index 1) is 60px; its neighbours differ in height.
        let slots = column(0., 3., &[40., 60., 90., 30.]);
        assert_eq!((0..4).map(|i| shift(&slots, 1, 3, i)).collect::<Vec<_>>(), [0., 0., -63., -63.]);
        assert_eq!((0..4).map(|i| shift(&slots, 3, 1, i)).collect::<Vec<_>>(), [0., 33., 33., 0.]);
        assert_eq!((0..4).map(|i| shift(&slots, 2, 2, i)).collect::<Vec<_>>(), [0., 0., 0., 0.]);
    }

    #[test]
    fn the_shifted_rows_and_the_landed_row_are_the_new_order_laid_out() {
        // For every move, the old places plus the offsets must be exactly the list laid out in its new order.
        let heights = [40., 60., 90., 30., 52.];
        let slots = column(20., 3., &heights);
        for from in 0..heights.len() {
            for to in 0..heights.len() {
                let mut order: Vec<usize> = (0..heights.len()).collect();
                let row = order.remove(from);
                order.insert(to, row);
                let laid_out = column(20., 3., &order.iter().map(|&i| heights[i]).collect::<Vec<_>>());
                for (place, &i) in order.iter().enumerate() {
                    let offset = if i == from { landing(&slots, from, to) } else { shift(&slots, from, to, i) };
                    assert_eq!(slots[i].top + offset, laid_out[place].top, "row {i} after moving {from} to {to}");
                }
            }
        }
    }

    #[test]
    fn collapsed_icons_sort_the_same_way() {
        // The collapsed sidebar: 36px icons 4px apart.
        let slots = column(50., 4., &[36., 36., 36.]);
        assert_eq!(target_index(&slots, 0, 50. + 23.), 1, "bottom at 109, past the middle of the second icon (108)");
        assert_eq!(shift(&slots, 0, 2, 1), -40.);
        assert_eq!(landing(&slots, 0, 2), 80.);
    }

    #[test]
    fn a_drag_follows_the_pointer_within_the_list_and_eases_the_rows_aside() {
        let slots = column(100., 3., &[40., 40., 40.]);
        let t0 = Instant::now();
        let mut sort = WsSort::begin("w0", named(&slots), 8., 200., 10., t0).unwrap();
        assert!(sort.held() && !sort.moving(t0));
        assert_eq!(sort.row("w0", t0), Some(Row::Lifted));
        assert_eq!(sort.row("w1", t0), Some(Row::Shifted(0.)));
        assert_eq!(sort.row("other", t0), None);

        // Picked up 10px below its top edge; the pointer goes down 30px: the row is 30px down, past w1's middle.
        sort.pointer(140., t0);
        assert_eq!(sort.lift_top(t0), 130.);
        assert_eq!(sort.row("w1", t0), Some(Row::Shifted(0.)), "w1 only starts to move");
        assert!(sort.moving(t0));
        let half = t0 + SORT_ANIM / 2;
        let Some(Row::Shifted(mid)) = sort.row("w1", half) else { panic!() };
        assert!(mid < -10. && mid > -43., "{mid}");
        let end = t0 + SORT_ANIM;
        assert_eq!(sort.row("w1", end), Some(Row::Shifted(-43.)));
        assert_eq!(sort.row("w2", end), Some(Row::Shifted(0.)));
        assert!(!sort.moving(end));

        // Back up before w1 has arrived: it turns round from where it is, not from the end.
        let mut back = WsSort::begin("w0", named(&slots), 8., 200., 10., t0).unwrap();
        back.pointer(140., t0);
        back.pointer(112., half);
        assert_eq!(back.row("w1", half), Some(Row::Shifted(mid)));
        assert_eq!(back.row("w1", half + SORT_ANIM), Some(Row::Shifted(0.)));

        // The row never leaves the list.
        sort.pointer(5000., end);
        assert_eq!(sort.lift_top(end), 186.);
        sort.pointer(-5000., end);
        assert_eq!(sort.lift_top(end), 100.);
    }

    #[test]
    fn a_release_reorders_once_and_nothing_jumps() {
        let slots = column(100., 3., &[40., 60., 30.]);
        let t0 = Instant::now();
        let mut sort = WsSort::begin("w0", named(&slots), 8., 200., 0., t0).unwrap();
        // Dragged 70px down: its bottom (210) is past w1's middle (173), not past w2's (221).
        sort.pointer(170., t0);
        let t1 = t0 + Duration::from_millis(80);
        let before = (sort.lift_top(t1), sort.row("w1", t1), sort.row("w2", t1));
        assert!(sort.matches(["w0", "w1", "w2"].into_iter()));

        let mv = sort.release(t1).expect("the row moved");
        assert_eq!(mv, Move { id: "w0".into(), onto: "w1".into() });
        assert_eq!(moved(&["w0", "w1", "w2"], &mv), ["w1", "w0", "w2"]);
        assert!(!sort.held());
        assert!(sort.matches(["w1", "w0", "w2"].into_iter()) && !sort.matches(["w0", "w1", "w2"].into_iter()));
        assert_eq!(sort.release(t1), None, "only once");

        // The list is now laid out in the new order: w1 at 100, w0 at 163. Each row is drawn where it was.
        let Some(Row::Shifted(w1_before)) = before.1 else { panic!() };
        let Some(Row::Shifted(w1_after)) = sort.row("w1", t1) else { panic!() };
        assert!(((143. + w1_before) - (100. + w1_after)).abs() <= 1., "w1 drawn at {} then {}", 143. + w1_before, 100. + w1_after);
        assert!((sort.lift_top(t1) - before.0).abs() <= 1.);
        assert_eq!(sort.row("w2", t1), before.2);

        // And everything ends in its new place.
        let end = t1 + SORT_ANIM;
        assert!(!sort.settled(t1) && sort.settled(end) && !sort.moving(end));
        assert_eq!(sort.row("w1", end), Some(Row::Shifted(0.)));
        assert_eq!(sort.lift_top(end), 163.);
        // A pointer that still arrives changes nothing.
        sort.pointer(0., end);
        assert_eq!(sort.lift_top(end), 163.);
    }

    #[test]
    fn a_release_in_place_moves_nothing_and_glides_back() {
        let slots = column(100., 3., &[40., 40.]);
        let t0 = Instant::now();
        let mut sort = WsSort::begin("w1", named(&slots), 8., 200., 5., t0).unwrap();
        sort.pointer(140., t0);
        assert_eq!(sort.lift_top(t0), 135.);
        assert_eq!(sort.release(t0), None);
        assert!(sort.matches(["w0", "w1"].into_iter()));
        assert_eq!(sort.lift_top(t0), 135.);
        assert_eq!(sort.lift_top(t0 + SORT_ANIM), 143.);
    }

    #[test]
    fn every_place_can_be_reached_whatever_the_heights() {
        // A tall row among short ones, and a short one among tall ones: the first and the last place both.
        for heights in [[200., 40., 40., 30.], [40., 200., 180., 220.], [36., 36., 36., 36.]] {
            let slots = column(0., 3., &heights);
            for from in 0..heights.len() {
                let last = heights.len() - 1;
                let t0 = Instant::now();
                let mut down = WsSort::begin(&format!("w{from}"), named(&slots), 0., 200., 5., t0).unwrap();
                down.pointer(1e5, t0);
                let landed = down.release(t0);
                assert_eq!(landed.map(|m| m.onto), (from != last).then(|| format!("w{last}")), "{heights:?} from {from} down");
                let mut up = WsSort::begin(&format!("w{from}"), named(&slots), 0., 200., 5., t0).unwrap();
                up.pointer(-1e5, t0);
                assert_eq!(up.release(t0).map(|m| m.onto), (from != 0).then(|| "w0".to_owned()), "{heights:?} from {from} up");
            }
        }
    }

    #[test]
    fn the_list_scrolls_while_a_row_is_held_near_its_edge() {
        // The list shows from 100 to 500: nothing in the middle, faster towards an edge, fastest at it and past it.
        assert_eq!(edge_scroll(300., 100., 500.), 0.);
        assert_eq!(edge_scroll(141., 100., 500.), 0.);
        assert_eq!(edge_scroll(459., 100., 500.), 0.);
        let (near, at, past) = (edge_scroll(470., 100., 500.), edge_scroll(500., 100., 500.), edge_scroll(900., 100., 500.));
        assert!(near > 90. && near < at && at == past && at == 900., "{near} {at} {past}");
        assert_eq!(edge_scroll(130., 100., 500.), -edge_scroll(470., 100., 500.));
        assert_eq!(edge_scroll(-50., 100., 500.), -900.);
        // A list too short for two full zones still has a still middle.
        assert_eq!(edge_scroll(130., 100., 160.), 0.);
        assert!(edge_scroll(105., 100., 160.) < 0. && edge_scroll(155., 100., 160.) > 0.);
        assert_eq!(edge_scroll(10., 100., 100.), 0.);

        // The distance is the speed times the time since the last scrolled frame.
        let slots = column(0., 3., &[40., 40.]);
        let t0 = Instant::now();
        let mut sort = WsSort::begin("w0", named(&slots), 0., 200., 0., t0).unwrap();
        assert_eq!(sort.scroll_step(600., t0), 0., "the first frame only starts the clock");
        assert!((sort.scroll_step(600., t0 + Duration::from_millis(10)) - 6.).abs() < 1e-3);
        assert!((sort.scroll_step(600., t0 + Duration::from_millis(1010)) - 30.).abs() < 1e-3, "a long gap counts as one slow frame");
        assert_eq!(sort.scroll_step(0., t0 + Duration::from_millis(1020)), 0.);
        assert_eq!(sort.scroll_step(600., t0 + Duration::from_millis(1030)), 0., "and starts again after a pause");
        sort.release(t0 + Duration::from_millis(1040));
        assert_eq!(sort.scroll_step(600., t0 + Duration::from_millis(1050)), 0., "not once let go");
    }

    #[test]
    fn nothing_to_sort() {
        let slots = column(0., 3., &[40.]);
        assert!(WsSort::begin("w0", named(&slots), 0., 100., 0., Instant::now()).is_none(), "a single row");
        let slots = column(0., 3., &[40., 40.]);
        assert!(WsSort::begin("gone", named(&slots), 0., 100., 0., Instant::now()).is_none());
    }
}
