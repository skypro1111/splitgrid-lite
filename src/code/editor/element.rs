//! The editor's element: lays out and paints only the visible display rows (gutter, text, selections, carets,
//! find matches, indent guides, brackets, folds), the minimap and the scrollbar, and registers the IME input
//! handler. Per-frame work is proportional to the visible rows; shaped lines are cached by their text and runs.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::*;
use sg_editor::DisplayRow;
use sg_editor::buffer::text_width;

use super::layout::{self, MINIMAP_COL, MINIMAP_ROW, MINIMAP_WIDTH, SCROLLBAR_WIDTH};
use super::row_text::{self, LONG_ROW, RowText};
use super::{CodeEditor, Frame};

/// Styles are asked of the highlighter in one piece up to this many bytes, else row window by row window.
const STYLE_SPAN: usize = 256 * 1024;
/// Find matches are drawn when the visible text is at most this long.
const FIND_SPAN: usize = 4 * 1024 * 1024;
/// Blank lines look this far for the indent of their neighbours.
const BLANK_SCAN: usize = 64;

type Styles = Rc<Vec<(Range<usize>, Hsla)>>;
/// Minimap blocks: (column, row offset, columns, colour).
type Blocks = Rc<Vec<(usize, usize, usize, Hsla)>>;
type StylesKey = (u64, u64, Range<usize>);
type MinimapKey = (u64, u64, usize, usize, usize);

/// Shaped lines and styles kept between frames.
#[derive(Default)]
pub(crate) struct Cache {
    lines: HashMap<u64, ShapedLine>,
    prev: HashMap<u64, ShapedLine>,
    /// (highlight generation, buffer version, range) → styles.
    styles: Option<(StylesKey, Styles)>,
    /// (generation, version, first minimap row, rows, cols) → blocks (x col, row offset, cols, colour).
    minimap: Option<(MinimapKey, Blocks)>,
}

impl Cache {
    pub fn clear(&mut self) {
        *self = Cache::default();
    }

    fn shaped(&mut self, key: u64, make: impl FnOnce() -> ShapedLine) -> ShapedLine {
        if let Some(l) = self.lines.get(&key) {
            return l.clone();
        }
        let l = self.prev.remove(&key).unwrap_or_else(make);
        self.lines.insert(key, l.clone());
        l
    }

    /// Lines not used this frame are dropped after the next.
    fn end_frame(&mut self) {
        self.prev = std::mem::take(&mut self.lines);
    }
}

pub(crate) struct EditorElement {
    pub view: Entity<CodeEditor>,
}

/// What prepaint computed for paint.
pub(crate) struct Paint {
    frame: Frame,
    bg: Hsla,
    /// Behind the text (clipped to the text area): current line, selections, matches, guides, brackets.
    under: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    /// Over the text: fold markers, carets, the IME underline.
    over: Vec<PaintQuad>,
    over_text: Vec<(Point<Pixels>, ShapedLine)>,
    gutter_quads: Vec<PaintQuad>,
    numbers: Vec<(Point<Pixels>, ShapedLine)>,
    chevrons: Vec<(Bounds<Pixels>, bool)>,
    chevron_color: Hsla,
    side: Vec<PaintQuad>,
    focused: bool,
    caret: Option<Bounds<Pixels>>,
}

fn h(c: Rgba) -> Hsla {
    c.into()
}

fn key_of(text: &str, runs: &[TextRun], size: Pixels) -> u64 {
    let mut s = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut s);
    f32::from(size).to_bits().hash(&mut s);
    for r in runs {
        r.len.hash(&mut s);
        let c = r.color;
        [c.h, c.s, c.l, c.a].map(f32::to_bits).hash(&mut s);
        r.font.family.hash(&mut s);
    }
    s.finish()
}

/// A visible row and what paint needs of it.
struct RowInfo {
    row: DisplayRow,
    y: Pixels,
    /// The whole row's text, for rows up to [`LONG_ROW`] bytes.
    text: Option<String>,
    end_col: usize,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Paint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Paint {
        let theme = gpui_kit::component::Theme::global(cx);
        let hl_theme = theme.highlight_theme.clone();
        let sel_color = theme.selection;
        let caret_color = theme.caret;
        let st = &hl_theme.style;
        let bg = st.editor_background.unwrap_or_else(|| h(crate::theme::editor_bg()));
        let fg = st.editor_foreground.unwrap_or_else(|| h(crate::theme::TEXT_PRIMARY));
        let active_line = st.editor_active_line.unwrap_or_else(|| h(crate::theme::bg_hover()));
        let number = st.editor_line_number.unwrap_or_else(|| h(crate::theme::TEXT_MUTED));
        let active_number = st.editor_active_line_number.unwrap_or(fg);
        let guide = st.editor_invisible.unwrap_or_else(|| number.opacity(0.5));
        let find_bg = h(crate::theme::ACCENT_AMBER).opacity(0.28);
        let find_current = h(crate::theme::ACCENT_AMBER).opacity(0.55);

        let started = super::perf_debug().then(std::time::Instant::now);
        let view = self.view.clone();
        let focused = view.read(cx).focus.is_focused(window);
        view.update(cx, |v, _cx| {
            let font = Font { family: crate::theme::fonts().editor, features: FontFeatures::disable_ligatures(), ..Font::default() };
            let font_size = crate::ui::px(v.font_size);
            let line_height = crate::ui::px((v.font_size * 1.5).round());
            let lh = f32::from(line_height);
            let font_id = window.text_system().resolve_font(&font);
            let cell_px = window.text_system().advance(font_id, font_size, 'm').map(|s| s.width).unwrap_or(font_size * 0.6);
            let cell = f32::from(cell_px);

            // Regions: gutter | text | minimap | scrollbar.
            let sb_w = crate::ui::px(SCROLLBAR_WIDTH);
            let scrollbar = Bounds::new(point(bounds.right() - sb_w, bounds.top()), size(sb_w, bounds.size.height));
            let show_minimap = v.minimap && !v.plain && f32::from(bounds.size.width) > 420.;
            let mm_w = crate::ui::px(MINIMAP_WIDTH);
            let minimap = show_minimap.then(|| Bounds::new(point(scrollbar.left() - mm_w, bounds.top()), size(mm_w, bounds.size.height)));
            let text_right = minimap.map_or(scrollbar.left(), |m| m.left());
            let g = layout::gutter(v.ed.buffer().line_count(), cell);
            let gutter = Bounds::new(bounds.origin, size(px(g.width), bounds.size.height));
            let text = Bounds::new(point(gutter.right(), bounds.top()), size((text_right - gutter.right()).max(px(0.)), bounds.size.height));
            let rows_fit = f32::from(text.size.height) as f64 / lh.max(1.) as f64;
            let cols_fit = f32::from(text.size.width) as f64 / cell.max(1.) as f64;
            v.set_frame(Frame {
                bounds,
                text,
                gutter,
                minimap,
                scrollbar,
                line_height: lh,
                cell,
                gutter_info: Some(g),
                rows: rows_fit,
                cols: cols_fit,
            });

            let tab = v.ed.settings.tab_size;
            let row_count = v.map.row_count();
            let vis = layout::visible_rows(v.scroll_row, f32::from(text.size.height), lh, row_count);
            let display_rows = v.map.rows(v.ed.buffer(), vis.clone());
            let wrapped = v.map.wrap_width().is_some();
            let col0 = if wrapped { 0 } else { v.scroll_col.floor() as usize };
            let window_cols = if wrapped { 0..usize::MAX } else { col0..col0 + cols_fit.ceil() as usize + 2 };
            let y_of = |row: usize, scroll: f64| text.top() + px(layout::row_y(row, scroll, lh));
            let x_of = |col: usize, scroll: f64| text.left() + px(layout::col_x(col, scroll, cell));
            let scroll_col = if wrapped { 0. } else { v.scroll_col };

            let mut rows: Vec<RowInfo> = Vec::with_capacity(display_rows.len());
            for r in display_rows {
                let y = y_of(r.row, v.scroll_row);
                if r.range.len() <= LONG_ROW || wrapped {
                    let t = v.ed.buffer().slice(r.range.clone());
                    let end_col = r.start_col + text_width(&t, r.start_col, tab);
                    rows.push(RowInfo { row: r, y, text: Some(t), end_col });
                } else {
                    let ll = v.long_line(r.line);
                    rows.push(RowInfo { end_col: ll.width, row: r, y, text: None });
                }
            }
            let span = match (rows.first(), rows.last()) {
                (Some(a), Some(b)) => a.row.range.start..b.row.range.end,
                _ => 0..0,
            };
            // The column of `offset` within its row.
            let col_in = |v: &mut CodeEditor, ri: &RowInfo, offset: usize| -> usize {
                match &ri.text {
                    Some(t) => {
                        let at = (offset.max(ri.row.range.start) - ri.row.range.start).min(t.len());
                        ri.row.start_col + text_width(&t[..at], ri.row.start_col, tab)
                    }
                    None => v.row_col(offset).1,
                }
            };

            // Syntax colours for the visible bytes.
            let styles: Styles = match &v.hl {
                Some(hl) if span.len() <= STYLE_SPAN => {
                    let key = (hl.generation, v.ed.version(), span.clone());
                    match &v.element_cache.styles {
                        Some((k, s)) if *k == key => s.clone(),
                        _ => {
                            let s: Styles = Rc::new(
                                hl.h.styles(&span, &*hl_theme).into_iter().filter_map(|(r, s)| s.color.map(|c| (r, c))).collect(),
                            );
                            v.element_cache.styles = Some((key, s.clone()));
                            s
                        }
                    }
                }
                _ => Rc::new(Vec::new()),
            };

            let mut under = Vec::new();
            let mut over = Vec::new();
            let mut over_text = Vec::new();
            let mut lines = Vec::new();
            let mut gutter_quads = Vec::new();
            let mut numbers = Vec::new();
            let mut chevrons = Vec::new();
            let row_bounds = |y: Pixels, c0: usize, c1: usize| Bounds::from_corners(point(x_of(c0, scroll_col), y), point(x_of(c1, scroll_col), y + line_height));

            let buf = v.ed.buffer().clone();
            let sels = v.ed.selections().clone();
            let primary = sels.primary();
            let primary_line = buf.line_of(primary.head);

            // Current line.
            let all_empty = sels.all_empty();
            for ri in &rows {
                let has_caret = v.visible_selections(ri.row.range.clone()).iter().any(|s| {
                    let head_row = s.head >= ri.row.range.start && s.head <= ri.row.range.end;
                    head_row && buf.line_of(s.head) == ri.row.line
                });
                if has_caret && all_empty {
                    under.push(fill(Bounds::new(point(text.left(), ri.y), size(text.size.width, line_height)), active_line));
                    gutter_quads.push(fill(Bounds::new(point(gutter.left(), ri.y), size(gutter.size.width, line_height)), active_line));
                }
            }

            // Ranges (selections, matches) as quads per row.
            let range_quads = |v: &mut CodeEditor, out: &mut Vec<PaintQuad>, r: Range<usize>, color: Hsla| {
                for ri in rows.iter() {
                    let rr = &ri.row.range;
                    if r.end < rr.start || r.start > rr.end || (r.start == rr.end && r.start != r.end && ri.row.range.end != buf.line_end(ri.row.line)) {
                        continue;
                    }
                    if r.is_empty() {
                        continue;
                    }
                    let c0 = if r.start <= rr.start { ri.row.start_col.min(col_in(v, ri, rr.start)) } else { col_in(v, ri, r.start) };
                    let line_end = buf.line_end(ri.row.line);
                    let mut c1 = if r.end >= rr.end { ri.end_col } else { col_in(v, ri, r.end) };
                    // A selection running past the line's end shows its line break.
                    if r.end > rr.end && rr.end == line_end {
                        c1 += 1;
                    }
                    if c1 > c0 {
                        out.push(fill(row_bounds(ri.y, c0, c1), color));
                    }
                }
            };

            // The owner's marks, under everything else.
            for (r, color) in v.marks.clone() {
                if r.end >= span.start && r.start <= span.end {
                    range_quads(v, &mut under, r.start.max(span.start)..r.end.min(span.end), color);
                }
            }

            // Find matches in the visible text.
            let mut current_match = None;
            if let Some(f) = &v.find
                && let Some(s) = f.searcher()
                && span.len() <= FIND_SPAN
            {
                let found = sg_editor::find::find_in_range(buf.rope(), s, span.clone());
                for m in found {
                    let is_current = m == primary.range();
                    if is_current {
                        current_match = Some(m.clone());
                    }
                    range_quads(v, &mut under, m, if is_current { find_current } else { find_bg });
                }
            }
            for s in v.visible_selections(span.clone()).to_vec() {
                if !s.is_empty() && current_match.as_ref() != Some(&s.range()) {
                    range_quads(v, &mut under, s.range(), sel_color);
                }
            }

            // Indent guides.
            let indents = indent_levels(&buf, &rows, tab);
            let active_guide = active_guide(v, primary_line, tab);
            for (ri, indent) in rows.iter().zip(&indents) {
                let Some(indent) = *indent else { continue };
                for c in (0..indent).step_by(tab.max(1)) {
                    let x = x_of(c, scroll_col);
                    if x < text.left() {
                        continue;
                    }
                    let active = active_guide.as_ref().is_some_and(|(gc, lines)| *gc == c && lines.contains(&ri.row.line));
                    under.push(fill(Bounds::new(point(x, ri.y), size(px(1.), line_height)), if active { number.opacity(0.9) } else { guide }));
                }
            }

            // Matching brackets.
            if sels.len() == 1
                && let Some(pair) = sg_editor::matching_bracket(&buf, primary.head)
            {
                for at in [pair.open, pair.close] {
                    if let Some(ri) = rows.iter().find(|ri| at >= ri.row.range.start && at < ri.row.range.end.max(ri.row.range.start + 1)) {
                        let c = col_in(v, ri, at);
                        let b = row_bounds(ri.y, c, c + 1);
                        under.push(fill(b, number.opacity(0.25)));
                        under.push(outline(b, number.opacity(0.8), BorderStyle::Solid));
                    }
                }
            }

            // Text.
            let default_color = fg;
            for ri in &rows {
                let (seg, base, seg_col) = match &ri.text {
                    Some(t) => (t.clone(), ri.row.range.start, ri.row.start_col),
                    None => v.row_segment(&ri.row, window_cols.clone()),
                };
                let row_styles: Styles = match &v.hl {
                    // Huge visible span (long lines): colour each row's window on its own.
                    Some(hl) if span.len() > STYLE_SPAN => {
                        let r = base..base + seg.len();
                        Rc::new(hl.h.styles(&r, &*hl_theme).into_iter().filter_map(|(r, s)| s.color.map(|c| (r, c))).collect())
                    }
                    _ => styles.clone(),
                };
                let rt: RowText<Hsla> = row_text::build_row(&seg, base, seg_col, window_cols.clone(), tab, &row_styles, default_color);
                if !rt.text.is_empty() {
                    let runs: Vec<TextRun> = rt
                        .runs
                        .iter()
                        .map(|&(len, color)| TextRun { len, font: font.clone(), color, background_color: None, underline: None, strikethrough: None })
                        .collect();
                    let key = key_of(&rt.text, &runs, font_size);
                    let shaped = v.element_cache.shaped(key, || window.text_system().shape_line(rt.text.clone().into(), font_size, &runs, Some(cell_px)));
                    lines.push((point(x_of(rt.start_col, scroll_col), ri.y), shaped));
                }
                // The folded marker after the line.
                if ri.row.folded && ri.row.range.end == buf.line_end(ri.row.line) {
                    let c = ri.end_col + 1;
                    let b = row_bounds(ri.y, c, c + 3);
                    let b = Bounds::new(point(b.left(), b.top() + line_height * 0.15), size(b.size.width, line_height * 0.7));
                    over.push(quad(b, px(3.), number.opacity(0.25), px(0.), transparent_black(), BorderStyle::Solid));
                    let run = TextRun { len: "⋯".len(), font: font.clone(), color: fg, background_color: None, underline: None, strikethrough: None };
                    let shaped = v.element_cache.shaped(key_of("⋯", std::slice::from_ref(&run), font_size), || {
                        window.text_system().shape_line("⋯".into(), font_size, std::slice::from_ref(&run), None)
                    });
                    let x = b.left() + (b.size.width - shaped.width()) / 2.;
                    over_text.push((point(x, ri.y), shaped));
                }
            }

            // Gutter: numbers and fold chevrons.
            let fold_ranges = v.ed.fold_ranges().ranges.clone();
            let ranges_current = v.ed.fold_ranges().version == v.ed.version();
            for ri in &rows {
                if ri.row.sub_row != 0 {
                    continue;
                }
                let active = ri.row.line == primary_line;
                let label = (ri.row.line + 1).to_string();
                let run = TextRun { len: label.len(), font: font.clone(), color: if active { active_number } else { number }, background_color: None, underline: None, strikethrough: None };
                let key = key_of(&label, std::slice::from_ref(&run), font_size);
                let shaped = v.element_cache.shaped(key, || window.text_system().shape_line(label.clone().into(), font_size, std::slice::from_ref(&run), None));
                let x = gutter.left() + px(g.numbers_right) - shaped.width();
                numbers.push((point(x, ri.y), shaped));
                let folded = v.ed.folds().is_folded(ri.row.line);
                let header = ranges_current && fold_ranges.binary_search_by_key(&ri.row.line, |r| r.start_line).is_ok();
                if folded || (header && v.gutter_hover) {
                    let s = line_height.min(px(cell * 1.6)) * 0.8;
                    let b = Bounds::new(point(gutter.left() + px(g.fold_x), ri.y + (line_height - s) / 2.), size(s, s));
                    chevrons.push((b, folded));
                }
            }

            // Carets and the IME underline.
            let mut caret_bounds = None;
            let caret_w = px(2.).max(crate::ui::px(2.));
            for s in v.visible_selections(span.clone()).to_vec() {
                let head = s.head;
                let Some(ri) = rows.iter().rev().find(|ri| head >= ri.row.range.start && head <= ri.row.range.end) else { continue };
                // A head at a wrapped row's end belongs to the next row.
                let ri = if head == ri.row.range.end && head != buf.line_end(ri.row.line) {
                    rows.iter().find(|r| r.row.range.start == head).unwrap_or(ri)
                } else {
                    ri
                };
                let c = col_in(v, ri, head);
                let x = x_of(c, scroll_col);
                let b = Bounds::new(point(x, ri.y), size(caret_w, line_height));
                if s == primary {
                    caret_bounds = Some(Bounds::new(point(x, ri.y), size(cell_px, line_height)));
                }
                if focused && v.blink_on {
                    over.push(fill(b, caret_color));
                }
            }
            if let Some(m) = v.ed.marked_range() {
                let mut q = Vec::new();
                range_quads(v, &mut q, m, fg);
                for b in q {
                    let b = b.bounds;
                    over.push(fill(Bounds::new(point(b.left(), b.bottom() - px(2.)), size(b.size.width, px(1.))), fg));
                }
            }

            // Minimap and scrollbar.
            let mut side = Vec::new();
            if let Some(mb) = minimap {
                side.push(fill(Bounds::new(point(mb.left(), mb.top()), size(px(1.), mb.size.height)), guide.opacity(0.4)));
                minimap_quads(v, mb, rows_fit, &hl_theme, fg, &mut side);
            }
            let track = f32::from(scrollbar.size.height);
            let (top, th) = layout::thumb(v.scroll_row, rows_fit, row_count, track);
            if row_count as f64 > rows_fit.floor() {
                let grabbed = matches!(v.drag, Some(super::Drag::Scrollbar { .. }));
                side.push(fill(Bounds::new(point(scrollbar.left() + px(3.), scrollbar.top() + px(top)), size(sb_w - px(5.), px(th))), number.opacity(if grabbed { 0.6 } else { 0.35 })));
            }
            v.element_cache.end_frame();
            if let Some(t) = started {
                eprintln!("code-editor: prepaint {} rows in {:?}", rows.len(), t.elapsed());
            }

            Paint {
                frame: v.frame,
                bg,
                under,
                lines,
                over,
                over_text,
                gutter_quads,
                numbers,
                chevrons,
                chevron_color: number,
                side,
                focused,
                caret: caret_bounds,
            }
        })
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), p: &mut Paint, window: &mut Window, cx: &mut App) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        if p.focused {
            let moved = self.view.update(cx, |v, _| v.ime_anchor.replace(p.caret) != Some(p.caret));
            if moved {
                window.invalidate_character_coordinates();
            }
        }
        window.paint_quad(fill(bounds, p.bg));
        let fr = p.frame;
        window.with_content_mask(Some(ContentMask { bounds: fr.text }), |window| {
            for q in p.under.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &p.lines {
                let _ = line.paint(*origin, px(fr.line_height), TextAlign::Left, None, window, cx);
            }
            for q in p.over.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &p.over_text {
                let _ = line.paint(*origin, px(fr.line_height), TextAlign::Left, None, window, cx);
            }
        });
        window.with_content_mask(Some(ContentMask { bounds: fr.gutter }), |window| {
            for q in p.gutter_quads.drain(..) {
                window.paint_quad(q);
            }
            for (origin, line) in &p.numbers {
                let _ = line.paint(*origin, px(fr.line_height), TextAlign::Left, None, window, cx);
            }
            for (b, folded) in &p.chevrons {
                let icon = crate::assets::icon(if *folded { "chevron-right" } else { "chevron-down" });
                let _ = window.paint_svg(*b, icon, None, TransformationMatrix::unit(), p.chevron_color, cx);
            }
        });
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for q in p.side.drain(..) {
                window.paint_quad(q);
            }
        });
    }
}

/// Leading-whitespace columns of each row's line (`None` draws no guides); blank lines take the smaller
/// indent of their nearest non-blank neighbours, so guides run through them.
fn indent_levels(buf: &sg_editor::Buffer, rows: &[RowInfo], tab: usize) -> Vec<Option<usize>> {
    let indent_of = |line: usize| -> Option<usize> {
        let len = buf.line_len(line);
        let head = buf.slice(buf.line_start(line)..buf.line_start(line) + len.min(512));
        row_text::indent_width(&head, tab)
    };
    let mut cache: HashMap<usize, Option<usize>> = HashMap::new();
    let mut get = |line: usize| *cache.entry(line).or_insert_with(|| indent_of(line));
    rows.iter()
        .map(|ri| {
            let line = ri.row.line;
            match get(line) {
                Some(i) => Some(i),
                None => {
                    let up = (line.saturating_sub(BLANK_SCAN)..line).rev().find_map(&mut get);
                    let down = (line + 1..(line + BLANK_SCAN).min(buf.line_count())).find_map(&mut get);
                    Some(up.unwrap_or(0).min(down.unwrap_or(0)))
                }
            }
        })
        .collect()
}

/// The active indent guide: the column and lines of the innermost fold range around the cursor's line.
fn active_guide(v: &CodeEditor, line: usize, tab: usize) -> Option<(usize, std::ops::RangeInclusive<usize>)> {
    let fr = v.ed.fold_ranges();
    if fr.version != v.ed.version() {
        return None;
    }
    let r = fr.ranges.iter().filter(|r| r.start_line <= line && line <= r.end_line).max_by_key(|r| r.start_line)?;
    let buf = v.ed.buffer();
    let head = buf.slice(buf.line_start(r.start_line)..buf.line_start(r.start_line) + buf.line_len(r.start_line).min(512));
    let indent = row_text::indent_width(&head, tab)?;
    // The block's guide is the one at its header's indent.
    Some((indent, r.start_line + 1..=r.end_line))
}

/// The minimap's coloured blocks for the rows under it, and the viewport slider.
fn minimap_quads(v: &mut CodeEditor, mb: Bounds<Pixels>, rows_fit: f64, theme: &gpui_kit::component::highlighter::HighlightTheme, fg: Hsla, out: &mut Vec<PaintQuad>) {
    let row_count = v.map.row_count();
    let height = f32::from(mb.size.height) / crate::ui::zoom();
    let m = layout::minimap(v.scroll_row, rows_fit, row_count, height);
    let mrows = layout::minimap_rows(&m, height, row_count);
    let max_cols = (MINIMAP_WIDTH / MINIMAP_COL) as usize - 4;
    let generation = v.hl.as_ref().map_or(0, |h| h.generation);
    let key = (generation, v.ed.version(), mrows.start, mrows.len(), max_cols);
    let blocks = match &v.element_cache.minimap {
        Some((k, b)) if *k == key => b.clone(),
        _ => {
            let b = Rc::new(minimap_blocks(v, mrows.clone(), max_cols, theme, fg));
            v.element_cache.minimap = Some((key, b.clone()));
            b
        }
    };
    let z = crate::ui::zoom();
    let top = mb.top() - px((m.first_row - mrows.start as f64) as f32 * MINIMAP_ROW * z);
    for &(col, row, cols, color) in blocks.iter() {
        let b = Bounds::new(
            point(mb.left() + px((4. + col as f32 * MINIMAP_COL) * z), top + px(row as f32 * MINIMAP_ROW * z)),
            size(px(cols as f32 * MINIMAP_COL * z), px(MINIMAP_ROW * z * 0.8)),
        );
        out.push(fill(b, color));
    }
    let slider = Bounds::new(point(mb.left(), mb.top() + px(m.slider_top * z)), size(mb.size.width, px(m.slider_height * z)));
    out.push(fill(slider, fg.opacity(if matches!(v.drag, Some(super::Drag::Minimap)) { 0.14 } else { 0.07 })));
}

/// Runs of non-blank chars per minimap row as (column, row offset, columns, colour).
fn minimap_blocks(v: &mut CodeEditor, rows: Range<usize>, max_cols: usize, theme: &gpui_kit::component::highlighter::HighlightTheme, fg: Hsla) -> Vec<(usize, usize, usize, Hsla)> {
    let buf = v.ed.buffer().clone();
    let tab = v.ed.settings.tab_size;
    let display = v.map.rows(&buf, rows.clone());
    let span = match (display.first(), display.last()) {
        (Some(a), Some(b)) => a.range.start..b.range.end,
        _ => return Vec::new(),
    };
    let styles: Vec<(Range<usize>, Hsla)> = match &v.hl {
        Some(hl) if span.len() <= STYLE_SPAN * 2 => hl.h.styles(&span, theme).into_iter().filter_map(|(r, s)| s.color.map(|c| (r, c))).collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for (i, r) in display.iter().enumerate() {
        let end = r.range.start + r.range.len().min(max_cols * 4);
        let seg = buf.slice(r.range.start..end);
        let rt = row_text::build_row(&seg, r.range.start, r.start_col, 0..max_cols, tab, &styles, fg);
        let mut col = rt.start_col;
        let mut at = 0;
        for &(len, color) in &rt.runs {
            let piece = &rt.text[at..at + len];
            let mut run_start: Option<usize> = None;
            for ch in piece.chars() {
                if ch == ' ' {
                    if let Some(s) = run_start.take() {
                        out.push((s, i, col - s, color.opacity(0.75)));
                    }
                } else if run_start.is_none() {
                    run_start = Some(col);
                }
                col += 1;
            }
            if let Some(s) = run_start {
                out.push((s, i, col - s, color.opacity(0.75)));
            }
            at += len;
        }
    }
    out
}
