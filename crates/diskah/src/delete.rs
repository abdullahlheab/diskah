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

/// Deletes a file or folder. Blocks, possibly for minutes.
///
/// `Ok` means it is gone. After an error, part of a folder may be gone.
pub fn delete(path: &Path, method: Method, owner: Owner) -> Result<(), String> {
    if let Some(reason) = refusal(path) {
        return Err(reason.to_owned());
    }
    match method {
        Method::RecycleBin => recycle(path, owner)?,
        Method::Permanent => remove(path).map_err(|error| error.to_string())?,
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("Windows reported success, but it is still there.".to_owned()),
    }
}

fn remove(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn recycle(path: &Path, owner: Owner) -> Result<(), String> {
    let run = || -> windows::core::Result<bool> {
        // SAFETY: COM is initialised on this thread by the caller below, and
        // all interfaces are released when this closure returns.
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            if owner.0 != 0 {
                operation.SetOwnerWindow(HWND(owner.0 as *mut _))?;
            }
            // Confirmation already happened. But if the item cannot go to the
            // bin (too big, or a drive without one), Windows would silently
            // erase it, so it must ask about that.
            operation.SetOperationFlags(
                FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING,
            )?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            operation.DeleteItem(&item, None)?;
            operation.PerformOperations()?;
            Ok(operation.GetAnyOperationsAborted()?.as_bool())
        }
    };
    // SAFETY: balanced with `CoUninitialize`, on a thread of our own.
    let aborted = unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            .ok()
            .map_err(|error| error.message())?;
        let result = run();
        CoUninitialize();
        result.map_err(|error| error.message())?
    };
    if aborted { Err("Cancelled.".to_owned()) } else { Ok(()) }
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

        delete(&doomed, Method::Permanent, Owner(0)).unwrap();
        assert!(!doomed.exists());
        assert_eq!(fs::read_to_string(kept.join("file")).unwrap(), "keep me");
    }

    #[test]
    fn deleting_something_missing_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(delete(&missing, Method::Permanent, Owner(0)).is_err());
        assert!(delete(&missing, Method::RecycleBin, Owner(0)).is_err());
    }

    /// Leaves one tiny file in the Recycle Bin, so it only runs when asked for.
    #[test]
    #[ignore = "uses the real Recycle Bin"]
    fn recycling_moves_the_file_to_the_bin() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("diskah test - safe to delete.txt");
        fs::write(&file, "diskah test").unwrap();
        delete(&file, Method::RecycleBin, Owner(0)).unwrap();
        assert!(!file.exists());
    }
}
