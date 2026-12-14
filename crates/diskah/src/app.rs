use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use diskah_core::{Progress, ScanError, format_count, format_size, scan};
use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::home::{self, Home, usage_bar};
use crate::results::{self, Results};
use crate::settings::{self, Settings};
use crate::task::Task;
use crate::theme;
use crate::{drives, hidden};

pub struct App {
    settings: Settings,
    settings_open: bool,
    screen: Screen,
}

enum Screen {
    Home(Home),
    Scanning(Scanning),
    Results(Box<Results>),
}

struct Scanning {
    folder: PathBuf,
    progress: Arc<Progress>,
    /// Known in advance only for whole drives.
    expected: Option<u64>,
    task: Task<Result<Box<Results>, ScanError>>,
}

impl Scanning {
    fn start(ctx: &egui::Context, folder: PathBuf) -> Self {
        let progress = Arc::new(Progress::default());
        let task = Task::spawn(ctx, {
            let (folder, progress) = (folder.clone(), progress.clone());
            move || {
                let mut scan = scan(&folder, &progress)?;
                if let Some(drive) = drives::at(&folder) {
                    hidden::add(&mut scan, &drive, &progress)?;
                }
                Ok(Box::new(Results::new(scan)))
            }
        });
        let expected = drives::at(&folder).map(|drive| drive.used());
        Self { folder, progress, expected, task }
    }
}

impl App {
    pub fn new(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        folder: Option<PathBuf>,
    ) -> Self {
        theme::install(ctx);
        let settings: Settings =
            storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        ctx.set_theme(settings.theme);
        let mut app =
            Self { settings, settings_open: false, screen: Screen::Home(Home::new(ctx, None)) };
        if let Some(folder) = folder {
            app.scan(ctx, folder);
        }
        app
    }

    fn scan(&mut self, ctx: &egui::Context, folder: PathBuf) {
        self.settings.remember(&folder);
        self.screen = Screen::Scanning(Scanning::start(ctx, folder));
    }

    fn pick_up_results(&mut self, ctx: &egui::Context) {
        let Screen::Scanning(scanning) = &self.screen else { return };
        let Some(result) = scanning.task.poll() else { return };
        self.screen = match result {
            Ok(results) => Screen::Results(results),
            Err(ScanError::Cancelled) => Screen::Home(Home::new(ctx, None)),
            Err(error) => Screen::Home(Home::new(ctx, Some(error.to_string()))),
        };
    }

    fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.pick_up_results(&ctx);
        match &mut self.screen {
            Screen::Home(home) => match home.show(ui, &self.settings) {
                Some(home::Action::Scan(folder)) => self.scan(&ctx, folder),
                Some(home::Action::OpenSettings) => self.settings_open = true,
                None => {}
            },
            Screen::Scanning(scanning) => show_scanning(ui, scanning),
            Screen::Results(results) => match results.show(ui, &self.settings) {
                Some(results::Exit::Home) => self.screen = Screen::Home(Home::new(&ctx, None)),
                Some(results::Exit::Rescan(folder)) => self.scan(&ctx, folder),
                Some(results::Exit::OpenSettings) => self.settings_open = true,
                None => {}
            },
        }
        if self.settings_open {
            self.settings_open = settings::dialog(&ctx, &mut self.settings);
            ctx.set_theme(self.settings.theme);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }
}

fn show_scanning(ui: &mut Ui, scanning: &Scanning) {
    const WIDTH: f32 = 460.0;
    let progress = &scanning.progress;
    ui.ctx().request_repaint_after(Duration::from_millis(50));
    egui::CentralPanel::default().show(ui, |ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.vertical_centered(|ui| {
            ui.set_max_width(WIDTH);
            let soft = theme::palette(ui).ink_soft;
            ui.heading(format!("Scanning {}", scanning.folder.display()));
            ui.add_space(12.0);

            let allocated = progress.allocated();
            match scanning.expected.filter(|&expected| expected > 0) {
                // Hard links make the running total overshoot, so stop short
                // of claiming to be done.
                Some(expected) => {
                    let done = (allocated as f64 / expected as f64).min(0.99) as f32;
                    usage_bar(ui, done, 6.0);
                }
                None => {
                    ui.spinner();
                }
            }
            ui.add_space(8.0);
            ui.label(format!(
                "{} in {} files",
                format_size(allocated),
                format_count(progress.files())
            ));
            let current = progress.current().display().to_string();
            ui.add(egui::Label::new(RichText::new(current).small().color(soft)).truncate());
            ui.add_space(12.0);
            if ui.button("Cancel").clicked() {
                progress.cancel();
            }
        });
    });
}

/// The bar along the top: `left` from the left edge, `right` from the right.
pub fn top_bar(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::new()
        .fill(theme::palette(ui).surface)
        .inner_margin(egui::Margin::symmetric(12, 8));
    egui::Panel::top("top bar").frame(frame).show(ui, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            right(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), left);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    /// Runs frames until `done`, for work that happens on another thread.
    fn wait(harness: &mut Harness<'_, App>, done: impl Fn(&App) -> bool) {
        for _ in 0..500 {
            harness.step();
            if done(harness.state()) {
                harness.run_steps(3);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("nothing happened within 5 seconds");
    }

    fn harness(folder: Option<PathBuf>) -> Harness<'static, App> {
        let harness = Harness::builder().with_size([1100.0, 700.0]).build_ui_state(
            |ui, app: &mut App| app.show(ui),
            App::new(&egui::Context::default(), None, folder),
        );
        theme::install(&harness.ctx);
        harness
    }

    #[test]
    fn scanning_a_folder_leads_to_its_results() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("video.mp4"), vec![1; 300_000]).unwrap();
        let mut harness = harness(Some(dir.path().to_owned()));
        wait(&mut harness, |app| matches!(app.screen, Screen::Results(_)));
        assert!(harness.query_by_label_contains("video.mp4").is_some());
        assert_eq!(harness.state().settings.recent, [dir.path().to_owned()]);
    }

    #[test]
    fn a_folder_that_cannot_be_read_leads_home_with_an_explanation() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(Some(dir.path().join("missing")));
        wait(&mut harness, |app| matches!(app.screen, Screen::Home(_)));
        assert!(harness.query_by_label_contains("cannot read").is_some());
    }

    #[test]
    fn settings_open_and_close() {
        let mut harness = harness(None);
        harness.run_steps(2);
        harness.get_by_label("Settings").click();
        harness.run_steps(3);
        harness.get_by_label("Off").click();
        harness.run_steps(2);
        harness.get_by_label("Done").click();
        harness.run_steps(3);
        assert!(!harness.state().settings_open);
        assert_eq!(harness.state().settings.deleting, settings::Deleting::Off);
    }
}
