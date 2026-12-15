//! Bracket matching for the caret: a plain scan (strings and comments are not skipped) bounded to
//! [`BRACKET_WINDOW`] chars each way, so it stays cheap on any file.

use crate::buffer::Buffer;
use crate::selection::{Selection, Selections};

/// Chars scanned in each direction, at most.
pub const BRACKET_WINDOW: usize = 20_000;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// The byte offsets of a matched bracket pair (each bracket is one byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BracketPair {
    pub open: usize,
    pub close: usize,
}

/// The pair of the bracket right before the caret, else of the one right after it.
pub fn matching_bracket(buf: &Buffer, offset: usize) -> Option<BracketPair> {
    let before = offset.checked_sub(1).filter(|_| buf.char_before(offset).is_some_and(is_bracket));
    let after = buf.char_at(offset).filter(|&c| is_bracket(c)).map(|_| offset);
    before.and_then(|at| pair_from(buf, at)).or_else(|| after.and_then(|at| pair_from(buf, at)))
}

fn is_bracket(c: char) -> bool {
    PAIRS.iter().any(|&(o, cl)| c == o || c == cl)
}

/// The pair of the bracket at `at`.
fn pair_from(buf: &Buffer, at: usize) -> Option<BracketPair> {
    let c = buf.char_at(at)?;
    if let Some(&(open, close)) = PAIRS.iter().find(|p| p.0 == c) {
        let mut depth = 0usize;
        let mut o = at;
        for (n, ch) in buf.rope().chars_at(at).enumerate() {
            if n > BRACKET_WINDOW {
                return None;
            }
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some(BracketPair { open: at, close: o });
                }
            }
            o += ch.len_utf8();
        }
        return None;
    }
    let &(open, close) = PAIRS.iter().find(|p| p.1 == c)?;
    let mut depth = 0usize;
    let mut chars = buf.rope().chars_at(at + 1);
    let mut o = at + 1;
    for _ in 0..=BRACKET_WINDOW {
        let ch = chars.prev()?;
        o -= ch.len_utf8();
        if ch == close {
            depth += 1;
        } else if ch == open {
            depth -= 1;
            if depth == 0 {
                return Some(BracketPair { open: o, close: at });
            }
        }
    }
    None
}

/// ⇧⌘\: each caret jumps to the bracket matching the one beside it (onto the other bracket's start).
pub fn jump_to_bracket(buf: &Buffer, sels: &Selections) -> Selections {
    sels.map(|s| match matching_bracket(buf, s.head) {
        Some(p) if s.head == p.open || s.head == p.open + 1 => Selection::caret(p.close),
        Some(p) => Selection::caret(p.open),
        None => *s,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(text: &str, at: usize) -> Option<(usize, usize)> {
        matching_bracket(&Buffer::new(text), at).map(|p| (p.open, p.close))
    }

    #[test]
    fn matches_before_then_after_the_caret() {
        let t = "f(a[1], {b})";
        assert_eq!(pair(t, 2), Some((1, 11)), "after (");
        assert_eq!(pair(t, 1), Some((1, 11)), "before (");
        assert_eq!(pair(t, 12), Some((1, 11)), "after )");
        assert_eq!(pair(t, 4), Some((3, 5)));
        assert_eq!(pair(t, 9), Some((8, 10)));
        assert_eq!(pair(t, 7), None, "no bracket beside the caret");
        assert_eq!(pair("()", 1), Some((0, 1)));
        assert_eq!(pair("(]", 1), None, "different kinds don't match");
        assert_eq!(pair("((x)", 0), None, "unbalanced");
        assert_eq!(pair("((x)", 1), Some((1, 3)), "the unbalanced one before: the one after");
        assert_eq!(pair("ж(ї)", 2), Some((2, 5)), "multibyte text around");
    }

    #[test]
    fn the_scan_is_bounded() {
        let near = format!("({})", "x".repeat(BRACKET_WINDOW - 10));
        assert!(pair(&near, 0).is_some());
        let far = format!("({})", "x".repeat(BRACKET_WINDOW + 10));
        assert_eq!(pair(&far, 0), None);
        assert_eq!(pair(&far, far.len()), None);
    }

    #[test]
    fn jump_goes_back_and_forth() {
        let b = Buffer::new("a(bc)d");
        let s = jump_to_bracket(&b, &Selections::caret(1));
        assert_eq!(s.primary().head, 4);
        let s = jump_to_bracket(&b, &s);
        assert_eq!(s.primary().head, 1);
        assert_eq!(jump_to_bracket(&b, &Selections::caret(3)).primary().head, 3);
    }
}
