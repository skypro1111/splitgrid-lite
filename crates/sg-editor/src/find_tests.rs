use super::*;

fn searcher(pattern: &str, regex: bool, case: bool, word: bool) -> Searcher {
    Searcher::new(&Query { pattern: pattern.into(), regex, case_sensitive: case, whole_word: word }).unwrap()
}

fn lit(p: &str) -> Searcher {
    searcher(p, false, true, false)
}

fn all(text: &str, s: &Searcher) -> Vec<Range<usize>> {
    find_all(&Rope::from_str(text), s, MATCH_CAP, &CancelToken::new()).unwrap()
}

#[test]
fn literal_case_and_whole_word() {
    let t = "Foo foo food foo_bar foo.x";
    assert_eq!(all(t, &lit("foo")), vec![4..7, 8..11, 13..16, 21..24]);
    assert_eq!(all(t, &searcher("foo", false, false, false)).len(), 5, "case-insensitive");
    assert_eq!(all(t, &searcher("foo", false, true, true)), vec![4..7, 21..24], "whole word: not food or foo_bar");
    assert_eq!(all("a.b", &searcher(".", false, true, true)), vec![1..2], "a separator match is a whole word");
    assert_eq!(all("x+y", &lit("+")), vec![1..2], "literals are escaped");
    assert_eq!(all("ЖжЖ", &searcher("ж", false, false, false)).len(), 3, "unicode case folding");
}

#[test]
fn regex_matches_per_line() {
    let t = "let a = 1;\nlet bb = 22;\n";
    assert_eq!(all(t, &searcher(r"\d+", true, true, false)), vec![8..9, 20..22]);
    assert_eq!(all(t, &searcher(r"^let", true, true, false)), vec![0..3, 11..14], "^ anchors at each line start");
    assert_eq!(all(t, &searcher(r";$", true, true, false)).len(), 2);
    assert_eq!(all(t, &searcher(r"x*", true, true, false)), Vec::<Range<usize>>::new(), "empty matches are skipped");
    assert_eq!(all(t, &searcher(r"1;\nlet", true, true, false)), Vec::<Range<usize>>::new(), "no match spans lines");
    assert!(matches!(Searcher::new(&Query { pattern: "(".into(), regex: true, ..Query::default() }), Err(SearchError::Regex(_))));
    assert_eq!(Searcher::new(&Query::literal("a\nb")).unwrap_err(), SearchError::MultiLine);
    assert!(Searcher::new(&Query::default()).unwrap().is_empty());
}

#[test]
fn next_and_prev_wrap() {
    let rope = Rope::from_str("ab x ab\ny ab\n");
    let s = lit("ab");
    let c = CancelToken::new();
    assert_eq!(find_next(&rope, &s, 0, &c), Some(0..2));
    assert_eq!(find_next(&rope, &s, 1, &c), Some(5..7));
    assert_eq!(find_next(&rope, &s, 6, &c), Some(10..12));
    assert_eq!(find_next(&rope, &s, 11, &c), Some(0..2), "wraps");
    assert_eq!(find_prev(&rope, &s, 11, &c), Some(10..12));
    assert_eq!(find_prev(&rope, &s, 10, &c), Some(5..7));
    assert_eq!(find_prev(&rope, &s, 0, &c), Some(10..12), "wraps");
    let one = Rope::from_str("xx ab yy");
    assert_eq!(find_next(&one, &s, 5, &c), Some(3..5), "the only match, found again after wrapping");
    assert_eq!(find_prev(&one, &s, 3, &c), Some(3..5));
    assert_eq!(find_next(&one, &lit("zz"), 0, &c), None);
    assert_eq!(find_prev(&one, &lit("zz"), 0, &c), None);
}

#[test]
fn find_in_range_looks_only_at_the_range() {
    let rope = Rope::from_str("ab\nab\nab\nab");
    let s = lit("ab");
    assert_eq!(find_in_range(&rope, &s, 3..8), vec![3..5, 6..8]);
    assert_eq!(find_in_range(&rope, &s, 4..4), vec![3..5], "an empty range inside a match");
    assert_eq!(find_in_range(&rope, &s, 3..3), vec![3..5], "an empty range at a match start");
    assert_eq!(find_in_range(&rope, &s, 0..100), all("ab\nab\nab\nab", &s));
}

#[test]
fn count_caps_and_cancels() {
    let text = "a ".repeat(50);
    let rope = Rope::from_str(&text);
    let c = CancelToken::new();
    assert_eq!(count(&rope, &lit("a"), 1000, &c), Some(Count::Exact(50)));
    assert_eq!(count(&rope, &lit("a"), 20, &c), Some(Count::AtLeast(20)));
    assert_eq!(Count::AtLeast(20000).to_string(), "20000+");
    assert_eq!(find_all(&rope, &lit("a"), 7, &c).unwrap().len(), 7);
    c.cancel();
    assert_eq!(count(&rope, &lit("a"), 1000, &c), None);
    assert_eq!(find_next(&rope, &lit("a"), 0, &c), None);
    assert!(replace_all(&rope, &lit("a"), "b", &c).is_none());
}

#[test]
fn replace_all_with_groups() {
    let mut buf = crate::Buffer::new("fn a(x: u8)\nfn bb(y: u16)");
    let s = searcher(r"fn (\w+)\((\w)", true, true, false);
    let batch = replace_all(buf.rope(), &s, "fn ${2}_$1(", &CancelToken::new()).unwrap();
    buf.apply(batch.edits());
    assert_eq!(buf.to_string(), "fn x_a(: u8)\nfn y_bb(: u16)");
    let mut buf = crate::Buffer::new("a$1a");
    let batch = replace_all(buf.rope(), &lit("a"), "$1", &CancelToken::new()).unwrap();
    buf.apply(batch.edits());
    assert_eq!(buf.to_string(), "$1$1$1", "literal queries replace literally");
}

#[test]
fn replacement_expansion_like_vscode() {
    let s = searcher(r"(\w+)@(?P<host>\w+)", true, true, false);
    let ex = |r: &str| s.expand("name@site", 0..9, r);
    assert_eq!(ex("$1_at"), "name_at", "digits only: $1 then _at");
    assert_eq!(ex("$2x$1"), "sitexname");
    assert_eq!(ex("${1}0"), "name0");
    assert_eq!(ex("$0|$&"), "name@site|name@site");
    assert_eq!(ex("${host}"), "site");
    assert_eq!(ex("$$1 costs $"), "$1 costs $");
    assert_eq!(ex("$9 ${nope} $x"), "$9 ${nope} $x", "unknown groups stay as typed");
    assert_eq!(ex("$10"), "name0", "two digits only when that group exists");
    let many = searcher(r"(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)", true, true, false);
    assert_eq!(many.expand("abcdefghij", 0..10, "$10-$1"), "j-a");
}

#[test]
fn expand_checks_the_match() {
    let s = searcher(r"(\d)(\d)", true, true, false);
    assert_eq!(s.expand("a12", 1..3, "$2$1"), "21");
    assert_eq!(s.expand("a12", 0..1, "$2$1"), "$2$1", "not a match: the text as is");
}

#[test]
fn trailing_newline_and_long_lines() {
    let mut t = "x".repeat(100_000);
    t.push_str("needle\n");
    let rope = Rope::from_str(&t);
    let c = CancelToken::new();
    assert_eq!(find_next(&rope, &lit("needle"), 0, &c), Some(100_000..100_006));
    assert_eq!(find_prev(&rope, &lit("needle"), rope.len(), &c), Some(100_000..100_006));
    assert_eq!(find_next(&rope, &lit("needle"), rope.len(), &c), Some(100_000..100_006));
}
