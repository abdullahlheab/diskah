//! The Trash, and what must not be deleted on Linux.

use std::path::{Path, PathBuf};

use diskah_core::mounts::mounts;

use super::trash;
pub use crate::sys::unix::delete::Owner;
use crate::sys::unix::delete::Rules;

const RULES: Rules = Rules {
    needed: "The system needs this.",
    system: &[
        "/bin",
        "/boot",
        "/dev",
        "/efi",
        "/etc",
        "/lib",
        "/lib32",
        "/lib64",
        "/libx32",
        "/lost+found",
        "/nix",
        "/ostree",
        "/proc",
        "/run",
        "/sbin",
        "/swap.img",
        "/swapfile",
        "/sys",
        "/sysroot",
        "/usr",
        "/var/lib/apt",
        "/var/lib/dpkg",
        "/var/lib/flatpak",
        "/var/lib/pacman",
        "/var/lib/rpm",
        "/var/lib/snapd",
    ],
    except: &["/run/media", "/usr/local"],
    broad: &[
        "/home",
        "/media",
        "/mnt",
        "/opt",
        "/root",
        "/run/media",
        "/snap",
        "/srv",
        "/tmp",
        "/usr/local",
        "/var",
        "/var/cache",
        "/var/home",
        "/var/lib",
        "/var/log",
        "/var/tmp",
    ],
    broad_at_home: &[".config", ".gnupg", ".local", ".local/share", ".local/state", ".ssh"],
    plain: Path::to_owned,
};

/// Moves all paths that have no error yet to the Trash.
pub fn recycle(paths: &[PathBuf], results: &mut [Result<(), String>], _: Owner) {
    for (path, result) in paths.iter().zip(results).filter(|(_, r)| r.is_ok()) {
        *result = trash::put(path);
    }
}

/// Why this item must not be deleted from here, if so.
pub fn refusal(path: &Path) -> Option<&'static str> {
    if trash::home().is_some_and(|trash| path.starts_with(trash)) {
        return Some("This is in the Trash already. Empty the Trash to free its space.");
    }
    RULES.refusal(path, mounts().into_iter().map(|mount| mount.path))
}

/// Where else deleting this here also deletes it, if so. There is no telling.
pub fn synced_with(_: &Path) -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_is_refused() {
        for path in ["/usr/bin/env", "/etc/passwd", "/proc/1", "/boot"] {
            assert_eq!(refusal(Path::new(path)), Some(RULES.needed), "{path}");
        }
        for path in ["/", "/home", "/var", "/usr/local"] {
            assert!(refusal(Path::new(path)).is_some(), "{path}");
        }
        for path in ["/usr/local/missing", "/var/cache/missing", "/srv/missing"] {
            assert_eq!(refusal(Path::new(path)), None, "{path}");
        }
        let trash = trash::home().unwrap();
        assert!(refusal(&trash.join("files/x")).unwrap().contains("in the Trash already"));
    }
}
