mod common;

use std::collections::HashMap;

use common::{hello, item, producer, producer_with, run_msgs, sess, sess_with};
use sg_remote_core::answer::cmd_error_text;
use sg_remote_core::chat_rows::{ChatRow, RowWindow, ToolEntry, chat_rows, grouped_chat_rows, pending_signature, sent_prompt_new, sent_prompt_shows};
use sg_remote_core::flows::{
    BacklogRequests, PaneFollower, SPAWN_HINT_MS, Selection, SessionAlert, SpawnStatus, SpawnTracker, TRACKED_CMD_WAIT_MS, TrackedCmd,
    TrackedCmdPhase, session_alert, spawn_key, tracked_cmd_error_text,
};
use sg_remote_core::protocol::{
    BrowserPane, CmdAction, CmdData, DirListing, FwdMsg, Item, ItemTool, Launcher, Pane, Pending, ProducerState, Question, SshPane, ToViewer,
    Workspace,
};
use sg_remote_core::recent::{recent_sessions, recent_workspaces};
use sg_remote_core::slash::{agent_launchers, clean_agent_commands, command_agents, offers_command};
use sg_remote_core::view_store::{CmdPhase, CmdState, ConnStatus, ViewAction, ViewState, view_reducer};

fn pane_state(pane_sessions: &[&str], sessions: &[&str]) -> HashMap<String, ProducerState> {
    HashMap::from([(
        "d:e".to_string(),
        producer_with(|p| {
            p.workspaces = vec![Workspace {
                id: "w1".to_string(),
                name: "W".to_string(),
                cwd: None,
                panes: vec![Pane {
                    id: "p1".to_string(),
                    title: "P".to_string(),
                    session_ids: pane_sessions.iter().map(|s| (*s).to_string()).collect(),
                }],
                ssh_panes: vec![],
                browser_panes: vec![],
                active: false,
            }];
            p.sessions = sessions.iter().map(|id| sess(id)).collect();
        }),
    )])
}

#[test]
fn pane_follower_follows_current_and_ignores_older() {
    let mut f = PaneFollower::new();
    let sel = Selection {
        producer_id: "d:e".to_string(),
        session_id: "s1".to_string(),
    };
    assert_eq!(f.update(Some(&sel), &pane_state(&["s1"], &["s1"])), None);
    assert_eq!(f.update(Some(&sel), &pane_state(&["s2", "s1"], &["s1"])), None);
    let next = f.update(Some(&sel), &pane_state(&["s2", "s1"], &["s1", "s2"]));
    assert_eq!(
        next,
        Some(Selection {
            producer_id: "d:e".to_string(),
            session_id: "s2".to_string(),
        })
    );
    assert_eq!(f.update(next.as_ref(), &pane_state(&["s2", "s1"], &["s1", "s2"])), None);
    assert_eq!(
        f.update(next.as_ref(), &pane_state(&["s3", "s2", "s1"], &["s1", "s2", "s3"]))
            .map(|s| s.session_id),
        Some("s3".to_string())
    );

    let mut f2 = PaneFollower::new();
    let old = Selection {
        producer_id: "d:e".to_string(),
        session_id: "s1".to_string(),
    };
    assert_eq!(f2.update(Some(&old), &pane_state(&["s2", "s1"], &["s1", "s2"])), None);
    assert_eq!(f2.update(Some(&old), &pane_state(&["s3", "s2", "s1"], &["s1", "s2", "s3"])), None);

    let mut f3 = PaneFollower::new();
    let _ = f3.update(Some(&sel), &pane_state(&["s1"], &["s1"]));
    assert_eq!(
        f3.settle(Some(&sel), &pane_state(&["s2", "s1"], &["s1", "s2"])).map(|s| s.session_id),
        Some("s2".to_string())
    );
    let s2 = Selection {
        producer_id: "d:e".to_string(),
        session_id: "s2".to_string(),
    };
    assert_eq!(f3.settle(Some(&s2), &pane_state(&["s2", "s1"], &["s1", "s2"])), None);
}

#[test]
fn spawn_tracker_lifecycle_subagents_and_timeouts() {
    let producers = HashMap::from([("d:e".to_string(), producer())]);
    let mut t = SpawnTracker::new();
    t.start(
        "d:e".to_string(),
        "w1".to_string(),
        "ccc".to_string(),
        Some("c1".to_string()),
        0.0,
        &producers,
    );
    let mut cmds = HashMap::from([(
        "c1".to_string(),
        CmdState {
            state: CmdPhase::Pending,
            error: None,
            data: None,
            action: CmdAction::Spawn,
            at: 0.0,
        },
    )]);
    let key = spawn_key("d:e".to_string(), "w1".to_string());
    assert_eq!(t.status_for_key(&key, &cmds), Some(SpawnStatus::Sending));
    let r = t.tick(1000.0, &producers, &cmds);
    assert!(r.open.is_empty() && r.next_deadline == Some(SPAWN_HINT_MS));
    cmds.get_mut("c1").unwrap().state = CmdPhase::Ok;
    assert_eq!(t.status_for_key(&key, &cmds), Some(SpawnStatus::Starting));
    let r = t.tick(2000.0, &producers, &cmds);
    assert!(r.open.is_empty());

    let mut with_new = producers.clone();
    with_new
        .get_mut("d:e")
        .unwrap()
        .sessions
        .insert(0, sess_with("s9", |s| s.workspace_id = "w1".to_string()));
    let r = t.tick(3000.0, &with_new, &cmds);
    assert_eq!(
        r.open,
        vec![Selection {
            producer_id: "d:e".to_string(),
            session_id: "s9".to_string(),
        }]
    );
    assert!(t.spawns.is_empty());

    // Subagent or other workspace ignored
    let mut t2 = SpawnTracker::new();
    t2.start(
        "d:e".to_string(),
        "w1".to_string(),
        "ccc".to_string(),
        Some("c1".to_string()),
        0.0,
        &producers,
    );
    let mut p = producers.clone();
    p.get_mut("d:e")
        .unwrap()
        .sessions
        .insert(0, sess_with("s1/a", |s| s.parent_id = Some("s1".to_string())));
    p.get_mut("d:e")
        .unwrap()
        .sessions
        .insert(0, sess_with("x", |s| s.workspace_id = "w2".to_string()));
    let r = t2.tick(10.0, &p, &cmds);
    assert!(r.open.is_empty() && t2.spawns.len() == 1);

    // Timeout & error persistence
    let mut t3 = SpawnTracker::new();
    t3.start("d:e".to_string(), "w1".to_string(), "ccc".to_string(), Some("c1".to_string()), 0.0, &producers);
    t3.start("d:e".to_string(), "w2".to_string(), "old".to_string(), Some("c2".to_string()), 0.0, &producers);
    t3.start("d:e".to_string(), "w3".to_string(), "x".to_string(), None, 0.0, &producers);
    let cmds3 = HashMap::from([
        (
            "c1".to_string(),
            CmdState {
                state: CmdPhase::Ok,
                error: None,
                data: None,
                action: CmdAction::Spawn,
                at: 0.0,
            },
        ),
        (
            "c2".to_string(),
            CmdState {
                state: CmdPhase::Error,
                error: Some("unknown_launcher".to_string()),
                data: None,
                action: CmdAction::Spawn,
                at: 0.0,
            },
        ),
    ]);
    let _ = t3.tick(SPAWN_HINT_MS, &producers, &cmds3);
    assert!(!t3.spawns.contains_key(&spawn_key("d:e".to_string(), "w1".to_string())));
    assert_eq!(
        t3.status_for_key(&spawn_key("d:e".to_string(), "w2".to_string()), &cmds3),
        Some(SpawnStatus::Error {
            error: Some("unknown_launcher".to_string())
        })
    );
    assert_eq!(
        t3.status_for_key(&spawn_key("d:e".to_string(), "w3".to_string()), &cmds3),
        Some(SpawnStatus::Error {
            error: Some("not connected to the relay".to_string())
        })
    );
    t3.dismiss(&spawn_key("d:e".to_string(), "w2".to_string()));
    assert_eq!(t3.spawns.len(), 1);
}

#[test]
fn tracked_cmd_and_backlog_requests_and_session_alerts() {
    let mut s = view_reducer(ViewState::default(), ViewAction::Status { status: ConnStatus::Open });
    s = view_reducer(
        s,
        ViewAction::CmdSent {
            id: "c1".to_string(),
            action: CmdAction::ListDir,
            at: 0.0,
        },
    );
    let t = TrackedCmd {
        id: Some("c1".to_string()),
        action: CmdAction::ListDir,
        at: 0.0,
        opens: s.opens,
    };
    assert_eq!(t.phase(&s, 1000.0), TrackedCmdPhase::Pending);
    assert_eq!(
        t.phase(&s, TRACKED_CMD_WAIT_MS),
        TrackedCmdPhase::Error {
            error: Some("no answer from the window".to_string())
        }
    );
    let listing = DirListing {
        path: "/".to_string(),
        parent: None,
        home: "/h".to_string(),
        dirs: vec![],
        truncated: false,
    };
    let done = run_msgs(
        vec![ToViewer::CmdResult {
            id: "c1".to_string(),
            ok: true,
            error: None,
            data: Some(CmdData::Listing { listing: listing.clone() }),
        }],
        s.clone(),
    );
    assert_eq!(
        t.phase(&done, 1000.0),
        TrackedCmdPhase::Ok {
            data: Some(CmdData::Listing { listing })
        }
    );
    let failed = run_msgs(
        vec![ToViewer::CmdResult {
            id: "c1".to_string(),
            ok: false,
            error: Some("bad_folder".to_string()),
            data: None,
        }],
        s.clone(),
    );
    assert_eq!(
        tracked_cmd_error_text(t.phase(&failed, 1000.0)),
        Some(cmd_error_text(Some("bad_folder".to_string())))
    );
    let reopened = view_reducer(
        view_reducer(
            s.clone(),
            ViewAction::Status {
                status: ConnStatus::Reconnecting,
            },
        ),
        ViewAction::Status { status: ConnStatus::Open },
    );
    assert_eq!(
        t.phase(&reopened, 1000.0),
        TrackedCmdPhase::Error {
            error: Some("the connection dropped; try again".to_string())
        }
    );

    // BacklogRequests
    let mut r = BacklogRequests::new();
    let sel = Selection {
        producer_id: "d:e".to_string(),
        session_id: "s1".to_string(),
    };
    let mut s = run_msgs(vec![ToViewer::Snapshot { producers: vec![producer()] }], ViewState::default());
    assert!(!r.should_open(Some(&sel), &s));
    s = view_reducer(s, ViewAction::Status { status: ConnStatus::Open });
    assert!(r.should_open(Some(&sel), &s));
    assert!(!r.should_open(Some(&sel), &s));
    assert!(!r.should_open(
        Some(&Selection {
            producer_id: "d:e".to_string(),
            session_id: "nope".to_string(),
        }),
        &s
    ));
    s = run_msgs(
        vec![ToViewer::Backlog {
            producer_id: "d:e".to_string(),
            session_id: "s1".to_string(),
            items: vec![],
            append: false,
        }],
        s,
    );
    assert!(!r.should_open(Some(&sel), &s));
    s = run_msgs(vec![ToViewer::Snapshot { producers: vec![producer()] }], s);
    assert!(r.should_open(Some(&sel), &s));
    s = run_msgs(
        vec![
            ToViewer::Offline {
                producer_id: "d:e".to_string(),
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Hello { hello: hello() },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session { session: sess("s1") },
            },
        ],
        s,
    );
    assert!(r.should_open(Some(&sel), &s));

    // SessionAlert
    let working = sess("s1");
    let perm = sess_with("s1", |x| {
        x.state = "waiting".to_string();
        x.pending = Some(Pending::Permission {
            key: Some("k".to_string()),
            tool: "Bash".to_string(),
            summary: "rm -rf build".to_string(),
            options: None,
        });
    });
    let question = sess_with("s1", |x| {
        x.state = "waiting".to_string();
        x.pending = Some(Pending::Question {
            key: Some("q".to_string()),
            questions: vec![Question {
                question: "Which?".to_string(),
                header: None,
                multi: false,
                options: vec![],
            }],
        });
    });
    assert_eq!(
        session_alert(Some(working.clone()), perm.clone()),
        Some(SessionAlert::Permission {
            tool: "Bash".to_string(),
            summary: "rm -rf build".to_string(),
        })
    );
    assert_eq!(
        session_alert(Some(working.clone()), question.clone()),
        Some(SessionAlert::Question {
            question: "Which?".to_string(),
        })
    );
    assert_eq!(session_alert(Some(perm.clone()), perm.clone()), None);
    assert_eq!(
        session_alert(Some(perm.clone()), question),
        Some(SessionAlert::Question {
            question: "Which?".to_string(),
        })
    );
    let waiting = sess_with("s1", |x| x.state = "waiting".to_string());
    let done = sess_with("s1", |x| x.state = "done".to_string());
    let ready = sess_with("s1", |x| x.state = "ready".to_string());
    assert_eq!(session_alert(Some(working.clone()), waiting), Some(SessionAlert::Waiting));
    assert_eq!(session_alert(Some(working.clone()), done.clone()), Some(SessionAlert::Finished));
    assert_eq!(session_alert(Some(ready), done), None);
    assert_eq!(session_alert(None, perm.clone()), None);
    let mut sub = perm;
    sub.parent_id = Some("p".to_string());
    assert_eq!(session_alert(Some(working), sub), None);
}

#[test]
fn chat_rows_pending_signature_row_window_recent_and_sent_prompt() {
    let items = vec![
        Item {
            id: "u".to_string(),
            seq: 1.0,
            ts: None,
            kind: "user".to_string(),
            text: Some("hi".to_string()),
            tool: None,
            call_id: None,
            is_error: None,
            files: None,
        },
        Item {
            id: "c1".to_string(),
            seq: 2.0,
            ts: None,
            kind: "tool_call".to_string(),
            text: None,
            tool: Some(ItemTool {
                name: "Bash".to_string(),
                summary: "ls".to_string(),
                input_json: None,
            }),
            call_id: Some("x".to_string()),
            is_error: None,
            files: None,
        },
        Item {
            id: "c2".to_string(),
            seq: 3.0,
            ts: None,
            kind: "tool_call".to_string(),
            text: None,
            tool: Some(ItemTool {
                name: "Read".to_string(),
                summary: "a".to_string(),
                input_json: None,
            }),
            call_id: Some("y".to_string()),
            is_error: None,
            files: None,
        },
        Item {
            id: "r1".to_string(),
            seq: 4.0,
            ts: None,
            kind: "tool_result".to_string(),
            text: Some("ok".to_string()),
            tool: None,
            call_id: Some("x".to_string()),
            is_error: None,
            files: None,
        },
        Item {
            id: "r1b".to_string(),
            seq: 5.0,
            ts: None,
            kind: "tool_result".to_string(),
            text: Some("again".to_string()),
            tool: None,
            call_id: Some("x".to_string()),
            is_error: None,
            files: None,
        },
        Item {
            id: "r9".to_string(),
            seq: 6.0,
            ts: None,
            kind: "tool_result".to_string(),
            text: Some("orphan".to_string()),
            tool: None,
            call_id: Some("zzz".to_string()),
            is_error: None,
            files: None,
        },
        Item {
            id: "a".to_string(),
            seq: 7.0,
            ts: None,
            kind: "assistant".to_string(),
            text: Some("done".to_string()),
            tool: None,
            call_id: None,
            is_error: None,
            files: None,
        },
    ];
    let rows = chat_rows(items.clone());
    assert_eq!(rows.iter().map(ChatRow::id).collect::<Vec<_>>(), vec!["u", "c1", "c2", "r1b", "r9", "a"]);
    assert_eq!(
        rows[1],
        ChatRow::Tool {
            call: Some(items[1].clone()),
            result: Some(items[3].clone()),
        }
    );
    assert_eq!(
        rows[2],
        ChatRow::Tool {
            call: Some(items[2].clone()),
            result: None,
        }
    );
    assert_eq!(
        rows[3],
        ChatRow::Tool {
            call: None,
            result: Some(items[4].clone()),
        }
    );

    let grouped = grouped_chat_rows(items.clone());
    assert_eq!(grouped.iter().map(ChatRow::id).collect::<Vec<_>>(), vec!["u", "c1", "a"]);
    match &grouped[1] {
        ChatRow::ToolGroup { id, tools } => {
            assert_eq!(id, "c1");
            assert_eq!(tools.len(), 4);
            assert_eq!(tools[0], ToolEntry { id: "c1".into(), call: Some(items[1].clone()), result: Some(items[3].clone()) });
            assert_eq!(tools[1], ToolEntry { id: "c2".into(), call: Some(items[2].clone()), result: None });
        }
        other => panic!("expected ToolGroup, got {other:?}"),
    }
    let single = grouped_chat_rows(vec![items[0].clone(), items[1].clone(), items[3].clone(), items[6].clone()]);
    assert_eq!(single.len(), 3);
    assert!(matches!(single[1], ChatRow::Tool { .. }));

    let a = Pending::Permission {
        key: Some("k".to_string()),
        tool: "Bash".to_string(),
        summary: "ls".to_string(),
        options: None,
    };
    let b = Pending::Permission {
        key: Some("k2".to_string()),
        tool: "Bash".to_string(),
        summary: "ls".to_string(),
        options: None,
    };
    assert_eq!(pending_signature(Some(a.clone())), pending_signature(Some(a.clone())));
    assert_ne!(pending_signature(Some(a)), pending_signature(Some(b)));
    assert_eq!(pending_signature(None), "");

    // RowWindow basic paging
    let mk = |range: std::ops::Range<i32>| -> Vec<ChatRow> {
        range.map(|i| ChatRow::Message { item: item(i as f64) }).collect()
    };
    let mut w = RowWindow::default();
    let all = mk(0..100);
    assert_eq!(w.start(&all), 70);
    w.settle(&all);
    assert_eq!(w.show_earlier(&all).as_deref(), Some("i70"));
    assert_eq!(w.start(&all), 40);
    w.show_earlier(&all);
    w.show_earlier(&all);
    assert_eq!(w.start(&all), 0);
    assert!(!w.has_earlier(&all));
    assert_eq!(w.show_earlier(&all), None);

    // Recent sessions
    let pa = producer_with(|p| {
        p.sessions = vec![
            sess_with("s1", |s| {
                s.updated_at = 10.0;
                s.state = "done".to_string();
            }),
            sess_with("s2", |s| {
                s.updated_at = 30.0;
                s.state = "ready".to_string();
            }),
            sess_with("s3", |s| {
                s.updated_at = 40.0;
                s.parent_id = Some("s1".to_string());
            }),
            sess_with("s4", |s| {
                s.updated_at = 20.0;
                s.state = "ended".to_string();
                s.workspace_id = "gone".to_string();
            }),
        ];
    });
    let mut pb = producer_with(|p| {
        p.producer_id = "d:f".to_string();
        p.env_name = "Other".to_string();
        p.sessions = vec![sess_with("t1", |s| {
            s.updated_at = 15.0;
            s.state = "working".to_string();
        })];
    });
    pb.online = false;
    let map = HashMap::from([("d:e".to_string(), pa), ("d:f".to_string(), pb)]);
    let recent = recent_sessions(map.clone(), 15);
    assert_eq!(recent.iter().map(|r| r.session.id.as_str()).collect::<Vec<_>>(), vec!["s4", "t1", "s1"]);
    assert_eq!(recent[0].workspace_name, None);
    assert_eq!(recent[2].workspace_name.as_deref(), Some("W"));
    assert_eq!((recent[1].env_name.as_str(), recent[1].online), ("Other", false));
    assert_eq!(recent_sessions(map, 1).len(), 1);

    let ws_prod = producer_with(|p| {
        p.workspaces = vec![
            Workspace {
                id: "w-idle".to_string(),
                name: "Idle".to_string(),
                cwd: None,
                panes: vec![],
                ssh_panes: vec![],
                browser_panes: vec![],
                active: false,
            },
            Workspace {
                id: "w-browser".to_string(),
                name: "Web".to_string(),
                cwd: None,
                panes: vec![],
                ssh_panes: vec![],
                browser_panes: vec![BrowserPane {
                    id: "b1".to_string(),
                    title: "App".to_string(),
                    url: "http://localhost:3000".to_string(),
                    loading: false,
                    can_back: false,
                    can_forward: false,
                }],
                active: true,
            },
            Workspace {
                id: "w-hot".to_string(),
                name: "Hot".to_string(),
                cwd: None,
                panes: vec![],
                ssh_panes: vec![SshPane {
                    id: "s1".to_string(),
                    title: "prod".to_string(),
                    address: None,
                    connection_id: None,
                    state: "connected".to_string(),
                    error: None,
                    cols: None,
                    rows: None,
                }],
                browser_panes: vec![],
                active: false,
            },
        ];
        p.sessions = vec![sess_with("a2", |s| {
            s.workspace_id = "w-hot".to_string();
            s.updated_at = 500.0;
            s.state = "waiting".to_string();
        })];
    });
    let rws = recent_workspaces(HashMap::from([("d:e".to_string(), ws_prod)]), 20);
    assert_eq!(rws.iter().map(|w| w.workspace_id.as_str()).collect::<Vec<_>>(), vec!["w-hot", "w-browser"]);
    assert_eq!((rws[0].waiting, rws[0].ssh_count, rws[0].updated_at), (1, 1, Some(500.0)));
    assert_eq!((rws[1].browser_count, rws[1].active, rws[1].updated_at), (1, true, None));

    // SentPrompt
    let before = vec![item(1.0), item(2.0)];
    let sp = sent_prompt_new("go".to_string(), "c1".to_string(), before.clone());
    assert_eq!(sp.after_seq, 2.0);
    assert!(sent_prompt_shows(
        sp.clone(),
        before.clone(),
        Some(CmdState {
            state: CmdPhase::Ok,
            error: None,
            data: None,
            action: CmdAction::Prompt,
            at: 0.0,
        })
    ));
    let mut with_reply = before.clone();
    with_reply.push(item(3.0));
    assert!(sent_prompt_shows(sp.clone(), with_reply, None));
    let mut with_user = before.clone();
    let mut u = item(4.0);
    u.kind = "user".to_string();
    with_user.push(u);
    assert!(!sent_prompt_shows(sp.clone(), with_user, None));
    assert!(!sent_prompt_shows(
        sp,
        before,
        Some(CmdState {
            state: CmdPhase::Error,
            error: Some("offline".to_string()),
            data: None,
            action: CmdAction::Prompt,
            at: 0.0,
        })
    ));
    assert_eq!(sent_prompt_new("x".to_string(), "c".to_string(), vec![]).after_seq, -1.0);
}

#[test]
fn agent_launchers_and_command_settings() {
    let ls = vec![
        Launcher { cmd: "ccc".to_string(), agent: Some("claude".to_string()) },
        Launcher { cmd: "ggg".to_string(), agent: Some("antigravity".to_string()) },
        Launcher { cmd: "ппп".to_string(), agent: Some("antigravity".to_string()) },
        Launcher { cmd: "ссс".to_string(), agent: Some("claude".to_string()) },
        Launcher { cmd: "claude".to_string(), agent: Some("claude".to_string()) },
        Launcher { cmd: "agy".to_string(), agent: Some("antigravity".to_string()) },
        Launcher { cmd: "codex".to_string(), agent: Some("codex".to_string()) },
        Launcher { cmd: "mytool".to_string(), agent: None },
    ];
    assert_eq!(
        agent_launchers(ls.clone(), HashMap::new())
            .iter()
            .map(|l| l.cmd.as_str())
            .collect::<Vec<_>>(),
        vec!["claude", "agy", "codex", "mytool"]
    );
    assert_eq!(
        agent_launchers(
            ls.clone(),
            HashMap::from([
                ("claude".to_string(), "ccc".to_string()),
                ("antigravity".to_string(), "ппп".to_string()),
            ])
        )
        .iter()
        .map(|l| l.cmd.as_str())
        .collect::<Vec<_>>(),
        vec!["ccc", "ппп", "codex", "mytool"]
    );
    let r = agent_launchers(ls.clone(), HashMap::from([("claude".to_string(), "mytool".to_string())]));
    assert_eq!(r.iter().map(|l| l.cmd.as_str()).collect::<Vec<_>>(), vec!["mytool", "agy", "codex"]);
    assert_eq!(r[0].agent.as_deref(), Some("claude"));

    assert_eq!(
        clean_agent_commands(HashMap::from([
            ("claude".to_string(), " ccc ".to_string()),
            ("antigravity".to_string(), "agy".to_string()),
            ("codex".to_string(), "  ".to_string()),
        ])),
        HashMap::from([("claude".to_string(), "ccc".to_string())])
    );
    assert!(offers_command(ls.clone(), "claude".to_string(), "ccc".to_string()));
    assert!(offers_command(ls.clone(), "claude".to_string(), "mytool".to_string()));
    assert!(!offers_command(ls.clone(), "claude".to_string(), "ggg".to_string()));
    assert!(!offers_command(ls.clone(), "claude".to_string(), "nope".to_string()));
    assert_eq!(command_agents(vec![]), vec!["claude", "antigravity", "codex"]);
    let mut with_extra = ls;
    with_extra.push(Launcher {
        cmd: "oc".to_string(),
        agent: Some("opencode".to_string()),
    });
    assert_eq!(command_agents(with_extra), vec!["claude", "antigravity", "codex", "opencode"]);
}
