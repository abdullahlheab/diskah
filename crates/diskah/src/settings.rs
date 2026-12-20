use std::path::{Path, PathBuf};

use diskah_core::Metric;
use eframe::egui::{self, RichText, ThemePreference, Ui};
use serde::{Deserialize, Serialize};

use crate::sys::{BIN, NAME, ON_DISK};
use crate::theme;
use crate::update::Updates;

const MAX_RECENT: usize = 5;

/// What the app may do to files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Deleting {
    /// Never change anything.
    Off,
    #[default]
    RecycleBin,
    RecycleBinAndPermanent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub deleting: Deleting,
    pub metric: Metric,
    pub theme: ThemePreference,
    /// To see later what has changed.
    pub remember_scans: bool,
    /// Last scanned folders, newest first.
    pub recent: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            deleting: Deleting::default(),
            metric: Metric::default(),
            theme: ThemePreference::default(),
            remember_scans: true,
            recent: Vec::new(),
        }
    }
}

impl Settings {
    pub fn remember(&mut self, folder: &Path) {
        self.recent.retain(|recent| recent != folder);
        self.recent.insert(0, folder.to_owned());
        self.recent.truncate(MAX_RECENT);
    }
}

/// Shows the settings dialog. Returns false once it should close.
pub fn dialog(ctx: &egui::Context, settings: &mut Settings, updates: &mut Updates) -> bool {
    let response = theme::modal(ctx, "settings").show(ctx, |ui| {
        ui.set_width(400.0);
        ui.heading("Settings");
        // Leaves room for the heading and the button in a small window.
        let height = ctx.content_rect().height() - 150.0;
        let scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(height)
            // Or else the dialog would grow to its size bit by bit.
            .min_scrolled_height(height);
        scroll.show(ui, |ui| sections(ui, settings, updates));
        ui.add_space(16.0);
        ui.button("Done").clicked()
    });
    !(response.inner || response.should_close())
}

fn sections(ui: &mut Ui, settings: &mut Settings, updates: &mut Updates) {
    section(ui, "Deleting files");
    let deleting = &mut settings.deleting;
    choice(ui, deleting, Deleting::Off, "Off", "Only look. Nothing can be deleted from here.");
    choice(
        ui,
        deleting,
        Deleting::RecycleBin,
        BIN,
        "Deleted items can be restored. Space is freed once it is emptied.",
    );
    choice(
        ui,
        deleting,
        Deleting::RecycleBinAndPermanent,
        &format!("{BIN}, or permanently"),
        "Adds a second option that cannot be undone.",
    );

    section(ui, "Sizes");
    let metric = &mut settings.metric;
    choice(ui, metric, Metric::OnDisk, "Space used on the drive", ON_DISK);
    choice(
        ui,
        metric,
        Metric::Logical,
        "File size",
        "The full length of every file, wherever it is stored.",
    );

    section(ui, "Comparing");
    let soft = theme::palette(ui).ink_soft;
    ui.checkbox(&mut settings.remember_scans, "Remember scans");
    ui.label(
        RichText::new(
            "To see later what has changed. Names and sizes of everything over 1 MB stay on this \
             computer. Turning this off deletes them.",
        )
        .small()
        .color(soft),
    );

    section(ui, "Appearance");
    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut settings.theme,
            ThemePreference::System,
            format!("Same as {NAME}"),
        );
        ui.selectable_value(&mut settings.theme, ThemePreference::Light, "Light");
        ui.selectable_value(&mut settings.theme, ThemePreference::Dark, "Dark");
    });

    section(ui, "Updates");
    updates.show(ui);
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    ui.strong(title);
    ui.add_space(2.0);
}

fn choice<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, label: &str, explanation: &str) {
    let palette = theme::palette(ui);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.visuals_mut().indent_has_left_vline = false;
        if *current == value {
            // The dot alone is easy to miss.
            ui.visuals_mut().widgets.inactive.bg_stroke.color = palette.accent;
            ui.visuals_mut().widgets.inactive.bg_stroke.width = 2.0;
        }
        ui.radio_value(current, value, label);
        ui.indent(label, |ui| {
            ui.label(RichText::new(explanation).small().color(palette.ink_soft));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_folders_are_unique_newest_first_and_limited() {
        let mut settings = Settings::default();
        for folder in ["a", "b", "a", "c", "d", "e", "f"] {
            settings.remember(Path::new(folder));
        }
        assert_eq!(settings.recent, ["f", "e", "d", "c", "a"].map(PathBuf::from));
    }

    #[test]
    fn settings_from_older_versions_get_what_is_new() {
        let old = r#"{"deleting":"Off","recent":["a"]}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.deleting, Deleting::Off);
        assert!(settings.remember_scans);
    }

    #[test]
    fn permanent_deletion_is_opt_in() {
        assert_eq!(Settings::default().deleting, Deleting::RecycleBin);
    }
}
