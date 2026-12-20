//! Putting what was copied or cut into a folder.
//!
//! What may go where is decided here. Windows then does the work itself, with
//! its own progress window and questions, and elsewhere `copying` does it.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::{fs, io};

use diskah_core::{Contents, format_count};

use crate::clipboard::Held;
use crate::delete::{Owner, is_gone, refusal};
use crate::sys::paste::{ASKS, identity, transfer};

/// What to paste where.
#[derive(Debug)]
pub struct Job {
    pub items: Vec<PathBuf>,
    pub folder: PathBuf,
    /// Whether to move them and not copy them.
    pub cut: bool,
    /// Names of items that something else in the folder already has. Always
    /// empty if the system asks about that.
    pub taken: Vec<OsString>,
    /// What will not be pasted, and why.
    problems: Vec<Problem>,
}

/// What to do with items whose name is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// The new ones get another name.
    KeepBoth,
    /// Folders are put together.
    Replace,
    Skip,
}

#[derive(Debug)]
pub struct Problem {
    pub path: PathBuf,
    pub error: String,
}

/// How a [`transfer`] ended.
#[derive(Debug, Default)]
pub struct Done {
    /// How many items are completely where they should be.
    pub items: usize,
    pub problems: Vec<Problem>,
    /// By the user, as a whole or in part.
    pub cancelled: bool,
}

/// How far it is, if the system does not show that itself.
#[derive(Debug, Default)]
pub struct Progress {
    total: AtomicU64,
    done: AtomicU64,
    cancelled: AtomicBool,
}

impl Progress {
    /// From 0 to 1. None as long as it is not known.
    pub fn share(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        let done = self.done.load(Ordering::Relaxed);
        (total > 0).then(|| (done as f64 / total as f64).min(1.0) as f32)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[cfg(any(unix, test))]
impl Progress {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn expect(&self, bytes: u64) {
        self.total.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn advance(&self, bytes: u64) {
        self.done.fetch_add(bytes, Ordering::Relaxed);
    }
}

/// What came of it.
#[derive(Debug)]
pub struct Outcome {
    pub text: String,
    pub is_error: bool,
    /// What the folders contain by now, as far as that has changed.
    pub changes: Vec<Contents>,
    /// What was cut and is still where it was.
    pub left: Vec<PathBuf>,
}

/// Finds out whether and how this can be pasted into `folder`. Looks at every
/// item, so not for the interface thread. An error is for the user to read.
pub fn prepare(held: &Held, folder: &Path) -> Result<Job, String> {
    let closed = |error: io::Error| format!("“{}” cannot be opened: {error}", name(folder));
    fs::read_dir(folder).map_err(closed)?;
    // Links are resolved, since what is around a folder is not always what its
    // path says.
    let resolved = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
    let around: Vec<_> = resolved.ancestors().map(identity).collect();

    let mut job = Job {
        items: Vec::new(),
        folder: folder.to_owned(),
        cut: held.cut,
        taken: Vec::new(),
        problems: Vec::new(),
    };
    let mut already_here = None;
    for item in &held.paths {
        let (Some(file_name), Some(parent)) = (item.file_name(), item.parent()) else {
            return Err("A whole drive cannot be copied.".to_owned());
        };
        let kind = match fs::symlink_metadata(item) {
            Ok(metadata) => metadata.file_type(),
            Err(error) => {
                let error = match error.kind() {
                    io::ErrorKind::NotFound => "It is no longer there.".to_owned(),
                    _ => error.to_string(),
                };
                job.problems.push(Problem { path: item.clone(), error });
                continue;
            }
        };
        let is_around = |folder| identity(folder).is_some_and(|id| around.contains(&Some(id)));
        if kind.is_dir() && is_around(item) {
            return Err(format!("“{}” cannot be put into itself.", name(item)));
        }
        let target = folder.join(file_name);
        if refusal(&target).is_some() {
            return Err(format!("“{}” cannot be put into “{}”.", name(item), name(folder)));
        }
        let is_here = identity(parent).is_some_and(|id| around.first() == Some(&Some(id)));
        if held.cut {
            if is_here {
                already_here = already_here.or(Some(item));
                continue;
            }
            if refusal(item).is_some() {
                return Err(format!("“{}” cannot be moved, only copied.", name(item)));
            }
        }
        if !ASKS && !is_here && !is_gone(&target) {
            job.taken.push(file_name.to_owned());
        }
        job.items.push(item.clone());
    }
    if !job.items.is_empty() {
        return Ok(job);
    }
    Err(match (job.problems.first(), already_here) {
        (Some(_), _) => describe_problems(held.cut, &job.problems),
        (None, Some(item)) => format!("“{}” is already in this folder.", name(item)),
        (None, None) => "Nothing to paste.".to_owned(),
    })
}

/// Blocks, possibly for hours. `taken` is for all items whose name is taken.
pub fn paste(job: Job, taken: Taken, owner: Owner, progress: &Progress) -> Outcome {
    let before: HashSet<OsString> = names_in(&job.folder).into_iter().collect();
    let mut done = transfer(&job, taken, owner, progress);
    done.problems.splice(0..0, job.problems);

    // What is new there, and what was replaced or added to.
    let mut names = names_in(&job.folder);
    names.retain(|name| !before.contains(name));
    let mut changed = BTreeMap::from([(job.folder.as_path(), names)]);
    for item in &job.items {
        if let (Some(name), Some(parent)) = (item.file_name(), item.parent()) {
            changed.entry(&job.folder).or_default().push(name.to_owned());
            if job.cut {
                changed.entry(parent).or_default().push(name.to_owned());
            }
        }
    }
    let read = |(folder, names): (&&Path, &Vec<OsString>)| {
        Contents::read(folder, names, &diskah_core::Progress::default()).ok()
    };
    Outcome {
        text: describe(&job.items, &job.folder, job.cut, &done),
        is_error: !done.problems.is_empty(),
        changes: changed.iter().filter_map(read).collect(),
        left: match job.cut {
            true => job.items.iter().filter(|item| !is_gone(item)).cloned().collect(),
            false => Vec::new(),
        },
    }
}

/// Nothing if the folder cannot be read.
fn names_in(folder: &Path) -> Vec<OsString> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.file_name()).collect()
}

fn describe(items: &[PathBuf], folder: &Path, cut: bool, done: &Done) -> String {
    if !done.problems.is_empty() {
        return describe_problems(cut, &done.problems);
    }
    let verb = if cut { "moved" } else { "copied" };
    let what = match (items, done.items) {
        (_, 0) if done.cancelled => return format!("Not everything was {verb}."),
        (_, 0) => return format!("Nothing was {verb}."),
        ([item], _) => format!("“{}”", name(item)),
        (_, some) if some < items.len() => {
            format!("{} of {} items", format_count(some as u64), format_count(items.len() as u64))
        }
        _ => format!("{} items", format_count(items.len() as u64)),
    };
    let verb = if cut { "Moved" } else { "Copied" };
    format!("{verb} {what} into “{}”.", name(folder))
}

fn describe_problems(cut: bool, problems: &[Problem]) -> String {
    let Some(Problem { path, error }) = problems.first() else { return String::new() };
    let others = match problems.len() - 1 {
        0 => String::new(),
        more => format!(" and {} more", format_count(more as u64)),
    };
    let verb = if cut { "move" } else { "copy" };
    format!("Could not {verb} “{}”{others}: {error}", name(path))
}

/// For the user to read. Drives have no name, so they are called by their path.
pub fn name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}
