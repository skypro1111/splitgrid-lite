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
use sg_plugin::host::Manifest;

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
}

impl Global for Plugins {}

/// Set up the registry once per app (the first window does it) and read the plugins folder.
pub fn init(store: &crate::model::store::Store, cx: &mut App) {
    if cx.has_global::<Plugins>() {
        return;
    }
    let mut registry = Registry::new(plugins_dir(store.dir()), store.settings().enabled_plugins);
    registry.rediscover();
    cx.set_global(Plugins { registry, store: store.clone() });
}

/// The registry, if [`init`] has run.
pub fn registry(cx: &App) -> Option<&Registry> {
    cx.try_global::<Plugins>().map(|p| &p.registry)
}

/// The generation of the registry (0 before [`init`]): changes whenever a plugin or a switch does.
pub fn generation(cx: &App) -> u64 {
    registry(cx).map_or(0, Registry::generation)
}

/// Read the plugins folder again; redraws every window when something changed.
pub fn rediscover(cx: &mut App) {
    if !cx.has_global::<Plugins>() {
        return;
    }
    if cx.global_mut::<Plugins>().registry.rediscover() {
        cx.refresh_windows();
    }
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
    cx.refresh_windows();
}

/// For the agent bridge: the plugins that can be opened now (installed, valid, switched on), in folder order.
#[allow(dead_code)] // The bridge (next step) is its first caller.
pub fn enabled_plugins(cx: &App) -> Vec<Manifest> {
    registry(cx).map(|r| r.enabled_plugins().cloned().collect()).unwrap_or_default()
}

/// The data dir, once [`init`] has run.
pub(crate) fn data_dir(cx: &App) -> Option<PathBuf> {
    cx.try_global::<Plugins>().map(|p| p.store.dir().to_path_buf())
}
