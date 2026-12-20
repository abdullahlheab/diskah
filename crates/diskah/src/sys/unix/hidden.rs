//! Accounts for the space on a drive that a scan cannot see, so that the total
//! matches what is used.

use diskah_core::{Hidden, HiddenSpace, Progress, ROOT, Scan, ScanError};

use crate::drives::Drive;

/// Nothing here takes so long that it has to be remembered.
#[derive(Default)]
pub struct Measured;

/// Adds the space that is in use on `drive` but missing from its scan.
///
/// Does nothing for network drives, where it can be other people's files.
pub fn add(
    scan: &mut Scan,
    drive: &Drive,
    _: &Measured,
    _: &Progress,
) -> Result<Measured, ScanError> {
    let gap = drive.used().saturating_sub(scan.tree.node(ROOT).allocated);
    if drive.local && gap > 0 {
        let name = "Not visible".to_owned();
        scan.tree.add_hidden(&Hidden { name, space: HiddenSpace::Bytes(gap) });
    }
    Ok(Measured)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use diskah_core::scan;

    use super::*;

    fn scan_as_drive(used: u64, local: bool) -> Scan {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("file"), vec![1; 100_000]).unwrap();
        let progress = Progress::default();
        let mut scan = scan(dir.path(), &progress).unwrap();
        let path = PathBuf::from("/");
        let drive = Drive { path, label: String::new(), total: used, free: 0, serial: 0, local };
        add(&mut scan, &drive, &Measured, &progress).unwrap();
        scan
    }

    #[test]
    fn what_is_missing_is_added_to_local_drives() {
        let total = |scan: &Scan| scan.tree.node(ROOT).allocated;
        assert_eq!(total(&scan_as_drive(5_000_000, true)), 5_000_000);
        assert!(total(&scan_as_drive(5_000_000, false)) < 1_000_000);
        // Files shrink and disappear during a scan.
        assert!(total(&scan_as_drive(1000, true)) >= 100_000);
    }

    /// The total always matches, so this is about how much of it is files. Run
    /// it as a user who may read everything.
    #[test]
    #[ignore = "scans the whole drive"]
    fn nearly_everything_used_on_the_system_drive_is_seen() {
        let drive = crate::drives::at(Path::new("/")).unwrap();
        let progress = Progress::default();
        let scan = scan(Path::new("/"), &progress).unwrap();
        let (seen, used) = (scan.tree.node(ROOT).allocated, drive.used());
        println!("{seen} of {used} bytes in {} files, {:?}", progress.files(), scan.elapsed);
        println!("{} folders could not be read", scan.unreadable.len());
        for &id in scan.unreadable.iter().take(20) {
            println!("  {}", scan.tree.path(id).display());
        }
        let share = seen as f64 / used as f64;
        assert!((0.85..1.03).contains(&share), "{share}");
    }
}
