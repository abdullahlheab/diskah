use std::collections::HashSet;
use std::fs;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use diskah_core::mounts::{Mount, mounts};

use crate::drives::Drive;
use crate::sys::unix::c_path;

/// How long a drive may take to answer. A server that is gone never does.
const PATIENCE: Duration = Duration::from_secs(5);

/// Every drive that can hold the user's files. Takes a few seconds if one does
/// not answer.
pub fn list() -> Vec<Drive> {
    read(candidates(mounts()))
}

/// The drive, if `path` is the top of one.
pub fn at(path: &Path) -> Option<Drive> {
    let drive = candidates(mounts()).into_iter().find(|mount| mount.path == path)?;
    read(vec![drive]).pop()
}

/// The ones worth listing, each only once.
fn candidates(mut mounts: Vec<Mount>) -> Vec<Mount> {
    // Where one is mounted several times, the shortest path shows most of it.
    mounts.sort_by_key(|mount| mount.path.components().count());
    let mut seen = HashSet::new();
    mounts.retain(|mount| is_worth_listing(mount) && seen.insert(mount.source.clone()));
    mounts.sort_by(|a, b| a.path.cmp(&b.path));
    mounts
}

fn is_worth_listing(mount: &Mount) -> bool {
    // Parts of the system, and what other programs manage.
    const PLACES: [&str; 14] = [
        "/boot",
        "/dev",
        "/efi",
        "/etc",
        "/nix",
        "/ostree",
        "/proc",
        "/run",
        "/snap",
        "/sys",
        "/sysroot",
        "/usr",
        "/var/lib",
        "/var/snap",
    ];
    if mount.path == Path::new("/") {
        return true;
    }
    let within = |place: &&str| mount.path.starts_with(place);
    if PLACES.iter().any(within) && !within(&"/run/media") {
        return false;
    }
    match mount.kind.as_str() {
        // Apps and discs, which are always full.
        "squashfs" | "erofs" | "iso9660" => false,
        "zfs" | "virtiofs" | "fuse.mergerfs" => true,
        kind => mount.source.starts_with("/dev/") || is_network(kind),
    }
}

fn is_network(kind: &str) -> bool {
    const KINDS: [&str; 12] = [
        "9p",
        "afs",
        "ceph",
        "cifs",
        "davfs",
        "fuse.davfs",
        "fuse.rclone",
        "fuse.sshfs",
        "glusterfs",
        "nfs",
        "nfs4",
        "smb3",
    ];
    KINDS.contains(&kind) || kind.starts_with("fuse.gluster") || kind.starts_with("fuse.s3")
}

/// Looks at all of them at once, and leaves out those that do not answer.
fn read(mounts: Vec<Mount>) -> Vec<Drive> {
    let labels = labels();
    let (sender, receiver) = channel();
    let count = mounts.len();
    for (i, mount) in mounts.into_iter().enumerate() {
        let sender = sender.clone();
        let label = label(&mount, &labels);
        thread::spawn(move || sender.send((i, read_one(mount, label))));
    }
    let started = Instant::now();
    let mut drives: Vec<(usize, Drive)> = (0..count)
        .map_while(|_| receiver.recv_timeout(PATIENCE.saturating_sub(started.elapsed())).ok())
        .filter_map(|(i, drive)| Some((i, drive?)))
        .collect();
    drives.sort_by_key(|&(i, _)| i);
    drives.into_iter().map(|(_, drive)| drive).collect()
}

fn read_one(mount: Mount, label: String) -> Option<Drive> {
    // A single file can be mounted as well.
    if !mount.path.is_dir() {
        return None;
    }
    let path = c_path(&mount.path).ok()?;
    let mut space = MaybeUninit::uninit();
    // SAFETY: the path is null-terminated, and the output is only used if it
    // was filled in.
    let space: libc::statvfs = unsafe {
        if libc::statvfs(path.as_ptr(), space.as_mut_ptr()) != 0 {
            return None;
        }
        space.assume_init()
    };
    let bytes = |blocks: u64| blocks.saturating_mul(space.f_frsize as u64);
    // Some space can be set aside for the system. That is neither used nor free
    // to use, so it is left out, like everywhere else on Linux.
    let free = bytes(space.f_bavail as u64);
    let used = bytes((space.f_blocks as u64).saturating_sub(space.f_bfree as u64));
    let is_drive = used + free > 0;
    is_drive.then(|| Drive {
        label,
        total: used + free,
        free,
        serial: space.f_fsid as u64,
        local: !is_network(&mount.kind),
        path: mount.path,
    })
}

fn label(mount: &Mount, labels: &[(PathBuf, String)]) -> String {
    if mount.path == Path::new("/") {
        return "System".to_owned();
    }
    let device = fs::canonicalize(&mount.source).ok();
    let given = labels.iter().find(|(of, _)| Some(of) == device.as_ref());
    match given {
        Some((_, label)) => label.clone(),
        None => mount.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
    }
}

/// The names people gave their drives, by device.
fn labels() -> Vec<(PathBuf, String)> {
    let Ok(links) = fs::read_dir("/dev/disk/by-label") else { return Vec::new() };
    let links = links.flatten().filter_map(|link| {
        Some((fs::canonicalize(link.path()).ok()?, unescape(link.file_name().to_str()?)))
    });
    links.collect()
}

/// Spaces and the like are written as `\x` and two hexadecimal digits.
fn unescape(name: &str) -> String {
    let mut plain = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code =
            after.strip_prefix(b"x").and_then(|code| code.get(..2)).filter(|_| byte == b'\\');
        let code = code.and_then(|code| u8::from_str_radix(str::from_utf8(code).ok()?, 16).ok());
        plain.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    String::from_utf8_lossy(&plain).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(source: &str, path: &str, kind: &str) -> Mount {
        Mount { source: source.to_owned(), path: PathBuf::from(path), kind: kind.to_owned() }
    }

    fn listed(mounts: &[(&str, &str, &str)]) -> Vec<String> {
        let mounts = mounts.iter().map(|&(source, path, kind)| mount(source, path, kind)).collect();
        let found = candidates(mounts);
        found.iter().map(|mount| mount.path.to_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn drives_are_told_from_everything_else_that_is_mounted() {
        let found = listed(&[
            ("/dev/sda2", "/", "ext4"),
            ("/dev/sda1", "/boot/efi", "vfat"),
            ("proc", "/proc", "proc"),
            ("tmpfs", "/run", "tmpfs"),
            ("tmpfs", "/tmp", "tmpfs"),
            ("/dev/loop3", "/snap/core/1", "squashfs"),
            ("/dev/sdb1", "/run/media/me/Photos", "exfat"),
            ("/dev/sdc1", "/mnt/windows", "fuseblk"),
            ("server:/data", "/mnt/server", "nfs4"),
            ("portal", "/run/user/1000/doc", "fuse.portal"),
            ("diskah.AppImage", "/tmp/.mount_diskahAbCdEf", "fuse.diskah.AppImage"),
        ]);
        assert_eq!(found, ["/", "/mnt/server", "/mnt/windows", "/run/media/me/Photos"]);
    }

    #[test]
    fn a_drive_mounted_in_several_places_is_listed_once() {
        let found = listed(&[
            ("/dev/sda2", "/home", "btrfs"),
            ("/dev/sda2", "/", "btrfs"),
            ("/dev/sda2", "/var/log", "btrfs"),
            ("/dev/sdb1", "/data/deep/inside", "ext4"),
            ("/dev/sdb1", "/data", "ext4"),
        ]);
        assert_eq!(found, ["/", "/data"]);
    }

    #[test]
    fn the_system_drive_is_listed_even_if_it_is_unusual() {
        assert_eq!(listed(&[("overlay", "/", "overlay")]), ["/"]);
    }

    #[test]
    fn labels_can_contain_spaces() {
        assert_eq!(unescape(r"My\x20disk"), "My disk");
        assert_eq!(unescape(r"a\xzz\"), r"a\xzz\");
    }

    #[test]
    fn the_system_drive_is_found() {
        let drive = at(Path::new("/")).unwrap();
        assert_eq!(drive.label, "System");
        assert!(drive.used() > 0 && drive.used() < drive.total);
        assert!(drive.local);
        assert!(list().iter().any(|found| found.is_same(&drive)));
        assert_eq!(at(Path::new("/etc")), None);
    }
}
