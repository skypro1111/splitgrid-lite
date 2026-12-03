//! `sg-plugin` commands: an agent opens and drives the plugin panes (crate::plugin) of ITS OWN workspace through
//! `$SPLITGRID_PLUGIN_CLI`, the way it drives browser panes.
//!
//! Reach: only plugins that are installed, valid and switched on in Settings → Plugins. An agent names a plugin by
//! id and nothing else: it can't install or enable one, or point at an executable.
//!
//! Ownership and zones are the browser's (`browser_cmd`): a pane belongs to the agent that opened it
//! (`pluginOwnerTerminal` + `pluginOwnerZone` on the container), commands without `--target` act on the caller's
//! own pane of that plugin, a lone unowned one is claimed, ambiguity is reported. New panes open in the caller's
//! zone (`--zone/--at/--split`), and only zone panes can be closed.
//!
//! Arguments (`parse`):
//!   1. `list` and `help` as the first word are the host's (so plugins with those ids can't be reached).
//!   2. Otherwise the first word is the plugin id. Host flags right after it are read; the next word is the
//!      command (`help` when there is none).
//!   3. For the host's own commands (`open`, `close`, `screenshot`, `help`) the host flags `--target`, `--zone`,
//!      `--at`, `--split` and `--timeout` are read anywhere after the command.
//!   4. For any other command (forwarded to the plugin) only `--target`, `--timeout` and `--zone` are read; every
//!      other word goes to the plugin verbatim and in order.
//!   5. In both cases a literal `--` ends the host's flags: it is dropped, and everything after it (`--target`
//!      included) is the plugin's. Flags take `--flag value` or `--flag=value`; a flag without a value, or a
//!      `--timeout` that isn't a number of milliseconds, is an error.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::{AsyncApp, Context, Entity, WeakEntity, Window};
use serde_json::{Map, Value, json};
use sg_plugin::host::Manifest;
use sg_plugin::proto::Source;

use super::browser_cmd::{Answer, OwnerKeys, TargetDecision, claim_in, decide_target, owner_key_in, save_screenshot, screenshot_dir};
use super::terminal_cmd::{fail, ok, reply, valid_zone_name, zone_panes};
use super::zones::{self, ZoneOwner};
use crate::app::AppView;
use crate::model::workspace::{Container, ContainerContent, ContentType};
use crate::plugin::pane::PluginPane;
use crate::plugin::{Availability, Registry};

pub const PLUGIN_OWNER: OwnerKeys = OwnerKeys { terminal: "pluginOwnerTerminal", zone: "pluginOwnerZone" };

/// A forwarded command's wait for the plugin's reply unless `--timeout` says otherwise.
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
/// One request's whole budget (start, readiness, the plugin's reply): below the helper's 35 s curl limit and the
/// receiver's 36 s, so our own timeout answers first.
pub const BUDGET_MS: u64 = 32_000;
/// How long `open` waits for the plugin to answer its handshake (the pane gives up after 5 s itself).
const READY_WAIT: Duration = Duration::from_secs(6);

/// The commands the host answers itself; everything else goes to the plugin.
const HOST_COMMANDS: [&str; 4] = ["open", "close", "screenshot", "help"];
const ALL_FLAGS: [&str; 5] = ["target", "zone", "at", "split", "timeout"];
const FORWARD_FLAGS: [&str; 3] = ["target", "timeout", "zone"];

// ─── argv ────────────────────────────────────────────────────────────────────

#[derive(Debug, Default, PartialEq)]
pub struct HostFlags {
    pub target: Option<String>,
    pub zone: Option<String>,
    pub at: Option<String>,
    pub split: Option<String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub enum Invocation {
    /// `list`: the enabled plugins and the workspace's plugin panes.
    List(HostFlags),
    /// `help` alone.
    Help,
    /// `<plugin> <command> [args…]`.
    Plugin { id: String, command: String, args: Vec<String>, flags: HostFlags },
}

/// Read one host flag at `arg` if it is one of `allowed` (consuming its value from `rest`). Ok(false): not a flag
/// of ours, the word is the plugin's.
fn take_flag<'a>(arg: &str, rest: &mut impl Iterator<Item = &'a String>, allowed: &[&str], flags: &mut HostFlags) -> Result<bool, Value> {
    let Some(body) = arg.strip_prefix("--") else { return Ok(false) };
    let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v.to_owned())));
    if !allowed.contains(&name) {
        return Ok(false);
    }
    let Some(value) = inline.or_else(|| rest.next().cloned()) else {
        return Err(fail("missing_value", format!("--{name} needs a value (put `--` before words meant for the plugin)")));
    };
    match name {
        "target" => flags.target = Some(value),
        "zone" => flags.zone = Some(value),
        "at" => flags.at = Some(value),
        "split" => flags.split = Some(value),
        _ => {
            let ms = value.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0);
            let Some(ms) = ms else { return Err(fail("bad_timeout", "--timeout takes a number of milliseconds")) };
            flags.timeout_ms = Some((ms as u64).min(BUDGET_MS));
        }
    }
    Ok(true)
}

/// Host flags (of `allowed`) out of `words` up to the first `--`, which is dropped; the rest, in order.
fn split_flags(words: &[String], allowed: &[&str], flags: &mut HostFlags) -> Result<Vec<String>, Value> {
    let mut args = Vec::new();
    let mut it = words.iter();
    while let Some(w) = it.next() {
        if w == "--" {
            args.extend(it.cloned());
            break;
        }
        if !take_flag(w, &mut it, allowed, flags)? {
            args.push(w.clone());
        }
    }
    Ok(args)
}

/// See the module doc for the rule.
pub fn parse(argv: &[String]) -> Result<Invocation, Value> {
    let first = argv.first().map(String::as_str).unwrap_or("");
    match first {
        "" | "help" | "--help" | "-h" if argv.len() <= 1 => return Ok(Invocation::Help),
        // `help <plugin>` is `<plugin> help` (built here, not by parsing again: `help help` would never end).
        "help" | "--help" | "-h" => {
            let id = &argv[1];
            if id.starts_with('-') || id == "help" || id == "list" {
                return Ok(Invocation::Help);
            }
            return Ok(Invocation::Plugin { id: id.clone(), command: "help".into(), args: Vec::new(), flags: HostFlags::default() });
        }
        "list" => {
            let mut flags = HostFlags::default();
            split_flags(&argv[1..], &ALL_FLAGS, &mut flags)?;
            return Ok(Invocation::List(flags));
        }
        _ => {}
    }
    if first.starts_with('-') {
        return Err(fail("usage", "usage: splitgrid-plugin <plugin> <command> [args…]   (run `list` for the plugins)"));
    }
    let mut flags = HostFlags::default();
    let mut it = argv[1..].iter();
    let mut command = None;
    while let Some(w) = it.next() {
        if w == "--" {
            command = it.next().cloned();
            break;
        }
        if !take_flag(w, &mut it, &ALL_FLAGS, &mut flags)? {
            command = Some(w.clone());
            break;
        }
    }
    let rest: Vec<String> = it.cloned().collect();
    let command = command.unwrap_or_else(|| "help".into());
    let allowed: &[&str] = if HOST_COMMANDS.contains(&command.as_str()) { &ALL_FLAGS } else { &FORWARD_FLAGS };
    let args = split_flags(&rest, allowed, &mut flags)?;
    Ok(Invocation::Plugin { id: first.to_owned(), command, args, flags })
}

// ─── Reach ───────────────────────────────────────────────────────────────────

/// The manifest of plugin `id` if an agent may use it (installed, valid, switched on), or the refusal.
pub fn reach(registry: Option<&Registry>, id: &str) -> Result<Manifest, Value> {
    let enabled: Vec<String> = registry.map(|r| r.enabled_plugins().map(|m| m.id.clone()).collect()).unwrap_or_default();
    match registry.map(|r| r.availability(id)) {
        Some(Availability::Enabled(m)) => Ok(m.clone()),
        Some(Availability::Disabled(m)) => Err(reply(
            false,
            Some("plugin_disabled"),
            json!({ "plugin": id, "message": format!("plugin {} ({id}) is installed but switched off; ask the user to enable it in Settings → Plugins", m.name) }),
        )),
        _ => Err(reply(
            false,
            Some("unknown_plugin"),
            json!({ "plugin": id, "message": format!("no plugin \"{id}\" is installed; run `list` for the ones you can use"), "plugins": enabled }),
        )),
    }
}

// ─── Replies ─────────────────────────────────────────────────────────────────

/// The plugin's reply with the host's fields over it: `ok` is the plugin's (true when it doesn't say), then the
/// host's fields (which the plugin can't override), then the plugin's other fields. A reply that isn't an object
/// becomes an error.
pub fn merge_over(host: Map<String, Value>, inner: Value) -> Value {
    let inner = match inner {
        Value::Object(m) => m,
        Value::Null => Map::from_iter([("ok".to_owned(), false.into()), ("error".to_owned(), "no_result".into())]),
        other => Map::from_iter([("ok".to_owned(), false.into()), ("error".to_owned(), "bad_result".into()), ("raw".to_owned(), other)]),
    };
    let mut out = Map::new();
    out.insert("ok".into(), inner.get("ok").and_then(Value::as_bool).unwrap_or(true).into());
    out.extend(host.into_iter().filter(|(k, _)| k != "ok"));
    for (k, v) in inner {
        if k != "ok" && !out.contains_key(&k) {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

/// A forwarded command's reply, tagged with the pane that answered.
pub fn tag_reply(pane: &str, inner: Value) -> Value {
    merge_over(Map::from_iter([("pane".to_owned(), pane.into())]), inner)
}

/// A PNG's (width, height) from its IHDR chunk.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
    Some((be(16), be(20)))
}

const HOST_HELP: [&str; 9] = [
    "list                                   — the plugins you can use and the plugin panes here (with ownership)",
    "<plugin> open [args…]                  — open a pane of that plugin in your zone (or reuse yours), wait until",
    "     [--split right|down] [--at <pane>]  it is ready; with args, also sends the plugin `open <args…>`",
    "<plugin> close                         — close your pane of that plugin (zone panes only)",
    "<plugin> screenshot                    — PNG of the pane's latest frame: path, width, height",
    "<plugin> help                          — the plugin's own commands",
    "<plugin> <command> [args…]             — sent to the plugin; its JSON reply, tagged with the pane",
    "--target <pane> · --zone <name> · --timeout <ms> (default 30000)  — host flags; a literal -- ends them, so",
    "                                         words after it reach the plugin as they are",
];

fn general_help(registry: Option<&Registry>) -> Value {
    let plugins: Vec<String> = registry.map(|r| r.enabled_plugins().map(|m| m.id.clone()).collect()).unwrap_or_default();
    ok(json!({ "usage": "splitgrid-plugin <plugin> <command> [args…]   (acts on plugin panes in YOUR workspace only)", "commands": HOST_HELP, "plugins": plugins }))
}

fn plugin_help(m: &Manifest) -> Value {
    let commands: Vec<Value> = m.commands.iter().map(|c| json!({ "name": c.name, "usage": c.usage, "summary": c.summary })).collect();
    ok(json!({
        "plugin": m.id,
        "name": m.name,
        "version": m.version,
        "description": m.description,
        "usage": format!("splitgrid-plugin {} <command> [args…]", m.id),
        "commands": commands,
        "host": HOST_HELP,
    }))
}

// ─── Running ─────────────────────────────────────────────────────────────────

/// The panes of plugin `plugin_id` among `containers`: (id, owner key), for `decide_target`. Other plugins' panes
/// and other pane types aren't candidates, so `--target` naming one is "not found".
pub fn plugin_owners(containers: &[Container], plugin_id: &str) -> Vec<(String, Option<String>)> {
    containers.iter().filter(|c| c.content.plugin_id().as_deref() == Some(plugin_id)).map(|c| (c.id.clone(), owner_key_in(&c.content, &PLUGIN_OWNER))).collect()
}

fn remaining(started: Instant) -> Duration {
    Duration::from_millis(BUDGET_MS).saturating_sub(started.elapsed())
}

impl AppView {
    /// Run one `sg-plugin` command for the agent in pane `terminal`, whose shell is in `cwd`.
    pub(crate) fn run_plugin_command(&mut self, terminal: &str, argv: &[String], cwd: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Answer {
        let started = Instant::now();
        let invocation = match parse(argv) {
            Ok(i) => i,
            Err(e) => return Answer::Now(e),
        };
        let (id, command, args, flags) = match invocation {
            Invocation::Help => return Answer::Now(general_help(crate::plugin::registry(cx))),
            Invocation::List(flags) => {
                let Some(ws_ix) = self.workspace_ix_of(terminal) else { return Answer::Now(unknown_terminal()) };
                return Answer::Now(self.plugin_list(ws_ix, &ZoneOwner::new(terminal, flags.zone.as_deref()), cx));
            }
            Invocation::Plugin { id, command, args, flags } => (id, command, args, flags),
        };
        let manifest = match reach(crate::plugin::registry(cx), &id) {
            Ok(m) => m,
            Err(e) => return Answer::Now(e),
        };
        if command == "help" {
            return Answer::Now(plugin_help(&manifest));
        }
        let Some(ws_ix) = self.workspace_ix_of(terminal) else { return Answer::Now(unknown_terminal()) };
        if let Some(z) = &flags.zone
            && !valid_zone_name(z)
        {
            return Answer::Now(fail("bad_zone", "--zone takes a short name: letters, digits, \"-\", \"_\" or \".\" (up to 40)"));
        }
        let owner = ZoneOwner::new(terminal, flags.zone.as_deref());
        let me = format!("{}#{}", owner.terminal, owner.name);
        match command.as_str() {
            "open" => self.plugin_open(ws_ix, &manifest, args, &flags, &owner, &me, cwd, started, window, cx),
            "close" => Answer::Now(self.plugin_close(ws_ix, &manifest, &flags, &owner, &me, window, cx)),
            "screenshot" => self.plugin_screenshot(ws_ix, &manifest, &flags, &owner, &me, window, cx),
            _ => {
                let pane_id = match self.resolve_plugin(ws_ix, &manifest, &me, flags.target.as_deref(), &owner, cx) {
                    Ok(id) => id,
                    Err(e) => return Answer::Now(e),
                };
                let Some(pane) = self.open_plugin_pane(&pane_id, window, cx) else { return Answer::Now(not_running(&pane_id)) };
                let timeout = Duration::from_millis(flags.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)).min(remaining(started));
                let argv: Vec<String> = std::iter::once(command).chain(args).collect();
                let reply = pane.read(cx).command(argv, cwd, Source::Agent, timeout, cx);
                Answer::Later(cx.spawn(async move |_, _| tag_reply(&pane_id, reply.await)))
            }
        }
    }

    fn workspace_ix_of(&self, terminal: &str) -> Option<usize> {
        self.state.workspaces.iter().position(|w| w.container(terminal).is_some())
    }

    fn plugin_owners(&self, ws_ix: usize, plugin_id: &str) -> Vec<(String, Option<String>)> {
        plugin_owners(&self.state.workspaces[ws_ix].containers, plugin_id)
    }

    fn plugin_pane_info(&self, c: &Container, me: &str, in_zone: &[String], cx: &Context<Self>) -> Value {
        let plugin = c.content.plugin_id().unwrap_or_default();
        let mut info = json!({ "pane": c.id, "plugin": plugin, "title": self.plugin_title(&c.id, &c.content, cx) });
        if let Some(o) = c.content.extra_str(PLUGIN_OWNER.terminal) {
            info["owner"] = o.into();
            info["zone"] = c.content.extra_str(PLUGIN_OWNER.zone).unwrap_or_else(|| zones::DEFAULT_ZONE.into()).into();
        }
        info["mine"] = (owner_key_in(&c.content, &PLUGIN_OWNER).as_deref() == Some(me)).into();
        info["inZone"] = in_zone.contains(&c.id).into();
        let (state, reason) = match (crate::plugin::registry(cx).map(|r| r.availability(&plugin)), self.plugin_pane(&c.id)) {
            (Some(Availability::Disabled(_)), _) => ("disabled", None),
            (Some(Availability::NotInstalled) | None, _) => ("not_installed", None),
            (Some(Availability::Enabled(_)), None) => ("not_started", None),
            (Some(Availability::Enabled(_)), Some(p)) => {
                let p = p.read(cx);
                match p.stopped_reason() {
                    _ if p.is_ready() => ("running", None),
                    Some(r) => ("stopped", Some(r.to_owned())),
                    None => ("starting", None),
                }
            }
        };
        info["state"] = state.into();
        info["ready"] = (state == "running").into();
        if let Some(r) = reason {
            info["reason"] = r.into();
        }
        info
    }

    fn plugin_infos(&self, ws_ix: usize, ids: &[String], owner: &ZoneOwner, cx: &Context<Self>) -> Vec<Value> {
        let ws = &self.state.workspaces[ws_ix];
        let me = format!("{}#{}", owner.terminal, owner.name);
        let in_zone = zones::zone_pane_ids(ws.layout_tree.as_ref(), owner);
        ids.iter().filter_map(|id| ws.container(id)).map(|c| self.plugin_pane_info(c, &me, &in_zone, cx)).collect()
    }

    fn plugin_list(&self, ws_ix: usize, owner: &ZoneOwner, cx: &Context<Self>) -> Value {
        let plugins: Vec<Value> = crate::plugin::registry(cx)
            .map(|r| r.enabled_plugins().map(|m| json!({ "id": m.id, "name": m.name, "version": m.version, "description": m.description })).collect())
            .unwrap_or_default();
        let ids: Vec<String> =
            self.state.workspaces[ws_ix].containers.iter().filter(|c| c.content.kind == ContentType::Plugin).map(|c| c.id.clone()).collect();
        ok(json!({ "plugins": plugins, "panes": self.plugin_infos(ws_ix, &ids, owner, cx) }))
    }

    /// The existing pane of `m`'s plugin a command acts on (claimed now if it was a lone unowned one), or the refusal.
    fn resolve_plugin(&mut self, ws_ix: usize, m: &Manifest, me: &str, target: Option<&str>, owner: &ZoneOwner, cx: &mut Context<Self>) -> Result<String, Value> {
        let list = self.plugin_owners(ws_ix, &m.id);
        let panes = |this: &Self, ids: &[String]| this.plugin_infos(ws_ix, ids, owner, cx);
        let all: Vec<String> = list.iter().map(|(id, _)| id.clone()).collect();
        match decide_target(&list, me, target) {
            TargetDecision::Resolved { id, claim } => {
                if claim {
                    self.claim_plugin(&id, owner, cx);
                }
                Ok(id)
            }
            TargetDecision::NotFound => Err(reply(
                false,
                Some("target_not_found"),
                json!({ "target": target, "message": format!("no {} pane with that id here", m.id), "panes": panes(self, &all) }),
            )),
            TargetDecision::Ambiguous { mine } => Err(reply(
                false,
                Some("ambiguous_target"),
                json!({ "message": format!("you own several {} panes here — pass --target <pane>", m.id), "panes": panes(self, &mine) }),
            )),
            TargetDecision::None { all } => Err(reply(
                false,
                Some("no_pane"),
                json!({ "message": format!("no {} pane of yours here — run `{} open` first (or pass --target <pane>)", m.id, m.id), "panes": panes(self, &all) }),
            )),
        }
    }

    fn claim_plugin(&mut self, id: &str, owner: &ZoneOwner, cx: &mut Context<Self>) {
        if let Some(c) = self.state.workspaces.iter_mut().find_map(|w| w.container_mut(id)) {
            claim_in(&mut c.content, owner, &PLUGIN_OWNER);
            self.changed(cx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plugin_open(
        &mut self,
        ws_ix: usize,
        m: &Manifest,
        args: Vec<String>,
        flags: &HostFlags,
        owner: &ZoneOwner,
        me: &str,
        cwd: Option<PathBuf>,
        started: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Answer {
        let target = flags.target.as_deref();
        let (pane_id, created) = match decide_target(&self.plugin_owners(ws_ix, &m.id), me, target) {
            TargetDecision::Resolved { id, claim } => {
                if claim {
                    self.claim_plugin(&id, owner, cx);
                }
                (id, false)
            }
            TargetDecision::None { .. } => {
                let mut content = ContainerContent::plugin(&m.id, &m.name);
                claim_in(&mut content, owner, &PLUGIN_OWNER);
                match self.place_zone_pane(ws_ix, owner, flags.zone.as_deref(), flags.at.as_deref(), flags.split.as_deref(), content) {
                    Ok(id) => {
                        self.changed(cx);
                        (id, true)
                    }
                    Err(e) => return Answer::Now(e),
                }
            }
            // Not found, or several of the caller's own: the same refusal as any other command.
            _ => return Answer::Now(self.resolve_plugin(ws_ix, m, me, target, owner, cx).err().unwrap_or_default()),
        };
        let Some(pane) = self.open_plugin_pane(&pane_id, window, cx) else { return Answer::Now(not_running(&pane_id)) };
        let info = Map::from_iter([
            ("pane".to_owned(), Value::from(pane_id.clone())),
            ("plugin".to_owned(), m.id.clone().into()),
            ("created".to_owned(), created.into()),
            ("zone".to_owned(), owner.name.clone().into()),
        ]);
        let user_timeout = flags.timeout_ms.map(Duration::from_millis);
        let ready_wait = READY_WAIT.min(user_timeout.unwrap_or(READY_WAIT)).min(remaining(started));
        Answer::Later(cx.spawn(async move |_: WeakEntity<AppView>, cx: &mut AsyncApp| open_when_ready(pane, info, args, cwd, ready_wait, user_timeout, started, cx).await))
    }

    #[allow(clippy::too_many_arguments)]
    fn plugin_close(&mut self, ws_ix: usize, m: &Manifest, flags: &HostFlags, owner: &ZoneOwner, me: &str, window: &mut Window, cx: &mut Context<Self>) -> Value {
        let id = match self.resolve_plugin(ws_ix, m, me, flags.target.as_deref(), owner, cx) {
            Ok(id) => id,
            Err(e) => return e,
        };
        let ws = &self.state.workspaces[ws_ix];
        if !zones::zone_pane_ids(ws.layout_tree.as_ref(), owner).contains(&id) {
            return reply(
                false,
                Some("not_in_zone"),
                json!({ "message": "only plugin panes in your zone can be closed; ask the user to close this one", "pane": id, "zone": owner.name,
                        "panes": zone_panes(ws, owner) }),
            );
        }
        // close_pane doesn't know plugin panes: stop the process and free its frame first.
        self.drop_plugin_pane(&id, window, cx);
        self.close_pane(&id, cx);
        ok(json!({ "pane": id, "closed": true }))
    }

    #[allow(clippy::too_many_arguments)]
    fn plugin_screenshot(&mut self, ws_ix: usize, m: &Manifest, flags: &HostFlags, owner: &ZoneOwner, me: &str, window: &mut Window, cx: &mut Context<Self>) -> Answer {
        let id = match self.resolve_plugin(ws_ix, m, me, flags.target.as_deref(), owner, cx) {
            Ok(id) => id,
            Err(e) => return Answer::Now(e),
        };
        let Some(pane) = self.open_plugin_pane(&id, window, cx) else { return Answer::Now(not_running(&id)) };
        let (png, stopped) = {
            let p = pane.read(cx);
            (p.frame_png_task(cx), (!p.is_ready()).then(|| p.stopped_reason().map(str::to_owned)).flatten())
        };
        Answer::Later(cx.spawn(async move |_, cx: &mut AsyncApp| {
            let Some(png) = png.await else {
                let why = stopped.map(|r| format!(" (it isn't running: {r})")).unwrap_or_default();
                return json!({ "ok": false, "pane": id, "error": "no_frame", "message": format!("the plugin hasn't drawn a frame yet{why}") });
            };
            let size = png_size(&png);
            match cx.background_executor().spawn(async move { save_screenshot(&screenshot_dir(), &png) }).await {
                Ok(path) => {
                    let (w, h) = size.unwrap_or_default();
                    json!({ "ok": true, "pane": id, "screenshot": path.to_string_lossy(), "width": w, "height": h })
                }
                Err(e) => json!({ "ok": false, "pane": id, "error": "screenshot_failed", "message": e.to_string() }),
            }
        }))
    }
}

/// `open`'s second half: wait for the plugin's handshake, then (with args) send it `open <args…>`.
#[allow(clippy::too_many_arguments)]
async fn open_when_ready(
    pane: Entity<PluginPane>,
    mut info: Map<String, Value>,
    args: Vec<String>,
    cwd: Option<PathBuf>,
    ready_wait: Duration,
    user_timeout: Option<Duration>,
    started: Instant,
    cx: &mut AsyncApp,
) -> Value {
    let wait = pane.update(cx, |p, cx| p.wait_ready(ready_wait, cx));
    let ready = wait.await;
    info.insert("ready".into(), ready.into());
    if !ready {
        let reason = pane.read_with(cx, |p, _| p.stopped_reason().map(str::to_owned));
        let message = match reason {
            Some(r) => format!("{r} Close the pane and open it again, or ask the user to press Restart in it."),
            None => "the plugin didn't start in time".into(),
        };
        return merge_over(info, json!({ "ok": false, "error": "plugin_not_ready", "message": message }));
    }
    if args.is_empty() {
        return merge_over(info, json!({ "ok": true }));
    }
    let timeout = user_timeout.unwrap_or(Duration::from_millis(DEFAULT_TIMEOUT_MS)).min(remaining(started));
    let argv: Vec<String> = std::iter::once("open".to_owned()).chain(args).collect();
    let reply = pane.read_with(cx, |p, cx| p.command(argv, cwd, Source::Agent, timeout, cx));
    merge_over(info, reply.await)
}

fn unknown_terminal() -> Value {
    fail("unknown_terminal", "cannot locate the calling terminal's workspace")
}

fn not_running(pane: &str) -> Value {
    json!({ "ok": false, "pane": pane, "error": "not_running", "message": "the plugin pane couldn't be started" })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::{Map, Value, json};

    use super::{BUDGET_MS, HostFlags, Invocation, PLUGIN_OWNER, merge_over, parse, plugin_owners, png_size, reach, tag_reply};
    use crate::agent::browser_cmd::{BROWSER_OWNER, TargetDecision, claim_in, decide_target};
    use crate::agent::zones::ZoneOwner;
    use crate::model::workspace::{Container, ContainerContent, ContentType};
    use crate::plugin::Registry;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn plugin(argv: &[&str]) -> (String, String, Vec<String>, HostFlags) {
        match parse(&s(argv)).unwrap() {
            Invocation::Plugin { id, command, args, flags } => (id, command, args, flags),
            other => panic!("{other:?}"),
        }
    }

    fn err(argv: &[&str]) -> String {
        parse(&s(argv)).unwrap_err()["error"].as_str().unwrap().to_owned()
    }

    #[test]
    fn host_words_and_help() {
        assert_eq!(parse(&[]).unwrap(), Invocation::Help);
        assert_eq!(parse(&s(&["help"])).unwrap(), Invocation::Help);
        assert_eq!(parse(&s(&["list", "--zone", "rev"])).unwrap(), Invocation::List(HostFlags { zone: Some("rev".into()), ..Default::default() }));
        // `help forma` is `forma help`; a plugin alone is its help too.
        assert_eq!(plugin(&["help", "forma"]).1, "help");
        assert_eq!(plugin(&["forma"]), ("forma".into(), "help".into(), vec![], HostFlags::default()));
        assert_eq!(err(&["--target", "c-1"]), "usage");
        // Help of help, in every spelling: the general help, never a loop.
        for argv in [&["help", "help"][..], &["help", "-h"], &["help", "--help"], &["-h", "-h"], &["--help", "help"], &["help", "list"], &["help", "help", "x"]] {
            assert_eq!(parse(&s(argv)).unwrap(), Invocation::Help, "{argv:?}");
        }
    }

    #[test]
    fn host_commands_read_every_host_flag_anywhere() {
        let (id, cmd, args, f) = plugin(&["forma", "open", "model.glb", "--zone", "rev", "--split=down", "--at", "c-3", "--timeout", "999999", "x"]);
        assert_eq!((id.as_str(), cmd.as_str()), ("forma", "open"));
        assert_eq!(args, s(&["model.glb", "x"]));
        assert_eq!(f, HostFlags { target: None, zone: Some("rev".into()), at: Some("c-3".into()), split: Some("down".into()), timeout_ms: Some(BUDGET_MS) });
        // Leading flags before the command word.
        let (_, cmd, args, f) = plugin(&["forma", "--target", "c-9", "screenshot"]);
        assert_eq!((cmd.as_str(), args.len(), f.target.as_deref()), ("screenshot", 0, Some("c-9")));
        // `--` ends the host's flags for open too: its args reach the plugin as written.
        let (_, _, args, f) = plugin(&["forma", "open", "--zone", "z", "--", "--split", "right"]);
        assert_eq!((args, f.zone.as_deref(), f.split), (s(&["--split", "right"]), Some("z"), None));
    }

    #[test]
    fn forwarded_commands_keep_everything_but_target_timeout_and_zone() {
        let (_, cmd, args, f) = plugin(&["forma", "eval", "--at", "x", "--split", "y", "--target", "c-2", "--verbose", "--timeout=1500", "--zone", "rev", "z"]);
        assert_eq!(cmd, "eval");
        assert_eq!(args, s(&["--at", "x", "--split", "y", "--verbose", "z"]));
        assert_eq!((f.target.as_deref(), f.timeout_ms, f.zone.as_deref(), f.at, f.split), (Some("c-2"), Some(1500), Some("rev"), None, None));
        // After the first `--`, host flags are the plugin's words; only that first `--` is dropped.
        let (_, _, args, f) = plugin(&["forma", "eval", "a", "--", "--target", "c-2", "--", "--timeout", "5"]);
        assert_eq!(args, s(&["a", "--target", "c-2", "--", "--timeout", "5"]));
        assert_eq!(f, HostFlags::default());
        // The command word itself can come after `--` (a command named like a flag).
        assert_eq!(plugin(&["forma", "--", "--weird", "a"]).1, "--weird");
        // Case is kept: only the exact lowercase words are the host's.
        assert_eq!(plugin(&["forma", "Open", "--split", "x"]).2, s(&["--split", "x"]));
    }

    #[test]
    fn bad_flags_are_errors() {
        assert_eq!(err(&["forma", "eval", "--target"]), "missing_value");
        assert_eq!(err(&["forma", "open", "--zone"]), "missing_value");
        assert_eq!(err(&["forma", "eval", "--timeout", "soon"]), "bad_timeout");
        assert_eq!(err(&["forma", "--timeout=-1", "eval"]), "bad_timeout");
        // A plugin word that merely starts like a flag isn't ours.
        assert_eq!(plugin(&["forma", "eval", "--targets", "x"]).2, s(&["--targets", "x"]));
    }

    /// A plugin folder with a manifest and a dummy executable (never run).
    fn install(root: &std::path::Path, id: &str, name: &str) {
        let dir = root.join(id);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = dir.join("bin/run");
        fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = json!({ "id": id, "name": name, "version": "0.1.0", "protocol": sg_plugin::PROTOCOL, "glyph": "◆", "color": "#e0a040", "exec": "bin/run" });
        fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn reach_only_enabled_plugins() {
        let tmp = tempfile::tempdir().unwrap();
        install(tmp.path(), "forma", "Forma");
        install(tmp.path(), "other", "Other");
        let mut reg = Registry::new(tmp.path().to_path_buf(), ["other".to_owned()]);
        reg.rediscover();

        let e = reach(Some(&reg), "forma").unwrap_err();
        assert_eq!(e["error"], "plugin_disabled");
        assert!(e["message"].as_str().unwrap().contains("Settings → Plugins"), "{e}");
        let e = reach(Some(&reg), "ghost").unwrap_err();
        assert_eq!((e["error"].as_str(), e["plugins"].clone()), (Some("unknown_plugin"), json!(["other"])));
        // A path is just an unknown id: nothing is resolved on disk.
        assert_eq!(reach(Some(&reg), "../forma/bin/run").unwrap_err()["error"], "unknown_plugin");
        assert_eq!(reach(None, "forma").unwrap_err()["error"], "unknown_plugin");

        reg.set_enabled("forma", true);
        assert_eq!(reach(Some(&reg), "forma").unwrap().name, "Forma");
    }

    #[test]
    fn replies_are_tagged_and_the_hosts_fields_win() {
        assert_eq!(tag_reply("c-1", json!({ "ok": true, "result": 2 })), json!({ "ok": true, "pane": "c-1", "result": 2 }));
        assert_eq!(tag_reply("c-1", json!({ "x": 1 })), json!({ "ok": true, "pane": "c-1", "x": 1 }), "ok defaults to true");
        assert_eq!(
            tag_reply("c-1", json!({ "ok": false, "error": "timeout", "message": "m" })),
            json!({ "ok": false, "pane": "c-1", "error": "timeout", "message": "m" })
        );
        // The plugin can't redirect the agent to another pane.
        assert_eq!(tag_reply("c-1", json!({ "ok": true, "pane": "c-9" }))["pane"], "c-1");
        assert_eq!(tag_reply("c-1", json!([1])), json!({ "ok": false, "pane": "c-1", "error": "bad_result", "raw": [1] }));
        assert_eq!(tag_reply("c-1", Value::Null), json!({ "ok": false, "pane": "c-1", "error": "no_result" }));
        let keys: Vec<String> = tag_reply("c-1", json!({ "z": 1, "ok": true })).as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["ok", "pane", "z"]);

        // `open`: the pane info over the plugin's own reply to `open <args>`.
        let info = Map::from_iter([("pane".to_owned(), json!("c-1")), ("created".to_owned(), json!(true)), ("ready".to_owned(), json!(true))]);
        let r = merge_over(info, json!({ "ok": true, "created": "plugin says", "loaded": "model.glb" }));
        assert_eq!(r, json!({ "ok": true, "pane": "c-1", "created": true, "ready": true, "loaded": "model.glb" }));
    }

    #[test]
    fn targets_are_this_plugins_panes_with_plugin_owner_keys() {
        let pane = |id: &str, plugin: &str, owner: Option<(&str, Option<&str>)>| {
            let mut content = ContainerContent::plugin(plugin, plugin);
            if let Some((t, z)) = owner {
                claim_in(&mut content, &ZoneOwner::new(t, z), &PLUGIN_OWNER);
            }
            Container { id: id.into(), content }
        };
        // A browser the caller owns doesn't count, nor does another plugin's pane.
        let mut browser = ContainerContent { kind: ContentType::Browser, ..ContainerContent::empty() };
        claim_in(&mut browser, &ZoneOwner::new("t-1", None), &BROWSER_OWNER);
        let containers = vec![
            Container { id: "b1".into(), content: browser },
            pane("p1", "forma", Some(("t-9", None))),
            pane("p2", "forma", Some(("t-1", Some("rev")))),
            pane("p3", "other", Some(("t-1", None))),
        ];
        let list = plugin_owners(&containers, "forma");
        assert_eq!(list, [("p1".to_owned(), Some("t-9#main".to_owned())), ("p2".to_owned(), Some("t-1#rev".to_owned()))]);
        assert!(containers[1].content.extra.contains_key("pluginOwnerTerminal") && !containers[1].content.extra.contains_key("pluginOwnerZone"));
        // The subagent's own pane by its zone; the parent (main zone) owns none and nothing is unowned.
        assert_eq!(decide_target(&list, "t-1#rev", None), TargetDecision::Resolved { id: "p2".into(), claim: false });
        assert_eq!(decide_target(&list, "t-1#main", None), TargetDecision::None { all: vec!["p1".into(), "p2".into()] });
        assert_eq!(decide_target(&list, "t-1#main", Some("p3")), TargetDecision::NotFound, "another plugin's pane");
        assert_eq!(decide_target(&list, "t-1#main", Some("b1")), TargetDecision::NotFound, "a browser pane");
        // A lone unowned pane of the plugin is claimed.
        let list = plugin_owners(&[pane("p4", "forma", None), pane("p5", "other", None)], "forma");
        assert_eq!(decide_target(&list, "t-1#main", None), TargetDecision::Resolved { id: "p4".into(), claim: true });
        assert_eq!(decide_target(&[], "t-1#main", None), TargetDecision::None { all: vec![] });
    }

    #[test]
    fn png_sizes() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((640, 480)));
        assert_eq!(png_size(b"GIF89a"), None);
        // A real encoder's output, through the pane's own PNG path.
        let img = crate::plugin::input::render_image(3, 2, vec![255; 3 * 2 * 4]).unwrap();
        assert_eq!(png_size(&crate::plugin::input::image_png(&img).unwrap()), Some((3, 2)));
    }
}
