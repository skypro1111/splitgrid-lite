//! Plugin panes: a plugin is a folder `<data>/plugins/<id>/` with a `plugin.json` and an executable
//! (crates/sg-plugin). Lite runs it once per open pane, shows the frames it sends, and forwards size, mouse, keys,
//! focus and commands.
//!
//! - `registry`: what is installed, what is broken, what the user switched on (plugins are off until then);
//! - `pane`: [`pane::PluginPane`], the entity of one plugin pane, with the API the agent bridge drives;
//! - `input`, `phase`: the pure parts (event mapping, frame fit, PNG, the pane's lifecycle), unit-tested;
//! - `app`: AppView's side (making and dropping panes, enabling plugins, the pane header and placeholders).
//!
//! The registry is app-wide (a gpui global): every window sees the same plugins and the same switches.

pub(crate) mod app;
pub mod input;
pub mod pane;
pub mod phase;
pub mod registry;

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};

pub use registry::{Availability, Registry};

/// `<data>/plugins`: one folder per plugin.
pub fn plugins_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("plugins")
}

/// `<data>/plugin-data/<id>`: a plugin's own files, shared by its panes (created when a pane starts).
pub fn plugin_data_dir(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join("plugin-data").join(id)
}

/// The app-wide registry.
pub struct Plugins {
    pub registry: Registry,
    /// The data dir, for saving the switches and the plugins' data folders.
    store: crate::model::store::Store,
    /// Background `scan_dir` coordination so render/settings never block on filesystem I/O.
    rediscovering: bool,
    rescan_pending: bool,
    sync_after_scan: bool,
}

impl Global for Plugins {}

/// Set up the registry once per app (the first window does it) and read the plugins folder.
pub fn init(store: &crate::model::store::Store, cx: &mut App) {
    if cx.has_global::<Plugins>() {
        return;
    }
    let mut registry = Registry::new(plugins_dir(store.dir()), store.settings().enabled_plugins);
    registry.rediscover();
    cx.set_global(Plugins {
        registry,
        store: store.clone(),
        rediscovering: false,
        rescan_pending: false,
        sync_after_scan: false,
    });
}

/// The registry, if [`init`] has run.
pub fn registry(cx: &App) -> Option<&Registry> {
    cx.try_global::<Plugins>().map(|p| &p.registry)
}

/// The generation of the registry (0 before [`init`]): changes whenever a plugin or a switch does.
pub fn generation(cx: &App) -> u64 {
    registry(cx).map_or(0, Registry::generation)
}

/// Read the plugins folder again off the UI thread; redraws every window (and syncs the plugins' agent skills)
/// when something changed.
pub fn rediscover(cx: &mut App) {
    rediscover_inner(cx, false);
}

/// Settings → Plugins → Reload: read the plugins folder again off the UI thread, and sync the skills even when no
/// manifest changed (a plugin's SKILL.md may have).
pub fn reload(cx: &mut App) {
    rediscover_inner(cx, true);
}

fn rediscover_inner(cx: &mut App, force_sync_skills: bool) {
    if !cx.has_global::<Plugins>() {
        return;
    }
    let dir = {
        let plugins = cx.global_mut::<Plugins>();
        plugins.sync_after_scan |= force_sync_skills;
        if plugins.rediscovering {
            plugins.rescan_pending = true;
            return;
        }
        plugins.rediscovering = true;
        plugins.rescan_pending = false;
        plugins.registry.dir().to_path_buf()
    };
    cx.spawn(async move |cx| {
        let (valid, invalid) = cx.background_executor().spawn(async move { Registry::scan_dir(&dir) }).await;
        let _ = cx.update(|cx| {
            if !cx.has_global::<Plugins>() {
                return;
            }
            let (changed, want_sync, rescan) = {
                let plugins = cx.global_mut::<Plugins>();
                plugins.rediscovering = false;
                let changed = plugins.registry.apply_discovered(valid, invalid);
                let want_sync = std::mem::take(&mut plugins.sync_after_scan);
                let rescan = std::mem::take(&mut plugins.rescan_pending);
                (changed, want_sync, rescan)
            };
            if changed || want_sync {
                sync_skills(cx);
            }
            if changed {
                cx.refresh_windows();
            }
            if rescan {
                rediscover_inner(cx, false);
            }
        });
    })
    .detach();
}

/// Install the enabled plugins' agent skills and remove the others (agent::install), off the UI thread.
fn sync_skills(cx: &App) {
    let Some(dir) = data_dir(cx) else { return };
    std::thread::spawn(move || crate::agent::install::Installer::new(&dir).sync_plugin_skills());
}

/// Switch a plugin on or off, save the switches (Lite-only settings) and redraw every window, whose panes then
/// start or stop it.
pub fn set_enabled(id: &str, on: bool, cx: &mut App) {
    if !cx.has_global::<Plugins>() {
        return;
    }
    let plugins = cx.global_mut::<Plugins>();
    if !plugins.registry.set_enabled(id, on) {
        return;
    }
    if let Err(e) = plugins.store.save_enabled_plugins(&plugins.registry.enabled_ids()) {
        log::error!("saving the enabled plugins: {e:#}");
    }
    // After the save: the installer reads the switches from it.
    sync_skills(cx);
    cx.refresh_windows();
}

/// The data dir, once [`init`] has run.
pub(crate) fn data_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<Plugins>().map(|p| p.store.dir().to_path_buf())
}
