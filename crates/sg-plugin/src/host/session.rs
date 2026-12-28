//! [`Session`]: one running plugin process serving one pane.
//!
//! Threads per session (all named `sg-plugin-*`, none joined on the caller's thread):
//! - **writer**: owns the child's stdin and writes queued [`HostMsg`]s, coalescing bursts of pointer moves and
//!   resizes, so [`Session::send`] never blocks the caller even when the plugin stops reading;
//! - **stdout reader**: decodes [`PluginMsg`]s and turns them into [`Event`]s, frames into the [`FrameSlot`] and
//!   replies into command callbacks;
//! - **stderr reader**: forwards each stderr line as a log event and keeps the last lines for `Exited`;
//! - **timer**: resolves commands whose timeout passed;
//! - **waiter**: waits for the process to end, resolves every pending command and emits `Exited` (always the
//!   last event).

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command as Process, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::Manifest;
use crate::proto::{self, CursorStyle, FrameFormat, HostMsg, Init, LogLevel, PROTOCOL, PluginMsg, Source};

/// How long a dropped session's process gets to exit after `shutdown` before it is killed.
pub const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
/// How many trailing stderr lines `Event::Exited` carries.
pub const STDERR_TAIL_LINES: usize = 20;
/// Longer stderr lines are split.
const MAX_STDERR_LINE: usize = 4096;
/// After the process ends, how long the waiter lets the readers drain what is still in the pipes.
const DRAIN_STDOUT: Duration = Duration::from_secs(1);
const DRAIN_STDERR: Duration = Duration::from_millis(300);

/// What a session reports to the host, through the `on_event` callback given to [`Session::spawn`].
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The plugin answered `init` with the right protocol.
    Ready,
    /// A new frame is waiting: take it with [`Session::take_frame`] or [`FrameSlot::take`]. Sent only when the
    /// slot goes from empty to full, so a host that is slow to take frames gets one event, not a backlog; frames
    /// that arrive before it takes one replace each other.
    Frame,
    Title(String),
    /// JSON to persist with the pane and hand back as `Init::state` next time.
    State(Value),
    Cursor(CursorStyle),
    /// A `log` message (`stderr: false`), a line the plugin wrote to stderr (`stderr: true`, level `Info`), or a
    /// problem this crate noticed with a message from the plugin (`stderr: false`, level `Warn`).
    Log { level: LogLevel, message: String, stderr: bool },
    /// The process ended. Always the last event; no event follows it. `status` is `None` if it couldn't be read.
    /// `error` says why the host ended the session, if it did (protocol mismatch, broken framing); it is `None`
    /// for an exit of the plugin's own and for one after `Session` was dropped.
    Exited { status: Option<ExitStatus>, error: Option<String>, stderr_tail: Vec<String> },
}

/// A frame from the plugin, validated: `format` is [`FrameFormat::Bgra8`] and
/// `pixels.len() == width * height * 4` (see [`proto::frame_len`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: FrameFormat,
    pub pixels: Vec<u8>,
}

/// The latest unread frame of a session. Cloneable and `Send`, so the host can keep it next to its view and take
/// frames on its own thread. Holds at most one frame: a newer frame replaces an unread older one.
#[derive(Clone, Default)]
pub struct FrameSlot(Arc<Mutex<Option<Frame>>>);

impl FrameSlot {
    /// Takes the latest frame, leaving the slot empty.
    pub fn take(&self) -> Option<Frame> {
        lock(&self.0).take()
    }

    /// Stores `frame`; true if the slot was empty (so the reader should announce it).
    fn put(&self, frame: Frame) -> bool {
        lock(&self.0).replace(frame).is_none()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type Reply = Box<dyn FnOnce(Value) + Send>;

struct Waiter {
    /// None: the timeout is too large to represent, i.e. no deadline.
    deadline: Option<Instant>,
    timeout: Duration,
    reply: Reply,
}

#[derive(Default)]
struct Pending {
    next_id: u64,
    waiting: HashMap<u64, Waiter>,
    /// Set once the process has ended: no command waits after that.
    closed: bool,
}

struct Life {
    exited: bool,
    error: Option<String>,
}

struct Sink {
    /// Taken (dropped) right after `Exited`, so whatever the callback captured (a channel sender, say) is released
    /// and nothing is delivered afterwards.
    on_event: Option<Box<dyn FnMut(Event) + Send>>,
}

struct Shared {
    pid: u32,
    child: Mutex<Child>,
    life: Mutex<Life>,
    life_cv: Condvar,
    pending: Mutex<Pending>,
    pending_cv: Condvar,
    frames: FrameSlot,
    sink: Mutex<Sink>,
    tail: Mutex<VecDeque<String>>,
}

impl Shared {
    fn emit(&self, ev: Event) {
        if let Some(on_event) = lock(&self.sink).on_event.as_mut() {
            on_event(ev);
        }
    }

    fn warn(&self, message: String) {
        self.emit(Event::Log { level: LogLevel::Warn, message, stderr: false });
    }

    /// Ends the process because of a host-side decision; `error` goes into `Exited`.
    fn fail(&self, error: String) {
        let mut life = lock(&self.life);
        if life.exited {
            return;
        }
        life.error.get_or_insert(error);
        let _ = lock(&self.child).kill();
    }

    fn kill(&self) {
        let life = lock(&self.life);
        if !life.exited {
            let _ = lock(&self.child).kill();
        }
    }

    fn resolve(&self, id: u64, body: Value) {
        // None: it timed out already, or the id is not one we sent.
        let waiter = lock(&self.pending).waiting.remove(&id);
        if let Some(w) = waiter {
            (w.reply)(body);
        }
    }
}

/// A running plugin process serving one pane.
///
/// Dropping it sends `shutdown`, closes the plugin's stdin, and kills the process if it is still running
/// [`SHUTDOWN_GRACE`] later. Drop never blocks: the wait happens on a background thread.
pub struct Session {
    shared: Arc<Shared>,
    tx: Option<Sender<HostMsg>>,
}

impl Session {
    /// Starts `manifest`'s executable (in the plugin folder, with the manifest's `args`) and sends it `init`.
    ///
    /// `init.protocol` is overwritten with [`PROTOCOL`]; `init.data_dir` is created if it is not empty. The
    /// environment gets `SPLITGRID_PLUGIN_ID=<id>`.
    ///
    /// `on_event` is called on this crate's threads, one call at a time, in the order things happened. It must
    /// return quickly and must not block (forward the event to your own executor, e.g. through a channel, and
    /// wake it). It may call [`Session::send`], [`Session::command`], [`Session::take_frame`] or drop the session.
    /// [`Event::Exited`] is always the last call; `on_event` is dropped right after it, releasing whatever it
    /// captured.
    pub fn spawn(manifest: &Manifest, mut init: Init, on_event: impl FnMut(Event) + Send + 'static) -> io::Result<Session> {
        init.protocol = PROTOCOL;
        if !init.data_dir.as_os_str().is_empty() {
            fs::create_dir_all(&init.data_dir)?;
        }
        let mut child = Process::new(manifest.exec_path())
            .args(&manifest.args)
            .current_dir(manifest.dir())
            .env("SPLITGRID_PLUGIN_ID", &manifest.id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let shared = Arc::new(Shared {
            pid: child.id(),
            child: Mutex::new(child),
            life: Mutex::new(Life { exited: false, error: None }),
            life_cv: Condvar::new(),
            pending: Mutex::new(Pending { next_id: 1, ..Pending::default() }),
            pending_cv: Condvar::new(),
            frames: FrameSlot::default(),
            sink: Mutex::new(Sink { on_event: Some(Box::new(on_event)) }),
            tail: Mutex::new(VecDeque::new()),
        });
        let (tx, rx) = mpsc::channel();
        tx.send(HostMsg::Init(init)).expect("receiver is alive");

        if let Err(e) = start_threads(&shared, stdin, stdout, stderr, rx) {
            // The waiter is started last, so it isn't running: reap here. Mute events first.
            lock(&shared.sink).on_event = None;
            let mut child = lock(&shared.child);
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        Ok(Session { shared, tx: Some(tx) })
    }

    /// Queues a message for the plugin. Never blocks. Pointer moves and resizes still queued when a newer one
    /// arrives are dropped.
    ///
    /// `Init` and `Command` are refused (`InvalidInput`): the session sends `init` itself and commands go through
    /// [`Session::command`] so their replies can be matched. `Ok` means queued, not delivered: once the writer
    /// has failed to write to a dead or deaf plugin, later sends fail with `BrokenPipe`, but the first send after
    /// the plugin died may still return `Ok`. Watch for [`Event::Exited`] instead.
    pub fn send(&self, msg: HostMsg) -> io::Result<()> {
        if matches!(msg, HostMsg::Init(_) | HostMsg::Command(_)) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "init and commands are sent by the session itself"));
        }
        self.queue(msg)
    }

    fn queue(&self, msg: HostMsg) -> io::Result<()> {
        let tx = self.tx.as_ref().ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
        tx.send(msg).map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the plugin's stdin is closed"))
    }

    /// Sends a command and calls `on_reply` exactly once with the reply body: the plugin's reply, or
    /// `{"ok": false, "error": "timeout", ...}` when `timeout` passes first, or
    /// `{"ok": false, "error": "plugin_exited", ...}` when the process ends first (or has already ended, in which
    /// case `on_reply` runs before this returns). Otherwise it runs on one of the session's threads, so it must not
    /// block. A reply arriving after the timeout is dropped. A timeout too large to represent (`Duration::MAX`)
    /// means no timeout.
    pub fn command_with(
        &self,
        argv: Vec<String>,
        cwd: Option<PathBuf>,
        source: Source,
        timeout: Duration,
        on_reply: impl FnOnce(Value) + Send + 'static,
    ) {
        let mut pending = lock(&self.shared.pending);
        if pending.closed {
            drop(pending);
            on_reply(proto::error_reply("plugin_exited", "the plugin is not running"));
            return;
        }
        let id = pending.next_id;
        pending.next_id += 1;
        let deadline = Instant::now().checked_add(timeout);
        pending.waiting.insert(id, Waiter { deadline, timeout, reply: Box::new(on_reply) });
        self.shared.pending_cv.notify_all();
        drop(pending);
        // If the writer is gone the command can't be delivered; it still resolves, by timeout or by exit.
        let _ = self.queue(HostMsg::Command(proto::Command { id, argv, cwd, source }));
    }

    /// [`Session::command_with`], with the reply delivered to a channel. The receiver always gets exactly one
    /// value.
    pub fn command(&self, argv: Vec<String>, cwd: Option<PathBuf>, source: Source, timeout: Duration) -> Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        self.command_with(argv, cwd, source, timeout, move |body| {
            let _ = tx.send(body);
        });
        rx
    }

    /// Takes the latest unread frame.
    pub fn take_frame(&self) -> Option<Frame> {
        self.shared.frames.take()
    }

    /// A handle on the frame slot, to take frames without holding the session.
    pub fn frames(&self) -> FrameSlot {
        self.shared.frames.clone()
    }

    /// The plugin's process id.
    pub fn pid(&self) -> u32 {
        self.shared.pid
    }

    /// False once the process has ended (whether or not `Exited` has been delivered yet).
    pub fn is_running(&self) -> bool {
        !lock(&self.shared.life).exited
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            // The writer delivers what is queued, then `shutdown`, then drops stdin (EOF).
            let _ = tx.send(HostMsg::Shutdown {});
        }
        let shared = self.shared.clone();
        let reap = move || {
            let life = lock(&shared.life);
            let (life, _) = shared.life_cv.wait_timeout_while(life, SHUTDOWN_GRACE, |l| !l.exited).unwrap_or_else(|e| e.into_inner());
            drop(life);
            shared.kill();
        };
        if thread::Builder::new().name("sg-plugin-reaper".into()).spawn(reap).is_err() {
            // No thread to wait on: kill now rather than leave the process running.
            self.shared.kill();
        }
    }
}

fn start_threads(shared: &Arc<Shared>, stdin: ChildStdin, stdout: ChildStdout, stderr: ChildStderr, rx: Receiver<HostMsg>) -> io::Result<()> {
    let (out_done_tx, out_done) = mpsc::channel::<()>();
    let (err_done_tx, err_done) = mpsc::channel::<()>();
    thread::Builder::new().name("sg-plugin-writer".into()).spawn(move || write_loop(stdin, rx))?;
    let s = shared.clone();
    thread::Builder::new().name("sg-plugin-stdout".into()).spawn(move || {
        read_stdout(&s, stdout);
        drop(out_done_tx);
    })?;
    let s = shared.clone();
    thread::Builder::new().name("sg-plugin-stderr".into()).spawn(move || {
        read_stderr(&s, stderr);
        drop(err_done_tx);
    })?;
    let s = shared.clone();
    thread::Builder::new().name("sg-plugin-timer".into()).spawn(move || run_timer(&s))?;
    let s = shared.clone();
    thread::Builder::new().name("sg-plugin-waiter".into()).spawn(move || wait_child(&s, out_done, err_done))?;
    Ok(())
}

fn write_loop(stdin: ChildStdin, rx: Receiver<HostMsg>) {
    let mut w = BufWriter::new(stdin);
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        for msg in proto::coalesce(batch) {
            if proto::write_message_unflushed(&mut w, &msg, &[]).is_err() {
                return; // the plugin closed stdin or exited; the waiter reports it
            }
        }
        if w.flush().is_err() {
            return;
        }
    }
    // Every sender is gone (the session was dropped): dropping stdin gives the plugin EOF.
}

fn read_stdout(shared: &Shared, stdout: ChildStdout) {
    let mut r = BufReader::with_capacity(256 * 1024, stdout);
    loop {
        let msg = match proto::read_message(&mut r) {
            Ok(Some(msg)) => msg,
            Ok(None) => return,
            Err(e) => {
                shared.fail(format!("broken message stream from the plugin: {e}"));
                return;
            }
        };
        let decoded = match msg.decode::<PluginMsg>() {
            Ok(m) => m,
            Err(e) => {
                shared.warn(format!("skipped a message the host could not decode: {e}"));
                continue;
            }
        };
        match decoded {
            PluginMsg::Ready { protocol } if protocol == PROTOCOL => shared.emit(Event::Ready),
            PluginMsg::Ready { protocol } => {
                shared.fail(format!("protocol mismatch: the plugin speaks protocol {protocol}, the host speaks {PROTOCOL}"));
                return;
            }
            PluginMsg::Frame { width, height, format } => {
                if format != FrameFormat::Bgra8 {
                    shared.warn("dropped a frame in a pixel format the host does not know".into());
                } else if proto::frame_len(width, height) != Some(msg.blob.len()) {
                    shared.warn(format!("dropped a {width}x{height} frame with {} bytes of pixels", msg.blob.len()));
                } else if shared.frames.put(Frame { width, height, format, pixels: msg.blob }) {
                    shared.emit(Event::Frame);
                }
            }
            PluginMsg::Reply { id, body } => shared.resolve(id, body),
            PluginMsg::Title { text } => shared.emit(Event::Title(text)),
            PluginMsg::State { value } => shared.emit(Event::State(value)),
            PluginMsg::Cursor { style } => shared.emit(Event::Cursor(style)),
            PluginMsg::Log { level, message } => shared.emit(Event::Log { level, message, stderr: false }),
            PluginMsg::Unknown => {}
        }
    }
}

fn read_stderr(shared: &Shared, stderr: ChildStderr) {
    let mut r = BufReader::new(stderr);
    loop {
        let mut buf = Vec::new();
        match (&mut r).take(MAX_STDERR_LINE as u64).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf).into_owned();
        {
            let mut tail = lock(&shared.tail);
            if tail.len() == STDERR_TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line.clone());
        }
        shared.emit(Event::Log { level: LogLevel::Info, message: line, stderr: true });
    }
}

fn run_timer(shared: &Shared) {
    let mut pending = lock(&shared.pending);
    loop {
        if pending.closed {
            return;
        }
        let now = Instant::now();
        let expired: Vec<u64> = pending.waiting.iter().filter(|(_, w)| w.deadline.is_some_and(|d| d <= now)).map(|(id, _)| *id).collect();
        if !expired.is_empty() {
            let waiters: Vec<Waiter> = expired.iter().filter_map(|id| pending.waiting.remove(id)).collect();
            drop(pending);
            for w in waiters {
                (w.reply)(proto::error_reply("timeout", format!("no reply within {} ms", w.timeout.as_millis())));
            }
            pending = lock(&shared.pending);
            continue;
        }
        pending = match pending.waiting.values().filter_map(|w| w.deadline).min() {
            Some(next) => shared.pending_cv.wait_timeout(pending, next - now).unwrap_or_else(|e| e.into_inner()).0,
            None => shared.pending_cv.wait(pending).unwrap_or_else(|e| e.into_inner()),
        };
    }
}

/// Blocks until the process has exited, without reaping it, so a concurrent kill can never hit a recycled pid.
#[cfg(unix)]
fn wait_for_exit(pid: u32) -> io::Result<()> {
    loop {
        // SAFETY: a zeroed siginfo_t is a valid out-parameter for waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: plain syscall on our own child's pid; WNOWAIT leaves it reapable by `Child::try_wait`.
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// Blocks until the Windows process has exited without closing `Child`'s handle.
#[cfg(windows)]
fn wait_for_exit(pid: u32) -> io::Result<()> {
    use std::ffi::c_void;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_FAILED: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    // SAFETY: standard Win32 process synchronization wait on our child PID; handle is always closed.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let rc = WaitForSingleObject(handle, INFINITE);
        let err = if rc == WAIT_FAILED { Some(io::Error::last_os_error()) } else { None };
        CloseHandle(handle);
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

fn wait_child(shared: &Shared, out_done: Receiver<()>, err_done: Receiver<()>) {
    let waited = wait_for_exit(shared.pid);
    let (status, error) = {
        let mut life = lock(&shared.life);
        let mut child = lock(&shared.child);
        let status = match waited {
            Ok(()) => child.try_wait().ok().flatten(),
            Err(_) => child.wait().ok(),
        };
        life.exited = true;
        shared.life_cv.notify_all();
        (status, life.error.clone())
    };
    // Let the readers deliver what the plugin wrote before it ended (a last reply, its dying words). A grandchild
    // holding stderr open must not hold up `Exited`, hence the bounded waits.
    let _ = out_done.recv_timeout(DRAIN_STDOUT);
    let _ = err_done.recv_timeout(DRAIN_STDERR);

    let waiters: Vec<Waiter> = {
        let mut pending = lock(&shared.pending);
        pending.closed = true;
        shared.pending_cv.notify_all();
        pending.waiting.drain().map(|(_, w)| w).collect()
    };
    for w in waiters {
        (w.reply)(proto::error_reply("plugin_exited", "the plugin exited before replying"));
    }
    let stderr_tail = lock(&shared.tail).iter().cloned().collect();
    let mut sink = lock(&shared.sink);
    if let Some(mut on_event) = sink.on_event.take() {
        on_event(Event::Exited { status, error, stderr_tail });
    }
}
