use std::path::PathBuf;

pub use crate::sys::drives::{at, list};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// For example `C:\` or `/`.
    pub path: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// Tells it from another drive that shows up in the same place later.
    pub serial: u64,
    /// In or attached to this computer, rather than on the network.
    pub local: bool,
}

impl Drive {
    /// Whether this is the same drive, though how full it is may have changed.
    pub fn is_same(&self, other: &Drive) -> bool {
        self.path == other.path && self.serial == other.serial
    }

    pub fn used(&self) -> u64 {
        self.total - self.free
    }
}
