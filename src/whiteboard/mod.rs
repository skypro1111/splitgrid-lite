//! The whiteboard pane: gpui-whiteboard's `WhiteboardView` (an infinite
//! canvas with its own toolbar, undo and editing UI) over a board file
//! (doc.rs), which the user and agents (`sg-whiteboard`, agent/whiteboard_cmd.rs)
//! share.
//!
//! An agent's edit is made on a copy of the scene (ops.rs) and handed to the
//! view's `set_scene` (added in vendor/gpui-whiteboard) as one undo step, so
//! the user's ⌘Z history and selection survive it and ⌘Z or the bridge's
//! `undo` take back the last change, the user's or the agent's.
//!
//! Every hook defers its work: the view calls them while it is being updated,
//! sometimes from inside an `AppView` update (an agent's `undo`).

pub mod doc;
pub mod export;
pub mod ops;

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::*;
use gpui_whiteboard::{Scene, WhiteboardStyle, WhiteboardView};

use crate::app::AppView;
use crate::model::workspace::{ContainerContent, ContentType, new_id};
use crate::theme::*;

/// The key context around a board: there ⌘D (duplicate), ⌘B (bold) and
/// ⌘⇧[ / ⌘⇧] (to back / to front) are the board's, not the window's.
pub const KEY_CONTEXT: &str = "Whiteboard";
/// The viewport `fit` assumes for a board never shown yet.
const DEFAULT_VIEWPORT: (f32, f32) = (1200., 800.);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-d", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-b", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-[", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("cmd-shift-]", NoAction, Some(KEY_CONTEXT)),
    ]);
}

/// A new whiteboard container: an empty board of its own.
pub fn new_content() -> ContainerContent {
    let mut c = ContainerContent { kind: ContentType::Whiteboard, label: Some("Whiteboard".into()), ..ContainerContent::empty() };
    c.set_extra_str(doc::MARKER, Some(new_id("wb")));
    c
}

/// The board's colours, from the theme at each paint.
fn style() -> WhiteboardStyle {
    WhiteboardStyle {
        bg: c(bg_primary()),
        grid: c(border()),
        text: c(TEXT_MUTED),
        ink: c(TEXT_PRIMARY),
        panel: c(bg_surface()),
        panel_strong: c(bg_input()),
        accent: c(hexa(0x228df2, 0.35)),
        selection: c(ACCENT),
        swatches: [TEXT_PRIMARY, ACCENT_RED, ACCENT_AMBER, ACCENT_YELLOW, ACCENT_GREEN, ACCENT_BLUE, ACCENT_PURPLE, TEXT_MUTED].map(c).to_vec(),
    }
}

/// A live board: its view and its file.
pub(crate) struct Board {
    pub view: Entity<WhiteboardView>,
    pub dir: PathBuf,
    /// What is on disk, or will be at the next save.
    pub doc: doc::Doc,
    pub dirty: bool,
}

impl Board {
    /// The viewport in pixels, from where the view last painted (None before it has).
    pub fn viewport(&self, cx: &App) -> (f32, f32) {
        let v = self.view.read(cx);
        let cam = v.scene().camera;
        let [cx_, cy_] = v.viewport_center();
        let (w, h) = ((cx_ - cam.x) * 2. * cam.zoom, (cy_ - cam.y) * 2. * cam.zoom);
        if w >= 1. && h >= 1. { (w, h) } else { DEFAULT_VIEWPORT }
    }
}

impl AppView {
    /// Whiteboards of the active workspace that have no live view yet.
    pub(crate) fn ensure_whiteboards(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.state.active() else { return };
        let wanted: Vec<String> = ws
            .layout_tree
            .as_ref()
            .map(|t| t.leaf_ids())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !self.whiteboards.contains_key(id))
            .filter(|id| ws.container(id).is_some_and(|c| c.content.kind == ContentType::Whiteboard))
            .collect();
        for id in wanted {
            self.whiteboard(&id, cx);
        }
    }

    /// Container `id`'s board, its view made now if it has none (an agent drives a hidden workspace's board).
    pub(crate) fn whiteboard(&mut self, id: &str, cx: &mut Context<Self>) -> Option<&mut Board> {
        if !self.whiteboards.contains_key(id) {
            let c = self.state.workspaces.iter().find_map(|w| w.container(id)).filter(|c| c.content.kind == ContentType::Whiteboard)?;
            let board_id = c.content.extra_str(doc::MARKER)?;
            let dir = doc::board_dir(self.store.dir(), &board_id)?;
            let (doc, note) = doc::load(&dir);
            if let Some(note) = note {
                log::error!("whiteboard {id}: {note}");
            }
            let view = self.board_view(id, doc.scene.clone(), &doc, &dir, cx);
            self.whiteboards.insert(id.to_owned(), Board { view, dir, doc, dirty: false });
        }
        self.whiteboards.get_mut(id)
    }

    /// A view over `scene`, its hooks wired to container `id`.
    fn board_view(&self, id: &str, scene: Scene, doc: &doc::Doc, dir: &std::path::Path, cx: &mut Context<Self>) -> Entity<WhiteboardView> {
        let app = cx.weak_entity();
        let (pid, dir) = (id.to_owned(), dir.to_path_buf());
        let toolbar = doc.toolbar.map(|[x, y]| (x, y));
        let vertical = doc.toolbar_vertical;
        cx.new(|cx| {
            let mut v = WhiteboardView::new(scene, Rc::new(style), cx);
            let me = cx.entity().downgrade();
            v.set_toolbar_pos(toolbar, cx);
            v.set_toolbar_vertical(vertical, cx);
            let (a, p) = (app.clone(), pid.clone());
            v.set_on_change(Rc::new(move |json: String, _: &mut Window, cx: &mut App| {
                let (a, p) = (a.clone(), p.clone());
                cx.defer(move |cx| {
                    let _ = a.update(cx, |this, cx| this.whiteboard_changed(&p, &json, cx));
                });
            }));
            let (a, p) = (app.clone(), pid.clone());
            v.set_on_move_toolbar(Rc::new(move |pos, vertical, _: &mut Window, cx: &mut App| {
                let (a, p) = (a.clone(), p.clone());
                cx.defer(move |cx| {
                    let _ = a.update(cx, |this, cx| this.whiteboard_toolbar_moved(&p, pos, vertical, cx));
                });
            }));
            v.set_on_copy(Rc::new(|json: String, _: &mut Window, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(json))));
            v.set_on_paste(Rc::new(|_: &mut Window, cx: &mut App| cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| t.trim_start().starts_with('['))));
            let d = dir.clone();
            v.set_on_image(Rc::new(move |src: &str, _rotation, _: &mut Window, _: &mut App| doc::image_path(&d, src).map(ImageSource::from)));
            // The image tool: pick a file, place it where the board was clicked.
            let (a, p, d, m) = (app.clone(), pid.clone(), dir.clone(), me.clone());
            v.set_on_place_image(Rc::new(move |x, y, _: &mut Window, cx: &mut App| {
                let answer = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Place image".into()) });
                let (a, p, d, m) = (a.clone(), p.clone(), d.clone(), m.clone());
                cx.spawn(async move |cx| {
                    let Ok(Ok(Some(paths))) = answer.await else { return };
                    cx.update(|cx| place_images(&a, &p, &m, &d, paths, x, y, cx));
                })
                .detach();
            }));
            let (a, p, d, m) = (app.clone(), pid.clone(), dir.clone(), me);
            v.set_on_drop_files(Rc::new(move |paths, x, y, _: &mut Window, cx: &mut App| {
                let (a, p, d, m) = (a.clone(), p.clone(), d.clone(), m.clone());
                cx.defer(move |cx| place_images(&a, &p, &m, &d, paths, x, y, cx));
            }));
            v
        })
    }

    /// The view saved a change: keep it for the next save.
    fn whiteboard_changed(&mut self, id: &str, json: &str, cx: &mut Context<Self>) {
        let Some(board) = self.whiteboards.get_mut(id) else { return };
        if board.doc.scene.to_json() == json {
            return;
        }
        match serde_json::from_str::<Scene>(json) {
            Ok(scene) => {
                board.doc.scene = scene;
                board.dirty = true;
                self.changed(cx);
            }
            Err(e) => log::error!("whiteboard {id}: the board's own JSON doesn't parse: {e}"),
        }
    }

    /// After the host added to a board (images): its scene, saved.
    fn whiteboard_persist(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(board) = self.whiteboards.get(id) else { return };
        let json = board.view.read(cx).scene().to_json();
        self.whiteboard_changed(id, &json, cx);
    }

    fn whiteboard_toolbar_moved(&mut self, id: &str, pos: Option<(f32, f32)>, vertical: bool, cx: &mut Context<Self>) {
        let Some(board) = self.whiteboards.get_mut(id) else { return };
        board.doc.toolbar = pos.map(|(x, y)| [x, y]);
        board.doc.toolbar_vertical = vertical;
        board.dirty = true;
        self.changed(cx);
    }

    /// An agent's edit: `next` replaces what the board shows, as one step of
    /// the view's own undo history.
    pub(crate) fn set_whiteboard_scene(&mut self, id: &str, next: Scene, cx: &mut Context<Self>) {
        let Some(board) = self.whiteboards.get_mut(id) else { return };
        board.view.update(cx, |v, cx| v.set_scene(next.clone(), cx));
        board.doc.scene = next;
        board.dirty = true;
        self.changed(cx);
    }

    /// Write the boards changed since the last save (from `flush`, on the workspace save's debounce).
    pub(crate) fn flush_whiteboards(&mut self) {
        for (id, board) in self.whiteboards.iter_mut().filter(|(_, b)| b.dirty) {
            match doc::save(&board.dir, &board.doc) {
                Ok(()) => board.dirty = false,
                Err(e) => log::error!("saving whiteboard {id}: {e:#}"),
            }
        }
    }

    /// The board's view goes; `discard` (its pane was closed) also sends its file to the Trash.
    pub(crate) fn drop_whiteboard(&mut self, id: &str, discard: bool) {
        let Some(mut board) = self.whiteboards.remove(id) else {
            if discard {
                // Never shown: its directory may still be on disk.
                let board_id = self.state.workspaces.iter().find_map(|w| w.container(id)).and_then(|c| c.content.extra_str(doc::MARKER));
                if let Some(dir) = board_id.and_then(|b| doc::board_dir(self.store.dir(), &b)) {
                    doc::discard(&dir);
                }
            }
            return;
        };
        if discard {
            doc::discard(&board.dir);
        } else if board.dirty {
            if let Err(e) = doc::save(&board.dir, &board.doc) {
                log::error!("saving whiteboard {id}: {e:#}");
            }
            board.dirty = false;
        }
    }

    /// The pane's body: the board in its key context.
    pub(crate) fn render_whiteboard(&self, id: &str) -> AnyElement {
        match self.whiteboards.get(id) {
            Some(board) => div().key_context(KEY_CONTEXT).size_full().child(board.view.clone()).into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(crate::ui::px(12.))
                .text_color(TEXT_MUTED)
                .child("This whiteboard's file can't be found.")
                .into_any_element(),
        }
    }
}

/// Copy dropped or picked images onto the board and place them at (x, y), each a little below the last.
#[allow(clippy::too_many_arguments)]
fn place_images(app: &WeakEntity<AppView>, id: &str, view: &WeakEntity<WhiteboardView>, dir: &std::path::Path, paths: Vec<PathBuf>, x: f32, y: f32, cx: &mut App) {
    let mut placed = 0;
    for path in paths {
        match doc::import_image(dir, &path) {
            Ok((src, w, h)) => {
                let offset = placed as f32 * 40.;
                let _ = view.update(cx, |v, cx| v.add_image_at(src, w, h, x + offset, y + offset, cx));
                placed += 1;
            }
            Err(e) => log::warn!("whiteboard: {e}"),
        }
    }
    if placed > 0 {
        let _ = app.update(cx, |this, cx| this.whiteboard_persist(id, cx));
    }
}
