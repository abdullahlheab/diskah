use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use std::{fmt, io, thread};

use rayon::Scope;

use crate::sys;
use crate::tree::{Flags, Listing, NodeId, ROOT, Tree};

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
    found: Mutex<Found>,
}

struct Found {
    tree: Tree,
    links: Vec<(u64, NodeId)>,
    unreadable: Vec<NodeId>,
    root_error: Option<io::Error>,
}

/// Reads everything below `path`. Blocks until done or cancelled.
///
/// Folders that cannot be read are flagged and skipped. Links, junctions and
/// other mounted drives are listed but not entered.
pub fn scan(path: &Path, progress: &Progress) -> Result<Scan, ScanError> {
    let started = Instant::now();
    let root = sys::absolute(path).map_err(|error| ScanError::Root(path.to_owned(), error))?;
    let folder = sys::Folder::root(&root);
    let walk = Walk {
        volume: sys::Volume::of(&folder),
        progress,
        found: Mutex::new(Found {
            tree: Tree::new(root.clone()),
            links: Vec::new(),
            unreadable: Vec::new(),
            root_error: None,
        }),
    };

    let threads = thread::available_parallelism().map_or(4, |n| n.get()).min(MAX_THREADS);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("scan-{i}"))
        .build()
        .map_err(|error| ScanError::Root(root.clone(), io::Error::other(error)))?;
    pool.scope(|scope| visit(scope, &walk, folder, ROOT));

    if progress.is_cancelled() {
        return Err(ScanError::Cancelled);
    }
    let Found { mut tree, links, unreadable, root_error } = walk.found.into_inner().unwrap();
    if let Some(error) = root_error {
        return Err(ScanError::Root(root, error));
    }
    tree.count_links_once(links);
    tree.add_up();
    Ok(Scan { tree, elapsed: started.elapsed(), unreadable })
}

fn visit<'s>(scope: &Scope<'s>, walk: &'s Walk<'_>, folder: sys::Folder, id: NodeId) {
    let progress = walk.progress;
    if progress.is_cancelled() {
        return;
    }
    // Only for display, so skip it rather than wait for another thread.
    if let Ok(mut current) = progress.current.try_lock() {
        folder.display_into(&mut current);
    }

    let mut listing = Listing::default();
    let result = sys::list(&folder, &walk.volume, &mut listing);

    let (mut files, mut allocated) = (0, 0);
    for entry in &listing.entries {
        files += u64::from(!entry.flags.contains(Flags::DIR));
        allocated += entry.allocated;
    }
    progress.folders.fetch_add(1, Relaxed);
    progress.files.fetch_add(files, Relaxed);
    progress.allocated.fetch_add(allocated, Relaxed);

    let first = {
        let mut found = walk.found.lock().unwrap();
        let first = found.tree.append(id, &listing);
        let linkable = (first..).zip(&listing.entries).filter(|(_, entry)| entry.file_id != 0);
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
            let child = folder.join(name);
            scope.spawn(move |scope| visit(scope, walk, child, id));
        }
    }
}
