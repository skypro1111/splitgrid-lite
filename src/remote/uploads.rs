//! Files viewers attach to prompts (remote/PROTOCOL.md, "Attachments"). The relay pushes each upload as `cmd`
//! `upload` chunks in order; the producer thread checks every chunk (super::client) and stores it here, in
//! `<data dir>/remote-uploads/<sessionId>/<YYYYmmdd-HHMMSS>-<random>.<ext>`.
//!
//! The file is written on the producer thread, as `file` chunks are read there: a chunk is at most 512 KiB, so a
//! write takes a few milliseconds, and the UI thread never waits for it. Folders are 0700 and the file 0600; every
//! component Lite creates is opened with `O_NOFOLLOW` relative to its parent (`openat`), so no link planted in the
//! folder is ever followed, and the file is created exclusively. The name is Lite's own: of the viewer's input
//! only the checked `ext` is in it, and the session id must be a plain path component.
//!
//! A partial file is deleted when an error ends its upload, when no chunk came for [`IDLE`], and when the socket
//! drops (the relay fails the upload then). Files older than [`KEEP`] are deleted at startup and once a day
//! ([`prune`]); the whole folder is held to [`QUOTA_BYTES`] and [`QUOTA_FILES`].

use std::collections::HashMap;
use std::ffi::CString;
use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use super::messages::Upload;

/// The folder in the data dir.
pub const DIR: &str = "remote-uploads";
/// The most bytes and files the folder keeps (partial uploads count with their whole size).
pub const QUOTA_BYTES: u64 = 200 * 1024 * 1024;
pub const QUOTA_FILES: usize = 500;
/// The most uploads in progress at once for one window (the relay allows 3 per user).
pub const OPEN_MAX: usize = 8;
/// A partial file with no chunk for this long is dropped.
pub const IDLE: Duration = Duration::from_secs(60);
/// Files are kept this long.
pub const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often [`prune`] runs after startup.
pub const PRUNE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// An upload in progress, by its `uploadId`.
struct Partial {
    file: File,
    path: PathBuf,
    session: String,
    ext: String,
    size: u64,
    received: u64,
    last: Instant,
}

/// One window's uploads in progress (kept by its producer).
pub struct Uploads {
    data_dir: PathBuf,
    open: HashMap<String, Partial>,
}

/// Whether a session id may name a folder: 1–128 of `[A-Za-z0-9._-]`, not starting with a dot.
pub fn session_ok(id: &str) -> bool {
    (1..=128).contains(&id.len()) && !id.starts_with('.') && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl Uploads {
    pub fn new(data_dir: PathBuf) -> Self {
        Uploads { data_dir, open: HashMap::new() }
    }

    fn root(&self) -> PathBuf {
        self.data_dir.join(DIR)
    }

    /// `path` if it names one of `session`'s attachments: a file right in `<data dir>/remote-uploads/<session>/`.
    /// The phone sent those bytes itself, so it may read them back while opening other files is off;
    /// media::read_chunk still refuses a link or anything that isn't a media file.
    pub fn own_file(&self, session: &str, path: &str) -> Option<PathBuf> {
        let listed = PathBuf::from(path);
        let dir = self.root().join(session).canonicalize().ok()?;
        (session_ok(session) && listed.parent() == Some(dir.as_path())).then_some(listed)
    }

    /// How many uploads are in progress.
    #[cfg(test)]
    pub fn in_progress(&self) -> usize {
        self.open.len()
    }

    /// Store one chunk of an upload for `session` (already checked: control on, a published main session). Ok:
    /// `{ received }`, or `{ path, size }` once the file is complete and flushed. An error ends the upload and
    /// deletes its partial file.
    pub fn chunk(&mut self, session: &str, up: Upload, now: Instant) -> Result<Value, &'static str> {
        let id = up.upload_id.clone();
        let result = self.store(session, up, now);
        if result.is_err() {
            self.abort(&id);
        }
        result
    }

    fn store(&mut self, session: &str, up: Upload, now: Instant) -> Result<Value, &'static str> {
        if !session_ok(session) {
            return Err("bad_upload");
        }
        match self.open.get(&up.upload_id) {
            // The same upload, the next chunk.
            Some(p) if p.session != session || p.ext != up.ext || p.size != up.size || p.received != up.offset => return Err("bad_upload"),
            Some(_) => {}
            None => {
                if up.offset != 0 {
                    return Err("bad_upload");
                }
                self.check_quota(up.size)?;
                let (file, path) = create(&self.data_dir, session, &up.ext).map_err(|e| {
                    log::warn!("[remote] storing an upload: {e}");
                    "write_failed"
                })?;
                let p = Partial { file, path, session: session.to_owned(), ext: up.ext.clone(), size: up.size, received: 0, last: now };
                self.open.insert(up.upload_id.clone(), p);
            }
        }
        let p = self.open.get_mut(&up.upload_id).expect("inserted above");
        p.file.write_all(&up.data).map_err(|e| {
            log::warn!("[remote] writing an upload: {e}");
            "write_failed"
        })?;
        p.received += up.data.len() as u64;
        p.last = now;
        if p.received < p.size {
            return Ok(json!({ "received": p.received }));
        }
        p.file.sync_all().map_err(|e| {
            log::warn!("[remote] flushing an upload: {e}");
            "write_failed"
        })?;
        let p = self.open.remove(&up.upload_id).expect("present");
        log::info!("[remote] stored an upload of {} bytes", p.size);
        Ok(json!({ "path": p.path.to_string_lossy(), "size": p.size }))
    }

    /// A new upload of `size` bytes fits: few enough in progress, and the folder stays within its quota counting
    /// what the uploads in progress still have to write.
    fn check_quota(&self, size: u64) -> Result<(), &'static str> {
        if self.open.len() >= OPEN_MAX {
            return Err("quota");
        }
        let (bytes, files) = usage(&self.root());
        let pending: u64 = self.open.values().map(|p| p.size - p.received).sum();
        if files + 1 > QUOTA_FILES || bytes + pending + size > QUOTA_BYTES {
            return Err("quota");
        }
        Ok(())
    }

    /// End an upload, deleting its partial file.
    pub fn abort(&mut self, upload_id: &str) {
        if let Some(p) = self.open.remove(upload_id) {
            drop(p.file);
            if let Err(e) = std::fs::remove_file(&p.path) {
                log::warn!("[remote] removing a partial upload: {e}");
            }
        }
    }

    /// Drop the uploads with no chunk for [`IDLE`].
    pub fn expire(&mut self, now: Instant) {
        let stale: Vec<String> = self.open.iter().filter(|(_, p)| now.saturating_duration_since(p.last) >= IDLE).map(|(id, _)| id.clone()).collect();
        for id in stale {
            log::info!("[remote] an upload got no chunk for {} s; dropped", IDLE.as_secs());
            self.abort(&id);
        }
    }

    /// Drop every upload in progress.
    pub fn abort_all(&mut self) {
        let ids: Vec<String> = self.open.keys().cloned().collect();
        for id in ids {
            self.abort(&id);
        }
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// A new file for an upload: `<data_dir>/remote-uploads/<session>/<time>-<random>.<ext>`, created exclusively.
fn create(data_dir: &Path, session: &str, ext: &str) -> io::Result<(File, PathBuf)> {
    let base: OwnedFd = File::open(data_dir)?.into();
    let root = sub_dir(&base, DIR)?;
    let dir = sub_dir(&root, session)?;
    for _ in 0..8 {
        let name = format!("{}-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M%S"), suffix());
        match new_file(&dir, &name) {
            Ok(f) => return Ok((f, data_dir.join(DIR).join(session).join(name))),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Six random `[a-z0-9]`: unique enough within a second, and short enough not to look like a secret to the
/// transcript redaction when the path comes back in an item.
fn suffix() -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..6).map(|_| CHARS[rand::random_range(0..CHARS.len())] as char).collect()
}

/// The folder `name` in `parent`, created 0700 when missing; never through a link.
fn sub_dir(parent: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    let c = CString::new(name)?;
    // SAFETY: `parent` is an open descriptor and `c` a NUL-terminated name; the results are checked.
    unsafe {
        if libc::mkdirat(parent.as_raw_fd(), c.as_ptr(), 0o700) != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        let fd = libc::openat(parent.as_raw_fd(), c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        // An existing folder (or the umask) may have left it looser.
        if libc::fchmod(fd.as_raw_fd(), 0o700) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }
}

/// A new file `name` in `dir`, 0600, created exclusively and never through a link.
fn new_file(dir: &OwnedFd, name: &str) -> io::Result<File> {
    let c = CString::new(name)?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: as in `sub_dir`.
    unsafe {
        let fd = libc::openat(dir.as_raw_fd(), c.as_ptr(), flags, 0o600 as libc::c_uint);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from(OwnedFd::from_raw_fd(fd)))
    }
}

/// The session folders of `root` (real folders, not links), and what is in each, without following links.
fn each_entry(root: &Path, mut f: impl FnMut(&Path, &std::fs::Metadata)) {
    if !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(sessions) = std::fs::read_dir(root) else { return };
    for s in sessions.flatten() {
        let dir = s.path();
        if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for e in files.flatten() {
            if let Ok(m) = std::fs::symlink_metadata(e.path()) {
                f(&e.path(), &m);
            }
        }
    }
}

/// The bytes and number of the regular files kept under `root`.
pub fn usage(root: &Path) -> (u64, usize) {
    let (mut bytes, mut files) = (0, 0);
    each_entry(root, |_, m| {
        if m.is_file() {
            bytes += m.len();
            files += 1;
        }
    });
    (bytes, files)
}

/// Delete what under `root` was last changed more than [`KEEP`] before `now` (files, and then session folders
/// left empty and as old); the number of files deleted.
pub fn prune(root: &Path, now: SystemTime) -> usize {
    let old = |m: &std::fs::Metadata| m.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > KEEP);
    let mut deleted = 0;
    each_entry(root, |path, m| {
        if !m.is_dir() && old(m) && std::fs::remove_file(path).is_ok() {
            deleted += 1;
        }
    });
    if let Ok(sessions) = std::fs::read_dir(root) {
        for s in sessions.flatten() {
            // Only an old folder: one just made for a new upload is left alone. remove_dir fails unless empty.
            if std::fs::symlink_metadata(s.path()).is_ok_and(|m| m.is_dir() && old(&m)) {
                let _ = std::fs::remove_dir(s.path());
            }
        }
    }
    deleted
}

#[cfg(test)]
#[path = "uploads_tests.rs"]
mod tests;
