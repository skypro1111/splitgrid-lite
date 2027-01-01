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
    let h = hello("dev-1", "Mac", "env-a", "Work", false, &[]);
    assert_eq!(h, json!({ "t": "hello", "v": 2, "producerId": "dev-1:env-a", "deviceId": "dev-1", "deviceName": "Mac",
                          "envId": "env-a", "envName": "Work", "control": false, "uploads": true }));
    let launchers = crate::remote::launch::launchers(None, &[("claude".into(), "ccc".into())]);
    let h = hello("dev-1", "Mac", "env-a", "Work", true, &launchers);
    assert_eq!(h["launchers"][0], json!({ "cmd": "ccc", "agent": "claude" }));
    assert_eq!(h["launchers"].as_array().unwrap().len(), 4);

    let ws = vec![
        WorkspaceInfo {
            id: "w1".into(),
            name: "API".into(),
            cwd: Some("/w".into()),
            panes: vec![
                PaneInfo { id: "c1".into(), title: "claude".into(), session_ids: vec!["s2".into(), "s1".into()] },
                PaneInfo { id: "c2".into(), title: "zsh".into(), session_ids: vec![] },
            ],
            ssh_panes: vec![],
            browser_panes: vec![],
            active: false,
        },
        WorkspaceInfo { id: "w2".into(), name: "Empty".into(), cwd: None, panes: vec![], ssh_panes: vec![], browser_panes: vec![], active: true },
    ];
    assert_eq!(
        tree(&ws),
        json!({ "t": "tree", "workspaces": [
            { "id": "w1", "name": "API", "cwd": "/w", "panes": [{ "id": "c1", "title": "claude", "sessionIds": ["s2", "s1"] }] },
            { "id": "w2", "name": "Empty", "panes": [], "active": true },
        ] })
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
    assert_eq!(pending("working", Some(&bash), None, None), Value::Null, "a tool in flight is not a wait");
    assert_eq!(pending("working", Some(&bash), None, Some(&[])), Value::Null, "no key without a wait");
    assert_eq!(pending("waiting", Some(&bash), None, None), json!({ "kind": "permission", "tool": "Bash", "summary": "Bash: rm -rf build" }));
    assert_eq!(pending("waiting", None, Some("Claude needs your permission"), None), json!({ "kind": "permission", "tool": "", "summary": "Claude needs your permission" }));
    let ask = activity::Pending {
        tool_name: "AskUserQuestion".into(),
        tool_input: json!({ "questions": [{ "question": "Which DB?", "header": "DB", "multiSelect": false,
                                            "options": [{ "label": "Postgres", "description": "the usual" }, { "label": "SQLite" }] }] }),
    };
    assert_eq!(
        pending("waiting", Some(&ask), None, None),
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
        pending: pending(state, waiting.next.pending.as_ref(), None, None),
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

    // Submitted with ctrl-m, as the terminal bridge's skill tells agents; interrupted with Esc (double-Esc when working).
    let ctrl_m = crate::agent::terminal_cmd::key_bytes("ctrl-m").unwrap();
    let esc = crate::agent::terminal_cmd::key_bytes("esc").unwrap();
    assert_eq!(keystrokes(&ok.action), (Some("run the tests"), ctrl_m.as_slice()));
    assert_eq!(keystrokes(&int.action), (None, esc.as_slice()));
    assert_eq!(interrupt_steps(false), vec![esc.clone(), esc.clone()]);
    assert_eq!(interrupt_steps(true), vec![esc]);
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
fn a_backlog_answer_is_split_with_more_on_all_but_the_last() {
    let big: Vec<Value> = (0..BACKLOG).map(|i| item(format!("i{i}"), i as u64, &entry(EntryKind::Assistant, Some(&"z".repeat(TEXT_MAX))))).collect();
    let frames = backlog_frames("o1", "s1/a1", big);
    assert!(frames.len() > 1);
    let last = frames.len() - 1;
    for (i, f) in frames.iter().enumerate() {
        assert!(f.to_string().len() < 1024 * 1024, "frame {i} is {} bytes", f.to_string().len());
        assert_eq!((f["t"].as_str(), f["id"].as_str(), f["sessionId"].as_str()), (Some("backlog"), Some("o1"), Some("s1/a1")));
        assert_eq!(f.get("more"), if i < last { Some(&json!(true)) } else { None }, "frame {i}");
    }
    let ids: Vec<&str> = frames.iter().flat_map(|f| f["items"].as_array().unwrap()).map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), BACKLOG);
    assert_eq!((ids[0], ids[BACKLOG - 1]), ("i0", "i299"), "in order");
    // Nothing to send: still one frame, without `more`.
    assert_eq!(backlog_frames("o2", "nope", vec![]), vec![json!({ "t": "backlog", "id": "o2", "sessionId": "nope", "items": [] })]);
    let one = backlog_frames("o3", "s1", vec![json!({ "id": "x" })]);
    assert_eq!(one, vec![json!({ "t": "backlog", "id": "o3", "sessionId": "s1", "items": [{ "id": "x" }] })]);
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

#[test]
fn a_claude_pending_carries_a_stable_key_and_the_screen_options() {
    let bash = activity::Pending { tool_name: "Bash".into(), tool_input: json!({ "command": "rm -rf build", "description": "clean" }) };
    let opts = vec![(1, "Yes".to_owned()), (2, "No".to_owned())];
    let p = pending("waiting", Some(&bash), None, Some(&opts));
    let key = p["key"].as_str().unwrap().to_owned();
    assert_eq!(key.len(), 16);
    assert!(key.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(p["options"], json!([{ "n": 1, "label": "Yes" }, { "n": 2, "label": "No" }]));
    // The same call with its keys in another order (another hook's payload) has the same key; another call doesn't.
    let reordered = activity::Pending { tool_name: "Bash".into(), tool_input: json!({ "description": "clean", "command": "rm -rf build" }) };
    assert_eq!(pending_key(Some(&reordered), None), key);
    assert_eq!(pending("waiting", Some(&bash), Some("other detail"), Some(&[]))["key"], key.as_str(), "the detail doesn't count with a call");
    let other = activity::Pending { tool_name: "Bash".into(), tool_input: json!({ "command": "rm -rf dist", "description": "clean" }) };
    assert_ne!(pending_key(Some(&other), None), key);
    let write = activity::Pending { tool_name: "Write".into(), tool_input: bash.tool_input.clone() };
    assert_ne!(pending_key(Some(&write), None), key);
    // No options read: omitted. No call: keyed by the status line.
    assert!(pending("waiting", Some(&bash), None, Some(&[])).get("options").is_none());
    let bare = pending("waiting", None, Some("Claude needs your permission"), Some(&[]));
    assert_eq!(bare["key"], pending_key(None, Some("Claude needs your permission")).as_str());
    assert_ne!(bare["key"], pending_key(None, Some("something else")).as_str());

    // A question gets a key, never options.
    let ask = activity::Pending { tool_name: "AskUserQuestion".into(), tool_input: json!({ "questions": [{ "question": "Q?", "options": [{ "label": "A" }] }] }) };
    let q = pending("waiting", Some(&ask), None, Some(&opts));
    assert_eq!(q["kind"], "question");
    assert_eq!(q["key"], pending_key(Some(&ask), None).as_str());
    assert!(q.get("options").is_none());
}

const DIALOG: &str = "\
 Bash command

   rm -rf /tmp/x
   Remove the scratch dir

 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and always allow access to
      /tmp/x from this
      project
   3. Yes, and switch to auto mode · auto mode handles these prompts for you
   4. No

 Tab to amend · ctrl+x r to report unwanted prompt · Esc to cancel";

#[test]
fn permission_options_are_read_from_the_dialog() {
    let want = vec![
        (1, "Yes".to_owned()),
        (2, "Yes, and always allow access to /tmp/x from this project".to_owned()),
        (3, "Yes, and switch to auto mode · auto mode handles these prompts for you".to_owned()),
        (4, "No".to_owned()),
    ];
    assert_eq!(permission_options(DIALOG), want);
    // The cursor on another row changes nothing.
    let moved = DIALOG.replace(" ❯ 1. Yes", "   1. Yes").replace("   4. No", " ❯ 4. No");
    assert_eq!(permission_options(&moved), want);
    // Without the blank line, the footer still ends it.
    let tight = DIALOG.replace("   4. No\n\n", "   4. No\n");
    assert_eq!(permission_options(&tight), want);
    // Only the last dialog counts (an older one in the scrollback above, numbered rows in the body).
    let two = format!(" Do you want to proceed?\n ❯ 1. Old\n   2. Older\n\n 1. not an option\n{DIALOG}");
    assert_eq!(permission_options(&two), want);
    // An edit dialog asks differently.
    let edit = " Do you want to make this edit to main.rs?\n ❯ 1. Yes\n   2. Yes, allow all edits during this session (shift+tab)\n   3. No\n";
    assert_eq!(permission_options(edit).len(), 3);
}

#[test]
fn permission_options_without_a_dialog_are_none() {
    assert!(permission_options("").is_empty());
    assert!(permission_options("$ ls\n1. foo\n2. bar").is_empty());
    assert!(permission_options(" Do you want to proceed?\n\n Esc to cancel").is_empty());
    // Out of sequence: stop there.
    assert_eq!(permission_options(" Do you want to proceed?\n ❯ 1. Yes\n   3. No"), vec![(1, "Yes".to_owned())]);
    // Text before any option is not a label.
    assert!(permission_options(" Do you want to proceed?\n   some text\n 1. Yes").is_empty());
}

#[test]
fn permission_and_answer_commands_parse() {
    let p = parse_cmd(&json!({ "t": "cmd", "id": "k1", "sessionId": "s1", "action": "permission", "key": "ab12", "option": 2 })).unwrap();
    assert_eq!(p.action, Action::Permission { key: "ab12".into(), option: 2 });
    assert_eq!(p.action.key(), Some("ab12"));
    for bad in [json!(0), json!(10), json!("1"), Value::Null] {
        let v = json!({ "t": "cmd", "id": "k", "sessionId": "s1", "action": "permission", "key": "ab12", "option": bad });
        assert_eq!(parse_cmd(&v).unwrap_err(), (Some("k".into()), "bad_answer"), "{bad}");
    }
    let no_key = json!({ "t": "cmd", "id": "k", "sessionId": "s1", "action": "permission", "option": 1 });
    assert_eq!(parse_cmd(&no_key).unwrap_err().1, "stale_pending");

    let a = parse_cmd(&json!({ "t": "cmd", "id": "k2", "sessionId": "s1", "action": "answer", "key": "ab12",
                               "answers": [{ "picks": [1] }, { "picks": [], "other": "Redis" }, { "picks": [1, 3] }] }))
    .unwrap();
    assert_eq!(
        a.action,
        Action::Answer {
            key: "ab12".into(),
            answers: vec![
                Answer { picks: vec![1], other: None },
                Answer { picks: vec![], other: Some("Redis".into()) },
                Answer { picks: vec![1, 3], other: None }
            ]
        }
    );
    for bad in [json!([]), json!("x"), json!([{ "picks": [0] }]), json!([{ "picks": [10] }]), json!([{ "picks": "1" }]), json!([{ "other": 5 }])] {
        let v = json!({ "t": "cmd", "id": "k", "sessionId": "s1", "action": "answer", "key": "ab12", "answers": bad });
        assert_eq!(parse_cmd(&v).unwrap_err().1, "bad_answer", "{bad}");
    }
}

#[test]
fn commands_for_a_pending_must_match_it() {
    let perm = json!({ "kind": "permission", "tool": "Bash", "summary": "", "key": "k1" });
    let question = json!({ "kind": "question", "questions": [], "key": "k1" });
    let approve = Action::Permission { key: "k1".into(), option: 1 };
    let answer = Action::Answer { key: "k1".into(), answers: vec![] };
    assert_eq!(pending_matches("claude", "waiting", &perm, &approve), Ok(()));
    assert_eq!(pending_matches("claude", "waiting", &question, &answer), Ok(()));
    assert_eq!(pending_matches("codex", "waiting", &perm, &approve), Err("unsupported_agent"));
    assert_eq!(pending_matches("antigravity", "waiting", &perm, &approve), Err("unsupported_agent"), "its permissions: not yet");
    assert_eq!(pending_matches("antigravity", "waiting", &question, &answer), Ok(()));
    assert_eq!(pending_matches("codex", "waiting", &question, &answer), Err("unsupported_agent"));
    assert_eq!(pending_matches("claude", "working", &perm, &approve), Err("stale_pending"));
    assert_eq!(pending_matches("claude", "waiting", &Value::Null, &approve), Err("stale_pending"));
    assert_eq!(pending_matches("claude", "waiting", &question, &approve), Err("stale_pending"), "a digit into a question");
    assert_eq!(pending_matches("claude", "waiting", &perm, &answer), Err("stale_pending"));
    let old = Action::Permission { key: "k0".into(), option: 1 };
    assert_eq!(pending_matches("claude", "waiting", &perm, &old), Err("stale_pending"));
}

#[test]
fn permission_types_the_options_digit() {
    let opts = vec![(1, "Yes".to_owned()), (2, "Always".to_owned()), (3, "No".to_owned())];
    assert_eq!(permission_steps(2, &opts), Ok(vec![b"2".to_vec()]));
    assert_eq!(permission_steps(4, &opts), Err("bad_answer"), "not on the dialog");
    assert_eq!(permission_steps(4, &[]), Ok(vec![b"4".to_vec()]), "options not read: any digit");
    assert_eq!(permission_steps(0, &[]), Err("bad_answer"));
    assert_eq!(permission_steps(10, &[]), Err("bad_answer"));
}

fn ask(questions: Value) -> activity::Pending {
    activity::Pending { tool_name: "AskUserQuestion".into(), tool_input: json!({ "questions": questions }) }
}

fn question(n: usize, multi: bool) -> Value {
    let options: Vec<Value> = (1..=n).map(|i| json!({ "label": format!("O{i}") })).collect();
    json!({ "question": "Q?", "multiSelect": multi, "options": options })
}

fn pick(p: &[u32]) -> Answer {
    Answer { picks: p.to_vec(), other: None }
}

fn other(t: &str) -> Answer {
    Answer { picks: vec![], other: Some(t.into()) }
}

const DOWN_KEY: &[u8] = b"\x1b[B";

#[test]
fn a_single_choice_is_its_digit() {
    let call = ask(json!([question(3, false)]));
    assert_eq!(answer_steps(&call, &[pick(&[2])]), Ok(vec![b"2".to_vec()]));
    assert_eq!(answer_steps(&call, &[pick(&[4])]), Err("bad_answer"), "out of range");
    assert_eq!(answer_steps(&call, &[pick(&[1, 2])]), Err("bad_answer"), "one pick only");
    assert_eq!(answer_steps(&call, &[pick(&[])]), Err("bad_answer"));
    assert_eq!(answer_steps(&call, &[Answer { picks: vec![1], other: Some("x".into()) }]), Err("bad_answer"));
    assert_eq!(answer_steps(&call, &[]), Err("bad_answer"), "one answer per question");
    assert_eq!(answer_steps(&call, &[pick(&[1]), pick(&[1])]), Err("bad_answer"));
}

#[test]
fn other_types_the_next_digit_then_the_text() {
    let call = ask(json!([question(3, false)]));
    assert_eq!(answer_steps(&call, &[other("Use Redis")]), Ok(vec![b"4".to_vec(), b"Use Redis".to_vec(), b"\r".to_vec()]));
    // Control characters and newlines are dropped; the text is capped.
    assert_eq!(answer_steps(&call, &[other("a\nb\x1b[Bc\r")]), Ok(vec![b"4".to_vec(), b"ab[Bc".to_vec(), b"\r".to_vec()]));
    let long = answer_steps(&call, &[other(&"é".repeat(OTHER_MAX))]).unwrap();
    assert!(long[1].len() <= OTHER_MAX && std::str::from_utf8(&long[1]).is_ok());
    assert_eq!(answer_steps(&call, &[other(" \n ")]), Err("bad_answer"), "nothing left to type");
    // With nine options the next digit would be 10.
    assert_eq!(answer_steps(&ask(json!([question(9, false)])), &[other("x")]), Err("bad_answer"));
    assert_eq!(answer_steps(&ask(json!([question(10, false)])), &[pick(&[1])]), Err("bad_answer"), "at most nine options");
}

#[test]
fn a_multiple_choice_toggles_then_goes_to_submit() {
    // One question: no review step.
    let call = ask(json!([question(3, true)]));
    let mut want = vec![b"1".to_vec(), b"3".to_vec()];
    want.extend(std::iter::repeat_n(DOWN_KEY.to_vec(), 4));
    want.push(b"\r".to_vec());
    assert_eq!(answer_steps(&call, &[pick(&[1, 3])]), Ok(want));
    assert_eq!(answer_steps(&call, &[pick(&[])]), Err("bad_answer"), "at least one");
    assert_eq!(answer_steps(&call, &[pick(&[1, 1])]), Err("bad_answer"), "no duplicates");
    assert_eq!(answer_steps(&call, &[pick(&[4])]), Err("bad_answer"));
    assert_eq!(answer_steps(&call, &[other("x")]), Err("bad_answer"), "no other on a multiple choice");
}

#[test]
fn two_questions_end_with_the_review_step() {
    let call = ask(json!([question(2, false), question(2, true)]));
    let mut want = vec![b"2".to_vec(), b"1".to_vec()];
    want.extend(std::iter::repeat_n(DOWN_KEY.to_vec(), 3));
    want.push(b"\r".to_vec());
    want.push(b"1".to_vec());
    assert_eq!(answer_steps(&call, &[pick(&[2]), pick(&[1])]), Ok(want));
    let call = ask(json!([question(2, false), question(2, false)]));
    assert_eq!(answer_steps(&call, &[other("x"), pick(&[1])]), Ok(vec![b"3".to_vec(), b"x".to_vec(), b"\r".to_vec(), b"1".to_vec(), b"1".to_vec()]));
}

const UP_KEY: &[u8] = b"\x1b[A";

#[test]
fn antigravity_picks_by_digit_with_no_review_step() {
    // Single choices: the digit picks and moves on (the last one submits); a multiple choice toggles, ctrl-m.
    let call = ask(json!([question(3, false), question(2, true), question(2, false)]));
    let want = vec![b"2".to_vec(), b"1".to_vec(), b"2".to_vec(), b"\r".to_vec(), b"1".to_vec()];
    assert_eq!(antigravity_answer_steps(&call, &[pick(&[2]), pick(&[1, 2]), pick(&[1])]), Ok(want));
    // The same checks as Claude Code's.
    assert_eq!(antigravity_answer_steps(&call, &[pick(&[4]), pick(&[1]), pick(&[1])]), Err("bad_answer"));
    assert_eq!(antigravity_answer_steps(&call, &[pick(&[1]), other("x"), pick(&[1])]), Err("bad_answer"), "no other on a multiple choice");
    assert_eq!(antigravity_answer_steps(&call, &[pick(&[1])]), Err("bad_answer"), "one answer per question");
}

#[test]
fn antigravity_other_goes_to_write_in() {
    // Up to the first row wherever the cursor is, Down past the options to "Write-in…", ctrl-m, the text, ctrl-m.
    let call = ask(json!([question(3, false)]));
    let mut want = vec![UP_KEY.to_vec(); 3];
    want.extend(vec![DOWN_KEY.to_vec(); 3]);
    want.extend([b"\r".to_vec(), b"teal ok".to_vec(), b"\r".to_vec()]);
    assert_eq!(antigravity_answer_steps(&call, &[other(" teal ok\n")]), Ok(want));
    assert_eq!(antigravity_answer_steps(&call, &[other(" ")]), Err("bad_answer"));
}

#[test]
fn antigravity_answers_only_into_its_question_dialog() {
    let call = ask(json!([{ "question": "Color?", "options": [{ "label": "Red" }, { "label": "Blue" }] }, question(2, true)]));
    let status = "Gemini Neon | effort: Low | ctx: 12.7k/1.05M tok (3.5%)";
    let dialog = format!(
        "Question\n────\n\nQuestion 1/2: Color?\n\n> 1. Red\n  2. Blue\n  3. Write-in...\n\n  ↑/↓ Navigate · → Next · enter Select · esc Skip\n{status}\n"
    );
    assert!(antigravity_question_shows(&dialog, &call));
    assert!(!antigravity_question_shows(&dialog.replace("Color?", "Size?"), &call), "another question");
    assert!(!antigravity_question_shows(&dialog.replace("1/2", "1/3"), &call), "another dialog");
    assert!(!antigravity_question_shows(&dialog.replace("Question 1/2", "Question 2/2"), &call), "already half answered");
    // The same text higher up, under it a permission prompt.
    let prompt = format!("{dialog}\nRun command?\n> 1. Allow once\n  2. Deny\n\n  ↑/↓ Navigate · enter Confirm\n{status}");
    assert!(!antigravity_question_shows(&prompt, &call));
    assert!(!antigravity_question_shows("", &call));
    // A header cut by the pane's width still matches.
    let long = ask(json!([{ "question": "Which auth mode do we build for the annotators?", "options": [{ "label": "A" }] }]));
    let wrapped = format!("Question 1/1: Which auth mode do we\nbuild for the annotators?\n\n> 1. A\n  2. Write-in...\n\n  ↑/↓ Navigate · enter Select · esc Skip\n{status}");
    assert!(antigravity_question_shows(&wrapped, &long));
    assert!(!antigravity_question_shows(&wrapped.replace("Which auth mode do we", ""), &long), "a header with no question");
}

#[test]
fn spawn_parses_without_a_session_and_is_gated() {
    let ok = parse_cmd(&json!({ "t": "cmd", "id": "k1", "sessionId": "", "action": "spawn", "workspaceId": "w1", "launcher": "ccc" })).unwrap();
    assert_eq!(ok, Cmd { id: "k1".into(), session_id: String::new(), action: Action::Spawn { workspace_id: "w1".into(), launcher: "ccc".into() } });
    assert_eq!((ok.action.name(), ok.action.key(), keystrokes(&ok.action)), ("spawn", None, (None, &b""[..])));
    // No sessionId at all is fine too; arguments never pass as a launcher.
    assert!(parse_cmd(&json!({ "t": "cmd", "id": "k2", "action": "spawn", "workspaceId": "w1", "launcher": "claude" })).is_ok());
    for bad in ["ccc --dangerously-skip-permissions", "ccc; rm -rf ~", "", "$(x)"] {
        let v = json!({ "t": "cmd", "id": "k3", "sessionId": "", "action": "spawn", "workspaceId": "w1", "launcher": bad });
        assert_eq!(parse_cmd(&v).unwrap_err(), (Some("k3".into()), "unknown_launcher"), "{bad}");
    }
    let no_ws = json!({ "t": "cmd", "id": "k4", "sessionId": "", "action": "spawn", "launcher": "ccc" });
    assert_eq!(parse_cmd(&no_ws).unwrap_err(), (Some("k4".into()), "unknown_workspace"));
    // Other actions still need their session.
    assert_eq!(parse_cmd(&json!({ "t": "cmd", "id": "k5", "sessionId": "", "action": "interrupt" })).unwrap_err().1, "missing_session");

    assert_eq!(gate_spawn(true, true, true), Ok(()));
    assert_eq!(gate_spawn(false, true, true), Err("control_disabled"));
    assert_eq!(gate_spawn(false, false, false), Err("control_disabled"), "control first");
    assert_eq!(gate_spawn(true, false, true), Err("unknown_launcher"));
    assert_eq!(gate_spawn(true, false, false), Err("unknown_launcher"));
    assert_eq!(gate_spawn(true, true, false), Err("unknown_workspace"));
}

#[test]
fn close_parses_without_a_session() {
    let ok = parse_cmd(&json!({ "t": "cmd", "id": "k1", "sessionId": "", "action": "close", "paneId": "c-1" })).unwrap();
    assert_eq!(ok.action, Action::Close { pane_id: "c-1".into() });
    assert_eq!((ok.action.name(), ok.action.key(), keystrokes(&ok.action)), ("close", None, (None, &b""[..])));
    let bad = parse_cmd(&json!({ "t": "cmd", "id": "k2", "sessionId": "", "action": "close" })).unwrap_err();
    assert_eq!(bad, (Some("k2".into()), "unknown_pane"));
    // Only a pane the window lists (one with an agent session), and only while control is on.
    assert_eq!(gate_close(true, true), Ok(()));
    assert_eq!(gate_close(true, false), Err("unknown_pane"));
    assert_eq!(gate_close(false, false), Err("control_disabled"), "control first");
    assert_eq!(gate_close(false, true), Err("control_disabled"));
}

// ── Workspace management ────────────────────────────────────────────────────

fn cmd(v: Value, home: &std::path::Path) -> Result<Action, &'static str> {
    parse_cmd_in(&v, home).map(|c| c.action).map_err(|(_, e)| e)
}

fn canon(p: &std::path::Path) -> String {
    std::fs::canonicalize(p).unwrap().into_os_string().into_string().unwrap()
}

#[test]
fn tree_marks_only_the_active_workspace() {
    let w = |id: &str, active| WorkspaceInfo { id: id.into(), name: id.into(), cwd: None, panes: vec![], ssh_panes: vec![], browser_panes: vec![], active };
    let t = tree(&[w("a", false), w("b", true)]);
    assert!(t["workspaces"][0].get("active").is_none(), "left out when false");
    assert_eq!(t["workspaces"][1]["active"], true);
    assert_ne!(t, tree(&[w("a", true), w("b", false)]), "switching changes the tree, so it is sent again");
}

#[test]
fn workspace_names_are_trimmed_and_checked() {
    assert_eq!(workspace_name("  API  "), Ok("API".into()));
    assert_eq!(workspace_name(&"é".repeat(NAME_MAX)).map(|n| n.chars().count()), Ok(NAME_MAX));
    for bad in ["", "   ", "a\nb", "tab\there", "x\u{7f}"] {
        assert_eq!(workspace_name(bad), Err("bad_name"), "{bad:?}");
    }
    assert_eq!(workspace_name(&"a".repeat(NAME_MAX + 1)), Err("bad_name"));
}

#[test]
fn folders_expand_home_and_must_be_existing_absolute_dirs() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir(h.join("proj")).unwrap();
    std::fs::write(h.join("file.txt"), "x").unwrap();
    assert_eq!(folder("~", h), Ok(canon(h)));
    assert_eq!(folder("~/proj", h), Ok(canon(&h.join("proj"))));
    assert_eq!(folder(h.join("proj/../proj").to_str().unwrap(), h), Ok(canon(&h.join("proj"))), "canonical");
    for bad in ["", "proj", "~proj", "~/missing", "~/file.txt"] {
        assert_eq!(folder(bad, h), Err("bad_folder"), "{bad:?}");
    }
    assert_eq!(folder("~", std::path::Path::new("")), Err("bad_folder"), "no home");
}

#[test]
fn parses_workspace_commands() {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    std::fs::create_dir(h.join("proj")).unwrap();
    let proj = canon(&h.join("proj"));

    assert_eq!(cmd(json!({ "id": "k", "sessionId": "", "action": "wsCreate" }), h), Ok(Action::WsCreate { name: None, cwd: None }));
    assert_eq!(
        cmd(json!({ "id": "k", "sessionId": "", "action": "wsCreate", "name": " API ", "cwd": "~/proj" }), h),
        Ok(Action::WsCreate { name: Some("API".into()), cwd: Some(proj.clone()) })
    );
    assert_eq!(cmd(json!({ "id": "k", "action": "wsCreate", "name": "", "cwd": null }), h), Ok(Action::WsCreate { name: None, cwd: None }), "empty: absent");
    assert_eq!(cmd(json!({ "id": "k", "action": "wsCreate", "name": "a\u{7}" }), h), Err("bad_name"));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsCreate", "cwd": "~/nope" }), h), Err("bad_folder"));

    assert_eq!(
        cmd(json!({ "id": "k", "action": "wsRename", "workspaceId": "w1", "name": "New" }), h),
        Ok(Action::WsRename { workspace_id: "w1".into(), name: "New".into() })
    );
    assert_eq!(cmd(json!({ "id": "k", "action": "wsRename", "workspaceId": "w1", "name": " " }), h), Err("bad_name"));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsRename", "workspaceId": "w1" }), h), Err("bad_name"));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsRename", "name": "New" }), h), Err("unknown_workspace"));

    assert_eq!(
        cmd(json!({ "id": "k", "action": "wsFolder", "workspaceId": "w1", "cwd": proj }), h),
        Ok(Action::WsFolder { workspace_id: "w1".into(), cwd: proj.clone() })
    );
    assert_eq!(cmd(json!({ "id": "k", "action": "wsFolder", "workspaceId": "w1", "cwd": "relative" }), h), Err("bad_folder"));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsFolder", "workspaceId": "w1" }), h), Err("bad_folder"));

    assert_eq!(cmd(json!({ "id": "k", "action": "wsClose", "workspaceId": "w1" }), h), Ok(Action::WsClose { workspace_id: "w1".into() }));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsActivate", "workspaceId": "w1" }), h), Ok(Action::WsActivate { workspace_id: "w1".into() }));
    assert_eq!(cmd(json!({ "id": "k", "action": "wsActivate", "workspaceId": "" }), h), Err("unknown_workspace"));

    assert_eq!(cmd(json!({ "id": "k", "action": "listDir" }), h), Ok(Action::ListDir { path: canon(h) }), "default: home");
    assert_eq!(cmd(json!({ "id": "k", "action": "listDir", "path": "~/proj" }), h), Ok(Action::ListDir { path: proj }));
    assert_eq!(cmd(json!({ "id": "k", "action": "listDir", "path": "~/gone" }), h), Err("bad_folder"));

    let err = parse_cmd_in(&json!({ "id": "k9", "action": "wsClose" }), h).unwrap_err();
    assert_eq!(err, (Some("k9".into()), "unknown_workspace"), "answered with its id");
    assert_eq!(parse_cmd_in(&json!({ "id": "k", "action": "wsClose", "workspaceId": "w" }), h).unwrap().session_id, "");
}

#[cfg(unix)]
#[test]
fn list_dir_lists_visible_subdirectories() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::path::PathBuf::from(canon(tmp.path()));
    let d = root.join("d");
    for name in ["beta", "Alpha", "alpha2", ".hidden", "target"] {
        std::fs::create_dir_all(d.join(name)).unwrap();
    }
    std::fs::write(d.join("file.txt"), "x").unwrap();
    std::fs::write(d.join("Zfile"), "x").unwrap();
    std::os::unix::fs::symlink(d.join("target"), d.join("link-dir")).unwrap();
    std::os::unix::fs::symlink(d.join("file.txt"), d.join("link-file")).unwrap();
    std::os::unix::fs::symlink(d.join("missing"), d.join("dangling")).unwrap();
    std::os::unix::fs::symlink(d.join(".hidden"), d.join(".hidden-link")).unwrap();

    let l = list_dir(&d, &root).unwrap();
    assert_eq!(l.dirs, ["Alpha", "alpha2", "beta", "link-dir", "target"]);
    assert_eq!(l.path, d.to_str().unwrap());
    assert_eq!(l.parent.as_deref(), root.to_str());
    assert_eq!(l.home, root.to_str().unwrap());
    assert!(!l.truncated);
    let j = l.to_json();
    assert!(j.get("truncated").is_none());
    assert_eq!(j["parent"], root.to_str().unwrap());
    assert_eq!(j["dirs"].as_array().unwrap().len(), 5);

    assert_eq!(list_dir(&d.join("file.txt"), &root), Err("bad_folder"));
    assert_eq!(list_dir(&d.join("missing"), &root), Err("bad_folder"));
    assert_eq!(list_dir(std::path::Path::new("/"), &root).unwrap().parent, None, "the root has no parent");
}

#[test]
fn list_dir_caps_and_marks_truncated() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    for i in 0..DIRS_MAX + 5 {
        std::fs::create_dir(d.join(format!("d{i:05}"))).unwrap();
    }
    let l = list_dir(d, d).unwrap();
    assert_eq!(l.dirs.len(), DIRS_MAX);
    assert!(l.truncated);
    assert_eq!(l.dirs.first().map(String::as_str), Some("d00000"));
    assert_eq!(l.dirs.last().map(String::as_str), Some("d00999"), "the first ones in order");
    assert_eq!(l.to_json()["truncated"], true);
}

#[test]
fn cmd_result_carries_data() {
    assert_eq!(cmd_result("k", Ok(())), json!({ "t": "cmdResult", "id": "k", "ok": true }));
    assert_eq!(cmd_result_data("k", Ok(json!({ "workspaceId": "w" }))), json!({ "t": "cmdResult", "id": "k", "ok": true, "data": { "workspaceId": "w" } }));
    assert_eq!(cmd_result_data("k", Err("bad_folder")), json!({ "t": "cmdResult", "id": "k", "ok": false, "error": "bad_folder" }));
    assert_eq!(gate_workspace(false, true), Err("control_disabled"));
    assert_eq!(gate_workspace(true, false), Err("unknown_workspace"));
    assert_eq!(gate_workspace(true, true), Ok(()));
}

#[test]
fn model_labels() {
    assert_eq!(model_label("claude-opus-5-5"), "Opus 5.5");
    assert_eq!(model_label("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
    assert_eq!(model_label("claude-fable-5-2[1m]"), "Fable 5.2 (1M)");
    assert_eq!(model_label("Sonnet 5.5"), "Sonnet 5.5");
    assert_eq!(model_label("gemini-3-pro"), "gemini-3-pro");
}

#[test]
fn upload_chunks_are_checked_before_they_are_stored() {
    let chunk = |id: &str, ext: &str, size: u64, offset: u64, data: &str| {
        json!({ "t": "cmd", "id": "k1", "sessionId": "s1", "action": "upload", "uploadId": id, "ext": ext, "size": size, "offset": offset, "data": data })
    };
    let ok = parse_upload(&chunk("up-12345", "png", 6, 0, "UE5HIQ==")).unwrap();
    assert_eq!(ok, Upload { upload_id: "up-12345".into(), ext: "png".into(), size: 6, offset: 0, data: b"PNG!".to_vec() });
    // An empty file is one empty chunk.
    assert_eq!(parse_upload(&chunk("up-12345", "txt", 0, 0, "")).unwrap().data, Vec::<u8>::new());

    for id in ["short", "has space1", "under_score", "../../etc1", &"a".repeat(65)] {
        assert_eq!(parse_upload(&chunk(id, "png", 4, 0, "UE5HIQ==")), Err("bad_upload"), "id {id:?}");
    }
    for ext in ["", "PNG", "p.ng", "/png", "abcdefghijk", "jp-g"] {
        assert_eq!(parse_upload(&chunk("up-12345", ext, 4, 0, "UE5HIQ==")), Err("bad_upload"), "ext {ext:?}");
    }
    assert_eq!(parse_upload(&chunk("up-12345", "png", UPLOAD_MAX + 1, 0, "UE5HIQ==")), Err("too_large"));
    assert!(parse_upload(&chunk("up-12345", "png", UPLOAD_MAX, 0, "UE5HIQ==")).is_ok());
    assert_eq!(parse_upload(&chunk("up-12345", "png", 3, 0, "UE5HIQ==")), Err("bad_upload"), "runs past size");
    assert_eq!(parse_upload(&chunk("up-12345", "png", 6, 4, "UE5HIQ==")), Err("bad_upload"), "runs past size");
    assert_eq!(parse_upload(&chunk("up-12345", "png", 6, 7, "")), Err("bad_upload"), "offset past size");
    assert_eq!(parse_upload(&chunk("up-12345", "png", 6, 4, "")), Err("bad_upload"), "an empty chunk of a non-empty file");
    assert_eq!(parse_upload(&chunk("up-12345", "png", 6, 0, "not base64!")), Err("bad_upload"));
    let mut v = chunk("up-12345", "png", 6, 0, "UE5HIQ==");
    v["size"] = json!(-1);
    assert_eq!(parse_upload(&v), Err("bad_upload"));
    v["size"] = json!("6");
    assert_eq!(parse_upload(&v), Err("bad_upload"));

    use base64::Engine as _;
    let b64 = |n: usize| base64::engine::general_purpose::STANDARD.encode(vec![7u8; n]);
    assert_eq!(parse_upload(&chunk("up-12345", "bin", UPLOAD_MAX, 0, &b64(UPLOAD_CHUNK_MAX))).unwrap().data.len(), UPLOAD_CHUNK_MAX);
    assert_eq!(parse_upload(&chunk("up-12345", "bin", UPLOAD_MAX, 0, &b64(UPLOAD_CHUNK_MAX + 1))), Err("bad_upload"), "over a chunk");
}

#[test]
fn ssh_hello_tree_and_commands() {
    let mut h = hello("d", "Mac", "e", "Main", true, &[]);
    with_ssh(
        &mut h,
        &[SshConnectionInfo { id: "conn-1".into(), label: "GPU".into(), address: "root@gpu:2222".into(), group: Some("ML".into()) }],
    );
    assert_eq!(h["ssh"], true);
    assert_eq!(h["sshConnections"], json!([{ "id": "conn-1", "label": "GPU", "address": "root@gpu:2222", "group": "ML" }]));

    let ws = vec![WorkspaceInfo {
        id: "w1".into(),
        name: "Train".into(),
        cwd: None,
        panes: vec![],
        ssh_panes: vec![SshPaneInfo {
            id: "c-ssh".into(),
            title: "GPU".into(),
            address: Some("root@gpu:2222".into()),
            connection_id: Some("conn-1".into()),
            state: "connected",
            error: None,
            cols: Some(120),
            rows: Some(40),
        }],
        browser_panes: vec![BrowserPaneInfo {
            id: "c-web".into(),
            title: "Dashboard".into(),
            url: "http://localhost:3000".into(),
            loading: false,
            can_back: true,
            can_forward: false,
        }],
        active: true,
    }];
    let t = tree(&ws);
    assert_eq!(t["workspaces"][0]["sshPanes"][0]["id"], "c-ssh");
    assert_eq!(t["workspaces"][0]["sshPanes"][0]["cols"], 120);
    assert_eq!(t["workspaces"][0]["browserPanes"][0]["id"], "c-web");
    assert_eq!(t["workspaces"][0]["browserPanes"][0]["url"], "http://localhost:3000");

    let spawn = parse_cmd_in(&json!({ "id": "1", "sessionId": "", "action": "spawnSsh", "workspaceId": "w1", "connectionId": "conn-1" }), std::path::Path::new("/h")).unwrap();
    assert_eq!(spawn.action, Action::SpawnSsh { workspace_id: "w1".into(), connection_id: "conn-1".into() });
    let recon = parse_cmd_in(&json!({ "id": "2", "sessionId": "", "action": "sshReconnect", "paneId": "c-ssh" }), std::path::Path::new("/h")).unwrap();
    assert_eq!(recon.action, Action::SshReconnect { pane_id: "c-ssh".into() });
}

#[test]
fn ssh_tap_buffers_and_streams_without_gaps() {
    let tap = crate::terminal::SshTap::default();
    tap.push(b"hello\r\n");
    let (tx, rx) = std::sync::mpsc::channel();
    let snap = tap.attach("c-ssh".into(), tx);
    assert_eq!(snap, b"hello\r\n");
    tap.push(b"world");
    assert_eq!(rx.try_recv().unwrap(), ("c-ssh".into(), b"world".to_vec()));
    tap.detach();
    tap.push(b"ignored");
    assert!(rx.try_recv().is_err());
}
