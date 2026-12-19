//! Handing files over to the desktop.

use std::io::{self, ErrorKind};
use std::path::Path;
use std::process::Command;
use std::thread;

use super::detached;
use crate::sys::unix::{percent_encode, start};

/// Opens a folder in the file manager, or a file in its usual program.
pub fn open(path: &Path) -> io::Result<()> {
    start(detached(Command::new("xdg-open").arg(path))).map_err(|error| match error.kind() {
        ErrorKind::NotFound => io::Error::other("The program xdg-open is missing on this computer"),
        _ => error,
    })
}

/// Opens the surrounding folder in the file manager with the item selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    // The file manager may have to start first.
    thread::spawn(move || {
        if show_selected(&path).is_err() {
            // This one cannot select anything.
            let _ = path.parent().map_or(Ok(()), open);
        }
    });
    Ok(())
}

/// Asks the file manager itself, which most of them understand.
fn show_selected(path: &Path) -> zbus::Result<()> {
    const NAME: &str = "org.freedesktop.FileManager1";
    let address = format!("file://{}", percent_encode(path.as_os_str()));
    zbus::blocking::Connection::session()?
        .call_method(
            Some(NAME),
            "/org/freedesktop/FileManager1",
            Some(NAME),
            "ShowItems",
            &(&[address][..], ""),
        )
        .map(drop)
}
