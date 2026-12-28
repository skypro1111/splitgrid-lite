//! Persistent Windows PTY daemon (`splitgrid-ptyd`):
//! - ConPTY via `alacritty_terminal::tty` + `polling::Poller` (zero busy-wait),
//! - Named Pipe transport (`\\.\pipe\splitgrid-ptyd-<hash>`) with the exact same
//!   binary [`crate::proto`] framing as macOS,
//! - Detached process spawning (`CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`)
//!   so sessions outlive SplitGrid Lite on Windows just like launchd jobs on macOS.

use std::collections::HashMap;
use std::io::{self, Read as _, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use alacritty_terminal::event::{OnResize as _, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty as _, EventedReadWrite as _, Pty, Shell};
use polling::{Event, Events, PollMode, Poller};

use crate::daemon::SpawnSpec;
use crate::meta::{Meta, SessionInfo};
use crate::proto::{self, Decoder, Size, kind};
use crate::ring::Ring;
use crate::sys::{self, PipeListener, PipeStream};

const KILL_GRACE: Duration = Duration::from_secs(2);
const CLIENT_OUT_CAP: usize = 32 * 1024 * 1024;
const SIGINT_NUM: i32 = 2;

/// `splitgrid-ptyd serve` on Windows: write the spec to a temp file, launch a
/// detached `splitgrid-ptyd job` process, wait for readiness, print `ok <pid> <daemon_pid>`.
pub fn launch(spec: SpawnSpec) -> ! {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            println!("err current_exe: {e}");
            std::process::exit(1);
        }
    };
    let spec_file = spec.socket.with_extension(format!("spec-{}", std::process::id()));
    let ready = spec.socket.with_extension(format!("ready-{}", std::process::id()));
    if let Some(dir) = spec.socket.parent() {
        let _ = crate::paths::ensure_private_dir(dir);
    }
    let _ = std::fs::remove_file(&ready);
    if let Err(e) = serde_json::to_vec(&spec).map_err(io::Error::other).and_then(|b| std::fs::write(&spec_file, b)) {
        println!("err write spec: {e}");
        std::process::exit(1);
    }
    let args = vec![
        "job".into(),
        "--spec-file".into(),
        spec_file.to_string_lossy().into_owned(),
        "--ready-file".into(),
        ready.to_string_lossy().into_owned(),
    ];
    let workdir = std::env::home_dir().unwrap_or_else(|| PathBuf::from("."));
    if let Err(e) = sys::spawn_detached(&exe, &args, &workdir) {
        let _ = std::fs::remove_file(&spec_file);
        println!("err spawn detached: {e}");
        std::process::exit(1);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(line) = std::fs::read_to_string(&ready)
            && line.ends_with('\n')
        {
            let _ = std::fs::remove_file(&ready);
            print!("{line}");
            let _ = io::stdout().flush();
            std::process::exit(if line.starts_with("ok ") { 0 } else { 1 });
        }
        if Instant::now() > deadline {
            let _ = std::fs::remove_file(&spec_file);
            println!("err timed out waiting for detached daemon");
            std::process::exit(1);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `splitgrid-ptyd job --spec-file F --ready-file R`: run as a detached Windows daemon.
pub fn job_main(args: &[String]) -> ! {
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let (Some(spec_file), Some(ready)) = (flag("--spec-file"), flag("--ready-file")) else {
        eprintln!("usage: splitgrid-ptyd job --spec-file F --ready-file R");
        std::process::exit(2);
    };
    let report = |line: String| {
        let tmp = ready.with_extension("tmp");
        if std::fs::write(&tmp, line).is_ok() {
            let _ = std::fs::rename(&tmp, &ready);
        }
    };
    let spec = std::fs::read(&spec_file)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice::<SpawnSpec>(&b).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&spec_file);
    match spec.and_then(|s| WinDaemon::start(s).map_err(|e| e.to_string())) {
        Ok(d) => {
            report(format!("ok {} {}\n", d.child_pid, std::process::id()));
            d.run()
        }
        Err(e) => {
            report(format!("err {e}\n"));
            std::process::exit(1);
        }
    }
}

enum PipeEvent {
    Connected(u64, PipeStream, mpsc::Sender<OutMsg>),
    Frame(u64, u8, Vec<u8>),
    Closed(u64),
}

enum OutMsg {
    Bytes(Vec<u8>),
    Close,
}

struct ClientState {
    tx: mpsc::Sender<OutMsg>,
    stream: PipeStream,
    queued_bytes: usize,
    version: Option<u16>,
    attached: bool,
    closing: bool,
}

impl ClientState {
    fn queue(&mut self, bytes: Vec<u8>) {
        if self.closing {
            return;
        }
        self.queued_bytes = self.queued_bytes.saturating_add(bytes.len());
        if self.queued_bytes > CLIENT_OUT_CAP || self.tx.send(OutMsg::Bytes(bytes)).is_err() {
            self.close();
        }
    }

    fn queue_frame(&mut self, k: u8, payload: &[u8]) {
        self.queue(proto::frame(k, payload));
    }

    fn close(&mut self) {
        if !self.closing {
            self.closing = true;
            let _ = self.tx.send(OutMsg::Close);
            let _ = self.stream.shutdown();
        }
    }
}

struct WinDaemon {
    socket: PathBuf,
    pty: Pty,
    poller: Arc<Poller>,
    pipe_rx: mpsc::Receiver<PipeEvent>,
    child_pid: i32,
    ring: Ring,
    conns: HashMap<u64, ClientState>,
    io_buf: Vec<u8>,
    size: Size,
    meta: Meta,
    created_ms: u64,
    kill_deadline: Option<Instant>,
    killed_hard: bool,
}

impl WinDaemon {
    fn start(spec: SpawnSpec) -> io::Result<Self> {
        let socket = spec.socket.clone();
        crate::paths::check_len(&socket)?;
        if let Some(dir) = socket.parent() {
            crate::paths::ensure_private_dir(dir)?;
        }
        if socket.exists() {
            if PipeStream::connect(&socket, Duration::from_millis(200)).is_ok() {
                return Err(io::Error::new(io::ErrorKind::AddrInUse, "a session is already listening on this pipe"));
            }
            let _ = std::fs::remove_file(&socket);
        }
        let listener = PipeListener::bind(&socket)?;
        let marker = format!("pipe={}\npid={}\n", listener.pipe_name(), std::process::id());
        std::fs::write(&socket, marker)?;

        let size = Size { cols: spec.cols.max(2), rows: spec.rows.max(1), cell_width: spec.cell_width, cell_height: spec.cell_height };
        let options = tty::Options {
            shell: spec.shell.as_ref().and_then(|argv| Some(Shell::new(argv.first()?.clone(), argv[1..].to_vec()))),
            working_directory: spec.cwd.clone().filter(|p| p.is_dir()).or_else(std::env::home_dir),
            drain_on_exit: true,
            env: spec.env.clone().into_iter().collect::<HashMap<_, _>>(),
            escape_args: true,
        };
        let ws = WindowSize { num_lines: size.rows, num_cols: size.cols, cell_width: size.cell_width, cell_height: size.cell_height };
        let mut pty = match tty::new(&options, ws, 0) {
            Ok(p) => p,
            Err(e) => {
                let _ = std::fs::remove_file(&socket);
                return Err(e);
            }
        };
        let child_pid = pty.child_watcher().pid().map(|p| p.get() as i32).unwrap_or(0);
        let poller = Arc::new(Poller::new()?);
        // SAFETY: `pty` outlives its registration in `poller` (deregistered on exit).
        unsafe {
            pty.register(&poller, Event::readable(0), PollMode::Oneshot)?;
        }

        let (pipe_tx, pipe_rx) = mpsc::channel();
        spawn_acceptor(listener, pipe_tx, poller.clone());

        Ok(Self {
            socket,
            pty,
            poller,
            pipe_rx,
            child_pid,
            ring: Ring::new(spec.ring_bytes.unwrap_or(crate::DEFAULT_RING_BYTES)),
            conns: HashMap::new(),
            io_buf: vec![0u8; 64 * 1024],
            size,
            meta: spec.meta,
            created_ms: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            kill_deadline: None,
            killed_hard: false,
        })
    }

    fn run(mut self) -> ! {
        let mut events = Events::new();
        loop {
            events.clear();
            let timeout = if self.kill_deadline.is_some() { Some(Duration::from_millis(50)) } else { Some(Duration::from_secs(60)) };
            let _ = self.poller.wait(&mut events, timeout);

            self.read_pty();
            self.drain_pipe_events();
            let _ = self.pty.reregister(&self.poller, Event::readable(0), PollMode::Oneshot);

            if let Some(ChildEvent::Exited(status)) = self.pty.next_child_event() {
                let code = status.and_then(|s| s.code()).unwrap_or(-1);
                self.finish(code);
            }
            if let Some(deadline) = self.kill_deadline
                && Instant::now() >= deadline
                && !self.killed_hard
            {
                self.killed_hard = true;
                sys::terminate_pid(self.child_pid);
            }
        }
    }

    fn read_pty(&mut self) {
        for _ in 0..32 {
            let n = match self.pty.reader().read(&mut self.io_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            self.ring.push(&self.io_buf[..n]);
            for c in self.conns.values_mut().filter(|c| c.attached && !c.closing) {
                for chunk in self.io_buf[..n].chunks(proto::CHUNK) {
                    c.queue_frame(kind::OUTPUT, chunk);
                }
            }
        }
    }

    fn drain_pipe_events(&mut self) {
        while let Ok(ev) = self.pipe_rx.try_recv() {
            match ev {
                PipeEvent::Connected(id, stream, tx) => {
                    self.conns.insert(id, ClientState { tx, stream, queued_bytes: 0, version: None, attached: false, closing: false });
                }
                PipeEvent::Frame(id, k, payload) => self.handle(id, k, &payload),
                PipeEvent::Closed(id) => {
                    if let Some(mut c) = self.conns.remove(&id) {
                        c.close();
                    }
                }
            }
        }
        self.conns.retain(|_, c| !c.closing);
    }

    fn handle(&mut self, id: u64, k: u8, p: &[u8]) {
        if k == kind::TERMINATE {
            self.begin_kill();
            return;
        }
        let Some(version) = self.conns.get(&id).map(|c| c.version) else {
            return;
        };
        if version.is_none() {
            let Some(c) = self.conns.get_mut(&id) else { return };
            if k != kind::HELLO {
                c.queue(proto::error("say hello first"));
                c.close();
                return;
            }
            let theirs = match proto::parse_hello(p) {
                Ok(v) => v,
                Err(e) => {
                    c.queue(proto::error(&e.to_string()));
                    c.close();
                    return;
                }
            };
            match proto::negotiate((proto::MIN_PROTOCOL_VERSION, proto::PROTOCOL_VERSION), theirs) {
                Some(v) => {
                    c.version = Some(v);
                    c.queue(proto::hello_ok(v, self.child_pid));
                }
                None => {
                    let msg = format!(
                        "incompatible protocol: splitgrid-ptyd {} speaks {}..={}, the client {}..={}",
                        crate::VERSION,
                        proto::MIN_PROTOCOL_VERSION,
                        proto::PROTOCOL_VERSION,
                        theirs.0,
                        theirs.1
                    );
                    c.queue(proto::error(&msg));
                    c.close();
                }
            }
            return;
        }
        match k {
            kind::ATTACH => self.attach(id),
            kind::INPUT => {
                let _ = self.pty.writer().write_all(p);
            }
            kind::RESIZE => {
                if let Ok(size) = Size::decode(p)
                    && size.cols > 0
                    && size.rows > 0
                {
                    self.resize(size);
                }
            }
            kind::SIGNAL => {
                if p.len() >= 5 {
                    let signo = i32::from_le_bytes(p[1..5].try_into().unwrap());
                    if p[0] == proto::SIGNAL_FOREGROUND && signo == SIGINT_NUM {
                        // Send Ctrl-C through ConPTY so the foreground console process receives CTRL_C_EVENT.
                        let _ = self.pty.writer().write_all(&[0x03]);
                    } else if signo == 9 || signo == 15 || signo == 1 {
                        self.begin_kill();
                    }
                }
            }
            kind::INFO => {
                let proto_ver = version.unwrap_or(0);
                let info = self.info(proto_ver);
                let json = serde_json::to_vec(&info).unwrap_or_default();
                if let Some(c) = self.conns.get_mut(&id) {
                    c.queue_frame(kind::INFO_REPLY, &json);
                }
            }
            kind::DETACH => {
                if let Some(c) = self.conns.get_mut(&id) {
                    c.attached = false;
                    c.close();
                }
            }
            kind::KILL => self.begin_kill(),
            kind::SET_META => {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(p) {
                    self.meta.merge(&v);
                    if let Some(c) = self.conns.get_mut(&id) {
                        c.queue_frame(kind::OK, &[]);
                    }
                } else if let Some(c) = self.conns.get_mut(&id) {
                    c.queue(proto::error("SET_META: not JSON"));
                }
            }
            kind::SNAPSHOT => {
                let max = p.get(..4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes).unwrap_or(u32::MAX);
                let bytes = self.ring.replay(Some(max as usize));
                let frame = proto::snapshot_reply(self.size, &bytes);
                if let Some(c) = self.conns.get_mut(&id) {
                    c.queue(frame);
                }
            }
            other => {
                if let Some(c) = self.conns.get_mut(&id) {
                    c.queue(proto::error(&format!("unknown op 0x{other:02x}")));
                }
            }
        }
    }

    fn attach(&mut self, id: u64) {
        for (&other_id, c) in &mut self.conns {
            if other_id != id && c.attached {
                c.attached = false;
                c.queue_frame(kind::DETACHED, b"attached elsewhere");
                c.close();
            }
        }
        let replay = self.ring.replay(None);
        if let Some(c) = self.conns.get_mut(&id) {
            c.queue(proto::attached(self.size, self.child_pid));
            for chunk in replay.chunks(proto::CHUNK) {
                c.queue_frame(kind::OUTPUT, chunk);
            }
            c.queue_frame(kind::REPLAY_DONE, &[]);
            c.attached = true;
        }
    }

    fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        self.size = size;
        self.pty.on_resize(WindowSize { num_lines: size.rows, num_cols: size.cols, cell_width: size.cell_width, cell_height: size.cell_height });
    }

    fn info(&self, protocol: u16) -> SessionInfo {
        let foreground = sys::foreground_for_pid(self.child_pid);
        SessionInfo {
            protocol,
            daemon_version: crate::VERSION.to_owned(),
            daemon_pid: std::process::id() as i32,
            pid: self.child_pid,
            cols: self.size.cols,
            rows: self.size.rows,
            attached: self.conns.values().any(|c| c.attached && !c.closing),
            created_ms: self.created_ms,
            cwd: None,
            foreground,
            meta: self.meta.clone(),
        }
    }

    fn begin_kill(&mut self) {
        if self.kill_deadline.is_none() {
            self.kill_deadline = Some(Instant::now() + KILL_GRACE);
            // Send Ctrl-C first; if the shell doesn't exit within KILL_GRACE, TerminateProcess ends it.
            let _ = self.pty.writer().write_all(&[0x03]);
        }
    }

    fn finish(&mut self, code: i32) -> ! {
        self.read_pty();
        let exit_frame = proto::exit(code);
        for c in self.conns.values_mut().filter(|c| c.version.is_some()) {
            c.queue(exit_frame.clone());
            let _ = c.tx.send(OutMsg::Close);
        }
        std::thread::sleep(Duration::from_millis(100));
        let _ = std::fs::remove_file(&self.socket);
        let _ = self.pty.deregister(&self.poller);
        std::process::exit(0);
    }
}

fn spawn_acceptor(listener: PipeListener, tx: mpsc::Sender<PipeEvent>, poller: Arc<Poller>) {
    let _ = std::thread::Builder::new().name("ptyd-pipe-accept".into()).spawn(move || {
        let mut next_id: u64 = 1;
        loop {
            let Ok(stream) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            let id = next_id;
            next_id = next_id.wrapping_add(1);
            let Ok(mut reader_stream) = stream.try_clone() else { continue };
            let Ok(mut writer_stream) = stream.try_clone() else { continue };
            let (out_tx, out_rx) = mpsc::channel::<OutMsg>();

            if tx.send(PipeEvent::Connected(id, stream, out_tx)).is_err() {
                return;
            }
            let _ = poller.notify();

            // Per-client writer thread.
            let _ = std::thread::Builder::new().name(format!("ptyd-pipe-w-{id}")).spawn(move || {
                for msg in out_rx {
                    match msg {
                        OutMsg::Bytes(b) => {
                            if writer_stream.write_all(&b).is_err() {
                                break;
                            }
                        }
                        OutMsg::Close => break,
                    }
                }
            });

            // Per-client reader thread.
            let r_tx = tx.clone();
            let r_poller = poller.clone();
            let _ = std::thread::Builder::new().name(format!("ptyd-pipe-r-{id}")).spawn(move || {
                let mut dec = Decoder::default();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader_stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            dec.push(&buf[..n]);
                            loop {
                                match dec.next_frame() {
                                    Ok(Some((k, p))) => {
                                        if r_tx.send(PipeEvent::Frame(id, k, p)).is_err() {
                                            return;
                                        }
                                        let _ = r_poller.notify();
                                    }
                                    Ok(None) => break,
                                    Err(_) => {
                                        let _ = r_tx.send(PipeEvent::Closed(id));
                                        let _ = r_poller.notify();
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = r_tx.send(PipeEvent::Closed(id));
                let _ = r_poller.notify();
            });
        }
    });
}
