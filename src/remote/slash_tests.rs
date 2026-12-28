// Slash commands from a synthetic home and project (temp dirs only).

use std::fs;
use std::path::Path;

use serde_json::json;

use super::*;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn names(list: &[SlashCommand]) -> Vec<&str> {
    list.iter().map(|c| c.name.as_str()).collect()
}

fn find<'a>(list: &'a [SlashCommand], name: &str) -> &'a SlashCommand {
    list.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("{name} missing from {:?}", names(list)))
}

/// A home with user commands and skills, one enabled plugin, one disabled, and a project.
fn setup(home: &Path, project: &Path) {
    let claude = home.join(".claude");
    write(&claude.join("commands/deploy.md"), "---\ndescription: Deploy the app\nargument-hint: \"[env]\"\n---\nDeploy $ARGUMENTS\n");
    write(&claude.join("commands/git/pr/open.md"), "---\ndescription: >-\n  Open a pull\n  request\n---\nbody\n");
    write(&claude.join("commands/plain.md"), "No front matter at all.\n");
    write(&claude.join("commands/notes.txt"), "not a command");
    write(&claude.join("skills/lint/SKILL.md"), "---\nname: lint-all\ndescription: 'Lint ''everything'''\n---\n");
    write(&claude.join("skills/hidden/SKILL.md"), "---\nname: hidden\nuser-invocable: false\n---\n");
    write(&claude.join("skills/no-skill-file/README.md"), "x");
    write(&claude.join("skills/shared/SKILL.md"), "---\nname: shared\ndescription: the user's\n---\n");

    let plugin = home.join(".claude/plugins/cache/mk/tools/1.0.0");
    write(&plugin.join(".claude-plugin/plugin.json"), &json!({ "name": "tools" }).to_string());
    write(&plugin.join("skills/fmt/SKILL.md"), "---\nname: fmt\ndescription: Format code\n---\n");
    write(&plugin.join("commands/check.md"), "---\ndescription: Check it\n---\n");
    let off = home.join(".claude/plugins/cache/mk/off/1.0.0");
    write(&off.join("skills/nope/SKILL.md"), "---\nname: nope\n---\n");
    write(&claude.join("settings.json"), &json!({ "enabledPlugins": { "tools@mk": true, "off@mk": false, "missing@mk": true } }).to_string());
    write(
        &claude.join("plugins/installed_plugins.json"),
        &json!({ "version": 2, "plugins": {
            "tools@mk": [{ "scope": "user", "installPath": plugin }],
            "off@mk": [{ "scope": "user", "installPath": off }],
        } })
        .to_string(),
    );

    let p = project.join(".claude");
    write(&p.join("commands/deploy.md"), "---\ndescription: Deploy this project\n---\n");
    write(&p.join("skills/shared/SKILL.md"), "---\nname: shared\ndescription: the project's\n---\n");
}

#[test]
fn claude_commands_from_home_project_and_plugins() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    setup(home.path(), project.path());
    let list = claude(home.path(), Some(project.path()));

    let mut sorted = names(&list);
    sorted.sort_unstable();
    assert_eq!(names(&list), sorted, "sorted by name");
    for b in CLAUDE_BUILTINS {
        assert_eq!(find(&list, b.0).source, "builtin");
    }
    assert_eq!(find(&list, "compact").args.as_deref(), Some("[instructions]"));

    let deploy = find(&list, "deploy");
    assert_eq!((deploy.source, deploy.description.as_deref(), deploy.args.as_deref()), ("project", Some("Deploy this project"), None), "the project's wins");
    let shared = find(&list, "shared");
    assert_eq!((shared.source, shared.description.as_deref()), ("project", Some("the project's")));
    let pr = find(&list, "git:pr:open");
    assert_eq!((pr.source, pr.description.as_deref()), ("user", Some("Open a pull request")), "nesting and a folded block");
    assert_eq!(find(&list, "plain").description, None);
    assert_eq!(find(&list, "lint-all").description.as_deref(), Some("Lint 'everything'"), "the front matter's name");
    assert_eq!(find(&list, "tools:fmt").source, "plugin");
    assert_eq!(find(&list, "tools:check").description.as_deref(), Some("Check it"));
    for absent in ["hidden", "no-skill-file", "notes", "off:nope", "nope"] {
        assert!(!names(&list).contains(&absent), "{absent}");
    }

    // Without the project: the user's.
    let list = claude(home.path(), None);
    assert_eq!((find(&list, "deploy").source, find(&list, "deploy").args.as_deref()), ("user", Some("[env]")));
    let plain = list.iter().position(|c| c.name == "plain").unwrap();
    let deploy = list.iter().position(|c| c.name == "deploy").unwrap();
    assert_eq!(
        frame("s1", &[list[deploy].clone(), list[plain].clone()], None),
        json!({ "t": "commands", "sessionId": "s1", "commands": [
            { "name": "deploy", "description": "Deploy the app", "source": "user", "args": "[env]" },
            { "name": "plain", "source": "user" },
        ] })
    );
    let resumable = [crate::remote::resume::Resumable { id: "s0".into(), title: "Earlier".into(), updated_at: 5 }];
    assert_eq!(
        frame("s1", &[], Some(&resumable)),
        json!({ "t": "commands", "sessionId": "s1", "commands": [], "resumable": [{ "id": "s0", "title": "Earlier", "updatedAt": 5 }] })
    );
    assert_eq!(find(&list, "resume").args.as_deref(), Some("[session]"));
    assert_eq!(for_session("codex", home.path(), None), None);
}

#[test]
fn descriptions_are_one_redacted_line_and_names_are_safe() {
    let home = tempfile::tempdir().unwrap();
    let long = "word ".repeat(100);
    write(&home.path().join(".claude/commands/long.md"), &format!("---\ndescription: |\n  first line\n  {long}\n---\n"));
    let key = format!("sk-ant-api03-{}", "a".repeat(90));
    write(&home.path().join(".claude/commands/secret.md"), &format!("---\ndescription: uses {key}\n---\n"));
    write(&home.path().join(".claude/commands/bad name.md"), "---\ndescription: x\n---\n");
    let list = claude(home.path(), None);
    let d = find(&list, "long").description.clone().unwrap();
    assert!(d.starts_with("first line word") && !d.contains('\n') && d.len() <= TEXT_MAX, "{d}");
    assert!(!find(&list, "secret").description.as_deref().unwrap().contains(&key), "redacted");
    assert!(!names(&list).iter().any(|n| n.contains(' ')));
}

#[test]
fn at_most_300_with_the_higher_sources_kept() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    // 400 user commands ("zz…", sorting after every built-in) and one project command.
    for i in 0..400 {
        write(&home.path().join(format!(".claude/commands/zz{i:03}.md")), "x");
    }
    write(&project.path().join(".claude/commands/zzz-project.md"), "x");
    let list = claude(home.path(), Some(project.path()));
    assert_eq!(list.len(), MAX);
    assert!(names(&list).contains(&"zzz-project"), "the project's first");
    assert_eq!(list.iter().filter(|c| c.source == "user").count(), MAX - 1);
    assert!(!list.iter().any(|c| c.source == "builtin"), "the lowest source is what falls off");
}

#[test]
fn front_matter_parsing() {
    let fm = parse_front_matter("---\nname: x\ndescription: \"say \\\"hi\\\"\"\nargument-hint: [a] [b]\nmetadata:\n  k: v\n---\nbody").unwrap();
    assert_eq!(fm["name"], "x");
    assert_eq!(fm["description"], "say \"hi\"");
    assert_eq!(fm["argument-hint"], "[a] [b]");
    let fm = parse_front_matter("---\ndescription: a plain\n  continued value\n---\n").unwrap();
    assert_eq!(fm["description"], "a plain continued value");
    assert_eq!(parse_front_matter("# title\n---\n"), None);
    assert_eq!(parse_front_matter("---\nname: unterminated\n"), None);
    assert_eq!(parse_front_matter("\u{feff}---\nname: bom\n---\n").unwrap()["name"], "bom");
}

#[test]
fn antigravity_skills() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let h = home.path();
    write(&h.join(".gemini/config/skills/sg-sql/SKILL.md"), "---\nname: sg-sql\ndescription: Run SQL\n---\n");
    write(&h.join(".gemini/antigravity-cli/builtin/skills/plugin/SKILL.md"), "---\nname: plugin\ndescription: Manage plugins\n---\n");
    write(&h.join(".gemini/antigravity-cli/builtin/skills/swarm/SKILL.md"), "---\nname: swarm\ndisable-slash-command: true\n---\n");
    write(&project.path().join(".agents/skills/sg-sql/SKILL.md"), "---\nname: sg-sql\ndescription: The project's\n---\n");
    // Claude's folders are not Antigravity's.
    write(&h.join(".claude/commands/deploy.md"), "x");
    let list = for_session("antigravity", h, Some(project.path())).unwrap();
    assert_eq!(names(&list), ["plugin", "sg-sql"]);
    assert_eq!((list[1].source, list[1].description.as_deref()), ("project", Some("The project's")));
    assert_eq!(list[0].source, "builtin");
}

#[cfg(unix)]
#[test]
fn a_symlinked_skill_is_followed() {
    let home = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    write(&elsewhere.path().join("linked/SKILL.md"), "---\nname: linked\ndescription: From a link\n---\n");
    fs::create_dir_all(home.path().join(".claude/skills")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path().join("linked"), home.path().join(".claude/skills/linked")).unwrap();
    let list = claude(home.path(), None);
    assert_eq!(find(&list, "linked").description.as_deref(), Some("From a link"));
}
