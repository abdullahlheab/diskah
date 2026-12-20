use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use diskah_core::{format_count, format_size};
use eframe::egui::{
    self, Align, CornerRadius, Layout, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, WidgetInfo,
};

use crate::app::top_bar;
use crate::drives::Drive;
use crate::scans::{Scans, State};
use crate::settings::Settings;
use crate::sys::admin;
use crate::task::Task;
use crate::theme;

pub enum Action {
    Open(PathBuf),
    OpenSettings,
    /// Start again with administrator rights.
    Administrator,
}

pub type ListDrives = Arc<dyn Fn() -> Vec<Drive> + Send + Sync>;

/// The start screen: pick a drive or folder. Scans the drives meanwhile.
pub struct Home {
    list_drives: ListDrives,
    drives: Vec<Drive>,
    loading: Option<Task<Vec<Drive>>>,
    picking: Option<Task<Option<PathBuf>>>,
    error: Option<String>,
}

impl Home {
    pub fn new(list_drives: ListDrives) -> Self {
        Self { list_drives, drives: Vec::new(), loading: None, picking: None, error: None }
    }

    /// To be called whenever this screen comes up.
    pub fn enter(&mut self, ctx: &egui::Context, error: Option<String>) {
        let list_drives = self.list_drives.clone();
        self.loading = Some(Task::spawn(ctx, move || list_drives()));
        self.error = error;
    }

    /// Shows what went wrong.
    pub fn complain(&mut self, error: String) {
        self.error = Some(error);
    }

    pub fn drive(&self, path: &Path) -> Option<&Drive> {
        self.drives.iter().find(|drive| drive.path == path)
    }

    pub fn show(&mut self, ui: &mut Ui, settings: &Settings, scans: &mut Scans) -> Option<Action> {
        let mut action = None;
        if let Some(drives) = self.loading.as_ref().and_then(Task::poll) {
            scans.start_drives(ui.ctx(), &drives);
            self.drives = drives;
            self.loading = None;
        }
        if scans.any_running() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if let Some(picked) = self.picking.as_ref().and_then(Task::poll) {
            self.picking = None;
            action = picked.map(Action::Open);
        }
        let dropped = ui.ctx().input(|input| {
            let mut paths = input.raw.dropped_files.iter().map(|file| file.path());
            paths.find(|path| path.is_dir()).map(Path::to_owned)
        });
        if let Some(folder) = dropped {
            action = Some(Action::Open(folder));
        }

        top_bar(
            ui,
            |_| {},
            |ui| {
                if ui.button("Settings").clicked() {
                    action = Some(Action::OpenSettings);
                }
            },
        );
        egui::CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_max_width(520.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        self.contents(ui, settings, scans, &mut action);
                    });
                });
            });
        });
        action
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        scans: &Scans,
        action: &mut Option<Action>,
    ) {
        let palette = theme::palette(ui);
        ui.add_space(24.0);
        ui.heading("What is taking up space?");
        ui.label(RichText::new("Pick a drive, or any folder.").color(palette.ink_soft));
        ui.add_space(12.0);

        if let Some(error) = &self.error {
            ui.colored_label(palette.danger, error);
            ui.add_space(8.0);
        }
        if self.loading.is_some() && self.drives.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("Looking for drives…");
            });
        }
        for drive in &self.drives {
            if drive_card(ui, drive, scans.get(&drive.path)) {
                *action = Some(Action::Open(drive.path.clone()));
            }
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let button = |text| egui::Button::new(text).min_size(egui::vec2(140.0, 32.0));
            if ui.add_enabled(self.picking.is_none(), button("Choose a folder…")).clicked() {
                self.picking = Some(Task::spawn(ui.ctx(), || rfd::FileDialog::new().pick_folder()));
            }
            if admin::can_restart() {
                let restart = ui.add(button("Restart as administrator"));
                let hint = "Scans drives faster, sees into protected folders and shows how much \
                            space restore points take.";
                if restart.on_hover_text(hint).clicked() {
                    *action = Some(Action::Administrator);
                }
            }
        });

        let recent: Vec<_> = settings
            .recent
            .iter()
            .filter(|folder| !self.drives.iter().any(|drive| drive.path == **folder))
            .collect();
        if !recent.is_empty() {
            ui.add_space(18.0);
            ui.label(RichText::new("Recent").color(palette.ink_soft));
            for folder in recent {
                let label = egui::Label::new(
                    RichText::new(folder.display().to_string()).color(palette.accent),
                );
                let link = ui.add(label.truncate().sense(Sense::click()));
                if link.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *action = Some(Action::Open(folder.clone()));
                }
            }
        }
    }
}

/// A clickable card with a usage bar and how the scan is doing. Returns whether
/// it was clicked.
fn drive_card(ui: &mut Ui, drive: &Drive, scan: Option<&State>) -> bool {
    let palette = theme::palette(ui);
    let letter = drive.path.display().to_string();
    let letter = letter.trim_end_matches('\\');
    let title = match drive.label.as_str() {
        "" => letter.to_owned(),
        label => format!("{label} ({letter})"),
    };

    let size = egui::vec2(ui.available_width(), 90.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &title));
    let active = response.hovered() || response.has_focus();
    let fill = if active { palette.hover } else { palette.surface };
    let stroke = Stroke::new(1.0, if active { palette.accent } else { palette.line });
    ui.painter().rect(rect, CornerRadius::same(8), fill, stroke, StrokeKind::Inside);

    let inner = rect.shrink2(egui::vec2(14.0, 11.0));
    // A separate Ui, since this space is already taken by the card itself.
    let mut card = ui.new_child(UiBuilder::new().max_rect(inner));
    card.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let free = format!("{} free of {}", format_size(drive.free), format_size(drive.total));
            ui.label(RichText::new(free).color(palette.ink_soft));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
            });
        });
    });
    let share = if drive.total == 0 { 0.0 } else { drive.used() as f32 / drive.total as f32 };
    usage_bar(&mut card, share, 8.0);
    let failed = matches!(scan, Some(State::Failed(_)));
    let color = if failed { palette.danger } else { palette.ink_soft };
    card.add(egui::Label::new(RichText::new(describe(scan)).small().color(color)).truncate());
    ui.add_space(4.0);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn describe(scan: Option<&State>) -> String {
    match scan {
        Some(State::Running(running)) => {
            let files = format_count(running.progress.files());
            match running.share() {
                Some(share) => format!("Scanning… {:.0}%  ·  {files} files", share * 100.0),
                None => format!("Scanning…  ·  {files} files"),
            }
        }
        Some(State::Ready { results, since, .. }) => {
            format!("{} files  ·  scanned {}", format_count(results.files()), ago(since.elapsed()))
        }
        Some(State::Failed(error)) => format!("{error}. Click to try again."),
        Some(State::Stopped) | None => "Click to scan".to_owned(),
    }
}

fn ago(time: Duration) -> String {
    match time.as_secs() / 60 {
        0 => "just now".to_owned(),
        minutes @ 1..60 => format!("{minutes} min ago"),
        minutes => format!("{} h ago", minutes / 60),
    }
}

/// A horizontal bar filled up to `share`, across the available width.
pub fn usage_bar(ui: &mut Ui, share: f32, height: f32) {
    let palette = theme::palette(ui);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let round = CornerRadius::same((height / 2.0) as u8);
    ui.painter().rect_filled(rect, round, palette.line);
    let mut filled = rect;
    filled.set_width(rect.width() * share.clamp(0.0, 1.0));
    if filled.width() >= 1.0 {
        ui.painter().rect_filled(filled, round, palette.accent);
    }
}
