//! The plugin side: implement [`Plugin`] and call [`run`] from `main`.
//!
//! ```no_run
//! use sg_plugin::sdk::{self, Host, Plugin};
//! use sg_plugin::proto::{Command, Init, Size};
//! use serde_json::{Value, json};
//!
//! #[derive(Default)]
//! struct Hello { host: Option<Host>, size: Size, scale: f32 }
//!
//! impl Hello {
//!     fn draw(&self) {
//!         let Some(host) = &self.host else { return };
//!         let (w, h) = self.size.device_pixels(self.scale);
//!         let pixels = [0x40, 0x30, 0x20, 0xff].repeat((w * h) as usize); // BGRA
//!         host.frame(w, h, &pixels);
//!     }
//! }
//!
//! impl Plugin for Hello {
//!     fn init(&mut self, init: Init, host: Host) {
//!         (self.size, self.scale) = (init.size, init.scale);
//!         self.host = Some(host);
//!         self.draw();
//!     }
//!     fn resize(&mut self, size: Size, scale: f32) {
//!         (self.size, self.scale) = (size, scale);
//!         self.draw();
//!     }
//!     fn command(&mut self, cmd: Command) -> Value {
//!         json!({ "ok": true, "argv": cmd.argv })
//!     }
//! }
//!
//! fn main() -> std::io::Result<()> {
//!     sdk::run(Hello::default())
//! }
//! ```
//!
//! What `run` does for you:
//! - takes private duplicates of stdin and stdout for the protocol, then points fd 1 at stderr and fd 0 at
//!   `/dev/null`: a stray `println!` (yours or a library's) lands in the host's log instead of corrupting the
//!   message stream, and child processes you spawn can't eat the host's messages;
//! - answers `init` with `ready` and checks the protocol version;
//! - calls your methods on the thread that called `run`, one at a time, in order, dropping pointer moves and
//!   resizes that a newer one already superseded;
//! - sends each command's return value as its reply;
//! - returns after `shutdown` or when stdin closes (the host quit or crashed). If your code is still busy when
//!   stdin closes, the process is ended [`EOF_GRACE`] later regardless, so a plugin never outlives its host.

use std::fs::File;
use std::io::{self, BufReader, Write};
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::proto::{self, Command, CursorStyle, FrameFormat, HostMsg, Init, Key, LogLevel, Mouse, PROTOCOL, PluginMsg, Size};

/// After stdin closes, how long the plugin's code gets to finish before the SDK ends the process.
pub const EOF_GRACE: Duration = Duration::from_secs(2);

/// A plugin. Every method runs on the thread that called [`run`], one at a time.
pub trait Plugin {
    /// The first call. Keep `host` (it is cheap to clone and usable from any thread) to send frames, the title,
    /// state, the cursor and log lines whenever you like. Send a first frame from here.
    fn init(&mut self, init: Init, host: Host);

    /// The pane body changed size (logical pixels) or moved to a display with another scale factor. Render a new
    /// frame. Successive resizes queued while you were busy arrive as just the latest.
    fn resize(&mut self, size: Size, scale: f32);

    /// A mouse event over the pane body. Pointer moves queued while you were busy arrive as just the latest.
    fn mouse(&mut self, _ev: Mouse) {}

    /// A key event while the pane has focus.
    fn key(&mut self, _ev: Key) {}

    /// The pane gained or lost keyboard focus.
    fn focus(&mut self, _focused: bool) {}

    /// A command from an agent or a toolbar button. The return value is the reply body; by convention
    /// `{"ok": true, ...}` or [`proto::error_reply`]. Other events wait while this runs, so keep it short or hand
    /// long work to another thread and reply with what you started.
    fn command(&mut self, cmd: Command) -> Value;

    /// The host is closing the pane. Save what needs saving; the process is killed shortly after
    /// (`SHUTDOWN_GRACE` on the host). Also called when stdin closes.
    fn shutdown(&mut self) {}
}

/// The plugin's handle on the host: cheap to clone, `Send + Sync`, usable from any thread. Messages from several
/// threads never interleave. If the host has gone away, sends are silently dropped (and `run` returns soon).
#[derive(Clone)]
pub struct Host {
    inner: Arc<HostInner>,
}

struct HostInner {
    out: Mutex<File>,
    broken: AtomicBool,
}

impl Host {
    fn new(out: File) -> Self {
        Host { inner: Arc::new(HostInner { out: Mutex::new(out), broken: AtomicBool::new(false) }) }
    }

    fn send(&self, msg: &PluginMsg, blob: &[u8]) {
        if self.inner.broken.load(Ordering::Relaxed) {
            return;
        }
        let mut out = self.inner.out.lock().unwrap_or_else(|e| e.into_inner());
        if proto::write_message(&mut *out, msg, blob).is_err() {
            self.inner.broken.store(true, Ordering::Relaxed);
        }
    }

    /// Sends a frame: `bgra` is `width * height` pixels, 4 bytes each in B, G, R, A order, straight alpha, rows
    /// top to bottom with no padding. Any size from 1×1 to [`proto::MAX_FRAME_SIDE`] per side; the host scales it
    /// to the pane body, so render at `size.device_pixels(scale)` for a sharp picture or smaller while busy.
    ///
    /// A frame whose `bgra` has the wrong length or whose size is out of range is not sent; an error is logged to
    /// the host instead. Rendering RGBA? See [`rgba_to_bgra`].
    pub fn frame(&self, width: u32, height: u32, bgra: &[u8]) {
        match proto::frame_len(width, height) {
            Some(len) if len == bgra.len() => self.send(&PluginMsg::Frame { width, height, format: FrameFormat::Bgra8 }, bgra),
            Some(len) => self.log(LogLevel::Error, format!("frame {width}x{height} needs {len} bytes of BGRA, got {}; not sent", bgra.len())),
            None => self.log(LogLevel::Error, format!("frame size {width}x{height} is outside 1..={}; not sent", proto::MAX_FRAME_SIDE)),
        }
    }

    /// Sets the pane's title.
    pub fn title(&self, text: impl Into<String>) {
        self.send(&PluginMsg::Title { text: text.into() }, &[]);
    }

    /// Asks the host to persist `value` with the pane; it comes back as `Init::state` next time the pane opens.
    /// Each call replaces the previous value.
    pub fn state(&self, value: Value) {
        self.send(&PluginMsg::State { value }, &[]);
    }

    /// Sets the mouse cursor shown over the pane body.
    pub fn cursor(&self, style: CursorStyle) {
        self.send(&PluginMsg::Cursor { style }, &[]);
    }

    /// Writes a line to the host's log.
    pub fn log(&self, level: LogLevel, message: impl Into<String>) {
        self.send(&PluginMsg::Log { level, message: message.into() }, &[]);
    }
}

/// Swaps R and B of every 4-byte pixel in place: RGBA ↔ BGRA. A trailing partial pixel is left alone.
pub fn rgba_to_bgra(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// Runs `plugin` until the host sends `shutdown` or closes stdin. Call it once, from `main`, before printing
/// anything, and return from `main` soon after it returns.
///
/// Errors: `AlreadyExists` if called twice; `InvalidData` if the host speaks another protocol version (after
/// answering `ready` with ours, so the host can report the mismatch); I/O errors from setting up the file
/// descriptors.
pub fn run(mut plugin: impl Plugin) -> io::Result<()> {
    if STARTED.swap(true, Ordering::SeqCst) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "sg_plugin::sdk::run was already called"));
    }
    let (input, output) = take_stdio()?;
    let host = Host::new(output);
    let (tx, rx) = mpsc::channel::<HostMsg>();
    let reader_host = host.clone();
    thread::Builder::new().name("sg-plugin-stdin".into()).spawn(move || read_stdin(input, tx, reader_host))?;

    let init = loop {
        match rx.recv() {
            Ok(HostMsg::Init(init)) => break init,
            Ok(_) => continue, // nothing is valid before init
            Err(_) => return Ok(()),
        }
    };
    host.send(&PluginMsg::Ready { protocol: PROTOCOL }, &[]);
    if init.protocol != PROTOCOL {
        let msg = format!("protocol mismatch: the host speaks protocol {}, this plugin speaks {PROTOCOL}", init.protocol);
        host.log(LogLevel::Error, msg.clone());
        return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
    }
    plugin.init(init, host.clone());

    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        for msg in proto::coalesce(batch) {
            match msg {
                HostMsg::Resize { size, scale } => plugin.resize(size, scale),
                HostMsg::Mouse(ev) => plugin.mouse(ev),
                HostMsg::Key(ev) => plugin.key(ev),
                HostMsg::Focus { focused } => plugin.focus(focused),
                HostMsg::Command(cmd) => {
                    let id = cmd.id;
                    let body = plugin.command(cmd);
                    host.send(&PluginMsg::Reply { id, body }, &[]);
                }
                HostMsg::Shutdown {} => {
                    plugin.shutdown();
                    return Ok(());
                }
                HostMsg::Init(_) => host.log(LogLevel::Warn, "ignored a second init"),
                HostMsg::Unknown => {}
            }
        }
    }
    // stdin closed: the host is gone.
    plugin.shutdown();
    Ok(())
}

fn read_stdin(input: File, tx: Sender<HostMsg>, host: Host) {
    let mut r = BufReader::with_capacity(64 * 1024, input);
    loop {
        match proto::read_message(&mut r) {
            Ok(Some(msg)) => match msg.decode::<HostMsg>() {
                Ok(m) => {
                    if tx.send(m).is_err() {
                        return; // `run` has returned; the process is exiting
                    }
                }
                Err(e) => host.log(LogLevel::Warn, format!("skipped a message the plugin could not decode: {e}")),
            },
            Ok(None) => break,
            Err(e) => {
                host.log(LogLevel::Error, format!("broken message stream from the host: {e}"));
                break;
            }
        }
    }
    drop(tx); // wakes `run`, which calls `shutdown` and returns
    thread::sleep(EOF_GRACE);
    std::process::exit(0);
}

/// Private duplicates of fds 0 and 1 (close-on-exec), then fd 1 → stderr and fd 0 → /dev/null.
#[cfg(unix)]
fn take_stdio() -> io::Result<(File, File)> {
    io::stdout().lock().flush()?;
    let out = io::stdout().as_fd().try_clone_to_owned()?;
    let input = io::stdin().as_fd().try_clone_to_owned()?;
    redirect(io::stderr().as_fd().as_raw_fd(), 1)?;
    let null = File::open("/dev/null")?;
    redirect(null.as_raw_fd(), 0)?;
    Ok((File::from(input), File::from(out)))
}

#[cfg(unix)]
fn redirect(from: RawFd, to: RawFd) -> io::Result<()> {
    loop {
        // SAFETY: dup2 on descriptors we own (0, 1, 2 and an open /dev/null); no Rust object owns `to` exclusively.
        if unsafe { libc::dup2(from, to) } != -1 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// Windows equivalent: duplicate STD_INPUT_HANDLE and STD_OUTPUT_HANDLE into private non-inheritable handles,
/// then redirect STD_OUTPUT_HANDLE → STD_ERROR_HANDLE and STD_INPUT_HANDLE → NUL.
#[cfg(windows)]
fn take_stdio() -> io::Result<(File, File)> {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        fn SetStdHandle(n_std_handle: u32, h_handle: *mut c_void) -> i32;
        fn DuplicateHandle(
            src_proc: *mut c_void,
            src: *mut c_void,
            dst_proc: *mut c_void,
            dst: *mut *mut c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
    }

    fn dup_private(src: *mut c_void) -> io::Result<OwnedHandle> {
        if src.is_null() || src == INVALID_HANDLE_VALUE {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "invalid standard handle"));
        }
        let mut out: *mut c_void = std::ptr::null_mut();
        // SAFETY: duplicating a valid std handle into our own process as a private non-inheritable handle.
        let ok = unsafe {
            let me = GetCurrentProcess();
            DuplicateHandle(me, src, me, &mut out, 0, 0, DUPLICATE_SAME_ACCESS)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `out` is a freshly duplicated handle owned by us.
        Ok(unsafe { OwnedHandle::from_raw_handle(out) })
    }

    io::stdout().lock().flush()?;
    // SAFETY: GetStdHandle only reads the process's current std handles.
    let (raw_in, raw_out, raw_err) = unsafe { (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE), GetStdHandle(STD_ERROR_HANDLE)) };
    let input = dup_private(raw_in)?;
    let out = dup_private(raw_out)?;
    if !raw_err.is_null() && raw_err != INVALID_HANDLE_VALUE {
        // SAFETY: redirect process stdout handle to stderr so stray writes don't corrupt the protocol.
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, raw_err);
        }
    }
    if let Ok(null) = File::open("NUL") {
        let null_dup = dup_private(null.as_raw_handle())?;
        // SAFETY: redirect process stdin handle to NUL (leaking the handle intentionally for process lifetime).
        unsafe {
            SetStdHandle(STD_INPUT_HANDLE, null_dup.as_raw_handle());
        }
        std::mem::forget(null_dup);
    }
    Ok((File::from(input), File::from(out)))
}
