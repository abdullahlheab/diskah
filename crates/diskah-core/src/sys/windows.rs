use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::{fs, io, ptr, slice};

use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL,
    ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileIdBothDirectoryInfo, FileStandardInfo,
    GetFileInformationByHandleEx, GetVolumeInformationW, GetVolumePathNameW, OPEN_EXISTING,
};

use crate::tree::{Entry, Flags, Listing};

const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
/// Set on reparse tags that point somewhere else (symlinks, junctions), and
/// not on those that only change how data is stored (OneDrive, compression).
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
const VERBATIM: &str = r"\\?\";
const VERBATIM_UNC: &str = r"\\?\UNC\";

pub(crate) fn absolute(path: &Path) -> io::Result<PathBuf> {
    // `C:` alone means "current folder on C", which is never what is wanted.
    if let Some(drive) = path.to_str().filter(|p| p.len() == 2 && p.ends_with(':')) {
        return Ok(PathBuf::from(format!(r"{drive}\")));
    }
    std::path::absolute(path)
}

/// A folder path in `\\?\` form, which has no 260-character limit.
pub(crate) struct Folder(PathBuf);

impl Folder {
    pub fn root(path: &Path) -> Self {
        let raw = path.as_os_str();
        let bytes = raw.as_encoded_bytes();
        if bytes.starts_with(VERBATIM.as_bytes()) || bytes.starts_with(br"\\.\") {
            return Self(path.to_owned());
        }
        let mut verbatim;
        match path.to_str().and_then(|path| path.strip_prefix(r"\\")) {
            Some(share) => {
                verbatim = OsString::from(VERBATIM_UNC);
                verbatim.push(share);
            }
            None => {
                verbatim = OsString::from(VERBATIM);
                verbatim.push(raw);
            }
        }
        Self(verbatim.into())
    }

    pub fn join(&self, name: &OsStr) -> Self {
        Self(self.0.join(name))
    }

    pub fn display_into(&self, out: &mut PathBuf) {
        let shown = out.as_mut_os_string();
        shown.clear();
        let Some(path) = self.0.to_str() else {
            shown.push(&self.0);
            return;
        };
        if let Some(share) = path.strip_prefix(VERBATIM_UNC) {
            shown.push(r"\\");
            shown.push(share);
        } else {
            shown.push(path.strip_prefix(VERBATIM).unwrap_or(path));
        }
    }

    fn wide(&self) -> Vec<u16> {
        self.0.as_os_str().encode_wide().chain([0]).collect()
    }
}

pub(crate) struct Volume {
    hard_links: bool,
}

impl Volume {
    pub fn of(folder: &Folder) -> Self {
        let path = folder.wide();
        let mut root = vec![0u16; path.len().max(261)];
        let mut features = 0;
        // SAFETY: both strings are null-terminated, the length matches the
        // buffer, and the API accepts null for every output not wanted.
        let known = unsafe {
            GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
                && GetVolumeInformationW(
                    root.as_ptr(),
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut features,
                    ptr::null_mut(),
                    0,
                ) != 0
        };
        Self { hard_links: known && features & FILE_SUPPORTS_HARD_LINKS != 0 }
    }
}

thread_local! {
    /// Reused between folders. `u64` because the records need that alignment.
    static BUFFER: RefCell<Vec<u64>> = RefCell::new(vec![0; 64 * 1024 / 8]);
}

pub(crate) fn list(folder: &Folder, volume: &Volume, out: &mut Listing) -> io::Result<()> {
    let handle = open(folder)?;
    out.own_size = allocated(&handle);
    BUFFER.with_borrow_mut(|buffer| {
        let mut first = true;
        loop {
            let size = size_of_val(buffer.as_slice()) as u32;
            // SAFETY: the handle is open and the buffer is writable for `size`.
            let filled = unsafe {
                GetFileInformationByHandleEx(
                    handle.as_raw_handle(),
                    FileIdBothDirectoryInfo,
                    buffer.as_mut_ptr().cast(),
                    size,
                )
            };
            if filled == 0 {
                let error = io::Error::last_os_error();
                return match error.raw_os_error().unwrap_or_default() as u32 {
                    ERROR_NO_MORE_FILES => Ok(()),
                    ERROR_FILE_NOT_FOUND if first => Ok(()),
                    ERROR_INVALID_PARAMETER
                    | ERROR_NOT_SUPPORTED
                    | ERROR_INVALID_FUNCTION
                    | ERROR_INVALID_LEVEL
                    | ERROR_CALL_NOT_IMPLEMENTED
                        if first =>
                    {
                        list_portable(folder, out)
                    }
                    _ => Err(error),
                };
            }
            first = false;
            // SAFETY: the call succeeded, so the buffer holds a valid chain.
            unsafe { read_records(buffer, volume, out) };
        }
    })
}

/// Space taken by an open file or by a folder's own list of contents.
fn allocated(handle: &OwnedHandle) -> u64 {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is open and `info` is writable for its size. If the
    // call fails, `info` stays zero.
    unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        );
    }
    info.AllocationSize.max(0) as u64
}

fn open(folder: &Folder) -> io::Result<OwnedHandle> {
    let path = folder.wide();
    // SAFETY: `path` is null-terminated and outlives the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is valid and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// # Safety
/// `buffer` must hold a chain of `FILE_ID_BOTH_DIR_INFO` records as written by
/// `GetFileInformationByHandleEx`.
unsafe fn read_records(buffer: &[u64], volume: &Volume, out: &mut Listing) {
    let mut record = buffer.as_ptr().cast::<u8>();
    loop {
        // SAFETY: records are 8-byte aligned, and the name follows in place
        // with its length given in bytes.
        let (info, name) = unsafe {
            let info = &*record.cast::<FILE_ID_BOTH_DIR_INFO>();
            let name = record.add(offset_of!(FILE_ID_BOTH_DIR_INFO, FileName)).cast::<u16>();
            (info, slice::from_raw_parts(name, info.FileNameLength as usize / 2))
        };
        const DOT: u16 = b'.' as u16;
        if !matches!(name, [DOT] | [DOT, DOT]) {
            // For reparse points, the EA size field carries the reparse tag.
            let flags = flags(info.FileAttributes, info.EaSize);
            let is_dir = flags.contains(Flags::DIR);
            let entry = Entry {
                name_len: 0,
                size: if is_dir { 0 } else { info.EndOfFile.max(0) as u64 },
                allocated: if is_dir { 0 } else { info.AllocationSize.max(0) as u64 },
                modified: unix_seconds(info.LastWriteTime),
                file_id: if is_dir || !volume.hard_links { 0 } else { info.FileId as u64 },
                flags,
            };
            out.push(&OsString::from_wide(name), entry);
        }
        if info.NextEntryOffset == 0 {
            return;
        }
        // SAFETY: the offset leads to the next record in the same buffer.
        record = unsafe { record.add(info.NextEntryOffset as usize) };
    }
}

fn flags(attributes: u32, reparse_tag: u32) -> Flags {
    let mut flags = Flags::default();
    if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        flags.insert(Flags::DIR);
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && reparse_tag & REPARSE_TAG_NAME_SURROGATE != 0
    {
        flags.insert(Flags::LINK);
    }
    // For folders, "recall on data access" only says that something inside is
    // online-only. Listing them is free unless "recall on open" is set.
    let online = if flags.contains(Flags::DIR) {
        FILE_ATTRIBUTE_RECALL_ON_OPEN
    } else {
        FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    };
    if attributes & online != 0 {
        flags.insert(Flags::ONLINE_ONLY);
    }
    flags
}

/// For filesystems without the bulk query. Cannot see true on-disk sizes.
fn list_portable(folder: &Folder, out: &mut Listing) -> io::Result<()> {
    for entry in fs::read_dir(&folder.0)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let tag = if meta.is_symlink() { REPARSE_TAG_NAME_SURROGATE } else { 0 };
        let flags = flags(meta.file_attributes(), tag);
        let size = if flags.contains(Flags::DIR) { 0 } else { meta.len() };
        let modified = unix_seconds(meta.last_write_time() as i64);
        out.push(
            &entry.file_name(),
            Entry { name_len: 0, size, allocated: size, modified, file_id: 0, flags },
        );
    }
    Ok(())
}

/// Converts a Windows timestamp: 100 ns ticks since 1601.
fn unix_seconds(filetime: i64) -> u32 {
    (filetime / 10_000_000 - 11_644_473_600).clamp(0, i64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_paths_round_trip() {
        for path in [r"C:\", r"C:\Some Folder\x", r"\\server\share\x"] {
            let folder = Folder::root(Path::new(path));
            assert!(folder.0.to_str().unwrap().starts_with(VERBATIM));
            let mut shown = PathBuf::new();
            folder.display_into(&mut shown);
            assert_eq!(shown, Path::new(path));
        }
    }

    #[test]
    fn bare_drive_letter_means_its_root() {
        assert_eq!(absolute(Path::new("C:")).unwrap(), Path::new(r"C:\"));
    }

    #[test]
    fn timestamps_convert() {
        assert_eq!(unix_seconds(116_444_736_000_000_000), 0);
        assert_eq!(unix_seconds(133_801_632_000_000_000), 1_735_689_600);
        assert_eq!(unix_seconds(0), 0);
    }
}
