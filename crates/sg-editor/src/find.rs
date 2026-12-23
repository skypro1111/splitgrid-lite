//! Find and replace over the rope, line by line.
//!
//! A [`Query`] (literal or regex, case-sensitive, whole-word) compiles to a [`Searcher`]. Matching runs on one
//! line at a time, borrowed from the rope when it is contiguous, so nothing converts the document to a String.
//! Consequences, documented: a match never spans a line break (multi-line patterns are rejected for literals
//! and simply can't match for regexes), `^` and `$` anchor at line edges, and empty matches are skipped.
//!
//! Cost: [`find_in_range`] is proportional to the range (meant for the visible lines). Everything that may scan
//! the whole document ([`find_next`], [`find_prev`], [`count`], [`find_all`], [`replace_all`]) takes a
//! [`CancelToken`], checked every few hundred lines, and works on a `&Rope`, so it can run on a background
//! thread over a cheap clone; `count` and `find_all` also stop at a cap.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use regex::{Regex, RegexBuilder};
use ropey::{Rope, RopeSlice};

use crate::buffer::{LF, is_word_char, slice_str};
use crate::transaction::EditBatch;

/// The cap of [`count`] and select-all-occurrences: past it the UI shows "20000+".
pub const MATCH_CAP: usize = 20_000;

/// Lines between two checks of the cancel token.
const CANCEL_EVERY: usize = 256;

/// A shared flag that stops a long search; cloning shares it.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> CancelToken {
        CancelToken::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What the find widget asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub pattern: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_word: bool,
}

impl Query {
    pub fn literal(pattern: impl Into<String>) -> Query {
        Query { pattern: pattern.into(), case_sensitive: true, ..Query::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The regex didn't compile (the message is the regex crate's).
    Regex(String),
    /// A literal with a line break: matches never span lines.
    MultiLine,
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::Regex(e) => write!(f, "{e}"),
            SearchError::MultiLine => write!(f, "searching across lines is not supported"),
        }
    }
}

impl std::error::Error for SearchError {}

/// A compiled query.
#[derive(Clone, Debug)]
pub struct Searcher {
    re: Option<Regex>,
    whole_word: bool,
    is_regex: bool,
}

/// The result of a capped count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Count {
    Exact(usize),
    /// The cap was reached: "N+".
    AtLeast(usize),
}

impl std::fmt::Display for Count {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Count::Exact(n) => write!(f, "{n}"),
            Count::AtLeast(n) => write!(f, "{n}+"),
        }
    }
}

impl Searcher {
    pub fn new(q: &Query) -> Result<Searcher, SearchError> {
        if q.pattern.is_empty() {
            return Ok(Searcher { re: None, whole_word: q.whole_word, is_regex: q.regex });
        }
        if !q.regex && q.pattern.contains('\n') {
            return Err(SearchError::MultiLine);
        }
        let pattern = if q.regex { Cow::Borrowed(q.pattern.as_str()) } else { Cow::Owned(regex::escape(&q.pattern)) };
        let re = RegexBuilder::new(&pattern).case_insensitive(!q.case_sensitive).build().map_err(|e| SearchError::Regex(e.to_string()))?;
        Ok(Searcher { re: Some(re), whole_word: q.whole_word, is_regex: q.regex })
    }

    /// Whether the query can match at all (an empty pattern can't).
    pub fn is_empty(&self) -> bool {
        self.re.is_none()
    }

    /// Matches in one line's text (no `\n`), as byte ranges within it, starting at or after `from`.
    pub fn line_matches(&self, line: &str, from: usize) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        self.each_line_match(line, from, |r| {
            out.push(r);
            true
        });
        out
    }

    /// Calls `f` for every match in `line` from `from`; stops when `f` returns false.
    fn each_line_match(&self, line: &str, from: usize, mut f: impl FnMut(Range<usize>) -> bool) -> bool {
        let Some(re) = &self.re else { return true };
        let mut at = from;
        while at <= line.len() {
            let Some(m) = re.find_at(line, at) else { break };
            if m.is_empty() {
                at = next_char(line, m.end());
                continue;
            }
            if self.whole_word && !is_whole_word(line, m.range()) {
                at = next_char(line, m.start());
                continue;
            }
            if !f(m.range()) {
                return false;
            }
            at = m.end();
        }
        true
    }

    /// The replacement for the match `range` of `line`. For regex queries it is expanded the way VS Code does:
    /// `$1`…`$99` (digits only, so `$1_x` is group 1 then `_x`), `$0` and `$&` for the whole match, `${name}` or
    /// `${1}`, and `$$` for a dollar; a group that doesn't exist stays as typed. Literal queries insert it as is.
    pub fn expand(&self, line: &str, range: Range<usize>, replacement: &str) -> String {
        let (Some(re), true) = (&self.re, self.is_regex) else { return replacement.to_owned() };
        match re.captures_at(line, range.start) {
            Some(caps) if caps.get(0).is_some_and(|m| m.range() == range) => expand_replacement(&caps, replacement),
            _ => replacement.to_owned(),
        }
    }
}

/// See [`Searcher::expand`].
fn expand_replacement(caps: &regex::Captures<'_>, replacement: &str) -> String {
    let group = |i: usize| caps.get(i).map_or("", |m| m.as_str());
    let mut out = String::with_capacity(replacement.len());
    let mut rest = replacement;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).take(2).count();
        if let Some(r) = after.strip_prefix('$') {
            out.push('$');
            rest = r;
        } else if let Some(r) = after.strip_prefix('&') {
            out.push_str(group(0));
            rest = r;
        } else if digits > 0 {
            // Two digits only when that group exists ($10 with 9 groups is $1 then 0).
            let two = digits == 2 && after[..2].parse::<usize>().is_ok_and(|n| n < caps.len());
            let n = if two { 2 } else { 1 };
            let idx: usize = after[..n].parse().unwrap_or(0);
            if idx < caps.len() {
                out.push_str(group(idx));
            } else {
                out.push('$');
                out.push_str(&after[..n]);
            }
            rest = &after[n..];
        } else if let Some(end) = after.strip_prefix('{').and_then(|a| a.find('}')) {
            let name = &after[1..end + 1];
            match name.parse::<usize>() {
                Ok(idx) if idx < caps.len() => out.push_str(group(idx)),
                Ok(_) => out.push_str(&rest[i..i + end + 3]),
                Err(_) => match caps.name(name) {
                    Some(m) => out.push_str(m.as_str()),
                    None => out.push_str(&rest[i..i + end + 3]),
                },
            }
            rest = &after[end + 2..];
        } else {
            out.push('$');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn next_char(s: &str, at: usize) -> usize {
    s[at..].chars().next().map_or(s.len() + 1, |c| at + c.len_utf8())
}

/// VS Code's whole-word test: each edge of the match is the line's edge, a non-word char, or the match's own edge
/// char is not a word char.
fn is_whole_word(line: &str, r: Range<usize>) -> bool {
    let m = &line[r.clone()];
    let left = r.start == 0
        || !line[..r.start].chars().next_back().is_some_and(is_word_char)
        || !m.chars().next().is_some_and(is_word_char);
    let right = r.end == line.len() || !line[r.end..].chars().next().is_some_and(is_word_char) || !m.chars().next_back().is_some_and(is_word_char);
    left && right
}

/// A line slice without its `\n`.
fn content(line: RopeSlice<'_>) -> Cow<'_, str> {
    let n = line.len();
    let end = if n > 0 && line.byte(n - 1) == b'\n' { n - 1 } else { n };
    slice_str(line.slice(..end))
}

/// Matches overlapping `range` (byte offsets), scanning only the lines it covers. For the visible area.
pub fn find_in_range(rope: &Rope, s: &Searcher, range: Range<usize>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if s.is_empty() {
        return out;
    }
    let end = range.end.min(rope.len());
    let first = rope.byte_to_line_idx(range.start.min(end), LF);
    let mut offset = rope.line_to_byte_idx(first, LF);
    let mut lines = rope.lines_at(first, LF);
    while let Some(line) = lines.next() {
        if offset > end || (offset == end && !range.is_empty()) {
            break;
        }
        let text = content(line);
        for m in s.line_matches(&text, 0) {
            let abs = offset + m.start..offset + m.end;
            if abs.end > range.start && abs.start < end || (range.is_empty() && abs.start == range.start) {
                out.push(abs);
            }
        }
        offset += line.len();
    }
    out
}

/// The first match starting at or after `from`, wrapping to the top. `None` when there is none or on cancel.
pub fn find_next(rope: &Rope, s: &Searcher, from: usize, cancel: &CancelToken) -> Option<Range<usize>> {
    if s.is_empty() {
        return None;
    }
    let from = from.min(rope.len());
    let line0 = rope.byte_to_line_idx(from, LF);
    let total = rope.len_lines(LF);
    let mut offset = rope.line_to_byte_idx(line0, LF);
    let mut lines = rope.lines_at(line0, LF);
    let mut line_idx = line0;
    for n in 0..=total {
        if n % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        let line = match lines.next() {
            Some(l) => l,
            None => {
                // Wrap to the top.
                lines = rope.lines_at(0, LF);
                offset = 0;
                line_idx = 0;
                lines.next()?
            }
        };
        let text = content(line);
        let local_from = if n == 0 { from - offset } else { 0 };
        let mut found = None;
        s.each_line_match(&text, local_from, |r| {
            // Back on the first line after wrapping: only matches before `from` are new.
            if n == total && line_idx == line0 && offset + r.start >= from {
                return false;
            }
            found = Some(offset + r.start..offset + r.end);
            false
        });
        if found.is_some() {
            return found;
        }
        offset += line.len();
        line_idx += 1;
    }
    None
}

/// The last match starting before `from`, wrapping to the bottom. `None` when there is none or on cancel.
pub fn find_prev(rope: &Rope, s: &Searcher, from: usize, cancel: &CancelToken) -> Option<Range<usize>> {
    if s.is_empty() {
        return None;
    }
    let from = from.min(rope.len());
    let total = rope.len_lines(LF);
    let line0 = rope.byte_to_line_idx(from, LF);
    let mut line_idx = line0;
    for n in 0..=total {
        if n % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        let start = rope.line_to_byte_idx(line_idx, LF);
        let text = content(rope.line(line_idx, LF));
        let mut best = None;
        s.each_line_match(&text, 0, |r| {
            let abs = start + r.start..start + r.end;
            let ok = match n {
                0 => abs.start < from,
                _ if n == total => abs.start >= from, // the first line again, after wrapping
                _ => true,
            };
            if ok {
                best = Some(abs);
            }
            true
        });
        if best.is_some() {
            return best;
        }
        line_idx = if line_idx == 0 { total - 1 } else { line_idx - 1 };
    }
    None
}

/// Calls `f` with every match from the top, line by line; stops when `f` returns false. `None` on cancel.
fn scan(rope: &Rope, s: &Searcher, cancel: &CancelToken, mut f: impl FnMut(&str, usize, Range<usize>) -> bool) -> Option<()> {
    if s.is_empty() {
        return Some(());
    }
    let mut offset = 0;
    let mut lines = rope.lines(LF);
    let mut n = 0;
    while let Some(line) = lines.next() {
        if n % CANCEL_EVERY == 0 && cancel.is_cancelled() {
            return None;
        }
        n += 1;
        let text = content(line);
        if !s.each_line_match(&text, 0, |r| f(&text, offset, r)) {
            return Some(());
        }
        offset += line.len();
    }
    Some(())
}

/// Counts matches in the whole document, stopping at `cap`. `None` on cancel. O(document).
pub fn count(rope: &Rope, s: &Searcher, cap: usize, cancel: &CancelToken) -> Option<Count> {
    let mut n = 0;
    scan(rope, s, cancel, |_, _, _| {
        n += 1;
        n < cap
    })?;
    Some(if n >= cap { Count::AtLeast(cap) } else { Count::Exact(n) })
}

/// Every match in the document, at most `cap` of them. `None` on cancel. O(document).
pub fn find_all(rope: &Rope, s: &Searcher, cap: usize, cancel: &CancelToken) -> Option<Vec<Range<usize>>> {
    let mut out = Vec::new();
    scan(rope, s, cancel, |_, off, r| {
        out.push(off + r.start..off + r.end);
        out.len() < cap
    })?;
    Some(out)
}

/// The edits replacing every match (one undo step when the editor applies them). `None` on cancel. O(document).
pub fn replace_all(rope: &Rope, s: &Searcher, replacement: &str, cancel: &CancelToken) -> Option<EditBatch> {
    let mut batch = EditBatch::new();
    let replacement = crate::buffer::normalize_newlines(replacement);
    scan(rope, s, cancel, |line, off, r| {
        batch.replace(off + r.start..off + r.end, s.expand(line, r, &replacement));
        true
    })?;
    Some(batch)
}

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;
