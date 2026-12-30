//! Environments on disk, in SplitGrid's file layout:
//!   workspaces-state-<env>.json   one environment's WorkspaceState
//!   environment-names.json        { "<env>": "Display name" }
//!   native-settings.json          this app's own UI state
//!
//! The directory is the Electron app's own (`SplitGrid`): both apps read and
//! write the same files. `native-settings.json` is the only file just Lite uses.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, mpsc};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::workspace::{WorkspaceState, now_ms};

const STATE_PREFIX: &str = "workspaces-state-";
const NAMES_FILE: &str = "environment-names.json";
const SETTINGS_FILE: &str = "native-settings.json";
const STATE_VERSION: u64 = 1;
const MAX_RECENT_WORKSPACES: usize = 30;
const APP_SETTINGS_FILE: &str = "app-settings.json";
pub const DEFAULT_ENV: &str = "default";

#[derive(Clone, Debug, PartialEq)]
pub struct EnvSummary {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NativeSettings {
    #[serde(default = "default_env")]
    pub active_environment: String,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Whole-window UI zoom, as a Chromium zoom level (0 = 100%, ±0.5 a step; crate::ui).
    #[serde(default)]
    pub ui_zoom_level: f32,
    /// Plugin ids the user switched on (crate::plugin); every other plugin stays off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_plugins: Vec<String>,
    /// The windows open when Lite last went away, frontmost first (crate::windows reopens them).
    /// Read leniently: an entry that doesn't parse is dropped, the rest of the file still loads.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "lenient_windows")]
    pub open_windows: Vec<SavedWindow>,
    /// SplitGrid Remote (crate::remote): the relay, this Mac's id and each environment's switches.
    #[serde(default, skip_serializing_if = "RemoteSettings::is_empty")]
    pub remote: RemoteSettings,
    /// Windows only: default shell for new local terminals (PowerShell, CMD, or WSL bash).
    #[serde(default, skip_serializing_if = "WindowsTerminalShell::is_default")]
    pub windows_terminal_shell: WindowsTerminalShell,
    /// Windows only: selected WSL distro name when `windows_terminal_shell == Wsl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_wsl_distro: Option<String>,
    /// Automatically check GitHub Releases for newer SplitGrid Lite versions.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub auto_check_updates: bool,
    /// Version dismissed from the status-bar update pill (Settings still shows it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_update_version: Option<String>,
    /// Preferred release channel (`stable` or `nightly`). `None` follows the running build's channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_channel: Option<UpdateChannel>,
}

/// Which release channel the in-app updater tracks (`stable` or `nightly`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

impl UpdateChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }

    pub fn is_nightly(self) -> bool {
        matches!(self, Self::Nightly)
    }
}

/// Which shell local terminals spawn on Windows (stored in `native-settings.json` only when non-default).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WindowsTerminalShell {
    #[default]
    #[serde(rename = "powershell")]
    PowerShell,
    Cmd,
    Wsl,
}

impl WindowsTerminalShell {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::PowerShell)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PowerShell => "PowerShell",
            Self::Cmd => "CMD",
            Self::Wsl => "WSL (bash)",
        }
    }
}

/// `remote` in native-settings.json. Sign-in tokens are not here: they are sealed in their own file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSettings {
    /// The relay's address (`wss://…`); empty: nothing is streamed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay_url: String,
    /// This Mac, as the relay knows it: a random id made once.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device_id: String,
    /// Per environment (= window): stream its agents, allow commands from the web. Both off by default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub envs: BTreeMap<String, RemoteEnv>,
    /// What the web may start in a new pane (`spawn`), as typed in Settings → Remote; one for the app. None: never
    /// set, so each window uses its defaults (crate::remote::launch); empty: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launchers: Option<Vec<String>>,
    /// Extra folders allowed for agent transcripts (e.g. custom `$CLAUDE_CONFIG_DIR` like `~/.claude-work`),
    /// in addition to the built-in defaults (`~/.claude`, `~/.gemini`, `~/.codex`, …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transcript_dirs: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteEnv {
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub control: bool,
    /// Lets the phone open media files the agents named (images, audio, video, documents), read from this Mac.
    #[serde(default)]
    pub files: bool,
}

impl RemoteSettings {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn env(&self, env: &str) -> RemoteEnv {
        self.envs.get(env).copied().unwrap_or_default()
    }
}

/// One window in `openWindows`: the environment it shows and where it was.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedWindow {
    pub env: String,
    /// The windowed frame (for a fullscreen window, the frame it returns to), relative to its display.
    pub bounds: SavedBounds,
    #[serde(default)]
    pub mode: WindowMode,
    /// The display's UUID (stable across reboots); None when it couldn't be read.
    #[serde(default)]
    pub display: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedBounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WindowMode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

fn lenient_windows<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<SavedWindow>, D::Error> {
    let Value::Array(raw) = Value::deserialize(d)? else { return Ok(Vec::new()) };
    Ok(raw.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

fn default_env() -> String {
    DEFAULT_ENV.into()
}

/// The Electron app's default sidebar width.
fn default_sidebar_width() -> f32 {
    200.
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

impl Default for NativeSettings {
    fn default() -> Self {
        Self {
            active_environment: default_env(),
            sidebar_width: default_sidebar_width(),
            sidebar_collapsed: false,
            ui_zoom_level: 0.,
            enabled_plugins: Vec::new(),
            open_windows: Vec::new(),
            remote: RemoteSettings::default(),
            windows_terminal_shell: WindowsTerminalShell::default(),
            windows_wsl_distro: None,
            auto_check_updates: true,
            skipped_update_version: None,
            update_channel: None,
        }
    }
}

#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
}

/// `~/Library/Application Support/<name>` on macOS, `%APPDATA%\<name>` on Windows.
pub fn app_support_dir(name: &str) -> PathBuf {
    crate::platform::app_support_dir(name)
}

/// Single ordered background writer for routine persistence so `write_atomic`
/// (`fsync`) never stalls the GPUI main thread.
enum IoMsg {
    Run(Box<dyn FnOnce() + Send>),
    Flush(mpsc::SyncSender<()>),
}

static IO_TX: LazyLock<mpsc::Sender<IoMsg>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<IoMsg>();
    let _ = std::thread::Builder::new().name("store-writer".into()).spawn(move || {
        while let Ok(msg) = rx.recv() {
            match msg {
                IoMsg::Run(job) => job(),
                IoMsg::Flush(done) => {
                    let _ = done.send(());
                }
            }
        }
    });
    tx
});

/// Run a disk write on the ordered background writer thread (FIFO).
pub fn enqueue_io(job: impl FnOnce() + Send + 'static) {
    let _ = IO_TX.send(IoMsg::Run(Box::new(job)));
}

/// Wait until all previously enqueued background writes have completed on disk.
pub fn flush_pending_io() {
    let (tx, rx) = mpsc::sync_channel(1);
    if IO_TX.send(IoMsg::Flush(tx)).is_ok() {
        let _ = rx.recv();
    }
}

/// Write via a temp file + rename, so a crash mid-write never leaves half a file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).with_context(|| format!("rename into {}", path.display()))?;
    Ok(())
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
        Ok(Self { dir })
    }

    fn state_path(&self, env: &str) -> PathBuf {
        self.dir.join(format!("{STATE_PREFIX}{}.json", sanitize(env)))
    }

    fn env_ids(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut ids: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| n.strip_prefix(STATE_PREFIX)?.strip_suffix(".json").map(str::to_owned))
            .collect();
        ids.sort();
        ids
    }

    /// The data directory (shared with the Electron app).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn app_settings_path(&self) -> PathBuf {
        self.dir.join(APP_SETTINGS_FILE)
    }

    /// The Electron app's `app-settings.json` (shared: both apps read and write it).
    pub fn app_settings(&self) -> Map<String, Value> {
        (*crate::app_settings::read_cached(&self.app_settings_path())).clone()
    }

    /// Change some keys of `app-settings.json`, keeping every other one as it
    /// is: the file is re-read right before the write, so whatever the Electron
    /// app saved meanwhile stays. `null` removes a key (the Electron app's
    /// `undefined`, e.g. a shortcut reset to its default).
    pub fn patch_app_settings(&self, patch: &[(&str, Value)]) -> Result<()> {
        let mut all = self.app_settings();
        for (k, v) in patch {
            if v.is_null() {
                all.remove(*k);
            } else {
                all.insert((*k).to_owned(), v.clone());
            }
        }
        write_atomic(&self.app_settings_path(), &serde_json::to_vec_pretty(&all)?)
    }

    /// Workspaces closed in `env`, newest first (the "+ workspace → Open Recent" menu).
    pub fn recent_workspaces(&self, env: &str) -> Vec<super::workspace::Workspace> {
        fs::read(self.recent_path(env)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Remember a closed workspace (newest first, at most 30, one entry per id).
    pub fn add_recent_workspace(&self, env: &str, ws: &super::workspace::Workspace) -> Result<()> {
        let mut list = self.recent_workspaces(env);
        list.retain(|w| w.id != ws.id);
        list.insert(0, ws.clone());
        list.truncate(MAX_RECENT_WORKSPACES);
        write_atomic(&self.recent_path(env), &serde_json::to_vec_pretty(&list)?)
    }

    fn recent_path(&self, env: &str) -> PathBuf {
        self.dir.join(format!("recent-workspaces-{}.json", sanitize(env)))
    }

    fn names(&self) -> BTreeMap<String, String> {
        fs::read(self.dir.join(NAMES_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice::<BTreeMap<String, Value>>(&b).ok())
            .map(|m| m.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_owned()))).collect())
            .unwrap_or_default()
    }

    fn write_names(&self, names: &BTreeMap<String, String>) -> Result<()> {
        write_atomic(&self.dir.join(NAMES_FILE), &serde_json::to_vec_pretty(names)?)
    }

    /// All environments, the default one first; it always exists.
    pub fn list_envs(&self) -> Vec<EnvSummary> {
        let names = self.names();
        let mut ids = self.env_ids();
        if !ids.iter().any(|i| i == DEFAULT_ENV) {
            ids.insert(0, DEFAULT_ENV.into());
        }
        ids.sort_by_key(|i| (i != DEFAULT_ENV, names.get(i).cloned().unwrap_or_else(|| i.clone()).to_lowercase()));
        ids.into_iter()
            .map(|id| {
                let fallback = if id == DEFAULT_ENV { "Default Environment".to_owned() } else { id.clone() };
                EnvSummary { name: names.get(&id).cloned().unwrap_or(fallback), id }
            })
            .collect()
    }

    pub fn load(&self, env: &str) -> Result<WorkspaceState> {
        let path = self.state_path(env);
        if !path.exists() {
            return Ok(WorkspaceState::default());
        }
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let mut state: WorkspaceState =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        state.normalize();
        Ok(state)
    }

    pub fn save(&self, env: &str, state: &WorkspaceState) -> Result<()> {
        let mut state = state.clone();
        state.extra.insert("version".into(), STATE_VERSION.into());
        state.extra.insert("savedAt".into(), now_ms().into());
        write_atomic(&self.state_path(env), &serde_json::to_vec_pretty(&state)?)
    }

    /// A new, empty environment; returns its id.
    pub fn create_env(&self, name: &str) -> Result<String> {
        let id = super::workspace::new_id("env");
        self.save(&id, &WorkspaceState::default())?;
        self.rename_env(&id, name)?;
        Ok(id)
    }

    pub fn rename_env(&self, env: &str, name: &str) -> Result<()> {
        let mut names = self.names();
        names.insert(env.to_owned(), name.trim().to_owned());
        self.write_names(&names)
    }

    pub fn delete_env(&self, env: &str) -> Result<()> {
        anyhow::ensure!(env != DEFAULT_ENV, "the default environment can't be deleted");
        let path = self.state_path(env);
        if path.exists() {
            fs::remove_file(path)?;
        }
        let mut names = self.names();
        if names.remove(env).is_some() {
            self.write_names(&names)?;
        }
        Ok(())
    }

    pub fn settings(&self) -> NativeSettings {
        fs::read(self.dir.join(SETTINGS_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save_settings(&self, s: &NativeSettings) -> Result<()> {
        write_atomic(&self.dir.join(SETTINGS_FILE), &serde_json::to_vec_pretty(s)?)
    }

    /// Persist the UI zoom level alone: read-modify-write, so the other fields
    /// another window saved stay as they are.
    pub fn save_ui_zoom_level(&self, level: f32) -> Result<()> {
        let mut s = self.settings();
        s.ui_zoom_level = level;
        self.save_settings(&s)
    }

    /// Persist the enabled plugin ids alone (read-modify-write, like the zoom level).
    pub fn save_enabled_plugins(&self, ids: &[String]) -> Result<()> {
        let mut s = self.settings();
        s.enabled_plugins = ids.to_vec();
        self.save_settings(&s)
    }

    /// Persist the Windows default terminal shell and optional WSL distro (read-modify-write).
    pub fn save_windows_terminal_shell(&self, shell: WindowsTerminalShell, distro: Option<String>) -> Result<()> {
        let mut s = self.settings();
        s.windows_terminal_shell = shell;
        s.windows_wsl_distro = distro.filter(|d| !d.trim().is_empty());
        self.save_settings(&s)
    }

    /// Persist SplitGrid Remote's settings alone (read-modify-write, like the zoom level): `edit` changes them.
    pub fn update_remote(&self, edit: impl FnOnce(&mut RemoteSettings)) -> Result<RemoteSettings> {
        let mut s = self.settings();
        edit(&mut s.remote);
        s.remote.envs.retain(|_, e| *e != RemoteEnv::default());
        self.save_settings(&s)?;
        Ok(s.remote)
    }

    /// This Mac's remote device id, made (and saved) on first use.
    pub fn remote_device_id(&self) -> String {
        let id = self.settings().remote.device_id;
        if !id.is_empty() {
            return id;
        }
        let fresh = random_uuid();
        match self.update_remote(|r| r.device_id = fresh.clone()) {
            Ok(r) => r.device_id,
            Err(e) => {
                log::error!("saving the remote device id: {e:#}");
                fresh
            }
        }
    }

    /// Persist the open windows alone (read-modify-write: two windows never undo each other's other fields).
    pub fn save_open_windows(&self, windows: &[SavedWindow]) -> Result<()> {
        let mut s = self.settings();
        if s.open_windows == windows {
            return Ok(());
        }
        s.open_windows = windows.to_vec();
        self.save_settings(&s)
    }

    /// Persist auto-update preferences alone (read-modify-write).
    pub fn update_auto_updates(&self, edit: impl FnOnce(&mut bool, &mut Option<String>, &mut Option<UpdateChannel>)) -> Result<()> {
        let mut s = self.settings();
        edit(&mut s.auto_check_updates, &mut s.skipped_update_version, &mut s.update_channel);
        self.save_settings(&s)
    }
}

/// A random (version 4) UUID.
pub fn random_uuid() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Environment ids become file names: keep them to safe characters, like SplitGrid does.
fn sanitize(id: &str) -> String {
    let safe: String = id.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect();
    if safe.is_empty() { DEFAULT_ENV.into() } else { safe }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::workspace::Workspace;

    #[test]
    fn round_trip_and_environments() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("native")).unwrap();
        assert_eq!(store.list_envs(), [EnvSummary { id: "default".into(), name: "Default Environment".into() }]);

        let mut state = WorkspaceState::default();
        state.workspaces.push(Workspace::new("One", None));
        state.normalize();
        store.save(DEFAULT_ENV, &state).unwrap();
        let loaded = store.load(DEFAULT_ENV).unwrap();
        assert_eq!(loaded.workspaces[0].name, "One");
        assert_eq!(loaded.active_workspace_id, state.active_workspace_id);

        let id = store.create_env("Work").unwrap();
        let envs = store.list_envs();
        assert_eq!(envs.len(), 2);
        assert_eq!(envs[0].id, "default", "default stays first");
        assert_eq!(envs[1], EnvSummary { id: id.clone(), name: "Work".into() });

        store.rename_env(&id, "  Clients ").unwrap();
        assert_eq!(store.list_envs()[1].name, "Clients");
        assert!(store.delete_env(DEFAULT_ENV).is_err());
        store.delete_env(&id).unwrap();
        assert_eq!(store.list_envs().len(), 1);
    }

    #[test]
    fn app_settings_patches_keep_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        fs::write(dir.path().join(APP_SETTINGS_FILE), r#"{"defaultSoundId":"bell","muteAll":true}"#).unwrap();
        store.patch_app_settings(&[("muteAll", false.into()), ("agentIntegrations", true.into())]).unwrap();
        let all = store.app_settings();
        assert_eq!(all["defaultSoundId"], "bell");
        assert_eq!(all["muteAll"], false);
        assert_eq!(all["agentIntegrations"], true);
    }

    #[test]
    fn app_settings_round_trip_unknown_keys_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let original = r#"{"zeta":{"nested":[1,2,{"x":null}]},"fastChat":{"apiKey":"k","models":["a"]},"defaultVolume":0.35,"focusModeHotkey":{"key":"p","meta":true},"alpha":"keep"}"#;
        fs::write(store.app_settings_path(), original).unwrap();
        store.patch_app_settings(&[("defaultVolume", 0.8.into()), ("focusModeHotkey", Value::Null), ("muteAll", true.into())]).unwrap();
        let raw: Value = serde_json::from_slice(&fs::read(store.app_settings_path()).unwrap()).unwrap();
        let keys: Vec<&String> = raw.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["zeta", "fastChat", "defaultVolume", "alpha", "muteAll"], "order kept, reset key gone, new key last");
        assert_eq!(raw["zeta"], serde_json::json!({"nested":[1,2,{"x":null}]}));
        assert_eq!(raw["fastChat"]["apiKey"], "k");
        assert_eq!(raw["defaultVolume"], 0.8);
        assert_eq!(raw["alpha"], "keep");
        // A missing file is created with just the patch.
        fs::remove_file(store.app_settings_path()).unwrap();
        store.patch_app_settings(&[("muteAll", false.into())]).unwrap();
        assert_eq!(store.app_settings().len(), 1);
    }

    #[test]
    fn recent_workspaces_newest_first_and_deduplicated() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let a = super::super::workspace::Workspace::new("a", Some("/p/a".into()));
        let b = super::super::workspace::Workspace::new("b", None);
        store.add_recent_workspace("env-x", &a).unwrap();
        store.add_recent_workspace("env-x", &b).unwrap();
        store.add_recent_workspace("env-x", &a).unwrap();
        let names: Vec<String> = store.recent_workspaces("env-x").into_iter().map(|w| w.name).collect();
        assert_eq!(names, ["a", "b"]);
        assert!(store.recent_workspaces("default").is_empty(), "per environment");
        assert!(dir.path().join("recent-workspaces-env-x.json").exists(), "the Electron app's file name");
    }

    #[test]
    fn settings_default_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        assert_eq!(store.settings(), NativeSettings::default());
        let s = NativeSettings { active_environment: "env-x".into(), sidebar_width: 300., sidebar_collapsed: true, ..NativeSettings::default() };
        store.save_settings(&s).unwrap();
        assert_eq!(store.settings(), s);
    }

    #[test]
    fn ui_zoom_level_persists_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        // Older files have no zoom: 100%.
        fs::write(dir.path().join(SETTINGS_FILE), br#"{"activeEnvironment":"env-x","sidebarWidth":250}"#).unwrap();
        assert_eq!(store.settings().ui_zoom_level, 0.);
        store.save_ui_zoom_level(1.5).unwrap();
        let s = store.settings();
        assert_eq!(s.ui_zoom_level, 1.5);
        assert_eq!((s.active_environment.as_str(), s.sidebar_width), ("env-x", 250.), "the rest untouched");
    }

    #[test]
    fn remote_settings_persist_per_env_and_keep_the_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.save_enabled_plugins(&["forma".into()]).unwrap();
        assert_eq!(store.settings().remote.env("env-a"), RemoteEnv::default(), "off by default");
        store.update_remote(|r| {
            r.relay_url = "wss://relay.example".into();
            r.envs.insert("env-a".into(), RemoteEnv { stream: true, control: false, files: false });
            r.envs.insert("env-b".into(), RemoteEnv::default());
        })
        .unwrap();
        let s = store.settings();
        assert_eq!(s.enabled_plugins, ["forma"]);
        assert_eq!(s.remote.relay_url, "wss://relay.example");
        assert_eq!(s.remote.env("env-a"), RemoteEnv { stream: true, control: false, files: false });
        assert!(!s.remote.envs.contains_key("env-b"), "an all-off env is not kept");
        let id = store.remote_device_id();
        assert_eq!((id.len(), id.as_bytes()[14]), (36, b'4'));
        assert_eq!(store.remote_device_id(), id, "made once");
        let raw = fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(raw.contains("\"relayUrl\"") && raw.contains("\"deviceId\""), "{raw}");
    }

    #[test]
    fn remote_launchers_tell_never_set_from_none() {
        let old: RemoteSettings = serde_json::from_str(r#"{ "relayUrl": "wss://r", "envs": { "e": { "stream": true } } }"#).unwrap();
        assert_eq!(old.launchers, None, "an older file: never set");
        assert!(!serde_json::to_string(&old).unwrap().contains("launchers"));
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        store.update_remote(|r| r.launchers = Some(Vec::new())).unwrap();
        assert_eq!(store.settings().remote.launchers, Some(Vec::new()), "set to none is kept");
        store.update_remote(|r| r.launchers = Some(vec!["ccc".into()])).unwrap();
        assert_eq!(store.settings().remote.launchers.as_deref(), Some(&["ccc".to_owned()][..]));
        let raw = fs::read_to_string(dir.path().join(SETTINGS_FILE)).unwrap();
        assert!(raw.contains("\"launchers\""), "{raw}");
    }

    #[test]
    fn enabled_plugins_persist_alone_in_the_lite_only_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        fs::write(dir.path().join(SETTINGS_FILE), br#"{"activeEnvironment":"env-x","sidebarWidth":250}"#).unwrap();
        assert!(store.settings().enabled_plugins.is_empty(), "off until enabled");
        store.save_enabled_plugins(&["forma".into()]).unwrap();
        let s = store.settings();
        assert_eq!(s.enabled_plugins, ["forma"]);
        assert_eq!((s.active_environment.as_str(), s.sidebar_width), ("env-x", 250.), "the rest untouched");
        assert!(!store.app_settings_path().exists(), "not in the shared app-settings.json");
    }

    fn window(env: &str, mode: WindowMode) -> SavedWindow {
        SavedWindow { env: env.into(), bounds: SavedBounds { x: 10., y: 40., w: 1200., h: 800. }, mode, display: Some("D-1".into()) }
    }

    #[test]
    fn open_windows_persist_alone_and_older_files_load() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        fs::write(dir.path().join(SETTINGS_FILE), br#"{"activeEnvironment":"env-x","sidebarWidth":250,"enabledPlugins":["forma"]}"#).unwrap();
        assert!(store.settings().open_windows.is_empty(), "a file without the key loads as before");
        let list = vec![window("env-x", WindowMode::Fullscreen), window("default", WindowMode::Windowed)];
        store.save_open_windows(&list).unwrap();
        let s = store.settings();
        assert_eq!(s.open_windows, list);
        assert_eq!((s.active_environment.as_str(), s.sidebar_width, s.enabled_plugins.as_slice()), ("env-x", 250., &["forma".to_owned()][..]));
        let raw: Value = serde_json::from_slice(&fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(
            raw["openWindows"][0],
            serde_json::json!({"env": "env-x", "bounds": {"x": 10.0, "y": 40.0, "w": 1200.0, "h": 800.0}, "mode": "fullscreen", "display": "D-1"})
        );
        // An empty list leaves no key behind.
        store.save_open_windows(&[]).unwrap();
        assert!(!String::from_utf8(fs::read(dir.path().join(SETTINGS_FILE)).unwrap()).unwrap().contains("openWindows"));
    }

    #[test]
    fn a_bad_window_entry_is_dropped_not_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().to_path_buf()).unwrap();
        let ok = r#"{"env":"a","bounds":{"x":0,"y":0,"w":900,"h":600}}"#;
        let file = format!(
            r#"{{"activeEnvironment":"env-x","sidebarWidth":250,"openWindows":[{ok},{{"env":"b","bounds":null}},{{"env":"c","bounds":{{"x":0,"y":0,"w":9,"h":9}},"mode":"minimized"}},7]}}"#
        );
        fs::write(dir.path().join(SETTINGS_FILE), file).unwrap();
        let s = store.settings();
        assert_eq!(s.active_environment, "env-x", "the rest of the file still loads");
        assert_eq!(s.open_windows.len(), 1);
        assert_eq!((s.open_windows[0].env.as_str(), s.open_windows[0].mode, s.open_windows[0].display.as_deref()), ("a", WindowMode::Windowed, None));
        // Not a list at all: no windows, the rest still loads.
        fs::write(dir.path().join(SETTINGS_FILE), br#"{"activeEnvironment":"env-y","openWindows":"x"}"#).unwrap();
        let s = store.settings();
        assert_eq!((s.active_environment.as_str(), s.open_windows.len()), ("env-y", 0));
    }
}

#[cfg(test)]
mod real_data {
    //! Parses the Electron app's real state files, read-only.
    //! `cargo test -- --ignored real_splitgrid_state`
    use super::*;

    #[test]
    #[ignore]
    fn real_splitgrid_state_parses() {
        let src = app_support_dir("SplitGrid");
        for entry in fs::read_dir(&src).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with(STATE_PREFIX) && name.ends_with(".json")) || name == "workspaces-state.json" {
                continue;
            }
            let raw: Value = serde_json::from_slice(&fs::read(entry.path()).unwrap()).unwrap();
            let mut state: WorkspaceState = serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
            let before: usize = state.workspaces.iter().map(|w| w.containers.len()).sum();
            state.normalize();
            let after: usize = state.workspaces.iter().map(|w| w.containers.len()).sum();
            // Unknown fields must survive a round trip.
            let back = serde_json::to_value(&state).unwrap();
            for key in raw.as_object().unwrap().keys() {
                assert!(back.get(key).is_some(), "{name}: lost top-level key {key}");
            }
            println!("{name}: {} workspaces, containers {before} -> {after} after normalize", state.workspaces.len());
        }
    }
}
