//! Media files the agents name, for the phone to open (remote/PROTOCOL.md, "Files").
//!
//! When an item is made from a user or assistant message, the paths in its text that name an existing image,
//! audio, video or document file are resolved (`~/`, `file://`, relative to the session's folder), and the item
//! carries them as `files` (the attachments a viewer uploaded and named in its prompt among them). Only a file listed so is ever read for the relay, a chunk at a time, and only while
//! the window's "Let the phone open files" switch is on: the path is checked against the list, resolved again,
//! and its type and size checked again on every chunk.

use std::collections::HashSet;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::{Value, json};

/// The largest file the phone may open.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// Bytes per `file` chunk (base64 in a JSON frame: well under the relay's 1 MiB).
pub const CHUNK: u64 = 256 * 1024;
/// Most files one item lists.
const MAX_PER_ITEM: usize = 20;
/// Most files a session's list remembers.
const MAX_KNOWN: usize = 10_000;

/// The kind of a file the phone may open, by its extension; None: never sent. Plain text, code, HTML, SVG, `.key`
/// (Keynote, but also the usual name of a private key) and anything without an extension stay out: a `.env` or a
/// key file must not leave the Mac because a path was named.
pub fn kind_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "heic" | "heif" | "webp" | "tif" | "tiff" | "bmp" => "image",
        "mp3" | "m4a" | "aac" | "wav" | "aif" | "aiff" | "caf" | "flac" => "audio",
        "mp4" | "m4v" | "mov" | "3gp" => "video",
        "pdf" | "rtf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers" | "usdz" => "document",
        _ => return None,
    })
}

/// `%XX` escapes decoded (a link target's spaces); None when that is not valid UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    if !s.contains('%') {
        return Some(s.to_owned());
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// What in `text` may be a path to a media file: link targets, code spans and bare words, in order, without
/// repeats. Code spans and link targets keep their spaces (`My Drive/…`); bare words lose surrounding punctuation.
pub fn candidates(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = s.trim();
        let s = s.strip_prefix('<').and_then(|x| x.strip_suffix('>')).unwrap_or(s);
        if s.is_empty() || s.len() > 4096 || found.iter().any(|f| f == s) {
            return;
        }
        let plain = s.strip_prefix("file://").unwrap_or(s);
        if plain.contains("://") {
            return;
        }
        let probe = percent_decode(plain).unwrap_or_else(|| plain.to_owned());
        if kind_of(Path::new(&probe)).is_some() {
            found.push(s.to_owned());
        }
    };
    // Link targets: `](target)`.
    let mut rest = text;
    while let Some(i) = rest.find("](") {
        rest = &rest[i + 2..];
        if let Some(end) = rest.find([')', '\n']) {
            push(&rest[..end]);
        }
    }
    // Code spans: `…` on one line. What is outside them (and outside link targets) is read word by word.
    // A viewer's `[Attached: <path>]` line (remote/PROTOCOL.md, "Attachments") is one path, spaces and all.
    let mut outside = String::with_capacity(text.len());
    for line in text.lines() {
        let mut rest_of_line = String::with_capacity(line.len());
        let mut tail = line;
        while let Some(i) = tail.find("[Attached: ") {
            let after = &tail[i + "[Attached: ".len()..];
            let Some(end) = after.find(']') else { break };
            rest_of_line.push_str(&tail[..i]);
            rest_of_line.push(' ');
            push(&after[..end]);
            tail = &after[end + 1..];
        }
        rest_of_line.push_str(tail);
        let parts: Vec<&str> = rest_of_line.split('`').collect();
        for (i, part) in parts.iter().enumerate() {
            if i % 2 == 1 && i + 1 < parts.len() {
                push(part);
            } else {
                outside.push_str(part);
            }
            outside.push(' ');
        }
        outside.push('\n');
    }
    let mut words = String::with_capacity(outside.len());
    let mut rest = outside.as_str();
    while let Some(i) = rest.find("](") {
        words.push_str(&rest[..i]);
        words.push(' ');
        rest = &rest[i + 2..];
        rest = &rest[rest.find([')', '\n']).map_or(rest.len(), |e| e + 1)..];
    }
    words.push_str(rest);
    for word in words.split_whitespace() {
        let w = word.trim_start_matches(['(', '[', '"', '\'', '<', '*', '_']);
        let w = w.trim_end_matches([')', ']', '"', '\'', '>', '*', '_', '.', ',', ';', ':', '!', '?']);
        push(w);
    }
    found
}

/// The file a candidate names, canonical, when it may be sent: an existing regular file of a known kind, not a
/// dotfile. Relative paths need the session's folder.
pub fn resolve(raw: &str, cwd: Option<&Path>, home: &Path) -> Option<PathBuf> {
    let (plain, url) = match raw.strip_prefix("file://") {
        Some(p) => (p, true),
        None => (raw, false),
    };
    // RFC 8089 Windows file URL: `file:///C:/...` -> `C:/...`.
    let plain = if url && cfg!(windows) {
        let b = plain.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' { &plain[1..] } else { plain }
    } else {
        plain
    };
    let decoded = percent_decode(plain);
    // A file URL is always escaped; a bare path is tried as written first (a name may hold a real `%`).
    let tries: Vec<String> = if url { decoded.into_iter().collect() } else { std::iter::once(plain.to_owned()).chain(decoded.filter(|d| d != plain)).collect() };
    tries.iter().find_map(|p| {
        let path = if let Some(r) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
            home.join(r)
        } else if p.starts_with('/') || Path::new(p).is_absolute() {
            PathBuf::from(p)
        } else {
            cwd?.join(p)
        };
        allowed_file(&path.canonicalize().ok()?)
    })
}

/// `path` (canonical) when it may be sent: a regular file of a known kind whose name doesn't start with a dot.
fn allowed_file(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.') || kind_of(path).is_none() || !path.metadata().ok()?.is_file() {
        return None;
    }
    Some(path.to_path_buf())
}

/// Adds `files` to a user or assistant item whose text names media files, and remembers them in `known`.
pub fn attach(item: &mut Value, cwd: Option<&Path>, home: &Path, known: &mut HashSet<PathBuf>) {
    if !matches!(item.get("kind").and_then(Value::as_str), Some("user" | "assistant")) {
        return;
    }
    let Some(text) = item.get("text").and_then(Value::as_str) else { return };
    let mut paths: Vec<PathBuf> = Vec::new();
    for c in candidates(text) {
        if let Some(p) = resolve(&c, cwd, home)
            && !paths.contains(&p)
        {
            paths.push(p);
            if paths.len() >= MAX_PER_ITEM {
                break;
            }
        }
    }
    let files: Vec<Value> = paths
        .into_iter()
        .filter_map(|p| {
            let size = p.metadata().ok()?.len();
            let v = json!({
                "path": p.to_string_lossy(),
                "name": p.file_name()?.to_string_lossy(),
                "size": size,
                "kind": kind_of(&p)?,
            });
            if known.len() < MAX_KNOWN {
                known.insert(p);
            }
            Some(v)
        })
        .collect();
    if !files.is_empty() {
        item["files"] = files.into();
    }
}

/// One chunk of a listed file: `{ size, offset, data }` (base64), at most [`CHUNK`] bytes from `offset`.
pub fn read_chunk(path: &str, offset: u64, known: &HashSet<PathBuf>) -> Result<Value, &'static str> {
    let listed = PathBuf::from(path);
    if !known.contains(&listed) {
        return Err("unknown_file");
    }
    // Checked again: the file may have been replaced by a link, renamed or grown since it was listed.
    let real = listed.canonicalize().map_err(|_| "unknown_file")?;
    if real != listed || allowed_file(&real).is_none() {
        return Err("unknown_file");
    }
    let mut f = std::fs::File::open(&real).map_err(|_| "unreadable")?;
    let size = f.metadata().map_err(|_| "unreadable")?.len();
    if size > MAX_BYTES {
        return Err("too_large");
    }
    if offset > size {
        return Err("bad_offset");
    }
    let n = CHUNK.min(size - offset);
    let mut buf = vec![0; n as usize];
    f.seek(SeekFrom::Start(offset)).map_err(|_| "unreadable")?;
    f.read_exact(&mut buf).map_err(|_| "unreadable")?;
    Ok(json!({ "size": size, "offset": offset, "data": base64::engine::general_purpose::STANDARD.encode(&buf) }))
}

#[cfg(test)]
#[path = "media_tests.rs"]
mod tests;
