//! Handing a conversation from one coding agent to another: Antigravity → Claude Code, and Claude Code →
//! Antigravity.
//!
//! The Claude Code side reads the session's own transcript (`<projects>/<project>/<session>.jsonl`) into the same
//! turns ([`claude_turns`]); the rest (condensing, the Sonnet summary) is shared.
//!
//! Antigravity keeps its live conversation in a closed format that nothing else can resume, and a long one would
//! not fit Claude's context anyway. So the hand-over is a document: the conversation's transcript
//! (`brain/<id>/.system_generated/logs/transcript_full.jsonl`) is condensed to text here (every request of the
//! user, the agent's replies, one line per tool call, the calls that failed), and Claude Sonnet, through the
//! user's own Claude Code login (`claude -p`), writes from it what the next agent needs: the goal, what was done,
//! the decisions and why, what failed, where it stopped. The new Claude Code session starts by reading that, and
//! can search the full condensed log next to it.
//!
//! The condensed text sent to the model has a hard budget: the latest turns stay in full, older ones are
//! shortened (a turn's last reply and a count of its tool calls), then reduced to the request alone, then left
//! out. The file kept for Claude to search is the full version.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::antigravity::{APP_DIRS, tool_marker, user_request};
use crate::distill::{CliRun, claude_env, distill_env, run_cli};
use crate::transcripts::{UserTextKind, classify_user_text, redact_secrets, str_field, tool_marker as claude_tool_marker, user_texts};
use crate::util::{CancelToken, js_trim, one_line};

/// The model that writes the hand-over (the CLI's alias).
pub const HANDOFF_MODEL: &str = "sonnet";
/// What the condensed text sent to the model may hold, in characters: ~100k tokens even for Cyrillic.
pub const SUMMARY_INPUT_CHARS: usize = 240_000;
/// The latest turns are kept in full whatever the budget.
const KEEP_FULL: usize = 3;
const REQUEST_CHARS: usize = 6_000;
const REQUEST_BRIEF_CHARS: usize = 1_500;
const REQUEST_MIN_CHARS: usize = 300;
const REPLY_CHARS: usize = 4_000;
const REPLY_BRIEF_CHARS: usize = 800;
const FAILURE_CHARS: usize = 300;
const QUESTION_CHARS: usize = 600;
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Far above one hand-over's cost; only a runaway hits it.
const BUDGET_USD: &str = "3";
const MAX_OUTPUT_BYTES: usize = 512 * 1024;

const SYSTEM_PROMPT: &str = "You write a hand-over document so that one coding agent can continue a coding session \
that another agent started (Google Antigravity and Claude Code hand over to each other; the log's header says \
which agent wrote it). The input is a condensed log of that session: the user's requests, \
the agent's replies, one line per tool call ([tool] detail) and the calls that failed (↳). Older turns are \
shortened and may be left out.

Write Markdown with these sections, leaving out any that would be empty:
## Goal: what the user wants overall, and the current task.
## Where it stopped: the last thing the user asked, what the agent did about it, and what is unfinished or \
waiting for the user.
## Done so far: what was built or changed, naming files, commands, branches and commits.
## Decisions: what was decided and why, including what the user approved or rejected.
## Tried and failed: approaches and errors not to repeat.
## Next steps: what to do next, in order.
## The user: the language they write in, and the rules and preferences they stated.

Be concrete: exact paths, names, commands, values and error messages. Say what was verified and what was not. \
Write only what the log supports; mark guesses as such. Output the document only, in English, with no preamble.";

/// One turn: a request of the user and what the agent did about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub request: String,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Reply(String),
    /// `[tool] detail`, and the tool's name.
    Tool(String, String),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Detail {
    Full,
    Brief,
    Minimal,
}

/// `<home>/.gemini/<app>/brain/<id>/.system_generated/logs/transcript_full.jsonl` (or `transcript.jsonl`), in the
/// first app dir that has it.
pub fn find_agy_transcript(home: &Path, conversation: &str) -> Option<PathBuf> {
    if conversation.is_empty() || !conversation.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    APP_DIRS.iter().find_map(|app| {
        let logs = home.join(".gemini").join(app).join("brain").join(conversation).join(".system_generated").join("logs");
        ["transcript_full.jsonl", "transcript.jsonl"].iter().map(|n| logs.join(n)).find(|p| p.is_file())
    })
}

/// `<projects>/<project>/<session>.jsonl`: Claude Code's transcript of session `session`, in whichever project
/// folder holds it.
pub fn find_claude_transcript(projects: &Path, session: &str) -> Option<PathBuf> {
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let name = format!("{session}.jsonl");
    let mut found: Vec<PathBuf> = std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|e| e.path().join(&name))
        .filter(|p| p.is_file())
        .collect();
    // A session resumed in another folder can leave a copy behind: the one written last.
    found.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    found.pop()
}

/// Claude Code's transcript as turns, secrets redacted: each prompt of the user (a slash command too) starts a
/// turn; the assistant's text replies, one line per tool call and the tool results marked as errors follow it.
/// Thinking, system reminders and meta records are left out; a compaction's summary of the earlier conversation
/// is a turn of its own. Lines that are not JSON (a truncated tail) and repeated records are skipped.
pub fn claude_turns(content: &[u8]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    let push = |turns: &mut Vec<Turn>, item: Item| match turns.last_mut() {
        Some(t) => t.items.push(item),
        None => turns.push(Turn { request: String::new(), items: vec![item] }),
    };
    let mut seen = std::collections::HashSet::new();
    for line in content.split(|&b| b == b'\n') {
        let Ok(record) = serde_json::from_slice::<Value>(line) else { continue };
        if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(uuid) = str_field(&record, "uuid")
            && !seen.insert(uuid.to_owned())
        {
            continue;
        }
        let content = record.get("message").and_then(|m| m.get("content"));
        match str_field(&record, "type") {
            Some("user") => {
                if record.get("isCompactSummary").and_then(Value::as_bool) == Some(true) {
                    let summary = redact_secrets(js_trim(&user_texts(content).join("\n\n")));
                    if !summary.is_empty() {
                        let request = "(Claude Code compacted the conversation here; its summary of what came before follows.)";
                        turns.push(Turn { request: request.into(), items: vec![Item::Reply(summary)] });
                    }
                    continue;
                }
                for block in content.and_then(Value::as_array).into_iter().flatten() {
                    if str_field(block, "type") == Some("tool_result") && block.get("is_error").and_then(Value::as_bool) == Some(true) {
                        let text = match block.get("content") {
                            Some(Value::String(t)) => t.clone(),
                            c => user_texts(c).join(" "),
                        };
                        push(&mut turns, Item::Failed(one_line(&tail(&redact_secrets(js_trim(&text)), FAILURE_CHARS), FAILURE_CHARS)));
                    }
                }
                if record.get("isMeta").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                for text in user_texts(content) {
                    let request = match classify_user_text(&text) {
                        UserTextKind::Prompt(p) => p,
                        UserTextKind::Command(c) => format!("/{}", c.trim_start_matches('/')),
                        UserTextKind::Notification(_) | UserTextKind::Ignore => continue,
                    };
                    turns.push(Turn { request: redact_secrets(&request), items: vec![] });
                }
            }
            Some("assistant") => {
                for block in content.and_then(Value::as_array).into_iter().flatten() {
                    match str_field(block, "type") {
                        Some("text") => {
                            let reply = redact_secrets(js_trim(str_field(block, "text").unwrap_or("")));
                            if !reply.is_empty() {
                                push(&mut turns, Item::Reply(reply));
                            }
                        }
                        Some("tool_use") => {
                            let name = str_field(block, "name").filter(|n| !n.is_empty()).unwrap_or("tool").to_owned();
                            let line = claude_tool_marker(&name, block.get("input"));
                            push(&mut turns, Item::Tool(redact_secrets(&line), name));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    turns
}

/// The transcript's turns, secrets redacted. Steps are one JSON object per line; a step written again under the
/// same `step_index` keeps its last version, and lines that are not JSON (a truncated tail) are skipped.
pub fn agy_turns(content: &[u8]) -> Vec<Turn> {
    let mut steps: Vec<Value> = Vec::new();
    let mut by_index = std::collections::HashMap::new();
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

    let mut turns: Vec<Turn> = Vec::new();
    let push = |turns: &mut Vec<Turn>, item: Item| match turns.last_mut() {
        Some(t) => t.items.push(item),
        None => turns.push(Turn { request: String::new(), items: vec![item] }),
    };
    for step in &steps {
        let text = |key: &str| redact_secrets(js_trim(str_field(step, key).unwrap_or("")));
        match str_field(step, "type") {
            Some("USER_INPUT") => {
                let request = redact_secrets(&user_request(str_field(step, "content").unwrap_or("")));
                if !request.is_empty() {
                    turns.push(Turn { request, items: vec![] });
                }
            }
            Some("PLANNER_RESPONSE") => {
                let reply = text("content");
                if !reply.is_empty() {
                    push(&mut turns, Item::Reply(reply));
                }
                for call in step.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let name = str_field(call, "name").filter(|n| !n.is_empty()).unwrap_or("tool").to_owned();
                    let args = call.get("args");
                    let line = match (name.as_str(), args.and_then(|a| a.get("questions"))) {
                        ("ask_question", Some(q)) => format!("[ask_question] {}", one_line(&questions(q), QUESTION_CHARS)),
                        _ => tool_marker(&name, args),
                    };
                    push(&mut turns, Item::Tool(redact_secrets(&line), name));
                }
            }
            Some("GENERIC") => {
                let exit = step.get("exit_code").and_then(Value::as_i64).filter(|&c| c != 0);
                let failure = if str_field(step, "status") == Some("ERROR") {
                    Some(text("error")).filter(|e| !e.is_empty()).or_else(|| Some(tail(&text("content"), FAILURE_CHARS)))
                } else {
                    exit.map(|c| format!("exit {c}: {}", tail(&text("content"), FAILURE_CHARS)))
                };
                if let Some(f) = failure {
                    push(&mut turns, Item::Failed(one_line(&f, FAILURE_CHARS)));
                }
            }
            Some("ERROR_MESSAGE") => {
                let error = Some(text("error")).filter(|e| !e.is_empty()).unwrap_or_else(|| text("content"));
                if !error.is_empty() {
                    push(&mut turns, Item::Failed(format!("agent error: {}", one_line(&error, FAILURE_CHARS))));
                }
            }
            _ => {}
        }
    }
    turns
}

/// `ask_question`'s questions with their options, on one line.
fn questions(q: &Value) -> String {
    let mut out = Vec::new();
    for q in q.as_array().into_iter().flatten() {
        let text = q.get("question").and_then(Value::as_str).unwrap_or_default();
        let options: Vec<&str> = q.get("options").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        out.push(if options.is_empty() { text.to_owned() } else { format!("{text} ({})", options.join(" / ")) });
    }
    out.join("; ")
}

/// The first `max` characters of `s`, with `…` when cut.
fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", s[..at].trim_end()),
        None => s.to_owned(),
    }
}

/// The end of `s` in at most `max` characters, starting with `…` when cut.
fn tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_owned();
    }
    let at = s.char_indices().nth(n - max.saturating_sub(1)).map_or(s.len(), |(i, _)| i);
    format!("…{}", s[at..].trim_start())
}

fn render_turn(n: usize, t: &Turn, detail: Detail) -> String {
    let mut out = format!("\n## Turn {n}\n\n");
    let request = match detail {
        Detail::Full => clip(&t.request, REQUEST_CHARS),
        Detail::Brief => clip(&t.request, REQUEST_BRIEF_CHARS),
        Detail::Minimal => clip(&t.request, REQUEST_MIN_CHARS),
    };
    if !request.is_empty() {
        out.push_str(&format!("User: {request}\n\n"));
    }
    let tools: Vec<&str> = t.items.iter().filter_map(|i| if let Item::Tool(_, name) = i { Some(name.as_str()) } else { None }).collect();
    let replies = t.items.iter().filter(|i| matches!(i, Item::Reply(_))).count();
    match detail {
        Detail::Full => {
            for item in &t.items {
                match item {
                    Item::Reply(r) => out.push_str(&format!("Agent: {}\n\n", clip(r, REPLY_CHARS))),
                    Item::Tool(line, _) => out.push_str(&format!("{line}\n")),
                    Item::Failed(f) => out.push_str(&format!("  ↳ failed: {f}\n")),
                }
            }
        }
        Detail::Brief => {
            if let Some(Item::Reply(r)) = t.items.iter().rev().find(|i| matches!(i, Item::Reply(_))) {
                let earlier = if replies > 1 { format!(" ({} earlier replies left out)", replies - 1) } else { String::new() };
                out.push_str(&format!("Agent, last reply{earlier}: {}\n\n", clip(r, REPLY_BRIEF_CHARS)));
            }
            if !tools.is_empty() {
                out.push_str(&format!("({})\n", tool_counts(&tools)));
            }
            for f in t.items.iter().filter_map(|i| if let Item::Failed(f) = i { Some(f) } else { None }).take(3) {
                out.push_str(&format!("  ↳ failed: {f}\n"));
            }
        }
        Detail::Minimal => {
            if replies + tools.len() > 0 {
                out.push_str(&format!("(the agent's {replies} replies and {} tool calls left out)\n", tools.len()));
            }
        }
    }
    out
}

/// `12 tool calls: run_command ×8, edit_file ×4`, most used first.
fn tool_counts(tools: &[&str]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for t in tools {
        match counts.iter_mut().find(|(n, _)| n == t) {
            Some(c) => c.1 += 1,
            None => counts.push((t, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let list: Vec<String> = counts.iter().map(|(n, c)| format!("{n} ×{c}")).collect();
    format!("{} tool calls: {}", tools.len(), list.join(", "))
}

/// The turns as text within `budget` characters (None: no limit, every turn in full). Older turns are shortened
/// first, then reduced to their request, then left out (the first one, which usually states the goal, last);
/// the latest [`KEEP_FULL`] stay in full, and if those alone are over budget the text keeps its end.
pub fn condense(header: &str, turns: &[Turn], budget: Option<usize>) -> String {
    let n = turns.len();
    let mut detail = vec![Detail::Full; n];
    let mut parts: Vec<Option<String>> = turns.iter().enumerate().map(|(i, t)| Some(render_turn(i + 1, t, Detail::Full))).collect();
    let size = |parts: &[Option<String>]| header.chars().count() + parts.iter().flatten().map(|p| p.chars().count()).sum::<usize>();
    if let Some(budget) = budget {
        let older = n.saturating_sub(KEEP_FULL);
        'levels: for level in [Detail::Brief, Detail::Minimal] {
            for i in 0..older {
                if size(&parts) <= budget {
                    break 'levels;
                }
                if detail[i] < level {
                    detail[i] = level;
                    parts[i] = Some(render_turn(i + 1, &turns[i], level));
                }
            }
        }
        // Room for the notes on what was left out: at most two runs of turns (before the first kept one, after it).
        const NOTES: usize = 2 * 40;
        let order = (1..older).chain((older > 0).then_some(0));
        for i in order {
            let notes = if parts.iter().any(Option::is_none) { NOTES } else { 0 };
            if size(&parts) + notes <= budget {
                break;
            }
            parts[i] = None;
        }
    }
    let mut out = header.to_owned();
    let mut omitted = 0;
    for part in &parts {
        match part {
            Some(p) => {
                if omitted > 0 {
                    out.push_str(&format!("\n({omitted} earlier turns left out)\n"));
                    omitted = 0;
                }
                out.push_str(p);
            }
            None => omitted += 1,
        }
    }
    match budget {
        Some(b) if out.chars().count() > b => tail(&out, b),
        _ => out,
    }
}

/// argv after the executable: a one-shot Sonnet completion with no tools, settings, MCP servers or saved session.
pub fn summary_args() -> Vec<String> {
    [
        "-p",
        "--model",
        HANDOFF_MODEL,
        "--no-session-persistence",
        "--tools",
        "",
        "--strict-mcp-config",
        "--setting-sources",
        "",
        "--max-budget-usd",
        BUDGET_USD,
        "--system-prompt",
        SYSTEM_PROMPT,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Ask Claude Code to write the hand-over from `condensed`, run in `cwd` (outside every workspace, so no project
/// context is picked up). Err is a message for the user.
pub fn summarize(exe: PathBuf, cwd: &Path, condensed: &str, cancel: &CancelToken) -> Result<String, String> {
    let env = distill_env(claude_env());
    let run = run_cli(exe, summary_args(), cwd, env, condensed, MAX_OUTPUT_BYTES, TIMEOUT, cancel)
        .map_err(|e| format!("could not start Claude Code: {e}"))?;
    summary_of(run, cancel)
}

fn summary_of(run: CliRun, cancel: &CancelToken) -> Result<String, String> {
    if cancel.is_cancelled() {
        return Err("cancelled".into());
    }
    if run.timed_out {
        return Err("Claude Code timed out".into());
    }
    if run.out_total > MAX_OUTPUT_BYTES {
        return Err("Claude Code wrote more than expected; stopped".into());
    }
    let out = String::from_utf8_lossy(&run.out).trim().to_owned();
    if run.status.is_some_and(|s| s.success()) && !out.is_empty() {
        return Ok(out);
    }
    let err = String::from_utf8_lossy(&run.err).into_owned();
    let said = [out.as_str(), err.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let code = run.status.and_then(|s| s.code()).map_or("signal".to_owned(), |c| c.to_string());
    Err(if said.is_empty() { format!("Claude Code exited ({code})") } else { format!("Claude Code exited ({code}): {}", tail(&one_line(&said, 2_000), 300)) })
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
