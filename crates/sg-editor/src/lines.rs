//! Line commands at every cursor: move lines up/down (⌥↑/⌥↓), copy lines up/down (⇧⌥↑/⇧⌥↓), delete lines
//! (⇧⌘K), join lines, duplicate (⌘⇧D, ported from `src/ide/duplicate.rs`), select line (⌘L) and trimming
//! trailing whitespace. Work is proportional to the lines the selections touch, except
//! [`trim_trailing_whitespace`], which is an explicit whole-document pass.

use crate::buffer::{Buffer, LF};
use crate::selection::{Selection, Selections};
use crate::transaction::{Bias, EditBatch, map_offset};
use crate::typing::{Plan, line_blocks};

/// The byte offset of char column `col` in `text` (its end past the last char).
fn byte_of_char_col(text: &str, col: usize) -> usize {
    text.char_indices().nth(col).map_or(text.len(), |(i, _)| i)
}

/// ⌥↑ / ⌥↓: swaps each block of touched lines with the line above or below it. Blocks at the edge stay.
pub fn move_lines(buf: &Buffer, sels: &Selections, up: bool) -> Plan {
    let blocks = line_blocks(buf, sels, true);
    let mut batch = EditBatch::new();
    // The shift of every selection, by block; lengths don't change, so offsets outside the blocks stay put.
    let mut shifts: Vec<(usize, usize, isize)> = Vec::new();
    for &(a, b) in &blocks {
        let block = buf.slice(buf.line_start(a)..buf.line_end(b));
        if up && a > 0 {
            let prev = buf.line_text(a - 1).into_owned();
            batch.replace(buf.line_start(a - 1)..buf.line_end(b), format!("{block}\n{prev}"));
            shifts.push((a, b, -(prev.len() as isize + 1)));
        } else if !up && b < buf.max_line() {
            let next = buf.line_text(b + 1).into_owned();
            batch.replace(buf.line_start(a)..buf.line_end(b + 1), format!("{next}\n{block}"));
            shifts.push((a, b, next.len() as isize + 1));
        }
    }
    let len = buf.len();
    let selections = sels
        .iter()
        .map(|s| {
            let (first, _) = crate::typing::selection_lines(buf, s);
            let shift = shifts.iter().find(|(a, b, _)| (*a..=*b).contains(&first)).map_or(0, |x| x.2);
            let f = |o: usize| ((o as isize + shift).max(0) as usize).min(len);
            Selection { anchor: f(s.anchor), head: f(s.head), goal: s.goal }
        })
        .collect();
    Plan { batch, selections, primary: sels.primary_index(), new_pairs: Vec::new() }
}

/// ⇧⌥↓ / ⇧⌥↑: copies each block of touched lines below (selections move onto the copy) or above (they stay on
/// the upper copy).
pub fn copy_lines(buf: &Buffer, sels: &Selections, up: bool) -> Plan {
    let blocks = line_blocks(buf, sels, false);
    let mut batch = EditBatch::new();
    let mut bases: Vec<(usize, usize, usize, isize)> = Vec::new(); // (a, b, old block start, new-minus-old shift)
    for &(a, b) in &blocks {
        let (ls, le) = (buf.line_start(a), buf.line_end(b));
        let block = buf.slice(ls..le);
        let base = batch.new_pos(ls);
        if up {
            batch.insert(ls, format!("{block}\n"));
            bases.push((a, b, ls, base as isize - ls as isize));
        } else {
            batch.insert(le, format!("\n{block}"));
            bases.push((a, b, ls, base as isize - ls as isize + block.len() as isize + 1));
        }
    }
    let selections = sels
        .iter()
        .map(|s| {
            let (first, _) = crate::typing::selection_lines(buf, s);
            let shift = bases.iter().find(|(a, b, _, _)| (*a..=*b).contains(&first)).map_or(0, |x| x.3);
            let f = |o: usize| (o as isize + shift) as usize;
            Selection { anchor: f(s.anchor), head: f(s.head), goal: s.goal }
        })
        .collect();
    Plan { batch, selections, primary: sels.primary_index(), new_pairs: Vec::new() }
}

/// ⇧⌘K: deletes every touched line. The caret lands on the line that takes the block's place (the one above
/// when the block was last), in the first selection's char column.
pub fn delete_lines(buf: &Buffer, sels: &Selections) -> Plan {
    let blocks = line_blocks(buf, sels, true);
    let mut batch = EditBatch::new();
    let mut carets = Vec::new();
    let mut primary = 0;
    for &(a, b) in &blocks {
        let in_block: Vec<usize> = sels.iter().enumerate().filter(|(_, s)| (a..=b).contains(&buf.line_of(s.head))).map(|(i, _)| i).collect();
        if in_block.contains(&sels.primary_index()) {
            primary = carets.len();
        }
        let col = in_block.first().map_or(0, |&i| buf.char_col(sels.all()[i].head));
        let caret = if b < buf.max_line() {
            let s = batch.delete(buf.line_start(a)..buf.line_start(b + 1));
            s + byte_of_char_col(&buf.line_text(b + 1), col)
        } else if a > 0 {
            let prev = buf.line_text(a - 1);
            let s = batch.delete(buf.line_end(a - 1)..buf.len());
            s - prev.len() + byte_of_char_col(&prev, col)
        } else {
            batch.delete(0..buf.len())
        };
        carets.push(Selection::caret(caret));
    }
    Plan { batch, selections: carets, primary, new_pairs: Vec::new() }
}

/// Join lines: a caret (or a one-line selection) joins its line with the next one, a selection joins all its
/// lines. The line break and the next line's indent become one space (none after whitespace or around an
/// empty line). A caret lands at the join.
pub fn join_lines(buf: &Buffer, sels: &Selections) -> Plan {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for s in sels.iter() {
        let first = buf.line_of(s.start());
        let last = buf.line_of(s.end()).max(first + 1).min(buf.max_line());
        if last == first {
            continue;
        }
        match ranges.last_mut() {
            Some(r) if first <= r.1 => r.1 = r.1.max(last),
            _ => ranges.push((first, last)),
        }
    }
    let mut batch = EditBatch::new();
    let mut joins: Vec<(usize, usize)> = Vec::new(); // (line, new offset of its join)
    for (first, last) in ranges {
        for line in first..last {
            let le = buf.line_end(line);
            let next_content = buf.first_non_ws(line + 1);
            let ends_ws = le == buf.line_start(line) || buf.char_before(le).is_some_and(char::is_whitespace);
            let sep = if ends_ws || next_content == buf.line_end(line + 1) { "" } else { " " };
            let at = batch.replace(le..next_content, sep);
            joins.push((line, at));
        }
    }
    let edits = batch.edits().to_vec();
    let selections = sels
        .iter()
        .map(|s| match joins.iter().find(|(l, _)| *l == buf.line_of(s.head)) {
            Some(&(_, at)) if s.is_empty() => Selection::caret(at),
            _ => Selection::from_range(map_offset(&edits, s.start(), Bias::Left)..map_offset(&edits, s.end(), Bias::Right), s.is_reversed()),
        })
        .collect();
    Plan { batch, selections, primary: sels.primary_index(), new_pairs: Vec::new() }
}

/// ⌘⇧D, as in Sublime and VS Code: a selection is inserted again right after itself (the copy selected); a bare
/// caret duplicates its line below, moving onto the copy at the same column. Several carets on one line make
/// one copy. Ported from `src/ide/duplicate.rs`, extended to every cursor.
pub fn duplicate(buf: &Buffer, sels: &Selections) -> Plan {
    let selected_lines: Vec<usize> = sels.iter().filter(|s| !s.is_empty()).flat_map(|s| [buf.line_of(s.start()), buf.line_of(s.end())]).collect();
    let mut batch = EditBatch::new();
    let mut out = Vec::with_capacity(sels.len());
    let mut done_line: Option<(usize, isize)> = None; // the last duplicated line and the shift of its carets
    for s in sels.iter() {
        if !s.is_empty() {
            let copy = buf.slice(s.range());
            let at = batch.insert(s.end(), copy.clone());
            out.push(Selection::from_range(at..at + copy.len(), s.is_reversed()));
            continue;
        }
        let line = buf.line_of(s.head);
        if selected_lines.contains(&line) {
            // A selection on the same line is duplicated already; this caret just follows the edits.
            out.push(Selection::caret(map_offset(batch.edits(), s.head, Bias::Left)));
            continue;
        }
        match done_line {
            Some((l, shift)) if l == line => out.push(Selection::caret((s.head as isize + shift) as usize)),
            _ => {
                let (ls, le) = (buf.line_start(line), buf.line_end(line));
                let base = batch.new_pos(ls);
                batch.insert(le, format!("\n{}", buf.slice(ls..le)));
                let shift = base as isize - ls as isize + (le - ls) as isize + 1;
                done_line = Some((line, shift));
                out.push(Selection::caret((s.head as isize + shift) as usize));
            }
        }
    }
    Plan { batch, selections: out, primary: sels.primary_index(), new_pairs: Vec::new() }
}

/// ⌘L: each selection grows to whole lines including the line break; when it already is whole lines, by one more.
pub fn select_lines(buf: &Buffer, sels: &Selections) -> Selections {
    sels.map(|s| {
        let a = buf.line_of(s.start());
        let ls = buf.line_start(a);
        let mut last = buf.line_of(s.end());
        // A selection ending at a line start takes that line only when it is whole lines already (⌘L again).
        if !s.is_empty() && last > a && s.end() == buf.line_start(last) && s.start() != ls {
            last -= 1;
        }
        let end = if last < buf.max_line() { buf.line_start(last + 1) } else { buf.len() };
        Selection::new(ls, end)
    })
}

/// Edits that remove trailing spaces and tabs from every line. O(document): an explicit pass (e.g. on save).
pub fn trim_trailing_whitespace(buf: &Buffer) -> EditBatch {
    let mut batch = EditBatch::new();
    let mut offset = 0;
    let mut lines = buf.rope().lines(LF);
    while let Some(line) = lines.next() {
        let len = line.len();
        let content = if len > 0 && line.byte(len - 1) == b'\n' { len - 1 } else { len };
        let mut end = content;
        while end > 0 && matches!(line.byte(end - 1), b' ' | b'\t') {
            end -= 1;
        }
        if end < content {
            batch.delete(offset + end..offset + content);
        }
        offset += len;
    }
    batch
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
