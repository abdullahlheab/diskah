//! Which drives Linux shows in which folders.

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    /// A device such as `/dev/sda1`, or something else for drives without one.
    pub source: String,
    pub path: PathBuf,
    /// The kind of filesystem, such as `ext4`.
    pub kind: String,
}

/// Everything that is mounted at the moment. Says nothing if the system does
/// not tell.
pub fn mounts() -> Vec<Mount> {
    let mut mounts: Vec<Mount> = Vec::new();
    for mount in parse(&fs::read("/proc/self/mounts").unwrap_or_default()) {
        // Only the last of several in the same folder can be seen.
        mounts.retain(|earlier| earlier.path != mount.path);
        mounts.push(mount);
    }
    mounts
}

fn parse(text: &[u8]) -> impl Iterator<Item = Mount> {
    text.split(|&byte| byte == b'\n').filter_map(|line| {
        let mut fields = line.split(|&byte| byte == b' ').map(unescape);
        Some(Mount {
            source: String::from_utf8_lossy(&fields.next()?).into_owned(),
            path: PathBuf::from(OsString::from_vec(fields.next()?)),
            kind: String::from_utf8_lossy(&fields.next()?).into_owned(),
        })
    })
}

/// Spaces and the like are written as a backslash and three octal digits.
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, after)) = rest.split_first() {
        let digits = after.get(..3).filter(|_| byte == b'\\');
        let code = digits
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        plain.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounts_are_read_with_odd_names() {
        let text = br"/dev/sda2 / ext4 rw,relatime 0 0
/dev/sdb1 /run/media/me/My\040disk\134 exfat rw 0 0
broken
";
        let mount = |source: &str, path: &str, kind: &str| Mount {
            source: source.to_owned(),
            path: PathBuf::from(path),
            kind: kind.to_owned(),
        };
        let found: Vec<Mount> = parse(text).collect();
        assert_eq!(
            found,
            [
                mount("/dev/sda2", "/", "ext4"),
                mount("/dev/sdb1", r"/run/media/me/My disk\", "exfat"),
            ]
        );
    }

    #[test]
    fn the_root_is_mounted() {
        assert_eq!(mounts().iter().filter(|mount| mount.path == PathBuf::from("/")).count(), 1);
    }
}
