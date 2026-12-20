use std::path::{Path, PathBuf};
use std::time::Duration;

use diskah_core::{format_count, format_size};
use eframe::egui::{self, Align, Layout, RichText, Ui};

use crate::clipboard::Clipboard;
use crate::files::{Files, serve_text_fields};
use crate::history::History;
use crate::home::{self, Home, ListDrives, usage_bar};
use crate::scans::{Running, Scans, State};
use crate::settings::{self, Settings};
use crate::sys::admin;
use crate::task::Task;
use crate::update::{self, Updates};
use crate::{drives, results, theme};

pub struct App {
    settings: Settings,
    settings_open: bool,
    updates: Updates,
    home: Home,
    scans: Scans,
    files: Files,
    /// Where scans are remembered, if the settings allow it.
    history: Option<History>,
    /// The scan on the screen, or else it is the start screen.
    open: Option<PathBuf>,
    administrator: Administrator,
    #[cfg(target_os = "macos")]
    ctrl_click: CtrlClick,
}

/// Starting again with administrator rights.
#[derive(Default)]
enum Administrator {
    #[default]
    No,
    Wanted,
    /// Until the user has agreed or not.
    Asking(Task<Result<bool, String>>),
}

impl App {
    pub fn new(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        list_drives: ListDrives,
        history: Option<History>,
        clipboard: Box<dyn Clipboard>,
        folder: Option<PathBuf>,
    ) -> Self {
        theme::install(ctx);
        let settings: Settings =
            storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        ctx.set_theme(settings.theme);
        let home = Home::new(list_drives);
        let mut app = Self {
            settings,
            settings_open: false,
            updates: Updates::default(),
            home,
            scans: Scans::default(),
            files: Files::new(clipboard),
            history,
            open: None,
            administrator: Administrator::No,
            #[cfg(target_os = "macos")]
            ctrl_click: CtrlClick::default(),
        };
        app.remember_scans();
        match folder {
            Some(folder) => app.scan(ctx, folder, true),
            None => app.go_home(ctx, None),
        }
        app
    }

    /// As the settings say.
    fn remember_scans(&mut self) {
        let history = self.history.clone().filter(|_| self.settings.remember_scans);
        self.scans.remember(history);
    }

    fn go_home(&mut self, ctx: &egui::Context, error: Option<String>) {
        self.open = None;
        self.home.enter(ctx, error);
    }

    /// Shows the scan of `folder` there already is, or else starts one.
    fn open(&mut self, ctx: &egui::Context, folder: PathBuf) {
        match self.scans.get(&folder) {
            Some(State::Running(_) | State::Ready { .. }) => {
                self.settings.remember(&folder);
                self.open = Some(folder);
            }
            Some(State::Stopped | State::Failed(_)) | None => self.scan(ctx, folder, true),
        }
    }

    /// Unless `everything` is to be read, only looks at what changed since an
    /// earlier scan.
    fn scan(&mut self, ctx: &egui::Context, folder: PathBuf, everything: bool) {
        self.settings.remember(&folder);
        let drive = self.home.drive(&folder).cloned().or_else(|| drives::at(&folder));
        self.scans.replace(ctx, folder.clone(), drive, everything);
        self.open = Some(folder);
    }

    /// The last step of starting again as administrator, if it was agreed to.
    fn finish_restart(&mut self, ctx: &egui::Context) {
        let Administrator::Asking(task) = &self.administrator else { return };
        let Some(result) = task.poll() else { return };
        self.administrator = Administrator::No;
        match result {
            Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Ok(false) => {}
            Err(error) => match self.open.as_ref().and_then(|open| self.scans.get_mut(open)) {
                Some(State::Ready { results, .. }) => results.complain(error),
                _ => self.home.complain(error),
            },
        }
    }

    /// Goes home if the scan on the screen came to nothing.
    fn leave_failed(&mut self, ctx: &egui::Context) {
        let Some(folder) = &self.open else { return };
        match self.scans.get(folder) {
            Some(State::Running(_) | State::Ready { .. }) => {}
            // A drive says so on its card.
            Some(State::Failed(error)) if self.home.drive(folder).is_none() => {
                let error = error.clone();
                self.go_home(ctx, Some(error));
            }
            Some(State::Failed(_) | State::Stopped) | None => self.go_home(ctx, None),
        }
    }

    fn want_administrator(&mut self) {
        // It has to close for that.
        if !self.files.is_busy() && matches!(self.administrator, Administrator::No) {
            self.administrator = Administrator::Wanted;
        }
    }

    fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        serve_text_fields(&ctx);
        self.files.refresh(&ctx);
        self.scans.take_in(self.files.take_updates());
        self.scans.pick_up();
        self.leave_failed(&ctx);
        self.finish_restart(&ctx);
        if let Some(folder) = self.open.clone() {
            match self.scans.get_mut(&folder) {
                Some(State::Running(running)) => match show_running(ui, &folder, running) {
                    Some(Leave::KeepScanning) => self.go_home(&ctx, None),
                    Some(Leave::Stop) => {
                        self.scans.stop(&folder);
                        self.go_home(&ctx, None);
                    }
                    None => {}
                },
                Some(State::Ready { results, .. }) => {
                    match results.show(ui, &self.settings, &mut self.files) {
                        Some(results::Exit::Home) => self.go_home(&ctx, None),
                        Some(results::Exit::Rescan { everything }) => {
                            self.scan(&ctx, folder, everything);
                        }
                        Some(results::Exit::Administrator) => self.want_administrator(),
                        Some(results::Exit::OpenSettings) => self.settings_open = true,
                        None => {}
                    }
                }
                Some(State::Failed(_) | State::Stopped) | None => {}
            }
        } else {
            // That something worked can be seen where it was put.
            if let Some((error, true)) = self.files.take_notice() {
                self.home.complain(error);
            }
            match self.home.show(ui, &self.settings, &mut self.scans) {
                Some(home::Action::Open(folder)) => self.open(&ctx, folder),
                Some(home::Action::OpenSettings) => self.settings_open = true,
                Some(home::Action::Administrator) => self.want_administrator(),
                None => {}
            }
        }
        if self.settings_open {
            self.settings_open = settings::dialog(&ctx, &mut self.settings, &mut self.updates);
            ctx.set_theme(self.settings.theme);
            if !self.settings_open {
                self.updates.closed();
                self.remember_scans();
                if let Some(history) = &self.history
                    && !self.settings.remember_scans
                {
                    // Not right when it is turned off, which can be a mistake.
                    let history = history.clone();
                    std::thread::spawn(move || history.clear());
                }
            } else if !self.files.is_busy()
                && let Some(installer) = self.updates.take_installer()
            {
                match update::install(&installer) {
                    Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(error) => self.updates.fail(error),
                }
            }
        }
        self.files.show_dialogs(&ctx);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.show(ui);
        if matches!(self.administrator, Administrator::Wanted) {
            // The other one starts with what is saved.
            if let Some(storage) = frame.storage_mut() {
                self.save(storage);
                storage.flush();
            }
            let folder = self.open.clone();
            let restart = move || admin::restart(folder.as_deref());
            self.administrator = Administrator::Asking(Task::spawn(ui.ctx(), restart));
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    #[cfg(target_os = "macos")]
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        self.ctrl_click.translate(&mut input.events);
    }
}

/// On a Mac, a click with Ctrl held down is another way to right-click.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct CtrlClick {
    /// Ctrl may be let go first, but the click has to end as it started.
    held: bool,
}

#[cfg(any(target_os = "macos", test))]
impl CtrlClick {
    fn translate(&mut self, events: &mut [egui::Event]) {
        use egui::PointerButton::{Primary, Secondary};
        for event in events {
            let egui::Event::PointerButton { button, pressed, modifiers, .. } = event else {
                continue;
            };
            if *button != Primary {
                continue;
            }
            if *pressed {
                self.held = modifiers.ctrl;
            }
            if self.held {
                *button = Secondary;
                self.held = *pressed;
            }
        }
    }
}

enum Leave {
    KeepScanning,
    Stop,
}

fn show_running(ui: &mut Ui, folder: &Path, running: &Running) -> Option<Leave> {
    const WIDTH: f32 = 460.0;
    let mut leave = None;
    let progress = &running.progress;
    ui.ctx().request_repaint_after(Duration::from_millis(50));
    top_bar(
        ui,
        |ui| {
            if ui.button("Drives").clicked() {
                leave = Some(Leave::KeepScanning);
            }
        },
        |_| {},
    );
    egui::CentralPanel::default().show(ui, |ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.vertical_centered(|ui| {
            ui.set_max_width(WIDTH);
            let soft = theme::palette(ui).ink_soft;
            ui.heading(format!("Scanning {}", folder.display()));
            ui.add_space(12.0);

            match running.share() {
                Some(share) => usage_bar(ui, share, 6.0),
                None => {
                    ui.spinner();
                }
            }
            ui.add_space(8.0);
            ui.label(format!(
                "{} in {} files",
                format_size(progress.allocated()),
                format_count(progress.files())
            ));
            let current = progress.current().display().to_string();
            ui.add(egui::Label::new(RichText::new(current).small().color(soft)).truncate());
            ui.add_space(12.0);
            if ui.button("Cancel").clicked() {
                leave = Some(Leave::Stop);
            }
        });
    });
    leave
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
    use std::io::Write;
    use std::sync::Arc;

    use crate::clipboard::Held;
    use crate::clipboard::fake::Fake;
    use crate::drives::Drive;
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

    /// Never scans the real drives: these stand in for them.
    fn harness(drives: Vec<Drive>, folder: Option<PathBuf>) -> Harness<'static, App> {
        with_history(drives, None, folder)
    }

    fn with_history(
        drives: Vec<Drive>,
        history: Option<History>,
        folder: Option<PathBuf>,
    ) -> Harness<'static, App> {
        let list_drives = Arc::new(move || drives.clone());
        let harness = Harness::builder().with_size([1100.0, 700.0]).build_ui_state(
            |ui, app: &mut App| app.show(ui),
            App::new(
                &egui::Context::default(),
                None,
                list_drives,
                history,
                Box::new(Fake::default()),
                folder,
            ),
        );
        theme::install(&harness.ctx);
        harness
    }

    /// A Mac does not say how much space a file takes before it is on the drive.
    fn write(path: &Path, size: usize) {
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(&vec![1; size]).unwrap();
        file.sync_all().unwrap();
    }

    /// A folder with one file, posing as a drive.
    fn drive(label: &str, file: &str) -> (tempfile::TempDir, Drive) {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join(file), 300_000);
        let drive = Drive {
            path: dir.path().to_owned(),
            label: label.to_owned(),
            total: 1_000_000,
            free: 500_000,
            serial: 1,
            local: true,
        };
        (dir, drive)
    }

    fn click_card(harness: &Harness<'_, App>, drive: &Drive) {
        let title = format!("{} ({})", drive.label, drive.path.display());
        harness.get_by_role_and_label(egui::Role::Button, &title).click();
    }

    fn is_ready(app: &App, drive: &Drive) -> bool {
        matches!(app.scans.get(&drive.path), Some(State::Ready { .. }))
    }

    /// What tells one scan of a drive from another.
    fn scanned_at(app: &App, drive: &Drive) -> std::time::Instant {
        match app.scans.get(&drive.path) {
            Some(State::Ready { since, .. }) => *since,
            _ => panic!("not ready"),
        }
    }

    #[test]
    fn all_drives_are_scanned_at_once_and_stay_ready() {
        let (_a, first) = drive("First", "one.mp4");
        let (_b, second) = drive("Second", "two.mp4");
        let mut harness = harness(vec![first.clone(), second.clone()], None);
        wait(&mut harness, |app| is_ready(app, &first) && is_ready(app, &second));
        assert_eq!(harness.state().open, None);
        assert_eq!(harness.state().settings.recent, [] as [PathBuf; 0]);
        assert_eq!(harness.query_all_by_label_contains("scanned just now").count(), 2);

        let before = scanned_at(harness.state(), &first);
        for _ in 0..2 {
            click_card(&harness, &first);
            harness.run_steps(3);
            assert!(harness.query_by_label_contains("one.mp4").is_some());
            harness.get_by_label("Drives").click();
            harness.run_steps(3);
        }
        wait(&mut harness, |app| app.open.is_none());
        assert_eq!(scanned_at(harness.state(), &first), before);

        click_card(&harness, &first);
        harness.run_steps(3);
        harness.get_by_label("Rescan").click();
        harness.run_steps(1);
        wait(&mut harness, |app| is_ready(app, &first));
        assert!(scanned_at(harness.state(), &first) > before);
    }

    #[test]
    fn rescanning_shows_what_changed_in_the_same_place() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("videos");
        std::fs::create_dir(&folder).unwrap();
        write(&folder.join("old.mp4"), 300_000);
        let path = dir.path().to_owned();
        let mut harness = harness(Vec::new(), Some(path.clone()));
        let is_ready = |app: &App| matches!(app.scans.get(&path), Some(State::Ready { .. }));
        wait(&mut harness, is_ready);
        for key in [egui::Key::ArrowDown, egui::Key::Enter] {
            harness.key_press(key);
            harness.run_steps(2);
        }
        harness.get_by_label("Largest files").click();
        harness.run_steps(2);

        for (modifiers, name) in
            [(egui::Modifiers::NONE, "quick.mp4"), (egui::Modifiers::SHIFT, "full.mp4")]
        {
            write(&folder.join(name), 300_000);
            harness.key_press_modifiers(modifiers, egui::Key::F5);
            harness.run_steps(2);
            wait(&mut harness, is_ready);
            assert!(harness.query_all_by_label_contains(name).count() > 0, "{name}");
            let Some(State::Ready { results, .. }) = harness.state().scans.get(&path) else {
                unreachable!();
            };
            let place = results.place();
            assert!(place.is_at(&folder), "{name}");
        }
    }

    #[test]
    fn what_is_moved_to_another_drive_is_moved_in_its_scan_too() {
        let (_a, first) = drive("First", "one.mp4");
        let (b, second) = drive("Second", "two.mp4");
        let mut harness = harness(vec![first.clone(), second.clone()], None);
        wait(&mut harness, |app| is_ready(app, &first) && is_ready(app, &second));
        let before = scanned_at(harness.state(), &first);
        click_card(&harness, &first);
        harness.run_steps(3);
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(2);
        harness.key_press_modifiers(crate::sys::CTRL_HELD, egui::Key::X);
        harness.run_steps(2);
        harness.get_by_label("Drives").click();
        harness.run_steps(3);
        click_card(&harness, &second);
        harness.run_steps(3);
        harness.key_press_modifiers(crate::sys::CTRL_HELD, egui::Key::V);
        harness.run_steps(2);
        wait(&mut harness, |app| !app.files.is_busy());
        assert!(b.path().join("one.mp4").exists());
        assert_eq!(harness.query_all_by_label("one.mp4").count(), 1);

        harness.get_by_label("Drives").click();
        harness.run_steps(3);
        click_card(&harness, &first);
        harness.run_steps(3);
        assert_eq!(harness.query_all_by_label("one.mp4").count(), 0);
        assert_eq!(scanned_at(harness.state(), &first), before, "without scanning it again");
    }

    #[test]
    fn the_start_screen_tells_what_could_not_be_pasted() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(Vec::new(), None);
        harness.run_steps(2);
        let paths = vec![dir.path().join("gone.txt")];
        let ctx = harness.ctx.clone();
        let files = &mut harness.state_mut().files;
        files.put(Held { paths, cut: false });
        files.paste(&ctx, dir.path().to_owned());
        wait(&mut harness, |app| !app.files.is_busy());
        assert!(harness.query_by_label_contains("Could not copy “gone.txt”").is_some());
    }

    #[test]
    #[cfg(windows)]
    fn restarting_as_administrator_is_offered_where_it_helps() {
        let mut harness = harness(Vec::new(), None);
        harness.run_steps(2);
        let button = harness.query_by_label("Restart as administrator");
        assert_eq!(button.is_some(), admin::can_restart());
        if let Some(button) = button {
            button.click();
            harness.run_steps(2);
            // The rest happens in a real window only.
            assert!(matches!(harness.state().administrator, Administrator::Wanted));
        }
    }

    #[test]
    fn network_drives_wait_for_a_click() {
        let (_a, local) = drive("Local", "one.mp4");
        let (_b, remote) = drive("Remote", "two.mp4");
        let remote = Drive { local: false, ..remote };
        let mut harness = harness(vec![local.clone(), remote.clone()], None);
        wait(&mut harness, |app| is_ready(app, &local));
        assert!(harness.state().scans.get(&remote.path).is_none());

        click_card(&harness, &remote);
        wait(&mut harness, |app| is_ready(app, &remote));
        assert!(harness.query_by_label_contains("two.mp4").is_some());
        assert!(is_ready(harness.state(), &local));
    }

    #[test]
    fn ctrl_and_a_click_become_a_right_click() {
        use egui::PointerButton::{Primary, Secondary};
        let mut ctrl_click = CtrlClick::default();
        let mut translate = |pressed: bool, ctrl: bool| {
            let modifiers = egui::Modifiers { ctrl, ..Default::default() };
            let pos = egui::Pos2::ZERO;
            let button = Primary;
            let mut events = [egui::Event::PointerButton { pos, button, pressed, modifiers }];
            ctrl_click.translate(&mut events);
            match events {
                [egui::Event::PointerButton { button, .. }] => button,
                _ => unreachable!(),
            }
        };
        assert_eq!([translate(true, false), translate(false, false)], [Primary; 2]);
        assert_eq!([translate(true, true), translate(false, true)], [Secondary; 2]);
        // Ctrl changes while the button is down.
        assert_eq!([translate(true, true), translate(false, false)], [Secondary; 2]);
        assert_eq!([translate(true, false), translate(false, true)], [Primary; 2]);
    }

    #[test]
    fn a_stopped_drive_is_not_started_again_by_itself() {
        let (_a, drive) = drive("Drive", "one.mp4");
        let mut harness = harness(vec![drive.clone()], None);
        wait(&mut harness, |app| is_ready(app, &drive));
        harness.state_mut().scans.stop(&drive.path);
        let ctx = harness.ctx.clone();
        harness.state_mut().go_home(&ctx, None);
        for _ in 0..20 {
            harness.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(harness.state().scans.get(&drive.path), Some(State::Stopped)));

        click_card(&harness, &drive);
        wait(&mut harness, |app| is_ready(app, &drive));
    }

    #[test]
    fn another_disk_with_the_same_letter_is_scanned_anew() {
        let (_a, old) = drive("Old", "one.mp4");
        let ctx = egui::Context::default();
        let mut scans = Scans::default();
        scans.start_drives(&ctx, std::slice::from_ref(&old));
        scans.stop(&old.path);
        scans.start_drives(&ctx, &[Drive { free: 0, ..old.clone() }]);
        assert!(matches!(scans.get(&old.path), Some(State::Stopped)));
        scans.start_drives(&ctx, &[Drive { serial: 2, ..old.clone() }]);
        assert!(matches!(scans.get(&old.path), Some(State::Running(_))));
        scans.start_drives(&ctx, &[]);
        assert!(scans.get(&old.path).is_none());
    }

    #[test]
    fn scanning_a_folder_leads_to_its_results() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("video.mp4"), 300_000);
        let folder = dir.path();
        let mut harness = harness(Vec::new(), Some(folder.to_owned()));
        wait(&mut harness, |app| matches!(app.scans.get(folder), Some(State::Ready { .. })));
        assert!(harness.query_by_label_contains("video.mp4").is_some());
        assert_eq!(harness.state().settings.recent, [dir.path().to_owned()]);
    }

    #[test]
    fn a_folder_that_cannot_be_read_leads_home_with_an_explanation() {
        let dir = tempfile::tempdir().unwrap();
        let mut harness = harness(Vec::new(), Some(dir.path().join("missing")));
        wait(&mut harness, |app| app.open.is_none());
        assert!(harness.query_by_label_contains("cannot read").is_some());
    }

    #[test]
    fn settings_fit_into_the_smallest_window() {
        let mut harness = harness(Vec::new(), None);
        harness.set_size(egui::vec2(720.0, 460.0));
        harness.run_steps(2);
        harness.get_by_label("Settings").click();
        harness.run_steps(5);
        let window = harness.ctx.content_rect();
        assert!(window.contains_rect(harness.get_by_label("Done").rect()));
        harness.get_by_label("Check for updates").scroll_to_me();
        harness.run_steps(30);
        assert!(window.contains_rect(harness.get_by_label("Check for updates").rect()));
    }

    #[test]
    fn scans_are_remembered_to_see_what_changed() {
        let (dir, drive) = drive("Drive", "same.mp4");
        let scans = tempfile::tempdir().unwrap();
        let history = History::new(scans.path().join("scans"));
        let earlier = history.of(&drive.path, None);
        let now = crate::history::now();
        let mut harness = with_history(vec![drive.clone()], Some(history), None);
        let wait_for = |harness: &mut Harness<'_, App>, count| {
            wait(harness, |app| is_ready(app, &drive) && earlier.times(now).len() == count);
        };
        wait_for(&mut harness, 1);
        click_card(&harness, &drive);
        harness.run_steps(3);
        harness.get_by_label("Changes").click();
        harness.run_steps(3);
        assert!(harness.query_by_label_contains("Nothing to compare with yet").is_some());

        write(&dir.path().join("new.mp4"), 3_000_000);
        // Within the same second, it would only replace the first one.
        std::thread::sleep(Duration::from_millis(1100));
        harness.get_by_label("Rescan").click();
        harness.run_steps(1);
        wait(&mut harness, |app| is_ready(app, &drive));
        wait(&mut harness, |app| app.scans.get(&drive.path).is_some());
        for _ in 0..200 {
            if harness.query_all_by_label("new.mp4").count() > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
        }
        assert!(harness.query_all_by_label("new").count() > 0);

        // Nothing is forgotten until the settings are closed.
        harness.get_by_label("Settings").click();
        harness.run_steps(3);
        harness.get_by_label("Remember scans").scroll_to_me();
        harness.run_steps(30);
        harness.get_by_label("Remember scans").click();
        harness.run_steps(3);
        assert!(!earlier.times(now).is_empty());
        harness.get_by_label("Done").click();
        harness.run_steps(3);
        wait_for(&mut harness, 0);
        harness.get_by_label("Rescan").click();
        harness.run_steps(1);
        wait(&mut harness, |app| is_ready(app, &drive));
        std::thread::sleep(Duration::from_millis(200));
        assert!(!scans.path().join("scans").exists());
    }

    #[test]
    fn settings_open_and_close() {
        let mut harness = harness(Vec::new(), None);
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
