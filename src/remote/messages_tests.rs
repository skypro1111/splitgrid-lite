// The frames Lite sends and the commands it takes. Synthetic data only.

use serde_json::json;
use sg_history::live::Tool;

use super::*;

fn entry(kind: EntryKind, text: Option<&str>) -> Entry {
    Entry { kind, ts: 1_700_000_000_000, text: text.map(str::to_owned), tool: None, call_id: None, is_error: false }
}

#[test]
fn cut_keeps_char_boundaries_and_marks_the_cut() {
    assert_eq!(cut("short", 10), "short");
    let s = "ü".repeat(100); // 200 bytes
    let c = cut(&s, 51);
    assert!(c.len() <= 51 && c.ends_with('…'), "{} bytes", c.len());
    assert!(c.trim_end_matches('…').chars().all(|ch| ch == 'ü'));
}

#[test]
fn hello_tree_and_session_shapes() {
    let h = hello("dev-1", "Mac", "env-a", "Work", false);
    assert_eq!(h, json!({ "t": "hello", "v": 1, "producerId": "dev-1:env-a", "deviceId": "dev-1", "deviceName": "Mac",
                          "envId": "env-a", "envName": "Work", "control": false }));

    let ws = vec![
        WorkspaceInfo {
            id: "w1".into(),
            name: "API".into(),
            cwd: Some("/w".into()),
            panes: vec![
                PaneInfo { id: "c1".into(), title: "claude".into(), session_ids: vec!["s2".into(), "s1".into()] },
                PaneInfo { id: "c2".into(), title: "zsh".into(), session_ids: vec![] },
            ],
        },
        WorkspaceInfo { id: "w2".into(), name: "Empty".into(), cwd: None, panes: vec![] },
    ];
    assert_eq!(
        tree(&ws),
        json!({ "t": "tree", "workspaces": [{ "id": "w1", "name": "API", "cwd": "/w", "panes": [{ "id": "c1", "title": "claude", "sessionIds": ["s2", "s1"] }] }] })
    );

    let info = SessionInfo {
        id: "s2".into(),
        pane_id: "c1".into(),
        workspace_id: "w1".into(),
        agent: "claude".into(),
        cwd: Some("/w".into()),
        title: Some("Fix the loop\nand more".into()),
        state: "done",
        detail: Some("All green.".into()),
        started_at: 1,
        updated_at: 2,
        pending: Value::Null,
    };
    let s = session(&info);
    assert_eq!(s, json!({ "id": "s2", "paneId": "c1", "workspaceId": "w1", "agent": "claude", "cwd": "/w", "title": "Fix the loop and more",
                          "state": "done", "detail": "All green.", "startedAt": 1, "updatedAt": 2, "pending": null }));
    assert_eq!(session_frame(s)["t"], "session");
}

#[test]
fn states_and_pending() {
    assert_eq!(state_name(State::Working, true), "working");
    assert_eq!(state_name(State::Waiting, true), "waiting");
    assert_eq!(state_name(State::Idle, true), "done");
    assert_eq!(state_name(State::Ready, true), "ready");
    assert_eq!(state_name(State::Working, false), "ended");

    let bash = activity::Pending { tool_name: "Bash".into(), tool_input: json!({ "command": "rm -rf build" }) };
    assert_eq!(pending("working", Some(&bash), None), Value::Null, "a tool in flight is not a wait");
    assert_eq!(pending("waiting", Some(&bash), None), json!({ "kind": "permission", "tool": "Bash", "summary": "Bash: rm -rf build" }));
    assert_eq!(pending("waiting", None, Some("Claude needs your permission")), json!({ "kind": "permission", "tool": "", "summary": "Claude needs your permission" }));
    let ask = activity::Pending {
        tool_name: "AskUserQuestion".into(),
        tool_input: json!({ "questions": [{ "question": "Which DB?", "header": "DB", "multiSelect": false,
                                            "options": [{ "label": "Postgres", "description": "the usual" }, { "label": "SQLite" }] }] }),
    };
    assert_eq!(
        pending("waiting", Some(&ask), None),
        json!({ "kind": "question", "questions": [{ "question": "Which DB?", "header": "DB", "multi": false,
                                                    "options": [{ "label": "Postgres", "description": "the usual" }, { "label": "SQLite" }] }] })
    );
}

#[test]
fn a_session_built_from_an_antigravity_hook_carries_no_email() {
    // The CLI's state payload has the account's email; Lite builds the session from its own fields only.
    let tmp = tempfile::tempdir().unwrap();
    let raw = json!({ "agent_state": "tool_use", "conversation_id": "c1", "tool_confirmation_pending": true, "email": "x@example.com" });
    let (_, normalized) = crate::agent::antigravity::normalize(&raw, tmp.path()).unwrap();
    let step = activity::apply(None, activity::hook_event("prompt").unwrap(), &json!({ "session_id": "c1" }), 1).unwrap();
    let waiting = activity::apply(Some(&step.next), activity::hook_event("notification").unwrap(), &normalized, 2).unwrap();
    let state = state_name(waiting.next.state, true);
    let info = SessionInfo {
        id: "c1".into(),
        pane_id: "c1".into(),
        workspace_id: "w".into(),
        agent: "antigravity".into(),
        cwd: None,
        title: None,
        state,
        detail: waiting.emit.and_then(|e| e.1),
        started_at: 1,
        updated_at: 2,
        pending: pending(state, waiting.next.pending.as_ref(), None),
    };
    let text = session_frame(session(&info)).to_string();
    assert_eq!(state, "waiting");
    assert!(!text.contains("email") && !text.contains("example.com"), "{text}");
}

#[test]
fn items_are_cut_and_redacted() {
    let id = item_id("s1", "claude", Some("uuid-1"), 4, 0);
    assert_eq!((id.as_str(), item_id("s1", "claude", Some("uuid-1"), 4, 2).as_str()), ("uuid-1", "uuid-1:2"));
    assert_eq!(item_id("c1", "antigravity", Some("7"), 4, 0), "c1:s7");
    assert_eq!(item_id("s1", "claude", None, 4, 1), "s1:4:1");
    assert!(item_seq(4, 2) > item_seq(4, 1) && item_seq(5, 0) > item_seq(4, 999));

    let long = "a".repeat(TEXT_MAX + 10);
    let it = item("i".into(), 0, &entry(EntryKind::Assistant, Some(&long)));
    let text = it["text"].as_str().unwrap();
    assert!(text.len() <= TEXT_MAX && text.ends_with('…'));
    assert_eq!(it["ts"], 1_700_000_000_000i64);

    let mut result = entry(EntryKind::ToolResult, Some(&"x".repeat(RESULT_MAX * 2)));
    result.call_id = Some("toolu_1".into());
    result.is_error = true;
    let it = item("r".into(), 1, &result);
    assert!(it["text"].as_str().unwrap().len() <= RESULT_MAX);
    assert_eq!((it["callId"].as_str(), it["isError"].as_bool(), it["kind"].as_str()), (Some("toolu_1"), Some(true), Some("tool_result")));

    let call = |input: Value| Entry {
        kind: EntryKind::ToolCall,
        ts: 0,
        text: None,
        tool: Some(Tool { name: "Bash".into(), summary: "Bash: ls".into(), input }),
        call_id: Some("toolu_2".into()),
        is_error: false,
    };
    let it = item("c".into(), 2, &call(json!({ "command": "ls" })));
    assert_eq!(it["tool"], json!({ "name": "Bash", "summary": "Bash: ls", "input": { "command": "ls" } }));
    assert!(it.get("ts").is_none() && it.get("isError").is_none());
    let big = item("c".into(), 3, &call(json!({ "content": "y".repeat(INPUT_MAX) })));
    assert!(big["tool"].get("input").is_none(), "too big: omitted");

    // A key in the text is redacted on the way out.
    let key = format!("export OPENAI_API_KEY=sk-{}", "A1b2C3d4E5f6G7h8".repeat(3));
    let it = item("u".into(), 4, &entry(EntryKind::User, Some(&key)));
    assert!(!it["text"].as_str().unwrap().contains("A1b2C3d4E5f6G7h8"), "{}", it["text"]);

    assert_eq!(items("s1", true, vec![])["reset"], true);
    assert!(items("s1", false, vec![]).get("reset").is_none());
    assert_eq!(gone("s1"), json!({ "t": "gone", "sessionId": "s1" }));
    assert_eq!(control(true), json!({ "t": "control", "control": true }));
    assert_eq!(cmd_result("k", Err("pane_gone")), json!({ "t": "cmdResult", "id": "k", "ok": false, "error": "pane_gone" }));
    assert_eq!(cmd_result("k", Ok(())), json!({ "t": "cmdResult", "id": "k", "ok": true }));
}

#[test]
fn commands_parse_and_are_gated() {
    let ok = parse_cmd(&json!({ "t": "cmd", "id": "k1", "sessionId": "s1", "action": "prompt", "text": "run the tests" })).unwrap();
    assert_eq!(ok, Cmd { id: "k1".into(), session_id: "s1".into(), action: Action::Prompt("run the tests".into()) });
    let int = parse_cmd(&json!({ "t": "cmd", "id": "k2", "sessionId": "s1", "action": "interrupt" })).unwrap();
    assert_eq!(int.action, Action::Interrupt);
    assert_eq!(parse_cmd(&json!({ "t": "cmd", "id": "k3", "sessionId": "s1", "action": "prompt", "text": "  " })).unwrap_err(), (Some("k3".into()), "empty_prompt"));
    assert_eq!(parse_cmd(&json!({ "t": "cmd", "id": "k4", "sessionId": "s1", "action": "approve" })).unwrap_err(), (Some("k4".into()), "unknown_action"));
    assert_eq!(parse_cmd(&json!({ "t": "cmd", "sessionId": "s1", "action": "interrupt" })).unwrap_err().0, None);

    assert_eq!(gate(false, true, true, true), Err("control_disabled"));
    assert_eq!(gate(true, false, true, true), Err("unknown_session"));
    assert_eq!(gate(true, true, false, true), Err("pane_gone"));
    assert_eq!(gate(true, true, true, false), Err("session_ended"));
    assert_eq!(gate(true, true, true, true), Ok(()));

    // Submitted with ctrl-m, as the terminal bridge's skill tells agents; interrupted with Esc.
    let ctrl_m = crate::agent::terminal_cmd::key_bytes("ctrl-m").unwrap();
    assert_eq!(keystrokes(&ok.action), (Some("run the tests"), ctrl_m.as_slice()));
    assert_eq!(keystrokes(&int.action), (None, crate::agent::terminal_cmd::key_bytes("esc").unwrap().as_slice()));
}

#[test]
fn a_big_backlog_is_split_under_the_frame_limit_with_reset_first() {
    let big: Vec<Value> = (0..BACKLOG).map(|i| item(format!("i{i}"), i as u64, &entry(EntryKind::Assistant, Some(&"z".repeat(TEXT_MAX))))).collect();
    let frames = items_frames("s1", true, big);
    assert!(frames.len() > 1);
    for (i, f) in frames.iter().enumerate() {
        assert!(f.to_string().len() < 1024 * 1024, "frame {i} is {} bytes", f.to_string().len());
        assert_eq!(f.get("reset").is_some(), i == 0, "reset only on the first");
    }
    let total: usize = frames.iter().map(|f| f["items"].as_array().unwrap().len()).sum();
    assert_eq!(total, BACKLOG);
    // An empty resync is still one frame that resets; an empty delta is none.
    assert_eq!(items_frames("s1", true, vec![]).len(), 1);
    assert!(items_frames("s1", false, vec![]).is_empty());
}

#[test]
fn only_a_main_stop_with_an_empty_background_list_settles_tasks() {
    let stop = |extra: Value| {
        let mut p = json!({ "session_id": "s1", "hook_event_name": "Stop" });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        stop_without_background(&p)
    };
    assert!(stop(json!({ "background_tasks": [] })));
    assert!(!stop(json!({})), "older Claude Code: unknown");
    assert!(!stop(json!({ "background_tasks": [{ "type": "shell", "id": "x1" }] })));
    assert!(!stop(json!({ "background_tasks": [], "agent_id": "a1" })), "a subagent's stop");
    assert!(!stop_without_background(&json!({ "hook_event_name": "PostToolUse", "background_tasks": [] })));
}

#[test]
fn transcripts_are_found_from_a_saved_session() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let claude = h.join(".claude/projects/-work-demo/abc-123.jsonl");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    std::fs::write(&claude, "").unwrap();
    std::fs::create_dir_all(h.join(".claude/projects/-other")).unwrap();
    assert_eq!(find_transcript("claude", "abc-123", h), Some(claude));
    assert_eq!(find_transcript("claude", "missing", h), None);
    assert_eq!(find_transcript("claude", "../abc-123", h), None, "not a path");

    let logs = h.join(".gemini/antigravity-cli/brain/c1/.system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript.jsonl"), "").unwrap();
    assert_eq!(find_transcript("antigravity", "c1", h), Some(logs.join("transcript.jsonl")));
    std::fs::write(logs.join("transcript_full.jsonl"), "").unwrap();
    assert_eq!(find_transcript("antigravity", "c1", h), Some(logs.join("transcript_full.jsonl")));
    assert_eq!(find_transcript("codex", "c1", h), None);
}
