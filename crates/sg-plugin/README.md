# sg-plugin

Plugin panes for SplitGrid Lite: the wire protocol, the plugin-side SDK and the host-side session, in one std-only
crate (dependencies: `serde`, `serde_json`, `libc`). Its `Cargo.toml` inherits nothing from the workspace, so a
plugin in another repository can depend on it by path:

```toml
[dependencies]
sg-plugin = { path = "../splitgrid-rs/crates/sg-plugin" }
serde_json = "1"
```

| Module | For | What |
|---|---|---|
| `proto` | both sides | message types, framing, limits, `PROTOCOL` |
| `sdk` | plugins | `Plugin` trait, `Host` handle, `run()` |
| `host` | Lite | `Manifest`, `discover()`, `Session` |

`cargo run -p sg-plugin --bin sg-plugin-demo` builds the demo plugin (it expects to be spawned by a host).

## A plugin folder

```
<data>/plugins/forma/
├── plugin.json
├── SKILL.md            (optional, see "skill")
└── bin/sg-forma        (the executable)
```

Lite starts the executable once per open pane, with the plugin folder as its working directory and
`SPLITGRID_PLUGIN_ID=<id>` in its environment, and talks to it over stdin/stdout. stderr goes to Lite's log.

### `plugin.json`

```json
{
  "id": "forma",
  "name": "Forma",
  "version": "0.1.0",
  "protocol": 1,
  "description": "3D modelling viewer",
  "glyph": "◆",
  "color": "#e0a040",
  "exec": "bin/sg-forma",
  "args": [],
  "toolbar": [
    { "id": "front", "label": "Front", "tooltip": "Front view", "command": ["view", "front"] },
    { "separator": true }
  ],
  "commands": [ { "name": "eval", "usage": "eval <script>", "summary": "Run a script" } ],
  "skill": { "name": "sg-forma", "file": "SKILL.md" }
}
```

| Field | Required | Rule |
|---|---|---|
| `id` | yes | `[a-z0-9][a-z0-9-]{0,31}`, equal to the folder name |
| `name` | yes | not empty |
| `version` | yes | free text |
| `protocol` | yes | equal to `sg_plugin::PROTOCOL` (1) |
| `description` | no | free text |
| `glyph` | yes | 1–3 characters (counted as chars), shown in Lite's type picker |
| `color` | yes | `#rrggbb`, the glyph's colour |
| `exec` | yes | relative path, no `..`, resolves (after symlinks) to an executable regular file inside the folder |
| `args` | no | passed to `exec` |
| `toolbar` | no | buttons (`id` unique and non-empty, `label` non-empty, `command` non-empty argv, `tooltip` optional) or `{"separator": true}` |
| `commands` | no | documentation the host returns for `help` |
| `skill` | no | `name`: same charset as `id` (`sg-<id>` by convention); `file`: same rules as `exec`, minus the execute bit |

Unknown fields are ignored. `Manifest::load(dir)` returns the first problem as a `ManifestError` (one variant per
reason, with a `Display` sentence for Settings); `discover(plugins_dir)` loads every subfolder (skipping dot-names
and files, following folder symlinks) and returns `Vec<Result<Manifest, Invalid>>` sorted by folder name.

## Protocol 1

Every message, in both directions:

```
[u32 LE json_len][u32 LE blob_len][json bytes][blob bytes]
```

The JSON is an object tagged by `"type"`. The blob holds a frame's pixels and is empty otherwise. Readers reject
`json_len > 16 MiB` and `blob_len > 256 MiB` before allocating anything; such a header, or a stream cut inside a
message, ends the session. Unknown message types, unknown fields and unknown enum values (mouse kind, button,
source, cursor, format, log level) decode to fallbacks and are skipped or tolerated; a known type with a body that
doesn't decode is skipped with a warning.

**Handshake.** The host sends `init` first (with `protocol: 1`); the plugin answers `ready` with its protocol. A
plugin given another version answers `ready` with its own and exits (the SDK's `run` returns `InvalidData`); a host
given a `ready` with another version ends the session (`Event::Exited { error: Some("protocol mismatch …") }`).

### Host → plugin

| type | fields |
|---|---|
| `init` | `protocol`, `pane` (container id), `state` (last persisted JSON or `null`), `size {w, h}` (pane body, logical px), `scale`, `data_dir`, `theme {background, foreground, muted, accent, border, dark}` |
| `resize` | `size`, `scale` |
| `mouse` | `kind` (`down`/`up`/`move`/`scroll`/`leave`), `x`, `y` (logical px from the body's top-left), `button` (`left`/`right`/`middle`/`none`), `clicks`, `dx`, `dy`, `modifiers {shift, ctrl, alt, cmd}` |
| `key` | `kind` (`down`/`up`), `key` (`"a"`, `"enter"`, `"escape"`, `"left"`…), `text`, `modifiers`, `repeat` |
| `focus` | `focused` |
| `command` | `id`, `argv`, `cwd`, `source` (`agent`/`toolbar`/`user`) |
| `shutdown` | — |

**Scroll.** For `kind: scroll`, `dx` and `dy` are logical pixels (line-based wheels are converted by the host).
Positive `dy` means the wheel turned towards the user, i.e. scroll down / read further; positive `dx` is the
same to the right. A 3D view conventionally zooms out on positive `dy`. For every other kind they are 0.

**Pane body.** `size`, and the origin of mouse coordinates, are the area the frame is drawn in: below the
host's native toolbar strip, when the manifest declares one.

### Plugin → host

| type | fields |
|---|---|
| `ready` | `protocol` |
| `frame` | `width`, `height`, `format` (`bgra8`) + blob |
| `reply` | `id`, `body` (`{"ok": true, …}` or `{"ok": false, "error": "<code>", "message": "…"}`) |
| `title` | `text` |
| `state` | `value` (persisted in the workspace, returned in the next `init`) |
| `cursor` | `style` (`default`/`pointer`/`grab`/`grabbing`/`crosshair`/`text`) |
| `log` | `level` (`error`/`warn`/`info`/`debug`/`trace`), `message` |

### Frame format: `bgra8`

4 bytes per pixel in **B, G, R, A** order, **straight (non-premultiplied) alpha**, rows top to bottom, tightly
packed (`width * 4` bytes per row), each side 1..=8192, blob length exactly `width * height * 4`. The frame need not
match the pane: the host scales it into the body, so a plugin can render at `size.device_pixels(scale)` for a sharp
picture, or smaller while the user drags. Opaque frames (A = 255) are the norm; alpha blends over the pane.

Why: this is exactly what gpui's image path stores and uploads, so the host displays a frame with **no conversion
and no copy**. From gpui-pre 0.3.12:

- `RenderImage` (`gpui-pre-0.3.12/src/assets.rs`, "A cached and processed image, in BGRA format") holds
  `image::Frame`s; `as_bytes()` hands the raw buffer to the atlas.
- gpui's own decoders convert RGBA to BGRA by swapping bytes 0 and 2 and nothing else (`decode_static_image_from_decoder`
  and `decode_animated_frames` in `src/platform.rs`), so the bytes are straight alpha.
- `Window::paint_image` (`src/window.rs`) uploads `data.as_bytes(frame_index)` to the sprite atlas keyed by the
  image's `ImageId`; polychrome atlas textures are `MTLPixelFormat::BGRA8Unorm`
  (`gpui-pre-apple-0.3.12/src/metal_atlas.rs`), and the polychrome sprite pipeline blends with `SourceAlpha` /
  `OneMinusSourceAlpha` (`metal_renderer.rs`), i.e. straight alpha. Atlas textures are capped at 16384 per side
  (`MAX_ATLAS_SIZE`), and `AtlasUpload::new` rejects buffers shorter than `width * height * 4`.
- `paint_surface` / the `surface()` element (`src/elements/surface.rs`) take a `CVPixelBuffer` and the Metal
  renderer requires `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange` (`metal_renderer.rs`), which is meant for video,
  not RGB frames — not used.

Plugins that render RGBA (e.g. an `Rgba8Unorm` readback) can call `sdk::rgba_to_bgra(&mut pixels)` before
`host.frame(...)`, or render to a `Bgra8Unorm` target directly.

## Host recipe (Lite, gpui)

### Running a session

```rust
use sg_plugin::host::{Event, Manifest, Session};
use sg_plugin::proto::{Init, Size, Source, Theme};

let manifest: Manifest = /* from discover(<data>/plugins) */;
let init = Init {
    pane: container_id.clone(),
    state: saved_state.unwrap_or(serde_json::Value::Null),
    size: Size::new(body_w, body_h),          // logical px
    scale: window.scale_factor(),
    data_dir: data_dir.join("plugin-data").join(&manifest.id),
    theme: Theme { /* from Lite's theme, #rrggbb */ ..Theme::default() },
    ..Init::default()                          // `protocol` is set by spawn
};
let (tx, mut rx) = futures::channel::mpsc::unbounded::<Event>();
let session = Session::spawn(&manifest, init, move |ev| { let _ = tx.unbounded_send(ev); })?;

// In the pane entity's constructor (`window: &mut Window, cx: &mut Context<PluginPane>`), the same pattern as
// `cx.spawn_in(window, …)` + `this.update_in(cx, |this, window, cx| …)` in src/app.rs:
let pump = cx.spawn_in(window, async move |this, cx| {
    use futures::StreamExt as _;
    while let Some(ev) = rx.next().await {
        if this.update_in(cx, |pane, window, cx| pane.on_event(ev, window, cx)).is_err() {
            break; // the pane is gone
        }
    }
    // The channel ends after Event::Exited: the session drops its callback (and `tx`) right after it.
});
// Keep `pump` (a gpui::Task) in the pane so it lives as long as the pane.
```

`on_event` runs on the session's threads, one call at a time, in order; it must not block — forward and wake your
executor. `Event::Exited` is always the last event. The session has no handshake timeout: if `Event::Ready` hasn't arrived
after a few seconds, show an error and drop the session. `session.send(HostMsg::…)` never blocks (a writer thread owns
the pipe and coalesces queued pointer moves and resizes); it refuses `Init` and `Command`.

Commands: `session.command(argv, cwd, source, timeout)` returns a `std::sync::mpsc::Receiver<Value>` that always
receives exactly one value; `session.command_with(…, on_reply)` calls `on_reply` once instead (on a session thread,
or before returning if the plugin has already exited). Failure bodies are
`{"ok": false, "error": "timeout", "message": …}` and `{"ok": false, "error": "plugin_exited", "message": …}`.

Dropping the `Session` sends `shutdown`, closes stdin, and kills the process if it is still alive after
`SHUTDOWN_GRACE` (500 ms). Drop doesn't block; a background thread waits. An `Exited` event still follows.

### Showing a frame and freeing the previous one

Add `image = { version = "0.25", default-features = false }` to Lite's dependencies (gpui does not re-export
`image`; this is the same 0.25 line it uses, `Cargo.lock` has 0.25.10, so `image::Frame` is the type
`RenderImage::new` takes).

```rust
use std::sync::Arc;
use gpui::{ObjectFit, RenderImage, StyledImage as _, img};

struct PluginPane {
    session: Session,
    image: Option<Arc<RenderImage>>,
    // …
}

// In PluginPane::on_event(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>), for Event::Frame:
if let Some(frame) = self.session.take_frame() {          // latest only; older unread frames are already gone
    // frame.format is always Bgra8 and frame.pixels.len() == w*h*4 (validated by the session).
    // `RgbaImage` is just the container type: the bytes are already in gpui's BGRA order. No copy, no conversion.
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels).expect("validated size");
    let new = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
    if let Some(old) = self.image.replace(new) {
        // Each RenderImage has its own ImageId and its own sprite-atlas tile: free the old one or the atlas grows
        // by one frame per frame. App::drop_image removes it from every window's atlas.
        cx.drop_image(old, Some(window));
    }
    cx.notify();
}

// In render(): scale the frame into the body, keeping its aspect ratio (Contain is also img's default).
div().size_full().children(self.image.clone().map(|i| img(i).size_full().object_fit(ObjectFit::Contain)))

// When the pane closes (or the session is replaced): free the last image too.
if let Some(old) = self.image.take() { cx.drop_image(old, Some(window)) }
```

`App::drop_image(image, current_window)` removes the image from every window in `App.windows`, but the window being
updated is taken out of that map for the duration of the update (`app.rs`, doc comment of `drop_image`). So inside
a window update — `on_event` above, a close handler, anything given a `&mut Window` — pass `Some(window)`, or the
image stays in that window's atlas. Pass `None` only outside any window update, e.g. as a fallback in
`cx.on_release(|pane, cx| …)` (the pattern of `RetainAllImageCache::new`, `image_cache.rs`).

References: `Window::drop_image` and `App::drop_image` (`gpui-pre-0.3.12/src/window.rs`, `src/app.rs`, "Removes an
image from the sprite atlas on all windows"); the same replace-then-drop pattern is `RetainAllImageCache` in
`src/elements/image_cache.rs`. Dropping an image that a cached view may still replay is safe: the Metal renderer
skips sprites whose atlas texture is gone (`metal_atlas.rs`, `metal_texture`). `img(Arc<RenderImage>)` uses
`ImageSource::Render`, which bypasses gpui's asset cache, so nothing else holds the frame.

Also map `Event::Cursor(style)` to gpui `CursorStyle` on the body (`default`→`Arrow`, `pointer`→`PointingHand`,
`grab`→`OpenHand`, `grabbing`→`ClosedHand`, `crosshair`→`Crosshair`, `text`→`IBeam`), send `resize` whenever the
body's size or the window's scale factor changes, and send mouse coordinates relative to the body's origin.

## Plugin side (SDK)

```rust
use sg_plugin::sdk::{self, Host, Plugin};
use sg_plugin::proto::{Command, Init, Size};

impl Plugin for MyPlugin {
    fn init(&mut self, init: Init, host: Host) { /* keep host, draw */ }
    fn resize(&mut self, size: Size, scale: f32) { /* draw */ }
    fn command(&mut self, cmd: Command) -> serde_json::Value { serde_json::json!({"ok": true}) }
    // mouse, key, focus, shutdown have empty defaults
}

fn main() -> std::io::Result<()> { sdk::run(MyPlugin::default()) }
```

- Call `run` first thing in `main`. It moves the protocol to private file descriptors and points fd 1 at stderr
  and fd 0 at `/dev/null`, so `println!` (yours or a dependency's) can't corrupt the stream — it shows up in Lite's
  log — and subprocesses can't read the host's messages.
- Methods run on `run`'s thread, in order. Pointer moves and resizes that piled up while you were busy arrive as
  just the latest. Other events wait while a method runs, so keep `command` short.
- `Host` is `Clone + Send + Sync`: `frame(w, h, &bgra)`, `title`, `state`, `cursor`, `log`, from any thread.
  A malformed frame is not sent; an error goes to the host log instead.
- `run` returns after `shutdown` or when stdin closes; if your code is still busy when stdin closes, the SDK exits
  the process `EOF_GRACE` (2 s) later anyway, so a crashed host never leaves plugins behind.

## Demo plugin

`sg-plugin-demo` draws a test pattern at the pane's device-pixel size (top half solid in the current colour, so
pixel (0, 0) is that colour; bottom half a grey ramp and grid; a white cross at the last mouse position) and
answers: `ping`, `echo <args…>`, `color [#rrggbb]` (persisted via `state`, restored from `init.state`),
`title <text…>`, `size`, `sleep <ms>`, `crash` (exit status 3), `print` (stray `println!`, then a normal reply).
To use it as a fixture, copy `env!("CARGO_BIN_EXE_sg-plugin-demo")` into a temp plugin folder (a symlink would be
refused as leaving the folder) next to a `plugin.json` — see `tests/session.rs::install_demo`.

## Licence

This crate is licensed under either of the MIT licence (`LICENSE-MIT`) or the Apache Licence 2.0
(`LICENSE-APACHE`), at your option, unlike the rest of the repository, which is AGPL-3.0-or-later. A plugin is a
separate program that talks to Lite over a pipe: it may be closed source, sold, or under any licence its author
picks. Only the code a plugin itself links (such as a GPL engine) constrains it.
