// Antigravity transcripts: parsing, workspace mapping and discovery. Every fixture is synthetic and lives in a
// tempdir standing in for $HOME.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::ChunkKind;
use crate::transcripts::{ParseOptions, TOOL_MARKER_CHARS, TranscriptFile, transcript_belongs_to};

const CONV: &str = "11111111-aaaa-4bbb-8ccc-000000000001";
const CONV2: &str = "11111111-aaaa-4bbb-8ccc-000000000002";

fn step(index: i64, source: &str, kind: &str, extra: Value) -> String {
    let mut v = json!({ "step_index": index, "source": source, "type": kind, "status": "DONE",
                        "created_at": format!("2026-03-01T00:00:{:02}Z", index % 60) });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v.to_string() + "\n"
}

fn user(index: i64, prompt: &str) -> String {
    let content = format!(
        "<USER_REQUEST>\n{prompt}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-03-01.\n</ADDITIONAL_METADATA>\n\
         <USER_SETTINGS_CHANGE>\nmode changed\n</USER_SETTINGS_CHANGE>"
    );
    step(index, "USER_EXPLICIT", "USER_INPUT", json!({ "content": content }))
}

fn reply(index: i64, text: &str) -> String {
    step(index, "MODEL", "PLANNER_RESPONSE", json!({ "content": text, "model": "test-model" }))
}

fn tools(index: i64, calls: Value) -> String {
    step(index, "MODEL", "PLANNER_RESPONSE", json!({ "tool_calls": calls, "thinking": "Looking at the files first." }))
}

fn result(index: i64, text: &str) -> String {
    step(index, "MODEL", "GENERIC", json!({ "content": text }))
}

fn conv(id: &str, dirs: &[&str]) -> AgyTranscript {
    AgyTranscript {
        file: TranscriptFile {
            id: id.into(),
            file: format!("/h/.gemini/antigravity-cli/brain/{id}/x.jsonl"),
            parent_session_id: None,
            size: 0,
            mtime_ms: 0.0,
        },
        dirs: dirs.iter().map(|d| d.to_string()).collect(),
        title: Some("Fix the reconnect loop".into()),
    }
}

fn parse(content: &str, c: &AgyTranscript) -> ParsedTranscript {
    parse_antigravity_content(content.as_bytes(), c, ParseOptions::default())
}

// ─── Parsing ─────────────────────────────────────────────────────────────────

#[test]
fn turn_is_the_user_request_plus_replies_and_tool_calls() {
    let content = [
        step(0, "SYSTEM", "SYSTEM_MESSAGE", json!({ "content": "You are a helpful agent with secret rules" })),
        user(1, "why does the websocket reconnect loop forever"),
        tools(2, json!([
            { "name": "run_command", "args": { "CommandLine": "rg reconnect src", "toolSummary": "search for reconnect", "WaitMsBeforeAsync": 500 } },
            { "name": "read_file", "args": { "Path": "/work/alpha/src/net.ts" } },
            { "name": "search_web", "args": { "query": "websocket backoff" } }
        ])),
        result(3, "TOOL OUTPUT THAT MUST NOT BE INDEXED"),
        reply(4, "The backoff timer is never reset after a successful connect."),
    ]
    .concat();
    let p = parse(&content, &conv(CONV, &["/work/alpha"]));
    assert_eq!(p.chunks.len(), 1);
    let c = &p.chunks[0];
    assert_eq!(c.id, format!("{CONV}:0"));
    assert_eq!(c.session_id, CONV);
    assert_eq!(c.kind, ChunkKind::Turn);
    assert_eq!(
        c.text,
        "User: why does the websocket reconnect loop forever\n\n\
         Assistant: [thinking] Looking at the files first.\n\
         [run_command] search for reconnect\n\
         [read_file] /work/alpha/src/net.ts\n\
         [search_web] websocket backoff\n\
         The backoff timer is never reset after a successful connect."
    );
    assert!(!c.text.contains("ADDITIONAL_METADATA") && !c.text.contains("local time") && !c.text.contains("mode changed"));
    assert!(!c.text.contains("TOOL OUTPUT") && !c.text.contains("secret rules"));
    assert_eq!(c.ts, crate::util::parse_ts(Some(&json!("2026-03-01T00:00:01Z"))));
    assert_eq!(p.meta.id, CONV);
    assert_eq!(p.meta.cwds, vec!["/work/alpha"]);
    assert_eq!(p.meta.title.as_deref(), Some("Fix the reconnect loop"));
    assert_eq!(p.meta.parent_session_id, None);
    assert!(p.meta.first_ts > 0 && p.meta.last_ts > p.meta.first_ts);
}

#[test]
fn multi_turn_with_short_prompts_folded_and_unanswered_dropped() {
    let content = [
        user(1, "plan the invoices migration for the billing db"),
        reply(2, "Two steps: add the table, then backfill."),
        user(3, "ok go"),
        reply(4, "Done with step one."),
        user(5, "now write the backfill script as well please"),
        reply(6, "Backfill written."),
        user(7, "a prompt the agent never answered in text"),
        step(8, "MODEL", "PLANNER_RESPONSE", json!({ "tool_calls": [{ "name": "run_command", "args": { "CommandLine": "ls" } }] })),
        result(9, "file list"),
    ]
    .concat();
    let p = parse(&content, &conv(CONV, &["/w"]));
    let ids: Vec<&str> = p.chunks.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec![format!("{CONV}:0"), format!("{CONV}:1")]);
    assert!(p.chunks[0].text.contains("User: plan the invoices"));
    assert!(p.chunks[0].text.contains("\n\nUser: ok go\n\nAssistant: Done with step one."));
    assert!(p.chunks[1].text.starts_with("User: now write the backfill script"));
}

#[test]
fn edits_are_recorded_as_files_and_relative_paths_resolve_against_the_folder() {
    let content = [
        user(1, "write the settings file atomically please"),
        tools(2, json!([
            { "name": "write_file", "args": { "Path": "/work/alpha/src/settings.ts", "Content": "x", "Overwrite": true } },
            { "name": "replace_file_content", "args": { "TargetFile": "src/store.ts", "TargetContent": "a", "ReplacementContent": "b" } },
            { "name": "read_file", "args": { "Path": "/work/alpha/README.md" } }
        ])),
        reply(3, "Both files now go through a temp file and rename."),
    ]
    .concat();
    let p = parse(&content, &conv(CONV, &["/work/alpha"]));
    assert_eq!(p.chunks[0].files, vec!["/work/alpha/src/settings.ts", "/work/alpha/src/store.ts"]);
    assert!(p.chunks[0].text.contains("[write_file] /work/alpha/src/settings.ts"));
    assert!(p.chunks[0].text.contains("[replace_file_content] src/store.ts"));
}

#[test]
fn secrets_are_redacted_in_prompts_replies_tools_and_title() {
    let key = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGhIjKl";
    let content = [
        user(1, &format!("use ANTHROPIC_API_KEY={key} for the test run")),
        tools(2, json!([{ "name": "run_command", "args": { "CommandLine": format!("export ANTHROPIC_API_KEY={key}") } }])),
        reply(3, &format!("Set it to {key}.")),
    ]
    .concat();
    let mut c = conv(CONV, &["/w"]);
    c.title = Some(format!("key {key}"));
    let p = parse(&content, &c);
    assert!(!p.chunks[0].text.contains(key), "{}", p.chunks[0].text);
    assert!(p.chunks[0].text.contains("[REDACTED]"));
    assert!(!p.meta.title.unwrap().contains(key));
}

#[test]
fn bad_lines_are_skipped_and_a_rewritten_step_keeps_its_last_version() {
    let content = [
        user(1, "check the build output for warnings"),
        reply(2, "draft answer"),
        "not json\n".into(),
        "[1,2]\n".into(),
        reply(2, "Final answer: no warnings."),
        "{\"step_index\":3,\"type\":\"PLANNER_RESP".into(),
    ]
    .concat();
    let p = parse(&content, &conv(CONV, &["/w"]));
    assert_eq!(p.chunks.len(), 1);
    assert!(p.chunks[0].text.ends_with("Assistant: Final answer: no warnings."), "{}", p.chunks[0].text);
    assert!(!p.chunks[0].text.contains("draft"));
}

#[test]
fn user_request_extraction() {
    assert_eq!(user_request("<USER_REQUEST>\n  hi there  \n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"), "hi there");
    // A request that quotes the closing tag keeps it: the last close tag ends it.
    assert_eq!(user_request("<USER_REQUEST>a </USER_REQUEST> b</USER_REQUEST><X>y</X>"), "a </USER_REQUEST> b");
    assert_eq!(user_request("<USER_REQUEST>unterminated"), "unterminated");
    assert_eq!(user_request("plain prompt"), "plain prompt");
    assert_eq!(user_request("<ADDITIONAL_METADATA>only metadata</ADDITIONAL_METADATA>"), "");
}

#[test]
fn tool_markers() {
    assert_eq!(tool_marker("run_command", Some(&json!({ "CommandLine": "cargo test" }))), "[run_command] cargo test");
    assert_eq!(tool_marker("run_command", Some(&json!({ "CommandLine": "x", "toolSummary": "run tests" }))), "[run_command] run tests");
    assert_eq!(tool_marker("view_file", Some(&json!({ "AbsolutePath": "/a/b.rs" }))), "[view_file] /a/b.rs");
    assert_eq!(tool_marker("manage_task", Some(&json!({ "Action": "list" }))), "[manage_task]");
    assert_eq!(tool_marker("x", None), "[x]");
    let long = tool_marker("run_command", Some(&json!({ "CommandLine": "y".repeat(300) })));
    assert!(long.ends_with('…') && long.chars().count() <= "[run_command] ".len() + TOOL_MARKER_CHARS + 1, "{long}");
}

// ─── Workspace mapping ───────────────────────────────────────────────────────

#[test]
fn file_uris_are_percent_decoded() {
    assert_eq!(file_uri_path("file:///Users/x/My%20Drive/proj").as_deref(), Some("/Users/x/My Drive/proj"));
    assert_eq!(file_uri_path("file:///tmp/%D0%BF%D1%80%D0%BE%D1%94%D0%BA%D1%82").as_deref(), Some("/tmp/проєкт"));
    assert_eq!(file_uri_path("file://localhost/srv/app").as_deref(), Some("/srv/app"));
    assert_eq!(file_uri_path("file:///a%2").as_deref(), Some("/a%2"));
    assert_eq!(file_uri_path("file:///bad%FF"), None);
    assert_eq!(file_uri_path("https://example.com/x"), None);
    assert_eq!(file_uri_path("/plain/path"), None);
}

struct Home {
    _dir: tempfile::TempDir,
    home: PathBuf,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        Home { _dir: dir, home }
    }

    fn app(&self, app: &str) -> PathBuf {
        self.home.join(".gemini").join(app)
    }

    fn transcript(&self, app: &str, id: &str, name: &str, content: &str) -> PathBuf {
        let logs = self.app(app).join("brain").join(id).join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let f = logs.join(name);
        std::fs::write(&f, content).unwrap();
        f
    }

    fn metadata(&self, app: &str, convs: Value) {
        let cache = self.app(app).join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("conversation_metadata.json"), json!({ "conversations": convs }).to_string()).unwrap();
    }

    fn last_conversations(&self, app: &str, map: Value) {
        let cache = self.app(app).join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("last_conversations.json"), map.to_string()).unwrap();
    }
}

fn meta_entry(id: &str, uris: &[&str]) -> Value {
    json!({ "summary": { "ID": id, "Title": "A title", "WorkspaceURIs": uris, "NumSteps": 4 }, "last_modified_time": "2026-03-01T00:00:00Z" })
}

fn paths(found: &[AgyTranscript]) -> Vec<String> {
    found.iter().map(|c| c.file.file.clone()).collect()
}

#[test]
fn mapping_from_metadata_matches_the_folder_or_its_parents_only() {
    let h = Home::new();
    h.transcript("antigravity-cli", CONV, "transcript_full.jsonl", &user(1, "hello there agent friend"));
    h.metadata("antigravity-cli", json!({ CONV: meta_entry(CONV, &["file:///work/My%20Drive/proj/sub"]) }));
    let found = discover_antigravity_transcripts(&app_dirs(&h.home));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].dirs, vec!["/work/My Drive/proj/sub"]);
    assert_eq!(found[0].title.as_deref(), Some("A title"));
    let belongs = |folder: &str| transcript_belongs_to(&found[0].dirs, Some(folder), None);
    assert!(belongs("/work/My Drive/proj/sub"));
    assert!(belongs("/work/My Drive/proj"), "a workspace containing the conversation's folder");
    assert!(!belongs("/work/My Drive/proj/sub/deeper"));
    assert!(!belongs("/work/My Drive/pro"));
    assert!(!belongs("/work/other"));
}

#[test]
fn unknown_folder_is_skipped_and_last_conversations_fills_in() {
    let h = Home::new();
    let app = "antigravity-cli";
    h.transcript(app, CONV, "transcript_full.jsonl", "");
    h.transcript(app, CONV2, "transcript_full.jsonl", "");
    let third = "11111111-aaaa-4bbb-8ccc-000000000003";
    h.transcript(app, third, "transcript_full.jsonl", "");
    // CONV: metadata without a workspace; CONV2: in metadata with none, but last in a folder; third: unknown.
    h.metadata(app, json!({ CONV: meta_entry(CONV, &[]), CONV2: meta_entry(CONV2, &[]) }));
    h.last_conversations(app, json!({ "/work/beta": CONV2, "relative/ignored": CONV }));
    let found = discover_antigravity_transcripts(&app_dirs(&h.home));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].file.id, CONV2);
    assert_eq!(found[0].dirs, vec!["/work/beta"]);
}

#[test]
fn discovery_covers_all_three_app_dirs_and_prefers_the_full_transcript() {
    let h = Home::new();
    let ids = ["11111111-aaaa-4bbb-8ccc-00000000000a", "11111111-aaaa-4bbb-8ccc-00000000000b", "11111111-aaaa-4bbb-8ccc-00000000000c"];
    let mut expected = Vec::new();
    for (app, id) in APP_DIRS.iter().zip(ids) {
        h.metadata(app, json!({ id: meta_entry(id, &["file:///work/alpha"]) }));
        // Both files exist in the CLI dir; only the short one elsewhere.
        if *app == "antigravity-cli" {
            h.transcript(app, id, "transcript.jsonl", "x");
            expected.push(h.transcript(app, id, "transcript_full.jsonl", "xy"));
        } else {
            expected.push(h.transcript(app, id, "transcript.jsonl", "x"));
        }
    }
    // Noise: a brain dir with no logs, a stray file, an app dir with no cache.
    std::fs::create_dir_all(h.app("antigravity").join("brain/22222222-aaaa-4bbb-8ccc-000000000000/scratch")).unwrap();
    std::fs::write(h.app("antigravity").join("brain/stray.txt"), "").unwrap();
    let found = discover_antigravity_transcripts(&app_dirs(&h.home));
    let mut want: Vec<String> = expected.iter().map(|p| crate::util::path_str(p)).collect();
    want.sort();
    assert_eq!(paths(&found), want);
    let full = found.iter().find(|c| c.file.id == ids[0]).unwrap();
    assert_eq!(full.file.size, 2);
    assert!(full.file.mtime_ms > 0.0);
}

#[test]
fn missing_app_dirs_yield_nothing() {
    let h = Home::new();
    assert!(discover_antigravity_transcripts(&app_dirs(&h.home)).is_empty());
    assert!(discover_antigravity_transcripts(&[]).is_empty());
    // A brain dir without any cache files: nothing is known about its folders.
    h.transcript("antigravity-cli", CONV, "transcript_full.jsonl", "");
    assert!(discover_antigravity_transcripts(&app_dirs(&h.home)).is_empty());
}

#[test]
fn session_agent_comes_from_the_file_layout() {
    let f = |p: &str| session_agent(p);
    assert_eq!(f(&format!("/h/.gemini/antigravity-cli/brain/{CONV}/.system_generated/logs/transcript_full.jsonl")), Some(AGENT));
    assert_eq!(f(&format!("/elsewhere/brain/{CONV}/.system_generated/logs/transcript.jsonl")), Some(AGENT));
    assert_eq!(f("/h/.claude/projects/-work-alpha/s1.jsonl"), None);
    assert_eq!(f("/h/.claude/projects/-work-alpha/s1/subagents/agent-1.jsonl"), None);
    assert_eq!(f(&format!("/h/brain/{CONV}/.system_generated/logs/other.jsonl")), None);
    assert_eq!(f(""), None);
}

#[test]
fn parse_reads_the_discovered_file() {
    let h = Home::new();
    let content = [user(1, "explain the retry policy here"), reply(2, "It retries 3 times.")].concat();
    h.transcript("antigravity-cli", CONV, "transcript_full.jsonl", &content);
    h.metadata("antigravity-cli", json!({ CONV: meta_entry(CONV, &["file:///work/alpha"]) }));
    let found = discover_antigravity_transcripts(&app_dirs(&h.home));
    let p = parse_antigravity(&found[0]).unwrap();
    assert_eq!(p.meta.file, found[0].file.file);
    assert_eq!(session_agent(&p.meta.file), Some(AGENT));
    assert_eq!(p.chunks.len(), 1);
    assert!(Path::new(&p.meta.file).exists());
}
