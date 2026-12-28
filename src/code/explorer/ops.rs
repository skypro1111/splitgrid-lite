//! What the explorer does to the disk: paste (copy or move), drag-and-drop moves, delete to the Trash. Plain
//! functions; each returns what it did (to update open tabs) and what failed (for the pane to show). Pasting over
//! an existing name takes VS Code's "simple" incremental naming: `a.txt` → `a copy.txt` → `a copy 2.txt`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a collapsed folder has to be hovered during a drag before it expands.
pub const DRAG_EXPAND_DELAY: Duration = Duration::from_millis(700);

/// Paths copied or cut in the explorer, for the next paste.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

/// What a paste or move did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// (from, to) of each path copied or moved.
    pub done: Vec<(PathBuf, PathBuf)>,
    /// One line per path that failed or was refused.
    pub errors: Vec<String>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// VS Code's `incrementFileName` ("simple"): `a.txt` → `a copy.txt`, `a copy.txt` → `a copy 2.txt`, `a copy 2.txt`
/// → `a copy 3.txt`; a folder's name has no extension.
pub fn copy_name(name: &str, is_dir: bool) -> String {
    // The extension: from the last dot, not a leading one (`.env` has none).
    let ext = match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => &name[i..],
        _ => "",
    };
    let stem = &name[..name.len() - ext.len()];
    if let Some((head, n)) = stem.rsplit_once(" copy ")
        && !head.is_empty()
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = n.parse::<u64>()
    {
        return format!("{head} copy {}{ext}", n.saturating_add(1));
    }
    if stem.len() > " copy".len() && stem.ends_with(" copy") {
        return format!("{stem} 2{ext}");
    }
    format!("{stem} copy{ext}")
}

/// `name` in `dir`, or the first free copy name after it.
pub fn free_name(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let mut candidate = dir.join(name);
    let mut n = name.to_owned();
    while candidate.symlink_metadata().is_ok() {
        n = copy_name(&n, is_dir);
        candidate = dir.join(&n);
    }
    candidate
}

/// Copy a file, folder (recursively) or symlink (as a link) to `to`, which must not exist.
pub fn copy_recursive(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    if meta.file_type().is_symlink() {
        crate::platform::copy_symlink(from, to)
    } else if meta.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_recursive(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Move `from` to `to` (which must not exist); across volumes, copy then delete.
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} already exists", to.display())));
    }
    match std::fs::rename(from, to) {
        // EXDEV / ERROR_NOT_SAME_DEVICE: another file system.
        Err(e) if crate::platform::is_cross_device_error(&e) => {
            copy_recursive(from, to)?;
            if from.symlink_metadata()?.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) }
        }
        r => r,
    }
}

/// Why `source` can't go into `dir`, if it can't: a folder into itself or a folder inside it.
fn refused(source: &Path, dir: &Path) -> Option<String> {
    (dir.starts_with(source)).then(|| format!("Cannot put '{}' into itself.", name_of(source)))
}

/// Paste the clipboard into `dir`. Copies take a free copy name; a cut moves, skipping what is already in `dir`,
/// and refuses a name that is taken. A folder never goes into itself.
pub fn paste(clip: &Clipboard, dir: &Path) -> Outcome {
    if clip.cut { move_into(&clip.paths, dir) } else { copy_into(&clip.paths, dir) }
}

/// Copy `sources` into `dir`, each under a free name. A folder pasted onto itself is copied beside itself (as VS
/// Code does); into a folder inside it, it is refused.
pub fn copy_into(sources: &[PathBuf], dir: &Path) -> Outcome {
    let mut out = Outcome::default();
    for s in sources {
        let dir = match s.parent() {
            Some(parent) if s == dir => parent,
            _ => dir,
        };
        if let Some(e) = refused(s, dir) {
            out.errors.push(e);
            continue;
        }
        let to = free_name(dir, &name_of(s), s.is_dir());
        match copy_recursive(s, &to) {
            Ok(()) => out.done.push((s.clone(), to)),
            Err(e) => out.errors.push(format!("Cannot copy '{}': {e}", name_of(s))),
        }
    }
    out
}

/// Move `sources` into `dir` (a cut's paste, or a drop). What is in `dir` already stays; a taken name is an error.
pub fn move_into(sources: &[PathBuf], dir: &Path) -> Outcome {
    let mut out = Outcome::default();
    for s in sources {
        if s.parent() == Some(dir) {
            continue;
        }
        if let Some(e) = refused(s, dir) {
            out.errors.push(e);
            continue;
        }
        let to = dir.join(name_of(s));
        if to.symlink_metadata().is_ok() {
            out.errors.push(format!("'{}' already exists in '{}'.", name_of(s), name_of(dir)));
            continue;
        }
        match move_path(s, &to) {
            Ok(()) => out.done.push((s.clone(), to)),
            Err(e) => out.errors.push(format!("Cannot move '{}': {e}", name_of(s))),
        }
    }
    out
}

/// The folder a drop on a row goes into: the folder itself, or a file's folder.
pub fn drop_dir(row: &Path, is_dir: bool) -> PathBuf {
    if is_dir { row.to_owned() } else { row.parent().map(Path::to_path_buf).unwrap_or_default() }
}

/// Whether dropping `sources` on `dir` would move anything: not when every one is already there, and never when
/// one is `dir` or holds it.
pub fn can_drop(sources: &[PathBuf], dir: &Path) -> bool {
    !sources.is_empty() && !sources.iter().any(|s| dir.starts_with(s)) && sources.iter().any(|s| s.parent() != Some(dir))
}

/// A path after `from` moved to `to` (for open tabs): itself or anything inside it follows; others are unchanged.
pub fn retarget(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    path.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.to_owned() } else { to.join(rest) })
}

/// Move `paths` to the Trash; one line per failure.
pub fn trash(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().filter_map(|p| trash::delete(p).err().map(|e| format!("Cannot move '{}' to the Trash: {e}", name_of(p)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_names() {
        assert_eq!(copy_name("a.txt", false), "a copy.txt");
        assert_eq!(copy_name("a copy.txt", false), "a copy 2.txt");
        assert_eq!(copy_name("a copy 2.txt", false), "a copy 3.txt");
        assert_eq!(copy_name("a copy 9", true), "a copy 10");
        assert_eq!(copy_name("dir", true), "dir copy");
        assert_eq!(copy_name("v1.2", true), "v1.2 copy");
        assert_eq!(copy_name("archive.tar.gz", false), "archive.tar copy.gz");
        assert_eq!(copy_name(".env", false), ".env copy");
        assert_eq!(copy_name("Makefile", false), "Makefile copy");
        // " copy" alone is a name, not a suffix.
        assert_eq!(copy_name(" copy", true), " copy copy");
    }

    #[test]
    fn copy_paste_takes_free_names() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::write(r.join("a.txt"), "x").unwrap();
        std::fs::create_dir_all(r.join("dir/sub")).unwrap();
        std::fs::write(r.join("dir/sub/f"), "y").unwrap();
        let clip = Clipboard { paths: vec![r.join("a.txt"), r.join("dir")], cut: false };
        let o = paste(&clip, r);
        assert!(o.errors.is_empty(), "{:?}", o.errors);
        assert_eq!(o.done, [(r.join("a.txt"), r.join("a copy.txt")), (r.join("dir"), r.join("dir copy"))]);
        let o = paste(&clip, r);
        assert_eq!(o.done[0].1, r.join("a copy 2.txt"));
        assert_eq!(std::fs::read_to_string(r.join("dir copy 2/sub/f")).unwrap(), "y");
        assert_eq!(std::fs::read_to_string(r.join("a.txt")).unwrap(), "x");
        // Into another folder without a clash: the same name.
        let o = paste(&clip, &r.join("dir/sub"));
        assert_eq!(o.done[0].1, r.join("dir/sub/a.txt"));
        // dir into dir/sub is refused; a.txt went in.
        assert_eq!(o.errors, ["Cannot put 'dir' into itself."]);
        // Onto itself: a copy beside it.
        let o = copy_into(&[r.join("dir")], &r.join("dir"));
        assert_eq!(o.done, [(r.join("dir"), r.join("dir copy 3"))]);
    }

    #[test]
    fn cut_paste_moves_and_refuses_clashes() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("to")).unwrap();
        std::fs::create_dir_all(r.join("dir")).unwrap();
        std::fs::write(r.join("dir/x"), "").unwrap();
        std::fs::write(r.join("a.txt"), "a").unwrap();
        std::fs::write(r.join("b.txt"), "").unwrap();
        std::fs::write(r.join("to/b.txt"), "old").unwrap();
        let clip = Clipboard { paths: vec![r.join("a.txt"), r.join("b.txt"), r.join("dir")], cut: true };
        let o = paste(&clip, &r.join("to"));
        assert_eq!(o.done, [(r.join("a.txt"), r.join("to/a.txt")), (r.join("dir"), r.join("to/dir"))]);
        assert_eq!(o.errors, ["'b.txt' already exists in 'to'."]);
        assert!(!r.join("a.txt").exists() && r.join("to/dir/x").exists());
        assert_eq!(std::fs::read_to_string(r.join("to/b.txt")).unwrap(), "old");
        // Into the folder it is in: nothing to do.
        let o = move_into(&[r.join("to/a.txt")], &r.join("to"));
        assert_eq!(o, Outcome::default());
        // A folder into itself or below it.
        let o = move_into(&[r.join("to")], &r.join("to/dir"));
        assert_eq!(o.errors.len(), 1);
        assert!(r.join("to/dir").exists());
    }

    #[cfg(unix)]
    #[test]
    fn copies_symlinks_as_links() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::write(r.join("t"), "").unwrap();
        std::os::unix::fs::symlink("t", r.join("l")).unwrap();
        copy_recursive(&r.join("l"), &r.join("l2")).unwrap();
        assert_eq!(std::fs::read_link(r.join("l2")).unwrap(), PathBuf::from("t"));
        assert!(copy_recursive(&r.join("t"), &r.join("l2")).is_err());
    }

    #[test]
    fn drops() {
        let p = PathBuf::from;
        assert_eq!(drop_dir(Path::new("/r/a/f.txt"), false), p("/r/a"));
        assert_eq!(drop_dir(Path::new("/r/a"), true), p("/r/a"));
        assert!(can_drop(&[p("/r/a/f")], Path::new("/r/b")));
        // Same folder, onto itself, into its own child.
        assert!(!can_drop(&[p("/r/a/f")], Path::new("/r/a")));
        assert!(!can_drop(&[p("/r/a")], Path::new("/r/a")));
        assert!(!can_drop(&[p("/r/a")], Path::new("/r/a/b")));
        assert!(!can_drop(&[], Path::new("/r")));
        // One of several already there: the others still move.
        assert!(can_drop(&[p("/r/a/f"), p("/r/g")], Path::new("/r/a")));
    }

    #[test]
    fn tabs_follow_moves() {
        let p = PathBuf::from;
        assert_eq!(retarget(Path::new("/r/a/x.rs"), Path::new("/r/a"), Path::new("/r/b/a")), Some(p("/r/b/a/x.rs")));
        assert_eq!(retarget(Path::new("/r/a"), Path::new("/r/a"), Path::new("/r/z")), Some(p("/r/z")));
        assert_eq!(retarget(Path::new("/r/ab"), Path::new("/r/a"), Path::new("/r/z")), None);
    }
}
