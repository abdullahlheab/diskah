use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::tree::{Entry, Flags, Listing};

pub(crate) fn absolute(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

pub(crate) struct Folder(PathBuf);

impl Folder {
    pub fn root(path: &Path) -> Self {
        Self(path.to_owned())
    }

    pub fn join(&self, name: &OsStr) -> Self {
        Self(self.0.join(name))
    }

    pub fn display_into(&self, out: &mut PathBuf) {
        out.clone_from(&self.0);
    }
}

/// The filesystem being scanned. Others mounted below it are not entered.
pub(crate) struct Volume {
    device: Option<u64>,
}

impl Volume {
    pub fn of(folder: &Folder) -> Self {
        Self { device: fs::metadata(&folder.0).ok().map(|meta| meta.dev()) }
    }
}

pub(crate) fn list(folder: &Folder, volume: &Volume, out: &mut Listing) -> io::Result<()> {
    let mut first_error = None;
    for entry in fs::read_dir(&folder.0)? {
        let read = entry.and_then(|entry| Ok((entry.file_name(), entry.metadata()?)));
        let (name, meta) = match read {
            Ok(read) => read,
            // Deleted between being listed and being looked at.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                first_error.get_or_insert(error);
                continue;
            }
        };
        let is_dir = meta.is_dir();
        let mut flags = Flags::default();
        if is_dir {
            flags.insert(Flags::DIR);
        }
        let elsewhere = is_dir && volume.device.is_some_and(|device| device != meta.dev());
        if elsewhere || meta.is_symlink() {
            flags.insert(Flags::LINK);
        }
        let entry = Entry {
            name_len: 0,
            size: if is_dir { 0 } else { meta.len() },
            allocated: if is_dir { 0 } else { meta.blocks() * 512 },
            modified: meta.mtime().clamp(0, i64::from(u32::MAX)) as u32,
            file_id: if !is_dir && meta.nlink() > 1 { meta.ino() } else { 0 },
            flags,
        };
        out.push(&name, entry);
    }
    first_error.map_or(Ok(()), Err)
}
