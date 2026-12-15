use super::*;
use crate::buffer::Edit;
use crate::folding::FoldRange;

fn rows_text(buf: &Buffer, map: &DisplayMap) -> Vec<String> {
    map.rows(buf, 0..usize::MAX).iter().map(|r| format!("{}{}", " ".repeat(r.start_col), buf.slice(r.range.clone()))).collect()
}

#[test]
fn wrap_prefers_whitespace_and_keeps_the_indent() {
    let w = wrap_line("  aaa bbb ccc", 8, 4);
    assert_eq!(w.indent, 2);
    assert_eq!(w.breaks, vec![6, 10]);
    let w = wrap_line("abcdefghij", 4, 4);
    assert_eq!(w.breaks, vec![4, 8], "no whitespace: hard breaks");
    assert_eq!(w.row_range(1, 10), 4..8);
    assert_eq!(w.row_range(2, 10), 8..10);
    assert_eq!(w.sub_row_of(4), 1);
    assert_eq!(w.sub_row_of(3), 0);
    let w = wrap_line("        x y", 10, 4);
    assert_eq!(w.indent, 0, "an indent of half the width or more is dropped");
    assert_eq!(wrap_line("short", 80, 4), LineWrap { breaks: vec![], indent: 0 });
    assert_eq!(wrap_line("中文中文中", 4, 4).breaks, vec![6, 12], "wide chars take two columns");
    assert_eq!(wrap_line("", 4, 4).rows(), 1);
}

#[test]
fn wrap_never_exceeds_the_width() {
    let text = "  fn some_long_name(argument_one: u32, b: &str) -> Result<Vec<String>, Error> { body_here(); x }";
    for width in [5, 8, 13, 20, 33] {
        let w = wrap_line(text, width, 4);
        for sub in 0..w.rows() {
            let r = w.row_range(sub, text.len());
            assert!(!r.is_empty(), "width {width}: empty row");
            let cols = w.start_col(sub) + text_width(&text[r.clone()], w.start_col(sub), 4);
            let trimmed = w.start_col(sub) + text_width(text[r].trim_end(), w.start_col(sub), 4);
            assert!(trimmed <= width || cols <= width, "width {width} row {sub}: {cols} columns");
        }
    }
}

#[test]
fn unwrapped_rows_through_folds() {
    let buf = Buffer::new("0\n1\n2\n3\n4\n5\n6\n7");
    let mut map = DisplayMap::new(&buf, 4);
    assert_eq!(map.row_count(), 8);
    assert_eq!(map.line_to_row(5), 5);
    let mut folds = FoldState::new();
    folds.fold(FoldRange::new(1, 3)); // hides 2, 3
    folds.fold(FoldRange::new(5, 6)); // hides 6
    map.set_folds(&folds);
    assert_eq!(map.row_count(), 5);
    assert_eq!(rows_text(&buf, &map), vec!["0", "1", "4", "5", "7"]);
    assert_eq!(map.line_to_row(4), 2);
    assert_eq!(map.line_to_row(3), 1, "a hidden line maps to its header's row");
    assert_eq!(map.line_to_row(7), 4);
    assert_eq!((0..5).map(|r| map.row_to_line(r).0).collect::<Vec<_>>(), vec![0, 1, 4, 5, 7]);
    let r = map.rows(&buf, 1..3);
    assert!(r[0].folded && !r[1].folded);
    assert_eq!(map.row_to_line(99), (7, 0), "clamped");
}

#[test]
fn wrapped_rows_through_folds() {
    let buf = Buffer::new("aaaa bbbb\nx\n  cccc dddd eeee\nlast");
    let mut map = DisplayMap::new(&buf, 4);
    map.set_wrap(&buf, Some(6), 4);
    assert_eq!(rows_text(&buf, &map), vec!["aaaa ", "bbbb", "x", "  cccc ", "  dddd ", "  eeee", "last"]);
    assert_eq!(map.row_count(), 7);
    assert_eq!(map.line_to_row(2), 3);
    assert_eq!(map.row_to_line(4), (2, 1));
    assert_eq!(map.row_to_line(6), (3, 0));
    let mut folds = FoldState::new();
    folds.fold(FoldRange::new(1, 2));
    map.set_folds(&folds);
    assert_eq!(rows_text(&buf, &map), vec!["aaaa ", "bbbb", "x", "last"]);
    assert_eq!(map.line_to_row(3), 3);
    map.set_wrap(&buf, None, 4);
    assert_eq!(rows_text(&buf, &map), vec!["aaaa bbbb", "x", "last"]);
}

#[test]
fn layout_moves_through_wrapped_rows() {
    let buf = Buffer::new("abcdefghij\nxy");
    let mut map = DisplayMap::new(&buf, 4);
    map.set_wrap(&buf, Some(4), 4);
    assert_eq!(map.row_col(&buf, 5), (1, 1));
    assert_eq!(map.row_col(&buf, 4), (1, 0), "a break offset starts the next row");
    assert_eq!(map.row_col(&buf, 10), (2, 2));
    assert_eq!(map.offset_at(&buf, 1, 2), 6);
    assert_eq!(map.offset_at(&buf, 0, 9), 3, "the end of a continued row stays before its last char");
    assert_eq!(map.offset_at(&buf, 2, 9), 10, "the last row's end is the line end");
    assert_eq!(map.offset_at(&buf, 3, 1), 12);
    let s = crate::movement::move_selection(&buf, crate::Selection::caret(1), crate::Movement::Down, false, &map);
    assert_eq!(s.head, 5, "down goes to the next display row, not the next line");
}

/// A tiny deterministic generator, so the property test needs no dependency.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

#[test]
fn incremental_updates_match_a_rebuild() {
    let words = ["a", "bb", "ccc ", " ", "\n", "dddd dd", "\t", "中", "  ", "eeeeeeeeeeee"];
    let mut rng = Lcg(42);
    let mut buf = Buffer::new("start line\n  indented text here\nend");
    let mut map = DisplayMap::new(&buf, 4);
    map.set_wrap(&buf, Some(9), 4);
    let mut folds = FoldState::new();
    for step in 0..400 {
        let len = buf.len();
        let mut edits = Vec::new();
        let mut at = 0;
        for _ in 0..1 + rng.next(3) {
            let s = buf.clamp(at + rng.next(len.saturating_sub(at) / 2 + 1));
            if s > len {
                break;
            }
            let e = buf.clamp((s + rng.next(6)).min(len));
            let text: String = (0..rng.next(3)).map(|_| words[rng.next(words.len())]).collect();
            edits.push(Edit::new(s..e, text));
            at = e + 1;
            if at > len {
                break;
            }
        }
        let (changes, _) = buf.apply(&edits);
        folds.apply_edits(&changes);
        if step % 7 == 0 {
            let l = rng.next(buf.line_count());
            folds.fold(FoldRange::new(l, (l + 1 + rng.next(3)).min(buf.max_line())));
        }
        if step % 11 == 0 {
            folds.unfold_all();
        }
        map.apply_edits(&buf, &changes);
        map.set_folds(&folds);
        let mut fresh = DisplayMap::new(&buf, 4);
        fresh.set_wrap(&buf, Some(9), 4);
        fresh.set_folds(&folds);
        assert_eq!(map.row_count(), fresh.row_count(), "step {step}");
        assert_eq!(rows_text(&buf, &map), rows_text(&buf, &fresh), "step {step}");
        for line in 0..buf.line_count() {
            assert_eq!(map.line_to_row(line), fresh.line_to_row(line), "step {step} line {line}");
        }
        for row in 0..map.row_count() {
            let (line, _) = map.row_to_line(row);
            assert!(!folds.is_line_hidden(line), "step {step}: row {row} shows hidden line {line}");
            assert_eq!(map.row_to_line(row), fresh.row_to_line(row));
        }
        // The same answers with wrap off.
        let mut plain = DisplayMap::new(&buf, 4);
        plain.set_folds(&folds);
        let visible: Vec<usize> = (0..buf.line_count()).filter(|&l| !folds.is_line_hidden(l)).collect();
        assert_eq!(plain.row_count(), visible.len());
        for (row, &line) in visible.iter().enumerate() {
            assert_eq!(plain.row_to_line(row), (line, 0), "step {step}");
            assert_eq!(plain.line_to_row(line), row);
        }
    }
}
