//! What must not be deleted, in the form both systems need it.

use std::fs;
use std::path::{Path, PathBuf};

use super::home;

/// Only Windows asks questions of its own, and needs a window for that.
#[derive(Clone, Copy)]
pub struct Owner;

impl Owner {
    pub fn current() -> Self {
        Self
    }
}

/// Which folders are off limits on a system.
pub struct Rules {
    /// The reason for the first ones.
    pub needed: &'static str,
    /// These and everything in them.
    pub system: &'static [&'static str],
    /// But not what is in these.
    pub except: &'static [&'static str],
    /// Only these themselves, not what is in them.
    pub broad: &'static [&'static str],
    /// The same, seen from the user's own folder.
    pub broad_at_home: &'static [&'static str],
    /// Brings a path into the form used above.
    pub plain: fn(&Path) -> PathBuf,
}

impl Rules {
    /// Why this item must not be deleted from here, if so. `mounted` are the
    /// folders in which drives appear.
    pub fn refusal(
        &self,
        path: &Path,
        mounted: impl IntoIterator<Item = PathBuf>,
    ) -> Option<&'static str> {
        const TOO_BROAD: &str = "This folder is too important to delete as a whole.";

        if path.parent().is_none() {
            return Some("A whole drive cannot be deleted.");
        }
        if is_in_trash(path) {
            return Some("This is in the Trash already. Empty the Trash to free its space.");
        }
        let plain = (self.plain)(path);
        let within = |folder: &&str| plain.starts_with(folder);
        if self.system.iter().any(within) && !self.except.iter().any(within) {
            return Some(self.needed);
        }
        for mounted in mounted {
            let mounted = (self.plain)(&mounted);
            if mounted == plain {
                return Some("A whole drive cannot be deleted.");
            }
            // It would be emptied along with the folder.
            if mounted.starts_with(&plain) {
                return Some("Another drive is connected in here. Disconnect it first.");
            }
        }
        let homes = home().into_iter().flat_map(|home| [fs::canonicalize(&home).ok(), Some(home)]);
        let is_at_home = homes.flatten().map(|home| (self.plain)(&home)).any(|home| {
            home.starts_with(&plain)
                || plain
                    .strip_prefix(&home)
                    .is_ok_and(|rest| self.broad_at_home.iter().any(|f| rest == Path::new(f)))
        });
        if is_at_home || self.broad.iter().any(|folder| plain == Path::new(folder)) {
            return Some(TOO_BROAD);
        }
        None
    }
}

/// Every drive has its own, in a folder with one of a few names.
fn is_in_trash(path: &Path) -> bool {
    path.components().filter_map(|part| part.as_os_str().to_str()).any(|name| {
        let owner = name.strip_prefix(".Trash-");
        matches!(name, ".Trash" | ".Trashes")
            || owner.is_some_and(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: Rules = Rules {
        needed: "needed",
        system: &["/usr", "/run"],
        except: &["/usr/local", "/run/media"],
        broad: &["/usr/local", "/opt"],
        broad_at_home: &["deep/inside"],
        plain: Path::to_owned,
    };

    fn refusal(path: impl AsRef<Path>) -> Option<&'static str> {
        RULES.refusal(path.as_ref(), ["/", "/run/media/me/disk", "/data/x/y"].map(PathBuf::from))
    }

    #[test]
    fn folders_are_refused_for_what_they_are() {
        for path in ["/usr", "/usr/lib/x", "/run/lock"] {
            assert_eq!(refusal(path), Some("needed"), "{path}");
        }
        for path in ["/usr/local", "/opt"] {
            assert!(refusal(path).unwrap().contains("too important"), "{path}");
        }
        for path in ["/", "/data/x/y", "/run/media/me/disk"] {
            assert!(refusal(path).unwrap().contains("whole drive"), "{path}");
        }
        for path in ["/data", "/data/x", "/run/media/me"] {
            assert!(refusal(path).unwrap().contains("Another drive"), "{path}");
        }
        for path in ["/usr/local/x", "/opt/x", "/usrx", "/data/x/y/z", "/data/y"] {
            assert_eq!(refusal(path), None, "{path}");
        }
    }

    #[test]
    fn home_is_refused_with_everything_around_it() {
        let home = fs::canonicalize(home().unwrap()).unwrap();
        for path in home.ancestors().chain([home.join("deep/inside").as_path()]) {
            assert!(refusal(path).is_some(), "{}", path.display());
        }
        for path in ["deep", "deep/inside/x", "Downloads"] {
            assert_eq!(refusal(home.join(path)), None, "{path}");
        }
    }

    #[test]
    fn what_is_in_the_trash_is_left_there() {
        for path in ["/home/me/.Trash/x", "/data/.Trash-1000", "/data/.Trash-1000/files/x"] {
            assert!(refusal(path).unwrap().contains("in the Trash already"), "{path}");
        }
        for path in ["/data/.Trash-", "/data/.Trash-old/x", "/data/Trash/x"] {
            assert_eq!(refusal(path), None, "{path}");
        }
    }
}
