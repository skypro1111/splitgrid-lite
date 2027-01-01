//! The producer's side of remote/PROTOCOL.md: the JSON frames Lite sends the relay, and the commands it takes.
//!
//! Every frame is built here from Lite's own state (never by passing a hook payload on), so no token and no
//! field Lite doesn't name (Antigravity's `email`) can leave the machine. Transcript text is cut to the
//! protocol's limits and run through the history's secret redaction; thinking is never read (sg_history::live).

use serde_json::{Map, Value, json};
use sg_history::live::{Entry, EntryKind};

use crate::agent::activity::{self, State};

/// Items sent with `reset` per session (and kept for a reconnect).
pub const BACKLOG: usize = 300;
pub const TEXT_MAX: usize = 64 * 1024;
pub const RESULT_MAX: usize = 4 * 1024;
pub const INPUT_MAX: usize = 4 * 1024;

/// `s` within `max` bytes, cut on a char boundary with a trailing `…` when it was longer.
pub fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

fn redact(s: &str) -> String {
    sg_history::transcripts::redact_secrets(s)
}

/// `launchers`: what `spawn` may start (super::launch); none: the field is left out.
pub fn hello(device_id: &str, device_name: &str, env_id: &str, env_name: &str, control: bool, launchers: &[super::launch::Launcher]) -> Value {
    let mut h = json!({
        "t": "hello", "v": 2, "producerId": format!("{device_id}:{env_id}"), "deviceId": device_id, "deviceName": device_name,
        "envId": env_id, "envName": env_name, "control": control,
        // Viewers may attach files (super::uploads); refused per chunk while control is off.
        "uploads": true,
    });
    if !launchers.is_empty() {
        h["launchers"] = super::launch::to_json(launchers);
    }
    h
}

#[derive(Clone, Debug, PartialEq)]
pub struct SshConnectionInfo {
    pub id: String,
    pub label: String,
    pub address: String,
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SshPaneInfo {
    pub id: String,
    pub title: String,
    pub address: Option<String>,
    pub connection_id: Option<String>,
    pub state: &'static str,
    pub error: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserPaneInfo {
    pub id: String,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
}

/// Interactive browser action sent by a viewer for a mirrored browser pane.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserAction {
    Click { x: f64, y: f64 },
    Scroll { x: f64, y: f64, dx: f64, dy: f64 },
    Type { text: String },
    Key { key: String },
    Navigate { url: String },
    Back,
    Forward,
    Reload,
}

/// Interactive browser mirror control frame sent by the relay to the window.
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserReq {
    Open { viewer_id: String, pane_id: String, max_width: Option<u32> },
    Close { viewer_id: String, pane_id: String },
    Action { pane_id: String, action: BrowserAction },
    /// Producer disconnected: stop all browser mirror capture loops.
    ResetAll,
}

/// Annotate a `hello` frame with browser mirror support (`browserOpen`/`browserFrame`/`browserAction`).
pub fn with_browser(h: &mut Value) {
    h["browser"] = true.into();
}

/// A JPEG frame of a mirrored browser pane (`browserFrame`).
#[allow(clippy::too_many_arguments)]
pub fn browser_frame(
    pane_id: &str,
    viewer_id: Option<&str>,
    url: &str,
    title: &str,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    viewport_width: u32,
    viewport_height: u32,
    image_width: u32,
    image_height: u32,
    jpeg_bytes: &[u8],
) -> Value {
    use base64::Engine as _;
    let mut f = json!({
        "t": "browserFrame",
        "paneId": pane_id,
        "url": cut(url, 4096),
        "title": cut(title, 1024),
        "loading": loading,
        "canBack": can_back,
        "canForward": can_forward,
        "viewportWidth": viewport_width,
        "viewportHeight": viewport_height,
        "imageWidth": image_width,
        "imageHeight": image_height,
        "mime": "image/jpeg",
        "data": base64::engine::general_purpose::STANDARD.encode(jpeg_bytes),
    });
    if let Some(vid) = viewer_id {
        f["viewerId"] = vid.into();
    }
    f
}

/// Annotate a `hello` frame with SSH terminal support and saved connections (display info only, never credentials).
pub fn with_ssh(h: &mut Value, conns: &[SshConnectionInfo]) {
    h["ssh"] = true.into();
    if !conns.is_empty() {
        let list: Vec<Value> = conns
            .iter()
            .take(200)
            .map(|c| {
                let mut o = json!({ "id": c.id, "label": c.label, "address": c.address });
                if let Some(g) = c.group.as_deref().filter(|g| !g.is_empty()) {
                    o["group"] = g.into();
                }
                o
            })
            .collect();
        h["sshConnections"] = list.into();
    }
}

/// A raw VT byte frame for an SSH terminal pane (`termData`).
pub fn term_data(pane_id: &str, viewer_id: Option<&str>, reset: bool, cols: Option<u16>, rows: Option<u16>, bytes: &[u8]) -> Value {
    use base64::Engine as _;
    let mut f = json!({
        "t": "termData",
        "paneId": pane_id,
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
    });
    if let Some(vid) = viewer_id {
        f["viewerId"] = vid.into();
    }
    if reset {
        f["reset"] = true.into();
    }
    if let Some(c) = cols {
        f["cols"] = c.into();
    }
    if let Some(r) = rows {
        f["rows"] = r.into();
    }
    f
}

/// Interactive terminal frame sent by the relay to the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermReq {
    Open { viewer_id: String, pane_id: String, cols: Option<u16>, rows: Option<u16> },
    Close { viewer_id: String, pane_id: String },
    Input { pane_id: String, bytes: Vec<u8> },
    Resize { viewer_id: String, pane_id: String, cols: u16, rows: u16 },
    /// Producer disconnected: detach all remote terminal viewers and restore Mac pane sizes.
    ResetAll,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaneInfo {
    pub id: String,
    pub title: String,
    /// Newest first.
    pub session_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
    pub cwd: Option<String>,
    pub panes: Vec<PaneInfo>,
    pub ssh_panes: Vec<SshPaneInfo>,
    pub browser_panes: Vec<BrowserPaneInfo>,
    /// The one the window shows.
    pub active: bool,
}

/// The full tree: every workspace of the window (`active: true` on the one it shows), agent panes and SSH panes.
pub fn tree(workspaces: &[WorkspaceInfo]) -> Value {
    let ws: Vec<Value> = workspaces
        .iter()
        .map(|w| {
            let panes: Vec<Value> = w
                .panes
                .iter()
                .filter(|p| !p.session_ids.is_empty())
                .map(|p| json!({ "id": p.id, "title": p.title, "sessionIds": p.session_ids }))
                .collect();
            let mut o = json!({ "id": w.id, "name": w.name, "panes": panes });
            if !w.ssh_panes.is_empty() {
                let ssh: Vec<Value> = w
                    .ssh_panes
                    .iter()
                    .map(|p| {
                        let mut sp = json!({ "id": p.id, "title": p.title, "state": p.state });
                        if let Some(a) = &p.address {
                            sp["address"] = a.as_str().into();
                        }
                        if let Some(cid) = &p.connection_id {
                            sp["connectionId"] = cid.as_str().into();
                        }
                        if let Some(e) = &p.error {
                            sp["error"] = cut(e, 1024).into();
                        }
                        if let (Some(c), Some(r)) = (p.cols, p.rows) {
                            sp["cols"] = c.into();
                            sp["rows"] = r.into();
                        }
                        sp
                    })
                    .collect();
                o["sshPanes"] = ssh.into();
            }
            if !w.browser_panes.is_empty() {
                let browsers: Vec<Value> = w
                    .browser_panes
                    .iter()
                    .take(200)
                    .map(|b| {
                        json!({
                            "id": b.id,
                            "title": cut(&b.title, 1024),
                            "url": cut(&b.url, 4096),
                            "loading": b.loading,
                            "canBack": b.can_back,
                            "canForward": b.can_forward,
                        })
                    })
                    .collect();
                o["browserPanes"] = browsers.into();
            }
            if let Some(cwd) = &w.cwd {
                o["cwd"] = cwd.as_str().into();
            }
            if w.active {
                o["active"] = true.into();
            }
            o
        })
        .collect();
    json!({ "t": "tree", "workspaces": ws })
}

/// The protocol's state of a session: what its pane's activity says while it is the one the pane follows.
pub fn state_name(state: State, current: bool) -> &'static str {
    match (current, state) {
        (false, _) => "ended",
        (true, State::Working) => "working",
        (true, State::Waiting) => "waiting",
        (true, State::Idle) => "done",
        (true, State::Ready) => "ready",
    }
}

/// What a waiting agent waits on; null unless it waits (a tool call in flight is not a wait). One the phone can
/// answer (`claude`: a Claude Code session's, an Antigravity session's question) also carries `key` ([`pending_key`]) and, for a permission, `options`: the dialog's
/// numbered choices as read from the pane's screen ([`permission_options`]; none: omitted).
pub fn pending(state: &str, call: Option<&activity::Pending>, detail: Option<&str>, claude: Option<&[(u32, String)]>) -> Value {
    let mut p = pending_plain(state, call, detail);
    let Some(options) = claude else { return p };
    if p.is_null() {
        return p;
    }
    p["key"] = pending_key(call, detail).into();
    if p["kind"] == "permission" && !options.is_empty() {
        p["options"] = options.iter().map(|(n, label)| json!({ "n": n, "label": label })).collect::<Vec<_>>().into();
    }
    p
}

fn pending_plain(state: &str, call: Option<&activity::Pending>, detail: Option<&str>) -> Value {
    if state != "waiting" {
        return Value::Null;
    }
    let Some(call) = call else {
        return json!({ "kind": "permission", "tool": "", "summary": detail.unwrap_or("") });
    };
    if call.tool_name == "AskUserQuestion" {
        let qs: Vec<Value> = call
            .tool_input
            .get("questions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|q| {
                let s = |k: &str| q.get(k).and_then(Value::as_str);
                let options: Vec<Value> = q
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|o| {
                        let mut opt = json!({ "label": o.get("label").and_then(Value::as_str).unwrap_or("") });
                        if let Some(d) = o.get("description").and_then(Value::as_str) {
                            opt["description"] = cut(d, RESULT_MAX).into();
                        }
                        opt
                    })
                    .collect();
                let mut out = json!({ "question": cut(s("question").unwrap_or(""), RESULT_MAX), "options": options });
                if let Some(h) = s("header") {
                    out["header"] = h.into();
                }
                if let Some(m) = q.get("multiSelect").and_then(Value::as_bool) {
                    out["multi"] = m.into();
                }
                out
            })
            .collect();
        return json!({ "kind": "question", "questions": qs });
    }
    let summary = redact(&activity::one_line(&activity::tool_summary(&call.tool_name, &call.tool_input), activity::DETAIL_MAX));
    json!({ "kind": "permission", "tool": call.tool_name, "summary": summary })
}

/// A fingerprint of what a pending asks: a short hash of the tool's name and its input as canonical JSON (keys
/// sorted), so it holds while the same dialog shows. Without a tool call (a bare permission notification): of the
/// status line.
pub fn pending_key(call: Option<&activity::Pending>, detail: Option<&str>) -> String {
    use sha2::{Digest as _, Sha256};
    let mut h = Sha256::new();
    match call {
        Some(c) => {
            h.update(c.tool_name.as_bytes());
            h.update([0]);
            h.update(canonical(&c.tool_input).as_bytes());
        }
        None => {
            h.update([0]);
            h.update(detail.unwrap_or("").as_bytes());
        }
    }
    h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// `v` as JSON with every object's keys sorted (serde_json keeps insertion order here).
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys.iter().map(|k| format!("{}:{}", Value::from(k.as_str()), canonical(&m[k.as_str()]))).collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canonical).collect::<Vec<_>>().join(",")),
        _ => v.to_string(),
    }
}

/// Options per dialog, and the longest label sent.
pub const OPTIONS_MAX: usize = 9;
const LABEL_MAX: usize = 300;

/// The numbered choices of the permission dialog on a Claude Code screen: the rows under the last "Do you want
/// to …?" line (v2.1: "Do you want to proceed?", or "… make this edit to x?" for edits), like `❯ 1. Yes` or
/// `  2. Yes, and always allow access to` with indented continuation lines joined by a space. Ends at the first
/// blank line after the choices, the footer (`Esc to cancel` …) or a number out of sequence. The cursor marker is
/// dropped, so moving it changes nothing. Labels are redacted and cut.
pub fn permission_options(screen: &str) -> Vec<(u32, String)> {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(start) = lines.iter().rposition(|l| {
        let t = l.trim();
        t.starts_with("Do you want ") && t.ends_with('?')
    }) else {
        return Vec::new();
    };
    let mut out: Vec<(u32, String)> = Vec::new();
    for line in &lines[start + 1..] {
        let t = line.trim();
        if t.is_empty() {
            if out.is_empty() {
                continue;
            }
            break;
        }
        if t.contains("Esc to cancel") {
            break;
        }
        let row = t.trim_start_matches(['❯', '›', '>']).trim_start();
        let numbered = row.split_once(". ").and_then(|(n, label)| Some((n.parse::<u32>().ok()?, label.trim())));
        match numbered {
            Some((n, label)) if n as usize == out.len() + 1 && n as usize <= OPTIONS_MAX => out.push((n, label.to_owned())),
            Some(_) => break,
            None => match out.last_mut() {
                Some((_, label)) => {
                    label.push(' ');
                    label.push_str(t);
                }
                None => break,
            },
        }
    }
    out.into_iter().map(|(n, l)| (n, redact(&cut(&l.split_whitespace().collect::<Vec<_>>().join(" "), LABEL_MAX)))).collect()
}

/// A session title as sent: one line, redacted.
pub fn title(t: &str) -> String {
    redact(&activity::one_line(t, activity::DETAIL_MAX))
}

/// A model as sent (`session.model`): `claude-opus-5-5` → "Opus 5.5", `claude-sonnet-4-5-20250929` → "Sonnet 4.5",
/// a `[1m]` suffix → " (1M)"; a name `/model` printed ("Sonnet 5.5") or any other id as is. One line, ≤64 chars.
pub fn model_label(raw: &str) -> String {
    let raw = raw.trim();
    let (id, wide) = match raw.strip_suffix("[1m]") {
        Some(id) => (id, " (1M)"),
        None => (raw, ""),
    };
    let label = id
        .strip_prefix("claude-")
        .and_then(|rest| {
            let mut parts = rest.split('-');
            let family = parts.next().filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_alphabetic()))?;
            // Version numbers, up to a date stamp (8 digits).
            let version: Vec<&str> = parts.take_while(|p| !p.is_empty() && p.len() < 8 && p.chars().all(|c| c.is_ascii_digit())).collect();
            let mut name: String = family[..1].to_ascii_uppercase() + &family[1..];
            if !version.is_empty() {
                name = format!("{name} {}", version.join("."));
            }
            Some(name)
        })
        .unwrap_or_else(|| id.to_owned());
    activity::one_line(&format!("{label}{wide}"), 64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    pub pane_id: String,
    pub workspace_id: String,
    pub agent: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub state: &'static str,
    pub detail: Option<String>,
    pub started_at: u64,
    pub updated_at: u64,
    pub pending: Value,
}

/// The `session` object (not the frame): what [`session_frame`] wraps.
pub fn session(s: &SessionInfo) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), s.id.clone().into());
    o.insert("paneId".into(), s.pane_id.clone().into());
    o.insert("workspaceId".into(), s.workspace_id.clone().into());
    o.insert("agent".into(), s.agent.clone().into());
    if let Some(c) = &s.cwd {
        o.insert("cwd".into(), c.clone().into());
    }
    if let Some(t) = &s.title {
        o.insert("title".into(), title(t).into());
    }
    o.insert("state".into(), s.state.into());
    if let Some(d) = &s.detail {
        o.insert("detail".into(), redact(d).into());
    }
    o.insert("startedAt".into(), s.started_at.into());
    o.insert("updatedAt".into(), s.updated_at.into());
    o.insert("pending".into(), s.pending.clone());
    Value::Object(o)
}

/// A subagent's own session (without `updatedAt`): the parent's pane, workspace, agent and cwd, the rest from
/// its task (`task` as in the parent's `tasks`). `first_seen`: its `startedAt` when the task has none.
pub fn child_session(parent: &Value, parent_id: &str, child_id: &str, task: &Value, first_seen: u64) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), child_id.into());
    for k in ["paneId", "workspaceId", "agent", "cwd"] {
        if let Some(v) = parent.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    if let Some(t) = task.get("title") {
        o.insert("title".into(), t.clone());
    }
    let state = match task.get("state").and_then(Value::as_str) {
        Some("running") => "working",
        Some("done") => "done",
        _ => "ended",
    };
    o.insert("state".into(), state.into());
    o.insert("startedAt".into(), task.get("startedAt").and_then(Value::as_u64).unwrap_or(first_seen).into());
    o.insert("pending".into(), Value::Null);
    o.insert("parentId".into(), parent_id.into());
    o.insert("taskId".into(), task.get("id").cloned().unwrap_or_default());
    Value::Object(o)
}

/// A main-thread Stop hook that lists its background work and has none (`background_tasks: []`): nothing the
/// session started still runs. Absent (older Claude Code) or from a subagent (`agent_id`): unknown.
pub fn stop_without_background(payload: &Value) -> bool {
    payload.get("hook_event_name").and_then(Value::as_str) == Some("Stop")
        && payload.get("agent_id").is_none()
        && payload.get("background_tasks").and_then(Value::as_array).is_some_and(Vec::is_empty)
}

pub fn session_frame(session: Value) -> Value {
    json!({ "t": "session", "session": session })
}

/// An item's id: the record's own (Claude's uuid; Antigravity's step, which is only unique per session), else
/// `<sessionId>:<line>`; the record's later parts get `:<n>`.
pub fn item_id(session_id: &str, agent: &str, record_id: Option<&str>, line: u64, part: usize) -> String {
    let base = match record_id {
        Some(r) if agent == "claude" => r.to_owned(),
        Some(r) => format!("{session_id}:s{r}"),
        None => format!("{session_id}:{line}"),
    };
    if part == 0 { base } else { format!("{base}:{part}") }
}

/// An item's seq: the line, then the part within it.
pub fn item_seq(line: u64, part: usize) -> u64 {
    line * 1000 + part.min(999) as u64
}

pub fn item(id: String, seq: u64, e: &Entry) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), id.into());
    o.insert("seq".into(), seq.into());
    if e.ts > 0 {
        o.insert("ts".into(), e.ts.into());
    }
    let kind = match e.kind {
        EntryKind::User => "user",
        EntryKind::Assistant => "assistant",
        EntryKind::ToolCall => "tool_call",
        EntryKind::ToolResult => "tool_result",
        EntryKind::Notice => "notice",
    };
    o.insert("kind".into(), kind.into());
    let max = match e.kind {
        EntryKind::User | EntryKind::Assistant => TEXT_MAX,
        _ => RESULT_MAX,
    };
    if let Some(t) = &e.text {
        o.insert("text".into(), redact(&cut(t, max)).into());
    }
    if let Some(tool) = &e.tool {
        let mut t = json!({ "name": tool.name, "summary": redact(&cut(&tool.summary, RESULT_MAX)) });
        if let Some(input) = tool_input(&tool.input) {
            t["input"] = input;
        }
        o.insert("tool".into(), t);
    }
    if let Some(c) = &e.call_id {
        o.insert("callId".into(), c.clone().into());
    }
    if e.kind == EntryKind::ToolResult {
        o.insert("isError".into(), e.is_error.into());
    }
    Value::Object(o)
}

/// A tool call's input, when its JSON fits in 4 KiB (redacted); else omitted.
fn tool_input(input: &Value) -> Option<Value> {
    if input.is_null() {
        return None;
    }
    let text = serde_json::to_string(input).ok()?;
    if text.len() > INPUT_MAX {
        return None;
    }
    let clean = redact(&text);
    if clean == text { Some(input.clone()) } else { serde_json::from_str(&clean).ok() }
}

/// The relay closes a socket on a frame over 1 MiB; `items` frames stay under this.
pub const FRAME_BUDGET: usize = 900 * 1024;

/// Items in batches whose JSON stays under [`FRAME_BUDGET`] (one item is at most ~76 KiB); none for none.
fn batches(all: Vec<Value>) -> Vec<Vec<Value>> {
    let mut out = Vec::new();
    let mut batch = Vec::new();
    let mut size = 0;
    for item in all {
        let n = item.to_string().len() + 1;
        if !batch.is_empty() && size + n > FRAME_BUDGET {
            out.push(std::mem::take(&mut batch));
            size = 0;
        }
        size += n;
        batch.push(item);
    }
    if !batch.is_empty() {
        out.push(batch);
    }
    out
}

/// `items` split into frames under [`FRAME_BUDGET`]: `reset` only on the first (a reset is sent even when empty).
pub fn items_frames(session_id: &str, reset: bool, all: Vec<Value>) -> Vec<Value> {
    let mut parts = batches(all);
    if parts.is_empty() && reset {
        parts.push(Vec::new());
    }
    parts.into_iter().enumerate().map(|(i, b)| items(session_id, reset && i == 0, b)).collect()
}

/// The answer to the relay's `open` `id`: the session's backlog in `backlog` frames under [`FRAME_BUDGET`], `more`
/// on all but the last; at least one frame (an unknown session's has no items).
pub fn backlog_frames(id: &str, session_id: &str, all: Vec<Value>) -> Vec<Value> {
    let mut parts = batches(all);
    if parts.is_empty() {
        parts.push(Vec::new());
    }
    let last = parts.len() - 1;
    parts
        .into_iter()
        .enumerate()
        .map(|(i, b)| {
            let mut v = json!({ "t": "backlog", "id": id, "sessionId": session_id, "items": b });
            if i < last {
                v["more"] = true.into();
            }
            v
        })
        .collect()
}

pub fn items(session_id: &str, reset: bool, items: Vec<Value>) -> Value {
    let mut v = json!({ "t": "items", "sessionId": session_id, "items": items });
    if reset {
        v["reset"] = true.into();
    }
    v
}

pub fn gone(session_id: &str) -> Value {
    json!({ "t": "gone", "sessionId": session_id })
}

pub fn control(on: bool) -> Value {
    json!({ "t": "control", "control": on })
}

pub fn mute_set_all(muted: bool) -> Value {
    json!({ "t": "muteSet", "kind": "all", "muted": muted })
}

pub fn mute_set_workspace(workspace_id: &str, muted: bool) -> Value {
    json!({ "t": "muteSet", "kind": "workspace", "workspaceId": workspace_id, "muted": muted })
}

pub fn cmd_result(id: &str, result: Result<(), &str>) -> Value {
    cmd_result_data(id, result.map(|()| Value::Null))
}

/// A `cmdResult` carrying `data` (null: left out).
pub fn cmd_result_data(id: &str, result: Result<Value, &str>) -> Value {
    match result {
        Ok(data) => {
            let mut v = json!({ "t": "cmdResult", "id": id, "ok": true });
            if !data.is_null() {
                v["data"] = data;
            }
            v
        }
        Err(e) => json!({ "t": "cmdResult", "id": id, "ok": false, "error": e }),
    }
}

// ── Workspace management ────────────────────────────────────────────────────

/// The longest workspace name, in chars.
pub const NAME_MAX: usize = 100;
/// The most subdirectories a `listDir` returns.
pub const DIRS_MAX: usize = 1000;

/// A workspace name as sent: trimmed, 1–[`NAME_MAX`] chars, no control characters; else `bad_name`.
pub fn workspace_name(raw: &str) -> Result<String, &'static str> {
    let t = raw.trim();
    let n = t.chars().count();
    if n == 0 || n > NAME_MAX || t.chars().any(char::is_control) {
        return Err("bad_name");
    }
    Ok(t.to_owned())
}

/// A folder as sent (absolute, or `~` / `~/…` under `home`), canonicalized; `bad_folder` unless it is an existing
/// directory with a UTF-8 path.
pub fn folder(raw: &str, home: &std::path::Path) -> Result<String, &'static str> {
    const BAD: &str = "bad_folder";
    let path = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        std::path::PathBuf::from(raw)
    };
    if !path.is_absolute() {
        return Err(BAD);
    }
    let real = std::fs::canonicalize(&path).map_err(|_| BAD)?;
    if !real.is_dir() {
        return Err(BAD);
    }
    real.into_os_string().into_string().map_err(|_| BAD)
}

/// What `listDir` answers (remote/PROTOCOL.md `DirListing`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub home: String,
    /// Names, sorted case-insensitively, at most [`DIRS_MAX`].
    pub dirs: Vec<String>,
    pub truncated: bool,
}

impl DirListing {
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "path": self.path, "home": self.home, "dirs": self.dirs });
        if let Some(p) = &self.parent {
            v["parent"] = p.as_str().into();
        }
        if self.truncated {
            v["truncated"] = true.into();
        }
        v
    }
}

/// The subdirectories of `path` (as [`folder`] resolved it): hidden ones (`.name`) and non-UTF-8 names left out,
/// symlinks to directories counted as directories. `bad_folder` when it can't be read.
pub fn list_dir(path: &std::path::Path, home: &std::path::Path) -> Result<DirListing, &'static str> {
    const BAD: &str = "bad_folder";
    let entries = std::fs::read_dir(path).map_err(|_| BAD)?;
    let mut dirs: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok().filter(|n| !n.starts_with('.'))?;
            let ty = e.file_type().ok()?;
            let dir = ty.is_dir() || (ty.is_symlink() && std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir()));
            dir.then_some(name)
        })
        .collect();
    dirs.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
    let truncated = dirs.len() > DIRS_MAX;
    dirs.truncate(DIRS_MAX);
    let text = |p: &std::path::Path| p.to_str().map(str::to_owned);
    Ok(DirListing {
        path: text(path).ok_or(BAD)?,
        parent: path.parent().and_then(text),
        home: text(home).unwrap_or_default(),
        dirs,
        truncated,
    })
}

/// Whether a workspace command may run: the window allows control and has the workspace.
pub fn gate_workspace(control: bool, workspace_exists: bool) -> Result<(), &'static str> {
    if !control {
        Err("control_disabled")
    } else if !workspace_exists {
        Err("unknown_workspace")
    } else {
        Ok(())
    }
}

// ── Commands ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Prompt(String),
    Interrupt,
    /// Pick a permission dialog's option (1–9), if the pending still has `key`.
    Permission { key: String, option: u32 },
    /// Answer an `AskUserQuestion` dialog, one [`Answer`] per question in order.
    Answer { key: String, answers: Vec<Answer> },
    /// Open a terminal in a workspace and run one of the window's launchers there (no session).
    Spawn { workspace_id: String, launcher: String },
    /// Open a new SSH terminal pane in a workspace for a saved connection (no session).
    SpawnSsh { workspace_id: String, connection_id: String },
    /// Connect or reconnect an SSH terminal pane (no session).
    SshReconnect { pane_id: String },
    /// Close one of the window's agent or SSH panes (its terminal and what runs in it end; no session).
    Close { pane_id: String },
    /// A new workspace at the end of the window's list, without switching to it (`cwd` canonical).
    WsCreate { name: Option<String>, cwd: Option<String> },
    WsRename { workspace_id: String, name: String },
    /// Set a workspace's working directory (canonical).
    WsFolder { workspace_id: String, cwd: String },
    WsClose { workspace_id: String },
    WsActivate { workspace_id: String },
    /// The subdirectories of a folder (canonical), for picking one.
    ListDir { path: String },
}

/// One question's answer: 1-based option numbers, or (single choice only) text for "Type something else".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub picks: Vec<u32>,
    pub other: Option<String>,
}

impl Action {
    /// What the log names it (never the text).
    pub fn name(&self) -> &'static str {
        match self {
            Action::Prompt(_) => "prompt",
            Action::Interrupt => "interrupt",
            Action::Permission { .. } => "permission",
            Action::Answer { .. } => "answer",
            Action::Spawn { .. } => "spawn",
            Action::SpawnSsh { .. } => "spawnSsh",
            Action::SshReconnect { .. } => "sshReconnect",
            Action::Close { .. } => "close",
            Action::WsCreate { .. } => "wsCreate",
            Action::WsRename { .. } => "wsRename",
            Action::WsFolder { .. } => "wsFolder",
            Action::WsClose { .. } => "wsClose",
            Action::WsActivate { .. } => "wsActivate",
            Action::ListDir { .. } => "listDir",
        }
    }

    /// The pending key a permission or answer is for.
    pub fn key(&self) -> Option<&str> {
        match self {
            Action::Permission { key, .. } | Action::Answer { key, .. } => Some(key),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub id: String,
    pub session_id: String,
    pub action: Action,
}

/// A `cmd` frame; Err carries the id to answer (when there is one) and why. Folders are resolved under the user's
/// home ([`parse_cmd_in`]).
pub fn parse_cmd(v: &Value) -> Result<Cmd, (Option<String>, &'static str)> {
    parse_cmd_in(v, &std::env::home_dir().unwrap_or_default())
}

/// [`parse_cmd`] with `~` meaning `home`.
pub fn parse_cmd_in(v: &Value, home: &std::path::Path) -> Result<Cmd, (Option<String>, &'static str)> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let id = s("id").filter(|i| !i.is_empty()).ok_or((None, "missing_id"))?;
    if let Some(action) = parse_workspace_cmd(v, home).map_err(|e| (Some(id.clone()), e))? {
        return Ok(Cmd { id, session_id: String::new(), action });
    }
    // No session: the workspace and the launcher are checked against the window's.
    if s("action").as_deref() == Some("spawn") {
        let workspace_id = s("workspaceId").filter(|w| !w.is_empty()).ok_or((Some(id.clone()), "unknown_workspace"))?;
        let launcher = s("launcher").filter(|l| super::launch::valid(l)).ok_or((Some(id.clone()), "unknown_launcher"))?;
        return Ok(Cmd { id, session_id: String::new(), action: Action::Spawn { workspace_id, launcher } });
    }
    if s("action").as_deref() == Some("spawnSsh") {
        let workspace_id = s("workspaceId").filter(|w| !w.is_empty()).ok_or((Some(id.clone()), "unknown_workspace"))?;
        let connection_id = s("connectionId").filter(|c| !c.is_empty()).ok_or((Some(id.clone()), "unknown_connection"))?;
        return Ok(Cmd { id, session_id: String::new(), action: Action::SpawnSsh { workspace_id, connection_id } });
    }
    if s("action").as_deref() == Some("sshReconnect") {
        let pane_id = s("paneId").filter(|p| !p.is_empty()).ok_or((Some(id.clone()), "unknown_pane"))?;
        return Ok(Cmd { id, session_id: String::new(), action: Action::SshReconnect { pane_id } });
    }
    if s("action").as_deref() == Some("close") {
        let pane_id = s("paneId").filter(|p| !p.is_empty()).ok_or((Some(id.clone()), "unknown_pane"))?;
        return Ok(Cmd { id, session_id: String::new(), action: Action::Close { pane_id } });
    }
    let session_id = s("sessionId").filter(|i| !i.is_empty()).ok_or((Some(id.clone()), "missing_session"))?;
    let action = match s("action").as_deref() {
        Some("prompt") => match s("text").filter(|t| !t.trim().is_empty()) {
            Some(t) => Action::Prompt(t),
            None => return Err((Some(id), "empty_prompt")),
        },
        Some("interrupt") => Action::Interrupt,
        Some(a @ ("permission" | "answer")) => {
            let Some(key) = s("key").filter(|k| !k.is_empty()) else { return Err((Some(id), "stale_pending")) };
            let parsed = if a == "permission" {
                v.get("option").and_then(Value::as_u64).filter(|o| (1..=OPTIONS_MAX as u64).contains(o)).map(|o| Action::Permission { key, option: o as u32 })
            } else {
                parse_answers(v.get("answers")).map(|answers| Action::Answer { key, answers })
            };
            parsed.ok_or((Some(id.clone()), "bad_answer"))?
        }
        _ => return Err((Some(id), "unknown_action")),
    };
    Ok(Cmd { id, session_id, action })
}

// ── Attachments ─────────────────────────────────────────────────────────────

/// The largest file a viewer may upload.
pub const UPLOAD_MAX: u64 = 25 * 1024 * 1024;
/// The most raw bytes one `upload` chunk carries.
pub const UPLOAD_CHUNK_MAX: usize = 512 * 1024;

/// One chunk of a `cmd` `upload` (remote/PROTOCOL.md, "Attachments"), well formed; super::uploads stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub upload_id: String,
    pub ext: String,
    /// The whole file's, the same in every chunk.
    pub size: u64,
    pub offset: u64,
    pub data: Vec<u8>,
}

/// The relay's id for an upload: `[A-Za-z0-9-]{8,64}`.
pub fn upload_id_ok(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A file's extension as sent: 1–10 of `[a-z0-9]`.
pub fn upload_ext_ok(ext: &str) -> bool {
    (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The upload fields of a `cmd` `upload` (its id and session are the caller's): `too_large` for a file over
/// [`UPLOAD_MAX`], else `bad_upload` for anything malformed, a chunk over [`UPLOAD_CHUNK_MAX`] or one that runs
/// past `size`.
pub fn parse_upload(v: &Value) -> Result<Upload, &'static str> {
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    let upload_id = s("uploadId").filter(|i| upload_id_ok(i)).ok_or("bad_upload")?.to_owned();
    let ext = s("ext").filter(|e| upload_ext_ok(e)).ok_or("bad_upload")?.to_owned();
    let size = v.get("size").and_then(Value::as_u64).ok_or("bad_upload")?;
    if size > UPLOAD_MAX {
        return Err("too_large");
    }
    let offset = v.get("offset").and_then(Value::as_u64).filter(|o| *o <= size).ok_or("bad_upload")?;
    let b64 = s("data").ok_or("bad_upload")?;
    // Checked before decoding: what a full chunk encodes to, at most.
    if b64.len() > UPLOAD_CHUNK_MAX.div_ceil(3) * 4 {
        return Err("bad_upload");
    }
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|_| "bad_upload")?;
    if data.len() > UPLOAD_CHUNK_MAX || offset + data.len() as u64 > size || (data.is_empty() && size > 0) {
        return Err("bad_upload");
    }
    Ok(Upload { upload_id, ext, size, offset, data })
}

/// The workspace commands (no session); None: not one of them. An optional field that is absent, null or empty is
/// left out; any other value must be valid.
fn parse_workspace_cmd(v: &Value, home: &std::path::Path) -> Result<Option<Action>, &'static str> {
    let s = |k: &str| v.get(k).and_then(Value::as_str);
    let opt = |k: &str| s(k).filter(|x| !x.is_empty());
    let ws = || s("workspaceId").filter(|w| !w.is_empty()).map(str::to_owned).ok_or("unknown_workspace");
    let name = |raw: Option<&str>| workspace_name(raw.unwrap_or(""));
    let dir = |raw: Option<&str>| folder(raw.unwrap_or(""), home);
    Ok(Some(match s("action") {
        Some("wsCreate") => {
            Action::WsCreate { name: opt("name").map(|n| name(Some(n))).transpose()?, cwd: opt("cwd").map(|c| dir(Some(c))).transpose()? }
        }
        Some("wsRename") => {
            let workspace_id = ws()?;
            Action::WsRename { workspace_id, name: name(s("name"))? }
        }
        Some("wsFolder") => {
            let workspace_id = ws()?;
            Action::WsFolder { workspace_id, cwd: dir(s("cwd"))? }
        }
        Some("wsClose") => Action::WsClose { workspace_id: ws()? },
        Some("wsActivate") => Action::WsActivate { workspace_id: ws()? },
        Some("listDir") => Action::ListDir { path: dir(Some(opt("path").unwrap_or("~")))? },
        _ => return Ok(None),
    }))
}

/// `answers` as sent: a non-empty array of `{ picks: number[], other?: string }` (picks 1–9).
fn parse_answers(v: Option<&Value>) -> Option<Vec<Answer>> {
    let list = v?.as_array().filter(|a| !a.is_empty() && a.len() <= 32)?;
    list.iter()
        .map(|a| {
            let picks = match a.get("picks") {
                None | Some(Value::Null) => Vec::new(),
                Some(p) => p
                    .as_array()?
                    .iter()
                    .map(|n| n.as_u64().filter(|n| (1..=OPTIONS_MAX as u64).contains(n)).map(|n| n as u32))
                    .collect::<Option<Vec<u32>>>()?,
            };
            let other = match a.get("other") {
                None | Some(Value::Null) => None,
                Some(o) => Some(o.as_str()?.to_owned()),
            };
            Some(Answer { picks, other })
        })
        .collect()
}

/// Whether a command may run: the window allows control, the session is one it published, its pane still runs,
/// and the pane still follows that session (else the text would land in another conversation).
pub fn gate(control: bool, published: bool, pane_alive: bool, current: bool) -> Result<(), &'static str> {
    if !control {
        Err("control_disabled")
    } else if !published {
        Err("unknown_session")
    } else if !pane_alive {
        Err("pane_gone")
    } else if !current {
        Err("session_ended")
    } else {
        Ok(())
    }
}

/// Whether a `close` may run: the window allows control and the pane is one of its agent panes (in the tree).
pub fn gate_close(control: bool, pane_listed: bool) -> Result<(), &'static str> {
    if !control {
        Err("control_disabled")
    } else if !pane_listed {
        Err("unknown_pane")
    } else {
        Ok(())
    }
}

/// Whether a `spawn` may run: the window allows control, the launcher is one of its `hello.launchers`, the
/// workspace is one of its own.
pub fn gate_spawn(control: bool, launcher_known: bool, workspace_exists: bool) -> Result<(), &'static str> {
    if !control {
        Err("control_disabled")
    } else if !launcher_known {
        Err("unknown_launcher")
    } else if !workspace_exists {
        Err("unknown_workspace")
    } else {
        Ok(())
    }
}

/// What a command types: a prompt pasted then submitted with ctrl-m (as the terminal bridge tells agents to
/// submit to TUI agents), an interrupt is Esc (single Esc for permission dialogs; double-Esc via
/// [`interrupt_steps`] for interrupting an active turn).
pub fn keystrokes(action: &Action) -> (Option<&str>, &'static [u8]) {
    match action {
        Action::Prompt(text) => (Some(text.as_str()), b"\r"),
        Action::Interrupt => (None, b"\x1b"),
        // Typed step by step instead ([`permission_steps`], [`answer_steps`]); a spawn types into a new pane.
        _ => (None, b""),
    }
}

/// Keystroke sequence for `Action::Interrupt`:
/// - When dismissing a waiting permission dialog (`has_pending == true`), a single `Esc` cancels it.
/// - Otherwise (Stop button while working), double `Esc` interrupts immediately across TUIs
///   (Antigravity CLI requires double-Esc; Claude Code and Codex also cancel immediately).
pub fn interrupt_steps(has_pending: bool) -> Vec<Vec<u8>> {
    if has_pending {
        vec![b"\x1b".to_vec()]
    } else {
        vec![b"\x1b".to_vec(), b"\x1b".to_vec()]
    }
}

/// Up and Down arrows, as a terminal sends them; ctrl-m submits.
const UP: &[u8] = b"\x1b[A";
const DOWN: &[u8] = b"\x1b[B";
const ENTER: &[u8] = b"\r";
/// The most text typed for "Type something else".
pub const OTHER_MAX: usize = 2 * 1024;

/// What `permission` types: the option's digit, if `options` (the dialog's, as read from the screen; empty: not
/// read) has it.
pub fn permission_steps(option: u32, options: &[(u32, String)]) -> Result<Vec<Vec<u8>>, &'static str> {
    if !(1..=OPTIONS_MAX as u32).contains(&option) || (!options.is_empty() && !options.iter().any(|(n, _)| *n == option)) {
        return Err("bad_answer");
    }
    Ok(vec![digit(option)])
}

fn digit(n: u32) -> Vec<u8> {
    vec![b'0' + n as u8]
}

/// `other` as typed: no control characters (newlines included), at most [`OTHER_MAX`] bytes.
pub fn other_text(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    let mut end = clean.len().min(OTHER_MAX);
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].trim().to_owned()
}

/// The questions of `call` (an `AskUserQuestion`) with their option counts, multiple choice flags and the answers
/// checked against them: a multiple choice has distinct picks in range and no "other"; a single choice one pick in
/// range or, if one more row fits a digit, an "other" text (as [`other_text`] types it, not empty). At most
/// [`OPTIONS_MAX`] options. Err("bad_answer") when the answers don't fit the questions.
fn checked_answers<'a>(call: &activity::Pending, answers: &'a [Answer]) -> Result<Vec<(usize, bool, &'a Answer)>, &'static str> {
    const BAD: &str = "bad_answer";
    let questions: Vec<&Value> = call.tool_input.get("questions").and_then(Value::as_array).map(|q| q.iter().collect()).unwrap_or_default();
    if questions.is_empty() || questions.len() != answers.len() {
        return Err(BAD);
    }
    let mut out = Vec::new();
    for (q, a) in questions.iter().zip(answers) {
        let n = q.get("options").and_then(Value::as_array).map_or(0, Vec::len);
        if n > OPTIONS_MAX {
            return Err(BAD);
        }
        let in_range = |p: &u32| (1..=n as u32).contains(p);
        let multi = q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false);
        let fits = if multi {
            let mut seen = a.picks.clone();
            seen.sort_unstable();
            seen.dedup();
            !a.picks.is_empty() && a.other.is_none() && seen.len() == a.picks.len() && a.picks.iter().all(in_range)
        } else {
            match (a.picks.as_slice(), &a.other) {
                ([p], None) => in_range(p),
                ([], Some(text)) => !other_text(text).is_empty() && n < OPTIONS_MAX,
                _ => false,
            }
        };
        if !fits {
            return Err(BAD);
        }
        out.push((n, multi, a));
    }
    Ok(out)
}

/// What `answer` types into Claude Code's (v2.1) question dialog for `call` (an `AskUserQuestion`), one step per
/// key, as remote/PROTOCOL.md describes: a single choice is its digit; "other" is the digit after the last option,
/// the text, ctrl-m; a multiple choice toggles each digit, goes Down × (options + 1) to "Next"/"Submit" and
/// presses ctrl-m; with more than one question, `1` submits the review. Err("bad_answer") when the answers don't
/// fit the questions ([`checked_answers`]).
pub fn answer_steps(call: &activity::Pending, answers: &[Answer]) -> Result<Vec<Vec<u8>>, &'static str> {
    let checked = checked_answers(call, answers)?;
    let mut steps = Vec::new();
    for &(n, multi, a) in &checked {
        if multi {
            steps.extend(a.picks.iter().map(|p| digit(*p)));
            steps.extend(std::iter::repeat_n(DOWN.to_vec(), n + 1));
            steps.push(ENTER.to_vec());
        } else if let Some(text) = &a.other {
            steps.push(digit(n as u32 + 1));
            steps.push(other_text(text).into_bytes());
            steps.push(ENTER.to_vec());
        } else {
            steps.push(digit(a.picks[0]));
        }
    }
    if checked.len() > 1 {
        steps.push(digit(1));
    }
    Ok(steps)
}

/// What `answer` types into Antigravity's question dialog (an `ask_question`, as `AskUserQuestion`), one step per
/// key: a single choice is its digit (it picks and moves on; on the last question it submits them all); "other" is
/// Up × options (to the first row, wherever the cursor is), Down × options to "Write-in…", ctrl-m, the text,
/// ctrl-m (moves on, or submits); a multiple choice toggles each digit and presses ctrl-m (moves on, or submits).
/// There is no review step. Err("bad_answer") as for [`answer_steps`].
pub fn antigravity_answer_steps(call: &activity::Pending, answers: &[Answer]) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut steps = Vec::new();
    for (n, multi, a) in checked_answers(call, answers)? {
        if multi {
            steps.extend(a.picks.iter().map(|p| digit(*p)));
            steps.push(ENTER.to_vec());
        } else if let Some(text) = &a.other {
            steps.extend(std::iter::repeat_n(UP.to_vec(), n));
            steps.extend(std::iter::repeat_n(DOWN.to_vec(), n));
            steps.push(ENTER.to_vec());
            steps.push(other_text(text).into_bytes());
            steps.push(ENTER.to_vec());
        } else {
            steps.push(digit(a.picks[0]));
        }
    }
    Ok(steps)
}

/// Whether Antigravity's question dialog for `call` (as `AskUserQuestion`) shows, unanswered, at the bottom of
/// `screen` (the pane's visible text): its last `Question <i>/<n>:` line is `Question 1/<questions>: <the first
/// question>` and is followed by the dialog's footer (`… Navigate … esc Skip`), with at most the status line under
/// that. Checked before an answer is typed, so its digits never reach another dialog (a permission prompt), nor
/// count on text of the same shape higher up in the agent's output.
pub fn antigravity_question_shows(screen: &str, call: &activity::Pending) -> bool {
    let questions = call.tool_input.get("questions").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let Some(first) = questions.first().and_then(|q| q.get("question")).and_then(Value::as_str) else { return false };
    let lines: Vec<&str> = screen.trim_end().lines().map(str::trim).collect();
    let Some(head) = lines.iter().rposition(|l| l.starts_with("Question ") && l.split_once(':').is_some_and(|(h, _)| h[9..].contains('/'))) else {
        return false;
    };
    // The header wraps with the pane's width: compare what fits on its line.
    let want = format!("Question 1/{}: {}", questions.len(), first.trim());
    let shown = lines[head];
    let header_ok = shown.len() > want.find(": ").map_or(0, |i| i + 2) && want.starts_with(shown);
    let footer = lines[head..].iter().rposition(|l| l.contains("Navigate") && l.ends_with("esc Skip"));
    header_ok && footer.is_some_and(|f| lines.len() - (head + f) <= 3)
}

/// Whether a command for a pending may run: Claude Code's permissions and questions, Antigravity's questions; the
/// session waits on a pending of the command's kind whose key is the command's.
pub fn pending_matches(agent: &str, state: &str, pending: &Value, action: &Action) -> Result<(), &'static str> {
    if !(agent == "claude" || (agent == "antigravity" && matches!(action, Action::Answer { .. }))) {
        return Err("unsupported_agent");
    }
    let kind = match action {
        Action::Permission { .. } => "permission",
        Action::Answer { .. } => "question",
        _ => return Ok(()),
    };
    if state != "waiting" || pending["kind"] != kind || pending.get("key").and_then(Value::as_str) != action.key() {
        return Err("stale_pending");
    }
    Ok(())
}

/// Where a session's transcript is, from its agent and id alone (a pane's saved session, before any hook named
/// it): Claude Code's `~/.claude/projects/<slug>/<id>.jsonl`, Antigravity's
/// `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript_full.jsonl` (or `transcript.jsonl`).
/// Codex sends no items, so none. The producer still checks the path before reading it.
pub fn find_transcript(agent: &str, session_id: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    find_transcript_with_extra(agent, session_id, home, &[])
}

/// Locate a transcript file by agent and session id across default agent homes and user-configured `extra` folders.
pub fn find_transcript_with_extra(agent: &str, session_id: &str, home: &std::path::Path, extra: &[String]) -> Option<std::path::PathBuf> {
    // The id becomes a path component: nothing but an id's characters.
    if session_id.is_empty() || !session_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    let filename = format!("{session_id}.jsonl");
    match agent {
        "claude" => {
            let search_projects_dir = |projects: &std::path::Path| -> Option<std::path::PathBuf> {
                std::fs::read_dir(projects).ok()?.flatten().map(|d| d.path().join(&filename)).find(|p| p.is_file())
            };
            if let Some(hit) = search_projects_dir(&home.join(".claude/projects")) {
                return Some(hit);
            }
            // Check every canonicalized root (covers ~/.config/claude, $CLAUDE_CONFIG_DIR,
            // ~/.claude* siblings, symlinked projects/, and user-configured extra folders).
            let roots = super::tail::agent_roots_with_extra(home, extra);
            for root in &roots {
                if let Some(hit) = search_projects_dir(&root.join("projects")) {
                    return Some(hit);
                }
                if let Some(hit) = search_projects_dir(root) {
                    return Some(hit);
                }
                let direct = root.join(&filename);
                if direct.is_file() {
                    return Some(direct);
                }
            }
            None
        }
        "antigravity" => {
            if let Some(hit) = ["antigravity-cli", "antigravity", "antigravity-ide"].iter().find_map(|app| {
                let logs = home.join(".gemini").join(app).join("brain").join(session_id).join(".system_generated/logs");
                ["transcript_full.jsonl", "transcript.jsonl"].iter().map(|n| logs.join(n)).find(|p| p.is_file())
            }) {
                return Some(hit);
            }
            for raw in extra {
                if raw.trim().is_empty() {
                    continue;
                }
                let root = super::tail::expand_tilde(raw, home);
                for logs in [root.join("brain").join(session_id).join(".system_generated/logs"), root.join(session_id).join(".system_generated/logs")] {
                    if let Some(hit) = ["transcript_full.jsonl", "transcript.jsonl"].iter().map(|n| logs.join(n)).find(|p| p.is_file()) {
                        return Some(hit);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
