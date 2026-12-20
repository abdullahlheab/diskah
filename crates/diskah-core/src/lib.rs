//! Scanning and layout engine behind diskah.
//!
//! [`scan`] walks a folder in parallel and returns a [`Tree`] with sizes
//! already added up, and [`rescan`] brings it up to date. [`treemap::Map`] turns
//! any folder in that tree into rectangles, and [`Matches`] finds things in it by
//! name. Nothing in this crate draws, deletes or modifies anything.

mod format;
mod kind;
#[cfg(target_os = "linux")]
pub mod mounts;
mod scan;
mod search;
mod sort;
mod sys;
mod tree;
pub mod treemap;

pub use format::{format_count, format_date, format_size};
pub use kind::{Kind, KindTotal, Kinds, extension, totals_by_extension};
pub use scan::{FileTable, Memory, Progress, Scan, ScanError, measure, rescan, scan};
pub use search::{Found, Matches, Query};
pub use sort::{Sort, SortBy};
pub use tree::{Flags, Hidden, HiddenSpace, Metric, Node, NodeId, ROOT, Tree};
