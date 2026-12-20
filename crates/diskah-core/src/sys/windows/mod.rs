mod journal;
mod ntfs;
mod volume;

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::mem::offset_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::{fs, io, ptr, slice};

use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_NOT_FOUND, ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL,
    ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED, GetLastError,
    INVALID_HANDLE_VALUE, NO_ERROR,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_SEQUENTIAL_SCAN, FILE_ID_BOTH_DIR_INFO,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileIdBothDirectoryInfo, FileStandardInfo,
    GetCompressedFileSizeW, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetVolumeInformationW, GetVolumePathNameW, INVALID_FILE_SIZE, OPEN_EXISTING,
};

use self::journal::Journal;
pub(crate) use self::journal::Moment;
pub(crate) use self::volume::read_file_table;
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

/// Opens a file to read it. None if that would download it first, or if it has
/// other names as well, so that deleting one of them frees nothing.
pub(crate) fn open_stored(path: &Path) -> io::Result<Option<fs::File>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is valid, and the system fills in all of `info`.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let elsewhere = FILE_ATTRIBUTE_DIRECTORY
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
    let is_stored = info.dwFileAttributes & elsewhere == 0 && info.nNumberOfLinks <= 1;
    Ok(is_stored.then_some(file))
}

/// Where the system and programs keep their files. Those that have the same
/// name everywhere are left to the caller.
pub(crate) fn program_folders() -> Vec<PathBuf> {
    let variables = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"];
    variables.iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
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

    /// The top folder of the drive it is on, with a zero at the end.
    fn volume_root(&self) -> Option<Vec<u16>> {
        let path = self.wide();
        let mut root = vec![0u16; path.len().max(261)];
        // SAFETY: the path is null-terminated and the length matches the buffer.
        let known =
            unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
        if known == 0 {
            return None;
        }
        root.truncate(root.iter().position(|&unit| unit == 0)? + 1);
        Some(root)
    }

    fn journal(&self) -> Option<Journal> {
        let root = self.volume_root()?;
        Journal::open(Path::new(&OsString::from_wide(&root[..root.len() - 1])))
    }
}

/// This moment in the drive's list of changes, if it keeps one.
pub(crate) fn now(folder: &Folder) -> Option<Moment> {
    folder.journal().map(|journal| journal.now())
}

/// What changed on the drive since then, and the folders around it. They have
/// the same numbers as in a [`Listing`]. `None` if that is not known any more.
pub(crate) fn changes_since(folder: &Folder, then: Moment) -> Option<HashSet<u64>> {
    let mut changed = HashSet::new();
    folder.journal()?.since(then, |change| changed.extend([change.file, change.folder]))?;
    Some(changed)
}

pub(crate) struct Volume {
    hard_links: bool,
    /// Files that a program is still writing to, if the drive can tell.
    open: Option<HashSet<u64>>,
}

/// Where the drive keeps a list of changes, files at least this large are looked
/// at one by one. One that has been open for long may no longer be in the list.
const LARGE: u64 = 32 << 20;

impl Volume {
    pub fn of(folder: &Folder) -> Self {
        let mut features = 0;
        // SAFETY: the path is null-terminated, and the API accepts null for
        // every output not wanted.
        let known = folder.volume_root().is_some_and(|root| unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut features,
                ptr::null_mut(),
                0,
            ) != 0
        });
        let hard_links = known && features & FILE_SUPPORTS_HARD_LINKS != 0;
        let open = folder.journal().filter(|_| hard_links).and_then(|journal| still_open(&journal));
        Self { hard_links, open }
    }
}

/// Files that were changed by a program that has not closed them since.
fn still_open(journal: &Journal) -> Option<HashSet<u64>> {
    const LAST: i64 = 32 << 20;
    let mut open = HashSet::new();
    let read = journal.last(LAST, |change| {
        if change.closed {
            open.remove(&change.file);
        } else {
            open.insert(change.file);
        }
    });
    read.ok().map(|()| open)
}

/// Windows writes down the size of a file in its folder only once it is closed,
/// and never the space that programs take which it has compressed. This asks for
/// the real ones where it may matter.
pub(crate) fn correct(folder: &Folder, volume: &Volume, listing: &mut Listing) {
    let is_plain = |entry: &Entry| entry.flags == Flags::default();
    let outdated = |entry: &Entry| {
        let open = volume.open.as_ref().filter(|_| is_plain(entry));
        open.is_some_and(|open| entry.size >= LARGE || open.contains(&entry.file_id))
    };
    // Even the smallest files take some space.
    let packed = |entry: &Entry| is_plain(entry) && entry.allocated == 0 && entry.size > 0;
    if !listing.entries.iter().any(|entry| outdated(entry) || packed(entry)) {
        return;
    }
    let real = |name: &OsStr, entry: &Entry| {
        let (size, allocated) = match outdated(entry) {
            true => file_size(&folder.join(name))?,
            false => (entry.size, entry.allocated),
        };
        if size == 0 || allocated > 0 || !is_plain(entry) {
            return Some((size, allocated));
        }
        Some((size, packed_size(&folder.join(name)).unwrap_or(0).next_multiple_of(CLUSTER)))
    };
    let sizes: Vec<Option<(u64, u64)>> =
        listing.iter().map(|(name, entry)| real(name, entry)).collect();
    for (entry, size) in listing.entries.iter_mut().zip(sizes) {
        (entry.size, entry.allocated) = size.unwrap_or((entry.size, entry.allocated));
    }
}

/// Length of a file and the space it takes, asked from the file itself.
pub(crate) fn file_size(file: &Folder) -> Option<(u64, u64)> {
    let info =
        standard_info(&open(file, FILE_READ_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT).ok()?)?;
    let (size, allocated) = (info.EndOfFile.max(0) as u64, info.AllocationSize.max(0) as u64);
    Some((size, allocated))
}

/// The space is given out in pieces of this size on nearly all drives.
const CLUSTER: u64 = 4096;

/// How long the contents of a file are the way they are on the drive.
fn packed_size(file: &Folder) -> Option<u64> {
    let (path, mut high) = (file.wide(), 0);
    // SAFETY: the path is null-terminated and `high` is writable.
    let low = unsafe { GetCompressedFileSizeW(path.as_ptr(), &mut high) };
    // SAFETY: no preconditions.
    if low == INVALID_FILE_SIZE && unsafe { GetLastError() } != NO_ERROR {
        return None;
    }
    Some(u64::from(high) << 32 | u64::from(low))
}

thread_local! {
    /// Reused between folders. `u64` because the records need that alignment.
    static BUFFER: RefCell<Vec<u64>> = RefCell::new(vec![0; 64 * 1024 / 8]);
}

pub(crate) fn list(folder: &Folder, volume: &Volume, out: &mut Listing) -> io::Result<()> {
    let handle = open(folder, FILE_LIST_DIRECTORY, 0)?;
    out.own_size = standard_info(&handle).map_or(0, |info| info.AllocationSize.max(0) as u64);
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

/// For a folder, the space is that of its own list of contents.
fn standard_info(handle: &OwnedHandle) -> Option<FILE_STANDARD_INFO> {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle is open and `info` is writable for its size.
    let filled = unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileStandardInfo,
            (&raw mut info).cast(),
            size_of_val(&info) as u32,
        )
    };
    (filled != 0).then_some(info)
}

/// Opens a folder, or a file for which `access` only allows to ask about it.
fn open(path: &Folder, access: u32, flags: u32) -> io::Result<OwnedHandle> {
    let path = path.wide();
    // SAFETY: `path` is null-terminated and outlives the call.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | flags,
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
                file_id: if volume.hard_links { info.FileId as u64 } else { 0 },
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
    fn packed_programs_take_what_they_take() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("program");
        fs::write(&file, "the same words again and again, ".repeat(20_000)).unwrap();
        let mut compact = std::process::Command::new("compact");
        let packed = compact.args(["/c", "/exe:xpress4k"]).arg(&file).output().unwrap();
        assert!(packed.status.success());
        let scan = crate::scan(dir.path(), &Default::default()).unwrap();
        let node = scan.tree.node(scan.tree.find(&file).unwrap());
        assert_eq!(node.size, 640_000);
        assert!((4096..200_000).contains(&node.allocated), "{}", node.allocated);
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
