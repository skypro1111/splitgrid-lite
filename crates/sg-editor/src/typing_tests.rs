use super::*;
use crate::test_util::{check, parse, run};

fn rust() -> Settings {
    Settings::for_language("rust")
}

fn ty(marked: &str, text: &str) -> String {
    check(marked, |b, s| type_text(b, s, text, &Settings::default(), &AutoClosed::default()))
}

#[test]
fn plain_typing_at_every_cursor() {
    assert_eq!(ty("a|b|c", "x"), "ax|bx|c");
    assert_eq!(ty("a‹bc›d", "x"), "ax|d");
    assert_eq!(ty("|", "héllo"), "héllo|");
    assert_eq!(ty("a|\nb|", "zz"), "azz|\nbzz|");
}

#[test]
fn opening_chars_auto_close_only_before_whitespace_closers_or_line_end() {
    assert_eq!(ty("|", "("), "(|)");
    assert_eq!(ty("f| x", "("), "f(|) x");
    assert_eq!(ty("[|]", "{"), "[{|}]");
    assert_eq!(ty("a|;", "["), "a[|];");
    assert_eq!(ty("|x", "("), "(|x", "not before a word char");
    assert_eq!(ty("|\nx", "\""), "\"|\"\nx");
}

#[test]
fn quotes_dont_auto_close_after_a_word_char() {
    assert_eq!(ty("don|", "'"), "don'|");
    assert_eq!(ty("x = |", "'"), "x = '|'");
    assert_eq!(check("|", |b, s| type_text(b, s, "'", &rust(), &AutoClosed::default())), "'|", "rust: lifetimes");
}

#[test]
fn closing_brackets_overtype_and_quotes_only_when_auto_inserted() {
    assert_eq!(ty("f(|)", ")"), "f()|");
    assert_eq!(ty("[a|]", "]"), "[a]|");
    assert_eq!(ty("|\"", "\""), "\"|\"", "a quote we didn't insert is not overtyped (nor closed before a quote)");
    let (mut buf, sels) = parse("|");
    let mut auto = AutoClosed::default();
    let p = type_text(&buf, &sels, "\"", &Settings::default(), &auto);
    for (o, c) in &p.new_pairs {
        auto.add(*o, *c);
    }
    let sels = p.selections();
    buf.apply(p.batch.edits());
    assert_eq!(auto.pairs(), &[(0, 1)]);
    let p = type_text(&buf, &sels, "\"", &Settings::default(), &auto);
    assert_eq!(run(&mut buf, p), "\"\"|");
}

#[test]
fn opening_chars_surround_a_selection() {
    assert_eq!(ty("a‹bc›d", "("), "a(‹bc›)d");
    assert_eq!(ty("a›bc‹d", "\""), "a\"›bc‹\"d", "direction kept");
    assert_eq!(ty("‹x›‹y›", "["), "[‹x›][‹y›]");
}

#[test]
fn newline_keeps_and_increases_indent() {
    let nl = |m: &str| check(m, |b, s| newline(b, s, &Settings::default()));
    assert_eq!(nl("    let x|"), "    let x\n    |");
    assert_eq!(nl("fn a() {|"), "fn a() {\n    |");
    assert_eq!(nl("fn a() {|}"), "fn a() {\n    |\n}");
    assert_eq!(nl("  f(|)"), "  f(\n      |\n  )");
    assert_eq!(nl("  [  |"), "  [  \n      |", "trailing spaces after the bracket");
    assert_eq!(nl("  |  x"), "  \n  |  x", "a caret inside the indent copies only what's before it");
    assert_eq!(nl("a‹bc›d"), "a\n|d");
    assert_eq!(nl("def f():|"), "def f():\n|", "no colon rule outside Python");
    let py = Settings::for_language("python");
    assert_eq!(check("def f():|", |b, s| newline(b, s, &py)), "def f():\n    |");
}

#[test]
fn tab_inserts_to_the_next_stop_or_indents_lines() {
    let tab_ = |m: &str| check(m, |b, s| tab(b, s, &Settings::default()));
    assert_eq!(tab_("|x"), "    |x");
    assert_eq!(tab_("ab|x"), "ab  |x");
    assert_eq!(tab_("a‹b›c"), "a   |c");
    assert_eq!(tab_("‹a\nb›\n\nc"), "‹    a\n    b›\n\nc", "a selection from a line start keeps covering whole lines");
    assert_eq!(tab_("‹a\n\nb›"), "‹    a\n\n    b›", "empty lines inside are skipped");
    assert_eq!(tab_("x‹a\nb›"), "    x‹a\n    b›");
    assert_eq!(tab_("‹a\n›b"), "‹    a\n›b", "a selection ending at a line start doesn't take that line");
    let tabs = Settings { insert_spaces: false, ..Settings::default() };
    assert_eq!(check("ab|", |b, s| tab(b, s, &tabs)), "ab\t|");
}

#[test]
fn shift_tab_outdents_to_the_previous_stop() {
    let out = |m: &str| check(m, |b, s| outdent_lines(b, s, &Settings::default()));
    assert_eq!(out("        x|"), "    x|");
    assert_eq!(out("      x|"), "    x|");
    assert_eq!(out("  x|"), "x|");
    assert_eq!(out("\t\tx|"), "\tx|");
    assert_eq!(out("x|"), "x|");
    assert_eq!(out("‹    a\n  b›"), "‹a\nb›");
}

#[test]
fn backspace_variants() {
    let bs = |m: &str| check(m, |b, s| backspace(b, s, &Settings::default(), &AutoClosed::default()));
    assert_eq!(bs("ab|c"), "a|c");
    assert_eq!(bs("a\n|b"), "a|b");
    assert_eq!(bs("|ab"), "|ab");
    assert_eq!(bs("a‹bc›"), "a|");
    assert_eq!(bs("        |x"), "    |x", "leading spaces: back to the previous stop");
    assert_eq!(bs("      |x"), "    |x");
    assert_eq!(bs("  a  |"), "  a |", "not in leading whitespace: one char");
    assert_eq!(bs("e\u{301}|"), "|", "a whole grapheme");
    assert_eq!(bs("(|)"), "|)", "a pair we didn't insert: only the opening char");
    assert_eq!(bs("ab|c|"), "a|", "overlapping deletions merge");
    // An auto-inserted empty pair goes as a whole.
    let (mut buf, sels) = parse("(|)");
    let mut auto = AutoClosed::default();
    auto.add(0, 1);
    let p = backspace(&buf, &sels, &Settings::default(), &auto);
    assert_eq!(run(&mut buf, p), "|");
}

#[test]
fn forward_and_word_deletes() {
    assert_eq!(check("a|bc", delete_forward), "a|c");
    assert_eq!(check("a|\nb", delete_forward), "a|b");
    assert_eq!(check("abc|", delete_forward), "abc|");
    assert_eq!(check("foo.bar baz|", delete_word_left), "foo.bar |");
    assert_eq!(check("foo.bar |", delete_word_left), "foo.|");
    assert_eq!(check("|foo bar", delete_word_right), "| bar");
    assert_eq!(check("a\n  x y|z", delete_to_line_start), "a\n|z");
    assert_eq!(check("a\n|z", delete_to_line_start), "a|z");
    assert_eq!(check("a|bc\nd", delete_to_line_end), "a|\nd");
    assert_eq!(check("abc|\nd", delete_to_line_end), "abc|d");
}

#[test]
fn auto_closed_pairs_follow_edits_and_carets() {
    let mut auto = AutoClosed::default();
    auto.add(4, 6);
    auto.map(&[Edit::new(0..0, "xx")]);
    assert_eq!(auto.pairs(), &[(6, 8)]);
    auto.map(&[Edit::new(7..7, "y")]);
    assert_eq!(auto.pairs(), &[(6, 9)], "typing inside keeps the pair");
    let mut gone = auto.clone();
    gone.map(&[Edit::new(9..10, "")]);
    assert!(gone.pairs().is_empty(), "deleting the closing char drops it");
    auto.retain_around(&Selections::caret(9));
    assert_eq!(auto.pairs().len(), 1);
    auto.retain_around(&Selections::caret(2));
    assert!(auto.pairs().is_empty(), "the caret left the pair");
}

#[test]
fn line_blocks_merge() {
    let (buf, sels) = parse("|a\n|b\nc\n|d");
    assert_eq!(line_blocks(&buf, &sels, false), vec![(0, 0), (1, 1), (3, 3)]);
    assert_eq!(line_blocks(&buf, &sels, true), vec![(0, 1), (3, 3)]);
}
