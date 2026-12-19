//! The Trash, and what must not be deleted on macOS.

use std::path::{Path, PathBuf};

use objc2_foundation::{NSFileManager, NSURL};

use super::drives::mounted;
use crate::sys::unix;
pub use crate::sys::unix::delete::Owner;
use crate::sys::unix::delete::Rules;

/// Everything in lower case, since names that differ only in that are the same.
const RULES: Rules = Rules {
    needed: "macOS needs this.",
    system: &[
        "/bin",
        "/cores",
        "/dev",
        "/etc",
        "/home",
        "/library/apple",
        "/private/etc",
        "/private/var/db",
        "/private/var/vm",
        "/sbin",
        "/system",
        "/tmp",
        "/usr",
        "/var",
    ],
    except: &["/usr/local"],
    broad: &[
        "/applications",
        "/library",
        "/library/application support",
        "/opt",
        "/opt/homebrew",
        "/private",
        "/private/tmp",
        "/private/var",
        "/private/var/folders",
        "/private/var/log",
        "/users",
        "/users/shared",
        "/usr/local",
        "/volumes",
    ],
    broad_at_home: &[
        ".config",
        ".gnupg",
        ".ssh",
        "library",
        "library/application support",
        "library/cloudstorage",
        "library/containers",
        "library/group containers",
        "library/keychains",
        "library/mail",
        "library/messages",
        "library/mobile documents",
        "library/mobile documents/com~apple~clouddocs",
        "library/preferences",
    ],
    plain,
};

/// In lower case, and for the system drive without the detours by which some of
/// it can be reached as well.
fn plain(path: &Path) -> PathBuf {
    let path = match path.strip_prefix("/System/Volumes/Data") {
        Ok(rest) => Path::new("/").join(rest),
        Err(_) => path.to_owned(),
    };
    let path = PathBuf::from(path.to_string_lossy().to_lowercase());
    // Links, so what is in them is elsewhere, while they themselves are needed.
    let is_link = |link| path.starts_with(link) && path != Path::new(link);
    if ["/etc", "/tmp", "/var"].into_iter().any(is_link) {
        return Path::new("/private").join(path.strip_prefix("/").unwrap_or(&path));
    }
    path
}

/// Moves all paths that have no error yet to the Trash.
pub fn recycle(paths: &[PathBuf], results: &mut [Result<(), String>], _: Owner) {
    let manager = NSFileManager::defaultManager();
    for (path, result) in paths.iter().zip(results).filter(|(_, r)| r.is_ok()) {
        *result = match NSURL::from_file_path(path) {
            Some(url) => manager
                .trashItemAtURL_resultingItemURL_error(&url, None)
                .map_err(|error| error.localizedDescription().to_string()),
            None => Err("macOS cannot handle this name.".to_owned()),
        };
    }
}

/// Why this item must not be deleted from here, if so.
pub fn refusal(path: &Path) -> Option<&'static str> {
    RULES.refusal(path, mounted())
}

/// Where else deleting this here also deletes it, if so.
pub fn synced_with(path: &Path) -> Option<&'static str> {
    let library = plain(&unix::home()?.join("Library"));
    let path = plain(path);
    if path.starts_with(library.join("mobile documents")) {
        Some("iCloud Drive")
    } else if path.starts_with(library.join("cloudstorage")) {
        Some("the cloud")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_refused() {
        for path in [
            "/System/Library",
            "/usr/bin/env",
            "/private/etc/hosts",
            "/etc/hosts",
            "/LIBRARY/Apple/x",
            "/tmp",
            "/var",
        ] {
            assert_eq!(refusal(Path::new(path)), Some(RULES.needed), "{path}");
        }
        for path in [
            "/",
            "/Applications",
            "/Users",
            "/System/Volumes/Data",
            "/System/Volumes/Data/Library",
            "/private/var",
            "/var/folders",
        ] {
            assert!(refusal(Path::new(path)).is_some(), "{path}");
        }
        for path in [
            "/Applications/Some.app",
            "/Library/Caches/x",
            "/private/var/folders/x",
            "/var/folders/x",
            "/System/Volumes/Data/Users/Shared/x",
            "/usr/local/x",
        ] {
            assert_eq!(refusal(Path::new(path)), None, "{path}");
        }
        let library = unix::home().unwrap().join("Library");
        for name in ["", "Application Support", "Containers", "Mobile Documents"] {
            assert!(refusal(&library.join(name)).is_some(), "{name}");
        }
        for name in ["Caches", "Application Support/Some app", "Containers/x"] {
            assert_eq!(refusal(&library.join(name)), None, "{name}");
        }
    }

    #[test]
    fn synced_folders_are_recognised() {
        let library = unix::home().unwrap().join("Library");
        let synced = |path: &str| synced_with(&library.join(path));
        assert_eq!(synced("Mobile Documents/com~apple~CloudDocs/Video.mov"), Some("iCloud Drive"));
        assert_eq!(synced("CloudStorage/Dropbox/x"), Some("the cloud"));
        assert_eq!(synced("Caches/x"), None);
    }
}
