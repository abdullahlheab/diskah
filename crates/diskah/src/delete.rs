//! The only code in diskah that changes anything on disk.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::{
    FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IShellItem, SHCreateItemFromParsingName,
};
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    RecycleBin,
    Permanent,
}

/// The app window, for Windows to attach its own questions to.
#[derive(Clone, Copy)]
pub struct Owner(isize);

impl Owner {
    /// Must be called on the interface thread.
    pub fn current() -> Self {
        // SAFETY: no arguments, no preconditions.
        Self(unsafe { GetActiveWindow() }.0 as isize)
    }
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
            *result = Err("Windows reported success, but it is still there.".to_owned());
        }
    }
    results
}

fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Recycles all paths that have no error yet, in one go, so that Windows shows
/// one progress window and undoes them together.
fn recycle(paths: &[PathBuf], results: &mut [Result<(), String>], owner: Owner) {
    // SAFETY: balanced with `CoUninitialize`, on a thread of our own.
    let ended = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok().and_then(
            |()| {
                let ended = run_recycling(paths, results, owner);
                CoUninitialize();
                ended
            },
        )
    };
    // That is about the whole operation, which may have stopped halfway.
    let error = match ended {
        Ok(false) => return,
        Ok(true) => "Cancelled.".to_owned(),
        Err(error) => error.message(),
    };
    for (path, result) in paths.iter().zip(results).filter(|(_, r)| r.is_ok()) {
        if !is_gone(path) {
            *result = Err(error.clone());
        }
    }
}

/// Whether anything was cancelled.
///
/// # Safety
/// COM must be initialised on this thread. All interfaces are released on return.
unsafe fn run_recycling(
    paths: &[PathBuf],
    results: &mut [Result<(), String>],
    owner: Owner,
) -> windows::core::Result<bool> {
    // SAFETY: the caller has initialised COM.
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        if owner.0 != 0 {
            operation.SetOwnerWindow(HWND(owner.0 as *mut _))?;
        }
        // Confirmation already happened. But if an item cannot go to the bin
        // (too big, or a drive without one), Windows would silently erase it,
        // so it must ask about that.
        operation
            .SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING)?;
        for (path, result) in paths.iter().zip(results.iter_mut()).filter(|(_, r)| r.is_ok()) {
            let item = SHCreateItemFromParsingName(&HSTRING::from(path.as_path()), None);
            *result = item
                .and_then(|item: IShellItem| operation.DeleteItem(&item, None))
                .map_err(|error| error.message());
        }
        // With nothing to do, performing would be an error.
        if results.iter().all(Result::is_err) {
            return Ok(false);
        }
        operation.PerformOperations()?;
        Ok(operation.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Why this item must not be deleted from here, if so.
pub fn refusal(path: &Path) -> Option<&'static str> {
    const SYSTEM: &str = "Windows needs this.";
    const TOO_BROAD: &str = "This folder is too important to delete as a whole.";

    let path = Comparable::new(path);
    let is = |variable: &str| env_path(variable).is_some_and(|other| path == other);
    let within = |variable: &str| env_path(variable).is_some_and(|other| path.is_within(&other));
    let contains = |variable: &str| env_path(variable).is_some_and(|other| other.is_within(&path));

    if path.parts.len() <= 1 {
        return Some("A whole drive cannot be deleted.");
    }
    if within("SystemRoot") || path.is_drive_level_system_item() {
        return Some(SYSTEM);
    }
    if is("ProgramFiles") || is("ProgramFiles(x86)") || is("ProgramData") || contains("USERPROFILE")
    {
        return Some(TOO_BROAD);
    }
    None
}

/// True if deleting here also deletes on OneDrive and other synced devices.
pub fn is_synced(path: &Path) -> bool {
    let path = Comparable::new(path);
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .into_iter()
        .filter_map(env_path)
        .any(|folder| path.is_within(&folder))
}

fn env_path(variable: &str) -> Option<Comparable> {
    env::var_os(variable).filter(|value| !value.is_empty()).map(|v| Comparable::new(Path::new(&v)))
}

/// Path parts in lower case, since Windows ignores case in names.
#[derive(PartialEq, Eq)]
struct Comparable {
    parts: Vec<OsString>,
}

impl Comparable {
    fn new(path: &Path) -> Self {
        let text = path.as_os_str().to_string_lossy();
        let plain = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        let parts = plain
            .components()
            .filter(|part| !matches!(part, std::path::Component::RootDir))
            .map(|part| OsString::from(part.as_os_str().to_string_lossy().to_lowercase()))
            .collect();
        Self { parts }
    }

    fn is_within(&self, folder: &Comparable) -> bool {
        self.parts.starts_with(&folder.parts)
    }

    fn is_drive_level_system_item(&self) -> bool {
        const NAMES: [&str; 8] = [
            "$recycle.bin",
            "system volume information",
            "recovery",
            "pagefile.sys",
            "swapfile.sys",
            "hiberfil.sys",
            "bootmgr",
            "boot",
        ];
        self.parts.get(1).is_some_and(|name| NAMES.iter().any(|n| name == OsStr::new(n)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(path: impl AsRef<Path>) -> bool {
        refusal(path.as_ref()).is_some()
    }

    #[test]
    fn system_and_top_level_folders_are_refused() {
        let windows = PathBuf::from(env::var_os("SystemRoot").unwrap());
        let home = PathBuf::from(env::var_os("USERPROFILE").unwrap());
        for path in [
            PathBuf::from(r"C:\"),
            PathBuf::from(r"D:\pagefile.sys"),
            PathBuf::from(r"D:\$RECYCLE.BIN\x"),
            windows.join(r"System32\kernel32.dll"),
            PathBuf::from(windows.to_str().unwrap().to_uppercase()),
            PathBuf::from(format!(r"\\?\{}", windows.display())),
            PathBuf::from(env::var_os("ProgramFiles").unwrap()),
            home.parent().unwrap().to_owned(),
            home.clone(),
        ] {
            assert!(refused(&path), "{}", path.display());
        }
        for path in [home.join("Downloads"), PathBuf::from(r"D:\Games"), home.join("boot")] {
            assert!(!refused(&path), "{}", path.display());
        }
    }

    #[test]
    fn synced_folders_are_recognised() {
        if let Some(folder) = env::var_os("OneDrive").map(PathBuf::from) {
            assert!(is_synced(&folder.join("x")));
        }
        assert!(!is_synced(Path::new(r"D:\Games")));
    }

    #[test]
    fn permanent_deletion_leaves_link_targets_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, doomed) = (dir.path().join("kept"), dir.path().join("doomed"));
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("file"), "keep me").unwrap();
        fs::create_dir(&doomed).unwrap();
        fs::write(doomed.join("file"), "x").unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([doomed.join("link"), kept.clone()])
            .output()
            .unwrap();
        assert!(made.status.success());

        let results = delete(std::slice::from_ref(&doomed), Method::Permanent, Owner(0));
        assert_eq!(results, [Ok(())]);
        assert!(!doomed.exists());
        assert_eq!(fs::read_to_string(kept.join("file")).unwrap(), "keep me");
    }

    #[test]
    fn deleting_something_missing_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = [dir.path().join("missing")];
        for method in [Method::Permanent, Method::RecycleBin] {
            assert!(delete(&missing, method, Owner(0))[0].is_err());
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
        let refused = PathBuf::from(env::var_os("SystemRoot").unwrap()).join("diskah test missing");
        let paths = [file("a"), dir.path().join("missing"), refused.clone(), file("b")];
        let results = delete(&paths, Method::Permanent, Owner(0));
        let worked: Vec<bool> = results.iter().map(Result::is_ok).collect();
        assert_eq!(worked, [true, false, false, true]);
        assert_eq!(results[2], Err(refusal(&refused).unwrap().to_owned()));
        assert!(!paths[0].exists() && !paths[3].exists());
    }

    /// Leaves a few tiny files in the Recycle Bin, so it only runs when asked for.
    #[test]
    #[ignore = "uses the real Recycle Bin"]
    fn recycling_moves_everything_to_the_bin_except_what_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(format!("diskah test - safe to delete {name}"));
        let paths = [path("1.txt"), path("missing"), path("folder"), path("2.txt")];
        fs::write(&paths[0], "diskah test").unwrap();
        fs::create_dir(&paths[2]).unwrap();
        fs::write(paths[2].join("3.txt"), "diskah test").unwrap();
        fs::write(&paths[3], "diskah test").unwrap();
        let kept = path("kept.txt");
        fs::write(&kept, "diskah test").unwrap();

        let results = delete(&paths, Method::RecycleBin, Owner(0));
        let worked: Vec<bool> = results.iter().map(Result::is_ok).collect();
        assert_eq!(worked, [true, false, true, true], "{results:?}");
        assert!(paths.iter().all(|path| !path.exists()));
        assert!(kept.exists());
    }
}
