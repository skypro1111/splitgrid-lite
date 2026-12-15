//! The text buffer: a ropey 2 [`Rope`] plus a version counter and the file's line ending.
//!
//! - The rope always holds LF line breaks. A CRLF file is normalised on load and `\r\n` is written back by
//!   [`Buffer::text_for_save`] / [`Buffer::write_to`]. Every string that goes into the buffer must already be
//!   normalised ([`normalize_newlines`]); [`crate::Editor`]'s entry points do that.
//! - Offsets are UTF-8 byte offsets and always sit on char boundaries. Lines are counted with
//!   [`LineType::LF`], the same metric gpui-component's highlighter uses.
//! - Every lookup is O(log n) on the rope, or O(length of one line) for column work; nothing here walks the
//!   document except the explicit whole-document helpers (`text_for_save`, `write_to`, `to_string`).

use std::borrow::Cow;
use std::io;
use std::ops::Range;

use ropey::{LineType, Rope, RopeSlice};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

/// The one line metric used everywhere (gpui-component's highlighter uses it too).
pub(crate) const LF: LineType = LineType::LF;

/// The line ending a file is saved with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }

    /// The ending of the first line break in `text` (LF when there is none).
    pub fn detect(text: &str) -> LineEnding {
        match text.find('\n') {
            Some(i) if i > 0 && text.as_bytes()[i - 1] == b'\r' => LineEnding::CrLf,
            _ => LineEnding::Lf,
        }
    }
}

/// A position as tree-sitter counts it: zero-based row and a byte column within the row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn new(row: usize, column: usize) -> Point {
        Point { row, column }
    }

    /// The point after `text` is inserted at `self`.
    pub fn advance(self, text: &str) -> Point {
        match text.rfind('\n') {
            None => Point::new(self.row, self.column + text.len()),
            Some(last) => Point::new(self.row + text.bytes().filter(|&b| b == b'\n').count(), text.len() - last - 1),
        }
    }
}

/// One replacement applied to the rope, with exactly what tree-sitter's `InputEdit` needs.
///
/// A list of them is sequential: each is relative to the text after the ones before it were applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeEdit {
    pub start_byte: usize,
    pub old_end_byte: usize,
    pub new_end_byte: usize,
    pub start_pos: Point,
    pub old_end_pos: Point,
    pub new_end_pos: Point,
}

impl ChangeEdit {
    /// The line delta of the edit: (first row touched, rows it covered before, rows it covers after).
    pub fn line_delta(&self) -> (usize, usize, usize) {
        let start = self.start_pos.row;
        (start, self.old_end_pos.row - start, self.new_end_pos.row - start)
    }
}

/// A replacement of `range` (byte offsets in the text before the edit) with `text`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Edit {
        Edit { range, text: text.into() }
    }
}

/// VS Code's default `editor.wordSeparators`.
pub const WORD_SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

/// How word movement and whole-word search classify a char.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    Whitespace,
    Separator,
    Regular,
}

pub fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if WORD_SEPARATORS.contains(c) {
        CharClass::Separator
    } else {
        CharClass::Regular
    }
}

pub fn is_word_char(c: char) -> bool {
    char_class(c) == CharClass::Regular
}

/// Monospace cell width of a char: 0 for combining and zero-width marks, 2 for wide East Asian and emoji,
/// 1 otherwise. A deliberately small table: good enough for caret placement, not a full UAX #11.
pub fn char_width(c: char) -> usize {
    let u = c as u32;
    if u < 0x300 {
        return 1;
    }
    match u {
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F | 0x0E31 | 0x0E34..=0x0E3A
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF => 0,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE | 0x2614..=0x2615
        | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA
        | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757
        | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x16FE0..=0x18AFF | 0x1B000..=0x1B2FF | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F200..=0x1F2FF
        | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB | 0x1F90C..=0x1F9FF | 0x1FA70..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Width of a grapheme cluster: its widest char, but at least 1 (an emoji presentation selector makes it 2).
pub fn grapheme_width(g: &str) -> usize {
    if g.contains('\u{FE0F}') {
        return 2;
    }
    g.chars().map(char_width).max().unwrap_or(0).max(1)
}

/// The display width of `text` starting at display column `start_col` (tabs stop every `tab_size` columns).
pub fn text_width(text: &str, start_col: usize, tab_size: usize) -> usize {
    let mut col = start_col;
    for g in text.graphemes(true) {
        col = advance_col(col, g, tab_size);
    }
    col - start_col
}

/// The column after grapheme `g` drawn at `col`.
pub(crate) fn advance_col(col: usize, g: &str, tab_size: usize) -> usize {
    if g == "\t" { (col / tab_size.max(1) + 1) * tab_size.max(1) } else { col + grapheme_width(g) }
}

/// Turns `\r\n` into `\n`. Lone `\r`s are kept as ordinary chars.
pub fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") { Cow::Owned(text.replace("\r\n", "\n")) } else { Cow::Borrowed(text) }
}

/// A rope slice as a `&str` when it is contiguous, else an owned copy.
pub(crate) fn slice_str(slice: RopeSlice<'_>) -> Cow<'_, str> {
    slice.into()
}

/// The text model. See the module docs.
#[derive(Clone, Debug, Default)]
pub struct Buffer {
    rope: Rope,
    version: u64,
    line_ending: LineEnding,
}

impl Buffer {
    /// A buffer from file text: detects the line ending and normalises CRLF to LF.
    pub fn new(text: &str) -> Buffer {
        let line_ending = LineEnding::detect(text);
        Buffer { rope: Rope::from_str(&normalize_newlines(text)), version: 0, line_ending }
    }

    /// Like [`Buffer::new`], without copying text that needs no normalisation.
    pub fn from_string(text: String) -> Buffer {
        let line_ending = LineEnding::detect(&text);
        let text = if text.contains("\r\n") { text.replace("\r\n", "\n") } else { text };
        Buffer { rope: Rope::from(text), version: 0, line_ending }
    }

    /// A buffer over a rope that already holds LF-only text (e.g. built in the background).
    pub fn from_rope(rope: Rope, line_ending: LineEnding) -> Buffer {
        Buffer { rope, version: 0, line_ending }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Bumped by every change of the text (edits, undo, redo).
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn set_line_ending(&mut self, ending: LineEnding) {
        self.line_ending = ending;
    }

    pub fn len(&self) -> usize {
        self.rope.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len() == 0
    }

    /// The whole text with LF breaks. O(document).
    #[allow(clippy::inherent_to_string)]
    pub fn to_string(&self) -> String {
        self.rope.to_string()
    }

    /// The whole text with the file's own line ending. O(document): for saving only.
    pub fn text_for_save(&self) -> String {
        let text = self.rope.to_string();
        match self.line_ending {
            LineEnding::Lf => text,
            LineEnding::CrLf => text.replace('\n', "\r\n"),
        }
    }

    /// Streams the text with the file's line ending, chunk by chunk.
    pub fn write_to(&self, mut out: impl io::Write) -> io::Result<()> {
        for chunk in self.rope.chunks() {
            match self.line_ending {
                LineEnding::Lf => out.write_all(chunk.as_bytes())?,
                LineEnding::CrLf => {
                    let mut rest = chunk;
                    while let Some(i) = rest.find('\n') {
                        out.write_all(&rest.as_bytes()[..i])?;
                        out.write_all(b"\r\n")?;
                        rest = &rest[i + 1..];
                    }
                    out.write_all(rest.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    // ---- lines and points ----

    /// Number of lines: one more than the number of `\n`s.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines(LF)
    }

    /// The last line's index.
    pub fn max_line(&self) -> usize {
        self.line_count() - 1
    }

    /// Byte offset of `line`'s start (clamped to the last line).
    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte_idx(line.min(self.max_line()), LF)
    }

    /// Byte offset of `line`'s end, before its `\n`.
    pub fn line_end(&self, line: usize) -> usize {
        let line = line.min(self.max_line());
        if line < self.max_line() { self.rope.line_to_byte_idx(line + 1, LF) - 1 } else { self.len() }
    }

    /// `line`'s content range, without the `\n`.
    pub fn line_range(&self, line: usize) -> Range<usize> {
        self.line_start(line)..self.line_end(line)
    }

    /// `line`'s length in bytes, without the `\n`.
    pub fn line_len(&self, line: usize) -> usize {
        let r = self.line_range(line);
        r.end - r.start
    }

    /// `line`'s text without the `\n`; borrowed when the rope stores it contiguously.
    pub fn line_text(&self, line: usize) -> Cow<'_, str> {
        slice_str(self.rope.slice(self.line_range(line)))
    }

    /// The line `offset` is on.
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.byte_to_line_idx(offset.min(self.len()), LF)
    }

    /// `offset` as a (row, byte column) point.
    pub fn point(&self, offset: usize) -> Point {
        let offset = offset.min(self.len());
        let row = self.line_of(offset);
        Point::new(row, offset - self.line_start(row))
    }

    /// The offset of a point, clamped to its line and to a char boundary.
    pub fn offset_of_point(&self, p: Point) -> usize {
        let r = self.line_range(p.row);
        self.clamp((r.start + p.column).min(r.end))
    }

    /// Clamps to the text and down to a char boundary.
    pub fn clamp(&self, offset: usize) -> usize {
        let o = offset.min(self.len());
        self.rope.floor_char_boundary(o)
    }

    /// Text of `range` (clamped). Allocates: keep it to short ranges or explicit operations.
    pub fn slice(&self, range: Range<usize>) -> String {
        let s = self.clamp(range.start);
        let e = self.clamp(range.end).max(s);
        self.rope.slice(s..e).to_string()
    }

    /// Whether the text at byte `at` starts with `s` (byte comparison: `at` needn't be a char boundary).
    pub fn has_at(&self, at: usize, s: &str) -> bool {
        at + s.len() <= self.len() && self.rope.bytes_at(at).take(s.len()).eq(s.bytes())
    }

    /// The char starting at `offset`.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        self.rope.get_char(offset).ok()
    }

    /// The char ending at `offset`.
    pub fn char_before(&self, offset: usize) -> Option<char> {
        if offset == 0 || offset > self.len() {
            return None;
        }
        self.char_at(self.rope.floor_char_boundary(offset - 1))
    }

    /// Byte offset of the first non-whitespace char of `line` (the line's end when it is blank).
    pub fn first_non_ws(&self, line: usize) -> usize {
        let r = self.line_range(line);
        let mut o = r.start;
        for c in self.rope.chars_at(r.start) {
            if o >= r.end || !(c == ' ' || c == '\t') {
                break;
            }
            o += 1;
        }
        o.min(r.end)
    }

    /// The leading whitespace of `line`.
    pub fn indent_text(&self, line: usize) -> String {
        let s = self.line_start(line);
        self.slice(s..self.first_non_ws(line))
    }

    /// Whether `line` holds only whitespace.
    pub fn is_blank_line(&self, line: usize) -> bool {
        self.first_non_ws(line) == self.line_end(line)
    }

    // ---- columns ----

    /// Column of `offset` in chars from its line start. O(log n).
    pub fn char_col(&self, offset: usize) -> usize {
        let o = self.clamp(offset);
        self.rope.byte_to_char_idx(o) - self.rope.byte_to_char_idx(self.line_start(self.line_of(o)))
    }

    /// Display column of `offset`: tabs expand to `tab_size` stops, wide chars count 2. O(length of the line before it).
    pub fn display_col(&self, offset: usize, tab_size: usize) -> usize {
        let o = self.clamp(offset);
        let start = self.line_start(self.line_of(o));
        text_width(&slice_str(self.rope.slice(start..o)), 0, tab_size)
    }

    /// The last grapheme boundary of `line` whose display column is `<= col` (the line's end past it).
    pub fn offset_at_display_col(&self, line: usize, col: usize, tab_size: usize) -> usize {
        let r = self.line_range(line);
        let text = slice_str(self.rope.slice(r.clone()));
        r.start + offset_in_text_at_col(&text, 0, col, tab_size, false)
    }

    /// The grapheme boundary of `line` nearest to display column `col` (for mouse clicks).
    pub fn offset_nearest_display_col(&self, line: usize, col: usize, tab_size: usize) -> usize {
        let r = self.line_range(line);
        let text = slice_str(self.rope.slice(r.clone()));
        r.start + offset_in_text_at_col(&text, 0, col, tab_size, true)
    }

    // ---- UTF-16 (for the platform input handler) ----

    pub fn offset_to_utf16(&self, offset: usize) -> usize {
        self.rope.byte_to_utf16_idx(self.clamp(offset))
    }

    /// The byte offset of a UTF-16 index (clamped; a surrogate half rounds down).
    pub fn utf16_to_offset(&self, utf16: usize) -> usize {
        let u = utf16.min(self.rope.len_utf16());
        self.clamp(self.rope.utf16_to_byte_idx(u))
    }

    // ---- graphemes and words ----

    /// The grapheme boundary after `offset` (the text's end at the end).
    pub fn next_grapheme(&self, offset: usize) -> usize {
        let len = self.len();
        let offset = self.clamp(offset);
        if offset >= len {
            return len;
        }
        let (mut chunk, mut chunk_start) = self.rope.chunk(offset);
        let mut gc = GraphemeCursor::new(offset, len, true);
        loop {
            match gc.next_boundary(chunk, chunk_start) {
                Ok(None) => return len,
                Ok(Some(n)) => return n,
                Err(GraphemeIncomplete::NextChunk) => {
                    chunk_start += chunk.len();
                    if chunk_start >= len {
                        return len;
                    }
                    (chunk, chunk_start) = self.rope.chunk(chunk_start);
                }
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (ctx, ctx_start) = self.rope.chunk(n - 1);
                    gc.provide_context(&ctx[..n - ctx_start], ctx_start);
                }
                Err(_) => return self.clamp(offset + 1).max(offset + 1).min(len),
            }
        }
    }

    /// The grapheme boundary before `offset` (0 at the start).
    pub fn prev_grapheme(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        if offset == 0 {
            return 0;
        }
        let (mut chunk, mut chunk_start) = self.rope.chunk(offset - 1);
        let mut gc = GraphemeCursor::new(offset, self.len(), true);
        loop {
            match gc.prev_boundary(chunk, chunk_start) {
                Ok(None) => return 0,
                Ok(Some(n)) => return n,
                Err(GraphemeIncomplete::PrevChunk) => (chunk, chunk_start) = self.rope.chunk(chunk_start - 1),
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (ctx, ctx_start) = self.rope.chunk(n - 1);
                    gc.provide_context(&ctx[..n - ctx_start], ctx_start);
                }
                Err(_) => return self.rope.floor_char_boundary(offset - 1),
            }
        }
    }

    /// The run of word chars at `offset`: the one starting there, else the one ending there.
    pub fn word_at(&self, offset: usize) -> Option<Range<usize>> {
        let o = self.clamp(offset);
        let line = self.line_range(self.line_of(o));
        let mut start = o;
        let mut back = self.rope.chars_at(o);
        while let Some(c) = back.prev() {
            if start <= line.start || !is_word_char(c) {
                break;
            }
            start -= c.len_utf8();
        }
        let mut end = o;
        for c in self.rope.chars_at(o) {
            if end >= line.end || !is_word_char(c) {
                break;
            }
            end += c.len_utf8();
        }
        (end > start).then_some(start..end)
    }

    // ---- mutation ----

    /// Applies `edits` (ascending, non-overlapping, on char boundaries, LF-only text) back to front.
    ///
    /// Returns the [`ChangeEdit`]s in the order they were applied (back to front, so each one's coordinates are
    /// valid when it is applied) and the removed text of each edit, in the edits' own (ascending) order.
    pub fn apply(&mut self, edits: &[Edit]) -> (Vec<ChangeEdit>, Vec<String>) {
        debug_assert!(edits.windows(2).all(|w| w[0].range.end <= w[1].range.start), "edits must be sorted and disjoint");
        let mut changes = Vec::with_capacity(edits.len());
        let mut removed = vec![String::new(); edits.len()];
        for (i, e) in edits.iter().enumerate().rev() {
            let (start, end) = (e.range.start, e.range.end);
            assert!(start <= end && end <= self.len(), "edit {start}..{end} out of bounds (len {})", self.len());
            debug_assert!(self.rope.is_char_boundary(start) && self.rope.is_char_boundary(end));
            debug_assert!(!e.text.contains("\r\n"), "insert normalised text");
            if start == end && e.text.is_empty() {
                continue;
            }
            let start_pos = self.point(start);
            let old_end_pos = self.point(end);
            if end > start {
                removed[i] = self.rope.slice(start..end).to_string();
                self.rope.remove(start..end);
            }
            if !e.text.is_empty() {
                self.rope.insert(start, &e.text);
            }
            changes.push(ChangeEdit {
                start_byte: start,
                old_end_byte: end,
                new_end_byte: start + e.text.len(),
                start_pos,
                old_end_pos,
                new_end_pos: start_pos.advance(&e.text),
            });
        }
        if !changes.is_empty() {
            self.version += 1;
        }
        (changes, removed)
    }
}

/// The byte offset in `text` (drawn from display column `start_col`) of the boundary at display column `col`:
/// the last one at or before it, or the nearest one when `nearest`.
pub(crate) fn offset_in_text_at_col(text: &str, start_col: usize, col: usize, tab_size: usize, nearest: bool) -> usize {
    let mut cur = start_col;
    for (i, g) in text.grapheme_indices(true) {
        if cur >= col {
            return i;
        }
        let next = advance_col(cur, g, tab_size);
        if next > col {
            return if nearest && next - col < col - cur { i + g.len() } else { i };
        }
        cur = next;
    }
    text.len()
}

#[cfg(test)]
#[path = "buffer_tests.rs"]
mod tests;
