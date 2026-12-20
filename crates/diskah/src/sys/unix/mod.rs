//! What macOS and Linux have in common.

pub mod admin;
pub mod clipboard;
pub mod delete;
pub mod hidden;
pub mod paste;
pub mod update;

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, io, thread};

/// The user's own folder, as far as it is known.
pub fn home() -> Option<PathBuf> {
    env::home_dir().filter(|home| home.is_absolute())
}

pub fn c_path(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

/// Whether files can be made in and taken out of `folder`.
pub fn is_writable(folder: &Path) -> bool {
    // SAFETY: the path is null-terminated and outlives the call.
    c_path(folder).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Starts a program that then goes its own way.
pub fn start(command: &mut Command) -> io::Result<()> {
    let mut child = command.stdin(Stdio::null()).spawn()?;
    // It would stay around as a zombie if nobody waited for it.
    thread::spawn(move || child.wait());
    Ok(())
}

/// Runs a program to its end. What it complains about becomes the error.
#[cfg(target_os = "macos")]
pub fn run(command: &mut Command) -> io::Result<()> {
    let output = command.stdin(Stdio::null()).output()?;
    if output.status.success() {
        return Ok(());
    }
    let program = command.get_program().display();
    let complaint = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(format!("{program} failed. {}", complaint.trim())))
}

/// A path the way it is written in addresses, with everything unusual as `%`
/// and two digits.
#[cfg(target_os = "linux")]
pub fn percent_encode(path: &std::ffi::OsStr) -> String {
    let mut text = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                text.push(byte.into());
            }
            _ => text.push_str(&format!("%{byte:02X}")),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writable_folders_are_told_from_others() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_writable(dir.path()));
        assert!(!is_writable(&dir.path().join("missing")));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn odd_characters_in_paths_are_encoded() {
        let encoded = percent_encode("/home/me/100% ä#?.txt".as_ref());
        assert_eq!(encoded, "/home/me/100%25%20%C3%A4%23%3F.txt");
    }
}
