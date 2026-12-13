// Transcripts read entry by entry. Every fixture is synthetic.

use serde_json::json;

use super::*;

fn line(v: Value) -> Vec<u8> {
    v.to_string().into_bytes()
}

#[test]
fn a_claude_prompt_reply_tool_call_and_result() {
    let prompt = claude_line(&line(json!({ "type": "user", "uuid": "u1", "timestamp": "2026-03-01T00:00:01Z",
        "message": { "role": "user", "content": "Fix the reconnect loop<system-reminder>noise</system-reminder>" } })));
    assert_eq!(prompt.id.as_deref(), Some("u1"));
    assert_eq!(prompt.entries.len(), 1);
    assert_eq!((prompt.entries[0].kind, prompt.entries[0].text.as_deref()), (EntryKind::User, Some("Fix the reconnect loop")));
    assert!(prompt.entries[0].ts > 0);

    let reply = claude_line(&line(json!({ "type": "assistant", "uuid": "a1", "message": { "model": "m", "content": [
        { "type": "thinking", "thinking": "secret reasoning" },
        { "type": "text", "text": "Looking." },
        { "type": "tool_use", "id": "toolu_1", "name": "Bash", "input": { "command": "npm test" } },
    ] } })));
    let kinds: Vec<EntryKind> = reply.entries.iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [EntryKind::Assistant, EntryKind::ToolCall], "no thinking");
    let call = &reply.entries[1];
    assert_eq!(call.call_id.as_deref(), Some("toolu_1"));
    let tool = call.tool.as_ref().unwrap();
    assert_eq!((tool.name.as_str(), tool.summary.as_str()), ("Bash", "Bash: npm test"));
    assert!(!format!("{reply:?}").contains("secret reasoning"));

    let result = claude_line(&line(json!({ "type": "user", "uuid": "u2", "message": { "content": [
        { "type": "tool_result", "tool_use_id": "toolu_1", "is_error": true, "content": [{ "type": "text", "text": "1 failed" }, { "type": "image" }] },
    ] } })));
    assert_eq!(result.entries.len(), 1, "a tool result is not a prompt");
    let r = &result.entries[0];
    assert_eq!((r.kind, r.call_id.as_deref(), r.is_error, r.text.as_deref()), (EntryKind::ToolResult, Some("toolu_1"), true, Some("1 failed\n[image]")));
}

#[test]
fn claude_model_from_replies_and_the_model_command() {
    let reply = claude_line(&line(json!({ "type": "assistant", "message": { "model": "claude-opus-5-5", "content": "Done." } })));
    assert_eq!(reply.model.as_deref(), Some("claude-opus-5-5"));
    let synthetic = claude_line(&line(json!({ "type": "assistant", "message": { "model": "<synthetic>", "content": "x" } })));
    assert_eq!(synthetic.model, None);
    let set = "<local-command-stdout>Set model to `Sonnet 5.5` and saved as your default for new sessions</local-command-stdout>";
    assert_eq!(claude_line(&line(json!({ "type": "user", "message": { "content": set } }))).model.as_deref(), Some("Sonnet 5.5"));
    let plain = "<local-command-stdout>Set model to Haiku 5.5</local-command-stdout>";
    assert_eq!(claude_line(&line(json!({ "type": "user", "message": { "content": plain } }))).model.as_deref(), Some("Haiku 5.5"));
    let kept = "<local-command-stdout>Kept model as Opus 5.5</local-command-stdout>";
    assert_eq!(claude_line(&line(json!({ "type": "user", "message": { "content": kept } }))).model, None);
    let typed = claude_line(&line(json!({ "type": "user", "message": { "content": "Set model to `Fable` please" } })));
    assert_eq!(typed.model, None, "a prompt that merely says it");
}

#[test]
fn claude_noise_commands_titles_and_skipped_records() {
    let cmd = claude_line(&line(json!({ "type": "user", "message": { "content": "<command-name>/clear</command-name><command-args></command-args>" } })));
    assert_eq!(cmd.entries[0].text.as_deref(), Some("/clear"));
    let caveat = claude_line(&line(json!({ "type": "user", "message": { "content": "<local-command-stdout>done</local-command-stdout>" } })));
    assert!(caveat.entries.is_empty());
    let meta = claude_line(&line(json!({ "type": "user", "isMeta": true, "message": { "content": "injected" } })));
    assert!(meta.entries.is_empty());
    let title = claude_line(&line(json!({ "type": "custom-title", "customTitle": "Reconnect fix" })));
    assert_eq!(title.title.as_deref(), Some("Reconnect fix"));
    assert_eq!(claude_line(&line(json!({ "type": "ai-title", "aiTitle": "Generated" }))).title, None, "only the user's own title");
    assert_eq!(claude_line(br#"{"type":"progress","data":{}}"#), Record::default());
    assert_eq!(claude_line(br#"{"type":"assistant","mess"#), Record::default(), "a torn tail");
    let synthetic = claude_line(&line(json!({ "type": "assistant", "message": { "model": "<synthetic>", "content": "No response requested." } })));
    assert!(synthetic.entries.is_empty());
    let queued = claude_line(&line(json!({ "type": "attachment", "attachment": { "type": "queued_command", "commandMode": "prompt", "prompt": "and the tests too" } })));
    assert_eq!(queued.entries[0].text.as_deref(), Some("and the tests too"));
}

#[test]
fn antigravity_steps() {
    let user = antigravity_line(&line(json!({ "step_index": 0, "type": "USER_INPUT", "created_at": "2026-03-01T00:00:01Z",
        "content": "<USER_REQUEST>\nAdd a test\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>" })));
    assert_eq!(user.id.as_deref(), Some("0"));
    assert_eq!((user.entries[0].kind, user.entries[0].text.as_deref()), (EntryKind::User, Some("Add a test")));

    let plan = antigravity_line(&line(json!({ "step_index": 1, "type": "PLANNER_RESPONSE", "thinking": "hidden", "content": "On it.",
        "tool_calls": [{ "id": "call-1", "name": "run_command", "args": { "CommandLine": "cargo test" } }] })));
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(plan.entries[1].tool.as_ref().unwrap().summary, "run_command: cargo test");
    assert_eq!(plan.entries[1].call_id.as_deref(), Some("call-1"));
    assert!(!format!("{plan:?}").contains("hidden"));

    let out = antigravity_line(&line(json!({ "step_index": 2, "type": "GENERIC", "content": "ok" })));
    assert_eq!((out.entries[0].kind, out.entries[0].text.as_deref()), (EntryKind::ToolResult, Some("ok")));
    assert!(antigravity_line(&line(json!({ "step_index": 3, "type": "SYSTEM_MESSAGE", "content": "x" }))).entries.is_empty());
}
