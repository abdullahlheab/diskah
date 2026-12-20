//! What is particular to macOS about copying files.

use std::fs::{self, Metadata};
use std::os::macos::fs::MetadataExt;
use std::path::Path;
use std::ptr;

use crate::sys::unix::c_path;
pub use crate::sys::unix::paste::*;

/// What the name of a copy ends with, before the extension.
pub fn suffix(number: u32) -> String {
    match number {
        1 => " copy".to_owned(),
        _ => format!(" copy {number}"),
    }
}

/// Makes a copy that takes up no space until one of the two changes. Returns
/// false if the drive cannot do that, or if it did not work.
pub fn clone_file(from: &Path, to: &Path) -> bool {
    /// If it is a link, then do not follow it.
    const CLONE_NOFOLLOW: u32 = 1;
    let (Ok(source), Ok(target)) = (c_path(from), c_path(to)) else { return false };
    // SAFETY: both paths are null-terminated and outlive the call.
    let result = unsafe { libc::clonefile(source.as_ptr(), target.as_ptr(), CLONE_NOFOLLOW) };
    if result == 0 {
        unlock(to);
    }
    result == 0
}

/// Gives a copy the dates, rights and notes of the original, as far as that is
/// possible. Not all drives have all of them.
pub fn keep_metadata(from: &Path, _: &Metadata, to: &Path) {
    let (Ok(source), Ok(target)) = (c_path(from), c_path(to)) else { return };
    let flags = libc::COPYFILE_METADATA | libc::COPYFILE_NOFOLLOW;
    // SAFETY: both paths are null-terminated and outlive the call.
    unsafe { libc::copyfile(source.as_ptr(), target.as_ptr(), ptr::null_mut(), flags) };
    unlock(to);
}

/// A copy of a file that the Finder calls locked could not even be renamed.
fn unlock(path: &Path) {
    let locked = libc::UF_IMMUTABLE | libc::UF_APPEND;
    let Ok(flags) = fs::symlink_metadata(path).map(|meta| meta.st_flags()) else { return };
    if flags & locked != 0
        && let Ok(path) = c_path(path)
    {
        // SAFETY: the path is null-terminated and outlives the call. If it does
        // not work, then renaming will say why.
        unsafe { libc::lchflags(path.as_ptr(), flags & !locked) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_of_locked_files_are_not_locked() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::write(path("original"), "text").unwrap();
        let original = c_path(&path("original")).unwrap();
        // SAFETY: the path is null-terminated and outlives the call.
        let lock = |flags| assert_eq!(unsafe { libc::lchflags(original.as_ptr(), flags) }, 0);
        lock(libc::UF_IMMUTABLE);
        fs::write(path("copy"), "text").unwrap();
        keep_metadata(&path("original"), &fs::metadata(path("original")).unwrap(), &path("copy"));
        assert!(fs::rename(path("copy"), path("renamed")).is_ok());
        if clone_file(&path("original"), &path("clone")) {
            assert_eq!(fs::read_to_string(path("clone")).unwrap(), "text");
            assert!(fs::rename(path("clone"), path("renamed")).is_ok());
        }
        lock(0);
    }
}
