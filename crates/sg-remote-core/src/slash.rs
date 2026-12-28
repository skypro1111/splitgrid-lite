use std::collections::{BTreeSet, HashMap};

use chrono::{Datelike, FixedOffset, TimeZone};

use crate::json_util::js_trim;
use crate::protocol::{Launcher, Resumable, SlashCommand};

/// The text after a leading `/` while the command name is still being typed (no whitespace yet), else `None`.
#[uniffi::export]
pub fn slash_query(draft: String) -> Option<String> {
    let q = draft.strip_prefix('/')?;
    if q.chars().any(char::is_whitespace) {
        None
    } else {
        Some(q.to_string())
    }
}

/// Commands whose name contains `query` (case-insensitive): prefix matches first, each group in list order.
#[uniffi::export]
pub fn filter_commands(list: Vec<SlashCommand>, query: String) -> Vec<SlashCommand> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return list;
    }
    let mut prefix = Vec::new();
    let mut inner = Vec::new();
    for c in list {
        let n = c.name.to_lowercase();
        if n.starts_with(&q) {
            prefix.push(c);
        } else if n.contains(&q) {
            inner.push(c);
        }
    }
    prefix.extend(inner);
    prefix
}

/// The draft after picking `c`: `/name` replaces the typed name (or goes in front of a draft without one),
/// with a trailing space when the command takes arguments.
#[uniffi::export]
pub fn pick_command(draft: String, command: SlashCommand) -> String {
    let takes_args = command.args.as_deref().is_some_and(|a| !a.is_empty());
    let head = format!("/{}{}", command.name, if takes_args { " " } else { "" });
    if !draft.starts_with('/') {
        let trimmed = js_trim(&draft);
        if trimmed.is_empty() {
            return head;
        }
        let body = draft.trim_start_matches(char::is_whitespace);
        return format!("{head}{}{body}", if takes_args { "" } else { " " });
    }
    let after_slash = &draft[1..];
    let after_name = after_slash.trim_start_matches(|c: char| !c.is_whitespace());
    let rest = after_name.trim_start_matches(char::is_whitespace);
    if rest.is_empty() {
        head
    } else {
        format!("/{} {rest}", command.name)
    }
}

/// Short label of a command's source.
#[uniffi::export]
pub fn source_label(source: String) -> String {
    if source.is_empty() {
        "other".to_string()
    } else {
        source.chars().take(12).collect()
    }
}

// ── /resume ──────────────────────────────────────────────────────────────────

#[uniffi::export]
pub fn resume_command() -> SlashCommand {
    SlashCommand {
        name: "resume".to_string(),
        description: Some("Resume an earlier session of this project".to_string()),
        source: "builtin".to_string(),
        args: Some("[session]".to_string()),
    }
}

fn utf16_less(a: &str, b: &str) -> bool {
    a.encode_utf16().lt(b.encode_utf16())
}

/// `commands`, with `/resume` added (in name order) when there is a resumable list and the commands lack it.
#[uniffi::export]
pub fn with_resume(mut commands: Vec<SlashCommand>, resumable: Option<Vec<Resumable>>) -> Vec<SlashCommand> {
    let rc = resume_command();
    if resumable.is_none() || commands.iter().any(|c| c.name == rc.name) {
        return commands;
    }
    if let Some(i) = commands.iter().position(|c| utf16_less(&rc.name, &c.name)) {
        commands.insert(i, rc);
    } else {
        commands.push(rc);
    }
    commands
}

/// The filter typed after `/resume ` (trimmed; `""` right after the space), else `None`.
#[uniffi::export]
pub fn resume_query(draft: String) -> Option<String> {
    let rest = draft.strip_prefix("/resume")?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_whitespace() {
        return None;
    }
    Some(js_trim(chars.as_str()).to_string())
}

/// Entries whose title contains `query` (case-insensitive), or whose id starts with it; list order.
#[uniffi::export]
pub fn filter_resumable(list: Vec<Resumable>, query: String) -> Vec<Resumable> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return list;
    }
    list.into_iter()
        .filter(|r| r.title.to_lowercase().contains(&q) || r.id.to_lowercase().starts_with(&q))
        .collect()
}

/// The prompt that opens `r`.
#[uniffi::export]
pub fn resume_prompt(resumable: Resumable) -> String {
    format!("/resume {}", resumable.id)
}

// ── /model ───────────────────────────────────────────────────────────────────

#[uniffi::export]
pub fn model_command() -> SlashCommand {
    SlashCommand {
        name: "model".to_string(),
        description: Some("Switch the model (also the default for new sessions)".to_string()),
        source: "builtin".to_string(),
        args: Some("[default|opus|fable|sonnet|haiku]".to_string()),
    }
}

/// `commands`, with `/model` added (in name order) for a Claude Code session whose commands lack it.
#[uniffi::export]
pub fn with_model(mut commands: Vec<SlashCommand>, agent: String) -> Vec<SlashCommand> {
    let mc = model_command();
    if agent != "claude" || commands.is_empty() || commands.iter().any(|c| c.name == mc.name) {
        return commands;
    }
    if let Some(i) = commands.iter().position(|c| utf16_less(&mc.name, &c.name)) {
        commands.insert(i, mc);
    } else {
        commands.push(mc);
    }
    commands
}

/// The names a `/model` command offers: its argument hint `[a|b|c]` split, else the built-in list.
#[uniffi::export]
pub fn model_choices(command: Option<SlashCommand>) -> Vec<String> {
    let parsed = command.as_ref().and_then(|c| c.args.as_deref()).map(parse_model_hint).unwrap_or_default();
    if !parsed.is_empty() {
        return parsed;
    }
    parse_model_hint(model_command().args.as_deref().unwrap_or(""))
}

fn parse_model_hint(hint: &str) -> Vec<String> {
    let trimmed = js_trim(hint);
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return Vec::new();
    };
    inner
        .split('|')
        .map(|part| js_trim(part).to_string())
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_whitespace))
        .collect()
}

/// The filter typed after `/model ` (trimmed; `""` right after the space), else `None`.
#[uniffi::export]
pub fn model_query(draft: String) -> Option<String> {
    let rest = draft.strip_prefix("/model")?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !first.is_whitespace() {
        return None;
    }
    Some(js_trim(chars.as_str()).to_string())
}

/// Choices starting with `query` (case-insensitive), list order.
#[uniffi::export]
pub fn filter_models(list: Vec<String>, query: String) -> Vec<String> {
    let q = query.to_lowercase();
    if q.is_empty() {
        return list;
    }
    list.into_iter().filter(|m| m.to_lowercase().starts_with(&q)).collect()
}

/// Whether `choice` names the model a session reports (`"opus"` for `"Opus 5.5"`); `"default"` never does.
#[uniffi::export]
pub fn model_matches(choice: String, current: Option<String>) -> bool {
    let Some(current) = current else {
        return false;
    };
    if choice == "default" {
        return false;
    }
    current.to_lowercase().split(' ').next() == Some(choice.to_lowercase().as_str())
}

// ── Time & agent labels ──────────────────────────────────────────────────────

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// `"just now"`, `"5 min ago"`, `"3 h ago"` (today), `"yesterday"`, `"4 days ago"`, then `"Mar 5"` / `"Mar 5, 2024"`.
/// Uses `tz_offset_secs` (seconds east of UTC, e.g. `+10800` for UTC+3) so formatting is pure and deterministic.
#[uniffi::export]
pub fn relative_time(ts_ms: f64, now_ms: f64, tz_offset_secs: i32) -> String {
    let diff = now_ms - ts_ms;
    if diff < 60_000.0 {
        return "just now".to_string();
    }
    if diff < 3_600_000.0 {
        return format!("{} min ago", (diff / 60_000.0) as i64);
    }
    let tz = FixedOffset::east_opt(tz_offset_secs).unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset 0 is valid"));
    let dt_ts = tz.timestamp_millis_opt(ts_ms as i64).single();
    let dt_now = tz.timestamp_millis_opt(now_ms as i64).single();
    let (Some(a), Some(b)) = (dt_ts, dt_now) else {
        return format!("{} h ago", (diff / 3_600_000.0) as i64);
    };
    let days = b.date_naive().signed_duration_since(a.date_naive()).num_days();
    if days <= 0 {
        return format!("{} h ago", (diff / 3_600_000.0) as i64);
    }
    if days == 1 {
        return "yesterday".to_string();
    }
    if days < 7 {
        return format!("{days} days ago");
    }
    let mon = MONTHS[(a.month().saturating_sub(1) as usize).min(11)];
    if a.year() == b.year() {
        format!("{mon} {}", a.day())
    } else {
        format!("{mon} {}, {}", a.day(), a.year())
    }
}

/// The tree's short age: `"now"`, `"5m"`, `"3h"`, `"2d"`.
#[uniffi::export]
pub fn short_age(ms: f64, now_ms: f64) -> String {
    let d = (((now_ms - ms) / 1000.0).round() as i64).max(0);
    if d < 45 {
        return "now".to_string();
    }
    if d < 3600 {
        return format!("{}m", ((d as f64) / 60.0).round() as i64);
    }
    if d < 86400 {
        return format!("{}h", ((d as f64) / 3600.0).round() as i64);
    }
    format!("{}d", ((d as f64) / 86400.0).round() as i64)
}

/// `"Claude Code"`, `"Antigravity"`, `"Codex"`, else the agent capitalized (or `"Agent"` when empty).
#[uniffi::export]
pub fn agent_label(agent: String) -> String {
    match agent.as_str() {
        "claude" => "Claude Code".to_string(),
        "antigravity" => "Antigravity".to_string(),
        "codex" => "Codex".to_string(),
        "" => "Agent".to_string(),
        other => {
            let mut chars = other.chars();
            let mut out = String::with_capacity(other.len());
            if let Some(first) = chars.next() {
                for uc in first.to_uppercase() {
                    out.push(uc);
                }
                out.push_str(chars.as_str());
            }
            out
        }
    }
}

// ── New agent: one entry per agent ───────────────────────────────────────────

/// The command an agent is started with unless Settings name another.
#[uniffi::export]
pub fn default_command(agent: String) -> String {
    default_command_str(&agent).to_string()
}

fn default_command_str(agent: &str) -> &str {
    if agent == "antigravity" { "agy" } else { agent }
}

const KNOWN_AGENTS: [&str; 3] = ["claude", "antigravity", "codex"];

/// One launcher per agent (Claude Code, Antigravity, Codex, then others in window order), using `chosen[agent]`
/// when offered, else the agent's own default command, else its first wrapper; then unknown-agent launchers.
#[uniffi::export]
pub fn agent_launchers(launchers: Vec<Launcher>, chosen: HashMap<String, String>) -> Vec<Launcher> {
    let mut groups: HashMap<String, Vec<Launcher>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut rest: Vec<Launcher> = Vec::new();
    for l in launchers {
        if let Some(a) = &l.agent {
            if !groups.contains_key(a) {
                order.push(a.clone());
            }
            groups.entry(a.clone()).or_default().push(l);
        } else {
            rest.push(l);
        }
    }
    let mut sorted_order: Vec<String> = KNOWN_AGENTS
        .iter()
        .filter(|&&a| groups.contains_key(a))
        .map(|&a| a.to_string())
        .collect();
    for a in order {
        if !KNOWN_AGENTS.contains(&a.as_str()) {
            sorted_order.push(a);
        }
    }
    let mut picked: Vec<Launcher> = Vec::new();
    for a in sorted_order {
        let g = groups.get(&a).map(Vec::as_slice).unwrap_or(&[]);
        if let Some(choice) = chosen.get(&a) {
            if let Some(own) = g.iter().find(|l| &l.cmd == choice) {
                picked.push(own.clone());
                continue;
            }
            if let Some(i) = rest.iter().position(|l| &l.cmd == choice) {
                let item = rest.remove(i);
                picked.push(Launcher {
                    cmd: item.cmd,
                    agent: Some(a),
                });
                continue;
            }
        }
        let def = default_command_str(&a);
        if let Some(found) = g.iter().find(|l| l.cmd == def).or_else(|| g.first()) {
            picked.push(found.clone());
        }
    }
    picked.extend(rest);
    picked
}

/// Cleans typed agent commands for Settings: trimmed; empty or equal to the agent's default command is omitted.
#[uniffi::export]
pub fn clean_agent_commands(typed: HashMap<String, String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (k, v) in typed {
        let cmd = js_trim(&v);
        if !cmd.is_empty() && cmd != default_command_str(&k) {
            out.insert(k, cmd.to_string());
        }
    }
    out
}

/// Whether any of `launchers` can start `agent` with `cmd`.
#[uniffi::export]
pub fn offers_command(launchers: Vec<Launcher>, agent: String, cmd: String) -> bool {
    launchers.iter().any(|l| l.cmd == cmd && (l.agent.is_none() || l.agent.as_deref() == Some(agent.as_str())))
}

/// The agents Settings has a command field for: the known ones, then any other in `launchers` sorted by name.
#[uniffi::export]
pub fn command_agents(launchers: Vec<Launcher>) -> Vec<String> {
    let mut out: Vec<String> = KNOWN_AGENTS.iter().map(|&s| s.to_string()).collect();
    let mut extras: BTreeSet<String> = BTreeSet::new();
    for l in launchers {
        if let Some(a) = l.agent
            && !KNOWN_AGENTS.contains(&a.as_str())
        {
            extras.insert(a);
        }
    }
    out.extend(extras);
    out
}
