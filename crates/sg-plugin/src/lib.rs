//! Plugin panes for SplitGrid Lite.
//!
//! A plugin is a folder `<data>/plugins/<id>/` holding a `plugin.json` manifest and an executable. Lite starts the
//! executable once per open pane and talks to it over the child's stdin/stdout: the plugin draws the pane body
//! (it sends BGRA frames) and Lite forwards size, mouse, keyboard, focus and commands (from agents and from
//! toolbar buttons declared in the manifest).
//!
//! - [`proto`]: the messages and the framing, shared by both sides. Start here for the protocol.
//! - [`sdk`]: the plugin side. Implement [`sdk::Plugin`] and call [`sdk::run`].
//! - [`host`]: the Lite side. [`host::Manifest`] and [`host::discover`] for plugin folders, [`host::Session`] to
//!   run one. Std only; no gpui and no async runtime.
//!
//! The `sg-plugin-demo` binary in this crate is a small plugin built on the SDK, used by the tests and as a fixture.
//! See the crate's README for the manifest format and how the host displays frames in gpui.

pub mod host;
pub mod proto;
pub mod sdk;

pub use proto::PROTOCOL;
