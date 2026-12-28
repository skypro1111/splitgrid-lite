//! macOS platform backend (AppKit, Foundation, QuickLook, UNUserNotificationCenter, POSIX).

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::SystemTime;

/// `~/Library/Application Support/<name>` on macOS.
pub fn app_support_dir(name: &str) -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")).join("Library/Application Support").join(name)
}

// ── Single instance ──────────────────────────────────────────────────────────

pub struct InstanceLock {
    _file: File,
}

pub fn acquire_single_instance(data_dir: &Path) -> Result<Option<InstanceLock>, Option<i32>> {
    let _ = fs::create_dir_all(data_dir);
    let Ok(mut file) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(data_dir.join("lite.lock")) else {
        return Ok(None);
    };
    // SAFETY: flock on a descriptor we own.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let mut s = String::new();
        let _ = file.read_to_string(&mut s);
        return Err(s.trim().parse().ok());
    }
    let _ = file.set_len(0);
    let _ = file.seek(SeekFrom::Start(0));
    let _ = write!(file, "{}", std::process::id());
    let _ = file.flush();
    Ok(Some(InstanceLock { _file: file }))
}

pub fn activate_pid(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    }
}

// ── System info & audio ──────────────────────────────────────────────────────

pub fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its length; gethostname NUL-terminates within it on success.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    if ok {
        String::from_utf8_lossy(&buf[..buf.iter().position(|&b| b == 0).unwrap_or(buf.len())]).into_owned()
    } else {
        String::new()
    }
}

pub fn play_sound(file: PathBuf, volume: f32) {
    let volume = format!("{:.2}", volume.clamp(0., 1.));
    std::thread::spawn(move || {
        if let Err(e) = Command::new("/usr/bin/afplay").arg("-v").arg(volume).arg(&file).output() {
            log::warn!("playing {}: {e}", file.display());
        }
    });
}

// ── Quick Look & file links ──────────────────────────────────────────────────

pub fn is_executable_file(_path: &Path, meta: &fs::Metadata) -> bool {
    meta.permissions().mode() & 0o111 != 0
}

pub fn quick_look_fallback(path: &Path) {
    let child = Command::new("/usr/bin/qlmanage").arg("-p").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("quick look {}: {e}", path.display()),
    }
}

// ── Safe filesystem helpers ──────────────────────────────────────────────────

pub fn file_stamp(path: &Path) -> Option<(Option<SystemTime>, u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len(), meta.ino()))
}

pub fn restrict_file_private(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

pub fn set_executable(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

pub fn write_private_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(bytes))
}

/// Create an exclusive temporary file next to `target` with `O_NOFOLLOW`, matching `target`'s mode (or 0600).
pub fn open_editor_temp(dir: &Path, name: &str, target: &Path) -> io::Result<(PathBuf, File)> {
    let mode = fs::metadata(target).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let mut attempt = 0;
    loop {
        let tmp = dir.join(format!(".{name}.sg-save-{:016x}", rand::random::<u64>()));
        match OpenOptions::new().write(true).create_new(true).mode(mode).custom_flags(libc::O_NOFOLLOW).open(&tmp) {
            Ok(f) => {
                // The umask may have narrowed the mode at creation.
                f.set_permissions(fs::Permissions::from_mode(mode))?;
                return Ok((tmp, f));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 8 => attempt += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Create `data_dir/<dir_name>/<session>/<file_name>` using `openat` + `O_NOFOLLOW` + 0700/0600 permissions.
pub fn create_upload_file(data_dir: &Path, dir_name: &str, session: &str, file_name: &str) -> io::Result<File> {
    let base = OwnedFd::from(File::open(data_dir)?);
    let root = upload_sub_dir(&base, dir_name)?;
    let dir = upload_sub_dir(&root, session)?;
    upload_new_file(&dir, file_name)
}

fn upload_sub_dir(parent: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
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
        if libc::fchmod(fd.as_raw_fd(), 0o700) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }
}

fn upload_new_file(dir: &OwnedFd, name: &str) -> io::Result<File> {
    let c = CString::new(name)?;
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: as in `upload_sub_dir`.
    unsafe {
        let fd = libc::openat(dir.as_raw_fd(), c.as_ptr(), flags, 0o600 as libc::c_uint);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(File::from(OwnedFd::from_raw_fd(fd)))
    }
}

pub fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(from)?, to)
}

pub fn is_cross_device_error(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::EXDEV)
}

pub fn file_mode(meta: &fs::Metadata) -> Option<u32> {
    Some(meta.permissions().mode())
}

pub fn exit_signal(status: &ExitStatus) -> Option<i32> {
    status.signal()
}

pub fn kill_pid(pid: i32, force: bool) -> Result<(), String> {
    let sig = if force { libc::SIGKILL } else { libc::SIGTERM };
    // SAFETY: a plain syscall; caller verified `pid` belongs to the terminal's tree.
    if unsafe { libc::kill(pid, sig) } == 0 { Ok(()) } else { Err(io::Error::last_os_error().to_string()) }
}

/// System Settings → Notifications URL.
pub const NOTIFY_SETTINGS_URL: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
}

/// Seconds since the last keyboard, mouse or trackpad input in this login session.
pub fn idle_secs() -> f64 {
    // kCGEventSourceStateCombinedSessionState, kCGAnyInputEventType.
    unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) }
}
