//! What is particular to Windows.

pub mod admin;
pub mod clipboard;
pub mod delete;
pub mod drives;
pub mod hidden;
pub mod paste;
pub mod shell;
pub mod update;

use std::path::PathBuf;

use eframe::egui::{Key, Modifiers};

pub const NAME: &str = "Windows";
pub const BIN: &str = "Recycle Bin";
pub const FILE_MANAGER: &str = "Explorer";

/// The key for shortcuts and for selecting several items.
pub const CTRL: &str = "Ctrl";
pub const CTRL_KEYS: [Key; 2] = [Key::ControlLeft, Key::ControlRight];
/// How egui reports it.
pub const CTRL_HELD: Modifiers =
    Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
pub const RESCAN_KEY: &str = "F5";
pub const FULL_RESCAN_KEY: Option<&str> = Some("Shift+F5");

/// What helps if folders could not be read.
pub const MORE_ACCESS: &str = "As administrator, diskah can see into them.";
/// What is special about counting the space used on the drive.
pub const ON_DISK: &str = "Online-only OneDrive files count as nothing, shared files count once.";

/// Segoe UI, so text looks like the rest of Windows.
pub fn font() -> Option<PathBuf> {
    let windows = PathBuf::from(std::env::var_os("SystemRoot")?);
    Some(windows.join(r"Fonts\segoeui.ttf"))
}
