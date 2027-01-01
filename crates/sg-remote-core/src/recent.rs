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

/// A workspace on the home screen's "Recent" list, ordered by latest activity.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RecentWorkspace {
    pub producer_id: String,
    pub workspace_id: String,
    pub name: String,
    pub cwd: Option<String>,
    pub env_name: String,
    pub device_name: String,
    pub active: bool,
    pub online: bool,
    pub session_count: i32,
    pub waiting: i32,
    pub ssh_count: i32,
    pub browser_count: i32,
    /// Latest `updated_at` among top-level non-ready sessions in this workspace; `None` if none yet.
    pub updated_at: Option<f64>,
}

/// Active or recently used workspaces across every window, latest activity first.
/// Includes workspaces that have sessions, open browsers or SSH panes, or are currently active in their window.
#[uniffi::export]
pub fn recent_workspaces(producers: HashMap<String, ProducerState>, limit: u32) -> Vec<RecentWorkspace> {
    recent_workspaces_ref(&producers, limit as usize)
}

pub(crate) fn recent_workspaces_ref(producers: &HashMap<String, ProducerState>, limit: usize) -> Vec<RecentWorkspace> {
    let mut out: Vec<RecentWorkspace> = Vec::new();
    for p in producers.values() {
        let ids: HashSet<&str> = p.sessions.iter().map(|s| s.id.as_str()).collect();
        let mut top_by_ws: HashMap<&str, Vec<&Session>> = HashMap::new();
        for s in &p.sessions {
            if let Some(parent) = &s.parent_id
                && parent != &s.id
                && ids.contains(parent.as_str())
            {
                continue;
            }
            top_by_ws.entry(s.workspace_id.as_str()).or_default().push(s);
        }
        for w in &p.workspaces {
            let sessions = top_by_ws.get(w.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            let latest = sessions
                .iter()
                .filter(|s| s.state != "ready")
                .map(|s| s.updated_at)
                .max_by(f64::total_cmp);
            let ssh_count = w.ssh_panes.len() as i32;
            let browser_count = w.browser_panes.len() as i32;
            if sessions.is_empty() && ssh_count == 0 && browser_count == 0 && !w.active {
                continue;
            }
            let waiting = sessions.iter().filter(|s| s.state == "waiting").count() as i32;
            out.push(RecentWorkspace {
                producer_id: p.producer_id.clone(),
                workspace_id: w.id.clone(),
                name: w.name.clone(),
                cwd: w.cwd.clone(),
                env_name: p.env_name.clone(),
                device_name: p.device_name.clone(),
                active: w.active,
                online: p.online,
                session_count: sessions.len() as i32,
                waiting,
                ssh_count,
                browser_count,
                updated_at: latest,
            });
        }
    }
    out.sort_by(|a, b| {
        let ts_ord = match (a.updated_at, b.updated_at) {
            (Some(ta), Some(tb)) => tb.total_cmp(&ta),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        };
        ts_ord
            .then_with(|| b.online.cmp(&a.online))
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| {
                let a_panes = a.browser_count + a.ssh_count + a.session_count;
                let b_panes = b.browser_count + b.ssh_count + b.session_count;
                b_panes.cmp(&a_panes)
            })
            .then_with(|| item_key(&a.producer_id, &a.workspace_id).cmp(&item_key(&b.producer_id, &b.workspace_id)))
    });
    out.truncate(limit);
    out
}
