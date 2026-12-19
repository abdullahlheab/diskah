//! Scans real temporary folders, to check what only the filesystem can tell.

use std::fs;
use std::path::Path;

use diskah_core::{Flags, NodeId, Progress, ROOT, Scan, ScanError, Tree, measure, scan};

fn scan_ok(path: &Path) -> Scan {
    scan(path, &Progress::default()).expect("scan failed")
}

fn find(tree: &Tree, path: &str) -> NodeId {
    path.split('/').fold(ROOT, |folder, name| {
        tree.children(folder)
            .find(|&id| tree.name(id) == name)
            .unwrap_or_else(|| panic!("{path} not found"))
    })
}

#[test]
fn sizes_and_names_match_what_was_written() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("a/b")).unwrap();
    fs::write(dir.path().join("top.bin"), vec![1; 100_000]).unwrap();
    fs::write(dir.path().join("a/صور 📷.jpg"), vec![1; 50_000]).unwrap();
    fs::write(dir.path().join("a/b/empty"), []).unwrap();

    let progress = Progress::default();
    let Scan { tree, unreadable, .. } = scan(dir.path(), &progress).unwrap();
    assert!(unreadable.is_empty());
    assert_eq!(tree.node(ROOT).size, 150_000);
    assert!(tree.node(ROOT).allocated >= 150_000);
    assert_eq!(tree.node(ROOT).files, 3);
    assert_eq!((progress.files(), progress.folders()), (3, 3));

    let photo = find(&tree, "a/صور 📷.jpg");
    assert_eq!(tree.node(photo).size, 50_000);
    assert!(tree.node(photo).modified > 1_700_000_000);
    assert!(tree.path(photo).exists());
}

#[test]
fn folders_with_many_entries_are_read_completely() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..2_000 {
        fs::write(dir.path().join(format!("a file with a fairly long name {i:05}")), [0]).unwrap();
    }
    let scan = scan_ok(dir.path());
    assert_eq!(scan.tree.children(ROOT).count(), 2_000);
    // Only Windows tells, and only once a list outgrows the folder's record.
    assert_eq!(scan.folder_lists > 0, cfg!(windows));
}

#[test]
fn several_folders_are_measured_together() {
    let dir = tempfile::tempdir().unwrap();
    let folders = ["a", "b", "missing"].map(|name| dir.path().join(name));
    fs::create_dir_all(folders[0].join("sub")).unwrap();
    fs::create_dir(&folders[1]).unwrap();
    fs::write(folders[0].join("sub/shared"), vec![1; 200_000]).unwrap();
    fs::hard_link(folders[0].join("sub/shared"), folders[1].join("shared")).unwrap();
    fs::write(folders[1].join("own"), vec![1; 100_000]).unwrap();

    let progress = Progress::default();
    let sizes = measure(&folders, &progress).unwrap();
    assert_eq!(sizes.len(), 3);
    let total: u64 = sizes.iter().sum();
    assert!((300_000..400_000).contains(&total), "{sizes:?}");
    assert_eq!(sizes[2], 0);
    assert!(measure(&[], &progress).unwrap().is_empty());
}

#[test]
fn paths_beyond_260_characters_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut deep = fs::canonicalize(dir.path()).unwrap();
    for _ in 0..8 {
        deep.push("d".repeat(60));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("file"), [0; 10]).unwrap();

    let Scan { tree, unreadable, .. } = scan_ok(dir.path());
    assert!(unreadable.is_empty());
    assert_eq!(tree.node(ROOT).size, 10);
}

#[test]
fn hard_links_take_space_once() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(dir.path().join("original"), vec![1; 200_000]).unwrap();
    fs::hard_link(dir.path().join("original"), dir.path().join("sub/copy")).unwrap();

    let tree = scan_ok(dir.path()).tree;
    let (original, copy) = (find(&tree, "original"), find(&tree, "sub/copy"));
    assert!(tree.node(original).allocated >= 200_000);
    assert_eq!(tree.node(copy).allocated, 0);
    assert!(tree.node(copy).flags.contains(Flags::EXTRA_LINK));
    assert_eq!(tree.node(ROOT).allocated, tree.node(original).allocated);
}

/// Copying a file on a Mac makes a clone: no second copy of what is in it.
#[test]
#[cfg(target_os = "macos")]
fn clones_take_space_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    fs::write(path("original"), vec![1; 200_000]).unwrap();
    fs::copy(path("original"), path("copy")).unwrap();
    fs::write(path("other"), vec![1; 200_000]).unwrap();

    let tree = scan_ok(dir.path()).tree;
    let space = |name: &str| tree.node(find(&tree, name)).allocated;
    assert!(space("other") >= 200_000);
    assert_eq!(space("original") + space("copy"), space("other"));
    assert_eq!(space("original").min(space("copy")), 0);
}

#[test]
fn links_to_folders_are_listed_but_not_entered() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target");
    let link = dir.path().join("link");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("file"), vec![1; 5_000]).unwrap();
    link_folder(&target, &link);

    let tree = scan_ok(dir.path()).tree;
    let link = find(&tree, "link");
    assert!(tree.node(link).flags.contains(Flags::LINK));
    assert_eq!(tree.children(link).count(), 0);
    assert_eq!(tree.node(ROOT).size, tree.node(find(&tree, "target")).size + tree.node(link).size);
}

/// A junction, since creating symlinks on Windows needs extra rights.
#[cfg(windows)]
fn link_folder(target: &Path, link: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success());
}

#[cfg(unix)]
fn link_folder(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[test]
fn a_missing_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    assert!(matches!(scan(&missing, &Progress::default()), Err(ScanError::Root(..))));
}

#[test]
fn cancelling_stops_the_scan() {
    let dir = tempfile::tempdir().unwrap();
    let progress = Progress::default();
    progress.cancel();
    assert!(matches!(scan(dir.path(), &progress), Err(ScanError::Cancelled)));
}
