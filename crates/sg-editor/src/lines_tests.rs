use super::*;
use crate::test_util::{check, parse, render};

#[test]
fn move_lines_up_and_down() {
    assert_eq!(check("a\nb|x\nc", |b, s| move_lines(b, s, true)), "b|x\na\nc");
    assert_eq!(check("a\nb|x\nc", |b, s| move_lines(b, s, false)), "a\nc\nb|x");
    assert_eq!(check("a|\nb", |b, s| move_lines(b, s, true)), "a|\nb", "the first line can't go up");
    assert_eq!(check("a\nb|", |b, s| move_lines(b, s, false)), "a\nb|", "the last line can't go down");
    assert_eq!(check("x\n‹a\nb›\ny", |b, s| move_lines(b, s, true)), "‹a\nb›\nx\ny");
    assert_eq!(check("x\n‹a\n›y\nz", |b, s| move_lines(b, s, false)), "x\ny\n‹a\n›z", "the line after the selection end is not taken");
    assert_eq!(check("x\n‹a\n›y", |b, s| move_lines(b, s, false)), "x\ny\n‹a›", "clamped to the end");
    assert_eq!(check("x\n|a\n|b\ny", |b, s| move_lines(b, s, true)), "|a\n|b\nx\ny", "adjacent cursors move as one block");
    assert_eq!(check("x\n|a\ny\n|b", |b, s| move_lines(b, s, true)), "|a\nx\n|b\ny");
}

#[test]
fn copy_lines_up_and_down() {
    assert_eq!(check("a\nb|x\nc", |b, s| copy_lines(b, s, false)), "a\nbx\nb|x\nc");
    assert_eq!(check("a\nb|x\nc", |b, s| copy_lines(b, s, true)), "a\nb|x\nbx\nc");
    assert_eq!(check("‹a\nb›", |b, s| copy_lines(b, s, false)), "a\nb\n‹a\nb›");
    assert_eq!(check("|a\nb\n|c", |b, s| copy_lines(b, s, false)), "a\n|a\nb\nc\n|c");
    assert_eq!(check("|a\nb\n|c", |b, s| copy_lines(b, s, true)), "|a\na\nb\n|c\nc");
}

#[test]
fn delete_lines_keeps_the_column() {
    assert_eq!(check("abc\nde|f\nghi", delete_lines), "abc\ngh|i");
    assert_eq!(check("abc\nde|f", delete_lines), "ab|c", "the last line: the caret goes up");
    assert_eq!(check("ab|c", delete_lines), "|");
    assert_eq!(check("a\n‹b\nc›\nd", delete_lines), "a\nd|", "the head's column");
    assert_eq!(check("|a\n|b\nc\n|d\ne", delete_lines), "|c\n|e");
    assert_eq!(check("abc\nx|\nlonger", delete_lines), "abc\nl|onger");
}

#[test]
fn join_lines_variants() {
    assert_eq!(check("a|\n    b\nc", join_lines), "a| b\nc");
    assert_eq!(check("a \nb|", join_lines), "a \nb|", "the last line has nothing to join");
    assert_eq!(check("|a \n  b", join_lines), "a |b", "no extra space after whitespace");
    assert_eq!(check("a|\n\nb", join_lines), "a|\nb", "an empty next line adds no space");
    assert_eq!(check("‹a\nb\nc›\nd", join_lines), "‹a b c›\nd");
    assert_eq!(check("a|\nb\nc|\nd", join_lines), "a| b\nc| d");
}

#[test]
fn duplicate_selection_or_line() {
    assert_eq!(check("a\nlet x|= 1;\nb", duplicate), "a\nlet x= 1;\nlet x|= 1;\nb");
    assert_eq!(check("one\ntwo|", duplicate), "one\ntwo\ntwo|");
    assert_eq!(check("foo(‹bar›)", duplicate), "foo(bar‹bar›)");
    assert_eq!(check("‹a\nb\n›", duplicate), "a\nb\n‹a\nb\n›");
    assert_eq!(check("a|b|c\nd|", duplicate), "abc\na|b|c\nd\nd|", "one copy per line");
    assert_eq!(check("x|y ‹z›", duplicate), "x|y z‹z›", "a caret beside a selection only follows it");
}

#[test]
fn select_line_grows_by_lines() {
    let (buf, sels) = parse("a|b\ncd\nef");
    let once = select_lines(&buf, &sels);
    assert_eq!(render(&buf, &once), "‹ab\n›cd\nef");
    let twice = select_lines(&buf, &once);
    assert_eq!(render(&buf, &twice), "‹ab\ncd\n›ef");
    let thrice = select_lines(&buf, &select_lines(&buf, &twice));
    assert_eq!(render(&buf, &thrice), "‹ab\ncd\nef›");
    let (buf, sels) = parse("a‹b\nc›d");
    assert_eq!(render(&buf, &select_lines(&buf, &sels)), "‹ab\ncd›");
}

#[test]
fn trims_trailing_whitespace() {
    let mut buf = crate::Buffer::new("a  \n\t\nb\t c \nd ");
    let batch = trim_trailing_whitespace(&buf);
    buf.apply(batch.edits());
    assert_eq!(buf.to_string(), "a\n\nb\t c\nd");
}
