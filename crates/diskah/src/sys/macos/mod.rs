//! What is particular to macOS.

pub mod delete;
pub mod drives;
pub mod hidden;
pub mod paste;
pub mod shell;
pub mod update;

pub use crate::sys::unix::{admin, clipboard};

use std::path::PathBuf;

use eframe::egui::{Key, Modifiers};

pub const NAME: &str = "macOS";
pub const BIN: &str = "Trash";
pub const FILE_MANAGER: &str = "Finder";

/// The key for shortcuts and for selecting several items.
pub const CTRL: &str = "Cmd";
pub const CTRL_KEYS: [Key; 2] = [Key::SuperLeft, Key::SuperRight];
/// How egui reports it.
pub const CTRL_HELD: Modifiers =
    Modifiers { alt: false, ctrl: false, shift: false, mac_cmd: true, command: true };
pub const RESCAN_KEY: &str = "Cmd+R";
/// For reading everything again, where a rescan does not always do that.
pub const FULL_RESCAN_KEY: Option<&str> = None;

/// What helps if folders could not be read.
pub const MORE_ACCESS: &str = "Allowing diskah Full Disk Access in System Settings › Privacy & \
                               Security shows more.";
/// What is special about counting the space used on the drive.
pub const ON_DISK: &str =
    "Files that are only in iCloud count as nothing, shared files count once.";

/// San Francisco, so text looks like the rest of macOS.
pub fn font() -> Option<PathBuf> {
    Some(PathBuf::from("/System/Library/Fonts/SFNS.ttf"))
}
