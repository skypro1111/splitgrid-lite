mod common;

use serde_json::Value;
use sg_remote_core::json_util::pretty_json;
use sg_remote_core::protocol::{
    Answer, BrowserAction, BrowserFrame, BrowserPane, CmdBody, CmdData, DirListing, FwdMsg, Launcher, Pending, PermissionOption,
    PushPlatform, Question, QuestionOption, Session, SlashCommand, ToViewer, ViewerMsg, decode_to_viewer, encode_viewer_msg,
    viewer_msg_command,
};
use sg_remote_core::push::{
    MuteSet, NativePushInfo, PushRoute, SessionMute, WorkspaceMute, apns_environment, decode_push_answer, device_token_hex,
    encode_push_device_register, encode_push_device_unregister, encode_push_mute, encode_push_mute_all, mute_set_decode, mute_set_encode,
    mute_set_set_all, push_url,
};
use sg_remote_core::relay::relay_target;
use sg_remote_core::slash::{filter_models, model_choices, model_matches, model_query, with_model};

fn encode_obj(m: ViewerMsg) -> serde_json::Map<String, Value> {
    let raw = encode_viewer_msg(m);
    serde_json::from_str::<Value>(&raw).unwrap().as_object().unwrap().clone()
}

#[test]
fn decodes_a_snapshot() {
    let json = r#"{"t":"snapshot","producers":[{"producerId":"d:e","deviceId":"d","deviceName":"Mac","envId":"e","envName":"Env",
      "online":true,"control":true,"launchers":[{"cmd":"ccc","agent":"claude"}],
      "workspaces":[{"id":"w1","name":"W","cwd":"/src","active":true,"panes":[{"id":"p1","title":"P","sessionIds":["s1"]}]}],
      "sessions":[{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":2.5,
        "pending":{"kind":"permission","key":"k1","tool":"Bash","summary":"Bash: ls","options":[{"n":1,"label":"Yes"},{"n":2,"label":"No"}]},
        "tasks":[{"id":"t1","kind":"subagent","title":"x","state":"running","startedAt":5}],"extra":{"ignored":true}}],
      "commands":{"s1":[{"name":"compact","source":"builtin","args":"[instructions]"}]},
      "resumable":{"s1":[{"id":"r1","title":"Earlier","updatedAt":3,"prompts":2}]}}]}"#;
    let Some(ToViewer::Snapshot { producers }) = decode_to_viewer(json.to_string()) else {
        panic!("not a snapshot");
    };
    let p = &producers[0];
    assert_eq!(
        p.launchers,
        Some(vec![Launcher {
            cmd: "ccc".to_string(),
            agent: Some("claude".to_string()),
        }])
    );
    assert!(p.workspaces[0].active && p.workspaces[0].cwd.as_deref() == Some("/src"));
    let s = &p.sessions[0];
    assert_eq!(s.updated_at, 2.5);
    assert_eq!(
        s.pending,
        Some(Pending::Permission {
            key: Some("k1".to_string()),
            tool: "Bash".to_string(),
            summary: "Bash: ls".to_string(),
            options: Some(vec![
                PermissionOption {
                    n: 1,
                    label: "Yes".to_string()
                },
                PermissionOption {
                    n: 2,
                    label: "No".to_string()
                },
            ]),
        })
    );
    assert_eq!(s.tasks.as_ref().unwrap()[0].started_at, Some(5.0));
    assert_eq!(p.commands.as_ref().unwrap()["s1"][0].args.as_deref(), Some("[instructions]"));
    assert_eq!(p.resumable.as_ref().unwrap()["s1"][0].prompts, Some(2));
}

#[test]
fn a_bad_session_is_dropped_not_the_snapshot() {
    let json = r#"{"t":"snapshot","producers":[{"producerId":"d:e","deviceId":"d","deviceName":"Mac","envId":"e","envName":"Env","online":true,"control":true,
      "workspaces":[{"id":"w1","name":"W","panes":[]},{"name":"no id"}],
      "sessions":[{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"working","startedAt":1,"updatedAt":1,"pending":null},
                  {"id":"s2"}]},
      {"nope":1}]}"#;
    let Some(ToViewer::Snapshot { producers }) = decode_to_viewer(json.to_string()) else {
        panic!("not a snapshot");
    };
    assert_eq!(producers.len(), 1);
    assert_eq!(producers[0].sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec!["s1"]);
    assert_eq!(producers[0].workspaces.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), vec!["w1"]);
}

#[test]
fn catch_fields_read_as_none_when_malformed() {
    let s = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"x","state":"brand-new",
      "startedAt":1,"updatedAt":1,"pending":{"kind":"permission","tool":"T","summary":"S","options":[{"n":12,"label":"bad"}]},
      "tasks":[{"id":"t1"}]}}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Session { session },
        ..
    }) = decode_to_viewer(s.to_string())
    else {
        panic!("not a session");
    };
    assert_eq!(session.state, "brand-new");
    assert_eq!(session.tasks, None);
    assert_eq!(
        session.pending,
        Some(Pending::Permission {
            key: None,
            tool: "T".to_string(),
            summary: "S".to_string(),
            options: None,
        })
    );

    let tree = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"tree","workspaces":[{"id":"w","name":"n","panes":[],"active":"yes"}]}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Tree { workspaces },
        ..
    }) = decode_to_viewer(tree.to_string())
    else {
        panic!("not a tree");
    };
    assert!(!workspaces[0].active);

    let hello = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"hello","v":1,"producerId":"d:e","deviceId":"d","deviceName":"M","envId":"e","envName":"E","control":true,"launchers":"bad"}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Hello { hello: h },
        ..
    }) = decode_to_viewer(hello.to_string())
    else {
        panic!("not a hello");
    };
    assert!(h.launchers.is_none() && h.control);

    let cmds = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"commands","sessionId":"s1","commands":[{"name":"a","source":"user"},{"name":""}],"resumable":[{"id":"x"}]}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Commands { commands, resumable, .. },
        ..
    }) = decode_to_viewer(cmds.to_string())
    else {
        panic!("not commands");
    };
    assert_eq!(commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["a"]);
    assert_eq!(resumable, None);

    let result = r#"{"t":"cmdResult","id":"c1","ok":true,"data":{"weird":1}}"#;
    assert_eq!(
        decode_to_viewer(result.to_string()),
        Some(ToViewer::CmdResult {
            id: "c1".to_string(),
            ok: true,
            error: None,
            data: None,
        })
    );
}

#[test]
fn an_unknown_pending_kind_reads_as_no_pending() {
    let s = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":1,"pending":{"kind":"telepathy"}}}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Session { session },
        ..
    }) = decode_to_viewer(s.to_string())
    else {
        panic!("not a session");
    };
    assert_eq!(session.pending, None);
}

#[test]
fn unknown_frames_are_ignored() {
    assert_eq!(decode_to_viewer(r#"{"t":"future","x":1}"#.to_string()), None);
    assert_eq!(decode_to_viewer(r#"{"t":"fwd","producerId":"d:e","msg":{"t":"future"}}"#.to_string()), None);
    assert_eq!(decode_to_viewer("not json".to_string()), None);
    assert_eq!(decode_to_viewer("[1,2]".to_string()), None);
}

#[test]
fn decodes_items_listings_and_questions() {
    let items = r#"{"t":"backlog","producerId":"d:e","sessionId":"s1","append":true,"items":[
      {"id":"a","seq":1,"kind":"tool_call","callId":"c","tool":{"name":"Bash","summary":"ls","input":{"command":"ls","n":[1,2.5,null,true]}}},
      {"id":"b","seq":2,"kind":"tool_result","callId":"c","isError":true,"text":"boom"},{"seq":3}]}"#;
    let Some(ToViewer::Backlog { items: list, append, .. }) = decode_to_viewer(items.to_string()) else {
        panic!("not a backlog");
    };
    assert!(append);
    assert_eq!(list.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
    let raw_input = list[0].tool.as_ref().unwrap().input_json.clone().unwrap();
    assert_eq!(
        pretty_json(raw_input),
        "{\n  \"command\": \"ls\",\n  \"n\": [\n    1,\n    2.5,\n    null,\n    true\n  ]\n}"
    );

    let listing = r#"{"t":"cmdResult","id":"c1","ok":true,"data":{"path":"/h/u","home":"/h/u","dirs":["a","b"],"truncated":true}}"#;
    assert_eq!(
        decode_to_viewer(listing.to_string()),
        Some(ToViewer::CmdResult {
            id: "c1".to_string(),
            ok: true,
            error: None,
            data: Some(CmdData::Listing {
                listing: DirListing {
                    path: "/h/u".to_string(),
                    parent: None,
                    home: "/h/u".to_string(),
                    dirs: vec!["a".to_string(), "b".to_string()],
                    truncated: true,
                },
            }),
        })
    );

    let created = r#"{"t":"cmdResult","id":"c2","ok":true,"data":{"workspaceId":"w9"}}"#;
    assert_eq!(
        decode_to_viewer(created.to_string()),
        Some(ToViewer::CmdResult {
            id: "c2".to_string(),
            ok: true,
            error: None,
            data: Some(CmdData::Workspace { id: "w9".to_string() }),
        })
    );

    let q = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"session","session":{"id":"s1","paneId":"p1","workspaceId":"w1","agent":"claude","state":"waiting","startedAt":1,"updatedAt":1,"pending":{"kind":"question","key":"k","questions":[{"question":"Which?","header":"H","multi":true,"options":[{"label":"A","description":"d"},{"label":"B"}]}]}}}}"#;
    let Some(ToViewer::Fwd {
        msg: FwdMsg::Session { session },
        ..
    }) = decode_to_viewer(q.to_string())
    else {
        panic!("not a session");
    };
    assert_eq!(
        session.pending,
        Some(Pending::Question {
            key: Some("k".to_string()),
            questions: vec![Question {
                question: "Which?".to_string(),
                header: Some("H".to_string()),
                multi: true,
                options: vec![
                    QuestionOption {
                        label: "A".to_string(),
                        description: Some("d".to_string()),
                    },
                    QuestionOption {
                        label: "B".to_string(),
                        description: None,
                    },
                ],
            }],
        })
    );
}

#[test]
fn offline_removed_and_control() {
    assert_eq!(
        decode_to_viewer(r#"{"t":"offline","producerId":"p"}"#.to_string()),
        Some(ToViewer::Offline {
            producer_id: "p".to_string()
        })
    );
    assert_eq!(
        decode_to_viewer(r#"{"t":"removed","producerId":"p"}"#.to_string()),
        Some(ToViewer::Removed {
            producer_id: "p".to_string()
        })
    );
    assert_eq!(
        decode_to_viewer(r#"{"t":"fwd","producerId":"p","msg":{"t":"control","control":false}}"#.to_string()),
        Some(ToViewer::Fwd {
            producer_id: "p".to_string(),
            msg: FwdMsg::Control { control: false },
        })
    );
    assert_eq!(
        decode_to_viewer(r#"{"t":"fwd","producerId":"p","msg":{"t":"gone","sessionId":"s"}}"#.to_string()),
        Some(ToViewer::Fwd {
            producer_id: "p".to_string(),
            msg: FwdMsg::Gone {
                session_id: "s".to_string()
            },
        })
    );
}

#[test]
fn encodes_open_and_commands() {
    assert_eq!(
        encode_viewer_msg(ViewerMsg::Open {
            producer_id: "p".to_string(),
            session_id: "s".to_string(),
        }),
        r#"{"producerId":"p","sessionId":"s","t":"open"}"#
    );
    let prompt = encode_obj(viewer_msg_command(
        "c1".to_string(),
        "p".to_string(),
        Some("s".to_string()),
        CmdBody::Prompt {
            text: "hi /there".to_string(),
        },
    ));
    assert_eq!(prompt["t"], "cmd");
    assert_eq!(prompt["action"], "prompt");
    assert_eq!(prompt["text"], "hi /there");
    assert_eq!(prompt["sessionId"], "s");

    let answer = encode_obj(viewer_msg_command(
        "c2".to_string(),
        "p".to_string(),
        Some("s".to_string()),
        CmdBody::Answer {
            key: "k".to_string(),
            answers: vec![
                Answer {
                    picks: vec![1, 2],
                    other: None,
                },
                Answer {
                    picks: vec![],
                    other: Some("x".to_string()),
                },
            ],
        },
    ));
    let answers = answer["answers"].as_array().unwrap();
    assert_eq!(answers.len(), 2);
    assert!(answers[0].get("other").is_none());
    assert_eq!(answers[1]["other"], "x");
    assert_eq!(answer["key"], "k");
}

#[test]
fn window_commands_go_with_an_empty_session_id() {
    let spawn = encode_obj(viewer_msg_command(
        "c".to_string(),
        "p".to_string(),
        Some("s".to_string()),
        CmdBody::Spawn {
            workspace_id: "w".to_string(),
            launcher: "ccc".to_string(),
        },
    ));
    assert_eq!(spawn["sessionId"], "");
    assert_eq!(spawn["workspaceId"], "w");
    assert_eq!(spawn["launcher"], "ccc");

    let close = encode_obj(viewer_msg_command(
        "c".to_string(),
        "p".to_string(),
        Some("s".to_string()),
        CmdBody::Close { pane_id: "p1".to_string() },
    ));
    assert_eq!(close["sessionId"], "");
    assert_eq!(close["paneId"], "p1");

    let create = encode_obj(viewer_msg_command(
        "c".to_string(),
        "p".to_string(),
        None,
        CmdBody::WsCreate {
            name: None,
            cwd: Some("~/src".to_string()),
        },
    ));
    assert!(create.get("name").is_none());
    assert_eq!(create["cwd"], "~/src");
    assert_eq!(create["action"], "wsCreate");

    let list = encode_obj(viewer_msg_command("c".to_string(), "p".to_string(), None, CmdBody::ListDir { path: None }));
    assert!(list.get("path").is_none());
    assert_eq!(list["action"], "listDir");

    let perm = encode_obj(viewer_msg_command(
        "c".to_string(),
        "p".to_string(),
        Some("s".to_string()),
        CmdBody::Permission {
            key: "k".to_string(),
            option: 2,
        },
    ));
    assert_eq!(perm["option"], 2);
}

#[test]
fn ssh_frames_encode_and_decode() {
    let open = encode_obj(ViewerMsg::TermOpen {
        producer_id: "p".to_string(),
        pane_id: "c-1".to_string(),
        cols: Some(48),
        rows: Some(30),
    });
    assert_eq!(open["t"], "termOpen");
    assert_eq!(open["paneId"], "c-1");
    assert_eq!(open["cols"], 48);
    assert_eq!(open["rows"], 30);

    let close = encode_obj(ViewerMsg::TermClose {
        producer_id: "p".to_string(),
        pane_id: "c-1".to_string(),
    });
    assert_eq!(close["t"], "termClose");
    assert_eq!(close["paneId"], "c-1");

    let input = encode_obj(ViewerMsg::TermInput {
        producer_id: "p".to_string(),
        pane_id: "c-1".to_string(),
        data: b"ls\n".to_vec(),
    });
    assert_eq!(input["t"], "termInput");
    assert_eq!(input["data"], "bHMK");

    let resize = encode_obj(ViewerMsg::TermResize {
        producer_id: "p".to_string(),
        pane_id: "c-1".to_string(),
        cols: 0,
        rows: 0,
    });
    assert_eq!(resize["t"], "termResize");
    assert_eq!(resize["cols"], 0);
    assert_eq!(resize["rows"], 0);

    let spawn_ssh = encode_obj(viewer_msg_command(
        "s1".to_string(),
        "p".to_string(),
        None,
        CmdBody::SpawnSsh {
            workspace_id: "w1".to_string(),
            connection_id: "conn-1".to_string(),
        },
    ));
    assert_eq!(spawn_ssh["action"], "spawnSsh");
    assert_eq!(spawn_ssh["connectionId"], "conn-1");
    assert_eq!(spawn_ssh["sessionId"], "");

    let recon = encode_obj(viewer_msg_command(
        "s2".to_string(),
        "p".to_string(),
        None,
        CmdBody::SshReconnect {
            pane_id: "c-1".to_string(),
        },
    ));
    assert_eq!(recon["action"], "sshReconnect");
    assert_eq!(recon["paneId"], "c-1");

    let data_frame = r#"{"t":"termData","producerId":"d:e","paneId":"c-1","reset":true,"cols":80,"rows":24,"data":"aGVsbG8="}"#;
    assert_eq!(
        decode_to_viewer(data_frame.to_string()),
        Some(ToViewer::TermData {
            producer_id: "d:e".to_string(),
            pane_id: "c-1".to_string(),
            data: b"hello".to_vec(),
            reset: true,
            cols: Some(80),
            rows: Some(24),
        })
    );

    let spawned = r#"{"t":"cmdResult","id":"s1","ok":true,"data":{"paneId":"c-new"}}"#;
    assert_eq!(
        decode_to_viewer(spawned.to_string()),
        Some(ToViewer::CmdResult {
            id: "s1".to_string(),
            ok: true,
            error: None,
            data: Some(CmdData::Pane { id: "c-new".to_string() }),
        })
    );
}

#[test]
fn push_register_apns_and_fcm() {
    assert_eq!(
        encode_viewer_msg(ViewerMsg::PushRegister {
            token: "fcm-tok-123".to_string(),
            platform: PushPlatform::Fcm,
            env: None,
        }),
        r#"{"platform":"fcm","t":"pushRegister","token":"fcm-tok-123"}"#
    );
    assert_eq!(
        encode_viewer_msg(ViewerMsg::PushRegister {
            token: "deadbeef".to_string(),
            platform: PushPlatform::Apns,
            env: Some("production".to_string()),
        }),
        r#"{"env":"production","platform":"apns","t":"pushRegister","token":"deadbeef"}"#
    );
    assert_eq!(
        encode_push_device_register("fcm-tok".to_string(), PushPlatform::Fcm, None),
        r#"{"platform":"fcm","token":"fcm-tok"}"#
    );
    assert_eq!(
        encode_push_device_register("ab12".to_string(), PushPlatform::Apns, Some("sandbox".to_string())),
        r#"{"env":"sandbox","platform":"apns","token":"ab12"}"#
    );
    assert_eq!(
        encode_push_device_unregister("fcm-tok".to_string(), PushPlatform::Fcm),
        r#"{"platform":"fcm","token":"fcm-tok"}"#
    );
    assert_eq!(
        encode_push_mute("workspace".to_string(), "d:e".to_string(), "w1".to_string(), true),
        r#"{"id":"w1","kind":"workspace","muted":true,"producerId":"d:e"}"#
    );
    assert_eq!(encode_push_mute_all(true), r#"{"kind":"all","muted":true}"#);
    assert_eq!(encode_push_mute_all(false), r#"{"kind":"all","muted":false}"#);
}

#[test]
fn push_urls_answers_tokens_and_mutes() {
    let prod = relay_target("https://stream.splitgrid.dev".to_string(), false).unwrap();
    assert_eq!(push_url(prod.clone(), false, false, false).as_deref(), Some("https://stream.splitgrid.dev/api/push"));
    assert_eq!(
        push_url(prod.clone(), true, false, false).as_deref(),
        Some("https://stream.splitgrid.dev/api/push/test")
    );
    assert_eq!(
        push_url(prod.clone(), false, true, false).as_deref(),
        Some("https://stream.splitgrid.dev/api/push/device")
    );
    assert_eq!(
        push_url(prod, false, false, true).as_deref(),
        Some("https://stream.splitgrid.dev/api/push/mute")
    );
    let dev = relay_target("http://localhost:3217".to_string(), true).unwrap();
    assert_eq!(push_url(dev, false, false, false).as_deref(), Some("http://localhost:3217/api/push"));

    let a = decode_push_answer(r#"{"native":{"available":true,"devices":1},"route":"native"}"#.to_string()).unwrap();
    assert_eq!(a.native, Some(NativePushInfo { available: true, devices: 1 }));
    assert_eq!(a.route, Some(PushRoute::Native));
    assert!(a.relay_pushes);

    let none = decode_push_answer(r#"{"native":{"available":false,"devices":0},"route":null}"#.to_string()).unwrap();
    assert_eq!(none.route, None);
    assert!(!none.relay_pushes);

    let future = decode_push_answer(r#"{"route":"pigeon","native":{"available":true,"devices":0}}"#.to_string()).unwrap();
    assert_eq!(future.route, None);
    assert!(future.native.unwrap().available);

    let old = decode_push_answer(r#"{"bark":{"keyHint":"…x","encrypted":false},"route":"bark","native":{"available":false,"devices":0}}"#.to_string()).unwrap();
    assert!(!old.relay_pushes);

    let bad = decode_push_answer(r#"{"error":"Pushes are not set up"}"#.to_string()).unwrap();
    assert_eq!(bad.error.as_deref(), Some("Pushes are not set up"));
    assert!(!bad.relay_pushes);

    assert_eq!(device_token_hex(vec![0x00, 0xab, 0x0f, 0xff]), "00ab0fff");

    let profile = |env: &str| {
        format!(
            "0\u{82}junk<?xml version=\"1.0\"?><plist><dict><key>Entitlements</key><dict><key>aps-environment</key>\n\t<string>{env}</string></dict></dict></plist>junk"
        )
        .into_bytes()
    };
    assert_eq!(apns_environment(Some(profile("development"))), "sandbox");
    assert_eq!(apns_environment(Some(profile("production"))), "production");
    assert_eq!(apns_environment(None), "production");
    assert_eq!(apns_environment(Some(b"<plist><dict></dict></plist>".to_vec())), "production");

    assert_eq!(encode_viewer_msg(ViewerMsg::Focus { active: true }), r#"{"active":true,"t":"focus"}"#);

    let m = decode_push_answer(
        r#"{"route":"native","mutes":{"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[{"producerId":"d:e","sessionId":"s9"}]}}"#
            .to_string(),
    )
    .unwrap()
    .mutes
    .unwrap();
    assert!(m.is_muted("d:e", &common::sess_with("s1", |s| s.workspace_id = "w1".to_string())));
    assert!(m.is_muted("d:e", &common::sess_with("s9", |s| s.workspace_id = "w2".to_string())));
    assert!(m.is_muted(
        "d:e",
        &common::sess_with("s9/a1", |s| {
            s.workspace_id = "w2".to_string();
            s.parent_id = Some("s9".to_string());
        })
    ));
    assert!(!m.is_muted("d:e", &common::sess_with("s1", |s| s.workspace_id = "w2".to_string())));
    assert!(!m.is_muted("x:y", &common::sess_with("s9", |s| s.workspace_id = "w1".to_string())));
    assert_eq!(decode_push_answer(r#"{"route":null}"#.to_string()).unwrap().mutes, None);

    let mut ms = MuteSet::default();
    ms.set_workspace("d:e".to_string(), "w1".to_string(), true);
    ms.set_session("d:e".to_string(), "s1".to_string(), true);
    ms.set_session("d:e".to_string(), "s1".to_string(), false);
    assert!(!ms.all && ms.workspace_muted("d:e", "w1") && !ms.session_muted("d:e", "s1"));
    assert_eq!(mute_set_decode(mute_set_encode(ms.clone())), Some(ms.clone()));

    // Legacy cached JSON without `all` defaults to `all: false`.
    let legacy = mute_set_decode(r#"{"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[]}"#.to_string()).unwrap();
    assert_eq!(legacy, ms);
    assert!(!legacy.all);

    // `all: true` mutes every session regardless of producer/workspace and round-trips through JSON + decode_push_answer.
    let ms_all = mute_set_set_all(ms.clone(), true);
    assert!(ms_all.all);
    assert!(ms_all.is_muted("x:y", &common::sess_with("any", |s| s.workspace_id = "other".to_string())));
    assert_eq!(mute_set_decode(mute_set_encode(ms_all.clone())), Some(ms_all.clone()));
    let ans_all = decode_push_answer(
        r#"{"ok":true,"mutes":{"all":true,"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[]}}"#.to_string(),
    )
    .unwrap();
    assert_eq!(ans_all.ok, Some(true));
    assert_eq!(ans_all.mutes, Some(ms_all));

    // WebSocket `ToViewer::Mutes` frame decoding (both with and without `all`).
    let mutes_frame = r#"{"t":"mutes","all":true,"workspaces":[{"producerId":"d:e","workspaceId":"w1"}],"sessions":[{"producerId":"d:e","sessionId":"s9"}]}"#;
    assert_eq!(
        decode_to_viewer(mutes_frame.to_string()),
        Some(ToViewer::Mutes {
            mutes: MuteSet {
                all: true,
                workspaces: vec![WorkspaceMute {
                    producer_id: "d:e".to_string(),
                    workspace_id: "w1".to_string(),
                }],
                sessions: vec![SessionMute {
                    producer_id: "d:e".to_string(),
                    session_id: "s9".to_string(),
                }],
            },
        })
    );
    let mutes_legacy = r#"{"t":"mutes","workspaces":[],"sessions":[]}"#;
    assert_eq!(
        decode_to_viewer(mutes_legacy.to_string()),
        Some(ToViewer::Mutes {
            mutes: MuteSet::default(),
        })
    );
}

#[test]
fn model_slash_helpers_and_session_model_field() {
    let cmd = |name: &str, args: Option<&str>| SlashCommand {
        name: name.to_string(),
        description: None,
        source: "builtin".to_string(),
        args: args.map(ToOwned::to_owned),
    };
    assert_eq!(model_choices(Some(cmd("model", Some("[opus|sonnet]")))), vec!["opus", "sonnet"]);
    assert_eq!(model_choices(Some(cmd("model", Some("[model]")))), vec!["model"]);
    assert_eq!(
        model_choices(Some(cmd("model", Some("<name here>")))),
        vec!["default", "opus", "fable", "sonnet", "haiku"]
    );
    assert_eq!(model_choices(None), vec!["default", "opus", "fable", "sonnet", "haiku"]);

    let list = vec![cmd("clear", None), cmd("resume", None)];
    assert_eq!(
        with_model(list.clone(), "claude".to_string())
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["clear", "model", "resume"]
    );
    assert_eq!(
        with_model(list, "antigravity".to_string())
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        vec!["clear", "resume"]
    );
    assert!(with_model(vec![], "claude".to_string()).is_empty());
    let own = vec![cmd("model", Some("[opus]"))];
    assert_eq!(with_model(own.clone(), "claude".to_string()), own);

    assert_eq!(model_query("/model".to_string()), None);
    assert_eq!(model_query("/model ".to_string()), Some(String::new()));
    assert_eq!(model_query("/model  so ".to_string()), Some("so".to_string()));
    assert_eq!(model_query("/models".to_string()), None);
    assert_eq!(
        filter_models(vec!["default".to_string(), "opus".to_string(), "sonnet".to_string()], "S".to_string()),
        vec!["sonnet"]
    );
    assert_eq!(
        filter_models(vec!["default".to_string(), "opus".to_string()], String::new()),
        vec!["default", "opus"]
    );
    assert!(model_matches("opus".to_string(), Some("Opus 5.5".to_string())));
    assert!(!model_matches("sonnet".to_string(), Some("Opus 5.5".to_string())));
    assert!(!model_matches("default".to_string(), Some("Default".to_string())));
    assert!(!model_matches("opus".to_string(), None));

    let s: Session = serde_json::from_str(
        r#"{"id":"s","paneId":"p","workspaceId":"w","agent":"claude","state":"done","startedAt":1,"updatedAt":1,"pending":null,"model":"Opus 5.5"}"#,
    )
    .unwrap();
    assert_eq!(s.model.as_deref(), Some("Opus 5.5"));
}

#[test]
fn browser_frames_encode_and_decode() {
    let open = encode_obj(ViewerMsg::BrowserOpen {
        producer_id: "p".to_string(),
        pane_id: "b-1".to_string(),
        max_width: Some(960),
    });
    assert_eq!(open["t"], "browserOpen");
    assert_eq!(open["paneId"], "b-1");
    assert_eq!(open["maxWidth"], 960);

    let close = encode_obj(ViewerMsg::BrowserClose {
        producer_id: "p".to_string(),
        pane_id: "b-1".to_string(),
    });
    assert_eq!(close["t"], "browserClose");
    assert_eq!(close["paneId"], "b-1");

    let click = encode_obj(ViewerMsg::BrowserAction {
        producer_id: "p".to_string(),
        pane_id: "b-1".to_string(),
        action: BrowserAction::Click { x: 0.25, y: 0.75 },
    });
    assert_eq!(click["t"], "browserAction");
    assert_eq!(click["action"]["kind"], "click");
    assert_eq!(click["action"]["x"], 0.25);

    let nav = encode_obj(ViewerMsg::BrowserAction {
        producer_id: "p".to_string(),
        pane_id: "b-1".to_string(),
        action: BrowserAction::Navigate {
            url: "https://example.com".to_string(),
        },
    });
    assert_eq!(nav["action"]["kind"], "navigate");
    assert_eq!(nav["action"]["url"], "https://example.com");

    let frame_json = r#"{"t":"browserFrame","producerId":"d:e","paneId":"b-1","url":"https://example.com","title":"Example","loading":false,"canBack":true,"canForward":false,"viewportWidth":1200,"viewportHeight":800,"imageWidth":960,"imageHeight":640,"mime":"image/jpeg","data":"aGVsbG8="}"#;
    assert_eq!(
        decode_to_viewer(frame_json.to_string()),
        Some(ToViewer::BrowserFrame {
            frame: BrowserFrame {
                producer_id: "d:e".to_string(),
                pane_id: "b-1".to_string(),
                url: "https://example.com".to_string(),
                title: "Example".to_string(),
                loading: false,
                can_back: true,
                can_forward: false,
                viewport_width: Some(1200.0),
                viewport_height: Some(800.0),
                image_width: 960,
                image_height: 640,
                mime: "image/jpeg".to_string(),
                data: b"hello".to_vec(),
            }
        })
    );

    let tree_json = r#"{"t":"fwd","producerId":"d:e","msg":{"t":"tree","workspaces":[{"id":"w1","name":"Main","panes":[],"browserPanes":[{"id":"b-1","title":"Docs","url":"http://localhost:3000","loading":true,"canBack":true}]}]}}"#;
    let Some(ToViewer::Fwd {
        producer_id,
        msg: FwdMsg::Tree { workspaces },
    }) = decode_to_viewer(tree_json.to_string())
    else {
        panic!("expected tree with browserPanes");
    };
    assert_eq!(producer_id, "d:e");
    assert_eq!(
        workspaces[0].browser_panes,
        vec![BrowserPane {
            id: "b-1".to_string(),
            title: "Docs".to_string(),
            url: "http://localhost:3000".to_string(),
            loading: true,
            can_back: true,
            can_forward: false,
        }]
    );
}
