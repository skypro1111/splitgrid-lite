//! `sg-whiteboard` commands: an agent draws on the whiteboard of ITS OWN
//! workspace through `$SPLITGRID_WHITEBOARD_CLI` — reads the elements, adds a
//! diagram in one batch, moves and restyles, lays out, exports a PNG — while
//! the user sees it live and rearranges it.
//!
//! Lite only (the Electron app has no whiteboard). The rules are the SQL
//! bridge's: the same token, a switch of its own in Settings → Agent
//! integrations (`agentWhiteboardControl`), the workspace's first board unless
//! `--board <id>` names another (the board is shared, not owned), and a board
//! opened for the agent goes in its zone (`--zone/--at/--split`).
//!
//! The edits themselves are whiteboard/ops.rs; here they are parsed, aimed and
//! applied to the live board.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::{Context, Window};
use gpui_whiteboard::Scene;
use serde_json::{Value as Json, json};

use super::AgentConfig;
use super::server::Request;
use super::terminal_cmd::{ZoneFlags, fail, label_of, ok, reply, take_zone_flags, valid_zone_name, zone_panes};
use super::zones::{self, DEFAULT_ZONE, OpenArgs, ZoneOwner, ZoneSplit};
use crate::app::AppView;
use crate::model::workspace::{Container, ContentType, new_id};
use crate::whiteboard::{export, ops};

/// The settings key of the switch (needs `agentIntegrations` too).
pub const SETTING: &str = "agentWhiteboardControl";
const MAX_SCALE: f32 = 8.;

// ─── Gate + env ──────────────────────────────────────────────────────────────

/// Whiteboard control, fresh from `app-settings.json`.
pub fn enabled(cfg: &AgentConfig) -> bool {
    let v: Json = std::fs::read(&cfg.settings_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let on = |k: &str| v.get(k).and_then(Json::as_bool).unwrap_or(false);
    on("agentIntegrations") && on(SETTING)
}

/// The SPLITGRID_WHITEBOARD_* env of a new terminal.
pub fn add_env(cfg: &AgentConfig, env: &mut HashMap<String, String>) {
    if !enabled(cfg) {
        return;
    }
    env.insert("SPLITGRID_WHITEBOARD_ENDPOINT".into(), format!("http://127.0.0.1:{}/whiteboard", cfg.port));
    env.insert(
        "SPLITGRID_WHITEBOARD_CLI".into(),
        cfg.helpers.join(crate::platform::helper_script_name("splitgrid-whiteboard")).to_string_lossy().into_owned(),
    );
    env.insert("SPLITGRID_WHITEBOARD_TOKEN".into(), cfg.token.clone());
}

fn help() -> Json {
    ok(json!({
        "usage": "splitgrid-whiteboard <command> [args] [--board <id>]   (acts on the whiteboard in YOUR workspace; the first one unless --board)",
        "commands": [
            "list                          — whiteboards in this workspace + which is targeted",
            "open [--new]                  — open a whiteboard pane if there is none (--new: another one)",
            "     [--zone <name>] [--split right|down] [--at <pane>]  — where a new pane goes in your zone",
            "get [id ...]                  — the board's elements (all, or these ids) as JSON",
            "add <json> | --file <path>    — add one element or a batch (array); opens a board if none. [--fit]",
            "update <json> | --file <path> — change elements: each object has \"id\" plus the fields to set. [--fit]",
            "delete <id> [id ...]          — remove elements (arrows bound to them stay, loose at that end)",
            "clear                         — remove everything",
            "layout [down|right] [--fit]   — arrange shapes in layers along their arrows (a grid if none)",
            "fit                           — zoom and pan the pane so the whole board shows",
            "export <path.png|path.svg> [--scale N]  — the whole board as a picture (white background)",
            "screenshot [path] [--scale N] — export a PNG (to a temp file without a path) and print its path",
            "undo                          — undo the last change on the board (the user's or an agent's, like ⌘Z)",
        ],
        "element": {
            "kind": ops_kinds(),
            "ref": "a name for this element, so arrows later in the same batch can say from/to it",
            "x, y, w, h": "world units; top-left. Boxes default to 160x80 (sticky 160x160); without x/y they go in a row under the board",
            "text": "a shape's or sticky's label, a text element's content, or a label at an arrow's middle",
            "from, to": "arrows/lines: element ids or refs (bound: they follow the shapes); or x1,y1,x2,y2 for free ends",
            "color, fill, textColor": "#rrggbb, #rrggbbaa or a name (red, orange, yellow, green, teal, blue, purple, pink, gray, black, white); \"none\" clears",
            "other": "dashed (bool), bend (-2..2, curves a line), width (stroke), size (text), group (same value = one group), points ([[x,y],...] for draw), path (image file for image)",
            "update": "id plus any of: x, y (move to), dx, dy (move by), w, h, text, color, fill, textColor, size, width, dashed, bend, from, to, x1..y2",
        },
        "example": r#"add '[{"kind":"rect","ref":"api","text":"API"},{"kind":"ellipse","ref":"db","text":"DB"},{"kind":"arrow","from":"api","to":"db","text":"SQL"}]' then: layout down --fit"#,
    }))
}

fn ops_kinds() -> &'static str {
    "rect | round_rect | ellipse | diamond | triangle | hexagon | star | sticky | text | arrow | line | draw | image"
}

// ─── Parsing ─────────────────────────────────────────────────────────────────

/// Where a batch comes from: the argument itself, or a JSON file.
#[derive(Debug, PartialEq)]
pub enum Source {
    Inline(String),
    File(String),
}

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Help,
    List,
    Open { new: bool },
    Get(Vec<u64>),
    Add(Source),
    Update(Source),
    Delete(Vec<u64>),
    Clear,
    Layout(ops::Flow),
    Fit,
    Export { path: String, scale: f32 },
    Screenshot { path: Option<String>, scale: f32 },
    Undo,
}

impl Cmd {
    /// Commands that open a board when the workspace has none.
    fn opens(&self) -> bool {
        matches!(self, Cmd::Open { .. } | Cmd::Add(_))
    }
}

/// A command with its targeting.
#[derive(Debug)]
pub struct Parsed {
    pub cmd: Cmd,
    pub board: Option<String>,
    pub fit: bool,
    pub zone: ZoneFlags,
}

/// `--name value` or `--name=value`, taken out of `args`.
fn take_opt(args: &mut Vec<String>, name: &str) -> Result<Option<String>, Json> {
    let eq = format!("{name}=");
    if let Some(i) = args.iter().position(|a| a == name) {
        if i + 1 >= args.len() {
            return Err(fail("usage", format!("{name} needs a value")));
        }
        let v = args.remove(i + 1);
        args.remove(i);
        return Ok(Some(v));
    }
    Ok(args.iter().position(|a| a.starts_with(&eq)).map(|i| args.remove(i)[eq.len()..].to_owned()))
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != name);
    args.len() != before
}

fn ids(args: &[String]) -> Result<Vec<u64>, Json> {
    args.iter()
        .flat_map(|a| a.split([',', ' ']))
        .filter(|a| !a.is_empty())
        .map(|a| a.trim_start_matches('#').parse::<u64>().map_err(|_| fail("bad_id", format!("{a:?} is not an element id"))))
        .collect()
}

fn scale(args: &mut Vec<String>) -> Result<f32, Json> {
    match take_opt(args, "--scale")? {
        None => Ok(2.),
        Some(s) => match s.parse::<f32>() {
            Ok(v) if v > 0. && v <= MAX_SCALE => Ok(v),
            _ => Err(fail("bad_scale", format!("--scale takes a number above 0, up to {MAX_SCALE}"))),
        },
    }
}

/// A batch argument: `--file <path>`, else the rest of the arguments as JSON.
fn source(args: &mut Vec<String>, cmd: &str) -> Result<Source, Json> {
    if let Some(path) = take_opt(args, "--file")? {
        return Ok(Source::File(path));
    }
    let text = args.join(" ");
    if text.trim().is_empty() {
        return Err(fail("missing_json", format!("usage: {cmd} '<json object or array>'  or  {cmd} --file <path.json>")));
    }
    Ok(Source::Inline(text))
}

pub fn parse(argv: &[String]) -> Result<Parsed, Json> {
    let Some(first) = argv.first() else {
        return Err(fail("empty_command", "usage: splitgrid-whiteboard <cmd> [args]"));
    };
    let cmd = first.trim().to_lowercase();
    let (zone, rest) = take_zone_flags(&argv[1..]);
    let mut rest = rest;
    let board = take_opt(&mut rest, "--board")?;
    let fit = take_flag(&mut rest, "--fit");
    let cmd = match cmd.as_str() {
        "help" | "--help" | "-h" => Cmd::Help,
        "list" | "boards" => Cmd::List,
        "open" => Cmd::Open { new: take_flag(&mut rest, "--new") },
        "get" | "elements" | "read" => Cmd::Get(ids(&rest)?),
        "add" => Cmd::Add(source(&mut rest, "add")?),
        "update" | "set" => Cmd::Update(source(&mut rest, "update")?),
        "delete" | "remove" | "rm" => {
            let ids = ids(&rest)?;
            if ids.is_empty() {
                return Err(fail("missing_id", "usage: delete <id> [id ...]  (see: get)"));
            }
            Cmd::Delete(ids)
        }
        "clear" => Cmd::Clear,
        "layout" => match rest.first() {
            None => Cmd::Layout(ops::Flow::Down),
            Some(f) => Cmd::Layout(ops::Flow::parse(f).ok_or_else(|| fail("bad_direction", "layout takes down or right"))?),
        },
        "fit" | "zoom-to-fit" => Cmd::Fit,
        "export" => {
            let scale = scale(&mut rest)?;
            let path = rest.join(" ").trim().to_owned();
            let ext = Path::new(&path).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
            if !matches!(ext.as_deref(), Some("png" | "svg")) {
                return Err(fail("bad_path", "usage: export <path.png|path.svg> [--scale N]"));
            }
            Cmd::Export { path, scale }
        }
        "screenshot" => {
            let scale = scale(&mut rest)?;
            Cmd::Screenshot { path: Some(rest.join(" ").trim().to_owned()).filter(|p| !p.is_empty()), scale }
        }
        "undo" => Cmd::Undo,
        other => return Err(fail("unknown_command", format!("unknown command: {other}  (see: help)"))),
    };
    Ok(Parsed { cmd, board, fit, zone })
}

fn resolve_path(raw: &str, cwd: Option<&str>) -> PathBuf {
    let p = PathBuf::from(crate::grid::expand_tilde(raw.trim()));
    match cwd {
        Some(dir) if p.is_relative() => Path::new(dir).join(p),
        _ => p,
    }
}

/// Apply an edit to a copy of `scene`: the new board and the reply's data, or a failure reply.
pub fn edit(cmd: &Cmd, scene: &Scene, dir: &Path, cwd: Option<&str>, viewport: (f32, f32), fit: bool) -> Result<(Scene, Json), Json> {
    let font = gpui_whiteboard::Font::default();
    let mut next = scene.clone();
    let batch = |src: &Source| -> Result<_, Json> {
        let text = match src {
            Source::Inline(t) => t.clone(),
            Source::File(p) => {
                let path = resolve_path(p, cwd);
                std::fs::read_to_string(&path).map_err(|e| fail("bad_file", format!("{}: {e}", path.display())))?
            }
        };
        ops::specs_from(&text).map_err(|e| fail("bad_json", e))
    };
    let data = match cmd {
        Cmd::Add(src) => {
            let specs = batch(src)?;
            let mut import = |p: &str| crate::whiteboard::doc::import_image(dir, &resolve_path(p, cwd));
            let added = ops::add(&mut next, &specs, &font, &mut import).map_err(|e| fail("bad_element", e))?;
            json!({ "added": added.ids, "refs": added.refs })
        }
        Cmd::Update(src) => {
            let specs = batch(src)?;
            json!({ "updated": ops::update(&mut next, &specs, &font).map_err(|e| fail("bad_element", e))? })
        }
        Cmd::Delete(ids) => match ops::delete(&mut next, ids, &font) {
            Ok(n) => json!({ "deleted": n }),
            Err(missing) => return Err(reply(false, Some("not_found"), json!({ "message": "no such elements (see: get)", "missing": missing }))),
        },
        Cmd::Clear => json!({ "deleted": ops::clear(&mut next) }),
        Cmd::Layout(flow) => json!({ "moved": ops::layout(&mut next, *flow, &font) }),
        Cmd::Fit => json!({}),
        _ => return Err(fail("internal", "not an edit")),
    };
    if fit || *cmd == Cmd::Fit {
        next.camera = ops::fit(&next, &font, viewport);
    }
    Ok((next, data))
}

impl AppView {
    /// `POST /whiteboard`: the token, the switch, then the command.
    pub(crate) fn handle_whiteboard_request(&mut self, req: Request, cfg: &AgentConfig, window: &mut Window, cx: &mut Context<Self>) {
        if !cfg.is_token(&req.body["token"]) {
            req.respond(json!({ "ok": false, "error": "unauthorized" }));
            return;
        }
        if !enabled(cfg) {
            req.respond(fail("whiteboard_disabled", "Whiteboard agent access is disabled. Ask the user to enable it in Settings → Agent integrations."));
            return;
        }
        let argv: Vec<String> = req.body["argv"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
        let terminal = req.body["terminal"].as_str().unwrap_or_default().to_owned();
        let answer = self.run_whiteboard_command(&terminal, &argv, window, cx);
        req.respond(answer);
    }

    /// Run one `sg-whiteboard` command for the agent in pane `terminal`.
    pub(crate) fn run_whiteboard_command(&mut self, terminal: &str, argv: &[String], window: &mut Window, cx: &mut Context<Self>) -> Json {
        let parsed = match parse(argv) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if parsed.cmd == Cmd::Help {
            return help();
        }
        let Some(ws_ix) = self.state.workspaces.iter().position(|w| w.container(terminal).is_some()) else {
            return fail("no_workspace", "cannot locate the calling terminal's workspace");
        };
        let boards: Vec<String> =
            self.state.workspaces[ws_ix].containers.iter().filter(|c| c.content.kind == ContentType::Whiteboard).map(|c| c.id.clone()).collect();
        if parsed.cmd == Cmd::List {
            return self.whiteboard_list(ws_ix, &boards, cx);
        }

        // The board: --board, else the first; a new one for open/add when there is none (or open --new).
        let mut created = false;
        let id = match (&parsed.board, boards.first()) {
            (Some(b), _) if boards.contains(b) => b.clone(),
            (Some(b), _) => return reply(false, Some("not_found"), json!({ "message": format!("no whiteboard {b} in this workspace (see: list)"), "boards": boards })),
            (None, Some(first)) if parsed.cmd != (Cmd::Open { new: true }) => first.clone(),
            _ if parsed.cmd.opens() => match self.whiteboard_open_pane(ws_ix, terminal, &parsed.zone, cx) {
                Ok(id) => {
                    created = true;
                    id
                }
                Err(e) => return e,
            },
            _ => return fail("no_board", "this workspace has no whiteboard; run: open  (or add, which opens one)"),
        };
        let mut data = json!({ "board": id });
        if parsed.cmd.opens() {
            data["created"] = created.into();
        }
        if boards.len() > 1 && parsed.board.is_none() {
            data["targetedMultiple"] = boards.len().into();
        }
        let cwd = self.whiteboard_cwd(terminal);
        let Some(board) = self.whiteboard(&id, cx) else {
            return fail("board_unavailable", "the whiteboard's board id is missing or invalid");
        };
        let (dir, viewport) = (board.dir.clone(), board.viewport(cx));
        let scene = board.view.read(cx).scene().clone();
        let font = gpui_whiteboard::Font::default();
        let more = match &parsed.cmd {
            Cmd::Open { .. } => json!({ "elements": scene.elements.len() }),
            Cmd::Get(ids) => match ops::describe_some(&scene, &font, ids) {
                Ok(list) => json!({ "camera": { "x": scene.camera.x, "y": scene.camera.y, "zoom": scene.camera.zoom }, "elements": list }),
                Err(missing) => return reply(false, Some("not_found"), json!({ "message": "no such elements (see: get)", "missing": missing })),
            },
            Cmd::Export { path, scale } => match self.whiteboard_export(&scene, &dir, &resolve_path(path, cwd.as_deref()), *scale) {
                Ok(v) => v,
                Err(e) => return e,
            },
            Cmd::Screenshot { path, scale } => {
                let path = match path {
                    Some(p) => resolve_path(p, cwd.as_deref()),
                    None => std::env::temp_dir().join(format!("splitgrid-whiteboard-{id}-{}.png", crate::model::workspace::now_ms())),
                };
                match self.whiteboard_export(&scene, &dir, &path, *scale) {
                    Ok(v) => v,
                    Err(e) => return e,
                }
            }
            Cmd::Undo => {
                if !self.whiteboard_undo(&id, window, cx) {
                    return fail("nothing_to_undo", "nothing to undo on this board");
                }
                json!({ "undone": true })
            }
            cmd => match edit(cmd, &scene, &dir, cwd.as_deref(), viewport, parsed.fit) {
                Ok((next, more)) => {
                    let count = next.elements.len();
                    self.set_whiteboard_scene(&id, next, cx);
                    let mut more = more;
                    more["elements"] = count.into();
                    more
                }
                Err(e) => return e,
            },
        };
        if let (Json::Object(d), Json::Object(m)) = (&mut data, more) {
            d.extend(m);
        }
        ok(data)
    }

    /// The view's ⌘Z: its last change, the user's or an agent's. False when there was none.
    fn whiteboard_undo(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.whiteboards.get(id).map(|b| b.view.clone()) else { return false };
        let before = view.read(cx).scene().to_json();
        view.update(cx, |v, cx| v.undo(window, cx));
        view.read(cx).scene().to_json() != before
    }

    fn whiteboard_export(&self, scene: &Scene, dir: &Path, path: &Path, scale: f32) -> Result<Json, Json> {
        let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        let (bytes, size) = if svg {
            let text = export::svg(scene, dir).ok_or_else(|| fail("empty_board", "the board is empty"))?;
            (text.into_bytes(), None)
        } else {
            let (bytes, w, h) = export::png(scene, dir, scale).map_err(|e| fail("export_failed", e))?;
            (bytes, Some((w, h)))
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| fail("export_failed", format!("{}: {e}", parent.display())))?;
        }
        std::fs::write(path, &bytes).map_err(|e| fail("export_failed", format!("{}: {e}", path.display())))?;
        let mut v = json!({ "path": path.to_string_lossy(), "bytes": bytes.len() });
        if let Some((w, h)) = size {
            v["width"] = w.into();
            v["height"] = h.into();
        }
        Ok(v)
    }

    /// The calling terminal's working directory (relative paths).
    fn whiteboard_cwd(&self, terminal: &str) -> Option<String> {
        self.panes
            .get(terminal)
            .and_then(|p| p.process.as_ref()?.cwd.clone())
            .or_else(|| self.state.workspaces.iter().find_map(|w| w.container(terminal)).and_then(|c| c.content.cwd.clone()))
    }

    fn whiteboard_list(&mut self, ws_ix: usize, boards: &[String], cx: &mut Context<Self>) -> Json {
        let name = self.state.workspaces[ws_ix].name.clone();
        let target = boards.first().cloned();
        let list: Vec<Json> = boards
            .iter()
            .map(|id| {
                let label = self.state.workspaces[ws_ix].container(id).map(|c| label_of(c, None)).unwrap_or_default();
                let elements = self.whiteboard(id, cx).map(|b| b.view.read(cx).scene().elements.len());
                json!({ "id": id, "label": label, "targeted": Some(id) == target.as_ref(), "elements": elements })
            })
            .collect();
        ok(json!({ "workspace": name, "targeted": target, "boards": list }))
    }

    /// A new whiteboard pane in the caller's zone; its container id.
    fn whiteboard_open_pane(&mut self, ws_ix: usize, terminal: &str, flags: &ZoneFlags, cx: &mut Context<Self>) -> Result<String, Json> {
        if let Some(z) = &flags.zone
            && !valid_zone_name(z)
        {
            return Err(fail("bad_zone", "--zone takes a short name: letters, digits, \"-\", \"_\" or \".\" (up to 40)"));
        }
        let split = match ZoneSplit::parse(flags.split.as_deref()) {
            None => None,
            Some(Some(s)) => Some(s),
            Some(None) => return Err(fail("bad_split", "--split takes right or down")),
        };
        let owner = ZoneOwner::new(terminal, flags.zone.as_deref());
        let ws = &self.state.workspaces[ws_ix];
        if let Some(at) = &flags.at
            && !zones::zone_layout(ws.layout_tree.as_ref(), &owner).main.contains(at)
        {
            let panes = zone_panes(ws, &owner);
            let message = if panes.as_array().is_some_and(|a| !a.is_empty()) { "--at must be one of your zone's regular panes" } else { "your zone has no panes yet; open one without --at" };
            return Err(reply(false, Some("not_in_zone"), json!({ "message": message, "zone": owner.name, "panes": panes })));
        }
        let caller_label = ws.container(terminal).map(|c| label_of(c, self.process_name(terminal))).unwrap_or_else(|| "Agent".into());
        let zone_label = if owner.name == DEFAULT_ZONE { caller_label } else { format!("{caller_label} · {}", owner.name) };
        let id = new_id("c");
        let ws = &mut self.state.workspaces[ws_ix];
        let args = OpenArgs { owner: &owner, label: &zone_label, new_id: &id, anchor_id: Some(terminal), at: flags.at.as_deref(), split, background: false };
        match zones::open_in_zone(ws.layout_tree.take(), &args) {
            Ok(tree) => ws.layout_tree = Some(tree),
            Err(message) => return Err(fail("not_in_zone", message)),
        }
        ws.containers.push(Container { id: id.clone(), content: crate::whiteboard::new_content() });
        ws.updated_at = crate::model::workspace::now_ms();
        self.changed(cx);
        Ok(id)
    }
}

#[cfg(test)]
#[path = "whiteboard_cmd_tests.rs"]
mod tests;
