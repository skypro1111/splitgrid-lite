use std::collections::{BTreeMap, HashMap};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::json_util::{encode_sorted_object, get_bool, get_f64, get_i32, get_str, lossy_list, lossy_list_opt, strict_list_opt};
use crate::push::MuteSet;

/// Current producer protocol version this core expects from SplitGrid Lite.
pub const CURRENT_PROTOCOL_V: i32 = 2;

#[uniffi::export]
pub fn current_protocol_version() -> i32 {
    CURRENT_PROTOCOL_V
}

/// Push notification platform for device registration (`apns` for iOS, `fcm` for Android).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum PushPlatform {
    Apns,
    Fcm,
}

impl PushPlatform {
    pub fn as_str(&self) -> &'static str {
        match self {
            PushPlatform::Apns => "apns",
            PushPlatform::Fcm => "fcm",
        }
    }
}

// ── Wire structs (Relay → viewer) ────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Pane {
    pub id: String,
    pub title: String,
    /// Newest first; only agent sessions.
    pub session_ids: Vec<String>,
}

impl Pane {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        let title = get_str(obj, "title").unwrap_or_default();
        let session_ids = lossy_list(obj, "sessionIds", |e| e.as_str().map(ToOwned::to_owned));
        Some(Self { id, title, session_ids })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("title".to_string(), Value::String(self.title.clone()));
        m.insert("sessionIds".to_string(), Value::Array(self.session_ids.iter().cloned().map(Value::String).collect()));
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SshPane {
    pub id: String,
    pub title: String,
    pub address: Option<String>,
    pub connection_id: Option<String>,
    /// `"connecting" | "connected" | "failed" | "closed" | "disconnected"`
    pub state: String,
    pub error: Option<String>,
    pub cols: Option<i32>,
    pub rows: Option<i32>,
}

impl SshPane {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        Some(Self {
            id,
            title: get_str(obj, "title").unwrap_or_default(),
            address: get_str(obj, "address"),
            connection_id: get_str(obj, "connectionId"),
            state: get_str(obj, "state").unwrap_or_else(|| "disconnected".to_string()),
            error: get_str(obj, "error"),
            cols: get_i32(obj, "cols"),
            rows: get_i32(obj, "rows"),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("title".to_string(), Value::String(self.title.clone()));
        if let Some(a) = &self.address {
            m.insert("address".to_string(), Value::String(a.clone()));
        }
        if let Some(c) = &self.connection_id {
            m.insert("connectionId".to_string(), Value::String(c.clone()));
        }
        m.insert("state".to_string(), Value::String(self.state.clone()));
        if let Some(e) = &self.error {
            m.insert("error".to_string(), Value::String(e.clone()));
        }
        if let Some(c) = self.cols {
            m.insert("cols".to_string(), Value::from(c));
        }
        if let Some(r) = self.rows {
            m.insert("rows".to_string(), Value::from(r));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SshConnection {
    pub id: String,
    pub label: String,
    pub address: String,
    pub group: Option<String>,
}

impl SshConnection {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        Some(Self {
            id,
            label: get_str(obj, "label").unwrap_or_default(),
            address: get_str(obj, "address").unwrap_or_default(),
            group: get_str(obj, "group"),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("label".to_string(), Value::String(self.label.clone()));
        m.insert("address".to_string(), Value::String(self.address.clone()));
        if let Some(g) = &self.group {
            m.insert("group".to_string(), Value::String(g.clone()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BrowserPane {
    pub id: String,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
}

impl BrowserPane {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        Some(Self {
            id,
            title: get_str(obj, "title").unwrap_or_default(),
            url: get_str(obj, "url").unwrap_or_default(),
            loading: get_bool(obj, "loading") == Some(true),
            can_back: get_bool(obj, "canBack") == Some(true),
            can_forward: get_bool(obj, "canForward") == Some(true),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("title".to_string(), Value::String(self.title.clone()));
        m.insert("url".to_string(), Value::String(self.url.clone()));
        if self.loading {
            m.insert("loading".to_string(), Value::Bool(true));
        }
        if self.can_back {
            m.insert("canBack".to_string(), Value::Bool(true));
        }
        if self.can_forward {
            m.insert("canForward".to_string(), Value::Bool(true));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub cwd: Option<String>,
    pub panes: Vec<Pane>,
    pub ssh_panes: Vec<SshPane>,
    pub browser_panes: Vec<BrowserPane>,
    /// The one the window shows. Anything other than `true` reads as `false`.
    pub active: bool,
}

impl Workspace {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        Some(Self {
            id,
            name: get_str(obj, "name").unwrap_or_default(),
            cwd: get_str(obj, "cwd"),
            panes: lossy_list(obj, "panes", Pane::from_value),
            ssh_panes: lossy_list(obj, "sshPanes", SshPane::from_value),
            browser_panes: lossy_list(obj, "browserPanes", BrowserPane::from_value),
            active: get_bool(obj, "active") == Some(true),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("name".to_string(), Value::String(self.name.clone()));
        if let Some(cwd) = &self.cwd {
            m.insert("cwd".to_string(), Value::String(cwd.clone()));
        }
        m.insert("panes".to_string(), Value::Array(self.panes.iter().map(Pane::to_value).collect()));
        if !self.ssh_panes.is_empty() {
            m.insert("sshPanes".to_string(), Value::Array(self.ssh_panes.iter().map(SshPane::to_value).collect()));
        }
        if !self.browser_panes.is_empty() {
            m.insert(
                "browserPanes".to_string(),
                Value::Array(self.browser_panes.iter().map(BrowserPane::to_value).collect()),
            );
        }
        if self.active {
            m.insert("active".to_string(), Value::Bool(true));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuestionOption {
    pub label: String,
    pub description: Option<String>,
}

impl QuestionOption {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let label = get_str(obj, "label")?;
        let description = match obj.get("description") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return None,
        };
        Some(Self { label, description })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("label".to_string(), Value::String(self.label.clone()));
        if let Some(d) = &self.description {
            m.insert("description".to_string(), Value::String(d.clone()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Question {
    pub question: String,
    pub header: Option<String>,
    pub multi: bool,
    pub options: Vec<QuestionOption>,
}

impl Question {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let question = get_str(obj, "question")?;
        let header = get_str(obj, "header");
        let multi = get_bool(obj, "multi").unwrap_or(false);
        let options = strict_list_opt(obj, "options", QuestionOption::from_value)?;
        Some(Self {
            question,
            header,
            multi,
            options,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("question".to_string(), Value::String(self.question.clone()));
        if let Some(h) = &self.header {
            m.insert("header".to_string(), Value::String(h.clone()));
        }
        if self.multi {
            m.insert("multi".to_string(), Value::Bool(true));
        }
        m.insert("options".to_string(), Value::Array(self.options.iter().map(QuestionOption::to_value).collect()));
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PermissionOption {
    pub n: i32,
    pub label: String,
}

impl PermissionOption {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let n = get_i32(obj, "n")?;
        let label = get_str(obj, "label")?;
        Some(Self { n, label })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("n".to_string(), Value::from(self.n));
        m.insert("label".to_string(), Value::String(self.label.clone()));
        Value::Object(m)
    }
}

/// What a session is waiting on.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Pending {
    Question {
        key: Option<String>,
        questions: Vec<Question>,
    },
    Permission {
        key: Option<String>,
        tool: String,
        summary: String,
        options: Option<Vec<PermissionOption>>,
    },
}

impl Pending {
    pub fn key(&self) -> Option<&str> {
        match self {
            Pending::Question { key, .. } | Pending::Permission { key, .. } => key.as_deref(),
        }
    }

    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let key = get_str(obj, "key").filter(|s| !s.is_empty());
        match get_str(obj, "kind")?.as_str() {
            "question" => {
                let questions = strict_list_opt(obj, "questions", Question::from_value)?;
                Some(Pending::Question { key, questions })
            }
            "permission" => {
                let mut options = strict_list_opt(obj, "options", PermissionOption::from_value);
                if let Some(opts) = &options
                    && (opts.len() > 9 || opts.iter().any(|o| !(1..=9).contains(&o.n)))
                {
                    options = None;
                }
                Some(Pending::Permission {
                    key,
                    tool: get_str(obj, "tool").unwrap_or_default(),
                    summary: get_str(obj, "summary").unwrap_or_default(),
                    options,
                })
            }
            _ => None,
        }
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        match self {
            Pending::Question { key, questions } => {
                m.insert("kind".to_string(), Value::String("question".to_string()));
                if let Some(k) = key {
                    m.insert("key".to_string(), Value::String(k.clone()));
                }
                m.insert("questions".to_string(), Value::Array(questions.iter().map(Question::to_value).collect()));
            }
            Pending::Permission { key, tool, summary, options } => {
                m.insert("kind".to_string(), Value::String("permission".to_string()));
                if let Some(k) = key {
                    m.insert("key".to_string(), Value::String(k.clone()));
                }
                m.insert("tool".to_string(), Value::String(tool.clone()));
                m.insert("summary".to_string(), Value::String(summary.clone()));
                if let Some(opts) = options {
                    m.insert("options".to_string(), Value::Array(opts.iter().map(PermissionOption::to_value).collect()));
                }
            }
        }
        Value::Object(m)
    }
}

#[uniffi::export]
pub fn pending_key(pending: Pending) -> Option<String> {
    pending.key().map(ToOwned::to_owned)
}

/// A subagent or background shell of a session (`Session.tasks`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentTask {
    pub id: String,
    /// `"subagent" | "shell"` | other text.
    pub kind: String,
    pub title: String,
    /// `"running" | "done" | "failed" | "killed"` | other text.
    pub state: String,
    pub started_at: Option<f64>,
    pub ended_at: Option<f64>,
    pub background: Option<bool>,
    pub session_id: Option<String>,
}

impl AgentTask {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        let kind = get_str(obj, "kind")?;
        let title = get_str(obj, "title")?;
        let state = get_str(obj, "state")?;
        let started_at = match obj.get("startedAt") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_f64().filter(|n| n.is_finite())?),
        };
        let ended_at = match obj.get("endedAt") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_f64().filter(|n| n.is_finite())?),
        };
        let background = match obj.get("background") {
            None | Some(Value::Null) => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return None,
        };
        let session_id = match obj.get("sessionId") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return None,
        };
        Some(Self {
            id,
            kind,
            title,
            state,
            started_at,
            ended_at,
            background,
            session_id,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("kind".to_string(), Value::String(self.kind.clone()));
        m.insert("title".to_string(), Value::String(self.title.clone()));
        m.insert("state".to_string(), Value::String(self.state.clone()));
        if let Some(v) = self.started_at {
            m.insert("startedAt".to_string(), Value::from(v));
        }
        if let Some(v) = self.ended_at {
            m.insert("endedAt".to_string(), Value::from(v));
        }
        if let Some(v) = self.background {
            m.insert("background".to_string(), Value::Bool(v));
        }
        if let Some(v) = &self.session_id {
            m.insert("sessionId".to_string(), Value::String(v.clone()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Session {
    pub id: String,
    pub pane_id: String,
    pub workspace_id: String,
    pub agent: String,
    pub cwd: Option<String>,
    pub title: Option<String>,
    /// `"working" | "waiting" | "done" | "ready" | "ended"`; unknown states are kept as is.
    pub state: String,
    pub detail: Option<String>,
    pub model: Option<String>,
    pub started_at: f64,
    pub updated_at: f64,
    pub pending: Option<Pending>,
    pub tasks: Option<Vec<AgentTask>>,
    pub parent_id: Option<String>,
    pub task_id: Option<String>,
    pub watched: Option<bool>,
}

impl Session {
    pub fn is_subagent(&self) -> bool {
        self.parent_id.is_some()
    }

    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        let pane_id = get_str(obj, "paneId")?;
        let workspace_id = get_str(obj, "workspaceId")?;
        let started_at = get_f64(obj, "startedAt").unwrap_or(0.0);
        let updated_at = get_f64(obj, "updatedAt").unwrap_or(started_at);
        Some(Self {
            id,
            pane_id,
            workspace_id,
            agent: get_str(obj, "agent").unwrap_or_default(),
            cwd: get_str(obj, "cwd"),
            title: get_str(obj, "title"),
            state: get_str(obj, "state").unwrap_or_default(),
            detail: get_str(obj, "detail"),
            model: get_str(obj, "model"),
            started_at,
            updated_at,
            pending: obj.get("pending").and_then(Pending::from_value),
            tasks: strict_list_opt(obj, "tasks", AgentTask::from_value),
            parent_id: get_str(obj, "parentId"),
            task_id: get_str(obj, "taskId"),
            watched: get_bool(obj, "watched"),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("paneId".to_string(), Value::String(self.pane_id.clone()));
        m.insert("workspaceId".to_string(), Value::String(self.workspace_id.clone()));
        m.insert("agent".to_string(), Value::String(self.agent.clone()));
        if let Some(v) = &self.cwd {
            m.insert("cwd".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &self.title {
            m.insert("title".to_string(), Value::String(v.clone()));
        }
        m.insert("state".to_string(), Value::String(self.state.clone()));
        if let Some(v) = &self.detail {
            m.insert("detail".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &self.model {
            m.insert("model".to_string(), Value::String(v.clone()));
        }
        m.insert("startedAt".to_string(), Value::from(self.started_at));
        m.insert("updatedAt".to_string(), Value::from(self.updated_at));
        if let Some(p) = &self.pending {
            m.insert("pending".to_string(), p.to_value());
        }
        if let Some(t) = &self.tasks {
            m.insert("tasks".to_string(), Value::Array(t.iter().map(AgentTask::to_value).collect()));
        }
        if let Some(v) = &self.parent_id {
            m.insert("parentId".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &self.task_id {
            m.insert("taskId".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = self.watched {
            m.insert("watched".to_string(), Value::Bool(v));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ItemTool {
    pub name: String,
    pub summary: String,
    /// Compact JSON representation of the open-ended `tool.input` value, if present and non-null.
    pub input_json: Option<String>,
}

impl ItemTool {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let input_json = match obj.get("input") {
            None | Some(Value::Null) => None,
            Some(other) => serde_json::to_string(other).ok(),
        };
        Some(Self {
            name: get_str(obj, "name").unwrap_or_default(),
            summary: get_str(obj, "summary").unwrap_or_default(),
            input_json,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".to_string(), Value::String(self.name.clone()));
        m.insert("summary".to_string(), Value::String(self.summary.clone()));
        if let Some(raw) = &self.input_json
            && let Ok(parsed) = serde_json::from_str::<Value>(raw)
        {
            m.insert("input".to_string(), parsed);
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ItemFile {
    pub path: String,
    pub name: String,
    pub size: f64,
    /// `"image" | "audio" | "video" | "document"`
    pub kind: String,
}

impl ItemFile {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let path = get_str(obj, "path")?;
        let name = get_str(obj, "name").unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path).to_string());
        Some(Self {
            path,
            name,
            size: get_f64(obj, "size").unwrap_or(0.0),
            kind: get_str(obj, "kind").unwrap_or_default(),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("path".to_string(), Value::String(self.path.clone()));
        m.insert("name".to_string(), Value::String(self.name.clone()));
        m.insert("size".to_string(), Value::from(self.size));
        m.insert("kind".to_string(), Value::String(self.kind.clone()));
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Item {
    pub id: String,
    /// Position in the transcript, increasing.
    pub seq: f64,
    pub ts: Option<f64>,
    /// `"user" | "assistant" | "tool_call" | "tool_result" | "notice"`
    pub kind: String,
    pub text: Option<String>,
    pub tool: Option<ItemTool>,
    pub call_id: Option<String>,
    pub is_error: Option<bool>,
    pub files: Option<Vec<ItemFile>>,
}

impl Item {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        let seq = get_f64(obj, "seq")?;
        let files = lossy_list_opt(obj, "files", ItemFile::from_value).filter(|list| !list.is_empty());
        Some(Self {
            id,
            seq,
            ts: get_f64(obj, "ts"),
            kind: get_str(obj, "kind").unwrap_or_default(),
            text: get_str(obj, "text"),
            tool: obj.get("tool").and_then(ItemTool::from_value),
            call_id: get_str(obj, "callId"),
            is_error: get_bool(obj, "isError"),
            files,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("seq".to_string(), Value::from(self.seq));
        if let Some(v) = self.ts {
            m.insert("ts".to_string(), Value::from(v));
        }
        m.insert("kind".to_string(), Value::String(self.kind.clone()));
        if let Some(v) = &self.text {
            m.insert("text".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = &self.tool {
            m.insert("tool".to_string(), v.to_value());
        }
        if let Some(v) = &self.call_id {
            m.insert("callId".to_string(), Value::String(v.clone()));
        }
        if let Some(v) = self.is_error {
            m.insert("isError".to_string(), Value::Bool(v));
        }
        if let Some(v) = &self.files {
            m.insert("files".to_string(), Value::Array(v.iter().map(ItemFile::to_value).collect()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Launcher {
    pub cmd: String,
    pub agent: Option<String>,
}

impl Launcher {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let cmd = get_str(obj, "cmd")?;
        let agent = match obj.get("agent") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return None,
        };
        Some(Self { cmd, agent })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("cmd".to_string(), Value::String(self.cmd.clone()));
        if let Some(a) = &self.agent {
            m.insert("agent".to_string(), Value::String(a.clone()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SlashCommand {
    /// Without the slash: `"compact"`, `"plugin:skill"`.
    pub name: String,
    pub description: Option<String>,
    /// `"builtin" | "user" | "project" | "plugin"` | other text.
    pub source: String,
    /// Argument hint, e.g. `"[instructions]"`.
    pub args: Option<String>,
}

impl SlashCommand {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let name = get_str(obj, "name")?;
        if name.is_empty() {
            return None;
        }
        Some(Self {
            name,
            description: get_str(obj, "description"),
            source: get_str(obj, "source").unwrap_or_default(),
            args: get_str(obj, "args"),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("name".to_string(), Value::String(self.name.clone()));
        if let Some(d) = &self.description {
            m.insert("description".to_string(), Value::String(d.clone()));
        }
        m.insert("source".to_string(), Value::String(self.source.clone()));
        if let Some(a) = &self.args {
            m.insert("args".to_string(), Value::String(a.clone()));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Resumable {
    pub id: String,
    pub title: String,
    pub updated_at: f64,
    pub prompts: Option<i32>,
}

impl Resumable {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let id = get_str(obj, "id")?;
        let title = get_str(obj, "title")?;
        let updated_at = get_f64(obj, "updatedAt")?;
        let prompts = match obj.get("prompts") {
            None | Some(Value::Null) => None,
            Some(_) => Some(get_i32(obj, "prompts")?),
        };
        Some(Self {
            id,
            title,
            updated_at,
            prompts,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), Value::String(self.id.clone()));
        m.insert("title".to_string(), Value::String(self.title.clone()));
        m.insert("updatedAt".to_string(), Value::from(self.updated_at));
        if let Some(p) = self.prompts {
            m.insert("prompts".to_string(), Value::from(p));
        }
        Value::Object(m)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub home: String,
    pub dirs: Vec<String>,
    pub truncated: bool,
}

impl DirListing {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let path = get_str(obj, "path")?;
        let home = get_str(obj, "home")?;
        let dirs = strict_list_opt(obj, "dirs", |e| e.as_str().map(ToOwned::to_owned))?;
        Some(Self {
            path,
            parent: get_str(obj, "parent"),
            home,
            dirs,
            truncated: get_bool(obj, "truncated") == Some(true),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CmdData {
    Listing { listing: DirListing },
    Workspace { id: String },
    Pane { id: String },
}

impl CmdData {
    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        if let Some(listing) = DirListing::from_value(v) {
            return Some(CmdData::Listing { listing });
        }
        let obj = v.as_object()?;
        if let Some(id) = get_str(obj, "paneId") {
            return Some(CmdData::Pane { id });
        }
        if let Some(id) = get_str(obj, "workspaceId") {
            return Some(CmdData::Workspace { id });
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Hello {
    pub producer_id: String,
    pub device_id: String,
    pub device_name: String,
    pub env_id: String,
    pub env_name: String,
    pub control: bool,
    pub launchers: Option<Vec<Launcher>>,
    pub ssh_connections: Option<Vec<SshConnection>>,
    pub files: bool,
    pub uploads: bool,
    pub ssh: bool,
    pub browser: bool,
    /// Producer protocol version (`1` for Lite 0.1.0, `2` for Lite 0.2.0+); `None` when absent.
    pub v: Option<i32>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FwdMsg {
    Hello {
        hello: Hello,
    },
    Tree {
        workspaces: Vec<Workspace>,
    },
    Session {
        session: Session,
    },
    Items {
        session_id: String,
        reset: bool,
        items: Vec<Item>,
    },
    Commands {
        session_id: String,
        commands: Vec<SlashCommand>,
        resumable: Option<Vec<Resumable>>,
    },
    Gone {
        session_id: String,
    },
    Control {
        control: bool,
    },
    Synced,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProducerState {
    pub producer_id: String,
    pub device_id: String,
    pub device_name: String,
    pub env_id: String,
    pub env_name: String,
    pub online: bool,
    pub control: bool,
    pub workspaces: Vec<Workspace>,
    pub sessions: Vec<Session>,
    pub launchers: Option<Vec<Launcher>>,
    pub ssh_connections: Option<Vec<SshConnection>>,
    pub commands: Option<HashMap<String, Vec<SlashCommand>>>,
    pub resumable: Option<HashMap<String, Vec<Resumable>>>,
    pub files: bool,
    pub uploads: bool,
    pub ssh: bool,
    pub browser: bool,
    pub v: Option<i32>,
}

impl ProducerState {
    /// True when the window is online and reported a protocol version older than `CURRENT_PROTOCOL_V`.
    pub fn is_outdated(&self) -> bool {
        self.online && self.v.is_some_and(|v| v < CURRENT_PROTOCOL_V)
    }

    pub(crate) fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        let producer_id = get_str(obj, "producerId")?;
        let device_id = get_str(obj, "deviceId").unwrap_or_else(|| producer_id.clone());
        let commands = obj.get("commands").and_then(Value::as_object).map(|map| {
            let mut out = HashMap::new();
            for (k, val) in map {
                if let Some(arr) = val.as_array() {
                    out.insert(k.clone(), arr.iter().filter_map(SlashCommand::from_value).collect());
                }
            }
            out
        });
        let resumable = obj.get("resumable").and_then(Value::as_object).map(|map| {
            let mut out = HashMap::new();
            for (k, val) in map {
                if let Some(arr) = val.as_array() {
                    out.insert(k.clone(), arr.iter().filter_map(Resumable::from_value).collect());
                }
            }
            out
        });
        Some(Self {
            producer_id,
            device_id,
            device_name: get_str(obj, "deviceName").unwrap_or_default(),
            env_id: get_str(obj, "envId").unwrap_or_default(),
            env_name: get_str(obj, "envName").unwrap_or_default(),
            online: get_bool(obj, "online").unwrap_or(false),
            control: get_bool(obj, "control").unwrap_or(false),
            workspaces: lossy_list(obj, "workspaces", Workspace::from_value),
            sessions: lossy_list(obj, "sessions", Session::from_value),
            launchers: lossy_list_opt(obj, "launchers", Launcher::from_value),
            ssh_connections: lossy_list_opt(obj, "sshConnections", SshConnection::from_value),
            commands,
            resumable,
            files: get_bool(obj, "files") == Some(true),
            uploads: get_bool(obj, "uploads") == Some(true),
            ssh: get_bool(obj, "ssh") == Some(true),
            browser: get_bool(obj, "browser") == Some(true),
            v: get_i32(obj, "v"),
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("producerId".to_string(), Value::String(self.producer_id.clone()));
        m.insert("deviceId".to_string(), Value::String(self.device_id.clone()));
        m.insert("deviceName".to_string(), Value::String(self.device_name.clone()));
        m.insert("envId".to_string(), Value::String(self.env_id.clone()));
        m.insert("envName".to_string(), Value::String(self.env_name.clone()));
        m.insert("online".to_string(), Value::Bool(self.online));
        m.insert("control".to_string(), Value::Bool(self.control));
        m.insert("workspaces".to_string(), Value::Array(self.workspaces.iter().map(Workspace::to_value).collect()));
        m.insert("sessions".to_string(), Value::Array(self.sessions.iter().map(Session::to_value).collect()));
        if let Some(l) = &self.launchers {
            m.insert("launchers".to_string(), Value::Array(l.iter().map(Launcher::to_value).collect()));
        }
        if let Some(c) = &self.ssh_connections {
            m.insert("sshConnections".to_string(), Value::Array(c.iter().map(SshConnection::to_value).collect()));
        }
        if let Some(cmds) = &self.commands {
            let mut cm = Map::new();
            for (k, v) in cmds {
                cm.insert(k.clone(), Value::Array(v.iter().map(SlashCommand::to_value).collect()));
            }
            m.insert("commands".to_string(), Value::Object(cm));
        }
        if let Some(res) = &self.resumable {
            let mut rm = Map::new();
            for (k, v) in res {
                rm.insert(k.clone(), Value::Array(v.iter().map(Resumable::to_value).collect()));
            }
            m.insert("resumable".to_string(), Value::Object(rm));
        }
        if self.files {
            m.insert("files".to_string(), Value::Bool(true));
        }
        if self.uploads {
            m.insert("uploads".to_string(), Value::Bool(true));
        }
        if self.ssh {
            m.insert("ssh".to_string(), Value::Bool(true));
        }
        if self.browser {
            m.insert("browser".to_string(), Value::Bool(true));
        }
        if let Some(v) = self.v {
            m.insert("v".to_string(), Value::from(v));
        }
        Value::Object(m)
    }
}

#[uniffi::export]
pub fn producer_is_outdated(producer: ProducerState) -> bool {
    producer.is_outdated()
}

/// One mirrored screenshot frame from an embedded browser pane.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BrowserFrame {
    pub producer_id: String,
    pub pane_id: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub viewport_width: Option<f64>,
    pub viewport_height: Option<f64>,
    pub image_width: i32,
    pub image_height: i32,
    pub mime: String,
    pub data: Vec<u8>,
}

/// Interactive action sent to a mirrored browser pane.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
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

impl BrowserAction {
    pub(crate) fn to_value(&self) -> Value {
        let mut m = Map::new();
        match self {
            BrowserAction::Click { x, y } => {
                m.insert("kind".to_string(), Value::String("click".to_string()));
                m.insert("x".to_string(), Value::from(*x));
                m.insert("y".to_string(), Value::from(*y));
            }
            BrowserAction::Scroll { x, y, dx, dy } => {
                m.insert("kind".to_string(), Value::String("scroll".to_string()));
                m.insert("x".to_string(), Value::from(*x));
                m.insert("y".to_string(), Value::from(*y));
                m.insert("dx".to_string(), Value::from(*dx));
                m.insert("dy".to_string(), Value::from(*dy));
            }
            BrowserAction::Type { text } => {
                m.insert("kind".to_string(), Value::String("type".to_string()));
                m.insert("text".to_string(), Value::String(text.clone()));
            }
            BrowserAction::Key { key } => {
                m.insert("kind".to_string(), Value::String("key".to_string()));
                m.insert("key".to_string(), Value::String(key.clone()));
            }
            BrowserAction::Navigate { url } => {
                m.insert("kind".to_string(), Value::String("navigate".to_string()));
                m.insert("url".to_string(), Value::String(url.clone()));
            }
            BrowserAction::Back => {
                m.insert("kind".to_string(), Value::String("back".to_string()));
            }
            BrowserAction::Forward => {
                m.insert("kind".to_string(), Value::String("forward".to_string()));
            }
            BrowserAction::Reload => {
                m.insert("kind".to_string(), Value::String("reload".to_string()));
            }
        }
        Value::Object(m)
    }
}

/// Relay → viewer wire frames.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ToViewer {
    Snapshot {
        producers: Vec<ProducerState>,
    },
    Backlog {
        producer_id: String,
        session_id: String,
        items: Vec<Item>,
        append: bool,
    },
    TermData {
        producer_id: String,
        pane_id: String,
        data: Vec<u8>,
        reset: bool,
        cols: Option<i32>,
        rows: Option<i32>,
    },
    BrowserFrame {
        frame: BrowserFrame,
    },
    Fwd {
        producer_id: String,
        msg: FwdMsg,
    },
    Offline {
        producer_id: String,
    },
    Removed {
        producer_id: String,
    },
    CmdResult {
        id: String,
        ok: bool,
        error: Option<String>,
        data: Option<CmdData>,
    },
    Mutes {
        mutes: MuteSet,
    },
}

impl ToViewer {
    pub fn decode_str(text: &str) -> Option<Self> {
        let val: Value = serde_json::from_str(text).ok()?;
        Self::from_value(&val)
    }

    pub fn from_value(v: &Value) -> Option<Self> {
        let obj = v.as_object()?;
        match get_str(obj, "t")?.as_str() {
            "snapshot" => Some(ToViewer::Snapshot {
                producers: lossy_list(obj, "producers", ProducerState::from_value),
            }),
            "backlog" => Some(ToViewer::Backlog {
                producer_id: get_str(obj, "producerId")?,
                session_id: get_str(obj, "sessionId")?,
                items: lossy_list(obj, "items", Item::from_value),
                append: get_bool(obj, "append") == Some(true),
            }),
            "termData" => {
                let producer_id = get_str(obj, "producerId")?;
                let pane_id = get_str(obj, "paneId")?;
                let b64 = get_str(obj, "data")?;
                let data = BASE64_STANDARD.decode(b64.as_bytes()).ok()?;
                Some(ToViewer::TermData {
                    producer_id,
                    pane_id,
                    data,
                    reset: get_bool(obj, "reset") == Some(true),
                    cols: get_i32(obj, "cols"),
                    rows: get_i32(obj, "rows"),
                })
            }
            "browserFrame" => {
                let producer_id = get_str(obj, "producerId")?;
                let pane_id = get_str(obj, "paneId")?;
                let b64 = get_str(obj, "data")?;
                let image_width = get_i32(obj, "imageWidth")?;
                let image_height = get_i32(obj, "imageHeight")?;
                if image_width <= 0 || image_height <= 0 {
                    return None;
                }
                let data = BASE64_STANDARD.decode(b64.as_bytes()).ok()?;
                Some(ToViewer::BrowserFrame {
                    frame: BrowserFrame {
                        producer_id,
                        pane_id,
                        url: get_str(obj, "url").unwrap_or_default(),
                        title: get_str(obj, "title").unwrap_or_default(),
                        loading: get_bool(obj, "loading") == Some(true),
                        can_back: get_bool(obj, "canBack") == Some(true),
                        can_forward: get_bool(obj, "canForward") == Some(true),
                        viewport_width: get_f64(obj, "viewportWidth"),
                        viewport_height: get_f64(obj, "viewportHeight"),
                        image_width,
                        image_height,
                        mime: get_str(obj, "mime").unwrap_or_else(|| "image/jpeg".to_string()),
                        data,
                    },
                })
            }
            "fwd" => {
                let producer_id = get_str(obj, "producerId")?;
                let msg = decode_fwd(obj.get("msg")?)?;
                Some(ToViewer::Fwd { producer_id, msg })
            }
            "offline" => Some(ToViewer::Offline {
                producer_id: get_str(obj, "producerId")?,
            }),
            "removed" => Some(ToViewer::Removed {
                producer_id: get_str(obj, "producerId")?,
            }),
            "cmdResult" => Some(ToViewer::CmdResult {
                id: get_str(obj, "id")?,
                ok: get_bool(obj, "ok") == Some(true),
                error: get_str(obj, "error"),
                data: obj.get("data").and_then(CmdData::from_value),
            }),
            "mutes" => Some(ToViewer::Mutes {
                mutes: MuteSet::from_object(obj),
            }),
            _ => None,
        }
    }
}

fn decode_fwd(v: &Value) -> Option<FwdMsg> {
    let obj = v.as_object()?;
    match get_str(obj, "t")?.as_str() {
        "hello" => Some(FwdMsg::Hello {
            hello: Hello {
                producer_id: get_str(obj, "producerId")?,
                device_id: get_str(obj, "deviceId")?,
                device_name: get_str(obj, "deviceName").unwrap_or_default(),
                env_id: get_str(obj, "envId")?,
                env_name: get_str(obj, "envName").unwrap_or_default(),
                control: get_bool(obj, "control") == Some(true),
                launchers: strict_list_opt(obj, "launchers", Launcher::from_value),
                ssh_connections: lossy_list_opt(obj, "sshConnections", SshConnection::from_value),
                files: get_bool(obj, "files") == Some(true),
                uploads: get_bool(obj, "uploads") == Some(true),
                ssh: get_bool(obj, "ssh") == Some(true),
                browser: get_bool(obj, "browser") == Some(true),
                v: get_i32(obj, "v"),
            },
        }),
        "tree" => Some(FwdMsg::Tree {
            workspaces: lossy_list(obj, "workspaces", Workspace::from_value),
        }),
        "session" => Some(FwdMsg::Session {
            session: Session::from_value(obj.get("session")?)?,
        }),
        "items" => Some(FwdMsg::Items {
            session_id: get_str(obj, "sessionId")?,
            reset: get_bool(obj, "reset") == Some(true),
            items: lossy_list(obj, "items", Item::from_value),
        }),
        "commands" => Some(FwdMsg::Commands {
            session_id: get_str(obj, "sessionId")?,
            commands: lossy_list(obj, "commands", SlashCommand::from_value),
            resumable: strict_list_opt(obj, "resumable", Resumable::from_value),
        }),
        "gone" => Some(FwdMsg::Gone {
            session_id: get_str(obj, "sessionId")?,
        }),
        "control" => Some(FwdMsg::Control {
            control: get_bool(obj, "control")?,
        }),
        "synced" => Some(FwdMsg::Synced),
        _ => None,
    }
}

/// Decodes one JSON frame from the relay; `None` for unknown `t`, unknown forwarded message, or malformed frame.
#[uniffi::export]
pub fn decode_to_viewer(json: String) -> Option<ToViewer> {
    ToViewer::decode_str(&json)
}

// ── Viewer → relay ───────────────────────────────────────────────────────────

/// One question's answer: 1-based option numbers, or (single choice only) free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Answer {
    pub picks: Vec<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "camelCase")]
pub enum CmdAction {
    Prompt,
    Interrupt,
    Permission,
    Answer,
    Spawn,
    SpawnSsh,
    SshReconnect,
    Close,
    WsCreate,
    WsRename,
    WsFolder,
    WsClose,
    WsActivate,
    ListDir,
}

impl CmdAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            CmdAction::Prompt => "prompt",
            CmdAction::Interrupt => "interrupt",
            CmdAction::Permission => "permission",
            CmdAction::Answer => "answer",
            CmdAction::Spawn => "spawn",
            CmdAction::SpawnSsh => "spawnSsh",
            CmdAction::SshReconnect => "sshReconnect",
            CmdAction::Close => "close",
            CmdAction::WsCreate => "wsCreate",
            CmdAction::WsRename => "wsRename",
            CmdAction::WsFolder => "wsFolder",
            CmdAction::WsClose => "wsClose",
            CmdAction::WsActivate => "wsActivate",
            CmdAction::ListDir => "listDir",
        }
    }
}

/// A command's body, without the routing ids.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CmdBody {
    Prompt { text: String },
    Interrupt,
    Permission { key: String, option: i32 },
    Answer { key: String, answers: Vec<Answer> },
    Spawn { workspace_id: String, launcher: String },
    SpawnSsh { workspace_id: String, connection_id: String },
    SshReconnect { pane_id: String },
    Close { pane_id: String },
    WsCreate { name: Option<String>, cwd: Option<String> },
    WsRename { workspace_id: String, name: String },
    WsFolder { workspace_id: String, cwd: String },
    WsClose { workspace_id: String },
    WsActivate { workspace_id: String },
    ListDir { path: Option<String> },
}

impl CmdBody {
    pub fn action(&self) -> CmdAction {
        match self {
            CmdBody::Prompt { .. } => CmdAction::Prompt,
            CmdBody::Interrupt => CmdAction::Interrupt,
            CmdBody::Permission { .. } => CmdAction::Permission,
            CmdBody::Answer { .. } => CmdAction::Answer,
            CmdBody::Spawn { .. } => CmdAction::Spawn,
            CmdBody::SpawnSsh { .. } => CmdAction::SpawnSsh,
            CmdBody::SshReconnect { .. } => CmdAction::SshReconnect,
            CmdBody::Close { .. } => CmdAction::Close,
            CmdBody::WsCreate { .. } => CmdAction::WsCreate,
            CmdBody::WsRename { .. } => CmdAction::WsRename,
            CmdBody::WsFolder { .. } => CmdAction::WsFolder,
            CmdBody::WsClose { .. } => CmdAction::WsClose,
            CmdBody::WsActivate { .. } => CmdAction::WsActivate,
            CmdBody::ListDir { .. } => CmdAction::ListDir,
        }
    }

    pub fn is_session_command(&self) -> bool {
        matches!(
            self,
            CmdBody::Prompt { .. } | CmdBody::Interrupt | CmdBody::Permission { .. } | CmdBody::Answer { .. }
        )
    }
}

#[uniffi::export]
pub fn cmd_body_action(body: CmdBody) -> CmdAction {
    body.action()
}

#[uniffi::export]
pub fn cmd_body_is_session_command(body: CmdBody) -> bool {
    body.is_session_command()
}

/// Viewer → relay wire frames.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum ViewerMsg {
    Open {
        producer_id: String,
        session_id: String,
    },
    TermOpen {
        producer_id: String,
        pane_id: String,
        cols: Option<i32>,
        rows: Option<i32>,
    },
    TermClose {
        producer_id: String,
        pane_id: String,
    },
    TermInput {
        producer_id: String,
        pane_id: String,
        data: Vec<u8>,
    },
    TermResize {
        producer_id: String,
        pane_id: String,
        cols: i32,
        rows: i32,
    },
    BrowserOpen {
        producer_id: String,
        pane_id: String,
        max_width: Option<i32>,
    },
    BrowserClose {
        producer_id: String,
        pane_id: String,
    },
    BrowserAction {
        producer_id: String,
        pane_id: String,
        action: BrowserAction,
    },
    Cmd {
        id: String,
        producer_id: String,
        session_id: String,
        body: CmdBody,
    },
    Focus {
        active: bool,
    },
    PushRegister {
        token: String,
        platform: PushPlatform,
        env: Option<String>,
    },
}

impl ViewerMsg {
    /// Builds a command frame; `session_id` is sent only for session commands (empty otherwise).
    pub fn command(id: String, producer_id: String, session_id: Option<String>, body: CmdBody) -> Self {
        let sid = if body.is_session_command() { session_id.unwrap_or_default() } else { String::new() };
        ViewerMsg::Cmd {
            id,
            producer_id,
            session_id: sid,
            body,
        }
    }

    /// Encodes as compact JSON with alphabetically sorted keys.
    pub fn encode_string(&self) -> String {
        let mut map: BTreeMap<&str, Value> = BTreeMap::new();
        match self {
            ViewerMsg::Open { producer_id, session_id } => {
                map.insert("t", Value::String("open".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("sessionId", Value::String(session_id.clone()));
            }
            ViewerMsg::TermOpen {
                producer_id,
                pane_id,
                cols,
                rows,
            } => {
                map.insert("t", Value::String("termOpen".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
                if let Some(c) = cols {
                    map.insert("cols", Value::from(*c));
                }
                if let Some(r) = rows {
                    map.insert("rows", Value::from(*r));
                }
            }
            ViewerMsg::TermClose { producer_id, pane_id } => {
                map.insert("t", Value::String("termClose".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
            }
            ViewerMsg::TermInput { producer_id, pane_id, data } => {
                map.insert("t", Value::String("termInput".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
                map.insert("data", Value::String(BASE64_STANDARD.encode(data)));
            }
            ViewerMsg::TermResize {
                producer_id,
                pane_id,
                cols,
                rows,
            } => {
                map.insert("t", Value::String("termResize".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
                map.insert("cols", Value::from(*cols));
                map.insert("rows", Value::from(*rows));
            }
            ViewerMsg::BrowserOpen {
                producer_id,
                pane_id,
                max_width,
            } => {
                map.insert("t", Value::String("browserOpen".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
                if let Some(w) = max_width {
                    map.insert("maxWidth", Value::from(*w));
                }
            }
            ViewerMsg::BrowserClose { producer_id, pane_id } => {
                map.insert("t", Value::String("browserClose".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
            }
            ViewerMsg::BrowserAction {
                producer_id,
                pane_id,
                action,
            } => {
                map.insert("t", Value::String("browserAction".to_string()));
                map.insert("producerId", Value::String(producer_id.clone()));
                map.insert("paneId", Value::String(pane_id.clone()));
                map.insert("action", action.to_value());
            }
            ViewerMsg::Focus { active } => {
                map.insert("t", Value::String("focus".to_string()));
                map.insert("active", Value::Bool(*active));
            }
            ViewerMsg::PushRegister { token, platform, env } => {
                map.insert("t", Value::String("pushRegister".to_string()));
                map.insert("token", Value::String(token.clone()));
                map.insert("platform", Value::String(platform.as_str().to_string()));
                if let Some(e) = env {
                    map.insert("env", Value::String(e.clone()));
                }
            }
            ViewerMsg::Cmd {
                id,
                producer_id,
                session_id,
                body,
            } => {
                map.insert("t", Value::String("cmd".to_string()));
                map.insert("id", Value::String(id.clone()));
                map.insert("producerId", Value::String(producer_id.clone()));
                let sid = if body.is_session_command() { session_id.as_str() } else { "" };
                map.insert("sessionId", Value::String(sid.to_string()));
                map.insert("action", Value::String(body.action().as_str().to_string()));
                match body {
                    CmdBody::Prompt { text } => {
                        map.insert("text", Value::String(text.clone()));
                    }
                    CmdBody::Interrupt => {}
                    CmdBody::Permission { key, option } => {
                        map.insert("key", Value::String(key.clone()));
                        map.insert("option", Value::from(*option));
                    }
                    CmdBody::Answer { key, answers } => {
                        map.insert("key", Value::String(key.clone()));
                        let arr: Vec<Value> = answers
                            .iter()
                            .map(|a| {
                                let mut am = Map::new();
                                if let Some(other) = &a.other {
                                    am.insert("other".to_string(), Value::String(other.clone()));
                                }
                                am.insert("picks".to_string(), Value::Array(a.picks.iter().map(|p| Value::from(*p)).collect()));
                                Value::Object(am)
                            })
                            .collect();
                        map.insert("answers", Value::Array(arr));
                    }
                    CmdBody::Spawn { workspace_id, launcher } => {
                        map.insert("workspaceId", Value::String(workspace_id.clone()));
                        map.insert("launcher", Value::String(launcher.clone()));
                    }
                    CmdBody::SpawnSsh {
                        workspace_id,
                        connection_id,
                    } => {
                        map.insert("workspaceId", Value::String(workspace_id.clone()));
                        map.insert("connectionId", Value::String(connection_id.clone()));
                    }
                    CmdBody::SshReconnect { pane_id } | CmdBody::Close { pane_id } => {
                        map.insert("paneId", Value::String(pane_id.clone()));
                    }
                    CmdBody::WsCreate { name, cwd } => {
                        if let Some(n) = name {
                            map.insert("name", Value::String(n.clone()));
                        }
                        if let Some(c) = cwd {
                            map.insert("cwd", Value::String(c.clone()));
                        }
                    }
                    CmdBody::WsRename { workspace_id, name } => {
                        map.insert("workspaceId", Value::String(workspace_id.clone()));
                        map.insert("name", Value::String(name.clone()));
                    }
                    CmdBody::WsFolder { workspace_id, cwd } => {
                        map.insert("workspaceId", Value::String(workspace_id.clone()));
                        map.insert("cwd", Value::String(cwd.clone()));
                    }
                    CmdBody::WsClose { workspace_id } | CmdBody::WsActivate { workspace_id } => {
                        map.insert("workspaceId", Value::String(workspace_id.clone()));
                    }
                    CmdBody::ListDir { path } => {
                        if let Some(p) = path {
                            map.insert("path", Value::String(p.clone()));
                        }
                    }
                }
            }
        }
        encode_sorted_object(map)
    }
}

#[uniffi::export]
pub fn viewer_msg_command(id: String, producer_id: String, session_id: Option<String>, body: CmdBody) -> ViewerMsg {
    ViewerMsg::command(id, producer_id, session_id, body)
}

#[uniffi::export]
pub fn encode_viewer_msg(msg: ViewerMsg) -> String {
    msg.encode_string()
}

// ── Serde impls for cache serialization (ViewCache) ──────────────────────────

impl Serialize for ProducerState {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProducerState {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        ProducerState::from_value(&v).ok_or_else(|| serde::de::Error::custom("invalid ProducerState"))
    }
}

impl Serialize for Item {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Item::from_value(&v).ok_or_else(|| serde::de::Error::custom("invalid Item"))
    }
}

impl Serialize for Session {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Session {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        Session::from_value(&v).ok_or_else(|| serde::de::Error::custom("invalid Session"))
    }
}
