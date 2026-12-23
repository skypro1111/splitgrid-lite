//! The earlier Claude Code sessions a session can `/resume` (remote/PROTOCOL.md, `commands`, `resumable`): the
//! other main-session transcripts of its transcript's folder (`~/.claude/projects/<slug>/*.jsonl`), newest first.
//!
//! Transcripts can be tens of MB, so a file is never read whole: the first prompt (and an early title) come from
//! at most [`HEAD_MAX`] of its head, a later title (Claude Code appends `custom-title` / `ai-title` records, and
//! writes them again near the end) from at most [`TAIL_MAX`] of its end. What a file gave is cached by its
//! path, modification time and length ([`Cache`]), so a refresh reads only the files that changed, and at most
//! [`LOOK_MAX`] of the newest files are looked into per folder.
//!
//! Title: the custom title (`/rename`), else the generated one (`aiTitle`), else a `summary` record's, else the
//! first prompt's first line; redacted, one line, at most [`TITLE_MAX`] chars. Files without a user prompt in
//! their head are left out.
//!
//! Antigravity ([`antigravity`]) keeps one prompt history for all its conversations (`history.jsonl`, each line
//! with its `workspace` and `conversationId`): its conversations of the session's folder are those, titled by
//! their annotation (`annotations/<id>.pbtxt`, `/rename` or the generated title) else their first prompt.

use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sg_history::live::{EntryKind, claude_line};

/// The most sessions sent.
pub const MAX: usize = 50;
/// Titles, in chars.
pub const TITLE_MAX: usize = 200;
/// The head read for the first prompt and early titles.
const HEAD_MAX: u64 = 256 * 1024;
/// The end read for titles written later.
const TAIL_MAX: u64 = 64 * 1024;
/// The newest files looked into per folder (those without a prompt don't count towards [`MAX`]).
const LOOK_MAX: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resumable {
    pub id: String,
    pub title: String,
    /// The file's modification time, ms since the epoch.
    pub updated_at: u64,
}

/// What each file gave (its title; None: no user prompt), by (modification time, length).
#[derive(Default)]
pub struct Cache {
    files: HashMap<PathBuf, (SystemTime, u64, Option<String>)>,
}

impl Cache {
    #[cfg(test)]
    pub fn cached(&self) -> usize {
        self.files.len()
    }
}

/// A session id as it may be sent (and typed after `/resume`).
fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The sessions of `dir` other than `own_id`, newest first, at most [`MAX`]. Files are read through `cache`;
/// entries of `dir` whose file is gone are dropped from it.
pub fn scan(dir: &Path, own_id: &str, cache: &mut Cache) -> Vec<Resumable> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(PathBuf, String, SystemTime, u64)> = Vec::new();
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".jsonl")).filter(|id| valid_id(id) && *id != own_id) else { continue };
        // Follows links, like the rest of the producer's reads.
        let path = e.path();
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        files.push((path, id.to_owned(), mtime, meta.len()));
    }
    let present: HashSet<&Path> = files.iter().map(|(p, ..)| p.as_path()).collect();
    cache.files.retain(|p, _| p.parent() != Some(dir) || present.contains(p.as_path()));
    files.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
    let mut out = Vec::new();
    for (path, id, mtime, len) in files.into_iter().take(LOOK_MAX) {
        if out.len() >= MAX {
            break;
        }
        let title = match cache.files.get(&path) {
            Some((m, l, title)) if *m == mtime && *l == len => title.clone(),
            _ => {
                // Unreadable now: not cached, tried again next time.
                let Ok(title) = read_title(&path, len) else { continue };
                cache.files.insert(path, (mtime, len, title.clone()));
                title
            }
        };
        if let Some(title) = title {
            let updated_at = mtime.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            out.push(Resumable { id, title, updated_at });
        }
    }
    out
}

/// Titles and the first prompt found in a file's lines.
#[derive(Default)]
struct Found {
    custom: Option<String>,
    ai: Option<String>,
    summary: Option<String>,
    prompt: Option<String>,
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

impl Found {
    /// One line: its title records (a later one wins), and the first prompt while none was found.
    fn line(&mut self, line: &[u8], prompts: bool) {
        let titled = contains(line, b"-title\"") || contains(line, b"\"summary\"");
        if titled && let Ok(record) = serde_json::from_slice::<Value>(line) {
            let field = |k: &str| record.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
            match record.get("type").and_then(Value::as_str) {
                Some("custom-title") => self.custom = field("customTitle").or(self.custom.take()),
                Some("ai-title") => self.ai = field("aiTitle").or(self.ai.take()),
                Some("summary") => self.summary = field("summary").or(self.summary.take()),
                _ => {}
            }
        }
        if prompts && self.prompt.is_none() {
            let record = claude_line(line);
            self.prompt = record.entries.into_iter().find(|e| e.kind == EntryKind::User).and_then(|e| e.text).filter(|t| !t.trim().is_empty());
        }
    }
}

/// A file's title, from at most [`HEAD_MAX`] of its head and [`TAIL_MAX`] of its end; None without a prompt.
fn read_title(path: &Path, len: u64) -> std::io::Result<Option<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut head = Vec::new();
    (&mut file).take(HEAD_MAX).read_to_end(&mut head)?;
    let mut found = Found::default();
    // A line cut by the limit doesn't parse and is skipped.
    for line in head.split(|&b| b == b'\n') {
        found.line(line, true);
    }
    if len > HEAD_MAX {
        let start = len.saturating_sub(TAIL_MAX).max(HEAD_MAX);
        file.seek(SeekFrom::Start(start))?;
        let mut tail = Vec::new();
        file.take(len - start).read_to_end(&mut tail)?;
        let mut lines = tail.split(|&b| b == b'\n');
        // The first piece is the end of a line begun earlier (unless the tail starts right after the head).
        if start > HEAD_MAX {
            lines.next();
        }
        for line in lines {
            found.line(line, false);
        }
    }
    let Some(prompt) = found.prompt else { return Ok(None) };
    let first_line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_owned();
    Ok([found.custom, found.ai, found.summary, Some(first_line)].into_iter().flatten().map(|t| title(&t)).find(|t| !t.is_empty()))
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

/// The end of Antigravity's `history.jsonl` read.
const HISTORY_MAX: u64 = 4 * 1024 * 1024;

/// The other Antigravity conversations started in `cwd` (`root`: `~/.gemini/antigravity-cli`), newest first by
/// their last prompt, at most [`MAX`]; those agy has since deleted (no `conversations/<id>.db`) are left out.
pub fn antigravity(root: &Path, cwd: &Path, own_id: &str) -> Vec<Resumable> {
    let Ok(text) = read_end(&root.join("history.jsonl"), HISTORY_MAX) else { return Vec::new() };
    let cwd = cwd.to_string_lossy();
    let cwd = cwd.trim_end_matches('/');
    // id → (last prompt ms, first prompt)
    let mut seen: HashMap<String, (u64, String)> = HashMap::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let (Some(id), Some(ws)) = (v["conversationId"].as_str(), v["workspace"].as_str()) else { continue };
        if ws.trim_end_matches('/') != cwd || id == own_id || !valid_id(id) {
            continue;
        }
        let at = v["timestamp"].as_u64().unwrap_or(0);
        let prompt = if v["type"].as_str().is_some_and(|t| t != "prompt") { "" } else { v["display"].as_str().unwrap_or("") };
        let e = seen.entry(id.to_owned()).or_insert_with(|| (at, String::new()));
        e.0 = e.0.max(at);
        if e.1.is_empty() && !prompt.starts_with('/') {
            e.1 = prompt.to_owned();
        }
    }
    let mut list: Vec<(String, u64, String)> = seen.into_iter().map(|(id, (at, p))| (id, at, p)).collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.into_iter()
        .filter(|(id, ..)| root.join("conversations").join(format!("{id}.db")).is_file())
        .filter_map(|(id, updated_at, prompt)| {
            let note = std::fs::read_to_string(root.join("annotations").join(format!("{id}.pbtxt"))).ok();
            let named = note.as_deref().and_then(super::tail::note_title).map(|t| title(&t)).filter(|t| !t.is_empty());
            let title = named.or_else(|| Some(title(prompt.lines().next().unwrap_or(""))).filter(|t| !t.is_empty()))?;
            Some(Resumable { id, title, updated_at })
        })
        .take(MAX)
        .collect()
}

/// At most the last `max` bytes of a file, from its first whole line.
fn read_end(path: &Path, max: u64) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    Ok(if start > 0 { text.split_once('\n').map(|(_, r)| r.to_owned()).unwrap_or_default() } else { text.into_owned() })
}

/// The `commands` frame's `resumable`.
pub fn to_json(list: &[Resumable]) -> Value {
    list.iter()
        .map(|r| {
            let mut o = Map::new();
            o.insert("id".into(), r.id.clone().into());
            o.insert("title".into(), r.title.clone().into());
            o.insert("updatedAt".into(), r.updated_at.into());
            Value::Object(o)
        })
        .collect::<Vec<_>>()
        .into()
}

#[cfg(test)]
#[path = "resume_tests.rs"]
mod tests;
