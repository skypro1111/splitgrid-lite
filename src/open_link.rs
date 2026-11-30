//! ⌘-clicked links from a terminal (crate::terminal::links). A URL opens in
//! the browser. A file shows in Quick Look over the window (crate::quick_look),
//! the preview Finder gives on Space, which reads images, PDFs, text, video
//! and more and runs nothing. Folders, app bundles and executables are shown
//! in Finder instead, so a click never starts a program.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use gpui_kit::*;

use crate::app::AppView;
use crate::terminal::links::Target;

/// What a ⌘-click on a file does.
#[derive(Debug, PartialEq)]
enum FileAction {
    QuickLook,
    ShowInFinder,
    Missing,
}

fn file_action(path: &Path) -> FileAction {
    let Ok(meta) = std::fs::metadata(path) else { return FileAction::Missing };
    // Directories include bundles (.app, .framework); any exec bit marks a
    // program or script.
    if meta.is_dir() || meta.permissions().mode() & 0o111 != 0 {
        FileAction::ShowInFinder
    } else {
        FileAction::QuickLook
    }
}

/// The fallback when the in-app panel (crate::quick_look) is unavailable:
/// Quick Look from the system's `qlmanage`, in its own process. Waited for on
/// a thread, so it is reaped.
fn quick_look(path: &Path) {
    let child = Command::new("/usr/bin/qlmanage").arg("-p").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => log::warn!("quick look {}: {e}", path.display()),
    }
}

impl AppView {
    pub(crate) fn open_link(&mut self, target: Target, cx: &mut Context<Self>) {
        match target {
            Target::Url(url) => cx.open_url(&url),
            Target::File(path) => match file_action(&path) {
                // After this event is handled: the panel calls back into AppKit
                // as it opens, so nothing of ours should be mid-update.
                FileAction::QuickLook => cx
                    .spawn(async move |_, _| {
                        if !crate::quick_look::show(&path) {
                            quick_look(&path);
                        }
                    })
                    .detach(),
                FileAction::ShowInFinder => cx.reveal_path(&path),
                FileAction::Missing => log::warn!("link to a missing file: {}", path.display()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FileAction, file_action};
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn files_preview_and_programs_or_folders_only_show_in_finder() {
        let dir = tempfile::tempdir().unwrap();
        let shot = dir.path().join("shot.png");
        std::fs::write(&shot, b"not really a png").unwrap();
        let script = dir.path().join("run.command");
        std::fs::write(&script, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bundle = dir.path().join("Some.app");
        std::fs::create_dir(&bundle).unwrap();

        assert_eq!(file_action(&shot), FileAction::QuickLook);
        assert_eq!(file_action(&script), FileAction::ShowInFinder);
        assert_eq!(file_action(&bundle), FileAction::ShowInFinder);
        assert_eq!(file_action(dir.path()), FileAction::ShowInFinder);
        assert_eq!(file_action(&dir.path().join("gone.txt")), FileAction::Missing);
    }
}
