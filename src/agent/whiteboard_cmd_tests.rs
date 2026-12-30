use std::path::Path;

use gpui_whiteboard::Scene;
use serde_json::{Value as Json, json};

use super::{Cmd, Source, add_env, edit, enabled, parse};
use crate::agent::AgentConfig;
use crate::whiteboard::ops::Flow;

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| s.to_string()).collect()
}

fn cmd(args: &[&str]) -> Cmd {
    parse(&argv(args)).unwrap().cmd
}

fn error(args: &[&str]) -> String {
    parse(&argv(args)).unwrap_err()["error"].as_str().unwrap().to_owned()
}

#[test]
fn commands_parse() {
    assert_eq!(cmd(&["help"]), Cmd::Help);
    assert_eq!(cmd(&["LIST"]), Cmd::List);
    assert_eq!(cmd(&["open"]), Cmd::Open { new: false });
    assert_eq!(cmd(&["open", "--new"]), Cmd::Open { new: true });
    assert_eq!(cmd(&["get"]), Cmd::Get(vec![]));
    assert_eq!(cmd(&["get", "3", "#4", "5,6"]), Cmd::Get(vec![3, 4, 5, 6]));
    assert_eq!(cmd(&["add", r#"{"kind":"rect"}"#]), Cmd::Add(Source::Inline(r#"{"kind":"rect"}"#.into())));
    assert_eq!(cmd(&["add", "--file", "d.json"]), Cmd::Add(Source::File("d.json".into())));
    assert_eq!(cmd(&["update", "--file=u.json"]), Cmd::Update(Source::File("u.json".into())));
    assert_eq!(cmd(&["delete", "1", "2"]), Cmd::Delete(vec![1, 2]));
    assert_eq!(cmd(&["clear"]), Cmd::Clear);
    assert_eq!(cmd(&["layout"]), Cmd::Layout(Flow::Down));
    assert_eq!(cmd(&["layout", "LR"]), Cmd::Layout(Flow::Right));
    assert_eq!(cmd(&["fit"]), Cmd::Fit);
    assert_eq!(cmd(&["export", "out/board.png", "--scale", "3"]), Cmd::Export { path: "out/board.png".into(), scale: 3. });
    assert_eq!(cmd(&["export", "b.SVG"]), Cmd::Export { path: "b.SVG".into(), scale: 2. });
    assert_eq!(cmd(&["screenshot"]), Cmd::Screenshot { path: None, scale: 2. });
    assert_eq!(cmd(&["screenshot", "s.png", "--scale=1"]), Cmd::Screenshot { path: Some("s.png".into()), scale: 1. });
    assert_eq!(cmd(&["undo"]), Cmd::Undo);
}

#[test]
fn targeting_and_zone_flags_come_out_of_the_args() {
    let p = parse(&argv(&["add", "--board", "c-9", "--fit", "--zone", "ui", "--split", "down", r#"[{"kind":"rect"}]"#])).unwrap();
    assert_eq!(p.board.as_deref(), Some("c-9"));
    assert!(p.fit);
    assert_eq!(p.zone.zone.as_deref(), Some("ui"));
    assert_eq!(p.zone.split.as_deref(), Some("down"));
    assert_eq!(p.cmd, Cmd::Add(Source::Inline(r#"[{"kind":"rect"}]"#.into())));
    // JSON split over several words by the shell is joined back.
    assert_eq!(cmd(&["add", r#"{"kind":"text","#, r#""text":"a b"}"#]), Cmd::Add(Source::Inline(r#"{"kind":"text", "text":"a b"}"#.into())));
}

#[test]
fn bad_calls_say_what_is_wrong() {
    assert_eq!(parse(&[]).unwrap_err()["error"], "empty_command");
    assert_eq!(error(&["paint"]), "unknown_command");
    assert_eq!(error(&["add"]), "missing_json");
    assert_eq!(error(&["delete"]), "missing_id");
    assert_eq!(error(&["delete", "x"]), "bad_id");
    assert_eq!(error(&["layout", "sideways"]), "bad_direction");
    assert_eq!(error(&["export", "board.jpg"]), "bad_path");
    assert_eq!(error(&["export", "b.png", "--scale", "99"]), "bad_scale");
    assert_eq!(error(&["get", "--board"]), "usage");
}

fn run(cmd_args: &[&str], scene: &Scene) -> Result<(Scene, Json), Json> {
    let p = parse(&argv(cmd_args)).unwrap();
    edit(&p.cmd, scene, Path::new("/nonexistent-board-dir"), None, (1000., 800.), p.fit)
}

#[test]
fn edits_apply_to_a_copy_of_the_board() {
    let empty = Scene::default();
    let (scene, data) = run(&["add", r#"[{"kind":"rect","ref":"a","text":"A"},{"kind":"rect","ref":"b","text":"B"},{"kind":"arrow","from":"a","to":"b"}]"#], &empty).unwrap();
    assert!(empty.elements.is_empty(), "the original is untouched");
    assert_eq!(data, json!({"added": [0, 1, 2], "refs": {"a": 0, "b": 1}}));
    assert_eq!(scene.elements.len(), 3);

    let (scene, data) = run(&["update", r#"{"id":1,"text":"B2","color":"green"}"#], &scene).unwrap();
    assert_eq!(data, json!({"updated": [1]}));
    assert_eq!(scene.elements[1].label.as_deref(), Some("B2"));

    let (laid, data) = run(&["layout", "right", "--fit"], &scene).unwrap();
    assert!(data["moved"].as_u64().unwrap() > 0);
    assert!(laid.camera.zoom <= 1.);

    let (_, data) = run(&["delete", "2"], &scene).unwrap();
    assert_eq!(data, json!({"deleted": 1}));
    let err = run(&["delete", "7"], &scene).unwrap_err();
    assert_eq!((err["error"].clone(), err["missing"].clone()), (json!("not_found"), json!([7])));

    let (cleared, data) = run(&["clear"], &scene).unwrap();
    assert_eq!((cleared.elements.len(), data), (0, json!({"deleted": 3})));

    let (fitted, _) = run(&["fit"], &scene).unwrap();
    assert_ne!((fitted.camera.x, fitted.camera.y), (scene.camera.x, scene.camera.y));
}

#[test]
fn a_bad_batch_is_refused_whole() {
    let err = run(&["add", r#"[{"kind":"rect"},{"kind":"cloud"}]"#], &Scene::default()).unwrap_err();
    assert_eq!(err["error"], "bad_element");
    assert!(err["message"].as_str().unwrap().contains("item 1"));
    assert_eq!(run(&["add", "{not json"], &Scene::default()).unwrap_err()["error"], "bad_json");
    assert_eq!(run(&["add", "--file", "/nonexistent/x.json"], &Scene::default()).unwrap_err()["error"], "bad_file");
}

#[test]
fn a_batch_file_is_read_relative_to_the_callers_directory() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("d.json"), r#"{"elements":[{"kind":"sticky","text":"hi"}]}"#).unwrap();
    let p = parse(&argv(&["add", "--file", "d.json"])).unwrap();
    let (scene, _) = edit(&p.cmd, &Scene::default(), dir.path(), Some(&dir.path().to_string_lossy()), (800., 600.), false).unwrap();
    assert_eq!(scene.elements[0].label.as_deref(), Some("hi"));
}

#[test]
fn the_switch_gates_the_env() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = AgentConfig::new(19568, dir.path());
    let env = |cfg: &AgentConfig| {
        let mut env = std::collections::HashMap::new();
        add_env(cfg, &mut env);
        env
    };
    assert!(!enabled(&cfg) && env(&cfg).is_empty());
    std::fs::write(dir.path().join("app-settings.json"), r#"{"agentWhiteboardControl":true}"#).unwrap();
    assert!(!enabled(&cfg), "needs the master switch too");
    std::fs::write(dir.path().join("app-settings.json"), r#"{"agentIntegrations":true,"agentWhiteboardControl":true}"#).unwrap();
    assert!(enabled(&cfg));
    let env = env(&cfg);
    assert_eq!(env["SPLITGRID_WHITEBOARD_ENDPOINT"], "http://127.0.0.1:19568/whiteboard");
    assert!(env["SPLITGRID_WHITEBOARD_CLI"].ends_with("splitgrid-whiteboard.sh"));
    assert_eq!(env["SPLITGRID_WHITEBOARD_TOKEN"], cfg.token);
}
