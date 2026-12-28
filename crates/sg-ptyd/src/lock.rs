//! Single-instance lock (the menu-bar helper): an exclusive `flock` on a file,
//! held for the life of the process and released by the kernel when it dies.

use std::fs::File;
use std::io;
#[cfg(unix)]
use std::os::fd::AsRawFd as _;
use std::path::Path;

pub struct InstanceLock {
    _file: File,
}

/// Take the lock, or `None` when another holder has it.
pub fn try_lock(path: &Path) -> io::Result<Option<InstanceLock>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    #[cfg(unix)]
    {
        // SAFETY: flock on an fd we own.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(libc::EWOULDBLOCK) { Ok(None) } else { Err(e) };
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        use windows::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
        use windows::Win32::Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx};
        use windows::Win32::System::IO::OVERLAPPED;
        let mut ov = OVERLAPPED::default();
        // SAFETY: LockFileEx on the file handle we own.
        let res = unsafe { LockFileEx(HANDLE(file.as_raw_handle()), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, Some(0), u32::MAX, u32::MAX, &mut ov) };
        if res.is_err() {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(ERROR_LOCK_VIOLATION.0 as i32) { Ok(None) } else { Err(e) };
        }
    }
    Ok(Some(InstanceLock { _file: file }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("x/menu.lock");
        let first = try_lock(&p).unwrap();
        assert!(first.is_some());
        // A second open file description (as a second process would have) is refused.
        assert!(try_lock(&p).unwrap().is_none());
        drop(first);
        assert!(try_lock(&p).unwrap().is_some());
    }
}
