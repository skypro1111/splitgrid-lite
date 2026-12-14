//! Building a multi-cursor edit: [`EditBatch`] collects ascending, non-overlapping replacements and tells each
//! command where its inserted text will start once the whole batch is applied, so commands can compute the new
//! selections while they build the edits. [`map_offset`] moves offsets through a finished batch instead.

use std::ops::Range;

use crate::buffer::Edit;

/// Which side an offset sticks to when text is inserted exactly at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bias {
    Left,
    Right,
}

/// Ascending, non-overlapping replacements, plus the running length delta.
#[derive(Clone, Debug, Default)]
pub struct EditBatch {
    edits: Vec<Edit>,
    delta: isize,
}

impl EditBatch {
    pub fn new() -> EditBatch {
        EditBatch::default()
    }

    /// Adds a replacement of `range` (old coordinates). Ranges must come in ascending order without overlapping;
    /// an empty range may touch the previous edit's end. Returns where the inserted text starts after the batch.
    pub fn replace(&mut self, range: Range<usize>, text: impl Into<String>) -> usize {
        let text = text.into();
        if let Some(last) = self.edits.last() {
            assert!(range.start >= last.range.end, "batch edits must be ascending and disjoint: {range:?} after {:?}", last.range);
        }
        let new_start = self.new_pos(range.start);
        if range.is_empty() && text.is_empty() {
            return new_start;
        }
        self.delta += text.len() as isize - (range.end - range.start) as isize;
        self.edits.push(Edit { range, text });
        new_start
    }

    pub fn insert(&mut self, at: usize, text: impl Into<String>) -> usize {
        self.replace(at..at, text)
    }

    pub fn delete(&mut self, range: Range<usize>) -> usize {
        self.replace(range, "")
    }

    /// Where an old offset at or after the last added edit ends up.
    pub fn new_pos(&self, old: usize) -> usize {
        (old as isize + self.delta) as usize
    }

    /// The end of the last added edit's range (old coordinates), 0 when none.
    pub fn last_end(&self) -> usize {
        self.edits.last().map_or(0, |e| e.range.end)
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    pub fn into_edits(self) -> Vec<Edit> {
        self.edits
    }
}

/// Where `offset` (old coordinates) ends up after `edits` (ascending, disjoint).
///
/// Before an edit it shifts by the edits before it. At an insertion point `bias` decides. Inside a replaced range
/// it keeps its distance from the range's start, capped at the new text's length; at a replaced range's end it
/// goes to the end of the new text.
pub fn map_offset(edits: &[Edit], offset: usize, bias: Bias) -> usize {
    let mut delta: isize = 0;
    for e in edits {
        let (s, t) = (e.range.start, e.range.end);
        let new_start = (s as isize + delta) as usize;
        if offset < s || (offset == s && s == t && bias == Bias::Left) {
            break;
        }
        if offset == s && s < t {
            return new_start;
        }
        if offset < t {
            return new_start + (offset - s).min(e.text.len());
        }
        if offset == t && s == t {
            return new_start + e.text.len();
        }
        delta += e.text.len() as isize - (t - s) as isize;
    }
    (offset as isize + delta) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_tracks_new_positions() {
        let mut b = EditBatch::new();
        assert_eq!(b.insert(2, "xx"), 2);
        assert_eq!(b.replace(5..8, "y"), 7);
        assert_eq!(b.new_pos(10), 10);
        assert_eq!(b.delete(10..12), 10);
        assert_eq!(b.new_pos(20), 18);
        assert_eq!(b.insert(12, ""), 10, "a no-op edit is dropped");
        assert_eq!(b.edits().len(), 3);
        assert_eq!(b.last_end(), 12);
    }

    #[test]
    #[should_panic(expected = "ascending")]
    fn batch_rejects_unsorted_edits() {
        let mut b = EditBatch::new();
        b.insert(5, "a");
        b.insert(2, "b");
    }

    #[test]
    fn map_offset_through_edits() {
        let edits = vec![Edit::new(2..2, "ab"), Edit::new(5..8, "z"), Edit::new(10..12, "")];
        assert_eq!(map_offset(&edits, 1, Bias::Right), 1);
        assert_eq!(map_offset(&edits, 2, Bias::Left), 2);
        assert_eq!(map_offset(&edits, 2, Bias::Right), 4);
        assert_eq!(map_offset(&edits, 4, Bias::Left), 6);
        assert_eq!(map_offset(&edits, 5, Bias::Right), 7, "a replaced range's start stays at its start");
        assert_eq!(map_offset(&edits, 6, Bias::Right), 8, "inside: distance kept, capped by the new text");
        assert_eq!(map_offset(&edits, 7, Bias::Right), 8);
        assert_eq!(map_offset(&edits, 8, Bias::Left), 8, "a replaced range's end goes to the new text's end");
        assert_eq!(map_offset(&edits, 9, Bias::Left), 9);
        assert_eq!(map_offset(&edits, 11, Bias::Left), 10, "inside a deletion: its start");
        assert_eq!(map_offset(&edits, 13, Bias::Left), 11);
    }
}
