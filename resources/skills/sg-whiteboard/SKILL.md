---
name: sg-whiteboard
description: Draws on the whiteboard pane of this SplitGrid workspace through $SPLITGRID_WHITEBOARD_CLI - architecture sketches, plans, flowcharts, mind maps, sticky notes - in one batch call, reads what is on the board (the user's own drawings and edits included), moves, restyles and deletes elements, lays a diagram out along its arrows, fits the view, and exports the board as PNG or SVG. Use it whenever a diagram, sketch or visual plan would help the user, when they ask to draw, sketch, diagram or visualise something, and to read or build on what the user drew on the board, even when they don't mention the whiteboard. Prefer it over ASCII art and Mermaid for anything the user should see and rearrange. Requires a SplitGrid terminal ($SPLITGRID_WHITEBOARD_CLI set).
---

# SplitGrid whiteboard

This CLI draws on the workspace's whiteboard pane, an infinite canvas the user
sees live. The user can move, restyle and extend what you draw, and you can read
their changes back, so the board is shared work, not output.

```sh
"$SPLITGRID_WHITEBOARD_CLI" <command> [args...]
```

If `$SPLITGRID_WHITEBOARD_CLI` is empty, this is not a SplitGrid terminal (or
whiteboard control is off), and this skill does not apply. Each call prints one
JSON line: `{"ok":true, ...}` or `{"ok":false,"error":"...","message":"..."}`.
Check `ok` after every call.

## Rules

- **Read before you change.** The user may have drawn or moved things since
  your last call. Run `get` first and work from the ids it returns. Never assume
  the board is as you left it.
- **Draw a diagram in one `add` call.** Pass a JSON array. Give each shape a
  `ref` and connect arrows by those refs. Ids are assigned by the board and come
  back in the reply (`added`, `refs`).
- **Let `layout` place things** unless position matters. Shapes without `x`/`y`
  go in a row under what is already there. `layout down` (or `right`) then
  arranges them in layers along their arrows. Add `--fit` so the user sees it all.
- **Don't wipe the user's work.** Use `clear` only when the user asks for it.
  To redo your own diagram, `delete` the ids you made.
- **Scope is this workspace's whiteboard**: the first one, unless you pass
  `--board <id>` (see `list`). `add` and `open` create one if there is none, in
  this agent's zone. A subagent adds `--zone <name>`, as with
  `$SPLITGRID_TERMINAL_CLI`.

## Typical flow

```sh
"$SPLITGRID_WHITEBOARD_CLI" get                     # what is on the board now
"$SPLITGRID_WHITEBOARD_CLI" add '[
  {"kind":"round_rect","ref":"web","text":"Web app"},
  {"kind":"rect","ref":"api","text":"API","fill":"#dbeafe"},
  {"kind":"ellipse","ref":"db","text":"Postgres"},
  {"kind":"sticky","ref":"q","text":"Cache sessions?"},
  {"kind":"arrow","from":"web","to":"api","text":"HTTPS"},
  {"kind":"arrow","from":"api","to":"db","dashed":true}
]'
# -> {"ok":true,"board":"c-…","added":[0,1,2,3,4,5,6],"refs":{"web":0,"api":1,"db":2,"q":3},"elements":7}
"$SPLITGRID_WHITEBOARD_CLI" layout down --fit       # tidy and show it all
"$SPLITGRID_WHITEBOARD_CLI" screenshot              # -> {"path":"/…/splitgrid-whiteboard-….png"}: look at it
```

An arrow's `text` becomes a separate text element at its middle, so `added` can
hold more ids than the items you sent.

## Elements

Each `add` item is an object:

| field | meaning |
| --- | --- |
| `kind` | `rect`, `round_rect`, `ellipse`, `diamond`, `triangle`, `hexagon`, `star`, `sticky`, `text`, `arrow`, `line`, `draw`, `image` |
| `ref` | your name for it, used by `from`/`to` later in the same batch |
| `x`, `y`, `w`, `h` | top-left and size in board units. Boxes default to 160×80 and stickies to 160×160 |
| `text` | a shape's or sticky's label (centred, wrapped to fit), a `text` element's content, or an arrow's label |
| `from`, `to` | arrows and lines: an element id or a ref. Bound ends follow the shapes when they move. Use `x1,y1,x2,y2` for free ends |
| `color`, `fill`, `textColor` | `#rrggbb`, `#rrggbbaa` or a name (`red orange yellow green teal blue purple pink brown gray black white`). Without `color` the ink follows the theme |
| `dashed`, `bend` | arrows and lines: a dashed stroke; a curve from -2 to 2 |
| `size`, `width` | text size (default 18); stroke width |
| `group` | items with the same value select and move as one |
| `points` | `draw`: `[[x,y], …]` |
| `path` | `image`: an image file (png, jpg, gif, webp), copied onto the board |

`update` takes objects with `id` and the fields to change: `x`/`y` (move to),
`dx`/`dy` (move by), `w`, `h`, `text`, colours, `size`, `width`, `dashed`,
`bend`, `from`/`to` (rebind), `x1…y2` (set a free end). A moved shape takes its
bound arrows along.

Any `add` or `update` is all or nothing: one bad item fails the call, the
message names it (`item 2: …`), and the board is left unchanged.

## Commands

```sh
"$SPLITGRID_WHITEBOARD_CLI" help                         # the authoritative list, with the element fields

"$SPLITGRID_WHITEBOARD_CLI" list                         # whiteboards in this workspace and which is targeted
"$SPLITGRID_WHITEBOARD_CLI" open [--new]                 # open a whiteboard pane if there is none (--new: another)
"$SPLITGRID_WHITEBOARD_CLI" get [id ...]                 # elements: id, kind, x/y/w/h or x1..y2, text, colours, from/to

"$SPLITGRID_WHITEBOARD_CLI" add '<json>' [--fit]         # one object or an array; or: add --file diagram.json
"$SPLITGRID_WHITEBOARD_CLI" update '<json>' [--fit]      # [{"id":3,"x":400},{"id":5,"text":"v2","fill":"green"}]
"$SPLITGRID_WHITEBOARD_CLI" delete <id> [id ...]
"$SPLITGRID_WHITEBOARD_CLI" clear                        # everything (only when the user asks)

"$SPLITGRID_WHITEBOARD_CLI" layout [down|right] [--fit]  # layers along the arrows; a grid when there are none
"$SPLITGRID_WHITEBOARD_CLI" fit                          # zoom and pan the pane to show the whole board
"$SPLITGRID_WHITEBOARD_CLI" export <file.png|file.svg> [--scale N]   # the whole board on white
"$SPLITGRID_WHITEBOARD_CLI" screenshot [file.png] [--scale N]       # a PNG (a temp file by default); prints its path
"$SPLITGRID_WHITEBOARD_CLI" undo                         # the board's last change, yours or the user's (like ⌘Z)
```

Relative paths are resolved from this terminal's directory. `export` and
`screenshot` render the whole board, not what the pane shows right now.

Each of your edits is one step in the board's own undo history, so the user
can take it back with ⌘Z, and their selection stays. `undo` here steps back
through that same history, so it undoes the user's last change if they made one
after yours.

When a reply reports `targetedMultiple`, the workspace has several whiteboards
and the command acted on the first. Pass `--board <id>` if the user meant another.

## Errors

- `whiteboard_disabled`: whiteboard access is off. Ask the user to enable "Allow
  agents to draw on the whiteboard" in Settings → Agent integrations.
- `no_board`: there is no whiteboard yet. Run `open`, or `add`, which opens one.
- `bad_json` / `bad_element`: the batch isn't valid. `message` names the item and
  the field. Nothing was changed.
- `not_found`: an id that isn't on the board (`missing` lists them), or a
  `--board` that isn't in this workspace. Run `get` or `list`.
- `bad_file`: the `--file` couldn't be read.
- `empty_board` / `export_failed`: nothing to export, or the file couldn't be written.
- `nothing_to_undo`, `bad_direction`, `bad_scale`, `bad_path`, `missing_id`,
  `unknown_command`: read `message`.
