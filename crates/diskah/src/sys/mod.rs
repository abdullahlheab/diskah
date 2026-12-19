//! Everything that differs between Windows, macOS and Linux.
//!
//! Each system provides the same modules, words and functions, which are used
//! from here without asking which system it is.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
/// What the other two share.
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use self::linux::*;
#[cfg(target_os = "macos")]
pub use self::macos::*;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
compile_error!("the diskah app runs on Windows, macOS and Linux; diskah-core builds everywhere");
