//! What the IDE pane (`crate::code`) shares with the rest of the app: the persisted `IdeState` (the Electron app's
//! IDEContainerState), file languages, the editor font, and ⌘S / ⌘/ / ⌘⇧D for the SFTP pane's remote editor
//! (gpui-component's editor). The old IDE pane that lived here is gone (`docs/ide-rewrite.md`).

pub mod comment;
mod duplicate;
pub mod files;

use std::path::Path;

use gpui_kit::component::input::EditorState;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

actions!(ide, [SaveFile, ToggleComment, Duplicate]);

/// The SFTP pane's remote editor (`sftp_pane.rs`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-s", SaveFile, Some("RemoteEditor")),
        KeyBinding::new("cmd-/", ToggleComment, Some("RemoteEditor")),
        // In the editor only (elsewhere ⌘⇧D splits the pane down).
        KeyBinding::new("cmd-shift-d", Duplicate, Some("RemoteEditor > Input")),
    ]);
}

/// ⌘⇧D in an editor: duplicate the selection, or the caret's line (undoable, one step).
pub fn duplicate(editor: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
    let edit = {
        let e = editor.read(cx);
        if !e.focus_handle(cx).is_focused(window) {
            return;
        }
        duplicate::duplicate(&e.value(), e.selected_range())
    };
    editor.update(cx, |e, cx| {
        e.set_selected_range(edit.range.clone(), cx);
        e.replace(edit.text, window, cx);
        e.set_selected_range(edit.selection, cx);
    });
}

/// ⌘/ in an editor: comment or uncomment the selected lines (undoable, one step).
pub fn toggle_comment(editor: &Entity<EditorState>, path: &Path, window: &mut Window, cx: &mut App) {
    let Some(syntax) = comment::syntax(files::language(path).0) else {
        return;
    };
    let (text, sel) = {
        let e = editor.read(cx);
        (e.value().to_string(), e.selected_range())
    };
    let edit = comment::toggle(&text, sel, syntax);
    editor.update(cx, |e, cx| {
        e.set_selected_range(edit.range.clone(), cx);
        e.replace(edit.text, window, cx);
        e.set_selected_range(edit.selection, cx);
    });
}

const SIDEBAR_DEFAULT: f32 = 240.;
pub const EDITOR_FONT: &str = "JetBrains Mono";

// ── Persisted state (IDEContainerState) ─────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabState {
    pub file_path: String,
    pub is_preview: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplorerState {
    #[serde(default)]
    pub expanded_items: Vec<String>,
    #[serde(default)]
    pub selected_items: Vec<String>,
    #[serde(default)]
    pub focused_item: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeState {
    #[serde(default)]
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active_tab_id: Option<String>,
    #[serde(default = "default_width")]
    pub sidebar_width: f32,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    #[serde(default = "default_font")]
    pub editor_font_size: f32,
    #[serde(default)]
    pub explorer: ExplorerState,
}

fn default_width() -> f32 {
    SIDEBAR_DEFAULT
}
fn default_font() -> f32 {
    13.
}

impl Default for IdeState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active_tab_id: None,
            sidebar_width: SIDEBAR_DEFAULT,
            sidebar_collapsed: false,
            editor_font_size: 13.,
            explorer: ExplorerState::default(),
        }
    }
}
