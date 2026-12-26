//! The clipboard on macOS and Linux. It has no common way to say that files are
//! to be moved, so other programs always see them as copied.

use std::path::PathBuf;

use crate::clipboard::{Clipboard, Held};

#[derive(Default)]
pub struct System {
    /// Connected when first needed, and then for good: on Linux, what a program
    /// puts there is gone when it disconnects.
    connection: Option<arboard::Clipboard>,
    /// What was last put there from here, in the form it has there. Links in
    /// the paths are resolved, for one.
    ours: Option<Vec<PathBuf>>,
}

impl System {
    fn connection(&mut self) -> Result<&mut arboard::Clipboard, arboard::Error> {
        if self.connection.is_none() {
            self.connection = Some(arboard::Clipboard::new()?);
        }
        self.connection.as_mut().ok_or(arboard::Error::ClipboardNotSupported)
    }

    fn files(&mut self) -> Result<Vec<PathBuf>, arboard::Error> {
        self.connection()?.get().file_list()
    }

    fn put_files(&mut self, paths: &[PathBuf]) -> Result<Vec<PathBuf>, arboard::Error> {
        self.connection()?.set().file_list(paths)?;
        self.files()
    }
}

impl Clipboard for System {
    fn put(&mut self, held: &Held) -> Result<(), String> {
        self.ours = None;
        self.ours = Some(self.put_files(&held.paths).map_err(|error| error.to_string())?);
        Ok(())
    }

    fn held(&mut self) -> Option<Held> {
        let mut paths = self.files().ok()?;
        paths.retain(|path| path.is_absolute());
        (!paths.is_empty()).then_some(Held { paths, cut: false })
    }

    fn is_unchanged(&mut self) -> bool {
        self.ours.is_some() && self.files().ok() == self.ours
    }

    fn clear(&mut self) {
        if self.is_unchanged()
            && let Ok(connection) = self.connection()
        {
            // If it fails, the files stay there, which does no harm.
            let _ = connection.clear();
        }
        self.ours = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::process::{Command, Stdio};

    /// What another program finds on the clipboard.
    fn taken() -> String {
        let mut program = match cfg!(target_os = "macos") {
            true => Command::new("osascript"),
            false => Command::new("xclip"),
        };
        program.args(match cfg!(target_os = "macos") {
            true => ["-e", "POSIX path of (the clipboard as «class furl»)"].as_slice(),
            false => &["-selection", "clipboard", "-target", "text/uri-list", "-out"],
        });
        let output = program.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// Another program copies the file.
    fn give(file: &Path) {
        let script = format!("set the clipboard to POSIX file \"{}\"", file.display());
        let list = file.with_extension("list");
        fs::write(&list, format!("file://{}\r\n", file.display())).unwrap();
        let mut program = match cfg!(target_os = "macos") {
            true => Command::new("osascript"),
            false => Command::new("xclip"),
        };
        match cfg!(target_os = "macos") {
            true => program.args(["-e", &script]),
            false => program
                .args(["-selection", "clipboard", "-target", "text/uri-list", "-in"])
                .arg(list),
        };
        // On Linux it stays, to answer when another program asks.
        assert!(program.stdout(Stdio::null()).status().unwrap().success());
    }

    #[test]
    #[ignore = "uses the real clipboard"]
    fn the_real_clipboard_shares_files_with_other_programs() {
        let dir = tempfile::tempdir().unwrap();
        // The clipboard has no links in its paths.
        let folder = fs::canonicalize(dir.path()).unwrap();
        let (ours, theirs) = (folder.join("größe 1.txt"), folder.join("theirs.txt"));
        for file in [&ours, &theirs] {
            fs::write(file, "text").unwrap();
        }
        let mut clipboard = System::default();
        for cut in [false, true] {
            clipboard.put(&Held { paths: vec![ours.clone()], cut }).unwrap();
            assert!(clipboard.is_unchanged());
            let expected = match cfg!(target_os = "macos") {
                true => ours.display().to_string(),
                false => format!("file://{}/gr%C3%B6%C3%9Fe%201.txt", folder.display()),
            };
            assert_eq!(taken(), expected);
        }

        give(&theirs);
        assert!(!clipboard.is_unchanged());
        let held = Some(Held { paths: vec![theirs], cut: false });
        assert_eq!(clipboard.held(), held);
        clipboard.clear();
        assert_eq!(clipboard.held(), held, "only what was put there from here is cleared");
        clipboard.put(&Held { paths: vec![ours], cut: false }).unwrap();
        clipboard.clear();
        assert_eq!(clipboard.held(), None);
    }
}
