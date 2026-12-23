//! A session's slash commands (remote/PROTOCOL.md, `commands`), read from disk by the producer thread: pure
//! functions of a home folder and the session's cwd, so tests use a temp dir.
//!
//! Claude Code: [`CLAUDE_BUILTINS`], `~/.claude/commands/**/*.md` (the relative path with `/` → `:`),
//! `~/.claude/skills/*/SKILL.md`, the same two under `<cwd>/.claude`, and the skills and commands of the plugins
//! `~/.claude/settings.json` enables (`enabledPlugins: { "name@marketplace": true }`), found through
//! `~/.claude/plugins/installed_plugins.json` (`plugins["name@marketplace"][].installPath`) as `plugin:name`.
//! Antigravity: its skills (`~/.gemini/config/skills`, `<cwd>/.agents/skills` and the CLI's built-in ones),
//! without those marked `disable-slash-command`. Codex: none.
//!
//! Only names, one-line descriptions and argument hints leave the machine, redacted. On a clash the project's
//! entry wins over the user's, the user's over a plugin's, and any of them over a built-in; the 300 kept are
//! taken in that order, then sorted by name.

use std::collections::{BTreeMap, HashMap};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// The most commands sent per session.
pub const MAX: usize = 300;
/// Descriptions and argument hints, at most.
pub const TEXT_MAX: usize = 200;
/// The front matter is read from at most this much of a file.
const HEAD_MAX: u64 = 16 * 1024;
/// `commands/` is walked this deep, and at most this many entries per folder tree.
const DEPTH_MAX: usize = 5;
const ENTRIES_MAX: usize = 2000;

/// `/model`'s argument hint: the aliases Claude Code 2.1 offers, which viewers list as choices.
pub const MODEL_ARGS: &str = "[default|opus|fable|sonnet|haiku]";

/// Claude Code's built-ins that work without an interactive dialog: (name, description, argument hint).
pub const CLAUDE_BUILTINS: &[(&str, &str, Option<&str>)] = &[
    ("clear", "Clear the conversation history and free up context", None),
    ("compact", "Clear the conversation history but keep a summary in context", Some("[instructions]")),
    ("context", "Show the current context usage", None),
    ("code-review", "Review the current diff for correctness bugs", Some("[level] [target]")),
    ("init", "Initialize a new CLAUDE.md file with codebase documentation", None),
    // With a name it switches at once (and Claude Code saves it as the default for new sessions); bare, it opens a
    // picker the remote can't drive. The hint lists the names viewers offer.
    ("model", "Switch the model (also the default for new sessions)", Some(MODEL_ARGS)),
    ("resume", "Resume an earlier conversation", Some("[session]")),
    ("security-review", "Complete a security review of the pending changes on the current branch", None),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub source: &'static str,
    pub args: Option<String>,
}

/// The commands of a session of `agent` ("claude", "antigravity"); None for agents without (Codex).
pub fn for_session(agent: &str, home: &Path, cwd: Option<&Path>) -> Option<Vec<SlashCommand>> {
    match agent {
        "claude" => Some(claude(home, cwd)),
        "antigravity" => Some(antigravity(home, cwd)),
        _ => None,
    }
}

pub fn claude(home: &Path, cwd: Option<&Path>) -> Vec<SlashCommand> {
    let user_root = home.join(".claude");
    let mut project = Vec::new();
    if let Some(cwd) = cwd.filter(|c| c.is_absolute()) {
        let root = cwd.join(".claude");
        // The project is the user's home: its `.claude` is the user's own, read once below.
        if root != user_root {
            read_commands(&root.join("commands"), None, "project", &mut project);
            read_skills(&root.join("skills"), None, "project", Hidden::Claude, &mut project);
        }
    }
    let mut user = Vec::new();
    read_commands(&user_root.join("commands"), None, "user", &mut user);
    read_skills(&user_root.join("skills"), None, "user", Hidden::Claude, &mut user);
    let mut plugins = Vec::new();
    for (namespace, dir) in claude_plugins(home) {
        read_commands(&dir.join("commands"), Some(&namespace), "plugin", &mut plugins);
        read_skills(&dir.join("skills"), Some(&namespace), "plugin", Hidden::Claude, &mut plugins);
    }
    let builtins = CLAUDE_BUILTINS
        .iter()
        .map(|(name, d, args)| SlashCommand { name: (*name).into(), description: Some((*d).into()), source: "builtin", args: args.map(str::to_owned) })
        .collect();
    merge([project, user, plugins, builtins])
}

pub fn antigravity(home: &Path, cwd: Option<&Path>) -> Vec<SlashCommand> {
    let mut project = Vec::new();
    if let Some(cwd) = cwd.filter(|c| c.is_absolute()) {
        for root in [".agents", ".agent", "_agents", "_agent"] {
            read_skills(&cwd.join(root).join("skills"), None, "project", Hidden::Antigravity, &mut project);
        }
    }
    let mut user = Vec::new();
    read_skills(&home.join(".gemini/config/skills"), None, "user", Hidden::Antigravity, &mut user);
    let mut builtins = Vec::new();
    let builtin = home.join(".gemini/antigravity-cli/builtin");
    read_skills(&builtin.join("skills"), None, "builtin", Hidden::Antigravity, &mut builtins);
    read_skills(&builtin.join("contrib/skills"), None, "builtin", Hidden::Antigravity, &mut builtins);
    merge([project, user, Vec::new(), builtins])
}

/// The `commands` frame's list.
pub fn to_json(list: &[SlashCommand]) -> Value {
    list.iter()
        .map(|c| {
            let mut o = Map::new();
            o.insert("name".into(), c.name.clone().into());
            if let Some(d) = &c.description {
                o.insert("description".into(), d.clone().into());
            }
            o.insert("source".into(), c.source.into());
            if let Some(a) = &c.args {
                o.insert("args".into(), a.clone().into());
            }
            Value::Object(o)
        })
        .collect::<Vec<_>>()
        .into()
}

/// `resumable`: a Claude Code session's earlier sessions (super::resume); None leaves the field out.
pub fn frame(session_id: &str, list: &[SlashCommand], resumable: Option<&[super::resume::Resumable]>) -> Value {
    let mut f = serde_json::json!({ "t": "commands", "sessionId": session_id, "commands": to_json(list) });
    if let Some(r) = resumable {
        f["resumable"] = super::resume::to_json(r);
    }
    f
}

/// The lists in priority order (project, user, plugin, builtin): the first of a name wins, [`MAX`] are kept in
/// that order (each list by name), then all sorted by name.
fn merge(lists: [Vec<SlashCommand>; 4]) -> Vec<SlashCommand> {
    let mut kept: BTreeMap<String, SlashCommand> = BTreeMap::new();
    for mut list in lists {
        list.sort_by(|a, b| a.name.cmp(&b.name));
        for c in list {
            if kept.len() >= MAX {
                break;
            }
            kept.entry(c.name.clone()).or_insert(c);
        }
    }
    kept.into_values().collect()
}

/// A name as sent: letters, digits, `.`, `_`, `-` and `:` (the namespace), at most 128.
fn valid_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
        && !name.starts_with(':')
        && !name.ends_with(':')
}

fn clean(text: &str) -> Option<String> {
    let t = crate::agent::activity::one_line(&sg_history::transcripts::redact_secrets(text), TEXT_MAX);
    let t = super::messages::cut(t.trim(), TEXT_MAX);
    (!t.is_empty()).then_some(t)
}

fn command(name: String, fm: &HashMap<String, String>, source: &'static str) -> Option<SlashCommand> {
    valid_name(&name).then(|| SlashCommand {
        name,
        description: fm.get("description").and_then(|d| clean(d)),
        source,
        args: fm.get("argument-hint").and_then(|a| clean(a)),
    })
}

fn is_dir(p: &Path) -> bool {
    // Follows links: skills are often linked in from elsewhere.
    std::fs::metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_file(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file())
}

/// `dir/**/*.md` as commands: `a/b.md` → `a:b` (with `namespace:` before it).
fn read_commands(dir: &Path, namespace: Option<&str>, source: &'static str, out: &mut Vec<SlashCommand>) {
    let mut budget = ENTRIES_MAX;
    walk_commands(dir, &mut Vec::new(), namespace, source, out, &mut budget);
}

fn walk_commands(dir: &Path, rel: &mut Vec<String>, namespace: Option<&str>, source: &'static str, out: &mut Vec<SlashCommand>, budget: &mut usize) {
    if rel.len() >= DEPTH_MAX {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        let Some(file) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else { continue };
        if file.starts_with('.') {
            continue;
        }
        if is_dir(&path) {
            rel.push(file);
            walk_commands(&path, rel, namespace, source, out, budget);
            rel.pop();
        } else if let Some(stem) = file.strip_suffix(".md")
            && is_file(&path)
        {
            let fm = front_matter(&path).unwrap_or_default();
            let mut parts: Vec<&str> = namespace.into_iter().chain(rel.iter().map(String::as_str)).collect();
            parts.push(stem);
            out.extend(command(parts.join(":"), &fm, source));
        }
    }
}

/// Which front-matter switch keeps a skill out of the slash menu.
#[derive(Clone, Copy)]
enum Hidden {
    /// Claude Code: `user-invocable: false`.
    Claude,
    /// Antigravity: `disable-slash-command: true`.
    Antigravity,
}

/// `dir/*/SKILL.md` as commands: the front matter's `name`, else the folder's (with `namespace:` before it).
fn read_skills(dir: &Path, namespace: Option<&str>, source: &'static str, hidden: Hidden, out: &mut Vec<SlashCommand>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).take(ENTRIES_MAX).collect();
    entries.sort();
    for path in entries {
        let skill = path.join("SKILL.md");
        let Some(folder) = path.file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.')) else { continue };
        if !is_dir(&path) || !is_file(&skill) {
            continue;
        }
        let fm = front_matter(&skill).unwrap_or_default();
        let flag = |k: &str| fm.get(k).map(|v| v.trim().to_ascii_lowercase());
        let off = match hidden {
            Hidden::Claude => flag("user-invocable").as_deref() == Some("false"),
            Hidden::Antigravity => flag("disable-slash-command").as_deref() == Some("true"),
        };
        if off {
            continue;
        }
        let own = fm.get("name").map(|n| n.trim()).filter(|n| valid_name(n) && !n.contains(':')).unwrap_or(folder);
        let name = match namespace {
            Some(ns) => format!("{ns}:{own}"),
            None => own.to_owned(),
        };
        out.extend(command(name, &fm, source));
    }
}

/// The enabled Claude Code plugins: (namespace, install folder). The namespace is the plugin's `name` in its
/// `.claude-plugin/plugin.json`, else the part of its key before `@`.
pub fn claude_plugins(home: &Path) -> Vec<(String, PathBuf)> {
    let read = |p: PathBuf| -> Option<Value> { serde_json::from_slice(&std::fs::read(p).ok()?).ok() };
    let Some(settings) = read(home.join(".claude/settings.json")) else { return Vec::new() };
    let Some(installed) = read(home.join(".claude/plugins/installed_plugins.json")) else { return Vec::new() };
    let Some(enabled) = settings.get("enabledPlugins").and_then(Value::as_object) else { return Vec::new() };
    let mut out = Vec::new();
    for (key, on) in enabled {
        if on.as_bool() != Some(true) {
            continue;
        }
        // Version 2: a list of installs per key (a scope each); version 1: one object.
        let installs: Vec<&Value> = match installed.get("plugins").and_then(|p| p.get(key)) {
            Some(Value::Array(list)) => list.iter().collect(),
            Some(o @ Value::Object(_)) => vec![o],
            _ => continue,
        };
        let Some(dir) = installs.iter().filter_map(|i| i.get("installPath").and_then(Value::as_str)).map(PathBuf::from).find(|d| is_dir(d)) else {
            continue;
        };
        let fallback = key.split('@').next().unwrap_or(key).to_owned();
        let namespace = read(dir.join(".claude-plugin/plugin.json"))
            .and_then(|m| m.get("name").and_then(Value::as_str).map(str::to_owned))
            .filter(|n| valid_name(n) && !n.contains(':'))
            .unwrap_or(fallback);
        if valid_name(&namespace) && !namespace.contains(':') {
            out.push((namespace, dir));
        }
    }
    out.sort();
    out
}

/// The YAML front matter of a Markdown file (`---` … `---` at its start), as flat `key: value` strings: quotes
/// taken off, `>`/`|` block scalars and indented continuation lines joined with spaces. None without one.
pub fn front_matter(path: &Path) -> Option<HashMap<String, String>> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(HEAD_MAX).read_to_end(&mut head).ok()?;
    // Lossy: the cut may fall inside a character.
    parse_front_matter(&String::from_utf8_lossy(&head))
}

pub fn parse_front_matter(text: &str) -> Option<HashMap<String, String>> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut out: HashMap<String, String> = HashMap::new();
    let mut current: Option<String> = None;
    for line in lines {
        if line.trim_end() == "---" {
            return Some(out);
        }
        let indented = line.starts_with([' ', '\t']);
        if indented || line.trim().is_empty() {
            // A block scalar's or a plain value's next line.
            if let (Some(k), false) = (&current, line.trim().is_empty())
                && let Some(v) = out.get_mut(k)
            {
                if !v.is_empty() {
                    v.push(' ');
                }
                v.push_str(line.trim());
            }
            continue;
        }
        current = None;
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim().to_owned(), v.trim());
        let v = match v {
            ">" | ">-" | ">+" | "|" | "|-" | "|+" => String::new(),
            _ => unquote(v),
        };
        out.insert(k.clone(), v);
        current = Some(k);
    }
    // No closing line: not front matter.
    None
}

fn unquote(v: &str) -> String {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        return v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\");
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    v.to_owned()
}

#[cfg(test)]
#[path = "slash_tests.rs"]
mod tests;
