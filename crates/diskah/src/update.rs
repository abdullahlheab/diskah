//! Finds newer versions of diskah on GitHub and installs them.
//!
//! The only part of the app that uses the internet, and only when asked to.

use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use diskah_core::format_size;
use eframe::egui::{Align, Layout, OpenUrl, RichText, Ui};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::home::usage_bar;
use crate::sys::update::{INSTALLER, obstacle};
pub use crate::sys::update::{clean_up, install};
use crate::task::Task;
use crate::theme;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST: &str = "https://api.github.com/repos/abdullahlheab/diskah/releases/latest";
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
    Downloaded {
        installer: Vec<u8>,
        /// Whether that has been on the screen, which installing holds up.
        shown: bool,
    },
    Failed(String),
}

/// Looking for, and getting, a newer version.
pub struct Updates {
    source: String,
    state: State,
    /// Why this copy of diskah cannot replace itself, if so.
    obstacle: Option<&'static str>,
}

impl Default for Updates {
    fn default() -> Self {
        Self { source: LATEST.to_owned(), state: State::Idle, obstacle: obstacle() }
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
                State::Available(release) => match self.obstacle {
                    None => clicked = ui.button("Update and restart").clicked(),
                    Some(obstacle) => {
                        if ui.button("Download").on_hover_text(obstacle).clicked() {
                            ui.ctx().open_url(OpenUrl::new_tab(&release.page));
                        }
                    }
                },
                State::Checking(_) => {
                    ui.spinner();
                }
                State::Downloading { release, done, .. } => {
                    let share = done.load(Ordering::Relaxed) as f32 / release.size.max(1) as f32;
                    ui.set_max_width(160.0);
                    usage_bar(ui, share, 6.0);
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                State::Downloaded { .. } => {}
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
            State::Downloaded { .. } => {
                ui.label(soft("Restarting…".to_owned()));
                ui.ctx().request_repaint();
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
        let next = match &mut self.state {
            State::Downloaded { shown, .. } => {
                *shown = true;
                None
            }
            State::Checking(task) => task.poll().map(|found| match found {
                Ok(Some(release)) => State::Available(release),
                Ok(None) => State::Newest,
                Err(error) => State::Failed(error),
            }),
            State::Downloading { task, .. } => task.poll().map(|installer| match installer {
                Ok(installer) => State::Downloaded { installer, shown: false },
                Err(error) => State::Failed(error),
            }),
            _ => None,
        };
        if let Some(next) = next {
            self.state = next;
        }
    }

    /// The installer, once, as soon as it is there and the user can see that.
    pub fn take_installer(&mut self) -> Option<Vec<u8>> {
        match mem::take(&mut self.state) {
            State::Downloaded { installer, shown: true } => Some(installer),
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
            State::Newest | State::Failed(_) | State::Downloaded { .. } => State::Idle,
            other => other,
        };
    }
}

/// The latest release, if it is newer than `current`.
fn newer(source: &str, current: &str) -> Result<Option<Release>, String> {
    let answer = get(source, MAX_ANSWER, |_| {})?;
    let release = read_release(&answer).ok_or(UNREADABLE)?;
    Ok(Some(release).filter(|release| Some(release.version) > version(current)))
}

fn download(release: &Release, done: &AtomicU64) -> Result<Vec<u8>, String> {
    let installer = get(&release.installer, release.size, |n| done.store(n, Ordering::Relaxed))?;
    let intact = installer.len() as u64 == release.size
        && sha256(&installer).eq_ignore_ascii_case(&release.sha256);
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

/// What GitHub says about a release, as far as it matters here.
#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: Option<String>,
}

fn read_release(answer: &[u8]) -> Option<Release> {
    let answer: Answer = serde_json::from_slice(answer).ok()?;
    let installer = answer.assets.into_iter().find(|asset| asset.name == INSTALLER)?;
    Some(Release {
        version: version(&answer.tag_name)?,
        page: answer.html_url,
        installer: installer.browser_download_url?,
        size: installer.size,
        sha256: installer.digest?.strip_prefix("sha256:")?.to_owned(),
    })
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Fetches `url`. Stops after `limit` bytes, and tells `progress` how many
/// have arrived so far.
fn get(url: &str, limit: u64, progress: impl Fn(u64)) -> Result<Vec<u8>, String> {
    // GitHub turns away programs that do not say what they are.
    let name = format!("diskah/{VERSION}");
    match crate::sys::update::get(url, &name, limit, progress) {
        Some((200, data)) => Ok(data),
        Some((404, _)) => Err("There is nothing to download yet.".to_owned()),
        Some((403 | 429, _)) => {
            Err("GitHub wants a break. Please try again in an hour.".to_owned())
        }
        Some((status, _)) => Err(format!("GitHub answered with error {status}.")),
        None => Err("GitHub cannot be reached. Is this computer online?".to_owned()),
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
        let updates = Updates { source, state: State::Idle, obstacle: None };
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
        let mut harness = harness(serve("99.1.0", &sha256(CONTENT)));
        harness.run_steps(2);
        assert!(harness.query_by_label_contains(VERSION).is_some());
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "Version 99.1.0 is available");
        assert_eq!(harness.state_mut().take_installer(), None);
        harness.get_by_label("Update and restart").click();
        wait(&mut harness, "Restarting");
        assert_eq!(harness.state_mut().take_installer(), None, "that was not on screen yet");
        harness.step();
        assert_eq!(harness.state_mut().take_installer().as_deref(), Some(CONTENT));
        assert_eq!(harness.state_mut().take_installer(), None);
    }

    #[test]
    fn a_copy_that_cannot_replace_itself_leads_to_the_download() {
        let mut harness = harness(serve("99.1.0", &sha256(CONTENT)));
        harness.state_mut().obstacle = Some("Move it first.");
        harness.get_by_label("Check for updates").click();
        wait(&mut harness, "Version 99.1.0 is available");
        assert!(harness.query_by_label("Update and restart").is_none());
        harness.get_by_label("Download").click();
        harness.step();
        let commands = &harness.output().platform_output.commands;
        let opens = |command: &egui::OutputCommand| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url.ends_with("/page"));
        assert!(commands.iter().any(opens), "{commands:?}");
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
        let mut harness = harness(serve("99.1.0", &sha256(CONTENT)));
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
            assert_eq!(read_release(answer.as_bytes()), None, "{answer}");
        }
    }

    /// From GitHub's website, since asking for a release is limited to some
    /// times an hour, and build servers share that.
    #[test]
    #[ignore = "downloads a few megabytes from GitHub"]
    fn a_large_file_arrives_in_one_piece() {
        let address = "https://github.com/abdullahlheab/diskah/releases/download/v0.2.0";
        let arrived = AtomicU64::new(0);
        let file = get(&format!("{address}/diskah-setup.exe"), 100 << 20, |count| {
            assert!(arrived.swap(count, Ordering::Relaxed) < count);
        })
        .unwrap();
        assert!(file.starts_with(b"MZ") && file.len() > 1 << 20);
        assert_eq!(arrived.into_inner(), file.len() as u64);
        let missing = get(&format!("{address}/missing"), 100, |_| {});
        assert_eq!(missing, Err("There is nothing to download yet.".to_owned()));
    }

    #[test]
    #[ignore = "downloads the latest release from GitHub"]
    fn the_published_release_can_be_downloaded() {
        let release = newer(LATEST, "0.0.0").unwrap().unwrap();
        println!("{release:?}");
        let done = AtomicU64::new(0);
        let installer = download(&release, &done).unwrap();
        let is_right = match INSTALLER.rsplit_once('.').unwrap().1 {
            "exe" => installer.starts_with(b"MZ"),
            "AppImage" => {
                installer.starts_with(b"\x7fELF") && installer[8..].starts_with(b"AI\x02")
            }
            "dmg" => installer[installer.len() - 512..].starts_with(b"koly"),
            other => panic!("what is .{other}?"),
        };
        assert!(is_right);
        assert_eq!(done.into_inner(), release.size);
    }

    /// Part of the tests in `installer`, which check what happens next.
    #[test]
    #[ignore = "installs diskah on this computer"]
    fn run_the_installer_like_an_update() {
        let path = std::env::var_os("DISKAH_SETUP").expect("DISKAH_SETUP is the installer's path");
        install(&std::fs::read(path).unwrap()).unwrap();
    }

    #[test]
    fn the_section_keeps_its_height() {
        let height = |state: State| {
            let mut harness = Harness::builder().with_size([400.0, 200.0]).build_ui_state(
                |ui, (updates, height): &mut (Updates, f32)| {
                    *height = ui.scope(|ui| updates.show(ui)).response.rect.height();
                },
                (Updates { source: String::new(), state, obstacle: None }, 0.0),
            );
            theme::install(&harness.ctx);
            harness.run_steps(3);
            harness.state().1
        };
        let answer = format!(
            r#"{{"tag_name": "v99.1.0", "html_url": "x", "assets": [{{"name": "{INSTALLER}",
                "size": 5000000, "digest": "sha256:00", "browser_download_url": "x"}}]}}"#
        );
        let release = read_release(answer.as_bytes()).unwrap();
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
