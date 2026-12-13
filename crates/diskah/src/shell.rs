//! Handing files over to Windows Explorer.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// Opens a folder in Explorer, or a file in its usual program.
pub fn open(path: &Path) -> io::Result<()> {
    Command::new("explorer.exe").arg(path).spawn().map(drop)
}

/// Opens the surrounding folder in Explorer with the item selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    // Explorer wants the quotes around the path only, which `arg` cannot do.
    // Windows does not allow quotes in file names, so none need escaping.
    let mut selection = std::ffi::OsString::from("/select,\"");
    selection.push(path);
    selection.push("\"");
    Command::new("explorer.exe").raw_arg(selection).spawn().map(drop)
}
