//! Typing and deleting at every cursor: auto-closing pairs, overtype, surround, newline with auto-indent,
//! tab and shift-tab, backspace (pairs, tab stops), forward delete and the word/line deletions.
//!
//! Each function returns an [`EditBatch`] and the selections after it (new coordinates); the editor applies
//! them as one step. Work is proportional to the cursors and the lines they are on.

use std::ops::Range;

use crate::buffer::{Buffer, Edit, is_word_char};
use crate::movement::{word_left, word_right};
use crate::selection::{Selection, Selections};
use crate::settings::Settings;
use crate::transaction::{Bias, EditBatch, map_offset};

/// Chars before which an opening char auto-closes (VS Code's default `autoCloseBefore`), besides the line end.
pub const AUTO_CLOSE_BEFORE: &str = ";:.,=}])> \t";

/// Pairs the editor inserted itself: `(offset of the opening char, offset of the closing char)`.
///
/// Only these closing chars are overtyped (quotes) and deleted along with an empty pair on backspace. A pair is
/// dropped as soon as no caret is inside it or an edit touches its chars.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoClosed {
    pairs: Vec<(usize, usize)>,
}

impl AutoClosed {
    pub fn pairs(&self) -> &[(usize, usize)] {
        &self.pairs
    }

    pub fn clear(&mut self) {
        self.pairs.clear();
    }

    pub fn add(&mut self, open: usize, close: usize) {
        self.pairs.push((open, close));
    }

    /// Whether the char at `offset` is an auto-inserted closing char.
    pub fn is_auto_close_at(&self, offset: usize) -> bool {
        self.pairs.iter().any(|p| p.1 == offset)
    }

    /// The auto pair that is empty around a caret at `offset` (`(|)`).
    pub fn empty_pair_at(&self, buf: &Buffer, offset: usize) -> Option<(usize, usize)> {
        self.pairs.iter().copied().find(|&(o, c)| c == offset && buf.next_grapheme(o) == offset)
    }

    /// Moves the pairs through `edits` (old coordinates), dropping those whose chars an edit touched.
    pub fn map(&mut self, edits: &[Edit]) {
        self.pairs.retain(|&(o, c)| {
            !edits.iter().any(|e| {
                let touches = |at: usize| e.range.start <= at && at < e.range.end;
                touches(o) || touches(c)
            })
        });
        for p in &mut self.pairs {
            *p = (map_offset(edits, p.0, Bias::Right), map_offset(edits, p.1, Bias::Right));
        }
    }

    /// Keeps only pairs some caret is inside (`open < caret <= close`).
    pub fn retain_around(&mut self, sels: &Selections) {
        self.pairs.retain(|&(o, c)| sels.iter().any(|s| s.is_empty() && o < s.head && s.head <= c));
    }
}

/// A command's result: the edits and the selections after them.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub batch: EditBatch,
    pub selections: Vec<Selection>,
    pub primary: usize,
    /// Pairs auto-closed by this plan, in new coordinates.
    pub new_pairs: Vec<(usize, usize)>,
}

impl Plan {
    pub fn selections(&self) -> Selections {
        Selections::new(self.selections.clone(), self.primary)
    }
}

/// Types `text` at every selection.
pub fn type_text(buf: &Buffer, sels: &Selections, text: &str, settings: &Settings, auto: &AutoClosed) -> Plan {
    let mut plan = Plan { primary: sels.primary_index(), ..Plan::default() };
    let mut chars = text.chars();
    let single = match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    };
    for sel in sels.iter() {
        let new_sel = match single {
            Some(c) => type_char(buf, sel, c, settings, auto, &mut plan),
            None => {
                let s = plan.batch.replace(sel.range(), text);
                Selection::caret(s + text.len())
            }
        };
        plan.selections.push(new_sel);
    }
    plan
}

fn type_char(buf: &Buffer, sel: &Selection, c: char, settings: &Settings, auto: &AutoClosed, plan: &mut Plan) -> Selection {
    let len = c.len_utf8();
    let head = sel.head;
    // Surround a selection.
    if !sel.is_empty()
        && settings.auto_surround
        && let Some(close) = settings.closing_of(c)
    {
        let (start, end) = (sel.start(), sel.end());
        let s = plan.batch.insert(start, c.to_string());
        plan.batch.insert(end, close.to_string());
        let inner = s + len..s + len + (end - start);
        return Selection::from_range(inner, sel.is_reversed());
    }
    if sel.is_empty() && buf.char_at(head) == Some(c) && settings.opening_of(c).is_some() {
        // Overtype a closing char: brackets always, quotes only when we inserted them.
        let is_quote = settings.closing_of(c) == Some(c);
        if !is_quote || auto.is_auto_close_at(head) {
            return Selection::caret(plan.batch.new_pos(head) + len);
        }
    }
    if sel.is_empty()
        && settings.auto_close
        && let Some(close) = settings.closing_of(c)
        && should_auto_close(buf, head, c == close)
    {
        let s = plan.batch.insert(head, format!("{c}{close}"));
        plan.new_pairs.push((s, s + len));
        return Selection::caret(s + len);
    }
    let s = plan.batch.replace(sel.range(), c.to_string());
    Selection::caret(s + len)
}

/// VS Code's rule: close only before whitespace, a closing char or the line end; never a quote right after a
/// word char (`don't`, `x'`).
fn should_auto_close(buf: &Buffer, at: usize, is_quote: bool) -> bool {
    let next_ok = match buf.char_at(at) {
        None | Some('\n') => true,
        Some(n) => AUTO_CLOSE_BEFORE.contains(n),
    };
    if !next_ok {
        return false;
    }
    !(is_quote && buf.char_before(at).is_some_and(is_word_char))
}

/// Enter: a newline plus the current line's indent, one level more after an opening bracket (or `:` when the
/// settings say so). Between a bracket pair the closing one goes on its own line.
pub fn newline(buf: &Buffer, sels: &Selections, settings: &Settings) -> Plan {
    let mut plan = Plan { primary: sels.primary_index(), ..Plan::default() };
    let unit = settings.indent_unit();
    for sel in sels.iter() {
        let (start, end) = (sel.start(), sel.end());
        let line = buf.line_of(start);
        let ls = buf.line_start(line);
        let mut indent = buf.indent_text(line);
        indent.truncate(start - ls);
        let before = last_non_ws_before(buf, start, ls);
        let opens = before.is_some_and(|c| matches!(c, '{' | '[' | '('));
        let increase = opens || (settings.indent_after_colon && before == Some(':'));
        let closes = opens && buf.char_at(end) == before.and_then(|o| settings.closing_of(o)) && buf.char_at(end).is_some();
        let (text, caret) = if closes {
            let first = format!("\n{indent}{unit}");
            (format!("{first}\n{indent}"), first.len())
        } else {
            let t = format!("\n{indent}{}", if increase { unit.as_str() } else { "" });
            let n = t.len();
            (t, n)
        };
        let s = plan.batch.replace(start..end, text);
        plan.selections.push(Selection::caret(s + caret));
    }
    plan
}

fn last_non_ws_before(buf: &Buffer, at: usize, line_start: usize) -> Option<char> {
    let mut chars = buf.rope().chars_at(at);
    let mut o = at;
    while o > line_start {
        let c = chars.prev()?;
        o -= c.len_utf8();
        if c != ' ' && c != '\t' {
            return Some(c);
        }
    }
    None
}

/// The lines a selection covers; a non-empty selection ending at a line's start doesn't take that line.
pub fn selection_lines(buf: &Buffer, sel: &Selection) -> (usize, usize) {
    let first = buf.line_of(sel.start());
    let mut last = buf.line_of(sel.end());
    if last > first && sel.end() == buf.line_start(last) {
        last -= 1;
    }
    (first, last)
}

/// Line blocks touched by the selections, merged when they overlap, or also when they are adjacent if `adjacent`.
pub fn line_blocks(buf: &Buffer, sels: &Selections, adjacent: bool) -> Vec<(usize, usize)> {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for sel in sels.iter() {
        let (a, b) = selection_lines(buf, sel);
        match blocks.last_mut() {
            Some(last) if a <= last.1 || (adjacent && a == last.1 + 1) => last.1 = last.1.max(b),
            _ => blocks.push((a, b)),
        }
    }
    blocks
}

/// Tab: indents the touched lines when a selection spans lines, else inserts an indent to the next tab stop.
pub fn tab(buf: &Buffer, sels: &Selections, settings: &Settings) -> Plan {
    if sels.iter().any(|s| buf.line_of(s.end()) > buf.line_of(s.start())) {
        return indent_lines(buf, sels, settings);
    }
    let mut plan = Plan { primary: sels.primary_index(), ..Plan::default() };
    for sel in sels.iter() {
        let text = if settings.insert_spaces {
            let col = buf.display_col(sel.start(), settings.tab_size);
            " ".repeat(settings.tab_size.max(1) - col % settings.tab_size.max(1))
        } else {
            "\t".to_owned()
        };
        let s = plan.batch.replace(sel.range(), text.clone());
        plan.selections.push(Selection::caret(s + text.len()));
    }
    plan
}

/// Indents every touched non-empty line by one level.
pub fn indent_lines(buf: &Buffer, sels: &Selections, settings: &Settings) -> Plan {
    let unit = settings.indent_unit();
    let mut batch = EditBatch::new();
    for (a, b) in line_blocks(buf, sels, false) {
        let multi = b > a;
        for line in a..=b {
            if multi && buf.line_len(line) == 0 {
                continue;
            }
            batch.insert(buf.line_start(line), unit.clone());
        }
    }
    map_selections_for_line_edits(buf, sels, batch)
}

/// Shift-tab: removes one level (up to the previous tab stop of spaces, or one tab) from every touched line.
pub fn outdent_lines(buf: &Buffer, sels: &Selections, settings: &Settings) -> Plan {
    let tab = settings.tab_size.max(1);
    let mut batch = EditBatch::new();
    for (a, b) in line_blocks(buf, sels, false) {
        for line in a..=b {
            let ls = buf.line_start(line);
            let indent = buf.indent_text(line);
            let n = if indent.starts_with('\t') {
                1
            } else {
                let spaces = indent.chars().take_while(|&c| c == ' ').count();
                match spaces % tab {
                    0 => tab.min(spaces),
                    r => r,
                }
            };
            if n > 0 {
                batch.delete(ls..ls + n);
            }
        }
    }
    map_selections_for_line_edits(buf, sels, batch)
}

/// New selections after edits at line starts (indent, outdent, comments): a non-empty selection that starts at
/// a line start keeps covering the whole line; carets and other ends move with the text.
pub(crate) fn map_selections_for_line_edits(buf: &Buffer, sels: &Selections, batch: EditBatch) -> Plan {
    let edits = batch.edits();
    let selections = sels
        .iter()
        .map(|s| {
            let map_end = |o: usize, is_start: bool| {
                let at_line_start = o == buf.line_start(buf.line_of(o));
                let bias = if is_start && !s.is_empty() && at_line_start { Bias::Left } else { Bias::Right };
                map_offset(edits, o, bias)
            };
            let (start, end) = (map_end(s.start(), true), map_end(s.end(), s.is_empty()));
            Selection::from_range(start..end.max(start), s.is_reversed())
        })
        .collect();
    Plan { batch, selections, primary: sels.primary_index(), new_pairs: Vec::new() }
}

/// Deletes one range per selection (overlapping ranges merge); each selection becomes a caret at its range's start.
pub fn delete_ranges(sels: &Selections, mut range_of: impl FnMut(&Selection) -> Range<usize>) -> Plan {
    let mut ranges: Vec<(Range<usize>, usize)> = sels.iter().enumerate().map(|(i, s)| (range_of(s), i)).collect();
    ranges.sort_by_key(|(r, _)| r.start);
    let mut merged: Vec<(Range<usize>, Vec<usize>)> = Vec::new();
    for (r, i) in ranges {
        match merged.last_mut() {
            Some((m, ids)) if r.start <= m.end => {
                m.end = m.end.max(r.end);
                ids.push(i);
            }
            _ => merged.push((r, vec![i])),
        }
    }
    let mut plan = Plan { primary: 0, ..Plan::default() };
    let mut carets = vec![0; sels.len()];
    for (r, ids) in merged {
        let s = plan.batch.delete(r);
        for i in ids {
            carets[i] = s;
        }
    }
    plan.selections = carets.into_iter().map(Selection::caret).collect();
    plan.primary = sels.primary_index();
    plan
}

/// Backspace: a selection is deleted; a caret deletes an empty auto pair around it, spaces back to the previous
/// tab stop when it is in leading spaces, or the grapheme before it.
pub fn backspace(buf: &Buffer, sels: &Selections, settings: &Settings, auto: &AutoClosed) -> Plan {
    let tab = settings.tab_size.max(1);
    delete_ranges(sels, |s| {
        if !s.is_empty() {
            return s.range();
        }
        let h = s.head;
        if let Some((o, c)) = auto.empty_pair_at(buf, h) {
            return o..buf.next_grapheme(c);
        }
        let ls = buf.line_start(buf.line_of(h));
        if h > ls && buf.rope().slice(ls..h).bytes().all(|b| b == b' ') {
            let col = h - ls;
            let target = (col - 1) / tab * tab;
            return ls + target..h;
        }
        buf.prev_grapheme(h)..h
    })
}

/// Delete: a selection, or the grapheme after the caret.
pub fn delete_forward(buf: &Buffer, sels: &Selections) -> Plan {
    delete_ranges(sels, |s| if s.is_empty() { s.head..buf.next_grapheme(s.head) } else { s.range() })
}

pub fn delete_word_left(buf: &Buffer, sels: &Selections) -> Plan {
    delete_ranges(sels, |s| if s.is_empty() { word_left(buf, s.head)..s.head } else { s.range() })
}

pub fn delete_word_right(buf: &Buffer, sels: &Selections) -> Plan {
    delete_ranges(sels, |s| if s.is_empty() { s.head..word_right(buf, s.head) } else { s.range() })
}

/// ⌘⌫: deletes to the line start (at the line start: the line break before it).
pub fn delete_to_line_start(buf: &Buffer, sels: &Selections) -> Plan {
    delete_ranges(sels, |s| {
        if !s.is_empty() {
            return s.range();
        }
        let ls = buf.line_start(buf.line_of(s.head));
        if s.head == ls { buf.prev_grapheme(s.head)..s.head } else { ls..s.head }
    })
}

/// ⌃K: deletes to the line end (at the line end: the line break).
pub fn delete_to_line_end(buf: &Buffer, sels: &Selections) -> Plan {
    delete_ranges(sels, |s| {
        if !s.is_empty() {
            return s.range();
        }
        let le = buf.line_end(buf.line_of(s.head));
        if s.head == le { s.head..buf.next_grapheme(s.head) } else { s.head..le }
    })
}

#[cfg(test)]
#[path = "typing_tests.rs"]
mod tests;
