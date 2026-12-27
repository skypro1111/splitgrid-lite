//! Google Antigravity's (`agy`) hook payloads, read as Claude Code's, so the
//! activity machine, resume and notifications need nothing of their own.
//!
//! Antigravity sends camelCase JSON (`conversationId`, `hookEventName`,
//! `toolCall`) and has no prompt-submit or notification event. The event is
//! taken from the payload rather than the helper's argument:
//!   • the first `PreInvocation` of a turn (`invocationNum` 0) is the prompt,
//!     later ones and `PostToolUse` are work;
//!   • `PreToolUse` (installed for `ask_question` only) is Claude's
//!     AskUserQuestion: the agent waits on the user;
//!   • the CLI's `title` command state (snake_case, no `hookEventName`) is a
//!     permission prompt while `tool_confirmation_pending` is set, and
//!     otherwise says a shown approval was answered;
//!   • `Stop` is Done after a normal end; a cancel or an error is back at the
//!     prompt (Claude's idle notification), and unfinished background work keeps
//!     it working (Claude's `background_tasks`).
//!
//! Sessions follow `rootConversationId`; a subagent's own conversation comes as
//! Claude's `agent_id`. The final reply, which the payload lacks, is read from
//! the tail of its transcript.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use serde_json::{Map, Value, json};

/// How much of a transcript's end is read for the final reply.
const TAIL_BYTES: u64 = 256 * 1024;

/// Whether the payload is Antigravity's: a hook's, or the CLI's title state.
pub fn is_antigravity(payload: &Value) -> bool {
    (payload.get("hookEventName").is_some() && payload.get("conversationId").is_some()) || is_cli_state(payload)
}

fn is_cli_state(payload: &Value) -> bool {
    payload.get("agent_state").is_some() && payload.get("conversation_id").is_some() && payload.get("hookEventName").is_none()
}

/// The CLI's state, sent by its `title` command on every change: a permission
/// prompt while a tool approval shows, else word that none does.
fn cli_state(payload: &Value, home: &Path) -> Option<(&'static str, Value)> {
    let s = |k: &str| payload.get(k).and_then(Value::as_str);
    let session = s("conversation_id").filter(|c| !c.is_empty())?;
    let mut out = json!({ "session_id": session });
    if let Some(t) = s("transcript_path") {
        out["transcript_path"] = t.into();
    }
    if let Some(c) = s("cwd").or_else(|| s("workspace")).filter(|c| !c.is_empty()) {
        out["cwd"] = c.into();
    }
    if payload.get("tool_confirmation_pending").and_then(Value::as_bool) != Some(true) {
        out["hook_event_name"] = "PermissionResolved".into();
        return Some(("tool", out));
    }
    out["hook_event_name"] = "Notification".into();
    out["notification_type"] = "permission_prompt".into();
    out["message"] = "Antigravity needs your permission".into();
    if let Some((tool, args)) = s("transcript_path").and_then(|t| last_tool_call(Path::new(t), session, home)) {
        out["tool_name"] = tool.into();
        out["tool_input"] = tool_input(&args);
    }
    Some(("notification", out))
}

/// The event and payload as Claude Code would have sent them; None when the
/// payload isn't Antigravity's or its event is one Lite doesn't follow.
pub fn normalize(payload: &Value, home: &Path) -> Option<(&'static str, Value)> {
    if !is_antigravity(payload) {
        return None;
    }
    if is_cli_state(payload) {
        return cli_state(payload, home);
    }
    let s = |k: &str| payload.get(k).and_then(Value::as_str);
    let conversation = s("conversationId")?;
    let root = s("rootConversationId").filter(|r| !r.is_empty()).unwrap_or(conversation);
    let mut out = Map::new();
    out.insert("session_id".into(), root.into());
    if root != conversation {
        out.insert("agent_id".into(), conversation.into());
    }
    if let Some(v) = s("cwd") {
        out.insert("cwd".into(), v.into());
    }
    if root == conversation
        && let Some(v) = s("transcriptPath")
    {
        out.insert("transcript_path".into(), v.into());
    }
    let (event, name) = match s("hookEventName")? {
        "SessionStart" => ("session-start", "SessionStart"),
        "PreInvocation" if payload.get("invocationNum").and_then(Value::as_u64) == Some(0) => ("prompt", "UserPromptSubmit"),
        "PreInvocation" | "PostInvocation" => ("tool", "PreInvocation"),
        event @ ("PreToolUse" | "PostToolUse") => {
            let call = payload.get("toolCall");
            let args = call.and_then(|c| c.get("args")).cloned().unwrap_or(Value::Null);
            match call.and_then(|c| c.get("name")).and_then(Value::as_str) {
                Some("ask_question") => {
                    out.insert("tool_name".into(), "AskUserQuestion".into());
                    out.insert("tool_input".into(), question_input(&args));
                }
                Some(tool) => {
                    out.insert("tool_name".into(), tool.into());
                    out.insert("tool_input".into(), args);
                }
                None => {
                    out.insert("tool_input".into(), args);
                }
            }
            ("tool", if event == "PreToolUse" { "PreToolUse" } else { "PostToolUse" })
        }
        "Stop" => match s("terminationReason").unwrap_or_default() {
            "USER_CANCELED" | "ERROR" => {
                out.insert("notification_type".into(), "idle_prompt".into());
                ("notification", "Notification")
            }
            _ => {
                if payload.get("fullyIdle").and_then(Value::as_bool) == Some(false) {
                    out.insert("background_tasks".into(), json!([{ "type": "subagent" }]));
                } else if let Some(reply) = s("transcriptPath").and_then(|t| final_reply(Path::new(t), conversation, home)) {
                    out.insert("last_assistant_message".into(), reply.into());
                }
                ("stop", "Stop")
            }
        },
        _ => return None,
    };
    out.insert("hook_event_name".into(), name.into());
    Some((event, Value::Object(out)))
}

/// The tail of an Antigravity transcript (JSON lines). Only a `.jsonl` under
/// `~/.gemini` is read: the path comes from a request that carries no token.
/// When `agy` reports `~/.gemini/antigravity/brain/…` for a CLI session whose
/// logs live under `antigravity-cli`, falls back to the session's own log under
/// `~/.gemini/<app>/brain/<session>/.system_generated/logs/`.
fn transcript_tail(transcript: &Path, session: &str, home: &Path) -> Option<String> {
    let gemini = home.join(".gemini").canonicalize().ok()?;
    let mut path = match transcript.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            let under_gemini = transcript.starts_with(home.join(".gemini")) || transcript.starts_with(&gemini);
            if !under_gemini || transcript.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                return None;
            }
            crate::remote::messages::find_transcript("antigravity", session, home)?.canonicalize().ok()?
        }
    };
    if path.file_name().and_then(|n| n.to_str()) == Some("transcript.jsonl")
        && let Ok(full) = path.with_file_name("transcript_full.jsonl").canonicalize()
        && full.starts_with(&gemini)
    {
        path = full;
    }
    if !path.starts_with(&gemini) || path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return None;
    }
    let mut file = std::fs::File::open(&path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The last model reply with text in a transcript.
fn final_reply(transcript: &Path, session: &str, home: &Path) -> Option<String> {
    last_reply(&transcript_tail(transcript, session, home)?)
}

/// The last tool call in a transcript (the one awaiting approval): name and arguments.
fn last_tool_call(transcript: &Path, session: &str, home: &Path) -> Option<(String, Value)> {
    let text = transcript_tail(transcript, session, home)?;
    text.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|step| {
        let call = step.get("tool_calls")?.as_array()?.last()?.clone();
        Some((call.get("name")?.as_str()?.to_owned(), call.get("args").cloned().unwrap_or(Value::Null)))
    })
}

/// `ask_question` arguments in AskUserQuestion's shape (options as labels, `is_multi_select` as `multiSelect`).
fn question_input(args: &Value) -> Value {
    let question = |q: &Value| {
        let options: Vec<Value> = q.get("options").and_then(Value::as_array).map(|o| o.iter().filter_map(Value::as_str).map(|l| json!({ "label": l })).collect()).unwrap_or_default();
        let multi = q.get("is_multi_select").and_then(Value::as_bool).unwrap_or(false);
        json!({ "question": q.get("question").cloned().unwrap_or(Value::Null), "options": options, "multiSelect": multi })
    };
    json!({ "questions": args.get("questions").and_then(Value::as_array).map(|qs| qs.iter().map(question).collect::<Vec<_>>()).unwrap_or_default() })
}

/// A tool call's arguments under the keys Lite's one-line summary reads.
fn tool_input(args: &Value) -> Value {
    let s = |k: &str| args.get(k).and_then(Value::as_str);
    if let Some(command) = s("CommandLine") {
        json!({ "command": command })
    } else if let Some(path) = s("Path").or(s("AbsolutePath")).or(s("TargetFile")) {
        json!({ "file_path": path })
    } else if let Some(url) = s("Url") {
        json!({ "url": url })
    } else {
        json!({})
    }
}

fn last_reply(text: &str) -> Option<String> {
    text.lines().rev().filter_map(|line| serde_json::from_str::<Value>(line).ok()).find_map(|step| {
        let reply = step.get("type").and_then(Value::as_str) == Some("PLANNER_RESPONSE");
        let content = step.get("content").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty());
        reply.then_some(content).flatten().map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(event: &str) -> Value {
        json!({ "conversationId": "c1", "rootConversationId": "c1", "hookEventName": event, "cwd": "/w", "transcriptPath": "/nowhere/t.jsonl" })
    }

    fn with(mut v: Value, extra: Value) -> Value {
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        v
    }

    fn norm(v: &Value) -> Option<(&'static str, Value)> {
        normalize(v, Path::new("/nowhere"))
    }

    #[test]
    fn claude_payloads_are_left_alone() {
        assert!(norm(&json!({ "session_id": "s", "hook_event_name": "Stop" })).is_none());
    }

    #[test]
    fn a_turn_reads_as_claudes() {
        let (e, p) = norm(&base("SessionStart")).unwrap();
        assert_eq!((e, p["hook_event_name"].as_str(), p["session_id"].as_str(), p["cwd"].as_str()), ("session-start", Some("SessionStart"), Some("c1"), Some("/w")));
        assert_eq!(p["transcript_path"], "/nowhere/t.jsonl");

        let (e, p) = norm(&with(base("PreInvocation"), json!({ "invocationNum": 0 }))).unwrap();
        assert_eq!((e, p["hook_event_name"].as_str()), ("prompt", Some("UserPromptSubmit")));
        let (e, _) = norm(&with(base("PreInvocation"), json!({ "invocationNum": 2 }))).unwrap();
        assert_eq!(e, "tool");

        let call = json!({ "toolCall": { "id": "x", "name": "run_command", "args": { "CommandLine": "npm test" } } });
        let (e, p) = norm(&with(base("PostToolUse"), call)).unwrap();
        assert_eq!((e, p["tool_name"].as_str(), &p["tool_input"]["CommandLine"]), ("tool", Some("run_command"), &json!("npm test")));

        let (e, p) = norm(&with(base("Stop"), json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": true }))).unwrap();
        assert_eq!((e, p["hook_event_name"].as_str()), ("stop", Some("Stop")));
        assert!(p.get("background_tasks").is_none() && p.get("notification_type").is_none());
        assert!(p.get("agent_id").is_none());
        assert!(norm(&base("SomethingNew")).is_none());
    }

    #[test]
    fn a_cancel_is_back_at_the_prompt_and_background_work_keeps_it_working() {
        for reason in ["USER_CANCELED", "ERROR"] {
            let (e, p) = norm(&with(base("Stop"), json!({ "terminationReason": reason }))).unwrap();
            assert_eq!((e, p["notification_type"].as_str()), ("notification", Some("idle_prompt")), "{reason}");
        }
        let (e, p) = norm(&with(base("Stop"), json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": false }))).unwrap();
        assert_eq!((e, p["background_tasks"][0]["type"].as_str()), ("stop", Some("subagent")));
    }

    #[test]
    fn the_activity_machine_follows_a_turn() {
        use crate::agent::activity::{State, apply, hook_event};
        let turn = [
            base("SessionStart"),
            with(base("PreInvocation"), json!({ "invocationNum": 0 })),
            with(base("PostToolUse"), json!({ "toolCall": { "name": "run_command", "args": {} } })),
            with(base("PreInvocation"), json!({ "invocationNum": 1 })),
            with(base("Stop"), json!({ "terminationReason": "NO_TOOL_CALL", "fullyIdle": true })),
        ];
        let mut cur = None;
        let mut states = Vec::new();
        for (i, raw) in turn.iter().enumerate() {
            let (event, payload) = norm(raw).unwrap();
            let step = apply(cur.as_ref(), hook_event(event).unwrap(), &payload, i as u64 + 1).unwrap();
            states.push(step.next.state);
            cur = Some(step.next);
        }
        assert_eq!(states, [State::Ready, State::Working, State::Working, State::Working, State::Idle]);

        // Cancelled mid-turn: back at the prompt, nothing announced as done.
        let w = apply(cur.as_ref(), hook_event("prompt").unwrap(), &norm(&turn[1]).unwrap().1, 10).unwrap().next;
        let (event, payload) = norm(&with(base("Stop"), json!({ "terminationReason": "USER_CANCELED" }))).unwrap();
        assert_eq!(apply(Some(&w), hook_event(event).unwrap(), &payload, 11).unwrap().next.state, State::Ready);
    }

    #[test]
    fn a_question_waits_on_the_user_until_answered() {
        use crate::agent::activity::{State, apply, hook_event};
        let questions = json!([{ "question": "Red or blue?", "options": ["Red", "Blue"] }, { "question": "Pets?", "options": ["Cat"], "is_multi_select": true }]);
        let call = json!({ "toolCall": { "name": "ask_question", "args": { "questions": questions } } });
        let (e, p) = norm(&with(base("PreToolUse"), call.clone())).unwrap();
        assert_eq!((e, p["hook_event_name"].as_str(), p["tool_name"].as_str()), ("tool", Some("PreToolUse"), Some("AskUserQuestion")));
        assert_eq!(p["tool_input"]["questions"][0]["options"][1]["label"], "Blue");
        assert_eq!((p["tool_input"]["questions"][0]["multiSelect"].as_bool(), p["tool_input"]["questions"][1]["multiSelect"].as_bool()), (Some(false), Some(true)));

        let prompt = norm(&with(base("PreInvocation"), json!({ "invocationNum": 0 }))).unwrap().1;
        let w = apply(None, hook_event("prompt").unwrap(), &prompt, 1).unwrap().next;
        let step = apply(Some(&w), hook_event(e).unwrap(), &p, 2).unwrap();
        assert_eq!(step.emit, Some((State::Waiting, Some("Red or blue? Red / Blue (+1 more)".into()))));
        // The CLI's state meanwhile shows no approval: still waiting on the answer.
        let idle_state = json!({ "agent_state": "tool_use", "conversation_id": "c1" });
        let (e2, p2) = norm(&idle_state).unwrap();
        assert!(apply(Some(&step.next), hook_event(e2).unwrap(), &p2, 3).is_none());
        let (e3, p3) = norm(&with(base("PostToolUse"), call)).unwrap();
        assert_eq!(apply(Some(&step.next), hook_event(e3).unwrap(), &p3, 4).unwrap().next.state, State::Working);
    }

    #[test]
    fn the_cli_state_shows_an_approval_as_a_permission_wait() {
        use crate::agent::activity::{State, apply, hook_event};
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let dir = home.join(".gemini/antigravity-cli/brain/c1/.system_generated/logs");
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("transcript_full.jsonl");
        let run = json!({ "type": "PLANNER_RESPONSE", "tool_calls": [{ "name": "run_command", "args": { "CommandLine": "rm -rf build" } }] });
        std::fs::write(&t, format!("{run}\n")).unwrap();
        let state = |pending: bool| {
            let mut v = json!({ "agent_state": "tool_use", "conversation_id": "c1", "transcript_path": t, "email": "x@example.com" });
            if pending {
                v["tool_confirmation_pending"] = true.into();
            }
            v
        };
        let (e, p) = normalize(&state(true), home).unwrap();
        assert_eq!((e, p["notification_type"].as_str(), &p["tool_input"]["command"]), ("notification", Some("permission_prompt"), &json!("rm -rf build")));
        assert!(p.get("email").is_none(), "only what Lite needs is passed on");

        let prompt = json!({ "session_id": "c1", "hook_event_name": "UserPromptSubmit" });
        let w = apply(None, hook_event("prompt").unwrap(), &prompt, 1).unwrap().next;
        let waiting = apply(Some(&w), hook_event(e).unwrap(), &p, 2).unwrap();
        assert_eq!(waiting.emit, Some((State::Waiting, Some("Allow run_command: rm -rf build?".into()))));
        let (e, p) = normalize(&state(false), home).unwrap();
        assert_eq!(apply(Some(&waiting.next), hook_event(e).unwrap(), &p, 3).unwrap().next.state, State::Working);
        // No approval and not waiting: nothing to do (an idle agent stays idle).
        assert!(apply(Some(&w), hook_event(e).unwrap(), &p, 4).is_none());
        // Before a conversation: nothing.
        assert!(normalize(&json!({ "agent_state": "idle", "conversation_id": "" }), home).is_none());
    }

    #[test]
    fn cli_state_adopts_and_switches_resumed_conversations_without_a_prompt() {
        use crate::agent::activity::{State, apply, hook_event};
        let idle = |cid: &str| json!({ "agent_state": "idle", "conversation_id": cid, "transcript_path": "/nowhere/t.jsonl", "cwd": "/w" });

        // Fresh pane (no prior hook): `/resume c1` reports c1 via title state and adopts it in Ready without emitting.
        let (e1, p1) = norm(&idle("c1")).unwrap();
        assert_eq!(p1["cwd"], "/w");
        let s1 = apply(None, hook_event(e1).unwrap(), &p1, 1).unwrap();
        assert_eq!((s1.next.session.as_deref(), s1.next.state, s1.emit), (Some("c1"), State::Ready, None));

        // Same conversation still idle: no-op.
        assert!(apply(Some(&s1.next), hook_event(e1).unwrap(), &p1, 2).is_none());

        // Switching to another conversation (`/resume c2`) from Idle/Done switches the tracked session back to Ready.
        let done = apply(Some(&s1.next), hook_event("stop").unwrap(), &json!({ "session_id": "c1", "last_assistant_message": "Done" }), 3).unwrap().next;
        assert_eq!(done.state, State::Idle);
        let (e2, p2) = norm(&idle("c2")).unwrap();
        let s2 = apply(Some(&done), hook_event(e2).unwrap(), &p2, 4).unwrap();
        assert_eq!((s2.next.session.as_deref(), s2.next.state), (Some("c2"), State::Ready));
    }

    #[test]
    fn a_subagent_reports_under_its_root() {
        let v = json!({ "conversationId": "sub", "rootConversationId": "root", "hookEventName": "PostToolUse", "transcriptPath": "/sub/transcript.jsonl" });
        let (_, p) = norm(&v).unwrap();
        assert_eq!((p["session_id"].as_str(), p["agent_id"].as_str()), (Some("root"), Some("sub")));
        assert!(p.get("transcript_path").is_none(), "a subagent's transcript must not replace its root's");
    }

    #[test]
    fn the_final_reply_comes_from_the_transcript_under_gemini_only() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let dir = home.join(".gemini/antigravity-cli/brain/c1/.system_generated/logs");
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            json!({ "type": "USER_INPUT", "content": "hi" }),
            json!({ "type": "PLANNER_RESPONSE", "content": "All **green**." }),
            json!({ "type": "PLANNER_RESPONSE", "tool_calls": [{ "name": "run_command" }] }),
            json!({ "type": "GENERIC", "content": "Command output" }),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let t = dir.join("transcript_full.jsonl");
        std::fs::write(&t, &text).unwrap();
        let stop = json!({ "conversationId": "c1", "hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL", "transcriptPath": t });
        let (_, p) = normalize(&stop, home).unwrap();
        assert_eq!(p["last_assistant_message"], "All **green**.");

        // Anywhere else, or not a transcript: not read.
        let outside = home.join("t.jsonl");
        std::fs::write(&outside, &text).unwrap();
        let notes = dir.join("notes.txt");
        std::fs::write(&notes, &text).unwrap();
        for path in [outside, notes] {
            let stop = with(stop.clone(), json!({ "transcriptPath": path }));
            assert!(normalize(&stop, home).unwrap().1.get("last_assistant_message").is_none(), "{path:?}");
        }

        // agy's CLI title state sometimes reports `~/.gemini/antigravity/brain/…` when logs live in `antigravity-cli`.
        let wrong_app = home.join(".gemini/antigravity/brain/c1/.system_generated/logs/transcript.jsonl");
        let stop_wrong = with(stop, json!({ "transcriptPath": wrong_app }));
        assert_eq!(normalize(&stop_wrong, home).unwrap().1["last_assistant_message"], "All **green**.");
        let state_wrong = json!({
            "agent_state": "tool_use",
            "conversation_id": "c1",
            "transcript_path": home.join(".gemini/antigravity/brain/c1/.system_generated/logs/transcript.jsonl"),
            "tool_confirmation_pending": true,
        });
        assert_eq!(normalize(&state_wrong, home).unwrap().1["tool_name"], "run_command");

        // Compact `transcript.jsonl` upgrades to sibling `transcript_full.jsonl` when present.
        let compact = dir.join("transcript.jsonl");
        std::fs::write(&compact, "{\"type\":\"PLANNER_RESPONSE\",\"content\":\"<truncated 99 bytes>\"}\n").unwrap();
        let stop_compact = with(json!({ "conversationId": "c1", "hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL" }), json!({ "transcriptPath": compact }));
        assert_eq!(normalize(&stop_compact, home).unwrap().1["last_assistant_message"], "All **green**.");
    }
}
