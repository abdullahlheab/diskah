//! Pictures for the README, drawn from made-up files so nobody's real folders
//! end up in them:
//!
//! ```text
//! cargo test -p diskah screenshots -- --ignored
//! ```

use std::path::{Path, PathBuf};
use std::time::Duration;

use diskah_core::{Metric, ROOT, Scan, Snapshot, Tree};
use eframe::egui::{Event, Key, Theme, UiBuilder, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::clipboard::fake::Fake;
use crate::files::Files;
use crate::history::{self, DAY, History};
use crate::results::Results;
use crate::settings::Settings;
use crate::sys::{CTRL_HELD, hidden};
use crate::theme;

const GB: f64 = 1e9;

/// Adds `count` files of varied sizes that make up about `total` bytes.
fn add(files: &mut Vec<(String, u64)>, folder: &str, names: &[&str], count: usize, total: f64) {
    // A falling curve with some jitter looks like real folders do.
    let share = |i: usize| {
        let jitter = 0.6 + ((i * 7919 + folder.len() * 104_729) % 997) as f64 / 997.0 * 0.8;
        jitter / (i as f64 + 2.0).powf(0.8)
    };
    let sum: f64 = (0..count).map(share).sum();
    for i in 0..count {
        let name = names[i % names.len()].replace('#', &format!("{:03}", i + 1));
        files.push((format!("{folder}/{name}"), (share(i) / sum * total) as u64));
    }
}

/// Files that are there twice, and what they are copies of.
const COPIES: [(&str, &str); 8] = [
    ("Downloads/ubuntu_002 (1).iso", "Virtual machines/Installers/ubuntu_002.iso"),
    ("Downloads/ubuntu_002 (2).iso", "Virtual machines/Installers/ubuntu_002.iso"),
    ("Downloads/final_003.mp4", "Videos/Exports/final_003.mp4"),
    ("Desktop/To sort/clip_007.mp4", "Videos/Holiday 2025/clip_007.mp4"),
    ("Desktop/To sort/drone_004.mov", "Videos/Holiday 2025/drone_004.mov"),
    ("Desktop/To sort/IMG_011.cr3", "Photos/2024/Mountains/IMG_011.cr3"),
    ("Documents/recording_006 copy.mkv", "Videos/Screen recordings/recording_006.mkv"),
    ("Documents/run_002.parquet", "Projects/simulator/results/run_002.parquet"),
];

fn tree() -> Tree {
    tree_without(&[])
}

/// As it was before anything was in these folders.
fn tree_without(folders: &[&str]) -> Tree {
    let mut files = Vec::new();
    let mut put = |folder: &str, names: &[&str], count, gb: f64| {
        add(&mut files, folder, names, count, gb * GB);
    };
    put("Games/Starfall Odyssey/data", &["world_#.pak", "audio_#.bank"], 46, 92.0);
    put("Games/Starfall Odyssey/bin", &["engine_#.dll", "Starfall.exe"], 14, 1.4);
    put("Games/Kart Legends/content", &["track_#.pak"], 24, 31.0);
    put("Games/Deep Harbor", &["level_#.bundle", "harbor_#.dll"], 30, 18.5);
    put("Videos/Holiday 2025", &["clip_#.mp4", "drone_#.mov"], 38, 64.0);
    put("Videos/Screen recordings", &["recording_#.mkv"], 17, 27.0);
    put("Videos/Exports", &["final_#.mp4"], 9, 12.0);
    put("Photos/2024/Mountains", &["IMG_#.cr3", "IMG_#.jpg"], 160, 21.0);
    put("Photos/2024/City", &["IMG_#.jpg"], 120, 8.2);
    put("Photos/2025/Garden", &["IMG_#.cr3", "IMG_#.jpg"], 140, 17.0);
    put("Backups/Laptop", &["backup_#.zip"], 12, 48.0);
    put("Backups/Phone", &["phone_#.tar"], 6, 14.0);
    put("Virtual machines/Ubuntu", &["disk_#.vhdx"], 3, 36.0);
    put("Virtual machines/Installers", &["ubuntu_#.iso"], 4, 13.0);
    put("Projects/website/node_modules", &["chunk_#.js", "pack_#.map"], 220, 2.6);
    put("Projects/simulator/target/debug", &["sim_#.rlib", "sim_#.pdb", "sim_#.o"], 130, 16.0);
    put("Projects/simulator/results", &["run_#.csv", "run_#.parquet"], 60, 9.5);
    put("Music", &["track_#.flac", "track_#.mp3"], 210, 11.0);
    put("Documents/Scans", &["scan_#.pdf"], 70, 2.1);
    for (copy, of) in COPIES {
        let (_, size) = *files.iter().find(|(path, _)| path == of).unwrap();
        files.push((copy.to_owned(), size));
    }
    files.retain(|(path, _)| !folders.iter().any(|folder| path.starts_with(folder)));
    let files: Vec<_> = files.iter().map(|(path, size)| (path.as_str(), *size)).collect();
    let mut tree = Tree::from_files(PathBuf::from(r"C:\"), &files);
    let apps = [
        ("Photo editor", 1.9),
        ("Notes", 0.8),
        ("Music player", 0.6),
        ("Calculator", 0.2),
        ("Weather", 0.3),
        ("Video calls", 1.1),
    ];
    let apps = apps.map(|(name, gb)| (name.to_owned(), (gb * GB) as u64)).to_vec();
    let index = (1.6 * GB) as u64;
    let known = hidden::Known { apps, index, restore_points: None };
    tree.add_hidden(&hidden::divide((36.0 * GB) as u64, known).unwrap());
    for (i, id) in (0..).zip(tree.largest_files(ROOT, Metric::Logical, 10_000)) {
        let days_ago = i * 7919 % 900;
        tree.set_modified(id, 1_780_000_000 - days_ago * 86_400);
    }
    let find = |path: &str| tree.find(&Path::new(r"C:\").join(path));
    let copies = COPIES.map(|(copy, of)| find(copy).zip(find(of)));
    for (copy, of) in copies.into_iter().flatten() {
        tree.set_modified(copy, tree.node(of).modified);
    }
    tree
}

fn results(theme: Theme) -> Harness<'static, Results> {
    let mut scan = Scan::of(tree());
    scan.elapsed = Duration::from_millis(340);
    let mut harness = Harness::builder()
        .with_size([1280.0, 780.0])
        .with_pixels_per_point(1.5)
        .with_theme(theme)
        .wgpu()
        .build_ui_state(
            |ui, results: &mut Results| {
                // The harness leaves a margin around everything.
                let window = ui.ctx().content_rect();
                ui.scope_builder(UiBuilder::new().max_rect(window), |ui| {
                    ui.set_clip_rect(window);
                    let mut files = Files::new(Box::new(Fake::default()));
                    results.show(ui, &Settings::default(), &mut files);
                });
            },
            Results::new(scan),
        );
    theme::install(&harness.ctx);
    harness.run_steps(4);
    harness
}

fn save(harness: &mut Harness<'_, Results>, name: &str) {
    harness.run_steps(3);
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images");
    std::fs::create_dir_all(&folder).unwrap();
    harness.render().unwrap().save(folder.join(name)).unwrap();
}

#[test]
#[ignore = "writes the README's pictures"]
fn light_and_dark() {
    for (theme, name) in [(Theme::Light, "light.png"), (Theme::Dark, "dark.png")] {
        let mut harness = results(theme);
        harness.hover_at(pos2(505.0, 560.0));
        harness.run_steps(6);
        save(&mut harness, name);
    }
}

#[test]
#[ignore = "writes the README's pictures"]
fn file_types() {
    let mut harness = results(Theme::Dark);
    harness.get_by_label("File types").click();
    harness.run_steps(3);
    harness.get_by_label(".pak").click();
    save(&mut harness, "file-types.png");
}

#[test]
#[ignore = "writes the README's pictures"]
fn changes() {
    let dir = tempfile::tempdir().unwrap();
    let earlier = History::new(dir.path().to_owned()).of(Path::new("C:"), None);
    let new = ["Games/Deep Harbor", "Videos/Exports", "Projects/simulator/target", "Photos/2025"];
    let mut before = tree_without(&new);
    let larger = before.largest_files(ROOT, Metric::OnDisk, 400);
    for id in larger.into_iter().filter(|id| id % 9 == 0) {
        before.remove(id);
    }
    earlier.save(&Snapshot::new(&before, history::now() - 31 * DAY, true)).unwrap();

    let mut harness = results(Theme::Dark);
    harness.state_mut().remember(earlier);
    harness.get_by_label("Changes").click();
    for _ in 0..100 {
        harness.run_steps(2);
        if harness.query_all_by_label("new").count() > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    save(&mut harness, "changes.png");
}

#[test]
#[ignore = "writes the README's pictures"]
fn duplicates() {
    let mut harness = results(Theme::Light);
    let tree = tree();
    let find = |path: &str| tree.find(&Path::new(r"C:\").join(path)).unwrap();
    let mut originals: Vec<&str> = COPIES.iter().map(|(_, of)| *of).collect();
    originals.dedup();
    let groups = originals.into_iter().map(|original| {
        let copies = COPIES.iter().filter(|(_, of)| *of == original);
        copies.map(|(copy, _)| find(copy)).chain([find(original)]).collect()
    });
    harness.state_mut().show_copies(groups.collect());
    harness.get_by_label("Duplicates").click();
    harness.run_steps(2);
    harness.get_by_label("Select extras").click();
    save(&mut harness, "duplicates.png");
}

#[test]
#[ignore = "writes the README's pictures"]
fn search() {
    let mut harness = results(Theme::Light);
    harness.key_press_modifiers(CTRL_HELD, Key::F);
    harness.run_steps(2);
    harness.event(Event::Text("track".to_owned()));
    save(&mut harness, "search.png");
}
