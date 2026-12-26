//! The clipboard, in the form in which Explorer shares files.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::time::Duration;
use std::{mem, ptr, thread};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES, DragQueryFileW, HDROP};

use crate::clipboard::{Clipboard, Held};

const FILES: u32 = CF_HDROP.0 as u32;

#[derive(Default)]
pub struct System {
    /// What Windows counted when something was last put there from here. It
    /// counts every change by any program.
    ours: Option<u32>,
}

impl Clipboard for System {
    fn put(&mut self, held: &Held) -> Result<(), String> {
        self.ours = None;
        let put = || {
            let files = Memory::new(&list_of_files(&held.paths))?;
            let effect = Memory::new(&effect(held.cut).to_ne_bytes())?;
            let _open = Open::new()?;
            // SAFETY: the clipboard is open, and the formats match the data.
            unsafe {
                EmptyClipboard()?;
                files.hand_over(FILES)?;
                effect.hand_over(effect_format())
            }
        };
        put().map_err(|error: windows::core::Error| error.message())?;
        self.ours = Some(count());
        Ok(())
    }

    fn held(&mut self) -> Option<Held> {
        // SAFETY: no pointers.
        unsafe { IsClipboardFormatAvailable(FILES) }.ok()?;
        let _open = Open::new().ok()?;
        // SAFETY: the clipboard is open for as long as its data is used, and
        // that is what these formats contain.
        let paths = unsafe { read_files(GetClipboardData(FILES).ok()?) };
        // SAFETY: as above.
        let effect =
            unsafe { GetClipboardData(effect_format()).ok().and_then(|data| read_effect(data)) };
        let cut = effect.is_some_and(is_cut);
        (!paths.is_empty()).then_some(Held { paths, cut })
    }

    fn is_unchanged(&mut self) -> bool {
        self.ours == Some(count())
    }

    fn clear(&mut self) {
        if let Ok(_open) = Open::new()
            && self.is_unchanged()
        {
            // SAFETY: the clipboard is open. If it fails, the files stay there,
            // which does no harm.
            let _ = unsafe { EmptyClipboard() };
            self.ours = None;
        }
    }
}

fn count() -> u32 {
    // SAFETY: no arguments, no preconditions.
    unsafe { GetClipboardSequenceNumber() }
}

/// What to do with the files. Windows has no number of its own for this format.
fn effect_format() -> u32 {
    // SAFETY: the name is a constant.
    unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) }
}

/// The same numbers that Explorer uses.
fn effect(cut: bool) -> u32 {
    match cut {
        true => DROPEFFECT_MOVE.0,
        false => DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0,
    }
}

/// If copying is fine as well, that is the safer choice.
fn is_cut(effect: u32) -> bool {
    effect & DROPEFFECT_MOVE.0 != 0 && effect & DROPEFFECT_COPY.0 == 0
}

/// The clipboard while no other program can use it.
struct Open;

impl Open {
    fn new() -> windows::core::Result<Self> {
        const TRIES: usize = 10;
        let mut tries = 0;
        loop {
            // SAFETY: the window belongs to this thread, or is none.
            match unsafe { OpenClipboard(Some(GetActiveWindow())) } {
                Ok(()) => return Ok(Self),
                // Other programs look at each change, but only for a moment.
                Err(_) if tries < TRIES => thread::sleep(Duration::from_millis(10)),
                Err(error) => return Err(error),
            }
            tries += 1;
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it was opened by this thread. There is nothing to do about
        // an error.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Memory in the form the clipboard takes it.
struct Memory(HGLOBAL);

impl Memory {
    fn new(bytes: &[u8]) -> windows::core::Result<Self> {
        // SAFETY: no pointers.
        let memory = Self(unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len())? });
        // SAFETY: the memory has room for `bytes`, and nobody else knows it.
        unsafe {
            let start = GlobalLock(memory.0);
            if start.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            ptr::copy_nonoverlapping(bytes.as_ptr(), start.cast(), bytes.len());
            // Reports an error when nothing goes wrong, too.
            let _ = GlobalUnlock(memory.0);
        }
        Ok(memory)
    }

    /// # Safety
    /// The clipboard must be open, and this must be what `format` says.
    unsafe fn hand_over(self, format: u32) -> windows::core::Result<()> {
        // SAFETY: up to the caller.
        unsafe { SetClipboardData(format, Some(HANDLE(self.0.0)))? };
        // It belongs to Windows now.
        mem::forget(self);
        Ok(())
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: it has not been handed over, so it is still ours.
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

/// A header, then each path with a zero at the end, then another zero.
fn list_of_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = mem::size_of::<DROPFILES>();
    // The rest of it says where the files were dropped, which they were not.
    let mut bytes = vec![0; header];
    bytes[mem::offset_of!(DROPFILES, pFiles)] = header as u8;
    bytes[mem::offset_of!(DROPFILES, fWide)] = 1;
    let units = paths.iter().flat_map(|path| path.as_os_str().encode_wide().chain([0]));
    bytes.extend(units.chain([0]).flat_map(u16::to_ne_bytes));
    bytes
}

/// # Safety
/// `data` must be a list of files that stays there during the call.
unsafe fn read_files(data: HANDLE) -> Vec<PathBuf> {
    let files = HDROP(data.0);
    // SAFETY: up to the caller. The buffer has room for the path and the zero.
    let (count, read) = unsafe {
        (DragQueryFileW(files, u32::MAX, None), |i| {
            let mut path = vec![0; DragQueryFileW(files, i, None) as usize + 1];
            let len = DragQueryFileW(files, i, Some(&mut path)) as usize;
            PathBuf::from(OsString::from_wide(&path[..len]))
        })
    };
    (0..count).map(read).filter(|path| path.is_absolute()).collect()
}

/// # Safety
/// `data` must be global memory that stays there during the call.
unsafe fn read_effect(data: HANDLE) -> Option<u32> {
    let memory = HGLOBAL(data.0);
    // SAFETY: up to the caller, and the size is checked.
    unsafe {
        if GlobalSize(memory) < mem::size_of::<u32>() {
            return None;
        }
        let start = GlobalLock(memory);
        if start.is_null() {
            return None;
        }
        let effect = start.cast::<u32>().read_unaligned();
        let _ = GlobalUnlock(memory);
        Some(effect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::path::Path;
    use std::process::Command;
    use std::time::Instant;
    use std::{env, fs};

    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::Ole::OleInitialize;
    use windows::Win32::System::StationsAndDesktops::{
        CreateDesktopW, CreateWindowStationW, DESKTOP_CONTROL_FLAGS, GetProcessWindowStation,
        SetProcessWindowStation, SetThreadDesktop,
    };
    use windows::Win32::UI::Shell::{
        BHID_SFUIObject, CMF_NORMAL, CMINVOKECOMMANDINFO, IContextMenu, IShellItem,
        SHCreateItemFromParsingName,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, DestroyMenu, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
    };
    use windows::core::{HSTRING, PCSTR, PCWSTR, w};

    /// Tells this program, when a test starts it, that it is on its own.
    const ALONE: &str = "DISKAH_TEST_CLIPBOARD";

    /// Whether this has a clipboard that is not the user's. If not, starts the
    /// test with this name again, where it has one.
    ///
    /// Programs that run in the background have a clipboard of their own, so
    /// this becomes one. All of the program has to, which would be in the way
    /// of other tests.
    fn has_another_clipboard(test: &str) -> bool {
        if env::var_os(ALONE).is_none() {
            let name = format!("sys::windows::clipboard::tests::{test}");
            let mut alone = Command::new(env::current_exe().unwrap());
            let output = alone.args(["--exact", &name]).env(ALONE, "1").output().unwrap();
            let [text, errors] = [output.stdout, output.stderr]
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            assert!(output.status.success() && text.contains("1 passed"), "{text}{errors}");
            return false;
        }
        // SAFETY: nothing else in this program uses windows.
        unsafe {
            let station = CreateWindowStationW(PCWSTR::null(), 0, GENERIC_ALL.0, None).unwrap();
            SetProcessWindowStation(station).unwrap();
            let (name, flags) = (w!("test"), DESKTOP_CONTROL_FLAGS(0));
            let desktop = CreateDesktopW(name, None, None, flags, GENERIC_ALL.0, None).unwrap();
            SetThreadDesktop(desktop).unwrap();
            assert_eq!(GetProcessWindowStation().unwrap(), station);
        }
        true
    }

    #[test]
    fn another_clipboard_takes_and_returns_files() {
        if !has_another_clipboard("another_clipboard_takes_and_returns_files") {
            return;
        }
        let paths: Vec<_> = [r"C:\one.txt", r"D:\Grüße\日本語 🦀"].map(PathBuf::from).into();
        let (mut here, mut elsewhere) = (System::default(), System::default());
        here.clear();
        for cut in [true, false] {
            let held = Held { paths: paths.clone(), cut };
            here.put(&held).unwrap();
            assert_eq!(elsewhere.held(), Some(held));
            assert!(here.is_unchanged() && !elsewhere.is_unchanged());
        }
        elsewhere.clear();
        assert!(here.held().is_some(), "only what was put there from here is cleared");
        here.clear();
        assert_eq!(here.held(), None);

        here.put(&Held { paths: paths.clone(), cut: true }).unwrap();
        let theirs = Held { paths: paths[..1].to_vec(), cut: false };
        elsewhere.put(&theirs).unwrap();
        assert!(!here.is_unchanged());
        here.clear();
        assert_eq!(here.held(), Some(theirs));
    }

    /// Uses a command of Explorer's own menus on `item`, and waits for the result.
    fn explorer(command: &str, item: &Path, is_done: impl Fn() -> bool) {
        let command = CString::new(command).unwrap();
        // SAFETY: the test has prepared this thread for it. The command and the
        // messages outlive the calls that they are for.
        unsafe {
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(item), None).unwrap();
            let menu: IContextMenu = item.BindToHandler(None, &BHID_SFUIObject).unwrap();
            let entries = CreatePopupMenu().unwrap();
            menu.QueryContextMenu(entries, 0, 1, 0x7fff, CMF_NORMAL).ok().unwrap();
            let call = CMINVOKECOMMANDINFO {
                cbSize: mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                lpVerb: PCSTR(command.as_ptr().cast()),
                ..Default::default()
            };
            menu.InvokeCommand(&call).unwrap();
            let end = Instant::now() + Duration::from_secs(20);
            while !is_done() {
                assert!(Instant::now() < end, "{command:?} takes too long");
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                thread::sleep(Duration::from_millis(10));
            }
            DestroyMenu(entries).unwrap();
        }
    }

    #[test]
    fn explorer_and_diskah_give_files_to_each_other() {
        if !has_another_clipboard("explorer_and_diskah_give_files_to_each_other") {
            return;
        }
        // SAFETY: this thread has not been prepared in another way.
        unsafe { OleInitialize(None) }.unwrap();
        let dir = tempfile::tempdir().unwrap();
        // Explorer writes shortened names in full.
        let full = fs::canonicalize(dir.path()).unwrap().into_os_string().into_string().unwrap();
        let path = |name: &str| Path::new(full.trim_start_matches(r"\\?\")).join(name);
        let (file, folder) = (path("größe 1.txt"), path("folder"));
        let mut clipboard = System::default();
        for cut in [false, true] {
            fs::write(&file, "text").unwrap();
            fs::create_dir(&folder).unwrap();
            let held = Held { paths: vec![file.clone()], cut };
            clipboard.put(&held).unwrap();
            let pasted = folder.join("größe 1.txt");
            let is_there = || fs::read(&pasted).is_ok_and(|text| text == b"text");
            explorer("paste", &folder, || is_there() && file.exists() != cut);

            fs::write(&file, "text").unwrap();
            clipboard.put(&Held { paths: vec![folder.clone()], cut: false }).unwrap();
            let is_there = || System::default().held().as_ref() == Some(&held);
            explorer(if cut { "cut" } else { "copy" }, &file, is_there);
            assert!(!clipboard.is_unchanged());
            fs::remove_dir_all(&folder).unwrap();
        }
    }

    /// Without the clipboard itself, which belongs to the user.
    #[test]
    fn windows_reads_the_lists_as_they_were_written() {
        let long = format!(r"C:\{}\end", "deep folder\\".repeat(60).trim_end_matches('\\'));
        let paths = [r"C:\one.txt", r"D:\Grüße\日本語 🦀", long.as_str()].map(PathBuf::from);
        for paths in [&paths[..], &paths[..1], &[]] {
            let memory = Memory::new(&list_of_files(paths)).unwrap();
            // SAFETY: the memory has just been filled with such a list.
            assert_eq!(unsafe { read_files(HANDLE(memory.0.0)) }, paths);
        }
    }

    #[test]
    fn cutting_is_told_from_copying() {
        for cut in [true, false] {
            let memory = Memory::new(&effect(cut).to_ne_bytes()).unwrap();
            // SAFETY: the memory is ours.
            let read = unsafe { read_effect(HANDLE(memory.0.0)) };
            assert_eq!(read.map(is_cut), Some(cut));
        }
        // Some programs leave it open.
        assert!(!is_cut(DROPEFFECT_MOVE.0 | DROPEFFECT_COPY.0));
    }
}
