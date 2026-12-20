//! What is particular to Linux about copying files.

use std::ffi::{CStr, CString};
use std::fs::{self, File, FileTimes, Metadata, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::{io, ptr};

use crate::sys::unix::c_path;
pub use crate::sys::unix::paste::*;

/// What the name of a copy ends with, before the extension.
pub fn suffix(number: u32) -> String {
    match number {
        1 => " (copy)".to_owned(),
        _ => format!(" (copy {number})"),
    }
}

/// Copying does this by itself where it is possible.
pub fn clone_file(_: &Path, _: &Path) -> bool {
    false
}

/// Gives a copy the dates, rights and notes of the original, as far as that is
/// possible. Not all drives have all of them.
pub fn keep_metadata(from: &Path, metadata: &Metadata, to: &Path) {
    let _ = copy_notes(from, to);
    if let (Ok(file), Ok(modified)) = (File::open(to), metadata.modified()) {
        let accessed = metadata.accessed().unwrap_or(modified);
        let _ = file.set_times(FileTimes::new().set_accessed(accessed).set_modified(modified));
    }
    // Without the special ones, which would be about another owner.
    let rights = metadata.permissions().mode() & 0o777;
    let _ = fs::set_permissions(to, Permissions::from_mode(rights));
}

/// Such as the tags that some file managers let people put on files.
fn copy_notes(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: the path is null-terminated, and at most `size` bytes are written.
    let list =
        read(|buffer, size| unsafe { libc::llistxattr(from.as_ptr(), buffer.cast(), size) })?;
    for name in list.split_inclusive(|&byte| byte == 0) {
        let Ok(name) = CStr::from_bytes_with_nul(name).map(CString::from) else { continue };
        // The others are for the system.
        if !name.as_bytes().starts_with(b"user.") {
            continue;
        }
        // SAFETY: as above.
        let value = read(|buffer, size| unsafe {
            libc::lgetxattr(from.as_ptr(), name.as_ptr(), buffer, size)
        })?;
        // SAFETY: both texts are null-terminated, and the size is that of the value.
        let result = unsafe {
            libc::lsetxattr(to.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0)
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Calls `get` for the size and then with a buffer for that much.
fn read(get: impl Fn(*mut libc::c_void, usize) -> isize) -> io::Result<Vec<u8>> {
    let check = |size: isize| usize::try_from(size).map_err(|_| io::Error::last_os_error());
    let size = check(get(ptr::null_mut(), 0))?;
    if size == 0 {
        return Ok(Vec::new());
    }
    let mut buffer = vec![0; size];
    let size = check(get(buffer.as_mut_ptr().cast(), buffer.len()))?;
    buffer.truncate(size);
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_kept_where_the_drive_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| dir.path().join(name));
        for path in [&from, &to] {
            fs::write(path, "x").unwrap();
        }
        let set = |name: &CStr, value: &str| {
            let path = c_path(&from).unwrap();
            // SAFETY: both texts are null-terminated, and the size is that of the value.
            let result = unsafe {
                libc::lsetxattr(path.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0)
            };
            result == 0
        };
        if !set(c"user.tags", "red, blue") || !set(c"user.empty", "") {
            return;
        }
        copy_notes(&from, &to).unwrap();
        let path = c_path(&to).unwrap();
        for (name, value) in [(c"user.tags", "red, blue"), (c"user.empty", "")] {
            // SAFETY: the texts are null-terminated, and at most `size` bytes are written.
            let copied = read(|buffer, size| unsafe {
                libc::lgetxattr(path.as_ptr(), name.as_ptr(), buffer, size)
            });
            assert_eq!(copied.unwrap(), value.as_bytes());
        }
    }
}
