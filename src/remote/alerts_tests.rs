// The alert rules and text, the same cases as the relay's tests had (remote/test/push.test.ts). Synthetic data only.

use serde_json::{Value, json};

use super::*;

fn sess(over: Value) -> Value {
    let mut s = json!({ "id": "s1", "paneId": "p", "workspaceId": "w", "agent": "claude", "state": "working", "startedAt": 1, "updatedAt": 2, "pending": null });
    for (k, v) in over.as_object().unwrap() {
        s[k] = v.clone();
    }
    s
}

fn perm(key: &str) -> Value {
    json!({ "kind": "permission", "key": key, "tool": "Bash", "summary": "rm -rf build" })
}

fn question() -> Value {
    json!({ "kind": "question", "key": "q", "questions": [{ "question": "Which?", "header": "H", "options": [], "multi": false }] })
}

#[test]
fn maps_the_transitions() {
    let working = sess(json!({}));
    let p = sess(json!({ "state": "waiting", "pending": perm("k") }));
    let q = sess(json!({ "state": "waiting", "pending": question() }));
    let permission = SessionAlert::Permission { tool: "Bash".into(), summary: "rm -rf build".into() };
    assert_eq!(session_alert(Some(&working), &p), Some(permission.clone()));
    assert_eq!(session_alert(Some(&working), &q), Some(SessionAlert::Question { question: "Which?".into() }));
    assert_eq!(session_alert(Some(&p), &p), None, "the same wait");
    assert_eq!(session_alert(Some(&p), &q), Some(SessionAlert::Question { question: "Which?".into() }), "another pending");
    assert_eq!(session_alert(Some(&p), &sess(json!({ "state": "waiting", "pending": perm("k2") }))), Some(permission.clone()), "a new key");
    assert_eq!(session_alert(Some(&working), &sess(json!({ "state": "waiting" }))), Some(SessionAlert::Waiting));
    assert_eq!(session_alert(Some(&sess(json!({ "state": "waiting" }))), &sess(json!({ "state": "waiting" }))), None);
    let plain_wait = sess(json!({ "state": "waiting" }));
    assert_eq!(session_alert(Some(&plain_wait), &p), Some(permission.clone()), "a pending appeared");
    assert_eq!(session_alert(Some(&p), &plain_wait), None, "a pending went, still waiting");
    assert_eq!(session_alert(Some(&working), &sess(json!({ "state": "done" }))), Some(SessionAlert::Finished));
    assert_eq!(session_alert(Some(&sess(json!({ "state": "ready" }))), &sess(json!({ "state": "done" }))), None);
    assert_eq!(session_alert(None, &p), None, "first seen");
    let mut child = p.clone();
    child["parentId"] = "x".into();
    assert_eq!(session_alert(Some(&working), &child), None, "a subagent");
    // A pending without a key (not Claude Code) is the same wait as long as it shows.
    let keyless = sess(json!({ "state": "waiting", "pending": { "kind": "permission", "tool": "Bash", "summary": "x" } }));
    assert_eq!(session_alert(Some(&keyless), &keyless), None);
}

fn ctx<'a>(session: &'a Value, last_text: &'a str) -> Context<'a> {
    Context { window_name: "Main", workspace_name: "splitgrid-rs", session, last_text }
}

#[test]
fn names_the_agent_the_window_and_the_workspace_and_says_what_is_asked() {
    let s = sess(json!({ "title": "Fix CI" }));
    let t = alert_text(&SessionAlert::Permission { tool: "Bash".into(), summary: "rm -rf build".into() }, &ctx(&s, ""));
    assert_eq!(t, AlertText { title: "Claude Code · Permission needed".into(), subtitle: "Main › splitgrid-rs".into(), body: "Bash: rm -rf build".into() });
    let f = frame("s1", "w", &SessionAlert::Waiting, t);
    assert_eq!((f["t"].as_str(), f["kind"].as_str(), f["sessionId"].as_str(), f["workspaceId"].as_str()), (Some("alert"), Some("waiting"), Some("s1"), Some("w")));
    // A tool without a summary is the tool alone.
    let t = alert_text(&SessionAlert::Permission { tool: "Edit".into(), summary: "".into() }, &ctx(&s, ""));
    assert_eq!(t.body, "Edit");
    // A summary without a tool (no tool call read) is the summary alone.
    let t = alert_text(&SessionAlert::Permission { tool: "".into(), summary: "Allow network access?".into() }, &ctx(&s, ""));
    assert_eq!(t.body, "Allow network access?");
}

#[test]
fn shows_a_question_with_its_options() {
    let pending = json!({ "kind": "question", "key": "q", "questions": [{ "question": "Which CSS?", "options": [{ "label": "Modules" }, { "label": "Tailwind" }] },
                                                                      { "question": "Dark mode?", "options": [{ "label": "Yes" }] }] });
    let s = sess(json!({ "agent": "codex", "state": "waiting", "pending": pending }));
    let t = alert_text(&SessionAlert::Question { question: "Which CSS?".into() }, &ctx(&s, ""));
    assert_eq!(t.title, "Codex · Question");
    assert_eq!(t.body, "Which CSS?\n1. Modules\n2. Tailwind\n\nDark mode?\n1. Yes");
    // No question pending any more: the question the alert was raised for.
    let gone = sess(json!({ "agent": "codex" }));
    assert_eq!(alert_text(&SessionAlert::Question { question: "Which CSS?".into() }, &ctx(&gone, "")).body, "Which CSS?");
}

#[test]
fn shows_the_last_message_as_plain_text_when_it_finishes_clipped() {
    let md = "## Done\n\nFixed **two** tests in `retry.rs`, see [the PR](https://x/1).\n\n```sh\ncargo test\n```";
    let s = sess(json!({ "title": "Fix CI" }));
    let t = alert_text(&SessionAlert::Finished, &ctx(&s, md));
    assert_eq!(t.title, "Claude Code · Finished");
    assert_eq!(t.body, "Done\n\nFixed two tests in retry.rs, see the PR.\n\ncargo test");
    // Falls back to the session title only when no assistant reply text is available yet.
    assert_eq!(alert_text(&SessionAlert::Finished, &ctx(&s, "")).body, "Fix CI");

    let bare = sess(json!({}));
    let long = "x".repeat(5000);
    let t = alert_text(&SessionAlert::Finished, &ctx(&bare, &long));
    assert_eq!(t.body.chars().count(), BODY_MAX);
    assert!(t.body.ends_with('…'));
    // A huge reply full of unclosed marks is cut before any of it is parsed.
    let huge = format!("{}{}", "**[".repeat(200_000), " \n".repeat(100_000));
    let t0 = std::time::Instant::now();
    alert_text(&SessionAlert::Finished, &ctx(&bare, &huge));
    assert!(t0.elapsed() < std::time::Duration::from_secs(1), "{:?}", t0.elapsed());

    let agy = sess(json!({ "agent": "antigravity" }));
    let t = alert_text(&SessionAlert::Waiting, &Context { window_name: "", workspace_name: "", session: &agy, last_text: "" });
    assert_eq!(t, AlertText { title: "Antigravity · Waiting for you".into(), subtitle: "".into(), body: "Antigravity session".into() });
    let other = sess(json!({ "agent": "gemini", "title": "  " }));
    let t = alert_text(&SessionAlert::Waiting, &Context { window_name: "", workspace_name: "ws", session: &other, last_text: "  " });
    assert_eq!((t.title.as_str(), t.subtitle.as_str(), t.body.as_str()), ("Gemini · Waiting for you", "ws", "Gemini session"));
    let none = sess(json!({ "agent": "" }));
    assert_eq!(alert_text(&SessionAlert::Finished, &ctx(&none, "")).title, "Agent · Finished");
}

#[test]
fn plain_text_drops_markdown_marks() {
    assert_eq!(plain_text("# H1\n###### H6\n####### seven"), "H1\nH6\n####### seven");
    assert_eq!(plain_text("![alt](img.png) and [link](http://a/b) and [no target]"), "alt and link and [no target]");
    assert_eq!(plain_text("**bold** __under__ `code` *one*"), "bold under code *one*");
    assert_eq!(plain_text("a  \t\n\n\n\nb"), "a\n\nb");
    assert_eq!(plain_text("  ```rust\nfn x() {}\n```  \n"), "fn x() {}");
    assert_eq!(plain_text("**un\nclosed**"), "**un\nclosed**", "not across lines");
}

#[test]
fn clips_by_utf16_units_without_splitting_a_char() {
    assert_eq!(clip("abc", 3), "abc");
    assert_eq!(clip("abcd", 3), "ab…");
    assert_eq!(clip("ab  cd", 4), "ab…", "the cut end is trimmed");
    // An emoji is two units in JavaScript: it counts so, and is never halved.
    assert_eq!(clip("😀😀", 4), "😀😀");
    assert_eq!(clip("😀😀😀", 4), "😀…");
    assert_eq!(clip("a😀😀", 4), "a😀…");
}
