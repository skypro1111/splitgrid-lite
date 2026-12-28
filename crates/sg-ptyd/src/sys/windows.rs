//! Windows syscalls, Named Pipe transport, detached spawning, and process inspection for `sg-ptyd`.

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::IO::CancelIoEx;
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS, GetCurrentProcess, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    TerminateProcess,
};
use windows::core::{PCWSTR, PWSTR};

use super::label;

const PIPE_BUF_SIZE: u32 = 256 * 1024;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

/// Owned wrapper around a Win32 HANDLE that closes on drop.
struct OwnedWinHandle(HANDLE);

// SAFETY: Win32 named-pipe HANDLEs can be sent and accessed across threads.
unsafe impl Send for OwnedWinHandle {}
unsafe impl Sync for OwnedWinHandle {}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: handle owned exclusively by this wrapper.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Full-duplex byte-stream connection over a Windows Named Pipe (`\\.\pipe\splitgrid-ptyd-...`).
pub struct PipeStream {
    handle: Arc<OwnedWinHandle>,
    is_server: bool,
}

impl PipeStream {
    /// Connect to the session's named pipe derived from its marker file path.
    pub fn connect(socket: &Path, timeout: Duration) -> io::Result<Self> {
        let name = crate::paths::pipe_name(socket);
        let wide = to_wide(&name);
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: CreateFileW on a NUL-terminated UTF-16 pipe name.
            let res = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            match res {
                Ok(h) if !h.is_invalid() => {
                    return Ok(Self { handle: Arc::new(OwnedWinHandle(h)), is_server: false });
                }
                Ok(_) => return Err(io::Error::last_os_error()),
                Err(_) => {
                    let err = io::Error::last_os_error();
                    let code = err.raw_os_error().map(|c| c as u32);
                    if code == Some(ERROR_FILE_NOT_FOUND.0) {
                        return Err(io::Error::new(io::ErrorKind::NotFound, format!("named pipe not found: {name}")));
                    }
                    if code == Some(ERROR_PIPE_BUSY.0) {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("timed out waiting for {name}")));
                        }
                        let ms = rem.as_millis().min(u32::MAX as u128).max(1) as u32;
                        // SAFETY: WaitNamedPipeW with NUL-terminated UTF-16 pipe name.
                        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), ms) };
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        let mut dup = HANDLE::default();
        // SAFETY: duplicating our valid pipe handle within the current process.
        unsafe {
            let me = GetCurrentProcess();
            DuplicateHandle(me, self.handle.0, me, &mut dup, 0, false, DUPLICATE_SAME_ACCESS)
                .map_err(|_| io::Error::last_os_error())?;
        }
        Ok(Self { handle: Arc::new(OwnedWinHandle(dup)), is_server: self.is_server })
    }

    pub fn set_read_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
        Ok(())
    }

    pub fn set_write_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
        Ok(())
    }

    pub fn shutdown(&self) -> io::Result<()> {
        // SAFETY: cancels any pending blocking I/O on this handle so reader/writer threads unblock.
        unsafe {
            let _ = CancelIoEx(self.handle.0, None);
            if self.is_server {
                let _ = DisconnectNamedPipe(self.handle.0);
            }
        }
        Ok(())
    }
}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self).read(buf)
    }
}

impl Read for &PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = 0u32;
        // SAFETY: ReadFile into valid mutable slice.
        let res = unsafe { ReadFile(self.handle.0, Some(buf), Some(&mut n), None) };
        match res {
            Ok(()) => Ok(n as usize),
            Err(_) => {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_BROKEN_PIPE.0 as i32) {
                    Ok(0)
                } else {
                    Err(err)
                }
            }
        }
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for &PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = 0u32;
        // SAFETY: WriteFile from valid slice.
        unsafe { WriteFile(self.handle.0, Some(buf), Some(&mut n), None) }
            .map_err(|_| io::Error::last_os_error())?;
        Ok(n as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Server-side Named Pipe listener (`\\.\pipe\splitgrid-ptyd-<stem>`).
pub struct PipeListener {
    pipe_name: String,
    next: Mutex<Option<OwnedWinHandle>>,
}

impl PipeListener {
    pub fn bind(socket: &Path) -> io::Result<Self> {
        let pipe_name = crate::paths::pipe_name(socket);
        let first = create_pipe_instance(&pipe_name)?;
        Ok(Self { pipe_name, next: Mutex::new(Some(first)) })
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Block until a client connects to the pipe, returning a connected `PipeStream`.
    pub fn accept(&self) -> io::Result<PipeStream> {
        let cur = {
            let mut slot = self.next.lock().unwrap_or_else(|e| e.into_inner());
            match slot.take() {
                Some(h) => h,
                None => create_pipe_instance(&self.pipe_name)?,
            }
        };
        // SAFETY: ConnectNamedPipe waits for a client on our valid server pipe handle.
        let connected = unsafe { ConnectNamedPipe(cur.0, None) };
        if connected.is_err() {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(ERROR_PIPE_CONNECTED.0 as i32) {
                return Err(err);
            }
        }
        // Immediately create the next listening instance so back-to-back clients never see FileNotFound.
        if let Ok(next_h) = create_pipe_instance(&self.pipe_name) {
            *self.next.lock().unwrap_or_else(|e| e.into_inner()) = Some(next_h);
        }
        Ok(PipeStream { handle: Arc::new(cur), is_server: true })
    }
}

fn create_pipe_instance(pipe_name: &str) -> io::Result<OwnedWinHandle> {
    let wide = to_wide(pipe_name);
    // SAFETY: CreateNamedPipeW with NUL-terminated UTF-16 pipe name; PIPE_REJECT_REMOTE_CLIENTS
    // restricts access to local processes on this machine.
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUF_SIZE,
            PIPE_BUF_SIZE,
            0,
            None,
        )
    };
    if h == INVALID_HANDLE_VALUE || h.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    Ok(OwnedWinHandle(h))
}

/// Spawn `bin` with `args` completely detached from the parent's console and lifetime
/// (`CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`).
pub fn spawn_detached(bin: &Path, args: &[String], workdir: &Path) -> io::Result<()> {
    Command::new(bin)
        .args(args)
        .current_dir(workdir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags((CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0)
        .spawn()?;
    Ok(())
}

/// Terminate `pid` via Win32 `TerminateProcess`.
pub fn terminate_pid(pid: i32) {
    if pid <= 0 {
        return;
    }
    // SAFETY: OpenProcess + TerminateProcess on our spawned shell pid.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid as u32) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

/// Best-effort foreground job under `shell_pid` by walking the Win32 process tree
/// (`CreateToolhelp32Snapshot`) and picking the deepest non-helper descendant.
pub fn foreground_for_pid(shell_pid: i32) -> Option<crate::meta::Foreground> {
    if shell_pid <= 0 {
        return None;
    }
    let rows = snapshot_processes();
    let target = deepest_descendant(&rows, shell_pid as u32)?;
    let image = process_image_path(target.0).unwrap_or_else(|| target.1.clone());
    let name = label(std::slice::from_ref(&image));
    if name.is_empty() {
        return None;
    }
    Some(crate::meta::Foreground { pid: target.0 as i32, name, command: image })
}

fn snapshot_processes() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    // SAFETY: CreateToolhelp32Snapshot + Process32FirstW/NextW on stack PROCESSENTRY32W.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                out.push((entry.th32ProcessID, entry.th32ParentProcessID, exe));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn is_console_helper(exe: &str) -> bool {
    let lower = exe.to_ascii_lowercase();
    matches!(lower.as_str(), "conhost.exe" | "openconsole.exe")
}

fn deepest_descendant(rows: &[(u32, u32, String)], root: u32) -> Option<(u32, String)> {
    fn walk(rows: &[(u32, u32, String)], pid: u32, depth: usize, best: &mut Option<(usize, u32, String)>) {
        if let Some((_, _, exe)) = rows.iter().find(|(p, _, _)| *p == pid) {
            if !is_console_helper(exe) && best.as_ref().is_none_or(|(d, _, _)| depth >= *d) {
                *best = Some((depth, pid, exe.clone()));
            }
        }
        for (child_pid, ppid, _) in rows {
            if *ppid == pid && *child_pid != pid {
                walk(rows, *child_pid, depth + 1, best);
            }
        }
    }
    let mut best = None;
    walk(rows, root, 0, &mut best);
    best.map(|(_, pid, exe)| (pid, exe))
}

fn process_image_path(pid: u32) -> Option<String> {
    // SAFETY: OpenProcess + QueryFullProcessImageNameW into stack buffer.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}
