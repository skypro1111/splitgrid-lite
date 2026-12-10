//! The wire protocol between SplitGrid Lite (the host) and a plugin process.
//!
//! The host writes to the plugin's stdin and reads the plugin's stdout. Every message, in both directions, is
//!
//! ```text
//! [u32 LE json_len][u32 LE blob_len][json_len bytes of JSON][blob_len bytes of blob]
//! ```
//!
//! The JSON is an object tagged by `"type"` ([`HostMsg`] host → plugin, [`PluginMsg`] plugin → host). The blob
//! carries the pixels of a `frame` message and is empty for every other message.
//!
//! **Handshake.** The host's first message is `init` (carrying [`PROTOCOL`]); the plugin answers `ready` with the
//! protocol it speaks. A plugin that gets a different version still answers `ready` with its own version and exits;
//! a host that gets a `ready` with a different version ends the session. Either way the mismatch is a clean error.
//!
//! **Forward compatibility.** Readers ignore unknown fields. An unknown `type` decodes to the `Unknown` variant,
//! and unknown values of the small enums decode to a fallback variant (see each enum), so a newer peer never
//! breaks an older one. A known `type` whose body doesn't decode is skipped by both sides; only a broken frame
//! header (a length over the limits, a truncated message) ends the stream.
//!
//! **Frames.** Pixels are [`FrameFormat::Bgra8`]: 4 bytes per pixel in B, G, R, A order, straight (not
//! premultiplied) alpha, rows top to bottom, tightly packed (`width * 4` bytes per row, no padding). That is
//! byte for byte what gpui's `RenderImage` holds and uploads to its `BGRA8Unorm` sprite atlas, so the host shows a
//! frame without converting it. See the crate README for the host's display recipe.

use std::io::{self, Read, Write};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version this crate speaks. Sent by the host in `init` and by the plugin in `ready`.
pub const PROTOCOL: u32 = 1;
/// Bytes in a message header: `json_len` and `blob_len`, both `u32` little-endian.
pub const HEADER_LEN: usize = 8;
/// Longest JSON part a reader accepts. A longer header is a protocol error (nothing is allocated).
pub const MAX_JSON_LEN: u32 = 16 * 1024 * 1024;
/// Largest frame width or height in pixels. gpui's Metal atlas tops out at 16384; frames are scaled to the pane
/// anyway, so 8192 is plenty and keeps the worst case blob at 256 MiB.
pub const MAX_FRAME_SIDE: u32 = 8192;
/// Longest blob a reader accepts: one [`MAX_FRAME_SIDE`]² BGRA frame.
pub const MAX_BLOB_LEN: u32 = MAX_FRAME_SIDE * MAX_FRAME_SIDE * 4;

// ---------------------------------------------------------------------------------------------------------------
// Shared value types

/// A size in logical pixels (points). Multiply by the scale factor for device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

impl Size {
    pub fn new(w: f32, h: f32) -> Self {
        Self { w, h }
    }

    /// The size in device pixels at `scale`, rounded, each side clamped to `1..=MAX_FRAME_SIDE`. A good default
    /// for the frame size a plugin renders at.
    pub fn device_pixels(self, scale: f32) -> (u32, u32) {
        let px = |v: f32| ((v * scale).round().max(1.0) as u32).min(MAX_FRAME_SIDE);
        (px(self.w), px(self.h))
    }
}

/// Lite's current colours, so a plugin can match the app. Colours are `#rrggbb`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub background: String,
    pub foreground: String,
    pub muted: String,
    pub accent: String,
    pub border: String,
    pub dark: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: "#1e1e1e".into(),
            foreground: "#d4d4d4".into(),
            muted: "#808080".into(),
            accent: "#e0a040".into(),
            border: "#3c3c3c".into(),
            dark: true,
        }
    }
}

/// Modifier keys held during a mouse or key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Command (⌘) on macOS.
    pub cmd: bool,
}

// ---------------------------------------------------------------------------------------------------------------
// Host → plugin

/// The first message of a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Init {
    /// The host's protocol version. `Session::spawn` sets it to [`PROTOCOL`] whatever the caller put here.
    pub protocol: u32,
    /// The id of the container (pane) this process serves.
    pub pane: String,
    /// The JSON the plugin last sent in a `state` message for this pane, or `null`.
    #[serde(default)]
    pub state: Value,
    /// The pane body in logical pixels.
    pub size: Size,
    /// The display's scale factor (device pixels per logical pixel), e.g. 2.0 on Retina.
    pub scale: f32,
    /// A directory for this plugin's own files (shared by all its panes). The host creates it.
    pub data_dir: PathBuf,
    #[serde(default)]
    pub theme: Theme,
}

impl Default for Init {
    fn default() -> Self {
        Self {
            protocol: PROTOCOL,
            pane: String::new(),
            state: Value::Null,
            size: Size::new(640.0, 480.0),
            scale: 1.0,
            data_dir: PathBuf::new(),
            theme: Theme::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Down,
    Up,
    Move,
    Scroll,
    /// The pointer left the pane body.
    Leave,
    /// A kind this version doesn't know.
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    /// No button (moves, scrolls) or a button this version doesn't know.
    #[default]
    #[serde(other)]
    None,
}

/// A mouse event. Coordinates are logical pixels relative to the pane body's top-left corner (the area the frame is
/// drawn in, below the host's toolbar strip). For `scroll`, `dx`/`dy` are logical pixels and positive `dy` means the
/// wheel turned towards the user (scroll down); for other kinds they are 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mouse {
    pub kind: MouseKind,
    pub x: f32,
    pub y: f32,
    /// The button pressed or released (`down`/`up`); for `move`, the button held, if any.
    pub button: MouseButton,
    /// Click count for `down`/`up` (2 = double click).
    pub clicks: u32,
    /// Scroll deltas in logical pixels (`scroll` only). Positive `dy` scrolls content down (wheel towards the user).
    pub dx: f32,
    pub dy: f32,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyKind {
    Down,
    Up,
    #[default]
    #[serde(other)]
    Unknown,
}

/// A key event, sent while the pane has focus.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    pub kind: KeyKind,
    /// The key's name, lower case: `"a"`, `"1"`, `"enter"`, `"escape"`, `"tab"`, `"backspace"`, `"delete"`,
    /// `"space"`, `"left"`, `"right"`, `"up"`, `"down"`, `"home"`, `"end"`, `"pageup"`, `"pagedown"`, `"f1"`…
    pub key: String,
    /// The text the key types, if any (after modifiers and keyboard layout).
    pub text: Option<String>,
    pub modifiers: Modifiers,
    /// True for auto-repeat `down` events.
    pub repeat: bool,
}

/// Who sent a command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// An agent, through the `sg-*` CLI bridge.
    Agent,
    /// A toolbar button declared in the manifest.
    Toolbar,
    /// The user, some other way (a menu, a palette).
    User,
    #[default]
    #[serde(other)]
    Unknown,
}

/// A command for the plugin. The plugin must answer with a `reply` carrying the same `id`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub id: u64,
    pub argv: Vec<String>,
    /// The caller's working directory, when it has one (agents do), for resolving relative paths in `argv`.
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    #[serde(default)]
    pub source: Source,
}

/// Host → plugin messages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMsg {
    Init(Init),
    Resize {
        size: Size,
        scale: f32,
    },
    Mouse(Mouse),
    Key(Key),
    Focus {
        focused: bool,
    },
    Command(Command),
    /// Save what needs saving and exit. The host kills the process if it is still running shortly after.
    Shutdown {},
    /// A message type this version doesn't know.
    #[serde(other)]
    Unknown,
}

// ---------------------------------------------------------------------------------------------------------------
// Plugin → host

/// Pixel layout of a frame's blob.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameFormat {
    /// B, G, R, A bytes per pixel, straight alpha, rows top to bottom, no row padding. The only format in
    /// protocol 1.
    #[default]
    Bgra8,
    /// A format this version doesn't know; the host drops such frames.
    #[serde(other)]
    Unknown,
}

/// The mouse cursor the host shows over the pane body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyle {
    Pointer,
    Grab,
    Grabbing,
    Crosshair,
    Text,
    /// The arrow. Also what an unknown style decodes to.
    #[default]
    #[serde(other)]
    Default,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Error,
    Warn,
    Debug,
    Trace,
    /// Also what an unknown level decodes to.
    #[default]
    #[serde(other)]
    Info,
}

/// Plugin → host messages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginMsg {
    /// The answer to `init`.
    Ready {
        protocol: u32,
    },
    /// A picture of the pane body; the pixels are the blob (see [`frame_len`]). Any size up to
    /// [`MAX_FRAME_SIDE`]: the host scales it to the pane body.
    Frame {
        width: u32,
        height: u32,
        #[serde(default)]
        format: FrameFormat,
    },
    /// The answer to the command with this `id`. By convention `{"ok": true, ...}` or
    /// `{"ok": false, "error": "<code>", "message": "<text>"}` (see [`error_reply`]).
    Reply {
        id: u64,
        body: Value,
    },
    /// The pane's title.
    Title {
        text: String,
    },
    /// JSON for the host to persist with the pane and hand back in the next `init`.
    State {
        value: Value,
    },
    Cursor {
        #[serde(default)]
        style: CursorStyle,
    },
    Log {
        #[serde(default)]
        level: LogLevel,
        message: String,
    },
    /// A message type this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// A conventional error reply body: `{"ok": false, "error": code, "message": message}`.
pub fn error_reply(code: &str, message: impl Into<String>) -> Value {
    serde_json::json!({ "ok": false, "error": code, "message": message.into() })
}

/// The blob length of a `width` × `height` [`FrameFormat::Bgra8`] frame, or `None` if a side is zero or over
/// [`MAX_FRAME_SIDE`].
pub fn frame_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 || width > MAX_FRAME_SIDE || height > MAX_FRAME_SIDE {
        return None;
    }
    (width as usize).checked_mul(height as usize)?.checked_mul(4)
}

// ---------------------------------------------------------------------------------------------------------------
// Framing

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// One raw message off the wire: the JSON part (not yet decoded) and the blob.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub json: Vec<u8>,
    pub blob: Vec<u8>,
}

impl Message {
    /// Decodes the JSON part, as [`HostMsg`] or [`PluginMsg`]. An unknown `type` gives the `Unknown` variant; an
    /// error means a known type with a body that doesn't fit, which readers should skip, not treat as fatal.
    pub fn decode<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        serde_json::from_slice(&self.json)
    }
}

/// The header and JSON part of a message whose blob is `blob_len` bytes. Write it, then the blob, as one unit
/// (under one lock) — or use [`write_message`].
pub fn encode_head<T: Serialize>(msg: &T, blob_len: usize) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(msg).map_err(|e| bad(format!("encoding a message: {e}")))?;
    if json.len() > MAX_JSON_LEN as usize {
        return Err(bad(format!("message JSON of {} bytes is over the {MAX_JSON_LEN} byte limit", json.len())));
    }
    if blob_len > MAX_BLOB_LEN as usize {
        return Err(bad(format!("blob of {blob_len} bytes is over the {MAX_BLOB_LEN} byte limit")));
    }
    let mut out = Vec::with_capacity(HEADER_LEN + json.len());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&(blob_len as u32).to_le_bytes());
    out.extend_from_slice(&json);
    Ok(out)
}

/// Writes one message (header, JSON, blob) without flushing. Pair with a [`std::io::BufWriter`] when writing
/// a coalesced batch and flush once at the end.
pub fn write_message_unflushed<W: Write + ?Sized, T: Serialize>(w: &mut W, msg: &T, blob: &[u8]) -> io::Result<()> {
    let head = encode_head(msg, blob.len())?;
    w.write_all(&head)?;
    if !blob.is_empty() {
        w.write_all(blob)?;
    }
    Ok(())
}

/// Writes one message (header, JSON, blob) and flushes. Callers sharing `w` between threads must hold one lock
/// across the whole call.
pub fn write_message<W: Write + ?Sized, T: Serialize>(w: &mut W, msg: &T, blob: &[u8]) -> io::Result<()> {
    write_message_unflushed(w, msg, blob)?;
    w.flush()
}

/// Reads the next message. `Ok(None)` on a clean end of stream (EOF exactly between messages); an error of kind
/// `UnexpectedEof` for a stream cut inside a message and `InvalidData` for a length over [`MAX_JSON_LEN`] /
/// [`MAX_BLOB_LEN`] (rejected before anything is allocated). After an error the stream is out of sync: stop reading.
pub fn read_message<R: Read + ?Sized>(r: &mut R) -> io::Result<Option<Message>> {
    let mut head = [0u8; HEADER_LEN];
    let mut got = 0;
    while got < HEADER_LEN {
        match r.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stream ended inside a message header")),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let json_len = u32::from_le_bytes(head[0..4].try_into().unwrap());
    let blob_len = u32::from_le_bytes(head[4..8].try_into().unwrap());
    if json_len > MAX_JSON_LEN {
        return Err(bad(format!("message JSON of {json_len} bytes is over the {MAX_JSON_LEN} byte limit")));
    }
    if blob_len > MAX_BLOB_LEN {
        return Err(bad(format!("blob of {blob_len} bytes is over the {MAX_BLOB_LEN} byte limit")));
    }
    let json = read_part(r, json_len as usize)?;
    let blob = read_part(r, blob_len as usize)?;
    Ok(Some(Message { json, blob }))
}

/// Reads exactly `len` bytes. Up to 64 MiB (a 4K frame is 33 MiB) the buffer is allocated at its exact size up
/// front; past that it grows as data arrives, so a lying header on a short stream can't make us allocate the whole
/// claimed length.
fn read_part<R: Read + ?Sized>(r: &mut R, len: usize) -> io::Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(len.min(64 << 20));
    r.take(len as u64).read_to_end(&mut buf)?;
    if buf.len() < len {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "stream ended inside a message"));
    }
    Ok(buf)
}

/// True when `newer`, queued right after `older`, makes `older` pointless: consecutive pointer moves (same button
/// held) and consecutive resizes. Used by both sides to coalesce bursts.
pub(crate) fn supersedes(older: &HostMsg, newer: &HostMsg) -> bool {
    match (older, newer) {
        (HostMsg::Mouse(a), HostMsg::Mouse(b)) => {
            a.kind == MouseKind::Move && b.kind == MouseKind::Move && a.button == b.button && a.modifiers == b.modifiers
        }
        (HostMsg::Resize { .. }, HostMsg::Resize { .. }) => true,
        _ => false,
    }
}

/// Drops every message superseded by the one right after it (see [`supersedes`]), keeping the order of the rest.
pub(crate) fn coalesce(queue: Vec<HostMsg>) -> Vec<HostMsg> {
    let mut out: Vec<HostMsg> = Vec::with_capacity(queue.len());
    for msg in queue {
        if out.last().is_some_and(|last| supersedes(last, &msg)) {
            out.pop();
        }
        out.push(msg);
    }
    out
}

#[cfg(test)]
#[path = "proto_tests.rs"]
mod tests;
