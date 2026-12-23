// Subagents and background shells from synthetic transcript lines (shapes as Claude Code and Antigravity write them).

use serde_json::{Value, json};

use super::*;

const T0: &str = "2026-01-02T03:04:05.000Z";
const T1: &str = "2026-01-02T03:05:05.000Z";
const T0_MS: u64 = 1_767_323_045_000;
const T1_MS: u64 = 1_767_323_105_000;

fn line(v: Value) -> Vec<u8> {
    v.to_string().into_bytes()
}

fn call(id: &str, name: &str, input: Value) -> Vec<u8> {
    line(json!({ "type": "assistant", "uuid": format!("u-{id}"), "timestamp": T0,
                 "message": { "model": "m", "content": [{ "type": "tool_use", "id": id, "name": name, "input": input }] } }))
}

fn result(id: &str, is_error: bool, text: &str, tur: Value) -> Vec<u8> {
    line(json!({ "type": "user", "uuid": format!("r-{id}"), "timestamp": T1, "toolUseResult": tur,
                 "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": id, "content": text, "is_error": is_error }] } }))
}

fn notification(task_id: &str, call: &str, status: &str, summary: &str) -> String {
    format!(
        "<task-notification>\n<task-id>{task_id}</task-id>\n<tool-use-id>{call}</tool-use-id>\n<output-file>/tmp/x.output</output-file>\n<status>{status}</status>\n<summary>{summary}</summary>\n</task-notification>"
    )
}

fn enqueued(text: &str) -> Vec<u8> {
    line(json!({ "type": "queue-operation", "operation": "enqueue", "timestamp": T1, "sessionId": "s1", "content": text }))
}

fn state_of(t: &Tasks, id: &str) -> TaskState {
    t.list().iter().find(|x| x.id == id).unwrap_or_else(|| panic!("no task {id}")).state
}

#[test]
fn a_foreground_subagent_runs_until_its_result() {
    let mut t = Tasks::default();
    t.claude_line(&call("c1", "Agent", json!({ "description": "Review the diff", "subagent_type": "reviewer", "prompt": "…" })));
    assert!(t.take_changed());
    let task = &t.list()[0];
    assert_eq!((task.kind, task.state, task.title.as_str(), task.background, task.started_at), (Kind::Subagent, TaskState::Running, "Review the diff (reviewer)", false, Some(T0_MS)));
    t.claude_line(&result("c1", false, "All good.", json!({ "status": "completed", "agentId": "a1", "content": [] })));
    assert_eq!((t.list()[0].state, t.list()[0].ended_at), (TaskState::Done, Some(T1_MS)));
    assert!(t.take_changed());
    // The same result again (a resume repeats records the tail did not filter): nothing changes.
    t.claude_line(&result("c1", true, "boom", json!({})));
    assert_eq!(state_of(&t, "c1"), TaskState::Done);
    assert!(!t.take_changed());
}

#[test]
fn a_failed_or_interrupted_foreground_call() {
    let mut t = Tasks::default();
    t.claude_line(&call("c1", "Task", json!({ "description": "Explore" })));
    t.claude_line(&call("c2", "Agent", json!({ "description": "Plan" })));
    t.claude_line(&result("c1", true, "Agent terminated early due to an API error", json!(null)));
    t.claude_line(&result("c2", true, "[Request interrupted by user for tool use]", json!(null)));
    assert_eq!((state_of(&t, "c1"), state_of(&t, "c2")), (TaskState::Failed, TaskState::Killed));
    assert_eq!(t.list()[0].title, "Explore", "no type: the description alone");
}

#[test]
fn a_background_subagent_runs_until_its_notification() {
    let mut t = Tasks::default();
    // No run_in_background in the input: the result decides.
    t.claude_line(&call("c1", "Agent", json!({ "description": "Write tests", "subagent_type": "general-purpose" })));
    t.claude_line(&result("c1", false, "Async agent launched successfully.", json!({ "status": "async_launched", "isAsync": true, "agentId": "a7" })));
    let task = &t.list()[0];
    assert_eq!((task.state, task.background, task.task_id.as_deref()), (TaskState::Running, true, Some("a7")));
    t.take_changed();

    // A subagent waiting on its own work has not finished.
    t.claude_line(&enqueued(&notification("a7", "c1", "completed", "Agent \"Write tests\" is waiting on its own background work")));
    assert_eq!(state_of(&t, "c1"), TaskState::Running);
    // A Monitor-style event without a status is no end either.
    t.claude_line(&enqueued("<task-notification>\n<task-id>a7</task-id>\n<summary>event</summary>\n</task-notification>"));
    assert_eq!(state_of(&t, "c1"), TaskState::Running);
    assert!(!t.take_changed());

    t.claude_line(&enqueued(&notification("a7", "c1", "completed", "Agent \"Write tests\" finished")));
    assert_eq!((state_of(&t, "c1"), t.list()[0].ended_at), (TaskState::Done, Some(T1_MS)));
    assert!(t.take_changed());
    // The same notification, attached and then delivered: no change.
    let text = notification("a7", "c1", "failed", "late copy");
    t.claude_line(&line(json!({ "type": "attachment", "uuid": "at1", "timestamp": T1, "attachment": { "type": "queued_command", "prompt": text } })));
    t.claude_line(&line(json!({ "type": "user", "uuid": "nu1", "timestamp": T1, "origin": { "kind": "task-notification" }, "message": { "role": "user", "content": text } })));
    assert_eq!(state_of(&t, "c1"), TaskState::Done);
    assert!(!t.take_changed());
}

#[test]
fn background_shells_and_their_ends() {
    let mut t = Tasks::default();
    t.claude_line(&call("b1", "Bash", json!({ "command": "npm run dev", "run_in_background": true })));
    t.claude_line(&result("b1", false, "Command running in background with ID: x1", json!({ "backgroundTaskId": "x1", "stdout": "" })));
    t.claude_line(&call("b2", "Bash", json!({ "command": "cargo test", "run_in_background": true })));
    t.claude_line(&result("b2", false, "Command running in background with ID: x2", json!({ "backgroundTaskId": "x2" })));
    // A foreground command that hit its timeout and was moved to the background.
    t.claude_line(&call("b3", "Bash", json!({ "command": "make all" })));
    t.claude_line(&call("b4", "Bash", json!({ "command": "ls" })));
    t.claude_line(&result("b3", false, "moved to the background (ID: x3)", json!({ "backgroundTaskId": "x3", "timedOutAfterMs": 120000 })));
    t.claude_line(&result("b4", false, "a\nb", json!({ "stdout": "a\nb" })));
    let ids: Vec<&str> = t.list().iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["b1", "b2", "b3"], "a plain foreground command is no task");
    let b3 = &t.list()[2];
    assert_eq!((b3.kind, b3.state, b3.background, b3.title.as_str(), b3.started_at), (Kind::Shell, TaskState::Running, true, "make all", Some(T0_MS)));

    t.claude_line(&enqueued(&notification("x2", "b2", "failed", "Background command \"cargo test\" failed with exit code 101")));
    assert_eq!(state_of(&t, "b2"), TaskState::Failed);

    // Stopped by the agent: killed, and the late "failed with exit code 144" does not change that.
    t.claude_line(&call("k1", "TaskStop", json!({ "task_id": "x1" })));
    t.claude_line(&result("k1", false, "Stopped", json!({ "task_id": "x1", "task_type": "local_bash", "message": "stopped", "command": "npm run dev" })));
    assert_eq!(state_of(&t, "b1"), TaskState::Killed);
    t.claude_line(&enqueued(&notification("x1", "b1", "failed", "Background command \"npm run dev\" failed with exit code 144")));
    assert_eq!(state_of(&t, "b1"), TaskState::Killed);

    // A refused stop kills nothing.
    t.claude_line(&call("k2", "TaskStop", json!({ "task_id": "x3" })));
    t.claude_line(&result("k2", true, "No task found", json!(null)));
    assert_eq!(state_of(&t, "b3"), TaskState::Running);
    t.claude_line(&enqueued(&notification("x3", "b3", "killed", "Background command \"make all\" was stopped")));
    assert_eq!(state_of(&t, "b3"), TaskState::Killed);
}

#[test]
fn monitors_are_shells_and_a_resumed_agent_runs_again() {
    let mut t = Tasks::default();
    t.claude_line(&call("m1", "Monitor", json!({ "command": "tail -f log", "description": "Watch the log" })));
    t.claude_line(&result("m1", false, "Monitor started", json!({ "taskId": "w1", "persistent": false })));
    assert_eq!((t.list()[0].kind, t.list()[0].title.as_str()), (Kind::Shell, "Monitor: Watch the log"));
    t.claude_line(&enqueued(&notification("w1", "m1", "completed", "Monitor \"Watch the log\" stream ended")));
    assert_eq!(state_of(&t, "m1"), TaskState::Done);

    t.claude_line(&call("c1", "Agent", json!({ "description": "Research", "run_in_background": true })));
    t.claude_line(&result("c1", false, "launched", json!({ "status": "async_launched", "agentId": "a1" })));
    t.claude_line(&enqueued(&notification("a1", "c1", "completed", "Agent \"Research\" finished")));
    assert_eq!(state_of(&t, "c1"), TaskState::Done);
    t.claude_line(&call("s1", "SendMessage", json!({ "to": "a1", "message": "more" })));
    t.claude_line(&result("s1", false, "sent", json!({ "success": true, "resumedAgentId": "a1" })));
    assert_eq!((state_of(&t, "c1"), t.list()[1].ended_at), (TaskState::Running, None));
    // Its next notification names the SendMessage call, and the agent by its id.
    t.claude_line(&enqueued(&notification("a1", "s1", "completed", "Agent \"Research\" finished")));
    assert_eq!(state_of(&t, "c1"), TaskState::Done);
}

#[test]
fn keeps_the_running_and_the_last_finished() {
    let mut t = Tasks::default();
    for i in 0..30 {
        t.claude_line(&call(&format!("b{i}"), "Bash", json!({ "command": format!("job {i}"), "run_in_background": true })));
        t.claude_line(&result(&format!("b{i}"), false, "bg", json!({ "backgroundTaskId": format!("x{i}") })));
    }
    for i in 0..25 {
        t.claude_line(&enqueued(&notification(&format!("x{i}"), &format!("b{i}"), "completed", "done")));
    }
    let running = t.list().iter().filter(|x| x.state == TaskState::Running).count();
    let finished: Vec<&str> = t.list().iter().filter(|x| x.state != TaskState::Running).map(|x| x.id.as_str()).collect();
    assert_eq!(running, 5);
    assert_eq!(finished.len(), FINISHED_KEPT);
    assert!(!finished.contains(&"b4") && finished.contains(&"b5") && finished.contains(&"b24"), "the oldest finished went: {finished:?}");

    // Running ones are capped too, oldest first.
    let mut t = Tasks::default();
    for i in 0..RUNNING_MAX + 3 {
        t.claude_line(&call(&format!("r{i}"), "Agent", json!({ "description": format!("agent {i}") })));
    }
    assert_eq!(t.list().len(), RUNNING_MAX);
    assert_eq!(t.list()[0].id, "r3");
}

#[test]
fn the_json_shape_and_order() {
    let mut t = Tasks::default();
    assert_eq!(t.json(), None, "no tasks: no field");
    t.claude_line(&call("c1", "Agent", json!({ "description": "Review", "subagent_type": "reviewer" })));
    t.claude_line(&result("c1", false, "ok", json!({ "status": "completed" })));
    let token = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    let long = format!("curl -H 'Authorization: token {token}' https://example.com/{}\n  && echo   done", "x".repeat(300));
    t.claude_line(&call("b1", "Bash", json!({ "command": long, "run_in_background": true })));
    let v = t.json().unwrap();
    let arr = v.as_array().unwrap();
    assert_eq!(arr[0]["id"], "b1", "running first");
    assert_eq!(arr[1], json!({ "id": "c1", "kind": "subagent", "title": "Review (reviewer)", "state": "done", "startedAt": T0_MS, "endedAt": T1_MS }));
    let shell = arr[0].as_object().unwrap();
    let mut keys: Vec<&str> = shell.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["background", "id", "kind", "startedAt", "state", "title"]);
    assert_eq!((shell["kind"].as_str(), shell["state"].as_str(), shell["background"].as_bool()), (Some("shell"), Some("running"), Some(true)));
    let title = shell["title"].as_str().unwrap();
    assert!(!title.contains(&token), "redacted: {title}");
    assert!(!title.contains('\n') && title.chars().count() <= TITLE_MAX && title.ends_with('…'), "{title}");
}

#[test]
fn a_stop_with_no_background_work_settles_what_still_runs() {
    let mut t = Tasks::default();
    t.claude_line(&call("b1", "Bash", json!({ "command": "sleep 100", "run_in_background": true })));
    t.claude_line(&call("c1", "Agent", json!({ "description": "Old" })));
    t.claude_line(&result("c1", true, "error", json!(null)));
    t.take_changed();
    t.settle(T1_MS + 5);
    assert_eq!((state_of(&t, "b1"), t.list()[0].ended_at), (TaskState::Done, Some(T1_MS + 5)));
    assert_eq!(state_of(&t, "c1"), TaskState::Failed, "a finished task keeps its end");
    assert!(t.take_changed());
    t.settle(T1_MS + 9);
    assert!(!t.take_changed());
}

#[test]
fn sidechain_records_and_quoted_notifications_are_not_tasks() {
    let mut t = Tasks::default();
    let mut v: Value = serde_json::from_slice(&call("c1", "Agent", json!({ "description": "x" }))).unwrap();
    v["isSidechain"] = true.into();
    t.claude_line(&line(v));
    assert!(t.list().is_empty());
    t.claude_line(&call("b1", "Bash", json!({ "command": "sleep 1", "run_in_background": true })));
    // A tool result that quotes a notification (a file that was read) is not one.
    t.claude_line(&result("r1", false, &notification("", "b1", "completed", "quoted"), json!({})));
    t.claude_line(&line(json!({ "type": "user", "uuid": "u9", "message": { "content": format!("look: {}", notification("", "b1", "completed", "q")) } })));
    assert_eq!(state_of(&t, "b1"), TaskState::Running);
}

// ── Antigravity ─────────────────────────────────────────────────────────────

fn step(i: u64, ty: &str, content: &str) -> Vec<u8> {
    line(json!({ "step_index": i, "type": ty, "status": "DONE", "source": "MODEL", "created_at": T1, "content": content }))
}

fn bg_step(i: u64, id: &str, desc: &str) -> Vec<u8> {
    line(json!({ "step_index": i, "type": "GENERIC", "status": "RUNNING", "source": "MODEL", "created_at": T1,
                 "content": format!("Created At: 2026-01-02T05:04:05+02:00\nTool is running as a background task with task id: {id}\nTask Description: {desc}\nTask logs are available at: file:///tmp/x.log") }))
}

fn sys(i: u64, sender: &str, body: &str) -> Vec<u8> {
    step(i, "SYSTEM_MESSAGE", &format!("The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-01-02T03:05:05Z sender={sender} priority=MESSAGE_PRIORITY_HIGH content={body} </SYSTEM_MESSAGE>"))
}

#[test]
fn antigravity_background_commands() {
    let mut t = Tasks::default();
    t.antigravity_line(&bg_step(3, "conv/task-3", "npm test"));
    t.antigravity_line(&bg_step(3, "conv/task-3", "npm test")); // the step written again
    t.antigravity_line(&bg_step(5, "conv/task-5", "cargo build"));
    t.antigravity_line(&bg_step(6, "conv/task-6", "Timer: 45s, Prompt: check the build"));
    t.antigravity_line(&bg_step(7, "conv/task-7", "sleep 600"));
    t.antigravity_line(&bg_step(8, "conv/task-8", "python serve.py"));
    let ids: Vec<&str> = t.list().iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["conv/task-3", "conv/task-5", "conv/task-7", "conv/task-8"], "timers are not commands");
    let first = &t.list()[0];
    assert_eq!((first.kind, first.state, first.title.as_str(), first.background, first.started_at), (Kind::Shell, TaskState::Running, "npm test", true, Some(T0_MS)));

    // Progress is no end; a finish carries its exit code.
    t.antigravity_line(&sys(9, "conv/task-5", "Background command is still running after 120s: cargo build"));
    assert_eq!(state_of(&t, "conv/task-5"), TaskState::Running);
    t.antigravity_line(&sys(10, "conv/task-3", "Task id \"conv/task-3\" finished with result: Duration: 10s Command exited with code 0. Command output: ok"));
    t.antigravity_line(&sys(11, "conv/task-5", "Task id \"conv/task-5\" finished with result: The tool's output was truncated. Duration: 1m Command exited with code 101."));
    assert_eq!((state_of(&t, "conv/task-3"), state_of(&t, "conv/task-5")), (TaskState::Done, TaskState::Failed));
    assert_eq!(t.list()[0].ended_at, Some(T1_MS));

    // manage_task kill, with the arguments JSON-encoded as Antigravity stores them.
    t.antigravity_line(&line(json!({ "step_index": 12, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": T1,
        "tool_calls": [{ "name": "manage_task", "args": { "Action": "\"kill\"", "TaskId": "\"conv/task-7\"" } }] })));
    assert_eq!(state_of(&t, "conv/task-7"), TaskState::Killed);

    t.antigravity_line(&sys(13, "system", "[Notice] All your subagents and background tasks have been stopped due to server restart."));
    assert_eq!(state_of(&t, "conv/task-8"), TaskState::Killed);
    assert_eq!(state_of(&t, "conv/task-3"), TaskState::Done);
}
