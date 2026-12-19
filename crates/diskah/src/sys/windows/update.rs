//! Downloading with Windows' own means, and running the installer.

use std::path::PathBuf;
use std::process::Command;
use std::{fs, io};

use windows::Foundation::Uri;
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Web::Http::Filters::{
    HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior,
};
use windows::Web::Http::{HttpClient, HttpCompletionOption, HttpStatusCode};
use windows::core::HSTRING;

/// What the release workflow calls the installer for this system.
pub const INSTALLER: &str = "diskah-setup.exe";

/// Why this copy of diskah cannot replace itself, if so.
pub fn obstacle() -> Option<&'static str> {
    None
}

/// Starts the installer, which waits for the app to close and then opens the
/// new version. Returns once it is running.
pub fn install(installer: &[u8]) -> Result<(), String> {
    let start = || -> io::Result<()> {
        clean_up();
        let folder = download_folder();
        fs::create_dir(&folder)?;
        let path = folder.join(INSTALLER);
        fs::write(&path, installer)?;
        // Shows how far it is, but asks nothing. `/relaunch` is our own.
        let quiet = ["/SP-", "/SILENT", "/NORESTART", "/CLOSEAPPLICATIONS", "/relaunch=1"];
        Command::new(path).args(quiet).spawn().map(drop)
    };
    start().map_err(|error| format!("The update could not be started: {error}"))
}

/// Deletes the installer a previous update has left behind.
pub fn clean_up() {
    let _ = fs::remove_dir_all(download_folder());
}

fn download_folder() -> PathBuf {
    std::env::temp_dir().join("diskah-update")
}

/// Fetches `url` using the connection and proxy settings of Windows, and
/// returns the status and what came. `None` if it cannot be reached.
pub fn get(url: &str, name: &str, limit: u64, progress: impl Fn(u64)) -> Option<(i32, Vec<u8>)> {
    const CHUNK: u32 = 64 << 10;
    let fetch = || -> windows::core::Result<(HttpStatusCode, Vec<u8>)> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        client.DefaultRequestHeaders()?.UserAgent()?.ParseAdd(&HSTRING::from(name))?;

        let url = Uri::CreateUri(&url.into())?;
        let response =
            client.GetWithOptionAsync(&url, HttpCompletionOption::ResponseHeadersRead)?.join()?;
        let status = response.StatusCode()?;
        let mut data = Vec::new();
        if status != HttpStatusCode::Ok {
            return Ok((status, data));
        }
        let body = response.Content()?.ReadAsInputStreamAsync()?.join()?;
        let buffer = Buffer::Create(CHUNK)?;
        while data.len() as u64 <= limit {
            let chunk = body.ReadAsync(&buffer, CHUNK, InputStreamOptions::Partial)?.join()?;
            let (start, length) = (data.len(), chunk.Length()? as usize);
            if length == 0 {
                break;
            }
            data.resize(start + length, 0);
            DataReader::FromBuffer(&chunk)?.ReadBytes(&mut data[start..])?;
            progress(data.len() as u64);
        }
        Ok((status, data))
    };
    fetch().ok().map(|(status, data)| (status.0, data))
}
