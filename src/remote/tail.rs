//! Following a session's transcript for SplitGrid Remote: read once from the start (keeping the last
//! [`BACKLOG`](super::messages::BACKLOG) items), then only what was appended, from a remembered offset, each time
//! a hook says the agent did something, or when the producer's one-second check finds the file grew.
//!
//! Only whole lines are read (a line still being written waits for the next hook). A file that got shorter was
//! rewritten: it is read again from the start and sent with `reset`.
//!
//! The path comes from a hook, which carries no token, and what is read leaves the machine: only a `.jsonl` file
//! under `~/.claude`, `~/.gemini` or `~/.codex` (after resolving links) is ever opened.

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead as _, BufReader, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::messages::{self, BACKLOG};
use super::tasks::Tasks;

/// Canonicalized agent home folders (`~/.claude`, `~/.gemini`, `~/.codex`) that currently exist under `home`.
pub fn agent_roots(home: &Path) -> Vec<PathBuf> {
    [".claude", ".gemini", ".codex"].iter().filter_map(|d| home.join(d).canonicalize().ok()).collect()
}

/// The transcript at `path`, checked against pre-canonicalized agent home roots.
pub fn allowed_transcript_in(path: &Path, roots: &[PathBuf]) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") || !path.is_file() {
        return None;
    }
    roots.iter().any(|root| path.starts_with(root)).then_some(path)
}

/// The transcript at `path`, when it is one Lite may read: canonical, a `.jsonl`, under an agent's home folder.
pub fn allowed_transcript(path: &Path, home: &Path) -> Option<PathBuf> {
    allowed_transcript_in(path, &agent_roots(home))
}

pub struct Tail {
    session_id: String,
    agent: String,
    path: PathBuf,
    /// Bytes read so far (always at a line end) and lines seen.
    offset: u64,
    line: u64,
    backlog: VecDeque<Value>,
    /// Claude records already turned into items (a resumed session repeats some).
    seen: HashSet<String>,
    title: Option<String>,
    first_prompt: Option<String>,
    /// The model last named in the transcript (a reply's model id, or what `/model` set).
    model: Option<String>,
    /// The session's subagents and background shells, from every line read.
    tasks: Tasks,
    /// Read at least once.
    started: bool,
    /// For the media files items name (super::media): the home folder and the session's folder; None: not looked for.
    media: Option<(PathBuf, Option<PathBuf>)>,
    /// The files items listed, the only ones the phone may open.
    files: HashSet<PathBuf>,
    /// Antigravity: the modification time and length of the conversation's annotations file when last read
    /// ([`Self::read_note`]).
    note: Option<(SystemTime, u64)>,
}

impl Tail {
    pub fn new(session_id: &str, agent: &str, path: PathBuf) -> Self {
        Tail {
            session_id: session_id.to_owned(),
            agent: agent.to_owned(),
            path,
            offset: 0,
            line: 0,
            backlog: VecDeque::new(),
            seen: HashSet::new(),
            title: None,
            first_prompt: None,
            model: None,
            tasks: Tasks::default(),
            started: false,
            media: None,
            files: HashSet::new(),
            note: None,
        }
    }

    /// Look for media files in what is read from now on: `~/` under `home`, relative paths under `cwd`.
    pub fn set_media(&mut self, home: PathBuf, cwd: Option<PathBuf>) {
        self.media = Some((home, cwd));
    }

    /// The files the items listed (super::media::read_chunk's gate).
    pub fn files(&self) -> &HashSet<PathBuf> {
        &self.files
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// The title the user gave the session (`/rename`; Antigravity's from its annotations file).
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// The first line of the first prompt: the title of last resort.
    pub fn first_prompt(&self) -> Option<&str> {
        self.first_prompt.as_deref()
    }

    /// The model the session uses, as the transcript last named it.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// The file is longer than what was read (or was never read): [`Self::read`] has something to do.
    pub fn grew(&self) -> bool {
        !self.started || std::fs::metadata(&self.path).is_ok_and(|m| m.len() != self.offset)
    }

    /// Antigravity keeps a conversation's title (its `/rename`) out of the transcript, in
    /// `<root>/annotations/<conversation>.pbtxt` beside `<root>/brain/<conversation>/…/transcript.jsonl`.
    fn note_path(&self) -> Option<PathBuf> {
        if self.agent != "antigravity" {
            return None;
        }
        let brain = self.path.ancestors().find(|a| a.parent().and_then(Path::file_name).is_some_and(|n| n == "brain"))?;
        let conversation = brain.file_name()?.to_str()?;
        Some(brain.parent()?.parent()?.join("annotations").join(format!("{conversation}.pbtxt")))
    }

    fn note_stamp(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.note_path()?).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// The annotations file changed since [`Self::read_note`] last read it.
    pub fn note_stale(&self) -> bool {
        self.note_path().is_some() && self.note_stamp() != self.note
    }

    /// Takes the title from Antigravity's annotations file when it changed (nothing for other agents).
    pub fn read_note(&mut self) {
        if !self.note_stale() {
            return;
        }
        self.note = self.note_stamp();
        let Some(path) = self.note_path() else { return };
        let Ok(file) = std::fs::File::open(&path) else { return };
        let mut text = String::new();
        if std::io::Read::read_to_string(&mut std::io::Read::take(file, NOTE_MAX), &mut text).is_err() {
            return;
        }
        if let Some(t) = note_title(&text) {
            self.title = Some(t);
        }
    }

    pub fn tasks(&self) -> &Tasks {
        &self.tasks
    }

    pub fn tasks_mut(&mut self) -> &mut Tasks {
        &mut self.tasks
    }

    /// The last items, for an `open`'s `backlog` (and a new session's first `items`).
    pub fn backlog(&self) -> Vec<Value> {
        self.backlog.iter().cloned().collect()
    }

    /// The text of the newest assistant item with any, for an alert.
    pub fn last_assistant_text(&self) -> Option<&str> {
        self.backlog.iter().rev().filter(|i| i.get("kind").and_then(Value::as_str) == Some("assistant")).find_map(|i| {
            i.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty())
        })
    }

    /// Read what was appended since the last call. `Some((true, backlog))` the first time and after the file was
    /// rewritten; `Some((false, new items))` when there are new items; None when nothing changed.
    pub fn read(&mut self) -> std::io::Result<Option<(bool, Vec<Value>)>> {
        let mut file = std::fs::File::open(&self.path)?;
        let len = file.metadata()?.len();
        let reset = !self.started || len < self.offset;
        if len < self.offset {
            let media = self.media.take();
            *self = Tail::new(&self.session_id.clone(), &self.agent.clone(), self.path.clone());
            self.media = media;
            // The old list is gone with the old file: send what the new one gives, even nothing.
            self.tasks.mark_changed();
        }
        if len == self.offset && !reset {
            return Ok(None);
        }
        self.started = true;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        // Entries first; only those kept become items (cutting and redacting is the costly part).
        let mut fresh: VecDeque<(String, u64, sg_history::live::Entry)> = VecDeque::new();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            // The end, or a line still being written: wait for the next hook.
            if n == 0 || buf.last() != Some(&b'\n') {
                break;
            }
            self.offset += n as u64;
            let line_no = self.line;
            self.line += 1;
            fresh.extend(self.entries_of(&buf[..n - 1], line_no));
            // A first read keeps only the backlog's worth; a delta is sent whole.
            if reset && fresh.len() > BACKLOG {
                fresh.pop_front();
            }
        }
        let mut items: Vec<Value> = fresh.into_iter().map(|(id, seq, e)| messages::item(id, seq, &e)).collect();
        if let Some((home, cwd)) = &self.media {
            for item in &mut items {
                super::media::attach(item, cwd.as_deref(), home, &mut self.files);
            }
        }
        for item in &items {
            self.backlog.push_back(item.clone());
            if self.backlog.len() > BACKLOG {
                self.backlog.pop_front();
            }
        }
        if reset {
            return Ok(Some((true, self.backlog())));
        }
        Ok((!items.is_empty()).then_some((false, items)))
    }

    /// A line's entries with their item id and seq.
    fn entries_of(&mut self, line: &[u8], line_no: u64) -> Vec<(String, u64, sg_history::live::Entry)> {
        let record = match self.agent.as_str() {
            "claude" => sg_history::live::claude_line(line),
            "antigravity" => sg_history::live::antigravity_line(line),
            _ => return Vec::new(),
        };
        if let Some(t) = record.title {
            self.title = Some(t);
        }
        if let Some(m) = record.model {
            self.model = Some(m);
        }
        if self.agent == "claude"
            && let Some(id) = &record.id
            && !record.entries.is_empty()
            && !self.seen.insert(id.clone())
        {
            return Vec::new();
        }
        // Records not seen before (a resume repeats some): a repeated result must not reopen a task.
        match self.agent.as_str() {
            "claude" => self.tasks.claude_line(line),
            _ => self.tasks.antigravity_line(line),
        }
        let mut out = Vec::with_capacity(record.entries.len());
        for (part, e) in record.entries.into_iter().enumerate() {
            if self.first_prompt.is_none()
                && e.kind == sg_history::live::EntryKind::User
                && let Some(t) = e.text.as_deref().and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
            {
                self.first_prompt = Some(t.to_owned());
            }
            let id = messages::item_id(&self.session_id, &self.agent, record.id.as_deref(), line_no, part);
            out.push((id, messages::item_seq(line_no, part), e));
        }
        out
    }
}

/// The most of an annotations file read: its title comes first, and it is a few hundred bytes.
const NOTE_MAX: u64 = 64 * 1024;

/// The `title:"…"` field of a protobuf text file, unescaped (the format escapes quotes, backslashes, control
/// characters and, in some writers, each byte of non-ASCII text as `\NNN` octal).
pub fn note_title(text: &str) -> Option<String> {
    let rest = text.lines().map(str::trim_start).find_map(|l| l.strip_prefix("title:"))?.trim_start().strip_prefix('"')?;
    let mut bytes = Vec::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                let t = String::from_utf8_lossy(&bytes).trim().to_owned();
                return (!t.is_empty()).then_some(t);
            }
            '\\' => match chars.next()? {
                'n' => bytes.push(b'\n'),
                't' => bytes.push(b'\t'),
                'r' => bytes.push(b'\r'),
                d @ '0'..='7' => {
                    let mut v = d.to_digit(8)?;
                    for _ in 0..2 {
                        match chars.clone().next().and_then(|c| c.to_digit(8)) {
                            Some(n) => {
                                v = v * 8 + n;
                                chars.next();
                            }
                            None => break,
                        }
                    }
                    bytes.push(v as u8);
                }
                'x' => {
                    let hex: String = chars.clone().take(2).take_while(char::is_ascii_hexdigit).collect();
                    for _ in 0..hex.len() {
                        chars.next();
                    }
                    bytes.push(u8::from_str_radix(&hex, 16).ok()?);
                }
                other => {
                    let mut b = [0; 4];
                    bytes.extend_from_slice(other.encode_utf8(&mut b).as_bytes());
                }
            },
            c => {
                let mut b = [0; 4];
                bytes.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
    }
    None
}

#[cfg(test)]
#[path = "tail_tests.rs"]
mod tests;
