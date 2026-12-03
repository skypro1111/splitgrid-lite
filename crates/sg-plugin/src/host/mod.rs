//! The host side (SplitGrid Lite): manifests, discovery of plugin folders, and [`Session`], which runs one plugin
//! process for one pane. Std only: no gpui, no async runtime. Events arrive through a callback on the session's
//! own threads; bridge them to your executor.

mod manifest;
mod session;

pub use manifest::{CommandDoc, Invalid, MANIFEST_FILE, Manifest, ManifestError, PathProblem, Skill, ToolbarItem, discover, is_valid_id};
pub use session::{Event, Frame, FrameSlot, SHUTDOWN_GRACE, STDERR_TAIL_LINES, Session};
