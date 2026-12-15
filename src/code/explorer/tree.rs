//! The explorer's tree: a lazily loaded directory tree (started from `src/ide/tree.rs`). A directory is read when
//! it is expanded; refreshing swaps in a new listing and keeps what's loaded below it. Only `.DS_Store` is hidden.
//! Entries are in natural order, folders first, and files nest under related files (`nesting.rs`): a parent file
//! expands like a folder, and its path in `expanded` means it is open.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::nesting::Nesting;
use super::sort::compare_entries;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// One visible row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Depth under the root (a nested file is one deeper than its parent file).
    pub depth: usize,
    pub node: Node,
    /// A file with files nested under it: it has an expand arrow.
    pub nest_parent: bool,
}

impl Row {
    /// It has an expand arrow (a folder, or a file with nested files).
    pub fn expandable(&self) -> bool {
        self.node.is_dir || self.nest_parent
    }
}

pub struct FileTree {
    pub root: PathBuf,
    /// A loaded folder's entries shown at its level (nested files are in `nested`).
    children: HashMap<PathBuf, Vec<Node>>,
    /// A parent file's nested files, in natural order.
    nested: HashMap<PathBuf, Vec<Node>>,
    nesting: Option<Nesting>,
    pub expanded: BTreeSet<PathBuf>,
    pub selected: BTreeSet<PathBuf>,
    pub focused: Option<PathBuf>,
    /// Where a ⇧-range starts (the last plain or ⌘ click, or plain move).
    pub anchor: Option<PathBuf>,
}

pub fn read_dir(dir: &Path) -> std::io::Result<Vec<Node>> {
    let mut out: Vec<Node> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_name() != ".DS_Store")
        .map(|e| {
            let path = e.path();
            // Follow symlinks for "is this a folder", like the explorer shows them.
            let is_dir = std::fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
            Node { name: e.file_name().to_string_lossy().into_owned(), path, is_dir }
        })
        .collect();
    sort_nodes(&mut out);
    Ok(out)
}

fn sort_nodes(nodes: &mut [Node]) {
    nodes.sort_by(|a, b| compare_entries(a.is_dir, &a.name, b.is_dir, &b.name));
}

impl FileTree {
    /// A tree over `root` with the default nesting on.
    pub fn new(root: PathBuf) -> Self {
        Self::with_nesting(root, Some(Nesting::default()))
    }

    pub fn with_nesting(root: PathBuf, nesting: Option<Nesting>) -> Self {
        let mut t = Self {
            root,
            children: HashMap::new(),
            nested: HashMap::new(),
            nesting,
            expanded: BTreeSet::new(),
            selected: BTreeSet::new(),
            focused: None,
            anchor: None,
        };
        t.load(&t.root.clone());
        t
    }

    /// Turn nesting on or off (or change its rules); loaded folders are rearranged without reading the disk.
    pub fn set_nesting(&mut self, nesting: Option<Nesting>) {
        self.nesting = nesting;
        let dirs: Vec<PathBuf> = self.children.keys().cloned().collect();
        for dir in dirs {
            let all = self.listing(&dir);
            self.set_listing(&dir, all);
        }
    }

    pub fn is_loaded(&self, dir: &Path) -> bool {
        self.children.contains_key(dir)
    }

    /// A loaded folder's top-level entries.
    pub fn children(&self, dir: &Path) -> Option<&[Node]> {
        self.children.get(dir).map(Vec::as_slice)
    }

    /// The files nested under a parent file.
    pub fn nested(&self, file: &Path) -> Option<&[Node]> {
        self.nested.get(file).map(Vec::as_slice)
    }

    /// Every entry of a loaded folder, nested files included, in natural order.
    fn listing(&self, dir: &Path) -> Vec<Node> {
        let mut all: Vec<Node> = self.children.get(dir).cloned().unwrap_or_default();
        let nested: Vec<Node> = all.iter().filter_map(|n| self.nested.get(&n.path)).flatten().cloned().collect();
        all.extend(nested);
        sort_nodes(&mut all);
        all
    }

    /// Store a folder's entries (sorted), splitting off the nested files.
    fn set_listing(&mut self, dir: &Path, list: Vec<Node>) {
        self.nested.retain(|k, _| k.parent() != Some(dir));
        let Some(nesting) = &self.nesting else {
            self.children.insert(dir.to_owned(), list);
            return;
        };
        let files: Vec<&str> = list.iter().filter(|n| !n.is_dir).map(|n| n.name.as_str()).collect();
        let dirname = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let groups = nesting.nest(&files, &dirname);
        if groups.is_empty() {
            self.children.insert(dir.to_owned(), list);
            return;
        }
        let parent_of: HashMap<&str, &str> = groups.iter().flat_map(|(p, cs)| cs.iter().map(move |c| (c.as_str(), p.as_str()))).collect();
        let (mut top, mut inner) = (Vec::new(), HashMap::<&str, Vec<Node>>::new());
        for n in &list {
            match parent_of.get(n.name.as_str()).filter(|_| !n.is_dir) {
                Some(parent) => inner.entry(*parent).or_default().push(n.clone()),
                None => top.push(n.clone()),
            }
        }
        for (parent, nodes) in inner {
            self.nested.insert(dir.join(parent), nodes);
        }
        self.children.insert(dir.to_owned(), top);
    }

    /// Read a directory (once); its ancestors first, so it can show.
    pub fn load(&mut self, dir: &Path) {
        if self.children.contains_key(dir) {
            return;
        }
        if dir != self.root
            && let Some(parent) = dir.parent()
            && dir.starts_with(&self.root)
        {
            self.load(parent);
        }
        if let Ok(list) = read_dir(dir) {
            self.set_listing(dir, list);
        }
    }

    /// Re-read a loaded directory; entries that vanished drop their loaded subtrees and their selection.
    pub fn refresh(&mut self, dir: &Path) {
        if !self.children.contains_key(dir) {
            return;
        }
        match read_dir(dir) {
            Ok(list) => {
                let keep: BTreeSet<&PathBuf> = list.iter().map(|n| &n.path).collect();
                let gone: Vec<PathBuf> = self.listing(dir).into_iter().filter(|n| !keep.contains(&n.path)).map(|n| n.path).collect();
                for g in gone {
                    self.forget(&g);
                }
                self.set_listing(dir, list);
            }
            Err(_) => self.forget(dir),
        }
    }

    fn forget(&mut self, path: &Path) {
        self.children.retain(|k, _| !k.starts_with(path));
        self.nested.retain(|k, _| !k.starts_with(path));
        self.expanded.retain(|k| !k.starts_with(path));
        self.selected.retain(|k| !k.starts_with(path));
        for p in [&mut self.focused, &mut self.anchor] {
            if p.as_ref().is_some_and(|f| f.starts_with(path)) {
                *p = None;
            }
        }
    }

    /// Back to just the root, reloaded (the header's Refresh); expanded folders that still exist load again.
    pub fn refresh_all(&mut self) {
        let expanded: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        self.children.clear();
        self.nested.clear();
        self.load(&self.root.clone());
        for p in expanded {
            if p.is_dir() {
                self.load(&p);
            } else if !p.is_file() {
                self.expanded.remove(&p);
            }
        }
    }

    pub fn toggle(&mut self, path: &Path) {
        if !self.expanded.remove(path) {
            self.expand(path);
        }
    }

    /// Expand a folder (loading it) or a parent file.
    pub fn expand(&mut self, path: &Path) {
        if path.is_dir() {
            self.load(path);
        }
        self.expanded.insert(path.to_owned());
    }

    /// Expand every folder from the root down to `dir` (and `dir` itself), so its contents show.
    pub fn reveal(&mut self, dir: &Path) {
        let Ok(rel) = dir.strip_prefix(&self.root) else { return };
        let mut cur = self.root.clone();
        for c in rel.components() {
            cur.push(c);
            self.expand(&cur);
        }
    }

    /// The parent file `path` is nested under, if it is a nested file of a loaded folder.
    pub fn nest_parent_of(&self, path: &Path) -> Option<PathBuf> {
        let dir = path.parent()?;
        self.children.get(dir)?.iter().find(|n| self.nested.get(&n.path).is_some_and(|c| c.iter().any(|c| c.path == path))).map(|n| n.path.clone())
    }

    /// Make the row of `path` show: its folders expanded, and its parent file if it is nested.
    pub fn reveal_path(&mut self, path: &Path) {
        if let Some(dir) = path.parent().filter(|d| *d != self.root) {
            self.reveal(dir);
        }
        if let Some(parent) = self.nest_parent_of(path) {
            self.expanded.insert(parent);
        }
    }

    /// The folder a new file, or a paste, goes into for this row: a folder itself, else the file's folder (the root
    /// when nothing is focused).
    pub fn folder_for(&self, path: Option<&Path>) -> PathBuf {
        match path {
            Some(p) if p.is_dir() => p.to_owned(),
            Some(p) => p.parent().filter(|d| d.starts_with(&self.root)).map(Path::to_path_buf).unwrap_or_else(|| self.root.clone()),
            None => self.root.clone(),
        }
    }

    /// The rows as drawn: children of expanded folders and parent files, depth-first.
    pub fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        self.push_rows(&self.root, 0, &mut out);
        out
    }

    fn push_rows(&self, dir: &Path, depth: usize, out: &mut Vec<Row>) {
        let Some(list) = self.children.get(dir) else { return };
        for n in list {
            let nested = (!n.is_dir).then(|| self.nested.get(&n.path)).flatten();
            out.push(Row { depth, node: n.clone(), nest_parent: nested.is_some() });
            if !self.expanded.contains(&n.path) {
                continue;
            }
            if n.is_dir {
                self.push_rows(&n.path, depth + 1, out);
            } else if let Some(nested) = nested {
                out.extend(nested.iter().map(|c| Row { depth: depth + 1, node: c.clone(), nest_parent: false }));
            }
        }
    }
}

/// Whether a watcher event under this path is worth a refresh (the Electron app skips dot-segments and the usual
/// build/dependency folders).
pub fn watched(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .map(|rel| {
            !rel.components().any(|c| {
                let s = c.as_os_str().to_string_lossy();
                s.starts_with('.') || s == "node_modules" || s == "__pycache__" || s == "target"
            })
        })
        .unwrap_or(false)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    pub fn fixture() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src/inner")).unwrap();
        for f in ["src/main.rs", "B.txt", "a.txt", ".DS_Store", ".env", "file10.txt", "file2.txt"] {
            touch(d.path(), f);
        }
        d
    }

    pub fn names(t: &FileTree) -> Vec<(usize, String)> {
        t.rows().into_iter().map(|r| (r.depth, r.node.name)).collect()
    }

    fn flat(t: &FileTree) -> Vec<String> {
        t.rows().into_iter().map(|r| r.node.name).collect()
    }

    #[test]
    fn natural_order_folders_first_and_only_ds_store_hidden() {
        let d = fixture();
        let t = FileTree::new(d.path().to_owned());
        assert_eq!(flat(&t), ["src", ".env", "a.txt", "B.txt", "file2.txt", "file10.txt"]);
    }

    #[test]
    fn expanding_shows_children_with_depth() {
        let d = fixture();
        let mut t = FileTree::new(d.path().to_owned());
        t.toggle(&d.path().join("src"));
        assert_eq!(names(&t)[..3], [(0, "src".into()), (1, "inner".into()), (1, "main.rs".into())]);
        t.toggle(&d.path().join("src"));
        assert_eq!(t.rows().len(), 6);
    }

    #[test]
    fn refresh_picks_up_changes_and_forgets_deleted_folders() {
        let d = fixture();
        let mut t = FileTree::new(d.path().to_owned());
        t.expand(&d.path().join("src"));
        t.selected.insert(d.path().join("src/main.rs"));
        t.focused = Some(d.path().join("src/main.rs"));
        touch(d.path(), "new.txt");
        std::fs::remove_dir_all(d.path().join("src")).unwrap();
        t.refresh(d.path());
        assert_eq!(flat(&t), [".env", "a.txt", "B.txt", "file2.txt", "file10.txt", "new.txt"]);
        assert!(t.expanded.is_empty() && t.selected.is_empty() && t.focused.is_none());
    }

    #[test]
    fn nested_files_hide_under_their_parent_until_it_expands() {
        let d = tempfile::tempdir().unwrap();
        for f in ["Cargo.toml", "Cargo.lock", "a.ts", "a.js", "a.js.map", "z.txt"] {
            touch(d.path(), f);
        }
        let mut t = FileTree::new(d.path().to_owned());
        let rows = t.rows();
        let parents: Vec<(&str, bool)> = rows.iter().map(|r| (r.node.name.as_str(), r.nest_parent)).collect();
        assert_eq!(parents, [("a.ts", true), ("Cargo.toml", true), ("z.txt", false)]);
        t.toggle(&d.path().join("a.ts"));
        assert_eq!(names(&t), [(0, "a.ts".into()), (1, "a.js".into()), (1, "a.js.map".into()), (0, "Cargo.toml".into()), (0, "z.txt".into())]);
        // Off: everything flat again, from what is loaded.
        t.set_nesting(None);
        assert_eq!(flat(&t), ["a.js", "a.js.map", "a.ts", "Cargo.lock", "Cargo.toml", "z.txt"]);
        t.set_nesting(Some(Nesting::default()));
        assert_eq!(t.rows().len(), 5);
    }

    #[test]
    fn a_deleted_parent_file_lets_its_children_out() {
        let d = tempfile::tempdir().unwrap();
        for f in ["package.json", "yarn.lock"] {
            touch(d.path(), f);
        }
        let mut t = FileTree::new(d.path().to_owned());
        assert_eq!(flat(&t), ["package.json"]);
        std::fs::remove_file(d.path().join("package.json")).unwrap();
        t.refresh(d.path());
        assert_eq!(flat(&t), ["yarn.lock"]);
        assert!(t.nested(&d.path().join("package.json")).is_none());
    }

    #[test]
    fn revealing_a_nested_file_opens_its_folders_and_parent_file() {
        let d = tempfile::tempdir().unwrap();
        for f in ["w/Cargo.toml", "w/Cargo.lock"] {
            touch(d.path(), f);
        }
        let mut t = FileTree::new(d.path().to_owned());
        let lock = d.path().join("w/Cargo.lock");
        assert!(!t.rows().iter().any(|r| r.node.path == lock));
        t.reveal_path(&lock);
        assert_eq!(t.nest_parent_of(&lock), Some(d.path().join("w/Cargo.toml")));
        assert!(t.rows().iter().any(|r| r.node.path == lock));
        assert_eq!(t.nest_parent_of(&d.path().join("w/Cargo.toml")), None);
    }

    #[test]
    fn folder_for_new_items_and_reveal() {
        let d = fixture();
        let mut t = FileTree::new(d.path().to_owned());
        let root = d.path().to_owned();
        assert_eq!(t.folder_for(None), root);
        assert_eq!(t.folder_for(Some(&root.join("src"))), root.join("src"));
        assert_eq!(t.folder_for(Some(&root.join("src/main.rs"))), root.join("src"));
        t.reveal(&root.join("src/inner"));
        assert!(t.expanded.contains(&root.join("src")) && t.expanded.contains(&root.join("src/inner")));
    }

    #[test]
    fn watcher_filter() {
        let root = Path::new("/p");
        assert!(watched(root, Path::new("/p/src/a.rs")));
        assert!(!watched(root, Path::new("/p/.git/index")));
        assert!(!watched(root, Path::new("/p/node_modules/x/y.js")));
        assert!(!watched(root, Path::new("/elsewhere/a.rs")));
    }
}
