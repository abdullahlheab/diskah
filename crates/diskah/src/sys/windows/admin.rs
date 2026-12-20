//! Running with administrator rights, which show more of a drive.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::{env, mem};

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, LUID};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, TOKEN_ACCESS_MASK, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenElevation,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, Result, w};

/// Whether restarting as administrator would show more.
pub fn can_restart() -> bool {
    !is_elevated()
}

/// Makes use of the rights there are. Administrators may read all folders, but
/// only after saying so.
pub fn prepare() {
    let allow = || -> Result<()> {
        let token = Token::open(TOKEN_ADJUST_PRIVILEGES)?;
        let mut id = LUID::default();
        // SAFETY: all pointers are valid for the length of the calls.
        unsafe {
            LookupPrivilegeValueW(PCWSTR::null(), SE_BACKUP_NAME, &mut id)?;
            let privilege = LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED };
            let new = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [privilege] };
            AdjustTokenPrivileges(token.0, false, Some(&new), 0, None, None)
        }
    };
    if is_elevated() {
        // Without it there is just less to see.
        let _ = allow();
    }
}

/// Starts diskah once more as administrator, with `folder` open if there is
/// one. Returns whether the user agreed to it, for which this waits.
pub fn restart(folder: Option<&Path>) -> std::result::Result<bool, String> {
    let start = || -> Result<()> {
        let program = HSTRING::from(env::current_exe()?.as_path());
        let folder = HSTRING::from(folder.map(quoted).unwrap_or_default());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(program.as_ptr()),
            lpParameters: PCWSTR(folder.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: COM is balanced and on a thread of our own. The strings
        // outlive the call.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let result = ShellExecuteExW(&mut info);
            CoUninitialize();
            result
        }
    };
    match start() {
        Ok(()) => Ok(true),
        Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(error) => Err(format!("diskah could not be started: {}", error.message())),
    }
}

/// The way a path has to be written so that the program gets it as it is.
/// Windows allows no quotes in paths, so only the end needs care.
fn quoted(path: &Path) -> OsString {
    let path = path.as_os_str();
    let backslashes = path.to_string_lossy().chars().rev().take_while(|&c| c == '\\').count();
    let mut text = OsString::from("\"");
    text.push(path);
    text.push(OsStr::new(&"\\".repeat(backslashes)));
    text.push("\"");
    text
}

fn is_elevated() -> bool {
    let ask = || -> Result<bool> {
        let token = Token::open(TOKEN_QUERY)?;
        let mut elevation = TOKEN_ELEVATION::default();
        let size = mem::size_of::<TOKEN_ELEVATION>() as u32;
        let out = (&raw mut elevation).cast();
        // SAFETY: the buffer is as large as it says.
        unsafe { GetTokenInformation(token.0, TokenElevation, Some(out), size, &mut 0)? };
        Ok(elevation.TokenIsElevated != 0)
    };
    ask().unwrap_or(false)
}

/// What Windows knows about the rights of this program.
struct Token(HANDLE);

impl Token {
    fn open(access: TOKEN_ACCESS_MASK) -> Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: the handle goes to a valid place, and is closed when dropped.
        unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token)? };
        Ok(Self(token))
    }
}

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: it was opened by us and is not used any more.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::UI::Shell::CommandLineToArgvW;

    use super::*;

    #[test]
    fn paths_reach_the_program_as_they_are() {
        for path in [r"C:\", r"C:\Program Files", r"D:\a b\", r"\\server\share\ü", r"D:\x\\"] {
            let line = HSTRING::from(format!("diskah.exe {}", quoted(path.as_ref()).display()));
            let mut count = 0;
            // SAFETY: the list is read before it is freed.
            let arguments = unsafe {
                let list = CommandLineToArgvW(&line, &mut count);
                let arguments: Vec<_> =
                    (0..count as usize).map(|i| (*list.add(i)).to_string().unwrap()).collect();
                LocalFree(Some(HLOCAL(list.cast())));
                arguments
            };
            assert_eq!(arguments, ["diskah.exe", path]);
        }
    }

    #[test]
    fn rights_are_known_and_can_be_used() {
        assert_eq!(can_restart(), !is_elevated());
        prepare();
    }
}
