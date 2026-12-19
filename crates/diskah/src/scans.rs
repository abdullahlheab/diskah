//! The scans in memory: one for each drive, so that all are ready when wanted,
//! and at most one of some other folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use diskah_core::{Progress, ScanError, scan};
use eframe::egui;

use crate::drives::{self, Drive};
use crate::results::Results;
use crate::sys::hidden;
use crate::task::Task;

#[derive(Default)]
pub struct Scans(Vec<Entry>);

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
    task: Task<Result<Box<Results>, ScanError>>,
}

impl Running {
    fn start(ctx: &egui::Context, folder: PathBuf, expected: Option<u64>) -> Self {
        let progress = Arc::new(Progress::default());
        let task = Task::spawn(ctx, {
            let progress = progress.clone();
            move || {
                let mut scan = scan(&folder, &progress)?;
                if let Some(drive) = drives::at(&folder) {
                    hidden::add(&mut scan, &drive, &progress)?;
                }
                Ok(Box::new(Results::new(scan)))
            }
        });
        Self { progress, expected, task }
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
    /// Scans `folder`, instead of any earlier scan of it.
    pub fn start(&mut self, ctx: &egui::Context, folder: PathBuf, drive: Option<Drive>) {
        self.0.retain(|entry| entry.drive.is_some() && entry.folder != folder);
        let expected = drive.as_ref().map(Drive::used);
        let state = State::Running(Running::start(ctx, folder.clone(), expected));
        self.0.push(Entry { folder, drive, state });
    }

    /// Scans all `drives` that have not been scanned yet, at the same time, and
    /// forgets everything that is not one of them.
    ///
    /// Network drives are left alone. They can be huge and slow, and other
    /// people may be working on them.
    pub fn start_drives(&mut self, ctx: &egui::Context, drives: &[Drive]) {
        self.0.retain(|entry| {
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
        self.0.iter().find(|entry| entry.folder == folder).map(|entry| &entry.state)
    }

    pub fn get_mut(&mut self, folder: &Path) -> Option<&mut State> {
        self.0.iter_mut().find(|entry| entry.folder == folder).map(|entry| &mut entry.state)
    }

    pub fn any_running(&self) -> bool {
        self.0.iter().any(|entry| matches!(entry.state, State::Running(_)))
    }

    /// Takes in the scans that have finished.
    pub fn pick_up(&mut self) {
        for entry in &mut self.0 {
            let State::Running(running) = &entry.state else { continue };
            let Some(result) = running.task.poll() else { continue };
            entry.state = match result {
                Ok(results) => State::Ready { results, since: Instant::now() },
                Err(ScanError::Cancelled) => State::Stopped,
                Err(error) => State::Failed(error.to_string()),
            };
        }
    }
}
