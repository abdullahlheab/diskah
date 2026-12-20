//! The scans in memory: one for each drive, so that all are ready when wanted,
//! and at most one of some other folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use diskah_core::{Contents, Progress, ScanError, scan};
use eframe::egui;

use crate::drives::{self, Drive};
use crate::history::History;
use crate::results::Results;
use crate::sys::hidden;
use crate::task::Task;

#[derive(Default)]
pub struct Scans {
    entries: Vec<Entry>,
    /// Where they are remembered, if they are.
    history: Option<History>,
}

struct Entry {
    folder: PathBuf,
    /// Unless this is some folder on a drive.
    drive: Option<Drive>,
    state: State,
}

pub enum State {
    Running(Running),
    Ready {
        results: Box<Results>,
        measured: hidden::Measured,
        since: Instant,
    },
    /// On request, so it should not start again by itself.
    Stopped,
    Failed(String),
}

pub struct Running {
    pub progress: Arc<Progress>,
    /// Space in use, known in advance only for whole drives.
    expected: Option<u64>,
    /// What has changed since it was started, which it may have missed.
    changes: Vec<Arc<Contents>>,
    task: Task<Result<(Box<Results>, hidden::Measured), ScanError>>,
}

/// A scan that is about to be replaced by a new one of the same folder.
struct Earlier {
    results: Box<Results>,
    measured: hidden::Measured,
    /// Whether to read everything again, and not only what changed.
    everything: bool,
}

impl Running {
    fn start(
        ctx: &egui::Context,
        folder: PathBuf,
        expected: Option<u64>,
        earlier: Option<Earlier>,
        history: Option<History>,
    ) -> Self {
        let progress = Arc::new(Progress::default());
        let task = Task::spawn(ctx, {
            let progress = progress.clone();
            move || {
                let (mut place, mut measured) = (None, Default::default());
                let mut scan = match earlier {
                    Some(earlier) => {
                        place = Some(earlier.results.place());
                        if earlier.everything || !earlier.results.can_be_updated() {
                            // Two big ones at the same time take a lot of memory.
                            drop(earlier);
                            scan(&folder, &progress)?
                        } else {
                            measured = earlier.measured;
                            earlier.results.scan_again(&progress)?
                        }
                    }
                    None => scan(&folder, &progress)?,
                };
                let drive = drives::at(&folder);
                if let Some(drive) = &drive {
                    measured = hidden::add(&mut scan, drive, &measured, &progress)?;
                }
                let mut results = Results::new(scan);
                if let Some(history) = history {
                    results.remember(history.of(&folder, drive.map(|drive| drive.serial)));
                }
                if let Some(place) = place {
                    results.go_to(place);
                }
                Ok((Box::new(results), measured))
            }
        });
        Self { progress, expected, changes: Vec::new(), task }
    }

    /// How much is done, from 0 to 1.
    pub fn share(&self) -> Option<f32> {
        let expected = self.expected.filter(|&expected| expected > 0)?;
        // Hard links make the running total overshoot, so stop short of
        // claiming to be done.
        Some((self.progress.allocated() as f64 / expected as f64).min(0.99) as f32)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

impl Scans {
    /// Whether and where to remember scans from now on.
    pub fn remember(&mut self, history: Option<History>) {
        self.history = history;
    }

    /// Scans `folder`, instead of any earlier scan of it.
    pub fn start(&mut self, ctx: &egui::Context, folder: PathBuf, drive: Option<Drive>) {
        self.replace(ctx, folder, drive, true);
    }

    /// Scans `folder` again, only looking at what changed unless `everything`
    /// is to be read. The results will show the same place as before.
    pub fn replace(
        &mut self,
        ctx: &egui::Context,
        folder: PathBuf,
        drive: Option<Drive>,
        everything: bool,
    ) {
        let (mut others, mut earlier) = (Vec::new(), None);
        for entry in self.entries.drain(..) {
            if entry.folder != folder {
                others.extend(entry.drive.is_some().then_some(entry));
            } else if let State::Ready { results, measured, .. } = entry.state {
                earlier = Some(Earlier { results, measured, everything });
            }
        }
        self.entries = others;
        let expected = drive.as_ref().map(Drive::used);
        let history = self.history.clone();
        let running = Running::start(ctx, folder.clone(), expected, earlier, history);
        self.entries.push(Entry { folder, drive, state: State::Running(running) });
    }

    /// Scans all `drives` that have not been scanned yet, at the same time, and
    /// forgets everything that is not one of them.
    ///
    /// Network drives are left alone. They can be huge and slow, and other
    /// people may be working on them.
    pub fn start_drives(&mut self, ctx: &egui::Context, drives: &[Drive]) {
        self.entries.retain(|entry| {
            entry.drive.as_ref().is_some_and(|old| drives.iter().any(|drive| drive.is_same(old)))
        });
        for drive in drives {
            if drive.local && self.get(&drive.path).is_none() {
                self.start(ctx, drive.path.clone(), Some(drive.clone()));
            }
        }
    }

    pub fn stop(&mut self, folder: &Path) {
        if let Some(state) = self.get_mut(folder) {
            *state = State::Stopped;
        }
    }

    pub fn get(&self, folder: &Path) -> Option<&State> {
        self.entries.iter().find(|entry| entry.folder == folder).map(|entry| &entry.state)
    }

    pub fn get_mut(&mut self, folder: &Path) -> Option<&mut State> {
        self.entries.iter_mut().find(|entry| entry.folder == folder).map(|entry| &mut entry.state)
    }

    pub fn any_running(&self) -> bool {
        self.entries.iter().any(|entry| matches!(entry.state, State::Running(_)))
    }

    /// Brings all scans up to date with what folders contain by now.
    pub fn take_in(&mut self, changes: Vec<Contents>) {
        for now in changes.into_iter().map(Arc::new) {
            for entry in &mut self.entries {
                match &mut entry.state {
                    State::Running(running) => running.changes.push(now.clone()),
                    State::Ready { results, .. } => results.take_in(now.clone()),
                    State::Stopped | State::Failed(_) => {}
                }
            }
        }
    }

    /// Takes in the scans that have finished.
    pub fn pick_up(&mut self) {
        for entry in &mut self.entries {
            let State::Running(running) = &mut entry.state else { continue };
            let Some(result) = running.task.poll() else { continue };
            let changes = std::mem::take(&mut running.changes);
            entry.state = match result {
                Ok((mut results, measured)) => {
                    changes.into_iter().for_each(|now| results.take_in(now));
                    State::Ready { results, measured, since: Instant::now() }
                }
                Err(ScanError::Cancelled) => State::Stopped,
                Err(error) => State::Failed(error.to_string()),
            };
        }
    }
}
