//! Platform backends. Each provides the same four items: `absolute`, `Folder`,
//! `Volume` and `list`.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{Folder, Volume, absolute, list};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(crate) use unix::{Folder, Volume, absolute, list};
