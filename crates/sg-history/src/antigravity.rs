//! Google Antigravity (`agy`) conversations as history chunks.
//!
//! Each app dir (`~/.gemini/antigravity-cli`, `antigravity`, `antigravity-ide`) keeps one conversation per
//! `brain/<conversationId>/.system_generated/logs/transcript_full.jsonl` (or `transcript.jsonl`): one JSON step
//! per line. The folder a conversation ran in is not in the transcript; it comes from
//! `cache/conversation_metadata.json` (`WorkspaceURIs`) and `cache/last_conversations.json`.
//!
//! Turns have the same shape as Claude Code's (one prompt plus every reply and tool call until the next prompt)
//! and go through the same [`Parser`], so redaction, short-prompt folding and chunk splitting are shared.
//!
//! ELECTRON: the Electron app only knows Claude Code. Antigravity rows are ordinary sessions and chunks in the
//! shared DBs (it never deletes rows for files it does not discover), and Antigravity files are kept out of the
//! shared `files.json`, which Electron rewrites with only the files it discovered itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::transcripts::{
    ParseOptions, ParsedTranscript, Parser, SessionMeta, TranscriptFile, TOOL_MARKER_CHARS, chunk_budget, is_win_absolute,
    list_dir, posix_normalize, redact_secrets, stat_file, str_field, string_field,
};
use crate::util::{js_trim, one_line, parse_ts};

/// App dirs under `~/.gemini`: the CLI, Antigravity 2.0 and the IDE.
pub const APP_DIRS: [&str; 3] = ["antigravity-cli", "antigravity", "antigravity-ide"];
/// The value of `agent` on results that came from Antigravity.
pub const AGENT: &str = "antigravity";
const TRANSCRIPTS: [&str; 2] = ["transcript_full.jsonl", "transcript.jsonl"];
const METADATA_FILE: &str = "conversation_metadata.json";
const LAST_CONVERSATIONS_FILE: &str = "last_conversations.json";
/// Tools that write a file; their path goes into the chunk's files (for `file` and `why`).
const EDIT_TOOLS: [&str; 6] = ["write_file", "write_to_file", "replace_file_content", "multi_replace_file_content", "edit_file", "create_file"];
const PATH_ARGS: [&str; 5] = ["TargetFile", "Path", "AbsolutePath", "FilePath", "file_path"];

/// `<home>/.gemini/<app>` for every app; missing ones are skipped by discovery.
pub fn app_dirs(home: &Path) -> Vec<PathBuf> {
    APP_DIRS.iter().map(|a| home.join(".gemini").join(a)).collect()
}

/// One conversation transcript with the folders it ran in.
#[derive(Clone, Debug, PartialEq)]
pub struct AgyTranscript {
    /// `id` is the conversation id.
    pub file: TranscriptFile,
    /// Workspace folders, decoded from the metadata's file URIs.
    pub dirs: Vec<String>,
    pub title: Option<String>,
}

/// `file:///Users/x/My%20Drive` → `/Users/x/My Drive`. None for other schemes or invalid UTF-8.
pub fn file_uri_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (bytes.get(i + 1).and_then(|&b| hex(b)), bytes.get(i + 2).and_then(|&b| hex(b)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().filter(|p| p.len() > 1 || p == "/")
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// conversation id → (folders, title), from the app dir's cache files.
fn conversation_dirs(app_dir: &Path) -> HashMap<String, (Vec<String>, Option<String>)> {
    let mut out: HashMap<String, (Vec<String>, Option<String>)> = HashMap::new();
    let cache = app_dir.join("cache");
    if let Some(Value::Object(convs)) = read_json(&cache.join(METADATA_FILE)).as_ref().and_then(|v| v.get("conversations")) {
        for (id, conv) in convs {
            let summary = conv.get("summary");
            let entry = out.entry(id.clone()).or_default();
            if let Some(Value::Array(uris)) = summary.and_then(|s| s.get("WorkspaceURIs")) {
                for dir in uris.iter().filter_map(Value::as_str).filter_map(file_uri_path) {
                    if !entry.0.contains(&dir) {
                        entry.0.push(dir);
                    }
                }
            }
            entry.1 = summary.and_then(|s| str_field(s, "Title")).map(js_trim).filter(|t| !t.is_empty()).map(str::to_string);
        }
    }
    // The last conversation per folder: covers one whose metadata has no workspace URI.
    if let Some(Value::Object(last)) = read_json(&cache.join(LAST_CONVERSATIONS_FILE)) {
        for (dir, id) in last {
            let (Some(id), true) = (id.as_str(), dir.starts_with('/')) else { continue };
            let entry = out.entry(id.to_string()).or_default();
            if !entry.0.contains(&dir) {
                entry.0.push(dir);
            }
        }
    }
    out
}

/// Every conversation transcript under the app dirs whose folder is known, sorted by path. Reads the two small
/// cache files of each app dir and stats the transcripts; no transcript is read. Missing app dirs are skipped.
pub fn discover_antigravity_transcripts(app_dirs: &[PathBuf]) -> Vec<AgyTranscript> {
    let mut found = Vec::new();
    for app in app_dirs {
        let brain = app.join("brain");
        if !brain.is_dir() {
            continue;
        }
        let mut known = conversation_dirs(app);
        for entry in list_dir(&brain) {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let Some((dirs, title)) = known.remove(&id).filter(|(d, _)| !d.is_empty()) else { continue };
            let logs = entry.path().join(".system_generated").join("logs");
            if let Some(file) = TRANSCRIPTS.iter().find_map(|name| stat_file(logs.join(name), id.clone(), None)) {
                found.push(AgyTranscript { file, dirs, title });
            }
        }
    }
    found.sort_by(|a, b| a.file.file.cmp(&b.file.file));
    found
}

/// `Some(AGENT)` when a session's stored file is an Antigravity transcript
/// (`…/brain/<id>/.system_generated/logs/transcript[_full].jsonl`), else None (Claude Code).
pub fn session_agent(file: &str) -> Option<&'static str> {
    let p = Path::new(file);
    let name = p.file_name()?.to_str()?;
    let logs = p.parent()?;
    let generated = logs.parent()?;
    let brain = generated.parent()?.parent()?;
    let is = |q: &Path, n: &str| q.file_name().is_some_and(|f| f == n);
    (TRANSCRIPTS.contains(&name) && is(logs, "logs") && is(generated, ".system_generated") && is(brain, "brain")).then_some(AGENT)
}

pub(crate) fn tool_marker(name: &str, args: Option<&Value>) -> String {
    let pick = |key: &str| string_field(args, key);
    let detail = match name {
        "run_command" => pick("toolSummary").or_else(|| pick("CommandLine")),
        _ => ["CommandLine", "TargetFile", "Path", "AbsolutePath", "FilePath", "Url", "query", "Query", "SearchPath", "Pattern", "toolSummary"]
            .iter()
            .find_map(|k| pick(k)),
    };
    match detail.filter(|d| !js_trim(d).is_empty()) {
        Some(d) => format!("[{name}] {}", one_line(d, TOOL_MARKER_CHARS)),
        None => format!("[{name}]"),
    }
}

fn edited_file(name: &str, args: Option<&Value>, dir: Option<&str>) -> Option<String> {
    if !EDIT_TOOLS.contains(&name) {
        return None;
    }
    let raw = PATH_ARGS.iter().find_map(|k| string_field(args, k)).filter(|p| !p.is_empty())?;
    let raw = file_uri_path(raw).unwrap_or_else(|| raw.to_string());
    match dir {
        Some(dir) if !raw.starts_with('/') && !is_win_absolute(&raw) => Some(posix_normalize(&format!("{dir}/{raw}"))),
        _ => Some(raw),
    }
}

/// The prompt of a USER_INPUT step: the `<USER_REQUEST>` text, or the whole content when the tag is missing.
pub(crate) fn user_request(content: &str) -> String {
    const OPEN: &str = "<USER_REQUEST>";
    const CLOSE: &str = "</USER_REQUEST>";
    match content.find(OPEN).map(|i| i + OPEN.len()) {
        // The last close tag: the tags after the request never contain it, the request itself might.
        Some(start) => {
            let end = content.rfind(CLOSE).filter(|&e| e >= start).unwrap_or(content.len());
            js_trim(&content[start..end]).to_string()
        }
        None if content.trim_start().starts_with('<') => String::new(),
        None => content.to_string(),
    }
}

/// Parse a transcript's content (already read). Lines that are not JSON objects (a truncated tail) are skipped; a
/// step written twice under the same `step_index` keeps its last version in its first position.
pub fn parse_antigravity_content(content: &[u8], conv: &AgyTranscript, mut opts: ParseOptions<'_>) -> ParsedTranscript {
    let mut steps: Vec<Value> = Vec::new();
    let mut by_index: HashMap<i64, usize> = HashMap::new();
    for line in content.split(|&b| b == b'\n') {
        let Ok(step) = serde_json::from_slice::<Value>(line) else { continue };
        if !step.is_object() {
            continue;
        }
        match step.get("step_index").and_then(Value::as_i64) {
            Some(i) => match by_index.get(&i) {
                Some(&at) => steps[at] = step,
                None => {
                    by_index.insert(i, steps.len());
                    steps.push(step);
                }
            },
            None => steps.push(step),
        }
    }

    let budget = chunk_budget(&opts);
    let dir = conv.dirs.first().map(String::as_str);
    let (mut first_ts, mut last_ts) = (0i64, 0i64);
    let mut p = Parser::new(&mut opts);
    for step in &steps {
        let ts = parse_ts(step.get("created_at"));
        if ts != 0 {
            if first_ts == 0 || ts < first_ts {
                first_ts = ts;
            }
            last_ts = last_ts.max(ts);
        }
        match str_field(step, "type") {
            Some("USER_INPUT") => {
                let prompt = user_request(str_field(step, "content").unwrap_or(""));
                p.open_prompt(&prompt, ts, false, false);
            }
            Some("PLANNER_RESPONSE") => {
                let thinking = js_trim(str_field(step, "thinking").unwrap_or(""));
                if !thinking.is_empty() {
                    p.push_assistant(&format!("[thinking] {thinking}"), ts, true, vec![]);
                }
                let text = js_trim(str_field(step, "content").unwrap_or(""));
                if !text.is_empty() {
                    p.push_assistant(text, ts, true, vec![]);
                }
                for call in step.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let name = str_field(call, "name").filter(|n| !n.is_empty()).unwrap_or("tool");
                    let args = call.get("args");
                    let edited = edited_file(name, args, dir);
                    p.push_assistant(&tool_marker(name, args), ts, false, edited.into_iter().collect());
                }
            }
            // GENERIC (tool results) and SYSTEM_MESSAGE are not part of the conversation, as tool results
            // are not for Claude Code.
            _ => {}
        }
    }
    let id = conv.file.id.clone();
    let chunks = p.into_chunks(&id, budget);
    ParsedTranscript {
        meta: SessionMeta {
            id,
            file: conv.file.file.clone(),
            parent_session_id: None,
            cwds: conv.dirs.clone(),
            first_ts,
            last_ts,
            title: conv.title.as_deref().map(redact_secrets),
            git_branch: None,
        },
        chunks,
    }
}

/// Read and parse one conversation transcript.
pub fn parse_antigravity(conv: &AgyTranscript) -> std::io::Result<ParsedTranscript> {
    let bytes = std::fs::read(&conv.file.file)?;
    Ok(parse_antigravity_content(&bytes, conv, ParseOptions::default()))
}

#[cfg(test)]
#[path = "antigravity_tests.rs"]
mod tests;
