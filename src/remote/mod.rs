//! SplitGrid Remote: a window's AI-agent sessions streamed to a relay as structured JSON (remote/PROTOCOL.md,
//! the producer side), and a few commands back.
//!
//! Per window (= environment): its own WorkOS sign-in ([`auth`]), its switches in Settings → Remote
//! (`remote` in native-settings.json: stream, allow control; the relay URL is one for the app), and while
//! streaming is on, signed in and a relay is set, its own producer thread ([`client`]).
//!
//! Only agent sessions are sent. A session is known once a hook for it came from one of the window's panes
//! and it is the one that pane's activity follows; what the window sends is diffed from its own state after
//! every hook and on the existing one-second poll (layout, renames, closed panes, the activity sweep), so no
//! mutation site needs to know about Remote. Transcripts are read by the producer thread, after hooks only.
//!
//! Results come back to the UI thread the way the agent receiver's requests do: one channel, and each event is
//! routed to the window showing its environment.

pub mod alerts;
pub mod auth;
mod browser_mirror;
pub mod client;
pub mod launch;
pub mod media;
pub mod messages;
pub mod resume;
pub mod slash;
pub mod tail;
pub mod tasks;
pub mod uploads;
pub mod wrappers;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::{App, Context, Global, Window};
use serde_json::Value;

use crate::app::AppView;
use crate::model::store::RemoteSettings;
use crate::secrets::SecretBox;
use auth::AuthUser;
use client::ToProducer;
use messages::{Action, BrowserPaneInfo, BrowserReq, Cmd, PaneInfo, SessionInfo, SshConnectionInfo, SshPaneInfo, TermReq, WorkspaceInfo};

/// A container's content key: started from the web for an agent, so it closes when that agent exits.
const CLOSE_WITH_AGENT: &str = "remoteCloseWithAgent";

/// Sessions kept per pane (newest first); older ones are dropped from the tree.
const SESSIONS_PER_PANE: usize = 5;

/// How long a spawned pane's shell gets to draw its prompt before its launcher is typed anyway, and how often it
/// is looked at meanwhile.
const SHELL_READY_WAIT: std::time::Duration = std::time::Duration::from_secs(8);
const SHELL_READY_TICK: std::time::Duration = std::time::Duration::from_millis(150);

/// Time between the keys a `permission`/`answer` types.
/// Gap between two synthetic key presses when driving a TUI dialog (`permission`/`answer`).
const KEY_GAP: std::time::Duration = std::time::Duration::from_millis(120);
/// Tight gap between the two Esc presses of an instant Stop interrupt (matches terminal double-Escape).
const INTERRUPT_ESC_GAP: std::time::Duration = std::time::Duration::from_millis(55);

/// The producer's connection, as Settings shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConnStatus {
    #[default]
    Off,
    Connecting,
    Connected,
    Retrying(String),
}

/// What the background threads tell the windows.
pub enum Event {
    Status { env: String, producer: u64, status: ConnStatus },
    /// The stored sign-in, read at startup or after a switch of environment.
    User { env: String, user: Option<AuthUser> },
    SignedIn { env: String, user: AuthUser },
    SignedOut { env: String },
    LoginFailed { env: String, error: String },
    Cmd { env: String, cmd: Cmd },
    Term { env: String, req: TermReq },
    Browser { env: String, req: BrowserReq },
    Mutes { env: String, producer: u64, all: bool, muted_workspaces: HashSet<String> },
}

impl Event {
    fn env(&self) -> &str {
        match self {
            Event::Status { env, .. }
            | Event::User { env, .. }
            | Event::SignedIn { env, .. }
            | Event::SignedOut { env }
            | Event::LoginFailed { env, .. }
            | Event::Cmd { env, .. }
            | Event::Term { env, .. }
            | Event::Browser { env, .. }
            | Event::Mutes { env, .. } => env,
        }
    }
}

/// App-wide: the event channel, the data dir and the logins waiting for their callback.
#[derive(Clone)]
pub struct Hub {
    events: UnboundedSender<Event>,
    dir: PathBuf,
    logins: Arc<Mutex<auth::Logins>>,
}

impl Global for Hub {}

/// Bumped whenever Remote's saved settings or a sign-in change, so windows re-read them (once) on their poll.
static GENERATION: AtomicU64 = AtomicU64::new(1);

pub fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Lite's credential key, opened once (scrypt: call it off the UI thread the first time).
static KEYS: OnceLock<Option<Arc<SecretBox>>> = OnceLock::new();

fn keys(dir: &Path) -> Option<Arc<SecretBox>> {
    KEYS.get_or_init(|| SecretBox::open(dir).inspect_err(|e| log::error!("remote: credential key: {e:#}")).ok().map(Arc::new)).clone()
}

/// Start routing events and `workos-auth://` URLs (from the app's open-URLs hook) to the windows.
pub fn init(dir: PathBuf, mut urls: UnboundedReceiver<String>, cx: &mut App) {
    let (tx, mut rx) = unbounded::<Event>();
    // Attachments are kept a week: pruned now and once a day, whether or not Remote is on.
    let uploads = dir.join(uploads::DIR);
    let pruner = std::thread::Builder::new().name("remote-uploads-prune".into()).spawn(move || {
        // Checked hourly against the wall clock: a sleeping Mac doesn't advance a 24 h sleep.
        let mut last: Option<std::time::SystemTime> = None;
        loop {
            let now = std::time::SystemTime::now();
            if last.is_none_or(|t| now.duration_since(t).is_ok_and(|d| d >= uploads::PRUNE_EVERY)) {
                last = Some(now);
                let n = uploads::prune(&uploads, now);
                if n > 0 {
                    log::info!("[remote] deleted {n} attachment(s) older than a week");
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(60 * 60));
        }
    });
    if let Err(e) = pruner {
        log::warn!("[remote] attachment pruning: {e}");
    }
    cx.set_global(Hub { events: tx, dir, logins: Arc::default() });
    cx.spawn(async move |cx| {
        while let Some(ev) = rx.next().await {
            cx.update(|cx| dispatch(ev, cx));
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(url) = urls.next().await {
            cx.update(|cx| on_url(&url, cx));
        }
    })
    .detach();
}

fn dispatch(ev: Event, cx: &mut App) {
    let Some(handle) = crate::windows::window_for(ev.env(), cx) else { return };
    let Some(view) = crate::windows::app_view(handle, cx) else { return };
    // With the window: a `spawn` starts a terminal view.
    let _ = handle.update(cx, |_, window, cx| view.update(cx, |view, cx| view.on_remote_event(ev, window, cx)));
}

/// A URL macOS handed us: a sign-in callback, matched to its window by `state`.
fn on_url(url: &str, cx: &mut App) {
    let Some(cb) = auth::parse_callback(url) else {
        log::info!("[remote] ignoring a URL that is not a sign-in callback");
        return;
    };
    let hub = cx.global::<Hub>().clone();
    let taken = hub.logins.lock().unwrap_or_else(|e| e.into_inner()).take(&cb, Instant::now());
    let (pending, code) = match taken {
        Ok(found) => found,
        Err((Some(env), e)) => {
            let error = match e {
                auth::CallbackError::Expired => "The sign-in took too long; try again.".to_owned(),
                auth::CallbackError::Denied(why) => format!("Sign-in was not completed ({why})."),
                auth::CallbackError::UnknownState => "Unknown sign-in.".to_owned(),
            };
            let _ = hub.events.unbounded_send(Event::LoginFailed { env, error });
            return;
        }
        Err((None, _)) => {
            log::info!("[remote] ignoring a sign-in callback no window started (or already used)");
            return;
        }
    };
    cx.activate(true);
    std::thread::spawn(move || {
        let env = pending.env.clone();
        let result = keys(&hub.dir).ok_or_else(|| "Lite's credential key can't be opened.".to_owned()).and_then(|k| {
            let tokens = auth::exchange_code(&code, &pending.verifier).map_err(|e| match e {
                auth::TokenError::Terminal(w) | auth::TokenError::Transient(w) => format!("WorkOS refused the sign-in ({w})."),
            })?;
            auth::store(&hub.dir, &k, &env, Some(&tokens)).map_err(|e| format!("Saving the sign-in failed: {e}"))?;
            Ok(tokens.user)
        });
        bump();
        let _ = hub.events.unbounded_send(match result {
            Ok(user) => Event::SignedIn { env, user },
            Err(error) => Event::LoginFailed { env, error },
        });
    });
}

/// This machine's name, as the relay shows it.
fn device_name() -> String {
    let name = crate::platform::hostname();
    let name = name.trim_end_matches(".local").to_owned();
    if name.is_empty() { crate::platform::default_device_name().into() } else { name }
}

/// A session seen through the window's hooks.
struct Known {
    pane: String,
    agent: String,
    cwd: Option<String>,
    started_at: u64,
}

struct Running {
    id: u64,
    env: String,
    url: String,
    tx: std::sync::mpsc::Sender<ToProducer>,
    hello: Option<Value>,
    tree: Option<Value>,
    /// The sessions last sent, without `updatedAt`.
    sent: HashMap<String, Value>,
    /// The `updatedAt` each was last sent with.
    updated: HashMap<String, u64>,
    /// Extra transcript folders last sent to the producer.
    transcript_dirs: Vec<String>,
}

/// A window's Remote state (on AppView).
#[derive(Default)]
pub struct WindowRemote {
    /// The environment the rest is about; another one means start over.
    env: String,
    /// Remote's saved settings, re-read when [`GENERATION`] moves.
    cfg: RemoteSettings,
    cfg_gen: u64,
    /// The signed-in WorkOS user; `user_known`: it was read (None then means not signed in).
    pub user: Option<AuthUser>,
    pub user_known: bool,
    pub login_started: Option<Instant>,
    pub login_error: Option<String>,
    pub status: ConnStatus,
    sessions: HashMap<String, Known>,
    pane_sessions: HashMap<String, Vec<String>>,
    /// Each session's transcript, as its hooks named it (checked by the producer before it is read).
    transcripts: HashMap<String, PathBuf>,
    /// Last raw `transcript_path` reported by a hook per session (even if outside allowed folders), so adding
    /// a custom folder in Settings → Remote immediately unlocks existing sessions without restarting the agent.
    raw_hook_transcripts: HashMap<String, (String, String)>,
    /// Sessions taken from a pane's saved `agentResume` while its agent runs but sent no hook yet (an agent that
    /// was idle since Lite started): shown as ready until a hook says more.
    seeded: std::collections::HashSet<String>,
    /// Antigravity has no conversation until its first prompt, so a pane where `agy` was just started (from the
    /// phone, say) has nothing to show: such a pane gets a draft session ([`draft_id`]), shown as ready, that the
    /// phone can open and prompt. Pane → its draft, until a hook names the conversation.
    drafts: HashMap<String, String>,
    /// A conversation that began in a draft: its id → the draft's, the id it keeps being shown under.
    aliases: HashMap<String, String>,
    /// Panes marked [`CLOSE_WITH_AGENT`] whose agent was seen running (so a shell again means it exited).
    agent_seen: std::collections::HashSet<String>,
    /// The pending key a `permission`/`answer` was last typed for, per session: a repeat is refused until the
    /// session's pending changes (else a second `1` could land on the next dialog, unseen).
    typed: HashMap<String, String>,
    /// This Mac's id, read when streaming starts.
    device: String,
    /// Open remote SSH terminal viewers: paneId → (viewerId → requested (cols, rows) or None for Mac width).
    term_viewers: HashMap<String, HashMap<String, Option<(u16, u16)>>>,
    /// Open remote browser mirror viewers: paneId → (viewerId → requested maxWidth).
    browser_viewers: HashMap<String, HashMap<String, u32>>,
    /// Panes with an in-flight browser snapshot capture (prevents overlapping captures).
    browser_in_flight: HashSet<String>,
    /// Last sent `(png_sha256, (url, title, loading, can_back, can_forward))` per mirrored browser pane.
    browser_last_frame: HashMap<String, BrowserFrameFingerprint>,
    /// Periodic browser mirror capture loop (active only while `browser_viewers` is non-empty).
    browser_ticker: Option<gpui_kit::Task<()>>,
    running: Option<Running>,
}

type BrowserFrameFingerprint = ([u8; 32], (String, String, bool, bool, bool));

impl WindowRemote {
    pub fn login_pending(&self) -> bool {
        self.login_started.is_some_and(|t| t.elapsed() < auth::LOGIN_TTL)
    }
}

/// The id a pane's draft session is shown under (see `WindowRemote::drafts`).
fn draft_id(pane: &str) -> String {
    format!("draft-{pane}")
}

fn now_ms() -> u64 {
    crate::model::workspace::now_ms().max(0) as u64
}

impl AppView {
    /// A hook from terminal `terminal` (after the activity machine took it). `antigravity`: the raw payload was
    /// Antigravity's (before it was read as Claude's).
    pub(crate) fn remote_on_hook(&mut self, terminal: &str, antigravity: bool, payload: &Value, cx: &mut Context<Self>) {
        let Some(real) = payload.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) else { return };
        // Only the session the pane follows (a nested `claude -p` reports another one).
        if self.attention.session(terminal) != Some(real) {
            return;
        }
        // The pane's draft becomes this conversation (it keeps the draft's id, the one the phone has open).
        if let Some(draft) = self.remote.drafts.remove(terminal) {
            log::info!("[remote] env={}: the draft session of {terminal} is now {real}", self.env_id);
            self.remote.seeded.remove(&draft);
            self.remote.aliases.insert(real.to_owned(), draft);
        }
        let sid = self.remote.aliases.get(real).cloned().unwrap_or_else(|| real.to_owned());
        let sid = sid.as_str();
        let transcript = payload.get("transcript_path").and_then(Value::as_str).filter(|t| !t.is_empty());
        let agent = if antigravity {
            "antigravity"
        } else if transcript.is_some_and(|t| t.contains("/.codex/")) {
            "codex"
        } else {
            "claude"
        };
        let extra_dirs = self.remote.cfg.transcript_dirs.clone();
        if let Some(raw) = transcript {
            self.remote.raw_hook_transcripts.insert(sid.to_owned(), (raw.to_owned(), real.to_owned()));
        }
        let transcript_path = std::env::home_dir().and_then(|home| {
            resolve_hook_transcript(transcript, self.remote.transcripts.get(sid).map(PathBuf::as_path), agent, real, &home, &extra_dirs)
        });
        let r = &mut self.remote;
        if let Some(t) = &transcript_path {
            r.transcripts.insert(sid.to_owned(), t.clone());
        }
        let known = r.sessions.entry(sid.to_owned()).or_insert_with(|| Known { pane: terminal.to_owned(), agent: agent.to_owned(), cwd: None, started_at: now_ms() });
        known.pane = terminal.to_owned();
        if let Some(cwd) = payload.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()) {
            known.cwd = Some(cwd.to_owned());
        }
        let list = r.pane_sessions.entry(terminal.to_owned()).or_default();
        if list.first().map(String::as_str) != Some(sid) {
            list.retain(|s| s != sid);
            list.insert(0, sid.to_owned());
            for old in list.split_off(list.len().min(SESSIONS_PER_PANE)) {
                r.sessions.remove(&old);
            }
        }
        self.remote_sync(cx);
        if let (Some(run), Some(path)) = (&self.remote.running, transcript_path) {
            let settle = agent == "claude" && messages::stop_without_background(payload);
            let _ = run.tx.send(ToProducer::Transcript { session_id: sid.to_owned(), agent: agent.to_owned(), path, settle });
        }
    }

    /// Bring the producer and what it was told in line with the window (after hooks, on the poll, on events).
    pub(crate) fn remote_sync(&mut self, cx: &mut Context<Self>) {
        self.remote_reconcile(cx);
        self.remote_close_finished(cx);
        // When Remote is off, skip per-second filesystem `stat()` / `find_transcript` scans on the UI thread.
        if self.remote.running.is_none() {
            return;
        }
        // A session the pane left without a word (an agent started, then `/resume`d or `/clear`ed) has no
        // transcript: nothing to show, so it leaves the list.
        let empty: Vec<(String, String)> = self
            .remote
            .pane_sessions
            .iter()
            .flat_map(|(pane, list)| list.iter().map(move |id| (pane.clone(), id.clone())))
            .filter(|(pane, id)| !self.remote_is_current(pane, id) && self.remote.transcripts.get(id).is_none_or(|t| !t.exists()))
            .collect();
        for (pane, id) in empty {
            if let Some(list) = self.remote.pane_sessions.get_mut(&pane) {
                list.retain(|s| *s != id);
            }
        }
        // Closed panes take their sessions with them.
        let r = &mut self.remote;
        r.pane_sessions.retain(|pane, list| !list.is_empty() && self.state.workspaces.iter().any(|w| w.container(pane).is_some()));
        let kept: std::collections::HashSet<&String> = r.pane_sessions.values().flatten().collect();
        r.sessions.retain(|id, _| kept.contains(id));
        r.transcripts.retain(|id, _| kept.contains(id));
        r.raw_hook_transcripts.retain(|id, _| kept.contains(id));
        r.seeded.retain(|id| kept.contains(id));
        r.drafts.retain(|_, id| kept.contains(id));
        r.aliases.retain(|_, id| kept.contains(id));

        self.remote_seed();
        let Some(run) = &self.remote.running else { return };
        let tx = run.tx.clone();

        // Hello and control.
        let device = self.remote.device.clone();
        let env_name = self.envs.iter().find(|e| e.id == self.env_id).map(|e| e.name.clone()).unwrap_or_else(|| self.env_id.clone());
        let control = self.remote.cfg.env(&self.env_id).control;
        let mut hello = messages::hello(&device, &device_name_cached(), &self.env_id, &env_name, control, &self.remote_launchers());
        messages::with_ssh(&mut hello, &self.remote_ssh_connections());
        messages::with_browser(&mut hello);
        if self.remote.cfg.env(&self.env_id).files {
            // The phone may open the media files the agents named (super::media); the producer checks it per chunk.
            hello["files"] = true.into();
        }
        let tree = messages::tree(&self.remote_workspaces(cx));
        let sessions = self.remote_sessions(cx);
        self.remote.typed.retain(|id, key| sessions.get(id).and_then(|s| s["pending"].get("key")).and_then(Value::as_str) == Some(key.as_str()));

        let run = self.remote.running.as_mut().expect("checked");
        match &run.hello {
            Some(h) if *h == hello => {}
            Some(h) if { let mut x = h.clone(); x["control"] = control.into(); x == hello } => {
                let _ = tx.send(ToProducer::Control(control));
                run.hello = Some(hello);
            }
            _ => {
                let _ = tx.send(ToProducer::Hello(hello.clone()));
                run.hello = Some(hello);
            }
        }
        if run.tree.as_ref() != Some(&tree) {
            let _ = tx.send(ToProducer::Tree(tree.clone()));
            run.tree = Some(tree);
        }
        let now = now_ms();
        for (id, mut s) in sessions.iter().map(|(k, v)| (k.clone(), v.clone())) {
            if run.sent.get(&id) == Some(&s) {
                continue;
            }
            // Only the user looking at it or not (`watched`): not news, so its place in the phone's Recent stays.
            let unwatched = |v: &Value| {
                let mut v = v.clone();
                v.as_object_mut().map(|o| o.remove("watched"));
                v
            };
            let only_watched = run.sent.get(&id).is_some_and(|old| unwatched(old) == unwatched(&s));
            let at = run.updated.get(&id).copied().filter(|_| only_watched).unwrap_or(now);
            run.sent.insert(id.clone(), s.clone());
            run.updated.insert(id.clone(), at);
            s["updatedAt"] = at.into();
            let _ = tx.send(ToProducer::Session(id, s));
        }
        let gone: Vec<String> = run.sent.keys().filter(|k| !sessions.contains_key(*k)).cloned().collect();
        for id in gone {
            run.sent.remove(&id);
            run.updated.remove(&id);
            let _ = tx.send(ToProducer::Gone(id));
        }
    }

    /// The `(agentResume.agent, agentResume.launcher)` pairs of this window's panes.
    pub(crate) fn saved_launchers(&self) -> Vec<(String, String)> {
        self.state
            .workspaces
            .iter()
            .flat_map(|w| &w.containers)
            .filter_map(|c| crate::agent::resume::Resume::load(&c.content.extra))
            .filter_map(|r| Some((r.agent, r.launcher?)))
            // The user's own wrappers (their shell startup files), after those saved sessions name.
            .chain(std::env::home_dir().map(|h| wrappers::found(&h)).unwrap_or_default().into_iter().map(|(cmd, agent)| (agent, cmd)))
            .collect()
    }

    /// What `spawn` may start in this window (`hello.launchers`): Settings' list, else the defaults.
    pub(crate) fn remote_launchers(&self) -> Vec<launch::Launcher> {
        launch::launchers(self.remote.cfg.launchers.as_deref(), &self.saved_launchers())
    }

    /// The defaults this window would use (Settings shows them while the list is not set).
    pub(crate) fn remote_default_launchers(&self) -> Vec<launch::Launcher> {
        launch::launchers(None, &self.saved_launchers())
    }

    /// Panes started from the web for an agent ([`CLOSE_WITH_AGENT`]) close once that agent exits: the agent was
    /// seen in the foreground, and now the shell is again. A pane whose agent never ran (yet) is left alone.
    fn remote_close_finished(&mut self, cx: &mut Context<Self>) {
        let marked: Vec<String> = self
            .state
            .workspaces
            .iter()
            .flat_map(|w| &w.containers)
            .filter(|c| c.content.extra.get(CLOSE_WITH_AGENT).and_then(Value::as_bool) == Some(true))
            .map(|c| c.id.clone())
            .collect();
        self.remote.agent_seen.retain(|p| marked.contains(p));
        let mut done = Vec::new();
        for pane in marked {
            match self.process_name(&pane) {
                Some(p) if crate::agent::attention::AGENT_COMMANDS.contains(&p) => {
                    self.remote.agent_seen.insert(pane);
                }
                Some(p) if sg_ptyd::tree::is_shell(p) && self.remote.agent_seen.contains(&pane) => done.push(pane),
                _ => {}
            }
        }
        for pane in done {
            log::info!("[remote] env={}: the agent in {pane} exited; closing its pane", self.env_id);
            self.remote.agent_seen.remove(&pane);
            self.close_pane(&pane, cx);
        }
    }

    /// Panes whose agent runs but sent no hook since Lite started: their saved session (the one "Resume" offers),
    /// with its transcript when it can be found, so the web shows them before the agent next does something.
    fn remote_seed(&mut self) {
        let home = std::env::home_dir().unwrap_or_default();
        let mut found = Vec::new();
        for c in self.state.workspaces.iter().flat_map(|w| &w.containers) {
            if self.remote.pane_sessions.contains_key(&c.id) {
                continue;
            }
            let Some(process) = self.process_name(&c.id) else { continue };
            let Some(saved) = crate::agent::resume::Resume::load(&c.content.extra) else { continue };
            if saved.agent != process {
                continue;
            }
            let agent = if saved.agent == "agy" { "antigravity" } else { saved.agent.as_str() };
            found.push((c.id.clone(), agent.to_owned(), saved.session_id.clone(), saved.cwd.clone()));
        }
        let found_panes: std::collections::HashSet<String> = found.iter().map(|f| f.0.clone()).collect();
        let fresh_agy: Vec<(String, Option<String>)> = self
            .state
            .workspaces
            .iter()
            .flat_map(|w| w.containers.iter().map(move |c| (w, c)))
            .filter(|(_, c)| !self.remote.pane_sessions.contains_key(&c.id) && !found_panes.contains(&c.id))
            .filter(|(_, c)| self.process_name(&c.id) == Some("agy") && self.attention.session(&c.id).is_none())
            .map(|(w, c)| (c.id.clone(), c.content.cwd.clone().or_else(|| w.working_directory.clone()).filter(|d| !d.is_empty())))
            .collect();
        for (pane, cwd) in fresh_agy {
            let draft = draft_id(&pane);
            log::info!("[remote] env={}: showing a draft session for the new agy in {pane}", self.env_id);
            let r = &mut self.remote;
            r.sessions.insert(draft.clone(), Known { pane: pane.clone(), agent: "antigravity".into(), cwd, started_at: now_ms() });
            r.pane_sessions.insert(pane.clone(), vec![draft.clone()]);
            r.seeded.insert(draft.clone());
            r.drafts.insert(pane, draft);
        }
        for (pane, agent, sid, cwd) in found {
            let r = &mut self.remote;
            if r.sessions.contains_key(&sid) || r.aliases.contains_key(&sid) {
                continue;
            }
            log::info!("[remote] env={}: showing {agent} session of {pane} from its saved resume", self.env_id);
            r.sessions.insert(sid.clone(), Known { pane: pane.clone(), agent: agent.clone(), cwd, started_at: now_ms() });
            r.pane_sessions.insert(pane, vec![sid.clone()]);
            r.seeded.insert(sid.clone());
            let Some(path) = messages::find_transcript_with_extra(&agent, &sid, &home, &r.cfg.transcript_dirs) else { continue };
            r.transcripts.insert(sid.clone(), path.clone());
            if let Some(run) = &r.running {
                let _ = run.tx.send(ToProducer::Transcript { session_id: sid, agent, path, settle: false });
            }
        }
    }

    /// Whether `session` is the one pane `pane` runs now: the session its hooks follow, or a seeded one (from the
    /// pane's saved resume) while its agent runs and no hook named another. Shown and commanded alike.
    fn remote_is_current(&self, pane: &str, session: &str) -> bool {
        match self.attention.activity(pane).and_then(|a| a.session.as_deref()) {
            Some(s) => s == session || self.remote.aliases.get(s).is_some_and(|a| a == session),
            None => {
                self.remote.seeded.contains(session)
                    && self.process_name(pane).is_some_and(|p| crate::agent::attention::AGENT_COMMANDS.contains(&p))
            }
        }
    }

    /// Saved SSH connections (display info only, never credentials) for `hello.sshConnections`.
    fn remote_ssh_connections(&self) -> Vec<SshConnectionInfo> {
        let store = self.connections.lock().unwrap();
        store
            .connections
            .iter()
            .map(|c| SshConnectionInfo { id: c.id.clone(), label: c.label.clone(), address: c.address(), group: c.group.clone() })
            .collect()
    }

    /// Every workspace of the window with its agent panes (newest session first) and SSH panes, the shown one `active`.
    fn remote_workspaces(&self, cx: &Context<Self>) -> Vec<WorkspaceInfo> {
        let store = self.connections.lock().unwrap();
        self.state
            .workspaces
            .iter()
            .map(|ws| WorkspaceInfo {
                active: self.state.active_workspace_id.as_deref() == Some(ws.id.as_str()),
                id: ws.id.clone(),
                name: ws.name.clone(),
                cwd: ws.working_directory.clone().filter(|c| !c.is_empty()),
                panes: ws
                    .containers
                    .iter()
                    .filter_map(|c| {
                        let ids = self.remote.pane_sessions.get(&c.id)?;
                        Some(PaneInfo { id: c.id.clone(), title: crate::agent::terminal_cmd::label_of(c, self.process_name(&c.id)), session_ids: ids.clone() })
                    })
                    .collect(),
                ssh_panes: ws
                    .containers
                    .iter()
                    .filter(|c| c.content.is_ssh_terminal())
                    .map(|c| {
                        let saved = c
                            .content
                            .connection_id
                            .as_deref()
                            .and_then(|cid| store.get(cid))
                            .or_else(|| c.content.label.as_deref().and_then(|l| store.connections.iter().find(|s| s.label == l)));
                        let title = c
                            .content
                            .custom_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|n| !n.is_empty())
                            .or_else(|| c.content.label.as_deref().map(str::trim).filter(|n| !n.is_empty()))
                            .or_else(|| saved.map(|s| s.label.as_str()))
                            .unwrap_or("SSH")
                            .to_owned();
                        let address = saved.map(|s| s.address());
                        let (state, error, cols, rows) = if let Some(pane) = self.panes.get(&c.id) {
                            let view = pane.view.read(cx);
                            let (mc, mr) = view.mac_grid_dims();
                            let (st, err) = match view.remote_status() {
                                Some(crate::terminal::RemoteStatus::Connecting) => ("connecting", None),
                                Some(crate::terminal::RemoteStatus::Connected) => ("connected", None),
                                Some(crate::terminal::RemoteStatus::Failed(e)) => ("failed", Some(e.clone())),
                                Some(crate::terminal::RemoteStatus::Closed { .. }) => ("closed", None),
                                None => ("disconnected", None),
                            };
                            (st, err, Some(mc.clamp(10, 500) as u16), Some(mr.clamp(4, 200) as u16))
                        } else if let Some(err) = self.ssh_errors.get(&c.id) {
                            ("failed", Some(err.clone()), None, None)
                        } else {
                            ("disconnected", None, None, None)
                        };
                        SshPaneInfo {
                            id: c.id.clone(),
                            title,
                            address,
                            connection_id: c.content.connection_id.clone().or_else(|| saved.map(|s| s.id.clone())),
                            state,
                            error,
                            cols,
                            rows,
                        }
                    })
                    .collect(),
                browser_panes: ws
                    .containers
                    .iter()
                    .filter(|c| c.content.kind == crate::model::workspace::ContentType::Browser)
                    .map(|c| {
                        let (url, title, loading, can_back, can_forward) = if let Some(entry) = self.browser_panes.get(&c.id) {
                            let p = entry.pane.read(cx);
                            let u = p.url();
                            let t = p.title();
                            let title = c
                                .content
                                .custom_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|n| !n.is_empty())
                                .map(str::to_owned)
                                .or_else(|| (!t.is_empty()).then_some(t))
                                .unwrap_or_else(|| if u.is_empty() { "Browser".into() } else { u.clone() });
                            (u, title, p.is_loading(), p.can_back(), p.can_forward())
                        } else {
                            let u = c.content.extra_str("browserUrl").unwrap_or_default();
                            let title = c
                                .content
                                .custom_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|n| !n.is_empty())
                                .or_else(|| c.content.label.as_deref().map(str::trim).filter(|n| !n.is_empty()))
                                .unwrap_or("Browser")
                                .to_owned();
                            (u, title, false, false, false)
                        };
                        BrowserPaneInfo { id: c.id.clone(), title, url, loading, can_back, can_forward }
                    })
                    .collect(),
            })
            .collect()
    }

    /// Each published session's object, without `updatedAt` (added when it changes). A Claude Code session waiting
    /// on a permission has its pane's visible screen read for the dialog's options (only then: one screen of text
    /// per such session per call).
    fn remote_sessions(&self, cx: &App) -> HashMap<String, Value> {
        let mut out = HashMap::new();
        let watched = self.watched_pane().map(str::to_owned);
        for ws in &self.state.workspaces {
            for c in &ws.containers {
                let Some(ids) = self.remote.pane_sessions.get(&c.id) else { continue };
                let activity = self.attention.activity(&c.id);
                for id in ids {
                    let Some(k) = self.remote.sessions.get(id) else { continue };
                    let current = self.remote_is_current(&c.id, id);
                    let state = messages::state_name(activity.map_or(crate::agent::activity::State::Ready, |a| a.state), current);
                    let detail = current.then(|| self.attention.current_detail(&c.id)).flatten();
                    let call = activity.filter(|_| current).and_then(|a| a.pending.as_ref());
                    let claude = k.agent == "claude";
                    let asks_permission = claude && state == "waiting" && call.is_none_or(|c| c.tool_name != "AskUserQuestion");
                    let options = match self.panes.get(&c.id) {
                        Some(p) if asks_permission => messages::permission_options(&p.view.read(cx).screen_text()),
                        _ => Vec::new(),
                    };
                    // Antigravity's questions can be answered from the phone too, its permissions not (yet).
                    let keyed = claude || (k.agent == "antigravity" && call.is_some_and(|c| c.tool_name == "AskUserQuestion"));
                    let pending = messages::pending(state, call, detail, keyed.then_some(options.as_slice()));
                    let mut s = messages::session(&SessionInfo {
                        id: id.clone(),
                        pane_id: c.id.clone(),
                        workspace_id: ws.id.clone(),
                        agent: k.agent.clone(),
                        cwd: k.cwd.clone(),
                        // The name the user gave the pane (its header); a title given to the session wins in the producer.
                        title: c.content.custom_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned),
                        state,
                        detail: detail.map(str::to_owned),
                        started_at: k.started_at,
                        updated_at: 0,
                        pending,
                    });
                    s.as_object_mut().expect("object").remove("updatedAt");
                    // The user is looking at it on the Mac: the relay pushes nothing for it (PROTOCOL.md, "Push").
                    if current && watched.as_deref() == Some(c.id.as_str()) {
                        s["watched"] = true.into();
                    }
                    out.insert(id.clone(), s);
                }
            }
        }
        out
    }

    /// Start, stop or restart the producer to match the settings, the sign-in and the environment.
    fn remote_reconcile(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = cx.try_global::<Hub>().cloned() else { return };
        // Another environment: forget the last one's state, read this one's sign-in.
        if self.remote.env != self.env_id {
            self.remote_stop();
            self.remote.env = self.env_id.clone();
            self.remote.sessions.clear();
            self.remote.pane_sessions.clear();
            self.remote.transcripts.clear();
            self.remote.raw_hook_transcripts.clear();
            self.remote.seeded.clear();
            self.remote.drafts.clear();
            self.remote.aliases.clear();
            self.remote.typed.clear();
            self.remote.user = None;
            self.remote.user_known = false;
            self.remote.login_started = None;
            self.remote.login_error = None;
            self.remote.cfg_gen = 0;
            let (env, dir, events) = (self.env_id.clone(), hub.dir.clone(), hub.events.clone());
            std::thread::spawn(move || {
                let user = keys(&dir).and_then(|k| auth::load(&dir, &k, &env)).map(|a| a.user);
                let _ = events.unbounded_send(Event::User { env, user });
            });
        }
        let generation = GENERATION.load(Ordering::Relaxed);
        if self.remote.cfg_gen != generation {
            self.remote.cfg = self.store.settings().remote;
            self.remote.cfg_gen = generation;
        }
        let url = client::producer_url(&self.remote.cfg.relay_url);
        let wanted = self.remote.cfg.env(&self.env_id).stream && self.remote.user.is_some();
        let keys = KEYS.get().cloned().flatten();
        match (&self.remote.running, wanted, url, keys) {
            (Some(run), true, Some(url), _) if run.url == url && run.env == self.env_id => {
                if run.transcript_dirs != self.remote.cfg.transcript_dirs {
                    let dirs = self.remote.cfg.transcript_dirs.clone();
                    let tx = run.tx.clone();
                    let _ = tx.send(ToProducer::TranscriptDirs(dirs.clone()));
                    self.remote.running.as_mut().expect("matched").transcript_dirs = dirs.clone();
                    // Re-resolve any active sessions that previously had no usable transcript path.
                    if let Some(home) = std::env::home_dir() {
                        let missing: Vec<(String, String)> = self
                            .remote
                            .sessions
                            .iter()
                            .filter(|(id, _)| !self.remote.transcripts.contains_key(*id))
                            .map(|(id, k)| (id.clone(), k.agent.clone()))
                            .collect();
                        for (sid, agent) in missing {
                            let (raw, real) = match self.remote.raw_hook_transcripts.get(&sid) {
                                Some((r, real)) => (Some(r.as_str()), real.as_str()),
                                None => (None, sid.as_str()),
                            };
                            if let Some(path) = resolve_hook_transcript(raw, None, &agent, real, &home, &dirs) {
                                self.remote.transcripts.insert(sid.clone(), path.clone());
                                let _ = tx.send(ToProducer::Transcript { session_id: sid, agent, path, settle: false });
                            }
                        }
                    }
                }
            }
            (_, true, Some(url), Some(keys)) => {
                self.remote_stop();
                if self.remote.device.is_empty() {
                    self.remote.device = self.store.remote_device_id();
                }
                let (tx, rx) = std::sync::mpsc::channel();
                static NEXT: AtomicU64 = AtomicU64::new(1);
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let producer = client::Producer::new(id, self.env_id.clone(), url.clone(), hub.dir.clone(), keys, rx, hub.events.clone());
                if let Err(e) = std::thread::Builder::new().name("remote-producer".into()).spawn(move || producer.run()) {
                    log::error!("remote: starting the producer: {e}");
                    return;
                }
                log::info!("[remote] env={}: streaming", self.env_id);
                let dirs = self.remote.cfg.transcript_dirs.clone();
                if !dirs.is_empty() {
                    let _ = tx.send(ToProducer::TranscriptDirs(dirs.clone()));
                }
                self.remote.running = Some(Running {
                    id,
                    env: self.env_id.clone(),
                    url,
                    tx,
                    hello: None,
                    tree: None,
                    sent: HashMap::new(),
                    updated: HashMap::new(),
                    transcript_dirs: dirs,
                });
                self.remote.status = ConnStatus::Connecting;
                // What the hooks told us before: each known session's transcript.
                for (id, k) in &self.remote.sessions {
                    if let Some(path) = self.remote.transcripts.get(id).cloned() {
                        let tx = &self.remote.running.as_ref().expect("just set").tx;
                        let _ = tx.send(ToProducer::Transcript { session_id: id.clone(), agent: k.agent.clone(), path, settle: false });
                    }
                }
                cx.notify();
            }
            (Some(_), _, _, _) => {
                self.remote_stop();
                cx.notify();
            }
            _ => {}
        }
    }

    fn remote_stop(&mut self) {
        if self.remote.running.take().is_some() {
            log::info!("[remote] env={}: stopped streaming", self.remote.env);
        }
        self.remote.term_viewers.clear();
        self.remote_clear_browser_mirrors();
        self.remote.status = ConnStatus::Off;
    }

    pub(crate) fn on_remote_event(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            // Only the running producer's (a stopped one may still be winding down).
            Event::Status { status, producer, .. } => {
                if self.remote.running.as_ref().is_some_and(|r| r.id == producer) {
                    self.remote.status = status;
                }
            }
            Event::User { user, .. } => {
                self.remote.user = user;
                self.remote.user_known = true;
            }
            Event::SignedIn { user, .. } => {
                self.remote.user = Some(user);
                self.remote.user_known = true;
                self.remote.login_started = None;
                self.remote.login_error = None;
            }
            Event::SignedOut { .. } => {
                self.remote.user = None;
                self.remote.user_known = true;
                self.remote_stop();
            }
            Event::LoginFailed { error, .. } => {
                self.remote.login_started = None;
                self.remote.login_error = Some(error);
            }
            Event::Cmd { cmd, .. } => self.remote_cmd(cmd, window, cx),
            Event::Term { req, .. } => self.remote_term(req, window, cx),
            Event::Browser { req, .. } => self.remote_browser(req, window, cx),
            Event::Mutes { producer, all, muted_workspaces, .. } => {
                if self.remote.running.as_ref().is_some_and(|r| r.id == producer) {
                    self.apply_remote_mutes(all, &muted_workspaces, cx);
                }
            }
        }
        self.remote_sync(cx);
        cx.notify();
    }

    /// Whether global notifications are currently muted (`app-settings.json`'s `muteAll`).
    pub(crate) fn is_mute_all(&self) -> bool {
        crate::app_settings::read_cached(&self.store.app_settings_path()).get("muteAll").and_then(Value::as_bool) == Some(true)
    }

    /// Whether a workspace has notifications muted (`ws.extra["notifyMuted"]`).
    pub(crate) fn is_workspace_muted(ws: &crate::model::workspace::Workspace) -> bool {
        ws.extra.get("notifyMuted").and_then(Value::as_bool) == Some(true)
    }

    /// Send a `muteSet` (all) command to the active remote producer, if streaming.
    pub(crate) fn remote_send_mute_all(&self, muted: bool) {
        if let Some(run) = &self.remote.running {
            let _ = run.tx.send(ToProducer::MuteAll(muted));
        }
    }

    /// Send a `muteSet` (workspace) command to the active remote producer, if streaming.
    pub(crate) fn remote_send_mute_workspace(&self, workspace_id: &str, muted: bool) {
        if let Some(run) = &self.remote.running {
            let _ = run.tx.send(ToProducer::MuteWorkspace { workspace_id: workspace_id.to_owned(), muted });
        }
    }

    /// Toggle global notification mute from the UI: update `app-settings.json`, reload agent notify prefs,
    /// sync to the active remote producer, and update any other open Lite windows.
    pub(crate) fn set_mute_all(&mut self, muted: bool, cx: &mut Context<Self>) {
        if sync_mute_all_setting(&self.store, muted)
            && let Some(cfg) = &self.agent
        {
            let _ = cfg.notify_prefs();
        }
        self.manager.draft.remove("muteAll");
        self.remote_send_mute_all(muted);
        let env = self.env_id.clone();
        cx.defer(move |cx| crate::windows::sync_local_mute_all(&env, muted, cx));
        cx.notify();
    }

    /// Toggle per-workspace notification mute from the UI: update `ws.extra["notifyMuted"]` and sync to remote.
    pub(crate) fn set_workspace_muted(&mut self, ws_id: &str, muted: bool, cx: &mut Context<Self>) {
        let Some(ws) = self.state.workspaces.iter_mut().find(|w| w.id == ws_id) else { return };
        let was_muted = Self::is_workspace_muted(ws);
        if was_muted != muted {
            if muted {
                ws.extra.insert("notifyMuted".into(), true.into());
            } else {
                ws.extra.remove("notifyMuted");
            }
            self.changed(cx);
        }
        self.remote_send_mute_workspace(ws_id, muted);
        cx.notify();
    }

    /// Apply incoming relay `mutes` without echoing `muteSet` back (zero loop).
    fn apply_remote_mutes(&mut self, all: bool, muted_workspaces: &HashSet<String>, cx: &mut Context<Self>) {
        if sync_mute_all_setting(&self.store, all) {
            if self.manager.draft.get("muteAll").and_then(Value::as_bool) == Some(all) {
                self.manager.draft.remove("muteAll");
            }
            if let Some(cfg) = &self.agent {
                let _ = cfg.notify_prefs();
            }
            cx.defer(crate::windows::notify_all);
        }
        if apply_mutes_to_workspaces(&mut self.state.workspaces, muted_workspaces) {
            self.changed(cx);
        }
    }

    /// Connect (or reconnect) an existing SSH container by id; returns Err when the container or its saved
    /// connection cannot be found. Re-attaches any active remote viewers to the new tap.
    fn connect_ssh_pane(&mut self, pane_id: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let found = self
            .state
            .workspaces
            .iter()
            .find_map(|w| w.container(pane_id).filter(|c| c.content.is_ssh_terminal()).map(|c| (c.content.connection_id.clone(), c.content.label.clone(), w.zoom(pane_id))));
        let Some((connection_id, label, zoom)) = found else {
            return Err("unknown_pane");
        };
        let conn = {
            let store = self.connections.lock().unwrap();
            connection_id
                .as_deref()
                .and_then(|cid| store.get(cid).cloned())
                .or_else(|| label.as_deref().and_then(|l| store.connections.iter().find(|c| c.label == l).cloned()))
        };
        let Some(conn) = conn else {
            return Err("unknown_connection");
        };
        self.ssh_errors.remove(pane_id);
        let spawned = crate::terminal::view::TerminalView::connect_ssh(self.ssh_params(&conn), self.host_key_checker_for(&conn));
        self.add_pane(pane_id.to_owned(), spawned, zoom, window, cx);
        self.set_password_offer(pane_id, &conn, cx);
        // If remote viewers already have this pane open, attach them to the fresh tap and re-apply size override.
        if let Some(viewers) = self.remote.term_viewers.get(pane_id).cloned()
            && !viewers.is_empty()
        {
            self.apply_remote_term_size(pane_id, cx);
            if let (Some(run), Some(pane)) = (&self.remote.running, self.panes.get(pane_id))
                && let Some(tap) = pane.view.read(cx).ssh_tap()
            {
                let (c, r) = pane.view.read(cx).grid_dims();
                for viewer_id in viewers.keys() {
                    let _ = run.tx.send(ToProducer::TermAttach {
                        pane_id: pane_id.to_owned(),
                        viewer_id: viewer_id.clone(),
                        tap: tap.clone(),
                        cols: c.clamp(10, 500) as u16,
                        rows: r.clamp(4, 200) as u16,
                    });
                }
            }
        }
        Ok(())
    }

    /// Recompute and apply the effective remote PTY size override for `pane_id` (None restores Mac size).
    fn apply_remote_term_size(&self, pane_id: &str, cx: &mut Context<Self>) {
        let wanted = self.remote.term_viewers.get(pane_id).and_then(|vs| vs.values().flatten().copied().next());
        if let Some(pane) = self.panes.get(pane_id) {
            pane.view.update(cx, |v, cx| v.set_remote_size(wanted, cx));
        }
    }

    /// Interactive SSH terminal stream control from the relay.
    fn remote_term(&mut self, req: TermReq, window: &mut Window, cx: &mut Context<Self>) {
        let control = self.remote.cfg.env(&self.env_id).control;
        let is_ssh = |this: &Self, pane_id: &str| {
            this.state.workspaces.iter().any(|w| w.container(pane_id).is_some_and(|c| c.content.is_ssh_terminal()))
        };
        match req {
            TermReq::Open { viewer_id, pane_id, cols, rows } => {
                if !is_ssh(self, &pane_id) {
                    return;
                }
                // Lazily connect an SSH pane from an unvisited workspace when opened from the phone.
                if !self.panes.contains_key(&pane_id) && !self.ssh_errors.contains_key(&pane_id) {
                    let _ = self.connect_ssh_pane(&pane_id, window, cx);
                }
                let size = if control { cols.zip(rows) } else { None };
                self.remote.term_viewers.entry(pane_id.clone()).or_default().insert(viewer_id.clone(), size);
                self.apply_remote_term_size(&pane_id, cx);
                if let (Some(run), Some(pane)) = (&self.remote.running, self.panes.get(&pane_id))
                    && let Some(tap) = pane.view.read(cx).ssh_tap()
                {
                    let (c, r) = pane.view.read(cx).grid_dims();
                    let _ = run.tx.send(ToProducer::TermAttach {
                        pane_id,
                        viewer_id,
                        tap,
                        cols: c.clamp(10, 500) as u16,
                        rows: r.clamp(4, 200) as u16,
                    });
                }
            }
            TermReq::Close { viewer_id, pane_id } => {
                let empty = if let Some(vs) = self.remote.term_viewers.get_mut(&pane_id) {
                    vs.remove(&viewer_id);
                    vs.is_empty()
                } else {
                    true
                };
                if empty {
                    self.remote.term_viewers.remove(&pane_id);
                    if let Some(run) = &self.remote.running {
                        let _ = run.tx.send(ToProducer::TermDetach { pane_id: pane_id.clone() });
                    }
                }
                self.apply_remote_term_size(&pane_id, cx);
            }
            TermReq::Input { pane_id, bytes } => {
                if !control || !is_ssh(self, &pane_id) {
                    return;
                }
                if let Some(pane) = self.panes.get(&pane_id) {
                    pane.view.update(cx, |v, _| v.write_input(bytes));
                }
            }
            TermReq::Resize { viewer_id, pane_id, cols, rows } => {
                if !control || !is_ssh(self, &pane_id) {
                    return;
                }
                let size = if cols == 0 || rows == 0 { None } else { Some((cols, rows)) };
                if let Some(vs) = self.remote.term_viewers.get_mut(&pane_id) {
                    vs.insert(viewer_id, size);
                }
                self.apply_remote_term_size(&pane_id, cx);
            }
            TermReq::ResetAll => {
                let panes: Vec<String> = self.remote.term_viewers.drain().map(|(p, _)| p).collect();
                for p in panes {
                    if let Some(pane) = self.panes.get(&p) {
                        pane.view.update(cx, |v, cx| v.set_remote_size(None, cx));
                    }
                }
            }
        }
    }

    /// A command from the web: gated, then typed into the session's pane; always answered. A `permission` or
    /// `answer` must match the session's current pending (Claude Code only); its keys are typed one step at a
    /// time, and `ok` means queued, not confirmed.
    fn remote_cmd(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = &self.remote.running else { return };
        let tx = run.tx.clone();
        let control = self.remote.cfg.env(&self.env_id).control;
        if let Action::Spawn { workspace_id, launcher } = &cmd.action {
            let result = self.remote_spawn(control, workspace_id, launcher, window, cx);
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result(&cmd.id, result)));
            return;
        }
        if let Action::SpawnSsh { workspace_id, connection_id } = &cmd.action {
            let result = self.remote_spawn_ssh(control, workspace_id, connection_id, window, cx);
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result_data(&cmd.id, result)));
            self.remote_sync(cx);
            return;
        }
        if let Action::SshReconnect { pane_id } = &cmd.action {
            let result = if !control { Err("control_disabled") } else { self.connect_ssh_pane(pane_id, window, cx) };
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result(&cmd.id, result)));
            self.remote_sync(cx);
            return;
        }
        if let Action::Close { pane_id } = &cmd.action {
            // Only a pane the phone is shown (agent, SSH, or browser pane), never any other of the window's.
            let is_ssh = self.state.workspaces.iter().any(|w| w.container(pane_id).is_some_and(|c| c.content.is_ssh_terminal()));
            let is_browser = self
                .state
                .workspaces
                .iter()
                .any(|w| w.container(pane_id).is_some_and(|c| c.content.kind == crate::model::workspace::ContentType::Browser));
            let listed = (self.remote.pane_sessions.contains_key(pane_id) || is_ssh || is_browser)
                && self.state.workspaces.iter().any(|w| w.container(pane_id).is_some());
            let result = messages::gate_close(control, listed);
            if result.is_ok() {
                log::info!("[remote] env={}: closing {pane_id}", self.env_id);
                self.remote.term_viewers.remove(pane_id);
                self.remote.browser_viewers.remove(pane_id);
                self.remote.browser_last_frame.remove(pane_id);
                self.remote.browser_in_flight.remove(pane_id);
                let _ = tx.send(ToProducer::TermDetach { pane_id: pane_id.clone() });
                self.close_pane(pane_id, cx);
            }
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result(&cmd.id, result)));
            self.remote_sync(cx);
            return;
        }
        if cmd.session_id.is_empty() {
            let result = self.remote_workspace_cmd(control, &cmd.action, window, cx);
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result_data(&cmd.id, result)));
            self.remote_sync(cx);
            return;
        }
        let published = run.sent.contains_key(&cmd.session_id);
        let pane_id = self.remote.sessions.get(&cmd.session_id).map(|k| k.pane.clone());
        let pane = pane_id.as_deref().and_then(|p| self.panes.get(p));
        let current = pane_id.as_deref().is_some_and(|p| self.remote_is_current(p, &cmd.session_id));
        let mut result = messages::gate(control, published, pane.is_some(), current);
        let (Ok(()), Some(pane_id)) = (result, pane_id) else {
            let _ = tx.send(ToProducer::CmdResult(messages::cmd_result(&cmd.id, result)));
            return;
        };
        match &cmd.action {
            Action::Prompt(_) => {
                let (text, submit) = messages::keystrokes(&cmd.action);
                log::info!("[remote] env={}: {} into {pane_id}", self.env_id, cmd.action.name());
                if let Some(pane) = self.panes.get(&pane_id) {
                    pane.view.update(cx, |v, _| {
                        if let Some(t) = text {
                            v.paste_text(t);
                        }
                        v.write_input(submit.to_vec());
                    });
                }
            }
            Action::Interrupt => {
                let has_pending = self.attention.activity(&pane_id).and_then(|a| a.pending.as_ref()).is_some();
                let steps = messages::interrupt_steps(has_pending);
                log::info!("[remote] env={}: interrupt into {pane_id} ({} Esc)", self.env_id, steps.len());
                let mut iter = steps.into_iter();
                if let (Some(first), Some(pane)) = (iter.next(), self.panes.get(&pane_id)) {
                    // Send the first Esc synchronously with zero dispatch delay.
                    pane.view.update(cx, |v, _| v.write_input(first));
                }
                let rest: Vec<Vec<u8>> = iter.collect();
                if !rest.is_empty() {
                    self.remote_type_steps_with_gap(pane_id, cmd.session_id.clone(), rest, INTERRUPT_ESC_GAP, true, cx);
                }
            }
            Action::Spawn { .. }
            | Action::SpawnSsh { .. }
            | Action::SshReconnect { .. }
            | Action::Close { .. }
            | Action::WsCreate { .. }
            | Action::WsRename { .. }
            | Action::WsFolder { .. }
            | Action::WsClose { .. }
            | Action::WsActivate { .. }
            | Action::ListDir { .. } => unreachable!("handled above"),
            Action::Permission { .. } | Action::Answer { .. } => {
                let steps = self.remote_pending_steps(&cmd, cx);
                result = steps.as_ref().map(|_| ()).map_err(|e| *e);
                if let Ok(steps) = steps {
                    let key = cmd.action.key().unwrap_or_default().to_owned();
                    self.remote.typed.insert(cmd.session_id.clone(), key);
                    log::info!("[remote] env={}: {} into {pane_id} ({} keys)", self.env_id, cmd.action.name(), steps.len());
                    self.remote_type_steps(pane_id, cmd.session_id.clone(), steps, cx);
                }
            }
        }
        let _ = tx.send(ToProducer::CmdResult(messages::cmd_result(&cmd.id, result)));
    }

    /// The workspace commands (remote/PROTOCOL.md "Workspace management"), as Lite's own UI does them, without its
    /// dialogs. Ok carries `data` (null: none). Names and folders were checked when the command was parsed.
    fn remote_workspace_cmd(&mut self, control: bool, action: &Action, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, &'static str> {
        let env = self.env_id.clone();
        let exists = |this: &Self, id: &str| this.state.workspaces.iter().any(|w| w.id == id);
        match action {
            Action::WsCreate { name, cwd } => {
                messages::gate_workspace(control, true)?;
                let id = self.push_workspace(name.clone(), cwd.clone());
                self.changed(cx);
                log::info!("[remote] env={env}: wsCreate {id}");
                Ok(serde_json::json!({ "workspaceId": id }))
            }
            Action::WsRename { workspace_id, name } => {
                messages::gate_workspace(control, exists(self, workspace_id))?;
                if let Some(ws) = self.state.workspaces.iter_mut().find(|w| w.id == *workspace_id) {
                    ws.name = name.clone();
                }
                self.changed(cx);
                log::info!("[remote] env={env}: wsRename {workspace_id}");
                Ok(Value::Null)
            }
            Action::WsFolder { workspace_id, cwd } => {
                messages::gate_workspace(control, exists(self, workspace_id))?;
                self.set_workspace_folder(workspace_id, Path::new(cwd));
                self.changed(cx);
                log::info!("[remote] env={env}: wsFolder {workspace_id}");
                Ok(Value::Null)
            }
            Action::WsClose { workspace_id } => {
                messages::gate_workspace(control, exists(self, workspace_id))?;
                log::info!("[remote] env={env}: wsClose {workspace_id}");
                self.close_workspace(workspace_id, window, cx);
                Ok(Value::Null)
            }
            Action::WsActivate { workspace_id } => {
                messages::gate_workspace(control, exists(self, workspace_id))?;
                log::info!("[remote] env={env}: wsActivate {workspace_id}");
                self.switch_workspace(workspace_id.clone(), window, cx);
                Ok(Value::Null)
            }
            Action::ListDir { path } => {
                messages::gate_workspace(control, true)?;
                let home = std::env::home_dir().unwrap_or_default();
                let home = std::fs::canonicalize(&home).unwrap_or(home);
                let listing = messages::list_dir(Path::new(path), &home);
                match &listing {
                    Ok(l) => log::info!("[remote] env={env}: listDir ({} dirs{})", l.dirs.len(), if l.truncated { ", truncated" } else { "" }),
                    Err(e) => log::info!("[remote] env={env}: listDir failed ({e})"),
                }
                listing.map(|l| l.to_json())
            }
            _ => Err("unknown_action"),
        }
    }

    /// The keys a `permission`/`answer` types, after checking it against the session's pending as published.
    fn remote_pending_steps(&self, cmd: &Cmd, cx: &App) -> Result<Vec<Vec<u8>>, &'static str> {
        let sessions = self.remote_sessions(cx);
        let s = sessions.get(&cmd.session_id).ok_or("unknown_session")?;
        let str_of = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let pending = &s["pending"];
        messages::pending_matches(&str_of(&s["agent"]), &str_of(&s["state"]), pending, &cmd.action)?;
        if self.remote.typed.get(&cmd.session_id).map(String::as_str) == cmd.action.key() {
            return Err("stale_pending");
        }
        match &cmd.action {
            Action::Permission { option, .. } => {
                let options: Vec<(u32, String)> = pending
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|o| Some((o.get("n")?.as_u64()? as u32, str_of(&o["label"]))))
                    .collect();
                messages::permission_steps(*option, &options)
            }
            Action::Answer { answers, .. } => {
                let pane = self.remote.sessions.get(&cmd.session_id).map(|k| k.pane.as_str()).unwrap_or_default();
                let call = self.attention.activity(pane).and_then(|a| a.pending.as_ref()).ok_or("stale_pending")?;
                if s["agent"] != "antigravity" {
                    return messages::answer_steps(call, answers);
                }
                let screen = self.panes.get(pane).map(|p| p.view.read(cx).screen_text()).unwrap_or_default();
                if !messages::antigravity_question_shows(&screen, call) {
                    return Err("stale_pending");
                }
                messages::antigravity_answer_steps(call, answers)
            }
            _ => Err("unknown_action"),
        }
    }

    /// `spawn`: a new local terminal in workspace `workspace_id`, in its working directory, beside its focused
    /// (else last) pane, without taking the focus or switching workspaces; started at once (also in a workspace
    /// that isn't shown, whose panes would otherwise start only when it is), persistent when terminals are. Its
    /// launcher is typed once the shell has drawn its prompt ([`Self::remote_type_launcher`]); Ok means the pane
    /// was created.
    fn remote_spawn(&mut self, control: bool, workspace_id: &str, launcher: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), &'static str> {
        let known = self.remote_launchers().iter().any(|l| l.cmd == launcher);
        let ws_ix = self.state.workspaces.iter().position(|w| w.id == workspace_id);
        messages::gate_spawn(control, known, ws_ix.is_some())?;
        let ws_ix = ws_ix.expect("gated");
        let id = crate::model::workspace::new_id("c");
        let ws = &mut self.state.workspaces[ws_ix];
        let cwd = ws.working_directory.clone().filter(|c| !c.trim().is_empty());
        let mut content = crate::model::workspace::ContainerContent::local_terminal(cwd.clone());
        // Started for its agent: the pane closes when the agent exits (see `remote_close_finished`).
        content.extra.insert(CLOSE_WITH_AGENT.into(), true.into());
        // Across the target's longer side, as a pane brought back from its chip is (when it is on screen).
        let bounds = self.pane_bounds.borrow();
        let direction = |target: &str| match bounds.get(target) {
            Some(b) if b.size.height > b.size.width => crate::model::layout::Direction::Vertical,
            _ => crate::model::layout::Direction::Horizontal,
        };
        ws.add_beside_focused(crate::model::workspace::Container { id: id.clone(), content }, direction);
        drop(bounds);
        // The container is in the workspace now: the persistent session's metadata names it.
        let spawned = crate::terminal::view::TerminalView::spawn_local(&id, cwd.map(PathBuf::from), self.agent_env(&id), self.ptyd_meta(&id));
        match spawned {
            Ok(spawned) => self.add_pane(id.clone(), spawned, None, window, cx),
            Err(e) => {
                // The pane stays, as one whose shell failed at startup does: tried again when its workspace shows.
                log::error!("[remote] env={}: starting a shell for {id}: {e:#}", self.env_id);
                self.changed(cx);
                return Err("open_failed");
            }
        }
        self.changed(cx);
        log::info!("[remote] env={}: spawn {launcher} in {id} (workspace {workspace_id})", self.env_id);
        self.remote_type_launcher(id, launcher.to_owned(), cx);
        Ok(())
    }

    /// `spawnSsh`: open a new SSH terminal pane in `workspace_id` for saved connection `connection_id`,
    /// connect immediately, and return `{ "paneId": id }`.
    fn remote_spawn_ssh(&mut self, control: bool, workspace_id: &str, connection_id: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, &'static str> {
        if !control {
            return Err("control_disabled");
        }
        let Some(ws_ix) = self.state.workspaces.iter().position(|w| w.id == workspace_id) else {
            return Err("unknown_workspace");
        };
        let Some(conn) = self.connections.lock().unwrap().get(connection_id).cloned() else {
            return Err("unknown_connection");
        };
        let id = crate::model::workspace::new_id("c");
        let content = crate::model::workspace::ContainerContent::ssh_terminal(&conn.id, &conn.label);
        let bounds = self.pane_bounds.borrow();
        let direction = |target: &str| match bounds.get(target) {
            Some(b) if b.size.height > b.size.width => crate::model::layout::Direction::Vertical,
            _ => crate::model::layout::Direction::Horizontal,
        };
        let ws = &mut self.state.workspaces[ws_ix];
        ws.add_beside_focused(crate::model::workspace::Container { id: id.clone(), content }, direction);
        ws.record_connection_use(&conn.id);
        drop(bounds);
        let spawned = crate::terminal::view::TerminalView::connect_ssh(self.ssh_params(&conn), self.host_key_checker_for(&conn));
        self.add_pane(id.clone(), spawned, None, window, cx);
        self.set_password_offer(&id, &conn, cx);
        self.changed(cx);
        log::info!("[remote] env={}: spawnSsh {} in {id} (workspace {workspace_id})", self.env_id, conn.label);
        Ok(serde_json::json!({ "paneId": id }))
    }

    /// Type `launcher` and Enter into a new pane once its shell is ready: its screen shows something (the prompt)
    /// and stayed the same for one look, or [`SHELL_READY_WAIT`] passed. Typed as the Resume button types its
    /// line, so the pane learns the launcher (agentResume) from it. Stops if the pane closes first.
    pub(crate) fn remote_type_launcher(&self, pane_id: String, launcher: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let mut last: Option<String> = None;
            loop {
                cx.background_executor().timer(SHELL_READY_TICK).await;
                let screen = this.update(cx, |view, cx| view.panes.get(&pane_id).map(|p| p.view.read(cx).screen_text()));
                let Ok(Some(screen)) = screen else {
                    log::info!("[remote] {pane_id}: closed before its launcher was typed");
                    return;
                };
                let drawn = !screen.trim().is_empty();
                if (drawn && last.as_deref() == Some(screen.as_str())) || started.elapsed() >= SHELL_READY_WAIT {
                    break;
                }
                last = drawn.then_some(screen);
            }
            let _ = this.update(cx, |view, cx| {
                if let Some(pane) = view.panes.get(&pane_id) {
                    pane.view.update(cx, |v, cx| v.type_text(&format!("{launcher}\r"), cx));
                }
            });
        })
        .detach();
    }

    /// Type `steps` into a pane ~120 ms apart, as a person would; stops when the pane closes or follows another
    /// session.
    fn remote_type_steps(&self, pane_id: String, session_id: String, steps: Vec<Vec<u8>>, cx: &mut Context<Self>) {
        self.remote_type_steps_with_gap(pane_id, session_id, steps, KEY_GAP, false, cx);
    }

    fn remote_type_steps_with_gap(&self, pane_id: String, session_id: String, steps: Vec<Vec<u8>>, gap: std::time::Duration, lead_gap: bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for (i, step) in steps.into_iter().enumerate() {
                if lead_gap || i > 0 {
                    cx.background_executor().timer(gap).await;
                }
                let typed = this.update(cx, |view, cx| {
                    let Some(pane) = view.panes.get(&pane_id) else { return false };
                    if !view.remote_is_current(&pane_id, &session_id) {
                        return false;
                    }
                    pane.view.update(cx, |v, _| v.write_input(step));
                    true
                });
                if !matches!(typed, Ok(true)) {
                    log::info!("[remote] {pane_id}: stopped typing (pane closed or session changed)");
                    break;
                }
            }
        })
        .detach();
    }

    // ── Settings → Remote's actions ─────────────────────────────────────────

    /// Open the browser on WorkOS's sign-in for this window's environment.
    pub(crate) fn remote_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = cx.try_global::<Hub>().cloned() else { return };
        let pkce = auth::Pkce::new();
        hub.logins.lock().unwrap_or_else(|e| e.into_inner()).begin(&self.env_id, &pkce, Instant::now());
        self.remote.login_started = Some(Instant::now());
        self.remote.login_error = None;
        cx.open_url(&auth::authorize_url(&auth::client_id(), &pkce));
        // Settings stops showing "waiting" when the login runs out.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(auth::LOGIN_TTL).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn remote_cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(hub) = cx.try_global::<Hub>() {
            hub.logins.lock().unwrap_or_else(|e| e.into_inner()).cancel(&self.env_id);
        }
        self.remote.login_started = None;
        cx.notify();
    }

    /// Forget this environment's sign-in (and stop streaming it).
    pub(crate) fn remote_sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(hub) = cx.try_global::<Hub>().cloned() else { return };
        hub.logins.lock().unwrap_or_else(|e| e.into_inner()).cancel(&self.env_id);
        self.remote.user = None;
        self.remote.login_started = None;
        self.remote.login_error = None;
        self.remote_stop();
        let (env, dir) = (self.env_id.clone(), hub.dir.clone());
        std::thread::spawn(move || {
            if let Some(k) = keys(&dir)
                && let Err(e) = auth::sign_out(&dir, &k, &env)
            {
                log::error!("remote: forgetting the sign-in: {e:#}");
            }
            bump();
        });
        cx.notify();
    }
}

/// The device name, read once.
fn device_name_cached() -> String {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(device_name).clone()
}

/// Resolve a hook's transcript path: use the hook's `transcript_path` (expanding a leading `~/`) when it is a
/// readable `.jsonl` under an agent home, else keep the session's cached path while it still exists, else look
/// it up by agent and real session id ([`messages::find_transcript`]).
/// For Antigravity, when a hook points at the compact `transcript.jsonl` (which truncates long replies with
/// `<truncated N bytes>`), prefer its sibling `transcript_full.jsonl` whenever it exists.
fn resolve_hook_transcript(
    hook_path: Option<&str>,
    cached: Option<&Path>,
    agent: &str,
    real_session_id: &str,
    home: &Path,
    extra_dirs: &[String],
) -> Option<PathBuf> {
    if let Some(raw) = hook_path {
        let mut candidate = tail::expand_tilde(raw, home);
        if agent == "antigravity" && candidate.file_name().and_then(|n| n.to_str()) == Some("transcript.jsonl") {
            let full = candidate.with_file_name("transcript_full.jsonl");
            if full.is_file() {
                candidate = full;
            }
        }
        if cached.is_some_and(|c| c == candidate) && candidate.is_file() {
            return Some(candidate);
        }
        if let Some(ok) = tail::allowed_transcript_with_extra(&candidate, home, extra_dirs) {
            return Some(ok);
        }
        if cached.is_none() {
            log::warn!(
                "[remote] hook transcript_path outside allowed folders ({raw}); falling back (agent={agent}, id={real_session_id}) — add its folder in Settings → Remote → Transcript folders"
            );
        }
    }
    if let Some(c) = cached.filter(|p| p.is_file()) {
        return Some(c.to_path_buf());
    }
    messages::find_transcript_with_extra(agent, real_session_id, home, extra_dirs)
}

/// Patch `app-settings.json` `"muteAll"` only when it differs from the saved value; returns true if written.
fn sync_mute_all_setting(store: &crate::model::store::Store, all: bool) -> bool {
    let current = store.app_settings().get("muteAll").and_then(Value::as_bool).unwrap_or(false);
    if current == all {
        return false;
    }
    if let Err(e) = store.patch_app_settings(&[("muteAll", all.into())]) {
        log::error!("[remote] saving muteAll: {e:#}");
        return false;
    }
    true
}

/// Sync each workspace's `extra["notifyMuted"]` against `muted_workspaces`; returns true only if anything changed.
fn apply_mutes_to_workspaces(workspaces: &mut [crate::model::workspace::Workspace], muted_workspaces: &HashSet<String>) -> bool {
    let mut changed = false;
    for ws in workspaces {
        let want = muted_workspaces.contains(&ws.id);
        let have = ws.extra.get("notifyMuted").and_then(Value::as_bool) == Some(true);
        if want != have {
            if want {
                ws.extra.insert("notifyMuted".into(), true.into());
            } else {
                ws.extra.remove("notifyMuted");
            }
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_mute_helpers_are_idempotent_without_echo() {
        let tmp = tempfile::tempdir().unwrap();
        let store = crate::model::store::Store::open(tmp.path().to_path_buf()).unwrap();
        // Default is unmuted: applying `all = false` is a no-op.
        assert!(!sync_mute_all_setting(&store, false));
        // Applying `all = true` writes once, repeating is a no-op (zero echo / loop).
        assert!(sync_mute_all_setting(&store, true));
        assert_eq!(store.app_settings().get("muteAll").and_then(Value::as_bool), Some(true));
        assert!(!sync_mute_all_setting(&store, true));
        // Turning back off writes once, repeating is a no-op.
        assert!(sync_mute_all_setting(&store, false));
        assert_eq!(store.app_settings().get("muteAll").and_then(Value::as_bool), Some(false));
        assert!(!sync_mute_all_setting(&store, false));

        // Workspace mute state syncs without spurious writes.
        let mut ws1 = crate::model::workspace::Workspace::new("One", None);
        ws1.id = "ws-1".into();
        let mut ws2 = crate::model::workspace::Workspace::new("Two", None);
        ws2.id = "ws-2".into();
        let mut list = vec![ws1, ws2];
        assert!(!apply_mutes_to_workspaces(&mut list, &HashSet::new()));
        let only_1 = HashSet::from(["ws-1".to_owned()]);
        assert!(apply_mutes_to_workspaces(&mut list, &only_1));
        assert_eq!(list[0].extra.get("notifyMuted").and_then(Value::as_bool), Some(true));
        assert!(list[1].extra.get("notifyMuted").is_none());
        // Re-applying identical set is a no-op.
        assert!(!apply_mutes_to_workspaces(&mut list, &only_1));
        // Moving mute from ws-1 to ws-2 updates both; ws-1 key is removed.
        let only_2 = HashSet::from(["ws-2".to_owned()]);
        assert!(apply_mutes_to_workspaces(&mut list, &only_2));
        assert!(list[0].extra.get("notifyMuted").is_none());
        assert_eq!(list[1].extra.get("notifyMuted").and_then(Value::as_bool), Some(true));
        assert!(!apply_mutes_to_workspaces(&mut list, &only_2));
    }

    #[test]
    fn resolve_hook_transcript_falls_back_when_hook_path_is_unusable() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let logs = home.join(".gemini/antigravity-cli/brain/conv-1/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let real_jsonl = logs.join("transcript_full.jsonl");
        std::fs::write(&real_jsonl, "{}\n").unwrap();
        let real_canon = real_jsonl.canonicalize().unwrap();

        // Missing path or non-.jsonl file (e.g. a `.db` / `.pb` / stale path from `agy`) falls back to find_transcript.
        let db = home.join(".gemini/antigravity-cli/conversations/conv-1.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        std::fs::write(&db, b"sqlite").unwrap();
        let missing = home.join(".gemini/antigravity-cli/brain/conv-1/transcript.jsonl");
        let outside = home.join("outside.jsonl");
        std::fs::write(&outside, "{}\n").unwrap();
        for bad in [db.to_str().unwrap(), missing.to_str().unwrap(), outside.to_str().unwrap()] {
            let resolved = resolve_hook_transcript(Some(bad), None, "antigravity", "conv-1", home, &[]).unwrap();
            assert_eq!(resolved.canonicalize().unwrap(), real_canon, "bad={bad}");
        }

        // An existing cached path is kept without being overwritten by a bad hook path.
        let kept = resolve_hook_transcript(Some(db.to_str().unwrap()), Some(&real_canon), "antigravity", "conv-1", home, &[]).unwrap();
        assert_eq!(kept, real_canon);

        // Leading `~/` pointing at a valid agent transcript is expanded and accepted.
        let tilde = "~/.gemini/antigravity-cli/brain/conv-1/.system_generated/logs/transcript_full.jsonl";
        let resolved = resolve_hook_transcript(Some(tilde), None, "antigravity", "conv-1", home, &[]).unwrap();
        assert_eq!(resolved, real_canon);

        // Compact `transcript.jsonl` (which truncates long replies) upgrades to sibling `transcript_full.jsonl`.
        let compact = logs.join("transcript.jsonl");
        std::fs::write(&compact, "{\"truncated_fields\":[\"content\"]}\n").unwrap();
        let upgraded = resolve_hook_transcript(Some(compact.to_str().unwrap()), None, "antigravity", "conv-1", home, &[]).unwrap();
        assert_eq!(upgraded, real_canon);

        // User-configured extra transcript folder unlocks a custom Claude config directory.
        let custom_dir = home.join("custom-claude");
        let custom_proj = custom_dir.join("projects/diamant");
        std::fs::create_dir_all(&custom_proj).unwrap();
        let custom_jsonl = custom_proj.join("sess-42.jsonl");
        std::fs::write(&custom_jsonl, "{}\n").unwrap();
        let custom_canon = custom_jsonl.canonicalize().unwrap();
        assert!(resolve_hook_transcript(Some(custom_jsonl.to_str().unwrap()), None, "claude", "sess-42", home, &[]).is_none());
        let extra = vec!["~/custom-claude".to_owned()];
        assert_eq!(resolve_hook_transcript(Some(custom_jsonl.to_str().unwrap()), None, "claude", "sess-42", home, &extra).unwrap(), custom_canon);
        assert_eq!(resolve_hook_transcript(None, None, "claude", "sess-42", home, &extra).unwrap().canonicalize().unwrap(), custom_canon);
    }
}
