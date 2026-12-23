use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::symlink;
use tempfile::TempDir;

fn base() -> Value {
    json!({
        "id": "forma",
        "name": "Forma",
        "version": "0.1.0",
        "protocol": 1,
        "description": "3D",
        "glyph": "◆",
        "color": "#e0a040",
        "exec": "bin/sg-forma",
        "args": ["--x"],
        "toolbar": [
            { "id": "front", "label": "Front", "tooltip": "Front view", "command": ["view", "front"] },
            { "separator": true }
        ],
        "commands": [ { "name": "eval", "usage": "eval <script>", "summary": "Run a script" } ],
        "skill": { "name": "sg-forma", "file": "SKILL.md" },
        "future_field": { "anything": true }
    })
}

fn write_exec(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// `<tmp>/plugins/<folder>/` with the manifest, `bin/sg-forma` and `SKILL.md`.
fn plugin(tmp: &TempDir, folder: &str, manifest: &Value) -> PathBuf {
    let dir = tmp.path().join("plugins").join(folder);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(MANIFEST_FILE), serde_json::to_vec_pretty(manifest).unwrap()).unwrap();
    write_exec(&dir.join("bin/sg-forma"));
    fs::write(dir.join("SKILL.md"), "# skill\n").unwrap();
    dir
}

fn load_with(edit: impl FnOnce(&mut Value)) -> Result<Manifest, ManifestError> {
    let tmp = TempDir::new().unwrap();
    let mut m = base();
    edit(&mut m);
    let dir = plugin(&tmp, "forma", &m);
    Manifest::load(dir)
}

fn path_problem(r: Result<Manifest, ManifestError>, field: &str) -> PathProblem {
    match r {
        Err(ManifestError::BadPath { field: f, problem, .. }) if f == field => problem,
        other => panic!("expected a {field} path error, got {other:?}"),
    }
}

#[test]
fn valid_manifest_loads() {
    let tmp = TempDir::new().unwrap();
    let dir = plugin(&tmp, "forma", &base());
    let m = Manifest::load(&dir).unwrap();
    let canon = dir.canonicalize().unwrap();
    assert_eq!(m.id, "forma");
    assert_eq!(m.dir(), canon);
    assert_eq!(m.exec_path(), canon.join("bin/sg-forma"));
    assert_eq!(m.skill_path(), Some(canon.join("SKILL.md").as_path()));
    assert_eq!(m.args, vec!["--x"]);
    assert_eq!(
        m.toolbar,
        vec![
            ToolbarItem::Button { id: "front".into(), label: "Front".into(), tooltip: Some("Front view".into()), command: vec!["view".into(), "front".into()] },
            ToolbarItem::Separator,
        ]
    );
    assert_eq!(m.commands[0].usage, "eval <script>");
    let out = serde_json::to_value(&m).unwrap();
    assert_eq!(out["toolbar"][1], json!({"separator": true}));
    assert_eq!(out["toolbar"][0]["command"], json!(["view", "front"]));
}

#[test]
fn optional_fields_may_be_absent() {
    let m = load_with(|m| {
        let o = m.as_object_mut().unwrap();
        for k in ["description", "args", "toolbar", "commands", "skill"] {
            o.remove(k);
        }
    })
    .unwrap();
    assert!(m.toolbar.is_empty() && m.skill.is_none() && m.skill_path().is_none() && m.description.is_empty());
}

#[test]
fn not_a_directory_and_missing_manifest() {
    let tmp = TempDir::new().unwrap();
    assert!(matches!(Manifest::load(tmp.path().join("nope")), Err(ManifestError::NotADirectory(_))));
    let dir = tmp.path().join("forma");
    fs::create_dir(&dir).unwrap();
    assert!(matches!(Manifest::load(&dir), Err(ManifestError::MissingManifest(_))));
}

#[test]
fn unreadable_manifest() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("forma");
    fs::create_dir_all(dir.join(MANIFEST_FILE)).unwrap();
    assert!(matches!(Manifest::load(&dir), Err(ManifestError::Unreadable { .. })));
}

#[test]
fn parse_errors() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("forma");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(MANIFEST_FILE), "{ not json").unwrap();
    assert!(matches!(Manifest::load(&dir), Err(ManifestError::Parse(_))));
    let r = load_with(|m| {
        m.as_object_mut().unwrap().remove("exec");
    });
    match r {
        Err(ManifestError::Parse(e)) => assert!(e.contains("exec"), "{e}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn id_charset() {
    for good in ["a", "forma", "3d-view", "a-", "abcdefghijklmnopqrstuvwxyz012345"] {
        assert!(is_valid_id(good), "{good}");
    }
    for bad in ["", "-a", "Forma", "a_b", "a.b", "a b", "é", "abcdefghijklmnopqrstuvwxyz0123456", "../x"] {
        assert!(!is_valid_id(bad), "{bad}");
    }
    assert_eq!(load_with(|m| m["id"] = json!("Forma")), Err(ManifestError::BadId("Forma".into())));
}

#[test]
fn folder_must_equal_id() {
    let tmp = TempDir::new().unwrap();
    let dir = plugin(&tmp, "other", &base());
    assert_eq!(Manifest::load(dir), Err(ManifestError::FolderMismatch { folder: "other".into(), id: "forma".into() }));
}

#[test]
fn protocol_must_match() {
    assert_eq!(load_with(|m| m["protocol"] = json!(2)), Err(ManifestError::Protocol { found: 2, expected: PROTOCOL }));
}

#[test]
fn name_glyph_color() {
    assert_eq!(load_with(|m| m["name"] = json!("  ")), Err(ManifestError::EmptyName));
    assert_eq!(load_with(|m| m["glyph"] = json!("")), Err(ManifestError::BadGlyph("".into())));
    assert_eq!(load_with(|m| m["glyph"] = json!("ABCD")), Err(ManifestError::BadGlyph("ABCD".into())));
    // Three multi-byte characters are fine: counted in chars, not bytes.
    assert!(load_with(|m| m["glyph"] = json!("◆◇◈")).is_ok());
    for bad in ["e0a040", "#e0a04", "#e0a04g", "#e0a0400", "red"] {
        assert_eq!(load_with(|m| m["color"] = json!(bad)), Err(ManifestError::BadColor(bad.into())));
    }
    assert!(load_with(|m| m["color"] = json!("#E0A040")).is_ok());
}

#[test]
fn exec_rules() {
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("")), "exec"), PathProblem::Empty);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("/bin/sh")), "exec"), PathProblem::Absolute);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("../forma/bin/sg-forma")), "exec"), PathProblem::ParentComponent);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("bin/../bin/sg-forma")), "exec"), PathProblem::ParentComponent);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("bin/missing")), "exec"), PathProblem::NotFound);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("bin")), "exec"), PathProblem::NotAFile);
    assert_eq!(path_problem(load_with(|m| m["exec"] = json!("SKILL.md")), "exec"), PathProblem::NotExecutable);
    assert!(load_with(|m| m["exec"] = json!("./bin/sg-forma")).is_ok());
}

#[test]
fn exec_symlink_out_of_the_folder_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let dir = plugin(&tmp, "forma", &base());
    let outside = tmp.path().join("outside/tool");
    write_exec(&outside);
    fs::remove_file(dir.join("bin/sg-forma")).unwrap();
    symlink(&outside, dir.join("bin/sg-forma")).unwrap();
    assert_eq!(path_problem(Manifest::load(&dir), "exec"), PathProblem::OutsideFolder);

    // A symlinked directory pointing out of the folder too.
    fs::remove_file(dir.join("bin/sg-forma")).unwrap();
    fs::remove_dir(dir.join("bin")).unwrap();
    symlink(tmp.path().join("outside"), dir.join("bin")).unwrap();
    let mut m = base();
    m["exec"] = json!("bin/tool");
    fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    assert_eq!(path_problem(Manifest::load(&dir), "exec"), PathProblem::OutsideFolder);

    // A dangling symlink is "not found".
    fs::remove_file(dir.join("bin")).unwrap();
    fs::create_dir(dir.join("bin")).unwrap();
    symlink(tmp.path().join("gone"), dir.join("bin/tool")).unwrap();
    assert_eq!(path_problem(Manifest::load(&dir), "exec"), PathProblem::NotFound);
}

#[test]
fn symlink_inside_the_folder_is_fine() {
    let tmp = TempDir::new().unwrap();
    let dir = plugin(&tmp, "forma", &base());
    symlink(dir.join("bin/sg-forma"), dir.join("run")).unwrap();
    let mut m = base();
    m["exec"] = json!("run");
    fs::write(dir.join(MANIFEST_FILE), m.to_string()).unwrap();
    assert_eq!(Manifest::load(&dir).unwrap().exec_path(), dir.canonicalize().unwrap().join("bin/sg-forma"));
}

#[test]
fn symlinked_plugin_folder_keeps_its_own_name() {
    let tmp = TempDir::new().unwrap();
    let real = plugin(&tmp, "forma-dev-build", &base());
    let link = tmp.path().join("forma");
    symlink(&real, &link).unwrap();
    assert!(Manifest::load(&link).is_ok());
    assert!(matches!(Manifest::load(&real), Err(ManifestError::FolderMismatch { .. })));
}

#[test]
fn skill_rules() {
    assert_eq!(load_with(|m| m["skill"]["name"] = json!("SG_Forma")), Err(ManifestError::BadSkillName("SG_Forma".into())));
    assert_eq!(path_problem(load_with(|m| m["skill"]["file"] = json!("/etc/passwd")), "skill.file"), PathProblem::Absolute);
    assert_eq!(path_problem(load_with(|m| m["skill"]["file"] = json!("../SKILL.md")), "skill.file"), PathProblem::ParentComponent);
    assert_eq!(path_problem(load_with(|m| m["skill"]["file"] = json!("NOPE.md")), "skill.file"), PathProblem::NotFound);
    // The skill file needs no execute bit.
    assert!(load_with(|_| {}).is_ok());
}

#[test]
fn toolbar_rules() {
    let bad = |item: Value| load_with(|m| m["toolbar"] = json!([item]));
    assert!(matches!(bad(json!({"label": "L", "command": ["x"]})), Err(ManifestError::BadToolbarItem { index: 0, .. })));
    assert!(matches!(bad(json!({"id": "a", "command": ["x"]})), Err(ManifestError::BadToolbarItem { index: 0, .. })));
    assert!(matches!(bad(json!({"id": "a", "label": "L", "command": []})), Err(ManifestError::BadToolbarItem { index: 0, .. })));
    let dup = load_with(|m| m["toolbar"] = json!([{"separator": true}, {"id": "a", "label": "A", "command": ["x"]}, {"id": "a", "label": "B", "command": ["y"]}]));
    match dup {
        Err(ManifestError::BadToolbarItem { index: 2, reason }) => assert!(reason.contains("duplicate")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn errors_display_their_reason() {
    let e = ManifestError::BadPath { field: "exec", path: "../x".into(), problem: PathProblem::ParentComponent };
    assert_eq!(e.to_string(), "exec \"../x\" contains '..'; it must stay inside the plugin folder");
    let e = ManifestError::FolderMismatch { folder: "a".into(), id: "b".into() };
    assert!(e.to_string().contains("\"a\"") && e.to_string().contains("\"b\""));
}

#[test]
fn discover_lists_valid_and_invalid_sorted() {
    let tmp = TempDir::new().unwrap();
    let plugins = tmp.path().join("plugins");
    assert!(discover(&plugins).is_empty(), "a missing plugins dir is empty");

    plugin(&tmp, "forma", &base());
    let mut other = base();
    other["id"] = json!("beta");
    other["protocol"] = json!(99);
    plugin(&tmp, "beta", &other);
    fs::create_dir_all(plugins.join("empty")).unwrap();
    fs::create_dir_all(plugins.join(".hidden")).unwrap();
    fs::write(plugins.join("README.txt"), "not a plugin").unwrap();

    let found = discover(&plugins);
    assert_eq!(found.len(), 3, "{found:?}");
    let beta = found[0].as_ref().unwrap_err();
    assert_eq!(beta.dir, plugins.join("beta"));
    assert_eq!(beta.error, ManifestError::Protocol { found: 99, expected: PROTOCOL });
    assert!(beta.to_string().starts_with("beta: "));
    assert!(matches!(found[1].as_ref().unwrap_err().error, ManifestError::MissingManifest(_)));
    assert_eq!(found[2].as_ref().unwrap().id, "forma");
}
