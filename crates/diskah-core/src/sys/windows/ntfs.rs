//! Understands the list of files that NTFS keeps, the master file table, and
//! makes a tree of it.
//!
//! Every file and folder has a record of about a kilobyte there, with its names,
//! dates and where its contents are. If that is not enough room, the rest is in
//! further records that refer to the first one.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;

use super::{flags, unix_seconds};
use crate::scan::FileTable;
use crate::tree::{Entry, Flags, Listing, NodeId, ROOT, Tree};

/// The top folder of the drive.
const TOP: u32 = 5;
/// Claims to be as large as the drive, and only says which parts are broken.
const BAD_CLUSTERS: u32 = 8;
/// Holds more files that NTFS keeps for itself.
const EXTEND: u32 = 11;
/// The records before this are the files that make up NTFS itself.
const FIRST_USER_RECORD: u32 = 16;

const RESTORE_FOLDER: &str = "System Volume Information";
/// In the names of all files with data from before something was changed.
const RESTORE_FILE: &[u8] = b"{3808876b-c176-4e48-b7ae-04046e6cc752}";

const STANDARD_INFORMATION: u32 = 0x10;
const ATTRIBUTE_LIST: u32 = 0x20;
const FILE_NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const REPARSE_POINT: u32 = 0xC0;
const END: u32 = 0xFFFF_FFFF;

/// The short name of a file that has a longer one as well.
const DOS_NAME: u8 = 2;

const SECTOR: usize = 512;

/// What was read from some of the records.
#[derive(Default)]
pub(super) struct Records {
    parts: Vec<Part>,
    names: Vec<Name>,
    /// All names back to back, as `OsStr` encoded bytes.
    text: Vec<u8>,
    /// Records that were being written at the time.
    pub torn: Vec<u32>,
}

/// What one record says about a file.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    record: u32,
    /// The first record of the file, usually this one.
    file: u32,
    /// Counts how often the first record was used for another file.
    sequence: u16,
    is_dir: bool,
    attributes: u32,
    reparse_tag: u32,
    modified: u32,
    size: u64,
    allocated: u64,
    /// Of `allocated`, what is in the record itself.
    inside: u64,
    /// Space for anything else, such as a folder's list of contents.
    other: u64,
    names: Range<u32>,
}

#[derive(Clone, Debug, PartialEq)]
struct Name {
    folder: u32,
    folder_sequence: u16,
    text: Range<u32>,
}

impl Records {
    /// Reads a record that came straight from the drive.
    pub fn read_raw(&mut self, number: u32, record: &mut [u8]) {
        if record.starts_with(b"FILE") && !repair(record) {
            self.torn.push(number);
            return;
        }
        self.read_repaired(number, record);
    }

    /// Reads a record as NTFS has it in memory.
    pub fn read(&mut self, number: u32, record: &mut [u8]) {
        // It should be in order already.
        repair(record);
        self.read_repaired(number, record);
    }

    fn read_repaired(&mut self, number: u32, record: &[u8]) {
        let before = (self.names.len(), self.text.len());
        match self.part(number, record) {
            Some(part) => self.parts.push(part),
            // Free, or makes no sense.
            None => {
                self.names.truncate(before.0);
                self.text.truncate(before.1);
            }
        }
    }

    fn part(&mut self, number: u32, record: &[u8]) -> Option<Part> {
        const IN_USE: u16 = 1;
        const FOLDER: u16 = 2;
        let state = u16_at(record, 0x16)?;
        if !record.starts_with(b"FILE") || state & IN_USE == 0 {
            return None;
        }
        let names = self.names.len() as u32;
        let mut part = Part {
            record: number,
            file: number,
            sequence: u16_at(record, 0x10)?,
            is_dir: state & FOLDER != 0,
            names: names..names,
            ..Part::default()
        };
        let first = u64_at(record, 0x20)?;
        if first != 0 {
            (part.file, part.sequence) = reference(first)?;
        }
        for attribute in Attributes::of(record) {
            self.attribute(&mut part, &attribute)?;
        }
        part.names.end = self.names.len() as u32;
        Some(part)
    }

    fn attribute(&mut self, part: &mut Part, attribute: &Attribute<'_>) -> Option<()> {
        match (attribute.kind, attribute.value()) {
            (STANDARD_INFORMATION, Some(value)) => {
                part.modified = unix_seconds(u64_at(value, 0x08)? as i64);
                part.attributes = u32_at(value, 0x20)?;
            }
            (FILE_NAME, Some(value)) => {
                let (folder, folder_sequence) = reference(u64_at(value, 0)?)?;
                let length = usize::from(*value.get(0x40)?);
                let name = value.get(0x42..0x42 + 2 * length)?;
                if *value.get(0x41)? != DOS_NAME {
                    let start = self.text.len() as u32;
                    push_name(&mut self.text, name);
                    let text = start..self.text.len() as u32;
                    self.names.push(Name { folder, folder_sequence, text });
                }
            }
            (REPARSE_POINT, Some(value)) => part.reparse_tag = u32_at(value, 0)?,
            (DATA, Some(value)) => {
                if attribute.is_unnamed() {
                    part.size = value.len() as u64;
                }
                // The way Windows gives it for such small files.
                let space = (value.len() as u64).next_multiple_of(8);
                part.allocated += space;
                part.inside += space;
            }
            (kind, None) => {
                let Some((size, allocated)) = attribute.extent() else { return Some(()) };
                if kind != DATA {
                    part.other += allocated;
                    return Some(());
                }
                if attribute.is_unnamed() {
                    part.size = size;
                }
                // Further streams have a share as well. Programs compressed by
                // Windows have all of their data in one.
                part.allocated += allocated;
            }
            _ => {}
        }
        Some(())
    }

    /// Forgets what was read about these files, and returns all records they had.
    pub fn forget(&mut self, is_outdated: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut records = Vec::new();
        self.parts.retain(|part| {
            let outdated = is_outdated(part.file) || is_outdated(part.record);
            if outdated {
                records.push(part.record);
            }
            !outdated
        });
        records
    }

    /// Files and folders so far, and the space they take.
    pub fn counts(&self) -> (u64, u64, u64) {
        let folders = self.parts.iter().filter(|part| part.is_dir && part.record == part.file);
        let files = self.parts.iter().filter(|part| !part.is_dir && part.record == part.file);
        let usual = |part: &&Part| part.record != BAD_CLUSTERS;
        let allocated = self.parts.iter().filter(usual).map(|part| part.allocated).sum();
        (files.count() as u64, folders.count() as u64, allocated)
    }
}

/// The further records of a file that its first one mentions.
pub(super) fn further_records(record: &[u8]) -> Vec<u32> {
    let mut further = Vec::new();
    for attribute in Attributes::of(record).filter(|attribute| attribute.kind == ATTRIBUTE_LIST) {
        let mut list = attribute.value().unwrap_or_default();
        while let (Some(length), Some(target)) = (u16_at(list, 4), u64_at(list, 0x10)) {
            further.extend(reference(target).map(|(record, _)| record));
            let Some(rest) = list.get(usize::from(length).max(1)..) else { break };
            list = rest;
        }
    }
    further.sort_unstable();
    further.dedup();
    further
}

/// Puts the last two bytes of every sector back in place. Until then they hold
/// a number that shows whether all of the record was written at the same time.
fn repair(record: &mut [u8]) -> bool {
    let sectors = record.len() / SECTOR;
    let (Some(start), Some(count)) = (u16_at(record, 4), u16_at(record, 6)) else { return false };
    let start = usize::from(start);
    let Some(check) = u16_at(record, start) else { return false };
    let ends = (1..=sectors).map(|sector| sector * SECTOR - 2);
    let whole = usize::from(count) == sectors + 1
        && start + 2 * usize::from(count) <= SECTOR - 2
        && ends.clone().all(|end| u16_at(record, end) == Some(check));
    if whole {
        for (i, end) in ends.enumerate() {
            let original = start + 2 * (i + 1);
            record.copy_within(original..original + 2, end);
        }
    }
    whole
}

/// The number of a record and how often it was used.
fn reference(value: u64) -> Option<(u32, u16)> {
    let number = value & 0xFFFF_FFFF_FFFF;
    Some((u32::try_from(number).ok()?, (value >> 48) as u16))
}

fn push_name(text: &mut Vec<u8>, name: &[u8]) {
    let units = name.as_chunks().0.iter().map(|&unit| u16::from_le_bytes(unit));
    if units.clone().all(|unit| unit < 0x80) {
        text.extend(units.map(|unit| unit as u8));
    } else {
        let name = OsString::from_wide(&units.collect::<Vec<u16>>());
        text.extend_from_slice(name.as_encoded_bytes());
    }
}

struct Attribute<'a> {
    kind: u32,
    bytes: &'a [u8],
}

impl Attribute<'_> {
    fn is_unnamed(&self) -> bool {
        self.bytes[9] == 0
    }

    /// Its value, if that is in the record.
    fn value(&self) -> Option<&[u8]> {
        if self.bytes[8] != 0 {
            return None;
        }
        let (length, start) = (u32_at(self.bytes, 0x10)?, u16_at(self.bytes, 0x14)?);
        let start = usize::from(start);
        self.bytes.get(start..start.checked_add(length as usize)?)
    }

    /// Length and space taken on the drive of a value outside of the record.
    /// For values in many pieces, only the first one tells.
    fn extent(&self) -> Option<(u64, u64)> {
        const COMPRESSED_OR_SPARSE: u16 = 0x8001;
        let first_cluster = u64_at(self.bytes, 0x10)?;
        if self.bytes[8] == 0 || first_cluster != 0 {
            return None;
        }
        let has_holes = u16_at(self.bytes, 0x0C)? & COMPRESSED_OR_SPARSE != 0;
        let has_total = u16_at(self.bytes, 0x20)? >= 0x48;
        let allocated = if has_holes && has_total { 0x40 } else { 0x28 };
        Some((u64_at(self.bytes, 0x30)?, u64_at(self.bytes, allocated)?))
    }
}

struct Attributes<'a>(&'a [u8]);

impl<'a> Attributes<'a> {
    fn of(record: &'a [u8]) -> Self {
        let used = u32_at(record, 0x18).unwrap_or(0) as usize;
        let start = u16_at(record, 0x14).unwrap_or(u16::MAX).into();
        Self(record.get(start..used.min(record.len())).unwrap_or_default())
    }
}

impl<'a> Iterator for Attributes<'a> {
    type Item = Attribute<'a>;

    fn next(&mut self) -> Option<Attribute<'a>> {
        let kind = u32_at(self.0, 0).filter(|&kind| kind != END)?;
        let length = u32_at(self.0, 4)? as usize;
        if length < 0x18 || length > self.0.len() {
            return None;
        }
        let (bytes, rest) = self.0.split_at(length);
        self.0 = rest;
        Some(Attribute { kind, bytes })
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// A file or folder, put together from all its records.
#[derive(Clone, Default)]
struct File {
    /// None for records that are free or belong to another file.
    sequence: Option<u16>,
    is_dir: bool,
    attributes: u32,
    reparse_tag: u32,
    modified: u32,
    names: u32,
    size: u64,
    allocated: u64,
    inside: u64,
    other: u64,
}

struct Files<'a> {
    files: Vec<File>,
    /// Where each folder's contents start in `contents`.
    starts: Vec<u32>,
    contents: Vec<Item<'a>>,
}

#[derive(Clone)]
struct Item<'a> {
    file: u32,
    name: &'a [u8],
}

impl<'a> Files<'a> {
    fn new(records: &'a [Records]) -> Self {
        let parts = || records.iter().flat_map(|from| from.parts.iter().map(move |p| (from, p)));
        let count = parts().map(|(_, part)| part.record + 1).max().unwrap_or(0);
        let mut files = vec![File::default(); count as usize];
        for (_, part) in parts().filter(|(_, part)| part.record == part.file) {
            let file = &mut files[part.file as usize];
            file.sequence = Some(part.sequence);
            file.is_dir = part.is_dir;
        }
        // Further records can be left over from a file that is gone.
        let belongs = |files: &[File], part: &Part| {
            files.get(part.file as usize).is_some_and(|file| file.sequence == Some(part.sequence))
        };
        let mut starts = vec![0; count as usize + 1];
        let mut all = Vec::new();
        for (from, part) in parts() {
            if !belongs(&files, part) {
                continue;
            }
            for name in &from.names[part.names.start as usize..part.names.end as usize] {
                let is_there = files.get(name.folder as usize).is_some_and(|folder| {
                    folder.is_dir && folder.sequence == Some(name.folder_sequence)
                });
                let file = &mut files[part.file as usize];
                // A folder has only one, or going through them could go in
                // circles.
                if is_there && (file.names == 0 || !file.is_dir) {
                    file.names += 1;
                    starts[name.folder as usize + 1] += 1;
                    let text = &from.text[name.text.start as usize..name.text.end as usize];
                    all.push((name.folder, Item { file: part.file, name: text }));
                }
            }
            let file = &mut files[part.file as usize];
            file.attributes |= part.attributes;
            file.reparse_tag |= part.reparse_tag;
            file.modified = file.modified.max(part.modified);
            file.size += part.size;
            file.allocated += part.allocated;
            file.inside += part.inside;
            file.other += part.other;
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut contents = vec![Item { file: 0, name: &[] }; all.len()];
        let mut next = starts.clone();
        for (folder, item) in all {
            let at = &mut next[folder as usize];
            contents[*at as usize] = item;
            *at += 1;
        }
        Self { files, starts, contents }
    }

    fn inside(&self, folder: u32) -> &[Item<'a>] {
        let at = folder as usize;
        &self.contents[self.starts[at] as usize..self.starts[at + 1] as usize]
    }

    /// Everything that NTFS stores in files which no folder lists.
    fn own_space(&self) -> u64 {
        let mut own = 0;
        let mut pending: Vec<u32> =
            (0..FIRST_USER_RECORD).filter(|&id| id != TOP && id != BAD_CLUSTERS).collect();
        while let Some(id) = pending.pop() {
            let Some(file) = self.files.get(id as usize).filter(|file| file.sequence.is_some())
            else {
                continue;
            };
            own += file.allocated + file.other;
            if id == EXTEND || id >= FIRST_USER_RECORD {
                pending.extend(self.inside(id).iter().map(|item| item.file));
            }
        }
        own
    }
}

/// Puts everything that was read into a tree. `None` if there is no top folder.
pub(super) fn into_tree(root: PathBuf, records: &[Records]) -> Option<(Tree, FileTable)> {
    let files = Files::new(records);
    files.files.get(TOP as usize).filter(|top| top.is_dir)?;

    let mut tree = Tree::new(root);
    let mut links = Vec::new();
    let mut lists = files.files[TOP as usize].other;
    let mut inside = 0;
    let mut restore_points = 0;
    // Files with several names.
    let mut seen = HashSet::new();
    let mut pending: Vec<(u32, NodeId)> = vec![(TOP, ROOT)];
    let mut entered = Vec::new();
    while let Some((folder, node)) = pending.pop() {
        let has_restore_files = folder != TOP
            && tree.node(node).parent == ROOT
            && tree.name(node) == OsStr::new(RESTORE_FOLDER);
        let mut listing = Listing::default();
        entered.clear();
        for item in files.inside(folder) {
            if item.file < FIRST_USER_RECORD {
                continue;
            }
            let file = &files.files[item.file as usize];
            let is_new = file.names < 2 || seen.insert(item.file);
            if has_restore_files && item.name.windows(RESTORE_FILE.len()).any(|w| w == RESTORE_FILE)
            {
                restore_points += if is_new { file.allocated } else { 0 };
                continue;
            }
            if is_new {
                lists += file.other;
                inside += file.inside;
            }
            let mut flags = flags(
                file.attributes | if file.is_dir { FILE_ATTRIBUTE_DIRECTORY } else { 0 },
                file.reparse_tag,
            );
            let entry = if file.is_dir {
                lists += file.allocated;
                if !flags.contains(Flags::LINK) {
                    entered.push((item.file, listing.entries.len() as u32));
                }
                Entry {
                    size: 0,
                    allocated: 0,
                    modified: file.modified,
                    name_len: 0,
                    file_id: 0,
                    flags,
                }
            } else {
                if is_cloud_file(file) && file.allocated == 0 && file.size > 0 {
                    flags.insert(Flags::ONLINE_ONLY);
                }
                let file_id = if file.names > 1 { item.file.into() } else { 0 };
                Entry {
                    size: file.size,
                    allocated: file.allocated,
                    modified: file.modified,
                    name_len: 0,
                    file_id,
                    flags,
                }
            };
            // SAFETY: names come from `push_name`, one whole name at a time.
            listing.push(unsafe { OsStr::from_encoded_bytes_unchecked(item.name) }, entry);
        }
        let first = tree.append(node, &listing);
        pending.extend(entered.iter().map(|&(file, i)| (file, first + i)));
        let linked = (first..).zip(&listing.entries).filter(|(_, entry)| entry.file_id != 0);
        links.extend(linked.map(|(id, entry)| (entry.file_id, id)));
    }
    links.sort_unstable();
    tree.count_links_once(&links);
    tree.add_up();
    let index = (files.own_space() + lists).saturating_sub(inside);
    Some((tree, FileTable { index, restore_points }))
}

/// Whether its contents can be somewhere else, as with OneDrive.
fn is_cloud_file(file: &File) -> bool {
    const CLOUD: u32 = 0x9000_001A;
    /// Set to a number that says which service it is.
    const SERVICE: u32 = 0x0000_F000;
    file.reparse_tag & !SERVICE == CLOUD
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const SIZE: usize = 1024;
    const IN_USE: u16 = 1;
    const FOLDER: u16 = 3;

    fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
        bytes[at..at + value.len()].copy_from_slice(value);
    }

    /// A record as it is on the drive. `first` is the first record of the file
    /// and its sequence, if that is another one.
    fn record(sequence: u16, state: u16, first: (u32, u16), attributes: &[Vec<u8>]) -> Vec<u8> {
        let mut record = vec![0; SIZE];
        put(&mut record, 0, b"FILE");
        put(&mut record, 0x04, &0x30u16.to_le_bytes());
        put(&mut record, 0x06, &3u16.to_le_bytes());
        put(&mut record, 0x10, &sequence.to_le_bytes());
        put(&mut record, 0x14, &0x38u16.to_le_bytes());
        put(&mut record, 0x16, &state.to_le_bytes());
        put(&mut record, 0x20, &refer(first));
        let mut end = 0x38;
        for attribute in attributes {
            put(&mut record, end, attribute);
            end += attribute.len();
        }
        put(&mut record, end, &END.to_le_bytes());
        put(&mut record, 0x18, &(end as u32 + 8).to_le_bytes());
        // The last bytes of each sector change places with the check.
        put(&mut record, 0x30, &7u16.to_le_bytes());
        for sector in 1..=SIZE / SECTOR {
            let at = sector * SECTOR - 2;
            let original = [record[at], record[at + 1]];
            put(&mut record, 0x30 + 2 * sector, &original);
            put(&mut record, at, &7u16.to_le_bytes());
        }
        record
    }

    fn refer((number, sequence): (u32, u16)) -> [u8; 8] {
        (u64::from(number) | u64::from(sequence) << 48).to_le_bytes()
    }

    fn resident(kind: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let start = 0x18 + 2 * name.len();
        let mut bytes = vec![0; (start + value.len()).next_multiple_of(8)];
        let length = bytes.len() as u32;
        put(&mut bytes, 0x00, &kind.to_le_bytes());
        put(&mut bytes, 0x04, &length.to_le_bytes());
        bytes[0x09] = name.len() as u8;
        put(&mut bytes, 0x10, &(value.len() as u32).to_le_bytes());
        put(&mut bytes, 0x14, &(start as u16).to_le_bytes());
        put(&mut bytes, start, value);
        bytes
    }

    /// `total` is what a compressed or sparse value really takes.
    fn outside(kind: u32, name: &str, size: u64, allocated: u64, total: Option<u64>) -> Vec<u8> {
        let mut bytes = vec![0; 0x50 + 2 * name.len().next_multiple_of(4)];
        let length = bytes.len() as u32;
        put(&mut bytes, 0x00, &kind.to_le_bytes());
        put(&mut bytes, 0x04, &length.to_le_bytes());
        bytes[0x08] = 1;
        bytes[0x09] = name.len() as u8;
        put(&mut bytes, 0x20, &0x40u16.to_le_bytes());
        put(&mut bytes, 0x28, &allocated.to_le_bytes());
        put(&mut bytes, 0x30, &size.to_le_bytes());
        if let Some(total) = total {
            put(&mut bytes, 0x0C, &0x8000u16.to_le_bytes());
            put(&mut bytes, 0x20, &0x48u16.to_le_bytes());
            put(&mut bytes, 0x40, &total.to_le_bytes());
        }
        bytes
    }

    fn information(attributes: u32) -> Vec<u8> {
        let mut value = vec![0; 0x48];
        put(&mut value, 0x08, &133_801_632_000_000_000u64.to_le_bytes());
        put(&mut value, 0x20, &attributes.to_le_bytes());
        resident(STANDARD_INFORMATION, "", &value)
    }

    fn named(folder: (u32, u16), kind: u8, name: &str) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut value = vec![0; 0x42 + 2 * units.len()];
        put(&mut value, 0, &refer(folder));
        value[0x40] = units.len() as u8;
        value[0x41] = kind;
        for (i, unit) in units.iter().enumerate() {
            put(&mut value, 0x42 + 2 * i, &unit.to_le_bytes());
        }
        resident(FILE_NAME, "", &value)
    }

    /// Reads the records in two parts, and the rest of a small drive.
    fn read(records: Vec<(u32, Vec<u8>)>) -> Vec<Records> {
        let top = record(5, FOLDER, (0, 0), &[named((5, 5), 3, ".")]);
        let mut all = vec![(5, top)];
        all.extend(records);
        let half = all.len() / 2;
        let (first, second) = all.split_at_mut(half);
        [first, second]
            .into_iter()
            .map(|part| {
                let mut records = Records::default();
                for (number, record) in part {
                    records.read_raw(*number, record);
                }
                records
            })
            .collect()
    }

    fn tree(records: Vec<(u32, Vec<u8>)>) -> (Tree, FileTable) {
        into_tree(PathBuf::from(r"X:\"), &read(records)).expect("no top folder")
    }

    fn node<'a>(tree: &'a Tree, path: &str) -> &'a crate::Node {
        let id = tree.find(&Path::new(r"X:\").join(path));
        tree.node(id.unwrap_or_else(|| panic!("{path} not found")))
    }

    const TOP_FOLDER: (u32, u16) = (TOP, 5);

    #[test]
    fn files_are_put_where_they_belong() {
        let (tree, table) = tree(vec![
            (
                40,
                record(
                    2,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x20),
                        named((41, 9), 1, "a longer name.txt"),
                        named((41, 9), DOS_NAME, "ALONGE~1.TXT"),
                        resident(DATA, "", b"hello"),
                    ],
                ),
            ),
            (
                41,
                record(
                    9,
                    FOLDER,
                    (0, 0),
                    &[
                        information(0),
                        named(TOP_FOLDER, 3, "folder"),
                        outside(0xA0, "$I30", 8192, 8192, None),
                    ],
                ),
            ),
            (
                42,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x20),
                        named(TOP_FOLDER, 3, "صور 📷.jpg"),
                        outside(DATA, "", 10_000, 12_288, None),
                        outside(DATA, "note", 100, 4096, None),
                    ],
                ),
            ),
            // Deleted.
            (43, record(1, 0, (0, 0), &[named(TOP_FOLDER, 3, "gone")])),
            // In a folder whose record is used for something else now.
            (44, record(1, IN_USE, (0, 0), &[named((41, 8), 3, "lost")])),
        ]);
        let text = node(&tree, r"folder\a longer name.txt");
        assert_eq!((text.size, text.allocated, text.modified), (5, 8, 1_735_689_600));
        let photo = node(&tree, "صور 📷.jpg");
        assert_eq!((photo.size, photo.allocated), (10_000, 16_384));
        assert_eq!(tree.len(), 4);
        assert_eq!((tree.node(ROOT).files, tree.node(ROOT).allocated), (2, 16_392));
        // The folder's list, but not the text that is in the file table.
        assert_eq!(table, FileTable { index: 8184, restore_points: 0 });
    }

    #[test]
    fn compressed_and_sparse_files_take_what_they_really_take() {
        let (tree, _) = tree(vec![
            (
                40,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x200),
                        named(TOP_FOLDER, 3, "sparse"),
                        outside(DATA, "", 1 << 30, 1 << 30, Some(65_536)),
                    ],
                ),
            ),
            // The way Windows compresses programs.
            (
                41,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x600),
                        named(TOP_FOLDER, 3, "program.exe"),
                        outside(DATA, "", 1 << 20, 1 << 20, Some(0)),
                        outside(DATA, "WofCompressedData", 400_000, 401_408, None),
                        resident(REPARSE_POINT, "", &0x8000_0017u32.to_le_bytes()),
                    ],
                ),
            ),
        ]);
        assert_eq!(
            (node(&tree, "sparse").size, node(&tree, "sparse").allocated),
            (1 << 30, 65_536)
        );
        let program = node(&tree, "program.exe");
        assert_eq!((program.size, program.allocated), (1 << 20, 401_408));
        assert_eq!(program.flags, Flags::default());
    }

    #[test]
    fn several_names_and_records_make_one_file() {
        let further = |number, sequence, attributes: &[Vec<u8>]| {
            (number, record(1, IN_USE, (40, sequence), attributes))
        };
        let records = || {
            vec![
                further(39, 3, &[outside(DATA, "", 50_000, 53_248, None)]),
                (40, record(3, IN_USE, (0, 0), &[information(0x20), named(TOP_FOLDER, 3, "near")])),
                (41, record(1, FOLDER, (0, 0), &[named(TOP_FOLDER, 3, "folder")])),
                further(
                    42,
                    3,
                    &[named((41, 1), 0, "far"), {
                        // Where the contents go on, which says no size.
                        let mut more = outside(DATA, "", 999, 999, None);
                        more[0x10] = 13;
                        more
                    }],
                ),
                // Left over from an earlier file.
                further(43, 2, &[outside(DATA, "", 1, 4096, None)]),
            ]
        };
        let (tree, _) = tree(records());
        let (near, far) = (node(&tree, "near"), node(&tree, r"folder\far"));
        assert_eq!((near.size, near.allocated), (50_000, 53_248));
        assert_eq!((far.size, far.allocated), (50_000, 0));
        assert!(far.flags.contains(Flags::EXTRA_LINK));
        assert_eq!(tree.node(ROOT).allocated, 53_248);

        // Reading a file once more starts with forgetting all about it.
        let mut read = read(records());
        let mut forgotten: Vec<u32> =
            read.iter_mut().flat_map(|part| part.forget(|id| id == 40)).collect();
        forgotten.sort_unstable();
        assert_eq!(forgotten, [39, 40, 42, 43]);
        let (tree, _) = into_tree(PathBuf::from(r"X:\"), &read).unwrap();
        assert_eq!(tree.node(ROOT).files, 0);
    }

    #[test]
    fn links_and_cloud_files_are_recognised() {
        let tag = |tag: u32| resident(REPARSE_POINT, "", &tag.to_le_bytes());
        let (tree, _) = tree(vec![
            (
                40,
                record(
                    1,
                    FOLDER,
                    (0, 0),
                    &[information(0x400), named(TOP_FOLDER, 3, "junction"), tag(0xA000_0003)],
                ),
            ),
            (
                41,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x1600),
                        named(TOP_FOLDER, 3, "online"),
                        outside(DATA, "", 1 << 20, 1 << 20, Some(0)),
                        tag(0x9000_601A),
                    ],
                ),
            ),
            (
                42,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[
                        information(0x400),
                        named(TOP_FOLDER, 3, "synced"),
                        outside(DATA, "", 5000, 8192, None),
                        tag(0x9000_601A),
                    ],
                ),
            ),
        ]);
        assert!(node(&tree, "junction").flags.contains(Flags::LINK));
        assert!(node(&tree, "online").flags.contains(Flags::ONLINE_ONLY));
        assert_eq!(node(&tree, "synced").flags, Flags::default());
    }

    #[test]
    fn restore_points_and_system_files_are_counted_separately() {
        let restore =
            "{0a1b2c3d-0000-0000-0000-000000000000}{3808876b-c176-4e48-b7ae-04046e6cc752}";
        let (tree, table) = tree(vec![
            (
                0,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[named(TOP_FOLDER, 3, "$MFT"), { outside(DATA, "", 1 << 20, 1 << 20, None) }],
                ),
            ),
            (
                8,
                record(
                    8,
                    IN_USE,
                    (0, 0),
                    &[named(TOP_FOLDER, 3, "$BadClus"), {
                        outside(DATA, "$Bad", 1 << 40, 1 << 40, None)
                    }],
                ),
            ),
            (EXTEND, record(11, FOLDER, (0, 0), &[named(TOP_FOLDER, 3, "$Extend")])),
            (
                30,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[named((EXTEND, 11), 3, "$UsnJrnl"), {
                        outside(DATA, "$J", 1 << 30, 1 << 30, Some(32 << 20))
                    }],
                ),
            ),
            (40, record(1, FOLDER, (0, 0), &[named(TOP_FOLDER, 3, RESTORE_FOLDER)])),
            (
                41,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[named((40, 1), 3, restore), { outside(DATA, "", 5 << 30, 5 << 30, None) }],
                ),
            ),
            (
                42,
                record(
                    1,
                    IN_USE,
                    (0, 0),
                    &[named((40, 1), 3, "tracking.log"), {
                        outside(DATA, "", 20_480, 20_480, None)
                    }],
                ),
            ),
        ]);
        assert_eq!(table, FileTable { index: (1 << 20) + (32 << 20), restore_points: 5 << 30 });
        assert_eq!(tree.node(ROOT).allocated, 20_480);
        assert_eq!(tree.len(), 3);
    }

    #[test]
    fn half_written_and_senseless_records_are_left_out() {
        let file = |name| record(1, IN_USE, (0, 0), &[named(TOP_FOLDER, 3, name)]);
        let mut torn = file("torn");
        torn[SIZE - 1] ^= 1;
        let mut cut = file("cut");
        // Claims that its name is longer than the record.
        cut[0x38 + 0x10..][..4].copy_from_slice(&60_000u32.to_le_bytes());
        let read = read(vec![(40, torn), (41, cut), (42, vec![0xFF; SIZE]), (43, file("good"))]);
        assert_eq!(read.iter().flat_map(|part| part.torn.clone()).collect::<Vec<_>>(), [40]);
        let (tree, _) = into_tree(PathBuf::from(r"X:\"), &read).unwrap();
        assert_eq!(tree.len(), 2);
        assert!(into_tree(PathBuf::new(), &[]).is_none());
    }

    #[test]
    fn further_records_are_listed_once() {
        let entry = |target| {
            let mut entry = vec![0; 0x20];
            put(&mut entry, 4, &0x20u16.to_le_bytes());
            put(&mut entry, 0x10, &refer((target, 1)));
            entry
        };
        let list = [entry(44), entry(40), entry(44)].concat();
        let mut record = record(1, IN_USE, (0, 0), &[resident(ATTRIBUTE_LIST, "", &list)]);
        assert!(repair(&mut record));
        assert_eq!(further_records(&record), [40, 44]);
    }
}
