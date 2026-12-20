use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

use rayon::Scope;

use crate::sys;
use crate::tree::{Entry, Flags, Listing, NodeId, ROOT, Tree};

/// More threads than this only adds contention inside the filesystem driver.
const MAX_THREADS: usize = 16;

/// Live counters for a running scan, and the switch to stop it.
#[derive(Debug, Default)]
pub struct Progress {
    files: AtomicU64,
    folders: AtomicU64,
    allocated: AtomicU64,
    cancelled: AtomicBool,
    current: Mutex<PathBuf>,
}

impl Progress {
    pub fn files(&self) -> u64 {
        self.files.load(Relaxed)
    }

    pub fn folders(&self) -> u64 {
        self.folders.load(Relaxed)
    }

    /// Bytes on disk seen so far. Hard links are not yet accounted for.
    pub fn allocated(&self) -> u64 {
        self.allocated.load(Relaxed)
    }

    /// A folder that was being read a moment ago.
    pub fn current(&self) -> PathBuf {
        self.current.lock().unwrap().clone()
    }

    #[cfg(windows)]
    pub(crate) fn set_current(&self, path: &Path) {
        self.current.lock().unwrap().clone_from(&path.to_owned());
    }

    pub(crate) fn add(&self, files: u64, folders: u64, allocated: u64) {
        self.files.fetch_add(files, Relaxed);
        self.folders.fetch_add(folders, Relaxed);
        self.allocated.fetch_add(allocated, Relaxed);
    }

    fn restart(&self) {
        for counter in [&self.files, &self.folders, &self.allocated] {
            counter.store(0, Relaxed);
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }
}

/// A finished scan.
#[derive(Debug)]
pub struct Scan {
    pub tree: Tree,
    pub elapsed: Duration,
    /// Folders that could not be read, usually for lack of permission.
    pub unreadable: Vec<NodeId>,
    /// Space taken by the folders' own lists of contents, which is not in any
    /// node's size. Zero where the system does not tell.
    pub folder_lists: u64,
    /// Known after reading the whole drive from its own list of files.
    pub file_table: Option<FileTable>,
    /// For [`rescan`]. None if the drive does not keep track of changes.
    pub memory: Option<Memory>,
}

/// Used space that no folder lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileTable {
    /// Taken by the file system itself, for the list of files and the folders'
    /// lists of their contents.
    pub index: u64,
    /// What Windows keeps to be able to go back to an earlier state.
    pub restore_points: u64,
}

/// What it takes to look only at what changed since a scan.
#[derive(Debug)]
pub struct Memory {
    then: sys::Moment,
    /// For each node, what identifies it on the drive.
    ids: Vec<u64>,
    /// The part of `folder_lists` that each folder has.
    lists: HashMap<NodeId, u64>,
    /// Space taken by the files that the tree has as zero, since they are
    /// counted under another name.
    shared: HashMap<NodeId, u64>,
}

impl Scan {
    /// Takes in what a folder contains by now. Ids stay the same. Returns the
    /// folder, or None if it is not part of this scan.
    pub fn update(&mut self, now: &Contents) -> Option<NodeId> {
        let folder = self.tree.find(&now.folder)?;
        let flags = self.tree.node(folder).flags;
        if !flags.contains(Flags::DIR) || flags.contains(Flags::LINK) {
            return None;
        }
        let is_outdated = |name: &OsStr| now.names.contains(&without_case(name));
        let shift = self.tree.replace(folder, is_outdated, &now.tree);
        self.unreadable.extend(now.unreadable.iter().map(|id| id + shift));
        self.folder_lists += now.folder_lists;
        Some(folder)
    }
}

/// What a folder contains under some names, for [`Scan::update`].
#[derive(Debug)]
pub struct Contents {
    folder: PathBuf,
    /// [Without case](without_case).
    names: HashSet<String>,
    /// Only what is still there.
    tree: Tree,
    unreadable: Vec<NodeId>,
    folder_lists: u64,
}

impl Contents {
    /// Reads everything in `folder` that has one of these names, in upper or
    /// lower case. Names that are not there (any more) are fine.
    pub fn read(folder: &Path, names: &[OsString], progress: &Progress) -> Result<Self, ScanError> {
        let names: HashSet<String> = names.iter().map(|name| without_case(name)).collect();
        let folder =
            sys::absolute(folder).map_err(|error| ScanError::Root(folder.to_owned(), error))?;
        let start = vec![(ROOT, sys::Folder::root(&folder))];
        let found = walk(Tree::new(folder.clone()), start, None, Some(&names), progress)?;
        if let Some(error) = found.root_error {
            return Err(ScanError::Root(folder, error));
        }
        Ok(Self {
            folder,
            names,
            tree: found.tree,
            // The folder itself is none of those that were asked for.
            unreadable: found.unreadable.into_iter().filter(|&id| id != ROOT).collect(),
            folder_lists: found.lists.iter().filter(|(id, _)| **id != ROOT).map(|(_, l)| l).sum(),
        })
    }
}

/// Names for which this is the same may be the same for a drive.
fn without_case(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

#[cfg(feature = "test-support")]
impl Scan {
    pub fn of(tree: Tree) -> Self {
        Self {
            tree,
            elapsed: Duration::ZERO,
            unreadable: Vec::new(),
            folder_lists: 0,
            file_table: None,
            memory: None,
        }
    }
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    /// The starting folder itself could not be read.
    Root(PathBuf, io::Error),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScanError::Cancelled => f.write_str("scan cancelled"),
            ScanError::Root(path, error) => write!(f, "cannot read {}: {error}", path.display()),
        }
    }
}

impl std::error::Error for ScanError {}

struct Walk<'a> {
    volume: sys::Volume,
    progress: &'a Progress,
    known: Option<Known<'a>>,
    /// What to look at in the top folder, [without case](without_case).
    only: Option<&'a HashSet<String>>,
    found: Mutex<Found>,
}

#[derive(Default)]
struct Found {
    tree: Tree,
    ids: Vec<u64>,
    links: Vec<(u64, NodeId)>,
    shared: HashMap<NodeId, u64>,
    unreadable: Vec<NodeId>,
    root_error: Option<io::Error>,
    lists: HashMap<NodeId, u64>,
}

/// An earlier scan, for folders that did not change since.
struct Known<'a> {
    tree: &'a Tree,
    memory: &'a Memory,
    changed: HashSet<u64>,
    folders: HashMap<u64, NodeId>,
}

impl<'a> Known<'a> {
    fn new(tree: &'a Tree, memory: &'a Memory, changed: HashSet<u64>) -> Self {
        let mut folders = HashMap::new();
        let mut unclear = Vec::new();
        for (node, &id) in (ROOT..).zip(&memory.ids) {
            let flags = tree.node(node).flags;
            if flags.contains(Flags::DIR)
                && !flags.contains(Flags::UNREADABLE)
                && folders.insert(id, node).is_some()
            {
                // Windows shows some programs two folders as if they were one.
                unclear.push(id);
            }
        }
        for id in unclear {
            folders.remove(&id);
        }
        Self { tree, memory, changed, folders }
    }

    /// Whether the folder is still the same. Fills in what is in it if so.
    fn list(&self, id: u64, out: &mut Listing) -> bool {
        let Some(&folder) = self.folders.get(&id) else { return false };
        // Nothing is remembered about what was added later on.
        if id == 0 || self.changed.contains(&id) || self.tree.has_grown(folder) {
            return false;
        }
        out.own_size = self.memory.lists.get(&folder).copied().unwrap_or(0);
        for child in self.tree.children(folder) {
            let node = self.tree.node(child);
            let space = |total| if node.is_dir() { 0 } else { total };
            let shared = self.memory.shared.get(&child).copied();
            let entry = Entry {
                name_len: 0,
                size: space(node.size),
                allocated: space(shared.unwrap_or(node.allocated)),
                modified: node.modified,
                file_id: self.memory.ids[child as usize],
                flags: node.flags.as_listed(),
            };
            out.push(self.tree.name(child), entry);
        }
        true
    }
}

/// Reads everything below `path`. Blocks until done or cancelled.
///
/// Folders that cannot be read are flagged and skipped. Links, junctions and
/// other mounted drives are listed but not entered.
///
/// With administrator rights on Windows, whole drives are read from their own
/// list of files instead, which is much faster and leaves nothing out.
pub fn scan(path: &Path, progress: &Progress) -> Result<Scan, ScanError> {
    let started = Instant::now();
    let root = sys::absolute(path).map_err(|error| ScanError::Root(path.to_owned(), error))?;
    if let Some((tree, file_table)) = sys::read_file_table(&root, progress) {
        return Ok(Scan {
            tree,
            elapsed: started.elapsed(),
            unreadable: Vec::new(),
            folder_lists: 0,
            file_table: Some(file_table),
            memory: None,
        });
    }
    scan_folders(root, None, progress, started)
}

/// Scans a folder again after a [`scan`] that resulted in `tree`. Where the
/// drive keeps track of changes, only those are looked at.
pub fn rescan(
    tree: &Tree,
    memory: Option<&Memory>,
    progress: &Progress,
) -> Result<Scan, ScanError> {
    let started = Instant::now();
    let root = tree.root_path().to_owned();
    let changed = memory.and_then(|memory| {
        let changed = sys::changes_since(&sys::Folder::root(&root), memory.then)?;
        Some(Known::new(tree, memory, changed))
    });
    match changed {
        Some(known) => scan_folders(root, Some(known), progress, started),
        None => scan(&root, progress),
    }
}

fn scan_folders(
    root: PathBuf,
    known: Option<Known<'_>>,
    progress: &Progress,
    started: Instant,
) -> Result<Scan, ScanError> {
    progress.restart();
    let folder = sys::Folder::root(&root);
    // What changes during the scan may or may not be in it.
    let then = sys::now(&folder);
    let found = walk(Tree::new(root.clone()), vec![(ROOT, folder)], known, None, progress)?;
    if let Some(error) = found.root_error {
        return Err(ScanError::Root(root, error));
    }
    Ok(Scan {
        tree: found.tree,
        elapsed: started.elapsed(),
        unreadable: found.unreadable,
        folder_lists: found.lists.values().sum(),
        file_table: None,
        memory: then.map(|then| Memory {
            then,
            ids: found.ids,
            lists: found.lists,
            shared: found.shared,
        }),
    })
}

/// Space on the drive taken by each of several folders. What they share through
/// hard links counts for only one of them. All must be on the same drive.
///
/// Anything that cannot be read counts as nothing.
pub fn measure(folders: &[PathBuf], progress: &Progress) -> Result<Vec<u64>, ScanError> {
    let mut tree = Tree::new(PathBuf::new());
    let mut listing = Listing::default();
    for folder in folders {
        let entry = Entry {
            name_len: 0,
            size: 0,
            allocated: 0,
            modified: 0,
            file_id: 0,
            flags: Flags::DIR,
        };
        listing.push(folder.as_os_str(), entry);
    }
    let first = tree.append(ROOT, &listing);
    let start = (first..).zip(folders.iter().map(|folder| sys::Folder::root(folder))).collect();
    let tree = walk(tree, start, None, None, progress)?.tree;
    Ok(tree.children(ROOT).map(|id| tree.node(id).allocated).collect())
}

/// Fills in everything below the given folders, which are already in `tree`. If
/// not everything in the top folder is wanted, `only` says what is.
fn walk(
    tree: Tree,
    start: Vec<(NodeId, sys::Folder)>,
    known: Option<Known<'_>>,
    only: Option<&HashSet<String>>,
    progress: &Progress,
) -> Result<Found, ScanError> {
    let mut found = Found { ids: vec![0; tree.len()], tree, ..Found::default() };
    let Some((_, folder)) = start.first() else { return Ok(found) };
    let volume = sys::Volume::of(folder);
    let walk = Walk { volume, progress, known, only, found: Mutex::new(found) };

    let threads = thread::available_parallelism().map_or(4, |n| n.get()).min(MAX_THREADS);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("scan-{i}"))
        .build()
        .map_err(|error| ScanError::Root(PathBuf::new(), io::Error::other(error)))?;
    pool.scope(|scope| {
        for (id, folder) in start {
            let walk = &walk;
            scope.spawn(move |scope| visit(scope, walk, folder, id, 0));
        }
    });

    if progress.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    found = walk.found.into_inner().unwrap();
    found.links.sort_unstable();
    correct_links(&mut found);
    found.shared = found.tree.count_links_once(&found.links);
    found.tree.add_up();
    Ok(found)
}

/// Windows can list a file with the size it had when it was last opened by that
/// name, so different sizes for the same file mean that some are outdated.
fn correct_links(found: &mut Found) {
    for group in found.links.chunk_by(|a, b| a.0 == b.0) {
        let sizes = |(_, id): (u64, NodeId)| {
            let node = found.tree.node(id);
            (node.size, node.allocated)
        };
        if group.iter().any(|&link| sizes(link) != sizes(group[0]))
            && let Some(size) = sys::file_size(&sys::Folder::root(&found.tree.path(group[0].1)))
        {
            for &(_, id) in group {
                found.tree.set_size(id, size);
            }
        }
    }
}

/// `file_id` is as in an [`Entry`], for the folder itself.
fn visit<'s>(scope: &Scope<'s>, walk: &'s Walk<'_>, folder: sys::Folder, id: NodeId, file_id: u64) {
    let progress = walk.progress;
    if progress.is_cancelled() {
        return;
    }
    // Only for display, so skip it rather than wait for another thread.
    if let Ok(mut current) = progress.current.try_lock() {
        folder.display_into(&mut current);
    }

    let mut listing = Listing::default();
    let is_known = walk.known.as_ref().is_some_and(|known| known.list(file_id, &mut listing));
    let result = if is_known { Ok(()) } else { sys::list(&folder, &walk.volume, &mut listing) };
    if let Some(only) = walk.only.filter(|_| id == ROOT) {
        listing.retain(|name| only.contains(&without_case(name)));
    }
    sys::correct(&folder, &walk.volume, &mut listing);

    let (mut files, mut allocated) = (0, 0);
    for entry in &listing.entries {
        files += u64::from(entry.flags.is_file());
        allocated += entry.allocated;
    }
    progress.add(files, 1, allocated);

    let first = {
        let mut found = walk.found.lock().unwrap();
        if listing.own_size > 0 {
            found.lists.insert(id, listing.own_size);
        }
        let first = found.tree.append(id, &listing);
        found.ids.extend(listing.entries.iter().map(|entry| entry.file_id));
        let linkable = (first..)
            .zip(&listing.entries)
            .filter(|(_, entry)| entry.flags.is_file() && entry.file_id != 0);
        found.links.extend(linkable.map(|(id, entry)| (entry.file_id, id)));
        if let Err(error) = result {
            found.tree.flag(id, Flags::UNREADABLE);
            if id == ROOT && listing.entries.is_empty() {
                found.root_error = Some(error);
            } else {
                found.unreadable.push(id);
            }
        }
        first
    };

    for (id, (name, entry)) in (first..).zip(listing.iter()) {
        // An online-only folder would be downloaded from the cloud if opened.
        let enter = entry.flags.contains(Flags::DIR)
            && !entry.flags.contains(Flags::LINK)
            && !entry.flags.contains(Flags::ONLINE_ONLY);
        if enter {
            let (child, file_id) = (folder.join(name), entry.file_id);
            scope.spawn(move |scope| visit(scope, walk, child, id, file_id));
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn folders_that_did_not_change_are_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("folder")).unwrap();
        fs::write(dir.path().join("folder/old"), "old").unwrap();
        let first = scan(dir.path(), &Progress::default()).unwrap();
        let Some(memory) = &first.memory else {
            assert!(std::env::var_os("CI").is_some(), "no journal");
            return;
        };
        fs::write(dir.path().join("folder/new"), "new").unwrap();

        let files = |changed: HashSet<u64>| {
            let known = Known::new(&first.tree, memory, changed);
            let root = first.tree.root_path().to_owned();
            let scan = scan_folders(root, Some(known), &Progress::default(), Instant::now());
            scan.unwrap().tree.node(ROOT).files
        };
        // As if nobody had told.
        assert_eq!(files(HashSet::new()), 1);
        let folder = first.tree.children(ROOT).next().unwrap();
        assert_eq!(files(HashSet::from([memory.ids[folder as usize]])), 2);
    }
}
