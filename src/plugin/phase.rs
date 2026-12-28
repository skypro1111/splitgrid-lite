//! A plugin pane's lifecycle, as a pure state machine: starting → running → stopped (exited, failed to start,
//! or no handshake in time). Disabled and not-installed plugins have no pane entity at all (the grid draws their
//! placeholder), so they are not phases.

use std::process::ExitStatus;
use std::time::Duration;

/// How long a plugin gets to answer `init` with `ready` before the pane gives up on it.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// Spawned, waiting for `ready`.
    Starting,
    /// `ready` arrived.
    Running,
    /// Not running: why, and the plugin's last stderr lines.
    Stopped { reason: String, stderr: Vec<String> },
}

/// What happens to a pane's session.
#[derive(Clone, Debug)]
pub enum Input {
    Ready,
    /// [`HANDSHAKE_TIMEOUT`] passed since the spawn.
    HandshakeTimeout,
    /// The process couldn't be started.
    SpawnFailed(String),
    /// `Event::Exited`.
    Exited { status: Option<ExitStatus>, error: Option<String>, stderr: Vec<String> },
}

impl Phase {
    pub fn is_running(&self) -> bool {
        *self == Phase::Running
    }

    /// Settled: running or stopped (a readiness wait can end).
    pub fn is_settled(&self) -> bool {
        *self != Phase::Starting
    }

    pub fn step(&self, input: Input) -> Phase {
        match (self, input) {
            (Phase::Starting, Input::Ready) => Phase::Running,
            (Phase::Starting, Input::HandshakeTimeout) => Phase::Stopped {
                reason: format!("The plugin did not start within {} seconds.", HANDSHAKE_TIMEOUT.as_secs()),
                stderr: Vec::new(),
            },
            (_, Input::SpawnFailed(e)) => Phase::Stopped { reason: format!("Could not start the plugin: {e}"), stderr: Vec::new() },
            (Phase::Starting | Phase::Running, Input::Exited { status, error, stderr }) => Phase::Stopped { reason: exit_reason(status, error.as_deref()), stderr },
            // Stopped already (the handshake timed out and the session was dropped): keep the reason, add what the
            // plugin printed on its way out.
            (Phase::Stopped { reason, stderr: old }, Input::Exited { stderr, .. }) => {
                Phase::Stopped { reason: reason.clone(), stderr: if old.is_empty() { stderr } else { old.clone() } }
            }
            // A late timer, a duplicate ready, a ready after a stop: nothing changes.
            (phase, Input::Ready | Input::HandshakeTimeout) => phase.clone(),
        }
    }
}

/// One sentence on why a plugin process ended.
pub fn exit_reason(status: Option<ExitStatus>, error: Option<&str>) -> String {
    if let Some(e) = error {
        return format!("The plugin was stopped: {e}");
    }
    match status {
        Some(s) if s.code() == Some(0) => "The plugin exited.".into(),
        Some(s) => match (s.code(), crate::platform::exit_signal(&s)) {
            (Some(code), _) => format!("The plugin exited with status {code}."),
            (None, Some(sig)) => format!("The plugin was killed by signal {sig}."),
            (None, None) => "The plugin stopped.".into(),
        },
        None => "The plugin stopped.".into(),
    }
}

#[cfg(test)]
mod tests {
    use std::process::ExitStatus;

    use super::{Input, Phase, exit_reason};

    fn status_from_code(code: i32) -> ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            ExitStatus::from_raw(code << 8)
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::ExitStatusExt as _;
            ExitStatus::from_raw(code as u32)
        }
    }

    fn exited(code: i32, stderr: &[&str]) -> Input {
        Input::Exited { status: Some(status_from_code(code)), error: None, stderr: stderr.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn starts_runs_and_stops() {
        let p = Phase::Starting;
        assert!(!p.is_settled());
        let p = p.step(Input::Ready);
        assert_eq!(p, Phase::Running);
        assert_eq!(p.step(Input::HandshakeTimeout), Phase::Running, "a late timer is ignored");
        let p = p.step(exited(3, &["panic: boom"]));
        assert_eq!(p, Phase::Stopped { reason: "The plugin exited with status 3.".into(), stderr: vec!["panic: boom".into()] });
        assert!(p.is_settled() && !p.is_running());
        assert_eq!(p.step(Input::Ready), p, "nothing revives a stopped pane but a restart");
    }

    #[test]
    fn no_handshake_in_time_stops_and_keeps_its_reason() {
        let p = Phase::Starting.step(Input::HandshakeTimeout);
        let Phase::Stopped { reason, stderr } = &p else { panic!("{p:?}") };
        assert!(reason.contains("did not start within 5 seconds"), "{reason}");
        assert!(stderr.is_empty());
        // The dropped session's exit brings the stderr tail, not a new reason.
        let p = p.step(exited(0, &["waiting for GPU…"]));
        assert_eq!(p, Phase::Stopped { reason: reason.clone(), stderr: vec!["waiting for GPU…".into()] });
    }

    #[test]
    fn spawn_failures_and_exit_reasons() {
        let p = Phase::Starting.step(Input::SpawnFailed("Permission denied".into()));
        assert!(matches!(&p, Phase::Stopped { reason, .. } if reason == "Could not start the plugin: Permission denied"));
        assert_eq!(exit_reason(Some(status_from_code(0)), None), "The plugin exited.");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt as _;
            assert_eq!(exit_reason(Some(ExitStatus::from_raw(9)), None), "The plugin was killed by signal 9.");
        }
        assert_eq!(exit_reason(None, Some("protocol mismatch")), "The plugin was stopped: protocol mismatch");
        assert_eq!(exit_reason(None, None), "The plugin stopped.");
    }
}
