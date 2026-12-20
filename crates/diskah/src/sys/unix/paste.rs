//! What copying and moving files takes on both systems. The work itself is done
//! by `copying`.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::Path;

use super::delete::Owner;
use crate::copying;
use crate::paste::{Done, Job, Progress, Taken};

/// Whether the system shows the progress and asks about names that are taken.
pub const ASKS: bool = false;

/// Two paths lead to the same file or folder if this is the same for both.
pub fn identity(path: &Path) -> Option<(u64, u64)> {
    fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

pub fn transfer(job: &Job, taken: Taken, _: Owner, progress: &Progress) -> Done {
    copying::run(job, taken, progress)
}

/// Nobody else can look into it until it is complete and has the same rights as
/// the original.
pub fn create_file(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
}

pub fn create_folder(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

/// Makes the same link again, so that it leads where the original does if that
/// is a full path.
pub fn copy_link(from: &Path, to: &Path) -> io::Result<()> {
    symlink(fs::read_link(from)?, to)
}

/// Allows everything in `path` to be deleted, which rights copied from
/// elsewhere can prevent.
pub fn make_removable(path: &Path) {
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    // If it does not work, then deleting will say why.
    let _ = fs::set_permissions(path, Permissions::from_mode(0o700));
    for entry in fs::read_dir(path).into_iter().flatten().flatten() {
        make_removable(&entry.path());
    }
}
