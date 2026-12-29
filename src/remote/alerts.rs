//! What a `session` update means for the person, if anything worth a notification, and its text: the rules and
//! wording the relay used (remote/lib/alerts.ts `sessionAlert`, `alertText`, `plainText`), now decided here and sent
//! as an `alert` frame (remote/PROTOCOL.md). The same rules as the iPhone app's local notifications.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAlert {
    Permission { tool: String, summary: String },
    Question { question: String },
    Waiting,
    Finished,
}

impl SessionAlert {
    pub fn kind(&self) -> &'static str {
        match self {
            SessionAlert::Permission { .. } => "permission",
            SessionAlert::Question { .. } => "question",
            SessionAlert::Waiting => "waiting",
            SessionAlert::Finished => "finished",
        }
    }

    fn headline(&self) -> &'static str {
        match self {
            SessionAlert::Permission { .. } => "Permission needed",
            SessionAlert::Question { .. } => "Question",
            SessionAlert::Waiting => "Waiting for you",
            SessionAlert::Finished => "Finished",
        }
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A session's pending, if it has one (null and absent are none).
fn pending(s: &Value) -> Option<&Value> {
    s.get("pending").filter(|p| !p.is_null())
}

/// The pending's `key` (none without a pending or a key).
pub fn pending_key(s: &Value) -> Option<&Value> {
    pending(s).and_then(|p| p.get("key")).filter(|k| !k.is_null())
}

/// It started waiting (for a permission or an answer), or it finished. Only changes of a known session count (never
/// one seen for the first time), and subagent sessions never do.
pub fn session_alert(prev: Option<&Value>, next: &Value) -> Option<SessionAlert> {
    let prev = prev?;
    if next.get("parentId").is_some() {
        return None;
    }
    let (was, is) = (str_of(prev, "state"), str_of(next, "state"));
    if is == "waiting" {
        let new_wait = was != "waiting" || (pending(prev).is_none() && pending(next).is_some()) || pending_key(prev) != pending_key(next);
        if !new_wait {
            return None;
        }
        if let Some(p) = pending(next) {
            match str_of(p, "kind") {
                "permission" => return Some(SessionAlert::Permission { tool: str_of(p, "tool").to_owned(), summary: str_of(p, "summary").to_owned() }),
                "question" => {
                    let first = p.get("questions").and_then(Value::as_array).and_then(|q| q.first());
                    return Some(SessionAlert::Question { question: first.map(|q| str_of(q, "question")).unwrap_or("").to_owned() });
                }
                _ => {}
            }
        }
        return if was == "waiting" { None } else { Some(SessionAlert::Waiting) };
    }
    (is == "done" && was == "working").then_some(SessionAlert::Finished)
}

fn agent_label(agent: &str) -> String {
    match agent {
        "claude" => "Claude Code".into(),
        "antigravity" => "Antigravity".into(),
        "codex" => "Codex".into(),
        "" => "Agent".into(),
        a => {
            let mut c = a.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    }
}

/// Most characters of an alert's body (the relay's push takes 4 KB, and the encrypted form is a third larger).
pub const BODY_MAX: usize = 1200;
pub const TITLE_MAX: usize = 200;
pub const SUBTITLE_MAX: usize = 300;
/// Only this much of a message is looked at (an alert shows far less): bounds the work on a huge reply.
const SCAN_MAX: usize = 4 * BODY_MAX;

/// The longest prefix of `s` of at most `max` UTF-16 units (as JavaScript counts a string), never splitting a char.
fn prefix_utf16(s: &str, max: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &s[..i];
        }
    }
    s
}

/// `s` cut to `max` UTF-16 units, the last one `…`.
pub fn clip(s: &str, max: usize) -> String {
    if s.encode_utf16().count() <= max {
        return s.to_owned();
    }
    format!("{}…", prefix_utf16(s, max.saturating_sub(1)).trim_end())
}

fn re(pattern: &str) -> Regex {
    // The bounded repeats ({0,2000} of a Unicode class) need more room than the default.
    regex::RegexBuilder::new(pattern).size_limit(64 << 20).build().expect("a valid pattern")
}

static FENCE: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^[ \t]*```[^\n]*$"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^#{1,6}[ \t]+"));
static LINK: LazyLock<Regex> = LazyLock::new(|| re(r"!?\[([^\]\n]{0,500})\]\([^)\n]{0,2000}\)"));
static BOLD: LazyLock<Regex> = LazyLock::new(|| re(r"\*\*([^*\n]{1,500})\*\*"));
static UNDERLINE: LazyLock<Regex> = LazyLock::new(|| re(r"__([^_\n]{1,500})__"));
static CODE: LazyLock<Regex> = LazyLock::new(|| re(r"`([^`\n]+)`"));
static TRAILING: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)[ \t]+$"));
static BLANKS: LazyLock<Regex> = LazyLock::new(|| re(r"\n{3,}"));

/// Markdown as plain text for a notification: no fences, emphasis marks, heading marks or link targets.
pub fn plain_text(md: &str) -> String {
    let s = prefix_utf16(md, SCAN_MAX);
    let s = FENCE.replace_all(s, "");
    let s = HEADING.replace_all(&s, "");
    let s = LINK.replace_all(&s, "$1");
    let s = BOLD.replace_all(&s, "$1");
    let s = UNDERLINE.replace_all(&s, "$1");
    let s = CODE.replace_all(&s, "$1");
    let s = TRAILING.replace_all(&s, "");
    let s = BLANKS.replace_all(&s, "\n\n");
    s.trim().to_owned()
}

/// What an alert says besides the alert itself, read when it is sent.
pub struct Context<'a> {
    pub window_name: &'a str,
    pub workspace_name: &'a str,
    /// The session as it is now.
    pub session: &'a Value,
    /// The newest assistant message of the session, if there is one.
    pub last_text: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct AlertText {
    pub title: String,
    pub subtitle: String,
    pub body: String,
}

/// What the alert is about, in a line or a few: the command asked for, the question and its options, or the reply.
fn content(alert: &SessionAlert, ctx: &Context) -> String {
    match alert {
        SessionAlert::Permission { tool, summary } => {
            if summary.is_empty() || tool.is_empty() {
                // Either one alone (Lite reads a permission without its tool call as an empty tool).
                format!("{tool}{summary}")
            } else {
                format!("{tool}: {summary}")
            }
        }
        SessionAlert::Question { question } => {
            let qs = pending(ctx.session).filter(|p| str_of(p, "kind") == "question").and_then(|p| p.get("questions")).and_then(Value::as_array);
            match qs.filter(|q| !q.is_empty()) {
                None => question.clone(),
                Some(qs) => qs
                    .iter()
                    .map(|q| {
                        let options = q.get("options").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                        let mut lines = vec![str_of(q, "question").to_owned()];
                        lines.extend(options.iter().enumerate().map(|(i, o)| format!("{}. {}", i + 1, str_of(o, "label"))));
                        lines.join("\n")
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            }
        }
        SessionAlert::Waiting | SessionAlert::Finished => plain_text(ctx.last_text),
    }
}

/// Title: the agent and what happened ("Claude Code · Permission needed"). Subtitle: where (window › workspace).
/// Body: what it is about (the latest assistant reply, permission command, or question), falling back to the
/// session's title only when no message text is available yet.
pub fn alert_text(alert: &SessionAlert, ctx: &Context) -> AlertText {
    let s = ctx.session;
    let agent = agent_label(str_of(s, "agent"));
    let where_: Vec<&str> = [ctx.window_name, ctx.workspace_name].into_iter().filter(|p| !p.is_empty()).collect();
    let what = content(alert, ctx);
    let what = what.trim();
    let head = str_of(s, "title").trim();
    let body = if !what.is_empty() {
        what.to_owned()
    } else if !head.is_empty() {
        head.to_owned()
    } else {
        format!("{agent} session")
    };
    AlertText {
        title: clip(&format!("{agent} · {}", alert.headline()), TITLE_MAX),
        subtitle: clip(&where_.join(" › "), SUBTITLE_MAX),
        body: clip(&body, BODY_MAX),
    }
}

/// The `alert` frame for session `session_id`.
pub fn frame(session_id: &str, workspace_id: &str, alert: &SessionAlert, text: AlertText) -> Value {
    json!({
        "t": "alert", "sessionId": session_id, "workspaceId": workspace_id, "kind": alert.kind(),
        "title": text.title, "subtitle": text.subtitle, "body": text.body,
    })
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
