//! Find in the tree: typing in the explorer filters it to the names that match, with the matched characters
//! marked. A name matches a case-insensitive substring, or else the query's characters in order (fuzzy). Only
//! folders already loaded are searched (nothing is read from disk); a folder stays when something below it
//! matches, a file only when it matches. The tree's own expanded state is left alone.

// Hits are lists of ranges; a list of one is not a mistake.
#![allow(clippy::single_range_in_vec_init)]

use std::ops::Range;
use std::path::Path;

use super::tree::{FileTree, Row};

/// A row of the filtered tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindRow {
    pub row: Row,
    /// Byte ranges of the name to mark; `None` for a folder shown only for what is below it.
    pub hits: Option<Vec<Range<usize>>>,
}

impl FindRow {
    pub fn is_match(&self) -> bool {
        self.hits.is_some()
    }
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// The byte ranges of `name` that match `query`: a substring first, else a subsequence; `None` for no match.
pub fn match_name(query: &str, name: &str) -> Option<Vec<Range<usize>>> {
    let q: Vec<char> = query.chars().collect();
    if q.is_empty() {
        return Some(Vec::new());
    }
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    let end = |i: usize| chars.get(i).map_or(name.len(), |c| c.0);
    for start in 0..chars.len() {
        if chars.len() - start < q.len() {
            break;
        }
        if q.iter().enumerate().all(|(k, &c)| same(chars[start + k].1, c)) {
            return Some(vec![chars[start].0..end(start + q.len())]);
        }
    }
    let mut hits: Vec<Range<usize>> = Vec::new();
    let mut qi = 0;
    for (i, &(at, c)) in chars.iter().enumerate() {
        if qi < q.len() && same(c, q[qi]) {
            qi += 1;
            match hits.last_mut() {
                Some(last) if last.end == at => last.end = end(i + 1),
                _ => hits.push(at..end(i + 1)),
            }
        }
    }
    (qi == q.len()).then_some(hits)
}

/// The tree filtered by `query`, over every loaded folder, depth-first in tree order.
pub fn filter(tree: &FileTree, query: &str) -> Vec<FindRow> {
    let mut out = Vec::new();
    push(tree, &tree.root, 0, query, &mut out);
    out
}

/// Push a folder's matching rows; whether anything was pushed.
fn push(tree: &FileTree, dir: &Path, depth: usize, query: &str, out: &mut Vec<FindRow>) -> bool {
    let Some(list) = tree.children(dir) else { return false };
    let before = out.len();
    for n in list {
        let at = out.len();
        let hits = match_name(query, &n.name);
        let nested = (!n.is_dir).then(|| tree.nested(&n.path)).flatten();
        out.push(FindRow { row: Row { depth, node: n.clone(), nest_parent: nested.is_some() }, hits: hits.clone() });
        let below = if n.is_dir {
            push(tree, &n.path, depth + 1, query, out)
        } else {
            let mut any = false;
            for c in nested.unwrap_or_default() {
                if let Some(h) = match_name(query, &c.name) {
                    out.push(FindRow { row: Row { depth: depth + 1, node: c.clone(), nest_parent: false }, hits: Some(h) });
                    any = true;
                }
            }
            any
        };
        if hits.is_none() && !below {
            out.truncate(at);
        }
    }
    out.len() > before
}

/// The next (or previous) matching row from `from`, wrapping; the first match when `from` is `None`.
pub fn next_match(rows: &[FindRow], from: Option<usize>, forward: bool) -> Option<usize> {
    let n = rows.len();
    if n == 0 {
        return None;
    }
    let Some(from) = from else { return rows.iter().position(FindRow::is_match) };
    (1..=n).map(|k| if forward { (from + k) % n } else { (from + n - k % n) % n }).find(|&i| rows[i].is_match())
}

#[cfg(test)]
mod tests {
    use super::super::tree::tests::touch;
    use super::*;

    #[test]
    fn substring_then_fuzzy() {
        assert_eq!(match_name("MAIN", "src_main.rs"), Some(vec![4..8]));
        assert_eq!(match_name("mrs", "main.rs"), Some(vec![0..1, 5..7]));
        assert_eq!(match_name("xyz", "main.rs"), None);
        assert_eq!(match_name("", "a"), Some(vec![]));
        // Byte ranges over multi-byte names.
        assert_eq!(match_name("ив", "Київ-й.txt"), Some(vec![2..4, 6..8]));
        assert_eq!(match_name("ївй", "Київ-й.txt"), Some(vec![4..8, 9..11]));
        assert_eq!(match_name("КИЇ", "київ"), Some(vec![0..6]));
    }

    #[test]
    fn filters_loaded_folders_keeping_ancestors() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in ["src/app/main.rs", "src/lib.rs", "docs/readme.md", "unloaded/main.rs", "Cargo.toml", "Cargo.lock", "main.txt"] {
            touch(r, f);
        }
        let mut t = FileTree::new(r.to_owned());
        t.load(&r.join("src/app"));
        t.load(&r.join("docs"));
        // src is loaded but collapsed: it is searched all the same; `unloaded` is not.
        let rows = filter(&t, "main");
        let shown: Vec<(usize, &str, bool)> = rows.iter().map(|f| (f.row.depth, f.row.node.name.as_str(), f.is_match())).collect();
        assert_eq!(shown, [(0, "src", false), (1, "app", false), (2, "main.rs", true), (0, "main.txt", true)]);
        // A nested file that matches shows under its parent.
        let rows = filter(&t, "lock");
        let shown: Vec<(usize, &str, bool)> = rows.iter().map(|f| (f.row.depth, f.row.node.name.as_str(), f.is_match())).collect();
        assert_eq!(shown, [(0, "Cargo.toml", false), (1, "Cargo.lock", true)]);
        // A matching folder shows without its non-matching contents.
        let rows = filter(&t, "doc");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hits, Some(vec![0..3]));
        assert!(t.expanded.is_empty());
    }

    #[test]
    fn moving_between_matches() {
        let d = tempfile::tempdir().unwrap();
        for f in ["a/x1", "a/x2", "y", "x3"] {
            touch(d.path(), f);
        }
        let mut t = FileTree::new(d.path().to_owned());
        t.load(&d.path().join("a"));
        let rows = filter(&t, "x");
        // a (ancestor), x1, x2, x3
        assert_eq!(rows.len(), 4);
        assert_eq!(next_match(&rows, None, true), Some(1));
        assert_eq!(next_match(&rows, Some(1), true), Some(2));
        assert_eq!(next_match(&rows, Some(3), true), Some(1));
        assert_eq!(next_match(&rows, Some(1), false), Some(3));
        assert_eq!(next_match(&[], None, true), None);
    }
}
