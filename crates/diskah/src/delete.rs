//! Deleting files and folders. Together with `sys::delete`, which knows the
//! Recycle Bin or Trash, and with what `paste` uses to copy and move, the only
//! code in diskah that touches the user's files.

use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::sys::delete::recycle;
pub use crate::sys::delete::{Owner, refusal, synced_with};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Called Trash on other systems than Windows.
    RecycleBin,
    Permanent,
}

/// Deletes files and folders. Blocks, possibly for minutes.
///
/// There is one result for each path, in order. `Ok` means it is gone. After an
/// error, part of a folder may be gone.
pub fn delete(paths: &[PathBuf], method: Method, owner: Owner) -> Vec<Result<(), String>> {
    let mut results: Vec<Result<(), String>> = paths
        .iter()
        .map(|path| match refusal(path) {
            Some(reason) => Err(reason.to_owned()),
            None => Ok(()),
        })
        .collect();
    match method {
        Method::RecycleBin => recycle(paths, &mut results, owner),
        Method::Permanent => {
            for (path, result) in paths.iter().zip(&mut results).filter(|(_, r)| r.is_ok()) {
                *result = remove(path).map_err(|error| error.to_string());
            }
        }
    }
    for (path, result) in paths.iter().zip(&mut results).filter(|(_, r)| r.is_ok()) {
        if !is_gone(path) {
            *result = Err("It was reported as deleted, but is still there.".to_owned());
        }
    }
    results
}

pub fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// Permanently, without any of the checks in [`delete`].
pub fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a link at `path` that leads to `folder`.
    fn link(folder: &Path, path: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(folder, path).unwrap();
        #[cfg(windows)]
        {
            let mut command = std::process::Command::new("cmd");
            let made = command.args(["/C", "mklink", "/J"]).args([path, folder]).output().unwrap();
            assert!(made.status.success());
        }
    }

    #[test]
    fn permanent_deletion_leaves_link_targets_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, doomed) = (dir.path().join("kept"), dir.path().join("doomed"));
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("file"), "keep me").unwrap();
        fs::create_dir(&doomed).unwrap();
        fs::write(doomed.join("file"), "x").unwrap();
        link(&kept, &doomed.join("link"));

        let results = delete(std::slice::from_ref(&doomed), Method::Permanent, Owner::current());
        assert_eq!(results, [Ok(())]);
        assert!(!doomed.exists());
        assert_eq!(fs::read_to_string(kept.join("file")).unwrap(), "keep me");
    }

    #[test]
    fn deleting_something_missing_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = [dir.path().join("missing")];
        for method in [Method::Permanent, Method::RecycleBin] {
            assert!(delete(&missing, method, Owner::current())[0].is_err());
        }
    }

    #[test]
    fn one_failure_does_not_stop_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = dir.path().join(name);
            fs::write(&path, "x").unwrap();
            path
        };
        // Made up, so that a mistake in `refusal` would do no harm.
        let system = match std::env::var_os("SystemRoot") {
            Some(windows) => PathBuf::from(windows),
            None => PathBuf::from("/usr"),
        };
        let refused = system.join("diskah test missing");
        let paths = [file("a"), dir.path().join("missing"), refused.clone(), file("b")];
        let results = delete(&paths, Method::Permanent, Owner::current());
        let worked: Vec<bool> = results.iter().map(Result::is_ok).collect();
        assert_eq!(worked, [true, false, false, true]);
        assert_eq!(results[2], Err(refusal(&refused).unwrap().to_owned()));
        assert!(!paths[0].exists() && !paths[3].exists());
    }

    /// Leaves a few tiny files in the bin, so it only runs when asked for.
    #[test]
    #[ignore = "uses the real Recycle Bin"]
    fn recycling_moves_everything_to_the_bin_except_what_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(format!("diskah test - safe to delete {name}"));
        let names = ["1.txt", "missing", "folder", "2.txt", "link"];
        let paths = names.map(path);
        fs::write(&paths[0], "diskah test").unwrap();
        fs::create_dir(&paths[2]).unwrap();
        fs::write(paths[2].join("3.txt"), "diskah test").unwrap();
        fs::write(&paths[3], "diskah test").unwrap();
        let kept = path("kept.txt");
        fs::write(&kept, "diskah test").unwrap();
        let target = path("kept folder");
        fs::create_dir(&target).unwrap();
        link(&target, &paths[4]);

        let results = delete(&paths, Method::RecycleBin, Owner::current());
        let worked: Vec<bool> = results.iter().map(Result::is_ok).collect();
        assert_eq!(worked, [true, false, true, true, true], "{results:?}");
        assert!(paths.iter().all(|path| is_gone(path)));
        assert!(kept.exists() && target.exists());
    }
}
