//! Scanning and layout engine behind diskah.
//!
//! [`scan`] walks a folder in parallel and returns a [`Tree`] with sizes
//! already added up, and [`rescan`] brings it up to date, or [`Scan::update`] if
//! it is known what has changed. [`treemap::Map`] turns any folder in that tree
//! into rectangles, [`Matches`] finds things in it by name, [`find_duplicates`]
//! those with the same contents, and a [`Snapshot`] remembers it to see later what
//! has changed. Nothing in this crate draws, deletes or modifies anything.

mod duplicates;
mod format;
mod kind;
#[cfg(target_os = "linux")]
pub mod mounts;
mod scan;
mod search;
mod snapshot;
mod sort;
mod sys;
mod tree;
pub mod treemap;

pub use duplicates::{
    Candidate, Comparing, Duplicates, Stage, WORTH_COMPARING, candidates, find_duplicates,
};
pub use format::{format_count, format_date, format_size};
pub use kind::{Kind, KindTotal, Kinds, extension, totals_by_extension};
pub use scan::{Contents, FileTable, Memory, Progress, Scan, ScanError, measure, rescan, scan};
pub use search::{Found, Matches, Query};
pub use snapshot::{Change, Changed, Changes, Snapshot};
pub use sort::{Sort, SortBy, compare_names};
pub use tree::{Flags, Hidden, HiddenSpace, Metric, Node, NodeId, ROOT, Tree};
