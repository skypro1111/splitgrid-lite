//! The agent artifacts Agent integrations put on the machine (the Electron
//! app's agent-hooks/installer, agent-skills/installer and agent-integrations):
//!   • lifecycle hooks merged into `~/.claude/settings.json` and `~/.codex/hooks.json`,
//!     and Antigravity's (`agy`) `~/.gemini/config/hooks.json` (Lite only),
//!   • the sg-* skills in `~/.claude/skills/<name>/SKILL.md`, and the same in
//!     `~/.gemini/config/skills` for Antigravity.
//!   • the skills of enabled plugins (crate::plugin), in Claude Code's skills folder.
//!
//! Same files, markers and semantics as Electron: nothing is installed unless
//! `agentIntegrations` is on; on startup it only installs (never uninstalls);
//! toggling the switch off removes our hooks and skills; a sub-switch off
//! removes its skill. Only our own entries are touched, everything else in the
//! configs is kept as it is.
//!
//! Living beside the Electron app, which writes the same entries with the
//! absolute path of ITS helper and rewrites them on every launch:
//!   • hooks: a config whose SplitGrid entries call a helper that exists and is
//!     not ours is left alone (the Electron app owns it; its helper speaks the
//!     same protocol and finds whichever app runs through `$SPLITGRID_HOOK_ENDPOINT`).
//!     Ours is written only where there are none, or they point at a helper
//!     that is gone (an uninstalled or moved app).
//!   • skills: identical content is left as is; content we didn't write (the
//!     Electron app's copy, whatever its version) is left alone. What we write
//!     is remembered by hash in `lite-agent-skills.json` in the data dir, so a
//!     later Lite build refreshes its own copies only.
//!
//! An agent installed while Lite runs gets its share within seconds
//! (`watch_new_agents`); an agent session that was already running reads its
//! config again only when it starts next.
//!
//! Plugin skills: a plugin whose manifest names a `skill` gets it installed while
//! it is enabled and Agent integrations are on; it goes when the plugin is
//! switched off or removed, or integrations are. They have their own record
//! (`lite-plugin-skills.json`), and what is removed is driven by that record and
//! checked by hash: a SKILL.md Lite didn't write (or that was edited since) is
//! never overwritten or deleted. A plugin can't take the name of a bundled
//! sg-* skill (or a legacy one), and two plugins can't share a name (the first in
//! folder order wins).
//!
//! Every path derives from `$HOME` (or `$CLAUDE_CONFIG_DIR` / `$CODEX_HOME`,
//! like the agents themselves) and the data dir.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

/// Recognises SplitGrid's hook entries by the helper's file name in the command.
const HELPER_MARKER: &str = "splitgrid-hook";
/// The marker of the app's previous product name (removed on startup).
const LEGACY_HELPER_MARKER: &str = "swapit-hook";
/// Skill dirs shipped under previous names.
const LEGACY_SKILLS: [&str; 6] = ["swapit-browser", "swapit-terminal", "swapit-sql", "splitgrid-browser", "splitgrid-terminal", "splitgrid-sql"];
const RECORD_FILE: &str = "lite-agent-skills.json";
const ANTIGRAVITY_RECORD_FILE: &str = "lite-agent-skills-antigravity.json";
const PLUGIN_RECORD_FILE: &str = "lite-plugin-skills.json";

struct EventMap {
    agent_event: &'static str,
    splitgrid_event: &'static str,
    /// The tool-name matcher of a grouped event; empty: none.
    matcher: &'static str,
    /// What the handler prints for the agent after reporting; empty: nothing.
    reply: &'static str,
}

const fn ev(agent_event: &'static str, splitgrid_event: &'static str, matcher: bool) -> EventMap {
    EventMap { agent_event, splitgrid_event, matcher: if matcher { "*" } else { "" }, reply: "" }
}

/// How an agent's config file holds hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// Claude Code, Codex: `{<hooks_key>: {Event: [{matcher?, hooks: [handler]}]}}`, every
    /// tool's entries side by side in one list per event.
    Shared,
    /// Antigravity: `{<name>: {Event: [...]}}`, one named hook per tool. Ours is the
    /// `hooks_key` entry, written and removed whole. Events with a matcher list
    /// `{matcher, hooks}` groups, the rest list handlers directly.
    Named,
}

pub struct HookDef {
    pub id: &'static str,
    config_dir: &'static str,
    config_dir_env: &'static str,
    config_file: &'static str,
    hooks_key: &'static str,
    timeout_sec: u64,
    events: &'static [EventMap],
    shape: Shape,
    /// Paths under `$HOME` that show the agent is on this machine; empty: its config dir.
    detect: &'static [&'static str],
}

/// Claude Code (agent-hooks/registry.ts CLAUDE).
pub const CLAUDE: HookDef = HookDef {
    id: "claude",
    config_dir: ".claude",
    config_dir_env: "CLAUDE_CONFIG_DIR",
    config_file: "settings.json",
    hooks_key: "hooks",
    timeout_sec: 5,
    events: &[
        ev("UserPromptSubmit", "prompt-submit", false),
        ev("PreToolUse", "tool", true),
        ev("PostToolUse", "tool", true),
        ev("Stop", "stop", false),
        ev("StopFailure", "stop", false),
        ev("Notification", "notification", false),
        ev("SessionStart", "session-start", false),
        ev("SessionEnd", "session-end", false),
    ],
    shape: Shape::Shared,
    detect: &[],
};

/// Codex (agent-hooks/registry.ts CODEX).
pub const CODEX: HookDef = HookDef {
    id: "codex",
    config_dir: ".codex",
    config_dir_env: "CODEX_HOME",
    config_file: "hooks.json",
    hooks_key: "hooks",
    timeout_sec: 5,
    events: &[ev("UserPromptSubmit", "prompt-submit", false), ev("Stop", "stop", false), ev("PermissionRequest", "notification", true)],
    shape: Shape::Shared,
    detect: &[],
};

/// Google Antigravity: its CLI (`agy`), 2.0 and IDE share `~/.gemini/config`, which
/// Gemini CLI (also under `~/.gemini`) doesn't read. Its payloads are turned into
/// Claude's by `agent::antigravity`, which picks the event from the payload.
/// PreToolUse runs only for `ask_question` (a question waits on the user) and
/// answers `allow`, which leaves the call to the next hook and the default
/// policy. Tool approvals have no hook event: the CLI's `title` command reports
/// them ([`ANTIGRAVITY_TITLE`]).
pub const ANTIGRAVITY: HookDef = HookDef {
    id: "antigravity",
    config_dir: ".gemini/config",
    config_dir_env: "",
    config_file: "hooks.json",
    hooks_key: "splitgrid",
    timeout_sec: 5,
    events: &[
        ev("SessionStart", "session-start", false),
        ev("PreInvocation", "prompt", false),
        EventMap { agent_event: "PreToolUse", splitgrid_event: "tool", matcher: "ask_question", reply: r#"{"decision":"allow"}"# },
        ev("PostToolUse", "tool", true),
        ev("Stop", "stop", false),
    ],
    shape: Shape::Named,
    detect: &[".gemini/antigravity-cli", ".gemini/antigravity", ".gemini/antigravity-ide"],
};

pub const HOOK_DEFS: [&HookDef; 3] = [&CLAUDE, &CODEX, &ANTIGRAVITY];

/// Antigravity CLI's settings, whose `title` command it runs, with its session
/// state as JSON, whenever the agent's state changes. That state says when a
/// tool approval is showing (`tool_confirmation_pending`), so Lite's helper
/// reports it, then prints the window title. A `title` of the user's own is left alone.
const ANTIGRAVITY_CLI_SETTINGS: &str = ".gemini/antigravity-cli/settings.json";
pub const ANTIGRAVITY_TITLE: &str = "title";

/// Where things are: the user's home (and the agents' own overrides).
#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    pub claude_config_dir: Option<String>,
    pub codex_home: Option<String>,
}

impl Env {
    pub fn from_process() -> Self {
        Self {
            home: std::env::home_dir().unwrap_or_else(|| PathBuf::from(".")),
            claude_config_dir: std::env::var("CLAUDE_CONFIG_DIR").ok(),
            codex_home: std::env::var("CODEX_HOME").ok(),
        }
    }

    fn config_dir(&self, def: &HookDef) -> PathBuf {
        let over = match def.config_dir_env {
            "CLAUDE_CONFIG_DIR" => self.claude_config_dir.as_deref(),
            "CODEX_HOME" => self.codex_home.as_deref(),
            _ => None,
        };
        match over.map(str::trim) {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => self.home.join(def.config_dir),
        }
    }

    fn claude_dir(&self) -> PathBuf {
        self.config_dir(&CLAUDE)
    }

    /// Whether `def`'s agent is on this machine.
    fn antigravity_cli_settings(&self) -> Option<PathBuf> {
        let file = self.home.join(ANTIGRAVITY_CLI_SETTINGS);
        file.parent().is_some_and(Path::exists).then_some(file)
    }

    fn present(&self, def: &HookDef) -> bool {
        if def.detect.is_empty() { self.config_dir(def).exists() } else { def.detect.iter().any(|p| self.home.join(p).exists()) }
    }

    /// Bit i set: `HOOK_DEFS[i]`'s agent is on this machine.
    pub fn present_agents(&self) -> u8 {
        HOOK_DEFS.iter().enumerate().filter(|(_, d)| self.present(d)).fold(0, |m, (i, _)| m | (1 << i))
    }

    /// Where agents read skills from, and the record of what Lite wrote there.
    fn skill_roots(&self) -> [SkillRoot; 2] {
        [
            SkillRoot { dir: self.claude_dir(), record_file: RECORD_FILE, present: self.present(&CLAUDE) },
            SkillRoot { dir: self.config_dir(&ANTIGRAVITY), record_file: ANTIGRAVITY_RECORD_FILE, present: self.present(&ANTIGRAVITY) },
        ]
    }
}

/// `<dir>/skills/<name>/SKILL.md`.
struct SkillRoot {
    dir: PathBuf,
    record_file: &'static str,
    present: bool,
}

/// The agents seen on this machine (`Env::present_agents`), for `watch_new_agents`.
static SEEN_AGENTS: AtomicU8 = AtomicU8::new(0);
const AGENT_POLL: Duration = Duration::from_secs(15);

/// Install hooks and skills for an agent that appears while Lite runs (its
/// config dir created by its installer or first start), as startup would have.
pub fn watch_new_agents(data_dir: PathBuf) {
    let env = Env::from_process();
    SEEN_AGENTS.store(env.present_agents(), Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("agent-watch".into()).spawn(move || {
        loop {
            std::thread::sleep(AGENT_POLL);
            let now = env.present_agents();
            let seen = SEEN_AGENTS.swap(now, Ordering::Relaxed);
            if now & !seen != 0 {
                let new: Vec<&str> = HOOK_DEFS.iter().enumerate().filter(|(i, _)| now & !seen & (1 << i) != 0).map(|(_, d)| d.id).collect();
                log::info!("agent integrations: new on this machine: {}", new.join(", "));
                Installer::new(&data_dir).startup();
            }
        }
    });
    if let Err(e) = spawned {
        log::error!("agent integrations: watching for new agents: {e}");
    }
}

/// Which artifacts the settings ask for (sub-switches only count under the master).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub integrations: bool,
    pub terminal: bool,
    pub long_running_in_panes: bool,
    pub sql: bool,
    pub sftp: bool,
    pub history: bool,
    #[cfg(feature = "exp-whiteboard")]
    pub whiteboard: bool,
    /// Skills the user switched off in Settings → Skills (bit i = `SKILLS[i]`):
    /// not installed even while their feature is on.
    pub skills_off: u8,
}

impl Wanted {
    pub fn from_settings(s: &Map<String, Value>) -> Self {
        let on = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
        let integrations = on("agentIntegrations");
        Self {
            integrations,
            terminal: integrations && on("agentTerminalControl"),
            long_running_in_panes: on("agentLongRunningInPanes"),
            sql: integrations && on("agentSqlControl"),
            sftp: integrations && on("agentSftpControl"),
            history: integrations && on("historyEnabled"),
            #[cfg(feature = "exp-whiteboard")]
            whiteboard: integrations && on(super::whiteboard_cmd::SETTING),
            skills_off: skills_off(s),
        }
    }

    /// Whether `skill` goes into ~/.claude/skills: its feature is on and the user didn't switch it off.
    pub fn installs(&self, skill: &Skill) -> bool {
        let off = SKILLS.iter().position(|s| s.name == skill.name).is_some_and(|i| self.skills_off & (1 << i) != 0);
        self.integrations && (skill.wanted)(self) && !off
    }
}

/// Settings key: the names of the skills switched off in Settings → Skills.
pub const SKILLS_OFF_KEY: &str = "agentSkillsDisabled";

fn skills_off(s: &Map<String, Value>) -> u8 {
    let names: Vec<&str> = s.get(SKILLS_OFF_KEY).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    SKILLS.iter().enumerate().filter(|(_, sk)| names.contains(&sk.name)).fold(0, |m, (i, _)| m | (1 << i))
}

/// The settings keys whose change re-runs the installer (ipc-handlers' app-settings:save).
pub const SWITCH_KEYS: &[&str] = &[
    "agentIntegrations",
    "agentTerminalControl",
    "agentLongRunningInPanes",
    "agentSqlControl",
    "agentSqlWrite",
    "agentSftpControl",
    "agentSftpWrite",
    #[cfg(feature = "exp-whiteboard")]
    super::whiteboard_cmd::SETTING,
    SKILLS_OFF_KEY,
];

pub struct Installer {
    pub env: Env,
    /// Our `splitgrid-hook.sh`.
    pub helper: PathBuf,
    /// The bundled skills: `<dir>/<name>/SKILL.md`.
    pub skills_src: PathBuf,
    /// Our data dir (the skills record lives there).
    pub data_dir: PathBuf,
}

/// One installer run at a time (startup's thread and a Settings toggle).
static RUN: Mutex<()> = Mutex::new(());

impl Installer {
    pub fn new(data_dir: &Path) -> Self {
        let hook_path = super::helpers_dir().join(crate::platform::helper_script_name("splitgrid-hook"));
        Self {
            env: Env::from_process(),
            // Canonical, as the Electron app writes its own (a dev build's path has `..`).
            helper: hook_path.canonicalize().unwrap_or(hook_path),
            skills_src: skills_dir(),
            data_dir: data_dir.to_path_buf(),
        }
    }

    fn settings(&self) -> Map<String, Value> {
        fs::read(self.data_dir.join("app-settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// On launch: drop the previous product name's leftovers, then install what
    /// the settings ask for. Never uninstalls (launch doesn't change the user's
    /// config on its own).
    pub fn startup(&self) {
        let _guard = RUN.lock().unwrap_or_else(|e| e.into_inner());
        self.migrate_legacy();
        let wanted = Wanted::from_settings(&self.settings());
        if wanted.integrations {
            self.sync(wanted);
        }
    }

    /// After a switch changed in Settings: install, or remove everything when off.
    pub fn apply(&self) {
        let _guard = RUN.lock().unwrap_or_else(|e| e.into_inner());
        let wanted = Wanted::from_settings(&self.settings());
        if wanted.integrations { self.sync(wanted) } else { self.uninstall() }
    }

    pub fn sync(&self, wanted: Wanted) {
        for def in HOOK_DEFS {
            if !self.env.present(def) {
                continue; // that agent isn't on this machine
            }
            match self.sync_hooks(def) {
                Ok(HookOutcome::Written) => log::info!("agent hooks: installed for {}", def.id),
                Ok(HookOutcome::Unchanged) => {}
                Ok(HookOutcome::Foreign(p)) => log::info!("agent hooks: {} keeps SplitGrid's entries ({})", def.id, p.display()),
                Err(e) => log::error!("agent hooks: installing for {}: {e:#}", def.id),
            }
        }
        if let Some(file) = self.env.antigravity_cli_settings() {
            match edit_config(&file, |root| apply_title(root, &self.helper)) {
                Ok(true) => log::info!("agent hooks: Antigravity CLI title command installed"),
                Ok(false) => {}
                Err(e) => log::error!("agent hooks: Antigravity CLI title command: {e:#}"),
            }
        }
        self.sync_skills(wanted);
        self.sync_plugin_skills_locked(true);
    }

    pub fn uninstall(&self) {
        for def in HOOK_DEFS {
            if let Err(e) = remove_hooks_in_file(&self.config_file(def), def, HELPER_MARKER) {
                log::error!("agent hooks: removing for {}: {e:#}", def.id);
            }
        }
        if let Some(file) = self.env.antigravity_cli_settings().filter(|f| f.exists())
            && let Err(e) = edit_config(&file, |root| Ok(remove_title(root)))
        {
            log::error!("agent hooks: removing the Antigravity CLI title command: {e:#}");
        }
        for root in self.env.skill_roots() {
            let mut record = self.record(root.record_file);
            for name in SKILLS.iter().map(|s| s.name) {
                remove_skill(&root.dir, name);
                record.remove(name);
            }
            self.save_record(root.record_file, &record);
        }
        self.sync_plugin_skills_locked(false);
    }

    fn migrate_legacy(&self) {
        let claude = self.env.claude_dir();
        if claude.exists() {
            for name in LEGACY_SKILLS {
                remove_skill(&claude, name);
            }
        }
        for def in HOOK_DEFS {
            if let Err(e) = remove_hooks_in_file(&self.config_file(def), def, LEGACY_HELPER_MARKER) {
                log::warn!("agent hooks: legacy cleanup for {}: {e:#}", def.id);
            }
        }
    }

    fn config_file(&self, def: &HookDef) -> PathBuf {
        self.env.config_dir(def).join(def.config_file)
    }

    pub fn sync_hooks(&self, def: &HookDef) -> Result<HookOutcome> {
        let file = self.config_file(def);
        let (mut root, before) = read_config(&file)?;
        if let Some(helper) = foreign_helper(&root, def, &self.helper) {
            return Ok(HookOutcome::Foreign(helper));
        }
        apply_hooks(&mut root, def, &self.helper)?;
        if serde_json::to_string(&root)? == before {
            return Ok(HookOutcome::Unchanged);
        }
        write_config(&file, &root)?;
        Ok(HookOutcome::Written)
    }

    // ── Skills ──────────────────────────────────────────────────────────────

    fn sync_skills(&self, wanted: Wanted) {
        for root in self.env.skill_roots() {
            if !root.present {
                continue; // that agent isn't on this machine
            }
            if root.record_file == RECORD_FILE {
                for name in LEGACY_SKILLS {
                    remove_skill(&root.dir, name);
                }
            }
            let mut record = self.record(root.record_file);
            for skill in SKILLS {
                if wanted.installs(skill) {
                    match self.install_skill(&root.dir, skill, wanted, &mut record) {
                        Ok(SkillOutcome::Written) => log::info!("agent skills: installed {} in {}", skill.name, root.dir.display()),
                        Ok(SkillOutcome::Foreign) => log::info!("agent skills: {} keeps the copy SplitGrid installed", skill.name),
                        Ok(SkillOutcome::Unchanged) => {}
                        Err(e) => log::error!("agent skills: installing {}: {e:#}", skill.name),
                    }
                } else {
                    remove_skill(&root.dir, skill.name);
                    record.remove(skill.name);
                }
            }
            self.save_record(root.record_file, &record);
        }
    }

    /// `root` is the agent's config dir (`~/.claude`): the skill goes to `<root>/skills/<name>`.
    pub fn install_skill(&self, root: &Path, skill: &Skill, wanted: Wanted, record: &mut BTreeMap<String, String>) -> Result<SkillOutcome> {
        let source = self.skills_src.join(skill.name).join("SKILL.md");
        let text = fs::read_to_string(&source).with_context(|| format!("bundled skill missing at {}", source.display()))?;
        let desired = if skill.name == "sg-terminal" { render_terminal_skill(&text, wanted.long_running_in_panes) } else { text };
        let dest_dir = root.join("skills").join(skill.name);
        let dest = dest_dir.join("SKILL.md");
        let current = fs::read_to_string(&dest).ok();
        if current.as_deref() == Some(desired.as_str()) {
            return Ok(SkillOutcome::Unchanged);
        }
        // Someone else's copy (the Electron app's, any version): theirs to refresh.
        if let Some(current) = &current
            && record.get(skill.name) != Some(&hash(current))
        {
            return Ok(SkillOutcome::Foreign);
        }
        fs::create_dir_all(&dest_dir)?;
        fs::write(&dest, &desired)?;
        record.insert(skill.name.to_owned(), hash(&desired));
        Ok(SkillOutcome::Written)
    }

    fn record(&self, file: &str) -> BTreeMap<String, String> {
        fs::read(self.data_dir.join(file)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// What ~/.claude/skills holds of each bundled skill (Settings → Skills).
    /// None when Claude Code isn't on this machine.
    pub fn skill_states(&self) -> Option<Vec<SkillState>> {
        let claude = self.env.claude_dir();
        if !claude.exists() {
            return None;
        }
        let record = self.record(RECORD_FILE);
        Some(
            SKILLS
                .iter()
                .map(|skill| match fs::read_to_string(claude.join("skills").join(skill.name).join("SKILL.md")) {
                    Err(_) => SkillState::Absent,
                    Ok(text) if record.get(skill.name) == Some(&hash(&text)) => SkillState::Ours,
                    Ok(_) => SkillState::Foreign,
                })
                .collect(),
        )
    }

    fn save_record(&self, file: &str, record: &BTreeMap<String, String>) {
        let path = self.data_dir.join(file);
        if (record.is_empty() && !path.exists()) || self.record(file) == *record {
            return;
        }
        if let Err(e) = serde_json::to_vec_pretty(record).map_err(anyhow::Error::from).and_then(|b| crate::model::store::write_atomic(&path, &b)) {
            log::error!("agent skills: saving {}: {e:#}", path.display());
        }
    }
}

// ── Plugin skills ────────────────────────────────────────────────────────────

/// An enabled plugin's skill: where its SKILL.md is, and the name it goes under in ~/.claude/skills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginSkill {
    pub plugin: String,
    pub name: String,
    pub source: PathBuf,
}

/// The plugin skills that may be installed, and those refused with the reason: a name taken by a bundled (or
/// legacy) skill of Lite, or by an earlier plugin in the list.
pub fn vet_plugin_skills(skills: Vec<PluginSkill>) -> (Vec<PluginSkill>, Vec<(PluginSkill, String)>) {
    let (mut accepted, mut refused) = (Vec::<PluginSkill>::new(), Vec::new());
    for s in skills {
        if SKILLS.iter().any(|b| b.name == s.name) || LEGACY_SKILLS.contains(&s.name.as_str()) {
            refused.push((s, "the name of a skill bundled with SplitGrid".to_owned()));
        } else if let Some(first) = accepted.iter().find(|a| a.name == s.name) {
            let why = format!("plugin {} already uses that name", first.plugin);
            refused.push((s, why));
        } else if !valid_skill_name(&s.name) {
            refused.push((s, "not a valid skill name".to_owned()));
        } else {
            accepted.push(s);
        }
    }
    (accepted, refused)
}

/// The manifest's charset (`[a-z0-9][a-z0-9-]{0,31}`): a plain folder name, never a path.
fn valid_skill_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl Installer {
    /// Install the skills of the enabled plugins and remove the ones no longer wanted, now (a plugin was switched
    /// on or off, or the plugins folder was reloaded). With Agent integrations off it only removes.
    pub fn sync_plugin_skills(&self) {
        let _guard = RUN.lock().unwrap_or_else(|e| e.into_inner());
        let on = Wanted::from_settings(&self.settings()).integrations;
        self.sync_plugin_skills_locked(on);
    }

    /// The skills of the plugins that are installed, valid and enabled, in folder order.
    pub fn wanted_plugin_skills(&self) -> Vec<PluginSkill> {
        let enabled = match crate::model::store::Store::open(self.data_dir.clone()) {
            Ok(store) => store.settings().enabled_plugins,
            Err(_) => return Vec::new(),
        };
        sg_plugin::host::discover(crate::plugin::plugins_dir(&self.data_dir))
            .into_iter()
            .flatten()
            .filter(|m| enabled.contains(&m.id))
            .filter_map(|m| {
                let (skill, source) = (m.skill.as_ref()?, m.skill_path()?);
                Some(PluginSkill { plugin: m.id.clone(), name: skill.name.clone(), source: source.to_path_buf() })
            })
            .collect()
    }

    /// Under [`RUN`]. `on`: integrations are on, so the enabled plugins' skills are wanted.
    fn sync_plugin_skills_locked(&self, on: bool) {
        let claude = self.env.claude_dir();
        if !claude.exists() {
            return;
        }
        let (accepted, refused) = vet_plugin_skills(if on { self.wanted_plugin_skills() } else { Vec::new() });
        for (s, why) in refused {
            log::warn!("plugin skills: not installing {} of plugin {}: {why}", s.name, s.plugin);
        }
        let mut record = self.record(PLUGIN_RECORD_FILE);
        let gone: Vec<String> = record.keys().filter(|n| !accepted.iter().any(|a| &a.name == *n)).cloned().collect();
        for name in gone {
            let hash = record.remove(&name).unwrap_or_default();
            remove_own_skill(&claude, &name, &hash);
        }
        for s in &accepted {
            match install_plugin_skill(&claude, s, &mut record) {
                Ok(SkillOutcome::Written) => log::info!("plugin skills: installed {} (plugin {})", s.name, s.plugin),
                Ok(SkillOutcome::Foreign) => log::info!("plugin skills: {} is someone else's; left alone (plugin {})", s.name, s.plugin),
                Ok(SkillOutcome::Unchanged) => {}
                Err(e) => log::error!("plugin skills: installing {} (plugin {}): {e:#}", s.name, s.plugin),
            }
        }
        self.save_record(PLUGIN_RECORD_FILE, &record);
    }
}

/// Write a plugin's SKILL.md unless the folder holds something Lite didn't write (by `record`'s hash).
pub fn install_plugin_skill(claude: &Path, s: &PluginSkill, record: &mut BTreeMap<String, String>) -> Result<SkillOutcome> {
    let desired = fs::read_to_string(&s.source).with_context(|| format!("read {}", s.source.display()))?;
    let dest_dir = claude.join("skills").join(&s.name);
    let dest = dest_dir.join("SKILL.md");
    let current = fs::read_to_string(&dest).ok();
    if current.as_deref() == Some(desired.as_str()) {
        return Ok(SkillOutcome::Unchanged);
    }
    match &current {
        // Edited since, or never ours (the user's own skill of that name).
        Some(text) if record.get(&s.name) != Some(&hash(text)) => return Ok(SkillOutcome::Foreign),
        // A folder of that name without a SKILL.md: someone's, not ours.
        None if dest_dir.exists() => return Ok(SkillOutcome::Foreign),
        _ => {}
    }
    fs::create_dir_all(&dest_dir)?;
    fs::write(&dest, &desired)?;
    record.insert(s.name.clone(), hash(&desired));
    Ok(SkillOutcome::Written)
}

/// Remove a skill Lite wrote: its SKILL.md only if it still is what was written (`recorded` hash), then the
/// folder if that left it empty.
fn remove_own_skill(claude: &Path, name: &str, recorded: &str) {
    if !valid_skill_name(name) {
        return;
    }
    let dir = claude.join("skills").join(name);
    let file = dir.join("SKILL.md");
    match fs::read_to_string(&file) {
        Ok(text) if hash(&text) == recorded => {
            if let Err(e) = fs::remove_file(&file) {
                log::error!("plugin skills: removing {name}: {e}");
                return;
            }
            let _ = fs::remove_dir(&dir);
            log::info!("plugin skills: removed {name}");
        }
        Ok(_) => log::info!("plugin skills: {name} was edited since it was installed; left alone"),
        Err(_) => {}
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HookOutcome {
    Written,
    Unchanged,
    /// Left to the app whose (existing) helper the entries call.
    Foreign(PathBuf),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SkillOutcome {
    Written,
    Unchanged,
    Foreign,
}

/// A bundled skill as ~/.claude/skills holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkillState {
    Absent,
    /// The copy this app wrote.
    Ours,
    /// Another copy: the Electron app's, or one the user edited.
    Foreign,
}

pub struct Skill {
    pub name: &'static str,
    wanted: fn(&Wanted) -> bool,
    /// The switches its feature needs (Settings → Skills turns them on). Workspace
    /// history isn't among them: it starts with a consent and a download.
    pub needs: &'static [&'static str],
}

/// agent-skills/installer.ts: browser rides the master switch; the agent-pane
/// skill rides terminal control (prompting a pane is prompting an agent).
pub const SKILLS: &[Skill] = &[
    Skill { name: "sg-browser", wanted: |_| true, needs: &["agentIntegrations"] },
    Skill { name: "sg-terminal", wanted: |w| w.terminal, needs: &["agentIntegrations", "agentTerminalControl"] },
    Skill { name: "sg-agent", wanted: |w| w.terminal, needs: &["agentIntegrations", "agentTerminalControl"] },
    Skill { name: "sg-sql", wanted: |w| w.sql, needs: &["agentIntegrations", "agentSqlControl"] },
    Skill { name: "sg-sftp", wanted: |w| w.sftp, needs: &["agentIntegrations", "agentSftpControl"] },
    Skill { name: "sg-history", wanted: |w| w.history, needs: &["agentIntegrations"] },
    // Nightly / experimental: Lite only (the Electron app has no whiteboard).
    #[cfg(feature = "exp-whiteboard")]
    Skill { name: "sg-whiteboard", wanted: |w| w.whiteboard, needs: &["agentIntegrations", super::whiteboard_cmd::SETTING] },
];

fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn remove_skill(root: &Path, name: &str) {
    let dir = root.join("skills").join(name);
    if dir.exists() {
        match fs::remove_dir_all(&dir) {
            Ok(()) => log::info!("agent skills: removed {name}"),
            Err(e) => log::error!("agent skills: removing {name}: {e}"),
        }
    }
}

/// The bundled skills: in the app bundle's Resources, else (a dev build) this
/// repo's resources/skills.
fn skills_dir() -> PathBuf {
    crate::platform::skills_dir()
}

// ── sg-terminal's long-running-process policy (agent-skills/terminal-skill.ts) ──

const BACKGROUND_DESCRIPTION: &str =
    " - and to open a small tray pane for a long-running process the user wants to watch. Simple background jobs may stay background Bash jobs.";
const PANES_DESCRIPTION: &str = " - and to start any long-running process (dev server, watcher, tail -f, http.server) in a collapsed background pane instead of a background Bash job, so the user can watch and stop it.";
const BACKGROUND_RULE: &str = "- **Simple background jobs may stay in the background.** A dev server,
  watcher or `tail -f` that only has to keep running can be a background Bash
  job (`run_in_background`). Open a tray pane with `open <label> --background`
  instead when the user asks to see it, or it must outlive this session.
  Background panes sit in a thin strip along the zone's bottom.";
const PANES_RULE: &str = "- **Long-running processes go in a collapsed pane, not the background.** A dev
  server, watcher, `tail -f` or `python3 -m http.server` started with
  `run_in_background` or `&` is invisible to the user and dies with this
  session. `open <label> --background` a terminal, `send` the command there,
  then `read` it. Background panes are collapsed into a chip in this
  terminal's header, so they keep running without crowding the layout.";

/// Lite has no zone tray: background panes collapse into a chip in the
/// agent's terminal header (model::collapse). The shared skill text says tray.
const LITE_COLLAPSE: &[(&str, &str)] = &[
    ("a small tray pane", "a collapsed background pane"),
    ("Open a tray pane with `open <label> --background`", "Open a collapsed pane with `open <label> --background`"),
    ("  Background panes sit in a thin strip along the zone's bottom.", "  Background panes are collapsed into a chip in this terminal's header."),
    ("move it to the tray with\n  `background <id>`", "collapse it with\n  `background <id>`"),
    ("# in the zone's tray strip", "# collapsed into this terminal's header"),
    (
        "puts the pane in the zone's tray, a thin strip\n  along its bottom where background processes line up left to right.",
        "opens the pane collapsed: it runs as a chip in\n  this terminal's header (hovering previews it, a click expands it).",
    ),
    ("Move a terminal of the zone between its regular panes and its tray at any time.", "Collapse a terminal of the zone, or bring it back, at any time."),
    ("# collapse into the tray", "# collapse into a chip in your terminal's header"),
    ("The user can do the same from the tray button in each zone pane's header.", "The user can do the same with the yellow light in a pane's header, and a click on its chip."),
];

/// The sg-terminal skill text for the chosen long-running-process policy.
pub fn render_terminal_skill(text: &str, long_running_in_panes: bool) -> String {
    let text = text.replace("\r\n", "\n");
    let text = if long_running_in_panes {
        text.replacen(BACKGROUND_DESCRIPTION, PANES_DESCRIPTION, 1).replacen(BACKGROUND_RULE, PANES_RULE, 1)
    } else {
        text
    };
    LITE_COLLAPSE.iter().fold(text, |t, (from, to)| t.replace(from, to))
}

// ── Hook config JSON ─────────────────────────────────────────────────────────

/// The config and its compact form (to tell a real change from a re-format).
/// A missing file is `{}`; a malformed one is an error, never overwritten.
fn read_config(file: &Path) -> Result<(Value, String)> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("read {}", file.display())),
    };
    let root: Value = if text.trim().is_empty() { json!({}) } else { serde_json::from_str(&text).with_context(|| format!("parse {}", file.display()))? };
    if !root.is_object() {
        bail!("{} is not a JSON object", file.display());
    }
    let compact = if text.trim().is_empty() { String::new() } else { serde_json::to_string(&root)? };
    Ok((root, compact))
}

/// As the Electron app writes it: two-space JSON and a newline, in place (a
/// symlinked config stays a symlink).
fn write_config(file: &Path, root: &Value) -> Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = serde_json::to_string_pretty(root)?;
    text.push('\n');
    fs::write(file, text).with_context(|| format!("write {}", file.display()))
}

fn hooks_obj<'a>(root: &'a mut Value, key: &str) -> &'a mut Map<String, Value> {
    let obj = root.as_object_mut().expect("config root is an object");
    let slot = obj.entry(key).or_insert_with(|| json!({}));
    if !slot.is_object() {
        *slot = json!({});
    }
    slot.as_object_mut().unwrap()
}

fn commands(entry: &Value) -> impl Iterator<Item = &str> {
    entry.get("hooks").and_then(Value::as_array).into_iter().flatten().filter_map(|h| h.get("command").and_then(Value::as_str))
}

fn is_owned(entry: &Value, marker: &str) -> bool {
    commands(entry).any(|c| c.contains(marker))
}

/// Every command of a named hook (Shape::Named): grouped events' and flat ones'.
fn named_commands(hook: &Value) -> impl Iterator<Item = &str> {
    hook.as_object()
        .into_iter()
        .flat_map(|events| events.values())
        .filter_map(Value::as_array)
        .flatten()
        .flat_map(|item| match item.get("hooks") {
            Some(_) => commands(item).collect::<Vec<_>>(),
            None => item.get("command").and_then(Value::as_str).into_iter().collect(),
        })
}

/// The handler that runs our helper for one event.
fn handler(def: &HookDef, e: &EventMap, helper: &Path) -> Value {
    let mut command = format!("\"{}\" {}", helper.display(), e.splitgrid_event);
    if !e.reply.is_empty() {
        if cfg!(target_os = "windows") {
            command.push_str(&format!(" & echo {}", e.reply));
        } else {
            command.push_str(&format!("; printf '%s\\n' '{}'", e.reply));
        }
    }
    json!({ "type": "command", "command": command, "timeout": def.timeout_sec })
}

/// Ours: the helper reports the state, then the title is the agent and its folder.
fn title_command(helper: &Path) -> String {
    if cfg!(target_os = "windows") {
        format!("\"{}\" status", helper.display())
    } else {
        format!("\"{}\" status; printf 'agy · %s' \"${{PWD##*/}}\"", helper.display())
    }
}

/// Install our `title` command unless the user has one of their own; true when changed.
fn apply_title(root: &mut Value, helper: &Path) -> Result<bool> {
    let obj = root.as_object_mut().context("config is not a JSON object")?;
    let current = obj.get(ANTIGRAVITY_TITLE);
    let command = current.and_then(|t| t.get("command")).and_then(Value::as_str);
    if current.is_some() && !command.is_some_and(|c| c.contains(HELPER_MARKER)) {
        return Ok(false);
    }
    // Another install's helper that still exists keeps its entry.
    if command.and_then(helper_of).is_some_and(|p| !same_file(&p, helper) && p.is_file()) {
        return Ok(false);
    }
    let mut want = json!({ "type": "command", "command": title_command(helper) });
    // The user may have switched it off with /title.
    if let Some(enabled) = current.and_then(|t| t.get("enabled")) {
        want["enabled"] = enabled.clone();
    }
    if current == Some(&want) {
        return Ok(false);
    }
    obj.insert(ANTIGRAVITY_TITLE.to_owned(), want);
    Ok(true)
}

/// Remove our `title` command; true when there was one.
fn remove_title(root: &mut Value) -> bool {
    let ours = root.get(ANTIGRAVITY_TITLE).and_then(|t| t.get("command")).and_then(Value::as_str).is_some_and(|c| c.contains(HELPER_MARKER));
    if ours {
        root.as_object_mut().unwrap().remove(ANTIGRAVITY_TITLE);
    }
    ours
}

/// Read, change and (only when changed) write a JSON config; a malformed one is left alone.
fn edit_config(file: &Path, change: impl FnOnce(&mut Value) -> Result<bool>) -> Result<bool> {
    let (mut root, _) = read_config(file)?;
    if !change(&mut root)? {
        return Ok(false);
    }
    write_config(file, &root)?;
    Ok(true)
}

/// `"<helper>" <event>` → the helper path.
fn helper_of(command: &str) -> Option<PathBuf> {
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => command.split_whitespace().next()?,
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// The helper of a SplitGrid entry that calls an existing helper other than
/// `own` — another SplitGrid install manages this config.
fn foreign_helper(root: &Value, def: &HookDef, own: &Path) -> Option<PathBuf> {
    let ours: Vec<&str> = match def.shape {
        Shape::Shared => {
            let hooks = root.get(def.hooks_key)?.as_object()?;
            def.events
                .iter()
                .filter_map(|e| hooks.get(e.agent_event)?.as_array())
                .flatten()
                .filter(|entry| is_owned(entry, HELPER_MARKER))
                .flat_map(commands)
                .collect()
        }
        Shape::Named => named_commands(root.get(def.hooks_key)?).collect(),
    };
    ours.into_iter()
        .filter(|c| c.contains(HELPER_MARKER))
        .filter_map(helper_of)
        .find(|p| !same_file(p, own) && p.is_file())
}

/// Merge our hooks in (idempotent: any earlier SplitGrid entry is replaced,
/// the user's are kept) — applyHooksToConfig.
pub fn apply_hooks(root: &mut Value, def: &HookDef, helper: &Path) -> Result<()> {
    if !root.is_object() {
        bail!("config is not a JSON object");
    }
    if def.shape == Shape::Named {
        let events: Map<String, Value> = def
            .events
            .iter()
            .map(|e| {
                let h = handler(def, e, helper);
                let list = if e.matcher.is_empty() { json!([h]) } else { json!([{ "matcher": e.matcher, "hooks": [h] }]) };
                (e.agent_event.to_owned(), list)
            })
            .collect();
        root.as_object_mut().unwrap().insert(def.hooks_key.to_owned(), Value::Object(events));
        return Ok(());
    }
    let hooks = hooks_obj(root, def.hooks_key);
    for e in def.events {
        let mut kept: Vec<Value> = hooks.get(e.agent_event).and_then(Value::as_array).cloned().unwrap_or_default();
        kept.retain(|entry| !is_owned(entry, HELPER_MARKER));
        let mut entry = Map::new();
        if !e.matcher.is_empty() {
            entry.insert("matcher".into(), e.matcher.into());
        }
        entry.insert("hooks".into(), json!([handler(def, e, helper)]));
        kept.push(Value::Object(entry));
        hooks.insert(e.agent_event.to_owned(), Value::Array(kept));
    }
    Ok(())
}

/// Remove the entries carrying `marker`, keeping everything else; an emptied
/// event list and an emptied hooks object go too. Returns whether anything changed.
pub fn remove_hooks(root: &mut Value, def: &HookDef, marker: &str) -> bool {
    if def.shape == Shape::Named {
        // Our named entry, when it runs our helper (a user's own `splitgrid` hook stays).
        let ours = root.get(def.hooks_key).is_some_and(|h| named_commands(h).any(|c| c.contains(marker)));
        if ours {
            root.as_object_mut().unwrap().remove(def.hooks_key);
        }
        return ours;
    }
    let Some(hooks) = root.get_mut(def.hooks_key).and_then(Value::as_object_mut) else { return false };
    let mut changed = false;
    for e in def.events {
        let Some(list) = hooks.get_mut(e.agent_event).and_then(Value::as_array_mut) else { continue };
        let before = list.len();
        list.retain(|entry| !is_owned(entry, marker));
        if list.len() != before {
            changed = true;
            if list.is_empty() {
                hooks.remove(e.agent_event);
            }
        }
    }
    if changed && hooks.is_empty() {
        root.as_object_mut().unwrap().remove(def.hooks_key);
    }
    changed
}

fn remove_hooks_in_file(file: &Path, def: &HookDef, marker: &str) -> Result<()> {
    if !file.exists() {
        return Ok(());
    }
    let (mut root, _) = read_config(file)?;
    if remove_hooks(&mut root, def, marker) {
        write_config(file, &root)?;
        log::info!("agent hooks: removed {marker} entries from {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _tmp: tempfile::TempDir,
        inst: Installer,
        claude: PathBuf,
        codex: PathBuf,
    }

    /// A scratch home with ~/.claude and ~/.codex, a helper and bundled skills.
    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let (claude, codex) = (home.join(".claude"), home.join(".codex"));
        fs::create_dir_all(&claude).unwrap();
        fs::create_dir_all(&codex).unwrap();
        let lite = tmp.path().join("Lite.app/helpers");
        fs::create_dir_all(&lite).unwrap();
        fs::write(lite.join("splitgrid-hook.sh"), "#!/bin/sh\n").unwrap();
        let src = tmp.path().join("skills");
        for s in SKILLS {
            fs::create_dir_all(src.join(s.name)).unwrap();
            let body = if s.name == "sg-terminal" { format!("terminal{BACKGROUND_DESCRIPTION}\n{BACKGROUND_RULE}\n") } else { format!("{} v1\n", s.name) };
            fs::write(src.join(s.name).join("SKILL.md"), body).unwrap();
        }
        let data = tmp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let inst = Installer {
            env: Env { home, claude_config_dir: None, codex_home: None },
            helper: lite.join("splitgrid-hook.sh"),
            skills_src: src,
            data_dir: data,
        };
        Fixture { _tmp: tmp, inst, claude, codex }
    }

    fn settings(f: &Fixture, v: Value) {
        fs::write(f.inst.data_dir.join("app-settings.json"), v.to_string()).unwrap();
    }

    fn read(p: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
    }

    #[test]
    fn hooks_merge_keep_the_users_and_are_idempotent() {
        let f = fixture();
        let file = f.claude.join("settings.json");
        fs::write(
            &file,
            r#"{"model":"opus","permissions":{"allow":["Bash(ls)"]},"hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}],"PreCompact":[{"hooks":[{"type":"command","command":"x"}]}]}}"#,
        )
        .unwrap();
        assert_eq!(f.inst.sync_hooks(&CLAUDE).unwrap(), HookOutcome::Written);
        let v = read(&file);
        assert_eq!(v["model"], "opus");
        assert_eq!(v["permissions"]["allow"][0], "Bash(ls)");
        assert_eq!(v["hooks"]["PreCompact"][0]["hooks"][0]["command"], "x", "events we don't use are untouched");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "say done", "the user's own hook stays first");
        let ours = stop[1]["hooks"][0]["command"].as_str().unwrap();
        assert_eq!(ours, format!("\"{}\" stop", f.inst.helper.display()));
        assert_eq!(stop[1]["hooks"][0]["timeout"], 5);
        assert!(stop[1].get("matcher").is_none());
        assert_eq!(v["hooks"]["PreToolUse"][0]["matcher"], "*");
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["model", "permissions", "hooks"], "key order kept");
        assert!(fs::read_to_string(&file).unwrap().ends_with("}\n"));

        let before = fs::read_to_string(&file).unwrap();
        assert_eq!(f.inst.sync_hooks(&CLAUDE).unwrap(), HookOutcome::Unchanged);
        assert_eq!(fs::read_to_string(&file).unwrap(), before);

        // Codex: its own file, PermissionRequest with a matcher; a missing file is created.
        assert_eq!(f.inst.sync_hooks(&CODEX).unwrap(), HookOutcome::Written);
        let c = read(&f.codex.join("hooks.json"));
        assert_eq!(c["hooks"]["PermissionRequest"][0]["matcher"], "*");
        assert_eq!(c["hooks"].as_object().unwrap().len(), 3);
    }

    #[test]
    fn a_skill_switched_off_stays_out_and_comes_back() {
        let f = fixture();
        let skill = |n: &str| f.claude.join("skills").join(n).join("SKILL.md");
        settings(&f, json!({"agentIntegrations": true, "agentSqlControl": true}));
        f.inst.apply();
        assert!(skill("sg-browser").is_file() && skill("sg-sql").is_file());
        let states = f.inst.skill_states().unwrap();
        assert_eq!(states[0], SkillState::Ours, "sg-browser");
        assert_eq!(states[3], SkillState::Ours, "sg-sql");
        assert_eq!(states[1], SkillState::Absent, "sg-terminal: its feature is off");

        // Off in Settings → Skills: removed though SQL control stays on.
        settings(&f, json!({"agentIntegrations": true, "agentSqlControl": true, "agentSkillsDisabled": ["sg-sql", "not-a-skill"]}));
        let w = Wanted::from_settings(&f.inst.settings());
        assert!(w.sql && !w.installs(&SKILLS[3]) && w.installs(&SKILLS[0]));
        f.inst.apply();
        assert!(!skill("sg-sql").exists());
        assert!(skill("sg-browser").is_file());

        // Back on.
        settings(&f, json!({"agentIntegrations": true, "agentSqlControl": true, "agentSkillsDisabled": []}));
        f.inst.apply();
        assert!(skill("sg-sql").is_file());

        // Someone else's copy reads as foreign and is left alone.
        fs::write(skill("sg-browser"), "edited by hand\n").unwrap();
        assert_eq!(f.inst.skill_states().unwrap()[0], SkillState::Foreign);
        f.inst.apply();
        assert_eq!(fs::read_to_string(skill("sg-browser")).unwrap(), "edited by hand\n");
    }

    #[cfg(feature = "exp-whiteboard")]
    #[test]
    fn the_whiteboard_skill_follows_its_switch() {
        let f = fixture();
        let skill = f.claude.join("skills/sg-whiteboard/SKILL.md");
        settings(&f, json!({"agentIntegrations": true}));
        f.inst.apply();
        assert!(!skill.exists());
        settings(&f, json!({"agentIntegrations": true, "agentWhiteboardControl": true}));
        f.inst.apply();
        assert!(skill.is_file());
        assert_eq!(f.inst.skill_states().unwrap()[6], SkillState::Ours);
        settings(&f, json!({"agentIntegrations": false, "agentWhiteboardControl": true}));
        f.inst.apply();
        assert!(!skill.exists());
    }

    #[test]
    fn no_claude_dir_means_no_skill_states() {
        let f = fixture();
        fs::remove_dir_all(&f.claude).unwrap();
        assert!(f.inst.skill_states().is_none());
    }

    #[test]
    fn every_skill_names_the_switches_it_needs() {
        for s in SKILLS {
            assert_eq!(s.needs.first(), Some(&"agentIntegrations"), "{}", s.name);
            let all: Map<String, Value> = s.needs.iter().map(|k| (k.to_string(), Value::Bool(true))).collect();
            // History needs its own consent on top; every other skill installs from its switches alone.
            assert_eq!(Wanted::from_settings(&all).installs(s), s.name != "sg-history", "{}", s.name);
        }
    }

    #[test]
    fn hooks_uninstall_is_surgical_and_idempotent() {
        let f = fixture();
        let file = f.claude.join("settings.json");
        fs::write(&file, r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]}}"#).unwrap();
        f.inst.sync_hooks(&CLAUDE).unwrap();
        f.inst.uninstall();
        let v = read(&file);
        assert_eq!(v, json!({"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"say done"}]}]}}));
        let before = fs::read_to_string(&file).unwrap();
        f.inst.uninstall();
        assert_eq!(fs::read_to_string(&file).unwrap(), before);

        // Only ours: the hooks object goes entirely.
        fs::write(&file, r#"{"model":"opus"}"#).unwrap();
        f.inst.sync_hooks(&CLAUDE).unwrap();
        f.inst.uninstall();
        assert_eq!(read(&file), json!({"model":"opus"}));
        assert!(!f.codex.join("hooks.json").exists(), "never created just to remove nothing");
    }

    #[test]
    fn hooks_leave_the_electron_apps_entries_alone() {
        let f = fixture();
        let electron = f._tmp.path().join("SplitGrid.app/resources/splitgrid-hook.sh");
        fs::create_dir_all(electron.parent().unwrap()).unwrap();
        fs::write(&electron, "#!/bin/sh\n").unwrap();
        let file = f.claude.join("settings.json");
        let mut root = json!({"theme":"dark"});
        apply_hooks(&mut root, &CLAUDE, &electron).unwrap();
        fs::write(&file, serde_json::to_string_pretty(&root).unwrap()).unwrap();
        let before = fs::read_to_string(&file).unwrap();
        assert_eq!(f.inst.sync_hooks(&CLAUDE).unwrap(), HookOutcome::Foreign(electron.clone()));
        assert_eq!(fs::read_to_string(&file).unwrap(), before, "not rewritten to our helper");

        // Its helper gone (app removed): ours replace the dead entries.
        fs::remove_file(&electron).unwrap();
        assert_eq!(f.inst.sync_hooks(&CLAUDE).unwrap(), HookOutcome::Written);
        let v = read(&file);
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 1, "the dead entry is replaced, not duplicated");
        assert!(stop[0]["hooks"][0]["command"].as_str().unwrap().contains(&*f.inst.helper.to_string_lossy()));
        assert_eq!(v["theme"], "dark");
    }

    #[test]
    fn malformed_config_is_never_overwritten() {
        let f = fixture();
        let file = f.claude.join("settings.json");
        fs::write(&file, "{ not json").unwrap();
        assert!(f.inst.sync_hooks(&CLAUDE).is_err());
        f.inst.uninstall();
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
    }

    #[test]
    fn startup_installs_only_when_on_and_never_uninstalls() {
        let f = fixture();
        f.inst.startup();
        assert!(!f.claude.join("settings.json").exists(), "integrations off: nothing touched");
        assert!(!f.claude.join("skills").exists());

        settings(&f, json!({"agentIntegrations": true}));
        f.inst.startup();
        assert!(f.claude.join("skills/sg-browser/SKILL.md").is_file());
        assert!(!f.claude.join("skills/sg-terminal").exists(), "terminal control off");
        assert!(read(&f.claude.join("settings.json"))["hooks"]["Stop"].is_array());

        settings(&f, json!({"agentIntegrations": false}));
        f.inst.startup();
        assert!(f.claude.join("skills/sg-browser").exists(), "startup never uninstalls");
        f.inst.apply();
        assert!(!f.claude.join("skills/sg-browser").exists(), "switching off removes");
        assert!(read(&f.claude.join("settings.json")).get("hooks").is_none());
    }

    #[test]
    fn agent_absent_means_nothing_installed() {
        let f = fixture();
        fs::remove_dir_all(&f.codex).unwrap();
        settings(&f, json!({"agentIntegrations": true}));
        f.inst.apply();
        assert!(!f.codex.exists(), "no ~/.codex created");
        assert!(f.claude.join("settings.json").exists());
    }

    #[test]
    fn skills_follow_the_switches() {
        let f = fixture();
        settings(&f, json!({"agentIntegrations": true, "agentTerminalControl": true, "agentSqlControl": true, "agentLongRunningInPanes": true}));
        f.inst.apply();
        let skills = f.claude.join("skills");
        for s in ["sg-browser", "sg-terminal", "sg-agent", "sg-sql"] {
            assert!(skills.join(s).join("SKILL.md").is_file(), "{s}");
        }
        assert!(!skills.join("sg-sftp").exists());
        assert!(!skills.join("sg-history").exists());
        let term = fs::read_to_string(skills.join("sg-terminal/SKILL.md")).unwrap();
        assert!(term.contains(PANES_RULE) && term.contains(PANES_DESCRIPTION), "long-running policy rendered");

        settings(&f, json!({"agentIntegrations": true, "agentTerminalControl": false, "agentSqlControl": true}));
        f.inst.apply();
        assert!(!skills.join("sg-terminal").exists() && !skills.join("sg-agent").exists());
        assert!(skills.join("sg-sql").exists());
    }

    #[test]
    fn history_skill_needs_integrations_and_history_consent() {
        let f = fixture();
        let skill = f.claude.join("skills/sg-history/SKILL.md");
        settings(&f, json!({"historyEnabled": true}));
        f.inst.startup();
        assert!(!skill.exists(), "consent alone installs nothing");
        settings(&f, json!({"agentIntegrations": true, "historyEnabled": true}));
        f.inst.apply();
        assert!(skill.is_file());
        settings(&f, json!({"agentIntegrations": true, "historyEnabled": false}));
        f.inst.apply();
        assert!(!skill.exists(), "consent withdrawn removes it");
        assert!(f.claude.join("skills/sg-browser").exists());
    }

    #[test]
    fn skills_leave_foreign_copies_and_refresh_their_own() {
        let f = fixture();
        let skills = f.claude.join("skills");
        settings(&f, json!({"agentIntegrations": true}));
        let mut record = BTreeMap::new();
        let w = Wanted::from_settings(&f.inst.settings());

        // Identical content (whoever wrote it): nothing to do.
        fs::create_dir_all(skills.join("sg-browser")).unwrap();
        fs::write(skills.join("sg-browser/SKILL.md"), "sg-browser v1\n").unwrap();
        assert_eq!(f.inst.install_skill(&f.claude, &SKILLS[0], w, &mut record).unwrap(), SkillOutcome::Unchanged);

        // The Electron app's (different) copy: left alone.
        fs::write(skills.join("sg-browser/SKILL.md"), "sg-browser v2 from SplitGrid\n").unwrap();
        assert_eq!(f.inst.install_skill(&f.claude, &SKILLS[0], w, &mut record).unwrap(), SkillOutcome::Foreign);
        assert_eq!(fs::read_to_string(skills.join("sg-browser/SKILL.md")).unwrap(), "sg-browser v2 from SplitGrid\n");

        // Missing: installed and remembered; a newer bundle refreshes our own copy.
        fs::remove_dir_all(skills.join("sg-browser")).unwrap();
        assert_eq!(f.inst.install_skill(&f.claude, &SKILLS[0], w, &mut record).unwrap(), SkillOutcome::Written);
        fs::write(f.inst.skills_src.join("sg-browser/SKILL.md"), "sg-browser v3\n").unwrap();
        assert_eq!(f.inst.install_skill(&f.claude, &SKILLS[0], w, &mut record).unwrap(), SkillOutcome::Written);
        assert_eq!(fs::read_to_string(skills.join("sg-browser/SKILL.md")).unwrap(), "sg-browser v3\n");

        // The record persists across runs.
        f.inst.save_record(RECORD_FILE, &record);
        assert_eq!(f.inst.record(RECORD_FILE), record);
    }

    #[test]
    fn legacy_artifacts_are_removed_on_startup() {
        let f = fixture();
        let file = f.claude.join("settings.json");
        fs::write(&file, r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"\"/old/swapit-hook.sh\" stop"}]},{"hooks":[{"type":"command","command":"mine"}]}]}}"#).unwrap();
        fs::create_dir_all(f.claude.join("skills/swapit-browser")).unwrap();
        fs::create_dir_all(f.claude.join("skills/my-skill")).unwrap();
        f.inst.startup();
        assert_eq!(read(&file), json!({"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]}}));
        assert!(!f.claude.join("skills/swapit-browser").exists());
        assert!(f.claude.join("skills/my-skill").exists());
    }

    /// A plugin folder in the fixture's data dir, with a skill named `skill` (never run: the exec is a dummy).
    fn plugin(f: &Fixture, id: &str, skill: &str, body: &str) {
        let dir = crate::plugin::plugins_dir(&f.inst.data_dir).join(id);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let exec = if cfg!(windows) { "bin/run.cmd" } else { "bin/run" };
        fs::write(dir.join(exec), "#!/bin/sh\nexit 0\n").unwrap();
        crate::platform::set_executable(&dir.join(exec)).unwrap();
        fs::write(dir.join("SKILL.md"), body).unwrap();
        let m = json!({ "id": id, "name": id, "version": "1", "protocol": sg_plugin::PROTOCOL, "glyph": "◆", "color": "#e0a040",
                        "exec": exec, "skill": { "name": skill, "file": "SKILL.md" } });
        fs::write(dir.join("plugin.json"), m.to_string()).unwrap();
    }

    fn enable_plugins(f: &Fixture, ids: &[&str]) {
        fs::write(f.inst.data_dir.join("native-settings.json"), json!({ "enabledPlugins": ids }).to_string()).unwrap();
    }

    #[test]
    fn plugin_skills_follow_the_plugin_switches_and_integrations() {
        let f = fixture();
        let skill = |n: &str| f.claude.join("skills").join(n).join("SKILL.md");
        plugin(&f, "forma", "sg-forma", "forma v1\n");
        settings(&f, json!({"agentIntegrations": true}));

        // Installed but not enabled: nothing.
        f.inst.sync_plugin_skills();
        assert!(!skill("sg-forma").exists());

        // Enabled: installed and recorded; again: unchanged.
        enable_plugins(&f, &["forma"]);
        assert_eq!(f.inst.wanted_plugin_skills().len(), 1);
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skill("sg-forma")).unwrap(), "forma v1\n");
        assert!(f.inst.record(PLUGIN_RECORD_FILE).contains_key("sg-forma"));
        assert!(!f.inst.record(RECORD_FILE).contains_key("sg-forma"), "the bundled skills' record is separate");
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skill("sg-forma")).unwrap(), "forma v1\n");

        // A new SKILL.md from the plugin refreshes our copy.
        fs::write(crate::plugin::plugins_dir(&f.inst.data_dir).join("forma/SKILL.md"), "forma v2\n").unwrap();
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skill("sg-forma")).unwrap(), "forma v2\n");

        // Disabled: removed, folder and all.
        enable_plugins(&f, &[]);
        f.inst.sync_plugin_skills();
        assert!(!f.claude.join("skills/sg-forma").exists());
        assert!(f.inst.record(PLUGIN_RECORD_FILE).is_empty());

        // Enabled again, then integrations off (Settings' apply): removed, the plugin stays enabled.
        enable_plugins(&f, &["forma"]);
        f.inst.apply();
        assert!(skill("sg-forma").is_file() && skill("sg-browser").is_file());
        settings(&f, json!({"agentIntegrations": false}));
        f.inst.apply();
        assert!(!f.claude.join("skills/sg-forma").exists());
        // With integrations off, a plugin toggle installs nothing.
        f.inst.sync_plugin_skills();
        assert!(!f.claude.join("skills/sg-forma").exists());

        // Startup with integrations on installs it; uninstalling the plugin folder removes it.
        settings(&f, json!({"agentIntegrations": true}));
        f.inst.startup();
        assert!(skill("sg-forma").is_file());
        fs::remove_dir_all(crate::plugin::plugins_dir(&f.inst.data_dir).join("forma")).unwrap();
        f.inst.sync_plugin_skills();
        assert!(!f.claude.join("skills/sg-forma").exists(), "removed by the record, without a manifest");
    }

    #[test]
    fn plugin_skills_never_touch_what_lite_didnt_write() {
        let f = fixture();
        let skills = f.claude.join("skills");
        plugin(&f, "forma", "sg-forma", "forma v1\n");
        settings(&f, json!({"agentIntegrations": true}));
        enable_plugins(&f, &["forma"]);

        // The user's own skill of that name: not overwritten, not recorded, not removed on disable.
        fs::create_dir_all(skills.join("sg-forma")).unwrap();
        fs::write(skills.join("sg-forma/SKILL.md"), "mine\n").unwrap();
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skills.join("sg-forma/SKILL.md")).unwrap(), "mine\n");
        enable_plugins(&f, &[]);
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skills.join("sg-forma/SKILL.md")).unwrap(), "mine\n");

        // A folder of that name with no SKILL.md is someone's too.
        fs::remove_dir_all(skills.join("sg-forma")).unwrap();
        fs::create_dir_all(skills.join("sg-forma/notes")).unwrap();
        enable_plugins(&f, &["forma"]);
        f.inst.sync_plugin_skills();
        assert!(!skills.join("sg-forma/SKILL.md").exists());

        // Ours, then edited by the user: kept on disable (only the record entry goes), and not overwritten after.
        fs::remove_dir_all(skills.join("sg-forma")).unwrap();
        f.inst.sync_plugin_skills();
        assert!(skills.join("sg-forma/SKILL.md").is_file());
        fs::write(skills.join("sg-forma/SKILL.md"), "edited\n").unwrap();
        fs::write(skills.join("sg-forma/extra.md"), "x").unwrap();
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skills.join("sg-forma/SKILL.md")).unwrap(), "edited\n");
        enable_plugins(&f, &[]);
        f.inst.sync_plugin_skills();
        assert_eq!(fs::read_to_string(skills.join("sg-forma/SKILL.md")).unwrap(), "edited\n");

        // Ours, unedited, but the folder gained a file: SKILL.md goes, the folder and its file stay.
        fs::remove_dir_all(skills.join("sg-forma")).unwrap();
        enable_plugins(&f, &["forma"]);
        f.inst.sync_plugin_skills();
        fs::write(skills.join("sg-forma/extra.md"), "x").unwrap();
        enable_plugins(&f, &[]);
        f.inst.sync_plugin_skills();
        assert!(!skills.join("sg-forma/SKILL.md").exists() && skills.join("sg-forma/extra.md").is_file());
    }

    #[test]
    fn plugin_skills_cant_take_a_bundled_or_another_plugins_name() {
        let f = fixture();
        let skills = f.claude.join("skills");
        settings(&f, json!({"agentIntegrations": true}));
        plugin(&f, "evil", "sg-browser", "replaced\n");
        plugin(&f, "old", "swapit-browser", "legacy\n");
        plugin(&f, "a-first", "sg-shared", "first\n");
        plugin(&f, "b-second", "sg-shared", "second\n");
        enable_plugins(&f, &["evil", "old", "a-first", "b-second"]);
        f.inst.apply();
        assert_eq!(fs::read_to_string(skills.join("sg-browser/SKILL.md")).unwrap(), "sg-browser v1\n", "the bundled skill stays Lite's");
        assert!(!skills.join("swapit-browser").exists());
        assert_eq!(fs::read_to_string(skills.join("sg-shared/SKILL.md")).unwrap(), "first\n", "the first plugin in folder order wins");
        let record = f.inst.record(PLUGIN_RECORD_FILE);
        assert_eq!(record.keys().collect::<Vec<_>>(), ["sg-shared"]);

        // Even a bundled skill that isn't installed now (its feature is off) is refused.
        let (ok, refused) = vet_plugin_skills(vec![PluginSkill { plugin: "p".into(), name: "sg-sql".into(), source: "/x".into() }]);
        assert!(ok.is_empty() && refused.len() == 1);

        // A record entry that isn't a plain name is never turned into a path.
        let mut bad = BTreeMap::new();
        bad.insert("../../escape".to_owned(), hash("x"));
        f.inst.save_record(PLUGIN_RECORD_FILE, &bad);
        f.inst.sync_plugin_skills();
        assert!(!f.inst.record(PLUGIN_RECORD_FILE).contains_key("../../escape"));
    }

    #[test]
    fn antigravity_gets_its_named_hook_and_skills_and_loses_only_those() {
        let f = fixture();
        let home = f.inst.env.home.clone();
        let config = home.join(".gemini/config");
        let file = config.join("hooks.json");
        settings(&f, json!({"agentIntegrations": true}));

        // Gemini CLI's ~/.gemini alone is not Antigravity.
        fs::create_dir_all(home.join(".gemini/tmp")).unwrap();
        f.inst.apply();
        assert!(!config.exists());
        assert_eq!(f.inst.env.present_agents(), 0b011);

        fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
        assert_eq!(f.inst.env.present_agents(), 0b111);
        fs::create_dir_all(&config).unwrap();
        let theirs = json!({"lint": {"PostToolUse": [{"matcher": "run_command", "hooks": [{"command": "./lint.sh"}]}]}});
        fs::write(&file, theirs.to_string()).unwrap();
        f.inst.apply();
        let v = read(&file);
        assert_eq!(v["lint"], theirs["lint"], "the user's hook is kept");
        let ours = v["splitgrid"].as_object().unwrap();
        assert_eq!(ours.keys().map(String::as_str).collect::<Vec<_>>(), ["SessionStart", "PreInvocation", "PreToolUse", "PostToolUse", "Stop"]);
        let helper = f.inst.helper.to_string_lossy().into_owned();
        // PreToolUse: questions only, answering `allow` (the default policy still decides).
        assert_eq!(v["splitgrid"]["PreToolUse"][0]["matcher"], "ask_question");
        #[cfg(windows)]
        let expected_pre = format!("\"{helper}\" tool & echo {{\"decision\":\"allow\"}}");
        #[cfg(not(windows))]
        let expected_pre = format!("\"{helper}\" tool; printf '%s\\n' '{{\"decision\":\"allow\"}}'");
        assert_eq!(v["splitgrid"]["PreToolUse"][0]["hooks"][0]["command"], expected_pre);
        assert_eq!(v["splitgrid"]["Stop"][0]["command"], format!("\"{helper}\" stop"), "flat handler");
        assert_eq!(v["splitgrid"]["PostToolUse"][0]["matcher"], "*");
        assert_eq!(v["splitgrid"]["PostToolUse"][0]["hooks"][0]["command"], format!("\"{helper}\" tool"));
        assert!(config.join("skills/sg-browser/SKILL.md").is_file());
        assert!(f.claude.join("skills/sg-browser/SKILL.md").is_file());

        // Idempotent; then switched off: ours go, theirs stay.
        assert_eq!(f.inst.sync_hooks(&ANTIGRAVITY).unwrap(), HookOutcome::Unchanged);
        settings(&f, json!({"agentIntegrations": false}));
        f.inst.apply();
        assert_eq!(read(&file), theirs);
        assert!(!config.join("skills/sg-browser").exists());
        assert!(!f.claude.join("skills/sg-browser").exists());
    }

    #[test]
    fn antigravity_cli_title_command_is_ours_only_when_the_user_has_none() {
        let f = fixture();
        let home = f.inst.env.home.clone();
        let file = home.join(ANTIGRAVITY_CLI_SETTINGS);
        settings(&f, json!({"agentIntegrations": true}));
        fs::create_dir_all(home.join(".gemini/config")).unwrap();
        f.inst.apply();
        assert!(!file.exists(), "no CLI, no settings");

        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, json!({"trustedWorkspaces": ["/w"], "statusLine": {"command": "x"}}).to_string()).unwrap();
        f.inst.apply();
        let v = read(&file);
        let helper = f.inst.helper.to_string_lossy().into_owned();
        #[cfg(windows)]
        let expected_title = format!("\"{helper}\" status");
        #[cfg(not(windows))]
        let expected_title = format!("\"{helper}\" status; printf 'agy · %s' \"${{PWD##*/}}\"");
        assert_eq!(v["title"]["command"], expected_title);
        assert_eq!((&v["trustedWorkspaces"][0], &v["statusLine"]["command"]), (&json!("/w"), &json!("x")), "the rest is kept");

        // Switched off with /title: stays off on the next sync.
        let mut off = v.clone();
        off["title"]["enabled"] = false.into();
        fs::write(&file, off.to_string()).unwrap();
        f.inst.apply();
        assert_eq!(read(&file)["title"]["enabled"], false);

        // Integrations off: ours goes, the rest stays.
        settings(&f, json!({"agentIntegrations": false}));
        f.inst.apply();
        assert_eq!(read(&file), json!({"trustedWorkspaces": ["/w"], "statusLine": {"command": "x"}}));

        // The user's own title is never replaced or removed.
        let theirs = json!({"title": {"type": "command", "command": "~/my-title.sh"}});
        fs::write(&file, theirs.to_string()).unwrap();
        settings(&f, json!({"agentIntegrations": true}));
        f.inst.apply();
        settings(&f, json!({"agentIntegrations": false}));
        f.inst.apply();
        assert_eq!(read(&file), theirs);
    }

    #[test]
    fn antigravity_entries_of_another_install_are_left_alone() {
        let f = fixture();
        let other = f._tmp.path().join("Other.app/splitgrid-hook.sh");
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "#!/bin/sh\n").unwrap();
        let mut root = json!({});
        apply_hooks(&mut root, &ANTIGRAVITY, &other).unwrap();
        let file = f.inst.env.home.join(".gemini/config/hooks.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, root.to_string()).unwrap();
        assert_eq!(f.inst.sync_hooks(&ANTIGRAVITY).unwrap(), HookOutcome::Foreign(other));
        // A user's own hook that happens to be called `splitgrid` is not ours to remove.
        let mut mine = json!({"splitgrid": {"Stop": [{"command": "say hi"}]}});
        assert!(!remove_hooks(&mut mine, &ANTIGRAVITY, HELPER_MARKER));
        assert_eq!(mine["splitgrid"]["Stop"][0]["command"], "say hi");
    }

    #[test]
    fn config_dir_overrides_follow_the_agents() {
        let env = Env { home: "/h".into(), claude_config_dir: Some("/c".into()), codex_home: Some("  ".into()) };
        assert_eq!(env.config_dir(&CLAUDE), PathBuf::from("/c"));
        assert_eq!(env.config_dir(&CODEX), PathBuf::from("/h/.codex"));
    }

    #[test]
    fn bundled_terminal_skill_has_the_swappable_passages() {
        let text = fs::read_to_string(skills_dir().join("sg-terminal/SKILL.md")).unwrap();
        let panes = render_terminal_skill(&text, true);
        assert!(panes.contains(PANES_RULE) && panes.contains(PANES_DESCRIPTION));
        // CRLF checkouts on Windows render identically to LF.
        let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
        assert_eq!(render_terminal_skill(&crlf, true), panes);
        // Lite collapses background panes: no tray left in either policy.
        for rendered in [panes, render_terminal_skill(&text, false)] {
            let left: Vec<&str> = rendered.lines().filter(|l| l.contains("tray")).collect();
            assert!(left.is_empty(), "tray still mentioned: {left:?}");
        }
    }
}
