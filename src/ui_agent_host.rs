//! Development aid (cargo feature `ui-agent`, never in release bundles): lets the `gpui-agent`
//! command line see and drive this build's windows: snapshots of what each frame drew, clicks,
//! typing, waits and screenshots rendered by the app itself (no Screen Recording permission).
//! See crates/ui-agent and scripts/ui-agent.sh.
//!
//! Serves only when SPLITGRID_DEBUG_UI_AGENT=1: on the socket `gpui-agent launch` named
//! (GPUI_AGENT_SOCKET), else announced for `gpui-agent attach`. Either way an owner-only Unix
//! socket, never a network port.

use gpui_kit::*;

use crate::agent::UiAgentEnv;

/// The switch that has to be on for a `ui-agent` build to serve anything.
pub const SWITCH: &str = "SPLITGRID_DEBUG_UI_AGENT";

/// Where to serve, given the switch's value and the gpui-agent variables taken from the env.
pub fn endpoint(switch: Option<&str>, inherited: &UiAgentEnv) -> Option<ui_agent::Endpoint> {
    if switch != Some("1") {
        return None;
    }
    // The switch alone announces, so `gpui-agent attach` finds the app.
    ui_agent::Endpoint::from_env_values(inherited.socket.as_deref(), Some("1"))
}

/// Start serving when the switch is on, with probes for the state agents most often need.
pub fn init(inherited: UiAgentEnv, cx: &mut App) {
    let Some(endpoint) = endpoint(std::env::var(SWITCH).ok().as_deref(), &inherited) else {
        if inherited.socket.is_some() {
            log::warn!("ui-agent: GPUI_AGENT_SOCKET is set but {SWITCH} is not 1; not serving");
        }
        return;
    };
    log::info!("ui-agent: serving gpui-agent on {endpoint:?}");
    ui_agent::start(cx, endpoint);
    ui_agent::probe(cx, "data_dir", |cx| serde_json::json!(cx.global::<crate::windows::Shared>().store.dir()));
    ui_agent::probe(cx, "windows", windows);
}

/// Each window's environment, active workspace and its panes (container id and type).
fn windows(cx: &mut App) -> serde_json::Value {
    let mut out = Vec::new();
    for handle in cx.windows() {
        let Some(view) = crate::windows::app_view(handle, cx) else { continue };
        let view = view.read(cx);
        let workspace = view.state.active();
        let panes: Vec<_> = workspace
            .map(|w| w.containers.iter().map(|c| serde_json::json!({ "id": c.id, "type": c.content.kind })).collect())
            .unwrap_or_default();
        out.push(serde_json::json!({
            "window": handle.window_id().as_u64(),
            "env": view.env_id,
            "workspace": workspace.map(|w| w.name.clone()),
            "panes": panes,
        }));
    }
    serde_json::Value::Array(out)
}

#[cfg(test)]
mod tests {
    use super::endpoint;
    use crate::agent::UiAgentEnv;
    use std::path::PathBuf;

    #[test]
    fn serves_only_with_the_switch() {
        let launched = UiAgentEnv { socket: Some("/tmp/s.sock".into()), announce: None };
        assert_eq!(endpoint(None, &launched), None);
        assert_eq!(endpoint(Some("0"), &launched), None);
        assert_eq!(endpoint(Some("1"), &launched), Some(ui_agent::Endpoint::Socket(PathBuf::from("/tmp/s.sock"))));
        assert_eq!(endpoint(Some("1"), &UiAgentEnv::default()), Some(ui_agent::Endpoint::Announce));
        // GPUI_AGENT=1 alone is not enough.
        assert_eq!(endpoint(None, &UiAgentEnv { socket: None, announce: Some("1".into()) }), None);
    }
}
