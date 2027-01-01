use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::chat_rows::{ChatRow, chat_rows, grouped_chat_rows};
use crate::flows::{
    BacklogRequests, PaneFollower, Selection, SessionAlert, SpawnStatus, SpawnTickResult, SpawnTracker, TrackedCmd, TrackedCmdPhase,
    session_alert_ref,
};
use crate::items::{BACKLOG_CAP, merge_items};
use crate::protocol::{
    BrowserFrame, BrowserPane, CmdAction, CmdData, FwdMsg, Item, ProducerState, Resumable, Session, SlashCommand, SshPane, ToViewer,
};
use crate::push::MuteSet;
use crate::recent::{RecentSession, RecentWorkspace, recent_sessions_ref, recent_workspaces_ref};
use crate::view_cache::{VIEW_CACHE_MAX_BYTES, ViewCache};

pub const WORKSPACE_OTHER_ID: &str = "\0other";
/// Command results older than 10 minutes are pruned when new commands are recorded.
const CMD_KEEP_MS: f64 = 10.0 * 60_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ConnStatus {
    Connecting,
    Open,
    Reconnecting,
    SignedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum CmdPhase {
    Pending,
    Ok,
    Error,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CmdState {
    pub state: CmdPhase,
    pub error: Option<String>,
    pub data: Option<CmdData>,
    pub action: CmdAction,
    pub at: f64,
}

/// Composite lookup key for a session's items: `"<producerId>\n<sessionId>"`.
#[uniffi::export]
pub fn item_key(producer_id: &str, session_id: &str) -> String {
    format!("{producer_id}\n{session_id}")
}

/// What a syncing window sent since its snapshot or fresh hello.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SyncProgress {
    pub tree: bool,
    pub sessions: Vec<String>,
    pub commands: Vec<String>,
    pub ended: bool,
}

impl SyncProgress {
    fn insert_session(&mut self, sid: &str) {
        if !self.sessions.iter().any(|x| x == sid) {
            self.sessions.push(sid.to_string());
        }
    }

    fn insert_command(&mut self, sid: &str) {
        if !self.commands.iter().any(|x| x == sid) {
            self.commands.push(sid.to_string());
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ViewState {
    pub status: ConnStatus,
    pub producers: HashMap<String, ProducerState>,
    /// Items keyed by `item_key(producer_id, session_id)`.
    pub items: HashMap<String, Vec<Item>>,
    /// Keys whose backlog arrived since the last (re)connect; only these take `items` deltas.
    pub loaded: Vec<String>,
    pub cmds: HashMap<String, CmdState>,
    /// Counts backlog cache invalidations so the UI knows when to re-request `open`.
    pub resets: i32,
    /// Counts socket opens: a command sent before the latest open never gets its result.
    pub opens: i32,
    /// Windows currently answering a `sync` (between bare `snapshot`/fresh `hello` and `fwd synced`).
    pub syncing: HashMap<String, SyncProgress>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            status: ConnStatus::Connecting,
            producers: HashMap::new(),
            items: HashMap::new(),
            loaded: Vec::new(),
            cmds: HashMap::new(),
            resets: 0,
            opens: 0,
            syncing: HashMap::new(),
        }
    }
}

impl ViewState {
    fn mark_loaded(&mut self, key: String) {
        if !self.loaded.iter().any(|k| k == &key) {
            self.loaded.push(key);
        }
    }

    fn is_loaded(&self, key: &str) -> bool {
        self.loaded.iter().any(|k| k == key)
    }
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ViewAction {
    Msg { msg: ToViewer },
    Status { status: ConnStatus },
    CmdSent { id: String, action: CmdAction, at: f64 },
    Restore { cache: ViewCache },
}

/// Pure reducer over relay → viewer messages, connection status, sent commands, and cached state.
#[uniffi::export]
pub fn view_reducer(mut state: ViewState, action: ViewAction) -> ViewState {
    match action {
        ViewAction::Status { status } => {
            state.status = status;
            if status == ConnStatus::Open {
                state.opens += 1;
            } else {
                state.loaded.clear();
                state.resets += 1;
            }
            state
        }
        ViewAction::CmdSent { id, action, at } => {
            state.cmds.retain(|_, c| c.state == CmdPhase::Pending || at - c.at < CMD_KEEP_MS);
            state.cmds.insert(
                id,
                CmdState {
                    state: CmdPhase::Pending,
                    error: None,
                    data: None,
                    action,
                    at,
                },
            );
            state
        }
        ViewAction::Restore { cache } => {
            for c in cache.producers {
                if !state.producers.contains_key(&c.state.producer_id) {
                    let mut p = c.state;
                    p.online = false;
                    state.producers.insert(p.producer_id.clone(), p);
                }
            }
            for e in cache.items {
                let k = item_key(&e.producer_id, &e.session_id);
                if !state.items.contains_key(&k) && state.producers.contains_key(&e.producer_id) {
                    state.items.insert(k, e.items);
                }
            }
            state
        }
        ViewAction::Msg { msg } => apply_msg(state, msg),
    }
}

fn apply_msg(mut s: ViewState, msg: ToViewer) -> ViewState {
    match msg {
        ToViewer::Snapshot { producers: list } => {
            let mut producers: HashMap<String, ProducerState> = HashMap::new();
            let mut syncing: HashMap<String, SyncProgress> = HashMap::new();
            for mut np in list {
                if np.workspaces.is_empty() && np.sessions.is_empty() {
                    if let Some(prev) = s.producers.get(&np.producer_id) {
                        np.workspaces = prev.workspaces.clone();
                        np.sessions = prev.sessions.clone();
                        if np.commands.is_none() {
                            np.commands = prev.commands.clone();
                        }
                        if np.resumable.is_none() {
                            np.resumable = prev.resumable.clone();
                        }
                    }
                    syncing.insert(np.producer_id.clone(), SyncProgress::default());
                }
                producers.insert(np.producer_id.clone(), np);
            }
            for (pid, mut prev) in s.producers {
                if let std::collections::hash_map::Entry::Vacant(e) = producers.entry(pid) {
                    prev.online = false;
                    e.insert(prev);
                }
            }
            s.producers = producers;
            s.syncing = syncing;
            s.loaded.clear();
            s.resets += 1;
            s
        }
        ToViewer::Backlog {
            producer_id,
            session_id,
            items,
            append,
        } => {
            let k = item_key(&producer_id, &session_id);
            let prev = if append { s.items.remove(&k).unwrap_or_default() } else { Vec::new() };
            let merged = merge_items(prev, items, BACKLOG_CAP);
            s.items.insert(k.clone(), merged);
            s.mark_loaded(k);
            s
        }
        ToViewer::TermData { .. } | ToViewer::BrowserFrame { .. } | ToViewer::Mutes { .. } => s,
        ToViewer::Offline { producer_id } => {
            if let Some(p) = s.producers.get_mut(&producer_id) {
                p.online = false;
            }
            s.syncing.remove(&producer_id);
            s
        }
        ToViewer::Removed { producer_id } => {
            s.producers.remove(&producer_id);
            s.syncing.remove(&producer_id);
            let pre = format!("{producer_id}\n");
            s.items.retain(|k, _| !k.starts_with(&pre));
            s.loaded.retain(|k| !k.starts_with(&pre));
            s
        }
        ToViewer::CmdResult { id, ok, error, data } => {
            if let Some(c) = s.cmds.get_mut(&id) {
                c.state = if ok { CmdPhase::Ok } else { CmdPhase::Error };
                c.error = error;
                if data.is_some() {
                    c.data = data;
                }
            }
            s
        }
        ToViewer::Fwd { producer_id, msg } => apply_fwd(s, &producer_id, msg),
    }
}

fn apply_fwd(mut s: ViewState, pid: &str, msg: FwdMsg) -> ViewState {
    match msg {
        FwdMsg::Hello { hello: h } => {
            let prev = s.producers.get(pid).cloned();
            let fresh = prev.as_ref().is_none_or(|p| !p.online);
            let v = h.v.or_else(|| if fresh { None } else { prev.as_ref().and_then(|p| p.v) });
            let p = ProducerState {
                producer_id: pid.to_string(),
                device_id: h.device_id,
                device_name: h.device_name,
                env_id: h.env_id,
                env_name: h.env_name,
                online: true,
                control: h.control,
                workspaces: prev.as_ref().map(|p| p.workspaces.clone()).unwrap_or_default(),
                sessions: prev.as_ref().map(|p| p.sessions.clone()).unwrap_or_default(),
                launchers: h.launchers,
                ssh_connections: h.ssh_connections,
                commands: prev.as_ref().and_then(|p| p.commands.clone()),
                resumable: prev.as_ref().and_then(|p| p.resumable.clone()),
                files: h.files,
                uploads: h.uploads,
                ssh: h.ssh,
                browser: h.browser,
                v,
            };
            s.producers.insert(pid.to_string(), p);
            if fresh {
                let pre = format!("{pid}\n");
                s.loaded.retain(|k| !k.starts_with(&pre));
                s.resets += 1;
                s.syncing.insert(pid.to_string(), SyncProgress::default());
            }
            s
        }
        FwdMsg::Synced => {
            let Some(seen) = s.syncing.get_mut(pid) else {
                return s;
            };
            if !seen.tree && !seen.ended {
                seen.ended = true;
                return s;
            }
            let Some(seen) = s.syncing.remove(pid) else {
                return s;
            };
            let seen_sessions: HashSet<String> = seen.sessions.into_iter().collect();
            let seen_commands: HashSet<String> = seen.commands.into_iter().collect();
            let drop_ids: HashSet<String> = if let Some(p) = s.producers.get_mut(pid) {
                let kept: HashSet<String> = p
                    .sessions
                    .iter()
                    .map(|x| x.id.clone())
                    .filter(|id| seen_sessions.contains(id))
                    .collect();
                if let Some(cmds) = &mut p.commands {
                    cmds.retain(|k, _| kept.contains(k) && seen_commands.contains(k));
                }
                if let Some(res) = &mut p.resumable {
                    res.retain(|k, _| kept.contains(k) && seen_commands.contains(k));
                }
                p.sessions
                    .iter()
                    .map(|x| x.id.clone())
                    .filter(|id| !seen_sessions.contains(id))
                    .collect()
            } else {
                return s;
            };
            if drop_ids.is_empty() {
                s
            } else {
                drop_sessions(s, pid, drop_ids)
            }
        }
        FwdMsg::Tree { workspaces } => {
            if let Some(p) = s.producers.get_mut(pid) {
                p.workspaces = workspaces;
            }
            if let Some(sync) = s.syncing.get_mut(pid) {
                sync.tree = true;
            }
            s
        }
        FwdMsg::Control { control } => {
            if let Some(p) = s.producers.get_mut(pid) {
                p.control = control;
            }
            s
        }
        FwdMsg::Session { session } => {
            let Some(p) = s.producers.get_mut(pid) else {
                return s;
            };
            let sid = session.id.clone();
            if let Some(existing) = p.sessions.iter_mut().find(|x| x.id == sid) {
                *existing = session;
            } else {
                p.sessions.insert(0, session);
            }
            if let Some(sync) = s.syncing.get_mut(pid) {
                sync.insert_session(&sid);
            }
            s
        }
        FwdMsg::Gone { session_id } => {
            let mut ids: HashSet<String> = HashSet::new();
            ids.insert(session_id.clone());
            if let Some(p) = s.producers.get(pid) {
                for x in &p.sessions {
                    if x.parent_id.as_deref() == Some(session_id.as_str()) {
                        ids.insert(x.id.clone());
                    }
                }
            }
            drop_sessions(s, pid, ids)
        }
        FwdMsg::Commands {
            session_id,
            commands,
            resumable,
        } => {
            let Some(p) = s.producers.get_mut(pid) else {
                return s;
            };
            if let Some(r_list) = resumable {
                p.resumable.get_or_insert_with(HashMap::new).insert(session_id.clone(), r_list);
            } else if let Some(r_map) = &mut p.resumable {
                r_map.remove(&session_id);
            }
            p.commands.get_or_insert_with(HashMap::new).insert(session_id.clone(), commands);
            if let Some(sync) = s.syncing.get_mut(pid) {
                sync.insert_command(&session_id);
            }
            s
        }
        FwdMsg::Items { session_id, reset, items } => {
            let k = item_key(pid, &session_id);
            if reset {
                s.items.insert(k.clone(), merge_items(Vec::new(), items, BACKLOG_CAP));
                s.mark_loaded(k);
                return s;
            }
            if !s.is_loaded(&k) {
                return s;
            }
            let prev = s.items.remove(&k).unwrap_or_default();
            s.items.insert(k, merge_items(prev, items, BACKLOG_CAP));
            s
        }
    }
}

fn drop_sessions(mut s: ViewState, pid: &str, mut ids: HashSet<String>) -> ViewState {
    if let Some(p) = s.producers.get(pid) {
        for x in &p.sessions {
            if x.parent_id.as_ref().is_some_and(|parent| ids.contains(parent)) {
                ids.insert(x.id.clone());
            }
        }
    }
    if let Some(p) = s.producers.get_mut(pid) {
        p.sessions.retain(|x| !ids.contains(&x.id));
        if let Some(cmds) = &mut p.commands {
            cmds.retain(|k, _| !ids.contains(k));
        }
        if let Some(res) = &mut p.resumable {
            res.retain(|k, _| !ids.contains(k));
        }
    }
    if let Some(sync) = s.syncing.get_mut(pid) {
        sync.sessions.retain(|id| !ids.contains(id));
    }
    let keys: HashSet<String> = ids.iter().map(|id| item_key(pid, id)).collect();
    s.items.retain(|k, _| !keys.contains(k));
    s.loaded.retain(|k| !keys.contains(k));
    s
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ViewAlertEvent {
    pub selection: Selection,
    pub session: Session,
    pub alert: SessionAlert,
}

/// Evaluates whether `msg` triggers a notification based on the state `before` applying it:
/// suppressed for sessions re-sent while their window syncs (stale cached state).
#[uniffi::export]
pub fn view_alert(before: ViewState, msg: ToViewer) -> Option<ViewAlertEvent> {
    view_alert_ref(&before, &msg)
}

pub(crate) fn view_alert_ref(before: &ViewState, msg: &ToViewer) -> Option<ViewAlertEvent> {
    let ToViewer::Fwd {
        producer_id,
        msg: FwdMsg::Session { session: next },
    } = msg
    else {
        return None;
    };
    if let Some(sync) = before.syncing.get(producer_id)
        && !sync.sessions.iter().any(|id| id == &next.id)
    {
        return None;
    }
    let previous = before
        .producers
        .get(producer_id)
        .and_then(|p| p.sessions.iter().find(|x| x.id == next.id));
    let alert = session_alert_ref(previous, next)?;
    Some(ViewAlertEvent {
        selection: Selection {
            producer_id: producer_id.clone(),
            session_id: next.id.clone(),
        },
        session: next.clone(),
        alert,
    })
}

// ── Tree grouping (device → env → workspace → pane → sessions) ───────────────

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PaneNode {
    pub id: String,
    pub title: String,
    /// Newest first; subagent sessions are in `subs`.
    pub sessions: Vec<Session>,
    /// Subagent sessions by parent id: running first, then newest first.
    pub subs: HashMap<String, Vec<Session>>,
    pub waiting: i32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkspaceNode {
    pub id: String,
    pub name: String,
    pub cwd: Option<String>,
    pub active: bool,
    pub panes: Vec<PaneNode>,
    pub ssh_panes: Vec<SshPane>,
    pub browser_panes: Vec<BrowserPane>,
    pub waiting: i32,
    /// `false` for the synthetic `"Other"` group of sessions whose pane is not in the tree.
    pub real: bool,
    /// Sessions shown as rows (subagents not counted).
    pub session_count: i32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EnvNode {
    pub producer: ProducerState,
    pub workspaces: Vec<WorkspaceNode>,
    pub waiting: i32,
    pub session_count: i32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceNode {
    pub device_id: String,
    pub device_name: String,
    pub envs: Vec<EnvNode>,
    pub waiting: i32,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SplitSubsResult {
    pub running: Vec<Session>,
    pub finished: Vec<Session>,
}

/// Splits a parent's subagent sessions into running (always shown) and finished (folded).
/// An ended parent's transcript is no longer read, so none of its subagents counts as running.
#[uniffi::export]
pub fn split_subs(subs: Vec<Session>, parent: Option<Session>) -> SplitSubsResult {
    if parent.as_ref().is_some_and(|p| p.state == "ended") {
        return SplitSubsResult {
            running: Vec::new(),
            finished: subs,
        };
    }
    let mut running = Vec::new();
    let mut finished = Vec::new();
    for s in subs {
        if s.state == "working" {
            running.push(s);
        } else {
            finished.push(s);
        }
    }
    SplitSubsResult { running, finished }
}

fn cmp_newest_first(a: &Session, b: &Session) -> std::cmp::Ordering {
    if a.started_at != b.started_at {
        b.started_at.total_cmp(&a.started_at)
    } else {
        b.updated_at.total_cmp(&a.updated_at)
    }
}

fn cmp_running_first(a: &Session, b: &Session) -> std::cmp::Ordering {
    let ra = a.state == "working";
    let rb = b.state == "working";
    if ra != rb {
        return rb.cmp(&ra);
    }
    cmp_newest_first(a, b)
}

fn cmp_locale_like(a: &str, b: &str) -> std::cmp::Ordering {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    al.cmp(&bl).then_with(|| a.cmp(b))
}

#[uniffi::export]
pub fn build_tree(producers: HashMap<String, ProducerState>) -> Vec<DeviceNode> {
    build_tree_ref(&producers)
}

pub(crate) fn build_tree_ref(producers: &HashMap<String, ProducerState>) -> Vec<DeviceNode> {
    let mut devices: Vec<DeviceNode> = Vec::new();
    let mut device_index: HashMap<String, usize> = HashMap::new();

    let mut prods: Vec<&ProducerState> = producers.values().collect();
    prods.sort_by(|a, b| {
        cmp_locale_like(&a.device_name, &b.device_name)
            .then_with(|| cmp_locale_like(&a.env_name, &b.env_name))
            .then_with(|| a.producer_id.cmp(&b.producer_id))
    });

    for p in prods {
        let mut by_id: HashMap<&str, &Session> = HashMap::new();
        for x in &p.sessions {
            by_id.entry(x.id.as_str()).or_insert(x);
        }
        let is_sub = |x: &Session| -> bool {
            x.parent_id
                .as_deref()
                .is_some_and(|parent| parent != x.id.as_str() && by_id.contains_key(parent))
        };

        let mut subs_of: HashMap<String, Vec<Session>> = HashMap::new();
        for x in &p.sessions {
            if is_sub(x)
                && let Some(parent) = &x.parent_id
            {
                subs_of.entry(parent.clone()).or_default().push(x.clone());
            }
        }
        for list in subs_of.values_mut() {
            list.sort_by(cmp_running_first);
        }

        let subs_for = |list: &[Session]| -> HashMap<String, Vec<Session>> {
            let mut out = HashMap::new();
            for x in list {
                if let Some(subs) = subs_of.get(&x.id) {
                    out.insert(x.id.clone(), subs.clone());
                }
            }
            out
        };

        let top: Vec<&Session> = p.sessions.iter().filter(|x| !is_sub(x)).collect();
        let mut placed: HashSet<String> = HashSet::new();
        let mut workspaces: Vec<WorkspaceNode> = Vec::new();

        for w in &p.workspaces {
            let mut panes: Vec<PaneNode> = Vec::new();
            for pane in &w.panes {
                let mut sessions: Vec<Session> = Vec::new();
                for sid in &pane.session_ids {
                    if let Some(&sess) = by_id.get(sid.as_str())
                        && !is_sub(sess)
                        && placed.insert(sid.clone())
                    {
                        sessions.push(sess.clone());
                    }
                }
                for &sess in &top {
                    if sess.pane_id == pane.id && placed.insert(sess.id.clone()) {
                        sessions.push(sess.clone());
                    }
                }
                if sessions.is_empty() {
                    continue;
                }
                // Rust's `slice::sort_by` is guaranteed stable (matching JS/Swift `stableSorted`).
                sessions.sort_by(cmp_newest_first);
                let waiting = sessions.iter().filter(|s| s.state == "waiting").count() as i32;
                let subs = subs_for(&sessions);
                panes.push(PaneNode {
                    id: pane.id.clone(),
                    title: pane.title.clone(),
                    sessions,
                    subs,
                    waiting,
                });
            }
            let waiting: i32 = panes.iter().map(|pn| pn.waiting).sum();
            let session_count: i32 = panes.iter().map(|pn| pn.sessions.len() as i32).sum();
            workspaces.push(WorkspaceNode {
                id: w.id.clone(),
                name: w.name.clone(),
                cwd: w.cwd.clone(),
                active: w.active,
                panes,
                ssh_panes: w.ssh_panes.clone(),
                browser_panes: w.browser_panes.clone(),
                waiting,
                real: true,
                session_count,
            });
        }

        // Sessions whose pane is not (yet) in the tree.
        let mut rest: Vec<Session> = top.iter().filter(|s| !placed.contains(&s.id)).map(|&s| s.clone()).collect();
        rest.sort_by(cmp_newest_first);
        if !rest.is_empty() {
            let mut order: Vec<String> = Vec::new();
            let mut pane_map: HashMap<String, PaneNode> = HashMap::new();
            for sess in rest {
                let entry = pane_map.entry(sess.pane_id.clone()).or_insert_with(|| {
                    order.push(sess.pane_id.clone());
                    PaneNode {
                        id: sess.pane_id.clone(),
                        title: "Pane".to_string(),
                        sessions: Vec::new(),
                        subs: HashMap::new(),
                        waiting: 0,
                    }
                });
                if let Some(subs) = subs_of.get(&sess.id) {
                    entry.subs.insert(sess.id.clone(), subs.clone());
                }
                if sess.state == "waiting" {
                    entry.waiting += 1;
                }
                entry.sessions.push(sess);
            }
            let list: Vec<PaneNode> = order.into_iter().filter_map(|id| pane_map.remove(&id)).collect();
            let waiting: i32 = list.iter().map(|pn| pn.waiting).sum();
            let session_count: i32 = list.iter().map(|pn| pn.sessions.len() as i32).sum();
            workspaces.push(WorkspaceNode {
                id: WORKSPACE_OTHER_ID.to_string(),
                name: "Other".to_string(),
                cwd: None,
                active: false,
                panes: list,
                ssh_panes: Vec::new(),
                browser_panes: Vec::new(),
                waiting,
                real: false,
                session_count,
            });
        }

        let waiting: i32 = workspaces.iter().map(|w| w.waiting).sum();
        let env = EnvNode {
            producer: p.clone(),
            workspaces,
            waiting,
            session_count: top.len() as i32,
        };
        if let Some(&idx) = device_index.get(&p.device_id) {
            devices[idx].waiting += env.waiting;
            devices[idx].online = devices[idx].online || p.online;
            devices[idx].envs.push(env);
        } else {
            device_index.insert(p.device_id.clone(), devices.len());
            devices.push(DeviceNode {
                device_id: p.device_id.clone(),
                device_name: p.device_name.clone(),
                waiting: env.waiting,
                online: p.online,
                envs: vec![env],
            });
        }
    }

    devices
}

// ── Thread-safe UniFFI ViewStore object ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActiveSshPane {
    pub producer_id: String,
    pub pane_id: String,
    pub cols: Option<i32>,
    pub rows: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TermDataEvent {
    pub producer_id: String,
    pub pane_id: String,
    pub data: Vec<u8>,
    pub reset: bool,
    pub cols: Option<i32>,
    pub rows: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FrameResult {
    pub decoded: bool,
    pub alert: Option<ViewAlertEvent>,
    /// True when `alert` is present and the session is neither `watched` on the Mac nor muted.
    pub should_notify: bool,
    pub term_data: Option<TermDataEvent>,
    pub browser_frame: Option<BrowserFrame>,
    /// Present when a `ToViewer::Mutes` frame updated the store's mute set (sync UI & persist without re-PUTting).
    pub mutes_updated: Option<MuteSet>,
    pub resets: i32,
}

#[derive(Default)]
struct ViewStoreInner {
    state: ViewState,
    mutes: MuteSet,
    pane_follower: PaneFollower,
    spawn_tracker: SpawnTracker,
    backlog_requests: BacklogRequests,
    active_ssh: HashMap<String, ActiveSshPane>,
    last_online: HashMap<String, f64>,
    opened: HashMap<String, f64>,
}

/// Thread-safe viewer state store exported across UniFFI (`Arc<ViewStore>` with internal `Mutex`).
/// Manages producers, workspaces, sessions, active SSH terminals, alerts, mutes, pending dialogs,
/// live transcript updates, pane following, spawn hints, and cache export/restore.
#[derive(uniffi::Object)]
pub struct ViewStore {
    inner: Mutex<ViewStoreInner>,
}

impl Default for ViewStore {
    fn default() -> Self {
        Self {
            inner: Mutex::new(ViewStoreInner::default()),
        }
    }
}

#[uniffi::export]
impl ViewStore {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Decodes a raw JSON server frame and applies it atomically to the store.
    pub fn apply_frame(&self, json: String) -> FrameResult {
        let Some(msg) = ToViewer::decode_str(&json) else {
            let guard = self.inner.lock().expect("ViewStore mutex poisoned");
            return FrameResult {
                decoded: false,
                alert: None,
                should_notify: false,
                term_data: None,
                browser_frame: None,
                mutes_updated: None,
                resets: guard.state.resets,
            };
        };
        self.apply_message(msg)
    }

    /// Applies an already-decoded `ToViewer` message atomically to the store.
    pub fn apply_message(&self, msg: ToViewer) -> FrameResult {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let alert = view_alert_ref(&guard.state, &msg);
        let should_notify = alert.as_ref().is_some_and(|a| {
            a.session.watched != Some(true) && !guard.mutes.is_muted(&a.selection.producer_id, &a.session)
        });
        let mutes_updated = match &msg {
            ToViewer::Mutes { mutes } => {
                guard.mutes = mutes.clone();
                Some(mutes.clone())
            }
            _ => None,
        };
        let term_data = match &msg {
            ToViewer::TermData {
                producer_id,
                pane_id,
                data,
                reset,
                cols,
                rows,
            } => {
                let k = item_key(producer_id, pane_id);
                if let Some(active) = guard.active_ssh.get_mut(&k) {
                    if cols.is_some() {
                        active.cols = *cols;
                    }
                    if rows.is_some() {
                        active.rows = *rows;
                    }
                }
                Some(TermDataEvent {
                    producer_id: producer_id.clone(),
                    pane_id: pane_id.clone(),
                    data: data.clone(),
                    reset: *reset,
                    cols: *cols,
                    rows: *rows,
                })
            }
            _ => None,
        };
        let browser_frame = match &msg {
            ToViewer::BrowserFrame { frame } => Some(frame.clone()),
            _ => None,
        };
        let next = view_reducer(std::mem::take(&mut guard.state), ViewAction::Msg { msg });
        guard.state = next;
        FrameResult {
            decoded: true,
            alert,
            should_notify,
            term_data,
            browser_frame,
            mutes_updated,
            resets: guard.state.resets,
        }
    }

    pub fn set_status(&self, status: ConnStatus) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let next = view_reducer(std::mem::take(&mut guard.state), ViewAction::Status { status });
        guard.state = next;
    }

    pub fn record_cmd_sent(&self, id: String, action: CmdAction, at_ms: f64) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let next = view_reducer(std::mem::take(&mut guard.state), ViewAction::CmdSent { id, action, at: at_ms });
        guard.state = next;
    }

    pub fn status(&self) -> ConnStatus {
        self.inner.lock().expect("ViewStore mutex poisoned").state.status
    }

    pub fn snapshot_state(&self) -> ViewState {
        self.inner.lock().expect("ViewStore mutex poisoned").state.clone()
    }

    pub fn tree(&self) -> Vec<DeviceNode> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        build_tree_ref(&guard.state.producers)
    }

    pub fn recent(&self, limit: u32) -> Vec<RecentSession> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        recent_sessions_ref(&guard.state.producers, limit as usize)
    }

    pub fn recent_workspaces(&self, limit: u32) -> Vec<RecentWorkspace> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        recent_workspaces_ref(&guard.state.producers, limit as usize)
    }

    pub fn producer(&self, producer_id: String) -> Option<ProducerState> {
        self.inner
            .lock()
            .expect("ViewStore mutex poisoned")
            .state
            .producers
            .get(&producer_id)
            .cloned()
    }

    pub fn producers(&self) -> Vec<ProducerState> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let mut out: Vec<ProducerState> = guard.state.producers.values().cloned().collect();
        out.sort_by(|a, b| a.producer_id.cmp(&b.producer_id));
        out
    }

    pub fn session(&self, producer_id: String, session_id: String) -> Option<Session> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .producers
            .get(&producer_id)?
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .cloned()
    }

    pub fn items(&self, producer_id: String, session_id: String) -> Vec<Item> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .items
            .get(&item_key(&producer_id, &session_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn chat_rows(&self, producer_id: String, session_id: String) -> Vec<ChatRow> {
        let list = self.items(producer_id, session_id);
        chat_rows(list)
    }

    pub fn grouped_chat_rows(&self, producer_id: String, session_id: String) -> Vec<ChatRow> {
        let list = self.items(producer_id, session_id);
        grouped_chat_rows(list)
    }

    pub fn is_loaded(&self, producer_id: String, session_id: String) -> bool {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard.state.is_loaded(&item_key(&producer_id, &session_id))
    }

    pub fn cmd_state(&self, id: String) -> Option<CmdState> {
        self.inner.lock().expect("ViewStore mutex poisoned").state.cmds.get(&id).cloned()
    }

    /// Online windows whose Lite protocol version is older than `CURRENT_PROTOCOL_V` (for old-Lite update banners).
    pub fn outdated_producers(&self) -> Vec<ProducerState> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let mut out: Vec<ProducerState> = guard
            .state
            .producers
            .values()
            .filter(|p| p.is_outdated())
            .cloned()
            .collect();
        out.sort_by(|a, b| a.producer_id.cmp(&b.producer_id));
        out
    }

    /// Total count of top-level waiting sessions across all devices.
    pub fn waiting_count(&self) -> i32 {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        build_tree_ref(&guard.state.producers).into_iter().map(|d| d.waiting).sum()
    }

    pub fn commands_for(&self, producer_id: String, session_id: String) -> Vec<SlashCommand> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .producers
            .get(&producer_id)
            .and_then(|p| p.commands.as_ref())
            .and_then(|m| m.get(&session_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn resumable_for(&self, producer_id: String, session_id: String) -> Option<Vec<Resumable>> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .producers
            .get(&producer_id)
            .and_then(|p| p.resumable.as_ref())
            .and_then(|m| m.get(&session_id))
            .cloned()
    }

    /// All SSH terminal panes advertised in the given window's workspace tree.
    pub fn ssh_panes(&self, producer_id: String) -> Vec<SshPane> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .producers
            .get(&producer_id)
            .map(|p| p.workspaces.iter().flat_map(|w| w.ssh_panes.iter().cloned()).collect())
            .unwrap_or_default()
    }

    /// All embedded browser panes advertised in the given window's workspace tree.
    pub fn browser_panes(&self, producer_id: String) -> Vec<BrowserPane> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .state
            .producers
            .get(&producer_id)
            .map(|p| p.workspaces.iter().flat_map(|w| w.browser_panes.iter().cloned()).collect())
            .unwrap_or_default()
    }

    pub fn mark_ssh_open(&self, producer_id: String, pane_id: String, cols: Option<i32>, rows: Option<i32>) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let k = item_key(&producer_id, &pane_id);
        guard.active_ssh.insert(
            k,
            ActiveSshPane {
                producer_id,
                pane_id,
                cols,
                rows,
            },
        );
    }

    pub fn mark_ssh_closed(&self, producer_id: String, pane_id: String) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard.active_ssh.remove(&item_key(&producer_id, &pane_id));
    }

    pub fn active_ssh_panes(&self) -> Vec<ActiveSshPane> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let mut out: Vec<ActiveSshPane> = guard.active_ssh.values().cloned().collect();
        out.sort_by(|a, b| a.producer_id.cmp(&b.producer_id).then_with(|| a.pane_id.cmp(&b.pane_id)));
        out
    }

    pub fn set_mutes(&self, mutes: MuteSet) {
        self.inner.lock().expect("ViewStore mutex poisoned").mutes = mutes;
    }

    pub fn mutes(&self) -> MuteSet {
        self.inner.lock().expect("ViewStore mutex poisoned").mutes.clone()
    }

    pub fn set_all_muted(&self, muted: bool) {
        self.inner.lock().expect("ViewStore mutex poisoned").mutes.set_all(muted);
    }

    pub fn set_workspace_muted(&self, producer_id: String, workspace_id: String, muted: bool) {
        self.inner
            .lock()
            .expect("ViewStore mutex poisoned")
            .mutes
            .set_workspace(producer_id, workspace_id, muted);
    }

    pub fn set_session_muted(&self, producer_id: String, session_id: String, muted: bool) {
        self.inner
            .lock()
            .expect("ViewStore mutex poisoned")
            .mutes
            .set_session(producer_id, session_id, muted);
    }

    pub fn is_session_muted(&self, producer_id: String, session_id: String) -> bool {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        if let Some(sess) = guard
            .state
            .producers
            .get(&producer_id)
            .and_then(|p| p.sessions.iter().find(|s| s.id == session_id))
        {
            guard.mutes.is_muted(&producer_id, sess)
        } else {
            guard.mutes.all || guard.mutes.session_muted(&producer_id, &session_id)
        }
    }

    /// Returns true once per selected session and cache invalidation when the caller should send `ViewerMsg::Open`.
    pub fn should_open_backlog(&self, producer_id: String, session_id: String) -> bool {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let sel = Selection { producer_id, session_id };
        let state = guard.state.clone();
        guard.backlog_requests.should_open(Some(&sel), &state)
    }

    /// Records that the user opened a session (used to prioritize which 20 sessions stay in `ViewCache`).
    pub fn note_session_opened(&self, producer_id: String, session_id: String, now_ms: f64) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        ViewCache::note_opened(&mut guard.opened, item_key(&producer_id, &session_id), now_ms);
    }

    /// Runs `PaneFollower.settle` and returns the new selection if the pane moved to a newer session.
    pub fn follow_pane(&self, selection: Option<Selection>) -> Option<Selection> {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let producers = guard.state.producers.clone();
        guard.pane_follower.settle(selection.as_ref(), &producers)
    }

    pub fn start_spawn(&self, producer_id: String, workspace_id: String, launcher: String, cmd_id: Option<String>, at_ms: f64) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let producers = guard.state.producers.clone();
        guard
            .spawn_tracker
            .start(producer_id, workspace_id, launcher, cmd_id, at_ms, &producers);
    }

    pub fn dismiss_spawn(&self, producer_id: String, workspace_id: String) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard.spawn_tracker.dismiss(&format!("{producer_id}\n{workspace_id}"));
    }

    pub fn spawn_status(&self, producer_id: String, workspace_id: String) -> Option<SpawnStatus> {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        guard
            .spawn_tracker
            .status_for_key(&format!("{producer_id}\n{workspace_id}"), &guard.state.cmds)
    }

    pub fn tick_spawns(&self, now_ms: f64) -> SpawnTickResult {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let producers = guard.state.producers.clone();
        let cmds = guard.state.cmds.clone();
        guard.spawn_tracker.tick(now_ms, &producers, &cmds)
    }

    pub fn tracked_cmd_phase(&self, cmd: TrackedCmd, now_ms: f64) -> TrackedCmdPhase {
        let guard = self.inner.lock().expect("ViewStore mutex poisoned");
        cmd.phase(&guard.state, now_ms)
    }

    /// Builds and encodes a size-bounded `ViewCache` snapshot (20 sessions, 300 items, 8 MiB cap, 7-day window expiry).
    pub fn export_cache(&self, origin: String, now_ms: f64) -> Option<Vec<u8>> {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        let cache = ViewCache::make(&guard.state, origin, &guard.last_online, &guard.opened, now_ms);
        for (pid, ts) in cache.last_online_map() {
            guard
                .last_online
                .entry(pid)
                .and_modify(|cur| *cur = cur.max(ts))
                .or_insert(ts);
        }
        cache.encode(VIEW_CACHE_MAX_BYTES as usize)
    }

    /// Restores a persisted `ViewCache` if it matches `origin`, version, and 7-day window freshness.
    pub fn restore_cache(&self, data: Vec<u8>, origin: String, now_ms: f64) -> bool {
        let Some(cache) = ViewCache::decode(&data, &origin, now_ms) else {
            return false;
        };
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        for (pid, ts) in cache.last_online_map() {
            guard
                .last_online
                .entry(pid)
                .and_modify(|cur| *cur = cur.max(ts))
                .or_insert(ts);
        }
        for (k, ts) in cache.opened_map() {
            guard.opened.entry(k).and_modify(|cur| *cur = cur.max(ts)).or_insert(ts);
        }
        let next = view_reducer(std::mem::take(&mut guard.state), ViewAction::Restore { cache });
        guard.state = next;
        true
    }

    /// Resets the entire store (e.g. on sign-out or relay switch).
    pub fn clear(&self) {
        let mut guard = self.inner.lock().expect("ViewStore mutex poisoned");
        *guard = ViewStoreInner::default();
    }
}
