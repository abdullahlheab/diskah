// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clipboard;
#[cfg(any(unix, test))]
mod copying;
mod delete;
mod drives;
mod files;
mod history;
mod home;
mod paste;
mod picked;
mod results;
mod scans;
// They show Windows, which most people have.
#[cfg(all(test, windows))]
mod screenshots;
mod search;
mod settings;
mod sys;
mod table;
mod task;
mod theme;
mod treemap;
mod update;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

fn main() -> eframe::Result {
    std::thread::spawn(update::clean_up);
    sys::admin::prepare();
    let folder = std::env::args_os().nth(1).map(PathBuf::from);
    let drives = Arc::new(drives::list);
    let history = history::History::of_this_user();
    // A Mac app brings its icon along, in the shape that fits there.
    let icon = match cfg!(target_os = "macos") {
        true => egui::IconData::default(),
        false => eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
            .expect("the icon is a valid PNG"),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("diskah")
            .with_app_id("diskah")
            .with_icon(icon)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([720.0, 460.0]),
        // These keys are about files, unless a text field is being used.
        clipboard_shortcuts: false,
        ..Default::default()
    };
    eframe::run_native(
        "diskah",
        options,
        Box::new(|cc| {
            let clipboard = Box::new(sys::clipboard::System::default());
            let app = app::App::new(&cc.egui_ctx, cc.storage, drives, history, clipboard, folder);
            Ok(Box::new(app))
        }),
    )
}
