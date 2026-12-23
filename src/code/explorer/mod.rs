//! The explorer of the new code pane, as plain data (no GPUI): the lazily loaded tree in natural order with file
//! nesting (`tree`, `sort`, `nesting`), VS Code-style selection and keys (`keys`), find-in-tree (`find`), and
//! the disk operations behind paste, drag-and-drop and delete (`ops`). The view drives these and draws the rows.
#![allow(dead_code)]

pub mod find;
pub mod keys;
pub mod nesting;
pub mod ops;
pub mod sort;
pub mod tree;
