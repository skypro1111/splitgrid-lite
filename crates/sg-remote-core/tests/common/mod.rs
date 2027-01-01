#![allow(dead_code)]

use sg_remote_core::protocol::{Hello, Item, Pane, ProducerState, Session, ToViewer, Workspace};
use sg_remote_core::view_store::{ViewAction, ViewState, view_reducer};

pub fn sess(id: &str) -> Session {
    Session {
        id: id.to_string(),
        pane_id: "p1".to_string(),
        workspace_id: "w1".to_string(),
        agent: "claude".to_string(),
        cwd: None,
        title: None,
        state: "working".to_string(),
        detail: None,
        model: None,
        started_at: 1.0,
        updated_at: 1.0,
        pending: None,
        tasks: None,
        parent_id: None,
        task_id: None,
        watched: None,
    }
}

pub fn sess_with<F: FnOnce(&mut Session)>(id: &str, f: F) -> Session {
    let mut s = sess(id);
    f(&mut s);
    s
}

pub fn item(seq: f64) -> Item {
    item_with_id(seq, &format!("i{}", seq as i64))
}

pub fn item_with_id(seq: f64, id: &str) -> Item {
    Item {
        id: id.to_string(),
        seq,
        ts: None,
        kind: "assistant".to_string(),
        text: Some(format!("m{}", seq as i64)),
        tool: None,
        call_id: None,
        is_error: None,
        files: None,
    }
}

pub fn producer() -> ProducerState {
    ProducerState {
        producer_id: "d:e".to_string(),
        device_id: "d".to_string(),
        device_name: "Mac".to_string(),
        env_id: "e".to_string(),
        env_name: "Env".to_string(),
        online: true,
        control: true,
        workspaces: vec![Workspace {
            id: "w1".to_string(),
            name: "W".to_string(),
            cwd: None,
            panes: vec![Pane {
                id: "p1".to_string(),
                title: "P".to_string(),
                session_ids: vec!["s2".to_string(), "s1".to_string()],
            }],
            ssh_panes: Vec::new(),
            browser_panes: Vec::new(),
            active: false,
        }],
        sessions: vec![
            sess_with("s1", |s| s.started_at = 1.0),
            sess_with("s2", |s| {
                s.started_at = 2.0;
                s.state = "waiting".to_string();
            }),
        ],
        launchers: None,
        ssh_connections: None,
        commands: None,
        resumable: None,
        files: false,
        uploads: false,
        ssh: false,
        browser: false,
        v: None,
    }
}

pub fn producer_with<F: FnOnce(&mut ProducerState)>(f: F) -> ProducerState {
    let mut p = producer();
    f(&mut p);
    p
}

pub fn hello() -> Hello {
    Hello {
        producer_id: "d:e".to_string(),
        device_id: "d".to_string(),
        device_name: "Mac".to_string(),
        env_id: "e".to_string(),
        env_name: "Env".to_string(),
        control: true,
        launchers: None,
        ssh_connections: None,
        files: false,
        uploads: false,
        ssh: false,
        browser: false,
        v: None,
    }
}

pub fn run_msgs(msgs: Vec<ToViewer>, init: ViewState) -> ViewState {
    msgs.into_iter()
        .fold(init, |state, msg| view_reducer(state, ViewAction::Msg { msg }))
}
