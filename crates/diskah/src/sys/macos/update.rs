//! Replacing the app with the one in a newer disk image.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

pub use crate::sys::unix::update::get;
use crate::sys::unix::update::start_after_closing;
use crate::sys::unix::{is_writable, run};

/// What the release workflow calls the disk image for this system.
pub const INSTALLER: &str = "diskah-mac.dmg";
/// The app in it.
const APP: &str = "diskah.app";

/// The app this program belongs to, such as `/Applications/diskah.app`.
fn app() -> Option<PathBuf> {
    // In Contents/MacOS.
    let app = env::current_exe().ok()?.ancestors().nth(3)?.to_owned();
    (app.extension() == Some(OsStr::new("app"))).then_some(app)
}

/// Why this copy of diskah cannot replace itself, if so.
pub fn obstacle() -> Option<&'static str> {
    let Some(app) = app() else {
        return Some("Only the app from the download page can update itself.");
    };
    // macOS runs an app from a random place until it has been moved somewhere.
    let is_elsewhere = app.components().any(|part| part.as_os_str() == "AppTranslocation");
    let can_be_replaced = !is_elsewhere && app.parent().is_some_and(is_writable);
    (!can_be_replaced)
        .then_some("Move diskah to the Applications folder first, then it can update itself.")
}

/// Puts the new version in the place of this one, and starts it once this one
/// has closed.
pub fn install(image: &[u8]) -> Result<(), String> {
    let install = || -> io::Result<()> {
        let app = app().ok_or(io::ErrorKind::NotFound)?;
        replace(&app, image)?;
        let open = ["/usr/bin/open", "-n"].map(OsStr::new);
        start_after_closing(|command| command, open.into_iter().chain([app.as_os_str()]))
    };
    install().map_err(|error| match error.kind() {
        io::ErrorKind::PermissionDenied => "macOS did not let diskah replace itself. Please \
                                            download the new version and replace it yourself."
            .to_owned(),
        _ => format!("The update could not be installed: {error}"),
    })
}

/// The old app stays until the new one is complete, and is then set aside,
/// since it is still running.
fn replace(app: &Path, image: &[u8]) -> io::Result<()> {
    let (new, old) = (beside(app, "new"), beside(app, "old"));
    // Copying would add to what is there.
    for leftover in [&new, &old] {
        let _ = fs::remove_dir_all(leftover);
    }
    unpack(image, &new).inspect_err(|_| {
        let _ = fs::remove_dir_all(&new);
    })?;
    fs::rename(app, &old)?;
    fs::rename(&new, app).inspect_err(|_| {
        let _ = fs::rename(&old, app);
    })
}

/// Copies the app in a disk image to `target`.
fn unpack(image: &[u8], target: &Path) -> io::Result<()> {
    clean_up_download();
    let folder = download_folder();
    let (file, content) = (folder.join(INSTALLER), folder.join("content"));
    let copy = || -> io::Result<()> {
        fs::create_dir(&folder)?;
        fs::create_dir(&content)?;
        fs::write(&file, image)?;
        let options = ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"];
        run(Command::new("/usr/bin/hdiutil").args(options).args([&content, &file]))?;
        run(Command::new("/usr/bin/ditto").args([&content.join(APP), target]))
    };
    let copied = copy();
    clean_up_download();
    copied
}

/// Also closes the disk image, should it be open.
fn clean_up_download() {
    let folder = download_folder();
    let content = folder.join("content");
    if content.join(APP).exists() {
        let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(content));
    }
    let _ = fs::remove_dir_all(folder);
}

/// Where the new or old version is kept for a moment.
fn beside(app: &Path, which: &str) -> PathBuf {
    app.with_file_name(format!(".diskah-{which}.app"))
}

fn download_folder() -> PathBuf {
    env::temp_dir().join("diskah-update")
}

/// Deletes what a previous update has left behind.
pub fn clean_up() {
    clean_up_download();
    if let Some(app) = app() {
        for which in ["new", "old"] {
            let _ = fs::remove_dir_all(beside(&app, which));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_version_takes_the_place_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir_all(source.join(APP)).unwrap();
        fs::write(source.join(APP).join("content"), "new").unwrap();
        let image = dir.path().join("image.dmg");
        run(Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-fs", "HFS+", "-srcfolder"])
            .args([&source, &image]))
        .unwrap();

        let place = dir.path().join("place");
        let app = place.join("My diskah.app");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("content"), "old").unwrap();

        // Nothing changes if something is wrong with the download.
        assert!(replace(&app, b"nonsense").is_err());
        assert_eq!(fs::read_to_string(app.join("content")).unwrap(), "old");

        replace(&app, &fs::read(image).unwrap()).unwrap();
        assert_eq!(fs::read_to_string(app.join("content")).unwrap(), "new");
        assert_eq!(fs::read_to_string(beside(&app, "old").join("content")).unwrap(), "old");
        assert!(!beside(&app, "new").exists() && !download_folder().exists());
    }

    #[test]
    fn other_copies_say_why_they_cannot_update() {
        assert!(obstacle().unwrap().contains("Only the app"));
    }
}
