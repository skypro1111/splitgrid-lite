//! The bridge that lets agents running in our terminals drive the app (the
//! Electron app's agent-* bridges), and the agent zones their panes go in.
//!
//! An agent finds us through its terminal's env: `$SPLITGRID_TERMINAL` (the
//! pane's container id), the receiver's endpoints and a per-run token, plus
//! the bundled helper scripts the skills call (`$SPLITGRID_TERMINAL_CLI`, …).
//! What gets injected follows the user's Agent integrations settings, which
//! live in `app-settings.json` shared with the Electron app.

pub mod activity;
pub mod antigravity;
pub mod attention;
pub mod browser_cmd;
pub mod ext_channel;
pub mod ext_protocol;
pub mod ext_route;
pub mod handoff;
pub mod history_cmd;
pub mod install;
pub mod limit;
pub mod notify;
pub mod plugin_cmd;
pub mod resume;
pub mod server;
pub mod sql_cmd;
pub mod sftp_cmd;
pub mod terminal_cmd;
#[cfg(feature = "exp-whiteboard")]
pub mod whiteboard_cmd;
pub mod zones;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;
fn now_ms() -> u64 {
    crate::model::workspace::now_ms().max(0) as u64
}
use serde_json::Value;

pub struct AgentConfig {
    pub port: u16,
    /// The per-run secret every command (but hooks) must carry.
    pub token: String,
    helpers: PathBuf,
    settings_file: PathBuf,
    /// The companion browser extension's channel (`tab:` surfaces), when served.
    ext: Option<std::sync::Arc<ext_channel::Channel>>,
}

/// The Agent integrations switches (Settings → Agent integrations).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Switches {
    pub integrations: bool,
    pub terminal_control: bool,
}

impl AgentConfig {
    pub fn new(port: u16, data_dir: &Path) -> Self {
        let fresh =
            || base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 24]>());
        // Persistent terminals outlive a run: their shells keep the token they started with.
        let token = crate::ptyd::stable_agent_token(data_dir, fresh).unwrap_or_else(fresh);
        Self {
            port,
            token,
            helpers: helpers_dir(),
            settings_file: data_dir.join("app-settings.json"),
            ext: None,
        }
    }

    /// With the browser-extension channel the receiver serves on `/ext`.
    pub fn with_ext(mut self, ext: std::sync::Arc<ext_channel::Channel>) -> Self {
        self.ext = Some(ext);
        self
    }

    pub fn ext(&self) -> Option<&std::sync::Arc<ext_channel::Channel>> {
        self.ext.as_ref()
    }

    /// Read fresh each time: the user may flip them in either app (cached by file stamp).
    pub fn switches(&self) -> Switches {
        let v = crate::app_settings::read_cached(&self.settings_file);
        let on = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
        let integrations = on("agentIntegrations");
        Switches { integrations, terminal_control: integrations && on("agentTerminalControl") }
    }

    /// (system notifications on, notify on Waiting, mute all), as the user set them.
    pub fn notify_prefs(&self) -> (bool, bool, bool) {
        let v = crate::app_settings::read_cached(&self.settings_file);
        let flag = |k: &str, default: bool| v.get(k).and_then(Value::as_bool).unwrap_or(default);
        (flag("systemNotifications", true), flag("notifyOnWaiting", true), flag("muteAll", false))
    }

    pub fn is_token(&self, value: &Value) -> bool {
        value.as_str().is_some_and(|t| constant_time_eq(t.as_bytes(), self.token.as_bytes()))
    }

    /// The env for a new terminal in pane `terminal`; empty when integrations are off.
    pub fn env_for(&self, terminal: &str) -> HashMap<String, String> {
        let sw = self.switches();
        let mut env = HashMap::new();
        if !sw.integrations {
            return env;
        }
        let base = format!("http://127.0.0.1:{}", self.port);
        let helper = |stem: &str| self.helpers.join(crate::platform::helper_script_name(stem)).to_string_lossy().into_owned();
        env.insert("SPLITGRID_TERMINAL".into(), terminal.to_owned());
        env.insert("SPLITGRID_HOOK_ENDPOINT".into(), format!("{base}/hook"));
        env.insert("SPLITGRID_HOOK_CLI".into(), helper("splitgrid-hook"));
        // Browser control rides the master switch alone, as in Electron.
        env.insert("SPLITGRID_BROWSER_ENDPOINT".into(), format!("{base}/browser"));
        env.insert("SPLITGRID_BROWSER_CLI".into(), helper("splitgrid-browser"));
        env.insert("SPLITGRID_BROWSER_TOKEN".into(), self.token.clone());
        // Plugin panes ride the master switch too (each plugin is also off until the user enables it).
        env.insert("SPLITGRID_PLUGIN_ENDPOINT".into(), format!("{base}/plugin"));
        env.insert("SPLITGRID_PLUGIN_CLI".into(), helper("splitgrid-plugin"));
        env.insert("SPLITGRID_PLUGIN_TOKEN".into(), self.token.clone());
        if sw.terminal_control {
            env.insert("SPLITGRID_TERMINAL_ENDPOINT".into(), format!("{base}/terminal"));
            env.insert("SPLITGRID_TERMINAL_CLI".into(), helper("splitgrid-terminal"));
            env.insert("SPLITGRID_TERMINAL_TOKEN".into(), self.token.clone());
        }
        sftp_cmd::add_env(self, &mut env);
        sql_cmd::add_env(self, &mut env);
        #[cfg(feature = "exp-whiteboard")]
        whiteboard_cmd::add_env(self, &mut env);
        // Workspace history: Agent integrations AND the user's history consent.
        history_cmd::add_env(self, &mut env);
        env
    }
}

/// The helper scripts: in the app bundle's Resources, else (a dev build) this
/// repo's resources/helpers (or resources/helpers/windows on Windows).
pub(crate) fn helpers_dir() -> PathBuf {
    crate::platform::helpers_dir()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// gpui-agent's variables, taken out of our env by [`scrub_inherited_env`]: only a `ui-agent`
/// build reads them (src/ui_agent_host.rs), and our shells must never inherit them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct UiAgentEnv {
    /// GPUI_AGENT_SOCKET: the socket `gpui-agent launch` asked us to serve on.
    pub socket: Option<String>,
    /// GPUI_AGENT.
    pub announce: Option<String>,
}

/// Whether an inherited variable comes out of our env: any SPLITGRID_* (launched from another
/// SplitGrid's terminal; our shells must only ever see our own) except our own development
/// switches (SPLITGRID_DEBUG_*, SPLITGRID_HUD), and gpui-agent's GPUI_AGENT*.
fn scrubbed(key: &str) -> bool {
    (key.starts_with("SPLITGRID_") && !key.starts_with("SPLITGRID_DEBUG") && key != "SPLITGRID_HUD") || key.starts_with("GPUI_AGENT")
}

/// Drop what [`scrubbed`] names from our env; returns gpui-agent's variables.
pub fn scrub_inherited_env() -> UiAgentEnv {
    let mut ui = UiAgentEnv::default();
    for (key, value) in std::env::vars_os() {
        let k = key.to_string_lossy();
        if !scrubbed(&k) {
            continue;
        }
        match &*k {
            "GPUI_AGENT_SOCKET" => ui.socket = value.into_string().ok(),
            "GPUI_AGENT" => ui.announce = value.into_string().ok(),
            _ => {}
        }
        // SAFETY: called first thing in main, before any other thread exists.
        unsafe { std::env::remove_var(&key) };
    }
    ui
}

impl crate::app::AppView {
    /// The env for a shell in pane `id`: the bridge's (nothing when it is off),
    /// plus FORCE_HYPERLINK when the user turned links on.
    pub(crate) fn agent_env(&self, id: &str) -> HashMap<String, String> {
        let mut env = self.agent.as_ref().map(|a| a.env_for(id)).unwrap_or_default();
        crate::terminal::add_hyperlink_env(&mut env, &self.store.app_settings());
        env
    }

    /// Keep the agent session a hook reports in its terminal's container
    /// (resume::Resume), saving the workspace only when it changed.
    fn remember_agent_session(&mut self, terminal: &str, payload: &serde_json::Value, cx: &mut gpui_kit::Context<Self>) {
        let Some(mut found) = resume::Resume::from_hook(payload, self.attention.session(terminal)) else { return };
        if self.one_shot_sessions.contains(&found.session_id) {
            return;
        }
        let saved = self.state.workspaces.iter().find_map(|w| w.container(terminal)).and_then(|c| resume::Resume::load(&c.content.extra));
        // The launcher: from the line that started a new agent process when it
        // can be read, else the one this terminal's agent was started with before.
        let typed = resume::Resume::is_launch(payload).then(|| self.panes.get(terminal).and_then(|p| p.view.read(cx).last_submitted())).flatten();
        found.launcher = match typed {
            Some(line) => resume::launcher_of(&line, &found.agent),
            None => saved.as_ref().filter(|s| s.agent == found.agent).and_then(|s| s.launcher.clone()),
        };
        if saved.as_ref() == Some(&found) {
            return;
        }
        // A new session: kept only when it is interactive. A `claude -p` typed at
        // the prompt would otherwise replace the session worth resuming.
        let shell = self.panes.get(terminal).and_then(|p| p.view.read(cx).shell_pid());
        let tree = shell.map(crate::terminal::procinfo::tree).unwrap_or_default();
        if resume::only_one_shot(tree.iter().map(|e| e.command.as_str())) {
            self.one_shot_sessions.insert(found.session_id);
            return;
        }
        let Some(content) = self.state.workspaces.iter_mut().find_map(|w| w.container_mut(terminal)).map(|c| &mut c.content) else { return };
        content.extra.insert(resume::KEY.into(), found.to_value());
        self.changed(cx);
    }

    /// Claude stopped at its usage limit: with auto-continue on, type `continue`
    /// a minute after the reset (agent::limit). A prompt the user sends first,
    /// a new session or its end call the wait off.
    fn on_limit_hook(&mut self, terminal: &str, payload: &serde_json::Value, cx: &mut gpui_kit::Context<Self>) {
        if limit::ends_wait(payload) {
            if self.limit_waits.remove(terminal).is_some() {
                log::info!("[auto-continue] term={terminal}: went on before the reset");
            }
            return;
        }
        let Some(resets) = limit::from_hook(payload) else {
            if payload.get("error").and_then(serde_json::Value::as_str) == Some("rate_limit") {
                // Kept for the first real limit: what Claude said, if no reset time was read from it.
                log::info!("[auto-continue] term={terminal}: rate_limit with no reset time: {:?}", payload.get("last_assistant_message"));
            }
            return;
        };
        if self.store.app_settings().get(limit::SETTING).and_then(serde_json::Value::as_bool) != Some(true) {
            return;
        }
        let now = chrono::Local::now().naive_local();
        let due = limit::due(now, resets);
        if !limit::worth_waiting(self.limit_answered.get(terminal).copied(), due, now) {
            log::info!("[auto-continue] term={terminal}: the reset at {due} was answered already; leaving it to you");
            return;
        }
        let wait = (due - now).to_std().unwrap_or_default();
        log::info!("[auto-continue] term={terminal}: usage limit, continuing at {due}");
        let id = terminal.to_owned();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.limit_waits.remove(&id);
                this.limit_answered.insert(id.clone(), due);
                this.continue_after_limit(&id, cx);
            });
        });
        self.limit_waits.insert(terminal.to_owned(), task);
    }

    /// The wait is over: `continue` + Enter, if the setting is still on and the
    /// terminal still runs claude, idle.
    fn continue_after_limit(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let on = self.store.app_settings().get(limit::SETTING).and_then(serde_json::Value::as_bool) == Some(true);
        let Some(pane) = self.panes.get(id) else { return };
        let claude = pane.process.as_ref().is_some_and(|p| p.name == "claude");
        if !on || !claude || self.attention.is_working(id) {
            log::info!("[auto-continue] term={id}: skipped (on={on}, claude={claude})");
            return;
        }
        log::info!("[auto-continue] term={id}: usage limit reset, typing {:?}", limit::MESSAGE);
        pane.view.update(cx, |v, _| {
            v.paste_text(limit::MESSAGE);
            // Enter without the command capture recording "continue" as typed by the user.
            v.write_input(b"\r".to_vec());
        });
    }

    /// Type a pane's resume command at its shell's prompt (the header's Resume button).
    pub(crate) fn resume_agent_session(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let Some(found) = self.state.workspaces.iter().find_map(|w| w.container(id)).and_then(|c| resume::Resume::load(&c.content.extra)) else { return };
        let Some(pane) = self.panes.get(id) else { return };
        let shell_cwd = pane.process.as_ref().and_then(|p| p.cwd.clone());
        let template = self.store.app_settings().get(resume::RESUME_SETTING).and_then(serde_json::Value::as_str).map(str::to_owned);
        let line = found.command(shell_cwd.as_deref(), template.as_deref());
        pane.view.update(cx, |v, cx| v.type_text(&format!("{line}\r"), cx));
        self.focus_pending_now();
        cx.notify();
    }

    /// Recompute the agent terminals' status and raise what the user should hear about.
    pub(crate) fn refresh_attention(&mut self, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Self>) {
        use attention::{Alert, Term};
        let now = now_ms();
        self.attention.sweep(now);
        let focused = window.is_window_active();
        self.window_active = focused;
        crate::presence::note_lite_window_active(focused);
        let viewing = focused.then(|| self.state.active_workspace_id.clone()).flatten();
        let terms: Vec<Term> = self
            .state
            .workspaces
            .iter()
            .flat_map(|ws| {
                ws.containers.iter().filter(|c| c.content.kind == crate::model::workspace::ContentType::Terminal).map(|c| Term {
                    workspace: &ws.id,
                    id: &c.id,
                    is_agent: self
                        .panes
                        .get(&c.id)
                        .and_then(|p| p.process.as_ref())
                        .is_some_and(|p| attention::AGENT_COMMANDS.contains(&p.name.as_str())),
                })
            })
            .collect();
        // What the user is looking at no longer needs its banner in Notification Center.
        if let Some(v) = viewing.as_deref() {
            notify::withdraw(terms.iter().filter(|t| t.workspace == v).map(|t| t.id));
        }
        let before = (self.attention.kinds.clone(), self.attention.unviewed.clone());
        let alerts = self.attention.recompute(&terms, viewing.as_deref(), now);
        if before != (self.attention.kinds.clone(), self.attention.unviewed.clone()) {
            cx.notify();
        }

        if alerts.is_empty() {
            return;
        }
        let Some(cfg) = self.agent.clone() else { return };
        let (system, on_waiting, mute_all) = cfg.notify_prefs();
        let watched = self.watched_pane().map(str::to_owned);
        for (alert, id, ws_id) in alerts {
            if alert == Alert::Waiting && !on_waiting {
                continue;
            }
            let Some(ws) = self.state.workspaces.iter().find(|w| w.id == ws_id) else { continue };
            // The sound plays focused or not (useAgentAttention); the banner unless the user is looking at that
            // pane (crate::presence): another pane, another workspace or a minute away from the Mac gets one.
            crate::app_settings::play_alert_sound(&self.store.app_settings(), &ws.extra);
            if mute_all || !system || watched.as_deref() == Some(id.as_str()) || ws.extra.get("notifyMuted").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let label = ws
                .container(&id)
                .map(|c| c.content.custom_name.clone().filter(|n| !n.trim().is_empty()).or(c.content.label.clone()).unwrap_or_else(|| "Terminal".into()))
                .unwrap_or_else(|| "Terminal".into());
            let (state, fallback) = match alert {
                Alert::Done => ("Done", "Finished its turn"),
                Alert::Waiting => ("waiting for you", "Needs your input"),
            };
            let body = self.attention.detail(&id, alert).unwrap_or(fallback).to_owned();
            notify::post(&notify::Alert {
                target: notify::Target { env: self.env_id.clone(), workspace: ws_id.clone(), terminal: id.clone() },
                title: &format!("{} · {label} — {state}", ws.name),
                subtitle: None,
                body: &body,
            });
        }
    }

    /// A zone pane's tray button: collapse it into the tray or bring it back out.
    pub(crate) fn toggle_zone_tray(&mut self, id: &str, cx: &mut gpui_kit::Context<Self>) {
        let Some(ws) = self.state.workspaces.iter_mut().find(|w| w.container(id).is_some()) else { return };
        let tree = ws.layout_tree.as_ref();
        let Some(place) = zones::zone_places(tree).get(id).copied() else { return };
        let anchor = zones::zone_of_pane(tree, id).map(|t| t.terminal);
        if let Some(next) = zones::move_zone_pane(tree, id, place == zones::ZonePlace::Main, anchor.as_deref()) {
            ws.layout_tree = Some(next);
            self.changed(cx);
        }
    }

    /// One request from the receiver; answered before returning.
    pub(crate) fn handle_agent_request(&mut self, req: server::Request, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<Self>) {
        use serde_json::json;
        let Some(cfg) = self.agent.clone() else {
            req.respond(json!({}));
            return;
        };
        let kind = req.kind.clone();
        let req_body = req.body.clone();
        match kind.as_str() {
            // Agent lifecycle hooks: no token (they only report state).
            "hook" => {
                let terminal = req.query("terminal").map(str::to_owned).or_else(|| req.body["terminal"].as_str().map(str::to_owned));
                let mut event = req.query("event").map(str::to_owned).or_else(|| req.body["event"].as_str().map(str::to_owned));
                let pre_normalized = req.antigravity_event.clone();
                req.respond(json!({}));
                // Antigravity's payloads are pre-normalized on the HTTP worker thread in server.rs.
                let mut req_body = req_body;
                let from_antigravity = if let Some(ev) = pre_normalized {
                    event = Some(ev);
                    true
                } else if antigravity::is_antigravity(&req_body) {
                    let home = std::env::home_dir().unwrap_or_default();
                    match antigravity::normalize(&req_body, &home) {
                        Some((e, body)) => {
                            event = Some(e.to_owned());
                            req_body = body;
                            true
                        }
                        None => return,
                    }
                } else {
                    false
                };
                if let (Some(terminal), Some(event)) = (terminal, event)
                    && self.state.workspaces.iter().any(|w| w.container(&terminal).is_some())
                {
                    let changed = self.attention.on_hook(&terminal, &event, &req_body, now_ms());
                    self.remember_agent_session(&terminal, &req_body, cx);
                    self.on_limit_hook(&terminal, &req_body, cx);
                    if changed {
                        self.refresh_attention(window, cx);
                    }
                    // SplitGrid Remote: the session, its new state and what its transcript gained.
                    self.remote_on_hook(&terminal, from_antigravity, &req_body, cx);
                }
            }
            "terminal" => {
                let reply = if !cfg.is_token(&req.body["token"]) {
                    json!({ "ok": false, "error": "unauthorized" })
                } else if !cfg.switches().terminal_control {
                    json!({ "ok": false, "error": "terminal_control_disabled",
                            "message": "Cross-terminal control is disabled. Enable it in Settings → Agent integrations." })
                } else {
                    let terminal = req.body["terminal"].as_str().unwrap_or_default().to_owned();
                    let argv: Vec<String> =
                        req.body["argv"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                    self.run_terminal_command(&terminal, &argv, window, cx)
                };
                req.respond(reply);
            }
            "browser" => {
                if !cfg.is_token(&req.body["token"]) {
                    req.respond(json!({ "ok": false, "error": "unauthorized" }));
                    return;
                }
                if !cfg.switches().integrations {
                    req.respond(json!({ "ok": false, "error": "agent_integrations_disabled",
                                        "message": "Agent integrations are off. Enable them in Settings → Agent integrations." }));
                    return;
                }
                let terminal = req.body["terminal"].as_str().unwrap_or_default().to_owned();
                let argv: Vec<String> =
                    req.body["argv"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                match self.run_browser_command(&terminal, &argv, window, cx) {
                    browser_cmd::Answer::Now(v) => req.respond(v),
                    browser_cmd::Answer::Later(task) => cx.spawn(async move |_, _| req.respond(task.await)).detach(),
                }
            }
            "plugin" => {
                if !cfg.is_token(&req.body["token"]) {
                    req.respond(json!({ "ok": false, "error": "unauthorized" }));
                    return;
                }
                if !cfg.switches().integrations {
                    req.respond(json!({ "ok": false, "error": "agent_integrations_disabled",
                                        "message": "Agent integrations are off. Enable them in Settings → Agent integrations." }));
                    return;
                }
                let terminal = req.body["terminal"].as_str().unwrap_or_default().to_owned();
                let argv: Vec<String> =
                    req.body["argv"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
                // The agent's shell's directory, for commands that take relative paths.
                let cwd = req.body["cwd"].as_str().filter(|c| c.starts_with('/')).map(PathBuf::from);
                match self.run_plugin_command(&terminal, &argv, cwd, window, cx) {
                    browser_cmd::Answer::Now(v) => req.respond(v),
                    browser_cmd::Answer::Later(task) => cx.spawn(async move |_, _| req.respond(task.await)).detach(),
                }
            }
            "sftp" => self.handle_sftp_request(req, &cfg, cx),
            "sql" => self.handle_sql_request(req, &cfg, window, cx),
            #[cfg(feature = "exp-whiteboard")]
            "whiteboard" => self.handle_whiteboard_request(req, &cfg, window, cx),
            "history" => self.handle_history_request(req, &cfg, cx),
            other => req.respond(json!({
                "ok": false,
                "error": "not_supported",
                "message": format!("SplitGrid Lite doesn't handle /{other} yet"),
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scrubbed_variables() {
        use super::scrubbed;
        for key in ["SPLITGRID_TERMINAL", "SPLITGRID_BROWSER_TOKEN", "GPUI_AGENT_SOCKET", "GPUI_AGENT", "GPUI_AGENT_SESSION"] {
            assert!(scrubbed(key), "{key}");
        }
        for key in ["SPLITGRID_DEBUG_UI_AGENT", "SPLITGRID_DEBUG_LAYOUT", "SPLITGRID_HUD", "HOME", "PATH"] {
            assert!(!scrubbed(key), "{key}");
        }
    }

    use super::*;

    #[test]
    fn env_follows_the_switches() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AgentConfig::new(19568, dir.path());
        assert!(cfg.env_for("c-1").is_empty(), "no settings file: integrations off");

        std::fs::write(dir.path().join("app-settings.json"), r#"{"agentIntegrations":true}"#).unwrap();
        let env = cfg.env_for("c-1");
        assert_eq!(env["SPLITGRID_TERMINAL"], "c-1");
        assert_eq!(env["SPLITGRID_HOOK_ENDPOINT"], "http://127.0.0.1:19568/hook");
        assert!(!env.contains_key("SPLITGRID_TERMINAL_TOKEN"));
        assert_eq!(env["SPLITGRID_BROWSER_ENDPOINT"], "http://127.0.0.1:19568/browser");
        assert!(env["SPLITGRID_BROWSER_CLI"].ends_with(&crate::platform::helper_script_name("splitgrid-browser")));
        assert_eq!(env["SPLITGRID_BROWSER_TOKEN"], cfg.token);
        assert_eq!(env["SPLITGRID_PLUGIN_ENDPOINT"], "http://127.0.0.1:19568/plugin");
        assert!(env["SPLITGRID_PLUGIN_CLI"].ends_with(&crate::platform::helper_script_name("splitgrid-plugin")));
        assert!(std::path::Path::new(&env["SPLITGRID_PLUGIN_CLI"]).is_file(), "the helper ships in resources/helpers");
        assert_eq!(env["SPLITGRID_PLUGIN_TOKEN"], cfg.token);

        std::fs::write(dir.path().join("app-settings.json"), r#"{"agentIntegrations":true,"agentTerminalControl":true}"#).unwrap();
        let env = cfg.env_for("c-1");
        assert_eq!(env["SPLITGRID_TERMINAL_TOKEN"], cfg.token);
        assert!(env["SPLITGRID_TERMINAL_CLI"].ends_with(&crate::platform::helper_script_name("splitgrid-terminal")));
        assert!(cfg.is_token(&Value::String(cfg.token.clone())));
        assert!(!cfg.is_token(&Value::String("nope".into())));
    }
}
