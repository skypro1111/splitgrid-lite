//! Multi-cursor selections.
//!
//! A [`Selection`] is an anchor and a head (byte offsets) plus the display column up/down movement aims for.
//! [`Selections`] is never empty and always sorted by start. Overlapping selections merge, and so do touching
//! ones when one of them is a bare caret (VS Code's rule: `ab|ab` selections side by side stay apart).

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// The display column vertical movement keeps (set by up/down, cleared by everything else).
    pub goal: Option<usize>,
}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Selection {
        Selection { anchor, head, goal: None }
    }

    pub fn caret(offset: usize) -> Selection {
        Selection::new(offset, offset)
    }

    /// A selection of `range`, head at the end (or at the start when `reversed`).
    pub fn from_range(range: Range<usize>, reversed: bool) -> Selection {
        if reversed { Selection::new(range.end, range.start) } else { Selection::new(range.start, range.end) }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Whether the head is before the anchor.
    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    /// Moves the head; the anchor follows unless `extend`.
    pub fn moved_to(self, head: usize, extend: bool, goal: Option<usize>) -> Selection {
        Selection { anchor: if extend { self.anchor } else { head }, head, goal }
    }
}

/// The non-empty, sorted, merged set of selections, with the primary one marked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selections {
    list: Vec<Selection>,
    primary: usize,
}

impl Default for Selections {
    fn default() -> Self {
        Selections::single(Selection::caret(0))
    }
}

impl Selections {
    pub fn single(sel: Selection) -> Selections {
        Selections { list: vec![sel], primary: 0 }
    }

    pub fn caret(offset: usize) -> Selections {
        Selections::single(Selection::caret(offset))
    }

    /// Normalises `list` (falls back to a caret at 0 when it is empty); `primary` indexes into `list`.
    pub fn new(list: Vec<Selection>, primary: usize) -> Selections {
        if list.is_empty() {
            return Selections::default();
        }
        let primary = primary.min(list.len() - 1);
        let mut s = Selections { list, primary };
        s.normalize();
        s
    }

    pub fn all(&self) -> &[Selection] {
        &self.list
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Selection> {
        self.list.iter()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Always false: there is at least one selection.
    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn primary(&self) -> Selection {
        self.list[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    /// The selection added last by ⌘D or add-cursor (the primary one).
    pub fn newest(&self) -> Selection {
        self.primary()
    }

    pub fn first(&self) -> Selection {
        self.list[0]
    }

    pub fn last(&self) -> Selection {
        self.list[self.list.len() - 1]
    }

    /// Whether every selection is a bare caret.
    pub fn all_empty(&self) -> bool {
        self.list.iter().all(Selection::is_empty)
    }

    /// Keeps only the primary selection (Esc).
    pub fn collapse_to_primary(&self) -> Selections {
        Selections::single(self.primary())
    }

    /// Maps every selection, keeping the primary one, then normalises.
    pub fn map(&self, f: impl FnMut(&Selection) -> Selection) -> Selections {
        Selections::new(self.list.iter().map(f).collect(), self.primary)
    }

    /// Adds `sel` and makes it primary.
    pub fn with_added(&self, sel: Selection) -> Selections {
        let mut list = self.list.clone();
        list.push(sel);
        let n = list.len() - 1;
        Selections::new(list, n)
    }

    /// Whether some selection covers exactly `range`.
    /// O(log n): the list is sorted and disjoint.
    pub fn contains_range(&self, range: &Range<usize>) -> bool {
        self.list.binary_search_by_key(&(range.start, range.end), |s| (s.start(), s.end())).is_ok()
    }

    fn normalize(&mut self) {
        let mut indexed: Vec<(Selection, bool)> = self.list.iter().enumerate().map(|(i, s)| (*s, i == self.primary)).collect();
        indexed.sort_by_key(|(s, _)| (s.start(), s.end()));
        let mut out: Vec<(Selection, bool)> = Vec::with_capacity(indexed.len());
        for (sel, is_primary) in indexed {
            if let Some((cur, cur_primary)) = out.last_mut() {
                let overlaps = sel.start() < cur.end();
                let touches = sel.start() == cur.end() && (sel.is_empty() || cur.is_empty());
                if overlaps || touches {
                    let (start, end) = (cur.start(), cur.end().max(sel.end()));
                    // The merged selection keeps the direction of the primary one when it took part.
                    let reversed = if is_primary { sel.is_reversed() } else { cur.is_reversed() };
                    let goal = if is_primary { sel.goal } else { cur.goal };
                    *cur = Selection { goal, ..Selection::from_range(start..end, reversed) };
                    *cur_primary |= is_primary;
                    continue;
                }
            }
            out.push((sel, is_primary));
        }
        self.primary = out.iter().position(|(_, p)| *p).unwrap_or(0);
        self.list = out.into_iter().map(|(s, _)| s).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_and_merged() {
        let s = Selections::new(vec![Selection::caret(9), Selection::new(1, 4), Selection::new(6, 3), Selection::caret(9)], 0);
        assert_eq!(s.len(), 2);
        assert_eq!(s.all()[0].range(), 1..6);
        assert_eq!(s.all()[1], Selection::caret(9));
        assert_eq!(s.primary_index(), 1, "the primary caret at 9 is still primary");
    }

    #[test]
    fn touching_selections_stay_apart_but_a_touching_caret_merges() {
        let s = Selections::new(vec![Selection::new(0, 2), Selection::new(2, 4)], 1);
        assert_eq!(s.len(), 2);
        assert_eq!(s.primary().range(), 2..4);
        let s = Selections::new(vec![Selection::new(0, 2), Selection::caret(2)], 1);
        assert_eq!(s.len(), 1);
        assert_eq!(s.primary().range(), 0..2);
    }

    #[test]
    fn merged_direction_follows_the_primary() {
        let s = Selections::new(vec![Selection::new(0, 5), Selection::new(6, 3)], 1);
        assert_eq!(s.len(), 1);
        assert_eq!(s.primary(), Selection::new(6, 0));
    }

    #[test]
    fn empty_input_falls_back_to_a_caret() {
        let s = Selections::new(vec![], 3);
        assert_eq!(s, Selections::caret(0));
        assert!(!s.is_empty());
    }

    #[test]
    fn collapse_add_and_queries() {
        let s = Selections::caret(3).with_added(Selection::new(5, 7));
        assert_eq!(s.primary().range(), 5..7);
        assert!(s.contains_range(&(5..7)));
        assert!(!s.all_empty());
        assert_eq!(s.collapse_to_primary().all(), &[Selection::new(5, 7)]);
        assert_eq!(s.first(), Selection::caret(3));
        assert_eq!(s.last(), Selection::new(5, 7));
        let moved = Selection::new(2, 4).moved_to(6, true, Some(3));
        assert_eq!((moved.anchor, moved.head, moved.goal), (2, 6, Some(3)));
        assert!(Selection::from_range(1..4, true).is_reversed());
    }
}
