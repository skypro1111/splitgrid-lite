//! What the web may start in a new pane (remote/PROTOCOL.md, `hello.launchers` and `spawn`): the window's Settings →
//! Remote "Launch commands", by default the wrappers its panes' saved sessions were started with
//! (`agentResume.launcher`, e.g. `ccc`) and those the user's shell startup files define (super::wrappers), plus the
//! agents themselves. Each is one shell word, typed as the new
//! shell's first command; nothing from the web is ever added to it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

/// The agents offered by default, after the saved wrappers.
pub const AGENTS: [&str; 3] = ["claude", "agy", "codex"];
/// The most launchers sent.
pub const LAUNCHERS_MAX: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launcher {
    pub cmd: String,
    /// The protocol's agent name ("claude", "antigravity", "codex"); None when not known.
    pub agent: Option<String>,
}

/// One shell word of letters (any script: `ппп`), digits and `._-`, at most 64 characters.
pub fn valid(cmd: &str) -> bool {
    (1..=64).contains(&cmd.chars().count()) && cmd.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The Settings field as typed: comma separated, trimmed, empty entries dropped (invalid ones are kept, so the
/// page can say which it ignores).
pub fn parse_field(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// The entries of `list` that are not one shell word.
pub fn invalid(list: &[String]) -> Vec<String> {
    list.iter().filter(|c| !valid(c)).cloned().collect()
}

/// `agentResume.agent` ("claude", "codex", "agy") as the protocol names it.
pub fn protocol_agent(resume_agent: &str) -> String {
    if resume_agent == "agy" { "antigravity".into() } else { resume_agent.to_owned() }
}

/// The agent a command starts by its name alone.
fn agent_by_name(cmd: &str) -> Option<String> {
    match cmd {
        "claude" | "codex" => Some(cmd.to_owned()),
        "agy" => Some("antigravity".into()),
        _ => None,
    }
}

/// The window's launchers: `configured` (Settings; None: never set) or the defaults, the saved wrappers
/// (`saved`: `(agentResume.agent, agentResume.launcher)` of the window's panes, sorted) then [`AGENTS`]. Each is
/// mapped to the agent a saved session pairs it with, else by its name. Invalid entries are dropped, duplicates
/// keep their first place, at most [`LAUNCHERS_MAX`].
pub fn launchers(configured: Option<&[String]>, saved: &[(String, String)]) -> Vec<Launcher> {
    // A wrapper started more than one agent: the first by name, so the result doesn't depend on pane order.
    let mut pairs: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (agent, cmd) in saved {
        pairs.entry(cmd.as_str()).or_default().insert(protocol_agent(agent));
    }
    let cmds: Vec<String> = match configured {
        Some(list) => list.to_vec(),
        None => pairs.keys().map(|c| (*c).to_owned()).chain(AGENTS.iter().map(|a| (*a).to_owned())).collect(),
    };
    let mut seen = BTreeSet::new();
    cmds.into_iter()
        .filter(|c| valid(c) && seen.insert(c.clone()))
        .take(LAUNCHERS_MAX)
        .map(|cmd| {
            let agent = pairs.get(cmd.as_str()).and_then(|a| a.first().cloned()).or_else(|| agent_by_name(&cmd));
            Launcher { cmd, agent }
        })
        .collect()
}

/// `hello.launchers`.
pub fn to_json(list: &[Launcher]) -> Value {
    list.iter()
        .map(|l| match &l.agent {
            Some(a) => json!({ "cmd": l.cmd, "agent": a }),
            None => json!({ "cmd": l.cmd }),
        })
        .collect::<Vec<_>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn cmds(list: &[Launcher]) -> Vec<&str> {
        list.iter().map(|l| l.cmd.as_str()).collect()
    }

    #[test]
    fn defaults_are_the_saved_wrappers_then_the_agents() {
        let saved = [("claude".to_owned(), "ccc".to_owned()), ("agy".to_owned(), "ggg".to_owned()), ("claude".to_owned(), "ccc".to_owned())];
        let list = launchers(None, &saved);
        assert_eq!(cmds(&list), ["ccc", "ggg", "claude", "agy", "codex"]);
        let agents: Vec<Option<&str>> = list.iter().map(|l| l.agent.as_deref()).collect();
        assert_eq!(agents, [Some("claude"), Some("antigravity"), Some("claude"), Some("antigravity"), Some("codex")]);
        assert_eq!(cmds(&launchers(None, &[])), AGENTS);
        // Saved wrappers come sorted, whatever order the panes are in.
        let mut reversed = saved.to_vec();
        reversed.reverse();
        assert_eq!(launchers(None, &reversed), list);
        // A saved launcher that is not one word (launcher_of allows paths) is not offered.
        assert_eq!(cmds(&launchers(None, &[("claude".into(), "~/bin/cc".into())])), AGENTS);
    }

    #[test]
    fn a_configured_list_replaces_the_defaults() {
        let saved = [("codex".to_owned(), "cx".to_owned())];
        let list = launchers(Some(&s(&["cx", "claude", "my tool", "x;rm", "", "cx", "zz"])), &saved);
        assert_eq!(cmds(&list), ["cx", "claude", "zz"]);
        assert_eq!(list[0].agent.as_deref(), Some("codex"), "by the saved pair");
        assert_eq!(list[1].agent.as_deref(), Some("claude"), "by name");
        assert_eq!(list[2].agent, None, "unknown");
        assert!(launchers(Some(&[]), &saved).is_empty(), "set to none");
        let many: Vec<String> = (0..50).map(|i| format!("l{i}")).collect();
        assert_eq!(launchers(Some(&many), &[]).len(), LAUNCHERS_MAX);
        assert_eq!(to_json(&list), serde_json::json!([{ "cmd": "cx", "agent": "codex" }, { "cmd": "claude", "agent": "claude" }, { "cmd": "zz" }]));
    }

    #[test]
    fn launchers_are_one_shell_word() {
        for ok in ["ccc", "claude", "a.b_c-d", "ппп", "ссс", &"x".repeat(64), &"п".repeat(64)] {
            assert!(valid(ok), "{ok}");
        }
        for bad in ["", "a b", "a;b", "$(x)", "~/cc", "a/b", "п п", &"x".repeat(65)] {
            assert!(!valid(bad), "{bad}");
        }
        assert_eq!(parse_field(" ccc, claude ,,agy x , "), s(&["ccc", "claude", "agy x"]));
        assert_eq!(invalid(&parse_field("ccc, agy x")), s(&["agy x"]));
        assert!(parse_field("  ").is_empty());
    }
}
