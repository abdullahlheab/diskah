use std::path::{Path, PathBuf};
use std::thread;

use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
};
use windows::core::HSTRING;

// From winbase.h. The `windows` crate keeps these in an unrelated module.
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_RAMDISK: u32 = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// For example `C:\`.
    pub path: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// Given when formatting, so another disk with the same letter has another.
    pub serial: u32,
    /// In or attached to this computer, rather than on the network.
    pub local: bool,
}

impl Drive {
    /// Whether this is the same drive, though how full it is may have changed.
    pub fn is_same(&self, other: &Drive) -> bool {
        self.path == other.path && self.serial == other.serial
    }

    pub fn used(&self) -> u64 {
        self.total - self.free
    }
}

/// Every drive with something in it. Can take seconds if one has to spin up.
pub fn list() -> Vec<Drive> {
    // SAFETY: no arguments, no preconditions.
    let present = unsafe { GetLogicalDrives() };
    // All at once, so that a sleeping drive does not hold up the next one.
    thread::scope(|scope| {
        let reading: Vec<_> = (0..26u8)
            .filter(|i| present & (1 << i) != 0)
            .map(|i| scope.spawn(move || read(&format!(r"{}:\", char::from(b'A' + i)))))
            .collect();
        reading.into_iter().filter_map(|drive| drive.join().unwrap()).collect()
    })
}

/// The drive, if `path` is the top of one.
pub fn at(path: &Path) -> Option<Drive> {
    let is_top = path.parent().is_none();
    path.to_str().filter(|_| is_top).and_then(read)
}

fn read(root: &str) -> Option<Drive> {
    let path = HSTRING::from(root);
    let mut label = [0u16; 261];
    let (mut total, mut free, mut serial) = (0, 0, 0);
    // SAFETY: `path` is null-terminated and every output outlives its call.
    let kind = unsafe {
        let kind = GetDriveTypeW(&path);
        if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_REMOTE | DRIVE_RAMDISK) {
            return None;
        }
        GetDiskFreeSpaceExW(&path, None, Some(&mut total), Some(&mut free)).ok()?;
        // A drive without a readable label is still worth listing.
        let _ = GetVolumeInformationW(&path, Some(&mut label), Some(&mut serial), None, None, None);
        kind
    };
    let length = label.iter().position(|&c| c == 0).unwrap_or(0);
    Some(Drive {
        path: PathBuf::from(root),
        label: String::from_utf16_lossy(&label[..length]),
        total,
        free: free.min(total),
        serial,
        local: kind != DRIVE_REMOTE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_drive_is_found() {
        let system = PathBuf::from(std::env::var("SystemDrive").unwrap() + r"\");
        let drive = at(&system).unwrap();
        assert!(drive.used() > 0 && drive.used() < drive.total);
        assert!(drive.local);
        assert!(list().iter().any(|found| found.is_same(&drive)));
        assert_eq!(at(&system.join("Windows")), None);
    }
}
