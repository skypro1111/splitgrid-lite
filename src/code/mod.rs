pub(crate) mod editor;
pub mod explorer;
mod pane;

pub use pane::{CodeEvent, CodePane, bind_keys};

/// The container key that marks an `ide` container as a Code pane, and its value.
pub const ENGINE_KEY: &str = "ideEngine";
pub const ENGINE: &str = "code";

/// Whether an `ide` container is a Code pane (the Electron app, which doesn't know the key, opens it as its IDE).
pub fn is_code(content: &crate::model::workspace::ContainerContent) -> bool {
    content.extra_str(ENGINE_KEY).as_deref() == Some(ENGINE)
}

/// Whether the pane picker offers "Code" (beside the pane it is built next to): yes, unless `SPLITGRID_DEBUG_CODE_PANE=0`.
pub fn offered() -> bool {
    std::env::var("SPLITGRID_DEBUG_CODE_PANE").map_or(true, |v| v != "0")
}
