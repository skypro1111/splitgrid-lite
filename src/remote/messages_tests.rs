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
    assert_eq!(h, json!({ "t": "hello", "v": 1, "producerId": "dev-1:env-a", "deviceId": "dev-1", "deviceName": "Mac",
                          "envId": "env-a", "envName": "Work", "control": false }));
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
    assert_eq!(pending_matches("antigravity", "waiting", &perm, &approve), Err("unsupported_agent"));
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
}
