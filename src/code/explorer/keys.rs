//! Selection and keys of the explorer, VS Code style, as functions over the tree and its rows. A click selects the
//! row and sets the anchor; ⌘-click toggles a row; ⇧-click and ⇧-arrows select the range from the anchor. What a
//! key needs from the pane (open, rename, delete, clipboard, find) comes back as a [`KeyAction`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::tree::{FileTree, Row};

/// Rows a PageUp / PageDown moves when the list's height isn't known.
pub const DEFAULT_PAGE: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    /// ⌘ (or Ctrl).
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
}

/// What the pane does after a click on a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickAction {
    /// Only the selection changed (⌘ or ⇧).
    Selected,
    /// A plain click on a folder: it was toggled.
    Toggled,
    /// A plain click on a file: open it (pinned). A parent file was toggled too.
    Open(PathBuf),
}

/// What the pane does after a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// Not ours: let it propagate.
    Ignored,
    /// Focus, selection or expansion changed.
    Moved,
    Rename(PathBuf),
    /// Space: open a file as a preview.
    Preview(PathBuf),
    /// ⌫ / ⌘⌫: these go to the Trash.
    Delete(Vec<PathBuf>),
    Copy(Vec<PathBuf>),
    Cut(Vec<PathBuf>),
    /// ⌘V into this folder.
    Paste(PathBuf),
    /// A printable character: open find with it.
    Find(String),
}

/// Rows from `a` to `b`, either way round.
fn range(rows: &[Row], a: usize, b: usize) -> BTreeSet<PathBuf> {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    rows[lo..=hi].iter().map(|r| r.node.path.clone()).collect()
}

fn index(rows: &[Row], path: Option<&PathBuf>) -> Option<usize> {
    path.and_then(|p| rows.iter().position(|r| &r.node.path == p))
}

/// A click on the row at `path`.
pub fn click(tree: &mut FileTree, rows: &[Row], path: &Path, mods: Mods) -> ClickAction {
    let Some(i) = rows.iter().position(|r| r.node.path == path) else {
        return ClickAction::Selected;
    };
    let path = path.to_owned();
    if mods.shift {
        let anchor = index(rows, tree.anchor.as_ref()).or(index(rows, tree.focused.as_ref())).unwrap_or(i);
        let span = range(rows, anchor, i);
        if mods.cmd {
            tree.selected.extend(span);
        } else {
            tree.selected = span;
        }
        tree.anchor = Some(rows[anchor].node.path.clone());
        tree.focused = Some(path);
        return ClickAction::Selected;
    }
    tree.focused = Some(path.clone());
    tree.anchor = Some(path.clone());
    if mods.cmd {
        if !tree.selected.remove(&path) {
            tree.selected.insert(path);
        }
        return ClickAction::Selected;
    }
    tree.selected = [path.clone()].into();
    if rows[i].expandable() {
        tree.toggle(&path);
    }
    if rows[i].node.is_dir { ClickAction::Toggled } else { ClickAction::Open(path) }
}

/// ⌘A: every visible row.
pub fn select_all(tree: &mut FileTree, rows: &[Row]) {
    tree.selected = rows.iter().map(|r| r.node.path.clone()).collect();
}

/// What an action on the selection acts on: the selection when the focused row is in it (or nothing is focused),
/// else the focused row alone; paths inside another of them are dropped (moving a folder moves its contents).
pub fn targets(tree: &FileTree) -> Vec<PathBuf> {
    let list: Vec<PathBuf> = match &tree.focused {
        Some(f) if !tree.selected.contains(f) => vec![f.clone()],
        _ => tree.selected.iter().cloned().collect(),
    };
    outermost(list)
}

/// The paths not inside another of the list.
pub fn outermost(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for p in paths {
        // Sorted, so an ancestor comes before what's inside it.
        if !out.iter().any(|o| p.starts_with(o)) {
            out.push(p);
        }
    }
    out
}

/// Move focus to row `to`: with ⇧ the selection becomes the range from the anchor, else just that row.
fn move_to(tree: &mut FileTree, rows: &[Row], cur: Option<usize>, to: usize, shift: bool) {
    let p = rows[to].node.path.clone();
    if shift {
        let anchor = index(rows, tree.anchor.as_ref()).or(cur).unwrap_or(to);
        tree.anchor = Some(rows[anchor].node.path.clone());
        tree.selected = range(rows, anchor, to);
    } else {
        tree.selected = [p.clone()].into();
        tree.anchor = Some(p.clone());
    }
    tree.focused = Some(p);
}

/// The row a nested or folder child sits under: the nearest row above it one level up.
fn parent_row(rows: &[Row], i: usize) -> Option<usize> {
    let depth = rows[i].depth.checked_sub(1)?;
    rows[..i].iter().rposition(|r| r.depth == depth)
}

/// A key in the focused tree. `key` is gpui's key name (`up`, `pageup`, `backspace`, `a`, …), `text` the
/// character it types, if any; `page` the rows in view, if known.
pub fn key(tree: &mut FileTree, rows: &[Row], key: &str, text: Option<&str>, mods: Mods, page: Option<usize>) -> KeyAction {
    let cur = index(rows, tree.focused.as_ref());
    let last = rows.len().checked_sub(1);
    let page = page.filter(|p| *p > 0).unwrap_or(DEFAULT_PAGE);
    let nav = |tree: &mut FileTree, to: usize| {
        move_to(tree, rows, cur, to, mods.shift);
        KeyAction::Moved
    };
    match (key, mods.cmd) {
        ("up" | "down" | "home" | "end" | "pageup" | "pagedown", false) => {
            let Some(last) = last else { return KeyAction::Ignored };
            let to = match (key, cur) {
                ("home", _) => 0,
                ("end", _) => last,
                (_, None) => 0,
                ("up", Some(i)) => i.saturating_sub(1),
                ("down", Some(i)) => (i + 1).min(last),
                ("pageup", Some(i)) => i.saturating_sub(page),
                (_, Some(i)) => (i + page).min(last),
            };
            nav(tree, to)
        }
        ("up", true) => last.map_or(KeyAction::Ignored, |_| nav(tree, 0)),
        ("down", true) => last.map_or(KeyAction::Ignored, |l| nav(tree, l)),
        ("right", false) => {
            let Some(i) = cur else { return KeyAction::Ignored };
            let row = &rows[i];
            if row.expandable() {
                if !tree.expanded.contains(&row.node.path) {
                    tree.expand(&row.node.path.clone());
                } else if rows.get(i + 1).is_some_and(|r| r.depth > row.depth) {
                    return nav(tree, i + 1);
                }
            }
            KeyAction::Moved
        }
        ("left", false) => {
            let Some(i) = cur else { return KeyAction::Ignored };
            let p = &rows[i].node.path;
            if rows[i].expandable() && tree.expanded.contains(p) {
                tree.expanded.remove(&p.clone());
                KeyAction::Moved
            } else {
                parent_row(rows, i).map_or(KeyAction::Moved, |j| nav(tree, j))
            }
        }
        ("enter" | "f2", false) => cur.map_or(KeyAction::Ignored, |i| KeyAction::Rename(rows[i].node.path.clone())),
        ("space", false) => match cur {
            Some(i) if !rows[i].node.is_dir => KeyAction::Preview(rows[i].node.path.clone()),
            Some(_) => KeyAction::Moved,
            None => KeyAction::Ignored,
        },
        ("backspace" | "delete", _) => {
            let t = targets(tree);
            if t.is_empty() { KeyAction::Ignored } else { KeyAction::Delete(t) }
        }
        ("a", true) => {
            select_all(tree, rows);
            KeyAction::Moved
        }
        ("c", true) => KeyAction::Copy(targets(tree)),
        ("x", true) => KeyAction::Cut(targets(tree)),
        ("v", true) => KeyAction::Paste(tree.folder_for(tree.focused.as_deref())),
        (_, false) => match text {
            Some(t) if !mods.alt && !t.is_empty() && t.chars().all(|c| !c.is_control()) && key != "escape" => KeyAction::Find(t.to_owned()),
            _ => KeyAction::Ignored,
        },
        _ => KeyAction::Ignored,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree::tests::{fixture, touch};
    use super::*;

    const NONE: Mods = Mods { cmd: false, shift: false, alt: false };
    const SHIFT: Mods = Mods { cmd: false, shift: true, alt: false };
    const CMD: Mods = Mods { cmd: true, shift: false, alt: false };

    fn sel(t: &FileTree) -> Vec<String> {
        t.selected.iter().map(|p| p.strip_prefix(&t.root).unwrap().to_string_lossy().replace('\\', "/")).collect()
    }

    fn focus(t: &FileTree) -> String {
        t.focused.as_ref().map(|p| p.strip_prefix(&t.root).unwrap().to_string_lossy().replace('\\', "/")).unwrap_or_default()
    }

    fn press(t: &mut FileTree, k: &str, m: Mods) -> KeyAction {
        let rows = t.rows();
        key(t, &rows, k, None, m, Some(2))
    }

    #[test]
    fn clicks_select_toggle_and_extend_from_the_anchor() {
        let d = fixture();
        let r = d.path();
        let mut t = FileTree::new(r.to_owned());
        // Rows: src, .env, a.txt, B.txt, file2.txt, file10.txt
        let rows = t.rows();
        assert_eq!(click(&mut t, &rows, &r.join("a.txt"), NONE), ClickAction::Open(r.join("a.txt")));
        assert_eq!(click(&mut t, &rows, &r.join("file2.txt"), SHIFT), ClickAction::Selected);
        assert_eq!(sel(&t), ["B.txt", "a.txt", "file2.txt"]);
        // Shift again from the same anchor, the other way.
        click(&mut t, &rows, &r.join(".env"), SHIFT);
        assert_eq!(sel(&t), [".env", "a.txt"]);
        click(&mut t, &rows, &r.join("file10.txt"), CMD);
        assert_eq!(sel(&t), [".env", "a.txt", "file10.txt"]);
        click(&mut t, &rows, &r.join("a.txt"), CMD);
        assert_eq!(sel(&t), [".env", "file10.txt"]);
        // ⌘ moved the anchor to a.txt; ⇧⌘ adds a range from it.
        click(&mut t, &rows, &r.join("file2.txt"), Mods { cmd: true, shift: true, alt: false });
        assert_eq!(sel(&t), [".env", "B.txt", "a.txt", "file10.txt", "file2.txt"]);
        // A plain click on a folder toggles it.
        assert_eq!(click(&mut t, &rows, &r.join("src"), NONE), ClickAction::Toggled);
        assert!(t.expanded.contains(&r.join("src")));
        assert_eq!(sel(&t), ["src"]);
    }

    #[test]
    fn a_click_on_a_parent_file_opens_it_and_shows_its_nested_files() {
        let d = fixture();
        touch(d.path(), "Cargo.toml");
        touch(d.path(), "Cargo.lock");
        let mut t = FileTree::new(d.path().to_owned());
        let rows = t.rows();
        let toml = d.path().join("Cargo.toml");
        assert_eq!(click(&mut t, &rows, &toml, NONE), ClickAction::Open(toml.clone()));
        assert!(t.expanded.contains(&toml));
    }

    #[test]
    fn arrows_pages_home_end_and_shift_ranges() {
        let d = fixture();
        let mut t = FileTree::new(d.path().to_owned());
        assert_eq!(press(&mut t, "down", NONE), KeyAction::Moved);
        assert_eq!(focus(&t), "src");
        press(&mut t, "down", NONE);
        press(&mut t, "down", SHIFT);
        press(&mut t, "down", SHIFT);
        assert_eq!((focus(&t), sel(&t)), ("B.txt".into(), vec![".env".into(), "B.txt".into(), "a.txt".into()]));
        press(&mut t, "up", SHIFT);
        assert_eq!(sel(&t), [".env", "a.txt"]);
        press(&mut t, "pagedown", NONE);
        assert_eq!((focus(&t), sel(&t)), ("file2.txt".into(), vec!["file2.txt".into()]));
        press(&mut t, "pageup", NONE);
        assert_eq!(focus(&t), "a.txt");
        press(&mut t, "end", SHIFT);
        assert_eq!(sel(&t), ["B.txt", "a.txt", "file10.txt", "file2.txt"]);
        press(&mut t, "home", NONE);
        assert_eq!(sel(&t), ["src"]);
        // Unknown height: a page of 20 rows (here: to the end).
        let rows = t.rows();
        key(&mut t, &rows, "pagedown", None, NONE, None);
        assert_eq!(focus(&t), "file10.txt");
    }

    #[test]
    fn left_and_right_expand_collapse_and_walk_up() {
        let d = fixture();
        touch(d.path(), "Cargo.toml");
        touch(d.path(), "Cargo.lock");
        let mut t = FileTree::new(d.path().to_owned());
        press(&mut t, "home", NONE);
        press(&mut t, "right", NONE);
        assert!(t.expanded.contains(&d.path().join("src")));
        press(&mut t, "right", NONE);
        assert_eq!(focus(&t), "src/inner");
        press(&mut t, "left", NONE);
        assert_eq!(focus(&t), "src");
        press(&mut t, "left", NONE);
        assert!(t.expanded.is_empty());
        // A parent file expands too, and Left from a nested file goes to it.
        t.focused = Some(d.path().join("Cargo.toml"));
        press(&mut t, "right", NONE);
        press(&mut t, "right", NONE);
        assert_eq!(focus(&t), "Cargo.lock");
        press(&mut t, "left", NONE);
        assert_eq!(focus(&t), "Cargo.toml");
    }

    #[test]
    fn actions_for_the_pane() {
        let d = fixture();
        let r = d.path();
        let mut t = FileTree::new(r.to_owned());
        assert_eq!(press(&mut t, "enter", NONE), KeyAction::Ignored);
        t.focused = Some(r.join("a.txt"));
        assert_eq!(press(&mut t, "f2", NONE), KeyAction::Rename(r.join("a.txt")));
        assert_eq!(press(&mut t, "space", NONE), KeyAction::Preview(r.join("a.txt")));
        // Focus outside the selection: the focused row alone.
        t.selected = [r.join("B.txt")].into();
        assert_eq!(press(&mut t, "backspace", CMD), KeyAction::Delete(vec![r.join("a.txt")]));
        t.selected.insert(r.join("a.txt"));
        assert_eq!(press(&mut t, "c", CMD), KeyAction::Copy(vec![r.join("B.txt"), r.join("a.txt")]));
        assert_eq!(press(&mut t, "v", CMD), KeyAction::Paste(r.to_owned()));
        t.focused = Some(r.join("src"));
        assert_eq!(press(&mut t, "v", CMD), KeyAction::Paste(r.join("src")));
        press(&mut t, "a", CMD);
        assert_eq!(t.selected.len(), 6);
        let rows = t.rows();
        assert_eq!(key(&mut t, &rows, "m", Some("m"), NONE, None), KeyAction::Find("m".into()));
        assert_eq!(key(&mut t, &rows, "m", Some("m"), CMD, None), KeyAction::Ignored);
        assert_eq!(key(&mut t, &rows, "escape", None, NONE, None), KeyAction::Ignored);
    }

    #[test]
    fn targets_drop_paths_inside_others() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(outermost(vec![p("/r/a/b"), p("/r/a"), p("/r/c"), p("/r/ab")]), [p("/r/a"), p("/r/ab"), p("/r/c")]);
    }
}
