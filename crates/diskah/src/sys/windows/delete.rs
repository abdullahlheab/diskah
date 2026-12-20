//! The Recycle Bin, and what must not be deleted on Windows.

use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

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

use crate::delete::is_gone;

/// The app window, for Windows to attach its own questions to.
#[derive(Clone, Copy)]
pub struct Owner(isize);

impl Owner {
    /// Must be called on the interface thread.
    pub fn current() -> Self {
        // SAFETY: no arguments, no preconditions.
        Self(unsafe { GetActiveWindow() }.0 as isize)
    }

    /// None if the app had no active window.
    pub fn window(self) -> Option<HWND> {
        (self.0 != 0).then_some(HWND(self.0 as *mut _))
    }
}

/// Runs `work` with COM, which the shell needs. Must be on a thread of our own,
/// and all interfaces must be released when `work` returns.
pub fn with_com<T>(work: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    // SAFETY: balanced with `CoUninitialize`.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let result = work();
        CoUninitialize();
        result
    }
}

/// Recycles all paths that have no error yet, in one go, so that Windows shows
/// one progress window and undoes them together.
pub fn recycle(paths: &[PathBuf], results: &mut [Result<(), String>], owner: Owner) {
    // SAFETY: that is what it is for.
    let ended = with_com(|| unsafe { run_recycling(paths, results, owner) });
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
        if let Some(window) = owner.window() {
            operation.SetOwnerWindow(window)?;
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

/// Where else deleting this here also deletes it, if so.
pub fn synced_with(path: &Path) -> Option<&'static str> {
    let path = Comparable::new(path);
    ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .into_iter()
        .filter_map(env_path)
        .any(|folder| path.is_within(&folder))
        .then_some("OneDrive")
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
            assert_eq!(synced_with(&folder.join("x")), Some("OneDrive"));
        }
        assert_eq!(synced_with(Path::new(r"D:\Games")), None);
    }
}
