//! What the `sg-whiteboard` bridge does to a board, as plain edits of the
//! crate's `Scene` (no gpui): describe elements, add a batch, update, delete,
//! clear, lay out, fit the camera.
//!
//! Agents never hand JSON to the crate's own deserializer: each element is
//! built here from a lenient spec (`{"kind":"rect","ref":"api","x":0,"y":0,
//! "text":"API"}`), so a typo is an error message, not an empty board. A
//! batch is all or nothing. Lines and arrows bound to shapes (`from`/`to`)
//! get their anchors and end points set here: the crate only re-routes them
//! during its own edits.

use std::collections::{HashMap, HashSet};

use gpui_whiteboard::{BoxGeom, Camera, Element, ElementKind, Font, ImageGeom, Scene, SegGeom, SegmentAnchor, SegmentStyle, Stroke, TextGeom};
use serde_json::{Map, Value as Json, json};

/// A new box's size when the spec gives none.
pub const BOX_W: f32 = 160.;
pub const BOX_H: f32 = 80.;
const STICKY_SIDE: f32 = 160.;
/// The crate's defaults: stroke width (`NIB`) and text size at 100%.
const LINE_WIDTH: f32 = 2.5;
const TEXT_SIZE: f32 = 18.;
const LABEL_SIZE: f32 = 16.;
/// The longest edge of an image placed without a size.
const IMAGE_EDGE: f32 = 400.;
/// The crate's first sticky-note paper (pale yellow).
const STICKY_PAPER: u32 = 0xFEF3A0FF;
/// Room between laid-out shapes: across a layer, and between layers.
const GAP_CROSS: f32 = 60.;
const GAP_MAIN: f32 = 90.;
/// The camera's zoom range (the crate's MIN_ZOOM..MAX_ZOOM); `fit` never magnifies past 100%.
const MIN_ZOOM: f32 = 0.1;
const MAX_FIT_ZOOM: f32 = 1.;
/// A batch larger than this is refused (an agent loop gone wrong).
pub const MAX_BATCH: usize = 500;

/// Imports an image file for the board: (its `src` in the board, pixel width, height).
pub type Import<'a> = &'a mut dyn FnMut(&str) -> Result<(String, f32, f32), String>;

// ─── Colours ─────────────────────────────────────────────────────────────────

const NAMED: [(&str, u32); 14] = [
    ("black", 0x1e1e1eff),
    ("white", 0xffffffff),
    ("gray", 0x8a8a8aff),
    ("grey", 0x8a8a8aff),
    ("red", 0xe5484dff),
    ("orange", 0xf08c2eff),
    ("yellow", 0xf5d547ff),
    ("green", 0x30a46cff),
    ("teal", 0x12a594ff),
    ("blue", 0x3e8ef7ff),
    ("purple", 0x8e4ec6ff),
    ("pink", 0xe93d82ff),
    ("brown", 0xa0785aff),
    ("cyan", 0x2ec4d6ff),
];

/// `#rgb`, `#rrggbb`, `#rrggbbaa` or a colour name → packed `0xRRGGBBAA`.
pub fn parse_color(text: &str) -> Result<u32, String> {
    let t = text.trim().to_ascii_lowercase();
    if let Some((_, c)) = NAMED.iter().find(|(n, _)| *n == t) {
        return Ok(*c);
    }
    let hex = t.strip_prefix('#').unwrap_or(&t);
    let bad = || format!("bad colour {text:?}: use #rrggbb, #rrggbbaa or one of {}", NAMED.map(|(n, _)| n).join(", "));
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    match hex.len() {
        3 => {
            let v = u32::from_str_radix(hex, 16).map_err(|_| bad())?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Ok((r * 17) << 24 | (g * 17) << 16 | (b * 17) << 8 | 0xff)
        }
        6 => Ok(u32::from_str_radix(hex, 16).map_err(|_| bad())? << 8 | 0xff),
        8 => u32::from_str_radix(hex, 16).map_err(|_| bad()),
        _ => Err(bad()),
    }
}

/// Packed `0xRRGGBBAA` → `#rrggbb` (`#rrggbbaa` unless opaque).
pub fn color_text(c: u32) -> String {
    if c & 0xff == 0xff { format!("#{:06x}", c >> 8) } else { format!("#{c:08x}") }
}

/// A colour field: absent → None, `null`/"none" → Some(None) (cleared), else the colour.
fn color_field(spec: &Map<String, Json>, key: &str) -> Result<Option<Option<u32>>, String> {
    match spec.get(key) {
        None => Ok(None),
        Some(Json::Null) => Ok(Some(None)),
        Some(Json::String(s)) if s.trim().eq_ignore_ascii_case("none") => Ok(Some(None)),
        Some(Json::String(s)) => parse_color(s).map(|c| Some(Some(c))),
        Some(other) => Err(format!("{key} must be a colour string, not {other}")),
    }
}

// ─── Kinds ───────────────────────────────────────────────────────────────────

/// What a spec's `kind` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rect,
    Ellipse,
    Diamond,
    Triangle,
    RoundRect,
    Star,
    Hexagon,
    Sticky,
    Text,
    Line,
    Arrow,
    Draw,
    Image,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Kind> {
        Some(match name.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "rect" | "rectangle" | "box" | "square" => Kind::Rect,
            "ellipse" | "circle" | "oval" => Kind::Ellipse,
            "diamond" | "decision" | "rhombus" => Kind::Diamond,
            "triangle" => Kind::Triangle,
            "round_rect" | "roundrect" | "rounded" | "rounded_rect" | "pill" => Kind::RoundRect,
            "star" => Kind::Star,
            "hexagon" => Kind::Hexagon,
            "sticky" | "note" | "sticky_note" => Kind::Sticky,
            "text" | "label" => Kind::Text,
            "line" => Kind::Line,
            "arrow" | "connector" | "edge" => Kind::Arrow,
            "draw" | "pen" | "ink" | "freehand" => Kind::Draw,
            "image" | "picture" => Kind::Image,
            _ => return None,
        })
    }

    fn is_box(self) -> bool {
        matches!(self, Kind::Rect | Kind::Ellipse | Kind::Diamond | Kind::Triangle | Kind::RoundRect | Kind::Star | Kind::Hexagon | Kind::Sticky)
    }

    fn boxed(self, b: BoxGeom) -> ElementKind {
        match self {
            Kind::Ellipse => ElementKind::Ellipse(b),
            Kind::Diamond => ElementKind::Diamond(b),
            Kind::Triangle => ElementKind::Triangle(b),
            Kind::RoundRect => ElementKind::RoundRect(b),
            Kind::Star => ElementKind::Star(b),
            Kind::Hexagon => ElementKind::Hexagon(b),
            Kind::Sticky => ElementKind::Sticky(b),
            _ => ElementKind::Rect(b),
        }
    }
}

const KIND_NAMES: &str = "rect, round_rect, ellipse, diamond, triangle, hexagon, star, sticky, text, arrow, line, draw, image";

/// The kind's name, as the crate serializes it.
pub fn kind_name(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Draw(_) => "draw",
        ElementKind::Rect(_) => "rect",
        ElementKind::Ellipse(_) => "ellipse",
        ElementKind::Diamond(_) => "diamond",
        ElementKind::Triangle(_) => "triangle",
        ElementKind::RoundRect(_) => "round_rect",
        ElementKind::Star(_) => "star",
        ElementKind::Hexagon(_) => "hexagon",
        ElementKind::Sticky(_) => "sticky",
        ElementKind::Line(_) => "line",
        ElementKind::Arrow(_) => "arrow",
        ElementKind::Text(_) => "text",
        ElementKind::Embed(_) => "page",
        ElementKind::Image(_) => "image",
    }
}

fn box_geom(kind: &ElementKind) -> Option<&BoxGeom> {
    match kind {
        ElementKind::Rect(b)
        | ElementKind::Ellipse(b)
        | ElementKind::Diamond(b)
        | ElementKind::Triangle(b)
        | ElementKind::RoundRect(b)
        | ElementKind::Star(b)
        | ElementKind::Hexagon(b)
        | ElementKind::Sticky(b) => Some(b),
        _ => None,
    }
}

fn box_geom_mut(kind: &mut ElementKind) -> Option<&mut BoxGeom> {
    match kind {
        ElementKind::Rect(b)
        | ElementKind::Ellipse(b)
        | ElementKind::Diamond(b)
        | ElementKind::Triangle(b)
        | ElementKind::RoundRect(b)
        | ElementKind::Star(b)
        | ElementKind::Hexagon(b)
        | ElementKind::Sticky(b) => Some(b),
        _ => None,
    }
}

fn seg_mut(kind: &mut ElementKind) -> Option<&mut SegGeom> {
    match kind {
        ElementKind::Line(s) | ElementKind::Arrow(s) => Some(s),
        _ => None,
    }
}

// ─── Geometry ────────────────────────────────────────────────────────────────

/// A text element's extent: the font's layout of its content.
fn text_extent(t: &TextGeom, font: &Font) -> (f32, f32) {
    if t.measured_h > 0. {
        return (t.measured_w, t.measured_h);
    }
    let (w, h) = font.measure(&t.content, t.size);
    (w.max(t.size * 0.6), h.max(t.size))
}

/// The box an arrow can bind to: `[x, y, w, h]` (unrotated), for shapes, text and images.
fn anchor_box(kind: &ElementKind, font: &Font) -> Option<[f32; 4]> {
    match kind {
        ElementKind::Text(t) => {
            let (w, h) = text_extent(t, font);
            Some([t.x, t.y, w, h])
        }
        ElementKind::Image(im) => Some([im.x, im.y, im.w, im.h]),
        k => box_geom(k).map(|b| [b.x, b.y, b.w, b.h]),
    }
}

/// An element's axis-aligned bounds `[x, y, w, h]`, rotation ignored.
pub fn bounds(e: &Element, font: &Font) -> [f32; 4] {
    if let Some(b) = anchor_box(&e.kind, font) {
        return normalized(b);
    }
    let points: Vec<[f32; 2]> = match &e.kind {
        ElementKind::Line(s) | ElementKind::Arrow(s) => vec![[s.x1, s.y1], [s.x2, s.y2]],
        ElementKind::Draw(s) => s.points.clone(),
        ElementKind::Embed(m) => vec![[m.x, m.y], [m.x + m.w, m.y + m.h]],
        _ => Vec::new(),
    };
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for [x, y] in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    if x0 > x1 { [0.; 4] } else { [x0, y0, x1 - x0, y1 - y0] }
}

/// A box with a negative width or height (dragged up/left) as its plain extent.
fn normalized([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x.min(x + w), y.min(y + h), w.abs(), h.abs()]
}

/// The bounds of everything on the board, `None` when it's empty.
pub fn scene_bounds(scene: &Scene, font: &Font) -> Option<[f32; 4]> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for e in &scene.elements {
        let [x, y, w, h] = bounds(e, font);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
    }
    (x0 <= x1).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// Connector `i` (0 top, 1 right, 2 bottom, 3 left) of a box: the crate's
/// `connector_points`, rotated with the element.
fn connector(b: [f32; 4], rotation: f32, i: usize) -> [f32; 2] {
    let [x, y, w, h] = b;
    let (px, py) = match i {
        0 => (x + w / 2., y),
        1 => (x + w, y + h / 2.),
        2 => (x + w / 2., y + h),
        _ => (x, y + h / 2.),
    };
    if rotation == 0. {
        return [px, py];
    }
    let (cx, cy) = (x + w / 2., y + h / 2.);
    let (s, c) = rotation.sin_cos();
    let (dx, dy) = (px - cx, py - cy);
    [cx + dx * c - dy * s, cy + dx * s + dy * c]
}

fn rotation_of(kind: &ElementKind) -> f32 {
    match kind {
        ElementKind::Text(t) => t.rotation,
        ElementKind::Image(im) => im.rotation,
        k => box_geom(k).map_or(0., |b| b.rotation),
    }
}

/// The facing sides of two boxes: from `a` toward `b`, along the axis they're further apart on.
pub fn facing(a: [f32; 4], b: [f32; 4]) -> (usize, usize) {
    let (dx, dy) = ((b[0] + b[2] / 2.) - (a[0] + a[2] / 2.), (b[1] + b[3] / 2.) - (a[1] + a[3] / 2.));
    if dy.abs() >= dx.abs() {
        if dy >= 0. { (2, 0) } else { (0, 2) }
    } else if dx >= 0. {
        (1, 3)
    } else {
        (3, 1)
    }
}

/// Bound lines and arrows follow their shapes: anchors to elements that are
/// gone are dropped, the sides are re-picked when `repick` holds (or always
/// for segments touching an element in `moved`), and the end points set.
pub fn resync_anchors(scene: &mut Scene, font: &Font, repick: bool, moved: &HashSet<u64>) {
    let boxes: HashMap<u64, ([f32; 4], f32)> =
        scene.elements.iter().filter_map(|e| Some((e.id, (normalized(anchor_box(&e.kind, font)?), rotation_of(&e.kind))))).collect();
    for e in &mut scene.elements {
        let Some(s) = seg_mut(&mut e.kind) else { continue };
        s.start_anchor = s.start_anchor.filter(|a| boxes.contains_key(&a.element_id));
        s.end_anchor = s.end_anchor.filter(|a| boxes.contains_key(&a.element_id));
        let touched = [s.start_anchor, s.end_anchor].iter().flatten().any(|a| moved.contains(&a.element_id));
        if let (Some(a), Some(b)) = (s.start_anchor.as_mut(), s.end_anchor.as_mut())
            && (repick || touched)
        {
            (a.connector, b.connector) = facing(boxes[&a.element_id].0, boxes[&b.element_id].0);
        }
        if let Some(a) = s.start_anchor {
            let (b, rot) = boxes[&a.element_id];
            [s.x1, s.y1] = connector(b, rot, a.connector);
        }
        if let Some(a) = s.end_anchor {
            let (b, rot) = boxes[&a.element_id];
            [s.x2, s.y2] = connector(b, rot, a.connector);
        }
    }
}

// ─── Describe ────────────────────────────────────────────────────────────────

fn round(v: f32) -> Json {
    json!((v * 10.).round() / 10.)
}

/// One element as the agent sees it: id, kind, where, its text and colours.
pub fn describe(e: &Element, font: &Font) -> Json {
    let mut out = Map::new();
    out.insert("id".into(), e.id.into());
    out.insert("kind".into(), kind_name(&e.kind).into());
    let mut put = |k: &str, v: Json| {
        out.insert(k.into(), v);
    };
    match &e.kind {
        ElementKind::Line(s) | ElementKind::Arrow(s) => {
            for (k, v) in [("x1", s.x1), ("y1", s.y1), ("x2", s.x2), ("y2", s.y2)] {
                put(k, round(v));
            }
            if let Some(a) = s.start_anchor {
                put("from", a.element_id.into());
            }
            if let Some(a) = s.end_anchor {
                put("to", a.element_id.into());
            }
            if s.style == SegmentStyle::Dashed {
                put("dashed", true.into());
            }
            if s.bend != 0. {
                put("bend", round(s.bend));
            }
        }
        ElementKind::Draw(s) => {
            let [x, y, w, h] = bounds(e, font);
            for (k, v) in [("x", x), ("y", y), ("w", w), ("h", h)] {
                put(k, round(v));
            }
            put("points", s.points.len().into());
        }
        kind => {
            let [x, y, w, h] = bounds(e, font);
            for (k, v) in [("x", x), ("y", y), ("w", w), ("h", h)] {
                put(k, round(v));
            }
            let rot = rotation_of(kind);
            if rot != 0. {
                put("rotation", round(rot.to_degrees()));
            }
            match kind {
                ElementKind::Text(t) => {
                    put("text", t.content.clone().into());
                    put("size", round(t.size));
                }
                ElementKind::Image(im) => put("src", im.src.clone().into()),
                ElementKind::Embed(m) => put("title", m.title.clone().into()),
                _ => {}
            }
        }
    }
    if let Some(l) = e.label.as_ref().filter(|l| !l.is_empty()) {
        put("text", l.clone().into());
    }
    if let Some(c) = e.stroke {
        put("color", color_text(c).into());
    }
    if let Some(c) = e.fill {
        put("fill", color_text(c).into());
    }
    if let Some(c) = e.label_color {
        put("textColor", color_text(c).into());
    }
    if let Some(g) = e.group {
        put("group", g.into());
    }
    Json::Object(out)
}

/// The elements with `ids` (all when empty), in paint order; Err lists ids not on the board.
pub fn describe_some(scene: &Scene, font: &Font, ids: &[u64]) -> Result<Vec<Json>, Vec<u64>> {
    let missing: Vec<u64> = ids.iter().copied().filter(|id| !scene.elements.iter().any(|e| e.id == *id)).collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    Ok(scene.elements.iter().filter(|e| ids.is_empty() || ids.contains(&e.id)).map(|e| describe(e, font)).collect())
}

// ─── Specs ───────────────────────────────────────────────────────────────────

/// A batch: one object, an array of them, or `{"elements": [...]}`.
pub fn specs_from(text: &str) -> Result<Vec<Map<String, Json>>, String> {
    let v: Json = serde_json::from_str(text.trim()).map_err(|e| format!("not JSON: {e}"))?;
    let list = match v {
        Json::Array(a) => a,
        Json::Object(mut m) => match m.remove("elements") {
            Some(Json::Array(a)) if m.is_empty() => a,
            Some(_) => return Err("\"elements\" must be an array".into()),
            None => vec![Json::Object(m)],
        },
        _ => return Err("expected a JSON object or an array of objects".into()),
    };
    if list.is_empty() {
        return Err("the batch is empty".into());
    }
    if list.len() > MAX_BATCH {
        return Err(format!("at most {MAX_BATCH} elements per call"));
    }
    list.into_iter()
        .enumerate()
        .map(|(i, v)| match v {
            Json::Object(m) => Ok(m),
            other => Err(format!("item {i}: expected an object, got {other}")),
        })
        .collect()
}

fn num(spec: &Map<String, Json>, key: &str) -> Result<Option<f32>, String> {
    match spec.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => match v.as_f64().filter(|f| f.is_finite()) {
            Some(f) => Ok(Some(f as f32)),
            None => Err(format!("{key} must be a number")),
        },
    }
}

fn text(spec: &Map<String, Json>) -> Result<Option<String>, String> {
    match spec.get("text").or_else(|| spec.get("label")) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s.clone())),
        Some(v @ (Json::Number(_) | Json::Bool(_))) => Ok(Some(v.to_string())),
        Some(_) => Err("text must be a string".into()),
    }
}

fn flag(spec: &Map<String, Json>, key: &str) -> Result<Option<bool>, String> {
    match spec.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

/// `from`/`to`: an element id (number or numeric string) or a ref made earlier in the batch.
fn endpoint(spec: &Map<String, Json>, key: &str, refs: &HashMap<String, u64>, scene: &Scene) -> Result<Option<u64>, String> {
    let id = match spec.get(key) {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::Number(n)) => n.as_u64().ok_or_else(|| format!("{key}: bad id {n}"))?,
        Some(Json::String(s)) => match refs.get(s.as_str()) {
            Some(id) => *id,
            None => s.trim().trim_start_matches('#').parse().map_err(|_| format!("{key}: no element or ref {s:?}"))?,
        },
        Some(other) => return Err(format!("{key} must be an element id or a ref, not {other}")),
    };
    match scene.elements.iter().find(|e| e.id == id) {
        Some(e) if box_geom(&e.kind).is_some() || matches!(e.kind, ElementKind::Text(_) | ElementKind::Image(_)) => Ok(Some(id)),
        Some(e) => Err(format!("{key}: element {id} is a {}, which arrows can't attach to", kind_name(&e.kind))),
        None => Err(format!("{key}: no element {id}")),
    }
}

fn plain(id: u64, kind: ElementKind) -> Element {
    Element { id, kind, stroke: None, fill: None, label: None, label_color: None, styles: Vec::new(), mindmap: None, group: None }
}

pub fn next_id(scene: &Scene) -> u64 {
    scene.elements.iter().map(|e| e.id + 1).max().unwrap_or(0)
}

/// What `add` made: the new ids in order, and each ref's id.
#[derive(Debug, Default, PartialEq)]
pub struct Added {
    pub ids: Vec<u64>,
    pub refs: Map<String, Json>,
}

/// Add a batch. Boxes without a position go in a row under what's there;
/// `from`/`to` may name refs made earlier in the same batch. All or nothing.
pub fn add(scene: &mut Scene, specs: &[Map<String, Json>], font: &Font, import: Import) -> Result<Added, String> {
    let mut work = scene.clone();
    let mut refs: HashMap<String, u64> = HashMap::new();
    let mut added = Added::default();
    // Unplaced boxes: a row under the board's content.
    let mut cursor = match scene_bounds(scene, font) {
        Some([x, y, _, h]) => [x, y + h + GAP_MAIN],
        None => [0., 0.],
    };
    let mut groups: HashMap<String, u64> = HashMap::new();
    for (i, spec) in specs.iter().enumerate() {
        let at = |e: String| format!("item {i}: {e}");
        let kind_text = spec.get("kind").or_else(|| spec.get("type")).and_then(Json::as_str).ok_or_else(|| at(format!("needs \"kind\" ({KIND_NAMES})")))?;
        let kind = Kind::parse(kind_text).ok_or_else(|| at(format!("unknown kind {kind_text:?} ({KIND_NAMES})")))?;
        let id = next_id(&work);
        let mut e = build(kind, id, spec, &mut cursor, &refs, &work, font, import).map_err(at)?;
        apply_style(&mut e, spec).map_err(at)?;
        if let Some(g) = spec.get("group") {
            let key = g.to_string();
            let next = groups.len() as u64;
            let base = work.elements.iter().filter_map(|e| e.group).max().map_or(1, |g| g + 1);
            e.group = Some(*groups.entry(key).or_insert(base + next));
        }
        // A label on a line becomes a text element at its middle.
        let label = match (&e.kind, text(spec).map_err(at)?) {
            (ElementKind::Line(s) | ElementKind::Arrow(s), Some(t)) if !t.is_empty() => Some(((s.x1 + s.x2) / 2., (s.y1 + s.y2) / 2., t)),
            _ => None,
        };
        if let Some(r) = spec.get("ref").or_else(|| spec.get("id")) {
            let key = r.as_str().map(str::to_owned).unwrap_or_else(|| r.to_string());
            if refs.insert(key.clone(), id).is_some() {
                return Err(at(format!("ref {key:?} is used twice")));
            }
            added.refs.insert(key, id.into());
        }
        work.elements.push(e);
        added.ids.push(id);
        if let Some((mx, my, t)) = label {
            let tid = next_id(&work);
            let (w, h) = font.measure(&t, LABEL_SIZE);
            let mut te = plain(tid, ElementKind::Text(text_geom(mx - w / 2., my - h - 4., t, LABEL_SIZE)));
            te.stroke = work.elements.last().and_then(|e| e.stroke);
            work.elements.push(te);
            added.ids.push(tid);
        }
    }
    resync_anchors(&mut work, font, false, &HashSet::new());
    *scene = work;
    Ok(added)
}

fn text_geom(x: f32, y: f32, content: String, size: f32) -> TextGeom {
    TextGeom { x, y, content, size, rotation: 0., measured_w: 0., measured_h: 0. }
}

#[allow(clippy::too_many_arguments)]
fn build(
    kind: Kind,
    id: u64,
    spec: &Map<String, Json>,
    cursor: &mut [f32; 2],
    refs: &HashMap<String, u64>,
    scene: &Scene,
    font: &Font,
    import: Import,
) -> Result<Element, String> {
    let width = num(spec, "width")?.unwrap_or(LINE_WIDTH).max(0.5);
    let (x, y) = (num(spec, "x")?, num(spec, "y")?);
    // Unplaced: at the cursor, which moves right past it.
    let mut place = |w: f32| -> (f32, f32) {
        match (x, y) {
            (Some(x), Some(y)) => (x, y),
            (x, y) => {
                let p = (x.unwrap_or(cursor[0]), y.unwrap_or(cursor[1]));
                cursor[0] = p.0 + w + GAP_CROSS;
                p
            }
        }
    };
    let element = match kind {
        k if k.is_box() => {
            let side = if k == Kind::Sticky { STICKY_SIDE } else { BOX_W };
            let w = num(spec, "w")?.unwrap_or(side);
            let h = num(spec, "h")?.unwrap_or(if k == Kind::Sticky { STICKY_SIDE } else { BOX_H });
            if w <= 0. || h <= 0. {
                return Err("w and h must be positive".into());
            }
            let (x, y) = place(w);
            let mut e = plain(id, k.boxed(BoxGeom { x, y, w, h, width, rotation: 0. }));
            e.label = text(spec)?.filter(|t| !t.is_empty());
            if k == Kind::Sticky {
                e.fill = Some(STICKY_PAPER);
            }
            e
        }
        Kind::Text => {
            let content = text(spec)?.filter(|t| !t.is_empty()).ok_or("text needs \"text\"")?;
            let size = num(spec, "size")?.unwrap_or(TEXT_SIZE).clamp(4., 400.);
            let (w, _) = font.measure(&content, size);
            let (x, y) = place(w);
            plain(id, ElementKind::Text(text_geom(x, y, content, size)))
        }
        Kind::Line | Kind::Arrow => {
            let from = endpoint(spec, "from", refs, scene)?;
            let to = endpoint(spec, "to", refs, scene)?;
            let coords = [num(spec, "x1")?, num(spec, "y1")?, num(spec, "x2")?, num(spec, "y2")?];
            if (from.is_none() && coords[..2].iter().any(Option::is_none)) || (to.is_none() && coords[2..].iter().any(Option::is_none)) {
                return Err("a line or arrow needs \"from\"/\"to\" (element ids or refs) or x1,y1 / x2,y2".into());
            }
            let anchor = |id: Option<u64>| id.map(|element_id| SegmentAnchor { element_id, connector: 0 });
            let style = if flag(spec, "dashed")?.unwrap_or(false) { SegmentStyle::Dashed } else { SegmentStyle::Solid };
            let mut seg = SegGeom {
                x1: coords[0].unwrap_or(0.),
                y1: coords[1].unwrap_or(0.),
                x2: coords[2].unwrap_or(0.),
                y2: coords[3].unwrap_or(0.),
                width,
                style,
                start_anchor: anchor(from),
                end_anchor: anchor(to),
                bend: num(spec, "bend")?.unwrap_or(0.).clamp(-2., 2.),
                bend_at: 0.5,
            };
            // A free end facing a bound one: its side picked from the free point.
            if let (Some(a), None) | (None, Some(a)) = (from, to) {
                let e = scene.elements.iter().find(|e| e.id == a).ok_or("anchor vanished")?;
                let b = normalized(anchor_box(&e.kind, font).ok_or("not attachable")?);
                let free = if from.is_some() { [seg.x2, seg.y2] } else { [seg.x1, seg.y1] };
                let (side, _) = facing(b, [free[0], free[1], 0., 0.]);
                if let Some(s) = seg.start_anchor.as_mut().or(seg.end_anchor.as_mut()) {
                    s.connector = side;
                }
            }
            if let (Some(a), Some(b)) = (from, to) {
                let find = |id| scene.elements.iter().find(|e| e.id == id).and_then(|e| anchor_box(&e.kind, font)).map(normalized);
                if let (Some(ba), Some(bb)) = (find(a), find(b)) {
                    let (sa, sb) = facing(ba, bb);
                    seg.start_anchor = Some(SegmentAnchor { element_id: a, connector: sa });
                    seg.end_anchor = Some(SegmentAnchor { element_id: b, connector: sb });
                }
            }
            plain(id, if kind == Kind::Arrow { ElementKind::Arrow(seg) } else { ElementKind::Line(seg) })
        }
        Kind::Draw => {
            let points: Vec<[f32; 2]> = match spec.get("points") {
                Some(Json::Array(a)) => a
                    .iter()
                    .map(|p| match p.as_array().map(|xy| (xy.first().and_then(Json::as_f64), xy.get(1).and_then(Json::as_f64))) {
                        Some((Some(x), Some(y))) => Ok([x as f32, y as f32]),
                        _ => Err("points must be [[x, y], ...]".to_owned()),
                    })
                    .collect::<Result<_, _>>()?,
                _ => return Err("draw needs \"points\": [[x, y], ...]".into()),
            };
            if points.len() < 2 {
                return Err("draw needs at least two points".into());
            }
            plain(id, ElementKind::Draw(Stroke { points, width }))
        }
        Kind::Image => {
            let path = spec.get("path").and_then(Json::as_str).ok_or("image needs \"path\" (an image file)")?;
            let (src, pw, ph) = import(path)?;
            let scale = IMAGE_EDGE / pw.max(ph).max(1.);
            let w = num(spec, "w")?.unwrap_or(pw * scale);
            let h = num(spec, "h")?.unwrap_or(if num(spec, "w")?.is_some() { w * ph / pw.max(1.) } else { ph * scale });
            let (x, y) = place(w);
            plain(id, ElementKind::Image(ImageGeom { src, x, y, w, h, rotation: 0. }))
        }
        _ => unreachable!("every kind is built above"),
    };
    Ok(element)
}

/// `color`, `fill` and `textColor`, where the spec gives them.
fn apply_style(e: &mut Element, spec: &Map<String, Json>) -> Result<(), String> {
    if let Some(c) = color_field(spec, "color")?.or(color_field(spec, "stroke")?) {
        e.stroke = c;
    }
    if let Some(c) = color_field(spec, "fill")? {
        e.fill = c;
    }
    if let Some(c) = color_field(spec, "textColor")?.or(color_field(spec, "text_color")?) {
        e.label_color = c;
    }
    Ok(())
}

// ─── Update / delete / clear ─────────────────────────────────────────────────

fn translate(kind: &mut ElementKind, dx: f32, dy: f32) {
    match kind {
        ElementKind::Draw(s) => s.points.iter_mut().for_each(|p| (p[0], p[1]) = (p[0] + dx, p[1] + dy)),
        ElementKind::Line(s) | ElementKind::Arrow(s) => (s.x1, s.y1, s.x2, s.y2) = (s.x1 + dx, s.y1 + dy, s.x2 + dx, s.y2 + dy),
        ElementKind::Text(t) => (t.x, t.y) = (t.x + dx, t.y + dy),
        ElementKind::Image(im) => (im.x, im.y) = (im.x + dx, im.y + dy),
        ElementKind::Embed(m) => (m.x, m.y) = (m.x + dx, m.y + dy),
        k => {
            if let Some(b) = box_geom_mut(k) {
                (b.x, b.y) = (b.x + dx, b.y + dy);
            }
        }
    }
}

/// Change elements in place: each spec names an `id` and the fields to set.
/// Moving a shape takes its bound arrows along. All or nothing.
pub fn update(scene: &mut Scene, specs: &[Map<String, Json>], font: &Font) -> Result<Vec<u64>, String> {
    let mut work = scene.clone();
    let mut moved = HashSet::new();
    let mut ids = Vec::new();
    let refs = HashMap::new();
    for (i, spec) in specs.iter().enumerate() {
        let at = |e: String| format!("item {i}: {e}");
        let id = spec.get("id").and_then(|v| v.as_u64().or_else(|| v.as_str()?.trim_start_matches('#').parse().ok())).ok_or_else(|| at("needs \"id\"".into()))?;
        let from = endpoint(spec, "from", &refs, &work).map_err(at)?;
        let to = endpoint(spec, "to", &refs, &work).map_err(at)?;
        let ix = work.elements.iter().position(|e| e.id == id).ok_or_else(|| at(format!("no element {id}")))?;
        let e = &mut work.elements[ix];
        let [bx, by, _, _] = bounds(e, font);
        let (x, y) = (num(spec, "x").map_err(at)?, num(spec, "y").map_err(at)?);
        let (dx, dy) = (num(spec, "dx").map_err(at)?.unwrap_or(0.), num(spec, "dy").map_err(at)?.unwrap_or(0.));
        let (dx, dy) = (x.map_or(dx, |x| x - bx + dx), y.map_or(dy, |y| y - by + dy));
        if dx != 0. || dy != 0. {
            translate(&mut e.kind, dx, dy);
            moved.insert(id);
        }
        let (w, h) = (num(spec, "w").map_err(at)?, num(spec, "h").map_err(at)?);
        if w.is_some() || h.is_some() {
            match &mut e.kind {
                ElementKind::Image(im) => (im.w, im.h) = (w.unwrap_or(im.w), h.unwrap_or(im.h)),
                k => match box_geom_mut(k) {
                    Some(b) => (b.w, b.h) = (w.unwrap_or(b.w), h.unwrap_or(b.h)),
                    None => return Err(at(format!("a {} has no w/h", kind_name(&e.kind)))),
                },
            }
            moved.insert(id);
        }
        if let Some(t) = text(spec).map_err(at)? {
            match &mut e.kind {
                ElementKind::Text(tg) => {
                    tg.content = t;
                    (tg.measured_w, tg.measured_h) = (0., 0.);
                    e.styles.clear();
                }
                k if box_geom(k).is_some() => {
                    e.label = Some(t).filter(|t| !t.is_empty());
                    e.styles.clear();
                }
                k => return Err(at(format!("a {} has no text; add a text element", kind_name(k)))),
            }
        }
        if let Some(size) = num(spec, "size").map_err(at)? {
            match &mut e.kind {
                ElementKind::Text(tg) => tg.size = size.clamp(4., 400.),
                k => return Err(at(format!("size is for text, not a {}", kind_name(k)))),
            }
        }
        if let Some(width) = num(spec, "width").map_err(at)? {
            match (&mut e.kind, width.max(0.5)) {
                (ElementKind::Draw(s), w) => s.width = w,
                (ElementKind::Line(s) | ElementKind::Arrow(s), w) => s.width = w,
                (k, w) => match box_geom_mut(k) {
                    Some(b) => b.width = w,
                    None => return Err(at("width is for shapes, lines and ink".into())),
                },
            }
        }
        let seg_fields = ["dashed", "bend", "x1", "y1", "x2", "y2"].iter().any(|k| spec.contains_key(*k)) || from.is_some() || to.is_some();
        if seg_fields {
            let Some(s) = seg_mut(&mut e.kind) else {
                return Err(at("from/to, dashed, bend and x1..y2 are for lines and arrows".into()));
            };
            if let Some(d) = flag(spec, "dashed").map_err(at)? {
                s.style = if d { SegmentStyle::Dashed } else { SegmentStyle::Solid };
            }
            if let Some(b) = num(spec, "bend").map_err(at)? {
                s.bend = b.clamp(-2., 2.);
            }
            for (key, slot, anchor) in [("x1", &mut s.x1, 0), ("y1", &mut s.y1, 0), ("x2", &mut s.x2, 1), ("y2", &mut s.y2, 1)] {
                if let Some(v) = num(spec, key).map_err(at)? {
                    *slot = v;
                    // A dragged-off end comes loose.
                    if anchor == 0 { s.start_anchor = None } else { s.end_anchor = None }
                }
            }
            if let Some(f) = from {
                s.start_anchor = Some(SegmentAnchor { element_id: f, connector: 0 });
                moved.insert(f);
            }
            if let Some(t) = to {
                s.end_anchor = Some(SegmentAnchor { element_id: t, connector: 0 });
                moved.insert(t);
            }
        }
        apply_style(e, spec).map_err(at)?;
        ids.push(id);
    }
    resync_anchors(&mut work, font, false, &moved);
    *scene = work;
    Ok(ids)
}

/// Remove elements; lines bound to them stay, loose at that end. Err lists ids not on the board.
pub fn delete(scene: &mut Scene, ids: &[u64], font: &Font) -> Result<usize, Vec<u64>> {
    let missing: Vec<u64> = ids.iter().copied().filter(|id| !scene.elements.iter().any(|e| e.id == *id)).collect();
    if !missing.is_empty() {
        return Err(missing);
    }
    let before = scene.elements.len();
    scene.elements.retain(|e| !ids.contains(&e.id));
    resync_anchors(scene, font, false, &HashSet::new());
    Ok(before - scene.elements.len())
}

pub fn clear(scene: &mut Scene) -> usize {
    std::mem::take(&mut scene.elements).len()
}

// ─── Layout / fit ────────────────────────────────────────────────────────────

/// Which way a laid-out diagram flows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Down,
    Right,
}

impl Flow {
    pub fn parse(s: &str) -> Option<Flow> {
        match s.trim().to_ascii_lowercase().as_str() {
            "down" | "tb" | "td" | "vertical" | "top-down" => Some(Flow::Down),
            "right" | "lr" | "horizontal" | "left-right" => Some(Flow::Right),
            _ => None,
        }
    }
}

/// Arrange the shapes (and text and images) in layers along the arrows between
/// them, sources first; with no arrows, in a grid. Ink and free lines stay.
/// The arrangement keeps the old top-left corner. Returns how many moved.
pub fn layout(scene: &mut Scene, flow: Flow, font: &Font) -> usize {
    let nodes: Vec<(u64, [f32; 4])> = scene
        .elements
        .iter()
        .filter(|e| e.mindmap.is_none())
        .filter_map(|e| Some((e.id, normalized(anchor_box(&e.kind, font)?))))
        .collect();
    if nodes.is_empty() {
        return 0;
    }
    let index: HashMap<u64, usize> = nodes.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    let edges: Vec<(usize, usize)> = scene
        .elements
        .iter()
        .filter_map(|e| match &e.kind {
            ElementKind::Line(s) | ElementKind::Arrow(s) => Some((*index.get(&s.start_anchor?.element_id)?, *index.get(&s.end_anchor?.element_id)?)),
            _ => None,
        })
        .filter(|(a, b)| a != b)
        .collect();
    let n = nodes.len();
    let linked: HashSet<usize> = edges.iter().flat_map(|(a, b)| [*a, *b]).collect();
    // Longest path from the sources; n rounds bound it on a cycle.
    let mut layer = vec![0usize; n];
    for _ in 0..n {
        let mut changed = false;
        for &(a, b) in &edges {
            if layer[b] < layer[a] + 1 && layer[a] + 1 < n {
                layer[b] = layer[a] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut layers: Vec<Vec<usize>> = Vec::new();
    if edges.is_empty() {
        // A grid, in reading order.
        let cols = (n as f32).sqrt().ceil() as usize;
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| (nodes[a].1[1], nodes[a].1[0]).partial_cmp(&(nodes[b].1[1], nodes[b].1[0])).unwrap_or(std::cmp::Ordering::Equal));
        layers.extend(order.chunks(cols).map(<[usize]>::to_vec));
    } else {
        let deepest = (0..n).filter(|i| linked.contains(i)).map(|i| layer[i]).max().unwrap_or(0);
        layers = vec![Vec::new(); deepest + 1];
        for i in (0..n).filter(|i| linked.contains(i)) {
            layers[layer[i]].push(i);
        }
        // Unconnected shapes: a last row of their own.
        let loose: Vec<usize> = (0..n).filter(|i| !linked.contains(i)).collect();
        if !loose.is_empty() {
            layers.push(loose);
        }
    }
    // Across a layer: by the parents' mean position, else where they were.
    let cross = |b: [f32; 4]| if flow == Flow::Down { b[0] + b[2] / 2. } else { b[1] + b[3] / 2. };
    let mut pos: Vec<f32> = nodes.iter().map(|(_, b)| cross(*b)).collect();
    for l in &mut layers {
        let key = |i: usize| {
            let parents: Vec<f32> = edges.iter().filter(|(_, b)| *b == i).map(|(a, _)| pos[*a]).collect();
            if parents.is_empty() { pos[i] } else { parents.iter().sum::<f32>() / parents.len() as f32 }
        };
        let mut keyed: Vec<(f32, usize)> = l.iter().map(|&i| (key(i), i)).collect();
        keyed.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        *l = keyed.into_iter().map(|(_, i)| i).collect();
        for (rank, &i) in l.iter().enumerate() {
            pos[i] = rank as f32;
        }
    }
    // Place: layers along the flow, each centred across it.
    // A box's thickness along the flow, and its span across it.
    let main = |b: [f32; 4]| if flow == Flow::Down { b[3] } else { b[2] };
    let span = |b: [f32; 4]| if flow == Flow::Down { b[2] } else { b[3] };
    let widest = layers.iter().map(|l| l.iter().map(|&i| span(nodes[i].1)).sum::<f32>() + GAP_CROSS * (l.len().saturating_sub(1)) as f32).fold(0., f32::max);
    let origin = nodes.iter().fold([f32::MAX, f32::MAX], |o, (_, b)| [o[0].min(b[0]), o[1].min(b[1])]);
    let mut target: HashMap<u64, [f32; 2]> = HashMap::new();
    let mut along = 0.;
    for l in &layers {
        let total = l.iter().map(|&i| span(nodes[i].1)).sum::<f32>() + GAP_CROSS * (l.len().saturating_sub(1)) as f32;
        let thick = l.iter().map(|&i| main(nodes[i].1)).fold(0., f32::max);
        let mut across = (widest - total) / 2.;
        for &i in l {
            let b = nodes[i].1;
            // Centred in the layer's thickness.
            let offset = along + (thick - main(b)) / 2.;
            let p = if flow == Flow::Down { [origin[0] + across, origin[1] + offset] } else { [origin[0] + offset, origin[1] + across] };
            target.insert(nodes[i].0, p);
            across += span(b) + GAP_CROSS;
        }
        along += thick + GAP_MAIN;
    }
    let mut moved = 0;
    for e in &mut scene.elements {
        let Some(&[tx, ty]) = target.get(&e.id) else { continue };
        let Some([x, y, _, _]) = anchor_box(&e.kind, font).map(normalized) else { continue };
        if (tx - x).abs() > 0.01 || (ty - y).abs() > 0.01 {
            translate(&mut e.kind, tx - x, ty - y);
            moved += 1;
        }
    }
    resync_anchors(scene, font, true, &HashSet::new());
    moved
}

/// The camera that shows the whole board in a `viewport` of pixels, never above 100%.
pub fn fit(scene: &Scene, font: &Font, viewport: (f32, f32)) -> Camera {
    let Some([x, y, w, h]) = scene_bounds(scene, font) else {
        return Camera::default();
    };
    let pad = 40.;
    let (vw, vh) = (viewport.0.max(2. * pad + 1.), viewport.1.max(2. * pad + 1.));
    let zoom = ((vw - 2. * pad) / w.max(1.)).min((vh - 2. * pad) / h.max(1.)).clamp(MIN_ZOOM, MAX_FIT_ZOOM);
    Camera { x: x + w / 2. - vw / 2. / zoom, y: y + h / 2. - vh / 2. / zoom, zoom }
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
