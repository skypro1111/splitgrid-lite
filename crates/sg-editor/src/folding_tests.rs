use super::*;
use crate::buffer::{Buffer, Edit};

fn ranges(text: &str, off_side: bool) -> Vec<(usize, usize)> {
    indent_ranges(&Rope::from_str(text), 4, off_side, &CancelToken::new()).unwrap().iter().map(|r| (r.start_line, r.end_line)).collect()
}

#[test]
fn brace_blocks_end_before_the_closing_line() {
    let t = "fn a() {\n    let x = 1;\n    if x {\n        y();\n    }\n}\nfn b() {}\n";
    assert_eq!(ranges(t, false), vec![(0, 4), (2, 3)]);
}

#[test]
fn blank_lines_belong_to_a_block_unless_off_side() {
    let t = "def f():\n    a\n\n    b\n\n\nx\n";
    assert_eq!(ranges(t, false), vec![(0, 5)]);
    assert_eq!(ranges(t, true), vec![(0, 3)]);
}

#[test]
fn ranges_run_to_the_end_and_tabs_count_as_stops() {
    assert_eq!(ranges("a\n  b\n  c", false), vec![(0, 2)]);
    assert_eq!(ranges("a\n\tb\n    c\nd", false), vec![(0, 2)], "a tab and four spaces are one level");
    assert_eq!(ranges("a\nb\n", false), vec![]);
    assert_eq!(ranges("", false), vec![]);
}

#[test]
fn cancelled_and_capped() {
    let c = CancelToken::new();
    c.cancel();
    assert!(indent_ranges(&Rope::from_str("a\n b\n"), 4, false, &c).is_none());
    let many = "a\n b\n".repeat(MAX_FOLD_RANGES + 10);
    let r = indent_ranges(&Rope::from_str(&many), 4, false, &CancelToken::new()).unwrap();
    assert_eq!(r.len(), MAX_FOLD_RANGES);
    let tagged = compute_fold_ranges(&Rope::from_str("a\n b"), 7, 4, false, &CancelToken::new()).unwrap();
    assert_eq!(tagged.version, 7);
}

#[test]
fn toggle_and_hidden_lines() {
    let rs = vec![FoldRange::new(0, 4), FoldRange::new(2, 3)];
    let mut f = FoldState::new();
    assert!(f.toggle_fold_at(3, &rs), "the innermost range around line 3");
    assert!(f.is_folded(2));
    assert!(f.is_line_hidden(3));
    assert!(!f.is_line_hidden(2));
    assert!(!f.is_line_hidden(4));
    assert!(f.toggle_fold_at(0, &rs), "a range starting on the line wins");
    assert_eq!(f.hidden_intervals(), &[(1, 4)]);
    assert_eq!(f.visible_line(3), 0);
    assert_eq!(f.visible_line(5), 5);
    assert!(f.toggle_fold_at(0, &rs));
    assert!(!f.is_folded(0));
    assert_eq!(f.hidden_intervals(), &[(3, 3)]);
    assert!(f.toggle_fold_at(2, &rs));
    assert!(f.is_empty());
    assert!(!f.toggle_fold_at(9, &rs));
    f.fold_all(&rs);
    assert_eq!(f.folded().count(), 2);
    f.unfold_all();
    assert!(f.hidden_intervals().is_empty());
}

#[test]
fn a_cursor_moving_in_unfolds() {
    let mut f = FoldState::new();
    f.fold_all(&[FoldRange::new(0, 4), FoldRange::new(2, 3), FoldRange::new(6, 8)]);
    assert!(f.unfold_containing(3));
    assert!(!f.is_folded(0) && !f.is_folded(2) && f.is_folded(6));
    assert!(!f.unfold_containing(5));
}

fn edit(buf: &mut Buffer, range: std::ops::Range<usize>, text: &str) -> Vec<ChangeEdit> {
    buf.apply(&[Edit::new(range, text)]).0
}

#[test]
fn folds_follow_edits() {
    let mut buf = Buffer::new("top\nfn a() {\n    x\n    y\n}\nend\n");
    let mut f = FoldState::new();
    f.fold(FoldRange::new(1, 3));
    // A line added above shifts the fold.
    let e = edit(&mut buf, 0..0, "new\n");
    assert!(f.apply_edits(&e));
    assert!(f.is_folded(2) && f.is_line_hidden(4));
    // Typing on the header keeps it.
    let at = buf.line_start(2) + 2;
    let e = edit(&mut buf, at..at, "n");
    assert!(!f.apply_edits(&e));
    assert!(f.is_folded(2));
    // Below the fold: nothing changes.
    let at = buf.line_start(6);
    let e = edit(&mut buf, at..at, "zz\n");
    assert!(!f.apply_edits(&e));
    // Inside the fold: it opens.
    let at = buf.line_start(3) + 4;
    let e = edit(&mut buf, at..at, "q");
    assert!(f.apply_edits(&e));
    assert!(f.is_empty());
}

#[test]
fn sync_follows_new_ranges() {
    let mut f = FoldState::new();
    f.fold_all(&[FoldRange::new(1, 3), FoldRange::new(6, 9)]);
    assert!(f.sync(&[FoldRange::new(1, 5)]));
    assert_eq!(f.folded().collect::<Vec<_>>(), vec![FoldRange::new(1, 5)]);
    assert!(!f.sync(&[FoldRange::new(0, 9), FoldRange::new(1, 5)]));
}

#[test]
fn cached_ranges_shift_with_line_changes() {
    let mut buf = Buffer::new("a\nfn x {\n  y\n}\nfn z {\n  w\n}\n");
    let mut rs = FoldRanges { version: buf.version(), ranges: vec![FoldRange::new(1, 2), FoldRange::new(4, 5)] };
    let e = edit(&mut buf, 0..0, "new\n");
    shift_ranges(&mut rs, &e, buf.version());
    assert_eq!(rs.ranges, vec![FoldRange::new(2, 3), FoldRange::new(5, 6)]);
    assert_eq!(rs.version, buf.version());
    let at = buf.line_start(2) + 1;
    let e = edit(&mut buf, at..at, "q");
    shift_ranges(&mut rs, &e, buf.version());
    assert_eq!(rs.ranges.len(), 2, "same line count: nothing moves");
    // Deleting lines 2..=3 drops the range that started there.
    let (a, b) = (buf.line_start(2), buf.line_start(4));
    let e = edit(&mut buf, a..b, "");
    shift_ranges(&mut rs, &e, buf.version());
    assert_eq!(rs.ranges, vec![FoldRange::new(3, 4)]);
}

#[test]
fn edits_on_visible_lines_leave_folds_alone_cheaply() {
    let mut buf = Buffer::new("a\nb\nc\nd\ne\n");
    let mut f = FoldState::new();
    f.fold(FoldRange::new(1, 2));
    let at = buf.line_start(4);
    let e = edit(&mut buf, at..at, "x");
    assert!(!f.apply_edits(&e));
    let at = buf.line_start(2);
    let e = edit(&mut buf, at..at, "x");
    assert!(f.apply_edits(&e), "a hidden line edited: the fold opens");
    assert!(f.is_empty());
}

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

#[test]
fn a_batch_moves_folds_like_its_edits_one_by_one() {
    let mut rng = Lcg(3);
    for round in 0..300 {
        let text: String = (0..30).map(|i| format!("line {i}\n")).collect();
        let mut buf = Buffer::new(&text);
        let mut whole = FoldState::new();
        let mut ranges = FoldRanges { version: 0, ranges: Vec::new() };
        for _ in 0..6 {
            let s = rng.next(28);
            let r = FoldRange::new(s, s + 1 + rng.next(4));
            whole.fold(r);
            ranges.ranges.push(r);
        }
        ranges.ranges.sort();
        ranges.ranges.dedup_by_key(|r| r.start_line);
        let mut edits = Vec::new();
        let mut at = 0;
        while edits.len() < 1 + rng.next(5) {
            let s = at + rng.next(40);
            let e = s + rng.next(12);
            if e > buf.len() {
                break;
            }
            let t = ["", "x", "\n", "a\nb", "\n\n"][rng.next(5)];
            edits.push(Edit::new(s..e, t));
            // The next edit starts on a later line: two edits on one row are ordered by column, which line
            // numbers can't tell apart (the batch then clamps a little differently, both fine for a cache).
            if buf.line_of(e) >= buf.max_line() {
                break;
            }
            at = buf.line_start(buf.line_of(e) + 1);
        }
        let (changes, _) = buf.apply(&edits);
        let original = ranges.clone();
        let mut one_by_one = whole.clone();
        let mut ranges_one = ranges.clone();
        for c in &changes {
            one_by_one.apply_edits(std::slice::from_ref(c));
            shift_ranges(&mut ranges_one, std::slice::from_ref(c), 1);
        }
        ranges_one.version = 1;
        whole.apply_edits(&changes);
        shift_ranges(&mut ranges, &changes, 1);
        assert_eq!(whole, one_by_one, "round {round}");
        assert_eq!(ranges, ranges_one, "round {round} {original:?}");
    }
}
