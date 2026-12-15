//! The result grid of the Query pane, VS Code / DataGrip-like: painted as one element
//! (`element`), virtualized both ways, with a sticky header and row-number gutter, resizable and
//! auto-fitted columns, cell / range / multi-range selection, copy in several formats, client-side
//! sort, and inline edits staged on top of the server's rows. The data and staging live in
//! `model`; hit testing, selection, sorting and copy formats are plain tested functions in
//! `geom`, `select`, `sort` and `export`.
//!
//! Two index spaces: selection, hit testing and painting use display rows (after a sort); the
//! model, staging and this type's public API (`cell`, `set_cell`, `selected`, events) use model
//! rows, so the pane's value panel and agents never see the sort.

mod element;
mod export;
mod geom;
mod model;
mod select;
mod sort;

pub use model::parse_input;

use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
// Zoom-aware: scales with the whole-window UI zoom (crate::ui).
use crate::ui::px;
use sql_core::{Column, Dialect, ForeignKey, Row, TableRef, Value};
use sql_lang::{EditSource, RowEdit};

use crate::theme::*;
use element::{FONT_SIZE, GridElement, ICON, TYPE_FONT_SIZE, TextCache};
pub use export::Format as CopyFormat;
use geom::{Geom, HEADER_H, Hit, LINK_ZONE, SORT_ZONE};
use model::{GridModel, Kind, ROW_H, RowState, Selection};
use select::{Nav, Ranges};
use sort::{Dir, SortBy};

actions!(query_grid, [SelectAll, CopyCells, CopyWithHeaders, AddRow, DeleteRows, SetNull, OpenValue]);

/// Bound once, on the first grid: the grid's context beats the app's global
/// ⌘N / ⇧⌘N, so these need bindings rather than key-down handling.
struct KeysBound;
impl Global for KeysBound {}

fn bind_keys(cx: &mut App) {
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.set_global(KeysBound);
    const CTX: Option<&str> = Some("QueryGrid");
    cx.bind_keys([
        KeyBinding::new("cmd-a", SelectAll, CTX),
        KeyBinding::new("cmd-c", CopyCells, CTX),
        KeyBinding::new("cmd-shift-c", CopyWithHeaders, CTX),
        KeyBinding::new("cmd-n", AddRow, CTX),
        KeyBinding::new("cmd-backspace", DeleteRows, CTX),
        KeyBinding::new("cmd-delete", DeleteRows, CTX),
        KeyBinding::new("cmd-shift-n", SetNull, CTX),
        KeyBinding::new("shift-enter", OpenValue, CTX),
    ]);
}

/// `SPLITGRID_DEBUG_GRID_PERF=1` prints each prepaint's visible cells and time to stderr.
fn perf_debug() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SPLITGRID_DEBUG_GRID_PERF").is_some_and(|v| v != "0"))
}

pub enum GridEvent {
    /// Pending edits changed (count, for the toolbar's Submit/Revert).
    EditsChanged(usize),
    /// The user clicked the → on a foreign-key cell: open `table` filtered by these column values.
    OpenReference { table: TableRef, filter: Vec<(String, Value)> },
    /// Selected cell changed (model row, col) — the value panel follows it.
    Selected(Option<(usize, usize)>),
}

impl EventEmitter<GridEvent> for ResultGrid {}

/// Text widths for autosizing, from the font's advances (ASCII cached).
struct Measure {
    text: std::sync::Arc<TextSystem>,
    font: FontId,
    ascii: [f32; 128],
}

impl Measure {
    fn new(cx: &App) -> Self {
        let text = cx.text_system().clone();
        let font = text.resolve_font(&font(crate::theme::ui_font()));
        let advance = |ch: char| text.advance(font, gpui_kit::px(FONT_SIZE), ch).map(|s| f32::from(s.width)).unwrap_or(FONT_SIZE * 0.6);
        let ascii = std::array::from_fn(|i| advance(i as u8 as char));
        Measure { text: text.clone(), font, ascii }
    }

    /// Width of `s` at `size` (advances scale linearly with the size).
    fn width(&self, s: &str, size: f32) -> f32 {
        let w: f32 = s
            .chars()
            .map(|ch| match self.ascii.get(ch as usize) {
                Some(w) => *w,
                None => self.text.advance(self.font, gpui_kit::px(FONT_SIZE), ch).map(|s| f32::from(s.width)).unwrap_or(FONT_SIZE),
            })
            .sum();
        w * size / FONT_SIZE
    }
}

struct CellEditor {
    /// Model row (edits go there) and the display row it is drawn on.
    row: usize,
    display: usize,
    col: usize,
    input: Entity<InputState>,
    _sub: Subscription,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    Cells,
    Rows,
    Cols,
    /// `start_x` in unzoomed window-local units.
    Resize { col: usize, start_x: f32, start_w: f32 },
    /// Pointer offset from the thumb's start.
    VBar { grab: f32 },
    HBar { grab: f32 },
}

/// What the pointer rests on, for hover-only marks (FK arrow, sort glyph, scrollbar).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Hover {
    #[default]
    None,
    /// Display row, column.
    Cell(usize, usize),
    Header(usize),
    VBar,
    HBar,
}

/// The grid's window origin and unzoomed size, as of the last prepaint.
#[derive(Clone, Copy, Default)]
struct Frame {
    origin: Point<Pixels>,
    w: f32,
    h: f32,
}

type OpenValueHook = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ResultGrid {
    model: GridModel,
    kinds: Vec<Kind>,
    widths: Vec<f32>,
    /// `model::offsets(&widths)`, kept in step with `widths`.
    offsets: Vec<f32>,
    /// Columns the user sized: autosize leaves them alone.
    resized: Vec<bool>,
    /// Rows the automatic widths have seen so far (up to AUTOSIZE_SAMPLE).
    sampled: usize,
    measure: Measure,
    scroll_x: f32,
    scroll_y: f32,
    frame: Frame,
    /// In display rows.
    selection: Option<Ranges>,
    sort: Option<SortBy>,
    /// Display → model rows while sorted.
    order: Option<Vec<usize>>,
    focus: FocusHandle,
    editor: Option<CellEditor>,
    drag: Option<Drag>,
    /// Where the pointer was last seen during a drag (autoscroll keeps going from there).
    last_pointer: Point<Pixels>,
    autoscroll: Option<Task<()>>,
    hover: Hover,
    menu: Option<Point<Pixels>>,
    text: TextCache,
    dialect: Dialect,
    open_value: Option<OpenValueHook>,
}

impl ResultGrid {
    /// The open context menu, for the browser panes it may cover.
    pub(crate) fn menu_cover(&self) -> Option<crate::overlay::Cover> {
        self.menu.map(crate::overlay::Cover::menu)
    }

    pub fn new(columns: Vec<Column>, cx: &mut Context<Self>) -> Self {
        bind_keys(cx);
        let n = columns.len();
        let mut this = ResultGrid {
            kinds: columns.iter().map(|c| Kind::of(&c.type_name)).collect(),
            model: GridModel::new(columns),
            widths: vec![model::MIN_COL_W; n],
            offsets: Vec::new(),
            resized: vec![false; n],
            sampled: 0,
            measure: Measure::new(cx),
            scroll_x: 0.,
            scroll_y: 0.,
            frame: Frame::default(),
            selection: None,
            sort: None,
            order: None,
            focus: cx.focus_handle(),
            editor: None,
            drag: None,
            last_pointer: Point::default(),
            autoscroll: None,
            hover: Hover::None,
            menu: None,
            text: TextCache::default(),
            dialect: Dialect::Postgres,
            open_value: None,
        };
        this.autosize();
        this
    }

    /// The dialect SQL INSERT copies are written in (Postgres until told).
    pub fn set_dialect(&mut self, dialect: Dialect) {
        self.dialect = dialect;
    }

    /// Called (deferred) when a cell should open in the value panel: ⇧↩, the menu, or ↩ /
    /// double-click on JSON and long text. Without it those cells edit inline when they can.
    pub fn on_open_value(&mut self, f: impl Fn(&mut Window, &mut App) + 'static) {
        self.open_value = Some(Rc::new(f));
    }

    /// A streamed batch. Widths follow the content until AUTOSIZE_SAMPLE rows are in.
    pub fn append_rows(&mut self, rows: Vec<Row>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        self.model.append(rows);
        if self.sampled < model::AUTOSIZE_SAMPLE {
            self.autosize();
        }
        if self.sort.is_some() {
            self.resort();
        }
        cx.notify();
    }

    pub fn row_count(&self) -> usize {
        self.model.row_count()
    }

    pub fn columns(&self) -> &[Column] {
        self.model.columns()
    }

    /// The current (edited) value by model row; None out of range or for a new row's DEFAULT cell.
    pub fn cell(&self, row: usize, col: usize) -> Option<&Value> {
        self.model.cell(row, col)
    }

    /// Make the grid editable (None = read-only). `references`: for a result column index, the FK it belongs to.
    pub fn set_edit_source(&mut self, source: Option<EditSource>, references: Vec<(usize, ForeignKey)>, cx: &mut Context<Self>) {
        let before = self.model.pending_count();
        self.model.set_source(source, references);
        self.editor = None;
        self.after_rows_changed(cx);
        if before != self.model.pending_count() {
            self.edits_changed(cx);
        }
        // Key/link icons change the header widths.
        self.sampled = 0;
        self.autosize();
        cx.notify();
    }

    pub fn pending_edits(&self) -> Vec<RowEdit> {
        self.model.pending_edits()
    }

    pub fn revert(&mut self, cx: &mut Context<Self>) {
        self.model.revert();
        self.editor = None;
        self.after_rows_changed(cx);
        self.edits_changed(cx);
    }

    /// After a successful submit: staged values become the base, deleted rows go, inserted rows stay.
    pub fn commit_edits(&mut self, cx: &mut Context<Self>) {
        self.model.commit();
        self.editor = None;
        self.after_rows_changed(cx);
        self.edits_changed(cx);
    }

    pub fn add_row(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.model.add_row() else { return };
        self.after_rows_changed(cx);
        let col = (0..self.model.columns().len()).find(|&c| self.model.column_editable(c)).unwrap_or(0);
        // New rows stay at the bottom whatever the sort: display row = model row.
        self.set_active((row, col), false, cx);
        self.edits_changed(cx);
    }

    pub fn delete_selected_rows(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = &self.selection else { return };
        let mut rows: Vec<usize> = sel.rows().into_iter().map(|r| self.model_row(r)).collect();
        // Highest first: dropping a new row shifts the ones after it.
        rows.sort_unstable_by(|a, b| b.cmp(a));
        let mut changed = false;
        for r in rows {
            changed |= self.model.delete_rows(r..=r);
        }
        if changed {
            self.editor = None;
            self.after_rows_changed(cx);
            self.edits_changed(cx);
        }
    }

    /// Used by the value panel (model row); ignored for read-only cells.
    pub fn set_cell(&mut self, row: usize, col: usize, value: Value, cx: &mut Context<Self>) {
        if self.model.set(row, col, value) {
            self.edits_changed(cx);
        }
    }

    /// The active cell as (model row, col).
    pub fn selected(&self) -> Option<(usize, usize)> {
        self.selection.as_ref().map(|s| {
            let (r, c) = s.active();
            (self.model_row(r), c)
        })
    }

    /// TSV to the clipboard, without headers.
    pub fn copy_selection(&self, cx: &mut App) {
        self.copy_as(CopyFormat::Tsv, cx);
    }

    /// The selection (union of its rows × union of its columns) to the clipboard in `format`.
    pub fn copy_as(&self, format: CopyFormat, cx: &mut App) {
        if let Some(text) = self.selection_text(format) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn selection_text(&self, format: CopyFormat) -> Option<String> {
        let sel = self.selection.as_ref()?;
        let n = self.model.row_count();
        let rows: Vec<usize> = sel.rows().into_iter().filter(|&r| r < n).map(|r| self.model_row(r)).collect();
        let cols = sel.cols();
        let block = export::Block { columns: self.model.columns(), rows: &rows, cols: &cols, cell: |r: usize, c: usize| self.model.cell(r, c) };
        Some(block.format(format, self.model.source_table(), self.dialect))
    }

    /// Sorts by `col` (None: back to the server's order), keeping the active cell on its row.
    pub fn sort_by(&mut self, sort: Option<SortBy>, cx: &mut Context<Self>) {
        let active = self.selection.as_ref().map(|s| (self.model_row(s.active().0), s.active().1));
        self.sort = sort;
        self.resort();
        if let Some((m, c)) = active {
            let d = self.order.as_ref().and_then(|o| o.iter().position(|&x| x == m)).unwrap_or(m);
            self.selection = Some(Ranges::cell(d, c));
            self.reveal((d, c));
        }
        cx.notify();
    }

    fn set_null(&mut self, cx: &mut Context<Self>) {
        let Some(sel) = self.selection.clone() else { return };
        let mut changed = false;
        for s in sel.all() {
            for r in s.rows() {
                let m = self.model_row(r);
                for c in s.cols() {
                    changed |= self.model.set(m, c, Value::Null);
                }
            }
        }
        if changed {
            self.edits_changed(cx);
        }
    }

    fn edits_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(GridEvent::EditsChanged(self.model.pending_count()));
        cx.notify();
    }

    /// Rows came or went (or their values settled): re-sort and keep the selection inside the grid.
    fn after_rows_changed(&mut self, cx: &mut Context<Self>) {
        self.resort();
        let sel = self.selection.as_ref().and_then(|s| s.clamp(self.model.row_count(), self.model.columns().len()));
        self.select(sel, cx);
    }

    // ── Sort ────────────────────────────────────────────────────────────────

    fn model_row(&self, display: usize) -> usize {
        self.order.as_ref().and_then(|o| o.get(display).copied()).unwrap_or(display)
    }

    fn resort(&mut self) {
        self.order = self.sort.map(|s| {
            let keys: Vec<sort::Key> = (0..self.model.base_count()).map(|r| sort::Key::of(self.model.cell(r, s.col))).collect();
            sort::order(&keys, s.dir, self.model.row_count())
        });
    }

    // ── Widths ──────────────────────────────────────────────────────────────

    fn header_width(&self, col: usize) -> f32 {
        let c = &self.model.columns()[col];
        let icons = [self.model.is_key_column(col), self.model.foreign_key(col).is_some()].iter().filter(|&&b| b).count() as f32;
        // Header names are semibold: a touch wider than the regular advances. Room for the sort glyph.
        self.measure.width(&c.name, FONT_SIZE) * 1.1 + 6. + self.measure.width(&c.type_name, TYPE_FONT_SIZE) * 1.05 + icons * (ICON + 4.) + SORT_ZONE + 6.
    }

    fn fit_width(&self, col: usize, rows: impl Iterator<Item = usize>) -> f32 {
        let link = if self.model.foreign_key(col).is_some() { LINK_ZONE } else { 0. };
        let cells = rows.filter_map(|r| self.model.cell(r, col)).map(|v| self.measure.width(&model::cell_text(v), FONT_SIZE) + link);
        model::auto_width(self.header_width(col), cells)
    }

    fn autosize(&mut self) {
        let from = self.sampled;
        let upto = self.model.row_count().min(model::AUTOSIZE_SAMPLE);
        if from > 0 && upto <= from {
            return;
        }
        for col in 0..self.widths.len() {
            if !self.resized[col] {
                if from == 0 {
                    self.widths[col] = self.fit_width(col, 0..upto);
                } else {
                    let delta = self.fit_width(col, from..upto);
                    self.widths[col] = self.widths[col].max(delta);
                }
            }
        }
        self.sampled = upto;
        self.offsets = model::offsets(&self.widths);
    }

    /// Double-click on a header edge: fit to the sample and the rows on screen.
    fn fit_column(&mut self, col: usize) {
        let g = self.geom();
        let visible = model::visible_rows(g.scroll_y, g.body_h(), g.rows);
        let sample = 0..self.model.row_count().min(model::AUTOSIZE_SAMPLE);
        let rows: Vec<usize> = sample.chain(visible.map(|r| self.model_row(r))).collect();
        let w = self.fit_width(col, rows.into_iter());
        self.set_width(col, w);
    }

    fn set_width(&mut self, col: usize, w: f32) {
        self.widths[col] = w.max(model::MIN_COL_W);
        self.resized[col] = true;
        self.offsets = model::offsets(&self.widths);
    }

    // ── Geometry ────────────────────────────────────────────────────────────

    fn geom_with<'a>(&self, offsets: &'a [f32]) -> Geom<'a> {
        let rows = self.model.row_count();
        Geom { w: self.frame.w, h: self.frame.h, gutter: geom::gutter_width(rows), scroll_x: self.scroll_x, scroll_y: self.scroll_y, rows, offsets }
    }

    fn geom(&self) -> Geom<'_> {
        self.geom_with(&self.offsets)
    }

    fn clamp_scroll(&mut self) {
        let (mx, my) = self.geom().max_scroll();
        self.scroll_x = self.scroll_x.clamp(0., mx);
        self.scroll_y = self.scroll_y.clamp(0., my);
    }

    /// A window position in unzoomed grid-local units.
    fn local(&self, p: Point<Pixels>) -> (f32, f32) {
        (crate::ui::unpx(p.x - self.frame.origin.x), crate::ui::unpx(p.y - self.frame.origin.y))
    }

    /// Scrolls the display cell into view.
    fn reveal(&mut self, (row, col): (usize, usize)) {
        let g = self.geom();
        let (bw, bh) = (g.view_w(), g.view_h());
        self.scroll_y = model::scroll_into_view(self.scroll_y, row as f32 * ROW_H, (row + 1) as f32 * ROW_H, bh);
        if col + 1 < self.offsets.len() {
            self.scroll_x = model::scroll_into_view(self.scroll_x, self.offsets[col], self.offsets[col + 1], bw);
        }
        self.clamp_scroll();
    }

    fn page_rows(&self) -> usize {
        ((self.geom().view_h() / ROW_H) as usize).saturating_sub(1).max(1)
    }

    // ── Selection ───────────────────────────────────────────────────────────

    fn select(&mut self, sel: Option<Ranges>, cx: &mut Context<Self>) {
        self.update_selection(|s| *s = sel, cx);
    }

    /// Changes the selection and tells the pane when the active cell moved.
    fn update_selection(&mut self, f: impl FnOnce(&mut Option<Ranges>), cx: &mut Context<Self>) {
        let before = self.selected();
        f(&mut self.selection);
        if self.selected() != before {
            cx.emit(GridEvent::Selected(self.selected()));
        }
        cx.notify();
    }

    /// Moves the active cell (extending the primary range with shift) and scrolls to it.
    fn set_active(&mut self, cell: (usize, usize), extend: bool, cx: &mut Context<Self>) {
        self.update_selection(
            |sel| match sel {
                Some(s) if extend => s.set_primary(Selection { anchor: s.primary().anchor, active: cell }),
                _ => *sel = Some(Ranges::cell(cell.0, cell.1)),
            },
            cx,
        );
        self.reveal(cell);
    }

    /// Whole rows from the anchor (shift), added (⌘) or alone; the active cell in the first column.
    fn click_rows(&mut self, row: usize, m: Modifiers, cx: &mut Context<Self>) {
        let last = self.model.columns().len().saturating_sub(1);
        let range = |a: usize| Selection { anchor: (a, last), active: (row, 0) };
        self.update_selection(
            |sel| match sel {
                Some(s) if m.shift => s.set_primary(range(s.primary().anchor.0)),
                Some(s) if m.platform => s.add(range(row)),
                _ => *sel = Some(Ranges::single(range(row))),
            },
            cx,
        );
    }

    fn click_cols(&mut self, col: usize, m: Modifiers, cx: &mut Context<Self>) {
        let Some(last) = self.model.row_count().checked_sub(1) else { return };
        let range = |a: usize| Selection { anchor: (last, a), active: (0, col) };
        self.update_selection(
            |sel| match sel {
                Some(s) if m.shift => s.set_primary(range(s.primary().anchor.1)),
                Some(s) if m.platform => s.add(range(col)),
                _ => *sel = Some(Ranges::single(range(col))),
            },
            cx,
        );
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let (rows, cols) = (self.model.row_count(), self.model.columns().len());
        if rows > 0 && cols > 0 {
            self.select(Some(Ranges::single(Selection { anchor: (rows - 1, cols - 1), active: (0, 0) })), cx);
        }
    }

    // ── Editing ─────────────────────────────────────────────────────────────

    /// ↩ / double-click: JSON and long text open in the value panel (when the pane offers it),
    /// anything else edits inline when the cell is editable.
    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col)) = self.selected() else { return };
        let value = self.model.cell(row, col);
        let inline = self.model.column_editable(col) && self.model.row_state(row) != RowState::Deleted && model::edit_text(value).is_some();
        if self.open_value.is_some() && (model::wants_panel(value) || !inline) {
            self.open_value_panel(window, cx);
        } else {
            self.begin_edit(None, window, cx);
        }
    }

    fn open_value_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.open_value.clone() else { return };
        self.menu = None;
        cx.defer_in(window, move |_, window, cx| f(window, cx));
    }

    /// Opens the inline editor on the active cell, with `typed` replacing the
    /// value (typing starts an edit) or the value itself (Enter, double-click).
    fn begin_edit(&mut self, typed: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sel) = &self.selection else { return };
        let (display, col) = sel.active();
        let row = self.model_row(display);
        if !self.model.column_editable(col) || self.model.row_state(row) == RowState::Deleted {
            return;
        }
        let Some(text) = typed.or_else(|| model::edit_text(self.model.cell(row, col))) else { return };
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.commit_edit(None, window, cx),
            InputEvent::Blur => this.commit_edit(None, window, cx),
            _ => {}
        });
        self.menu = None;
        self.editor = Some(CellEditor { row, display, col, input, _sub: sub });
        self.reveal((display, col));
        cx.notify();
    }

    /// Stages the editor's text, then moves by `step` (Tab) and returns focus to the grid.
    fn commit_edit(&mut self, step: Option<Nav>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.take() else { return };
        let text = ed.input.read(cx).value();
        let original = self.model.original(ed.row, ed.col).cloned();
        let value = model::parse_input(&text, &self.model.columns()[ed.col].type_name, original.as_ref());
        // An untouched DEFAULT cell of a new row stays DEFAULT when nothing was typed.
        let untouched_default = self.model.cell(ed.row, ed.col).is_none() && text.is_empty();
        if !untouched_default && self.model.set(ed.row, ed.col, value) {
            self.edits_changed(cx);
        }
        if let Some(nav) = step {
            self.navigate(nav, false, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.take().is_some() {
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    // ── Keyboard ────────────────────────────────────────────────────────────

    fn navigate(&mut self, nav: Nav, extend: bool, cx: &mut Context<Self>) {
        let (rows, cols) = (self.model.row_count(), self.model.columns().len());
        if rows == 0 || cols == 0 {
            return;
        }
        let at = self.selection.as_ref().map_or((0, 0), Ranges::active);
        let to = select::step(at, nav, rows, cols, self.page_rows());
        self.set_active(to, extend, cx);
    }

    /// While a cell is being edited, Esc / Tab / Enter belong to the grid, not
    /// the inline input (which would swallow Esc and Tab): caught in the capture phase.
    fn on_edit_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_none() {
            return;
        }
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => self.cancel_edit(window, cx),
            "tab" => self.commit_edit(Some(if k.modifiers.shift { Nav::Prev } else { Nav::Next }), window, cx),
            "enter" if !k.modifiers.shift => self.commit_edit(None, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// A click anywhere in the grid but the edited cell ends the edit first (staging it).
    fn end_edit_on_click(&mut self, cell: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.as_ref().is_some_and(|e| Some((e.display, e.col)) != cell) {
            self.commit_edit(None, window, cx);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() {
            return;
        }
        let k = &ev.keystroke;
        let m = k.modifiers;
        if let Some(nav) = select::nav_for(&k.key, m.platform, m.control, m.shift) {
            self.menu = None;
            self.navigate(nav, m.shift && !matches!(nav, Nav::Next | Nav::Prev), cx);
            cx.stop_propagation();
            return;
        }
        match k.key.as_str() {
            "enter" | "f2" if !m.platform && !m.shift => self.activate(window, cx),
            "escape" if self.menu.is_some() => {
                self.menu = None;
                cx.notify();
            }
            "escape" => {
                if let Some(s) = &self.selection {
                    let (r, c) = s.active();
                    self.select(Some(Ranges::cell(r, c)), cx);
                }
            }
            _ => match k.key_char.as_ref().filter(|ch| !m.platform && !m.control && !m.function && !ch.chars().any(char::is_control)) {
                Some(ch) => self.begin_edit(Some(ch.clone()), window, cx),
                None => return,
            },
        }
        cx.stop_propagation();
    }

    // ── Mouse ───────────────────────────────────────────────────────────────

    fn on_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let (x, y) = self.local(ev.position);
        let hit = self.geom().hit(x, y);
        let cell = match hit {
            Hit::Cell { row, col, .. } => Some((row, col)),
            _ => None,
        };
        self.end_edit_on_click(cell, window, cx);
        if self.editor.is_some() {
            return; // a click inside the edited cell
        }
        self.focus.focus(window, cx);
        let right = ev.button == MouseButton::Right;
        let m = ev.modifiers;
        let rows = self.model.row_count();
        match hit {
            Hit::Corner => self.select_all(cx),
            Hit::Resize(c) if !right => {
                if ev.click_count == 2 {
                    self.fit_column(c);
                    self.drag = None;
                } else {
                    self.drag = Some(Drag::Resize { col: c, start_x: x, start_w: self.widths[c] });
                }
            }
            Hit::Sort(c) if !right => self.sort_by(sort::cycle(self.sort, c), cx),
            Hit::Header(c) | Hit::Sort(c) | Hit::Resize(c) => {
                if right {
                    if !self.selection.as_ref().is_some_and(|s| s.whole_col(c, rows)) {
                        self.click_cols(c, Modifiers::default(), cx);
                    }
                    self.menu = Some(ev.position);
                } else {
                    self.click_cols(c, m, cx);
                    self.drag = Some(Drag::Cols);
                }
            }
            Hit::Gutter(r) => {
                let cols = self.model.columns().len();
                if right {
                    if !self.selection.as_ref().is_some_and(|s| s.whole_row(r, cols)) {
                        self.click_rows(r, Modifiers::default(), cx);
                    }
                    self.menu = Some(ev.position);
                } else {
                    self.click_rows(r, m, cx);
                    self.drag = Some(Drag::Rows);
                }
            }
            Hit::Cell { row, col, x_in } => {
                let mrow = self.model_row(row);
                let on_link = self.model.foreign_key(col).is_some()
                    && self.model.cell(mrow, col).is_some_and(|v| !v.is_null())
                    && x_in >= self.widths[col] - LINK_ZONE - model::CELL_PAD_X / 2.;
                if right {
                    if !self.selection.as_ref().is_some_and(|s| s.contains(row, col)) {
                        self.set_active((row, col), false, cx);
                    }
                    self.menu = Some(ev.position);
                } else if on_link && m == Modifiers::default() {
                    self.set_active((row, col), false, cx);
                    self.open_reference(mrow, col, cx);
                } else if m.platform {
                    self.update_selection(
                        |sel| match sel {
                            Some(s) => s.add(Selection::cell(row, col)),
                            None => *sel = Some(Ranges::cell(row, col)),
                        },
                        cx,
                    );
                    self.drag = Some(Drag::Cells);
                } else if m.shift {
                    self.set_active((row, col), true, cx);
                    self.drag = Some(Drag::Cells);
                } else {
                    self.set_active((row, col), false, cx);
                    if ev.click_count == 2 {
                        self.activate(window, cx);
                    } else {
                        self.drag = Some(Drag::Cells);
                    }
                }
            }
            Hit::VThumb { grab } => self.drag = Some(Drag::VBar { grab }),
            Hit::HThumb { grab } => self.drag = Some(Drag::HBar { grab }),
            Hit::VTrack { at } => {
                let g = self.geom();
                let len = g.vthumb().map_or(0., |(_, l)| l);
                self.scroll_y = g.scroll_y_for(at - len / 2.);
                self.drag = Some(Drag::VBar { grab: len / 2. });
            }
            Hit::HTrack { at } => {
                let g = self.geom();
                let len = g.hthumb().map_or(0., |(_, l)| l);
                self.scroll_x = g.scroll_x_for(at - len / 2.);
                self.drag = Some(Drag::HBar { grab: len / 2. });
            }
            Hit::Empty => {}
        }
        if self.drag.is_some() {
            self.last_pointer = ev.position;
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Hover marks; only a change of what is under the pointer repaints.
    fn on_hover_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (x, y) = self.local(ev.position);
        let hover = match self.geom().hit(x, y) {
            Hit::Cell { row, col, .. } => Hover::Cell(row, col),
            Hit::Header(c) | Hit::Sort(c) => Hover::Header(c),
            Hit::VThumb { .. } | Hit::VTrack { .. } => Hover::VBar,
            Hit::HThumb { .. } | Hit::HTrack { .. } => Hover::HBar,
            _ => Hover::None,
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    /// Follows a drag (registered window-wide by the element while one is on).
    fn drag_move(&mut self, pos: Point<Pixels>, pressed: Option<MouseButton>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if pressed != Some(MouseButton::Left) {
            self.end_drag(cx);
            return;
        }
        self.last_pointer = pos;
        let (x, y) = self.local(pos);
        let g = self.geom();
        match drag {
            Drag::Resize { col, start_x, start_w } => self.set_width(col, start_w + x - start_x),
            Drag::VBar { grab } => self.scroll_y = g.scroll_y_for(y - HEADER_H - grab),
            Drag::HBar { grab } => self.scroll_x = g.scroll_x_for(x - g.gutter - grab),
            Drag::Cells | Drag::Rows | Drag::Cols => {
                self.drag_select(x, y, drag, cx);
                self.ensure_autoscroll(cx);
            }
        }
        self.clamp_scroll();
        cx.notify();
    }

    /// Moves the primary range's active end to the cell under (x, y), clamped into the grid.
    fn drag_select(&mut self, x: f32, y: f32, drag: Drag, cx: &mut Context<Self>) {
        let g = self.geom();
        let Some(cell) = g.cell_clamped(g.content_at(x, y)) else { return };
        let active = match drag {
            Drag::Rows => (cell.0, 0),
            Drag::Cols => (0, cell.1),
            _ => cell,
        };
        if self.selection.as_ref().is_some_and(|s| s.active() != active) {
            self.update_selection(|sel| sel.iter_mut().for_each(|s| s.set_primary(Selection { anchor: s.primary().anchor, active })), cx);
        }
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.autoscroll = None;
        cx.notify();
    }

    /// While a selection drag is past the body's edges, scrolls toward them every frame.
    fn ensure_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.autoscroll.is_some() || self.autoscroll_delta() == (0., 0.) {
            return;
        }
        self.autoscroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let go = this.update(cx, |this, cx| this.autoscroll_step(cx)).unwrap_or(false);
                if !go {
                    let _ = this.update(cx, |this, _| this.autoscroll = None);
                    return;
                }
            }
        }));
    }

    fn autoscroll_delta(&self) -> (f32, f32) {
        let (x, y) = self.local(self.last_pointer);
        let g = self.geom();
        let dx = geom::edge_speed(x - g.w) - geom::edge_speed(g.gutter - x);
        let dy = geom::edge_speed(y - g.h) - geom::edge_speed(HEADER_H - y);
        match self.drag {
            Some(Drag::Rows) => (0., dy),
            Some(Drag::Cols) => (dx, 0.),
            Some(Drag::Cells) => (dx, dy),
            _ => (0., 0.),
        }
    }

    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let (dx, dy) = self.autoscroll_delta();
        let Some(drag) = self.drag.filter(|_| (dx, dy) != (0., 0.)) else { return false };
        self.scroll_x += dx;
        self.scroll_y += dy;
        self.clamp_scroll();
        let (x, y) = self.local(self.last_pointer);
        self.drag_select(x, y, drag, cx);
        cx.notify();
        true
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(px(ROW_H));
        let (mut dx, mut dy) = (crate::ui::unpx(d.x), crate::ui::unpx(d.y));
        if ev.modifiers.shift && dx == 0. {
            (dx, dy) = (dy, 0.);
        }
        self.scroll_x -= dx;
        self.scroll_y -= dy;
        self.clamp_scroll();
        if let Some(drag @ (Drag::Cells | Drag::Rows | Drag::Cols)) = self.drag {
            let (x, y) = self.local(self.last_pointer);
            self.drag_select(x, y, drag, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn open_reference(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        if let Some((table, filter)) = self.model.reference(row, col) {
            cx.emit(GridEvent::OpenReference { table, filter });
        }
    }
}

impl Render for ResultGrid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.editor.as_ref().map(|e| self.render_editor(e, cx));
        let menu = self.menu.map(|at| self.render_menu(at, cx));
        div()
            .id("query-result-grid")
            .key_context("QueryGrid")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(crate::theme::ui_font())
            .text_size(px(FONT_SIZE))
            .text_color(TEXT_PRIMARY)
            .capture_key_down(cx.listener(Self::on_edit_key))
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll(cx.listener(Self::on_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_down))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_hover_move(ev, cx)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.hover != Hover::None {
                    this.hover = Hover::None;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &CopyCells, _, cx| this.copy_as(CopyFormat::Tsv, cx)))
            .on_action(cx.listener(|this, _: &CopyWithHeaders, _, cx| this.copy_as(CopyFormat::TsvHeaders, cx)))
            .on_action(cx.listener(|this, _: &AddRow, _, cx| this.add_row(cx)))
            .on_action(cx.listener(|this, _: &DeleteRows, _, cx| this.delete_selected_rows(cx)))
            .on_action(cx.listener(|this, _: &SetNull, _, cx| this.set_null(cx)))
            .on_action(cx.listener(|this, _: &OpenValue, window, cx| this.open_value_panel(window, cx)))
            .child(GridElement { view: cx.entity() })
            .children(editor)
            .children(menu)
    }
}

impl ResultGrid {
    /// The inline editor over its cell, clipped to the body.
    fn render_editor(&self, e: &CellEditor, cx: &mut Context<Self>) -> AnyElement {
        let g = self.geom();
        let x = self.offsets.get(e.col).copied().unwrap_or(0.) - self.scroll_x;
        let y = e.display as f32 * ROW_H - self.scroll_y;
        let w = self.widths.get(e.col).copied().unwrap_or(0.);
        div()
            .absolute()
            .left(px(g.gutter))
            .top(px(HEADER_H))
            .w(px(g.body_w()))
            .h(px(g.body_h()))
            .overflow_hidden()
            .child(
                div()
                    .id("query-grid-editor")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(ROW_H))
                    .flex()
                    .items_center()
                    .bg(bg_primary())
                    .border_1()
                    .border_color(ACCENT)
                    .occlude()
                    // A click outside the grid (the console, the tree…) ends the edit too.
                    .on_mouse_down_out(cx.listener(|this, _, window, cx| this.commit_edit(None, window, cx)))
                    .child(Input::new(&e.input).appearance(false).xsmall()),
            )
            .into_any_element()
    }

    fn render_menu(&self, at: Point<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let item = |id: &'static str, label: &'static str, keys: &'static str, enabled: bool| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(5.))
                .rounded(px(4.))
                .flex()
                .gap(px(16.))
                .text_size(px(FONT_SIZE))
                .text_color(if enabled { TEXT_PRIMARY } else { TEXT_MUTED })
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(bg_hover())))
                .child(div().flex_1().child(label))
                .child(div().text_color(TEXT_MUTED).child(keys))
        };
        let act = |f: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                this.menu = None;
                f(this, window, cx);
                cx.notify();
            })
        };
        let sep = || div().my(px(3.)).h(px(1.)).bg(BORDER_SUBTLE);
        let editable = self.model.editable();
        let cells_editable = self.selection.as_ref().is_some_and(|s| s.cols().into_iter().any(|c| self.model.column_editable(c)));
        let col = self.selection.as_ref().map(|s| s.active().1);
        let sorted_here = col.is_some() && self.sort.map(|s| s.col) == col;
        let has_panel = self.open_value.is_some();
        deferred(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .id("query-grid-menu")
                        .child(crate::overlay::recorder(at, 0))
                        .min_w(px(210.))
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .bg(bg_surface())
                        .border_1()
                        .border_color(border())
                        .rounded(px(6.))
                        .shadow(vec![BoxShadow {
                            color: c(hexa(0, 0.4)),
                            offset: point(px(0.), px(4.)),
                            blur_radius: px(16.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                        .child(item("qg-copy", "Copy", "⌘C", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::Tsv, cx))))
                        .child(item("qg-copy-h", "Copy with headers", "⇧⌘C", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::TsvHeaders, cx))))
                        .child(item("qg-copy-csv", "Copy as CSV", "", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::Csv, cx))))
                        .child(item("qg-copy-json", "Copy as JSON", "", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::Json, cx))))
                        .child(item("qg-copy-sql", "Copy as SQL INSERT", "", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::SqlInsert, cx))))
                        .child(item("qg-copy-md", "Copy as Markdown", "", true).on_click(act(|this, _, cx| this.copy_as(CopyFormat::Markdown, cx))))
                        .child(sep())
                        .child(item("qg-sort-asc", "Sort ascending", "", col.is_some()).on_click(act(|this, _, cx| {
                            if let Some(c) = this.selection.as_ref().map(|s| s.active().1) {
                                this.sort_by(Some(SortBy { col: c, dir: Dir::Asc }), cx);
                            }
                        })))
                        .child(item("qg-sort-desc", "Sort descending", "", col.is_some()).on_click(act(|this, _, cx| {
                            if let Some(c) = this.selection.as_ref().map(|s| s.active().1) {
                                this.sort_by(Some(SortBy { col: c, dir: Dir::Desc }), cx);
                            }
                        })))
                        .when(self.sort.is_some(), |d| {
                            d.child(item("qg-sort-none", if sorted_here { "Clear sort" } else { "Clear sort (other column)" }, "", true).on_click(act(|this, _, cx| this.sort_by(None, cx))))
                        })
                        .when(has_panel, |d| d.child(item("qg-value", "Open in value panel", "⇧↩", true).on_click(act(Self::open_value_panel))))
                        .when(editable, |d| {
                            d.child(sep())
                                .child(item("qg-null", "Set NULL", "⇧⌘N", cells_editable).when(cells_editable, |d| d.on_click(act(|this, _, cx| this.set_null(cx)))))
                                .child(item("qg-add", "Add row", "⌘N", true).on_click(act(|this, _, cx| this.add_row(cx))))
                                .child(item("qg-del", "Delete row(s)", "⌘⌫", true).on_click(act(|this, _, cx| this.delete_selected_rows(cx))))
                        }),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    //! The model under a sort: staging stays keyed by model rows.
    use super::model::{GridModel, RowState};
    use super::sort::{self, Dir, Key};
    use sql_core::{Column, TableRef, Value};
    use sql_lang::{EditSource, RowEdit};

    fn grid() -> GridModel {
        let col = |n: &str, t: &str| Column { name: n.into(), type_name: t.into(), origin: None };
        let mut m = GridModel::new(vec![col("id", "int4"), col("name", "text")]);
        m.append((1..=4).map(|i| vec![Value::Int(i), Value::Text(format!("n{}", 5 - i))]).collect());
        m.set_source(
            Some(EditSource { table: TableRef::new(None, "t"), key_columns: vec!["id".into()], column_map: vec![Some("id".into()), Some("name".into())] }),
            Vec::new(),
        );
        m
    }

    fn order(m: &GridModel, col: usize, dir: Dir) -> Vec<usize> {
        let keys: Vec<Key> = (0..m.base_count()).map(|r| Key::of(m.cell(r, col))).collect();
        sort::order(&keys, dir, m.row_count())
    }

    #[test]
    fn edits_through_a_sorted_view_key_the_right_rows() {
        let mut m = grid();
        let o = order(&m, 1, Dir::Asc); // n1..n4 → ids 4,3,2,1
        assert_eq!(o, vec![3, 2, 1, 0]);
        // Display row 0 is model row 3 (id 4).
        m.set(o[0], 1, Value::Text("x".into()));
        assert_eq!(m.pending_edits(), vec![RowEdit::Update { key: vec![("id".into(), Value::Int(4))], set: vec![("name".into(), Value::Text("x".into()))] }]);
    }

    #[test]
    fn sorted_delete_then_commit_drops_the_right_rows() {
        let mut m = grid();
        let o = order(&m, 0, Dir::Desc); // ids 4,3,2,1
        let mut rows: Vec<usize> = [0, 1].iter().map(|&d| o[d]).collect();
        rows.sort_unstable_by(|a, b| b.cmp(a));
        for r in rows {
            m.delete_rows(r..=r);
        }
        assert_eq!(m.row_state(3), RowState::Deleted);
        assert_eq!(m.row_state(2), RowState::Deleted);
        m.commit();
        assert_eq!(m.row_count(), 2);
        assert_eq!((m.cell(0, 0), m.cell(1, 0)), (Some(&Value::Int(1)), Some(&Value::Int(2))));
    }

    #[test]
    fn new_rows_stay_at_the_bottom_of_a_sort() {
        let mut m = grid();
        let r = m.add_row().unwrap();
        m.set(r, 1, Value::Text("a".into()));
        let o = order(&m, 1, Dir::Asc);
        assert_eq!(o.last(), Some(&r));
        assert_eq!(o.len(), 5);
    }
}
