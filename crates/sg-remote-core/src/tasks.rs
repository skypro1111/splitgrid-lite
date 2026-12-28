use crate::protocol::{AgentTask, Session};

#[uniffi::export]
pub fn is_task_running(task: AgentTask) -> bool {
    task.state == "running"
}

/// Tasks still running. An ended session's transcript is no longer read, so nothing of it counts as running.
#[uniffi::export]
pub fn running_tasks(session: Session) -> Vec<AgentTask> {
    if session.state == "ended" {
        return Vec::new();
    }
    session
        .tasks
        .unwrap_or_default()
        .into_iter()
        .filter(|t| t.state == "running")
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct TaskCounts {
    pub subagents: i32,
    pub shells: i32,
    pub other: i32,
    pub finished: i32,
    /// Marked running in a session that has ended: whether it still runs is not known.
    pub unknown: i32,
    pub any_running: bool,
}

#[uniffi::export]
pub fn task_counts(session: Session) -> TaskCounts {
    task_counts_ref(&session)
}

pub(crate) fn task_counts_ref(session: &Session) -> TaskCounts {
    let all = session.tasks.as_deref().unwrap_or(&[]);
    let running: Vec<&AgentTask> = if session.state == "ended" {
        Vec::new()
    } else {
        all.iter().filter(|t| t.state == "running").collect()
    };
    let subagents = running.iter().filter(|t| t.kind == "subagent").count() as i32;
    let shells = running.iter().filter(|t| t.kind == "shell").count() as i32;
    let running_count = running.len() as i32;
    let other = running_count - subagents - shells;
    let unknown = if session.state == "ended" {
        all.iter().filter(|t| t.state == "running").count() as i32
    } else {
        0
    };
    let finished = (all.len() as i32) - running_count - unknown;
    TaskCounts {
        subagents,
        shells,
        other,
        finished,
        unknown,
        any_running: running_count > 0,
    }
}

fn plural(n: i32, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `"2 subagents · 1 shell running · 3 finished"`; `None` when the session has no tasks.
#[uniffi::export]
pub fn task_summary(session: Session) -> Option<String> {
    if session.tasks.as_deref().is_none_or(<[AgentTask]>::is_empty) {
        return None;
    }
    let c = task_counts_ref(&session);
    let mut running = Vec::new();
    if c.subagents > 0 {
        running.push(plural(c.subagents, "subagent", "subagents"));
    }
    if c.shells > 0 {
        running.push(plural(c.shells, "shell", "shells"));
    }
    if c.other > 0 {
        running.push(plural(c.other, "task", "tasks"));
    }
    let mut parts = Vec::new();
    if !running.is_empty() {
        parts.push(format!("{} running", running.join(" · ")));
    }
    if c.unknown > 0 {
        parts.push(format!("{} unknown", c.unknown));
    }
    if c.finished > 0 {
        parts.push(format!("{} finished", c.finished));
    }
    if parts.is_empty() { None } else { Some(parts.join(" · ")) }
}

/// What a task's state reads as; a `"running"` task of an ended session is no longer known.
#[uniffi::export]
pub fn task_state_label(task: AgentTask, session: Session) -> String {
    if task.state == "running" && session.state == "ended" {
        "unknown".to_string()
    } else {
        task.state
    }
}

/// `"45s"`, `"3m 05s"`, `"1h 02m"`: from start to end (or `now` while running); clamped at 0.
#[uniffi::export]
pub fn task_elapsed(task: AgentTask, now_ms: f64, session_ended: bool) -> Option<String> {
    let start = task.started_at?;
    let end = task.ended_at.or_else(|| (task.state == "running" && !session_ended).then_some(now_ms))?;
    let sec = (((end - start) / 1000.0).round() as i64).max(0);
    if sec < 60 {
        return Some(format!("{sec}s"));
    }
    if sec < 3600 {
        return Some(format!("{}m {:02}s", sec / 60, sec % 60));
    }
    Some(format!("{}h {:02}m", sec / 3600, (sec / 60) % 60))
}
