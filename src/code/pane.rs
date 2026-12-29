//! The IDE pane (every `ide` container; the old pane it started as a copy of is gone, see `docs/ide-rewrite.md`):
//! our own explorer (`super::explorer`) and editor (`sg-editor`). Its state has the shape of `IdeState`, the
//! Electron app's IDEContainerState. Containers made while both panes existed carry `extra.ideEngine = "code"`,
//! which nothing reads any more.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::{Input, InputEvent, InputState, Rope};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
// Zoom-aware: scales with the whole-window UI zoom (crate::ui).
use crate::ui::px;

use crate::assets::icon;
use crate::theme::*;
use super::editor::{CodeEditor, EditorEvent, Options};
use super::explorer::find::{self, FindRow};
use super::explorer::keys::{self, ClickAction, KeyAction, Mods};
use super::explorer::ops::{self, Clipboard, Outcome};
use super::explorer::tree::{self, FileTree, Row};
use crate::ide::files;

actions!(code, [SaveFile, CloseTab, ToggleExplorer, ToggleComment, Duplicate]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-s", SaveFile, Some("Code")),
        KeyBinding::new("cmd-w", CloseTab, Some("Code")),
        KeyBinding::new("cmd-b", ToggleExplorer, Some("Code")),
        KeyBinding::new("cmd-/", ToggleComment, Some("Code")),
        // In the editor only (elsewhere ⌘⇧D splits the pane down); the editor binds it in its own context too.
        KeyBinding::new("cmd-shift-d", Duplicate, Some("Code > Input")),
    ]);
    super::editor::bind_keys(cx);
}

const SIDEBAR_MIN: f32 = 160.;
const SIDEBAR_MAX: f32 = 500.;
const MAX_FILE: u64 = 50 * 1024 * 1024;
/// Larger files are read and measured off the UI thread (Sublime's async load).
const ASYNC_LOAD: u64 = 512 * 1024;
/// Larger files, or ones with a longer line, open without soft wrap: wrapping
/// measures every line of the document on the UI thread.
const NO_WRAP_BYTES: usize = 2 * 1024 * 1024;
const NO_WRAP_LINE: usize = 4_000;
/// Larger files open as plain text (no tree-sitter tree of tens of MB).
const PLAIN_BYTES: usize = 16 * 1024 * 1024;
/// A longer line can't be laid out per keystroke without stalling: read-only.
const READONLY_LINE: usize = 100_000;

/// A file read from disk with how the editor should take it.
struct Loaded {
    buffer: sg_editor::Buffer,
    wrap: bool,
    plain: bool,
    /// Why it opens read-only.
    readonly: Option<String>,
    /// The longest line in bytes.
    longest: usize,
    /// The highlighter language ("text" for plain files).
    language: &'static str,
    /// Parsed already (loads off the UI thread parse there too).
    highlighter: Option<SyntaxHighlighter>,
}

/// Reads and measures a file; with `parse`, also builds its syntax tree (for loads off the UI thread).
fn load(path: &Path, parse: bool) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    let longest = text.split('\n').map(str::len).max().unwrap_or(0);
    let readonly = (longest > READONLY_LINE).then(|| format!("Read-only: a line is {} characters long, too long to edit here.", group_digits(longest)));
    let (wrap, plain) = (text.len() <= NO_WRAP_BYTES && longest <= NO_WRAP_LINE, text.len() > PLAIN_BYTES);
    let language = if plain { "text" } else { files::language(path).0 };
    let buffer = sg_editor::Buffer::from_string(text);
    let highlighter = (parse && language != "text").then(|| {
        let mut h = SyntaxHighlighter::new(language);
        h.update(None, buffer.rope(), None);
        h
    });
    Ok(Loaded { buffer, wrap, plain, readonly, longest, language, highlighter })
}

/// Writes the buffer (with its line ending) through a temporary file renamed over the target, so a failed
/// write never leaves half a file. A symlink at the target is followed and the file's permissions are kept.
/// The temporary file gets a random name and is created exclusively (never through a planted symlink or over
/// an existing file), with the target's mode from the start (0600 for a new file).
fn write_file(path: &Path, buf: &sg_editor::Buffer) -> std::io::Result<()> {
    use std::io::Write as _;
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (tmp, file) = crate::platform::open_editor_temp(dir, &name, &target)?;
    let res = (|| {
        let mut w = std::io::BufWriter::with_capacity(1 << 20, file);
        buf.write_to(&mut w)?;
        w.flush()?;
        let file = w.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        std::fs::rename(&tmp, &target)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);

// The persisted state (IDEContainerState).
use crate::ide::{ExplorerState, IdeState, TabState};

pub enum CodeEvent {
    /// Persist this (the owner debounces saving).
    State(IdeState),
    /// The active file or cursor moved: the status bar shows it.
    Cursor,
    /// The tree's "SFTP Push" / "SFTP Pull" on these paths (the workspace's sync).
    Sftp { push: bool, paths: Vec<PathBuf>, root: PathBuf },
    /// Cancel the running push / pull.
    SftpCancel,
}

/// A synced file's name in the tree (Electron's rgba(142, 214, 168, 0.95)).
const SYNCED: u32 = 0x8ed6a8;

impl EventEmitter<CodeEvent> for CodePane {}

struct Tab {
    path: PathBuf,
    preview: bool,
    editor: Entity<CodeEditor>,
    /// The text as last saved or loaded (LF line breaks, as the buffer holds it).
    saved: Rope,
    dirty: bool,
    /// Shown above the editor (why a large file is read-only).
    notice: Option<String>,
    _sub: Subscription,
}

#[derive(Clone, PartialEq)]
enum Inline {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

#[derive(Clone)]
enum Menu {
    Tree(Option<(PathBuf, bool)>),
    Tab(usize),
}

pub struct CodePane {
    tree: FileTree,
    tree_focus: FocusHandle,
    tree_scroll: UniformListScrollHandle,
    last_cursor: Option<(usize, usize)>,
    sidebar_width: f32,
    sidebar_collapsed: bool,
    resizing: bool,
    tabs: Vec<Tab>,
    active: Option<usize>,
    font_size: f32,
    inline: Option<Inline>,
    inline_input: Entity<InputState>,
    menu: Option<(Menu, Point<Pixels>)>,
    error: Option<String>,
    /// A large file being read in the background: (path, preview, focus).
    loading: Option<(PathBuf, bool, bool)>,
    _load: Option<Task<()>>,
    /// Files the watcher saw change, reloaded on the next render.
    pending_reload: Vec<PathBuf>,
    /// The workspace syncs over SFTP (the tree offers Push / Pull).
    sync_on: bool,
    /// Files whose last sync succeeded (shown green).
    synced: std::rc::Rc<std::collections::HashSet<PathBuf>>,
    /// The last push / pull: (text, is an error); `sftp_running` while one runs.
    sftp_status: Option<(String, bool)>,
    sftp_running: bool,
    _sftp_clear: Option<Task<()>>,
    /// The explorer's left edge last frame (for the resize drag).
    explorer_left: std::rc::Rc<std::cell::Cell<f32>>,
    /// The tree list's height last frame (rows per PageUp / PageDown).
    tree_height: std::rc::Rc<std::cell::Cell<f32>>,
    /// Paths of the last ⌘C / ⌘X in the explorer.
    clipboard: Clipboard,
    /// Find in the tree: the typed query (open while `Some`).
    find: Option<String>,
    /// While rows are dragged: the row under the pointer, and the folder a drop goes into.
    drag_hover: Option<PathBuf>,
    drop_dir: Option<PathBuf>,
    /// Expands a collapsed folder hovered long enough during a drag.
    _drag_expand: Option<Task<()>>,
    _watcher: Option<notify::RecommendedWatcher>,
    _subs: Vec<Subscription>,
}

impl CodePane {
    pub fn new(root: PathBuf, state: IdeState, font_size: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut tree = FileTree::new(root.clone());
        // Folders, and parent files of nested files.
        for dir in &state.explorer.expanded_items {
            let p = PathBuf::from(dir);
            if p.exists() && p.starts_with(&root) {
                tree.expand(&p);
            }
        }
        tree.selected = state.explorer.selected_items.iter().map(PathBuf::from).collect();
        tree.focused = state.explorer.focused_item.as_ref().map(PathBuf::from);

        let inline_input = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![cx.subscribe_in(&inline_input, window, |this, input, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let name = input.read(cx).value().trim().to_string();
                this.commit_inline(name, window, cx);
            }
        })];

        let mut this = Self {
            tree,
            tree_focus: cx.focus_handle(),
            tree_scroll: UniformListScrollHandle::new(),
            last_cursor: None,
            sidebar_width: state.sidebar_width.clamp(SIDEBAR_MIN, SIDEBAR_MAX),
            sidebar_collapsed: state.sidebar_collapsed,
            resizing: false,
            tabs: Vec::new(),
            active: None,
            font_size,
            inline: None,
            inline_input,
            menu: None,
            error: None,
            loading: None,
            _load: None,
            pending_reload: Vec::new(),
            sync_on: false,
            synced: Default::default(),
            sftp_status: None,
            sftp_running: false,
            _sftp_clear: None,
            explorer_left: Default::default(),
            tree_height: Default::default(),
            clipboard: Clipboard::default(),
            find: None,
            drag_hover: None,
            drop_dir: None,
            _drag_expand: None,
            _watcher: None,
            _subs: subs,
        };
        for t in &state.tabs {
            let p = PathBuf::from(&t.file_path);
            if p.is_file() {
                this.open(p, t.is_preview, false, window, cx);
            }
        }
        this.active = state
            .active_tab_id
            .and_then(|id| this.tabs.iter().position(|t| t.path.to_string_lossy() == id))
            .or(if this.tabs.is_empty() { None } else { Some(0) });
        this.watch(root, cx);
        this
    }

    pub fn state(&self) -> IdeState {
        IdeState {
            tabs: self.tabs.iter().map(|t| TabState { file_path: t.path.to_string_lossy().into_owned(), is_preview: t.preview }).collect(),
            active_tab_id: self.active.and_then(|i| self.tabs.get(i)).map(|t| t.path.to_string_lossy().into_owned()),
            sidebar_width: self.sidebar_width,
            sidebar_collapsed: self.sidebar_collapsed,
            editor_font_size: self.font_size,
            explorer: ExplorerState {
                // Folders only: the Electron app reads each as a directory to load (an open parent file isn't kept).
                expanded_items: self.tree.expanded.iter().filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()).collect(),
                selected_items: self.tree.selected.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
                focused_item: self.tree.focused.as_ref().map(|p| p.to_string_lossy().into_owned()),
            },
        }
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.emit(CodeEvent::State(self.state()));
        cx.notify();
    }

    pub fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.font_size = size;
        for t in &self.tabs {
            t.editor.update(cx, |e, cx| e.set_font_size(size, cx));
        }
        cx.notify();
    }

    /// A context menu is open (it may spill over a browser pane's web view).
    /// The open context menu, for the browser panes it may cover.
    pub(crate) fn menu_cover(&self) -> Option<crate::overlay::Cover> {
        self.menu.as_ref().map(|(_, at)| crate::overlay::Cover::menu(*at))
    }

    pub fn font_size(&self) -> f32 {
        self.font_size
    }

    /// "main.rs · Rust · Ln 3, Col 14" for the status bar, or "IDE".
    pub fn status(&self, cx: &App) -> String {
        let Some(tab) = self.active.and_then(|i| self.tabs.get(i)) else {
            return "IDE".into();
        };
        let name = tab.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let lang = files::language(&tab.path).1;
        let (line, col) = tab.editor.read(cx).cursor_position();
        format!("{name} · {lang} · Ln {}, Col {}", line + 1, col + 1)
    }

    // ── Files ───────────────────────────────────────────────────────────────

    /// Open a file in a tab: activate it if open (pinning on a pinned open);
    /// a preview replaces the current preview tab in place.
    fn open(&mut self, path: PathBuf, preview: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            if !preview {
                self.tabs[i].preview = false;
            }
            self.active = Some(i);
            if focus {
                let ed = self.tabs[i].editor.clone();
                ed.update(cx, |e, cx| e.focus(window, cx));
            }
            self.changed(cx);
            return;
        }
        let size = match std::fs::metadata(&path) {
            Ok(m) if m.len() > MAX_FILE => {
                self.error = Some(format!("File too large ({}MB). Maximum is 50MB.", m.len() / (1024 * 1024)));
                cx.notify();
                return;
            }
            Ok(m) => m.len(),
            Err(_) => 0,
        };
        if size > ASYNC_LOAD {
            // Read, decode and measure it off the UI thread; the pane stays live.
            if self.loading.as_ref().is_some_and(|(p, ..)| *p == path) {
                return;
            }
            self.loading = Some((path.clone(), preview, focus));
            let bg = path.clone();
            self._load = Some(cx.spawn_in(window, async move |this, cx| {
                let loaded = cx.background_executor().spawn(async move { load(&bg, true) }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some((path, preview, focus)) = this.loading.take() else {
                        return;
                    };
                    match loaded {
                        Ok(l) => this.add_tab(path, l, preview, focus, window, cx),
                        Err(e) => {
                            this.error = Some(format!("Failed to open {}: {e}", path.display()));
                            cx.notify();
                        }
                    }
                });
            }));
            cx.notify();
            return;
        }
        match load(&path, false) {
            Ok(l) => self.add_tab(path, l, preview, focus, window, cx),
            Err(e) => log::error!("open {}: {e}", path.display()),
        }
    }

    fn add_tab(&mut self, path: PathBuf, loaded: Loaded, preview: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Loaded { buffer, wrap, plain, readonly, longest, language, highlighter } = loaded;
        let saved = buffer.rope().clone();
        let opts = Options { language: language.to_owned(), wrap, plain, read_only: readonly.is_some(), highlighter, widest_hint: longest };
        let font_size = self.font_size;
        let editor = cx.new(|cx| CodeEditor::new(buffer, opts, font_size, window, cx));
        // Found by its editor: a rename or move changes the tab's path.
        let sub = cx.subscribe_in(&editor, window, move |this, ed, ev: &EditorEvent, _, cx| {
            if matches!(ev, EditorEvent::Edited) {
                let dirty = ed.read(cx).is_dirty();
                if let Some(t) = this.tabs.iter_mut().find(|t| t.editor.entity_id() == ed.entity_id())
                    && (dirty != t.dirty || t.preview)
                {
                    t.dirty = dirty;
                    // Editing pins a preview tab.
                    t.preview = false;
                    this.changed(cx);
                }
            }
            let (line, col) = ed.read(cx).cursor_position();
            let cur = (line + 1, col + 1);
            if this.last_cursor != Some(cur) {
                this.last_cursor = Some(cur);
                cx.emit(CodeEvent::Cursor);
            }
        });
        let tab = Tab { path, preview, editor: editor.clone(), saved, dirty: false, notice: readonly, _sub: sub };
        match self.tabs.iter().position(|t| t.preview).filter(|_| preview) {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = Some(i);
            }
            None => {
                self.tabs.push(tab);
                self.active = Some(self.tabs.len() - 1);
            }
        }
        if focus {
            editor.update(cx, |e, cx| e.focus(window, cx));
        }
        self.changed(cx);
    }

    /// Save asynchronously on `⌘S` so cloud-mounted / slow disks never freeze the UI thread. The buffer is a
    /// cheap snapshot; edits made while it is written keep the tab dirty.
    fn save_async(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let path = tab.path.clone();
        let editor = tab.editor.clone();
        let buf = editor.read(cx).buffer().clone();
        let version = buf.version();
        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let (res, buf) = cx.background_executor().spawn(async move { (write_file(&write_path, &buf), buf) }).await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => {
                    editor.update(cx, |e, cx| e.mark_saved(version, cx));
                    let dirty = editor.read(cx).is_dirty();
                    if let Some(tab) = this.tabs.iter_mut().find(|t| t.editor == editor) {
                        tab.saved = buf.rope().clone();
                        tab.dirty = dirty;
                    }
                    this.error = None;
                    cx.notify();
                }
                Err(e) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    this.error = Some(format!("Failed to save {name}: {e}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, ix: usize, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return false;
        };
        let buf = tab.editor.read(cx).buffer().clone();
        match write_file(&tab.path, &buf) {
            Ok(()) => {
                tab.editor.update(cx, |e, cx| e.mark_saved(buf.version(), cx));
                tab.saved = buf.rope().clone();
                tab.dirty = false;
                self.error = None;
                cx.notify();
                true
            }
            Err(e) => {
                let name = tab.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.error = Some(format!("Failed to save {name}: {e}"));
                cx.notify();
                false
            }
        }
    }

    /// Close a tab; a dirty one is saved first (and stays open if that fails).
    fn close_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() || (self.tabs[ix].dirty && !self.save(ix, cx)) {
            return;
        }
        self.tabs.remove(ix);
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(a) if a > ix => Some(a - 1),
            Some(a) if a == ix => Some(ix.min(self.tabs.len() - 1)),
            other => other,
        };
        self.changed(cx);
    }

    fn close_where(&mut self, keep: impl Fn(usize) -> bool, cx: &mut Context<Self>) {
        for i in (0..self.tabs.len()).rev() {
            if !keep(i) {
                self.close_tab(i, cx);
            }
        }
    }

    /// Reload open files changed on disk off the UI thread, skipping dirty tabs, oversized files and files whose
    /// text is what the tab last saved or loaded (our own saves come back through the watcher).
    fn reload_changed(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let targets: Vec<(PathBuf, Rope)> = self.tabs.iter().filter(|t| !t.dirty && paths.contains(&t.path)).map(|t| (t.path.clone(), t.saved.clone())).collect();
        if targets.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let loaded: Vec<(PathBuf, String)> = cx
                .background_executor()
                .spawn(async move {
                    let mut out = Vec::new();
                    for (path, saved) in targets {
                        if let Ok(meta) = std::fs::metadata(&path)
                            && meta.len() <= MAX_FILE
                            && let Ok(bytes) = std::fs::read(&path)
                        {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            if *sg_editor::Buffer::new(&text).rope() != saved {
                                out.push((path, text));
                            }
                        }
                    }
                    out
                })
                .await;
            if loaded.is_empty() {
                return;
            }
            let _ = this.update_in(cx, |this, _, cx| {
                for (path, text) in loaded {
                    if let Some(t) = this.tabs.iter_mut().find(|t| !t.dirty && t.path == path) {
                        let editor = t.editor.clone();
                        editor.update(cx, |e, cx| e.reload(&text, cx));
                        t.saved = editor.read(cx).buffer().rope().clone();
                    }
                }
            });
        })
        .detach();
    }

    fn watch(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        use notify::Watcher as _;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<PathBuf>();
        let watch_root = root.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                for p in ev.paths {
                    if tree::watched(&watch_root, &p) {
                        let _ = tx.unbounded_send(p);
                    }
                }
            }
        });
        let Ok(mut watcher) = watcher else { return };
        if watcher.watch(&root, notify::RecursiveMode::Recursive).is_err() {
            return;
        }
        self._watcher = Some(watcher);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(first) = rx.next().await {
                cx.background_executor().timer(WATCH_DEBOUNCE).await;
                let mut changed = vec![first];
                while let Ok(p) = rx.try_recv() {
                    changed.push(p);
                }
                let ok = this.update(cx, |this, cx| {
                    let mut dirs: Vec<PathBuf> = changed.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
                    dirs.sort();
                    dirs.dedup();
                    for d in &dirs {
                        this.tree.refresh(d);
                    }
                    // Open files are reloaded on the next frame, where the window is at hand.
                    this.pending_reload.extend(changed);
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    // ── Explorer actions ────────────────────────────────────────────────────

    /// The rows as shown: the tree, or while finding, the rows that match (with what to mark).
    fn view_rows(&self) -> Vec<FindRow> {
        match self.find.as_deref() {
            Some(q) if !q.is_empty() => find::filter(&self.tree, q),
            _ => self.tree.rows().into_iter().map(|row| FindRow { row, hits: None }).collect(),
        }
    }

    fn plain_rows(view: &[FindRow]) -> Vec<Row> {
        view.iter().map(|f| f.row.clone()).collect()
    }

    /// Scroll the focused row into view.
    fn reveal_focused(&self, view: &[FindRow]) {
        if let Some(i) = self.tree.focused.as_ref().and_then(|f| view.iter().position(|r| &r.row.node.path == f)) {
            self.tree_scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    /// Errors of an explorer action: logged, and shown above the editor.
    fn report(&mut self, errors: Vec<String>) {
        for e in &errors {
            log::error!("explorer: {e}");
        }
        // An action that went through clears the last one's error.
        self.error = (!errors.is_empty()).then(|| errors.join(" · "));
    }

    fn click_node(&mut self, path: PathBuf, ev: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = ev.modifiers();
        self.tree_focus.focus(window, cx);
        self.menu = None;
        let rows = Self::plain_rows(&self.view_rows());
        let mods = Mods { cmd: m.platform || m.control, shift: m.shift, alt: m.alt };
        match keys::click(&mut self.tree, &rows, &path, mods) {
            ClickAction::Open(p) => {
                // While finding, a click on a match takes the tree back to where it is.
                if self.find.take().is_some() {
                    self.tree.reveal_path(&p);
                }
                self.open(p, false, true, window, cx);
                self.changed(cx);
            }
            ClickAction::Toggled | ClickAction::Selected => self.changed(cx),
        }
    }

    fn tree_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline.is_some() {
            return;
        }
        let k = &ev.keystroke;
        let mods = Mods { cmd: k.modifiers.platform || k.modifiers.control, shift: k.modifiers.shift, alt: k.modifiers.alt };
        if self.find.is_some() && self.find_key(k.key.as_str(), k.key_char.as_deref(), mods, window, cx) {
            cx.stop_propagation();
            return;
        }
        let view = self.view_rows();
        let rows = Self::plain_rows(&view);
        let row_h = (self.font_size * 1.7).round();
        let page = Some((self.tree_height.get() / row_h).floor() as usize).filter(|p| *p > 0);
        match keys::key(&mut self.tree, &rows, k.key.as_str(), k.key_char.as_deref(), mods, page) {
            KeyAction::Ignored => return,
            KeyAction::Moved => {}
            KeyAction::Rename(p) => self.start_inline(Inline::Rename(p), window, cx),
            KeyAction::Preview(p) => self.open(p, true, false, window, cx),
            KeyAction::Delete(paths) => self.delete(paths, cx),
            KeyAction::Copy(paths) => self.clipboard = Clipboard { paths, cut: false },
            KeyAction::Cut(paths) => self.clipboard = Clipboard { paths, cut: true },
            KeyAction::Paste(dir) => self.paste(dir, cx),
            KeyAction::Find(text) => {
                self.find = Some(String::new());
                self.find_key("", Some(&text), Mods::default(), window, cx);
            }
        }
        cx.stop_propagation();
        self.reveal_focused(&self.view_rows());
        self.changed(cx);
    }

    /// A key while the find field is open; whether it was taken.
    fn find_key(&mut self, key: &str, text: Option<&str>, mods: Mods, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(query) = self.find.as_mut() else { return false };
        match key {
            "escape" => self.find = None,
            "backspace" if !mods.cmd => {
                query.pop();
            }
            "up" | "down" => {
                let view = self.view_rows();
                let from = self.tree.focused.as_ref().and_then(|f| view.iter().position(|r| &r.row.node.path == f));
                if let Some(i) = find::next_match(&view, from, key == "down") {
                    let p = view[i].row.node.path.clone();
                    self.tree.selected = [p.clone()].into();
                    self.tree.anchor = Some(p.clone());
                    self.tree.focused = Some(p);
                    self.tree_scroll.scroll_to_item(i, ScrollStrategy::Center);
                }
            }
            "enter" => {
                // Back to the tree, opened down to the focused row; a file opens.
                self.find = None;
                if let Some(p) = self.tree.focused.clone() {
                    self.tree.reveal_path(&p);
                    if p.is_file() {
                        self.open(p, false, true, window, cx);
                    }
                }
                self.reveal_focused(&self.view_rows());
            }
            _ => match text {
                Some(t) if !mods.cmd && !mods.alt && !t.is_empty() && t.chars().all(|c| !c.is_control()) => {
                    query.push_str(t);
                    // Focus the first match of the new query.
                    let view = self.view_rows();
                    if let Some(i) = find::next_match(&view, None, true) {
                        let p = view[i].row.node.path.clone();
                        self.tree.selected = [p.clone()].into();
                        self.tree.anchor = Some(p.clone());
                        self.tree.focused = Some(p);
                        self.tree_scroll.scroll_to_item(i, ScrollStrategy::Center);
                    }
                }
                _ => return false,
            },
        }
        self.changed(cx);
        true
    }

    fn start_inline(&mut self, what: Inline, window: &mut Window, cx: &mut Context<Self>) {
        let (value, ph) = match &what {
            Inline::NewFile(_) => (String::new(), "File name..."),
            Inline::NewFolder(_) => (String::new(), "Folder name..."),
            Inline::Rename(p) => (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), ""),
        };
        if let Inline::NewFile(dir) | Inline::NewFolder(dir) = &what {
            // The new row shows inside its folder: open it, and the tree, not a find.
            self.find = None;
            if dir != &self.tree.root {
                self.tree.reveal(dir);
            }
        }
        let scroll_ix = inline_scroll_index(&self.view_rows(), &self.tree.root, &what);
        self.menu = None;
        self.inline = Some(what);
        if let Some(ix) = scroll_ix {
            self.tree_scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        self.inline_input.update(cx, |i, cx| {
            i.set_placeholder(ph, window, cx);
            i.set_value(value, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// New File / New Folder from the header: in the focused folder, or the focused file's folder.
    fn new_here(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.tree.folder_for(self.tree.focused.as_deref());
        self.start_inline(if folder { Inline::NewFolder(dir) } else { Inline::NewFile(dir) }, window, cx);
    }

    fn commit_inline(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(what) = self.inline.take() else {
            return;
        };
        cx.notify();
        if name.is_empty() {
            return;
        }
        let (result, parent, target, open) = match &what {
            Inline::NewFile(dir) => {
                let p = dir.join(&name);
                (std::fs::OpenOptions::new().write(true).create_new(true).open(&p).map(|_| ()), dir.clone(), p, true)
            }
            Inline::NewFolder(dir) => {
                let p = dir.join(&name);
                (std::fs::create_dir(&p), dir.clone(), p, false)
            }
            Inline::Rename(old) => {
                let parent = old.parent().map(Path::to_path_buf).unwrap_or_default();
                let p = parent.join(&name);
                if p == *old {
                    return;
                }
                let r = std::fs::rename(old, &p);
                if r.is_ok() {
                    self.retarget_tabs(&[(old.clone(), p.clone())]);
                }
                (r, parent, p, false)
            }
        };
        if let Err(e) = result {
            self.report(vec![format!("{}: {e}", target.display())]);
            return;
        }
        self.tree.load(&parent);
        self.tree.refresh(&parent);
        self.tree.reveal_path(&target);
        self.report(Vec::new());
        self.tree.selected = [target.clone()].into();
        self.tree.anchor = Some(target.clone());
        self.tree.focused = Some(target.clone());
        if open {
            self.open(target, false, true, window, cx);
        }
        self.changed(cx);
    }

    /// Open tabs follow moved or renamed paths.
    fn retarget_tabs(&mut self, moves: &[(PathBuf, PathBuf)]) {
        for t in &mut self.tabs {
            if let Some(p) = moves.iter().find_map(|(from, to)| ops::retarget(&t.path, from, to)) {
                t.path = p;
            }
        }
    }

    fn delete(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let paths = keys::outermost(paths);
        let errors = ops::trash(&paths);
        for p in &paths {
            if let Some(parent) = p.parent() {
                self.tree.refresh(parent);
            }
        }
        self.report(errors);
        self.menu = None;
        self.changed(cx);
    }

    /// ⌘V: the copied or cut paths into `dir`.
    fn paste(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.clipboard.paths.is_empty() {
            return;
        }
        let outcome = ops::paste(&self.clipboard, &dir);
        if self.clipboard.cut {
            // A cut pastes once.
            self.clipboard = Clipboard::default();
        }
        self.applied(outcome, cx);
    }

    /// Dropped rows: move them into `dir`.
    fn drop_rows(&mut self, paths: &[PathBuf], dir: PathBuf, cx: &mut Context<Self>) {
        self.drag_hover = None;
        self.drop_dir = None;
        self._drag_expand = None;
        if ops::can_drop(paths, &dir) {
            self.applied(ops::move_into(paths, &dir), cx);
        } else {
            cx.notify();
        }
    }

    /// After a paste or move: the folders involved re-read, the target opened, the new paths selected, open tabs
    /// moved along, failures shown.
    fn applied(&mut self, o: Outcome, cx: &mut Context<Self>) {
        let mut dirs: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
        for (from, to) in &o.done {
            dirs.extend(from.parent().map(Path::to_path_buf));
            dirs.extend(to.parent().map(Path::to_path_buf));
        }
        for d in &dirs {
            self.tree.refresh(d);
        }
        self.retarget_tabs(&o.done);
        if let Some((_, last)) = o.done.last() {
            for (_, to) in &o.done {
                self.tree.reveal_path(to);
            }
            self.tree.selected = o.done.iter().map(|(_, to)| to.clone()).collect();
            self.tree.anchor = o.done.first().map(|(_, to)| to.clone());
            self.tree.focused = Some(last.clone());
            self.reveal_focused(&self.view_rows());
        }
        self.report(o.errors);
        self.changed(cx);
    }

    /// The pointer is over `row` (or left it) while rows are dragged: the drop folder, and after a while a
    /// collapsed folder under it opens.
    fn drag_over_row(&mut self, row: &Row, over: bool, dragged: &DraggedRows, cx: &mut Context<Self>) {
        let path = &row.node.path;
        if !over {
            if self.drag_hover.as_ref() == Some(path) {
                self.drag_hover = None;
                self.drop_dir = None;
                self._drag_expand = None;
                cx.notify();
            }
            return;
        }
        if self.drag_hover.as_ref() == Some(path) {
            return;
        }
        self.drag_hover = Some(path.clone());
        let dir = ops::drop_dir(path, row.node.is_dir);
        self.drop_dir = ops::can_drop(&dragged.paths, &dir).then_some(dir);
        self._drag_expand = (row.node.is_dir && !self.tree.expanded.contains(path)).then(|| {
            let path = path.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ops::DRAG_EXPAND_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    if this.drag_hover.as_ref() == Some(&path) && cx.has_active_drag() {
                        this.tree.expand(&path);
                        this.changed(cx);
                    }
                });
            })
        });
        cx.notify();
    }

    // ── SFTP sync (driven by the app, which owns the workspace's sync) ──────

    pub(crate) fn set_sync(&mut self, on: bool, synced: std::rc::Rc<std::collections::HashSet<PathBuf>>) {
        self.sync_on = on;
        self.synced = synced;
    }

    pub(crate) fn set_sftp_running(&mut self, text: String, cx: &mut Context<Self>) {
        self.sftp_running = true;
        self.sftp_status = Some((text, false));
        self._sftp_clear = None;
        cx.notify();
    }

    /// A finished push / pull: a success fades after a few seconds, an error stays
    /// until clicked.
    pub(crate) fn set_sftp_status(&mut self, status: Option<(String, bool)>, cx: &mut Context<Self>) {
        self.sftp_running = false;
        let fades = status.as_ref().is_some_and(|(_, err)| !err);
        self.sftp_status = status;
        self._sftp_clear = fades.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                let _ = this.update(cx, |this, cx| {
                    this.sftp_status = None;
                    cx.notify();
                });
            })
        });
        cx.notify();
    }

    /// After a pull: show what arrived (open files reload through the watcher).
    pub(crate) fn refresh_after_pull(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for p in paths {
            let dir = if p.is_dir() { p.clone() } else { p.parent().map(Path::to_path_buf).unwrap_or_default() };
            self.tree.refresh(&dir);
        }
        cx.notify();
    }

    fn sftp(&mut self, push: bool, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.menu = None;
        cx.emit(CodeEvent::Sftp { push, paths, root: self.tree.root.clone() });
        cx.notify();
    }

    /// The paths a tree menu acts on: the selection when the clicked row is in it.
    fn targets(&self, clicked: &Path) -> Vec<PathBuf> {
        if self.tree.selected.contains(clicked) && self.tree.selected.len() > 1 {
            self.tree.selected.iter().cloned().collect()
        } else {
            vec![clicked.to_owned()]
        }
    }
}

// ── Rendering ───────────────────────────────────────────────────────────────

/// Explorer rows being dragged (the selection when a selected row was picked up).
#[derive(Clone)]
struct DraggedRows {
    paths: Vec<PathBuf>,
}

impl Render for DraggedRows {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.paths.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            many => format!("{} items", many.len()),
        };
        div()
            .px(px(8.))
            .py(px(3.))
            .rounded(px(4.))
            .bg(bg_surface())
            .border_1()
            .border_color(border())
            .text_size(px(12.))
            .text_color(TEXT_PRIMARY)
            .child(label)
    }
}

fn file_icon(path: &Path, size: f32) -> Div {
    let (glyph, color) = files::icon(path);
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px((size * 0.78).round().max(10.)))
        .font_weight(FontWeight::BOLD)
        .text_color(hex(color))
        .child(glyph)
}

impl Render for CodePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.pending_reload.is_empty() {
            let paths = std::mem::take(&mut self.pending_reload);
            self.reload_changed(&paths, window, cx);
        }
        // A drag that ended outside the tree leaves no drop target behind.
        if !cx.has_active_drag() && (self.drag_hover.is_some() || self.drop_dir.is_some()) {
            self.drag_hover = None;
            self.drop_dir = None;
            self._drag_expand = None;
        }
        let explorer = (!self.sidebar_collapsed).then(|| self.render_explorer(window, cx));
        let menu = self.menu.clone().map(|(m, at)| self.render_menu(m, at, cx));
        div()
            .size_full()
            .key_context("Code")
            .flex()
            .bg(bg_primary())
            .text_color(TEXT_PRIMARY)
            .on_action(cx.listener(|this, _: &SaveFile, _, cx| {
                if let Some(i) = this.active {
                    this.save_async(i, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(i) = this.active {
                    this.close_tab(i, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleComment, _, cx| {
                if let Some(t) = this.active.and_then(|i| this.tabs.get(i)) {
                    t.editor.clone().update(cx, |e, cx| e.run(sg_editor::Command::ToggleLineComment, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &Duplicate, _, cx| {
                if let Some(t) = this.active.and_then(|i| this.tabs.get(i)) {
                    t.editor.clone().update(cx, |e, cx| e.run(sg_editor::Command::Duplicate, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleExplorer, _, cx| {
                this.sidebar_collapsed = !this.sidebar_collapsed;
                this.changed(cx);
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.resizing = false;
                        this.changed(cx);
                        return;
                    }
                    let left = this.tree_focus_left();
                    this.sidebar_width = (crate::ui::unpx(ev.position.x) - left).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.resizing {
                    this.resizing = false;
                    this.changed(cx);
                }
            }))
            .children(explorer)
            .when(!self.sidebar_collapsed, |d| {
                d.child(
                    div()
                        .id("ide-resize")
                        .w(px(6.))
                        .h_full()
                        .flex_none()
                        .flex()
                        .justify_center()
                        .cursor_col_resize()
                        .child(div().h_full().w(px(if self.resizing { 2. } else { 1. })).bg(if self.resizing { c(TEXT_MUTED) } else { c(BORDER_SUBTLE) }))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            this.resizing = true;
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
            })
            .child(self.render_editor_column(window, cx))
            .children(menu)
    }
}

impl CodePane {
    /// The explorer's left edge in window coordinates (for the resize drag).
    fn tree_focus_left(&self) -> f32 {
        self.explorer_left.get()
    }

    fn render_explorer(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let view = Rc::new(self.view_rows());
        let fs = self.font_size;
        let row_h = (fs * 1.7).round();
        let header_btn = |id: &'static str, name: &'static str, tip: &'static str| {
            let group = SharedString::from(format!("hb-{id}"));
            div()
                .id(id)
                .px(px(4.))
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|d| d.bg(bg_hover()))
                .group(group.clone())
                .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(window, cx))
                .child(svg().path(icon(name)).size(px(14.)).text_color(TEXT_MUTED).group_hover(group, |s| s.text_color(TEXT_PRIMARY)))
        };
        let header = div()
            .px(px(12.))
            .pt(px(8.))
            .pb(px(4.))
            .flex()
            .items_center()
            .text_size(px(11.))
            .font_weight(FontWeight::BOLD)
            .text_color(TEXT_MUTED)
            .child(div().flex_1().child("EXPLORER"))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .child(header_btn("ide-new-file", "new-file", "New File").on_click(cx.listener(|this, _, window, cx| this.new_here(false, window, cx))))
                    .child(header_btn("ide-new-folder", "new-folder", "New Folder").on_click(cx.listener(|this, _, window, cx| this.new_here(true, window, cx))))
                    .child(header_btn("ide-refresh", "refresh", "Refresh").on_click(cx.listener(|this, _, _, cx| {
                        this.tree.refresh_all();
                        cx.notify();
                    }))),
            );

        // The find field, while finding.
        let find_field = self.find.clone().map(|q| {
            let none = !q.is_empty() && !view.iter().any(FindRow::is_match);
            div()
                .flex_none()
                .mx(px(8.))
                .mb(px(4.))
                .px(px(6.))
                .py(px(2.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(3.))
                .bg(hex(0x1e1e1e))
                .border_1()
                .border_color(if none { c(ACCENT_RED) } else { c(ACCENT) })
                .text_size(px(12.))
                .child(div().flex_none().text_size(px(11.)).text_color(TEXT_MUTED).child("Find"))
                .child(div().flex_1().min_w_0().truncate().child(if q.is_empty() { SharedString::from(" ") } else { q.into() }))
                .when(none, |d| d.child(div().flex_none().text_color(TEXT_MUTED).child("No results")))
        });

        // Where a new file or folder's name is typed: a row just inside its folder.
        let inline_at = inline_insert_at(&view, &self.tree.root, self.inline.as_ref()).unwrap_or((usize::MAX, 0));
        let inline_folder = matches!(self.inline, Some(Inline::NewFolder(_)));
        let focused_tree = self.tree_focus.is_focused(window);
        // What dragging a selected row drags (once per frame, not per row).
        let drag_sel = Rc::new(keys::outermost(self.tree.selected.iter().cloned().collect()));
        let count = view.len() + usize::from(inline_at.0 != usize::MAX);
        let rows_for_list = view.clone();
        let tree_list = uniform_list(
            "ide-tree-list",
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|i| {
                        if i == inline_at.0 {
                            return this.render_inline_row(inline_at.1, inline_folder, row_h, cx);
                        }
                        let r = &rows_for_list[if i > inline_at.0 { i - 1 } else { i }];
                        this.render_tree_row(&r.row, r.hits.as_deref(), &drag_sel, row_h, focused_tree, cx)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.tree_scroll)
        .size_full();

        let left_cell = self.explorer_left.clone();
        let recorder = canvas(move |b, _, _| left_cell.set(crate::ui::unpx(b.left())), |_, _, _, _| {}).absolute().size_full();
        let height_cell = self.tree_height.clone();
        let height = canvas(move |b, _, _| height_cell.set(crate::ui::unpx(b.size.height)), |_, _, _, _| {}).absolute().size_full();
        div()
            .relative()
            .w(px(self.sidebar_width))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(bg_primary())
            .text_size(px(fs))
            .child(recorder)
            .child(header)
            .children(find_field)
            .child(
                div()
                    .id("ide-tree")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.tree_focus)
                    .on_key_down(cx.listener(Self::tree_key))
                    // Below the rows: into the root.
                    .on_drop(cx.listener(|this, d: &DraggedRows, _, cx| {
                        let root = this.tree.root.clone();
                        this.drop_rows(&d.paths, root, cx);
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        let target = this
                            .tree
                            .selected
                            .iter()
                            .next()
                            .cloned()
                            .or_else(|| this.tree.focused.clone())
                            .map(|p| {
                                let d = p.is_dir();
                                (p, d)
                            });
                        this.menu = Some((Menu::Tree(target), ev.position));
                        cx.notify();
                    }))
                    .child(height)
                    .child(tree_list),
            )
            .into_any_element()
    }

    fn render_inline_field(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .px(px(2.))
            .rounded(px(2.))
            .bg(hex(0x1e1e1e))
            .border_1()
            .border_color(ACCENT)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.inline = None;
                    this.tree_focus.focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .child(Input::new(&self.inline_input).appearance(false).xsmall())
    }

    /// The row a new file or folder's name is typed in.
    fn render_inline_row(&self, depth: usize, folder: bool, row_h: f32, cx: &mut Context<Self>) -> AnyElement {
        let icon_el: AnyElement = if folder {
            svg().path(icon("folder")).size(px(16.)).flex_none().text_color(hexa(0x7a797a, 0.85)).into_any_element()
        } else {
            div().size(px(16.)).flex_none().into_any_element()
        };
        div()
            .id("ide-inline-new")
            .w_full()
            .h(px(row_h))
            .pl(px(4. + 17. * depth as f32))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(18.)).flex_none())
            .child(icon_el)
            .child(self.render_inline_field(cx))
            .into_any_element()
    }

    fn render_tree_row(
        &self,
        row: &Row,
        hits: Option<&[Range<usize>]>,
        drag_sel: &Rc<Vec<PathBuf>>,
        row_h: f32,
        focused_tree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let node = &row.node;
        let selected = self.tree.selected.contains(&node.path) || (focused_tree && self.tree.focused.as_ref() == Some(&node.path));
        let renaming = self.inline == Some(Inline::Rename(node.path.clone()));
        // While finding, every row shown is open as far as it goes.
        let expanded = if self.find.as_deref().is_some_and(|q| !q.is_empty()) { row.node.is_dir } else { self.tree.expanded.contains(&node.path) };
        let drop_here = self.drop_dir.as_ref().is_some_and(|d| *d != self.tree.root && node.path.starts_with(d));
        let (p_click, p_menu, p_chevron) = (node.path.clone(), node.path.clone(), node.path.clone());
        let is_dir = node.is_dir;
        let icon_el: AnyElement = if is_dir {
            svg().path(icon(if expanded { "folder-open" } else { "folder" })).size(px(16.)).flex_none().text_color(hexa(0x7a797a, if expanded { 0.9 } else { 0.85 })).into_any_element()
        } else {
            file_icon(&node.path, 16.).into_any_element()
        };
        // Dragging a selected row drags the selection.
        let dragged = if self.tree.selected.contains(&node.path) {
            DraggedRows { paths: drag_sel.as_ref().clone() }
        } else {
            DraggedRows { paths: vec![node.path.clone()] }
        };
        let (row_move, row_drop) = (row.clone(), row.clone());
        let chevron = div()
            .id(SharedString::from(format!("chev-{}", node.path.display())))
            .w(px(18.))
            .flex_none()
            .flex()
            .justify_center()
            .when(row.expandable(), |d| {
                d.child(svg().path(icon(if expanded { "chevron-down" } else { "chevron-right" })).size(px(12.)).text_color(TEXT_MUTED))
            })
            // The arrow of a parent file only opens or closes its nested files (a click on the row also opens it).
            .when(row.nest_parent, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.tree.toggle(&p_chevron);
                    this.changed(cx);
                }))
            });
        div()
            .id(SharedString::from(format!("node-{}", node.path.display())))
            .w_full()
            .h(px(row_h))
            .pl(px(4. + 17. * row.depth as f32))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .when(selected, |d| d.bg(bg_hover()))
            .when(drop_here, |d| d.bg(hexa(0x228df2, 0.16)))
            .hover(|d| d.bg(bg_hover()))
            .child(chevron)
            .child(icon_el)
            .map(|d| {
                if renaming {
                    d.child(self.render_inline_field(cx))
                } else {
                    let synced = !is_dir && self.synced.contains(&node.path);
                    let marks: Vec<(Range<usize>, HighlightStyle)> = hits
                        .unwrap_or_default()
                        .iter()
                        .map(|r| (r.clone(), HighlightStyle { color: Some(c(ACCENT)), font_weight: Some(FontWeight::BOLD), ..Default::default() }))
                        .collect();
                    let name = StyledText::new(node.name.clone()).with_highlights(marks);
                    d.child(div().flex_1().min_w_0().truncate().when(synced, |d| d.text_color(hexa(SYNCED, 0.95))).child(name))
                }
            })
            // Not while renaming: clicking inside the field would move focus back to the tree or open the file.
            .when(!renaming, |d| {
                d.on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| this.click_node(p_click.clone(), ev, window, cx)))
                    .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
            })
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DraggedRows>, _, cx| {
                let over = ev.bounds.contains(&ev.event.position);
                if !over && this.drag_hover.as_ref() != Some(&row_move.node.path) {
                    return;
                }
                let dragged = ev.drag(cx).clone();
                this.drag_over_row(&row_move, over, &dragged, cx);
            }))
            .on_drop(cx.listener(move |this, d: &DraggedRows, _, cx| {
                let dir = ops::drop_dir(&row_drop.node.path, row_drop.node.is_dir);
                this.drop_rows(&d.paths, dir, cx);
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.tree_focus.focus(window, cx);
                if !this.tree.selected.contains(&p_menu) {
                    this.tree.selected = [p_menu.clone()].into();
                }
                this.tree.focused = Some(p_menu.clone());
                this.menu = Some((Menu::Tree(Some((p_menu.clone(), is_dir))), ev.position));
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_editor_column(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let tabs: Vec<AnyElement> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let active = self.active == Some(i);
                let name = t.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let group = SharedString::from(format!("tabx-{i}"));
                div()
                    .id(SharedString::from(format!("tab-{}", t.path.display())))
                    .h_full()
                    .max_w(px(200.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .border_r_1()
                    .border_color(border())
                    .text_size(px(12.))
                    .cursor_pointer()
                    .map(|d| if active { d.bg(editor_bg()).text_color(TEXT_PRIMARY) } else { d.text_color(TEXT_MUTED).hover(|d| d.bg(bg_hover())) })
                    .child(file_icon(&t.path, 14.))
                    .when(t.dirty, |d| d.child(div().mr(px(2.)).text_color(TEXT_MUTED).child("•")))
                    .child(div().min_w_0().truncate().when(t.preview, |d| d.italic()).child(name))
                    .child(
                        div()
                            .id(SharedString::from(format!("tabclose-{i}")))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .text_size(px(14.))
                            .text_color(TEXT_MUTED)
                            .group(group.clone())
                            .when(!active, |d| d.opacity(0.))
                            // One hover style (a second one trips gpui's debug assertion).
                            .hover(move |d| if active { d.bg(bg_hover()) } else { d.bg(bg_hover()).opacity(1.) })
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        this.active = Some(i);
                        if ev.click_count() >= 2 {
                            this.tabs[i].preview = false;
                        }
                        let ed = this.tabs[i].editor.clone();
                        ed.update(cx, |e, cx| e.focus(window, cx));
                        this.changed(cx);
                        cx.emit(CodeEvent::Cursor);
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.close_tab(i, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.menu = Some((Menu::Tab(i), ev.position));
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        let tab_bar = div()
            .id("ide-tabs")
            .h(px(30.))
            .flex_none()
            .flex()
            .overflow_x_scroll()
            .bg(bg_primary())
            .border_b_1()
            .border_color(border())
            .children(tabs);

        let body: AnyElement = match self.active.and_then(|i| self.tabs.get(i)) {
            Some(tab) => tab.editor.clone().into_any_element(),
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .bg(editor_bg())
                .text_color(TEXT_MUTED)
                .child(div().text_size(px(48.)).opacity(0.15).child("</>"))
                .child(div().text_size(px(14.)).opacity(0.4).child("Open a file to start editing"))
                .child(div().text_size(px(12.)).opacity(0.3).child("Use the file explorer on the left"))
                .into_any_element(),
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(tab_bar)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().px(px(10.)).py(px(5.)).bg(hexa(0xf14c4c, 0.12)).text_size(px(11.)).text_color(ACCENT_RED).child(e))
            })
            .when_some(self.sftp_status.clone(), |d, (text, err)| {
                let running = self.sftp_running;
                d.child(
                    div()
                        .id("ide-sftp-status")
                        .px(px(10.))
                        .py(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .bg(if err { hexa(0xf14c4c, 0.12) } else { bg_hover() })
                        .text_size(px(11.))
                        .text_color(if err { ACCENT_RED } else { TEXT_MUTED })
                        .child(div().flex_1().min_w_0().truncate().child(text))
                        .child(
                            div()
                                .id("ide-sftp-action")
                                .cursor_pointer()
                                .text_color(TEXT_PRIMARY)
                                .hover(|d| d.underline())
                                .child(if running { "Cancel" } else { "Dismiss" })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if running {
                                        cx.emit(CodeEvent::SftpCancel);
                                    } else {
                                        this.sftp_status = None;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
            .when_some(self.loading.as_ref().map(|(p, ..)| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), |d, name| {
                d.child(div().px(px(10.)).py(px(5.)).bg(bg_hover()).text_size(px(11.)).text_color(TEXT_MUTED).child(format!("Opening {name}…")))
            })
            .when_some(self.active.and_then(|i| self.tabs.get(i)).and_then(|t| t.notice.clone()), |d, n| {
                d.child(div().px(px(10.)).py(px(5.)).bg(hexa(0xe5c07b, 0.10)).text_size(px(11.)).text_color(TEXT_MUTED).child(n))
            })
            .child(div().flex_1().min_h_0().bg(editor_bg()).pt(px(8.)).child(body))
            .into_any_element()
    }

    fn render_menu(&self, menu: Menu, at: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let item = |id: SharedString, label: String, shortcut: Option<&'static str>, danger: bool| {
            div()
                .id(id)
                .pl(px(8.))
                .pr(px(12.))
                .py(px(5.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(if danger { ACCENT_RED } else { TEXT_PRIMARY })
                .cursor_pointer()
                .hover(|d| d.bg(bg_hover()))
                .child(div().w(px(16.)).flex_none())
                .child(div().flex_1().child(label))
                .when_some(shortcut, |d, s| d.child(div().ml(px(16.)).text_size(px(11.)).text_color(TEXT_MUTED).child(s)))
        };
        let sep = || div().mx(px(8.)).my(px(4.)).h(px(1.)).bg(border());
        let mut items: Vec<AnyElement> = Vec::new();
        match menu {
            Menu::Tree(target) => {
                let (clicked, is_dir) = target.unwrap_or_else(|| (self.tree.root.clone(), true));
                let targets = self.targets(&clicked);
                let multi = targets.len() > 1;
                if is_dir {
                    let (a, b) = (clicked.clone(), clicked.clone());
                    items.push(item("m-new-file".into(), "New File".into(), None, false).on_click(cx.listener(move |this, _, window, cx| this.start_inline(Inline::NewFile(a.clone()), window, cx))).into_any_element());
                    items.push(item("m-new-folder".into(), "New Folder".into(), None, false).on_click(cx.listener(move |this, _, window, cx| this.start_inline(Inline::NewFolder(b.clone()), window, cx))).into_any_element());
                    items.push(sep().into_any_element());
                }
                if !multi {
                    let r = clicked.clone();
                    items.push(item("m-rename".into(), "Rename".into(), Some("F2"), false).on_click(cx.listener(move |this, _, window, cx| this.start_inline(Inline::Rename(r.clone()), window, cx))).into_any_element());
                }
                let copy = targets.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n");
                let label = if multi { format!("Copy {} Paths", targets.len()) } else { "Copy Path".into() };
                items.push(item("m-copy".into(), label, None, false).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    this.menu = None;
                    cx.notify();
                })).into_any_element());
                items.push(sep().into_any_element());
                let del = targets.clone();
                let label = if multi { format!("Delete {} Items", targets.len()) } else { "Delete".into() };
                items.push(
                    item("m-delete".into(), label, None, true).on_click(cx.listener(move |this, _, _, cx| this.delete(del.clone(), cx))).into_any_element(),
                );
                if self.sync_on {
                    items.push(sep().into_any_element());
                    let n = if multi { format!(" ({})", targets.len()) } else { String::new() };
                    let (a, b) = (targets.clone(), targets.clone());
                    items.push(
                        item("m-push".into(), format!("SFTP Push{n}"), None, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.sftp(true, a.clone(), cx)))
                            .into_any_element(),
                    );
                    items.push(
                        item("m-pull".into(), format!("SFTP Pull{n}"), None, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.sftp(false, b.clone(), cx)))
                            .into_any_element(),
                    );
                }
                items.push(sep().into_any_element());
                let dir = if is_dir { clicked.clone() } else { clicked.parent().map(Path::to_path_buf).unwrap_or_default() };
                items.push(item("m-refresh".into(), "Refresh".into(), None, false).on_click(cx.listener(move |this, _, _, cx| {
                    this.tree.refresh(&dir);
                    this.menu = None;
                    cx.notify();
                })).into_any_element());
            }
            Menu::Tab(i) => {
                let path = self.tabs.get(i).map(|t| t.path.to_string_lossy().into_owned()).unwrap_or_default();
                items.push(item("t-close".into(), "Close".into(), Some("⌘W"), false).on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.close_tab(i, cx);
                })).into_any_element());
                items.push(item("t-others".into(), "Close Others".into(), None, false).on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.close_where(|j| j == i, cx);
                })).into_any_element());
                items.push(item("t-all".into(), "Close All".into(), None, false).on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.close_where(|_| false, cx);
                })).into_any_element());
                items.push(item("t-right".into(), "Close to the Right".into(), None, false).on_click(cx.listener(move |this, _, _, cx| {
                    this.menu = None;
                    this.close_where(|j| j <= i, cx);
                })).into_any_element());
                items.push(sep().into_any_element());
                items.push(item("t-copy".into(), "Copy Path".into(), None, false).on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                    this.menu = None;
                    cx.notify();
                })).into_any_element());
            }
        }
        deferred(
            anchored().position(at).snap_to_window_with_margin(px(4.)).child(
                div()
                    .id("ide-menu")
                    .child(crate::overlay::recorder(at, 0))
                    .min_w(px(200.))
                    .py(px(4.))
                    .flex()
                    .flex_col()
                    .bg(bg_surface())
                    .border_1()
                    .border_color(border())
                    .rounded(px(6.))
                    .shadow(vec![BoxShadow { color: c(hexa(0, 0.4)), offset: point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(0.), inset: false }])
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .children(items),
            ),
        )
        .with_priority(1)
        .into_any_element()
    }
}

/// `(list_index, depth)` where an inline New File / New Folder row is inserted into `view`.
fn inline_insert_at(view: &[FindRow], root: &Path, inline: Option<&Inline>) -> Option<(usize, usize)> {
    match inline? {
        Inline::NewFile(dir) | Inline::NewFolder(dir) if dir != root => {
            Some(view.iter().position(|r| &r.row.node.path == dir).map_or((0, 0), |i| (i + 1, view[i].row.depth + 1)))
        }
        Inline::NewFile(_) | Inline::NewFolder(_) => Some((0, 0)),
        Inline::Rename(_) => None,
    }
}

/// The `uniform_list` index to scroll into view so an active inline input is mounted and visible.
fn inline_scroll_index(view: &[FindRow], root: &Path, inline: &Inline) -> Option<usize> {
    match inline {
        Inline::NewFile(_) | Inline::NewFolder(_) => inline_insert_at(view, root, Some(inline)).map(|(i, _)| i),
        Inline::Rename(path) => view.iter().position(|r| &r.row.node.path == path),
    }
}

#[cfg(test)]
mod load_tests {
    use std::path::PathBuf;

    use super::{FindRow, Inline, Loaded, NO_WRAP_BYTES, NO_WRAP_LINE, READONLY_LINE, Row, inline_insert_at, inline_scroll_index, load, tree::Node, write_file};

    fn loaded(text: &str) -> Loaded {
        let dir = std::env::temp_dir().join(format!("sg-code-load-{}-{}", std::process::id(), text.len()));
        std::fs::write(&dir, text).unwrap();
        let l = load(&dir, false).unwrap();
        let _ = std::fs::remove_file(&dir);
        l
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_crlf_permissions_and_symlinks() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("run.sh");
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("link.sh");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let buf = sg_editor::Buffer::new("a\r\nb\r\n");
        write_file(&link, &buf).unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "a\r\nb\r\n");
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link stays a link");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "no temporary file is left");
    }

    #[cfg(unix)]
    #[test]
    fn saving_creates_a_private_temp_file_that_follows_no_planted_link() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join("secret.txt");
        std::fs::write(&secret, "keep me").unwrap();
        let target = dir.path().join("notes.txt");
        std::fs::write(&target, "old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        // Links planted at the names the old scheme used, and a plain file in the way.
        std::os::unix::fs::symlink(&secret, dir.path().join(format!(".notes.txt.sg-save-{}", std::process::id()))).unwrap();
        std::fs::write(dir.path().join(".notes.txt.tmp"), "other").unwrap();
        write_file(&target, &sg_editor::Buffer::new("new")).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&secret).unwrap(), "keep me", "the planted link was not followed");
        assert_eq!(std::fs::read_to_string(dir.path().join(".notes.txt.tmp")).unwrap(), "other");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600, "a 0600 file stays 0600");
        let fresh = dir.path().join("fresh.txt");
        write_file(&fresh, &sg_editor::Buffer::new("x")).unwrap();
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o600, "a new file is private");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 5, "no temporary file is left");
    }

    #[test]
    fn loading_off_the_ui_thread_parses_there_too() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("main.rs");
        std::fs::write(&p, "fn main() {}\r\n").unwrap();
        let l = load(&p, true).unwrap();
        assert!(l.highlighter.is_some() && l.language == "rust");
        assert_eq!(l.buffer.to_string(), "fn main() {}\n");
        assert!(load(&p, false).unwrap().highlighter.is_none());
    }

    #[test]
    fn small_files_wrap_and_edit() {
        let l = loaded("fn main() {}\n");
        assert!(l.wrap && !l.plain && l.readonly.is_none());
    }

    #[test]
    fn long_lines_turn_wrap_off_then_read_only() {
        let l = loaded(&"x".repeat(NO_WRAP_LINE + 1));
        assert!(!l.wrap && l.readonly.is_none());
        let l = loaded(&"x".repeat(READONLY_LINE + 1));
        assert!(!l.wrap);
        assert_eq!(l.readonly.as_deref(), Some("Read-only: a line is 100 001 characters long, too long to edit here."));
    }

    #[test]
    fn many_short_lines_past_the_size_turn_wrap_off() {
        let l = loaded(&"short line\n".repeat(NO_WRAP_BYTES / 11 + 1));
        assert!(!l.wrap && l.readonly.is_none() && !l.plain);
    }

    #[test]
    fn inline_row_positions_for_root_subfolder_and_rename() {
        let root = PathBuf::from("/proj");
        let row = |rel: &str, is_dir: bool, depth: usize| FindRow {
            row: Row { depth, node: Node { path: root.join(rel), name: rel.into(), is_dir }, nest_parent: false },
            hits: None,
        };
        let view = vec![
            row("docs", true, 0),
            row("src", true, 0),
            row("src/main.rs", false, 1),
            row("README.md", false, 0),
        ];

        assert_eq!(inline_insert_at(&view, &root, Some(&Inline::NewFile(root.clone()))), Some((0, 0)));
        assert_eq!(inline_scroll_index(&view, &root, &Inline::NewFile(root.clone())), Some(0));

        assert_eq!(inline_insert_at(&view, &root, Some(&Inline::NewFolder(root.join("src")))), Some((2, 1)));
        assert_eq!(inline_scroll_index(&view, &root, &Inline::NewFolder(root.join("src"))), Some(2));

        let rename = Inline::Rename(root.join("README.md"));
        assert_eq!(inline_insert_at(&view, &root, Some(&rename)), None);
        assert_eq!(inline_scroll_index(&view, &root, &rename), Some(3));
    }
}
