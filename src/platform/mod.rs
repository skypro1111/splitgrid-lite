//! Strict OS-abstraction boundary for SplitGrid Lite.
//!
//! All macOS (AppKit / Foundation / UNUserNotificationCenter / QuickLook / POSIX)
//! and Windows (Win32 / ConPTY / Named Pipes / Toast / ShellExecute) code lives
//! inside `macos.rs` and `windows.rs` so desktop features are written once.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

use std::path::PathBuf;

/// Platform-appropriate fallback device name when `hostname()` is empty.
pub fn default_device_name() -> &'static str {
    if cfg!(target_os = "windows") { "Windows" } else { "Mac" }
}

/// Platform helper script filename (e.g. `splitgrid-terminal.sh` on macOS,
/// `splitgrid-terminal.cmd` on Windows).
pub fn helper_script_name(stem: &str) -> String {
    if cfg!(target_os = "windows") { format!("{stem}.cmd") } else { format!("{stem}.sh") }
}

/// Where bundled agent helper scripts live (`resources/helpers` on macOS,
/// `resources/helpers/windows` on Windows).
pub fn helpers_dir() -> PathBuf {
    let probe = helper_script_name("splitgrid-terminal");
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        // macOS app bundle: Contents/MacOS/<bin> -> Contents/Resources/helpers
        if let Some(mac_dir) = exe_dir.parent().map(|p| p.join("Resources/helpers"))
            && mac_dir.join(&probe).is_file()
        {
            return mac_dir;
        }
        // Windows portable / installed layout: <app>\resources\helpers\windows
        let win_dir = exe_dir.join("resources").join("helpers").join("windows");
        if win_dir.join(&probe).is_file() {
            return win_dir;
        }
    }
    let repo = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/helpers"));
    if cfg!(target_os = "windows") { repo.join("windows") } else { repo }
}

/// Where bundled notification sounds live.
pub fn sounds_dir() -> PathBuf {
    let probe = "notification-new-1.mp3";
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        if let Some(mac_dir) = exe_dir.parent().map(|p| p.join("Resources/sounds"))
            && mac_dir.join(probe).is_file()
        {
            return mac_dir;
        }
        let win_dir = exe_dir.join("resources").join("sounds");
        if win_dir.join(probe).is_file() {
            return win_dir;
        }
    }
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/sounds"))
}

/// Where bundled skills live.
pub fn skills_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        if let Some(mac_dir) = exe_dir.parent().map(|p| p.join("Resources/skills"))
            && mac_dir.join("sg-browser/SKILL.md").is_file()
        {
            return mac_dir;
        }
        let win_dir = exe_dir.join("resources").join("skills");
        if win_dir.join("sg-browser/SKILL.md").is_file() {
            return win_dir;
        }
    }
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/skills"))
}
