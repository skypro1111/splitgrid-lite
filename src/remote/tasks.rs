//! A session's subagents and background shells for SplitGrid Remote, derived from its transcript as it is tailed
//! (remote/PROTOCOL.md `Session.tasks`). Only what the transcript itself records is used:
//!
//! - **Claude Code.** A subagent is an `Agent` (older: `Task`) tool call. It runs until its tool result when it
//!   runs in the foreground; a result with `toolUseResult.status: "async_launched"` means it went to the
//!   background under `toolUseResult.agentId`, and it runs until a `<task-notification>` names it. A shell is a
//!   `Bash` call with `run_in_background`, or one whose result carries `toolUseResult.backgroundTaskId` (moved to
//!   the background after a timeout), or a `Monitor` (`toolUseResult.taskId`); each runs until its notification.
//!   Notifications are queued (`queue-operation` enqueue), attached and delivered (user records), so the same one
//!   shows up several times: only a running task takes one. A successful `TaskStop` (`KillShell`) kills its
//!   target; a `SendMessage` that resumed an agent (`resumedAgentId`) runs it again.
//! - **Antigravity.** A command that went async is a `GENERIC` step "Tool is running as a background task with
//!   task id: …" (timers from `schedule` say "Timer:" and are skipped); it ends with a `SYSTEM_MESSAGE` "Task id
//!   "…" finished with result: … exited with code N", a `manage_task` kill, or the notice that all background
//!   tasks were stopped. Its transcript records no subagents.
//!
//! Titles are redacted, made one line and cut to [`TITLE_MAX`] characters. Running tasks are all kept (up to
//! [`RUNNING_MAX`]); of the finished ones only the last [`FINISHED_KEPT`].

use std::collections::HashMap;

use serde_json::{Map, Value};

pub const TITLE_MAX: usize = 200;
pub const FINISHED_KEPT: usize = 20;
pub const RUNNING_MAX: usize = 50;
/// Tool calls waiting on their result to decide something (a Bash call that may move to the background, …).
const CALLS_MAX: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subagent,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed,
    Killed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// The launching tool call's id (Claude), the background task id (Antigravity).
    pub id: String,
    /// The id notifications and `TaskStop` use (Claude's `agentId` / `backgroundTaskId` / Monitor `taskId`).
    pub task_id: Option<String>,
    pub kind: Kind,
    pub title: String,
    pub state: TaskState,
    pub started_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub background: bool,
    /// When it finished, in the order seen (keeps the latest finished ones).
    ended_seq: u64,
}

/// A tool call whose result still decides something.
enum Call {
    /// A foreground `Bash`: its result may say it moved to the background.
    Bash { title: String, ts: Option<u64> },
    /// `TaskStop` / `KillShell` and the task it names.
    Stop(Option<String>),
    /// `SendMessage`: its result may say it resumed an agent.
    Resume,
}

#[derive(Default)]
pub struct Tasks {
    list: Vec<Task>,
    calls: HashMap<String, Call>,
    seq: u64,
    changed: bool,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// ms since the epoch of an RFC 3339 time.
fn ts_of(v: Option<&Value>) -> Option<u64> {
    let t = chrono::DateTime::parse_from_rfc3339(v?.as_str()?).ok()?.timestamp_millis();
    (t > 0).then_some(t as u64)
}

/// A title as sent: redacted, whitespace collapsed to single spaces, at most [`TITLE_MAX`] chars.
pub fn title(raw: &str) -> String {
    let clean = sg_history::transcripts::redact_secrets(raw);
    let line = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TITLE_MAX {
        return line;
    }
    let cut: String = line.chars().take(TITLE_MAX - 1).collect();
    format!("{}…", cut.trim_end())
}

/// `<name>…</name>` in `text`.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].trim())
}

/// A string argument of Antigravity's, which stores them JSON-encoded (`"\"kill\""`).
fn unquote(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    match serde_json::from_str::<Value>(s) {
        Ok(Value::String(inner)) => Some(inner),
        _ => Some(s.to_owned()),
    }
}

impl Tasks {
    #[cfg(test)]
    pub fn list(&self) -> &[Task] {
        &self.list
    }

    pub fn mark_changed(&mut self) {
        self.changed = true;
    }

    /// Whether the list changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The `tasks` array: running first (newest first), then the finished ones (last finished first); None when
    /// the session never had any.
    pub fn json(&self) -> Option<Value> {
        if self.list.is_empty() {
            return None;
        }
        let mut order: Vec<&Task> = self.list.iter().collect();
        order.sort_by(|a, b| {
            let running = |t: &Task| t.state == TaskState::Running;
            running(b).cmp(&running(a)).then_with(|| {
                if running(a) { b.started_at.cmp(&a.started_at) } else { b.ended_seq.cmp(&a.ended_seq) }
            })
        });
        Some(Value::Array(order.into_iter().map(task_json).collect()))
    }

    fn start(&mut self, id: &str, kind: Kind, title: String, ts: Option<u64>, background: bool) -> Option<&mut Task> {
        if self.list.iter().any(|t| t.id == id) {
            return None;
        }
        self.list.push(Task { id: id.to_owned(), task_id: None, kind, title, state: TaskState::Running, started_at: ts, ended_at: None, background, ended_seq: 0 });
        self.changed = true;
        self.prune();
        self.list.iter_mut().find(|t| t.id == id)
    }

    /// End a running task (a finished one keeps its first end).
    fn end(&mut self, i: usize, state: TaskState, ts: Option<u64>) {
        let t = &mut self.list[i];
        if t.state != TaskState::Running {
            return;
        }
        self.seq += 1;
        t.state = state;
        t.ended_at = ts.or(t.ended_at);
        t.ended_seq = self.seq;
        self.changed = true;
        self.prune();
    }

    fn end_where(&mut self, pick: impl Fn(&Task) -> bool, state: TaskState, ts: Option<u64>) {
        if let Some(i) = self.list.iter().position(|t| t.state == TaskState::Running && pick(t)) {
            self.end(i, state, ts);
        }
    }

    fn prune(&mut self) {
        let finished = self.list.iter().filter(|t| t.state != TaskState::Running).count();
        if finished > FINISHED_KEPT {
            let mut ends: Vec<u64> = self.list.iter().filter(|t| t.state != TaskState::Running).map(|t| t.ended_seq).collect();
            ends.sort_unstable();
            let keep_from = ends[finished - FINISHED_KEPT];
            self.list.retain(|t| t.state == TaskState::Running || t.ended_seq >= keep_from);
        }
        let running = self.list.iter().filter(|t| t.state == TaskState::Running).count();
        if running > RUNNING_MAX {
            // The oldest running ones go (the list is in launch order).
            let mut drop = running - RUNNING_MAX;
            self.list.retain(|t| {
                if drop > 0 && t.state == TaskState::Running {
                    drop -= 1;
                    return false;
                }
                true
            });
        }
    }

    /// A Stop hook said no background work is left: whatever still shows running has ended (a resumed session's
    /// tasks from an earlier process, a notification that never came).
    pub fn settle(&mut self, now: u64) {
        self.end_all(TaskState::Done, Some(now));
    }

    fn end_all(&mut self, state: TaskState, ts: Option<u64>) {
        for t in self.list.iter_mut().filter(|t| t.state == TaskState::Running) {
            self.seq += 1;
            t.state = state;
            t.ended_at = ts.or(t.ended_at);
            t.ended_seq = self.seq;
            self.changed = true;
        }
        self.prune();
    }

    // ── Claude Code ─────────────────────────────────────────────────────────

    /// One line of a Claude Code transcript (a record not seen before).
    pub fn claude_line(&mut self, line: &[u8]) {
        let has = |needle: &[u8]| line.windows(needle.len()).any(|w| w == needle);
        if !has(b"\"tool_use\"") && !has(b"\"tool_result\"") && !has(b"<task-notification>") {
            return;
        }
        let Ok(r) = serde_json::from_slice::<Value>(line) else { return };
        if r.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let ts = ts_of(r.get("timestamp"));
        let content = r.get("message").and_then(|m| m.get("content"));
        match s(&r, "type") {
            Some("assistant") => {
                for b in content.and_then(Value::as_array).into_iter().flatten().filter(|b| s(b, "type") == Some("tool_use")) {
                    if let (Some(name), Some(id)) = (s(b, "name"), s(b, "id")) {
                        self.tool_use(name, id, b.get("input").unwrap_or(&Value::Null), ts);
                    }
                }
            }
            Some("user") => {
                let result = r.get("toolUseResult").unwrap_or(&Value::Null);
                match content {
                    Some(Value::String(text)) => self.notifications(text, ts),
                    Some(Value::Array(blocks)) => {
                        for b in blocks {
                            match s(b, "type") {
                                Some("tool_result") => {
                                    let Some(call) = s(b, "tool_use_id") else { continue };
                                    let is_error = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                                    self.tool_result(call, is_error, &result_text(b.get("content")), result, ts);
                                }
                                Some("text") => self.notifications(s(b, "text").unwrap_or(""), ts),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("queue-operation") if s(&r, "operation") == Some("enqueue") => self.notifications(s(&r, "content").unwrap_or(""), ts),
            Some("attachment") => {
                let prompt = r.get("attachment").and_then(|a| a.get("prompt"));
                match prompt {
                    Some(Value::String(text)) => self.notifications(text, ts),
                    Some(Value::Array(blocks)) => {
                        for b in blocks {
                            self.notifications(s(b, "text").unwrap_or(""), ts);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn tool_use(&mut self, name: &str, id: &str, input: &Value, ts: Option<u64>) {
        let bg = input.get("run_in_background").and_then(Value::as_bool).unwrap_or(false);
        match name {
            "Agent" | "Task" => {
                let desc = s(input, "description").or_else(|| s(input, "prompt")).unwrap_or("Subagent");
                let raw = match s(input, "subagent_type") {
                    Some(ty) => format!("{desc} ({ty})"),
                    None => desc.to_owned(),
                };
                self.start(id, Kind::Subagent, title(&raw), ts, bg);
            }
            "Bash" => {
                let cmd = title(s(input, "command").unwrap_or(""));
                if bg {
                    self.start(id, Kind::Shell, cmd, ts, true);
                } else {
                    self.remember(id, Call::Bash { title: cmd, ts });
                }
            }
            "Monitor" => {
                let what = s(input, "description").or_else(|| s(input, "command")).unwrap_or("");
                self.start(id, Kind::Shell, title(&format!("Monitor: {what}")), ts, true);
            }
            "TaskStop" | "KillShell" | "KillBash" => {
                let target = s(input, "task_id").or_else(|| s(input, "shell_id")).or_else(|| s(input, "bash_id")).map(str::to_owned);
                self.remember(id, Call::Stop(target));
            }
            "SendMessage" => self.remember(id, Call::Resume),
            _ => {}
        }
    }

    fn remember(&mut self, id: &str, call: Call) {
        if self.calls.len() >= CALLS_MAX {
            self.calls.clear();
        }
        self.calls.insert(id.to_owned(), call);
    }

    fn tool_result(&mut self, call: &str, is_error: bool, text: &str, result: &Value, ts: Option<u64>) {
        if let Some(i) = self.list.iter().position(|t| t.id == call) {
            let t = &mut self.list[i];
            if t.state != TaskState::Running {
                return;
            }
            if is_error {
                let interrupted = text.to_ascii_lowercase().contains("interrupted");
                self.end(i, if interrupted { TaskState::Killed } else { TaskState::Failed }, ts);
                return;
            }
            let bg_id = s(result, "agentId").filter(|_| t.kind == Kind::Subagent).or_else(|| s(result, "backgroundTaskId")).or_else(|| s(result, "taskId"));
            match t.kind {
                Kind::Subagent => {
                    let launched = s(result, "status") == Some("async_launched") || result.get("isAsync").and_then(Value::as_bool) == Some(true);
                    if launched {
                        t.background = true;
                        t.task_id = bg_id.map(str::to_owned);
                        self.changed = true;
                    } else {
                        let failed = matches!(s(result, "status"), Some("failed" | "error"));
                        self.end(i, if failed { TaskState::Failed } else { TaskState::Done }, ts);
                    }
                }
                Kind::Shell => {
                    if let Some(b) = bg_id {
                        t.task_id = Some(b.to_owned());
                    }
                }
            }
            return;
        }
        match self.calls.remove(call) {
            Some(Call::Bash { title, ts: started }) => {
                if let Some(b) = s(result, "backgroundTaskId")
                    && let Some(t) = self.start(call, Kind::Shell, title, started.or(ts), true)
                {
                    t.task_id = Some(b.to_owned());
                }
            }
            Some(Call::Stop(target)) if !is_error => {
                let target = s(result, "task_id").map(str::to_owned).or(target);
                if let Some(target) = target {
                    self.end_where(|t| t.task_id.as_deref() == Some(target.as_str()) || t.id == target, TaskState::Killed, ts);
                }
            }
            Some(Call::Resume) if !is_error => {
                let agent = s(result, "resumedAgentId").or_else(|| s(result, "revivedAgentId"));
                if let Some(t) = agent.and_then(|a| self.list.iter_mut().find(|t| t.kind == Kind::Subagent && t.task_id.as_deref() == Some(a)))
                    && t.state != TaskState::Running
                {
                    t.state = TaskState::Running;
                    t.ended_at = None;
                    self.changed = true;
                }
            }
            _ => {}
        }
    }

    /// `<task-notification>` blocks at the start of a text: a background task's end.
    fn notifications(&mut self, text: &str, ts: Option<u64>) {
        if !text.trim_start().starts_with("<task-notification>") {
            return;
        }
        for block in text.split("<task-notification>").skip(1) {
            let block = block.split("</task-notification>").next().unwrap_or(block);
            let state = match tag(block, "status") {
                Some("completed") => TaskState::Done,
                Some("failed") => TaskState::Failed,
                Some("killed" | "stopped") => TaskState::Killed,
                // A Monitor's event, or a status this doesn't know: not an end.
                _ => continue,
            };
            // A subagent that finished its turn but still waits on work of its own is not done.
            if tag(block, "summary").is_some_and(|s| s.contains("waiting on its own background work")) {
                continue;
            }
            let (call, task_id) = (tag(block, "tool-use-id"), tag(block, "task-id"));
            // By the background id first: a resumed agent's notification names the SendMessage call.
            let i = task_id
                .and_then(|id| self.list.iter().position(|t| t.task_id.as_deref() == Some(id)))
                .or_else(|| call.and_then(|c| self.list.iter().position(|t| t.id == c)))
                .or_else(|| task_id.and_then(|id| self.list.iter().position(|t| t.id == id)));
            if let Some(i) = i {
                self.end(i, state, ts);
            }
        }
    }

    // ── Antigravity ─────────────────────────────────────────────────────────

    /// One line (step) of an Antigravity transcript; a step written again is harmless.
    pub fn antigravity_line(&mut self, line: &[u8]) {
        let has = |needle: &[u8]| line.windows(needle.len()).any(|w| w == needle);
        if !has(b"background task") && !has(b"finished with result") && !has(b"manage_task") {
            return;
        }
        let Ok(step) = serde_json::from_slice::<Value>(line) else { return };
        let ts = ts_of(step.get("created_at"));
        let content = s(&step, "content").unwrap_or("");
        match s(&step, "type") {
            Some("GENERIC") => {
                const MARK: &str = "Tool is running as a background task with task id:";
                let Some(at) = content.find(MARK) else { return };
                let Some(id) = content[at + MARK.len()..].split_whitespace().next() else { return };
                let desc = content.lines().find_map(|l| l.strip_prefix("Task Description:")).map(str::trim).unwrap_or("");
                // A `schedule` timer, not a command.
                if desc.starts_with("Timer:") {
                    return;
                }
                let start = content.lines().find_map(|l| l.strip_prefix("Created At:")).and_then(|t| chrono::DateTime::parse_from_rfc3339(t.trim()).ok());
                let started = start.map(|t| t.timestamp_millis().max(0) as u64).or(ts);
                // Only the first line of the description is in this line; a multi-line command shows its first.
                self.start(id, Kind::Shell, title(desc), started, true);
            }
            Some("SYSTEM_MESSAGE") => {
                if content.contains("All your subagents and background tasks have been stopped") {
                    self.end_all(TaskState::Killed, ts);
                }
                const FIN: &str = "Task id \"";
                let mut rest = content;
                while let Some(at) = rest.find(FIN) {
                    rest = &rest[at + FIN.len()..];
                    let Some(q) = rest.find('"') else { break };
                    let id = &rest[..q];
                    let after = &rest[q + 1..];
                    if !after.starts_with(" finished with result:") {
                        continue;
                    }
                    let body = after.split(FIN).next().unwrap_or(after);
                    let code = body.find("exited with code ").map(|i| &body[i + "exited with code ".len()..]).and_then(|c| {
                        let digits: String = c.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
                        digits.parse::<i64>().ok()
                    });
                    let state = if code.is_some_and(|c| c != 0) { TaskState::Failed } else { TaskState::Done };
                    let id = id.to_owned();
                    self.end_where(|t| t.id == id, state, ts);
                }
            }
            Some("PLANNER_RESPONSE") => {
                for call in step.get("tool_calls").and_then(Value::as_array).into_iter().flatten().filter(|c| s(c, "name") == Some("manage_task")) {
                    let args = call.get("args").unwrap_or(&Value::Null);
                    if unquote(args.get("Action")).as_deref() == Some("kill")
                        && let Some(id) = unquote(args.get("TaskId"))
                    {
                        self.end_where(|t| t.id == id, TaskState::Killed, ts);
                    }
                }
            }
            _ => {}
        }
    }
}

/// A tool result's text (string, or its text blocks).
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks.iter().filter_map(|b| s(b, "text")).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

fn task_json(t: &Task) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), t.id.clone().into());
    o.insert("kind".into(), match t.kind { Kind::Subagent => "subagent", Kind::Shell => "shell" }.into());
    o.insert("title".into(), t.title.clone().into());
    let state = match t.state {
        TaskState::Running => "running",
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Killed => "killed",
    };
    o.insert("state".into(), state.into());
    if let Some(at) = t.started_at {
        o.insert("startedAt".into(), at.into());
    }
    if let Some(at) = t.ended_at {
        o.insert("endedAt".into(), at.into());
    }
    if t.background {
        o.insert("background".into(), true.into());
    }
    Value::Object(o)
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
