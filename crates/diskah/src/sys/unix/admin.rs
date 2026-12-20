//! There is no usual way to run apps with more rights here. The Finder and
//! systemd would not even open a window for them.

use std::path::Path;

pub fn can_restart() -> bool {
    false
}

pub fn prepare() {}

pub fn restart(_: Option<&Path>) -> Result<bool, String> {
    Err("This is only possible on Windows.".to_owned())
}
