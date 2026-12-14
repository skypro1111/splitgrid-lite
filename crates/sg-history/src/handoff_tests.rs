// Hand-over from Antigravity: condensing a transcript, the budget, the summary run. Every fixture is synthetic.

use serde_json::{Value, json};

use super::*;

fn step(index: i64, kind: &str, extra: Value) -> String {
    let mut v = json!({ "step_index": index, "source": "MODEL", "type": kind, "status": "DONE" });
    for (k, x) in extra.as_object().unwrap() {
        v[k] = x.clone();
    }
    v.to_string() + "\n"
}

fn user(index: i64, prompt: &str) -> String {
    let content = format!("<USER_REQUEST>\n{prompt}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nlocal time\n</ADDITIONAL_METADATA>");
    step(index, "USER_INPUT", json!({ "content": content, "source": "USER_EXPLICIT" }))
}

fn reply(index: i64, text: &str) -> String {
    step(index, "PLANNER_RESPONSE", json!({ "content": text, "thinking": "private reasoning" }))
}

fn tools(index: i64, calls: Value) -> String {
    step(index, "PLANNER_RESPONSE", json!({ "tool_calls": calls }))
}

fn turns(content: &str) -> Vec<Turn> {
    agy_turns(content.as_bytes())
}

#[test]
fn turns_hold_requests_replies_tool_lines_and_failures_but_not_thinking() {
    let content = [
        user(0, "Fix the reconnect loop"),
        reply(1, "Looking at the client."),
        tools(2, json!([{ "name": "run_command", "args": { "CommandLine": "cargo test reconnect", "toolSummary": "run the tests" } },
                        { "name": "edit_file", "args": { "Path": "src/client.rs" } }])),
        step(3, "GENERIC", json!({ "content": "test failed: timeout", "exit_code": 101 })),
        step(4, "GENERIC", json!({ "content": "edited", "exit_code": 0 })),
        step(5, "GENERIC", json!({ "status": "ERROR", "error": "file not found" })),
        step(6, "SYSTEM_MESSAGE", json!({ "content": "<SYSTEM> reminder" })),
        step(7, "ERROR_MESSAGE", json!({ "content": "", "error": "model overloaded" })),
        tools(8, json!([{ "name": "ask_question", "args": { "questions": [{ "question": "Which port?", "options": ["80", "8080"] }] } }])),
        user(9, "8080"),
        reply(10, "Done."),
    ]
    .concat();
    let t = turns(&content);
    assert_eq!(t.len(), 2);
    assert_eq!(t[0].request, "Fix the reconnect loop");
    assert_eq!(
        t[0].items,
        vec![
            Item::Reply("Looking at the client.".into()),
            Item::Tool("[run_command] run the tests".into(), "run_command".into()),
            Item::Tool("[edit_file] src/client.rs".into(), "edit_file".into()),
            Item::Failed("exit 101: test failed: timeout".into()),
            Item::Failed("file not found".into()),
            Item::Failed("agent error: model overloaded".into()),
            Item::Tool("[ask_question] Which port? (80 / 8080)".into(), "ask_question".into()),
        ]
    );
    assert_eq!(t[1], Turn { request: "8080".into(), items: vec![Item::Reply("Done.".into())] });
    let text = condense("# H\n", &t, None);
    assert!(text.starts_with("# H\n"));
    assert!(text.contains("User: Fix the reconnect loop") && text.contains("Agent: Done.") && text.contains("  ↳ failed: exit 101"));
    assert!(!text.contains("private reasoning") && !text.contains("<SYSTEM>") && !text.contains("local time"));
}

#[test]
fn rewritten_steps_keep_their_last_version_and_bad_lines_are_skipped() {
    let content = [user(0, "Go"), reply(1, "first draft"), "{not json\n".into(), reply(1, "final answer")].concat();
    assert_eq!(turns(&content)[0].items, vec![Item::Reply("final answer".into())]);
}

#[test]
fn work_before_the_first_request_gets_a_turn_without_one() {
    let t = turns(&[reply(0, "Resumed."), user(1, "Next")].concat());
    assert_eq!(t[0], Turn { request: String::new(), items: vec![Item::Reply("Resumed.".into())] });
    assert!(!condense("", &t, None).contains("User: \n"));
}

#[test]
fn secrets_are_redacted() {
    let key = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGhIjKl";
    let content = [
        user(0, &format!("use {key}")),
        reply(1, &format!("set {key}")),
        tools(2, json!([{ "name": "run_command", "args": { "CommandLine": format!("export ANTHROPIC_API_KEY={key}") } }])),
    ]
    .concat();
    let text = condense("", &turns(&content), None);
    assert!(!text.contains(key), "{text}");
    assert!(text.contains("[REDACTED"), "{text}");
}

fn long_session(n: usize) -> Vec<Turn> {
    (0..n)
        .map(|i| Turn {
            request: format!("request {i} {}", "r".repeat(1_000)),
            items: vec![
                Item::Reply(format!("reply {i}a {}", "a".repeat(3_000))),
                Item::Tool(format!("[run_command] step {i}"), "run_command".into()),
                Item::Tool(format!("[edit_file] f{i}.rs"), "edit_file".into()),
                Item::Failed(format!("exit 1: boom {i}")),
                Item::Reply(format!("reply {i}b {}", "b".repeat(3_000))),
            ],
        })
        .collect()
}

#[test]
fn the_budget_shortens_older_turns_first_and_keeps_the_latest_in_full() {
    let t = long_session(20);
    let full = condense("", &t, None);
    let budget = full.chars().count() / 2;
    let text = condense("", &t, Some(budget));
    assert!(text.chars().count() <= budget);
    // The latest turns are whole; the oldest are shortened to their last reply and a count of tool calls.
    for i in 17..20 {
        assert!(text.contains(&format!("reply {i}a")) && text.contains(&format!("[edit_file] f{i}.rs")));
    }
    assert!(!text.contains("reply 0a") && text.contains("reply 0b"));
    assert!(text.contains("Agent, last reply (1 earlier replies left out)"));
    assert!(text.contains("(2 tool calls: edit_file ×1, run_command ×1)"));
    assert!(text.contains("  ↳ failed: exit 1: boom 0"));
}

#[test]
fn a_tight_budget_keeps_the_requests_then_leaves_out_middle_turns_but_the_first_last() {
    let t = long_session(40);
    let text = condense("# H\n", &t, Some(30_000));
    assert!(text.chars().count() <= 30_000);
    assert!(text.starts_with("# H\n"));
    assert!(text.contains("User: request 0 "), "the first request states the goal");
    assert!(text.contains("earlier turns left out"));
    assert!(text.contains("reply 39a"));
    let minimal = condense("", &t[..10], Some(25_000));
    assert!(minimal.contains("(the agent's 2 replies and 2 tool calls left out)"));
}

#[test]
fn latest_turns_over_budget_keep_the_end() {
    let t = long_session(2);
    let text = condense("# H\n", &t, Some(1_000));
    assert_eq!(text.chars().count(), 1_000);
    assert!(text.starts_with('…') && text.ends_with(&format!("{}\n\n", "b".repeat(10))));
}

#[test]
fn clipping_counts_characters_not_bytes() {
    assert_eq!(clip("привіт світ", 6), "привіт…");
    assert_eq!(clip("короткий", 20), "короткий");
    assert_eq!(tail("привіт світ", 5), "…світ");
    assert_eq!(tail("привіт світ", 11), "привіт світ");
}

#[test]
fn transcripts_are_found_by_conversation_id_only() {
    let home = tempfile::tempdir().unwrap();
    let id = "11111111-aaaa-4bbb-8ccc-000000000001";
    let logs = home.path().join(".gemini/antigravity/brain").join(id).join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript.jsonl"), "").unwrap();
    assert_eq!(find_agy_transcript(home.path(), id), Some(logs.join("transcript.jsonl")));
    std::fs::write(logs.join("transcript_full.jsonl"), "").unwrap();
    assert_eq!(find_agy_transcript(home.path(), id), Some(logs.join("transcript_full.jsonl")));
    assert_eq!(find_agy_transcript(home.path(), "11111111-aaaa-4bbb-8ccc-000000000002"), None);
    assert_eq!(find_agy_transcript(home.path(), "../brain"), None);
    assert_eq!(find_agy_transcript(home.path(), ""), None);
}

#[test]
fn summary_args_are_a_tool_less_one_shot_sonnet_run() {
    let args = summary_args();
    let flag = |f: &str| args.iter().position(|a| a == f).map(|i| args[i + 1].clone()).unwrap();
    assert_eq!(args[0], "-p");
    assert_eq!(flag("--model"), "sonnet");
    assert_eq!(flag("--tools"), "");
    assert_eq!(flag("--setting-sources"), "");
    assert!(args.iter().any(|a| a == "--no-session-persistence") && args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(flag("--system-prompt").contains("## Where it stopped"));
}

fn fake_claude(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let exe = dir.join("claude");
    std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    exe
}

#[test]
fn summarize_returns_stdout_and_turns_failures_into_messages() {
    let dir = tempfile::tempdir().unwrap();
    let cancel = CancelToken::new();
    // The input arrives on stdin; the reply is stdout.
    let echo = fake_claude(dir.path(), "printf '## Goal\\n'; wc -c | tr -d ' '");
    assert_eq!(summarize(echo, dir.path(), "12345", &cancel), Ok("## Goal\n5".into()));
    let failing = fake_claude(dir.path(), "echo 'Not logged in' >&2; exit 1");
    assert_eq!(summarize(failing, dir.path(), "x", &cancel), Err("Claude Code exited (1): Not logged in".into()));
    let silent = fake_claude(dir.path(), "exit 0");
    assert_eq!(summarize(silent, dir.path(), "x", &cancel), Err("Claude Code exited (0)".into()));
    assert!(summarize(dir.path().join("missing"), dir.path(), "x", &cancel).unwrap_err().starts_with("could not start Claude Code"));
}
