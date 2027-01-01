//! One window's producer socket: a thread that keeps `<relay>/ws/producer` open with the window's WorkOS access
//! token, and owns what is read from disk for it (the session transcripts), so neither the network nor the files
//! touch the UI thread.
//!
//! The window tells it what changed ([`ToProducer`]); it keeps the latest hello, tree and sessions and each
//! session's tail. The relay keeps none of it (remote/PROTOCOL.md): after a (re)connect only `hello` goes out;
//! the full state answers the relay's `sync`, a session's history its `open`, and the changes go out only while
//! the relay says viewers are there (`viewers`). Lite also decides the notifications (`alert`, super::alerts).
//! Reconnects back off up to 30 s; a ping every 20 s, and a socket silent for 60 s is dropped. A relay that
//! refuses the token is not a sign-out (only WorkOS can say that): it is retried.
//! Commands from the relay go to the window ([`super::Event::Cmd`]), whose answer comes back as a `cmdResult`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::net::{TcpStream, ToSocketAddrs as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest as _;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use super::alerts::{self, SessionAlert};
use super::auth::{self, TokenError};
use super::messages;
use super::resume::{self, Resumable};
use super::slash::{self, SlashCommand};
use super::tail::{self, Tail};
use super::tasks::{Kind, TaskState};
use super::uploads::Uploads;
use super::{ConnStatus, Event};
use crate::secrets::SecretBox;
use crate::terminal::SshTap;

const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A socket up this long counts as a good connection: the backoff starts over.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// After the relay said another socket replaced this one (close 4000).
const REPLACED_BACKOFF: Duration = Duration::from_secs(5 * 60);
/// The relay's close codes (remote/PROTOCOL.md).
const CLOSE_REPLACED: u16 = 4000;
const PING_EVERY: Duration = Duration::from_secs(20);
const SILENT_LIMIT: Duration = Duration::from_secs(60);
/// How long a read waits before the thread looks at the window's messages again.
const TICK: Duration = Duration::from_millis(250);
/// Shorter read wait while an interactive SSH terminal is open on a viewer, for low-latency typing echo.
const TICK_TERM: Duration = Duration::from_millis(15);
/// Largest raw byte batch per live `termData` frame.
const TERM_CHUNK_MAX: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// A session's slash commands are read again on a hook at most this often (and when its cwd changes).
const COMMANDS_EVERY: Duration = Duration::from_secs(60);
/// How often the sessions' transcripts are checked between hooks. Claude Code writes the prompt after its
/// `UserPromptSubmit` hook and the reply as it goes, while the next hook may be minutes away, and `/rename` runs none.
const POLL_EVERY: Duration = Duration::from_secs(1);
/// An alert goes this long after the change that raised it, if the session is still in that state (so the
/// transcript's last reply has been read, and a wait answered at once on the Mac says nothing).
const ALERT_DELAY: Duration = Duration::from_secs(2);

/// What the window tells its producer.
pub enum ToProducer {
    Hello(Value),
    Tree(Value),
    /// A session object (upsert), by id.
    Session(String, Value),
    Gone(String),
    Control(bool),
    MuteAll(bool),
    MuteWorkspace { workspace_id: String, muted: bool },
    /// Extra folders allowed for agent transcripts (Settings → Remote → Transcript folders).
    TranscriptDirs(Vec<String>),
    /// A hook came for a session: read what its transcript gained (the path already passed the gate).
    /// `settle`: it was a Stop that reported no background work left, so nothing of the session still runs.
    Transcript { session_id: String, agent: String, path: PathBuf, settle: bool },
    /// Attach an SSH pane's raw output tap and send its initial snapshot to `viewer_id`.
    TermAttach { pane_id: String, viewer_id: String, tap: Arc<SshTap>, cols: u16, rows: u16 },
    /// No viewer has `pane_id` open any more: detach its raw output tap.
    TermDetach { pane_id: String },
    /// A JPEG frame of a mirrored browser pane (`browserFrame`), forwarded while viewers are present.
    BrowserFrame(Value),
    CmdResult(Value),
}

pub struct Producer {
    /// Tells this producer's events from an earlier one's (crate::remote drops those).
    id: u64,
    env: String,
    url: String,
    dir: PathBuf,
    keys: Arc<SecretBox>,
    rx: Receiver<ToProducer>,
    events: UnboundedSender<Event>,
    hello: Option<Value>,
    tree: Option<Value>,
    /// Parents' and their subagents' (`<parent>/<agentId>`, with `parentId`) sessions, as last sent.
    sessions: BTreeMap<String, Value>,
    tails: HashMap<String, Tail>,
    /// Per session: the pane's name as the window last sent it, and whether it changed after the session's own
    /// title (so the newer of the two names it).
    pane_titles: HashMap<String, PaneTitle>,
    /// Per Claude session: its subagents streamed as sessions of their own.
    subagents: HashMap<String, Subagents>,
    /// Per announced session (not subagents) of an agent that has them: its slash commands, as last sent.
    commands: HashMap<String, Commands>,
    /// What the transcripts of the sessions' folders gave for their `resumable` lists.
    resume_cache: resume::Cache,
    /// Transcripts and slash commands are read only under this folder's agent homes (the user's home; a temp
    /// dir in tests).
    home: PathBuf,
    /// Cached canonicalized transcript roots for `home` + `extra_transcript_dirs`.
    agent_roots: Option<(PathBuf, Vec<PathBuf>)>,
    /// User-configured extra transcript folders from Settings → Remote.
    extra_transcript_dirs: Vec<String>,
    /// Attachments being uploaded (`cmd` `upload`), in the data dir.
    uploads: Uploads,
    /// The relay's last `viewers` count on this socket (0 until it says): changes go out only while it is above 0.
    viewers: u64,
    /// A socket is up: alerts are raised only then (dropped, not queued, while it is down).
    online: bool,
    /// Alerts raised and not yet due ([`ALERT_DELAY`]).
    alerts: Vec<PendingAlert>,
    /// Global notification mute (synced bidirectionally with the relay).
    mute_all: bool,
    /// Workspaces muted for this producer (synced bidirectionally with the relay).
    muted_workspaces: HashSet<String>,
    /// Returns true when the user interacted with SplitGrid Lite within [`crate::presence::ACTIVE_LITE_PUSH_GATE_SECS`],
    /// suppressing mobile push notifications (overridden in unit tests so mouse movement never flakes tests).
    lite_active: fn() -> bool,
    /// Live SSH pane taps currently streaming to viewers.
    term_subs: HashMap<String, Arc<SshTap>>,
    /// Channel carrying raw VT bytes directly from `ssh` tokio tasks to this producer thread.
    term_tx: std::sync::mpsc::Sender<(String, Vec<u8>)>,
    term_rx: Receiver<(String, Vec<u8>)>,
}

/// An alert waiting for its time, with what the session must still be then.
struct PendingAlert {
    session_id: String,
    alert: SessionAlert,
    state: Value,
    key: Option<Value>,
    due: Instant,
}

/// A session's pane name (the window's `title`) and whether it is newer than the agent's own title.
struct PaneTitle {
    title: Option<String>,
    wins: bool,
}

/// A session's slash commands (super::slash) and, for Claude Code, the sessions it can resume (super::resume):
/// when they were read, for which cwd, and from which transcript folder.
struct Commands {
    list: Vec<SlashCommand>,
    resumable: Option<Vec<Resumable>>,
    read_at: Instant,
    cwd: Option<String>,
    folder: Option<PathBuf>,
}

impl Commands {
    fn frame(&self, id: &str) -> Value {
        slash::frame(id, &self.list, self.resumable.as_deref())
    }

    fn is_empty(&self) -> bool {
        self.list.is_empty() && self.resumable.as_ref().is_none_or(Vec::is_empty)
    }
}

/// A Claude session's subagents (remote/PROTOCOL.md, "Subagent sessions"). Each `subagent` task in the
/// session's list whose transcript is found gets a tail and a session of its own; one whose task left the
/// list (pruned, or the transcript started over) is dropped.
#[derive(Default)]
struct Subagents {
    /// From the meta files read so far: the launching tool call's id → the agent's id.
    agents: HashMap<String, String>,
    /// Meta files already read (each is parsed once).
    metas: HashSet<OsString>,
    /// Task id → child session id, for the tasks whose transcript was found.
    linked: BTreeMap<String, String>,
    /// Child id → when Lite first saw it (its `startedAt` when the task has none).
    first_seen: HashMap<String, u64>,
    /// Finished child ids whose final transcript read after leaving `Running` already ran.
    settled: HashSet<String>,
}

/// A meta file bigger than this is not a subagent's meta.
const META_MAX: u64 = 64 * 1024;

/// Read the meta files of `dir` not read before: `agent-<agentId>.meta.json` with the launching `toolUseId`.
fn scan_metas(dir: &Path, subs: &mut Subagents) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        if subs.metas.contains(&name) {
            continue;
        }
        let Some(agent) = name.to_str().and_then(|n| n.strip_prefix("agent-")).and_then(|n| n.strip_suffix(".meta.json")).filter(|a| !a.is_empty())
        else {
            continue;
        };
        let agent = agent.to_owned();
        if e.metadata().is_ok_and(|m| !m.is_file() || m.len() > META_MAX) {
            subs.metas.insert(name);
            continue;
        }
        // Unreadable or half written: tried again on the next read.
        let Ok(meta) = std::fs::read(e.path()).map_err(|_| ()).and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|_| ())) else { continue };
        subs.metas.insert(name);
        if let Some(tool) = meta.get("toolUseId").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            subs.agents.insert(tool.to_owned(), agent);
        }
    }
}

enum Exit {
    /// The window let go of its producer.
    Stop,
    Lost(String),
    /// The relay closed with 4000: a newer socket of this window (another Lite on this data, a stale
    /// connection) took over. Not fought: retried only after a long wait.
    Replaced,
    SignedOut(String),
}

/// `ws(s)://host[/base]/ws/producer` from what the user typed (http(s) is taken as ws(s)); None if unusable.
pub fn producer_url(relay: &str) -> Option<String> {
    let relay = relay.trim().trim_end_matches('/');
    let (scheme, rest) = relay.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "ws" | "http" => "ws",
        "wss" | "https" => "wss",
        _ => return None,
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || rest.contains(['?', '#', ' ']) {
        return None;
    }
    Some(format!("{scheme}://{rest}/ws/producer"))
}

impl Producer {
    pub fn new(id: u64, env: String, url: String, dir: PathBuf, keys: Arc<SecretBox>, rx: Receiver<ToProducer>, events: UnboundedSender<Event>) -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        let (sessions, tails, subagents, commands) = (BTreeMap::new(), HashMap::new(), HashMap::new(), HashMap::new());
        let resume_cache = resume::Cache::default();
        let agent_roots = None;
        let uploads = Uploads::new(dir.clone());
        let (term_tx, term_rx) = std::sync::mpsc::channel();
        Producer {
            id,
            env,
            url,
            dir,
            keys,
            rx,
            events,
            hello: None,
            tree: None,
            sessions,
            tails,
            pane_titles: HashMap::new(),
            subagents,
            commands,
            resume_cache,
            home,
            agent_roots,
            extra_transcript_dirs: Vec::new(),
            uploads,
            viewers: 0,
            online: false,
            alerts: Vec::new(),
            mute_all: false,
            muted_workspaces: HashSet::new(),
            lite_active: crate::presence::lite_recently_active,
            term_subs: HashMap::new(),
            term_tx,
            term_rx,
        }
    }

    fn detach_all_terms(&mut self) {
        let _ = self.events.unbounded_send(Event::Browser { env: self.env.clone(), req: messages::BrowserReq::ResetAll });
        if self.term_subs.is_empty() {
            return;
        }
        for (_, tap) in self.term_subs.drain() {
            tap.detach();
        }
        while self.term_rx.try_recv().is_ok() {}
        let _ = self.events.unbounded_send(Event::Term { env: self.env.clone(), req: messages::TermReq::ResetAll });
    }

    fn allowed_transcript(&mut self, path: &Path) -> Option<PathBuf> {
        let stale = self.agent_roots.as_ref().is_none_or(|(h, _)| h != &self.home);
        if stale {
            self.agent_roots = Some((self.home.clone(), tail::agent_roots_with_extra(&self.home, &self.extra_transcript_dirs)));
        }
        let roots = &self.agent_roots.as_ref().expect("populated").1;
        if let Some(ok) = tail::allowed_transcript_in(path, roots) {
            return Some(ok);
        }
        // Refresh once on miss in case an agent config dir or symlink was created after startup.
        let refreshed = tail::agent_roots_with_extra(&self.home, &self.extra_transcript_dirs);
        let res = tail::allowed_transcript_in(path, &refreshed);
        self.agent_roots = Some((self.home.clone(), refreshed));
        res
    }

    fn status(&self, s: ConnStatus) {
        let _ = self.events.unbounded_send(Event::Status { env: self.env.clone(), producer: self.id, status: s });
    }

    pub fn run(mut self) {
        let mut backoff = Duration::from_secs(1);
        loop {
            // `hello` must be the socket's first frame: no socket before the window has said it.
            while self.hello.is_none() {
                match self.rx.recv() {
                    Ok(m) => {
                        self.apply(m);
                    }
                    Err(_) => return,
                }
            }
            let exit = match auth::access_token(&self.dir, &self.keys, &self.env) {
                Err(TokenError::Terminal(why)) => Exit::SignedOut(why),
                Err(TokenError::Transient(why)) => Exit::Lost(format!("sign-in: {why}")),
                Ok(token) => {
                    self.status(ConnStatus::Connecting);
                    match connect(&self.url, &token) {
                        Ok(ws) => {
                            self.status(ConnStatus::Connected);
                            let up = Instant::now();
                            let exit = self.connected(ws, token);
                            self.online = false;
                            self.alerts.clear();
                            self.detach_all_terms();
                            // The relay fails the uploads of a socket that went: their partial files go too.
                            self.uploads.abort_all();
                            // A relay that accepts and then closes at once must not be hammered.
                            if up.elapsed() >= STABLE_AFTER {
                                backoff = Duration::from_secs(1);
                            }
                            exit
                        }
                        Err(e) => Exit::Lost(e),
                    }
                }
            };
            match exit {
                Exit::Stop => return,
                Exit::SignedOut(why) => {
                    log::info!("[remote] env={}: signed out ({why})", self.env);
                    let _ = self.events.unbounded_send(Event::SignedOut { env: self.env.clone() });
                    self.status(ConnStatus::Off);
                    // Wait for the window to let go.
                    while self.rx.recv().is_ok() {}
                    return;
                }
                Exit::Replaced => {
                    log::info!("[remote] env={}: replaced by a newer connection; waiting before trying again", self.env);
                    self.status(ConnStatus::Retrying("replaced by another connection of this window".into()));
                    if !self.idle(REPLACED_BACKOFF) {
                        return;
                    }
                }
                Exit::Lost(why) => {
                    log::info!("[remote] env={}: {why}; retrying in {}s", self.env, backoff.as_secs());
                    self.status(ConnStatus::Retrying(why));
                    if !self.idle(backoff) {
                        return;
                    }
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
            }
        }
    }

    /// Wait `d` while disconnected, still following the window. False: the window let go.
    fn idle(&mut self, d: Duration) -> bool {
        let deadline = Instant::now() + d;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            match self.rx.recv_timeout(left) {
                Ok(m) => {
                    self.apply(m);
                }
                Err(RecvTimeoutError::Timeout) => return true,
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }

    /// Take in one message; the frames to send now.
    fn apply(&mut self, m: ToProducer) -> Vec<Value> {
        match m {
            ToProducer::Hello(h) => {
                self.hello = Some(h.clone());
                vec![h]
            }
            ToProducer::Tree(t) => {
                self.tree = Some(t.clone());
                vec![t]
            }
            ToProducer::Session(id, mut s) => {
                let pane = s.get("title").and_then(Value::as_str).map(str::to_owned);
                match self.pane_titles.get_mut(&id) {
                    // Renamed in the window: the pane's name now, over an earlier `/rename`.
                    Some(p) if p.title != pane => *p = PaneTitle { wins: pane.is_some(), title: pane },
                    Some(_) => {}
                    None => {
                        self.pane_titles.insert(id.clone(), PaneTitle { title: pane, wins: false });
                    }
                }
                self.with_title(&id, &mut s);
                self.with_tasks(&id, &mut s);
                self.raise_alert(&id, &s, Instant::now());
                let new = self.sessions.insert(id.clone(), s.clone()).is_none();
                let mut out = vec![messages::session_frame(s)];
                // Its slash commands right after it: read when it is new or its cwd changed.
                out.extend(self.refresh_commands(&id, false));
                // Its transcript was read before the session was announced: its items now, after it.
                if new && let Some(tail) = self.tails.get(&id) {
                    out.extend(messages::items_frames(&id, true, tail.backlog()));
                }
                // Its subagents after it (their copies of the pane, cwd, … may have changed).
                out.extend(self.refresh_children(&id));
                out
            }
            ToProducer::Gone(id) => {
                // Its subagents go first.
                let mut out = self.drop_children(&id);
                self.sessions.remove(&id);
                self.tails.remove(&id);
                self.pane_titles.remove(&id);
                self.commands.remove(&id);
                out.push(messages::gone(&id));
                out
            }
            ToProducer::Control(on) => {
                if let Some(h) = &mut self.hello {
                    h["control"] = on.into();
                }
                vec![messages::control(on)]
            }
            ToProducer::MuteAll(muted) => {
                self.mute_all = muted;
                vec![messages::mute_set_all(muted)]
            }
            ToProducer::MuteWorkspace { workspace_id, muted } => {
                if muted {
                    self.muted_workspaces.insert(workspace_id.clone());
                } else {
                    self.muted_workspaces.remove(&workspace_id);
                }
                vec![messages::mute_set_workspace(&workspace_id, muted)]
            }
            ToProducer::TranscriptDirs(dirs) => {
                self.extra_transcript_dirs = dirs;
                self.agent_roots = None;
                Vec::new()
            }
            ToProducer::Transcript { session_id, agent, path, settle } => {
                let id = session_id.clone();
                let mut out = self.read_transcript(session_id, agent, path, settle);
                out.extend(self.refresh_commands(&id, true));
                out
            }
            ToProducer::TermAttach { pane_id, viewer_id, tap, cols, rows } => {
                let snap = tap.attach(pane_id.clone(), self.term_tx.clone());
                self.term_subs.insert(pane_id.clone(), tap);
                vec![messages::term_data(&pane_id, Some(&viewer_id), true, Some(cols), Some(rows), &snap)]
            }
            ToProducer::TermDetach { pane_id } => {
                if let Some(tap) = self.term_subs.remove(&pane_id) {
                    tap.detach();
                }
                Vec::new()
            }
            ToProducer::BrowserFrame(v) => (self.viewers > 0).then_some(v).into_iter().collect(),
            ToProducer::CmdResult(v) => vec![v],
        }
    }

    /// The `commands` frame for an announced session when its list (or, for Claude Code, its `resumable` list)
    /// changed: read the first time, when its cwd or its transcript's folder changed, and (`hook`) on a hook once
    /// [`COMMANDS_EVERY`] has passed. Subagents and agents without slash commands (Codex) get none; an empty first
    /// list sends nothing.
    fn refresh_commands(&mut self, id: &str, hook: bool) -> Option<Value> {
        let s = self.sessions.get(id)?;
        if s.get("parentId").is_some() {
            return None;
        }
        let agent = s.get("agent").and_then(Value::as_str)?.to_owned();
        let cwd = s.get("cwd").and_then(Value::as_str).map(str::to_owned);
        let claude = agent == "claude";
        // The transcript read for its hooks (already past the path gate).
        let tail_folder = if claude { self.tails.get(id).and_then(|t| t.path().parent()).map(Path::to_path_buf) } else { None };
        let due = match self.commands.get(id) {
            None => true,
            Some(c) => c.cwd != cwd || (tail_folder.is_some() && c.folder != tail_folder) || (hook && c.read_at.elapsed() >= COMMANDS_EVERY),
        };
        if !due {
            return None;
        }
        let list = slash::for_session(&agent, &self.home, cwd.as_deref().map(Path::new))?;
        let (folder, resumable) = if claude {
            let folder = tail_folder.or_else(|| self.claude_folder(id, cwd.as_deref()));
            let resumable = folder.as_deref().map(|d| resume::scan(d, id, &mut self.resume_cache)).unwrap_or_default();
            (folder, Some(resumable))
        } else if agent == "antigravity" {
            let root = self.home.join(".gemini/antigravity-cli");
            (None, Some(cwd.as_deref().map(|c| resume::antigravity(&root, Path::new(c), id)).unwrap_or_default()))
        } else {
            (None, None)
        };
        let new = Commands { list, resumable, read_at: Instant::now(), cwd, folder };
        let frame = new.frame(id);
        let changed = match self.commands.get(id) {
            Some(old) => old.list != new.list || old.resumable != new.resumable,
            None => !new.is_empty(),
        };
        self.commands.insert(id.to_owned(), new);
        changed.then_some(frame)
    }

    /// A Claude session's transcript folder before a hook named its transcript: the folder holding
    /// `<id>.jsonl`, else the project folder of its cwd (`~/.claude/projects/<cwd with each other char as '-'>`)
    /// when there is one.
    fn claude_folder(&self, id: &str, cwd: Option<&str>) -> Option<PathBuf> {
        if let Some(path) = messages::find_transcript_with_extra("claude", id, &self.home, &self.extra_transcript_dirs) {
            return path.parent().map(Path::to_path_buf);
        }
        let slug: String = cwd.filter(|c| c.starts_with('/'))?.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let dir = self.home.join(".claude/projects").join(slug);
        dir.is_dir().then_some(dir)
    }

    /// The session's title: the newer of the one the user gave it (`/rename`) and its pane's name as the window
    /// sent it (the `/rename` when neither changed since Lite saw them), else the first prompt.
    fn with_title(&self, id: &str, s: &mut Value) {
        let Some(tail) = self.tails.get(id) else { return };
        // The model the transcript last named (Claude Code); the window's session object never has one.
        if let Some(m) = tail.model() {
            s["model"] = messages::model_label(m).into();
        }
        let p = self.pane_titles.get(id);
        let pane = p.and_then(|p| p.title.as_deref());
        let named = if p.is_some_and(|p| p.wins) { pane.or(tail.title()) } else { tail.title().or(pane) };
        if let Some(t) = named.or(tail.first_prompt()) {
            s["title"] = messages::title(t).into();
        }
    }

    /// The session's tasks (the window's session object never has them); a subagent streamed as a session of
    /// its own carries its id as `sessionId`.
    fn with_tasks(&self, id: &str, s: &mut Value) {
        let Some(o) = s.as_object_mut() else { return };
        match self.tails.get(id).and_then(|t| t.tasks().json()) {
            Some(mut tasks) => {
                if let (Some(subs), Some(list)) = (self.subagents.get(id), tasks.as_array_mut()) {
                    for t in list {
                        if let Some(child) = t.get("id").and_then(Value::as_str).and_then(|i| subs.linked.get(i)) {
                            t["sessionId"] = child.clone().into();
                        }
                    }
                }
                o.insert("tasks".into(), tasks)
            }
            None => o.remove("tasks"),
        };
    }

    /// Forget a session's subagents (tails, sessions, what was read of their folder): `gone` for each announced.
    fn drop_children(&mut self, id: &str) -> Vec<Value> {
        let Some(subs) = self.subagents.remove(id) else { return Vec::new() };
        subs.linked.values().filter_map(|child| self.forget_child(child)).collect()
    }

    fn forget_child(&mut self, child: &str) -> Option<Value> {
        self.tails.remove(child);
        self.sessions.remove(child).map(|_| messages::gone(child))
    }

    /// After a Claude session's transcript was read: drop the children whose task left its list, link its
    /// subagent tasks to their transcripts (`<transcript minus .jsonl>/subagents/agent-<agentId>.jsonl`, through
    /// the path gate) and read the children's. The `gone` frames, the new items of children already announced,
    /// and whether the set of children changed.
    fn read_children(&mut self, id: &str, parent_path: &Path) -> (Vec<Value>, Vec<Value>, bool) {
        let Some(tail) = self.tails.get(id) else { return Default::default() };
        let tasks: Vec<(String, TaskState)> = tail
            .tasks()
            .list()
            .iter()
            .filter(|t| t.kind == Kind::Subagent)
            .map(|t| (t.id.clone(), t.state))
            .collect();
        let mut subs = self.subagents.remove(id).unwrap_or_default();
        let (mut gone, mut changed) = (Vec::new(), false);
        let left: Vec<String> = subs.linked.keys().filter(|t| !tasks.iter().any(|(id, _)| id == *t)).cloned().collect();
        for task in left {
            if let Some(child) = subs.linked.remove(&task) {
                subs.first_seen.remove(&child);
                subs.settled.remove(&child);
                gone.extend(self.forget_child(&child));
                changed = true;
            }
        }
        let dir = parent_path.with_extension("").join("subagents");
        if tasks.iter().any(|(t, _)| !subs.linked.contains_key(t) && !subs.agents.contains_key(t)) {
            scan_metas(&dir, &mut subs);
        }
        for (task, _) in &tasks {
            if subs.linked.contains_key(task) {
                continue;
            }
            let Some(agent) = subs.agents.get(task) else { continue };
            // Not written yet: tried again on the next read.
            let Some(path) = self.allowed_transcript(&dir.join(format!("agent-{agent}.jsonl"))) else { continue };
            let child = format!("{id}/{agent}");
            subs.first_seen.entry(child.clone()).or_insert_with(now_ms);
            self.tails.insert(child.clone(), Tail::new(&child, "claude", path));
            subs.linked.insert(task.clone(), child);
            changed = true;
        }
        let mut items = Vec::new();
        for (task_id, child) in &subs.linked {
            let running = tasks.iter().find(|(t, _)| t == task_id).is_some_and(|(_, st)| *st == TaskState::Running);
            if running {
                subs.settled.remove(child);
            } else if !subs.settled.insert(child.clone()) {
                // Finished subagent already had its final read: skip reopening its file on every parent hook.
                continue;
            }
            let announced = self.sessions.contains_key(child);
            let Some(tail) = self.tails.get_mut(child) else { continue };
            match tail.read() {
                // Like the parent's: items only after the session; until then they wait in the backlog.
                Ok(Some((reset, new))) if announced => items.extend(messages::items_frames(child, reset, new)),
                Ok(_) => {}
                Err(e) => log::debug!("[remote] reading a subagent's transcript: {e}"),
            }
        }
        self.subagents.insert(id.to_owned(), subs);
        (gone, items, changed)
    }

    /// Each linked subagent's session, built from its parent's as last sent (nothing before the parent is
    /// announced): sent when new or changed, a new one with its backlog.
    fn refresh_children(&mut self, id: &str) -> Vec<Value> {
        let (Some(parent), Some(subs)) = (self.sessions.get(id), self.subagents.get(id)) else { return Vec::new() };
        let tasks = parent.get("tasks").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let mut changed = Vec::new();
        for (task_id, child) in &subs.linked {
            let Some(task) = tasks.iter().find(|t| t.get("id").and_then(Value::as_str) == Some(task_id)) else { continue };
            let first_seen = subs.first_seen.get(child).copied().unwrap_or_else(now_ms);
            let s = messages::child_session(parent, id, child, task, first_seen);
            let old = self.sessions.get(child);
            let same = old.is_some_and(|o| {
                let mut o = o.clone();
                if let Some(m) = o.as_object_mut() {
                    m.remove("updatedAt");
                }
                o == s
            });
            if !same {
                changed.push((child.clone(), s, old.is_none()));
            }
        }
        let mut out = Vec::new();
        for (child, mut s, new) in changed {
            s["updatedAt"] = now_ms().into();
            self.sessions.insert(child.clone(), s.clone());
            out.push(messages::session_frame(s));
            if new && let Some(tail) = self.tails.get(&child) {
                out.extend(messages::items_frames(&child, true, tail.backlog()));
            }
        }
        out
    }

    fn read_transcript(&mut self, id: String, agent: String, path: PathBuf, settle: bool) -> Vec<Value> {
        // The path came from a hook (no token) and what is read leaves the machine.
        let Some(path) = self.allowed_transcript(&path) else {
            log::warn!(
                "[remote] not reading transcript outside allowed folders: {} (agent={agent}, id={id}) — add its folder in Settings → Remote → Transcript folders",
                path.display()
            );
            return Vec::new();
        };
        self.read_allowed(id, agent, path, settle)
    }

    /// Reads the transcripts of the sessions that grew since the last read (their paths are past the gate: a tail
    /// exists only for an allowed path): a working one's replies, an idle one's `/rename` (which runs no hook), and
    /// Antigravity's title when its annotations file changed.
    fn poll_sessions(&mut self) -> Vec<Value> {
        let due: Vec<(String, String, PathBuf)> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.get("parentId").is_none())
            .filter_map(|(id, _)| {
                self.tails.get(id).filter(|t| t.grew() || t.note_stale()).map(|t| (id.clone(), t.agent().to_owned(), t.path().to_path_buf()))
            })
            .collect();
        due.into_iter().flat_map(|(id, agent, path)| self.read_allowed(id, agent, path, false)).collect()
    }

    /// [`Self::read_transcript`] past the path gate.
    fn read_allowed(&mut self, id: String, agent: String, path: PathBuf, settle: bool) -> Vec<Value> {
        let mut gone = Vec::new();
        if self.tails.get(&id).is_none_or(|t| t.path() != path) {
            // Another transcript: its subagents are in another folder.
            gone = self.drop_children(&id);
            self.tails.insert(id.clone(), Tail::new(&id, &agent, path.clone()));
        }
        let cwd = self.sessions.get(&id).and_then(|s| s.get("cwd")).and_then(Value::as_str).map(PathBuf::from);
        let tail = self.tails.get_mut(&id).expect("present");
        tail.set_media(self.home.clone(), cwd);
        let had_title = (tail.title().map(str::to_owned), tail.first_prompt().is_some(), tail.model().map(str::to_owned));
        let announced = self.sessions.contains_key(&id);
        let mut out = match tail.read() {
            // Items only follow their session; until then they wait in the backlog.
            Ok(Some((reset, items))) if announced => messages::items_frames(&id, reset, items),
            Ok(Some(_)) => Vec::new(),
            Ok(None) => Vec::new(),
            Err(e) => {
                log::debug!("[remote] reading a transcript: {e}");
                Vec::new()
            }
        };
        let tail = self.tails.get_mut(&id).expect("present");
        // Antigravity's `/rename` is kept beside the transcript.
        tail.read_note();
        // After the read: what the transcript says ended first, then whatever the Stop says is left.
        if settle {
            tail.tasks_mut().settle(now_ms());
        }
        let tasks_changed = tail.tasks_mut().take_changed();
        let has_title = (tail.title().map(str::to_owned), tail.first_prompt().is_some(), tail.model().map(str::to_owned));
        // Subagents are read whenever their parent is (their hooks carry its session id).
        let (more_gone, child_items, children_changed) = if agent == "claude" { self.read_children(&id, &path) } else { Default::default() };
        gone.extend(more_gone);
        // A title or model just learnt, or the tasks or the subagents streamed changed: the session again, with them.
        // Renamed by the agent: its title now, over the pane's name.
        if had_title.0 != has_title.0
            && has_title.0.is_some()
            && let Some(p) = self.pane_titles.get_mut(&id)
        {
            p.wins = false;
        }
        if let Some(mut s) = self.sessions.get(&id).cloned() {
            let new_title = had_title != has_title;
            if new_title || tasks_changed || children_changed {
                self.with_title(&id, &mut s);
                self.with_tasks(&id, &mut s);
                self.sessions.insert(id.clone(), s.clone());
                out.insert(0, messages::session_frame(s));
            }
        }
        out.extend(gone);
        out.extend(self.refresh_children(&id));
        out.extend(child_items);
        out
    }

    /// The answer to the relay's `sync`: the tree (an empty one before the window sent any: the phone tells its own
    /// answer by a tree before `synced`), the sessions (subagents after the parents), their slash
    /// commands, then `synced`. No items (a viewer asks for a session's with `open`).
    fn sync_frames(&self) -> Vec<Value> {
        let mut out = vec![self.tree.clone().unwrap_or_else(|| json!({ "t": "tree", "workspaces": [] }))];
        let (children, parents): (Vec<&Value>, Vec<&Value>) = self.sessions.values().partition(|s| s.get("parentId").is_some());
        out.extend(parents.into_iter().chain(children).cloned().map(messages::session_frame));
        let mut commands: Vec<(&String, &Commands)> = self.commands.iter().filter(|(id, c)| !c.is_empty() && self.sessions.contains_key(*id)).collect();
        commands.sort_by_key(|(id, _)| *id);
        out.extend(commands.into_iter().map(|(id, c)| c.frame(id)));
        out.push(json!({ "t": "synced" }));
        out
    }

    /// The answer to the relay's `open` `id`: the session's last items (a subagent's too) in `backlog` frames; one
    /// empty frame for a session it doesn't know (one not announced, even if its transcript was read).
    fn backlog_frames(&self, id: &str, session_id: &str) -> Vec<Value> {
        let items = self.tails.get(session_id).filter(|_| self.sessions.contains_key(session_id)).map(Tail::backlog).unwrap_or_default();
        messages::backlog_frames(id, session_id, items)
    }

    /// Whether a frame of [`Self::apply`] or [`Self::poll_sessions`] goes out now: the state's changes only while
    /// viewers are there (a viewer that comes gets it all with the next `sync`); the rest always.
    fn passes(&self, frame: &Value) -> bool {
        match frame.get("t").and_then(Value::as_str) {
            Some("tree" | "session" | "gone" | "commands" | "items") => self.viewers > 0,
            _ => true,
        }
    }

    /// A session upserted by the window (`next`, before it replaces what is kept): an alert to send in
    /// [`ALERT_DELAY`] if the change means one (super::alerts), the session isn't watched and a socket is up.
    fn raise_alert(&mut self, id: &str, next: &Value, now: Instant) {
        if !self.online || next.get("watched").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(alert) = alerts::session_alert(self.sessions.get(id), next) else { return };
        let (state, key) = (next.get("state").cloned().unwrap_or(Value::Null), alerts::pending_key(next).cloned());
        self.alerts.push(PendingAlert { session_id: id.to_owned(), alert, state, key, due: now + ALERT_DELAY });
    }

    /// The `alert` frames due at `now`: each only if its session is still in the state that raised it, with the
    /// same pending, not watched (the person answered meanwhile, or is looking at it), and the user is not
    /// actively using SplitGrid Lite (last interaction < 15 s ago).
    fn due_alerts(&mut self, now: Instant) -> Vec<Value> {
        if self.alerts.is_empty() {
            return Vec::new();
        }
        let (due, later): (Vec<PendingAlert>, Vec<PendingAlert>) = std::mem::take(&mut self.alerts).into_iter().partition(|a| a.due <= now);
        self.alerts = later;
        if self.mute_all || (self.lite_active)() {
            return Vec::new();
        }
        let window = self.hello.as_ref().and_then(|h| h.get("envName")).and_then(Value::as_str).unwrap_or("");
        let mut out = Vec::new();
        for a in due {
            let Some(s) = self.sessions.get(&a.session_id) else { continue };
            let watched = s.get("watched").and_then(Value::as_bool) == Some(true);
            if watched || s.get("state").unwrap_or(&Value::Null) != &a.state || alerts::pending_key(s) != a.key.as_ref() {
                continue;
            }
            let workspace_id = s.get("workspaceId").and_then(Value::as_str).unwrap_or("");
            if !workspace_id.is_empty() && self.muted_workspaces.contains(workspace_id) {
                continue;
            }
            let workspace = self
                .tree
                .as_ref()
                .and_then(|t| t.get("workspaces"))
                .and_then(Value::as_array)
                .and_then(|ws| ws.iter().find(|w| w.get("id").and_then(Value::as_str) == Some(workspace_id)))
                .and_then(|w| w.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let last_text = self.tails.get(&a.session_id).and_then(Tail::last_assistant_text).unwrap_or("");
            let text = alerts::alert_text(&a.alert, &alerts::Context { window_name: window, workspace_name: workspace, session: s, last_text });
            out.push(alerts::frame(&a.session_id, workspace_id, &a.alert, text));
        }
        out
    }

    fn connected(&mut self, mut ws: WebSocket<MaybeTlsStream<TcpStream>>, mut token: String) -> Exit {
        // Let go while connecting (a newer producer may have this window's socket already): send nothing.
        loop {
            match self.rx.try_recv() {
                Ok(m) => {
                    self.apply(m);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _ = ws.close(None);
                    let _ = ws.flush();
                    return Exit::Stop;
                }
            }
        }
        // Only hello: the rest when the relay asks (`sync`, `open`) and while it says viewers are there.
        self.viewers = 0;
        self.alerts.clear();
        if let Some(h) = &self.hello
            && let Err(e) = ws.send(Message::text(h.to_string()))
        {
            return Exit::Lost(format!("send: {e}"));
        }
        self.online = true;
        let (mut last_ping, mut last_heard) = (Instant::now(), Instant::now());
        let mut next_refresh_try = Instant::now();
        let mut last_poll = Instant::now();
        let mut fast_tick = false;
        loop {
            // The window's news.
            loop {
                match self.rx.try_recv() {
                    Ok(m) => {
                        let frames = self.apply(m);
                        for frame in frames.into_iter().filter(|f| self.passes(f)) {
                            if let Err(e) = ws.send(Message::text(frame.to_string())) {
                                return Exit::Lost(format!("send: {e}"));
                            }
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = ws.close(None);
                        let _ = ws.flush();
                        return Exit::Stop;
                    }
                }
            }
            // Live SSH terminal bytes (coalesced per pane up to TERM_CHUNK_MAX).
            for frame in self.drain_term_data() {
                if let Err(e) = ws.send(Message::text(frame.to_string())) {
                    return Exit::Lost(format!("send: {e}"));
                }
            }
            let want_fast = !self.term_subs.is_empty();
            if want_fast != fast_tick {
                fast_tick = want_fast;
                if let Some(t) = tcp_of(ws.get_ref()) {
                    let _ = t.set_read_timeout(Some(if fast_tick { TICK_TERM } else { TICK }));
                }
            }
            // The relay's (waits up to TICK).
            match ws.read() {
                Ok(Message::Text(t)) => {
                    last_heard = Instant::now();
                    // Answered in full before the next frame is read (a `sync` in one go).
                    for frame in self.incoming(t.as_str()) {
                        if let Err(e) = ws.send(Message::text(frame.to_string())) {
                            return Exit::Lost(format!("send: {e}"));
                        }
                    }
                }
                Ok(Message::Close(Some(f))) if u16::from(f.code) == CLOSE_REPLACED => return Exit::Replaced,
                Ok(Message::Close(f)) => return Exit::Lost(format!("closed by the relay{}", f.map(|f| format!(": {} {}", f.code, f.reason)).unwrap_or_default())),
                Ok(_) => last_heard = Instant::now(),
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => return Exit::Lost(format!("read: {e}")),
            }
            if last_poll.elapsed() >= POLL_EVERY {
                last_poll = Instant::now();
                let frames = self.poll_sessions();
                for frame in frames.into_iter().filter(|f| self.passes(f)) {
                    if let Err(e) = ws.send(Message::text(frame.to_string())) {
                        return Exit::Lost(format!("send: {e}"));
                    }
                }
            }
            let now = Instant::now();
            if self.alerts.iter().any(|a| a.due <= now) {
                // Flush any freshly appended final assistant reply from disk before composing the alert body.
                let frames = self.poll_sessions();
                for frame in frames.into_iter().filter(|f| self.passes(f)) {
                    if let Err(e) = ws.send(Message::text(frame.to_string())) {
                        return Exit::Lost(format!("send: {e}"));
                    }
                }
            }
            for frame in self.due_alerts(now) {
                if let Err(e) = ws.send(Message::text(frame.to_string())) {
                    return Exit::Lost(format!("send: {e}"));
                }
            }
            self.uploads.expire(now);
            if now.duration_since(last_heard) > SILENT_LIMIT {
                return Exit::Lost("the relay went silent".into());
            }
            if now.duration_since(last_ping) > PING_EVERY {
                last_ping = now;
                if let Err(e) = ws.send(Message::Ping(Vec::new().into())) {
                    return Exit::Lost(format!("ping: {e}"));
                }
            }
            // Keep the sign-in fresh: the refresh token rotates, and an access token is short-lived.
            if now >= next_refresh_try && auth::needs_refresh(&token, unix_secs()) {
                match auth::access_token(&self.dir, &self.keys, &self.env) {
                    Ok(t) => token = t,
                    Err(TokenError::Terminal(why)) => {
                        let _ = ws.close(None);
                        let _ = ws.flush();
                        return Exit::SignedOut(why);
                    }
                    Err(TokenError::Transient(why)) => {
                        log::info!("[remote] env={}: refresh failed ({why}), retrying", self.env);
                        next_refresh_try = now + Duration::from_secs(30);
                    }
                }
            }
            match ws.flush() {
                Ok(()) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => return Exit::Lost(format!("flush: {e}")),
            }
        }
    }

    /// A frame from the relay; what to send back. `viewers`: how many viewers the room has now; `sync`: the full
    /// state; `open`: a session's backlog; `cmd`: to the window (its answer comes later), or answered here (a file
    /// or upload chunk, a bad or read-only command).
    fn incoming(&mut self, text: &str) -> Vec<Value> {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return Vec::new() };
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        match s("t") {
            Some("viewers") => {
                self.viewers = v.get("count").and_then(Value::as_u64).unwrap_or(0);
                Vec::new()
            }
            Some("mutes") => {
                let Some(all) = v.get("all").and_then(Value::as_bool) else { return Vec::new() };
                let own_pid = self.hello.as_ref().and_then(|h| h.get("producerId")).and_then(Value::as_str);
                let mut muted_workspaces = HashSet::new();
                if let (Some(pid), Some(list)) = (own_pid, v.get("workspaces").and_then(Value::as_array)) {
                    for entry in list {
                        if entry.get("producerId").and_then(Value::as_str) == Some(pid)
                            && let Some(ws_id) = entry.get("workspaceId").and_then(Value::as_str).filter(|w| !w.is_empty())
                        {
                            muted_workspaces.insert(ws_id.to_owned());
                        }
                    }
                }
                self.mute_all = all;
                self.muted_workspaces = muted_workspaces.clone();
                let _ = self.events.unbounded_send(Event::Mutes { env: self.env.clone(), producer: self.id, all, muted_workspaces });
                Vec::new()
            }
            Some("sync") => self.sync_frames(),
            Some("open") => match (s("id"), s("sessionId")) {
                (Some(id), Some(sid)) => self.backlog_frames(id, sid),
                _ => Vec::new(),
            },
            Some("cmd") => self.cmd(&v).into_iter().collect(),
            Some("termOpen") => {
                if let (Some(viewer_id), Some(pane_id)) = (s("viewerId"), s("paneId")) {
                    let cols = v.get("cols").and_then(Value::as_u64).filter(|c| (10..=500).contains(c)).map(|c| c as u16);
                    let rows = v.get("rows").and_then(Value::as_u64).filter(|r| (4..=200).contains(r)).map(|r| r as u16);
                    let _ = self.events.unbounded_send(Event::Term {
                        env: self.env.clone(),
                        req: messages::TermReq::Open { viewer_id: viewer_id.to_owned(), pane_id: pane_id.to_owned(), cols, rows },
                    });
                }
                Vec::new()
            }
            Some("termClose") => {
                if let (Some(viewer_id), Some(pane_id)) = (s("viewerId"), s("paneId")) {
                    let _ = self.events.unbounded_send(Event::Term {
                        env: self.env.clone(),
                        req: messages::TermReq::Close { viewer_id: viewer_id.to_owned(), pane_id: pane_id.to_owned() },
                    });
                }
                Vec::new()
            }
            Some("termInput") => {
                use base64::Engine as _;
                if let (Some(pane_id), Some(data)) = (s("paneId"), s("data"))
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
                    && !bytes.is_empty()
                    && bytes.len() <= 16 * 1024
                {
                    let _ = self.events.unbounded_send(Event::Term {
                        env: self.env.clone(),
                        req: messages::TermReq::Input { pane_id: pane_id.to_owned(), bytes },
                    });
                }
                Vec::new()
            }
            Some("termResize") => {
                if let (Some(viewer_id), Some(pane_id)) = (s("viewerId"), s("paneId"))
                    && let (Some(cols), Some(rows)) = (v.get("cols").and_then(Value::as_u64), v.get("rows").and_then(Value::as_u64))
                    && ((cols == 0 && rows == 0) || ((10..=500).contains(&cols) && (4..=200).contains(&rows)))
                {
                    let _ = self.events.unbounded_send(Event::Term {
                        env: self.env.clone(),
                        req: messages::TermReq::Resize { viewer_id: viewer_id.to_owned(), pane_id: pane_id.to_owned(), cols: cols as u16, rows: rows as u16 },
                    });
                }
                Vec::new()
            }
            Some("browserOpen") => {
                if let (Some(viewer_id), Some(pane_id)) = (s("viewerId"), s("paneId")) {
                    let max_width = v.get("maxWidth").and_then(Value::as_u64).filter(|w| (240..=2048).contains(w)).map(|w| w as u32);
                    let _ = self.events.unbounded_send(Event::Browser {
                        env: self.env.clone(),
                        req: messages::BrowserReq::Open { viewer_id: viewer_id.to_owned(), pane_id: pane_id.to_owned(), max_width },
                    });
                }
                Vec::new()
            }
            Some("browserClose") => {
                if let (Some(viewer_id), Some(pane_id)) = (s("viewerId"), s("paneId")) {
                    let _ = self.events.unbounded_send(Event::Browser {
                        env: self.env.clone(),
                        req: messages::BrowserReq::Close { viewer_id: viewer_id.to_owned(), pane_id: pane_id.to_owned() },
                    });
                }
                Vec::new()
            }
            Some("browserAction") => {
                if let (Some(pane_id), Some(act)) = (s("paneId"), v.get("action"))
                    && let Some(action) = parse_browser_action(act)
                {
                    let _ = self.events.unbounded_send(Event::Browser {
                        env: self.env.clone(),
                        req: messages::BrowserReq::Action { pane_id: pane_id.to_owned(), action },
                    });
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Coalesce pending raw SSH bytes per pane into `termData` frames (capped at [`TERM_CHUNK_MAX`] raw bytes).
    fn drain_term_data(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        let mut cur: Option<(String, Vec<u8>)> = None;
        let mut drained = 0usize;
        while drained < 256 {
            let Ok((pane_id, bytes)) = self.term_rx.try_recv() else { break };
            drained += 1;
            if !self.term_subs.contains_key(&pane_id) || bytes.is_empty() {
                continue;
            }
            match &mut cur {
                Some((p, buf)) if *p == pane_id && buf.len() + bytes.len() <= TERM_CHUNK_MAX => {
                    buf.extend_from_slice(&bytes);
                }
                Some((p, buf)) => {
                    out.push(messages::term_data(p, None, false, None, None, buf));
                    cur = Some((pane_id, bytes));
                }
                None => cur = Some((pane_id, bytes)),
            }
        }
        if let Some((p, buf)) = cur {
            out.push(messages::term_data(&p, None, false, None, None, &buf));
        }
        out
    }

    /// A `cmd`: its `cmdResult` when it is answered here.
    fn cmd(&mut self, v: &Value) -> Option<Value> {
        let id = v.get("id").and_then(Value::as_str).filter(|i| !i.is_empty());
        match v.get("action").and_then(Value::as_str) {
            // A chunk of a media file: read here, off the UI thread, past this window's gate.
            Some("file") => return Some(messages::cmd_result_data(id?, self.file_chunk(v))),
            // A chunk of an attachment: written here too.
            Some("upload") => return Some(messages::cmd_result_data(id?, self.upload_chunk(v, Instant::now()))),
            _ => {}
        }
        // A subagent's session is read only (the window never published it, so it would say so too).
        let sid = v.get("sessionId").and_then(Value::as_str).unwrap_or("");
        if self.sessions.get(sid).is_some_and(|s| s.get("parentId").is_some()) {
            return Some(messages::cmd_result(id?, Err("unknown_session")));
        }
        match messages::parse_cmd(v) {
            Ok(cmd) => {
                let _ = self.events.unbounded_send(Event::Cmd { env: self.env.clone(), cmd });
                None
            }
            Err((Some(id), why)) => Some(messages::cmd_result(&id, Err(why))),
            Err((None, _)) => None,
        }
    }
}

fn parse_browser_action(v: &Value) -> Option<messages::BrowserAction> {
    let kind = v.get("kind").and_then(Value::as_str)?;
    let num = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| n.is_finite());
    match kind {
        "click" => {
            let (x, y) = (num("x")?, num("y")?);
            ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some(messages::BrowserAction::Click { x, y })
        }
        "scroll" => {
            let (x, y, dx, dy) = (num("x")?, num("y")?, num("dx")?, num("dy")?);
            ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) && dx.abs() <= 10_000.0 && dy.abs() <= 10_000.0)
                .then_some(messages::BrowserAction::Scroll { x, y, dx, dy })
        }
        "type" => {
            let text = v.get("text").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 4096)?;
            Some(messages::BrowserAction::Type { text: text.to_owned() })
        }
        "key" => {
            let key = v.get("key").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 64)?;
            Some(messages::BrowserAction::Key { key: key.to_owned() })
        }
        "navigate" => {
            let url = v.get("url").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 4096)?;
            Some(messages::BrowserAction::Navigate { url: url.to_owned() })
        }
        "back" => Some(messages::BrowserAction::Back),
        "forward" => Some(messages::BrowserAction::Forward),
        "reload" => Some(messages::BrowserAction::Reload),
        _ => None,
    }
}

impl Producer {
    /// `cmd` `file`: a chunk of a file an item of a published main session listed, while the window lets the phone
    /// open files (its hello says `files`); or, while it takes attachments (`uploads`), of one of the session's own.
    fn file_chunk(&self, v: &Value) -> Result<Value, &'static str> {
        let hello = |k: &str| self.hello.as_ref().and_then(|h| h.get(k)).and_then(Value::as_bool) == Some(true);
        let (files, uploads) = (hello("files"), hello("uploads"));
        if !files && !uploads {
            return Err("files_disabled");
        }
        let sid = v.get("sessionId").and_then(Value::as_str).unwrap_or("");
        let published = self.sessions.get(sid).is_some_and(|s| s.get("parentId").is_none());
        let tail = self.tails.get(sid).filter(|_| published).ok_or("unknown_session")?;
        let path = v.get("path").and_then(Value::as_str).ok_or("bad_command")?;
        let offset = v.get("offset").and_then(Value::as_u64).ok_or("bad_command")?;
        if files {
            return super::media::read_chunk(path, offset, tail.files());
        }
        let own = self.uploads.own_file(sid, path).ok_or("files_disabled")?;
        super::media::read_chunk(path, offset, &HashSet::from([own]))
    }

    /// `cmd` `upload`: a chunk of an attachment for a published main session, while the window allows control
    /// (remote/PROTOCOL.md, "Attachments"). Any error ends the upload and deletes its partial file.
    fn upload_chunk(&mut self, v: &Value, now: Instant) -> Result<Value, &'static str> {
        let result = self.upload_checked(v, now);
        if result.is_err()
            && let Some(upload_id) = v.get("uploadId").and_then(Value::as_str)
        {
            self.uploads.abort(upload_id);
        }
        result
    }

    fn upload_checked(&mut self, v: &Value, now: Instant) -> Result<Value, &'static str> {
        let hello = |k: &str| self.hello.as_ref().and_then(|h| h.get(k)).and_then(Value::as_bool) == Some(true);
        if !hello("control") {
            return Err("control_off");
        }
        if !hello("uploads") {
            return Err("uploads_disabled");
        }
        let sid = v.get("sessionId").and_then(Value::as_str).unwrap_or("");
        if !self.sessions.get(sid).is_some_and(|s| s.get("parentId").is_none()) {
            return Err("unknown_session");
        }
        let up = messages::parse_upload(v)?;
        self.uploads.chunk(sid, up, now)
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn unix_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn tcp_of(s: &MaybeTlsStream<TcpStream>) -> Option<&TcpStream> {
    match s {
        MaybeTlsStream::Plain(t) => Some(t),
        MaybeTlsStream::Rustls(t) => Some(t.get_ref()),
        _ => None,
    }
}

/// Open the producer socket with the bearer token. Err: why, for the status line (never the token).
pub fn connect(url: &str, token: &str) -> Result<WebSocket<MaybeTlsStream<TcpStream>>, String> {
    let mut req = url.into_client_request().map_err(|e| format!("bad relay address: {e}"))?;
    let auth = format!("Bearer {token}").parse().map_err(|_| "unusable token".to_owned())?;
    req.headers_mut().insert("Authorization", auth);
    let uri = req.uri().clone();
    let host = uri.host().ok_or("bad relay address")?.trim_matches(['[', ']']).to_owned();
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.next().ok_or(format!("{host}: no address"))?;
    let tcp = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| format!("{host}:{port}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).map_err(|e| e.to_string())?;
    tcp.set_write_timeout(Some(WRITE_TIMEOUT)).map_err(|e| e.to_string())?;
    let (ws, _) = tungstenite::client_tls_with_config(req, tcp, None, None).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(resp)) => format!("the relay refused: HTTP {}", resp.status().as_u16()),
        tungstenite::HandshakeError::Failure(e) => e.to_string(),
        tungstenite::HandshakeError::Interrupted(_) => "handshake timed out".to_owned(),
    })?;
    if let Some(t) = tcp_of(ws.get_ref()) {
        t.set_read_timeout(Some(TICK)).map_err(|e| e.to_string())?;
    }
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;

    #[test]
    fn relay_addresses() {
        assert_eq!(producer_url("wss://relay.example.com/").as_deref(), Some("wss://relay.example.com/ws/producer"));
        assert_eq!(producer_url("https://relay.example.com/sg").as_deref(), Some("wss://relay.example.com/sg/ws/producer"));
        assert_eq!(producer_url("http://127.0.0.1:3000").as_deref(), Some("ws://127.0.0.1:3000/ws/producer"));
        assert_eq!(producer_url(""), None);
        assert_eq!(producer_url("relay.example.com"), None);
        assert_eq!(producer_url("ftp://x"), None);
        assert_eq!(producer_url("wss://"), None);
    }

    /// The title: `/rename`'s, else the pane's name from the window, else the first prompt; a later `/rename`
    /// sends the session again.
    #[test]
    fn title_is_the_renamed_one_then_the_panes_then_the_first_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let path = dir.path().join("s1.jsonl");
        let line = |v: Value| v.to_string() + "\n";
        std::fs::write(&path, line(json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix the loop" } }))
            + &line(json!({ "type": "ai-title", "aiTitle": "Generated" }))).unwrap();
        let mut tail = Tail::new("s1", "claude", path.clone());
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        let session = |p: &mut Producer, v: Value| p.apply(ToProducer::Session("s1".into(), v))[0]["session"]["title"].clone();
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "working" })), "Fix the loop", "no pane name: the first prompt");
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "working", "title": "API pane" })), "API pane", "the pane's name");

        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, line(json!({ "type": "custom-title", "customTitle": "Reconnect" })).as_bytes()).unwrap();
        let frames = p.read_allowed("s1".into(), "claude".into(), path, false);
        assert_eq!(frames[0]["session"]["title"], "Reconnect", "a /rename is sent at once");
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "done", "title": "API pane" })), "Reconnect", "and wins over the pane");
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "done", "title": "Renamed pane" })), "Renamed pane", "until the pane is renamed");
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "working", "title": "Renamed pane" })), "Renamed pane", "which stays");

        std::io::Write::write_all(&mut f, line(json!({ "type": "custom-title", "customTitle": "Again" })).as_bytes()).unwrap();
        assert_eq!(p.poll_sessions()[0]["session"]["title"], "Again", "a later /rename wins again, read without a hook");
        assert_eq!(session(&mut p, json!({ "id": "s1", "state": "done", "title": "Renamed pane" })), "Again");
    }

    /// Antigravity's `/rename` is in `annotations/<conversation>.pbtxt`, read when that file changes.
    #[test]
    fn antigravity_title_comes_from_its_annotations() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let root = dir.path().join("agy");
        let logs = root.join("brain/c1/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::create_dir_all(root.join("annotations")).unwrap();
        let path = logs.join("transcript.jsonl");
        std::fs::write(&path, "").unwrap();
        let mut tail = Tail::new("c1", "antigravity", path.clone());
        tail.read().unwrap();
        p.tails.insert("c1".into(), tail);
        p.apply(ToProducer::Session("c1".into(), json!({ "id": "c1", "state": "ready", "title": "agy pane" })));
        assert!(p.poll_sessions().is_empty(), "no annotations yet");

        std::fs::write(root.join("annotations/c1.pbtxt"), "title:\"train_model\" last_user_view_time:{seconds:1}\n").unwrap();
        assert_eq!(p.poll_sessions()[0]["session"]["title"], "train_model");
        assert!(p.poll_sessions().is_empty(), "read once");
    }

    /// The session carries the model its transcript last named, and is sent again when `/model` changes it.
    #[test]
    fn the_session_carries_its_model() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let path = dir.path().join("s1.jsonl");
        let line = |v: Value| v.to_string() + "\n";
        std::fs::write(&path, line(json!({ "type": "assistant", "uuid": "a1", "message": { "model": "claude-opus-5-5", "content": "Hi" } }))).unwrap();
        let mut tail = Tail::new("s1", "claude", path.clone());
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done" })));
        assert_eq!(frames[0]["session"]["model"], "Opus 5.5");

        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        let out = "<local-command-stdout>Set model to `Sonnet 5.5` and saved as your default for new sessions</local-command-stdout>";
        std::io::Write::write_all(&mut f, line(json!({ "type": "user", "uuid": "u2", "message": { "content": out } })).as_bytes()).unwrap();
        let frames = p.read_allowed("s1".into(), "claude".into(), path, false);
        assert_eq!((frames[0]["t"].as_str(), frames[0]["session"]["model"].as_str()), (Some("session"), Some("Sonnet 5.5")), "sent at once");
    }

    #[test]
    fn files_named_in_a_session_are_served_while_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        p.home = dir.path().join("home");
        let cwd = dir.path().join("proj");
        std::fs::create_dir_all(cwd.join("out")).unwrap();
        std::fs::write(cwd.join("out/plot.png"), b"PNG!").unwrap();
        std::fs::write(cwd.join("out/other.png"), b"nope").unwrap();
        let path = dir.path().join("s1.jsonl");
        let text = "Done: `out/plot.png`";
        std::fs::write(&path, json!({ "type": "assistant", "uuid": "a1", "message": { "content": text } }).to_string() + "\n").unwrap();
        let mut hello = messages::hello("d", "Mac", "env-a", "Work", false, &[]);
        p.apply(ToProducer::Hello(hello.clone()));
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done", "cwd": cwd.to_string_lossy() })));
        let frames = p.read_allowed("s1".into(), "claude".into(), path, false);
        let items = frames.iter().find(|f| f["t"] == "items").expect("items");
        let listed = items["items"][0]["files"][0]["path"].as_str().expect("the file is listed").to_owned();
        assert!(Path::new(&listed).ends_with("out/plot.png"));

        let ask = |path: &str, sid: &str| json!({ "t": "cmd", "id": "f1", "sessionId": sid, "action": "file", "path": path, "offset": 0 });
        assert_eq!(p.file_chunk(&ask(&listed, "s1")), Err("files_disabled"));
        hello["files"] = true.into();
        p.apply(ToProducer::Hello(hello));
        assert_eq!(p.file_chunk(&ask(&listed, "s1")).unwrap()["data"], "UE5HIQ==");
        assert_eq!(p.file_chunk(&ask(&listed, "s2")), Err("unknown_session"));
        let other = listed.replace("plot.png", "other.png");
        assert_eq!(p.file_chunk(&ask(&other, "s1")), Err("unknown_file"), "never named");
    }

    /// Attachments: chunks checked against the window's switch and its sessions, stored in the data dir, and the
    /// path, once named in the prompt, listed like any media file an agent named.
    #[test]
    fn attachments_are_stored_and_then_listed() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let data = dir.path().join("Library/Application Support/SplitGrid");
        std::fs::create_dir_all(&data).unwrap();
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), data.clone(), keys, rx, etx);
        p.home = dir.path().join("home");
        let cwd = dir.path().join("proj");
        std::fs::create_dir_all(&cwd).unwrap();
        let mut hello = messages::hello("d", "Mac", "env-a", "Work", false, &[]);
        assert_eq!(hello["uploads"], true, "always announced");
        p.apply(ToProducer::Hello(hello.clone()));
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done", "cwd": cwd.to_string_lossy() })));
        p.apply(ToProducer::Session("s1/a1".into(), json!({ "id": "s1/a1", "parentId": "s1", "state": "working" })));
        let now = Instant::now();
        let chunk = |sid: &str, id: &str, offset: u64, b64: &str| {
            json!({ "t": "cmd", "id": "k1", "sessionId": sid, "action": "upload", "uploadId": id, "ext": "png", "size": 4, "offset": offset, "data": b64 })
        };
        let kept = || std::fs::read_dir(data.join("remote-uploads/s1")).map(|r| r.count()).unwrap_or(0);

        assert_eq!(p.upload_chunk(&chunk("s1", "up-00001", 0, "UE4="), now), Err("control_off"));
        p.apply(ToProducer::Control(true));
        assert_eq!(p.upload_chunk(&chunk("s2", "up-00001", 0, "UE4="), now), Err("unknown_session"));
        assert_eq!(p.upload_chunk(&chunk("s1/a1", "up-00001", 0, "UE4="), now), Err("unknown_session"), "not a subagent's");
        assert_eq!(p.upload_chunk(&chunk("s1", "bad id", 0, "UE4="), now), Err("bad_upload"));

        // Control goes off mid-upload: the partial file goes with it.
        assert_eq!(p.upload_chunk(&chunk("s1", "up-00001", 0, "UE4="), now), Ok(json!({ "received": 2 })));
        assert_eq!(kept(), 1);
        p.apply(ToProducer::Control(false));
        assert_eq!(p.upload_chunk(&chunk("s1", "up-00001", 2, "RyE="), now), Err("control_off"));
        assert_eq!(kept(), 0);
        p.apply(ToProducer::Control(true));

        assert_eq!(p.upload_chunk(&chunk("s1", "up-00002", 0, "UE4="), now), Ok(json!({ "received": 2 })));
        let done = p.upload_chunk(&chunk("s1", "up-00002", 2, "RyE="), now).unwrap();
        let stored = done["path"].as_str().unwrap().to_owned();
        assert_eq!((done["size"].as_u64(), std::fs::read(&stored).unwrap()), (Some(4), b"PNG!".to_vec()));

        // The viewer's prompt names it; the item lists it, and the phone may open it like any listed file.
        let text = format!("What is this?\n\n[Attached: {stored}]");
        let path = dir.path().join("s1.jsonl");
        std::fs::write(&path, json!({ "type": "user", "uuid": "u1", "message": { "content": text } }).to_string() + "\n").unwrap();
        let frames = p.read_allowed("s1".into(), "claude".into(), path, false);
        let items = frames.iter().find(|f| f["t"] == "items").expect("items");
        assert_eq!(items["items"][0]["text"].as_str(), Some(text.as_str()), "the path is not redacted");
        let listed = items["items"][0]["files"][0]["path"].as_str().expect("the upload is listed").to_owned();
        assert_eq!(PathBuf::from(&listed), PathBuf::from(&stored).canonicalize().unwrap());

        // Opening files is off: the phone still reads back its own attachment, and nothing else.
        let ask = |path: &str, sid: &str| json!({ "t": "cmd", "id": "f1", "sessionId": sid, "action": "file", "path": path, "offset": 0 });
        assert_eq!(p.file_chunk(&ask(&listed, "s1")).unwrap()["data"], "UE5HIQ==");
        assert_eq!(p.file_chunk(&ask(&listed, "s2")), Err("unknown_session"));
        let elsewhere = PathBuf::from(&listed).parent().unwrap().parent().unwrap().join("s9");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("x.png"), b"PNG!").unwrap();
        assert_eq!(p.file_chunk(&ask(&elsewhere.join("x.png").to_string_lossy(), "s1")), Err("files_disabled"), "another session's");
        assert_eq!(p.file_chunk(&ask(&format!("{listed}/../{}", PathBuf::from(&listed).file_name().unwrap().to_string_lossy()), "s1")), Err("files_disabled"));
        #[cfg(unix)]
        {
            let link = PathBuf::from(&listed).with_file_name("link.png");
            std::os::unix::fs::symlink(elsewhere.join("x.png"), &link).unwrap();
            assert_eq!(p.file_chunk(&ask(&link.to_string_lossy(), "s1")), Err("unknown_file"), "a link is never followed");
        }

        hello["control"] = true.into();
        hello["files"] = true.into();
        p.apply(ToProducer::Hello(hello));
        assert_eq!(p.file_chunk(&ask(&listed, "s1")).unwrap()["data"], "UE5HIQ==");
        assert_eq!(p.file_chunk(&ask(&listed, "s1/a1")), Err("unknown_session"), "never through a subagent");
    }

    /// A producer driven directly (its window channel is never read), its home in `dir`.
    fn producer(dir: &Path) -> Producer {
        let keys = Arc::new(SecretBox::open(dir).unwrap());
        let (_, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.into(), keys, rx, etx);
        p.home = dir.into();
        p.lite_active = || false;
        p
    }

    fn relay(p: &mut Producer, v: Value) -> Vec<Value> {
        p.incoming(&v.to_string())
    }

    /// `sync` is answered with the whole state in order, then `synced`, as often as it comes, whatever the viewers
    /// count; the changes themselves go out only while the relay says viewers are there.
    #[test]
    fn sync_answers_in_full_and_changes_wait_for_viewers() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = producer(dir.path());
        let hello = messages::hello("d", "Mac", "env-a", "Work", true, &[]);
        p.apply(ToProducer::Hello(hello.clone()));
        // Before the window sent a tree: an empty one all the same (the phone looks for a tree before `synced`).
        assert_eq!(relay(&mut p, json!({ "t": "sync" })), [json!({ "t": "tree", "workspaces": [] }), json!({ "t": "synced" })]);
        let tree = json!({ "t": "tree", "workspaces": [{ "id": "w1", "name": "API", "panes": [] }] });
        p.apply(ToProducer::Tree(tree.clone()));
        let child = json!({ "id": "s1/a1", "parentId": "s1", "state": "working" });
        p.sessions.insert("s1/a1".into(), child);
        p.apply(ToProducer::Session("s2".into(), json!({ "id": "s2", "agent": "codex", "state": "working" })));
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "agent": "codex", "state": "done" })));

        let answer = relay(&mut p, json!({ "t": "sync" }));
        assert_eq!(kinds(&answer), ["tree:", "session:s1", "session:s2", "session:s1/a1", "synced:"], "parents before subagents");
        assert_eq!(answer[0], tree);
        assert_eq!(relay(&mut p, json!({ "t": "sync" })), answer, "two syncs, two full answers");

        // No viewers (the default on a new socket): the state is kept, nothing of it goes out.
        assert_eq!(p.viewers, 0);
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "agent": "codex", "state": "working" })));
        assert!(frames.iter().all(|f| !p.passes(f)));
        assert_eq!(p.sessions["s1"]["state"], "working", "tracked all the same");
        for f in [p.apply(ToProducer::Tree(tree.clone())), p.apply(ToProducer::Gone("s2".into()))].concat() {
            assert!(!p.passes(&f), "{f}");
        }
        assert!(!p.passes(&messages::items("s1", false, vec![])) && !p.passes(&slash::frame("s1", &[], None)));
        // Always: hello, control, cmdResult, backlog, alert.
        let mut always = p.apply(ToProducer::Hello(hello));
        always.extend(p.apply(ToProducer::Control(false)));
        always.extend(p.apply(ToProducer::CmdResult(messages::cmd_result("k", Ok(())))));
        always.extend(relay(&mut p, json!({ "t": "open", "id": "o1", "sessionId": "s1" })));
        always.push(json!({ "t": "alert" }));
        assert_eq!(always.iter().map(|f| f["t"].as_str().unwrap()).collect::<Vec<_>>(), ["hello", "control", "cmdResult", "backlog", "alert"]);
        assert!(always.iter().all(|f| p.passes(f)));

        assert!(relay(&mut p, json!({ "t": "viewers", "count": 2 })).is_empty(), "a sync follows from the relay");
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "agent": "codex", "state": "done" })));
        assert!(frames.iter().all(|f| p.passes(f)));
        relay(&mut p, json!({ "t": "viewers", "count": 0 }));
        assert!(!p.passes(&frames[0]));
        // The answer to a sync never waits for viewers.
        assert_eq!(kinds(&relay(&mut p, json!({ "t": "sync" }))), ["tree:", "session:s1", "session:s1/a1", "synced:"]);
        assert!(relay(&mut p, json!({ "t": "nonsense" })).is_empty() && p.incoming("not json").is_empty());
    }

    /// `open` is answered with the session's tail backlog (≤300 items); a session not announced, one unknown or
    /// one without a transcript yet: a single empty frame.
    #[test]
    fn open_answers_with_the_backlog() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = producer(dir.path());
        let path = dir.path().join("s1.jsonl");
        let lines: String = (0..350).map(|i| json!({ "type": "user", "uuid": format!("u{i}"), "message": { "content": format!("prompt {i}") } }).to_string() + "\n").collect();
        std::fs::write(&path, lines).unwrap();
        let mut tail = Tail::new("s1", "claude", path);
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        let empty = |id: &str, sid: &str| vec![json!({ "t": "backlog", "id": id, "sessionId": sid, "items": [] })];
        assert_eq!(relay(&mut p, json!({ "t": "open", "id": "o1", "sessionId": "s1" })), empty("o1", "s1"), "read, not announced");
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "working" })));
        let frames = relay(&mut p, json!({ "t": "open", "id": "o2", "sessionId": "s1" }));
        assert_eq!(frames.len(), 1);
        assert!(frames[0].get("more").is_none());
        let items = frames[0]["items"].as_array().unwrap();
        assert_eq!((items.len(), items[0]["id"].as_str(), items[299]["id"].as_str()), (messages::BACKLOG, Some("u50"), Some("u349")));
        assert_eq!(relay(&mut p, json!({ "t": "open", "id": "o3", "sessionId": "nope" })), empty("o3", "nope"));
        p.apply(ToProducer::Session("s2".into(), json!({ "id": "s2", "state": "working" })));
        assert_eq!(relay(&mut p, json!({ "t": "open", "id": "o4", "sessionId": "s2" })), empty("o4", "s2"), "no transcript yet");
        assert!(relay(&mut p, json!({ "t": "open", "sessionId": "s2" })).is_empty(), "no id: nothing to answer");
    }

    /// Alerts: raised by a change of a known main session while a socket is up, sent 2 s later only if the
    /// session is still so (same state, same pending, not watched), with the window's and the workspace's names and
    /// the last reply.
    #[test]
    fn alerts_are_raised_on_a_change_and_sent_if_it_still_holds() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = producer(dir.path());
        p.apply(ToProducer::Hello(messages::hello("d", "Mac", "env-a", "Main", true, &[])));
        p.apply(ToProducer::Tree(json!({ "t": "tree", "workspaces": [{ "id": "w1", "name": "splitgrid-rs", "panes": [] }] })));
        let path = dir.path().join("s1.jsonl");
        let reply = |uuid: &str, text: &str| json!({ "type": "assistant", "uuid": uuid, "message": { "model": "m", "content": text } });
        write_lines(&path, &[json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix CI" } }), reply("a1", "All **green**.")]);
        let mut tail = Tail::new("s1", "claude", path);
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        let session = |state: &str, pending: Value| json!({ "id": "s1", "workspaceId": "w1", "agent": "claude", "state": state, "pending": pending });
        let perm = |key: &str| json!({ "kind": "permission", "key": key, "tool": "Bash", "summary": "rm -rf build" });
        let set = |p: &mut Producer, s: Value| {
            p.apply(ToProducer::Session("s1".into(), s));
        };
        let later = || Instant::now() + ALERT_DELAY;

        // Offline: nothing is raised (dropped, not queued).
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("done", Value::Null));
        assert!(p.alerts.is_empty());
        p.online = true;

        // A finish: not before its time, then with the last reply.
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("done", Value::Null));
        assert!(p.due_alerts(Instant::now()).is_empty(), "not yet");
        let sent = p.due_alerts(later());
        assert_eq!(sent, [json!({ "t": "alert", "sessionId": "s1", "workspaceId": "w1", "kind": "finished", "title": "Claude Code · Finished",
                                  "subtitle": "Main › splitgrid-rs", "body": "All green." })]);
        assert!(p.due_alerts(later()).is_empty(), "sent once");

        // A permission answered within the 2 s: nothing; a new key while waiting: the newest one only.
        set(&mut p, session("waiting", perm("k1")));
        set(&mut p, session("working", Value::Null));
        assert!(p.due_alerts(later()).is_empty());
        set(&mut p, session("waiting", perm("k1")));
        set(&mut p, session("waiting", perm("k2")));
        let sent = p.due_alerts(later());
        assert_eq!(sent.len(), 1);
        assert_eq!((sent[0]["kind"].as_str(), sent[0]["body"].as_str()), (Some("permission"), Some("Bash: rm -rf build")));

        // Watched: never raised; watched by the time it is due: not sent.
        set(&mut p, { let mut s = session("working", Value::Null); s["watched"] = true.into(); s });
        set(&mut p, { let mut s = session("done", Value::Null); s["watched"] = true.into(); s });
        assert!(p.alerts.is_empty());
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("done", Value::Null));
        set(&mut p, { let mut s = session("done", Value::Null); s["watched"] = true.into(); s });
        assert!(p.due_alerts(later()).is_empty());

        // Actively using SplitGrid Lite (< 15 s since last interaction): mobile push alert is suppressed
        // even for an unwatched session, and resumes once Lite is idle.
        p.lite_active = || true;
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("done", Value::Null));
        assert!(p.due_alerts(later()).is_empty(), "suppressed while user is actively using Lite");
        p.lite_active = || false;
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("done", Value::Null));
        assert_eq!(p.due_alerts(later()).len(), 1, "fires again once Lite is no longer recently active");

        // First seen, a subagent, a session gone by then: nothing.
        let fresh = json!({ "id": "s2", "agent": "claude", "state": "waiting", "pending": perm("k") });
        p.apply(ToProducer::Session("s2".into(), fresh));
        let child = json!({ "id": "s1/a1", "parentId": "s1", "state": "working" });
        p.apply(ToProducer::Session("s1/a1".into(), child.clone()));
        let mut done = child;
        done["state"] = "done".into();
        p.apply(ToProducer::Session("s1/a1".into(), done));
        assert!(p.alerts.is_empty());
        set(&mut p, session("working", Value::Null));
        set(&mut p, session("waiting", Value::Null));
        p.apply(ToProducer::Gone("s1".into()));
        assert!(p.due_alerts(later()).is_empty());
    }

    /// A session's transcript is read between hooks once it grows, working or not (`/rename` runs no hook).
    #[test]
    fn sessions_are_polled() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let path = dir.path().join("s1.jsonl");
        let prompt = |id: &str, text: &str| json!({ "type": "user", "uuid": id, "message": { "content": text } }).to_string() + "\n";
        std::fs::write(&path, prompt("u1", "first")).unwrap();
        let mut tail = Tail::new("s1", "claude", path.clone());
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "working" })));
        assert!(p.poll_sessions().is_empty(), "nothing new");

        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, prompt("u2", "second").as_bytes()).unwrap();
        let frames = p.poll_sessions();
        assert_eq!(frames.len(), 1);
        assert_eq!((frames[0]["t"].as_str(), frames[0]["items"][0]["id"].as_str()), (Some("items"), Some("u2")));

        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done" })));
        std::io::Write::write_all(&mut f, prompt("u3", "third").as_bytes()).unwrap();
        assert_eq!(p.poll_sessions().len(), 1, "a session that is not working too");
        assert!(p.poll_sessions().is_empty(), "nothing new");
    }

    /// Items never go out before their session; a session announced after its transcript was read brings them.
    #[test]
    fn items_follow_their_session() {
        // The path gate is tested in tail_tests; here the tail is fed directly.
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let path = dir.path().join("s1.jsonl");
        std::fs::write(&path, json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix the reconnect loop" } }).to_string() + "\n").unwrap();
        let mut tail = Tail::new("s1", "claude", path);
        tail.read().unwrap();
        p.tails.insert("s1".into(), tail);
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "working" })));
        let kinds: Vec<&str> = frames.iter().map(|f| f["t"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["session", "items"]);
        assert_eq!((frames[1]["reset"].as_bool(), frames[1]["items"].as_array().unwrap().len()), (Some(true), 1));
        assert_eq!(frames[0]["session"]["title"], "Fix the reconnect loop", "the title from the transcript");
        // Already announced: an update is the session alone.
        assert_eq!(p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done" }))).len(), 1);
        let sync: Vec<String> = p.sync_frames().iter().map(|f| f["t"].as_str().unwrap().to_owned()).collect();
        assert_eq!(sync, ["tree", "session", "synced"], "a sync has no items");
    }

    /// The session carries its tasks; a line that only ends a task (no items) still sends the session again.
    #[test]
    fn tasks_ride_on_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_tx, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        let path = dir.path().join("s1.jsonl");
        let launch = [
            json!({ "type": "user", "uuid": "u1", "message": { "content": "Run the tests in the background" } }),
            json!({ "type": "assistant", "uuid": "a1", "message": { "model": "m", "content": [{ "type": "tool_use", "id": "b1", "name": "Bash",
                    "input": { "command": "cargo test", "run_in_background": true } }] } }),
            json!({ "type": "user", "uuid": "r1", "toolUseResult": { "backgroundTaskId": "x1" },
                    "message": { "content": [{ "type": "tool_result", "tool_use_id": "b1", "content": "running in background" }] } }),
        ];
        std::fs::write(&path, launch.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "working" })));
        let frames = p.read_allowed("s1".into(), "claude".into(), path.clone(), false);
        let session = frames.iter().find(|f| f["t"] == "session").expect("the session with its tasks");
        assert_eq!(session["session"]["tasks"][0]["state"], "running");
        assert_eq!(session["session"]["tasks"][0]["title"], "cargo test");

        // A state change from the window keeps the tasks.
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "done" })));
        assert_eq!(frames[0]["session"]["tasks"][0]["state"], "running");

        let note = "<task-notification>\n<task-id>x1</task-id>\n<tool-use-id>b1</tool-use-id>\n<status>completed</status>\n<summary>done</summary>\n</task-notification>";
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(f, "{}", json!({ "type": "queue-operation", "operation": "enqueue", "content": note })).unwrap();
        let frames = p.read_allowed("s1".into(), "claude".into(), path.clone(), false);
        let kinds: Vec<&str> = frames.iter().map(|f| f["t"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["session"], "no items, only the session");
        assert_eq!(frames[0]["session"]["tasks"][0]["state"], "done");
        assert_eq!(p.sync_frames()[1]["session"]["tasks"][0]["state"], "done", "a sync sends the latest");
        assert!(p.read_allowed("s1".into(), "claude".into(), path.clone(), false).is_empty(), "nothing new, nothing sent");

        // A Stop that reports no background work settles a task whose end never showed up.
        writeln!(f, "{}", json!({ "type": "assistant", "uuid": "a2", "message": { "model": "m", "content": [{ "type": "tool_use", "id": "b2", "name": "Bash",
                    "input": { "command": "sleep 999", "run_in_background": true } }] } })).unwrap();
        p.read_allowed("s1".into(), "claude".into(), path.clone(), false);
        let frames = p.read_allowed("s1".into(), "claude".into(), path, true);
        assert_eq!(frames[0]["session"]["tasks"][0]["state"], "done");
    }

    /// A producer whose home is `dir` (transcripts are read through the real path gate under `dir/.claude`), and
    /// a Claude session `s1` at `dir/.claude/projects/p/s1.jsonl` with its `subagents/` folder.
    fn subagent_home(dir: &Path) -> (Producer, PathBuf, PathBuf) {
        let keys = Arc::new(SecretBox::open(dir).unwrap());
        // The producer is driven directly; its window channel is never read.
        let (_, rx) = std::sync::mpsc::channel();
        let (etx, _erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.into(), keys, rx, etx);
        p.home = dir.into();
        let project = dir.join(".claude/projects/p");
        let subs = project.join("s1/subagents");
        std::fs::create_dir_all(&subs).unwrap();
        (p, project.join("s1.jsonl"), subs)
    }

    fn write_lines(path: &Path, lines: &[Value]) {
        std::fs::write(path, lines.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
    }

    fn append(path: &Path, v: Value) {
        let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        writeln!(f, "{v}").unwrap();
    }

    fn agent_call(id: &str, desc: &str) -> Value {
        json!({ "type": "assistant", "uuid": format!("a-{id}"), "message": { "model": "m", "content": [{ "type": "tool_use", "id": id, "name": "Agent",
                "input": { "description": desc, "subagent_type": "general-purpose", "prompt": "…" } }] } })
    }

    fn agent_result(id: &str) -> Value {
        json!({ "type": "user", "uuid": format!("r-{id}"), "toolUseResult": { "status": "completed" },
                "message": { "content": [{ "type": "tool_result", "tool_use_id": id, "content": "found it" }] } })
    }

    fn sidechain(uuid: &str, kind: &str, text: &str) -> Value {
        json!({ "type": kind, "uuid": uuid, "isSidechain": true, "agentId": "a1", "message": { "model": "m", "content": text } })
    }

    fn kinds(frames: &[Value]) -> Vec<String> {
        frames.iter().map(|f| format!("{}:{}", f["t"].as_str().unwrap(), f["session"]["id"].as_str().or(f["sessionId"].as_str()).unwrap_or(""))).collect()
    }

    /// A subagent with a transcript is a session of its own, after its parent: its items, its state from its task,
    /// the parent's pane and cwd; the parent's task names it. Parent and children go in that order.
    #[test]
    fn subagents_are_sessions_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, path, subs) = subagent_home(dir.path());
        write_lines(&path, &[json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix the parser" } }), agent_call("t1", "Find the bug")]);
        std::fs::write(subs.join("agent-a1.meta.json"), json!({ "agentType": "general-purpose", "description": "Find the bug", "toolUseId": "t1" }).to_string()).unwrap();
        let child_path = subs.join("agent-a1.jsonl");
        write_lines(&child_path, &[sidechain("c1", "user", "Find the bug in the parser"), sidechain("c2", "assistant", "Looking at it")]);

        let parent = json!({ "id": "s1", "paneId": "pane-1", "workspaceId": "w1", "agent": "claude", "cwd": "/w", "state": "working", "pending": null });
        p.apply(ToProducer::Session("s1".into(), parent.clone()));
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["session:s1", "items:s1", "session:s1/a1", "items:s1/a1"]);
        assert_eq!(frames[0]["session"]["tasks"][0]["sessionId"], "s1/a1", "the parent's task names its session");
        let child = &frames[2]["session"];
        assert_eq!((child["parentId"].as_str(), child["taskId"].as_str()), (Some("s1"), Some("t1")));
        assert_eq!((child["paneId"].as_str(), child["workspaceId"].as_str(), child["cwd"].as_str()), (Some("pane-1"), Some("w1"), Some("/w")));
        assert_eq!((child["state"].as_str(), child["title"].as_str()), (Some("working"), Some("Find the bug (general-purpose)")));
        assert!(child["pending"].is_null() && child.get("tasks").is_none() && child["startedAt"].as_u64().is_some() && child["updatedAt"].as_u64().is_some());
        assert_eq!((frames[3]["reset"].as_bool(), frames[3]["items"].as_array().unwrap().len()), (Some(true), 2), "sidechain lines are items");

        // A hook from the subagent: only its new items.
        append(&child_path, sidechain("c3", "assistant", "Found it"));
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["items:s1/a1"]);
        assert_eq!((frames[0]["reset"].as_bool(), frames[0]["items"][0]["id"].as_str()), (None, Some("c3")));
        assert!(p.read_transcript("s1".into(), "claude".into(), path.clone(), false).is_empty(), "nothing new, nothing sent");

        // Its task ends: the child's state follows.
        append(&path, agent_result("t1"));
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["session:s1", "items:s1", "session:s1/a1"]);
        assert_eq!((frames[0]["session"]["tasks"][0]["state"].as_str(), frames[2]["session"]["state"].as_str()), (Some("done"), Some("done")));

        // The window moves the parent to another pane: the child's copy follows; an unchanged upsert leaves it.
        let mut moved = parent.clone();
        moved["paneId"] = "pane-2".into();
        let frames = p.apply(ToProducer::Session("s1".into(), moved.clone()));
        assert_eq!(kinds(&frames), ["session:s1", "session:s1/a1"]);
        assert_eq!(frames[1]["session"]["paneId"], "pane-2");
        moved["state"] = "done".into();
        assert_eq!(kinds(&p.apply(ToProducer::Session("s1".into(), moved))), ["session:s1"]);

        // A sync: the parent, then its child, the parent's slash commands (none for the child), then `synced`.
        assert_eq!(kinds(&p.sync_frames()), ["tree:", "session:s1", "session:s1/a1", "commands:s1", "synced:"]);
        // An `open` of the child: its backlog.
        let backlog = p.incoming(&json!({ "t": "open", "id": "o1", "sessionId": "s1/a1" }).to_string());
        assert_eq!(backlog.len(), 1);
        let ids: Vec<&str> = backlog[0]["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!((backlog[0]["t"].as_str(), backlog[0]["id"].as_str(), ids), (Some("backlog"), Some("o1"), vec!["c1", "c2", "c3"]));
        // A subagent is read only: answered here, never handed to the window.
        let cmd = json!({ "t": "cmd", "id": "k1", "sessionId": "s1/a1", "action": "prompt", "text": "hi" });
        assert_eq!(p.incoming(&cmd.to_string()), [messages::cmd_result("k1", Err("unknown_session"))]);

        // The parent goes: its child first.
        assert_eq!(kinds(&p.apply(ToProducer::Gone("s1".into()))), ["gone:s1/a1", "gone:s1"]);
        assert!(p.sessions.is_empty() && p.tails.is_empty() && p.subagents.is_empty());
    }

    /// A transcript read before its session is announced (Lite's startup): the session then brings its subagents.
    #[test]
    fn subagents_wait_for_their_parent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, path, subs) = subagent_home(dir.path());
        write_lines(&path, &[json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix the parser" } }), agent_call("t1", "Find the bug")]);
        std::fs::write(subs.join("agent-a1.meta.json"), json!({ "toolUseId": "t1" }).to_string()).unwrap();
        write_lines(&subs.join("agent-a1.jsonl"), &[sidechain("c1", "user", "Find the bug")]);
        assert!(p.read_transcript("s1".into(), "claude".into(), path.clone(), false).is_empty(), "nothing before the session");
        let frames = p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "paneId": "pane-1", "state": "working" })));
        assert_eq!(kinds(&frames), ["session:s1", "items:s1", "session:s1/a1", "items:s1/a1"]);
        assert_eq!(frames[0]["session"]["tasks"][0]["sessionId"], "s1/a1");

        // A meta file that names no task of the list, and a task without a transcript: no session.
        append(&path, agent_call("t2", "Write the docs"));
        std::fs::write(subs.join("agent-a2.meta.json"), json!({ "toolUseId": "t2" }).to_string()).unwrap();
        std::fs::write(subs.join("agent-zz.meta.json"), json!({ "toolUseId": "nope" }).to_string()).unwrap();
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["session:s1", "items:s1"]);
        assert!(frames[0]["session"]["tasks"].as_array().unwrap().iter().any(|t| t["id"] == "t2" && t.get("sessionId").is_none()));
        // Its transcript shows up later: linked then.
        write_lines(&subs.join("agent-a2.jsonl"), &[json!({ "type": "user", "uuid": "d1", "isSidechain": true, "message": { "content": "Write the docs" } })]);
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["session:s1", "session:s1/a2", "items:s1/a2"]);
    }

    /// A subagent whose task leaves the parent's list (only the last 20 finished are kept) is gone.
    #[test]
    fn subagents_go_with_their_task() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, path, subs) = subagent_home(dir.path());
        write_lines(&path, &[agent_call("t1", "First"), agent_result("t1")]);
        std::fs::write(subs.join("agent-a1.meta.json"), json!({ "toolUseId": "t1" }).to_string()).unwrap();
        write_lines(&subs.join("agent-a1.jsonl"), &[sidechain("c1", "user", "First")]);
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "paneId": "pane-1", "state": "working" })));
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(frames.iter().find(|f| f["session"]["id"] == "s1/a1").unwrap()["session"]["state"], "done");

        for i in 0..crate::remote::tasks::FINISHED_KEPT {
            append(&path, agent_call(&format!("n{i}"), "Later"));
            append(&path, agent_result(&format!("n{i}")));
        }
        let frames = p.read_transcript("s1".into(), "claude".into(), path.clone(), false);
        assert_eq!(kinds(&frames), ["session:s1", "items:s1", "gone:s1/a1"]);
        assert!(!p.sessions.contains_key("s1/a1") && !p.tails.contains_key("s1/a1"));
        assert!(frames[0]["session"]["tasks"].as_array().unwrap().iter().all(|t| t["id"] != "t1"));
    }

    /// A session's slash commands follow its first `session` frame, again only when the list changes (a hook
    /// re-reads them at most once a minute, a new cwd at once), come back on a reconnect after the sessions, and
    /// go with it. Subagents, Codex, and an agent without any get none.
    #[test]
    fn slash_commands_follow_their_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, path, _) = subagent_home(dir.path());
        let project = dir.path().join("work/app");
        std::fs::create_dir_all(project.join(".claude/commands")).unwrap();
        std::fs::write(project.join(".claude/commands/ship.md"), "---\ndescription: Ship it\n---\n").unwrap();
        write_lines(&path, &[json!({ "type": "user", "uuid": "u1", "message": { "content": "Fix the parser" } })]);
        let session = json!({ "id": "s1", "paneId": "pane-1", "workspaceId": "w1", "agent": "claude", "cwd": project, "state": "working", "pending": null });

        // Read before its session (Lite's startup): nothing; then the session, its commands, its items.
        assert!(p.apply(ToProducer::Transcript { session_id: "s1".into(), agent: "claude".into(), path: path.clone(), settle: false }).is_empty());
        let frames = p.apply(ToProducer::Session("s1".into(), session.clone()));
        assert_eq!(kinds(&frames), ["session:s1", "commands:s1", "items:s1"]);
        let list = frames[1]["commands"].as_array().unwrap();
        assert!(list.iter().any(|c| c["name"] == "ship" && c["source"] == "project" && c["description"] == "Ship it"));
        assert!(list.iter().any(|c| c["name"] == "compact" && c["source"] == "builtin"));
        let names: Vec<&str> = list.iter().map(|c| c["name"].as_str().unwrap()).collect();
        assert!(names.windows(2).all(|w| w[0] <= w[1]), "sorted");

        // An unchanged upsert, and a hook within the minute: no commands.
        assert_eq!(kinds(&p.apply(ToProducer::Session("s1".into(), session.clone()))), ["session:s1"]);
        std::fs::write(project.join(".claude/commands/land.md"), "x").unwrap();
        append(&path, json!({ "type": "user", "uuid": "u2", "message": { "content": "And the lexer" } }));
        let hook = || ToProducer::Transcript { session_id: "s1".into(), agent: "claude".into(), path: path.clone(), settle: false };
        assert_eq!(kinds(&p.apply(hook())), ["items:s1"]);
        // A minute later: read again, sent as it changed; read again unchanged: nothing.
        let backdate = |p: &mut Producer| p.commands.get_mut("s1").unwrap().read_at = Instant::now().checked_sub(COMMANDS_EVERY).unwrap();
        backdate(&mut p);
        let frames = p.apply(hook());
        assert_eq!(kinds(&frames), ["commands:s1"]);
        assert!(frames[0]["commands"].as_array().unwrap().iter().any(|c| c["name"] == "land"));
        backdate(&mut p);
        assert!(p.apply(hook()).is_empty());

        // Another cwd: read at once.
        let mut moved = session.clone();
        moved["cwd"] = dir.path().join("elsewhere").to_string_lossy().into_owned().into();
        let frames = p.apply(ToProducer::Session("s1".into(), moved));
        assert_eq!(kinds(&frames), ["session:s1", "commands:s1"]);
        assert!(!frames[1]["commands"].as_array().unwrap().iter().any(|c| c["source"] == "project"));

        // Codex has none; an Antigravity session without skills sends nothing either.
        for (id, agent) in [("s2", "codex"), ("s3", "antigravity")] {
            assert_eq!(kinds(&p.apply(ToProducer::Session(id.into(), json!({ "id": id, "agent": agent, "state": "working" })))), [format!("session:{id}")]);
        }

        // A sync: sessions, then commands, then `synced`.
        let order = kinds(&p.sync_frames());
        assert_eq!(order.iter().filter(|k| k.starts_with("commands:")).collect::<Vec<_>>(), ["commands:s1"]);
        let first_commands = order.iter().position(|k| k.starts_with("commands:")).unwrap();
        assert_eq!(order[0], "tree:");
        assert!(order[1..first_commands].iter().all(|k| k.starts_with("session:")));
        assert_eq!(order[first_commands + 1..], ["synced:"]);

        assert_eq!(kinds(&p.apply(ToProducer::Gone("s1".into()))), ["gone:s1"]);
        assert!(!p.commands.contains_key("s1"));
    }

    /// A Claude session's `commands` frame carries the other sessions of its transcript's folder, newest first,
    /// sent again when that list changes (at the same cadence as the commands); found by its cwd's project folder
    /// before a hook named its transcript. Other agents get no `resumable`.
    #[test]
    fn resumable_sessions_ride_with_the_commands() {
        let dir = tempfile::tempdir().unwrap();
        let (mut p, path, _) = subagent_home(dir.path());
        let folder = path.parent().unwrap().to_path_buf();
        let prompt = |t: &str| json!({ "type": "user", "uuid": "u1", "message": { "content": t } });
        write_lines(&path, &[prompt("This one")]);
        write_lines(&folder.join("old.jsonl"), &[prompt("An earlier one")]);
        write_lines(&folder.join("blank.jsonl"), &[]);
        let session = json!({ "id": "s1", "paneId": "pane-1", "workspaceId": "w1", "agent": "claude", "state": "working", "pending": null });

        let hook = || ToProducer::Transcript { session_id: "s1".into(), agent: "claude".into(), path: path.clone(), settle: false };
        p.apply(hook());
        let frames = p.apply(ToProducer::Session("s1".into(), session.clone()));
        assert_eq!(kinds(&frames), ["session:s1", "commands:s1", "items:s1"]);
        let resumable = frames[1]["resumable"].as_array().unwrap();
        assert_eq!(resumable.len(), 1);
        assert_eq!((&resumable[0]["id"], &resumable[0]["title"]), (&json!("old"), &json!("An earlier one")));
        assert!(resumable[0]["updatedAt"].as_u64().unwrap() > 0);
        assert!(frames[1]["commands"].as_array().unwrap().iter().any(|c| c["name"] == "resume" && c["args"] == "[session]"));

        // Another session in the folder: not before the minute is up, then sent, newest first; then nothing.
        write_lines(&folder.join("newer.jsonl"), &[prompt("A newer one")]);
        let f = std::fs::File::options().append(true).open(folder.join("newer.jsonl")).unwrap();
        f.set_modified(std::time::SystemTime::now() + Duration::from_secs(60)).unwrap();
        assert!(kinds(&p.apply(hook())).iter().all(|k| k != "commands:s1"));
        let backdate = |p: &mut Producer| p.commands.get_mut("s1").unwrap().read_at = Instant::now().checked_sub(COMMANDS_EVERY).unwrap();
        backdate(&mut p);
        let frames = p.apply(hook());
        assert_eq!(kinds(&frames), ["commands:s1"]);
        let ids: Vec<&str> = frames[0]["resumable"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["newer", "old"]);
        backdate(&mut p);
        assert!(p.apply(hook()).is_empty());
        // A sync sends it again.
        let sync = p.sync_frames();
        let commands = sync.iter().find(|f| f["t"] == "commands").unwrap();
        assert_eq!(commands["resumable"].as_array().unwrap().len(), 2);

        // Announced before any hook: its cwd's project folder.
        let cwd = "/work/my.app";
        let by_cwd = dir.path().join(".claude/projects/-work-my-app");
        std::fs::create_dir_all(&by_cwd).unwrap();
        write_lines(&by_cwd.join("prev.jsonl"), &[prompt("Before")]);
        let frames = p.apply(ToProducer::Session("s2".into(), json!({ "id": "s2", "agent": "claude", "cwd": cwd, "state": "working" })));
        assert_eq!(kinds(&frames), ["session:s2", "commands:s2"]);
        assert_eq!(frames[1]["resumable"][0]["id"], "prev");

        // Antigravity: its conversations of the folder, from its prompt history.
        let skill = dir.path().join(".gemini/config/skills/fmt/SKILL.md");
        std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
        std::fs::write(&skill, "---\nname: fmt\n---\n").unwrap();
        let agy = dir.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(agy.join("conversations")).unwrap();
        std::fs::write(agy.join("conversations/c1.db"), b"").unwrap();
        let line = json!({ "display": "Earlier work", "timestamp": 1, "workspace": cwd, "conversationId": "c1", "type": "prompt" });
        std::fs::write(agy.join("history.jsonl"), line.to_string()).unwrap();
        let frames = p.apply(ToProducer::Session("s3".into(), json!({ "id": "s3", "agent": "antigravity", "cwd": cwd, "state": "working" })));
        assert_eq!(kinds(&frames), ["session:s3", "commands:s3"]);
        assert_eq!(frames[1]["resumable"], json!([{ "id": "c1", "title": "Earlier work", "updatedAt": 1 }]));
        // Codex: neither.
        let frames = p.apply(ToProducer::Session("s4".into(), json!({ "id": "s4", "agent": "codex", "cwd": cwd, "state": "working" })));
        assert_eq!(kinds(&frames), ["session:s4"]);
    }

    /// TLS is set up (rustls has a crypto provider) and fails cleanly against something that doesn't speak it.
    #[test]
    fn wss_against_a_plain_socket_fails_without_a_panic() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });
        let err = connect(&format!("wss://127.0.0.1:{port}/ws/producer"), "t").unwrap_err();
        assert!(!err.is_empty());
    }

    /// `muteSet` frames match the wire contract, pass with 0 viewers, incoming `mutes` filters workspaces by this
    /// producer's own `producerId` without echoing anything back, and `due_alerts` suppresses alerts when `mute_all`
    /// or the session's workspace is muted.
    #[test]
    fn mute_sync_wire_contract_filtering_and_alert_suppression() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (_, rx) = std::sync::mpsc::channel();
        let (etx, mut erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(7, "env-a".into(), "ws://127.0.0.1:1/ws/producer".into(), dir.path().into(), keys, rx, etx);
        p.home = dir.path().into();
        p.lite_active = || false;
        p.apply(ToProducer::Hello(messages::hello("dev1", "Mac", "env-a", "Main", true, &[])));
        p.apply(ToProducer::Tree(json!({
            "t": "tree",
            "workspaces": [
                { "id": "w1", "name": "API", "panes": [] },
                { "id": "w2", "name": "Web", "panes": [] }
            ]
        })));
        assert_eq!(p.viewers, 0);

        // Outgoing muteSet frames match the frozen wire contract and pass even with 0 viewers.
        let all_on = p.apply(ToProducer::MuteAll(true));
        assert_eq!(all_on, [json!({ "t": "muteSet", "kind": "all", "muted": true })]);
        assert!(p.passes(&all_on[0]) && p.mute_all);
        let ws_on = p.apply(ToProducer::MuteWorkspace { workspace_id: "w1".into(), muted: true });
        assert_eq!(ws_on, [json!({ "t": "muteSet", "kind": "workspace", "workspaceId": "w1", "muted": true })]);
        assert!(p.passes(&ws_on[0]) && p.muted_workspaces.contains("w1"));

        // Incoming `mutes` filters `workspaces` by this producer's own `hello["producerId"]` ("dev1:env-a")
        // and emits Event::Mutes while returning no outgoing frames (zero echo loop).
        let incoming = json!({
            "t": "mutes",
            "all": false,
            "workspaces": [
                { "producerId": "dev1:env-a", "workspaceId": "w1" },
                { "producerId": "other:env-b", "workspaceId": "w2" }
            ],
            "sessions": [
                { "producerId": "dev1:env-a", "sessionId": "s1" }
            ]
        });
        assert!(p.incoming(&incoming.to_string()).is_empty(), "never echoes muteSet back");
        assert!(!p.mute_all);
        assert_eq!(p.muted_workspaces, HashSet::from(["w1".to_owned()]));
        let ev = erx.try_recv().expect("Event::Mutes emitted");
        match ev {
            Event::Mutes { env, producer, all, muted_workspaces } => {
                assert_eq!((env.as_str(), producer, all), ("env-a", 7, false));
                assert_eq!(muted_workspaces, HashSet::from(["w1".to_owned()]));
            }
            _ => panic!("expected Event::Mutes"),
        }

        // `due_alerts` suppresses alerts for muted workspaces while allowing unmuted ones.
        p.online = true;
        let session = |id: &str, ws: &str, state: &str| json!({ "id": id, "workspaceId": ws, "agent": "claude", "state": state, "pending": null });
        let later = || Instant::now() + ALERT_DELAY;
        p.apply(ToProducer::Session("s1".into(), session("s1", "w1", "working")));
        p.apply(ToProducer::Session("s2".into(), session("s2", "w2", "working")));
        p.apply(ToProducer::Session("s1".into(), session("s1", "w1", "done")));
        p.apply(ToProducer::Session("s2".into(), session("s2", "w2", "done")));
        let sent = p.due_alerts(later());
        assert_eq!(sent.len(), 1, "w1 muted, w2 fires");
        assert_eq!(sent[0]["sessionId"], "s2");

        // `mute_all` suppresses alerts for all workspaces.
        p.apply(ToProducer::MuteAll(true));
        p.apply(ToProducer::Session("s2".into(), session("s2", "w2", "working")));
        p.apply(ToProducer::Session("s2".into(), session("s2", "w2", "done")));
        assert!(p.due_alerts(later()).is_empty(), "suppressed while mute_all is true");

        // Unmuting both via ToProducer lets alerts fire again.
        let all_off = p.apply(ToProducer::MuteAll(false));
        assert_eq!(all_off, [json!({ "t": "muteSet", "kind": "all", "muted": false })]);
        let ws_off = p.apply(ToProducer::MuteWorkspace { workspace_id: "w1".into(), muted: false });
        assert_eq!(ws_off, [json!({ "t": "muteSet", "kind": "workspace", "workspaceId": "w1", "muted": false })]);
        p.apply(ToProducer::Session("s1".into(), session("s1", "w1", "working")));
        p.apply(ToProducer::Session("s1".into(), session("s1", "w1", "done")));
        let sent = p.due_alerts(later());
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["sessionId"], "s1");
    }

    /// Against a local plain relay: the bearer token, only hello until a `sync`, its answer in order, an `open`'s
    /// backlog, a command out and its result back.
    #[test]
    #[allow(clippy::result_large_err)] // tungstenite's handshake callback type
    fn a_session_over_a_local_socket() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut auth = None;
            let mut ws = tungstenite::accept_hdr(stream, |req: &tungstenite::handshake::server::Request, resp| {
                auth = req.headers().get("authorization").map(|h| h.to_str().unwrap().to_owned());
                Ok(resp)
            })
            .unwrap();
            let mut got = Vec::new();
            let read = |ws: &mut WebSocket<TcpStream>, got: &mut Vec<Value>| loop {
                if let Message::Text(t) = ws.read().unwrap() {
                    got.push(serde_json::from_str::<Value>(t.as_str()).unwrap());
                    return;
                }
            };
            // Only hello until the relay asks.
            read(&mut ws, &mut got);
            ws.send(Message::text(json!({ "t": "viewers", "count": 1 }).to_string())).unwrap();
            ws.send(Message::text(json!({ "t": "sync" }).to_string())).unwrap();
            while got.last().is_none_or(|v| v["t"] != "synced") {
                read(&mut ws, &mut got);
            }
            ws.send(Message::text(json!({ "t": "open", "id": "o1", "sessionId": "s1" }).to_string())).unwrap();
            read(&mut ws, &mut got);
            ws.send(Message::text(json!({ "t": "cmd", "id": "k1", "sessionId": "s1", "action": "interrupt" }).to_string())).unwrap();
            ws.send(Message::text(json!({ "t": "cmd", "id": "k2", "sessionId": "s1", "action": "dance" }).to_string())).unwrap();
            loop {
                if let Message::Text(t) = ws.read().unwrap() {
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    if v["t"] == "cmdResult" {
                        got.push(v);
                        if got.len() == 7 {
                            break;
                        }
                    }
                }
            }
            seen_tx.send((auth, got)).unwrap();
            // Open until the producer has been let go.
            let _ = done_rx.recv();
        });

        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(SecretBox::open(dir.path()).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let (etx, mut erx) = futures::channel::mpsc::unbounded();
        let mut p = Producer::new(1, "env-a".into(), format!("ws://127.0.0.1:{port}/ws/producer"), dir.path().into(), keys, rx, etx);
        p.apply(ToProducer::Hello(messages::hello("d", "Mac", "env-a", "Work", true, &[])));
        p.apply(ToProducer::Tree(json!({ "t": "tree", "workspaces": [] })));
        p.apply(ToProducer::Session("s1".into(), json!({ "id": "s1", "state": "working" })));
        let ws = connect(&p.url, "tok-123").unwrap();
        use base64::Engine as _;
        let token = format!("h.{}.s", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(r#"{"exp":99999999999}"#));
        let runner = std::thread::spawn(move || matches!(p.connected(ws, token), Exit::Stop));

        // The window answers the command it is handed.
        let cmd = futures::executor::block_on(futures::StreamExt::next(&mut erx)).unwrap();
        let Event::Cmd { env, cmd } = cmd else { panic!("expected a command") };
        assert_eq!((env.as_str(), cmd.id.as_str(), &cmd.action), ("env-a", "k1", &messages::Action::Interrupt));
        tx.send(ToProducer::CmdResult(messages::cmd_result("k1", Ok(())))).unwrap();

        let (auth, got) = seen_rx.recv().unwrap();
        assert_eq!(auth.as_deref(), Some("Bearer tok-123"));
        let kinds: Vec<&str> = got.iter().map(|v| v["t"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["hello", "tree", "session", "synced", "backlog", "cmdResult", "cmdResult"]);
        assert_eq!(got[0]["v"], 2);
        assert_eq!(got[4], json!({ "t": "backlog", "id": "o1", "sessionId": "s1", "items": [] }));
        let results: Vec<(&str, bool)> = got[5..].iter().map(|v| (v["id"].as_str().unwrap(), v["ok"].as_bool().unwrap())).collect();
        assert!(results.contains(&("k2", false)) && results.contains(&("k1", true)), "{results:?}");
        drop(tx);
        assert!(runner.join().unwrap(), "letting go of the producer stops it");
        done_tx.send(()).unwrap();
        server.join().unwrap();
    }
}
