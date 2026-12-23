//! The text-editor model of the Code pane, with no GPUI in it.
//!
//! A GPUI view drives an [`Editor`]: it owns a [`Buffer`] (ropey 2 [`ropey::Rope`], the same type gpui-component's
//! highlighter takes), the multi-cursor [`Selections`], the undo [`History`], the settings and the fold state, and
//! turns a [`Command`] into edits. Every change reports [`ChangeEdit`]s (what tree-sitter's `InputEdit` needs) so
//! the view can update highlighting and its [`DisplayMap`] incrementally.
//!
//! Scale: work per keystroke and per cursor move is O(log n) in the document, or proportional to the lines it
//! touches. Whole-document work (find-all, select-all-occurrences, folding ranges, save) is explicit, bounded
//! or cancellable, and documented as such where it lives.

#![forbid(unsafe_code)]

pub mod brackets;
pub mod buffer;
pub mod comment;
pub mod display_map;
pub mod editor;
pub mod find;
pub mod folding;
pub mod history;
pub mod lines;
pub mod movement;
pub mod selection;
pub mod settings;
pub mod transaction;
pub mod typing;

#[cfg(test)]
mod test_util;

pub use brackets::{BracketPair, matching_bracket};
pub use buffer::{Buffer, ChangeEdit, Edit, LineEnding, Point};
pub use display_map::{DisplayMap, DisplayRow, LineWrap, wrap_line};
pub use editor::{Command, Editor, Outcome};
pub use find::{CancelToken, Count, Query, SearchError, Searcher};
pub use folding::{FoldRange, FoldRanges, FoldState, compute_fold_ranges, indent_ranges};
pub use history::{EditKind, History};
pub use movement::{LineLayout, Movement, PlainLayout};
pub use selection::{Selection, Selections};
pub use settings::{Indentation, Settings, detect_indentation};
pub use transaction::{Bias, EditBatch, map_offset};
