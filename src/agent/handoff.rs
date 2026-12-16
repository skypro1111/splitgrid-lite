//! "⇢ Claude" in an Antigravity terminal's header: continue its conversation in Claude Code; "⇢ Antigravity" in a
//! Claude Code terminal's header: the other way round.
//!
//! Antigravity's conversation can't be resumed by another agent, so it is handed over as a document
//! (`sg_history::handoff`): off the main thread, the transcript is condensed and Claude Sonnet writes the hand-over
//! from it; both go to `<data>/handoffs/<conversation>-<time>/` (owner-only). Then a new terminal opens beside the
//! pane, in the conversation's folder, and starts Claude Code (through the user's wrapper, such as `ccc`, when a
//! pane has started Claude through one) on a first prompt that points at the hand-over.
//!
//! From Claude Code, the session's own transcript (`~/.claude/projects/<project>/<session>.jsonl`) is condensed
//! the same way, and Antigravity starts beside the pane (through `ggg` or the like, when a pane has started it
//! through one) with `-i '<first prompt>'`.

use std::path::{Path, PathBuf};

use gpui_kit::{Context, Window};

use super::resume::{Resume, shell_quote};

/// A hand-over in progress or failed, by pane.
#[derive(Clone, Debug, PartialEq)]
pub enum Handoff {
    Running,
    Failed(String),
}

/// Which way a hand-over goes: the agent it goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Claude,
    Antigravity,
}

impl To {
    /// The agent the conversation comes from, as `Resume::agent` names it.
    pub fn source_agent(self) -> &'static str {
        match self {
            To::Claude => "agy",
            To::Antigravity => "claude",
        }
    }

    fn source_name(self) -> &'static str {
        match self {
            To::Claude => "Antigravity",
            To::Antigravity => "Claude Code",
        }
    }

    /// "an Antigravity", "a Claude Code".
    fn source_with_article(self) -> &'static str {
        match self {
            To::Claude => "an Antigravity",
            To::Antigravity => "a Claude Code",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            To::Claude => "Claude Code",
            To::Antigravity => "Antigravity",
        }
    }
}

/// The first prompt of the new session. It only reads and reports: the session may run without permission
/// prompts (`ccc`, `ggg`), and the hand-over's next steps are a summary's, not the user's go-ahead.
pub fn first_prompt(to: To, handoff: &Path) -> String {
    format!(
        "We are continuing work started in {} session. Read the hand-over {}, then tell me briefly where \
         things stand and what you would do next, and wait for my go-ahead before changing anything.",
        to.source_with_article(),
        handoff.display()
    )
}

/// The line typed into the new terminal: `<launcher> '<prompt>'` for Claude Code, `<launcher> -i '<prompt>'` for
/// Antigravity (its first prompt in an interactive session).
pub fn launch_line(to: To, launcher: &str, handoff: &Path) -> String {
    let prompt = shell_quote(&first_prompt(to, handoff));
    match to {
        To::Claude => format!("{launcher} {prompt}"),
        To::Antigravity => format!("{launcher} -i {prompt}"),
    }
}

/// A wrapper this window's panes started the target agent through (`ccc`, `ggg`; the first one saved), else the
/// agent's own command.
pub fn launcher(to: To, saved: &[(String, String)]) -> String {
    let (agent, command) = match to {
        To::Claude => ("claude", "claude"),
        To::Antigravity => ("agy", "agy"),
    };
    saved.iter().find(|(a, _)| a == agent).map_or_else(|| command.to_owned(), |(_, l)| l.clone())
}

/// Condense conversation `conversation`'s transcript (under `home`), have Claude Code at `exe` write the hand-over,
/// and keep both in a new folder under `data/handoffs`. Returns the hand-over's path; Err is a message for the user.
pub fn prepare(home: &Path, data: &Path, conversation: &str, cwd: Option<&str>, exe: Option<PathBuf>, now: &str) -> Result<PathBuf, String> {
    use sg_history::handoff::{agy_turns, find_agy_transcript};
    let transcript = find_agy_transcript(home, conversation).ok_or("Antigravity's transcript of this conversation wasn't found")?;
    let bytes = std::fs::read(&transcript).map_err(|e| format!("reading Antigravity's transcript: {e}"))?;
    write_handoff(To::Claude, data, conversation, cwd, &transcript, &agy_turns(&bytes), exe, now)
}

/// As [`prepare`], from Claude Code session `session` (its transcript under `projects`) to Antigravity.
pub fn prepare_from_claude(projects: &Path, data: &Path, session: &str, cwd: Option<&str>, exe: Option<PathBuf>, now: &str) -> Result<PathBuf, String> {
    use sg_history::handoff::{claude_turns, find_claude_transcript};
    let transcript = find_claude_transcript(projects, session).ok_or("Claude Code's transcript of this session wasn't found")?;
    let bytes = std::fs::read(&transcript).map_err(|e| format!("reading Claude Code's transcript: {e}"))?;
    write_handoff(To::Antigravity, data, session, cwd, &transcript, &claude_turns(&bytes), exe, now)
}

#[allow(clippy::too_many_arguments)]
fn write_handoff(
    to: To,
    data: &Path,
    conversation: &str,
    cwd: Option<&str>,
    transcript: &Path,
    turns: &[sg_history::handoff::Turn],
    exe: Option<PathBuf>,
    now: &str,
) -> Result<PathBuf, String> {
    use sg_history::handoff::{SUMMARY_INPUT_CHARS, condense, summarize};
    let from = to.source_name();
    if turns.is_empty() {
        return Err(format!("This {from} conversation has nothing to hand over yet"));
    }
    let exe = exe.ok_or("Claude Code was not found. Install it or set its path under Settings → Claude Code pane.")?;
    let dir = data.join("handoffs").join(format!("{conversation}-{now}"));
    create_private_dir(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let header = format!(
        "# {from} conversation {conversation}, handed over to {}\n\nFolder: {}\nTranscript: {}\n",
        to.name(),
        cwd.unwrap_or("unknown"),
        transcript.display()
    );
    let turns = turns.to_vec();
    let log = dir.join("transcript.md");
    write_private(&log, &condense(&header, &turns, None))?;
    let summary = summarize(exe, &dir, &condense(&header, &turns, Some(SUMMARY_INPUT_CHARS)), &sg_history::CancelToken::new())?;
    let handoff = dir.join("handoff.md");
    let doc = format!(
        "<!-- Hand-over written by Claude Sonnet from {from} conversation {conversation}{}. -->\n\
         <!-- The whole conversation, condensed: {} (search it for what this leaves out). {from}'s own transcript: {} -->\n\n{summary}\n",
        cwd.map(|c| format!(" in {c}")).unwrap_or_default(),
        log.display(),
        transcript.display(),
    );
    write_private(&handoff, &doc)?;
    Ok(handoff)
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(|e| format!("writing {}: {e}", path.display()))
}

impl crate::app::AppView {
    /// Where the pane's agent session can be handed over to: a local Antigravity one to Claude Code, a local
    /// Claude Code one to Antigravity.
    pub(crate) fn handoff_target(&self, pane: &str) -> Option<(To, Resume)> {
        let c = self.state.workspaces.iter().find_map(|w| w.container(pane))?;
        if c.content.terminal_type.as_deref() == Some("ssh") {
            return None;
        }
        let r = Resume::load(&c.content.extra)?;
        let to = [To::Claude, To::Antigravity].into_iter().find(|t| t.source_agent() == r.agent)?;
        Some((to, r))
    }

    /// Hand pane `pane`'s agent conversation over to the other agent in a new terminal beside it.
    pub(crate) fn hand_over(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.handoffs.get(pane) == Some(&Handoff::Running) {
            return;
        }
        let Some((to, mut session)) = self.handoff_target(pane) else { return };
        // Antigravity's hooks carry no folder: the one the pane is in now.
        if session.cwd.is_none() {
            session.cwd = self.panes.get(pane).and_then(|p| p.process.as_ref()?.cwd.clone());
        }
        let home = std::env::home_dir().unwrap_or_default();
        let data = self.store.dir().to_path_buf();
        let binary = crate::history::claude_binary(&self.store.app_settings());
        let launcher = launcher(to, &self.saved_launchers());
        let projects = sg_history::default_projects_dir().unwrap_or_else(|| home.join(".claude/projects"));
        let now = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        self.handoffs.insert(pane.to_owned(), Handoff::Running);
        cx.notify();
        log::info!("[handoff] {pane}: handing conversation {} over to {}", session.session_id, to.name());
        let pane = pane.to_owned();
        let task = cx.background_executor().spawn(async move {
            let exe = sg_history::distill::resolve_claude_executable(binary.as_deref());
            let started = std::time::Instant::now();
            let (id, cwd) = (&session.session_id, session.cwd.as_deref());
            let result = match to {
                To::Claude => prepare(&home, &data, id, cwd, exe, &now),
                To::Antigravity => prepare_from_claude(&projects, &data, id, cwd, exe, &now),
            };
            (result, session, started.elapsed())
        });
        cx.spawn_in(window, async move |this, cx| {
            let (result, session, took) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(handoff) => {
                        log::info!("[handoff] {pane}: hand-over ready in {took:.0?}");
                        this.handoffs.remove(&pane);
                        this.open_agent_beside(&pane, session.cwd.clone(), launch_line(to, &launcher, &handoff), window, cx);
                    }
                    Err(e) => {
                        log::warn!("[handoff] {pane}: failed after {took:.0?}: {e}");
                        this.handoffs.insert(pane.clone(), Handoff::Failed(e));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A new local terminal beside `pane` (across its longer side), in `cwd` (else the workspace's folder),
    /// focused, that types `line` once its shell is ready.
    fn open_agent_beside(&mut self, pane: &str, cwd: Option<String>, line: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.state.workspaces.iter_mut().find(|w| w.container(pane).is_some()) else { return };
        use crate::model::workspace::{Container, ContainerContent, new_id, now_ms};
        let cwd = cwd.filter(|c| Path::new(c).is_dir()).or_else(|| ws.working_directory.clone().filter(|c| !c.trim().is_empty()));
        let id = new_id("c");
        let direction = match self.pane_bounds.borrow().get(pane) {
            Some(b) if b.size.height > b.size.width => crate::model::layout::Direction::Vertical,
            _ => crate::model::layout::Direction::Horizontal,
        };
        let container = Container { id: id.clone(), content: ContainerContent::local_terminal(cwd.clone()) };
        if ws.layout_tree.as_mut().is_some_and(|t| t.split_leaf(pane, &id, direction)) {
            ws.containers.push(container);
        } else {
            // The pane is collapsed into another's header: beside the focused one instead.
            ws.add_beside_focused(container, |_| direction);
        }
        ws.focused_container_id = Some(id.clone());
        ws.updated_at = now_ms();
        match crate::terminal::view::TerminalView::spawn_local(&id, cwd.map(PathBuf::from), self.agent_env(&id), self.ptyd_meta(&id)) {
            Ok(spawned) => self.add_pane(id.clone(), spawned, None, window, cx),
            Err(e) => {
                log::error!("[handoff] starting a shell for {id}: {e:#}");
                self.changed(cx);
                return;
            }
        }
        self.focus_pending_now();
        self.changed(cx);
        self.remote_type_launcher(id, line, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONV: &str = "11111111-aaaa-4bbb-8ccc-000000000001";

    fn fake_claude(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("claude");
        std::fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    fn transcript(home: &Path, lines: &[serde_json::Value]) {
        let logs = home.join(".gemini/antigravity-cli/brain").join(CONV).join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(logs.join("transcript_full.jsonl"), text).unwrap();
    }

    #[test]
    fn prepare_writes_the_log_and_the_hand_over_privately() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        transcript(
            home.path(),
            &[
                serde_json::json!({ "step_index": 0, "type": "USER_INPUT", "content": "<USER_REQUEST>\nFix the loop\n</USER_REQUEST>" }),
                serde_json::json!({ "step_index": 1, "type": "PLANNER_RESPONSE", "content": "Fixed it." }),
            ],
        );
        // The model's input arrives on stdin: the fake echoes its first request line back.
        let exe = fake_claude(home.path(), "printf '## Goal\\n'; grep '^User:'");
        let handoff = prepare(home.path(), data.path(), CONV, Some("/w/repo"), Some(exe), "20261214-120000").unwrap();
        let dir = data.path().join("handoffs").join(format!("{CONV}-20261214-120000"));
        assert_eq!(handoff, dir.join("handoff.md"));
        let doc = std::fs::read_to_string(&handoff).unwrap();
        assert!(doc.contains("## Goal\nUser: Fix the loop") && doc.contains("in /w/repo") && doc.contains("transcript.md"), "{doc}");
        let log = std::fs::read_to_string(dir.join("transcript.md")).unwrap();
        assert!(log.contains("Folder: /w/repo") && log.contains("Agent: Fixed it."), "{log}");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&handoff), mode(&dir.join("transcript.md"))), (0o700, 0o600, 0o600));
    }

    #[test]
    fn prepare_explains_what_is_missing() {
        let home = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let err = |exe: Option<PathBuf>| prepare(home.path(), data.path(), CONV, None, exe, "t").unwrap_err();
        assert!(err(None).contains("wasn't found"));
        transcript(home.path(), &[serde_json::json!({ "step_index": 0, "type": "SYSTEM_MESSAGE", "content": "x" })]);
        assert!(err(None).contains("nothing to hand over"));
        transcript(home.path(), &[serde_json::json!({ "step_index": 0, "type": "USER_INPUT", "content": "hi" })]);
        assert!(err(None).contains("Claude Code was not found"));
        let failing = fake_claude(home.path(), "echo 'Not logged in' >&2; exit 1");
        assert_eq!(err(Some(failing)), "Claude Code exited (1): Not logged in");
        assert!(!data.path().join("handoffs").join(format!("{CONV}-t")).join("handoff.md").exists());
    }

    #[test]
    fn the_launch_line_uses_the_saved_claude_wrapper_and_quotes_the_prompt() {
        let saved = |v: &[(&str, &str)]| v.iter().map(|(a, l)| (a.to_string(), l.to_string())).collect::<Vec<_>>();
        assert_eq!(launcher(To::Claude, &saved(&[("agy", "ggg"), ("claude", "ccc")])), "ccc");
        assert_eq!(launcher(To::Claude, &saved(&[("agy", "ggg")])), "claude");
        let line = launch_line(To::Claude, "ccc", Path::new("/Users/me/Library/Application Support/SplitGrid/handoffs/x/handoff.md"));
        assert!(line.starts_with("ccc 'We are continuing work started in an Antigravity session. Read the hand-over /Users/me/Library/"));
        assert!(line.contains("Application Support/SplitGrid/handoffs/x/handoff.md, then") && line.ends_with("before changing anything.'"));
        assert!(launch_line(To::Claude, "claude", Path::new("/it's/handoff.md")).contains(r"/it'\''s/handoff.md, then"));
    }

    #[test]
    fn antigravity_starts_through_its_wrapper_with_the_prompt_as_its_first_interactive_one() {
        let saved = vec![("claude".to_owned(), "ccc".to_owned()), ("agy".to_owned(), "ggg".to_owned())];
        assert_eq!(launcher(To::Antigravity, &saved), "ggg");
        assert_eq!(launcher(To::Antigravity, &saved[..1]), "agy");
        let line = launch_line(To::Antigravity, "ggg", Path::new("/d/handoff.md"));
        assert!(line.starts_with("ggg -i 'We are continuing work started in a Claude Code session. Read the hand-over /d/handoff.md"), "{line}");
    }

    #[test]
    fn prepare_from_claude_reads_the_session_transcript() {
        let projects = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let sid = "33333333-aaaa-4bbb-8ccc-000000000003";
        let err = |exe: Option<PathBuf>| prepare_from_claude(projects.path(), data.path(), sid, None, exe, "t").unwrap_err();
        assert!(err(None).contains("wasn't found"));
        let dir = projects.path().join("-w-repo");
        std::fs::create_dir_all(&dir).unwrap();
        let line = |v: serde_json::Value| format!("{v}\n");
        let text = line(serde_json::json!({ "type": "user", "uuid": "u1", "message": { "role": "user", "content": "Fix the loop" } }))
            + &line(serde_json::json!({ "type": "assistant", "uuid": "a1", "message": { "role": "assistant", "content": [{ "type": "text", "text": "Fixed it." }] } }));
        std::fs::write(dir.join(format!("{sid}.jsonl")), text).unwrap();
        let exe = fake_claude(projects.path(), "printf '## Goal\\n'; grep -E '^(User:|# )'");
        let handoff = prepare_from_claude(projects.path(), data.path(), sid, Some("/w/repo"), Some(exe), "t").unwrap();
        let doc = std::fs::read_to_string(&handoff).unwrap();
        assert!(doc.contains("from Claude Code conversation") && doc.contains("handed over to Antigravity") && doc.contains("User: Fix the loop"), "{doc}");
    }
}
