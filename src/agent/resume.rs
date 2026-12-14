//! The last agent session a terminal ran, kept in its container
//! (`content.agentResume`) so that after the shell is gone (a reboot, a closed
//! session) the pane's header offers to resume it: `claude --resume <id>` in
//! the directory it ran in. Learnt from the agent's lifecycle hooks, which
//! carry `session_id` and `cwd`.
//!
//! An agent started through a wrapper (an alias or shell function such as
//! `ccc`, which sets up its environment and passes its arguments on) is
//! resumed through the same wrapper: the launcher is the program of the line
//! typed at the prompt that started it. The setting `RESUME_SETTING` (a
//! template with `{id}`) overrides both for Claude.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The key in the container's content.
pub const KEY: &str = "agentResume";

/// The app setting with the user's own resume command for Claude, `{id}` for the session.
pub const RESUME_SETTING: &str = "claudeResumeCommand";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Resume {
    /// "claude", "codex" or "agy" (Antigravity).
    pub agent: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The wrapper the agent was started through (`ccc`); None for the agent itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<String>,
}

impl Resume {
    /// From a hook's payload, when it is about `tracked`: the session the
    /// terminal's activity follows (a nested `claude -p` reports another one).
    pub fn from_hook(payload: &Value, tracked: Option<&str>) -> Option<Self> {
        let sid = payload.get("session_id").and_then(Value::as_str).filter(|s| is_session_id(s))?;
        if tracked.is_some_and(|t| t != sid) {
            return None;
        }
        let transcript = payload.get("transcript_path").and_then(Value::as_str).unwrap_or_default();
        let agent = if transcript.contains("/.codex/") {
            "codex"
        } else if transcript.contains("/.gemini/") {
            "agy"
        } else {
            "claude"
        };
        let cwd = payload.get("cwd").and_then(Value::as_str).filter(|c| !c.is_empty()).map(str::to_owned);
        Some(Resume { agent: agent.into(), session_id: sid.into(), cwd, launcher: None })
    }

    /// Whether the hook is the start of a new agent process (not a `/clear` or a
    /// compaction inside a running one): the line just typed at the prompt
    /// started it.
    pub fn is_launch(payload: &Value) -> bool {
        payload.get("hook_event_name").and_then(Value::as_str) == Some("SessionStart")
            && payload.get("source").and_then(Value::as_str).is_none_or(|s| s == "startup" || s == "resume")
    }

    pub fn load(content_extra: &serde_json::Map<String, Value>) -> Option<Self> {
        serde_json::from_value(content_extra.get(KEY)?.clone()).ok()
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// The line to type at the shell's prompt: back into the session's
    /// directory when the shell is elsewhere, then the agent's resume, through
    /// the user's template (Claude's, with `{id}`), else its launcher.
    pub fn command(&self, shell_cwd: Option<&str>, template: Option<&str>) -> String {
        let template = template.map(str::trim).filter(|t| self.agent == "claude" && t.contains("{id}"));
        let resume = match (template, self.agent.as_str()) {
            (Some(t), _) => t.replace("{id}", &self.session_id),
            (None, "codex") => format!("{} resume {}", self.launcher.as_deref().unwrap_or("codex"), self.session_id),
            (None, "agy") => format!("{} --conversation {}", self.launcher.as_deref().unwrap_or("agy"), self.session_id),
            (None, _) => format!("{} --resume {}", self.launcher.as_deref().unwrap_or("claude"), self.session_id),
        };
        match self.cwd.as_deref() {
            Some(cwd) if shell_cwd != Some(cwd) => format!("cd {} && {resume}", shell_quote(cwd)),
            _ => resume,
        }
    }
}

/// The wrapper `line` (typed at the prompt) starts `agent` through: its
/// program, when that is not the agent itself. `cd x && ccc "fix it"` → ccc.
/// None for the agent itself, or a line that doesn't read as a plain command.
pub fn launcher_of(line: &str, agent: &str) -> Option<String> {
    // The last command of a `&&` / `||` / `;` chain.
    let last = line.rsplit(['&', '|', ';']).next()?.trim();
    let mut words = last.split_whitespace().skip_while(|w| w.split_once('=').is_some_and(|(k, _)| is_name(k)));
    let program = words.next()?;
    let base = |w: &str| w.trim_matches(['"', '\'']).rsplit('/').next().unwrap_or_default().to_owned();
    // Runners that start the agent by name (npx, env…) mention it too.
    let mentions_agent = std::iter::once(program).chain(words).any(|w| base(w) == agent || w.contains("claude-code"));
    if mentions_agent || !program.chars().all(|c| c.is_ascii_alphanumeric() || "._-+/~".contains(c)) {
        return None;
    }
    const NOT_LAUNCHERS: [&str; 10] = ["cd", "exec", "command", "builtin", "env", "nohup", "time", "noglob", "sudo", "source"];
    (!NOT_LAUNCHERS.contains(&program)).then(|| program.to_owned())
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !s.starts_with(|c: char| c.is_ascii_digit())
}

/// The agent a command line runs, and whether it is a one-shot run that
/// leaves nothing to come back to (`claude -p`, `codex exec`).
fn agent_run(command: &str) -> Option<(&'static str, bool)> {
    let mut words = command.split_whitespace();
    let base = |w: &str| w.rsplit('/').next().unwrap_or_default().to_owned();
    let mut program = base(words.next()?);
    // An npm install runs the script under node: `node …/claude-code/cli.js`.
    if program == "node" || program == "bun" {
        let script = words.next()?;
        program = if script.contains("claude-code") { "claude".into() } else { base(script).trim_end_matches(".js").to_owned() };
    }
    let args: Vec<&str> = words.collect();
    match program.as_str() {
        "claude" => Some(("claude", args.iter().any(|a| *a == "-p" || *a == "--print"))),
        "codex" => Some(("codex", args.iter().find(|a| !a.starts_with('-')).is_some_and(|a| *a == "exec" || *a == "e"))),
        "agy" => Some(("agy", args.iter().any(|a| matches!(*a, "-p" | "--print" | "--prompt")))),
        _ => None,
    }
}

/// Whether the agents in a terminal's process tree (its `ps` command lines)
/// are all one-shot runs. False when there is none, as when it already exited.
pub fn only_one_shot<'a>(commands: impl IntoIterator<Item = &'a str>) -> bool {
    let mut runs = commands.into_iter().filter_map(agent_run).peekable();
    runs.peek().is_some() && runs.all(|(_, one_shot)| one_shot)
}

/// Session ids are UUIDs: anything else is not typed into a shell.
fn is_session_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(crate) fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+,@%:".contains(c)) {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SID: &str = "d9bd3e43-295a-41b3-9e9b-632354bd0df6";

    #[test]
    fn learns_claude_sessions_from_hooks_and_skips_nested_ones() {
        let p = json!({ "session_id": SID, "cwd": "/Users/me/my repo", "transcript_path": "/Users/me/.claude/projects/x/y.jsonl" });
        let r = Resume::from_hook(&p, Some(SID)).unwrap();
        assert_eq!(r, Resume { agent: "claude".into(), session_id: SID.into(), cwd: Some("/Users/me/my repo".into()), launcher: None });
        assert_eq!(Resume::from_hook(&p, Some("another")), None, "a nested claude -p");
        assert!(Resume::from_hook(&p, None).is_some());
        assert_eq!(Resume::from_hook(&json!({ "session_id": "x; rm -rf ~" }), None), None);
        assert_eq!(Resume::from_hook(&json!({}), None), None);
    }

    #[test]
    fn the_command_goes_back_to_the_sessions_directory() {
        let r = Resume { agent: "claude".into(), session_id: SID.into(), cwd: Some("/Users/me/my repo".into()), launcher: None };
        assert_eq!(r.command(Some("/Users/me/my repo"), None), format!("claude --resume {SID}"));
        assert_eq!(r.command(Some("/tmp"), None), format!("cd '/Users/me/my repo' && claude --resume {SID}"));
        let codex = Resume { agent: "codex".into(), session_id: "abc".into(), cwd: Some("/srv/app".into()), launcher: None };
        assert_eq!(codex.command(None, None), "cd /srv/app && codex resume abc");
        let p = json!({ "session_id": "abc", "transcript_path": "/Users/me/.codex/sessions/a.jsonl" });
        assert_eq!(Resume::from_hook(&p, None).unwrap().agent, "codex");
    }

    #[test]
    fn antigravity_conversations_resume_with_agy() {
        let p = json!({ "session_id": SID, "cwd": "/srv/app", "transcript_path": "/Users/me/.gemini/antigravity-cli/brain/x/.system_generated/logs/transcript_full.jsonl" });
        let r = Resume::from_hook(&p, None).unwrap();
        assert_eq!(r.agent, "agy");
        assert_eq!(r.command(Some("/srv/app"), Some("ccc --resume {id}")), format!("agy --conversation {SID}"), "Claude's template is Claude's");
        assert!(only_one_shot(["zsh", "agy -p hello"]));
        assert!(only_one_shot(["zsh", "/Users/me/.local/bin/agy --prompt hi"]));
        assert!(!only_one_shot(["zsh", "agy --conversation abc"]));
    }

    #[test]
    fn one_shot_runs_are_told_from_interactive_sessions() {
        assert!(only_one_shot(["-zsh", "claude -p summarise this"]));
        assert!(only_one_shot(["/bin/zsh -l", "/Users/me/.local/bin/claude --print --output-format json hi"]));
        assert!(only_one_shot(["zsh", "codex exec fix the test"]));
        // An interactive agent, also while it runs a nested `claude -p`.
        assert!(!only_one_shot(["zsh", "claude"]));
        assert!(!only_one_shot(["zsh", "claude --resume abc", "claude -p nested"]));
        assert!(!only_one_shot(["zsh", "node /usr/local/lib/node_modules/@anthropic-ai/claude-code/cli.js"]));
        assert!(!only_one_shot(["zsh", "codex --model o3"]));
        // No agent in the tree (it exited): nothing to judge by.
        assert!(!only_one_shot(["zsh", "vim notes.md"]));
        assert!(!only_one_shot([]));
    }

    #[test]
    fn a_wrapper_is_resumed_through_itself() {
        assert_eq!(launcher_of("ccc", "claude").as_deref(), Some("ccc"));
        assert_eq!(launcher_of("cd ~/repo && ccc \"fix the bug\"", "claude").as_deref(), Some("ccc"));
        assert_eq!(launcher_of("FOO=1 ccc --model opus", "claude").as_deref(), Some("ccc"));
        assert_eq!(launcher_of("cx", "codex").as_deref(), Some("cx"));
        // The agent itself, or started by name through a runner.
        assert_eq!(launcher_of("claude", "claude"), None);
        assert_eq!(launcher_of("/Users/me/.local/bin/claude --resume x", "claude"), None);
        assert_eq!(launcher_of("npx @anthropic-ai/claude-code", "claude"), None);
        assert_eq!(launcher_of("env X=1 claude", "claude"), None);
        assert_eq!(launcher_of("cd /tmp", "claude"), None);
        assert_eq!(launcher_of("$(which ccc)", "claude"), None);

        let mut r = Resume { agent: "claude".into(), session_id: SID.into(), cwd: None, launcher: Some("ccc".into()) };
        assert_eq!(r.command(None, None), format!("ccc --resume {SID}"));
        // The setting wins; one without {id} is ignored.
        assert_eq!(r.command(None, Some("cc2 -r {id}")), format!("cc2 -r {SID}"));
        assert_eq!(r.command(None, Some("cc2")), format!("ccc --resume {SID}"));
        r.launcher = None;
        assert_eq!(r.command(None, Some("  ")), format!("claude --resume {SID}"));
    }

    #[test]
    fn only_a_fresh_start_teaches_the_launcher() {
        let start = |source: &str| json!({ "hook_event_name": "SessionStart", "source": source });
        assert!(Resume::is_launch(&start("startup")) && Resume::is_launch(&start("resume")));
        assert!(!Resume::is_launch(&start("clear")) && !Resume::is_launch(&start("compact")));
        assert!(!Resume::is_launch(&json!({ "hook_event_name": "UserPromptSubmit" })));
    }

    #[test]
    fn round_trips_through_the_container() {
        let r = Resume { agent: "claude".into(), session_id: SID.into(), cwd: None, launcher: None };
        let mut extra = serde_json::Map::new();
        extra.insert(KEY.into(), r.to_value());
        assert_eq!(Resume::load(&extra), Some(r));
    }
}
