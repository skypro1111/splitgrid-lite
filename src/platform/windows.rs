//! Windows platform backend (Win32 Mutex, Console Ctrl Handler, Toast Notifications,
//! ShellExecuteW, Toolhelp process inspection, and symlink-safe file helpers).

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::MetadataExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::SystemTime;

use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedSender;
use sha2::{Digest as _, Sha256};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HANDLE, HWND, LPARAM};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_SHUTDOWN_EVENT, SetConsoleCtrlHandler,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW, GetTickCount};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateMutexW, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const ERROR_NOT_SAME_DEVICE: i32 = 17;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// `%APPDATA%\<name>` on Windows (falling back to `%USERPROFILE%\AppData\Roaming\<name>`).
pub fn app_support_dir(name: &str) -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|d| !d.is_empty()) {
        return PathBuf::from(appdata).join(name);
    }
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("AppData")
        .join("Roaming")
        .join(name)
}

// ── Single instance ──────────────────────────────────────────────────────────

pub struct InstanceLock {
    handle: HANDLE,
    _lock_file: Option<File>,
}

// SAFETY: Win32 mutex HANDLE is owned by this process and closed on drop.
unsafe impl Send for InstanceLock {}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if !self.handle.is_invalid() && !self.handle.0.is_null() {
            // SAFETY: mutex handle created by CreateMutexW and owned by this guard.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

pub fn acquire_single_instance(data_dir: &Path) -> Result<Option<InstanceLock>, Option<i32>> {
    let _ = fs::create_dir_all(data_dir);
    let canon = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let digest = Sha256::digest(canon.to_string_lossy().to_ascii_lowercase().as_bytes());
    let hex: String = digest.iter().take(12).map(|b| format!("{b:02x}")).collect();
    let mutex_name = to_wide(&format!(r"Local\SplitGridLite-{hex}"));
    let lock_path = data_dir.join("lite.lock");

    // SAFETY: CreateMutexW with a NUL-terminated UTF-16 name.
    let handle = match unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) } {
        Ok(h) => h,
        Err(_) => return Ok(None),
    };
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        unsafe {
            let _ = CloseHandle(handle);
        }
        let pid = fs::read_to_string(&lock_path).ok().and_then(|s| s.trim().parse::<i32>().ok());
        return Err(pid);
    }
    let lock_file = OpenOptions::new().write(true).create(true).truncate(true).open(&lock_path).ok().map(|mut f| {
        let _ = write!(f, "{}", std::process::id());
        let _ = f.flush();
        f
    });
    Ok(Some(InstanceLock { handle, _lock_file: lock_file }))
}

pub fn activate_pid(pid: i32) {
    if pid <= 0 {
        return;
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let target_pid = lparam.0 as u32;
        let mut window_pid = 0u32;
        // SAFETY: Win32 window queries on enumerated top-level HWND.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut window_pid));
            if window_pid == target_pid && IsWindowVisible(hwnd).as_bool() {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    // SAFETY: EnumWindows invokes our extern "system" callback synchronously.
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(pid as isize));
    }
}

// ── Quit signal (SetConsoleCtrlHandler) ──────────────────────────────────────

static CTRL_TX: OnceLock<UnboundedSender<u32>> = OnceLock::new();
static CTRL_COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn on_console_ctrl(ctrl_type: u32) -> BOOL {
    if !matches!(ctrl_type, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT) {
        return BOOL(0);
    }
    let n = CTRL_COUNT.fetch_add(1, Ordering::SeqCst) + 1;
    if n > 1 {
        std::process::exit(130);
    }
    if let Some(tx) = CTRL_TX.get()
        && tx.unbounded_send(ctrl_type).is_ok()
    {
        return BOOL(1);
    }
    BOOL(0)
}

pub fn listen_quit_signal(cx: &mut gpui_kit::App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<u32>();
    if CTRL_TX.set(tx).is_err() {
        return;
    }
    // SAFETY: registers our extern "system" console control handler.
    if let Err(e) = unsafe { SetConsoleCtrlHandler(Some(on_console_ctrl), true) } {
        log::error!("SetConsoleCtrlHandler failed: {e}");
        return;
    }
    cx.spawn(async move |cx| {
        while let Some(ctrl) = rx.next().await {
            log::info!("console ctrl event {ctrl}: quitting");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

// ── System info & audio ──────────────────────────────────────────────────────

pub fn hostname() -> String {
    let mut len = 0u32;
    // SAFETY: first call queries required length in UTF-16 code units.
    let _ = unsafe { GetComputerNameExW(ComputerNameDnsHostname, None, &mut len) };
    if len > 0 {
        let mut buf = vec![0u16; len as usize];
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.is_ok() {
            return String::from_utf16_lossy(&buf[..len as usize]);
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Play an alert sound (MP3) using WPF MediaPlayer via a hidden PowerShell worker.
pub fn play_sound(file: PathBuf, volume: f32) {
    let vol = format!("{:.2}", volume.clamp(0., 1.));
    std::thread::spawn(move || {
        let path = file.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName PresentationCore; \
             $p = New-Object System.Windows.Media.MediaPlayer; \
             $p.Volume = {vol}; \
             $p.Open([Uri]::new('{path}')); \
             $p.Play(); \
             Start-Sleep -Milliseconds 2500; \
             $p.Close()"
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .output();
    });
}

// ── Quick Look & file links ──────────────────────────────────────────────────

pub fn is_executable_file(path: &Path, _meta: &fs::Metadata) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "exe" | "bat" | "cmd" | "com" | "ps1" | "vbs" | "msi" | "scr" | "lnk"))
}

/// Open a file with its default viewer via Win32 `ShellExecuteW`.
pub fn quick_look_show(path: &Path) -> bool {
    let op = to_wide("open");
    let target = to_wide(&path.to_string_lossy());
    // SAFETY: ShellExecuteW with NUL-terminated UTF-16 verb and file path.
    let rc = unsafe { ShellExecuteW(None, PCWSTR(op.as_ptr()), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    (rc.0 as isize) > 32
}

pub fn quick_look_fallback(path: &Path) {
    if quick_look_show(path) {
        return;
    }
    let _ = Command::new("cmd.exe")
        .args(["/C", "start", "", &path.to_string_lossy()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn();
}

// ── Windows Toast Notifications (safe when unpackaged) ───────────────────────

/// Windows Settings → System → Notifications.
pub const NOTIFY_SETTINGS_URL: &str = "ms-settings:notifications";

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Post a Windows Toast notification off the UI thread without crashing when unpackaged.
pub fn post_toast(title: &str, subtitle: Option<&str>, body: &str) {
    let title = xml_escape(&title.chars().take(200).collect::<String>());
    let line2 = match subtitle {
        Some(sub) if !sub.is_empty() => format!("{} — {}", xml_escape(sub), xml_escape(body)),
        _ => xml_escape(body),
    };
    let line2: String = line2.chars().take(200).collect();
    std::thread::spawn(move || {
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\">\
             <text>{title}</text><text>{line2}</text>\
             </binding></visual><audio silent=\"true\"/></toast>"
        );
        let xml_ps = xml.replace('\'', "''");
        let script = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
             $doc = New-Object Windows.Data.Xml.Dom.XmlDocument; \
             $doc.LoadXml('{xml_ps}'); \
             $toast = New-Object Windows.UI.Notifications.ToastNotification $doc; \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('SplitGrid Lite').Show($toast)"
        );
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .output();
    });
}

// ── Safe filesystem helpers ──────────────────────────────────────────────────

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

fn reject_symlink(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if is_reparse_or_symlink(&m) => Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is a symlink or reparse point", path.display()))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn file_stamp(path: &Path) -> Option<(Option<SystemTime>, u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len(), meta.creation_time()))
}

pub fn restrict_file_private(path: &Path) -> io::Result<()> {
    reject_symlink(path)
}

pub fn set_executable(_path: &Path) -> io::Result<()> {
    Ok(())
}

pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    reject_symlink(dir)?;
    fs::create_dir_all(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a real directory", dir.display())));
    }
    Ok(())
}

pub fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        create_private_dir(dir)?;
    }
    reject_symlink(path)?;
    let tmp = path.with_extension(format!("tmp-{}-{:08x}", std::process::id(), rand::random::<u32>()));
    {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if fs::rename(&tmp, path).is_err() {
        // Windows rename does not overwrite an existing target if a handle is open; remove and retry.
        let _ = fs::remove_file(path);
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(())
}

pub fn write_private_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    reject_symlink(path)?;
    OpenOptions::new().write(true).create(true).truncate(true).open(path).and_then(|mut f| f.write_all(bytes))
}

pub fn open_editor_temp(dir: &Path, name: &str, _target: &Path) -> io::Result<(PathBuf, File)> {
    let mut attempt = 0;
    loop {
        let tmp = dir.join(format!(".{name}.sg-save-{:016x}", rand::random::<u64>()));
        reject_symlink(&tmp)?;
        match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 8 => attempt += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Safe Windows upload file creation: verifies neither `<dir_name>` nor `<session>` is a symlink/reparse point,
/// creates directories, and opens the new file exclusively with `create_new(true)`.
pub fn create_upload_file(data_dir: &Path, dir_name: &str, session: &str, file_name: &str) -> io::Result<File> {
    let root = data_dir.join(dir_name);
    create_private_dir(&root)?;
    let dir = root.join(session);
    create_private_dir(&dir)?;
    let file_path = dir.join(file_name);
    reject_symlink(&file_path)?;
    OpenOptions::new().write(true).create_new(true).open(&file_path)
}

pub fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if fs::metadata(from).is_ok_and(|m| m.is_dir()) {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}

pub fn is_cross_device_error(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE)
}

pub fn file_mode(_meta: &fs::Metadata) -> Option<u32> {
    None
}

pub fn exit_signal(_status: &ExitStatus) -> Option<i32> {
    None
}

// ── Win32 process snapshot & control ─────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct WinProcRow {
    pub pid: i32,
    pub ppid: i32,
    pub exe: String,
    pub image_path: String,
    pub rss_bytes: u64,
    pub cpu_seconds: f64,
}

fn filetime_to_secs(ft: FILETIME) -> f64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    ticks as f64 / 10_000_000.0
}

pub fn snapshot_processes() -> Vec<WinProcRow> {
    let mut out = Vec::new();
    // SAFETY: Toolhelp snapshot + Process32FirstW/NextW on stack PROCESSENTRY32W.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                let (image_path, rss_bytes, cpu_seconds) = query_proc_details(entry.th32ProcessID, &exe);
                out.push(WinProcRow {
                    pid: entry.th32ProcessID as i32,
                    ppid: entry.th32ParentProcessID as i32,
                    exe,
                    image_path,
                    rss_bytes,
                    cpu_seconds,
                });
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn query_proc_details(pid: u32, fallback_exe: &str) -> (String, u64, f64) {
    // SAFETY: OpenProcess + QueryFullProcessImageNameW + GetProcessMemoryInfo + GetProcessTimes on stack buffers.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return (fallback_exe.to_owned(), 0, 0.0);
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let path = if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
            String::from_utf16_lossy(&buf[..len as usize])
        } else {
            fallback_exe.to_owned()
        };
        let mut pmc = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        let rss = if GetProcessMemoryInfo(h, &mut pmc, pmc.cb).is_ok() { pmc.WorkingSetSize as u64 } else { 0 };
        let (mut creation, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        let cpu_seconds = if GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user).is_ok() {
            filetime_to_secs(kernel) + filetime_to_secs(user)
        } else {
            0.0
        };
        let _ = CloseHandle(h);
        (path, rss, cpu_seconds)
    }
}

pub fn kill_pid(pid: i32, _force: bool) -> Result<(), String> {
    if pid <= 0 {
        return Err("Invalid PID".into());
    }
    // SAFETY: OpenProcess(PROCESS_TERMINATE) + TerminateProcess on verified descendant PID.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid as u32).map_err(|e| e.to_string())?;
        let res = TerminateProcess(h, 1).map_err(|e| e.to_string());
        let _ = CloseHandle(h);
        res
    }
}

/// Seconds since the last keyboard or mouse input in this Windows session (`GetLastInputInfo`).
pub fn idle_secs() -> f64 {
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: GetLastInputInfo fills stack LASTINPUTINFO; wrapping_sub handles 49.7-day GetTickCount rollover.
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() {
            let now = GetTickCount();
            now.wrapping_sub(info.dwTime) as f64 / 1000.0
        } else {
            0.0
        }
    }
}
