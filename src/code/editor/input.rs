//! Text input and IME: the platform speaks UTF-16 offsets into the whole document, the model UTF-8 bytes.
//! Ukrainian (and any direct layout) arrives as plain `replace_text_in_range(None, …)`; dead keys and input
//! methods compose through the marked-text calls, drawn underlined.

use std::ops::Range;

use gpui_kit::*;
use sg_editor::Buffer;

use super::{CodeEditor, layout};

/// The platform may ask for text around the caret; it gets at most this many UTF-16 units at once.
const MAX_TEXT_FOR_RANGE: usize = 64 * 1024;

/// A UTF-16 range of the document as bytes.
pub fn utf16_to_bytes(buf: &Buffer, r: &Range<usize>) -> Range<usize> {
    let start = buf.utf16_to_offset(r.start);
    start..buf.utf16_to_offset(r.end).max(start)
}

/// A byte range of the document in UTF-16.
pub fn bytes_to_utf16(buf: &Buffer, r: &Range<usize>) -> Range<usize> {
    buf.offset_to_utf16(r.start)..buf.offset_to_utf16(r.end)
}

/// A UTF-16 range within `text` as bytes of it (clamped, a surrogate half rounds down).
pub fn utf16_in_str(text: &str, r: &Range<usize>) -> Range<usize> {
    let byte = |u: usize| {
        let mut n = 0;
        for (i, c) in text.char_indices() {
            if n >= u {
                return i;
            }
            n += c.len_utf16();
            if n > u {
                return i;
            }
        }
        text.len()
    };
    let start = byte(r.start);
    start..byte(r.end).max(start)
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let range = range.start..range.end.min(range.start + MAX_TEXT_FOR_RANGE);
        let buf = self.ed.buffer();
        let bytes = utf16_to_bytes(buf, &range);
        *adjusted = Some(bytes_to_utf16(buf, &bytes));
        Some(buf.slice(bytes))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let s = self.ed.selections().primary();
        Some(UTF16Selection { range: bytes_to_utf16(self.ed.buffer(), &s.range()), reversed: s.is_reversed() })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.ed.marked_range().map(|r| bytes_to_utf16(self.ed.buffer(), &r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ed.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.ed.is_read_only() {
            return;
        }
        let range = range.map(|r| utf16_to_bytes(self.ed.buffer(), &r));
        let out = self.ed.replace_text_in_range(range, text);
        self.apply(out, cx);
        self.after_typing(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ed.is_read_only() {
            return;
        }
        let range = range.map(|r| utf16_to_bytes(self.ed.buffer(), &r));
        let selected = selected.map(|r| utf16_in_str(text, &r));
        let out = self.ed.replace_and_mark_text_in_range(range, text, selected);
        self.apply(out, cx);
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let fr = self.frame;
        if fr.line_height <= 0. {
            return None;
        }
        let at = self.ed.buffer().utf16_to_offset(range.start);
        let (row, col) = self.row_col(at);
        let scroll_col = if self.map.wrap_width().is_some() { 0. } else { self.scroll_col };
        let x = fr.text.left() + px(layout::col_x(col, scroll_col, fr.cell));
        let y = fr.text.top() + px(layout::row_y(row, self.scroll_row, fr.line_height));
        Some(Bounds::new(point(x, y), size(px(fr.cell), px(fr.line_height))))
    }

    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let fr = self.frame;
        if fr.line_height <= 0. {
            return None;
        }
        let row = layout::row_at(f32::from(p.y - fr.text.top()), self.scroll_row, fr.line_height, self.map.row_count());
        let col = layout::cell_at(f32::from(p.x - fr.text.left()), self.scroll_col, fr.cell);
        let at = self.offset_at(row, col, false);
        Some(self.ed.buffer().offset_to_utf16(at))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        !self.ed.is_read_only()
    }
}

#[cfg(test)]
mod tests {
    use super::{Buffer, bytes_to_utf16, utf16_in_str, utf16_to_bytes};

    #[test]
    fn utf16_ranges_map_to_bytes_through_cyrillic_and_emoji() {
        let buf = Buffer::new("при😀в\nї");
        // п р и = 3 units / 6 bytes; 😀 = 2 units / 4 bytes.
        assert_eq!(utf16_to_bytes(&buf, &(0..3)), 0..6);
        assert_eq!(utf16_to_bytes(&buf, &(3..5)), 6..10);
        assert_eq!(utf16_to_bytes(&buf, &(5..6)), 10..12);
        assert_eq!(bytes_to_utf16(&buf, &(10..15)), 5..8);
        // Past the end clamps; half a surrogate rounds down.
        assert_eq!(utf16_to_bytes(&buf, &(7..100)), 13..15);
        assert_eq!(utf16_to_bytes(&buf, &(4..4)), 6..6);
    }

    #[test]
    fn utf16_within_inserted_text() {
        assert_eq!(utf16_in_str("ґа", &(1..2)), 2..4);
        assert_eq!(utf16_in_str("a😀b", &(1..3)), 1..5);
        assert_eq!(utf16_in_str("a😀b", &(2..2)), 1..1);
        assert_eq!(utf16_in_str("ab", &(5..9)), 2..2);
    }
}
