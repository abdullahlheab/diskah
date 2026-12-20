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
