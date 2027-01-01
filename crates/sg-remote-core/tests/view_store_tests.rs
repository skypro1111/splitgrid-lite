mod common;

use std::collections::{HashMap, HashSet};

use common::{hello, item, item_with_id, producer, producer_with, run_msgs, sess, sess_with};
use sg_remote_core::chat_rows::{ChatRow, ROW_WINDOW_PAGE, RowWindow};
use sg_remote_core::flows::{BacklogRequests, Selection, SessionAlert};
use sg_remote_core::items::merge_items;
use sg_remote_core::protocol::{
    AgentTask, CmdAction, CmdData, DirListing, FwdMsg, Item, Launcher, Pane, Pending, PermissionOption, ProducerState, Resumable, SlashCommand,
    SshPane, ToViewer, Workspace, decode_to_viewer,
};
use sg_remote_core::push::{MuteSet, WorkspaceMute};
use sg_remote_core::view_cache::{
    CachedProducer, CachedSessionItems, VIEW_CACHE_KEEP_OFFLINE_MS, VIEW_CACHE_MAX_ITEMS, VIEW_CACHE_MAX_OPENED, VIEW_CACHE_MAX_SESSIONS,
    VIEW_CACHE_VERSION, ViewCache, save_debounce_changed, save_debounce_deadline, save_debounce_new, save_debounce_saved,
};
use sg_remote_core::view_store::{
    CmdPhase, CmdState, ConnStatus, SyncProgress, ViewAction, ViewState, ViewStore, build_tree, item_key, split_subs, view_alert, view_reducer,
};

fn bare(id: &str) -> ProducerState {
    producer_with(|p| {
        p.producer_id = id.to_string();
        p.workspaces = Vec::new();
        p.sessions = Vec::new();
        p.uploads = true;
    })
}

fn cached() -> ViewState {
    let p = producer_with(|p| {
        p.producer_id = "d:f".to_string();
        p.env_name = "Cached".to_string();
        p.commands = Some(HashMap::from([(
            "s1".to_string(),
            vec![SlashCommand {
                name: "compact".to_string(),
                description: None,
                source: "builtin".to_string(),
                args: None,
            }],
        )]));
    });
    let c = ViewCache {
        v: VIEW_CACHE_VERSION,
        origin: "o".to_string(),
        saved_at: 0.0,
        producers: vec![
            CachedProducer {
                state: producer(),
                last_online: 0.0,
            },
            CachedProducer {
                state: p,
                last_online: 0.0,
            },
        ],
        items: vec![CachedSessionItems {
            producer_id: "d:e".to_string(),
            session_id: "s1".to_string(),
            opened_at: 5.0,
            items: vec![item(1.0), item(2.0)],
        }],
    };
    view_reducer(ViewState::default(), ViewAction::Restore { cache: c })
}

#[test]
fn applies_item_deltas_only_on_top_of_a_loaded_backlog() {
    let k = item_key("d:e", "s1");
    let mut s = run_msgs(vec![ToViewer::Snapshot { producers: vec![producer()] }], ViewState::default());
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Items {
                session_id: "s1".to_string(),
                reset: false,
                items: vec![item(5.0)],
            },
        }],
        s,
    );
    assert!(!s.items.contains_key(&k));
    s = run_msgs(
        vec![
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![item(1.0), item(2.0)],
                append: false,
            },
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![item(3.0)],
                append: true,
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Items {
                    session_id: "s1".to_string(),
                    reset: false,
                    items: vec![item(4.0), item(2.0)],
                },
            },
        ],
        s,
    );
    assert_eq!(s.items[&k].iter().map(|i| i.seq).collect::<Vec<_>>(), vec![1.0, 2.0, 3.0, 4.0]);
    let before = s.resets;
    s = run_msgs(vec![ToViewer::Snapshot { producers: vec![producer()] }], s);
    assert!(!s.loaded.contains(&k));
    assert_eq!(s.items[&k].len(), 4);
    assert_eq!(s.resets, before + 1);
}

#[test]
fn a_reset_items_frame_replaces_and_loads() {
    let k = item_key("d:e", "s1");
    let mut s = run_msgs(
        vec![
            ToViewer::Snapshot { producers: vec![producer()] },
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![item(1.0), item(2.0)],
                append: false,
            },
        ],
        ViewState::default(),
    );
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Items {
                session_id: "s1".to_string(),
                reset: true,
                items: vec![item(7.0)],
            },
        }],
        s,
    );
    assert_eq!(s.items[&k].iter().map(|i| i.seq).collect::<Vec<_>>(), vec![7.0]);
    assert!(s.loaded.contains(&k));
}

#[test]
fn hello_after_offline_syncs_afresh_offline_greys_removed_drops() {
    let mut s = run_msgs(
        vec![
            ToViewer::Snapshot { producers: vec![producer()] },
            ToViewer::Offline {
                producer_id: "d:e".to_string(),
            },
        ],
        ViewState::default(),
    );
    assert!(!s.producers["d:e"].online);
    assert_eq!(s.producers["d:e"].sessions.len(), 2);
    let mut h = hello();
    h.control = false;
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Hello { hello: h },
        }],
        s,
    );
    let p = &s.producers["d:e"];
    assert!(p.online && !p.control && p.sessions.len() == 2 && p.workspaces.len() == 1);
    assert_eq!(s.syncing.get("d:e"), Some(&SyncProgress::default()));
    s = run_msgs(
        vec![
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Tree { workspaces: vec![] },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session { session: sess("s2") },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Synced,
            },
        ],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s2"]);
    assert!(s.producers["d:e"].workspaces.is_empty());
    assert!(!s.syncing.contains_key("d:e"));
    s = run_msgs(
        vec![ToViewer::Removed {
            producer_id: "d:e".to_string(),
        }],
        s,
    );
    assert!(!s.producers.contains_key("d:e"));
}

#[test]
fn fresh_hello_drops_loaded_backlogs_and_counts_reset() {
    let k = item_key("d:e", "s1");
    let mut s = run_msgs(
        vec![
            ToViewer::Snapshot { producers: vec![producer()] },
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![item(1.0)],
                append: false,
            },
        ],
        ViewState::default(),
    );
    let before = s.resets;
    s = run_msgs(
        vec![
            ToViewer::Offline {
                producer_id: "d:e".to_string(),
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Hello { hello: hello() },
            },
        ],
        s,
    );
    assert!(!s.loaded.contains(&k));
    assert_eq!(s.resets, before + 1);
    s = run_msgs(
        vec![
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![item(1.0)],
                append: false,
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Hello { hello: hello() },
            },
        ],
        s,
    );
    assert!(s.loaded.contains(&k));
}

#[test]
fn session_update_tasks_new_session_first_and_parent_gone() {
    let tasks = vec![AgentTask {
        id: "b1".to_string(),
        kind: "shell".to_string(),
        title: "npm run dev".to_string(),
        state: "running".to_string(),
        started_at: Some(5.0),
        ended_at: None,
        background: Some(true),
        session_id: None,
    }];
    let mut s = run_msgs(vec![ToViewer::Snapshot { producers: vec![producer()] }], ViewState::default());
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Session {
                session: sess_with("s1", |x| x.tasks = Some(tasks.clone())),
            },
        }],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.iter().find(|x| x.id == "s1").unwrap().tasks, Some(tasks));
    assert_eq!(s.producers["d:e"].sessions.iter().find(|x| x.id == "s2").unwrap().tasks, None);

    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Session { session: sess("s3") },
        }],
        s,
    );
    assert_eq!(
        s.producers["d:e"].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
        vec!["s3", "s1", "s2"]
    );

    let sessions = vec![
        sess("s1"),
        sess_with("s1/a", |x| {
            x.parent_id = Some("s1".to_string());
            x.task_id = Some("t1".to_string());
        }),
        sess("s2"),
    ];
    let mut s = run_msgs(
        vec![
            ToViewer::Snapshot {
                producers: vec![producer_with(|p| p.sessions = sessions)],
            },
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1/a".to_string(),
                items: vec![item(1.0)],
                append: false,
            },
        ],
        ViewState::default(),
    );
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Gone {
                session_id: "s1".to_string(),
            },
        }],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s2"]);
    assert!(!s.items.contains_key(&item_key("d:e", "s1/a")));
    assert!(!s.loaded.contains(&item_key("d:e", "s1/a")));
}

#[test]
fn cmd_results_pruning_and_status_opens() {
    let mut s = view_reducer(
        ViewState::default(),
        ViewAction::CmdSent {
            id: "c1".to_string(),
            action: CmdAction::Prompt,
            at: 0.0,
        },
    );
    s = run_msgs(
        vec![
            ToViewer::CmdResult {
                id: "c1".to_string(),
                ok: false,
                error: Some("control is off".to_string()),
                data: None,
            },
            ToViewer::CmdResult {
                id: "zz".to_string(),
                ok: true,
                error: None,
                data: None,
            },
        ],
        s,
    );
    assert_eq!(
        s.cmds.get("c1"),
        Some(&CmdState {
            state: CmdPhase::Error,
            error: Some("control is off".to_string()),
            data: None,
            action: CmdAction::Prompt,
            at: 0.0,
        })
    );
    assert!(!s.cmds.contains_key("zz"));

    // Status opens & loaded drop
    let mut s = view_reducer(ViewState::default(), ViewAction::Status { status: ConnStatus::Open });
    assert_eq!(s.opens, 1);
    s = run_msgs(
        vec![
            ToViewer::Snapshot { producers: vec![producer()] },
            ToViewer::Backlog {
                producer_id: "d:e".to_string(),
                session_id: "s1".to_string(),
                items: vec![],
                append: false,
            },
        ],
        s,
    );
    s = view_reducer(
        s,
        ViewAction::Status {
            status: ConnStatus::Reconnecting,
        },
    );
    assert!(s.loaded.is_empty());
    s = view_reducer(s, ViewAction::Status { status: ConnStatus::Open });
    assert_eq!(s.opens, 2);

    // Command data & pruning
    let mut s = view_reducer(
        ViewState::default(),
        ViewAction::CmdSent {
            id: "c1".to_string(),
            action: CmdAction::ListDir,
            at: 5.0,
        },
    );
    s = view_reducer(
        s,
        ViewAction::CmdSent {
            id: "c2".to_string(),
            action: CmdAction::WsCreate,
            at: 6.0,
        },
    );
    let listing = DirListing {
        path: "/h/u".to_string(),
        parent: Some("/h".to_string()),
        home: "/h/u".to_string(),
        dirs: vec!["a".to_string()],
        truncated: false,
    };
    s = run_msgs(
        vec![
            ToViewer::CmdResult {
                id: "c1".to_string(),
                ok: true,
                error: None,
                data: Some(CmdData::Listing { listing: listing.clone() }),
            },
            ToViewer::CmdResult {
                id: "c2".to_string(),
                ok: true,
                error: None,
                data: Some(CmdData::Workspace { id: "w9".to_string() }),
            },
        ],
        s,
    );
    assert_eq!(s.cmds["c1"].data, Some(CmdData::Listing { listing }));
    assert_eq!(s.cmds["c2"].data, Some(CmdData::Workspace { id: "w9".to_string() }));

    let mut s = view_reducer(
        ViewState::default(),
        ViewAction::CmdSent {
            id: "old".to_string(),
            action: CmdAction::Prompt,
            at: 0.0,
        },
    );
    s = view_reducer(
        s,
        ViewAction::CmdSent {
            id: "done".to_string(),
            action: CmdAction::Prompt,
            at: 0.0,
        },
    );
    s = run_msgs(
        vec![ToViewer::CmdResult {
            id: "done".to_string(),
            ok: true,
            error: None,
            data: None,
        }],
        s,
    );
    s = view_reducer(
        s,
        ViewAction::CmdSent {
            id: "new".to_string(),
            action: CmdAction::Prompt,
            at: 11.0 * 60_000.0,
        },
    );
    let keys: HashSet<&str> = s.cmds.keys().map(String::as_str).collect();
    assert_eq!(keys, HashSet::from(["old", "new"]));
}

#[test]
fn tree_grouping_subagents_stability_empty_workspaces_and_other() {
    let other = producer_with(|p| {
        p.producer_id = "d:e2".to_string();
        p.env_id = "e2".to_string();
        p.env_name = "Second".to_string();
        p.online = false;
        p.workspaces = vec![];
        p.sessions = vec![sess_with("x", |s| {
            s.pane_id = "gone".to_string();
            s.state = "waiting".to_string();
        })];
    });
    let devs = build_tree(HashMap::from([("d:e2".to_string(), other), ("d:e".to_string(), producer())]));
    assert_eq!(devs.len(), 1);
    let dev = &devs[0];
    assert_eq!(dev.waiting, 2);
    assert_eq!(
        dev.envs.iter().map(|e| e.producer.env_name.as_str()).collect::<Vec<_>>(),
        vec!["Env", "Second"]
    );
    let pane = &dev.envs[0].workspaces[0].panes[0];
    assert_eq!(pane.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["s2", "s1"]);
    assert_eq!(pane.waiting, 1);
    assert_eq!(dev.envs[1].workspaces[0].name, "Other");
    assert!(dev.online);

    // Subagent nesting
    let sessions = vec![
        sess_with("s1/b", |s| {
            s.parent_id = Some("s1".to_string());
            s.task_id = Some("tb".to_string());
            s.started_at = 9.0;
            s.state = "done".to_string();
        }),
        sess_with("s1/a", |s| {
            s.parent_id = Some("s1".to_string());
            s.task_id = Some("ta".to_string());
            s.started_at = 5.0;
            s.state = "working".to_string();
        }),
        sess_with("s1/c", |s| {
            s.parent_id = Some("s1".to_string());
            s.task_id = Some("tc".to_string());
            s.started_at = 7.0;
            s.state = "working".to_string();
        }),
        sess_with("s1", |s| s.started_at = 1.0),
        sess_with("s2", |s| {
            s.started_at = 2.0;
            s.state = "waiting".to_string();
        }),
        sess_with("x/a", |s| {
            s.parent_id = Some("x".to_string());
            s.task_id = Some("tx".to_string());
            s.started_at = 3.0;
            s.pane_id = "p1".to_string();
        }),
    ];
    let dev = &build_tree(HashMap::from([("d:e".to_string(), producer_with(|p| p.sessions = sessions))]))[0];
    let env = &dev.envs[0];
    let pane = &env.workspaces[0].panes[0];
    assert_eq!(pane.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["x/a", "s2", "s1"]);
    assert_eq!(
        pane.subs["s1"].iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["s1/c", "s1/a", "s1/b"]
    );
    assert!(!pane.subs.contains_key("s2"));
    assert_eq!(env.session_count, 3);
    let split = split_subs(pane.subs["s1"].clone(), None);
    assert_eq!(split.running.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["s1/c", "s1/a"]);
    assert_eq!(split.finished.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["s1/b"]);
    assert!(
        split_subs(
            pane.subs["s1"].clone(),
            Some(sess_with("s1", |s| s.state = "ended".to_string()))
        )
        .running
        .is_empty()
    );

    // Equal start times preserve input order
    let equal_sessions: Vec<Session> = (1..=6)
        .map(|n| sess_with(&format!("s{n}"), |s| s.pane_id = "gone".to_string()))
        .collect();
    let pane = &build_tree(HashMap::from([(
        "d:e".to_string(),
        producer_with(|p| {
            p.workspaces = vec![];
            p.sessions = equal_sessions;
        }),
    )]))[0]
        .envs[0]
        .workspaces[0]
        .panes[0];
    assert_eq!(
        pane.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        vec!["s1", "s2", "s3", "s4", "s5", "s6"]
    );

    // Empty workspaces, cwd, active, Other group
    let p = producer_with(|p| {
        p.workspaces = vec![
            Workspace {
                id: "w1".to_string(),
                name: "W".to_string(),
                cwd: Some("/src/w".to_string()),
                panes: vec![Pane {
                    id: "p1".to_string(),
                    title: "P".to_string(),
                    session_ids: vec!["s1".to_string()],
                }],
                ssh_panes: vec![],
                browser_panes: vec![],
                active: true,
            },
            Workspace {
                id: "w2".to_string(),
                name: "Empty".to_string(),
                cwd: None,
                panes: vec![],
                ssh_panes: vec![],
                browser_panes: vec![],
                active: false,
            },
        ];
        p.sessions = vec![sess("s1"), sess_with("x", |s| s.pane_id = "gone".to_string())];
    });
    let ws = &build_tree(HashMap::from([("d:e".to_string(), p)]))[0].envs[0].workspaces;
    assert_eq!(ws.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), vec!["W", "Empty", "Other"]);
    assert_eq!(ws.iter().map(|w| w.real).collect::<Vec<_>>(), vec![true, true, false]);
    assert_eq!(ws.iter().map(|w| w.active).collect::<Vec<_>>(), vec![true, false, false]);
    assert_eq!(ws[0].cwd.as_deref(), Some("/src/w"));
}

use sg_remote_core::protocol::Session;

#[test]
fn merge_items_upserts_orders_stably_and_caps() {
    let a = vec![item(1.0), item(3.0)];
    let mut replaced = item(3.0);
    replaced.text = Some("new".to_string());
    let out = merge_items(a, vec![item(2.0), replaced, item_with_id(2.0, "dup-seq")], 10);
    assert_eq!(out.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["i1", "i2", "dup-seq", "i3"]);
    assert_eq!(out.last().unwrap().text.as_deref(), Some("new"));
    let capped = merge_items(vec![], (1..=10).map(|n| item(n as f64)).collect(), 3);
    assert_eq!(capped.iter().map(|i| i.seq).collect::<Vec<_>>(), vec![8.0, 9.0, 10.0]);
}

#[test]
fn stateless_sync_restore_alerts_open_and_version_check() {
    let s = cached();
    assert_eq!(s.producers.len(), 2);
    assert!(s.producers.values().all(|p| !p.online));
    assert!(s.loaded.is_empty());
    assert!(s.syncing.is_empty());

    let mut s = run_msgs(vec![ToViewer::Snapshot { producers: vec![bare("d:e")] }], s);
    let p = &s.producers["d:e"];
    assert!(p.online && p.uploads);
    assert_eq!(p.sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s1", "s2"]);
    assert!(!s.producers["d:f"].online);
    let ws = p.workspaces.clone();
    s = run_msgs(
        vec![
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Tree { workspaces: ws },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session {
                    session: sess_with("s2", |x| x.state = "done".to_string()),
                },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session { session: sess("s9") },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Synced,
            },
        ],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s9", "s2"]);
    assert!(!s.items.contains_key(&item_key("d:e", "s1")));
    assert!(s.syncing.is_empty());

    // Second synced without tree prunes
    let mut s = run_msgs(vec![ToViewer::Snapshot { producers: vec![bare("d:e")] }], cached());
    s = run_msgs(
        vec![
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session { session: sess("s2") },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Synced,
            },
        ],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.len(), 2);
    s = run_msgs(
        vec![
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Session { session: sess("s2") },
            },
            ToViewer::Fwd {
                producer_id: "d:e".to_string(),
                msg: FwdMsg::Synced,
            },
        ],
        s,
    );
    assert_eq!(s.producers["d:e"].sessions.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["s2"]);

    // Alert suppression during sync
    let mut s = run_msgs(
        vec![
            ToViewer::Snapshot { producers: vec![producer()] },
            ToViewer::Offline {
                producer_id: "d:e".to_string(),
            },
            ToViewer::Snapshot { producers: vec![bare("d:e")] },
        ],
        ViewState::default(),
    );
    let done = ToViewer::Fwd {
        producer_id: "d:e".to_string(),
        msg: FwdMsg::Session {
            session: sess_with("s1", |x| x.state = "done".to_string()),
        },
    };
    assert_eq!(view_alert(s.clone(), done.clone()), None);
    s = run_msgs(vec![done], s);
    let waiting = ToViewer::Fwd {
        producer_id: "d:e".to_string(),
        msg: FwdMsg::Session {
            session: sess_with("s1", |x| x.state = "waiting".to_string()),
        },
    };
    assert_eq!(view_alert(s.clone(), waiting.clone()).unwrap().alert, SessionAlert::Waiting);

    // BacklogRequests never opens offline
    let mut reqs = BacklogRequests::new();
    let sel = Selection {
        producer_id: "d:e".to_string(),
        session_id: "s1".to_string(),
    };
    let mut s = view_reducer(cached(), ViewAction::Status { status: ConnStatus::Open });
    assert!(!reqs.should_open(Some(&sel), &s));
    s = run_msgs(vec![ToViewer::Snapshot { producers: vec![] }], s);
    assert!(!reqs.should_open(Some(&sel), &s));
    s = run_msgs(
        vec![ToViewer::Fwd {
            producer_id: "d:e".to_string(),
            msg: FwdMsg::Hello { hello: hello() },
        }],
        s,
    );
    assert!(reqs.should_open(Some(&sel), &s));
    assert!(!reqs.should_open(Some(&sel), &s));

    // Protocol version outdated check
    let snap_text = r#"{"t":"snapshot","producers":[
      {"producerId":"d1:v1","deviceId":"d1","deviceName":"Old Mac","envId":"v1","envName":"Main","online":true,"control":true,"v":1,"workspaces":[],"sessions":[]},
      {"producerId":"d1:v2","deviceId":"d1","deviceName":"New Mac","envId":"v2","envName":"Main","online":true,"control":true,"v":2,"workspaces":[],"sessions":[]},
      {"producerId":"d1:nil","deviceId":"d1","deviceName":"Legacy Relay","envId":"nil","envName":"Main","online":true,"control":true,"workspaces":[],"sessions":[]}
    ]}"#;
    let snap = decode_to_viewer(snap_text.to_string()).unwrap();
    let mut st = view_reducer(ViewState::default(), ViewAction::Msg { msg: snap });
    assert!(st.producers["d1:v1"].is_outdated());
    assert!(!st.producers["d1:v2"].is_outdated());
    assert!(!st.producers["d1:nil"].is_outdated());
    st = view_reducer(
        st,
        ViewAction::Msg {
            msg: ToViewer::Offline {
                producer_id: "d1:v1".to_string(),
            },
        },
    );
    assert!(!st.producers["d1:v1"].is_outdated());
}

#[test]
fn view_cache_limits_roundtrip_expiry_and_debounce() {
    let now = 10.0 * 24.0 * 3600.0 * 1000.0;
    let mut s = run_msgs(
        vec![ToViewer::Snapshot {
            producers: vec![producer_with(|p| {
                p.launchers = Some(vec![Launcher {
                    cmd: "claude".to_string(),
                    agent: Some("claude".to_string()),
                }]);
                p.files = true;
                p.commands = Some(HashMap::from([(
                    "s1".to_string(),
                    vec![SlashCommand {
                        name: "compact".to_string(),
                        description: Some("Compact".to_string()),
                        source: "builtin".to_string(),
                        args: Some("[x]".to_string()),
                    }],
                )]));
                p.resumable = Some(HashMap::from([(
                    "s1".to_string(),
                    vec![Resumable {
                        id: "r1".to_string(),
                        title: "Old".to_string(),
                        updated_at: 3.0,
                        prompts: Some(2),
                    }],
                )]));
                p.workspaces[0].active = true;
                p.workspaces[0].cwd = Some("/w".to_string());
                p.sessions[1].pending = Some(Pending::Permission {
                    key: Some("k".to_string()),
                    tool: "Bash".to_string(),
                    summary: "ls".to_string(),
                    options: Some(vec![PermissionOption {
                        n: 1,
                        label: "Yes".to_string(),
                    }]),
                });
            })],
        }],
        ViewState::default(),
    );
    s.producers.insert(
        "d:old".to_string(),
        producer_with(|p| {
            p.producer_id = "d:old".to_string();
            p.online = false;
        }),
    );
    s.producers.insert(
        "d:off".to_string(),
        producer_with(|p| {
            p.producer_id = "d:off".to_string();
            p.online = false;
        }),
    );
    s.items.insert(item_key("d:e", "s1"), (0..400).map(|i| item(i as f64)).collect());
    s.items.insert(item_key("d:e", "s2"), vec![item(1.0)]);
    s.items.insert(item_key("d:e", "gone"), vec![item(1.0)]);
    s.items.insert(item_key("d:old", "s1"), vec![item(1.0)]);
    s.items.insert(item_key("d:off", "s1"), vec![item(1.0)]);
    s.status = ConnStatus::Open;

    let opened = HashMap::from([
        (item_key("d:e", "s1"), 9.0),
        (item_key("d:e", "s2"), 8.0),
        (item_key("d:e", "gone"), 7.0),
        (item_key("d:old", "s1"), 6.0),
        (item_key("d:e", "none"), 5.0),
    ]);
    let last_online = HashMap::from([("d:old".to_string(), 0.0), ("d:off".to_string(), now - 3_600_000.0)]);
    let c = ViewCache::make(&s, "o".to_string(), &last_online, &opened, now);
    assert_eq!(
        c.producers.iter().map(|p| p.state.producer_id.as_str()).collect::<Vec<_>>(),
        vec!["d:e", "d:off"]
    );
    assert_eq!(c.items.iter().map(|i| i.session_id.as_str()).collect::<Vec<_>>(), vec!["s1", "s2"]);
    assert_eq!(c.items[0].items.len(), VIEW_CACHE_MAX_ITEMS);
    assert_eq!(c.items[0].items.last().unwrap().seq, 399.0);

    let full = c.encode(8 * 1024 * 1024).unwrap();
    let back = ViewCache::decode(&full, "o", now).unwrap();
    assert_eq!(back, c);
    assert!(ViewCache::decode(&full, "other", now).is_none());
    let later = ViewCache::decode(&full, "o", now - 3_600_000.0 + VIEW_CACHE_KEEP_OFFLINE_MS + 1.0).unwrap();
    assert_eq!(later.producers.iter().map(|p| p.state.producer_id.as_str()).collect::<Vec<_>>(), vec!["d:e"]);

    // Size limit drops oldest opened session's items first
    let c2 = ViewCache::make(
        &s,
        "o".to_string(),
        &HashMap::new(),
        &HashMap::from([(item_key("d:e", "s1"), 1.0), (item_key("d:e", "s2"), 2.0)]),
        now,
    );
    let full2 = c2.encode(8 * 1024 * 1024).unwrap();
    let small = c2.encode(full2.len() - 1).unwrap();
    let decoded_small = ViewCache::decode(&small, "o", now).unwrap();
    assert_eq!(decoded_small.items.iter().map(|i| i.session_id.as_str()).collect::<Vec<_>>(), vec!["s2"]);
    assert!(c2.encode(100).is_none());

    // At most 20 sessions
    let mut s20 = ViewState::default();
    let mut p20 = producer();
    p20.sessions = (0..30).map(|i| sess(&format!("x{i}"))).collect();
    s20.producers.insert("d:e".to_string(), p20);
    let mut op20 = HashMap::new();
    for i in 0..30 {
        s20.items.insert(item_key("d:e", &format!("x{i}")), vec![item(1.0)]);
        op20.insert(item_key("d:e", &format!("x{i}")), i as f64);
    }
    let c20 = ViewCache::make(&s20, "o".to_string(), &HashMap::new(), &op20, now);
    assert_eq!(c20.items.len(), VIEW_CACHE_MAX_SESSIONS);
    assert_eq!(c20.items[0].session_id, "x29");
    assert_eq!(c20.items.last().unwrap().session_id, "x10");

    // note_opened caps at 60
    let mut o = HashMap::new();
    for i in 0..(VIEW_CACHE_MAX_OPENED + 5) {
        ViewCache::note_opened(&mut o, format!("k{i}"), i as f64);
    }
    assert_eq!(o.len(), VIEW_CACHE_MAX_OPENED);
    assert!(!o.contains_key("k0"));
    assert!(o.contains_key(&format!("k{}", VIEW_CACHE_MAX_OPENED + 4)));

    // SaveDebounce
    let mut d = save_debounce_new(5.0, 60.0);
    assert_eq!(save_debounce_deadline(d.clone()), None);
    d = save_debounce_changed(d, 100.0);
    assert_eq!(save_debounce_deadline(d.clone()), Some(105.0));
    d = save_debounce_changed(d, 103.0);
    assert_eq!(save_debounce_deadline(d.clone()), Some(108.0));
    for t in 104..=170 {
        d = save_debounce_changed(d, t as f64);
    }
    assert_eq!(save_debounce_deadline(d.clone()), Some(160.0));
    d = save_debounce_saved(d);
    assert_eq!(save_debounce_deadline(d.clone()), None);
}

#[test]
fn row_window_loaded_and_paging() {
    let rows = |range: std::ops::Range<i32>| -> Vec<ChatRow> {
        range
            .map(|i| ChatRow::Message {
                item: Item {
                    id: format!("r{i}"),
                    seq: i as f64,
                    ts: None,
                    kind: "assistant".to_string(),
                    text: Some("t".to_string()),
                    tool: None,
                    call_id: None,
                    is_error: None,
                    files: None,
                },
            })
            .collect()
    };
    let mut w = RowWindow::default();
    w.settle(&rows(0..100));
    assert_eq!(w.first_id.as_deref(), Some("r70"));
    let fresh = rows(50..300);
    assert_eq!(w.start(&fresh), 20);
    w.settle_loaded(&fresh);
    assert_eq!(w.start(&fresh), fresh.len() - ROW_WINDOW_PAGE as usize);

    let mut w2 = RowWindow::default();
    let c = rows(0..100);
    w2.settle(&c);
    assert_eq!(w2.show_earlier(&c).as_deref(), Some("r70"));
    assert_eq!(w2.first_id.as_deref(), Some("r40"));
    w2.settle_loaded(&rows(10..150));
    assert_eq!(w2.first_id.as_deref(), Some("r40"));
}

#[test]
fn view_store_object_end_to_end() {
    let store = ViewStore::new();
    store.set_status(ConnStatus::Open);
    assert_eq!(store.status(), ConnStatus::Open);

    let snap = producer_with(|p| {
        p.v = Some(1);
        p.workspaces[0].ssh_panes = vec![SshPane {
            id: "ssh-1".to_string(),
            title: "prod".to_string(),
            address: Some("root@prod".to_string()),
            connection_id: Some("conn-1".to_string()),
            state: "connected".to_string(),
            error: None,
            cols: Some(80),
            rows: Some(24),
        }];
    });
    let res = store.apply_message(ToViewer::Snapshot { producers: vec![snap] });
    assert!(res.decoded);
    assert_eq!(store.outdated_producers().len(), 1);
    assert_eq!(store.waiting_count(), 1);
    assert_eq!(store.ssh_panes("d:e".to_string()).len(), 1);

    // SSH active tracking + termData frame
    store.mark_ssh_open("d:e".to_string(), "ssh-1".to_string(), Some(80), Some(24));
    let td = store.apply_frame(r#"{"t":"termData","producerId":"d:e","paneId":"ssh-1","reset":true,"cols":100,"rows":32,"data":"aGk="}"#.to_string());
    assert!(td.decoded);
    assert_eq!(td.term_data.unwrap().data, b"hi");
    assert_eq!(store.active_ssh_panes()[0].cols, Some(100));
    store.mark_ssh_closed("d:e".to_string(), "ssh-1".to_string());
    assert!(store.active_ssh_panes().is_empty());

    // Mute suppresses should_notify while preserving alert
    store.set_session_muted("d:e".to_string(), "s1".to_string(), true);
    let done = store.apply_message(ToViewer::Fwd {
        producer_id: "d:e".to_string(),
        msg: FwdMsg::Session {
            session: sess_with("s1", |s| s.state = "done".to_string()),
        },
    });
    assert_eq!(done.alert.unwrap().alert, SessionAlert::Finished);
    assert!(!done.should_notify);

    // Export and restore into a fresh store
    store.note_session_opened("d:e".to_string(), "s1".to_string(), 1000.0);
    store.apply_message(ToViewer::Backlog {
        producer_id: "d:e".to_string(),
        session_id: "s1".to_string(),
        items: vec![item(1.0), item(2.0)],
        append: false,
    });
    let bytes = store.export_cache("origin-1".to_string(), 2000.0).unwrap();
    let store2 = ViewStore::new();
    assert!(store2.restore_cache(bytes, "origin-1".to_string(), 2000.0));
    assert_eq!(store2.items("d:e".to_string(), "s1".to_string()).len(), 2);
    assert_eq!(store2.chat_rows("d:e".to_string(), "s1".to_string()).len(), 2);
    assert!(!store2.producer("d:e".to_string()).unwrap().online);
}

#[test]
fn view_store_live_mutes_frame_sync_and_mute_all_suppression() {
    let store = ViewStore::new();
    store.set_status(ConnStatus::Open);
    store.apply_message(ToViewer::Snapshot { producers: vec![producer()] });

    // Receive a live `t: "mutes"` frame with `all: true`.
    let mutes_res = store.apply_frame(
        r#"{"t":"mutes","all":true,"workspaces":[{"producerId":"d:e","workspaceId":"w9"}],"sessions":[]}"#.to_string(),
    );
    assert!(mutes_res.decoded);
    assert!(mutes_res.alert.is_none());
    assert!(!mutes_res.should_notify);
    let expected = MuteSet {
        all: true,
        workspaces: vec![WorkspaceMute {
            producer_id: "d:e".to_string(),
            workspace_id: "w9".to_string(),
        }],
        sessions: vec![],
    };
    assert_eq!(mutes_res.mutes_updated, Some(expected.clone()));
    assert_eq!(store.mutes(), expected);
    assert!(store.is_session_muted("d:e".to_string(), "s1".to_string()));
    assert!(store.is_session_muted("other".to_string(), "unknown".to_string()));

    // With `mutes.all == true`, an alert on an unmuted session/workspace still sets `should_notify == false`.
    let done = store.apply_message(ToViewer::Fwd {
        producer_id: "d:e".to_string(),
        msg: FwdMsg::Session {
            session: sess_with("s1", |s| s.state = "done".to_string()),
        },
    });
    assert!(done.mutes_updated.is_none());
    assert_eq!(done.alert.unwrap().alert, SessionAlert::Finished);
    assert!(!done.should_notify);

    // Clearing `all` via another live `t: "mutes"` frame re-enables `should_notify`.
    let unmute_res = store.apply_frame(r#"{"t":"mutes","all":false,"workspaces":[],"sessions":[]}"#.to_string());
    assert!(unmute_res.decoded);
    assert_eq!(unmute_res.mutes_updated, Some(MuteSet::default()));
    assert!(!store.is_session_muted("d:e".to_string(), "s1".to_string()));

    let waiting = store.apply_message(ToViewer::Fwd {
        producer_id: "d:e".to_string(),
        msg: FwdMsg::Session {
            session: sess_with("s1", |s| s.state = "waiting".to_string()),
        },
    });
    assert_eq!(waiting.alert.unwrap().alert, SessionAlert::Waiting);
    assert!(waiting.should_notify);
}
