#![cfg(unix)]
//! End-to-end tests: the host `Session` driving the `sg-plugin-demo` binary (and a few shell-script impostors).

use std::fs;
use std::io::{BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sg_plugin::host::{Event, Frame, Manifest, Session};
use sg_plugin::proto::{self, HostMsg, Init, PluginMsg, Size, Source};
use tempfile::TempDir;

const WAIT: Duration = Duration::from_secs(10);
const DEFAULT_BGRA: [u8; 4] = [0xd5, 0x7b, 0x3a, 0xff];

/// Installs `<tmp>/plugins/demo/` with a copy of the demo binary (a symlink would be refused: it leaves the folder).
fn install_demo(tmp: &Path) -> Manifest {
    let dir = tmp.join("plugins/demo");
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_sg-plugin-demo"), dir.join("bin/demo")).unwrap();
    let manifest = json!({
        "id": "demo", "name": "Demo", "version": "0.1.0", "protocol": proto::PROTOCOL,
        "glyph": "▦", "color": "#3a7bd5", "exec": "bin/demo",
    });
    fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    Manifest::load(&dir).unwrap()
}

/// Installs a plugin whose executable is the given shell script.
fn install_script(tmp: &Path, id: &str, script: &str) -> Manifest {
    let dir = tmp.join("plugins").join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("run.sh"), script).unwrap();
    fs::set_permissions(dir.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = json!({ "id": id, "name": id, "version": "0", "protocol": 1, "glyph": "x", "color": "#000000", "exec": "run.sh" });
    fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    Manifest::load(&dir).unwrap()
}

fn init(tmp: &Path, state: Value) -> Init {
    Init { pane: "pane-1".into(), state, size: Size::new(200.0, 100.0), scale: 2.0, data_dir: tmp.join("data/demo"), ..Init::default() }
}

fn start(manifest: &Manifest, init: Init) -> (Session, Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let session = Session::spawn(manifest, init, move |ev| {
        let _ = tx.send(ev);
    })
    .unwrap();
    (session, rx)
}

/// The next event matching `pred`, skipping others; panics after `WAIT`.
fn wait_for(rx: &Receiver<Event>, what: &str, mut pred: impl FnMut(&Event) -> bool) -> Event {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(ev) if pred(&ev) => return ev,
            Ok(ev) => seen.push(ev),
            Err(e) => panic!("no {what} event ({e}); saw {seen:?}"),
        }
    }
}

/// Waits for frames until one has the given pixel size.
fn wait_frame(session: &Session, rx: &Receiver<Event>, w: u32, h: u32) -> Frame {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(f) = session.take_frame()
            && (f.width, f.height) == (w, h)
        {
            return f;
        }
        assert!(Instant::now() < deadline, "no {w}x{h} frame");
        let _ = rx.recv_timeout(Duration::from_millis(50));
    }
}

fn pixel(f: &Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    f.pixels[i..i + 4].try_into().unwrap()
}

fn cmd(session: &Session, argv: &[&str]) -> Value {
    let rx = session.command(argv.iter().map(|s| s.to_string()).collect(), None, Source::Agent, WAIT);
    rx.recv_timeout(WAIT + Duration::from_secs(5)).expect("command always resolves")
}

fn process_gone(pid: u32) -> bool {
    // SAFETY: signal 0 only checks existence. A reaped child is gone (ESRCH); a zombie would still answer.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

fn wait_gone(pid: u32, within: Duration) {
    let deadline = Instant::now() + within;
    while !process_gone(pid) {
        assert!(Instant::now() < deadline, "process {pid} still alive");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn handshake_then_frame_of_the_pane_size() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "ready", |e| *e == Event::Ready);
    // 200x100 logical at scale 2.
    let f = wait_frame(&session, &rx, 400, 200);
    assert_eq!(f.pixels.len(), 400 * 200 * 4);
    assert_eq!(f.format, proto::FrameFormat::Bgra8);
    assert_eq!(pixel(&f, 0, 0), DEFAULT_BGRA);
    assert!(tmp.path().join("data/demo").is_dir(), "the session creates data_dir");
    assert!(session.is_running());
}

#[test]
fn title_cursor_and_log_events_arrive() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "title", |e| *e == Event::Title("Demo".into()));
    wait_for(&rx, "cursor", |e| *e == Event::Cursor(proto::CursorStyle::Crosshair));
    wait_for(&rx, "log", |e| matches!(e, Event::Log { message, stderr: false, .. } if message.contains("pane-1")));
    assert_eq!(cmd(&session, &["title", "Hello", "there"])["title"], "Hello there");
    wait_for(&rx, "new title", |e| *e == Event::Title("Hello there".into()));
}

#[test]
fn resize_produces_a_new_frame() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_frame(&session, &rx, 400, 200);
    session.send(HostMsg::Resize { size: Size::new(50.0, 40.0), scale: 1.0 }).unwrap();
    let f = wait_frame(&session, &rx, 50, 40);
    assert_eq!(pixel(&f, 0, 0), DEFAULT_BGRA);
    // A burst of resizes: the plugin ends up at the last one.
    for w in 60..120 {
        session.send(HostMsg::Resize { size: Size::new(w as f32, 30.0), scale: 1.0 }).unwrap();
    }
    wait_frame(&session, &rx, 119, 30);
    assert_eq!(cmd(&session, &["size"])["pixels"], json!([119, 30]));
}

#[test]
fn mouse_moves_the_marker() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_frame(&session, &rx, 400, 200);
    let mv = proto::Mouse { kind: proto::MouseKind::Move, x: 50.0, y: 20.0, ..Default::default() };
    session.send(HostMsg::Mouse(mv)).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(f) = session.take_frame()
            && pixel(&f, 100, 40) == [0xff; 4]
        {
            break;
        }
        assert!(Instant::now() < deadline, "no frame with the marker at (100, 40)");
        let _ = rx.recv_timeout(Duration::from_millis(50));
    }
}

#[test]
fn command_round_trip() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, _rx) = start(&m, init(tmp.path(), Value::Null));
    assert_eq!(cmd(&session, &["ping"]), json!({"ok": true, "pong": true}));
    assert_eq!(cmd(&session, &["echo", "a", "b c"]), json!({"ok": true, "args": ["a", "b c"]}));
    assert_eq!(cmd(&session, &["nope"])["error"], "unknown_command");
    // The callback form, with cwd and source.
    let (tx, rx) = mpsc::channel();
    session.command_with(vec!["ping".into()], Some(PathBuf::from("/tmp")), Source::Toolbar, WAIT, move |v| tx.send(v).unwrap());
    assert_eq!(rx.recv_timeout(WAIT).unwrap()["pong"], true);
}

#[test]
fn huge_timeout_means_no_timeout() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, _rx) = start(&m, init(tmp.path(), Value::Null));
    let rx = session.command(vec!["ping".into()], None, Source::Agent, Duration::MAX);
    assert_eq!(rx.recv_timeout(WAIT).unwrap()["pong"], true);
    // Still pending when the plugin exits: resolved as plugin_exited.
    let slow = session.command(vec!["sleep".into(), "60000".into()], None, Source::Agent, Duration::MAX);
    drop(session);
    assert_eq!(slow.recv_timeout(WAIT).unwrap()["error"], "plugin_exited");
}

#[test]
fn send_refuses_init_and_commands() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, _rx) = start(&m, init(tmp.path(), Value::Null));
    let err = session.send(HostMsg::Command(proto::Command { id: 1, argv: vec!["ping".into()], ..Default::default() })).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(session.send(HostMsg::Init(Init::default())).is_err());
    assert!(session.send(HostMsg::Focus { focused: true }).is_ok());
}

#[test]
fn stray_println_does_not_corrupt_the_stream() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    assert_eq!(cmd(&session, &["print"]), json!({"ok": true, "printed": true}));
    // The stray text surfaced as a stderr log line…
    wait_for(&rx, "stderr line", |e| matches!(e, Event::Log { message, stderr: true, .. } if message.contains("stray line")));
    // …and the stream is still in sync afterwards.
    assert_eq!(cmd(&session, &["ping"]), json!({"ok": true, "pong": true}));
    session.send(HostMsg::Resize { size: Size::new(10.0, 10.0), scale: 1.0 }).unwrap();
    wait_frame(&session, &rx, 10, 10);
    assert!(session.is_running());
}

#[test]
fn timeout_resolves_and_a_late_reply_is_dropped() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, _rx) = start(&m, init(tmp.path(), Value::Null));
    let started = Instant::now();
    let rx = session.command(vec!["sleep".into(), "1500".into()], None, Source::Agent, Duration::from_millis(200));
    let body = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"], "timeout");
    assert!(started.elapsed() < Duration::from_millis(1400), "the timeout fired late: {:?}", started.elapsed());
    assert!(rx.recv_timeout(Duration::from_millis(1500)).is_err(), "exactly one value");
    // The late reply to the sleep doesn't get mixed up with the next command.
    assert_eq!(cmd(&session, &["echo", "after"]), json!({"ok": true, "args": ["after"]}));
}

#[test]
fn crash_resolves_pending_commands_and_reports_exit() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "ready", |e| *e == Event::Ready);
    let crash = session.command(vec!["crash".into()], None, Source::Agent, Duration::from_secs(60));
    let queued = session.command(vec!["ping".into()], None, Source::Agent, Duration::from_secs(60));
    for r in [crash, queued] {
        let body = r.recv_timeout(WAIT).unwrap();
        assert_eq!(body["error"], "plugin_exited", "{body}");
    }
    let Event::Exited { status, error, stderr_tail } = wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. })) else { unreachable!() };
    assert_eq!(status.and_then(|s| s.code()), Some(3));
    assert_eq!(error, None);
    assert!(stderr_tail.iter().any(|l| l.contains("crashing on request")), "{stderr_tail:?}");
    assert!(!session.is_running());
    // Nothing after Exited: the callback (and the sender it captured) is dropped, so the channel disconnects even
    // though the session is still alive. A command now resolves at once.
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Disconnected));
    let body = session.command(vec!["ping".into()], None, Source::Agent, WAIT).try_recv().unwrap();
    assert_eq!(body["error"], "plugin_exited");
}

#[test]
fn state_round_trips_through_a_second_session() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    assert_eq!(cmd(&session, &["color", "#ff0000"])["color"], "#ff0000");
    let Event::State(state) = wait_for(&rx, "state", |e| matches!(e, Event::State(_))) else { unreachable!() };
    assert_eq!(state, json!({"color": "#ff0000"}));
    drop(session);
    wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. }));

    let (session, rx) = start(&m, init(tmp.path(), state));
    let f = wait_frame(&session, &rx, 400, 200);
    assert_eq!(pixel(&f, 0, 0), [0x00, 0x00, 0xff, 0xff], "BGRA of #ff0000");
    assert_eq!(cmd(&session, &["color"])["color"], "#ff0000");
}

#[test]
fn only_the_latest_frame_is_kept() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "first frame", |e| *e == Event::Frame);
    // Don't take the first frame: every new one replaces it, and no further Frame event is sent.
    for c in ["#100000", "#200000", "#300000", "#400000", "#500000"] {
        cmd(&session, &["color", c]);
    }
    let extra_frame_events = rx.try_iter().filter(|e| *e == Event::Frame).count();
    assert_eq!(extra_frame_events, 0);
    let f = session.frames().take().unwrap();
    assert_eq!(pixel(&f, 0, 0), [0x00, 0x00, 0x50, 0xff]);
    assert!(session.take_frame().is_none());
    // Once taken, the next frame is announced again.
    cmd(&session, &["color", "#600000"]);
    wait_for(&rx, "frame", |e| *e == Event::Frame);
}

#[test]
fn child_is_gone_after_drop() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "ready", |e| *e == Event::Ready);
    let pid = session.pid();
    assert!(!process_gone(pid));
    let t = Instant::now();
    drop(session);
    assert!(t.elapsed() < Duration::from_millis(100), "drop must not block");
    wait_gone(pid, Duration::from_secs(3));
    let Event::Exited { status, error, .. } = wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. })) else { unreachable!() };
    assert_eq!(status.and_then(|s| s.code()), Some(0), "a clean exit after shutdown");
    assert_eq!(error, None);
}

#[test]
fn busy_child_is_killed_after_drop() {
    let tmp = TempDir::new().unwrap();
    let m = install_demo(tmp.path());
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    wait_for(&rx, "ready", |e| *e == Event::Ready);
    let pending = session.command(vec!["sleep".into(), "60000".into()], None, Source::Agent, Duration::from_secs(120));
    thread::sleep(Duration::from_millis(100)); // let it start sleeping
    let pid = session.pid();
    drop(session);
    wait_gone(pid, sg_plugin::host::SHUTDOWN_GRACE + Duration::from_secs(3));
    assert_eq!(pending.recv_timeout(WAIT).unwrap()["error"], "plugin_exited");
}

/// Runs the demo by hand (no Session) and returns the child after the handshake.
fn raw_demo(tmp: &Path) -> (std::process::Child, std::process::ChildStdin) {
    let mut child = Process::new(env!("CARGO_BIN_EXE_sg-plugin-demo")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    proto::write_message(&mut stdin, &HostMsg::Init(init(tmp, Value::Null)), &[]).unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let ready = proto::read_message(&mut out).unwrap().unwrap().decode::<PluginMsg>().unwrap();
    assert_eq!(ready, PluginMsg::Ready { protocol: proto::PROTOCOL });
    // Keep draining stdout so the plugin never blocks on a full pipe.
    thread::spawn(move || while let Ok(Some(_)) = proto::read_message(&mut out) {});
    (child, stdin)
}

fn wait_exit(child: &mut std::process::Child, within: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + within;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the plugin did not exit within {within:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn child_exits_when_its_stdin_closes() {
    let tmp = TempDir::new().unwrap();
    let (mut child, stdin) = raw_demo(tmp.path());
    drop(stdin);
    assert!(wait_exit(&mut child, Duration::from_secs(2)).success());
}

#[test]
fn busy_child_exits_when_its_stdin_closes() {
    let tmp = TempDir::new().unwrap();
    let (mut child, mut stdin) = raw_demo(tmp.path());
    let sleep = HostMsg::Command(proto::Command { id: 1, argv: vec!["sleep".into(), "60000".into()], ..Default::default() });
    proto::write_message(&mut stdin, &sleep, &[]).unwrap();
    stdin.flush().unwrap();
    thread::sleep(Duration::from_millis(100));
    drop(stdin);
    wait_exit(&mut child, sg_plugin::sdk::EOF_GRACE + Duration::from_secs(2));
}

#[test]
fn plugin_refuses_another_protocol() {
    let tmp = TempDir::new().unwrap();
    let mut child = Process::new(env!("CARGO_BIN_EXE_sg-plugin-demo")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    proto::write_message(&mut stdin, &HostMsg::Init(Init { protocol: 99, ..init(tmp.path(), Value::Null) }), &[]).unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let ready = proto::read_message(&mut out).unwrap().unwrap().decode::<PluginMsg>().unwrap();
    assert_eq!(ready, PluginMsg::Ready { protocol: proto::PROTOCOL });
    let status = wait_exit(&mut child, Duration::from_secs(3));
    assert_eq!(status.code(), Some(2));
}

#[test]
fn host_ends_a_session_with_another_protocol() {
    let tmp = TempDir::new().unwrap();
    // {"type":"ready","protocol":9} is 29 bytes.
    let m = install_script(tmp.path(), "old", "#!/bin/sh\nprintf '\\035\\000\\000\\000\\000\\000\\000\\000{\"type\":\"ready\",\"protocol\":9}'\nexec cat >/dev/null\n");
    let (session, rx) = start(&m, init(tmp.path(), Value::Null));
    let Event::Exited { error, .. } = wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. })) else { unreachable!() };
    assert!(error.as_deref().unwrap_or_default().contains("protocol mismatch"), "{error:?}");
    assert!(!session.is_running());
}

#[test]
fn host_ends_a_session_with_broken_framing() {
    let tmp = TempDir::new().unwrap();
    let m = install_script(tmp.path(), "noisy", "#!/bin/sh\necho 'hello, I am not a protocol message'\nexec cat >/dev/null\n");
    let (_session, rx) = start(&m, init(tmp.path(), Value::Null));
    let Event::Exited { error, .. } = wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. })) else { unreachable!() };
    assert!(error.as_deref().unwrap_or_default().contains("broken message stream"), "{error:?}");
}

#[test]
fn exited_is_prompt_even_if_a_grandchild_holds_stderr() {
    let tmp = TempDir::new().unwrap();
    // The script leaves a background sleeper holding stderr open, then exits.
    let m = install_script(tmp.path(), "leaky", "#!/bin/sh\nsleep 5 >/dev/null 2>&2 </dev/null &\necho bye >&2\nexit 5\n");
    let t = Instant::now();
    let (_session, rx) = start(&m, init(tmp.path(), Value::Null));
    let Event::Exited { status, .. } = wait_for(&rx, "exited", |e| matches!(e, Event::Exited { .. })) else { unreachable!() };
    assert_eq!(status.and_then(|s| s.code()), Some(5));
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}
