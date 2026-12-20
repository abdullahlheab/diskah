//! Copying, cutting and pasting as the user sees it: what waits to be pasted,
//! the question about names that are taken, and the work while it runs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use diskah_core::{Contents, format_count};
use eframe::egui::{self, Align, Event, Label, Layout, OutputCommand, RichText, Ui, vec2};

use crate::clipboard::{Clipboard, Held};
use crate::delete::Owner;
use crate::home::usage_bar;
use crate::paste::{Job, Outcome, Progress, Taken, name, paste, prepare};
use crate::sys::paste::ASKS;
use crate::task::Task;
use crate::theme;

pub struct Files {
    clipboard: Box<dyn Clipboard>,
    /// What was last copied or cut here, until it is pasted or given up, or
    /// something else is copied anywhere.
    waiting: Option<Held>,
    /// What is cut, to look it up quickly.
    cut: HashSet<PathBuf>,
    /// The system's clipboard did not take it, so this is the only place that
    /// knows.
    only_here: bool,
    /// Whether some text was copied, which takes the place of files.
    text_copied: bool,
    stage: Stage,
    /// Close the window as soon as nothing is being pasted.
    closing: bool,
    notice: Option<(String, bool)>,
    updates: Vec<Contents>,
}

enum Stage {
    Idle,
    /// Finding out what can be pasted.
    Looking {
        held: Held,
        task: Task<Result<Job, String>>,
    },
    /// What to do with names that are taken.
    Asking {
        held: Held,
        job: Job,
    },
    Running {
        held: Held,
        /// Where to.
        folder: String,
        progress: Arc<Progress>,
        task: Task<Outcome>,
    },
}

impl Files {
    pub fn new(clipboard: Box<dyn Clipboard>) -> Self {
        Self {
            clipboard,
            waiting: None,
            cut: HashSet::new(),
            only_here: false,
            text_copied: false,
            stage: Stage::Idle,
            closing: false,
            notice: None,
            updates: Vec::new(),
        }
    }

    /// Copies or cuts, for here and for other programs.
    pub fn put(&mut self, held: Held) {
        self.only_here = self.clipboard.put(&held).is_err();
        self.wait_for(Some(held));
    }

    /// Nothing is to be pasted after all.
    pub fn give_up(&mut self) {
        self.clipboard.clear();
        self.wait_for(None);
    }

    fn wait_for(&mut self, held: Option<Held>) {
        self.cut = match &held {
            Some(Held { paths, cut: true }) => paths.iter().cloned().collect(),
            _ => HashSet::new(),
        };
        self.waiting = held;
    }

    /// What was copied or cut here and not pasted yet.
    pub fn waiting(&self) -> Option<&Held> {
        self.waiting.as_ref().filter(|_| !self.is_busy())
    }

    pub fn any_cut(&self) -> bool {
        !self.cut.is_empty()
    }

    pub fn is_cut(&self, path: &Path) -> bool {
        self.cut.contains(path)
    }

    /// Whether something is being pasted.
    pub fn is_busy(&self) -> bool {
        !matches!(self.stage, Stage::Idle)
    }

    /// Puts what was last copied or cut, here or in another program, into
    /// `folder`.
    pub fn paste(&mut self, ctx: &egui::Context, folder: PathBuf) {
        if self.is_busy() {
            self.tell("Something is still being pasted. Wait until that is finished.");
            return;
        }
        self.look_again();
        let Some(held) = self.waiting.clone().or_else(|| self.clipboard.held()) else {
            self.tell("There is nothing to paste. Copy some files or folders first.");
            return;
        };
        self.notice = None;
        let task = Task::spawn(ctx, {
            let held = held.clone();
            move || prepare(&held, &folder)
        });
        self.stage = Stage::Looking { held, task };
    }

    /// Forgets what is waiting if something else was copied since.
    fn look_again(&mut self) {
        if self.waiting.is_some() && !self.only_here && !self.clipboard.is_unchanged() {
            self.wait_for(None);
        }
    }

    fn tell(&mut self, text: &str) {
        self.notice = Some((text.to_owned(), false));
    }

    /// For the user to read, and whether it is an error. Only once.
    pub fn take_notice(&mut self) -> Option<(String, bool)> {
        self.notice.take()
    }

    /// What folders contain by now, if it has changed. Only once.
    pub fn take_updates(&mut self) -> Vec<Contents> {
        std::mem::take(&mut self.updates)
    }

    /// To be called in every frame, before anything is shown.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        let returned = ctx.input(|i| i.events.contains(&Event::WindowFocused(true)));
        if std::mem::take(&mut self.text_copied) || returned {
            self.look_again();
        }
        match &self.stage {
            Stage::Looking { task, .. } => {
                let Some(result) = task.poll() else { return };
                let Stage::Looking { held, .. } = std::mem::replace(&mut self.stage, Stage::Idle)
                else {
                    return;
                };
                match result {
                    Ok(job) if job.taken.is_empty() => self.start(ctx, held, job, Taken::Skip),
                    Ok(job) => self.stage = Stage::Asking { held, job },
                    Err(error) => self.notice = Some((error, true)),
                }
            }
            Stage::Running { task, .. } => {
                let Some(outcome) = task.poll() else {
                    ctx.request_repaint_after(Duration::from_millis(100));
                    return;
                };
                let Stage::Running { held, .. } = std::mem::replace(&mut self.stage, Stage::Idle)
                else {
                    return;
                };
                self.finish(&held, outcome);
            }
            Stage::Idle | Stage::Asking { .. } => {}
        }
    }

    fn start(&mut self, ctx: &egui::Context, held: Held, job: Job, taken: Taken) {
        let folder = name(&job.folder);
        let progress = Arc::new(Progress::default());
        let owner = Owner::current();
        let task = Task::spawn(ctx, {
            let progress = progress.clone();
            move || paste(job, taken, owner, &progress)
        });
        self.stage = Stage::Running { held, folder, progress, task };
    }

    fn finish(&mut self, held: &Held, outcome: Outcome) {
        // An error is worth staying for.
        self.closing &= !outcome.is_error;
        self.notice = Some((outcome.text, outcome.is_error));
        self.updates.extend(outcome.changes);
        // Something else may have been copied meanwhile.
        self.look_again();
        if self.waiting.as_ref() != Some(held) {
            return;
        }
        match (held.cut, outcome.left) {
            (true, left) if left.is_empty() => self.give_up(),
            (true, left) => self.put(Held { paths: left, cut: true }),
            // It is still on the clipboard, to be pasted once more.
            (false, _) if !outcome.is_error => self.wait_for(None),
            (false, _) => {}
        }
    }

    /// To be called in every frame, after everything else is shown.
    pub fn show_dialogs(&mut self, ctx: &egui::Context) {
        let copied = |output: &egui::PlatformOutput| {
            output.commands.iter().any(|command| matches!(command, OutputCommand::CopyText(_)))
        };
        if ctx.output(copied) {
            self.text_copied = true;
            ctx.request_repaint();
        }
        if matches!(self.stage, Stage::Asking { .. }) {
            self.ask(ctx);
        }
        if self.is_busy() && ctx.input(|i| i.viewport().close_requested()) {
            // Half of it would be left undone.
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = true;
        }
        if !self.closing {
            return;
        }
        if !self.is_busy() {
            self.closing = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if let Stage::Running { progress, .. } = &self.stage {
            let response = theme::modal(ctx, "closing").show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Still pasting");
                ui.add_space(8.0);
                ui.label("diskah closes by itself as soon as everything is in its place.");
                ui.add_space(14.0);
                let stay = ui.horizontal(|ui| {
                    if !ASKS && ui.button("Stop pasting").clicked() {
                        progress.cancel();
                    }
                    ui.button("Keep diskah open").clicked()
                });
                stay.inner
            });
            self.closing = !response.inner;
        }
    }

    fn ask(&mut self, ctx: &egui::Context) {
        const SHOWN: usize = 6;
        let Stage::Asking { job, .. } = &self.stage else { return };
        let names: Vec<_> = job.taken.iter().map(|name| name.to_string_lossy()).collect();
        let folder = name(&job.folder);
        let response = theme::modal(ctx, "taken").show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading(match &names[..] {
                [name] => format!("“{name}” is already in “{folder}”"),
                _ => {
                    let [taken, all] =
                        [names.len(), job.items.len()].map(|count| format_count(count as u64));
                    format!("{taken} of {all} items are already in “{folder}”")
                }
            });
            ui.add_space(8.0);
            if names.len() > 1 {
                for name in names.iter().take(SHOWN) {
                    ui.add(Label::new(RichText::new(&**name).strong()).truncate());
                }
                if let Some(more @ 1..) = names.len().checked_sub(SHOWN) {
                    ui.weak(format!("and {} more", format_count(more as u64)));
                }
                ui.add_space(8.0);
            }
            ui.label(
                "Replacing overwrites the files that are there, which cannot be undone. Folders \
                 are put together.",
            );
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let fill = theme::palette(ui).accent;
                let both = RichText::new("Keep both").color(theme::ink_on(fill));
                if ui.add(egui::Button::new(both).fill(fill)).clicked() {
                    return Some(Some(Taken::KeepBoth));
                }
                if ui.button("Replace").clicked() {
                    return Some(Some(Taken::Replace));
                }
                if ui.button("Skip").on_hover_text("Leave these out").clicked() {
                    return Some(Some(Taken::Skip));
                }
                ui.button("Cancel").clicked().then_some(None)
            })
            .inner
        });
        let Some(answer) = response.inner.or(response.should_close().then_some(None)) else {
            return;
        };
        let Stage::Asking { held, job } = std::mem::replace(&mut self.stage, Stage::Idle) else {
            return;
        };
        if let Some(taken) = answer {
            self.start(ctx, held, job, taken);
        }
    }

    /// What is being pasted and how far it is, from right to left.
    pub fn show_progress(&self, ui: &mut Ui) {
        let Stage::Running { held, folder, progress, .. } = &self.stage else {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.spinner());
            return;
        };
        // Windows has a window of its own for this.
        if !ASKS && ui.button("Stop").on_hover_text("What is done stays done").clicked() {
            progress.cancel();
        }
        if let Some(share) = progress.share() {
            ui.weak(format!("{:.0}%", share * 100.0));
            let size = vec2(140.0, ui.available_height());
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                usage_bar(ui, share, 5.0);
            });
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spinner();
            let verb = if held.cut { "Moving" } else { "Copying" };
            let text = format!("{verb} {} into “{folder}”…", describe(&held.paths));
            ui.add(Label::new(text).truncate());
        });
    }
}

/// The name if it is one, or else how many there are.
pub fn describe(paths: &[PathBuf]) -> String {
    match paths {
        [path] => format!("“{}”", name(path)),
        _ => format!("{} items", format_count(paths.len() as u64)),
    }
}

/// Passes the keys for copying, cutting and pasting text on to the text field
/// that is being typed into, if there is one. Otherwise they are about files.
///
/// Must come before anything else takes events away, and takes none itself.
pub fn serve_text_fields(ctx: &egui::Context) {
    use egui::ViewportCommand::{RequestCopy, RequestCut, RequestPaste};
    use egui::{Key, Modifiers};
    if !ctx.text_edit_focused() {
        return;
    }
    let commands: Vec<_> = ctx.input(|i| {
        let command = |event: &Event| {
            let Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
            match (key, modifiers.matches_logically(Modifiers::COMMAND), modifiers.shift) {
                (Key::C | Key::Insert, true, _) => Some(RequestCopy),
                (Key::X, true, _) | (Key::Delete, _, true) => Some(RequestCut),
                (Key::V, true, _) | (Key::Insert, _, true) => Some(RequestPaste),
                _ => None,
            }
        };
        i.events.iter().filter_map(command).collect()
    });
    for command in commands {
        ctx.send_viewport_cmd(command);
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use crate::clipboard::fake::Fake;

    fn harness(clipboard: &Fake) -> Harness<'static, Files> {
        let mut harness = Harness::builder().with_size([800.0, 500.0]).build_ui_state(
            |ui, files: &mut Files| {
                files.refresh(ui.ctx());
                ui.allocate_ui_with_layout(
                    vec2(700.0, 24.0),
                    Layout::right_to_left(Align::Center),
                    |ui| files.show_progress(ui),
                );
                files.show_dialogs(ui.ctx());
            },
            Files::new(Box::new(clipboard.clone())),
        );
        theme::install(&harness.ctx);
        harness.run_steps(3);
        harness
    }

    fn held(paths: &[&Path], cut: bool) -> Held {
        Held { paths: paths.iter().map(|path| path.to_path_buf()).collect(), cut }
    }

    /// Pastes and waits until that is finished. Returns what the user is told.
    fn paste_into(harness: &mut Harness<'_, Files>, folder: &Path) -> (String, bool) {
        let ctx = harness.ctx.clone();
        harness.state_mut().paste(&ctx, folder.to_owned());
        finish(harness)
    }

    fn finish(harness: &mut Harness<'_, Files>) -> (String, bool) {
        for _ in 0..1000 {
            harness.step();
            if !harness.state().is_busy() {
                return harness.state_mut().take_notice().unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it took more than 10 seconds");
    }

    #[test]
    fn what_is_copied_can_be_pasted_twice_and_what_is_cut_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for folder in ["a", "b", "c"] {
            fs::create_dir(path(folder)).unwrap();
        }
        fs::write(path("x"), "text").unwrap();
        let clipboard = Fake::default();
        let mut harness = harness(&clipboard);

        let copied = held(&[&path("x")], false);
        harness.state_mut().put(copied.clone());
        assert_eq!(harness.state().waiting(), Some(&copied));
        assert_eq!(clipboard.now(), Some(copied.clone()));
        for folder in ["a", "b"] {
            let (text, is_error) = paste_into(&mut harness, &path(folder));
            assert_eq!((text, is_error), (format!("Copied “x” into “{folder}”."), false));
            assert_eq!(harness.state().waiting(), None, "only until it is pasted");
            assert_eq!(clipboard.now(), Some(copied.clone()), "but it can be done again");
            assert_eq!(harness.state_mut().take_updates().len(), 1);
            assert!(path(folder).join("x").exists());
        }

        harness.state_mut().put(held(&[&path("x")], true));
        assert!(harness.state().is_cut(&path("x")) && !harness.state().is_cut(&path("a")));
        let moved = paste_into(&mut harness, &path("c"));
        assert_eq!(moved, ("Moved “x” into “c”.".to_owned(), false));
        assert!(path("c/x").exists() && !path("x").exists());
        assert_eq!((harness.state().waiting(), clipboard.now()), (None, None));
        assert!(!harness.state().any_cut());
        assert!(paste_into(&mut harness, &path("c")).0.contains("nothing to paste"));
    }

    #[test]
    fn what_cannot_be_moved_keeps_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("a")).unwrap();
        fs::write(path("a/x"), "text").unwrap();
        let mut harness = harness(&Fake::default());
        let cut = held(&[&path("a/x")], true);
        harness.state_mut().put(cut.clone());
        let (text, is_error) = paste_into(&mut harness, &path("a"));
        assert_eq!((text.as_str(), is_error), ("“x” is already in this folder.", true));
        assert_eq!(harness.state().waiting(), Some(&cut));
        harness.state_mut().give_up();
        assert_eq!(harness.state().waiting(), None);
    }

    #[test]
    fn the_latest_copy_counts_wherever_it_was_made() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("to")).unwrap();
        for name in ["here", "elsewhere"] {
            fs::write(path(name), "text").unwrap();
        }
        let clipboard = Fake::default();
        let mut harness = harness(&clipboard);
        harness.state_mut().put(held(&[&path("here")], true));
        clipboard.change(Some(held(&[&path("elsewhere")], false)));
        harness.run_steps(2);
        assert!(harness.state().waiting().is_some(), "it does not ask all the time");
        harness.event(Event::WindowFocused(true));
        harness.run_steps(2);
        assert!(harness.state().waiting().is_none());
        paste_into(&mut harness, &path("to"));
        assert!(path("to/elsewhere").exists() && path("here").exists());

        // Such as a path.
        harness.state_mut().put(held(&[&path("here")], true));
        clipboard.change(None);
        harness.ctx.copy_text("text".to_owned());
        harness.run_steps(3);
        assert!(harness.state().waiting().is_none());
    }

    #[test]
    fn pasting_works_without_the_systems_clipboard() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("to")).unwrap();
        fs::write(path("x"), "text").unwrap();
        let clipboard = Fake::default();
        clipboard.break_down();
        let mut harness = harness(&clipboard);
        harness.state_mut().put(held(&[&path("x")], true));
        paste_into(&mut harness, &path("to"));
        assert!(path("to/x").exists() && !path("x").exists());
        assert!(harness.state().waiting().is_none());
    }

    /// Asks about a name that is not really taken, so that Windows has nothing
    /// left to ask.
    fn ask(harness: &mut Harness<'_, Files>, item: &Path, folder: &Path, names: &[&str]) {
        let held = held(&[item], false);
        let mut job = prepare(&held, folder).unwrap();
        job.taken = names.iter().map(OsString::from).collect();
        harness.state_mut().stage = Stage::Asking { held, job };
        harness.run_steps(3);
    }

    #[test]
    fn a_taken_name_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("to")).unwrap();
        fs::write(path("x"), "text").unwrap();
        let mut harness = harness(&Fake::default());

        ask(&mut harness, &path("x"), &path("to"), &["x"]);
        assert!(harness.query_by_label("“x” is already in “to”").is_some());
        harness.get_by_label("Cancel").click();
        harness.run_steps(3);
        assert!(!harness.state().is_busy() && !path("to/x").exists());

        let names: Vec<String> = (1..=8).map(|number| format!("file {number}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        ask(&mut harness, &path("x"), &path("to"), &names);
        assert!(harness.query_by_label("file 6").is_some());
        assert!(harness.query_by_label("file 7").is_none());
        assert!(harness.query_by_label("and 2 more").is_some());
        harness.get_by_label("Keep both").click();
        harness.step();
        assert_eq!(finish(&mut harness).0, "Copied “x” into “to”.");
        assert!(path("to/x").exists());
    }

    fn commands<'a>(harness: &'a Harness<'_, Files>) -> &'a [egui::ViewportCommand] {
        &harness.output().viewport_output[&egui::ViewportId::ROOT].commands
    }

    #[test]
    fn the_window_stays_open_until_everything_is_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("to")).unwrap();
        fs::write(path("x"), "text").unwrap();
        let mut harness = harness(&Fake::default());
        let close = |harness: &mut Harness<'_, Files>| {
            let viewports = &mut harness.input_mut().viewports;
            let events = &mut viewports.entry(egui::ViewportId::ROOT).or_default().events;
            events.push(egui::ViewportEvent::Close);
            harness.step();
        };
        close(&mut harness);
        assert_eq!(commands(&harness), []);

        ask(&mut harness, &path("x"), &path("to"), &["x"]);
        close(&mut harness);
        assert_eq!(commands(&harness), [egui::ViewportCommand::CancelClose]);
        harness.get_by_label("Keep both").click();
        harness.step();
        finish(&mut harness);
        assert_eq!(commands(&harness), [egui::ViewportCommand::Close]);
        assert!(path("to/x").exists());
    }

    #[test]
    fn the_same_keys_are_for_text_while_typing() {
        use egui::ViewportCommand::{RequestCopy, RequestCut, RequestPaste};
        use egui::{Key, Modifiers};
        let mut harness = Harness::new_ui_state(
            |ui, text: &mut String| {
                serve_text_fields(ui.ctx());
                let label = ui.label("Text");
                ui.text_edit_singleline(text).labelled_by(label.id);
            },
            "text".to_owned(),
        );
        let pressed = |harness: &mut Harness<'_, String>, modifiers, key| {
            // One event is one frame.
            let (physical_key, pressed, repeat) = (None, true, false);
            harness.event(Event::Key { key, physical_key, pressed, repeat, modifiers });
            harness.step();
            harness.output().viewport_output[&egui::ViewportId::ROOT].commands.clone()
        };
        let held = crate::sys::CTRL_HELD;
        assert_eq!(pressed(&mut harness, held, Key::C), []);
        harness.get_by_role(egui::Role::TextInput).focus();
        harness.run_steps(2);
        for (modifiers, key, command) in [
            (held, Key::C, RequestCopy),
            (held, Key::Insert, RequestCopy),
            (held, Key::X, RequestCut),
            (Modifiers::SHIFT, Key::Delete, RequestCut),
            (held, Key::V, RequestPaste),
            (Modifiers::SHIFT, Key::Insert, RequestPaste),
        ] {
            assert_eq!(pressed(&mut harness, modifiers, key), [command], "{key:?}");
        }
        assert_eq!(pressed(&mut harness, Modifiers::NONE, Key::C), []);
    }

    #[test]
    fn only_one_thing_is_pasted_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        fs::create_dir(path("to")).unwrap();
        fs::write(path("x"), "text").unwrap();
        let mut harness = harness(&Fake::default());
        harness.state_mut().put(held(&[&path("x")], false));
        ask(&mut harness, &path("x"), &path("to"), &["x"]);
        let ctx = harness.ctx.clone();
        harness.state_mut().paste(&ctx, path("to"));
        assert!(harness.state_mut().take_notice().unwrap().0.contains("still being pasted"));
        assert!(matches!(harness.state().stage, Stage::Asking { .. }));
    }
}
