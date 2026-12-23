// Resumable sessions from a synthetic project folder (temp dirs only).

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};

use super::*;

fn prompt(text: &str) -> Value {
    json!({ "type": "user", "uuid": format!("u-{}", text.len()), "message": { "role": "user", "content": text } })
}

fn reply(text: &str) -> Value {
    json!({ "type": "assistant", "uuid": "a1", "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] } })
}

fn jsonl(lines: &[Value]) -> String {
    lines.iter().map(|v| v.to_string() + "\n").collect()
}

/// `dir/<id>.jsonl` with `text`, modified `secs` after the epoch.
fn write(dir: &Path, id: &str, text: &str, secs: u64) {
    let path = dir.join(format!("{id}.jsonl"));
    fs::write(&path, text).unwrap();
    touch(&path, secs);
}

fn touch(path: &Path, secs: u64) {
    fs::File::options().append(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
}

fn ids(list: &[Resumable]) -> Vec<&str> {
    list.iter().map(|r| r.id.as_str()).collect()
}

#[test]
fn other_sessions_with_a_prompt_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, "old", &jsonl(&[prompt("Fix the parser\nand the lexer"), reply("Done")]), 1_000);
    write(d, "new", &jsonl(&[prompt("Add a cache")]), 3_000);
    write(d, "own", &jsonl(&[prompt("This session")]), 4_000);
    // Without a user prompt: only replies and tool results, or nothing at all.
    write(d, "empty", "", 5_000);
    write(d, "replies", &jsonl(&[reply("Hello"), json!({ "type": "summary", "summary": "No prompt here" })]), 5_000);
    // Not sessions: another extension, an id with odd characters, a folder.
    fs::write(d.join("notes.txt"), jsonl(&[prompt("x")])).unwrap();
    write(d, "bad id", &jsonl(&[prompt("x")]), 6_000);
    fs::create_dir(d.join("dir.jsonl")).unwrap();
    fs::create_dir_all(d.join("sub")).unwrap();
    write(&d.join("sub"), "nested", &jsonl(&[prompt("x")]), 6_000);

    let list = scan(d, "own", &mut Cache::default());
    assert_eq!(ids(&list), ["new", "old"]);
    assert_eq!(list[0], Resumable { id: "new".into(), title: "Add a cache".into(), updated_at: 3_000_000 });
    assert_eq!(list[1].title, "Fix the parser", "the first line");
    assert_eq!(
        to_json(&list[..1]),
        json!([{ "id": "new", "title": "Add a cache", "updatedAt": 3_000_000u64 }])
    );
    assert!(scan(&d.join("missing"), "own", &mut Cache::default()).is_empty());
}

#[test]
fn custom_title_then_ai_title_then_summary_then_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let custom = |t: &str| json!({ "type": "custom-title", "customTitle": t, "sessionId": "x" });
    let ai = |t: &str| json!({ "type": "ai-title", "aiTitle": t, "sessionId": "x" });
    let summary = |t: &str| json!({ "type": "summary", "summary": t, "leafUuid": "a1" });
    write(d, "a", &jsonl(&[summary("Sum"), prompt("Prompt"), ai("AI one"), custom("First name"), ai("AI two"), custom("Renamed")]), 10);
    write(d, "b", &jsonl(&[summary("Sum"), prompt("Prompt"), ai("AI one"), ai("AI two")]), 9);
    write(d, "c", &jsonl(&[summary("Sum"), prompt("Prompt")]), 8);
    write(d, "d", &jsonl(&[prompt("  \n  Prompt line  \nmore"), custom("   ")]), 7);
    let list = scan(d, "own", &mut Cache::default());
    let titles: Vec<&str> = list.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Renamed", "AI two", "Sum", "Prompt line"]);
}

#[test]
fn titles_are_redacted_one_line_and_capped() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let secret = format!("ghp_{}", "A1b2C3d4".repeat(5));
    write(d, "a", &jsonl(&[prompt(&format!("Push with {secret} please"))]), 3);
    write(d, "b", &jsonl(&[prompt("x"), json!({ "type": "custom-title", "customTitle": "Two\n\tlines" })]), 2);
    write(d, "c", &jsonl(&[prompt(&"é".repeat(300))]), 1);
    let list = scan(d, "own", &mut Cache::default());
    assert_eq!(list[0].title, "Push with [REDACTED] please");
    assert_eq!(list[1].title, "Two lines");
    assert_eq!(list[2].title.chars().count(), TITLE_MAX);
    assert!(list[2].title.ends_with('…'));
}

/// Only the head and the end of a big file are read: the first prompt must be in the head, a title written late
/// is found in the end, one in the middle is not.
#[test]
fn big_files_are_read_at_both_ends_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let filler = |n: usize| -> Vec<Value> { (0..n).map(|i| reply(&format!("{i:04} {}", "x".repeat(1000)))).collect() };
    let custom = |t: &str| json!({ "type": "custom-title", "customTitle": t });

    // Prompt first, a title in the middle, another at the end: the end's.
    let mut lines = vec![prompt("Start")];
    lines.extend(filler(300));
    lines.push(custom("Middle"));
    lines.extend(filler(300));
    lines.push(custom("End"));
    write(d, "late", &jsonl(&lines), 3);
    // A title only in the middle: not seen, the prompt is the title.
    let mut lines = vec![prompt("Start only")];
    lines.extend(filler(300));
    lines.push(custom("Middle"));
    lines.extend(filler(300));
    write(d, "middle", &jsonl(&lines), 2);
    // The first prompt after the head: left out.
    let mut lines = filler(400);
    lines.push(prompt("Too late"));
    write(d, "deep", &jsonl(&lines), 1);
    assert!(fs::metadata(d.join("late.jsonl")).unwrap().len() > HEAD_MAX + TAIL_MAX);

    let list = scan(d, "own", &mut Cache::default());
    let got: Vec<(&str, &str)> = list.iter().map(|r| (r.id.as_str(), r.title.as_str())).collect();
    assert_eq!(got, [("late", "End"), ("middle", "Start only")]);
}

#[test]
fn at_most_max_sessions() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..MAX + 5 {
        write(dir.path(), &format!("s{i:03}"), &jsonl(&[prompt(&format!("Prompt {i}"))]), 1_000 + i as u64);
    }
    let list = scan(dir.path(), "own", &mut Cache::default());
    assert_eq!(list.len(), MAX);
    assert_eq!(list[0].id, format!("s{:03}", MAX + 4));
    assert!(list.windows(2).all(|w| w[0].updated_at >= w[1].updated_at));
}

/// A file is read again only when its modification time or length changed; gone files leave the cache.
#[test]
fn files_are_cached_by_mtime_and_length() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut cache = Cache::default();
    write(d, "a", &jsonl(&[prompt("Alpha")]), 100);
    write(d, "b", &jsonl(&[prompt("Bravo")]), 50);
    assert_eq!(scan(d, "own", &mut cache)[0].title, "Alpha");
    assert_eq!(cache.cached(), 2);

    // Same length and time, other text: still the cached title.
    write(d, "a", &jsonl(&[prompt("Omega")]), 100);
    assert_eq!(scan(d, "own", &mut cache)[0].title, "Alpha");
    // Touched: read again.
    touch(&d.join("a.jsonl"), 200);
    let list = scan(d, "own", &mut cache);
    assert_eq!((list[0].title.as_str(), list[0].updated_at), ("Omega", 200_000));
    // Grown with the same time: read again.
    write(d, "a", &jsonl(&[prompt("Omega"), json!({ "type": "custom-title", "customTitle": "Named" })]), 200);
    assert_eq!(scan(d, "own", &mut cache)[0].title, "Named");

    fs::remove_file(d.join("b.jsonl")).unwrap();
    assert_eq!(ids(&scan(d, "own", &mut cache)), ["a"]);
    assert_eq!(cache.cached(), 1);
}

#[test]
fn antigravity_lists_its_conversations_of_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("conversations")).unwrap();
    fs::create_dir_all(root.join("annotations")).unwrap();
    for id in ["aa", "bb", "cc", "own"] {
        fs::write(root.join("conversations").join(format!("{id}.db")), b"").unwrap();
    }
    fs::write(root.join("annotations/bb.pbtxt"), "title:\"Renamed one\"\n").unwrap();
    let line = |id: &str, ws: &str, at: u64, text: &str, kind: &str| {
        json!({ "display": text, "timestamp": at, "workspace": ws, "conversationId": id, "type": kind }).to_string()
    };
    let history = [
        line("aa", "/srv/app", 1000, "/model", "slash_command"),
        line("aa", "/srv/app", 1100, "fix the login\nand more", "prompt"),
        line("bb", "/srv/app/", 3000, "write docs", "prompt"),
        line("cc", "/srv/other", 4000, "elsewhere", "prompt"),
        line("gone", "/srv/app", 5000, "deleted since", "prompt"),
        line("own", "/srv/app", 6000, "this session", "prompt"),
        "not json".to_owned(),
        line("aa", "/srv/app", 2000, "again", "prompt"),
    ]
    .join("\n");
    fs::write(root.join("history.jsonl"), history).unwrap();
    let list = antigravity(root, Path::new("/srv/app"), "own");
    let got: Vec<(&str, &str, u64)> = list.iter().map(|r| (r.id.as_str(), r.title.as_str(), r.updated_at)).collect();
    assert_eq!(got, [("bb", "Renamed one", 3000), ("aa", "fix the login", 2000)]);
    assert!(antigravity(&root.join("none"), Path::new("/srv/app"), "own").is_empty());
}
