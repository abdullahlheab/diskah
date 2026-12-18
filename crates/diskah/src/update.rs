//! Finds newer versions of diskah on GitHub and installs them.
//!
//! The only part of the app that uses the internet, and only when asked to.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::{fs, io, mem};

use diskah_core::format_size;
use eframe::egui::{Align, Layout, RichText, Ui};
use windows::Data::Json::JsonObject;
use windows::Foundation::Uri;
use windows::Security::Cryptography::Core::{HashAlgorithmNames, HashAlgorithmProvider};
use windows::Security::Cryptography::CryptographicBuffer;
use windows::Storage::Streams::{Buffer, DataReader, InputStreamOptions};
use windows::Web::Http::Filters::{
    HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior,
};
use windows::Web::Http::{HttpClient, HttpCompletionOption, HttpStatusCode};
use windows::core::{HSTRING, h};

use crate::home::usage_bar;
use crate::task::Task;
use crate::theme;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/abdullahlheab/diskah/releases/latest";
/// What the release workflow calls the installer.
const INSTALLER: &str = "diskah-setup.exe";
/// Far more than an answer about a release takes.
const MAX_ANSWER: u64 = 4 << 20;

const UNREADABLE: &str = "GitHub's answer could not be understood. Please try again later.";

/// Major, minor, patch. Compares the way versions should.
type Version = [u32; 3];

/// A version that can be installed.
#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: Version,
    /// Page that says what is new.
    page: String,
    installer: String,
    size: u64,
    sha256: String,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking(Task<Result<Option<Release>, String>>),
    Newest,
    Available(Release),
    Downloading {
        release: Release,
        done: Arc<AtomicU64>,
        task: Task<Result<Vec<u8>, String>>,
    },
    Downloaded(Vec<u8>),
    Failed(String),
}

/// Looking for, and getting, a newer version.
pub struct Updates {
    source: String,
    state: State,
}

impl Default for Updates {
    fn default() -> Self {
        Self { source: LATEST.to_owned(), state: State::Idle }
    }
}

impl Updates {
    /// Two rows for the settings, always equally tall.
    pub fn show(&mut self, ui: &mut Ui) {
        self.pick_up();
        let palette = theme::palette(ui);
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.label(format!("Version {VERSION}"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &self.state {
                State::Idle | State::Newest | State::Failed(_) => {
                    clicked = ui.button("Check for updates").clicked();
                }
                State::Available(_) => clicked = ui.button("Update and restart").clicked(),
                State::Checking(_) => {
                    ui.spinner();
                }
                State::Downloading { release, done, .. } => {
                    let share = done.load(Ordering::Relaxed) as f32 / release.size.max(1) as f32;
                    ui.set_max_width(160.0);
                    usage_bar(ui, share, 6.0);
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                State::Downloaded(_) => {}
            });
        });

        let soft = |text: String| RichText::new(text).small().color(palette.ink_soft);
        ui.horizontal(|ui| match &self.state {
            State::Idle => {
                ui.label(soft("Asks GitHub, and only when you press the button.".to_owned()));
            }
            State::Checking(_) => {
                ui.label(soft("Asking GitHub…".to_owned()));
            }
            State::Newest => {
                ui.label(soft("This is the newest version.".to_owned()));
            }
            State::Available(release) => {
                let [major, minor, patch] = release.version;
                ui.label(soft(format!("Version {major}.{minor}.{patch} is available.")));
                ui.hyperlink_to(RichText::new("What is new").small(), &release.page);
            }
            State::Downloading { release, done, .. } => {
                let done = format_size(done.load(Ordering::Relaxed));
                let size = format_size(release.size);
                ui.label(soft(format!("Downloading, {done} of {size}. Closing this stops it.")));
            }
            State::Downloaded(_) => {
                ui.label(soft("Restarting…".to_owned()));
            }
            State::Failed(error) => {
                ui.label(RichText::new(error).small().color(palette.danger));
            }
        });

        if clicked {
            self.state = match mem::take(&mut self.state) {
                State::Available(release) => {
                    let done = Arc::new(AtomicU64::new(0));
                    let (wanted, counter) = (release.clone(), done.clone());
                    let task = Task::spawn(ui.ctx(), move || download(&wanted, &counter));
                    State::Downloading { release, done, task }
                }
                _ => {
                    let source = self.source.clone();
                    State::Checking(Task::spawn(ui.ctx(), move || newer(&source, VERSION)))
                }
            };
        }
    }

    fn pick_up(&mut self) {
        let next = match &self.state {
            State::Checking(task) => task.poll().map(|found| match found {
                Ok(Some(release)) => State::Available(release),
                Ok(None) => State::Newest,
                Err(error) => State::Failed(error),
            }),
            State::Downloading { task, .. } => task.poll().map(|installer| match installer {
                Ok(installer) => State::Downloaded(installer),
                Err(error) => State::Failed(error),
            }),
            _ => None,
        };
        if let Some(next) = next {
            self.state = next;
        }
    }

    /// The installer, once, as soon as it is there.
    pub fn take_installer(&mut self) -> Option<Vec<u8>> {
        match mem::take(&mut self.state) {
            State::Downloaded(installer) => Some(installer),
            other => {
                self.state = other;
                None
            }
        }
    }

    pub fn fail(&mut self, error: String) {
        self.state = State::Failed(error);
    }

    /// Call when the settings close. An update that then restarts the app out
    /// of nowhere would be a nasty surprise.
    pub fn closed(&mut self) {
        self.state = match mem::take(&mut self.state) {
            State::Downloading { release, .. } => State::Available(release),
            State::Newest | State::Failed(_) | State::Downloaded(_) => State::Idle,
            other => other,
        };
    }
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

/// The latest release, if it is newer than `current`.
fn newer(source: &str, current: &str) -> Result<Option<Release>, String> {
    let answer = get(source, MAX_ANSWER, |_| {})?;
    let answer = String::from_utf8(answer).map_err(|_| UNREADABLE)?;
    let release = read_release(&answer).ok_or(UNREADABLE)?;
    Ok(Some(release).filter(|release| Some(release.version) > version(current)))
}

fn download(release: &Release, done: &AtomicU64) -> Result<Vec<u8>, String> {
    let installer = get(&release.installer, release.size, |n| done.store(n, Ordering::Relaxed))?;
    let intact = installer.len() as u64 == release.size
        && sha256(&installer).is_ok_and(|hash| hash.eq_ignore_ascii_case(&release.sha256));
    if intact {
        Ok(installer)
    } else {
        Err("The download arrived damaged and was thrown away. Please try again.".to_owned())
    }
}

/// `v1.2.3` or `1.2.3`.
fn version(text: &str) -> Option<Version> {
    let mut parts = text.strip_prefix('v').unwrap_or(text).split('.').map(|part| part.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

fn read_release(answer: &str) -> Option<Release> {
    let release = JsonObject::Parse(&answer.into()).ok()?;
    let assets = release.GetNamedArray(h!("assets")).ok()?;
    let installer = (0..assets.Size().ok()?)
        .filter_map(|i| assets.GetObjectAt(i).ok())
        .find(|asset| asset.GetNamedString(h!("name")).is_ok_and(|name| name == INSTALLER))?;
    let text = |object: &JsonObject, name: &HSTRING| {
        object.GetNamedString(name).ok().map(|text| text.to_string_lossy())
    };
    Some(Release {
        version: version(&text(&release, h!("tag_name"))?)?,
        page: text(&release, h!("html_url"))?,
        installer: text(&installer, h!("browser_download_url"))?,
        size: installer.GetNamedNumber(h!("size")).ok()? as u64,
        sha256: text(&installer, h!("digest"))?.strip_prefix("sha256:")?.to_owned(),
    })
}

fn sha256(data: &[u8]) -> windows::core::Result<String> {
    let hash = HashAlgorithmProvider::OpenAlgorithm(&HashAlgorithmNames::Sha256()?)?
        .HashData(&CryptographicBuffer::CreateFromByteArray(data)?)?;
    Ok(CryptographicBuffer::EncodeToHexString(&hash)?.to_string_lossy())
}

/// Fetches `url` using the connection and proxy settings of Windows. Stops
/// after `limit` bytes, and tells `progress` how many have arrived so far.
fn get(url: &str, limit: u64, progress: impl Fn(u64)) -> Result<Vec<u8>, String> {
    const CHUNK: u32 = 64 << 10;
    let fetch = || -> windows::core::Result<(HttpStatusCode, Vec<u8>)> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        // GitHub turns away programs that do not say what they are.
        let name = HSTRING::from(format!("diskah/{VERSION}"));
        client.DefaultRequestHeaders()?.UserAgent()?.ParseAdd(&name)?;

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
    match fetch() {
        Ok((HttpStatusCode::Ok, data)) => Ok(data),
        Ok((HttpStatusCode::NotFound, _)) => Err("There is nothing to download yet.".to_owned()),
        Ok((HttpStatusCode::Forbidden | HttpStatusCode::TooManyRequests, _)) => {
            Err("GitHub wants a break. Please try again in an hour.".to_owned())
        }
        Ok((status, _)) => Err(format!("GitHub answered with error {}.", status.0)),
        Err(_) => Err("GitHub cannot be reached. Is this computer online?".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;
    use eframe::egui;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    const CONTENT: &[u8] = b"not really an installer";

    /// Stands in for GitHub and returns the address to ask for a release.
    fn serve(version: &str, sha256: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answer = format!(
            r#"{{"tag_name": "v{version}", "html_url": "{address}/page", "assets": [
                {{"name": "other.txt", "size": 1, "digest": null}},
                {{"name": "{INSTALLER}", "size": {}, "digest": "sha256:{sha256}",
                  "browser_download_url": "{address}/installer"}}]}}"#,
            CONTENT.len(),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                assert!(request.contains("diskah/"), "{request}");
                let body = match request.split(' ').nth(1).unwrap() {
                    "/latest" => answer.as_bytes(),
                    "/installer" => CONTENT,
                    other => panic!("nobody should ask for {other}"),
                };
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(&[head.as_bytes(), body].concat()).unwrap();
            }
        });
        format!("{address}/latest")
    }

    fn harness(source: String) -> Harness<'static, Updates> {
        let updates = Updates { source, state: State::Idle };
        let harness = Harness::builder()
            .with_size([400.0, 100.0])
            .build_ui_state(|ui, updates: &mut Updates| updates.show(ui), updates);
        theme::install(&harness.ctx);
        harness
    }

    /// Runs frames until `text` shows up.
    fn wait(harness: &mut Harness<'_, Updates>, text: &str) {
        for _ in 0..1500 {
            harness.step();
            if harness.query_by_label_contains(text).is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("\"{text}\" did not show up within 15 seconds");
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert_eq!(version("v1.2.3"), Some([1, 2, 3]));
        assert!(version("0.10.0") > version("0.9.12"));
        assert!(version("v1.0.0") > version("0.99.99"));
        for odd in ["", "v1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta"] {
            assert_eq!(version(odd), None, "{odd}");
        }
        assert!(version(VERSION).is_some());
    }

    #[test]
    fn a_newer_version_is_found_and_downloaded() {
        let mut harness = harness(serve("99.1.0", &sha256(CONTENT).unwrap()));
        harness.run_steps(2);
        assert!(harness.query_by_label_contains(VERSION).is_some());
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "Version 99.1.0 is available");
        assert_eq!(harness.state_mut().take_installer(), None);
        harness.get_by_label("Update and restart").click();
        wait(&mut harness, "Restarting");
        assert_eq!(harness.state_mut().take_installer().as_deref(), Some(CONTENT));
        assert_eq!(harness.state_mut().take_installer(), None);
    }

    #[test]
    fn the_same_or_an_older_version_is_not_offered() {
        for version in [VERSION, "0.0.1"] {
            let mut harness = harness(serve(version, "00"));
            harness.get_by_label("Check for updates").click();
            wait(&mut harness, "newest version");
        }
    }

    #[test]
    fn a_damaged_download_is_thrown_away() {
        let mut harness = harness(serve("99.1.0", &"0".repeat(64)));
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "is available");
        harness.get_by_label("Update and restart").click();
        wait(&mut harness, "damaged");
        assert_eq!(harness.state_mut().take_installer(), None);
        assert!(harness.query_by_label("Check for updates").is_some());
    }

    #[test]
    fn closing_the_settings_stops_the_update() {
        let mut harness = harness(serve("99.1.0", &sha256(CONTENT).unwrap()));
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "is available");
        harness.get_by_label("Update and restart").click();
        harness.step();
        harness.state_mut().closed();
        for _ in 0..30 {
            harness.step();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(harness.state_mut().take_installer(), None);
        assert!(harness.query_by_label("Update and restart").is_some());
    }

    #[test]
    fn being_offline_is_explained() {
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut harness = harness(format!("http://{nobody}/latest"));
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "cannot be reached");
        assert!(harness.query_by_label("Check for updates").is_some());
    }

    #[test]
    fn odd_answers_are_refused() {
        for answer in ["", "[]", "{}", r#"{"tag_name": "v1.0.0", "html_url": "", "assets": []}"#] {
            assert_eq!(read_release(answer), None, "{answer}");
        }
    }

    #[test]
    #[ignore = "downloads the latest release from GitHub"]
    fn the_published_release_can_be_downloaded() {
        let release = newer(LATEST, "0.0.0").unwrap().unwrap();
        println!("{release:?}");
        let done = AtomicU64::new(0);
        let installer = download(&release, &done).unwrap();
        assert!(installer.starts_with(b"MZ"));
        assert_eq!(done.into_inner(), release.size);
    }

    /// Part of `installer/test.ps1`, which checks what happens next.
    #[test]
    #[ignore = "installs diskah on this computer"]
    fn run_the_installer_like_an_update() {
        let path = std::env::var_os("DISKAH_SETUP").expect("DISKAH_SETUP is the installer's path");
        install(&fs::read(path).unwrap()).unwrap();
    }

    #[test]
    fn the_section_keeps_its_height() {
        let height = |state: State| {
            let mut harness = Harness::builder().with_size([400.0, 200.0]).build_ui_state(
                |ui, (updates, height): &mut (Updates, f32)| {
                    *height = ui.scope(|ui| updates.show(ui)).response.rect.height();
                },
                (Updates { source: String::new(), state }, 0.0),
            );
            theme::install(&harness.ctx);
            harness.run_steps(3);
            harness.state().1
        };
        let release = read_release(&format!(
            r#"{{"tag_name": "v99.1.0", "html_url": "x", "assets": [{{"name": "{INSTALLER}",
                "size": 5000000, "digest": "sha256:00", "browser_download_url": "x"}}]}}"#
        ))
        .unwrap();
        let idle = height(State::Idle);
        let ctx = egui::Context::default();
        let task = Task::spawn(&ctx, || {
            std::thread::sleep(Duration::from_secs(5));
            Err(String::new())
        });
        let done = Arc::new(AtomicU64::new(2_000_000));
        let downloading = State::Downloading { release: release.clone(), done, task };
        for state in [State::Newest, State::Available(release), downloading] {
            assert!((height(state) - idle).abs() < 1.0);
        }
    }
}
