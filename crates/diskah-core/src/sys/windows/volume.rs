//! Reads the master file table of a whole drive, which needs administrator
//! rights.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Component, Path, Prefix};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{io, slice, thread};

use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_GET_NTFS_FILE_RECORD, FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_GET_RETRIEVAL_POINTERS,
    NTFS_VOLUME_DATA_BUFFER,
};

use super::journal::{Journal, bytes_of, control};
use super::ntfs::{self, Records};
use super::unix_seconds;
use crate::scan::{FileTable, Progress};
use crate::tree::Tree;

/// How much to read at once.
const CHUNK: u64 = 4 << 20;
const MAX_READERS: usize = 8;

/// Reads the whole drive with the top folder `root` from its file table.
///
/// `None` if that is not possible: without administrator rights, for a folder
/// on a drive, or if the drive is not formatted with NTFS.
pub(crate) fn read_file_table(root: &Path, progress: &Progress) -> Option<(Tree, FileTable)> {
    let drive = drive_letter(root)?;
    progress.set_current(&root.join("$MFT"));
    let table = Table::open(drive)?;
    let mut records = table.read(progress)?;
    table.catch_up(root, &mut records);
    ntfs::into_tree(root.to_owned(), &records)
}

fn drive_letter(root: &Path) -> Option<char> {
    let mut parts = root.components();
    let Some(Component::Prefix(prefix)) = parts.next() else { return None };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else { return None };
    let is_top = parts.next() == Some(Component::RootDir) && parts.next().is_none();
    is_top.then_some(letter.into())
}

struct Table {
    /// For opening the drive.
    device: String,
    record_size: usize,
    /// Where the table is on the drive, in bytes, and the first record of each
    /// piece.
    pieces: Vec<Piece>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    start: u64,
    length: u64,
    first_record: u64,
}

impl Table {
    fn open(drive: char) -> Option<Self> {
        let device = format!(r"\\.\{drive}:");
        let volume = File::open(&device).ok()?;
        let mut data = NTFS_VOLUME_DATA_BUFFER::default();
        // SAFETY: plain numbers, for which any bytes are fine.
        let out = unsafe { bytes_of(&mut data) };
        control(&volume, FSCTL_GET_NTFS_VOLUME_DATA, &[], out).ok()?;
        let cluster = u64::from(data.BytesPerCluster);
        let record = u64::from(data.BytesPerFileRecordSegment);
        let length = u64::try_from(data.MftValidDataLength).ok()?;

        let table = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(format!(r"\\?\{drive}:\$MFT::$DATA"))
            .ok()?;
        let pieces = pieces(&extents(&table).ok()?, cluster, record, length)?;
        Some(Self { device, record_size: record as usize, pieces })
    }

    /// Reads all records, several parts of the table at a time.
    fn read(&self, progress: &Progress) -> Option<Vec<Records>> {
        let chunks: Vec<Piece> = self
            .pieces
            .iter()
            .flat_map(|piece| {
                (0..piece.length.div_ceil(CHUNK)).map(|i| Piece {
                    start: piece.start + i * CHUNK,
                    length: CHUNK.min(piece.length - i * CHUNK),
                    first_record: piece.first_record + i * CHUNK / self.record_size as u64,
                })
            })
            .collect();
        let next = AtomicUsize::new(0);
        let all = Mutex::new(Vec::with_capacity(chunks.len()));
        let work = || -> io::Result<()> {
            // Reading through the same handle would be one after the other.
            let volume = File::open(&self.device)?;
            let mut buffer = vec![Page([0; 4096]); CHUNK as usize / 4096];
            while let Some(chunk) = chunks.get(next.fetch_add(1, Relaxed)) {
                if progress.is_cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let bytes = &mut as_bytes(&mut buffer)[..chunk.length as usize];
                read_exact_at(&volume, bytes, chunk.start)?;
                let mut records = Records::default();
                for (i, record) in bytes.chunks_exact_mut(self.record_size).enumerate() {
                    records.read_raw((chunk.first_record + i as u64) as u32, record);
                }
                let (files, folders, allocated) = records.counts();
                progress.add(files, folders, allocated);
                all.lock().unwrap().push(records);
            }
            Ok(())
        };
        let readers = thread::available_parallelism().map_or(4, |n| n.get()).min(MAX_READERS);
        let done = thread::scope(|scope| {
            let readers: Vec<_> = (0..readers).map(|_| scope.spawn(work)).collect();
            readers.into_iter().all(|reader| reader.join().is_ok_and(|result| result.is_ok()))
        });
        done.then(|| all.into_inner().unwrap())
    }

    /// Corrects the records of files that changed a moment ago. Windows takes a
    /// while to write those to the drive, but does give out single ones.
    fn catch_up(&self, root: &Path, records: &mut Vec<Records>) {
        const LAST: i64 = 16 << 20;
        const SECONDS: u64 = 5 * 60;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        let mut outdated: HashSet<u32> =
            records.iter().flat_map(|part| part.torn.clone()).collect();
        if let Some(journal) = Journal::open(root) {
            let _ = journal.last(LAST, |change| {
                if u64::from(unix_seconds(change.time)) + SECONDS >= now {
                    outdated.insert(change.file as u32);
                }
            });
        }
        let Ok(volume) = File::open(&self.device) else { return };
        let mut again: HashSet<u32> = outdated.clone();
        for part in records.iter_mut() {
            again.extend(part.forget(|file| outdated.contains(&file)));
        }
        let mut corrected = Records::default();
        let mut pending: Vec<u32> = again.iter().copied().collect();
        // An entry's number and length, and then the record.
        const BEFORE: usize = 12;
        let mut buffer = vec![0; BEFORE + self.record_size + 4];
        while let Some(number) = pending.pop() {
            let request = u64::from(number).to_le_bytes();
            let filled = control(&volume, FSCTL_GET_NTFS_FILE_RECORD, &request, &mut buffer);
            // For a free record, the one before it is returned.
            if filled.is_err() || buffer[..4] != number.to_le_bytes() {
                continue;
            }
            let record = &mut buffer[BEFORE..][..self.record_size];
            corrected.read(number, record);
            pending.extend(
                ntfs::further_records(record).into_iter().filter(|&further| again.insert(further)),
            );
        }
        // Those could have been read already, as part of the same file.
        let further: HashSet<u32> = &again - &outdated;
        for part in records.iter_mut() {
            part.forget(|record| further.contains(&record));
        }
        records.push(corrected);
    }
}

/// Aligned well enough for reading from any drive.
#[derive(Clone)]
#[repr(C, align(4096))]
struct Page([u8; 4096]);

fn as_bytes(pages: &mut [Page]) -> &mut [u8] {
    // SAFETY: a page is nothing but its bytes.
    unsafe { slice::from_raw_parts_mut(pages.as_mut_ptr().cast(), size_of_val(pages)) }
}

fn read_exact_at(volume: &File, mut bytes: &mut [u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match volume.seek_read(bytes, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            read => {
                at += read as u64;
                bytes = &mut bytes[read..];
            }
        }
    }
    Ok(())
}

/// Where on the drive a file is: the number of the cluster after each piece,
/// counted within the file, and of its first one on the drive.
fn extents(file: &File) -> io::Result<Vec<(u64, u64)>> {
    let mut extents = Vec::new();
    let mut from = 0u64;
    loop {
        // The number of pieces and where they start, then two numbers each.
        let mut buffer = [0u8; 16 + 16 * 512];
        let input = from.to_le_bytes();
        let result = control(file, FSCTL_GET_RETRIEVAL_POINTERS, &input, &mut buffer);
        let more = match result {
            Ok(_) => false,
            Err(error) if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) => true,
            Err(error) => return Err(error),
        };
        let number = |i: usize| u64::from_le_bytes(buffer[8 * i..][..8].try_into().unwrap());
        let count = (number(0) as u32 as usize).min(512);
        extents.extend((0..count).map(|i| (number(2 + 2 * i), number(3 + 2 * i))));
        match extents.last() {
            Some(&(end, _)) if more && end > from => from = end,
            _ => return Ok(extents),
        }
    }
}

/// In bytes, and only as much as is in use. `None` if a record is spread over
/// two pieces, or if some of the table is missing.
fn pieces(extents: &[(u64, u64)], cluster: u64, record: u64, length: u64) -> Option<Vec<Piece>> {
    if record == 0 || cluster == 0 || !CHUNK.is_multiple_of(record) {
        return None;
    }
    let mut pieces = Vec::new();
    let mut done = 0;
    let mut from = 0;
    for &(end, start) in extents {
        let size = end.checked_sub(from)?.checked_mul(cluster)?.min(length - done);
        from = end;
        if size == 0 {
            break;
        }
        // Not on the drive at all, or cut off in the middle of a record.
        if start == u64::MAX || !size.is_multiple_of(record) {
            return None;
        }
        let start = start.checked_mul(cluster)?;
        pieces.push(Piece { start, length: size, first_record: done / record });
        done += size;
    }
    (done == length).then_some(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_top_of_a_drive_has_a_file_table() {
        for (path, expected) in [
            (r"C:\", Some('C')),
            (r"\\?\d:\", Some('D')),
            (r"C:", None),
            (r"C:\Windows", None),
            (r"\\server\share\", None),
        ] {
            let letter = drive_letter(Path::new(path)).map(|c| c.to_ascii_uppercase());
            assert_eq!(letter, expected, "{path}");
        }
    }

    #[test]
    fn pieces_cover_what_is_in_use() {
        let piece = |start, length, first_record| Piece { start, length, first_record };
        assert_eq!(
            pieces(&[(2, 100), (5, 10)], 4096, 1024, 4096 * 4),
            Some(vec![piece(409_600, 8192, 0), piece(40_960, 8192, 8)])
        );
        assert_eq!(pieces(&[(2, 100)], 4096, 1024, 4096 * 4), None, "some is missing");
        assert_eq!(pieces(&[(1, 100), (2, 7)], 512, 1024, 1024), None, "a record in two pieces");
        assert_eq!(pieces(&[(4, u64::MAX)], 4096, 1024, 4096), None, "a hole");
    }
}
