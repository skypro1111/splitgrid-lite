use super::*;

#[test]
fn crlf_is_detected_normalised_and_written_back() {
    let b = Buffer::new("a\r\nb\r\nc");
    assert_eq!(b.line_ending(), LineEnding::CrLf);
    assert_eq!(b.to_string(), "a\nb\nc");
    assert_eq!(b.text_for_save(), "a\r\nb\r\nc");
    let mut out = Vec::new();
    b.write_to(&mut out).unwrap();
    assert_eq!(out, b"a\r\nb\r\nc");
    let lf = Buffer::from_string("x\ny".into());
    assert_eq!(lf.line_ending(), LineEnding::Lf);
    assert_eq!(lf.text_for_save(), "x\ny");
    // A lone CR stays an ordinary char.
    assert_eq!(Buffer::new("a\rb").line_count(), 1);
}

#[test]
fn lines_and_points() {
    let b = Buffer::new("ab\ncde\n\nf");
    assert_eq!(b.line_count(), 4);
    assert_eq!(b.line_range(1), 3..6);
    assert_eq!(b.line_range(2), 7..7);
    assert_eq!(b.line_range(3), 8..9);
    assert_eq!(b.line_range(99), 8..9, "clamped to the last line");
    assert_eq!(b.line_text(1), "cde");
    assert_eq!(b.line_of(6), 1);
    assert_eq!(b.line_of(7), 2);
    assert_eq!(b.point(5), Point::new(1, 2));
    assert_eq!(b.point(9), Point::new(3, 1));
    assert_eq!(b.offset_of_point(Point::new(1, 10)), 6, "clamped to the line end");
    let empty = Buffer::new("");
    assert_eq!(empty.line_count(), 1);
    assert_eq!(empty.line_range(0), 0..0);
    let trailing = Buffer::new("a\n");
    assert_eq!(trailing.line_count(), 2);
    assert_eq!(trailing.line_range(1), 2..2);
}

#[test]
fn clamp_snaps_to_char_boundaries() {
    let b = Buffer::new("aж"); // ж is 2 bytes
    assert_eq!(b.clamp(2), 1);
    assert_eq!(b.clamp(3), 3);
    assert_eq!(b.clamp(100), 3);
    assert_eq!(b.char_at(1), Some('ж'));
    assert_eq!(b.char_before(3), Some('ж'));
    assert_eq!(b.char_before(0), None);
    assert!(b.has_at(1, "ж"));
    assert!(!b.has_at(2, "ж"), "mid-char: just no match");
    assert!(!b.has_at(3, "x"));
}

#[test]
fn display_columns_expand_tabs_and_wide_chars() {
    let b = Buffer::new("\tab\n中文x\na\tb");
    assert_eq!(b.display_col(1, 4), 4);
    assert_eq!(b.display_col(3, 4), 6);
    let l1 = b.line_start(1);
    assert_eq!(b.display_col(l1 + 3, 4), 2);
    assert_eq!(b.display_col(l1 + 6, 4), 4);
    assert_eq!(b.offset_at_display_col(1, 3, 4), l1 + 3, "inside a wide char: the boundary before it");
    assert_eq!(b.offset_nearest_display_col(1, 3, 4), l1 + 3);
    assert_eq!(b.offset_at_display_col(1, 99, 4), b.line_end(1));
    let l2 = b.line_start(2);
    assert_eq!(b.display_col(l2 + 2, 4), 4, "a tab after one char reaches the stop at 4");
    assert_eq!(b.offset_at_display_col(2, 3, 4), l2 + 1);
    assert_eq!(b.offset_nearest_display_col(2, 3, 4), l2 + 2);
    assert_eq!(b.char_col(l1 + 6), 2);
}

#[test]
fn widths() {
    assert_eq!(char_width('a'), 1);
    assert_eq!(char_width('ї'), 1);
    assert_eq!(char_width('中'), 2);
    assert_eq!(char_width('\u{301}'), 0);
    assert_eq!(grapheme_width("😀"), 2);
    assert_eq!(grapheme_width("e\u{301}"), 1);
    assert_eq!(grapheme_width("❤\u{FE0F}"), 2);
    assert_eq!(text_width("a\tb", 0, 4), 5);
}

#[test]
fn graphemes_step_over_clusters() {
    let text = "ae\u{301}👨‍👩‍👧b";
    let b = Buffer::new(text);
    let family_start = 1 + "e\u{301}".len();
    assert_eq!(b.next_grapheme(0), 1);
    assert_eq!(b.next_grapheme(1), family_start);
    assert_eq!(b.next_grapheme(family_start), text.len() - 1);
    assert_eq!(b.prev_grapheme(text.len() - 1), family_start);
    assert_eq!(b.prev_grapheme(family_start), 1);
    assert_eq!(b.prev_grapheme(0), 0);
    assert_eq!(b.next_grapheme(text.len()), text.len());
}

#[test]
fn graphemes_across_rope_chunks() {
    // A long text so the rope has many chunks; clusters land on chunk edges somewhere.
    let unit = "xé👍\n";
    let text = unit.repeat(5000);
    let b = Buffer::new(&text);
    let mut o = 0;
    let mut n = 0;
    while o < b.len() {
        let next = b.next_grapheme(o);
        assert!(next > o);
        assert_eq!(b.prev_grapheme(next), o);
        o = next;
        n += 1;
    }
    assert_eq!(n, 4 * 5000);
}

#[test]
fn words() {
    let b = Buffer::new("foo.bar baz\nqux");
    assert_eq!(b.word_at(1), Some(0..3));
    assert_eq!(b.word_at(3), Some(0..3), "ending at the offset");
    assert_eq!(b.word_at(4), Some(4..7));
    assert_eq!(b.word_at(11), Some(8..11), "stops at the line end");
    assert_eq!(b.word_at(12), Some(12..15));
    assert_eq!(Buffer::new("  ").word_at(1), None);
    assert_eq!(char_class('_'), CharClass::Regular);
    assert_eq!(char_class('.'), CharClass::Separator);
    assert_eq!(char_class('\t'), CharClass::Whitespace);
}

#[test]
fn indent_helpers() {
    let b = Buffer::new("  \tx\n   \n");
    assert_eq!(b.first_non_ws(0), 3);
    assert_eq!(b.indent_text(0), "  \t");
    assert!(b.is_blank_line(1));
    assert!(b.is_blank_line(2));
    assert!(!b.is_blank_line(0));
}

#[test]
fn utf16_round_trip() {
    let b = Buffer::new("a😀ж");
    assert_eq!(b.offset_to_utf16(1), 1);
    assert_eq!(b.offset_to_utf16(5), 3);
    assert_eq!(b.utf16_to_offset(3), 5);
    assert_eq!(b.utf16_to_offset(4), 7);
    assert_eq!(b.utf16_to_offset(99), 7);
}

#[test]
fn apply_reports_tree_sitter_edits_back_to_front() {
    let mut b = Buffer::new("one\ntwo\nthree");
    let v = b.version();
    let edits = [Edit::new(0..3, "1"), Edit::new(4..4, "x\ny"), Edit::new(8..13, "")];
    let (changes, removed) = b.apply(&edits);
    assert_eq!(b.to_string(), "1\nx\nytwo\n");
    assert_eq!(removed, vec!["one".to_string(), String::new(), "three".to_string()]);
    assert_eq!(b.version(), v + 1);
    assert_eq!(changes.len(), 3);
    // Applied back to front: the deletion of "three" first.
    assert_eq!(changes[0].start_byte, 8);
    assert_eq!(changes[0].old_end_pos, Point::new(2, 5));
    assert_eq!(changes[0].new_end_pos, Point::new(2, 0));
    assert_eq!(changes[1].start_pos, Point::new(1, 0));
    assert_eq!(changes[1].new_end_pos, Point::new(2, 1));
    assert_eq!(changes[1].line_delta(), (1, 0, 1));
    assert_eq!(changes[2], ChangeEdit {
        start_byte: 0,
        old_end_byte: 3,
        new_end_byte: 1,
        start_pos: Point::new(0, 0),
        old_end_pos: Point::new(0, 3),
        new_end_pos: Point::new(0, 1),
    });
    // No-op edits change nothing.
    let (changes, _) = b.apply(&[Edit::new(2..2, "")]);
    assert!(changes.is_empty());
    assert_eq!(b.version(), v + 1);
}

#[test]
fn point_advance() {
    assert_eq!(Point::new(2, 3).advance("ab"), Point::new(2, 5));
    assert_eq!(Point::new(2, 3).advance("ab\ncd\ne"), Point::new(4, 1));
    assert_eq!(Point::new(0, 0).advance("\n"), Point::new(1, 0));
}

#[test]
fn normalise() {
    assert_eq!(normalize_newlines("a\r\nb\rc"), "a\nb\rc");
    assert!(matches!(normalize_newlines("abc"), Cow::Borrowed(_)));
}
