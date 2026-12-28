//! Shared Sans-IO Rust mobile core for SplitGrid Remote.
//!
//! Pure deterministic state machine, Remote Protocol v2 codec, Markdown + LaTeX math renderer,
//! thread-safe `ViewStore`, `ViewCache` serialization/pruning, PKCE auth helpers, and composer/path/file utilities.
//! Zero async runtime, zero network sockets, zero TLS inside this crate.

uniffi::setup_scaffolding!();

pub mod answer;
pub mod attachments;
pub mod auth;
pub mod chat_rows;
pub mod dir_path;
pub mod files;
pub mod flows;
pub mod items;
pub mod json_util;
pub mod markdown;
pub mod math;
pub mod protocol;
pub mod push;
pub mod recent;
pub mod relay;
pub mod slash;
pub mod tasks;
pub mod view_cache;
pub mod view_store;

#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
