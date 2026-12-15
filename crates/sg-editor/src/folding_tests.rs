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
