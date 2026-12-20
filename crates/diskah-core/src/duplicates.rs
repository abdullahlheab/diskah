//! Finding files with the same contents.
//!
//! Files of different sizes cannot be the same, which the scan already knows.
//! Of the others, a few small parts are compared first, since hardly any two
//! different files agree in those. Only what is left is read in full.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::Hash;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use rayon::prelude::*;
use sha2::{Digest, Sha256};

use crate::sys;
use crate::tree::{Flags, NodeId, Tree};

/// Files below this are many and free little.
pub const WORTH_COMPARING: u64 = 1_000_000;

/// How much is read at once, in full and in each of three places before that.
const BLOCK: usize = 4 << 20;
const SAMPLE: usize = 64 << 10;

/// More make it slower on hard disks and hardly any faster on others.
const THREADS: usize = 4;

/// Folders that belong to programs, whatever they are in. They expect all of
/// their files to be where they are.
const PROGRAM_NAMES: [&str; 11] = [
    "AppData",
    "node_modules",
    "Program Files",
    "Program Files (x86)",
    "ProgramData",
    "site-packages",
    "steamapps",
    "System Volume Information",
    "Windows.old",
    "WindowsApps",
    "WinSxS",
];

/// Folders that macOS shows as one file end in one of these.
const PACKAGES: [&str; 14] = [
    "app",
    "aplibrary",
    "band",
    "bundle",
    "fcpbundle",
    "framework",
    "imovielibrary",
    "logicx",
    "musiclibrary",
    "photolibrary",
    "photoslibrary",
    "sparsebundle",
    "tvlibrary",
    "xcarchive",
];

type Hash256 = [u8; 32];

/// A file that has the same size as another one.
#[derive(Clone, Debug)]
pub struct Candidate {
    id: NodeId,
    path: PathBuf,
    size: u64,
}

/// Files with the same contents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Duplicates {
    /// Two or more each.
    pub groups: Vec<Vec<NodeId>>,
    /// How many files could not be compared, because they were in use, changed
    /// in the meantime or need more rights.
    pub unreadable: u32,
}

/// Live counters while files are compared, and the switch to stop it.
#[derive(Debug, Default)]
pub struct Comparing {
    cancelled: AtomicBool,
    files: AtomicU64,
    all_files: AtomicU64,
    bytes: AtomicU64,
    all_bytes: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Reading small parts of files with the same size.
    Samples { done: u64, files: u64 },
    /// Reading all of what agreed in those.
    Contents { done: u64, bytes: u64 },
}

impl Comparing {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    pub fn stage(&self) -> Stage {
        match self.all_bytes.load(Relaxed) {
            0 => Stage::Samples {
                done: self.files.load(Relaxed),
                files: self.all_files.load(Relaxed),
            },
            bytes => Stage::Contents { done: self.bytes.load(Relaxed).min(bytes), bytes },
        }
    }
}

/// The files below `folder` that could have the same contents as another one
/// there. Leaves out those smaller than `smallest`, and what belongs to the
/// system, to programs or is hidden, unless `folder` is in there itself.
pub fn candidates(tree: &Tree, folder: NodeId, smallest: u64) -> Vec<Candidate> {
    let programs: HashSet<NodeId> =
        sys::program_folders().iter().filter_map(|path| tree.find(path)).collect();
    let mut by_size: HashMap<u64, Vec<NodeId>> = HashMap::new();
    let mut folders = vec![folder];
    while let Some(folder) = folders.pop() {
        for id in tree.children(folder) {
            let node = tree.node(id);
            let is = |flag| node.flags.contains(flag);
            if is(Flags::LINK) || is(Flags::HIDDEN) {
                continue;
            }
            if node.is_dir() {
                if !programs.contains(&id) && !is_for_programs(&tree.name(id).to_string_lossy()) {
                    folders.push(id);
                }
                continue;
            }
            // What takes up no space here would free none.
            let is_stored = node.allocated > 0 && !is(Flags::ONLINE_ONLY) && !is(Flags::EXTRA_LINK);
            if is_stored && node.size >= smallest.max(1) {
                by_size.entry(node.size).or_default().push(id);
            }
        }
    }
    let mut found: Vec<Candidate> = by_size
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .flat_map(|(size, files)| {
            files.into_iter().map(move |id| Candidate { id, path: tree.path(id), size })
        })
        .collect();
    // Files next to each other are often close on the disk as well.
    found.sort_by_key(|file| file.id);
    found
}

fn is_for_programs(name: &str) -> bool {
    name.starts_with(['.', '$'])
        || PROGRAM_NAMES.iter().any(|known| known.eq_ignore_ascii_case(name))
        || name.rsplit_once('.').is_some_and(|(_, extension)| {
            PACKAGES.iter().any(|known| known.eq_ignore_ascii_case(extension))
        })
}

/// Compares the contents of the files. Takes as long as reading many of them.
/// None if it was cancelled.
pub fn find_duplicates(files: Vec<Candidate>, progress: &Comparing) -> Option<Duplicates> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(THREADS)
        .thread_name(|i| format!("compare-{i}"))
        .build()
        .ok()?;
    let unreadable = AtomicU32::new(0);
    let note = |error: Option<Failure>| {
        if matches!(error, Some(Failure::Unreadable)) {
            unreadable.fetch_add(1, Relaxed);
        }
    };
    pool.install(|| {
        progress.all_files.store(files.len() as u64, Relaxed);
        let files = alike(files, |file| {
            let sample = read_samples(file, progress).map_err(|error| note(Some(error))).ok();
            progress.files.fetch_add(1, Relaxed);
            sample
        });
        let bytes = files.iter().flatten().map(|file| file.size).sum();
        progress.all_bytes.store(bytes, Relaxed);
        let files = alike(files.into_iter().flatten().collect(), |file| {
            let (result, read) = read_all(file, progress);
            progress.bytes.fetch_add(file.size.saturating_sub(read), Relaxed);
            result.map_err(|error| note(Some(error))).ok()
        });
        if progress.is_cancelled() {
            return None;
        }
        let mut groups: Vec<Vec<NodeId>> = files
            .into_iter()
            .map(|group| group.into_iter().map(|file| file.id).collect())
            .collect();
        groups.sort_unstable();
        Some(Duplicates { groups, unreadable: unreadable.load(Relaxed) })
    })
}

/// Puts those files together that have the same size and key. Leaves out those
/// without a key and those that nothing else is like.
fn alike<K: Eq + Hash + Send>(
    files: Vec<Candidate>,
    key: impl Fn(&Candidate) -> Option<K> + Send + Sync,
) -> Vec<Vec<Candidate>> {
    // One by one, as they differ a lot in how long they take.
    let keys: Vec<Option<K>> = files.par_iter().with_max_len(1).map(key).collect();
    let mut groups: HashMap<(u64, K), Vec<Candidate>> = HashMap::new();
    for (file, key) in files.into_iter().zip(keys) {
        if let Some(key) = key {
            groups.entry((file.size, key)).or_default().push(file);
        }
    }
    groups.into_values().filter(|group| group.len() > 1).collect()
}

enum Failure {
    Unreadable,
    /// It would free nothing, or nobody wants to know any more.
    OfNoInterest,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Unreadable
    }
}

fn open(file: &Candidate, progress: &Comparing) -> Result<File, Failure> {
    if progress.is_cancelled() {
        return Err(Failure::OfNoInterest);
    }
    let opened = sys::open_stored(&file.path)?.ok_or(Failure::OfNoInterest)?;
    // Otherwise, it has changed since the scan.
    match opened.metadata()?.len() == file.size {
        true => Ok(opened),
        false => Err(Failure::Unreadable),
    }
}

/// From the beginning, the middle and the end.
fn read_samples(file: &Candidate, progress: &Comparing) -> Result<Hash256, Failure> {
    let mut opened = open(file, progress)?;
    let mut buffer = vec![0; SAMPLE.min(file.size as usize)];
    let last = file.size - buffer.len() as u64;
    let mut hash = Sha256::new();
    for start in [0, last / 2, last] {
        opened.seek(SeekFrom::Start(start))?;
        opened.read_exact(&mut buffer)?;
        hash.update(&buffer);
    }
    Ok(hash.finalize().into())
}

/// Also returns how many bytes of it were counted as done.
fn read_all(file: &Candidate, progress: &Comparing) -> (Result<Hash256, Failure>, u64) {
    let mut read = 0;
    let mut hash = Sha256::new();
    let result = open(file, progress).and_then(|mut opened| {
        let mut buffer = vec![0; BLOCK];
        loop {
            let length = opened.read(&mut buffer)?;
            if length == 0 {
                break;
            }
            hash.update(&buffer[..length]);
            read += length as u64;
            progress.bytes.fetch_add(length as u64, Relaxed);
            if progress.is_cancelled() {
                return Err(Failure::OfNoInterest);
            }
        }
        if read == file.size { Ok(()) } else { Err(Failure::Unreadable) }
    });
    (result.map(|()| hash.finalize().into()), read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    use crate::scan::scan;
    use crate::tree::{ROOT, tests::sample};

    fn write(folder: &Path, name: &str, contents: &[u8]) {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = File::create(path).unwrap();
        io::Write::write_all(&mut file, contents).unwrap();
        // Until then, its space is not known on every system.
        file.sync_all().unwrap();
    }

    fn names(tree: &Tree, ids: &[NodeId]) -> Vec<String> {
        let path = |&id| tree.path(id).strip_prefix(tree.root_path()).unwrap().to_owned();
        let mut names: Vec<String> =
            ids.iter().map(|id| path(id).display().to_string().replace('\\', "/")).collect();
        names.sort();
        names
    }

    /// The same length each, with one byte that differs.
    fn contents(changed: Option<usize>) -> Vec<u8> {
        let mut contents: Vec<u8> = (0..500_000_u32).map(|i| (i / 7 % 251) as u8).collect();
        if let Some(at) = changed {
            contents[at] ^= 1;
        }
        contents
    }

    #[test]
    fn only_files_with_the_same_contents_are_put_together() {
        let dir = tempfile::tempdir().unwrap();
        let files = [
            ("a.mp4", None),
            ("holiday/copy of a.mp4", None),
            ("holiday/deep/again.mp4", None),
            ("start.mp4", Some(0)),
            // Where no sample is taken.
            ("between.mp4", Some(100_000)),
            ("too.mp4", Some(100_000)),
            ("end.mp4", Some(499_999)),
        ];
        for (name, changed) in files {
            write(dir.path(), name, &contents(changed));
        }
        write(dir.path(), "shorter.mp4", &contents(None)[..499_999]);
        let tree = scan(dir.path(), &Default::default()).unwrap().tree;

        let found = candidates(&tree, ROOT, 1);
        assert_eq!(found.len(), 7, "all but the shorter one");
        let progress = Comparing::default();
        let found = find_duplicates(found, &progress).unwrap();
        assert_eq!(found.unreadable, 0);
        let mut groups: Vec<_> = found.groups.iter().map(|group| names(&tree, group)).collect();
        groups.sort();
        assert_eq!(
            groups,
            [
                vec!["a.mp4", "holiday/copy of a.mp4", "holiday/deep/again.mp4"],
                vec!["between.mp4", "too.mp4"],
            ]
        );
        let bytes = 5 * 500_000;
        assert_eq!(progress.stage(), Stage::Contents { done: bytes, bytes });

        let holiday = tree.find(&tree.root_path().join("holiday")).unwrap();
        let found = candidates(&tree, holiday, 1);
        let found = find_duplicates(found, &Comparing::default()).unwrap();
        assert_eq!(found.groups.len(), 1);
        assert_eq!(found.groups[0].len(), 2, "only those in the folder");
    }

    #[test]
    fn what_has_changed_or_is_gone_is_counted_but_not_compared() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b", "changed", "gone"] {
            write(dir.path(), name, &contents(None));
        }
        let tree = scan(dir.path(), &Default::default()).unwrap().tree;
        write(dir.path(), "changed", b"short");
        fs::remove_file(dir.path().join("gone")).unwrap();
        let found = find_duplicates(candidates(&tree, ROOT, 1), &Comparing::default()).unwrap();
        assert_eq!(found.unreadable, 2);
        assert_eq!(found.groups.len(), 1);
        assert_eq!(names(&tree, &found.groups[0]), ["a", "b"]);
    }

    #[test]
    fn several_names_of_one_file_are_no_copies() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a", &contents(None));
        fs::hard_link(dir.path().join("a"), dir.path().join("b")).unwrap();
        write(dir.path(), "c", &contents(None));
        let tree = scan(dir.path(), &Default::default()).unwrap().tree;
        let found = find_duplicates(candidates(&tree, ROOT, 1), &Comparing::default()).unwrap();
        // Deleting any single one of them would free nothing, or leave none.
        assert_eq!(found, Duplicates::default());
    }

    #[test]
    fn it_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a", "b"] {
            write(dir.path(), name, &contents(None));
        }
        let tree = scan(dir.path(), &Default::default()).unwrap().tree;
        let progress = Comparing::default();
        progress.cancel();
        assert_eq!(find_duplicates(candidates(&tree, ROOT, 1), &progress), None);
    }

    #[test]
    fn folders_of_programs_are_left_out_unless_looked_into() {
        let tree = sample(&[
            ("a.bin", 5),
            ("projects/b.bin", 5),
            ("projects/node_modules/c.bin", 5),
            ("projects/node_modules/more/d.bin", 5),
            (".git/e.bin", 5),
            ("$RECYCLE.BIN/f.bin", 5),
            ("program files/g.bin", 5),
            ("Photos.photoslibrary/h.bin", 5),
            ("smaller", 2),
            ("too", 2),
            ("alone", 6),
        ]);
        let found = |folder| {
            let ids: Vec<_> = candidates(&tree, folder, 3).iter().map(|file| file.id).collect();
            names(&tree, &ids)
        };
        assert_eq!(found(ROOT), ["a.bin", "projects/b.bin"]);
        let modules = Path::new("root").join("projects").join("node_modules");
        assert_eq!(
            found(tree.find(&modules).unwrap()),
            ["projects/node_modules/c.bin", "projects/node_modules/more/d.bin"]
        );
    }
}
