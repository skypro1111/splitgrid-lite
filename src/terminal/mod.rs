//! One terminal: a local PTY running the user's shell, or a remote shell over
//! SSH (crate::ssh). Either way the bytes are parsed by alacritty_terminal off
//! the UI thread.
//!
//! The I/O side (alacritty's event loop for a PTY, the SSH task for a remote
//! shell) feeds the VT parser under the `Term` lock and reports through
//! [`Listener`]. The UI only locks the `Term` to paint and to resize; it never
//! parses, so a flood of output can't stall a frame.

pub mod colors;
pub mod keys;
pub mod links;
pub mod mouse;
pub mod procinfo;
pub mod shell;
pub mod view;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
#[cfg(unix)]
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

/// What the I/O side tells the UI.
pub enum TermEvent {
    Term(Event),
    Remote(RemoteStatus),
    /// A password prompt appeared at the end of a remote shell's output (or went away).
    PasswordPrompt(bool),
}

/// A remote shell's connection state.
#[derive(Clone, Debug, PartialEq)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    Failed(String),
    /// The session ended: `clean` when the shell exited (logout), not when the link dropped.
    Closed { clean: bool },
}

/// Forwards the I/O side's events to the UI thread.
#[derive(Clone)]
pub struct Listener {
    tx: UnboundedSender<TermEvent>,
    /// Set while a persistent session's buffered output is replayed
    /// (ptyd.rs): the terminal's answers to old queries, old OSC 52 copies and
    /// old bells are history, not something to act on again.
    replaying: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if self.replaying.as_ref().is_some_and(|r| r.load(std::sync::atomic::Ordering::Relaxed)) && is_reply_or_side_effect(&event) {
            return;
        }
        let _ = self.tx.unbounded_send(TermEvent::Term(event));
    }
}

/// Events a replay must not repeat.
fn is_reply_or_side_effect(event: &Event) -> bool {
    matches!(
        event,
        Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_) | Event::ClipboardStore(..) | Event::ClipboardLoad(..) | Event::Bell
    )
}

impl Listener {
    fn new(tx: UnboundedSender<TermEvent>) -> Self {
        Self { tx, replaying: None }
    }

    #[cfg(test)]
    pub(crate) fn for_test(tx: UnboundedSender<TermEvent>, replaying: Option<Arc<std::sync::atomic::AtomicBool>>) -> Self {
        Self { tx, replaying }
    }

    pub fn status(&self, status: RemoteStatus) {
        let _ = self.tx.unbounded_send(TermEvent::Remote(status));
    }

    pub fn password_prompt(&self, visible: bool) {
        let _ = self.tx.unbounded_send(TermEvent::PasswordPrompt(visible));
    }
}

/// Input for a remote shell's task.
pub enum RemoteCmd {
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    /// Type the saved password the session holds, then Enter.
    ApplyPassword,
    Close,
}

/// Bounded raw VT byte buffer + live subscriber channel for streaming an SSH
/// terminal to SplitGrid Remote without hopping through the GPUI UI thread.
pub const SSH_TAP_CAP: usize = 256 * 1024;

type TapTx = std::sync::mpsc::Sender<(String, Vec<u8>)>;

#[derive(Default)]
struct SshTapInner {
    buf: VecDeque<u8>,
    dropped: bool,
    sink: Option<(String, TapTx)>,
}

#[derive(Default)]
pub struct SshTap(Mutex<SshTapInner>);

impl SshTap {
    pub fn push(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if data.len() >= SSH_TAP_CAP {
            inner.buf.clear();
            inner.buf.extend(&data[data.len() - SSH_TAP_CAP..]);
            inner.dropped = true;
        } else {
            let overflow = (inner.buf.len() + data.len()).saturating_sub(SSH_TAP_CAP);
            if overflow > 0 {
                inner.buf.drain(..overflow);
                inner.dropped = true;
            }
            inner.buf.extend(data);
        }
        if let Some((pane_id, tx)) = &inner.sink
            && tx.send((pane_id.clone(), data.to_vec())).is_err()
        {
            inner.sink = None;
        }
    }

    /// Attach a live subscriber and atomically return the buffered history so no bytes are missed or duplicated.
    pub fn attach(&self, pane_id: String, tx: std::sync::mpsc::Sender<(String, Vec<u8>)>) -> Vec<u8> {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.sink = Some((pane_id, tx));
        snapshot_of(&inner)
    }

    pub fn detach(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).sink = None;
    }
}

fn snapshot_of(inner: &SshTapInner) -> Vec<u8> {
    let mut out = Vec::with_capacity(inner.buf.len());
    let (a, b) = inner.buf.as_slices();
    out.extend_from_slice(a);
    out.extend_from_slice(b);
    if inner.dropped && !out.is_empty() {
        // Skip a partial leading line/escape sequence when the ring buffer wrapped.
        if let Some(pos) = out.iter().take(4096).position(|&b| b == b'\n') {
            out.drain(..=pos);
        } else {
            // At least align to a UTF-8 char boundary.
            let skip = out.iter().take(4).position(|&b| (b & 0xC0) != 0x80).unwrap_or(0);
            out.drain(..skip);
        }
    }
    out
}

/// What the SSH task needs to drive a terminal.
pub struct RemoteEnds {
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub events: Listener,
    pub commands: tokio::sync::mpsc::UnboundedReceiver<RemoteCmd>,
    pub size: GridSize,
    pub tap: Arc<SshTap>,
}

enum Io {
    Local {
        sender: EventLoopSender,
        /// Our own handle on the PTY master on Unix: asks the kernel which process group
        /// owns the terminal (the foreground job), without touching the I/O thread.
        #[cfg(unix)]
        master: Option<OwnedFd>,
        /// Child shell PID on Windows (ConPTY has no `tcgetpgrp`; Toolhelp walks its tree).
        #[cfg(windows)]
        child_pid: Option<i32>,
    },
    Remote(tokio::sync::mpsc::UnboundedSender<RemoteCmd>),
    /// A persistent session in a `splitgrid-ptyd` daemon (crate::ptyd).
    /// Dropping it detaches; the session ends only when asked to.
    Daemon(crate::ptyd::Session),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl GridSize {
    fn window_size(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.cols,
            cell_width: self.cell_width.round() as u16,
            cell_height: self.cell_height.round() as u16,
        }
    }

    fn term_size(self) -> TermSize {
        TermSize::new(self.cols as usize, self.rows as usize)
    }
}

/// What every shell SplitGrid starts gets on top of the app's environment, in
/// process (Terminal::spawn) or under the PTY daemon (ptyd::spawn_daemon).
pub fn add_shell_env(env: &mut HashMap<String, String>) {
    env.insert("TERM".to_owned(), "xterm-256color".to_owned());
    env.insert("COLORTERM".to_owned(), "truecolor".to_owned());
    env.insert("TERM_PROGRAM".to_owned(), "SplitGrid".to_owned());
    // An app started from Finder or the Dock has no LANG. Terminal.app and iTerm
    // set one; without it pbcopy/pbpaste read text as MacRoman, so Cyrillic or
    // emoji copied out of Claude Code (which copies through pbcopy) arrives as
    // mojibake ("чи" → "—á–∏"). A LANG the user set is left alone.
    let lang_set = |e: &HashMap<String, String>| e.get("LANG").is_some_and(|v| !v.is_empty());
    if !lang_set(env) && std::env::var("LANG").map_or(true, |v| v.is_empty()) {
        env.insert("LANG".to_owned(), "en_US.UTF-8".to_owned());
    }
}

/// The setting (off by default) that asks CLIs for OSC 8 hyperlinks.
pub const HYPERLINKS_SETTING: &str = "terminalHyperlinks";

/// Ask CLIs (Claude Code among them) for OSC 8 hyperlinks, which ⌘-click opens:
/// they don't recognise TERM_PROGRAM=SplitGrid as a terminal that has them.
/// Opt-in, since FORCE_HYPERLINK also reaches what the shell pipes or
/// redirects, and some CLIs then write link codes into files.
pub fn add_hyperlink_env(env: &mut HashMap<String, String>, settings: &serde_json::Map<String, serde_json::Value>) {
    let on = settings.get(HYPERLINKS_SETTING).and_then(serde_json::Value::as_bool) == Some(true);
    if on && !env.contains_key("FORCE_HYPERLINK") && std::env::var_os("FORCE_HYPERLINK").is_none() {
        env.insert("FORCE_HYPERLINK".to_owned(), "1".to_owned());
    }
}

pub struct Terminal {
    pub term: Arc<FairMutex<Term<Listener>>>,
    io: Io,
    size: GridSize,
    tap: Option<Arc<SshTap>>,
}

impl Terminal {
    /// Spawn the user's login shell. The receiver yields the I/O thread's
    /// events (wakeups, title, bell, exit); the view drains it.
    pub fn spawn(size: GridSize, cwd: Option<std::path::PathBuf>, extra_env: HashMap<String, String>) -> anyhow::Result<(Self, UnboundedReceiver<TermEvent>)> {
        let (tx, rx) = unbounded();
        let listener = Listener::new(tx);

        let mut env = extra_env;
        add_shell_env(&mut env);
        let working_directory = cwd.or_else(std::env::home_dir);
        let chosen_shell = shell::configured_shell(working_directory.as_deref()).map(shell::ShellCommand::into_tty_shell);
        let options = tty::Options {
            shell: chosen_shell,
            working_directory,
            drain_on_exit: true,
            env,
            #[cfg(windows)]
            escape_args: true,
        };

        let term = Term::new(Config::default(), &size.term_size(), listener.clone());
        let term = Arc::new(FairMutex::new(term));
        let pty = tty::new(&options, size.window_size(), 0)?;
        #[cfg(unix)]
        let master = {
            // SAFETY: dup of a valid open fd; we own the copy.
            let dup = unsafe { libc::dup(pty.file().as_raw_fd()) };
            (dup >= 0).then(|| unsafe { OwnedFd::from_raw_fd(dup) })
        };
        #[cfg(windows)]
        let child_pid = pty.child_watcher().pid().map(|p| p.get() as i32);
        let event_loop = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let sender = event_loop.channel();
        event_loop.spawn();

        Ok((
            Self {
                term,
                io: Io::Local {
                    sender,
                    #[cfg(unix)]
                    master,
                    #[cfg(windows)]
                    child_pid,
                },
                size,
                tap: None,
            },
            rx,
        ))
    }

    /// A terminal whose bytes come from elsewhere (an SSH channel): the caller
    /// hands the returned ends to the task that talks to the server.
    pub fn remote(size: GridSize) -> (Self, UnboundedReceiver<TermEvent>, RemoteEnds) {
        let (tx, rx) = unbounded();
        let listener = Listener::new(tx);
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size.term_size(), listener.clone())));
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let tap = Arc::new(SshTap::default());
        let ends = RemoteEnds { term: term.clone(), events: listener, commands: cmd_rx, size, tap: tap.clone() };
        (Self { term, io: Io::Remote(cmd_tx), size, tap: Some(tap) }, rx, ends)
    }

    /// Raw VT output tap for a remote (SSH) terminal.
    pub fn ssh_tap(&self) -> Option<Arc<SshTap>> {
        self.tap.clone()
    }

    /// Ask a remote session to type its saved password (it never leaves the session).
    pub fn apply_password(&self) {
        if let Io::Remote(tx) = &self.io {
            let _ = tx.send(RemoteCmd::ApplyPassword);
        }
    }

    /// Attach to a persistent session (crate::ptyd): the grid starts at the
    /// session's size and its buffered output is replayed into it.
    pub fn attach_daemon(conn: sg_ptyd::client::Conn, socket: std::path::PathBuf, cell: (f32, f32)) -> std::io::Result<(Self, UnboundedReceiver<TermEvent>)> {
        let (tx, rx) = unbounded();
        let replaying = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let listener = Listener { tx, replaying: Some(replaying.clone()) };
        let (session, attached) = crate::ptyd::Session::attach(conn, socket, listener.clone(), replaying, |size| {
            let grid = GridSize { cols: size.cols.max(2), rows: size.rows.max(1), cell_width: cell.0, cell_height: cell.1 };
            let term = Arc::new(FairMutex::new(Term::new(Config::default(), &grid.term_size(), listener.clone())));
            (term, grid)
        })?;
        let (term, size) = attached;
        Ok((Self { term, io: Io::Daemon(session), size, tap: None }, rx))
    }

    /// The persistent session behind this terminal, if any.
    pub fn daemon_session(&self) -> Option<&crate::ptyd::Session> {
        match &self.io {
            Io::Daemon(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.io, Io::Remote(_))
    }

    /// Last applied grid dimensions without locking `Term`.
    pub fn grid_dims(&self) -> (usize, usize) {
        (self.size.cols as usize, self.size.rows as usize)
    }

    /// The foreground process (name, cwd), e.g. ("claude", "/path/to/repo").
    pub fn foreground(&self) -> Option<procinfo::Process> {
        #[cfg(unix)]
        match &self.io {
            Io::Local { master, .. } => procinfo::foreground(master.as_ref()?.as_raw_fd()),
            Io::Daemon(s) => procinfo::foreground(s.master()?),
            Io::Remote(_) => None,
        }
        #[cfg(windows)]
        match &self.io {
            Io::Local { child_pid, .. } => procinfo::foreground_pid((*child_pid)?),
            Io::Daemon(s) => procinfo::foreground_pid(s.pid()),
            Io::Remote(_) => None,
        }
    }

    /// The shell's pid (the PTY session's leader); None for a remote shell.
    pub fn session_leader(&self) -> Option<i32> {
        #[cfg(unix)]
        match &self.io {
            // SAFETY: a plain syscall on an fd we own.
            Io::Local { master, .. } => Some(unsafe { libc::tcgetsid(master.as_ref()?.as_raw_fd()) }).filter(|p| *p > 0),
            // The daemon told us at attach; the passed master confirms it while the session lives.
            Io::Daemon(s) => s.master().map(|m| unsafe { libc::tcgetsid(m) }).filter(|p| *p > 0).or(Some(s.pid())),
            Io::Remote(_) => None,
        }
        #[cfg(windows)]
        match &self.io {
            Io::Local { child_pid, .. } => *child_pid,
            Io::Daemon(s) => Some(s.pid()).filter(|p| *p > 0),
            Io::Remote(_) => None,
        }
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        match &self.io {
            Io::Local { sender, .. } => {
                let _ = sender.send(Msg::Input(bytes.into()));
            }
            Io::Remote(tx) => {
                let _ = tx.send(RemoteCmd::Input(bytes.into().into_owned()));
            }
            Io::Daemon(s) => s.input(bytes.into().into_owned()),
        }
    }

    /// Resize the grid and the PTY; a no-op when nothing changed.
    pub fn resize(&mut self, size: GridSize) {
        if size == self.size || size.cols == 0 || size.rows == 0 {
            return;
        }
        self.size = size;
        self.term.lock().resize(size.term_size());
        match &self.io {
            Io::Local { sender, .. } => {
                let _ = sender.send(Msg::Resize(size.window_size()));
            }
            Io::Remote(tx) => {
                let _ = tx.send(RemoteCmd::Resize { cols: size.cols, rows: size.rows });
            }
            Io::Daemon(s) => s.resize(size.cols, size.rows, size.cell_width.round() as u16, size.cell_height.round() as u16),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        match &self.io {
            Io::Local { sender, .. } => {
                let _ = sender.send(Msg::Shutdown);
            }
            Io::Remote(tx) => {
                let _ = tx.send(RemoteCmd::Close);
            }
            // Detach (the session keeps running); `Session`'s own drop does it.
            Io::Daemon(_) => {}
        }
    }
}

#[cfg(test)]
mod throughput {
    //! Parser throughput without a window: the ceiling for `cat bigfile`.
    //! `cargo test --release -- --ignored --nocapture throughput`
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::Processor;
    use std::time::Instant;

    #[test]
    #[ignore]
    fn parse_colored_output() {
        let mut chunk = Vec::new();
        for i in 0..2000u32 {
            chunk.extend_from_slice(
                format!("\x1b[38;5;{}m{:>6}\x1b[0m src/main/some/path/file_{i}.rs: line of ordinary log text, äöü ✓\r\n", i % 256, i)
                    .as_bytes(),
            );
        }
        let total_target = 256 * 1024 * 1024;
        let reps = total_target / chunk.len();

        let mut term = Term::new(Config::default(), &TermSize::new(200, 60), VoidListener);
        let mut parser: Processor = Processor::new();
        let start = Instant::now();
        for _ in 0..reps {
            parser.advance(&mut term, &chunk);
        }
        let secs = start.elapsed().as_secs_f64();
        let mb = (chunk.len() * reps) as f64 / 1e6;
        println!("parsed {mb:.0} MB in {secs:.2}s = {:.0} MB/s", mb / secs);
    }
}
