use std::collections::{HashMap, HashSet};

use crate::protocol::{ProducerState, Session};
use crate::view_store::item_key;

/// A session on the home screen's "Recent" list, with where it lives.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RecentSession {
    pub producer_id: String,
    pub session: Session,
    /// The window's name.
    pub env_name: String,
    /// The workspace's name; `None` when its pane is not in the window's tree.
    pub workspace_name: Option<String>,
    pub online: bool,
}

/// The sessions that have had a prompt or a reply, across every window, latest activity first:
/// top-level sessions (subagents with a known parent are excluded) other than `"ready"` ones.
/// Ties are broken by `item_key(producer_id, session.id)` so order is deterministic.
#[uniffi::export]
pub fn recent_sessions(producers: HashMap<String, ProducerState>, limit: u32) -> Vec<RecentSession> {
    recent_sessions_ref(&producers, limit as usize)
}

pub(crate) fn recent_sessions_ref(producers: &HashMap<String, ProducerState>, limit: usize) -> Vec<RecentSession> {
    let mut out: Vec<RecentSession> = Vec::new();
    for p in producers.values() {
        let ids: HashSet<&str> = p.sessions.iter().map(|s| s.id.as_str()).collect();
        for s in &p.sessions {
            if s.state == "ready" {
                continue;
            }
            if let Some(parent) = &s.parent_id
                && parent != &s.id
                && ids.contains(parent.as_str())
            {
                continue;
            }
            let workspace_name = p.workspaces.iter().find(|w| w.id == s.workspace_id).map(|w| w.name.clone());
            out.push(RecentSession {
                producer_id: p.producer_id.clone(),
                session: s.clone(),
                env_name: p.env_name.clone(),
                workspace_name,
                online: p.online,
            });
        }
    }
    out.sort_by(|a, b| {
        b.session
            .updated_at
            .total_cmp(&a.session.updated_at)
            .then_with(|| item_key(&a.producer_id, &a.session.id).cmp(&item_key(&b.producer_id, &b.session.id)))
    });
    out.truncate(limit);
    out
}
