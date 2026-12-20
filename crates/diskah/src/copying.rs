//! Copying and moving files where the system does not do that by itself, which
//! is everywhere but on Windows.
//!
//! Everything is first copied under another name and gets its own when it is
//! complete. So what is there is never half a file, and nothing that is to be
//! replaced or moved goes away before its replacement or copy is there.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use crate::delete::{is_gone, remove};
use crate::paste::{Done, Job, Problem, Progress, Taken};
use crate::sys::paste::{
    clone_file, copy_link, create_file, create_folder, identity, keep_metadata, make_removable,
    suffix,
};

/// How much is copied before looking whether it should go on.
const PIECE: u64 = 16 << 20;

/// Copies or moves all items. `taken` is for those whose name is taken.
pub fn run(job: &Job, taken: Taken, progress: &Progress) -> Done {
    Copying {
        job,
        taken,
        progress,
        made: HashSet::new(),
        parts: 0,
        problems: Vec::new(),
        rename: |from, to| fs::rename(from, to),
    }
    .run()
}

struct Copying<'a> {
    job: &'a Job,
    taken: Taken,
    progress: &'a Progress,
    /// Where something was put, in lower case. Must not be replaced by anything
    /// else that is being pasted.
    made: HashSet<String>,
    /// How many copies were started, to give each a name until it is complete.
    parts: u32,
    problems: Vec<Problem>,
    /// Within a drive, moving is only that.
    rename: fn(&Path, &Path) -> io::Result<()>,
}

impl Copying<'_> {
    fn run(mut self) -> Done {
        let mut done = Done::default();
        let mut rest = Vec::new();
        // First what takes no time.
        for item in &self.job.items {
            let Some(target) = self.target(item) else { continue };
            if self.progress.is_cancelled() {
                break;
            }
            if !self.job.cut || !is_gone(&target) {
                rest.push((item, target));
                continue;
            }
            match (self.rename)(item, &target) {
                Ok(()) => done.items += 1,
                Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                    rest.push((item, target));
                }
                Err(error) => self.fail(item, &error),
            }
        }
        for (item, _) in &rest {
            self.progress.expect(self.size(item));
        }
        for (item, target) in rest {
            if self.progress.is_cancelled() {
                break;
            }
            let before = self.problems.len();
            if let Err(error) = self.put(item, &target) {
                if self.progress.is_cancelled() {
                    break;
                }
                self.fail(item, &error);
                if self.is_hopeless(&error) {
                    break;
                }
            }
            done.items += usize::from(self.problems.len() == before);
        }
        done.cancelled = self.progress.is_cancelled();
        done.problems = self.problems;
        done
    }

    /// Where to put an item, or None if it is to be left out.
    fn target(&mut self, item: &Path) -> Option<PathBuf> {
        let name = item.file_name()?;
        let folder = &self.job.folder;
        let target = folder.join(name);
        // Two items from different folders can have the same name.
        let is_ours = self.made.contains(&without_case(&target));
        let is_here = item.parent().is_some_and(|parent| identity(parent) == identity(folder));
        let target = if !is_ours && is_gone(&target) {
            target
        } else if is_ours || is_here || self.taken == Taken::KeepBoth {
            let is_dir = fs::symlink_metadata(item).is_ok_and(|meta| meta.is_dir());
            let names = (1..).map(|number| folder.join(numbered(name, is_dir, number)));
            let is_free =
                |path: &PathBuf| is_gone(path) && !self.made.contains(&without_case(path));
            { names }.find(is_free)?
        } else if self.taken == Taken::Replace {
            target
        } else {
            return None;
        };
        self.made.insert(without_case(&target));
        Some(target)
    }

    /// What there is to copy, in bytes.
    fn size(&self, path: &Path) -> u64 {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() && !self.progress.is_cancelled() => {
                let entries = fs::read_dir(path).into_iter().flatten().flatten();
                entries.map(|entry| self.size(&entry.path())).sum()
            }
            Ok(meta) if meta.is_file() => meta.len(),
            _ => 0,
        }
    }

    /// Copies or moves `from` to become `to`, in place of a file that is there,
    /// or together with a folder that is there.
    fn put(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let source = fs::symlink_metadata(from)?;
        if !is_gone(to) {
            let target = fs::symlink_metadata(to)?;
            let any_link = source.is_symlink() || target.is_symlink();
            if !any_link && identity(from).is_some_and(|id| identity(to) == Some(id)) {
                return Err(io::Error::other("It is the same as the one that is there."));
            }
            match (source.is_dir(), target.is_dir()) {
                (true, true) => return self.put_together(from, to),
                (false, false) => {}
                _ => {
                    let text = "There is a folder with the name of a file, or the other way round.";
                    return Err(io::Error::other(text));
                }
            }
        }
        if self.job.cut {
            match (self.rename)(from, to) {
                Err(error) if error.kind() == ErrorKind::CrossesDevices => {}
                result => return result,
            }
        }
        self.copy_completely(from, &source, to)?;
        if self.job.cut {
            remove(from).map_err(|error| {
                let text = format!("It was copied, but the original could not be removed: {error}");
                io::Error::other(text)
            })?;
        }
        Ok(())
    }

    /// Puts everything in the folder `from` into the folder `to`.
    fn put_together(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let before = self.problems.len();
        for name in names_in(from)? {
            self.check()?;
            let (source, target) = (from.join(&name), to.join(&name));
            // For some drives, names that only differ in case are the same.
            let is_new = self.made.insert(without_case(&target));
            let result = match is_new || is_gone(&target) {
                true => self.put(&source, &target),
                false => Err(io::Error::other("Another one differs only in upper and lower case.")),
            };
            self.go_on_after(result, &source)?;
        }
        if self.job.cut && self.problems.len() == before {
            fs::remove_dir(from)?;
        }
        Ok(())
    }

    /// Makes `to` a copy of `from`, or leaves everything as it was.
    fn copy_completely(&mut self, from: &Path, source: &Metadata, to: &Path) -> io::Result<()> {
        let part = loop {
            self.parts += 1;
            let name = format!(".diskah-{}-{}.part", std::process::id(), self.parts);
            let part = to.with_file_name(name);
            if is_gone(&part) {
                break part;
            }
        };
        let before = self.problems.len();
        let result = self.copy(from, source, &part).and_then(|()| {
            self.check()?;
            if self.job.cut && self.problems.len() > before {
                return Err(io::Error::other("It stays where it is, since parts are missing."));
            }
            fs::rename(&part, to)
        });
        if result.is_err() && !is_gone(&part) && remove(&part).is_err() {
            make_removable(&part);
            // There is nothing else to try.
            let _ = remove(&part);
        }
        result
    }

    /// Copies to a place where nothing is yet. If something in a folder cannot
    /// be copied, it is noted and left out.
    fn copy(&mut self, from: &Path, source: &Metadata, to: &Path) -> io::Result<()> {
        self.check()?;
        if source.is_symlink() {
            return copy_link(from, to);
        }
        if source.is_file() {
            return self.copy_file(from, source, to);
        }
        if !source.is_dir() {
            return Err(io::Error::other("It is not an ordinary file."));
        }
        let names = names_in(from)?;
        create_folder(to)?;
        for name in names {
            let path = from.join(&name);
            let source = fs::symlink_metadata(&path);
            let result = source.and_then(|source| self.copy(&path, &source, &to.join(&name)));
            self.go_on_after(result, &path)?;
        }
        // Not before, since it may say that nothing can be added.
        keep_metadata(from, source, to);
        Ok(())
    }

    fn copy_file(&mut self, from: &Path, source: &Metadata, to: &Path) -> io::Result<()> {
        if clone_file(from, to) {
            self.progress.advance(source.len());
            return Ok(());
        }
        let (original, mut copy) = (File::open(from)?, create_file(to)?);
        loop {
            let copied = io::copy(&mut (&original).take(PIECE), &mut copy)?;
            if copied == 0 {
                break;
            }
            self.progress.advance(copied);
            self.check()?;
        }
        drop(copy);
        keep_metadata(from, source, to);
        Ok(())
    }

    /// Notes an error, or passes it on if the next one would end the same way.
    fn go_on_after(&mut self, result: io::Result<()>, path: &Path) -> io::Result<()> {
        match result {
            Err(error) if self.is_hopeless(&error) => Err(error),
            Err(error) => {
                self.fail(path, &error);
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    fn is_hopeless(&self, error: &io::Error) -> bool {
        use ErrorKind::{QuotaExceeded, ReadOnlyFilesystem, StorageFull};
        self.progress.is_cancelled()
            || matches!(error.kind(), QuotaExceeded | ReadOnlyFilesystem | StorageFull)
    }

    fn check(&self) -> io::Result<()> {
        match self.progress.is_cancelled() {
            true => Err(io::Error::other("Cancelled.")),
            false => Ok(()),
        }
    }

    fn fail(&mut self, path: &Path, error: &io::Error) {
        self.problems.push(Problem { path: path.to_owned(), error: error.to_string() });
    }
}

/// All at once, since moving things away while listing them could hide others.
fn names_in(folder: &Path) -> io::Result<Vec<OsString>> {
    fs::read_dir(folder)?.map(|entry| Ok(entry?.file_name())).collect()
}

fn without_case(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// The name for another copy of something called `name`.
fn numbered(name: &OsStr, is_dir: bool, number: u32) -> OsString {
    let path = Path::new(name);
    let (mut stem, mut extension) = match (path.file_stem(), path.extension()) {
        (Some(stem), Some(extension)) if !is_dir => (stem, extension.to_owned()),
        _ => (name, OsString::new()),
    };
    // Like in `.tar.gz`, which belongs together.
    let inner = Path::new(stem);
    if let (Some(shorter), Some(tar)) = (inner.file_stem(), inner.extension())
        && !is_dir
        && tar.eq_ignore_ascii_case("tar")
    {
        let mut both = tar.to_owned();
        both.push(".");
        both.push(&extension);
        (stem, extension) = (shorter, both);
    }
    let mut numbered = stem.to_owned();
    numbered.push(suffix(number));
    if !extension.is_empty() {
        numbered.push(".");
        numbered.push(extension);
    }
    numbered
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::clipboard::Held;
    use crate::paste::prepare;

    /// Makes files with these contents. A path with a slash at the end is an
    /// empty folder.
    fn files(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let full = dir.path().join(path);
            match path.ends_with('/') {
                true => fs::create_dir_all(full).unwrap(),
                false => {
                    fs::create_dir_all(full.parent().unwrap()).unwrap();
                    fs::write(full, text).unwrap();
                }
            }
        }
        dir
    }

    /// The opposite.
    fn list(folder: &Path) -> Vec<(String, String)> {
        fn add(top: &Path, folder: &Path, found: &mut Vec<(String, String)>) {
            let names = names_in(folder).unwrap();
            let short =
                |path: &Path| path.strip_prefix(top).unwrap().to_str().unwrap().replace('\\', "/");
            if names.is_empty() {
                found.push((short(folder) + "/", String::new()));
            }
            for path in names.iter().map(|name| folder.join(name)) {
                match path.is_dir() {
                    true => add(top, &path, found),
                    false => found.push((short(&path), fs::read_to_string(&path).unwrap())),
                }
            }
        }
        let mut found = Vec::new();
        add(folder, folder, &mut found);
        found.sort();
        found
    }

    fn expect(dir: &tempfile::TempDir, files: &[(&str, &str)]) {
        let mut files: Vec<_> =
            files.iter().map(|&(path, text)| (path.to_owned(), text.to_owned())).collect();
        files.sort();
        assert_eq!(list(dir.path()), files);
    }

    /// Like with the target on another drive, if `far`.
    struct How {
        cut: bool,
        far: bool,
        taken: Taken,
    }

    fn paste(dir: &tempfile::TempDir, items: &[&str], to: &str, how: How) -> Done {
        let How { cut, far, taken } = how;
        let paths = items.iter().map(|item| dir.path().join(item)).collect();
        let job = prepare(&Held { paths, cut }, &dir.path().join(to)).unwrap();
        let progress = Progress::default();
        let mut copying = Copying {
            job: &job,
            taken,
            progress: &progress,
            made: HashSet::new(),
            parts: 0,
            problems: Vec::new(),
            rename: |from, to| fs::rename(from, to),
        };
        if far {
            copying.rename = |_, _| Err(ErrorKind::CrossesDevices.into());
        }
        let done = copying.run();
        if far || !cut {
            let share = progress.share();
            assert!(share.is_none_or(|share| share == 1.0 || !done.problems.is_empty()));
        }
        done
    }

    fn all_ways() -> impl Iterator<Item = (bool, bool)> {
        [(false, false), (true, false), (true, true)].into_iter()
    }

    #[test]
    fn files_and_folders_are_copied_or_moved() {
        for (cut, far) in all_ways() {
            let dir = files(&[("a/x.txt", "1"), ("a/b/y", "22"), ("a/empty/", ""), ("to/", "")]);
            let done = paste(
                &dir,
                &["a/x.txt", "a/b", "a/empty"],
                "to",
                How { cut, far, taken: Taken::Skip },
            );
            assert_eq!((done.items, done.problems.len(), done.cancelled), (3, 0, false));
            let there = [("to/x.txt", "1"), ("to/b/y", "22"), ("to/empty/", "")];
            let left: &[_] = match cut {
                true => &[("a/", "")],
                false => &[("a/x.txt", "1"), ("a/b/y", "22"), ("a/empty/", "")],
            };
            expect(&dir, &[&there, left].concat());
        }
    }

    const CLASH: [(&str, &str); 5] = [
        ("from/x.txt", "new"),
        ("from/dir/both", "new"),
        ("from/dir/other", "new"),
        ("to/x.txt", "old"),
        ("to/dir/both", "old"),
    ];

    #[test]
    fn taken_names_are_skipped_kept_or_replaced() {
        let copy = |name: &str, extension: &str| format!("to/{name}{}{extension}", suffix(1));
        let (second, folder) = (copy("x", ".txt"), copy("dir", ""));
        let (both, other) = (format!("{folder}/both"), format!("{folder}/other"));
        let old = [("to/x.txt", "old"), ("to/dir/both", "old")];
        let kept = [(second.as_str(), "new"), (both.as_str(), "new"), (other.as_str(), "new")];
        let replaced = [("to/x.txt", "new"), ("to/dir/both", "new"), ("to/dir/other", "new")];
        for (cut, far) in all_ways() {
            for (taken, items, there) in [
                (Taken::Skip, 0, &old[..]),
                (Taken::KeepBoth, 2, &[&old[..], &kept].concat()),
                (Taken::Replace, 2, &replaced),
            ] {
                let dir = files(&CLASH);
                let done = paste(&dir, &["from/x.txt", "from/dir"], "to", How { cut, far, taken });
                assert_eq!((done.items, done.problems.len()), (items, 0), "{taken:?}");
                let left: &[_] = match cut && taken != Taken::Skip {
                    true => &[("from/", "")],
                    false => &CLASH[..3],
                };
                expect(&dir, &[there, left].concat());
            }
        }
    }

    #[test]
    fn what_was_just_pasted_is_never_replaced() {
        let all = [("a/x", "1"), ("b/x", "2"), ("to/x", "old")];
        let dir = files(&all);
        let how = How { cut: false, far: false, taken: Taken::Replace };
        assert_eq!(paste(&dir, &["a/x", "b/x"], "to", how).items, 2);
        let second = format!("to/x{}", suffix(1));
        expect(&dir, &[all[0], all[1], ("to/x", "1"), (&second, "2")]);
    }

    #[test]
    fn copies_next_to_the_original_are_numbered() {
        let dir = files(&[("x.tar.gz", "1")]);
        for _ in 0..2 {
            let how = How { cut: false, far: false, taken: Taken::Replace };
            assert_eq!(paste(&dir, &["x.tar.gz"], "", how).items, 1);
        }
        let [first, second] = [1, 2].map(|number| format!("x{}.tar.gz", suffix(number)));
        expect(&dir, &[("x.tar.gz", "1"), (&first, "1"), (&second, "1")]);
    }

    #[test]
    fn names_are_numbered_before_the_extension() {
        for (name, is_dir, expected) in [
            ("photo.JPG", false, ("photo", ".JPG")),
            ("photo.JPG", true, ("photo.JPG", "")),
            ("notes", false, ("notes", "")),
            (".hidden", false, (".hidden", "")),
            ("a.b.tar.xz", false, ("a.b", ".tar.xz")),
            ("data.tar", false, ("data", ".tar")),
        ] {
            let expected = format!("{}{}{}", expected.0, suffix(1), expected.1);
            assert_eq!(numbered(OsStr::new(name), is_dir, 1), *expected);
        }
    }

    #[test]
    fn a_folder_never_replaces_a_file() {
        for (cut, far) in all_ways() {
            let all =
                [("from/x/inside", "1"), ("from/y", "2"), ("to/x", "3"), ("to/y/inside", "4")];
            let dir = files(&all);
            let how = How { cut, far, taken: Taken::Replace };
            let done = paste(&dir, &["from/x", "from/y"], "to", how);
            assert_eq!((done.items, done.problems.len()), (0, 2));
            expect(&dir, &all);
        }
    }

    #[test]
    fn cancelling_leaves_everything_as_it_was() {
        let all = [("from/dir/x", "new"), ("to/", "")];
        let dir = files(&all);
        let path = |name: &str| dir.path().join(name);
        let held = Held { paths: vec![path("from/dir")], cut: true };
        let job = prepare(&held, &path("to")).unwrap();
        let progress = Progress::default();
        progress.cancel();
        let done = run(&job, Taken::Replace, &progress);
        assert!(done.cancelled && done.items == 0 && done.problems.is_empty());
        expect(&dir, &all);

        // In the middle of it.
        let mut copying = Copying {
            job: &job,
            taken: Taken::Skip,
            progress: &progress,
            made: HashSet::new(),
            parts: 0,
            problems: Vec::new(),
            rename: |_, _| unreachable!(),
        };
        let (from, to) = (path("from/dir"), path("to/dir"));
        let source = fs::symlink_metadata(&from).unwrap();
        assert!(copying.copy_completely(&from, &source, &to).is_err());
        expect(&dir, &all);
    }

    #[test]
    #[cfg(unix)]
    fn what_cannot_be_read_is_left_out_of_a_copy_but_keeps_a_folder_from_moving() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for (cut, far) in [(false, false), (true, true)] {
            let dir = files(&[("from/dir/good", "1"), ("from/dir/bad", "2"), ("to/", "")]);
            let path = |name: &str| dir.path().join(name);
            let bad = path("from/dir/bad");
            fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
            symlink("good", path("from/dir/link")).unwrap();
            if File::open(&bad).is_ok() {
                // An administrator can read it anyway.
                return;
            }
            let done = paste(&dir, &["from/dir"], "to", How { cut, far, taken: Taken::Skip });
            assert_eq!((done.items, &done.problems[0].path), (0, &bad));
            fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
            let mut expected = vec![
                ("from/dir/good", "1"),
                ("from/dir/bad", "2"),
                // What the link leads to.
                ("from/dir/link", "1"),
            ];
            match cut {
                true => expected.push(("to/", "")),
                false => expected.extend([("to/dir/good", "1"), ("to/dir/link", "1")]),
            }
            expect(&dir, &expected);
            if !cut {
                assert_eq!(fs::read_link(path("to/dir/link")).unwrap(), Path::new("good"));
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn copies_have_the_dates_and_rights_of_the_original() {
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, SystemTime};
        let dir = files(&[("from/dir/x", "1"), ("to/", "")]);
        let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        for (name, rights) in [("from/dir/x", 0o640), ("from/dir", 0o750)] {
            let path = dir.path().join(name);
            File::open(&path).unwrap().set_modified(date).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(rights)).unwrap();
        }
        let how = How { cut: true, far: true, taken: Taken::Skip };
        assert_eq!(paste(&dir, &["from/dir"], "to", how).items, 1);
        for (name, rights) in [("to/dir/x", 0o640), ("to/dir", 0o750)] {
            let meta = fs::metadata(dir.path().join(name)).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, rights, "{name}");
            assert_eq!(meta.modified().unwrap(), date, "{name}");
        }
    }
}
