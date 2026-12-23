//! A transcript read entry by entry, for showing a live conversation (SplitGrid Remote) rather than indexing it.
//!
//! [`crate::transcripts`] and [`crate::antigravity`] fold a transcript into turns for search; this module keeps each
//! record's parts apart: the prompt, each reply, each tool call and each tool result, with the ids the transcript
//! gives them. It reuses the same record rules (which user records are real prompts, which are command output,
//! task notifications or injected noise; Antigravity's `<USER_REQUEST>` and step rewrites), so both views agree on
//! what the user typed. Thinking is never returned, and nothing is redacted or cut here: the caller decides what it
//! sends where.

use serde_json::Value;

use crate::transcripts::{
    UserTextKind, classify_user_text, kind_is, origin_kind, peer_message_body, skipped_by_prefix, str_field, strip_inline_noise, user_texts,
};
use crate::util::{js_trim, parse_ts, truthy};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    User,
    Assistant,
    ToolCall,
    ToolResult,
    Notice,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    /// "Bash: npm test", "Edit: /a/b.rs": the call in one line.
    pub summary: String,
    pub input: Value,
}

/// One part of a transcript record.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub kind: EntryKind,
    /// ms since the epoch; 0 when the record has no time.
    pub ts: i64,
    pub text: Option<String>,
    pub tool: Option<Tool>,
    /// Pairs a tool call with its result.
    pub call_id: Option<String>,
    pub is_error: bool,
}

impl Entry {
    fn text(kind: EntryKind, ts: i64, text: String) -> Self {
        Entry { kind, ts, text: Some(text), tool: None, call_id: None, is_error: false }
    }
}

/// What one transcript line holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    /// The record's own id: Claude's `uuid`, Antigravity's `step_index`. A record written again under the same id
    /// (an Antigravity step updated in place, a Claude record repeated on resume) carries the same one.
    pub id: Option<String>,
    pub entries: Vec<Entry>,
    /// The title the user gave the session (Claude's `custom-title`, written by `/rename`). The generated
    /// `ai-title` is not read: a session is named by the user, or by its pane.
    pub title: Option<String>,
    /// The model the session uses from here on: a reply's `message.model` (an id such as `claude-opus-5-5`; not
    /// `<synthetic>`), or the name `/model` reports in its output ("Set model to `Sonnet 5.5` …").
    pub model: Option<String>,
}

/// "[Bash] npm test" (the history's tool marker) → "Bash: npm test".
fn summary_of(marker: &str) -> String {
    let Some(rest) = marker.strip_prefix('[') else { return marker.to_owned() };
    match rest.split_once(']') {
        Some((name, detail)) if !detail.trim().is_empty() => format!("{name}: {}", detail.trim()),
        Some((name, _)) => name.to_owned(),
        None => marker.to_owned(),
    }
}

/// A tool result's text: the string, or its text blocks joined (an image is a marker).
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| match str_field(b, "type") {
                Some("text") => str_field(b, "text").map(str::to_owned),
                Some("image") => Some("[image]".to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// One line of a Claude Code transcript. Lines that aren't records (a torn tail, an empty line) give an empty
/// [`Record`].
pub fn claude_line(line: &[u8]) -> Record {
    if line.is_empty() || skipped_by_prefix(line) {
        return Record::default();
    }
    let Ok(record) = serde_json::from_slice::<Value>(line) else { return Record::default() };
    if !record.is_object() {
        return Record::default();
    }
    let id = str_field(&record, "uuid").filter(|u| !u.is_empty()).map(str::to_owned);
    let ts = parse_ts(record.get("timestamp"));
    let mut out = Record { id, ..Record::default() };
    match str_field(&record, "type") {
        Some("user") => {
            claude_user(&record, ts, &mut out.entries);
            out.model = model_switched(&record);
        }
        Some("assistant") => {
            claude_assistant(&record, ts, &mut out.entries);
            out.model = record.pointer("/message/model").and_then(Value::as_str).filter(|m| !m.is_empty() && *m != "<synthetic>").map(str::to_owned);
        }
        Some("attachment") => claude_attachment(&record, ts, &mut out.entries),
        Some("system") if str_field(&record, "subtype") == Some("compact_boundary") => {
            out.entries.push(Entry::text(EntryKind::Notice, ts, "Conversation compacted".into()));
        }
        Some("custom-title") => {
            out.title = str_field(&record, "customTitle").map(js_trim).filter(|t| !t.is_empty()).map(str::to_owned);
        }
        _ => {}
    }
    out
}

/// The model a `/model` command's output names: "Set model to `Sonnet 5.5`" (with or without the backticks).
fn model_switched(record: &Value) -> Option<String> {
    let text = user_texts(record.get("message").and_then(|m| m.get("content"))).join("\n");
    let rest = text.split("<local-command-stdout>").nth(1)?.split("</local-command-stdout>").next()?;
    let rest = js_trim(rest).strip_prefix("Set model to ")?;
    let name = match rest.strip_prefix('`') {
        Some(quoted) => quoted.split('`').next()?,
        None => rest.split(" and ").next()?,
    };
    let name = js_trim(name);
    (!name.is_empty() && name.len() <= 100).then(|| name.to_owned())
}

fn claude_user(record: &Value, ts: i64, out: &mut Vec<Entry>) {
    let content = record.get("message").and_then(|m| m.get("content"));
    // Tool results ride in user records.
    if let Some(Value::Array(blocks)) = content {
        for b in blocks.iter().filter(|b| str_field(b, "type") == Some("tool_result")) {
            let mut e = Entry::text(EntryKind::ToolResult, ts, result_text(b.get("content")));
            e.call_id = str_field(b, "tool_use_id").map(str::to_owned);
            e.is_error = truthy(b.get("is_error"));
            out.push(e);
        }
    }
    let texts = user_texts(content);
    if texts.is_empty() {
        return;
    }
    let joined = texts.join("\n");
    if truthy(record.get("isCompactSummary")) {
        out.push(Entry::text(EntryKind::Notice, ts, format!("Compaction summary: {}", js_trim(&joined))));
        return;
    }
    let origin = origin_kind(record.get("origin"));
    let turn_origin = record.get("turnOrigin").and_then(Value::as_str);
    if kind_is(origin, "peer") || turn_origin == Some("peer") {
        let body = peer_message_body(&joined);
        if !body.is_empty() {
            out.push(Entry::text(EntryKind::User, ts, format!("[peer message] {body}")));
        }
        return;
    }
    if truthy(record.get("isMeta")) {
        let body = strip_inline_noise(&joined);
        if !body.is_empty() && turn_origin == Some("scheduled") {
            out.push(Entry::text(EntryKind::User, ts, format!("[scheduled] {body}")));
        } else if !body.is_empty() && kind_is(origin, "coordinator") {
            out.push(Entry::text(EntryKind::User, ts, body));
        }
        return;
    }
    if kind_is(origin, "task-notification") || turn_origin == Some("task_notification") {
        if let UserTextKind::Notification(t) | UserTextKind::Prompt(t) = classify_user_text(&joined)
            && !t.is_empty()
        {
            out.push(Entry::text(EntryKind::Notice, ts, t));
        }
        return;
    }
    let mut prompts = Vec::new();
    for text in &texts {
        match classify_user_text(text) {
            UserTextKind::Prompt(t) => prompts.push(t),
            UserTextKind::Command(t) => out.push(Entry::text(EntryKind::User, ts, t)),
            UserTextKind::Notification(t) if !t.is_empty() => out.push(Entry::text(EntryKind::Notice, ts, t)),
            _ => {}
        }
    }
    if !prompts.is_empty() {
        out.push(Entry::text(EntryKind::User, ts, prompts.join("\n")));
    }
}

fn claude_assistant(record: &Value, ts: i64, out: &mut Vec<Entry>) {
    let message = record.get("message");
    let content = message.and_then(|m| m.get("content"));
    if truthy(record.get("isApiErrorMessage")) {
        let text = user_texts(content).join("\n");
        if !js_trim(&text).is_empty() {
            out.push(Entry::text(EntryKind::Notice, ts, js_trim(&text).to_owned()));
        }
        return;
    }
    if message.and_then(|m| m.get("model")).and_then(Value::as_str) == Some("<synthetic>") {
        return;
    }
    match content {
        Some(Value::String(s)) if !js_trim(s).is_empty() => out.push(Entry::text(EntryKind::Assistant, ts, js_trim(s).to_owned())),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                match str_field(block, "type") {
                    Some("text") => {
                        let t = js_trim(str_field(block, "text").unwrap_or(""));
                        if !t.is_empty() {
                            out.push(Entry::text(EntryKind::Assistant, ts, t.to_owned()));
                        }
                    }
                    Some("tool_use") => {
                        let name = str_field(block, "name").filter(|n| !n.is_empty()).unwrap_or("tool");
                        let input = block.get("input").cloned().unwrap_or(Value::Null);
                        let summary = summary_of(&crate::transcripts::tool_marker(name, Some(&input)));
                        out.push(Entry {
                            kind: EntryKind::ToolCall,
                            ts,
                            text: None,
                            tool: Some(Tool { name: name.to_owned(), summary, input }),
                            call_id: str_field(block, "id").map(str::to_owned),
                            is_error: false,
                        });
                    }
                    // Thinking (and redacted thinking) is never shown.
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// A prompt queued while the agent worked.
fn claude_attachment(record: &Value, ts: i64, out: &mut Vec<Entry>) {
    let Some(att) = record.get("attachment") else { return };
    if str_field(att, "type") != Some("queued_command") || truthy(att.get("isMeta")) || str_field(att, "commandMode") != Some("prompt") {
        return;
    }
    let origin = origin_kind(att.get("origin"));
    if origin.is_some() && !kind_is(origin, "human") {
        return;
    }
    let text = match att.get("prompt") {
        Some(Value::String(s)) => s.clone(),
        other => user_texts(other).join("\n"),
    };
    if let UserTextKind::Prompt(t) | UserTextKind::Command(t) = classify_user_text(&text) {
        out.push(Entry::text(EntryKind::User, ts, t));
    }
}

/// One line (step) of an Antigravity transcript. A step rewritten under the same `step_index` gives the same id.
pub fn antigravity_line(line: &[u8]) -> Record {
    let Ok(step) = serde_json::from_slice::<Value>(line) else { return Record::default() };
    if !step.is_object() {
        return Record::default();
    }
    let id = step.get("step_index").and_then(Value::as_i64).map(|i| i.to_string());
    let ts = parse_ts(step.get("created_at"));
    let mut entries = Vec::new();
    match str_field(&step, "type") {
        Some("USER_INPUT") => {
            let prompt = crate::antigravity::user_request(str_field(&step, "content").unwrap_or(""));
            if !js_trim(&prompt).is_empty() {
                entries.push(Entry::text(EntryKind::User, ts, js_trim(&prompt).to_owned()));
            }
        }
        Some("PLANNER_RESPONSE") => {
            let text = js_trim(str_field(&step, "content").unwrap_or(""));
            if !text.is_empty() {
                entries.push(Entry::text(EntryKind::Assistant, ts, text.to_owned()));
            }
            for call in step.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                let name = str_field(call, "name").filter(|n| !n.is_empty()).unwrap_or("tool");
                let input = call.get("args").cloned().unwrap_or(Value::Null);
                let summary = summary_of(&crate::antigravity::tool_marker(name, Some(&input)));
                entries.push(Entry {
                    kind: EntryKind::ToolCall,
                    ts,
                    text: None,
                    tool: Some(Tool { name: name.to_owned(), summary, input }),
                    call_id: str_field(call, "id").map(str::to_owned),
                    is_error: false,
                });
            }
        }
        // A tool's output.
        Some("GENERIC") => {
            let text = str_field(&step, "content").unwrap_or("");
            if !js_trim(text).is_empty() {
                let mut e = Entry::text(EntryKind::ToolResult, ts, text.to_owned());
                e.is_error = str_field(&step, "status") == Some("ERROR");
                entries.push(e);
            }
        }
        _ => {}
    }
    Record { id, entries, ..Record::default() }
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
