//! Copying and moving the way Explorer does it. Windows shows the progress and
//! asks what to do if a name is taken or rights are missing.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::Shell::{
    COPYENGINE_E_USER_CANCELLED, FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS,
    FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION, FOFX_ADDUNDORECORD, FileOperation, IFileOperation,
    IShellItem, SHCreateItemFromParsingName,
};
use windows::core::{HRESULT, HSTRING};

use crate::delete::Owner;
use crate::paste::{Done, Job, Problem, Progress, Taken};
use crate::sys::delete::with_com;

#[cfg(test)]
pub use stand_ins::*;

/// Whether the system shows the progress and asks about names that are taken.
pub const ASKS: bool = true;

/// Two paths lead to the same file or folder if this is the same for both.
pub fn identity(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// Copies or moves all items. Windows has its own answers for names that are
/// taken.
pub fn transfer(job: &Job, _: Taken, owner: Owner, _: &Progress) -> Done {
    let folder = identity(&job.folder);
    let is_here = |item: &&PathBuf| item.parent().is_some_and(|parent| identity(parent) == folder);
    // A copy next to the original has to get another name.
    let (copies, others) = match job.cut {
        true => (Vec::new(), job.items.iter().collect()),
        false => job.items.iter().partition::<Vec<_>, _>(is_here),
    };
    let mut done = Done::default();
    let steps = [(copies, FOF_RENAMEONCOLLISION), (others, FILEOPERATION_FLAGS(0))];
    for (items, flags) in steps {
        if items.is_empty() || done.cancelled {
            continue;
        }
        let before = done.problems.len();
        // SAFETY: that is what it is for.
        let ended = with_com(|| unsafe { run(&items, job, flags, owner, &mut done.problems) });
        let failed = done.problems.len() - before;
        match ended {
            Ok(false) => done.items += items.len() - failed,
            Ok(true) => done.cancelled = true,
            Err(error) if is_cancelled(error.code()) => done.cancelled = true,
            Err(error) => {
                done.problems.push(Problem { path: items[0].clone(), error: error.message() });
            }
        }
    }
    done
}

fn is_cancelled(error: HRESULT) -> bool {
    error == ERROR_CANCELLED.to_hresult() || error == COPYENGINE_E_USER_CANCELLED
}

/// Whether anything was cancelled or left out.
///
/// # Safety
/// COM must be initialised on this thread. All interfaces are released on return.
unsafe fn run(
    items: &[&PathBuf],
    job: &Job,
    flags: FILEOPERATION_FLAGS,
    owner: Owner,
    problems: &mut Vec<Problem>,
) -> windows::core::Result<bool> {
    // SAFETY: the caller has initialised COM.
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        if let Some(window) = owner.window() {
            operation.SetOwnerWindow(window)?;
        }
        // Without the third one, a saved web page would take its folder along
        // without being asked to.
        operation.SetOperationFlags(
            FOF_ALLOWUNDO
                | FOF_NOCONFIRMMKDIR
                | FOF_NO_CONNECTED_ELEMENTS
                | FOFX_ADDUNDORECORD
                | flags,
        )?;
        let open = |path: &Path| {
            // Windows takes no forward slashes here.
            let path: PathBuf = path.components().collect();
            SHCreateItemFromParsingName(&HSTRING::from(path.as_path()), None)
        };
        let folder: IShellItem = open(&job.folder)?;
        let mut any = false;
        for item in items {
            let added = open(item).and_then(|source: IShellItem| match job.cut {
                true => operation.MoveItem(&source, &folder, None, None),
                false => operation.CopyItem(&source, &folder, None, None),
            });
            match added {
                Ok(()) => any = true,
                Err(error) => {
                    problems.push(Problem { path: item.to_path_buf(), error: error.message() });
                }
            }
        }
        // With nothing to do, performing would be an error.
        if !any {
            return Ok(false);
        }
        operation.PerformOperations()?;
        Ok(operation.GetAnyOperationsAborted()?.as_bool())
    }
}

/// What `copying` needs, to test on Windows what is used elsewhere.
#[cfg(test)]
mod stand_ins {
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io;
    use std::path::Path;

    pub fn suffix(number: u32) -> String {
        match number {
            1 => " - Copy".to_owned(),
            _ => format!(" - Copy ({number})"),
        }
    }

    pub fn clone_file(_: &Path, _: &Path) -> bool {
        false
    }

    pub fn create_file(path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).open(path)
    }

    pub fn create_folder(path: &Path) -> io::Result<()> {
        fs::create_dir(path)
    }

    pub fn copy_link(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn keep_metadata(_: &Path, _: &Metadata, _: &Path) {}

    pub fn make_removable(_: &Path) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;

    use crate::clipboard::Held;
    use crate::paste::{Outcome, paste, prepare};

    /// Only where Windows has nothing to ask, since nobody would answer.
    fn run(paths: &[PathBuf], cut: bool, folder: &Path) -> Outcome {
        let job = prepare(&Held { paths: paths.to_vec(), cut }, folder).unwrap();
        assert_eq!(job.taken, [] as [OsString; 0]);
        paste(job, Taken::Skip, Owner::current(), &Progress::default())
    }

    fn names(folder: &Path) -> Vec<String> {
        let name = |entry: fs::DirEntry| entry.file_name().into_string().unwrap();
        let mut names: Vec<_> = fs::read_dir(folder).unwrap().map(|e| name(e.unwrap())).collect();
        names.sort();
        names
    }

    #[test]
    fn windows_copies_and_moves() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir_all(path("from/folder/deep")).unwrap();
        fs::create_dir(path("to")).unwrap();
        fs::write(path("from/folder/deep/file.txt"), "deep").unwrap();
        fs::write(path("from/ä b.txt"), "text").unwrap();

        let both = [path("from/folder"), path("from/ä b.txt")];
        let outcome = run(&both, false, &path("to"));
        assert_eq!(outcome.text, "Copied 2 items into “to”.");
        assert!(!outcome.is_error);
        assert_eq!(outcome.changes.len(), 1);
        assert_eq!(names(&path("to")), ["folder", "ä b.txt"]);
        assert_eq!(names(&path("from")), ["folder", "ä b.txt"]);
        assert_eq!(fs::read_to_string(path("to/folder/deep/file.txt")).unwrap(), "deep");

        fs::create_dir(path("elsewhere")).unwrap();
        let outcome = run(&[path("to/folder")], true, &path("elsewhere"));
        assert_eq!(outcome.text, "Moved “folder” into “elsewhere”.");
        assert!(!outcome.is_error && outcome.left.is_empty());
        assert_eq!(outcome.changes.len(), 2);
        assert_eq!(names(&path("to")), ["ä b.txt"]);
        assert_eq!(fs::read_to_string(path("elsewhere/folder/deep/file.txt")).unwrap(), "deep");
    }

    #[test]
    fn a_copy_next_to_the_original_gets_another_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        fs::write(&file, "text").unwrap();
        for count in [2, 3] {
            let outcome = run(std::slice::from_ref(&file), false, dir.path());
            assert!(!outcome.is_error, "{}", outcome.text);
            assert_eq!(names(dir.path()).len(), count);
        }
        for name in names(dir.path()) {
            assert_eq!(fs::read_to_string(dir.path().join(name)).unwrap(), "text");
        }
    }
}
