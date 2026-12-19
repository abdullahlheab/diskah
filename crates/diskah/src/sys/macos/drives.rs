use std::ffi::{CStr, OsStr};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::{fs, ptr, thread};

use libc::{c_char, c_int};

use crate::drives::Drive;
use crate::sys::unix::c_path;

/// Something that appears in a folder, and what macOS knows about it.
type Mount = libc::statfs;

/// Every drive Finder would show. Can take seconds if one has to spin up.
pub fn list() -> Vec<Drive> {
    let mounts: Vec<Mount> = mounts().into_iter().filter(is_worth_listing).collect();
    // All at once, so that a sleeping drive does not hold up the next one.
    thread::scope(|scope| {
        let reading: Vec<_> =
            mounts.into_iter().map(|mount| scope.spawn(move || read(mount))).collect();
        reading.into_iter().filter_map(|drive| drive.join().unwrap()).collect()
    })
}

/// The drive, if `path` is the top of one.
pub fn at(path: &Path) -> Option<Drive> {
    let is_it = |mount: &Mount| folder(mount) == path && is_worth_listing(mount);
    mounts().into_iter().find(is_it).and_then(read)
}

/// All folders in which something is mounted.
pub fn mounted() -> Vec<PathBuf> {
    mounts().iter().map(folder).collect()
}

fn mounts() -> Vec<Mount> {
    // SAFETY: with no buffer, this only counts.
    let count = unsafe { libc::getfsstat(ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    // A few more may appear in the meantime.
    let mut mounts: Vec<Mount> = Vec::with_capacity(usize::try_from(count).unwrap_or(0) + 8);
    let size = mounts.capacity() * size_of::<Mount>();
    // SAFETY: the buffer is as large as stated, and it returns how many entries
    // it has filled in. This does not ask the drives, so none can be slow.
    unsafe {
        let size = c_int::try_from(size).unwrap_or(0);
        let found = libc::getfsstat(mounts.as_mut_ptr(), size, libc::MNT_NOWAIT);
        mounts.set_len(usize::try_from(found).unwrap_or(0).min(mounts.capacity()));
    }
    mounts
}

fn has(mount: &Mount, flag: c_int) -> bool {
    mount.f_flags & flag as u32 != 0
}

/// Reads a text out of one of the fields.
fn text(field: &[c_char]) -> &OsStr {
    // SAFETY: the same bytes, only with another type, and zero is among them.
    let bytes = unsafe { CStr::from_ptr(field.as_ptr()) };
    OsStr::from_bytes(bytes.to_bytes())
}

fn folder(mount: &Mount) -> PathBuf {
    PathBuf::from(text(&mount.f_mntonname))
}

fn is_worth_listing(mount: &Mount) -> bool {
    if folder(mount) == Path::new("/") {
        return true;
    }
    // The other is what downloaded apps come in. External drives made for
    // Windows are read-only as well, but have another format.
    let is_disk_image = has(mount, libc::MNT_RDONLY)
        && ["apfs", "hfs"].map(OsStr::new).contains(&text(&mount.f_fstypename));
    !has(mount, libc::MNT_DONTBROWSE) && !is_disk_image
}

fn read(mount: Mount) -> Option<Drive> {
    let path = folder(&mount);
    let local = has(&mount, libc::MNT_LOCAL);
    // What is known already can be a little old. A server may never answer, so
    // for those it has to do.
    let space = if local { now(&path)? } else { mount };
    let bytes = |blocks: u64| blocks.saturating_mul(space.f_bsize.into());
    let total = bytes(space.f_blocks);
    let mut hasher = DefaultHasher::new();
    (text(&mount.f_mntfromname), total).hash(&mut hasher);
    (total > 0).then(|| Drive {
        label: label(&path),
        total,
        free: bytes(space.f_bavail).min(total),
        serial: hasher.finish(),
        local,
        path,
    })
}

fn now(path: &Path) -> Option<Mount> {
    let path = c_path(path).ok()?;
    let mut space = MaybeUninit::uninit();
    // SAFETY: the path is null-terminated, and the output is only used if it
    // was filled in.
    unsafe { (libc::statfs(path.as_ptr(), space.as_mut_ptr()) == 0).then(|| space.assume_init()) }
}

/// The name Finder shows.
fn label(path: &Path) -> String {
    let name = path.file_name().map(OsStr::to_owned).or_else(|| {
        // The system drive is in there as well, as a link.
        let volumes = fs::read_dir("/Volumes").ok()?;
        let leads_here =
            |volume: &fs::DirEntry| fs::read_link(volume.path()).is_ok_and(|to| to == path);
        volumes.flatten().find(leads_here).map(|volume| volume.file_name())
    });
    name.map_or_else(|| "System".to_owned(), |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_drive_is_found_once() {
        let drive = at(Path::new("/")).unwrap();
        assert!(!drive.label.is_empty());
        assert!(drive.used() > 0 && drive.used() < drive.total);
        assert!(drive.local);
        let list = list();
        assert!(list.iter().any(|found| found.is_same(&drive)));
        assert!(!list.iter().any(|found| found.path.starts_with("/System")), "{list:?}");
        assert_eq!(at(Path::new("/Users")), None);
    }

    #[test]
    fn hidden_parts_of_the_system_drive_count_as_mounted() {
        assert!(mounted().contains(&PathBuf::from("/System/Volumes/Data")));
    }
}
