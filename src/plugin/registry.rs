//! Which plugins are installed (`<data>/plugins/<id>/`), which folders there are broken and why, and which plugins
//! the user switched on. Plugins are off until switched on; the enabled ids live in the Lite-only
//! `native-settings.json` (Store::save_enabled_plugins), never in the shared `app-settings.json`.
//!
//! Discovery reads the disk, so it runs only when asked: at startup, when Settings opens, when a type picker
//! appears, and on Settings → Plugins → Reload. Never per frame.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sg_plugin::host::{Invalid, Manifest, discover};

/// Where a plugin pane's plugin stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Availability<'a> {
    /// Installed, valid and switched on: the pane may run it.
    Enabled(&'a Manifest),
    /// Installed and valid, but switched off.
    Disabled(&'a Manifest),
    /// No valid plugin with that id in the plugins folder.
    NotInstalled,
}

#[derive(Debug)]
pub struct Registry {
    dir: PathBuf,
    plugins: Vec<Manifest>,
    invalid: Vec<Invalid>,
    enabled: BTreeSet<String>,
    /// Bumped whenever anything above changes, so panes and pickers can tell cheaply that they must look again.
    generation: u64,
}

impl Registry {
    /// A registry over `plugins_dir` with these ids switched on. Nothing is read from disk until
    /// [`Registry::rediscover`].
    pub fn new(plugins_dir: PathBuf, enabled: impl IntoIterator<Item = String>) -> Self {
        Self { dir: plugins_dir, plugins: Vec::new(), invalid: Vec::new(), enabled: enabled.into_iter().collect(), generation: 0 }
    }

    /// The plugins folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Scan a plugins folder on any thread without touching the registry.
    pub fn scan_dir(dir: &Path) -> (Vec<Manifest>, Vec<Invalid>) {
        let (mut plugins, mut invalid) = (Vec::new(), Vec::new());
        for entry in discover(dir) {
            match entry {
                Ok(m) => plugins.push(m),
                Err(e) => invalid.push(e),
            }
        }
        (plugins, invalid)
    }

    /// Apply a completed [`Self::scan_dir`] result. True when what the registry holds changed.
    pub fn apply_discovered(&mut self, plugins: Vec<Manifest>, invalid: Vec<Invalid>) -> bool {
        if plugins == self.plugins && invalid == self.invalid {
            return false;
        }
        self.plugins = plugins;
        self.invalid = invalid;
        self.generation += 1;
        true
    }

    /// Read the plugins folder again. True when what it holds changed.
    pub fn rediscover(&mut self) -> bool {
        let (plugins, invalid) = Self::scan_dir(&self.dir);
        self.apply_discovered(plugins, invalid)
    }

    /// Valid plugins, sorted by folder name.
    pub fn plugins(&self) -> &[Manifest] {
        &self.plugins
    }

    /// Plugin folders that failed validation, with the reason.
    pub fn invalid(&self) -> &[Invalid] {
        &self.invalid
    }

    pub fn get(&self, id: &str) -> Option<&Manifest> {
        self.plugins.iter().find(|m| m.id == id)
    }

    /// Whether `id` is switched on (installed or not).
    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.contains(id)
    }

    /// Installed, valid and switched on, in folder order: what the type picker offers.
    pub fn enabled_plugins(&self) -> impl Iterator<Item = &Manifest> {
        self.plugins.iter().filter(|m| self.enabled.contains(&m.id))
    }

    /// Switch a plugin on or off. True when that changed something. An id that isn't installed may be switched
    /// on too: it stays on for when it is installed.
    pub fn set_enabled(&mut self, id: &str, on: bool) -> bool {
        let changed = if on { self.enabled.insert(id.to_owned()) } else { self.enabled.remove(id) };
        if changed {
            self.generation += 1;
        }
        changed
    }

    /// The switched-on ids, sorted, for saving.
    pub fn enabled_ids(&self) -> Vec<String> {
        self.enabled.iter().cloned().collect()
    }

    pub fn availability(&self, id: &str) -> Availability<'_> {
        match self.get(id) {
            Some(m) if self.is_enabled(id) => Availability::Enabled(m),
            Some(m) => Availability::Disabled(m),
            None => Availability::NotInstalled,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::{Availability, Registry};

    /// A plugin folder with a manifest and a dummy executable (never run).
    fn install(root: &std::path::Path, id: &str, name: &str) {
        let dir = root.join(id);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let exe = dir.join("bin/run");
        fs::write(&exe, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let manifest = serde_json::json!({
            "id": id, "name": name, "version": "0.1.0", "protocol": sg_plugin::PROTOCOL,
            "glyph": "◆", "color": "#e0a040", "exec": "bin/run",
        });
        fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn discovers_valid_and_invalid_folders_only_when_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("plugins");
        install(&root, "forma", "Forma");
        install(&root, "alpha", "Alpha");
        // A folder whose name isn't its id, and one without a manifest.
        install(&root, "beta", "Beta");
        fs::rename(root.join("beta"), root.join("wrong")).unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();

        let mut reg = Registry::new(root.clone(), Vec::new());
        assert!(reg.plugins().is_empty(), "nothing read before rediscover");
        assert!(reg.rediscover());
        let ids: Vec<&str> = reg.plugins().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["alpha", "forma"]);
        let bad: Vec<String> = reg.invalid().iter().map(|i| i.to_string()).collect();
        assert_eq!(bad.len(), 2);
        assert!(bad.iter().any(|b| b.starts_with("empty:") && b.contains("plugin.json")), "{bad:?}");
        assert!(bad.iter().any(|b| b.starts_with("wrong:") && b.contains("\"beta\"")), "{bad:?}");

        let g = reg.generation();
        assert!(!reg.rediscover(), "same folder, no change");
        assert_eq!(reg.generation(), g);
        fs::remove_dir_all(root.join("alpha")).unwrap();
        assert!(reg.rediscover());
        assert!(reg.generation() > g);
        assert!(reg.get("alpha").is_none());
    }

    #[test]
    fn plugins_are_off_until_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        install(tmp.path(), "forma", "Forma");
        let mut reg = Registry::new(tmp.path().to_path_buf(), Vec::new());
        reg.rediscover();
        assert!(matches!(reg.availability("forma"), Availability::Disabled(m) if m.name == "Forma"));
        assert_eq!(reg.enabled_plugins().count(), 0);

        let g = reg.generation();
        assert!(reg.set_enabled("forma", true));
        assert!(!reg.set_enabled("forma", true), "already on");
        assert!(reg.generation() > g);
        assert!(matches!(reg.availability("forma"), Availability::Enabled(_)));
        assert_eq!(reg.enabled_plugins().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["forma"]);
        assert_eq!(reg.availability("ghost"), Availability::NotInstalled);

        assert!(reg.set_enabled("forma", false));
        assert!(matches!(reg.availability("forma"), Availability::Disabled(_)));
    }

    #[test]
    fn an_enabled_id_that_isnt_installed_stays_enabled() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::new(tmp.path().join("plugins"), ["later".to_owned()]);
        reg.rediscover();
        assert_eq!(reg.availability("later"), Availability::NotInstalled);
        assert_eq!(reg.enabled_ids(), ["later"]);
        install(&tmp.path().join("plugins"), "later", "Later");
        assert!(reg.rediscover());
        assert!(matches!(reg.availability("later"), Availability::Enabled(_)));
    }

    #[test]
    fn a_missing_plugins_folder_is_just_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::new(tmp.path().join("nope"), Vec::new());
        assert!(!reg.rediscover());
        assert!(reg.plugins().is_empty() && reg.invalid().is_empty());
        assert!(!tmp.path().join("nope").exists(), "discovery never creates the folder");
    }
}
