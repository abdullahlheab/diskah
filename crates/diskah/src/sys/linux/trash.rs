//! The Trash the way all desktops on Linux understand it. See
//! <https://specifications.freedesktop.org/trash-spec/latest/>.
//!
//! Nothing is ever copied, overwritten or erased: an item either moves into a
//! Trash on its own drive in one step, or stays where it is.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, mem};

use crate::sys::unix;

/// One place for deleted files.
struct Trash {
    folder: PathBuf,
    /// The top of its drive, unless this is the user's main one. Where things
    /// came from is noted starting here.
    top: Option<PathBuf>,
}

/// The user's main Trash, whether there is one yet or not.
pub fn home() -> Option<PathBuf> {
    let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    let data = data.or_else(|| Some(unix::home()?.join(".local/share")))?;
    Some(data.join("Trash"))
}

/// Moves `path` to the Trash.
pub fn put(path: &Path) -> Result<(), String> {
    let explain = |error: io::Error| error.to_string();
    fs::symlink_metadata(path).map_err(explain)?;
    let folder = path.parent().ok_or("A whole drive cannot be deleted.")?;
    let device = fs::metadata(folder).map_err(explain)?.dev();
    for trash in trashes(folder, device) {
        match trash.take(path) {
            // Parts of a drive can be apart although they look like one.
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {}
            result => return result.map_err(explain),
        }
    }
    Err("There is no Trash on this drive that diskah can use.".to_owned())
}

/// Every Trash that could take something from `folder`, which is on `device`,
/// in order of preference.
fn trashes(folder: &Path, device: u64) -> impl Iterator<Item = Trash> {
    let is_here =
        move |trash: &Trash| fs::metadata(&trash.folder).is_ok_and(|meta| meta.dev() == device);
    let main = home().and_then(|folder| {
        make_folder(&folder, true).ok()?;
        Some(Trash { folder, top: None })
    });
    // Moving within a drive is only possible below the folder it appears in.
    let top = folder
        .ancestors()
        .take_while(|above| fs::metadata(above).is_ok_and(|meta| meta.dev() == device))
        .last()
        .map(Path::to_owned);
    // Only if the main one does not do, since this makes a folder.
    let other = std::iter::once_with(move || at_top(top?)).flatten();
    main.into_iter().chain(other).filter(is_here)
}

/// The user's Trash in the topmost folder of a drive.
fn at_top(top: PathBuf) -> Option<Trash> {
    // SAFETY: no arguments, no preconditions.
    let user = unsafe { libc::geteuid() };
    let shared = top.join(".Trash");
    // Anyone could have made it, to read along or to lead elsewhere.
    let is_safe = fs::symlink_metadata(&shared)
        .is_ok_and(|meta| meta.is_dir() && meta.permissions().mode() & 0o1000 != 0);
    let in_shared = is_safe.then(|| shared.join(user.to_string()));
    let own = top.join(format!(".Trash-{user}"));
    let folder = in_shared.into_iter().chain([own]).find(|folder| {
        make_folder(folder, false).is_ok()
            && fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir() && meta.uid() == user)
    })?;
    Some(Trash { folder, top: Some(top) })
}

/// Makes a folder for nobody else to look into, unless there is one.
fn make_folder(path: &Path, with_parents: bool) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).recursive(with_parents).create(path) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

impl Trash {
    fn take(&self, path: &Path) -> io::Result<()> {
        let (files, notes) = (self.folder.join("files"), self.folder.join("info"));
        make_folder(&files, false)?;
        make_folder(&notes, false)?;
        let note = self.note(path);
        let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
        for number in 1.. {
            let name = numbered(name, number);
            let target = files.join(&name);
            let mut note_path = notes.join(&name).into_os_string();
            note_path.push(".trashinfo");
            // Making the note first is what reserves the name.
            let mut file = match OpenOptions::new().write(true).create_new(true).open(&note_path) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                file => file?,
            };
            let is_free = || match fs::symlink_metadata(&target) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
                other => other.map(|_| false),
            };
            let moved = file.write_all(note.as_bytes()).and_then(|()| is_free()).and_then(|free| {
                if free {
                    fs::rename(path, &target)?;
                }
                Ok(free)
            });
            match moved {
                Ok(true) => return Ok(()),
                // Left behind without a note by some other program.
                Ok(false) => fs::remove_file(&note_path)?,
                Err(error) => {
                    let _ = fs::remove_file(&note_path);
                    return Err(error);
                }
            }
        }
        unreachable!("there is always another number")
    }

    /// What it takes to put an item back.
    fn note(&self, path: &Path) -> String {
        let from = self.top.as_ref().and_then(|top| path.strip_prefix(top).ok()).unwrap_or(path);
        let from = unix::percent_encode(from.as_os_str());
        format!("[Trash Info]\nPath={from}\nDeletionDate={}\n", now())
    }
}

/// The name for the Trash, if that many items of the same name are there.
fn numbered(name: &OsStr, number: u32) -> OsString {
    // Leaves room for the number and for `.trashinfo`. The note has it in full.
    const LONGEST: usize = 220;
    let mut bytes = name.as_bytes();
    if bytes.len() > LONGEST {
        let is_start = |&at: &usize| bytes[at] & 0b1100_0000 != 0b1000_0000;
        let end = (LONGEST - 4..=LONGEST).rev().find(is_start).unwrap_or(LONGEST);
        bytes = &bytes[..end];
    }
    let mut name = OsString::from_vec(bytes.to_vec());
    if number > 1 {
        name.push(format!(".{number}"));
    }
    name
}

/// The local time, such as `2026-01-31T18:05:00`.
fn now() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    // SAFETY: zeros are valid for this type, and both pointers are valid.
    let time = unsafe {
        let mut time: libc::tm = mem::zeroed();
        libc::localtime_r(&(seconds as libc::time_t), &mut time);
        time
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.tm_year + 1900,
        time.tm_mon + 1,
        time.tm_mday,
        time.tm_hour,
        time.tm_min,
        time.tm_sec
    )
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A folder with a Trash of its own, so that the user's is left alone.
    struct Place {
        dir: tempfile::TempDir,
        trash: Trash,
    }

    impl Place {
        fn new(top: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("Trash");
            fs::create_dir(&folder).unwrap();
            let top = top.then(|| dir.path().to_owned());
            Self { dir, trash: Trash { folder, top } }
        }

        fn file(&self, name: &str, content: &str) -> PathBuf {
            let path = self.dir.path().join(name);
            fs::write(&path, content).unwrap();
            path
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.trash.folder.join(path)).unwrap()
        }

        fn count(&self, folder: &str) -> usize {
            fs::read_dir(self.trash.folder.join(folder)).unwrap().count()
        }
    }

    #[test]
    fn files_are_moved_with_a_note_of_where_they_were() {
        let place = Place::new(false);
        let path = place.file("50% ä.txt", "content");
        place.trash.take(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(place.read("files/50% ä.txt"), "content");
        let note = place.read("info/50% ä.txt.trashinfo");
        let lines: Vec<&str> = note.lines().collect();
        let folder = place.dir.path().display();
        assert_eq!(lines[..2], ["[Trash Info]", &format!("Path={folder}/50%25%20%C3%A4.txt")]);
        let date = lines[2].strip_prefix("DeletionDate=").unwrap();
        assert_eq!(date.len(), "2026-01-31T18:05:00".len());
        assert!(date.starts_with("20") && date.as_bytes()[10] == b'T');
    }

    #[test]
    fn on_other_drives_the_note_starts_at_the_top() {
        let place = Place::new(true);
        place.trash.take(&place.file("a", "")).unwrap();
        assert!(place.read("info/a.trashinfo").contains("\nPath=a\n"));
    }

    #[test]
    fn nothing_in_the_trash_is_overwritten() {
        let place = Place::new(false);
        for content in ["first", "second", "third"] {
            place.trash.take(&place.file("same", content)).unwrap();
        }
        // This one has no note.
        fs::write(place.trash.folder.join("files/same.4"), "stray").unwrap();
        fs::create_dir(place.trash.folder.join("files/same.5")).unwrap();
        place.trash.take(&place.file("same", "fourth")).unwrap();
        for (name, content) in [
            ("same", "first"),
            ("same.2", "second"),
            ("same.3", "third"),
            ("same.4", "stray"),
            ("same.6", "fourth"),
        ] {
            assert_eq!(place.read(&format!("files/{name}")), content);
        }
        assert_eq!((place.count("files"), place.count("info")), (6, 4));
    }

    #[test]
    fn links_are_moved_but_not_what_they_lead_to() {
        let place = Place::new(false);
        let kept = place.file("kept", "x");
        let link = place.dir.path().join("link");
        symlink(&kept, &link).unwrap();
        place.trash.take(&link).unwrap();
        assert!(kept.exists() && fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_link(place.trash.folder.join("files/link")).unwrap(), kept);
    }

    #[test]
    fn very_long_names_fit() {
        let place = Place::new(false);
        // 255 bytes, as long as they can be.
        let name = "ä".repeat(127) + "x";
        for _ in 0..2 {
            place.trash.take(&place.file(&name, "")).unwrap();
        }
        assert_eq!(place.count("info"), 2);
        let found: Vec<_> = fs::read_dir(place.trash.folder.join("files")).unwrap().collect();
        assert!(found.iter().all(|file| file.as_ref().unwrap().file_name().to_str().is_some()));
    }

    #[test]
    fn after_a_failure_no_note_is_left() {
        let place = Place::new(false);
        // It cannot go into itself.
        assert!(place.trash.take(place.dir.path()).is_err());
        assert!(place.trash.take(&place.dir.path().join("missing")).is_err());
        assert_eq!((place.count("files"), place.count("info")), (0, 0));
    }

    #[test]
    fn a_trash_that_leads_elsewhere_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().join("top");
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&top).unwrap();
        fs::create_dir(&elsewhere).unwrap();
        // SAFETY: no arguments, no preconditions.
        let user = unsafe { libc::geteuid() };
        let own = top.join(format!(".Trash-{user}"));

        // Not the shared one, since it lacks the sticky bit.
        fs::create_dir(top.join(".Trash")).unwrap();
        assert_eq!(at_top(top.clone()).unwrap().folder, own);
        assert_eq!(fs::metadata(&own).unwrap().permissions().mode() & 0o777, 0o700);

        fs::remove_dir(&own).unwrap();
        symlink(&elsewhere, &own).unwrap();
        assert!(at_top(top.clone()).is_none());

        fs::set_permissions(top.join(".Trash"), PermissionsExt::from_mode(0o1777)).unwrap();
        let shared = top.join(".Trash").join(user.to_string());
        assert_eq!(at_top(top).unwrap().folder, shared);
    }

    /// Needs another drive. `/dev/shm` is one on nearly every system, and empty
    /// after a restart.
    #[test]
    #[ignore = "makes a Trash on another drive"]
    fn another_drive_has_a_trash_of_its_own() {
        let dir = tempfile::tempdir_in("/dev/shm").unwrap();
        let path = dir.path().join("diskah test - safe to delete.txt");
        fs::write(&path, "diskah test").unwrap();
        put(&path).unwrap();
        assert!(!path.exists());
        // SAFETY: no arguments, no preconditions.
        let trash = PathBuf::from(format!("/dev/shm/.Trash-{}", unsafe { libc::geteuid() }));
        let note =
            fs::read_to_string(trash.join("info/diskah test - safe to delete.txt.trashinfo"))
                .unwrap();
        let folder = dir.path().file_name().unwrap().to_str().unwrap();
        let from = format!("\nPath={folder}/diskah%20test%20-%20safe%20to%20delete.txt\n");
        assert!(note.contains(&from), "{note}");
    }
}
