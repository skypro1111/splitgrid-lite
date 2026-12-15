//! ⌘/ (toggle line comment) and ⇧⌥A (toggle block comment) at every cursor.
//!
//! The rules are those of `src/ide/comment.rs` (which stays where it is), done per block of touched lines:
//! when every non-blank line of a block is commented, uncomment them; otherwise comment them all at the
//! block's smallest indent. Languages without line comments (HTML, Markdown, CSS) get the block wrapped.

use crate::buffer::Buffer;
use crate::selection::{Selection, Selections};
use crate::transaction::EditBatch;
use crate::typing::{Plan, line_blocks, map_selections_for_line_edits};

/// What ⌘/ does in a language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Line(&'static str),
    Block(&'static str, &'static str),
}

/// ⌘/'s syntax for a highlighter language name (see `src/ide/files.rs` `language()`).
pub fn syntax(language: &str) -> Option<Syntax> {
    Some(match language {
        "rust" | "javascript" | "typescript" | "tsx" | "go" | "java" | "kotlin" | "swift" | "c" | "cpp" | "csharp" | "php" | "scala"
        | "zig" | "proto" | "json" => Syntax::Line("//"),
        "python" | "ruby" | "bash" | "yaml" | "toml" | "make" | "cmake" | "elixir" | "graphql" => Syntax::Line("#"),
        "sql" | "lua" => Syntax::Line("--"),
        "html" | "markdown" | "svelte" => Syntax::Block("<!--", "-->"),
        "css" => Syntax::Block("/*", "*/"),
        _ => return None,
    })
}

/// ⇧⌥A's delimiters for a language.
pub fn block_syntax(language: &str) -> Option<(&'static str, &'static str)> {
    Some(match language {
        "rust" | "javascript" | "typescript" | "tsx" | "go" | "java" | "kotlin" | "swift" | "c" | "cpp" | "csharp" | "php" | "scala"
        | "proto" | "json" | "css" | "sql" => ("/*", "*/"),
        "html" | "markdown" | "svelte" => ("<!--", "-->"),
        "python" => ("\"\"\"", "\"\"\""),
        "lua" => ("--[[", "]]"),
        _ => return None,
    })
}

/// ⌘/ for `language`; `None` when the language has no comments.
pub fn toggle_line_comment(buf: &Buffer, sels: &Selections, language: &str) -> Option<Plan> {
    Some(match syntax(language)? {
        Syntax::Line(prefix) => toggle_lines(buf, sels, prefix),
        Syntax::Block(open, close) => toggle_line_blocks(buf, sels, open, close),
    })
}

fn toggle_lines(buf: &Buffer, sels: &Selections, prefix: &str) -> Plan {
    let mut batch = EditBatch::new();
    for (a, b) in line_blocks(buf, sels, false) {
        let content: Vec<(usize, usize)> = (a..=b).map(|l| (l, buf.first_non_ws(l))).filter(|&(l, f)| f < buf.line_end(l)).collect();
        if content.is_empty() {
            continue;
        }
        let starts_with = |at: usize, s: &str| buf.rope().slice(at..(at + s.len()).min(buf.len())) == *s;
        if content.iter().all(|&(_, f)| starts_with(f, prefix)) {
            for &(_, f) in &content {
                let space = usize::from(buf.char_at(f + prefix.len()) == Some(' '));
                batch.delete(f..f + prefix.len() + space);
            }
        } else {
            let at = content.iter().map(|&(l, f)| f - buf.line_start(l)).min().unwrap_or(0);
            for &(l, _) in &content {
                batch.insert(buf.line_start(l) + at, format!("{prefix} "));
            }
        }
    }
    map_selections_for_line_edits(buf, sels, batch)
}

/// Wraps or unwraps each block of touched lines (from its indent to its trimmed end), with the rules of
/// `src/ide/comment.rs`'s `toggle_block`, as edits at the two ends so the selections follow the text.
fn toggle_line_blocks(buf: &Buffer, sels: &Selections, open: &str, close: &str) -> Plan {
    let mut batch = EditBatch::new();
    for (a, b) in line_blocks(buf, sels, false) {
        let (ls, le) = (buf.line_start(a), buf.line_end(b));
        let block = buf.slice(ls..le);
        let i = block.len() - block.trim_start_matches([' ', '\t']).len();
        let body = block[i..].trim_end();
        if body.is_empty() {
            continue;
        }
        let (bs, be) = (ls + i, ls + i + body.len());
        if let Some(inner) = body.strip_prefix(open).and_then(|b| b.strip_suffix(close)) {
            let lead = open.len() + usize::from(inner.starts_with(' '));
            let trail = close.len() + usize::from(inner.len() > 1 && inner.ends_with(' '));
            if bs + lead <= be - trail {
                batch.delete(bs..bs + lead);
                batch.delete(be - trail..be);
            } else {
                batch.delete(bs..be);
            }
        } else {
            batch.insert(bs, format!("{open} "));
            batch.insert(be, format!(" {close}"));
        }
    }
    map_selections_for_line_edits(buf, sels, batch)
}

/// ⇧⌥A: wraps each selection in the language's block comment (a caret gets an empty `/*  */` with the caret in
/// it), or unwraps it when the selection is a block comment or sits right inside one.
pub fn toggle_block_comment(buf: &Buffer, sels: &Selections, language: &str) -> Option<Plan> {
    let (open, close) = block_syntax(language)?;
    let mut batch = EditBatch::new();
    let mut out = Vec::with_capacity(sels.len());
    for s in sels.iter() {
        let (start, end) = (s.start(), s.end());
        if s.is_empty() {
            let at = batch.insert(start, format!("{open}  {close}"));
            out.push(Selection::caret(at + open.len() + 1));
            continue;
        }
        let text = buf.slice(start..end);
        let trimmed = text.trim();
        let lead = text.len() - text.trim_start().len();
        if trimmed.len() >= open.len() + close.len() && trimmed.starts_with(open) && trimmed.ends_with(close) {
            let inner = &trimmed[open.len()..trimmed.len() - close.len()];
            let inner = inner.strip_prefix(' ').unwrap_or(inner);
            let inner = inner.strip_suffix(' ').unwrap_or(inner);
            let new = format!("{}{inner}{}", &text[..lead], &text[lead + trimmed.len()..]);
            let at = batch.replace(start..end, new.clone());
            out.push(Selection::from_range(at..at + new.len(), s.is_reversed()));
            continue;
        }
        // Delimiters right around the selection, with or without a space.
        let around = |o: &str, c: &str| {
            start >= o.len() && buf.rope().slice(start - o.len()..start) == *o && buf.rope().slice(end..(end + c.len()).min(buf.len())) == *c
        };
        let (o_sp, c_sp) = (format!("{open} "), format!(" {close}"));
        let found = if around(&o_sp, &c_sp) { Some((o_sp.len(), c_sp.len())) } else if around(open, close) { Some((open.len(), close.len())) } else { None };
        if let Some((ol, cl)) = found {
            batch.delete(start - ol..start);
            let at = batch.delete(end..end + cl);
            out.push(Selection::from_range(at - (end - start)..at, s.is_reversed()));
            continue;
        }
        let at = batch.replace(start..end, format!("{open} {text} {close}"));
        let inner = at + open.len() + 1;
        out.push(Selection::from_range(inner..inner + text.len(), s.is_reversed()));
    }
    Some(Plan { batch, selections: out, primary: sels.primary_index(), new_pairs: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::check;

    fn line(m: &str, lang: &str) -> String {
        check(m, |b, s| toggle_line_comment(b, s, lang).unwrap())
    }

    fn block(m: &str, lang: &str) -> String {
        check(m, |b, s| toggle_block_comment(b, s, lang).unwrap())
    }

    #[test]
    fn comments_and_uncomments_the_caret_line() {
        let once = line("fn a() {\n    |let x = 1;\n}\n", "rust");
        assert_eq!(once, "fn a() {\n    // |let x = 1;\n}\n", "the caret stays before the same text");
        assert_eq!(line(&once, "rust"), "fn a() {\n    |let x = 1;\n}\n");
        assert_eq!(line("|x", "python"), "# |x");
        assert_eq!(line("--|x", "sql"), "|x");
    }

    #[test]
    fn a_selection_comments_at_the_smallest_indent_and_skips_blank_lines() {
        assert_eq!(line("‹  a\n\n    b\n›c", "python"), "‹  # a\n\n  #   b\n›c", "ending at c's line start: c is not taken");
    }

    #[test]
    fn mixed_lines_get_commented_not_toggled() {
        assert_eq!(line("‹// a\nb›", "rust"), "‹// // a\n// b›");
    }

    #[test]
    fn every_cursor_gets_its_block() {
        assert_eq!(line("a|\nb\nc|", "rust"), "// a|\nb\n// c|");
        assert_eq!(line("|a\n|b", "rust"), "// |a\n// |b");
        assert_eq!(line("|\n", "rust"), "|\n", "a blank line: nothing");
    }

    #[test]
    fn languages_without_line_comments_wrap_the_lines() {
        let once = line("  <div>|x</div>\n", "html");
        assert_eq!(once, "  <!-- <div>|x</div> -->\n");
        assert_eq!(line(&once, "html"), "  <div>|x</div>\n");
        assert_eq!(line("‹a {}›", "css"), "‹/* a {} */›");
    }

    #[test]
    fn languages() {
        assert_eq!(syntax("rust"), Some(Syntax::Line("//")));
        assert_eq!(syntax("python"), Some(Syntax::Line("#")));
        assert_eq!(syntax("sql"), Some(Syntax::Line("--")));
        assert_eq!(syntax("text"), None);
        assert_eq!(block_syntax("text"), None);
        assert!(toggle_line_comment(&Buffer::new("x"), &Selections::caret(0), "text").is_none());
    }

    #[test]
    fn block_comments_wrap_unwrap_and_insert() {
        assert_eq!(block("a ‹b c› d", "rust"), "a /* ‹b c› */ d");
        assert_eq!(block("a /* ‹b c› */ d", "rust"), "a ‹b c› d", "delimiters around the selection");
        assert_eq!(block("a ‹/* b */› d", "rust"), "a ‹b› d");
        assert_eq!(block("a/*‹b›*/", "rust"), "a‹b›");
        assert_eq!(block("x|", "rust"), "x/* | */");
        assert_eq!(block("‹p›", "html"), "<!-- ‹p› -->");
    }
}
