use diskah_core::{NodeId, Tree};

pub use crate::sys::unix::hidden::{Measured, add};

/// What the hidden item is, in a sentence or two.
pub fn explain(_: &Tree, _: NodeId) -> &'static str {
    "In use on this drive, but not in any folder diskah could read. That can be folders of the \
     system or of other people, and the drive's own lists."
}
