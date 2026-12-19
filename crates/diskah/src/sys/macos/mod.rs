//! What is particular to macOS.

pub mod delete;
pub mod drives;
pub mod hidden;
pub mod shell;
pub mod update;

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
