use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::files::encode_query_value;
use crate::json_util::js_trim;
use crate::protocol::ItemFile;
use crate::relay::RelayTarget;

/// The largest file the relay takes for upload (25 MiB).
pub const MAX_UPLOAD_BYTES: i64 = 25 * 1024 * 1024;
/// The relay runs at most 3 uploads at once per user; more get 429, so the app queues the rest.
pub const MAX_CONCURRENT_UPLOADS: u32 = 3;
/// A paste of more text than this (UTF-16 code units, matching JS) is attached as a `txt` file instead.
pub const LONG_PASTE_LIMIT: u32 = 4000;

/// `POST /api/upload` on the relay, on the socket's host over https (http for the dev relay).
#[uniffi::export]
pub fn upload_url(target: RelayTarget, producer_id: String, session_id: String, ext: String) -> Option<String> {
    let base = target.http_base()?;
    Some(format!(
        "{base}/api/upload?producer={}&session={}&ext={}",
        encode_query_value(&producer_id),
        encode_query_value(&session_id),
        encode_query_value(&ext)
    ))
}

/// An extension the relay takes: 1–10 ASCII `[a-z0-9]`.
#[uniffi::export]
pub fn is_upload_ext(ext: String) -> bool {
    is_upload_ext_str(&ext)
}

pub(crate) fn is_upload_ext_str(ext: &str) -> bool {
    let bytes = ext.as_bytes();
    (1..=10).contains(&bytes.len()) && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// The `ext` for a file name: its last extension in lower case, or `"bin"` when it has none the relay takes.
#[uniffi::export]
pub fn upload_ext_for_name(name: String) -> String {
    let Some(dot) = name.rfind('.') else {
        return "bin".to_string();
    };
    if dot == 0 {
        return "bin".to_string();
    }
    let ext = name[dot + 1..].to_lowercase();
    if is_upload_ext_str(&ext) { ext } else { "bin".to_string() }
}

/// What a text paste becomes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PastedText {
    /// Goes into the composer's text.
    Insert { text: String },
    /// Over the limit: uploaded as a `txt` file.
    Attach { data: Vec<u8> },
}

#[uniffi::export]
pub fn pasted_text(text: String) -> PastedText {
    if text.encode_utf16().count() > LONG_PASTE_LIMIT as usize {
        PastedText::Attach { data: text.into_bytes() }
    } else {
        PastedText::Insert { text }
    }
}

/// The prompt Send sends: the text, a blank line, then one `[Attached: <path>]` line per file.
/// With no text, only the lines; with no files, only the text.
#[uniffi::export]
pub fn attachment_prompt(text: String, paths: Vec<String>) -> String {
    let t = js_trim(&text);
    if paths.is_empty() {
        return t.to_string();
    }
    let lines: Vec<String> = paths.into_iter().map(|p| format!("[Attached: {p}]")).collect();
    let joined = lines.join("\n");
    if t.is_empty() {
        joined
    } else {
        format!("{t}\n\n{joined}")
    }
}

/// A prompt's text as its bubble shows it: `[Attached: <path>]` lines of files listed under it are removed,
/// as their chips stand for them. A line whose file isn't listed stays.
#[uniffi::export]
pub fn prompt_display_text(text: String, files: Vec<ItemFile>) -> String {
    if files.is_empty() {
        return text;
    }
    let names: HashSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let kept: Vec<&str> = text
        .split('\n')
        .filter(|line| {
            let l = js_trim(line);
            let Some(inner) = l.strip_prefix("[Attached: ").and_then(|s| s.strip_suffix(']')) else {
                return true;
            };
            if !inner.starts_with('/') {
                return true;
            }
            let basename = inner.rsplit('/').find(|seg| !seg.is_empty()).unwrap_or("");
            !names.contains(basename)
        })
        .collect();
    js_trim(&kept.join("\n")).to_string()
}

/// The relay's answer to an upload: the file's absolute path on the Mac.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UploadAnswer {
    pub path: String,
    pub size: i64,
}

/// Decodes a relay upload response when it names a usable path (absolute, one line, no `]`), else `None`.
#[uniffi::export]
pub fn decode_upload_answer(data: Vec<u8>) -> Option<UploadAnswer> {
    let val: Value = serde_json::from_slice(&data).ok()?;
    let obj = val.as_object()?;
    let path = obj.get("path")?.as_str()?.to_string();
    let size = obj.get("size")?.as_i64()?;
    if !path.starts_with('/') || path.chars().any(|c| c == '\n' || c == '\r' || c == ']') {
        return None;
    }
    Some(UploadAnswer { path, size })
}

/// What went wrong uploading, in words for the chip.
#[uniffi::export]
pub fn upload_failure(status: i32, error: Option<String>) -> String {
    match (status, error.as_deref()) {
        (400, Some("bad_ext")) => "The relay refused this file type.".to_string(),
        (401, _) => "Sign in again to attach files.".to_string(),
        (403, _) => "Control is off in this window.".to_string(),
        (404, _) => "The session is gone.".to_string(),
        (409, _) => "This Lite can't take attachments; update it on the Mac.".to_string(),
        (413, _) | (502, Some("too_large")) => "Too large: attachments up to 25 MB.".to_string(),
        (429, _) => "Too many uploads at once; try again shortly.".to_string(),
        (502, Some("quota")) => "The Mac keeps too many attachments for this window (200 MB or 500 files).".to_string(),
        (502, Some("uploads_disabled")) => "Attachments are off on the Mac.".to_string(),
        (502, Some("control_off")) => "Control is off in this window.".to_string(),
        (502, Some("unknown_session")) => "The session is gone.".to_string(),
        (502, Some("write_failed")) => "The Mac couldn't save the file.".to_string(),
        (503, _) => "The window is offline.".to_string(),
        (504, _) => "The Mac didn't answer.".to_string(),
        (_, Some(err)) => format!("Upload failed ({err})."),
        (_, None) => format!("Upload failed (HTTP {status})."),
    }
}

/// A failure worth a retry button: anything except a file that is too large.
#[uniffi::export]
pub fn upload_retryable(status: i32, error: Option<String>) -> bool {
    status != 413 && error.as_deref() != Some("too_large")
}

/// The relay and account an attachment/cache belongs to: the socket URL and the signed-in user's id.
#[uniffi::export]
pub fn upload_origin_key(target: RelayTarget, user_id: Option<String>) -> String {
    let who = match &target {
        RelayTarget::Dev { .. } => "dev".to_string(),
        RelayTarget::Authenticated { .. } => format!("user:{}", user_id.unwrap_or_default()),
    };
    format!("{}\n{who}", target.socket_url())
}

// ── Upload queue scheduling state (pure Sans-IO) ─────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct UploadTarget {
    pub producer_id: String,
    pub session_id: String,
    pub origin: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AttachmentKind {
    Image,
    Text,
    File,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum UploadState {
    Queued,
    Uploading { progress: f64 },
    Uploaded { path: String },
    Failed { message: String, retry: bool },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Attachment {
    pub id: String,
    pub seq: i32,
    pub name: String,
    pub kind: AttachmentKind,
    pub ext: String,
    pub size: i64,
    pub local_path: Option<String>,
    pub target: UploadTarget,
    pub state: UploadState,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct UploadStartEntry {
    pub key: String,
    pub id: String,
}

/// A list of a session's attachments is ready to send when every one has its remote path.
#[uniffi::export]
pub fn attachments_ready(list: Vec<Attachment>) -> bool {
    list.iter().all(|a| matches!(a.state, UploadState::Uploaded { .. }))
}

/// The queued attachments to start now, oldest first, so that no more than `limit` run at once.
#[uniffi::export]
pub fn uploads_to_start(lists: HashMap<String, Vec<Attachment>>, limit: u32) -> Vec<UploadStartEntry> {
    let mut running = 0usize;
    let mut queued: Vec<(i32, String, String)> = Vec::new();
    for (k, list) in lists {
        for a in list {
            match a.state {
                UploadState::Uploading { .. } => running += 1,
                UploadState::Queued => queued.push((a.seq, k.clone(), a.id)),
                _ => {}
            }
        }
    }
    let free = (limit as usize).saturating_sub(running);
    queued.sort_by_key(|(seq, _, _)| *seq);
    queued
        .into_iter()
        .take(free)
        .map(|(_, key, id)| UploadStartEntry { key, id })
        .collect()
}
