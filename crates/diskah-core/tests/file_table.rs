//! Compares reading a whole drive from its file table with walking through its
//! folders. Needs administrator rights, so it is left to the build servers.
#![cfg(windows)]

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use diskah_core::{Flags, NodeId, Progress, ROOT, Scan, Tree, format_size, scan};

fn run(program: &str, args: &[&OsStr]) {
    let output = Command::new(program).args(args).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{program} {args:?}: {said}");
}

fn read(path: &Path) -> Scan {
    let scan = scan(path, &Progress::default()).unwrap();
    println!(
        "{}: {} files, {}, {:?}",
        path.display(),
        scan.tree.node(ROOT).files,
        format_size(scan.tree.node(ROOT).allocated),
        scan.elapsed
    );
    scan
}

/// Size, space, date and flags by path, for everything below a folder.
fn contents(tree: &Tree, folder: NodeId) -> HashMap<PathBuf, (u64, u64, u32, Flags)> {
    let start = tree.path(folder);
    tree.descendants(folder)
        .map(|id| {
            let node = tree.node(id);
            let path = tree.path(id).strip_prefix(&start).unwrap().to_owned();
            (path, (node.size, node.allocated, node.modified, node.flags))
        })
        .collect()
}

/// One of every kind of file that could be read wrongly.
fn fill(folder: &Path) {
    let path = |name: &str| folder.join(name);
    for name in ["sub/deep", "many", "target"] {
        fs::create_dir_all(path(name)).unwrap();
    }
    let text = "the same words again and again, ".repeat(20_000);
    for name in ["plain", "packed", "packed for programs", "Grüße 📷 日本.txt", "doomed"] {
        fs::write(path(name), &text).unwrap();
    }
    fs::write(path("empty"), "").unwrap();
    fs::write(path("tiny"), "fits into the file table").unwrap();
    for i in 0..3_000 {
        fs::write(path("many").join(format!("a file with quite a long name {i}")), "x").unwrap();
    }
    fs::write(path("linked"), &text).unwrap();
    fs::hard_link(path("linked"), path("sub/deep/same")).unwrap();
    fs::hard_link(path("linked"), path("sub/also the same")).unwrap();
    run("compact", &["/c".as_ref(), path("packed").as_ref()]);
    let for_programs = path("packed for programs");
    run("compact", &["/c".as_ref(), "/exe:xpress4k".as_ref(), for_programs.as_ref()]);

    let holes = path("mostly holes");
    File::create(&holes).unwrap();
    run("fsutil", &["sparse".as_ref(), "setflag".as_ref(), holes.as_ref()]);
    File::options().write(true).open(&holes).unwrap().set_len(50 << 20).unwrap();

    fs::write(path("target/file"), &text).unwrap();
    let junction = path("junction");
    let target = path("target");
    run(
        "cmd",
        &["/C".as_ref(), "mklink".as_ref(), "/J".as_ref(), junction.as_ref(), target.as_ref()],
    );
    fs::remove_file(path("doomed")).unwrap();
}

#[test]
#[ignore = "needs administrator rights"]
fn the_file_table_says_the_same_as_the_folders() {
    let dir = tempfile::tempdir().unwrap();
    // Without short names and without `\\?\`.
    let folder = fs::canonicalize(dir.path()).unwrap();
    let folder = PathBuf::from(folder.to_str().unwrap().trim_start_matches(r"\\?\"));
    fill(&folder);

    let drive: PathBuf = folder.components().take(2).collect();
    let table = read(&drive);
    let used = table.file_table.expect("the file table was not read");
    println!(
        "index {}, restore points {}",
        format_size(used.index),
        format_size(used.restore_points)
    );
    let here = table.tree.find(&folder).expect("the new folder is missing");
    let mut seen = contents(&table.tree, here);
    let walked = contents(&read(&folder).tree, ROOT);
    assert!(walked.len() > 3_000);
    for (path, expected) in &walked {
        let found = seen.remove(path);
        assert_eq!(found.as_ref(), Some(expected), "{}", path.display());
    }
    assert!(seen.is_empty(), "{:?} should not be there", seen.keys());

    // A second set of contents under a name of its own is not in any list.
    let before = table.tree.node(here).allocated;
    fs::write(folder.join("plain:more"), vec![1; 1 << 20]).unwrap();
    let table = read(&drive);
    let here = table.tree.find(&folder).unwrap();
    assert!(table.tree.node(here).allocated >= before + (1 << 20));

    // Real files in great numbers. Some may change in between.
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    let walked = read(&windows);
    let expected = contents(&walked.tree, ROOT);
    let here = table.tree.find(&windows).unwrap();
    let found = contents(&table.tree, here);
    let blocked: Vec<PathBuf> = walked.unreadable.iter().map(|&id| walked.tree.path(id)).collect();
    let (mut other_space, mut examples) = (0, Vec::new());
    let mut wrong = 0;
    for (path, node) in &expected {
        match found.get(path) {
            // Which of several names counts depends on what else was read, and
            // folders add that up.
            Some(other) if node.3.contains(Flags::DIR) || other.3 != node.3 => {}
            Some(other) if (other.0, other.1) == (node.0, node.1) => {}
            other => {
                wrong += 1;
                other_space += node.1.abs_diff(other.map_or(0, |other| other.1));
                examples.push((path, node, other));
            }
        }
    }
    let more = found.keys().filter(|path| {
        let path = windows.join(path);
        !expected.contains_key(path.strip_prefix(&windows).unwrap())
            && !blocked.iter().any(|folder| path.starts_with(folder))
    });
    let more = more.count();
    println!(
        "{} of {} differ, by {}; {more} are only in the table",
        wrong,
        expected.len(),
        format_size(other_space)
    );
    for example in examples.iter().take(20) {
        println!("  {example:?}");
    }
    assert!((wrong + more) * 200 < expected.len(), "too many differences");

    // What going through the folders takes, to compare.
    let folders = fs::read_dir(&drive).unwrap().map(|entry| entry.unwrap().path());
    let took = folders.filter_map(|path| scan(&path, &Progress::default()).ok());
    println!("all folders one by one: {:?}", took.map(|scan| scan.elapsed).sum::<Duration>());
}
