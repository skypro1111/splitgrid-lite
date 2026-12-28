use std::collections::{HashMap, HashSet};

use crate::answer::cmd_error_text_ref;
use crate::protocol::{CmdAction, CmdData, Pending, ProducerState, Session};
use crate::view_store::{CmdPhase, CmdState, ConnStatus, ViewState, item_key};

/// A session currently selected on screen.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Selection {
    pub producer_id: String,
    pub session_id: String,
}

impl Selection {
    pub fn key(&self) -> String {
        item_key(&self.producer_id, &self.session_id)
    }
}

// ── Following a pane ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
struct PaneRef {
    producer_id: String,
    pane_id: String,
    current: String,
}

/// Follows a pane to its next session when the pane moves on (`/resume`, `/clear`, agent restart).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneFollower {
    reference: Option<PaneRef>,
}

impl PaneFollower {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, selection: Option<&Selection>, producers: &HashMap<String, ProducerState>) -> Option<Selection> {
        let s = selection?;
        let p = producers.get(&s.producer_id)?;
        let panes: Vec<_> = p.workspaces.iter().flat_map(|w| w.panes.iter()).collect();
        if let Some(f) = &self.reference
            && f.producer_id == s.producer_id
            && f.current == s.session_id
            && let Some(next) = panes.iter().find(|pane| pane.id == f.pane_id).and_then(|pane| pane.session_ids.first())
            && next != &s.session_id
            && p.sessions.iter().any(|sess| &sess.id == next)
        {
            let next_id = next.clone();
            self.reference = Some(PaneRef {
                producer_id: f.producer_id.clone(),
                pane_id: f.pane_id.clone(),
                current: next_id.clone(),
            });
            return Some(Selection {
                producer_id: s.producer_id.clone(),
                session_id: next_id,
            });
        }
        if let Some(owner) = panes.iter().find(|pane| pane.session_ids.contains(&s.session_id))
            && owner.session_ids.first().map(String::as_str) == Some(s.session_id.as_str())
        {
            self.reference = Some(PaneRef {
                producer_id: s.producer_id.clone(),
                pane_id: owner.id.clone(),
                current: s.session_id.clone(),
            });
            return None;
        }
        if self.reference.as_ref().is_some_and(|f| f.current == s.session_id) {
            return None;
        }
        self.reference = None;
        None
    }

    /// Runs `update` until the selection settles (up to 8 hops); returns the final selection if it moved.
    pub fn settle(&mut self, selection: Option<&Selection>, producers: &HashMap<String, ProducerState>) -> Option<Selection> {
        let mut cur = selection.cloned();
        let mut moved = None;
        for _ in 0..8 {
            let Some(next) = self.update(cur.as_ref(), producers) else {
                break;
            };
            cur = Some(next.clone());
            moved = Some(next);
        }
        moved
    }
}

// ── "New agent" spawn tracking ───────────────────────────────────────────────

pub const SPAWN_HINT_MS: f64 = 60_000.0;

#[uniffi::export]
pub fn spawn_key(producer_id: String, workspace_id: String) -> String {
    format!("{producer_id}\n{workspace_id}")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spawn {
    pub producer_id: String,
    pub workspace_id: String,
    pub launcher: String,
    pub cmd_id: Option<String>,
    pub at: f64,
    pub known: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SpawnStatus {
    Sending,
    Starting,
    Error { error: Option<String> },
}

impl SpawnStatus {
    pub fn is_error(&self) -> bool {
        matches!(self, SpawnStatus::Error { .. })
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SpawnTickResult {
    pub open: Vec<Selection>,
    pub next_deadline: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpawnTracker {
    pub spawns: HashMap<String, Spawn>,
}

impl SpawnTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(
        &mut self,
        producer_id: String,
        workspace_id: String,
        launcher: String,
        cmd_id: Option<String>,
        at: f64,
        producers: &HashMap<String, ProducerState>,
    ) {
        let known: HashSet<String> = producers
            .get(&producer_id)
            .map(|p| {
                p.sessions
                    .iter()
                    .filter(|s| s.workspace_id == workspace_id && s.parent_id.is_none())
                    .map(|s| s.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let key = format!("{producer_id}\n{workspace_id}");
        self.spawns.insert(
            key,
            Spawn {
                producer_id,
                workspace_id,
                launcher,
                cmd_id,
                at,
                known,
            },
        );
    }

    pub fn dismiss(&mut self, key: &str) {
        self.spawns.remove(key);
    }

    pub fn status(&self, sp: &Spawn, cmds: &HashMap<String, CmdState>) -> SpawnStatus {
        let Some(id) = &sp.cmd_id else {
            return SpawnStatus::Error {
                error: Some("not connected to the relay".to_string()),
            };
        };
        match cmds.get(id) {
            Some(c) if c.state == CmdPhase::Error => SpawnStatus::Error { error: c.error.clone() },
            Some(c) if c.state == CmdPhase::Ok => SpawnStatus::Starting,
            _ => SpawnStatus::Sending,
        }
    }

    pub fn status_for_key(&self, key: &str, cmds: &HashMap<String, CmdState>) -> Option<SpawnStatus> {
        self.spawns.get(key).map(|sp| self.status(sp, cmds))
    }

    pub fn tick(&mut self, now: f64, producers: &HashMap<String, ProducerState>, cmds: &HashMap<String, CmdState>) -> SpawnTickResult {
        let mut open = Vec::new();
        let mut next: Option<f64> = None;
        let mut to_remove = Vec::new();

        for (k, sp) in &self.spawns {
            let st = self.status(sp, cmds);
            if st.is_error() {
                continue;
            }
            let appeared = producers.get(&sp.producer_id).and_then(|p| {
                p.sessions
                    .iter()
                    .find(|s| s.workspace_id == sp.workspace_id && s.parent_id.is_none() && !sp.known.contains(&s.id))
            });
            if let Some(a) = appeared
                && st == SpawnStatus::Starting
            {
                open.push(Selection {
                    producer_id: sp.producer_id.clone(),
                    session_id: a.id.clone(),
                });
            }
            if appeared.is_some() || now - sp.at >= SPAWN_HINT_MS {
                to_remove.push(k.clone());
            } else {
                let deadline = sp.at + SPAWN_HINT_MS;
                next = Some(next.map_or(deadline, |cur| cur.min(deadline)));
            }
        }

        for k in to_remove {
            self.spawns.remove(&k);
        }

        SpawnTickResult { open, next_deadline: next }
    }
}

// ── Workspace command tracking ───────────────────────────────────────────────

pub const TRACKED_CMD_WAIT_MS: f64 = 35_000.0;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrackedCmd {
    pub id: Option<String>,
    pub action: CmdAction,
    pub at: f64,
    pub opens: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TrackedCmdPhase {
    Pending,
    Ok { data: Option<CmdData> },
    Error { error: Option<String> },
}

impl TrackedCmd {
    pub fn phase(&self, state: &ViewState, now: f64) -> TrackedCmdPhase {
        let Some(id) = &self.id else {
            return TrackedCmdPhase::Error {
                error: Some("not connected to the relay".to_string()),
            };
        };
        if let Some(c) = state.cmds.get(id)
            && c.state != CmdPhase::Pending
        {
            return if c.state == CmdPhase::Ok {
                TrackedCmdPhase::Ok { data: c.data.clone() }
            } else {
                TrackedCmdPhase::Error { error: c.error.clone() }
            };
        }
        if state.status != ConnStatus::Open || state.opens != self.opens {
            return TrackedCmdPhase::Error {
                error: Some("the connection dropped; try again".to_string()),
            };
        }
        if now - self.at >= TRACKED_CMD_WAIT_MS {
            return TrackedCmdPhase::Error {
                error: Some("no answer from the window".to_string()),
            };
        }
        TrackedCmdPhase::Pending
    }
}

#[uniffi::export]
pub fn tracked_cmd_phase(cmd: TrackedCmd, state: ViewState, now_ms: f64) -> TrackedCmdPhase {
    cmd.phase(&state, now_ms)
}

#[uniffi::export]
pub fn tracked_cmd_error_text(phase: TrackedCmdPhase) -> Option<String> {
    match phase {
        TrackedCmdPhase::Error { error } => Some(cmd_error_text_ref(error.as_deref())),
        _ => None,
    }
}

// ── Backlog requests ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BacklogRequests {
    sent: HashMap<String, i32>,
}

impl BacklogRequests {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn should_open(&mut self, selection: Option<&Selection>, state: &ViewState) -> bool {
        let Some(s) = selection else {
            return false;
        };
        if state.status != ConnStatus::Open {
            return false;
        }
        let k = s.key();
        if state.loaded.contains(&k) {
            return false;
        }
        let Some(p) = state.producers.get(&s.producer_id) else {
            return false;
        };
        if !p.online || !p.sessions.iter().any(|sess| sess.id == s.session_id) {
            return false;
        }
        if self.sent.get(&k) == Some(&state.resets) {
            return false;
        }
        self.sent.insert(k, state.resets);
        true
    }
}

// ── Notifications ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SessionAlert {
    Permission { tool: String, summary: String },
    Question { question: String },
    Waiting,
    Finished,
}

/// What a `session` update means for the user, if anything worth a notification:
/// it started waiting (permission, question, or plain wait) or finished (`working` → `done`).
/// Only changes of a known main session count (never new sessions or subagents).
#[uniffi::export]
pub fn session_alert(previous: Option<Session>, next: Session) -> Option<SessionAlert> {
    session_alert_ref(previous.as_ref(), &next)
}

pub(crate) fn session_alert_ref(previous: Option<&Session>, next: &Session) -> Option<SessionAlert> {
    let prev = previous?;
    if next.parent_id.is_some() {
        return None;
    }
    if next.state == "waiting" {
        let new_wait = prev.state != "waiting"
            || (prev.pending.is_none() && next.pending.is_some())
            || prev.pending.as_ref().and_then(Pending::key) != next.pending.as_ref().and_then(Pending::key);
        if !new_wait {
            return None;
        }
        return match &next.pending {
            Some(Pending::Permission { tool, summary, .. }) => Some(SessionAlert::Permission {
                tool: tool.clone(),
                summary: summary.clone(),
            }),
            Some(Pending::Question { questions, .. }) => Some(SessionAlert::Question {
                question: questions.first().map(|q| q.question.clone()).unwrap_or_default(),
            }),
            None => {
                if prev.state == "waiting" {
                    None
                } else {
                    Some(SessionAlert::Waiting)
                }
            }
        };
    }
    if next.state == "done" && prev.state == "working" {
        return Some(SessionAlert::Finished);
    }
    None
}
