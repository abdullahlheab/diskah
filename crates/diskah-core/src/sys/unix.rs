use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::scan::{FileTable, Progress};
use crate::tree::{Entry, Flags, Listing, Tree};

pub(crate) fn absolute(path: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(path)
}

/// Only Windows has one that can be read.
pub(crate) fn read_file_table(_: &Path, _: &Progress) -> Option<(Tree, FileTable)> {
    None
}

/// Neither macOS nor Linux keeps a list of changes that any program can read.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Moment {}

pub(crate) fn now(_: &Folder) -> Option<Moment> {
    None
}

pub(crate) fn changes_since(_: &Folder, then: Moment) -> Option<HashSet<u64>> {
    match then {}
}

/// Sizes are always right here.
pub(crate) fn correct(_: &Folder, _: &Volume, _: &mut Listing) {}

/// Nobody needs to ask for the same reason.
pub(crate) fn file_size(_: &Folder) -> Option<(u64, u64)> {
    None
}

/// Opens a file to read it. None if that would download it first, or if it has
/// other names as well, so that deleting one of them frees nothing.
pub(crate) fn open_stored(path: &Path) -> io::Result<Option<fs::File>> {
    #[cfg(target_os = "linux")]
    use linux::is_online_only;
    #[cfg(target_os = "macos")]
    use macos::is_online_only;

    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.nlink() > 1 || is_online_only(&meta) {
        return Ok(None);
    }
    fs::File::open(path).map(Some)
}

/// Where the system and programs keep their files.
pub(crate) fn program_folders() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    const FOLDERS: (&[&str], &[&str]) = (
        &[
            "/bin", "/boot", "/efi", "/etc", "/gnu", "/lib", "/lib32", "/lib64", "/nix", "/opt",
            "/ostree", "/root", "/run", "/sbin", "/snap", "/sysroot", "/usr", "/var",
        ],
        &["snap"],
    );
    #[cfg(target_os = "macos")]
    const FOLDERS: (&[&str], &[&str]) = (
        &[
            "/Applications",
            "/bin",
            "/cores",
            "/Library",
            "/opt",
            "/private",
            "/sbin",
            "/System",
            "/usr",
        ],
        &["Applications", "Library"],
    );
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let at_home = home.iter().flat_map(|home| FOLDERS.1.iter().map(|name| home.join(name)));
    FOLDERS.0.iter().map(PathBuf::from).chain(at_home).collect()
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

    /// Some file systems have these, but finding out takes too long.
    pub(super) fn clone_id(_: &Path, _: &OsStr, _: &fs::Metadata) -> Option<u64> {
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::mem;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::ffi::OsStrExt;

    use libc::{c_void, dev_t};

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

    /// The same for all copies of a file that share their space, which is how
    /// macOS copies files on the same drive.
    ///
    /// Small files are left out, since asking takes time and they matter little.
    pub(super) fn clone_id(folder: &Path, name: &OsStr, meta: &fs::Metadata) -> Option<u64> {
        const SMALL: u64 = 64 << 10;
        /// What the system fills in.
        #[repr(C)]
        struct Reply {
            length: u32,
            /// Unlike the usual number, different for both halves of the drive.
            device: dev_t,
            id: u64,
        }

        if meta.blocks() * 512 < SMALL {
            return None;
        }
        let mut path = folder.join(name).as_os_str().as_bytes().to_vec();
        path.push(0);
        let mut wanted = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: 0,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: libc::ATTR_CMNEXT_REALDEVID | libc::ATTR_CMNEXT_CLONEID,
        };
        let mut reply = Reply { length: 0, device: 0, id: 0 };
        // SAFETY: the path is null-terminated, and the system writes no more
        // than the size given.
        let status = unsafe {
            libc::getattrlist(
                path.as_ptr().cast(),
                (&raw mut wanted).cast::<c_void>(),
                (&raw mut reply).cast::<c_void>(),
                mem::size_of::<Reply>(),
                libc::FSOPT_NOFOLLOW | libc::FSOPT_ATTR_CMN_EXTENDED,
            )
        };
        // Drives in other formats have no such thing.
        let complete = status == 0 && reply.length as usize == mem::size_of::<Reply>();
        (complete && reply.id != 0).then(|| super::spread(reply.id, reply.device as u64))
    }
}

pub(crate) fn list(folder: &Folder, volume: &Volume, out: &mut Listing) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    use linux::{clone_id, is_online_only};
    #[cfg(target_os = "macos")]
    use macos::{clone_id, is_online_only};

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
        let mut file_id = 0;
        if meta.is_file() {
            if let Some(id) = clone_id(&folder.0, &name, &meta) {
                file_id = id;
            } else if meta.nlink() > 1 {
                file_id = spread(meta.ino(), meta.dev());
            }
        }
        let entry = Entry {
            name_len: 0,
            size: if is_dir { 0 } else { meta.len() },
            allocated: if is_dir { 0 } else { meta.blocks() * 512 },
            modified: meta.mtime().clamp(0, i64::from(u32::MAX)) as u32,
            file_id,
            flags,
        };
        out.push(&name, entry);
    }
    first_error.map_or(Ok(()), Err)
}

/// Different for every file, though parts of a drive can number theirs alike.
fn spread(id: u64, device: u64) -> u64 {
    const SPREAD: u64 = 0x9e37_79b9_7f4a_7c15;
    (id ^ device.wrapping_mul(SPREAD)).max(1)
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
