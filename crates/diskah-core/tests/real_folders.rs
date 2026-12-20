//! Scans real temporary folders, to check what only the filesystem can tell.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::Path;

use diskah_core::{
    Contents, Flags, NodeId, Progress, ROOT, Scan, ScanError, Tree, measure, rescan, scan,
};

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
fn a_scan_takes_in_what_has_changed_in_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir_all(folder.join("gone")).unwrap();
    fs::write(folder.join("gone/file"), vec![1; 5_000]).unwrap();
    fs::write(folder.join("Grown"), vec![1; 1_000]).unwrap();
    fs::write(folder.join("kept"), vec![1; 100]).unwrap();
    let mut scan = scan_ok(dir.path());
    let kept = find(&scan.tree, "folder/kept");

    fs::remove_dir_all(folder.join("gone")).unwrap();
    fs::write(folder.join("Grown"), vec![1; 2_000]).unwrap();
    fs::write(folder.join("kept"), vec![1; 200]).unwrap();
    fs::create_dir_all(folder.join("new/sub")).unwrap();
    fs::write(folder.join("new/sub/file"), vec![1; 10_000]).unwrap();
    let read = |folder: &Path, names: &[&str]| {
        let names: Vec<OsString> = names.iter().map(OsString::from).collect();
        Contents::read(folder, &names, &Progress::default())
    };
    let now = read(&folder, &["gone", "Grown", "new", "never there"]).unwrap();
    for _ in 0..2 {
        assert_eq!(scan.update(&now), Some(find(&scan.tree, "folder")));
        let Scan { tree, .. } = &scan;
        // Nobody asked about the one that was kept.
        assert_eq!((tree.node(ROOT).size, tree.node(ROOT).files), (12_100, 3));
        assert_eq!(tree.node(find(tree, "folder/new/sub/file")).size, 10_000);
        assert_eq!(find(tree, "folder/kept"), kept);
        assert_eq!(tree.find(&tree.root_path().join("folder").join("gone")), None);
    }

    // Looking at the changes only must not rely on what was never remembered.
    let again = rescan(&scan.tree, scan.memory.as_ref(), &Progress::default()).unwrap();
    assert_eq!((again.tree.node(ROOT).size, again.tree.node(ROOT).files), (12_200, 3));

    let elsewhere = tempfile::tempdir().unwrap();
    assert_eq!(scan.update(&read(elsewhere.path(), &["a"]).unwrap()), None);
    assert!(read(&folder.join("missing"), &["a"]).is_err());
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

/// Windows lists the size that a file had when it was last closed, and only
/// under the name by which it was opened.
#[test]
fn sizes_are_right_even_where_they_are_listed_wrongly() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    fs::create_dir(path("sub")).unwrap();
    fs::write(path("one"), vec![1; 10_000]).unwrap();
    fs::hard_link(path("one"), path("sub/other")).unwrap();
    fs::write(path("one"), vec![1; 300_000]).unwrap();
    let mut growing = fs::File::create(path("growing")).unwrap();
    growing.write_all(&[1; 100_000]).unwrap();

    let first = scan_ok(dir.path());
    let size = |scan: &Scan, name: &str| scan.tree.node(find(&scan.tree, name)).size;
    assert_eq!([size(&first, "one"), size(&first, "sub/other")], [300_000; 2]);
    if cfg!(windows) && first.memory.is_none() {
        // Nobody can say which files are open.
        assert!(std::env::var_os("CI").is_some(), "no journal");
        return;
    }
    assert_eq!(size(&first, "growing"), 100_000);

    growing.write_all(&[1; 400_000]).unwrap();
    let again = rescan(&first.tree, first.memory.as_ref(), &Progress::default()).unwrap();
    assert_eq!(size(&again, "growing"), 500_000);
    assert!(again.tree.node(find(&again.tree, "growing")).allocated >= 500_000);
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

/// Path, size, space, date and flags of everything in a tree.
fn contents(tree: &Tree) -> Vec<(std::path::PathBuf, u64, u64, u32, Flags)> {
    let mut all: Vec<_> = std::iter::once(ROOT)
        .chain(tree.descendants(ROOT))
        .map(|id| {
            let node = tree.node(id);
            (tree.path(id), node.size, node.allocated, node.modified, node.flags)
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

#[test]
fn scanning_again_finds_every_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    for folder in ["same/inner", "moved/inner", "gone/inner", "changed"] {
        fs::create_dir_all(path(folder)).unwrap();
        for name in ["one", "two"] {
            fs::write(path(folder).join(name), vec![1; 50_000]).unwrap();
        }
    }
    fs::hard_link(path("changed/one"), path("same/inner/link")).unwrap();
    let first = scan_ok(dir.path());
    let again = rescan(&first.tree, first.memory.as_ref(), &Progress::default()).unwrap();
    assert_eq!(contents(&again.tree), contents(&first.tree));
    assert_eq!(again.folder_lists, first.folder_lists);

    fs::create_dir(path("new")).unwrap();
    fs::write(path("new/file"), vec![1; 70_000]).unwrap();
    fs::rename(path("moved"), path("new/place")).unwrap();
    fs::remove_dir_all(path("gone")).unwrap();
    // So that another name of the same file has to stand for it.
    fs::remove_file(path("changed/one")).unwrap();
    fs::write(path("changed/two"), vec![1; 90_000]).unwrap();

    let again = rescan(&again.tree, again.memory.as_ref(), &Progress::default()).unwrap();
    let fresh = scan_ok(dir.path());
    assert_eq!(contents(&again.tree), contents(&fresh.tree));
    assert_eq!(again.folder_lists, fresh.folder_lists);
    assert!(again.unreadable.is_empty());
    let link = again.tree.node(find(&again.tree, "same/inner/link"));
    assert!(link.allocated >= 50_000 && !link.flags.contains(Flags::EXTRA_LINK));
}
