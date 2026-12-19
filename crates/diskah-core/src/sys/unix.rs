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

#[cfg(target_os = "linux")]
pub(crate) use linux::Volume;
#[cfg(target_os = "macos")]
pub(crate) use macos::Volume;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::mounts::{Mount, mounts};

    /// The drive being scanned. Others mounted below it are not entered.
    ///
    /// On Btrfs, one drive is often mounted in parts, such as `/` and `/home`.
    /// Those belong together, as they share their space.
    pub(crate) struct Volume {
        /// Where something is mounted, and whether it is part of this drive.
        mounts: HashMap<PathBuf, bool>,
    }

    impl Volume {
        pub fn of(folder: &Folder) -> Self {
            let mut mounts = mounts();
            // Where a part is mounted twice, the shortest path counts.
            mounts.sort_by_key(|mount| mount.path.components().count());
            let here = mounts.iter().rfind(|mount| folder.0.starts_with(&mount.path)).cloned();
            let is_part = |mount: &Mount| {
                let here = here.as_ref().filter(|here| here.kind == "btrfs");
                here.is_some_and(|here| mount.kind == here.kind && mount.source == here.source)
            };
            let device = |path: &Path| fs::metadata(path).ok().map(|meta| meta.dev());
            let mut seen = HashSet::from([device(&folder.0)]);
            let mounts = mounts
                .iter()
                .map(|mount| {
                    (mount.path.clone(), is_part(mount) && seen.insert(device(&mount.path)))
                })
                .collect();
            Self { mounts }
        }

        /// Whether to enter the folder at `path`, which is on `device`, coming
        /// from one on `parent`.
        pub fn reaches(&self, path: &Path, device: u64, parent: u64) -> bool {
            // A part of a Btrfs drive that is not mounted is mostly a snapshot,
            // which would count everything once more.
            self.mounts.get(path).copied().unwrap_or(device == parent)
        }
    }

    pub(super) fn is_online_only(_: &fs::Metadata) -> bool {
        false
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::os::macos::fs::MetadataExt as _;

    use super::*;

    /// The drive being scanned. Others mounted below it are not entered.
    ///
    /// The system drive is really two, with folders of the first, such as
    /// `/Users`, leading into the second.
    pub(crate) struct Volume {
        /// The devices of those two.
        system: Option<(u64, u64)>,
    }

    /// Where the second can be seen as a whole, which would count it twice.
    const DATA: &str = "/System/Volumes/Data";
    /// Further ones that share their space: memory swapped out, and what is
    /// needed to start up.
    const PARTS: [&str; 2] = ["/System/Volumes/VM", "/System/Volumes/Preboot"];

    impl Volume {
        pub fn of(_: &Folder) -> Self {
            let device = |path: &str| fs::metadata(path).ok().map(|meta| meta.dev());
            Self { system: device("/").zip(device(DATA)) }
        }

        /// Whether to enter the folder at `path`, which is on `device`, coming
        /// from one on `parent`.
        pub fn reaches(&self, path: &Path, device: u64, parent: u64) -> bool {
            // macOS can give both the same number, so this comes first.
            path != Path::new(DATA)
                && (device == parent
                    || self.system == Some((parent, device))
                    || PARTS.iter().any(|part| path == Path::new(part)))
        }
    }

    /// Kept in iCloud or the like, and downloaded when opened.
    pub(super) fn is_online_only(meta: &fs::Metadata) -> bool {
        const SF_DATALESS: u32 = 0x4000_0000;
        meta.st_flags() & SF_DATALESS != 0
    }
}

pub(crate) fn list(folder: &Folder, volume: &Volume, out: &mut Listing) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    use linux::is_online_only;
    #[cfg(target_os = "macos")]
    use macos::is_online_only;

    let device = fs::metadata(&folder.0)?.dev();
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
        let elsewhere = is_dir && !volume.reaches(&folder.0.join(&name), meta.dev(), device);
        if elsewhere || meta.is_symlink() {
            flags.insert(Flags::LINK);
        }
        if is_online_only(&meta) {
            flags.insert(Flags::ONLINE_ONLY);
        }
        let entry = Entry {
            name_len: 0,
            size: if is_dir { 0 } else { meta.len() },
            allocated: if is_dir { 0 } else { meta.blocks() * 512 },
            modified: meta.mtime().clamp(0, i64::from(u32::MAX)) as u32,
            file_id: if !is_dir && meta.nlink() > 1 { file_id(&meta) } else { 0 },
            flags,
        };
        out.push(&name, entry);
    }
    first_error.map_or(Ok(()), Err)
}

/// Different for every file, though parts of a drive can number theirs alike.
fn file_id(meta: &fs::Metadata) -> u64 {
    const SPREAD: u64 = 0x9e37_79b9_7f4a_7c15;
    (meta.ino() ^ meta.dev().wrapping_mul(SPREAD)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names in `folder` as part of scanning the system drive, and whether each
    /// would be entered.
    fn entered(folder: &str) -> impl Fn(&str) -> bool {
        let mut listing = Listing::default();
        let volume = Volume::of(&Folder::root(Path::new("/")));
        let _ = list(&Folder::root(Path::new(folder)), &volume, &mut listing);
        move |name| {
            let (_, entry) = listing
                .iter()
                .find(|(found, _)| *found == name)
                .unwrap_or_else(|| panic!("{name} is not there"));
            entry.flags.contains(Flags::DIR) && !entry.flags.contains(Flags::LINK)
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn what_is_mounted_on_the_system_drive_is_not_entered() {
        let root = entered("/");
        assert!(root("etc") && root("usr"));
        assert!(!root("proc") && !root("sys") && !root("dev"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn both_halves_of_the_system_drive_are_entered_once() {
        let root = entered("/");
        assert!(root("System") && root("Users") && root("Applications") && root("private"));
        assert!(!root("dev"));
        let volumes = entered("/System/Volumes");
        assert!(volumes("VM") && volumes("Preboot"));
        assert!(!volumes("Data"));
    }
}
