//! What is particular to Linux.

pub mod delete;
pub mod drives;
pub mod hidden;
pub mod paste;
pub mod shell;
mod trash;
pub mod update;

pub use crate::sys::unix::{admin, clipboard};

use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use eframe::egui::{Key, Modifiers};

pub const NAME: &str = "the system";
pub const BIN: &str = "Trash";
pub const FILE_MANAGER: &str = "file manager";

/// The key for shortcuts and for selecting several items.
pub const CTRL: &str = "Ctrl";
pub const CTRL_KEYS: [Key; 2] = [Key::ControlLeft, Key::ControlRight];
/// How egui reports it.
pub const CTRL_HELD: Modifiers =
    Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
pub const RESCAN_KEY: &str = "F5";
/// For reading everything again, where a rescan does not always do that.
pub const FULL_RESCAN_KEY: Option<&str> = None;

/// What helps if folders could not be read.
pub const MORE_ACCESS: &str = "Most of them belong to the system or to other people.";
/// What is special about counting the space used on the drive.
pub const ON_DISK: &str = "Shared files count once.";

/// There is no font that every system has, so the app's own it is.
pub fn font() -> Option<PathBuf> {
    None
}

/// Makes the program started by `command` take nothing of ours along.
///
/// An AppImage stays mounted for as long as anything holds on to a certain open
/// file, which every program started from it would inherit.
fn detached(command: &mut Command) -> &mut Command {
    let close = || {
        // SAFETY: plain system calls without pointers, which are allowed
        // between `fork` and `exec`.
        unsafe {
            let all = libc::c_uint::MAX;
            let flag = libc::CLOSE_RANGE_CLOEXEC;
            if libc::syscall(libc::SYS_close_range, 3 as libc::c_uint, all, flag) != 0 {
                // Before Linux 5.11. Such files are opened early, so that these
                // are enough.
                for file in 3..256 {
                    libc::fcntl(file, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
        }
        Ok(()) as io::Result<()>
    };
    // SAFETY: the function only makes system calls, as it has to.
    unsafe { command.pre_exec(close) }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use super::*;

    #[test]
    fn programs_take_no_open_files_along() {
        let file = tempfile::tempfile().unwrap();
        // A second one that programs would inherit, with a number so high that
        // `ls` has no file of its own there.
        // SAFETY: the file is open, and nothing else owns the second one.
        let file =
            unsafe { OwnedFd::from_raw_fd(libc::fcntl(file.as_raw_fd(), libc::F_DUPFD, 200)) };
        let number = file.as_raw_fd();
        assert!(number >= 200);
        let mut list = Command::new("ls");
        list.arg("/proc/self/fd");
        let open = |command: &mut Command| {
            let output = command.output().unwrap().stdout;
            String::from_utf8(output).unwrap().lines().any(|line| line == number.to_string())
        };
        assert!(open(&mut list));
        assert!(!open(detached(&mut list)));
        assert!(fs::exists(format!("/proc/self/fd/{number}")).unwrap());
    }
}
