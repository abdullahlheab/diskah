// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("the diskah app is Windows-only for now; diskah-core builds everywhere");

mod app;
mod delete;
mod drives;
mod hidden;
mod home;
mod picked;
mod results;
mod scans;
#[cfg(test)]
mod screenshots;
mod settings;
mod shell;
mod task;
mod theme;
mod treemap;
mod update;

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

fn main() -> eframe::Result {
    std::thread::spawn(update::clean_up);
    let folder = std::env::args_os().nth(1).map(PathBuf::from);
    let drives = Arc::new(drives::list);
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("diskah")
            .with_icon(icon.expect("the icon is a valid PNG"))
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([720.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "diskah",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx, cc.storage, drives, folder)))),
    )
}
