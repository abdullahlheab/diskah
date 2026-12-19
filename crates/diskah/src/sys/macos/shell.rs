//! Handing files over to Finder.

use std::io;
use std::path::Path;
use std::process::Command;

use crate::sys::unix::start;

/// Opens a folder in Finder, or a file in its usual program.
pub fn open(path: &Path) -> io::Result<()> {
    start(Command::new("/usr/bin/open").arg(path))
}

/// Opens the surrounding folder in Finder with the item selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    start(Command::new("/usr/bin/open").arg("-R").arg(path))
}
