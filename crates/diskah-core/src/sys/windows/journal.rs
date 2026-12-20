//! Reads the list of latest changes that NTFS keeps for each drive.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::{io, ptr, slice};

use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_TRAVERSE};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, READ_USN_JOURNAL_DATA_V0,
    USN_JOURNAL_DATA_V0, USN_REASON_CLOSE, USN_RECORD_V2,
};

/// A moment in the list of changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moment {
    /// Changes if the list is started afresh.
    list: u64,
    position: i64,
}

pub(super) struct Journal {
    volume: File,
    state: USN_JOURNAL_DATA_V0,
}

pub(super) struct Change {
    /// What changed, and the folder it is in, as `FILE_ID_BOTH_DIR_INFO` has
    /// them.
    pub file: u64,
    pub folder: u64,
    /// In the units of a `FILETIME`.
    pub time: i64,
    /// Whether the program that changed it was done with it.
    pub closed: bool,
}

impl Journal {
    /// The list for the drive whose top folder is `root`. Not every drive has
    /// one.
    pub fn open(root: &Path) -> Option<Self> {
        let volume = OpenOptions::new()
            .access_mode(FILE_TRAVERSE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(root)
            .ok()?;
        let mut state = USN_JOURNAL_DATA_V0::default();
        // SAFETY: plain numbers, for which any bytes are fine.
        let out = unsafe { bytes_of(&mut state) };
        control(&volume, FSCTL_QUERY_USN_JOURNAL, &[], out).ok()?;
        Some(Self { volume, state })
    }

    pub fn now(&self) -> Moment {
        Moment { list: self.state.UsnJournalID, position: self.state.NextUsn }
    }

    /// Goes through everything that changed since then. `None` if that is not
    /// known any more.
    pub fn since(&self, then: Moment, each: impl FnMut(Change)) -> Option<()> {
        let known = self.state.FirstUsn..=self.state.NextUsn;
        if then.list != self.state.UsnJournalID || !known.contains(&then.position) {
            return None;
        }
        self.read(then.position, each).ok()
    }

    /// The same for about the last `bytes` of the list.
    pub fn last(&self, bytes: i64, each: impl FnMut(Change)) -> io::Result<()> {
        /// No entry goes across a multiple of this.
        const PAGE: i64 = 4096;
        let start = (self.state.NextUsn - bytes) / PAGE * PAGE;
        self.read(start.max(self.state.FirstUsn), each)
    }

    fn read(&self, start: i64, mut each: impl FnMut(Change)) -> io::Result<()> {
        let mut request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: start,
            ReasonMask: u32::MAX,
            UsnJournalID: self.state.UsnJournalID,
            ..Default::default()
        };
        // `u64` because the entries need that alignment.
        let mut buffer = vec![0u64; 64 * 1024 / 8];
        while request.StartUsn < self.state.NextUsn {
            // SAFETY: plain numbers, for which any bytes are fine.
            let (input, output) = unsafe {
                let size = size_of_val(buffer.as_slice());
                let output = slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), size);
                (bytes_of(&mut request), output)
            };
            let filled = control(&self.volume, FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, input, output)?;
            // It starts with where to go on from.
            let next = buffer[0] as i64;
            let mut at = 8;
            while at + size_of::<USN_RECORD_V2>() <= filled {
                // SAFETY: entries are aligned to 8 bytes, and this one fits into
                // what was filled.
                let entry = unsafe { &*buffer.as_ptr().byte_add(at).cast::<USN_RECORD_V2>() };
                if entry.MajorVersion != 2 {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                each(Change {
                    file: entry.FileReferenceNumber,
                    folder: entry.ParentFileReferenceNumber,
                    time: entry.TimeStamp,
                    closed: entry.Reason & USN_REASON_CLOSE != 0,
                });
                at += (entry.RecordLength as usize).max(8);
            }
            if next <= request.StartUsn {
                break;
            }
            request.StartUsn = next;
        }
        Ok(())
    }
}

/// Sends a request to the driver and returns how much it answered.
pub(super) fn control(
    file: &File,
    code: u32,
    input: &[u8],
    output: &mut [u8],
) -> io::Result<usize> {
    let mut filled = 0;
    // SAFETY: the handle is open, and the sizes are those of the buffers.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            code,
            if input.is_empty() { ptr::null() } else { input.as_ptr().cast() },
            input.len() as u32,
            output.as_mut_ptr().cast(),
            output.len() as u32,
            &mut filled,
            ptr::null_mut(),
        )
    };
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok(filled as usize) }
}

/// # Safety
/// All of `value` must be initialised, and any bytes valid for it.
pub(super) unsafe fn bytes_of<T>(value: &mut T) -> &mut [u8] {
    // SAFETY: the pointer and size are those of `value`.
    unsafe { slice::from_raw_parts_mut(ptr::from_mut(value).cast(), size_of::<T>()) }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Component, PathBuf};

    use super::*;

    #[test]
    fn changes_are_listed_with_their_folder() {
        let dir = tempfile::tempdir().unwrap();
        let drive = dir.path().components().take(2).collect::<PathBuf>();
        assert!(matches!(drive.components().next(), Some(Component::Prefix(_))));
        let Some(before) = Journal::open(&drive).map(|journal| journal.now()) else {
            // Build servers may have none.
            assert!(std::env::var_os("CI").is_some(), "no journal");
            return;
        };
        let mut seen = Vec::new();
        for name in ["one", "two"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let after = Journal::open(&drive).unwrap();
        after.since(before, |change| seen.push((change.folder, change.file))).unwrap();
        seen.sort_unstable();
        seen.dedup();
        let both = seen.chunk_by(|a, b| a.0 == b.0).any(|folder| folder.len() == 2);
        assert!(both, "{seen:?}");

        let mut count = 0;
        after.last(1 << 20, |_| count += 1).unwrap();
        assert!(count >= 4);
        let replaced = Moment { list: before.list + 1, ..before };
        assert!(after.since(replaced, |_| ()).is_none());
        let too_old = Moment { position: after.state.FirstUsn - 1, ..before };
        assert!(after.since(too_old, |_| ()).is_none());
    }
}
