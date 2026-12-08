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

pub fn hello(device_id: &str, device_name: &str, env_id: &str, env_name: &str, control: bool) -> Value {
    json!({
        "t": "hello", "v": 1, "producerId": format!("{device_id}:{env_id}"), "deviceId": device_id, "deviceName": device_name,
        "envId": env_id, "envName": env_name, "control": control,
    })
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
}

/// The full tree: only panes with agent sessions, only workspaces with such panes.
pub fn tree(workspaces: &[WorkspaceInfo]) -> Value {
    let ws: Vec<Value> = workspaces
        .iter()
        .filter(|w| w.panes.iter().any(|p| !p.session_ids.is_empty()))
        .map(|w| {
            let panes: Vec<Value> = w
                .panes
                .iter()
                .filter(|p| !p.session_ids.is_empty())
                .map(|p| json!({ "id": p.id, "title": p.title, "sessionIds": p.session_ids }))
                .collect();
            let mut o = json!({ "id": w.id, "name": w.name, "panes": panes });
            if let Some(cwd) = &w.cwd {
                o["cwd"] = cwd.as_str().into();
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

/// What a waiting agent waits on; null unless it waits (a tool call in flight is not a wait).
pub fn pending(state: &str, call: Option<&activity::Pending>, detail: Option<&str>) -> Value {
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

/// A session title as sent: one line, redacted.
pub fn title(t: &str) -> String {
    redact(&activity::one_line(t, activity::DETAIL_MAX))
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

/// `items` split into frames under [`FRAME_BUDGET`] (one item is at most ~76 KiB): `reset` only on the first.
pub fn items_frames(session_id: &str, reset: bool, all: Vec<Value>) -> Vec<Value> {
    let mut frames = Vec::new();
    let mut batch = Vec::new();
    let mut size = 0;
    for item in all {
        let n = item.to_string().len() + 1;
        if !batch.is_empty() && size + n > FRAME_BUDGET {
            frames.push(items(session_id, reset && frames.is_empty(), std::mem::take(&mut batch)));
            size = 0;
        }
        size += n;
        batch.push(item);
    }
    if !batch.is_empty() || (reset && frames.is_empty()) {
        frames.push(items(session_id, reset && frames.is_empty(), batch));
    }
    frames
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

pub fn cmd_result(id: &str, result: Result<(), &str>) -> Value {
    match result {
        Ok(()) => json!({ "t": "cmdResult", "id": id, "ok": true }),
        Err(e) => json!({ "t": "cmdResult", "id": id, "ok": false, "error": e }),
    }
}

// ── Commands ────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Prompt(String),
    Interrupt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub id: String,
    pub session_id: String,
    pub action: Action,
}

/// A `cmd` frame; Err carries the id to answer (when there is one) and why.
pub fn parse_cmd(v: &Value) -> Result<Cmd, (Option<String>, &'static str)> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let id = s("id").filter(|i| !i.is_empty()).ok_or((None, "missing_id"))?;
    let session_id = s("sessionId").filter(|i| !i.is_empty()).ok_or((Some(id.clone()), "missing_session"))?;
    let action = match s("action").as_deref() {
        Some("prompt") => match s("text").filter(|t| !t.trim().is_empty()) {
            Some(t) => Action::Prompt(t),
            None => return Err((Some(id), "empty_prompt")),
        },
        Some("interrupt") => Action::Interrupt,
        _ => return Err((Some(id), "unknown_action")),
    };
    Ok(Cmd { id, session_id, action })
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

/// What a command types: a prompt pasted then submitted with ctrl-m (as the terminal bridge tells agents to
/// submit to TUI agents), an interrupt is Esc.
pub fn keystrokes(action: &Action) -> (Option<&str>, &'static [u8]) {
    match action {
        Action::Prompt(text) => (Some(text.as_str()), b"\r"),
        Action::Interrupt => (None, b"\x1b"),
    }
}

/// Where a session's transcript is, from its agent and id alone (a pane's saved session, before any hook named
/// it): Claude Code's `~/.claude/projects/<slug>/<id>.jsonl`, Antigravity's
/// `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript_full.jsonl` (or `transcript.jsonl`).
/// Codex sends no items, so none. The producer still checks the path before reading it.
pub fn find_transcript(agent: &str, session_id: &str, home: &std::path::Path) -> Option<std::path::PathBuf> {
    // The id becomes a path component: nothing but an id's characters.
    if session_id.is_empty() || !session_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    match agent {
        "claude" => std::fs::read_dir(home.join(".claude/projects"))
            .ok()?
            .flatten()
            .map(|d| d.path().join(format!("{session_id}.jsonl")))
            .find(|p| p.is_file()),
        "antigravity" => {
            let logs = home.join(".gemini/antigravity-cli/brain").join(session_id).join(".system_generated/logs");
            ["transcript_full.jsonl", "transcript.jsonl"].iter().map(|n| logs.join(n)).find(|p| p.is_file())
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
