//! Accounts for the space on a drive that a scan cannot see, so that the total
//! matches what Windows shows as used.

use std::collections::HashMap;
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Instant;

use diskah_core::{
    Flags, Hidden, HiddenSpace, NodeId, Progress, ROOT, Scan, ScanError, Tree, measure,
};
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, GetVolumeNameForVolumeMountPointW,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{FSCTL_GET_NTFS_VOLUME_DATA, NTFS_VOLUME_DATA_BUFFER};
use windows::core::HSTRING;

use crate::drives::Drive;

const ALL: &str = "Hidden by Windows";
const APPS: &str = "Microsoft Store apps";
const INDEX: &str = "File index";
const REST: &str = "Restore points and blocked folders";

/// What a hidden item is, in a sentence or two.
pub fn explain(tree: &Tree, id: NodeId) -> &'static str {
    let is = |name: &str| tree.ancestors(id).any(|id| tree.name(id) == name);
    if is(APPS) {
        "Windows keeps the folder of these apps closed. To remove one, uninstall it in Windows \
         Settings."
    } else if is(INDEX) {
        "The drive's own list of all its files and folders. It cannot be deleted."
    } else if is(REST) {
        "What is left of the used space. Windows does not say how much is restore points and how \
         much is in folders that only administrators may read."
    } else {
        "In use on this drive, but out of reach for normal programs."
    }
}

/// Adds the space that is in use on `drive` but missing from its scan.
///
/// Does nothing for drives where used space says little about the files that
/// can be seen, such as network drives.
pub fn add(scan: &mut Scan, drive: &Drive, progress: &Progress) -> Result<(), ScanError> {
    let started = Instant::now();
    let Some(file_table) = file_table_size(&drive.path) else { return Ok(()) };
    let apps = store_apps(&scan.tree, progress)?;
    let gap = drive.used().saturating_sub(scan.tree.node(ROOT).allocated);
    if let Some(hidden) = divide(gap, apps, file_table + scan.folder_lists) {
        scan.tree.add_hidden(&hidden);
    }
    scan.elapsed += started.elapsed();
    Ok(())
}

/// Splits up the space not seen. Files keep changing during a scan, so the
/// known parts can come out slightly larger than the gap.
pub fn divide(gap: u64, apps: Vec<(String, u64)>, index: u64) -> Option<Hidden> {
    if gap == 0 {
        return None;
    }
    let known = index + apps.iter().map(|(_, size)| size).sum::<u64>();
    let part = |name: String, size| Hidden { name, space: HiddenSpace::Bytes(size) };

    let mut parts = Vec::new();
    if !apps.is_empty() {
        let apps = apps.into_iter().map(|(name, size)| part(name, size)).collect();
        parts.push(Hidden { name: APPS.to_owned(), space: HiddenSpace::Parts(apps) });
    }
    for (name, size) in [(INDEX, index), (REST, gap.saturating_sub(known))] {
        if size > 0 {
            parts.push(part(name.to_owned(), size));
        }
    }
    Some(Hidden { name: ALL.to_owned(), space: HiddenSpace::Parts(parts) })
}

/// Size of the list of files that NTFS keeps. `None` unless `root` is the top
/// of a whole NTFS volume, which rules out network drives and drive letters
/// that only stand for a folder.
fn file_table_size(root: &Path) -> Option<u64> {
    let mut volume = [0; 64];
    // SAFETY: the path is null-terminated and the output outlives the call.
    unsafe { GetVolumeNameForVolumeMountPointW(&HSTRING::from(root), &mut volume) }.ok()?;

    let folder = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(root)
        .ok()?;
    let mut data = NTFS_VOLUME_DATA_BUFFER::default();
    let mut returned = 0;
    // SAFETY: the handle is open and `data` is writable for the given size.
    unsafe {
        DeviceIoControl(
            HANDLE(folder.as_raw_handle()),
            FSCTL_GET_NTFS_VOLUME_DATA,
            None,
            0,
            Some((&raw mut data).cast()),
            size_of_val(&data) as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    u64::try_from(data.MftValidDataLength).ok()
}

/// Name and size of each app whose files the scan could not see.
///
/// Windows does not let anyone list the folder that holds them, but does tell
/// where the current user's apps are, and those can be read one by one.
fn store_apps(tree: &Tree, progress: &Progress) -> Result<Vec<(String, u64)>, ScanError> {
    // Without the list, these apps end up in what is left.
    let mut apps = installed_apps().unwrap_or_default();
    let mut closed = HashMap::new();
    apps.retain(|(_, path)| {
        let Some(parent) = path.parent() else { return false };
        let unseen = *closed.entry(parent.to_owned()).or_insert_with(|| {
            tree.find(parent).is_some_and(|id| tree.node(id).flags.contains(Flags::UNREADABLE))
        });
        // Games can be links to folders that were scanned already.
        unseen && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
    });
    let (names, folders): (Vec<String>, Vec<PathBuf>) = apps.into_iter().unzip();
    let sizes = measure(&folders, progress)?;
    Ok(names.into_iter().zip(sizes).filter(|&(_, size)| size > 0).collect())
}

fn installed_apps() -> windows::core::Result<Vec<(String, PathBuf)>> {
    let types = PackageTypes::Main
        | PackageTypes::Framework
        | PackageTypes::Resource
        | PackageTypes::Optional;
    // An empty user id stands for the current user.
    let packages = PackageManager::new()?
        .FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), types)?;
    let mut apps = Vec::new();
    for package in packages {
        let Ok(path) = package.InstalledPath() else { continue };
        let name = package.DisplayName().unwrap_or_default().to_string();
        let name = match name.trim() {
            "" => package.Id()?.Name()?.to_string(),
            name => name.to_owned(),
        };
        apps.push((name, PathBuf::from(path.to_os_string())));
    }
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(name: &str, size: u64) -> Hidden {
        Hidden { name: name.to_owned(), space: HiddenSpace::Bytes(size) }
    }

    fn parts(hidden: Option<Hidden>) -> Vec<Hidden> {
        match hidden.unwrap().space {
            HiddenSpace::Parts(parts) => parts,
            HiddenSpace::Bytes(_) => panic!("not divided"),
        }
    }

    #[test]
    fn the_gap_is_divided_into_what_is_known_and_the_rest() {
        assert_eq!(divide(0, Vec::new(), 5), None);
        assert_eq!(parts(divide(100, Vec::new(), 30)), [bytes(INDEX, 30), bytes(REST, 70)]);

        let apps = vec![("Paint".to_owned(), 40), ("Clock".to_owned(), 5)];
        let divided = parts(divide(100, apps, 30));
        assert_eq!(
            divided[0].space,
            HiddenSpace::Parts(vec![bytes("Paint", 40), bytes("Clock", 5)])
        );
        assert_eq!(divided[1..], [bytes(INDEX, 30), bytes(REST, 25)]);
    }

    #[test]
    fn known_parts_larger_than_the_gap_leave_no_rest() {
        assert_eq!(parts(divide(20, Vec::new(), 30)), [bytes(INDEX, 30)]);
    }

    #[test]
    fn only_whole_drives_have_a_file_table() {
        let system = PathBuf::from(std::env::var("SystemDrive").unwrap() + r"\");
        assert!(file_table_size(&system).unwrap() > 1_000_000);
        assert_eq!(file_table_size(&system.join("Windows")), None);
    }

    #[test]
    fn apps_already_seen_are_not_counted_again() {
        // Build servers may have none.
        if std::env::var_os("CI").is_none() {
            assert!(!installed_apps().unwrap().is_empty());
        }
        let tree = Tree::from_files(PathBuf::from(r"C:\"), &[("Windows/SystemApps/x", 1)]);
        assert_eq!(store_apps(&tree, &Progress::default()).unwrap(), []);
    }

    #[test]
    fn every_part_is_explained_by_where_it_is() {
        let mut tree = Tree::from_files(PathBuf::from(r"C:\"), &[("a", 1)]);
        tree.add_hidden(&divide(100, vec![("Paint".to_owned(), 40)], 30).unwrap());
        let id = |name: &str| {
            tree.descendants(ROOT).find(|&id| tree.name(id) == name).expect("not in the tree")
        };
        assert_eq!(explain(&tree, id("Paint")), explain(&tree, id(APPS)));
        let texts = [ALL, APPS, INDEX, REST].map(|name| explain(&tree, id(name)));
        for (i, text) in texts.iter().enumerate() {
            assert!(!texts[i + 1..].contains(text));
        }
    }
}
