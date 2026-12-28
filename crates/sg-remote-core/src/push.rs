use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json_util::{encode_sorted_object, get_bool, get_i32, get_str};
use crate::protocol::{PushPlatform, Session};
use crate::relay::RelayTarget;

/// `/api/push` (or `/api/push/test`, `/api/push/device`, `/api/push/mute`) on the relay.
#[uniffi::export]
pub fn push_url(target: RelayTarget, test: bool, device: bool, mute: bool) -> Option<String> {
    let base = target.http_base()?;
    let path = if test {
        "/api/push/test"
    } else if device {
        "/api/push/device"
    } else if mute {
        "/api/push/mute"
    } else {
        "/api/push"
    };
    Some(format!("{base}{path}"))
}

/// What the relay says about native pushes: whether it has push credentials configured, and how many phones it knows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativePushInfo {
    pub available: bool,
    pub devices: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PushRoute {
    Native,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct WorkspaceMute {
    #[serde(rename = "producerId")]
    pub producer_id: String,
    #[serde(rename = "workspaceId")]
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct SessionMute {
    #[serde(rename = "producerId")]
    pub producer_id: String,
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

/// Muted sessions and workspaces (kept by the relay at `/api/push/mute`, so every phone agrees).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MuteSet {
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceMute>,
    #[serde(default)]
    pub sessions: Vec<SessionMute>,
}

impl MuteSet {
    pub(crate) fn from_object(o: &serde_json::Map<String, Value>) -> Self {
        let mut m = Self {
            all: get_bool(o, "all").unwrap_or(false),
            workspaces: Vec::new(),
            sessions: Vec::new(),
        };
        if let Some(ws) = o.get("workspaces").and_then(Value::as_array) {
            for w in ws {
                if let Some(wo) = w.as_object()
                    && let (Some(pid), Some(wid)) = (get_str(wo, "producerId"), get_str(wo, "workspaceId"))
                {
                    m.set_workspace(pid, wid, true);
                }
            }
        }
        if let Some(ss) = o.get("sessions").and_then(Value::as_array) {
            for s in ss {
                if let Some(so) = s.as_object()
                    && let (Some(pid), Some(sid)) = (get_str(so, "producerId"), get_str(so, "sessionId"))
                {
                    m.set_session(pid, sid, true);
                }
            }
        }
        m
    }

    pub fn workspace_muted(&self, producer_id: &str, workspace_id: &str) -> bool {
        self.workspaces
            .iter()
            .any(|w| w.producer_id == producer_id && w.workspace_id == workspace_id)
    }

    pub fn session_muted(&self, producer_id: &str, session_id: &str) -> bool {
        self.sessions
            .iter()
            .any(|s| s.producer_id == producer_id && s.session_id == session_id)
    }

    /// Muted globally (`all`), directly, through its workspace, or through its parent session (for subagents).
    pub fn is_muted(&self, producer_id: &str, session: &Session) -> bool {
        self.all
            || self.session_muted(producer_id, &session.id)
            || self.workspace_muted(producer_id, &session.workspace_id)
            || session.parent_id.as_deref().is_some_and(|p| self.session_muted(producer_id, p))
    }

    pub fn set_all(&mut self, muted: bool) {
        self.all = muted;
    }

    pub fn set_workspace(&mut self, producer_id: String, workspace_id: String, muted: bool) {
        self.workspaces
            .retain(|w| !(w.producer_id == producer_id && w.workspace_id == workspace_id));
        if muted {
            self.workspaces.push(WorkspaceMute { producer_id, workspace_id });
        }
    }

    pub fn set_session(&mut self, producer_id: String, session_id: String, muted: bool) {
        self.sessions
            .retain(|s| !(s.producer_id == producer_id && s.session_id == session_id));
        if muted {
            self.sessions.push(SessionMute { producer_id, session_id });
        }
    }
}

#[uniffi::export]
pub fn mute_set_set_all(mut mutes: MuteSet, muted: bool) -> MuteSet {
    mutes.set_all(muted);
    mutes
}

#[uniffi::export]
pub fn mute_set_workspace_muted(mutes: MuteSet, producer_id: String, workspace_id: String) -> bool {
    mutes.workspace_muted(&producer_id, &workspace_id)
}

#[uniffi::export]
pub fn mute_set_session_muted(mutes: MuteSet, producer_id: String, session_id: String) -> bool {
    mutes.session_muted(&producer_id, &session_id)
}

#[uniffi::export]
pub fn mute_set_is_session_muted(mutes: MuteSet, producer_id: String, session: Session) -> bool {
    mutes.is_muted(&producer_id, &session)
}

#[uniffi::export]
pub fn mute_set_set_workspace(mut mutes: MuteSet, producer_id: String, workspace_id: String, muted: bool) -> MuteSet {
    mutes.set_workspace(producer_id, workspace_id, muted);
    mutes
}

#[uniffi::export]
pub fn mute_set_set_session(mut mutes: MuteSet, producer_id: String, session_id: String, muted: bool) -> MuteSet {
    mutes.set_session(producer_id, session_id, muted);
    mutes
}

#[uniffi::export]
pub fn mute_set_encode(mutes: MuteSet) -> String {
    serde_json::to_string(&mutes).unwrap_or_else(|_| r#"{"all":false,"workspaces":[],"sessions":[]}"#.to_string())
}

#[uniffi::export]
pub fn mute_set_decode(json: String) -> Option<MuteSet> {
    serde_json::from_str(&json).ok()
}

/// A `/api/push` answer: `{"native": …, "route": …, "mutes": …}` on success, `{"error": "…"}` otherwise.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PushAnswer {
    pub native: Option<NativePushInfo>,
    pub route: Option<PushRoute>,
    pub error: Option<String>,
    pub ok: Option<bool>,
    /// `None` from a relay from before mutes.
    pub mutes: Option<MuteSet>,
    /// Whether the relay pushes this user's alerts.
    pub relay_pushes: bool,
}

#[uniffi::export]
pub fn decode_push_answer(json: String) -> Option<PushAnswer> {
    let val: Value = serde_json::from_str(&json).ok()?;
    let obj = val.as_object()?;
    let native = obj.get("native").and_then(|v| {
        let o = v.as_object()?;
        Some(NativePushInfo {
            available: get_bool(o, "available")?,
            devices: get_i32(o, "devices")?,
        })
    });
    let route = get_str(obj, "route").and_then(|r| if r == "native" { Some(PushRoute::Native) } else { None });
    let error = get_str(obj, "error");
    let ok = get_bool(obj, "ok");
    let mutes = obj.get("mutes").and_then(Value::as_object).map(MuteSet::from_object);
    let relay_pushes = route.is_some();
    Some(PushAnswer {
        native,
        route,
        error,
        ok,
        mutes,
        relay_pushes,
    })
}

/// Encodes the JSON body for `PUT /api/push/device` (supports both APNs and FCM).
#[uniffi::export]
pub fn encode_push_device_register(token: String, platform: PushPlatform, env: Option<String>) -> String {
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("token", Value::String(token));
    map.insert("platform", Value::String(platform.as_str().to_string()));
    if let Some(e) = env {
        map.insert("env", Value::String(e));
    }
    encode_sorted_object(map)
}

/// Encodes the JSON body for `DELETE /api/push/device`.
#[uniffi::export]
pub fn encode_push_device_unregister(token: String, platform: PushPlatform) -> String {
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("token", Value::String(token));
    map.insert("platform", Value::String(platform.as_str().to_string()));
    encode_sorted_object(map)
}

/// Encodes the JSON body for `PUT /api/push/mute` (`kind` is `"workspace"` or `"session"`).
#[uniffi::export]
pub fn encode_push_mute(kind: String, producer_id: String, id: String, muted: bool) -> String {
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("kind", Value::String(kind));
    map.insert("producerId", Value::String(producer_id));
    map.insert("id", Value::String(id));
    map.insert("muted", Value::Bool(muted));
    encode_sorted_object(map)
}

/// Encodes the JSON body for `PUT /api/push/mute` with `kind: "all"`.
#[uniffi::export]
pub fn encode_push_mute_all(muted: bool) -> String {
    let mut map: BTreeMap<&str, Value> = BTreeMap::new();
    map.insert("kind", Value::String("all".to_string()));
    map.insert("muted", Value::Bool(muted));
    encode_sorted_object(map)
}

/// Formats an APNs device token as lowercase hex.
#[uniffi::export]
pub fn device_token_hex(token: Vec<u8>) -> String {
    let mut out = String::with_capacity(token.len() * 2);
    for b in token {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Infers APNs environment (`"sandbox"` or `"production"`) from an embedded iOS provisioning profile.
#[uniffi::export]
pub fn apns_environment(provisioning_profile: Option<Vec<u8>>) -> String {
    let Some(data) = provisioning_profile else {
        return "production".to_string();
    };
    let text = String::from_utf8_lossy(&data);
    let key_tag = "<key>aps-environment</key>";
    let Some(key_pos) = text.find(key_tag) else {
        return "production".to_string();
    };
    let after_key = &text[key_pos + key_tag.len()..];
    let Some(open_pos) = after_key.find("<string>") else {
        return "production".to_string();
    };
    let after_open = &after_key[open_pos + "<string>".len()..];
    let Some(close_pos) = after_open.find("</string>") else {
        return "production".to_string();
    };
    if after_open[..close_pos].trim() == "development" {
        "sandbox".to_string()
    } else {
        "production".to_string()
    }
}
