//! Platform backends. Each provides the same items: `absolute`, `Folder`, `Volume`
//! and `list` to walk through folders, `correct` and `file_size` for sizes that
//! are listed wrongly, `read_file_table` as a shortcut for whole drives, and
//! `Moment`, `now` and `changes_since` to find out what changed.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{
    Folder, Moment, Volume, absolute, changes_since, correct, file_size, list, now, read_file_table,
};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{
    Folder, Moment, Volume, absolute, changes_since, correct, file_size, list, now, read_file_table,
};
