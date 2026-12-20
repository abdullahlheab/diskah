//! Replacing the AppImage with a newer one.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::detached;
use crate::sys::unix::is_writable;
pub use crate::sys::unix::update::get;
use crate::sys::unix::update::start_after_closing;

/// What the release workflow calls the app for this system.
pub const INSTALLER: &str = match cfg!(target_arch = "aarch64") {
    true => "diskah-linux-aarch64.AppImage",
    false => "diskah-linux-x86_64.AppImage",
};

/// The file this app was started from, if it is an AppImage.
fn app() -> Option<PathBuf> {
    let path = |name| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    // Programs started from some other AppImage see these as well.
    let is_ours = env::current_exe().ok()?.starts_with(fs::canonicalize(path("APPDIR")?).ok()?);
    path("APPIMAGE").filter(|app| is_ours && app.is_file())
}

/// Why this copy of diskah cannot replace itself, if so.
pub fn obstacle() -> Option<&'static str> {
    match app() {
        None => Some("Only the AppImage from the download page can update itself."),
        Some(app) if !app.parent().is_some_and(is_writable) => {
            Some("diskah may not change the folder it is in, so it cannot update itself.")
        }
        Some(_) => None,
    }
}

/// Puts the new version in the place of this one, and starts it once this one
/// has closed.
pub fn install(new: &[u8]) -> Result<(), String> {
    let replace = || -> io::Result<()> {
        let app = app().ok_or(io::ErrorKind::NotFound)?;
        replace(&app, new)?;
        start_after_closing(
            |command| detached(command).env_remove("APPIMAGE").env_remove("APPDIR"),
            [app.as_os_str()],
        )
    };
    replace().map_err(|error| format!("The update could not be installed: {error}"))
}

/// The old file stays until the new one is complete. This app goes on using it
/// until it closes.
fn replace(app: &Path, new: &[u8]) -> io::Result<()> {
    let staged = staged(app);
    let _ = fs::remove_file(&staged);
    let mode = fs::metadata(app)?.permissions().mode() | 0o100;
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&staged)?;
    let result = file
        .write_all(new)
        .and_then(|()| file.set_permissions(PermissionsExt::from_mode(mode & 0o777)))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&staged, app));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

/// Where the new version is written, next to the old one.
fn staged(app: &Path) -> PathBuf {
    let mut name = std::ffi::OsString::from(".");
    name.push(app.file_name().unwrap_or_default());
    name.push(".new");
    app.with_file_name(name)
}

/// Deletes what an interrupted update has left behind.
pub fn clean_up() {
    if let Some(app) = app() {
        let _ = fs::remove_file(staged(&app));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_version_takes_the_place_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("my diskah.AppImage");
        fs::write(&app, "old").unwrap();
        fs::set_permissions(&app, PermissionsExt::from_mode(0o750)).unwrap();
        fs::write(staged(&app), "left behind").unwrap();
        let old = fs::File::open(&app).unwrap();

        replace(&app, b"new").unwrap();
        assert_eq!(fs::read_to_string(&app).unwrap(), "new");
        assert_eq!(fs::metadata(&app).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(io::read_to_string(old).unwrap(), "old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn other_copies_say_why_they_cannot_update() {
        assert!(obstacle().unwrap().contains("Only the AppImage"));
    }
}
