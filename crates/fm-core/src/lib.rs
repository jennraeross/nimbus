//! Core model for Nimbus: entries, listings, sorting, panes, selection, fuzzy search and
//! file operations. No egui, so every rule here is testable without a window.

pub mod entry;
pub mod fuzzy;
pub mod ops;
pub mod pane;
pub mod sort;

pub use entry::{Entry, EntryKind, Listing, human_size, list_dir};
pub use pane::{Column, History, Pane, ViewMode};
pub use sort::{SortKey, SortSpec};
