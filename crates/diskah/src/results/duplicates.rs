//! Files that are there more than once.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use diskah_core::{
    Comparing, Duplicates, Matches, Metric, NodeId, ROOT, Stage, Tree, WORTH_COMPARING, candidates,
    compare_names, find_duplicates, format_count, format_date, format_size,
};
use eframe::egui::{self, Align, Label, Layout, RichText, Ui, vec2};
use egui_extras::Column;

use super::{Action, Results, count_items, methods, next_sort};
use crate::delete::{self, Method, Owner};
use crate::home::usage_bar;
use crate::settings::Settings;
use crate::table::{HEADER_HEIGHT, ROW_HEIGHT, Title, header, name_cell, number, table};
use crate::task::Task;
use crate::theme;

/// Why something was not deleted after all.
pub const NO_LONGER_A_COPY: &str = "It may be the only copy by now. Look for duplicates again.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopiesBy {
    Name,
    /// What could be freed.
    Extra,
    Date,
}

pub struct Copies {
    running: Option<Running>,
    found: Option<Found>,
    pub sort: (CopiesBy, bool),
    rows: Option<(RowsKey, Rows)>,
    /// All of them, to light up on the map, for this revision of the tree.
    lit: Option<(u32, Matches)>,
    /// Counts how often that has changed.
    revision: u32,
    /// What was listed last, to start at the top if that changes.
    seen: Option<(NodeId, (CopiesBy, bool))>,
}

/// Folder, order and revision of the tree.
type RowsKey = (NodeId, (CopiesBy, bool), u32, Metric);

/// Files being compared. Stops when dropped.
struct Running {
    folder: NodeId,
    since: SystemTime,
    progress: Arc<Comparing>,
    task: Task<Option<Duplicates>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.progress.cancel();
    }
}

struct Found {
    /// Where they were looked for.
    folder: NodeId,
    /// When that began. Whatever changed later may no longer be a copy.
    since: SystemTime,
    /// The one to keep comes first in each.
    groups: Vec<Vec<NodeId>>,
    unreadable: u32,
}

#[derive(Default)]
struct Rows {
    rows: Vec<Row>,
    /// Only the files, in the same order.
    ids: Vec<NodeId>,
    groups: Vec<Vec<NodeId>>,
    /// Without one of each.
    extra: u64,
    extra_copies: usize,
}

enum Row {
    Group { copies: usize, each: u64, extra: u64 },
    Copy(NodeId),
}

impl Default for Copies {
    fn default() -> Self {
        Self {
            running: None,
            found: None,
            sort: (CopiesBy::Extra, true),
            rows: None,
            lit: None,
            revision: 0,
            seen: None,
        }
    }
}

impl Copies {
    fn look(&mut self, ctx: &egui::Context, tree: &Tree, folder: NodeId) {
        (self.found, self.rows, self.lit) = (None, None, None);
        let since = SystemTime::now();
        let files = candidates(tree, folder, WORTH_COMPARING);
        let progress = Arc::new(Comparing::default());
        let shared = progress.clone();
        let task = Task::spawn(ctx, move || find_duplicates(files, &shared));
        self.running = Some(Running { folder, since, progress, task });
    }

    pub fn refresh(&mut self, tree: &Tree, folder: NodeId, revision: u32, metric: Metric) {
        if let Some(running) = &self.running
            && let Some(found) = running.task.poll()
        {
            let (folder, since) = (running.folder, running.since);
            self.running = None;
            self.found = found.map(|Duplicates { mut groups, unreadable }| {
                groups.iter_mut().for_each(|group| best_first(tree, group));
                Found { folder, since, groups, unreadable }
            });
        }
        let Some(found) = self.found.as_ref().filter(|found| is_in(tree, folder, found.folder))
        else {
            self.rows = None;
            return;
        };
        let key = (folder, self.sort, revision, metric);
        if self.rows.as_ref().is_none_or(|(old, _)| *old != key) {
            self.rows = Some((key, rows(&found.groups, tree, folder, metric, self.sort)));
        }
        if self.lit.as_ref().is_none_or(|(old, _)| *old != revision) {
            let copies: Vec<NodeId> =
                remaining(&found.groups, tree).into_iter().flatten().collect();
            self.lit = Some((revision, Matches::of(tree, &copies)));
            self.revision += 1;
        }
    }

    /// The files that are listed.
    pub fn items(&self) -> &[NodeId] {
        self.rows.as_ref().map_or(&[], |(_, rows)| &rows.ids)
    }

    /// All copies, and a number that changes with them.
    pub fn lit(&self) -> Option<(&Matches, u32)> {
        let (_, matches) = self.lit.as_ref().filter(|_| self.rows.is_some())?;
        Some((matches, self.revision))
    }

    /// For when it turned out that the copies of `id` are not what they were.
    pub fn forget(&mut self, id: NodeId) {
        if let Some(found) = &mut self.found {
            found.groups.retain(|group| !group.contains(&id));
        }
    }

    fn groups<'a>(&'a self, tree: &'a Tree) -> impl Iterator<Item = Vec<NodeId>> + 'a {
        self.found.iter().flat_map(|found| remaining(&found.groups, tree))
    }

    /// Warns if nothing would be left of some files.
    pub fn warning(&self, tree: &Tree, items: &[NodeId]) -> Option<String> {
        let items: HashSet<NodeId> = items.iter().copied().collect();
        let lost: Vec<NodeId> = self
            .groups(tree)
            .filter(|group| group.iter().all(|&id| goes(tree, &items, id)))
            .map(|group| group[0])
            .collect();
        match lost[..] {
            [] => None,
            [id] => {
                let name = tree.name(id).to_string_lossy();
                Some(format!("This includes every copy of “{name}”. None would be left."))
            }
            _ => Some(format!(
                "This includes every copy of {} files. None would be left of those.",
                format_count(lost.len() as u64)
            )),
        }
    }

    /// What to check right before deleting `items`.
    pub fn checks(&self, tree: &Tree, items: &[NodeId]) -> Vec<Check> {
        let Some(since) = self.found.as_ref().map(|found| found.since) else { return Vec::new() };
        let going: HashSet<NodeId> = items.iter().copied().collect();
        let stored = |id: NodeId| {
            let node = tree.node(id);
            Stored { path: tree.path(id), size: node.size, modified: node.modified, since }
        };
        self.groups(tree)
            .filter(|group| group.iter().any(|id| going.contains(id)))
            .filter_map(|group| {
                let (extra, kept): (Vec<_>, Vec<_>) =
                    group.into_iter().partition(|&id| goes(tree, &going, id));
                let place = |id| items.iter().position(|&item| item == id);
                let extra = extra.into_iter().filter_map(|id| Some((place(id)?, stored(id))));
                let check =
                    Check { extra: extra.collect(), kept: kept.into_iter().map(stored).collect() };
                // Otherwise, all of them are meant to go.
                (!check.kept.is_empty()).then_some(check)
            })
            .collect()
    }
}

/// Copies of which some are about to be deleted.
pub struct Check {
    /// With their place among everything that is being deleted.
    extra: Vec<(usize, Stored)>,
    kept: Vec<Stored>,
}

/// A file as it was when it was compared.
struct Stored {
    path: PathBuf,
    size: u64,
    modified: u32,
    since: SystemTime,
}

impl Stored {
    fn is_unchanged(&self) -> bool {
        let Ok(meta) = fs::symlink_metadata(&self.path) else { return false };
        let Ok(modified) = meta.modified() else { return false };
        let seconds = modified.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        meta.is_file()
            && meta.len() == self.size
            && (modified <= self.since || seconds == u64::from(self.modified))
    }
}

/// Like [`delete::delete`], but leaves alone what may no longer have another
/// copy.
pub fn delete_checked(
    paths: &[PathBuf],
    method: Method,
    owner: Owner,
    checks: &[Check],
) -> Vec<Result<(), String>> {
    let mut stays = vec![false; paths.len()];
    for check in checks {
        let is_kept = check.kept.iter().any(Stored::is_unchanged);
        for (place, extra) in &check.extra {
            stays[*place] = !is_kept || !extra.is_unchanged();
        }
    }
    let going = paths.iter().zip(&stays).filter(|(_, stays)| !**stays);
    let going: Vec<PathBuf> = going.map(|(path, _)| path.clone()).collect();
    let mut results = match going.is_empty() {
        true => Vec::new(),
        false => delete::delete(&going, method, owner),
    }
    .into_iter();
    stays
        .into_iter()
        .map(|stays| match stays {
            true => Err(NO_LONGER_A_COPY.to_owned()),
            false => results.next().unwrap_or_else(|| Err("Nothing happened.".to_owned())),
        })
        .collect()
}

fn is_in(tree: &Tree, id: NodeId, folder: NodeId) -> bool {
    tree.ancestors(id).any(|id| id == folder)
}

/// Whether `id` is one of `items` or in one.
fn goes(tree: &Tree, items: &HashSet<NodeId>, id: NodeId) -> bool {
    tree.ancestors(id).any(|id| items.contains(&id))
}

/// Without what has been deleted, and what is no longer there twice.
fn remaining(groups: &[Vec<NodeId>], tree: &Tree) -> Vec<Vec<NodeId>> {
    let left = groups.iter().map(|group| {
        let left = group.iter().copied().filter(|&id| tree.exists(id));
        left.collect::<Vec<_>>()
    });
    left.filter(|group| group.len() > 1).collect()
}

/// Puts the one to keep first: one that cannot be deleted anyway, or else one
/// that does not look like a copy. Of those, the one that was there first, but
/// copying mostly keeps the time of the last change. So then the shortest path.
fn best_first(tree: &Tree, group: &mut [NodeId]) {
    group.sort_by_cached_key(|&id| {
        let (path, modified) = (tree.path(id), tree.node(id).modified);
        (
            delete::refusal(&path).is_none(),
            is_named_like_a_copy(&path),
            path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("Downloads")),
            if modified == 0 { u32::MAX } else { modified },
            path.components().count(),
            path.as_os_str().len(),
            path,
        )
    });
}

/// As in "a (1).jpg", "a - Copy.jpg" and "a copy 2.jpg".
fn is_named_like_a_copy(path: &Path) -> bool {
    let name = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let is_number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let numbered = name.strip_suffix(')').and_then(|name| name.rsplit_once(" ("));
    let name = match name.rsplit_once(' ') {
        Some((before, number)) if is_number(number) => before,
        _ => &name,
    };
    numbered.is_some_and(|(_, number)| is_number(number)) || name.ends_with(" copy")
}

/// The groups that have a copy in `folder`. The others can be elsewhere.
fn rows(
    groups: &[Vec<NodeId>],
    tree: &Tree,
    folder: NodeId,
    metric: Metric,
    (by, descending): (CopiesBy, bool),
) -> Rows {
    let weight = |id: NodeId| tree.node(id).weight(metric);
    let mut groups: Vec<(u64, Vec<NodeId>)> = remaining(groups, tree)
        .into_iter()
        .filter(|group| group.iter().any(|&id| is_in(tree, id, folder)))
        .map(|group| {
            let all: u64 = group.iter().map(|&id| weight(id)).sum();
            let largest = group.iter().map(|&id| weight(id)).max().unwrap_or(0);
            (all - largest, group)
        })
        .collect();
    let latest =
        |group: &[NodeId]| group.iter().map(|&id| tree.node(id).modified).max().unwrap_or(0);
    let directed = |order: Ordering| if descending { order.reverse() } else { order };
    groups.sort_by(|(a_extra, a), (b_extra, b)| {
        let name = |id| tree.name(id).as_encoded_bytes();
        let names = compare_names(name(a[0]), name(b[0]));
        match by {
            CopiesBy::Name => directed(names),
            CopiesBy::Extra => directed(a_extra.cmp(b_extra)).then(names),
            CopiesBy::Date => directed(latest(a).cmp(&latest(b))).then(names),
        }
    });

    let mut listed = Rows::default();
    for (extra, group) in groups {
        let each = group.iter().map(|&id| weight(id)).max().unwrap_or(0);
        listed.rows.push(Row::Group { copies: group.len(), each, extra });
        listed.rows.extend(group.iter().map(|&id| Row::Copy(id)));
        listed.ids.extend(&group);
        listed.extra += extra;
        listed.extra_copies += group.len() - 1;
        listed.groups.push(group);
    }
    listed
}

impl Results {
    /// Picks all copies of the listed files except for one each, or only those
    /// of `kept`. Nothing is deleted by that.
    pub(super) fn pick_extras(&mut self, settings: &Settings, kept: Option<NodeId>) {
        if methods(settings).is_empty() {
            return;
        }
        let tree = &self.scan.tree;
        let around = kept.and_then(|id| self.picked.around(tree, id));
        if let (Some(kept), Some(folder)) = (kept, around) {
            let (kept, folder) = (self.name(kept), self.name(folder));
            let text = format!("“{kept}” is included in “{folder}”, so it cannot be kept.");
            self.notice = Some((text, false));
            return;
        }
        let picked: HashSet<NodeId> = self.picked.items().iter().copied().collect();
        let mut extras = Vec::new();
        for group in self.copies.rows.iter().flat_map(|(_, rows)| &rows.groups) {
            let keep = match kept {
                Some(kept) if group.contains(&kept) => kept,
                Some(_) => continue,
                // Not one that was picked by hand before.
                None => match group.iter().find(|&&id| !goes(tree, &picked, id)) {
                    Some(&id) => id,
                    None => continue,
                },
            };
            let others = group.iter().copied().filter(|&id| id != keep);
            extras.extend(others.filter(|&id| self.refusal(id).is_none()));
        }
        (self.selected, self.chosen) = (None, false);
        let added = self.picked.exchange(&self.scan.tree, &extras, kept);
        let text = match (added, extras.is_empty()) {
            (0, true) => "None of the other copies can be deleted here.".to_owned(),
            (0, false) => "All of that is selected already.".to_owned(),
            (added, _) => {
                let stays = if kept.is_some() { "this one" } else { "one of each" };
                format!("Selected {}, so that {stays} stays.", count_items(added))
            }
        };
        self.notice = Some((text, false));
    }

    /// As if they had been found, for the pictures.
    #[cfg(all(test, windows))]
    pub fn show_copies(&mut self, mut groups: Vec<Vec<NodeId>>) {
        groups.iter_mut().for_each(|group| best_first(&self.scan.tree, group));
        let since = SystemTime::now();
        self.copies.found = Some(Found { folder: ROOT, since, groups, unreadable: 0 });
    }

    pub(super) fn duplicates_table(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        actions: &mut Vec<Action>,
    ) {
        if let Some(running) = &self.copies.running {
            if comparing(ui, &running.progress) {
                self.copies.running = None;
            }
            return;
        }
        let Some((_, rows)) = &self.copies.rows else {
            if self.start_screen(ui) {
                self.copies.look(ui.ctx(), &self.scan.tree, self.folder);
            }
            return;
        };
        let unreadable = self.copies.found.as_ref().map_or(0, |found| found.unreadable);
        if rows.rows.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.weak("Nothing is here twice.");
                note_unreadable(ui, unreadable);
            });
            return;
        }
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_size(size);
            let button = egui::Button::new("Select extras");
            let button = ui.add_enabled(!methods(settings).is_empty(), button);
            let button = button
                .on_hover_text("Selects all but one of each, to look through and then delete them.")
                .on_disabled_hover_text("Deleting is turned off in the settings.");
            if button.clicked() {
                actions.push(Action::PickExtras(None));
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let copies = match rows.extra_copies {
                    1 => "1 extra copy".to_owned(),
                    n => format!("{} extra copies", format_count(n as u64)),
                };
                let text = format!("{} in {copies}", format_size(rows.extra));
                ui.add(Label::new(text).truncate());
            });
        });
        note_unreadable(ui, unreadable);

        let tree = &self.scan.tree;
        let scroll_to = self.scroll_to.and_then(|wanted| {
            rows.rows.iter().position(|row| matches!(row, Row::Copy(id) if *id == wanted))
        });
        let partly = HashSet::new();
        let title = |text, by, hint, align| Title { text, by, hint, align };
        let titles = [
            title("Name", CopiesBy::Name, "Sort by name", Align::Min),
            title("Extra", CopiesBy::Extra, "Sort by space of the extra copies", Align::Max),
            title("Changed", CopiesBy::Date, "Sort by last change", Align::Max),
        ];
        let mut table = table(ui, self.tab as usize)
            .column(Column::remainder().at_least(100.0).clip(true))
            .column(Column::exact(72.0))
            .column(Column::exact(74.0));
        let seen = (self.folder, self.copies.sort);
        if self.copies.seen != Some(seen) {
            table = table.vertical_scroll_offset(0.0);
        }
        if let Some(row) = scroll_to {
            table = table.scroll_to_row(row, None);
        }
        let mut sort_by = None;
        let table = table.header(HEADER_HEIGHT, |row| {
            sort_by = header(row, &titles, self.copies.sort);
        });
        table.body(|body| {
            body.rows(ROW_HEIGHT, rows.rows.len(), |mut row| {
                let id = match rows.rows[row.index()] {
                    Row::Copy(id) => id,
                    Row::Group { copies, each, extra } => {
                        row.col(|ui| {
                            let copies = format_count(copies as u64);
                            ui.strong(format!("{copies} copies, {} each", format_size(each)));
                        });
                        row.col(|ui| number(ui, RichText::new(format_size(extra)).strong()));
                        row.col(|_| {});
                        return;
                    }
                };
                let picked = self.picked.contains(id);
                row.set_selected(self.selected == Some(id) || picked);
                let path = tree.path(id);
                row.col(|ui| {
                    ui.add_space(8.0);
                    name_cell(ui, tree, id, self.mark(id, &partly), None);
                    let folder = path.parent().map(|folder| shorten(folder, tree));
                    if let Some(folder) = folder.filter(|_| ui.available_width() > 40.0) {
                        ui.add(Label::new(RichText::new(folder).small().weak()).truncate());
                    }
                });
                row.col(|_| {});
                row.col(|ui| {
                    let modified = tree.node(id).modified;
                    if modified > 0 {
                        number(ui, RichText::new(format_date(modified)).small().weak());
                    }
                });

                let response = row.response();
                self.click(&response, id, actions);
                response.context_menu(|ui| {
                    if !methods(settings).is_empty() && ui.button("Keep only this one").clicked() {
                        actions.push(Action::PickExtras(Some(id)));
                        ui.close();
                    }
                    self.menu(ui, settings, id, true, actions);
                });
                response.on_hover_text(path.display().to_string());
            });
        });
        self.scroll_to = None;
        self.copies.seen = Some(seen);
        if let Some(wanted) = sort_by {
            self.copies.sort = next_sort(self.copies.sort, wanted, wanted != CopiesBy::Name);
        }
    }

    /// Says what it is about before anything is read. Returns whether to start.
    fn start_screen(&self, ui: &mut Ui) -> bool {
        ui.add_space(24.0);
        let text = match self.folder {
            ROOT => "Look for duplicates".to_owned(),
            folder => format!("Look for duplicates in “{}”", self.name(folder)),
        };
        ui.vertical_centered(|ui| {
            ui.set_max_width(320.0);
            ui.label("Finds files with the same contents, whatever they are called.");
            ui.add_space(6.0);
            let button = egui::Button::new(RichText::new(text)).truncate();
            let clicked = ui.add(button).clicked();
            ui.add_space(6.0);
            let smallest = format_size(WORTH_COMPARING);
            let note = format!(
                "Files of the same size are read to compare them, so this can take a few minutes. \
                 Leaves out files below {smallest}, hidden folders, and those of programs and of \
                 the system."
            );
            ui.label(RichText::new(note).small().color(theme::palette(ui).ink_soft));
            clicked
        })
        .inner
    }
}

/// Relative to what was scanned, as everything else would be the same.
fn shorten(folder: &Path, tree: &Tree) -> String {
    match folder.strip_prefix(tree.root_path()) {
        Ok(below) if !below.as_os_str().is_empty() => below.display().to_string(),
        _ => folder.display().to_string(),
    }
}

fn note_unreadable(ui: &mut Ui, files: u32) {
    let text = match files {
        0 => return,
        1 => "1 file could not be compared.".to_owned(),
        n => format!("{} files could not be compared.", format_count(n.into())),
    };
    let text = RichText::new(text).small().color(theme::palette(ui).ink_soft);
    ui.label(text)
        .on_hover_text("They are in use, have changed since the scan or need more rights.");
}

/// Shows how far it is. Returns whether to stop.
fn comparing(ui: &mut Ui, progress: &Comparing) -> bool {
    ui.ctx().request_repaint_after(Duration::from_millis(100));
    let (text, done, all) = match progress.stage() {
        Stage::Samples { done, files } => {
            let text = match files {
                0 => "Looking for files of the same size…".to_owned(),
                _ => format!("Comparing parts of {} files…", format_count(files)),
            };
            (text, done, files)
        }
        Stage::Contents { done, bytes } => {
            let text = format!("Read {} of {}", format_size(done), format_size(bytes));
            (text, done, bytes)
        }
    };
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.set_max_width(280.0);
        ui.label(text);
        ui.add_space(6.0);
        usage_bar(ui, done as f32 / all.max(1) as f32, 6.0);
        ui.add_space(10.0);
        ui.button("Stop").clicked()
    })
    .inner
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;

    use eframe::egui::PointerButton;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::Tab;
    use super::super::tests::{State, click, double_click, harness, look, names, undo};
    use super::*;
    use crate::settings::Deleting;
    use crate::treemap::Look;

    /// Files of a bit more than 1 MB, the same for the same letter.
    fn folder(files: &[(&str, u8)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, letter) in files {
            write(&dir.path().join(name), *letter);
        }
        dir
    }

    fn write(path: &Path, letter: u8) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        file.write_all(&vec![letter; 1_100_000 + usize::from(letter) * 1000]).unwrap();
        // As if all of them had been copied from somewhere.
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000)).unwrap();
        // Until then, its space is not known on every system.
        file.sync_all().unwrap();
    }

    fn sample() -> tempfile::TempDir {
        folder(&[
            ("a.mp4", b'a'),
            ("backup/old/a.mp4", b'a'),
            ("backup/a copy.mp4", b'a'),
            ("backup/z.zip", b'z'),
            ("downloads/z (1).zip", b'z'),
            ("only.zip", b'o'),
        ])
    }

    fn open(dir: &tempfile::TempDir, deleting: Deleting) -> Harness<'static, State> {
        let tree = diskah_core::scan(dir.path(), &Default::default()).unwrap().tree;
        let mut harness = harness(tree, deleting);
        click(&mut harness, "Duplicates");
        harness
    }

    pub fn wait(harness: &mut Harness<'_, State>) {
        for _ in 0..1000 {
            if harness.state().results.copies.running.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
        }
        harness.run_steps(3);
    }

    fn look_for_them(harness: &mut Harness<'_, State>) {
        click(harness, "Look for duplicates");
        wait(harness);
    }

    fn picked(harness: &Harness<'_, State>) -> Vec<String> {
        let results = &harness.state().results;
        let tree = &results.scan.tree;
        let path = |&id: &NodeId| tree.path(id);
        let below = |path: PathBuf| path.strip_prefix(tree.root_path()).unwrap().to_owned();
        let mut picked: Vec<String> = results
            .picked
            .items()
            .iter()
            .map(|id| below(path(id)).display().to_string().replace('\\', "/"))
            .collect();
        picked.sort();
        picked
    }

    #[test]
    fn nothing_is_read_before_it_is_asked_for() {
        let dir = sample();
        let harness = open(&dir, Deleting::RecycleBin);
        assert!(names(&harness).is_empty());
        assert!(harness.state().results.copies.running.is_none());
    }

    #[test]
    fn copies_are_listed_together_with_the_most_extra_space_first() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        look_for_them(&mut harness);
        assert_eq!(
            names(&harness),
            ["a.mp4", "a.mp4", "a copy.mp4", "z.zip", "z (1).zip"],
            "what is named like a copy comes last"
        );
        assert!(harness.query_by_label_contains("in 3 extra copies").is_some());
        assert!(harness.query_by_label_contains("3 copies, ").is_some());

        click(&mut harness, "Name");
        click(&mut harness, "Name");
        assert_eq!(names(&harness)[0], "z.zip");

        // Only what has a copy in the folder, with the others elsewhere.
        click(&mut harness, "Contents");
        double_click(&mut harness, "downloads");
        click(&mut harness, "Duplicates");
        assert_eq!(names(&harness), ["z.zip", "z (1).zip"]);
    }

    #[test]
    fn copies_light_up_on_the_map() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        assert_eq!(look(&harness, "only.zip"), Look::Normal);
        look_for_them(&mut harness);
        assert_eq!(look(&harness, "only.zip"), Look::Faded);
        assert_eq!(look(&harness, "z (1).zip"), Look::Found);
        click(&mut harness, "Contents");
        assert_eq!(look(&harness, "only.zip"), Look::Normal);
    }

    #[test]
    fn extras_are_picked_in_one_go_and_one_of_each_stays() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        look_for_them(&mut harness);
        click(&mut harness, "Select extras");
        let extras = ["backup/a copy.mp4", "backup/old/a.mp4", "downloads/z (1).zip"];
        assert_eq!(picked(&harness), extras);
        click(&mut harness, "Select extras");
        assert_eq!(picked(&harness), extras, "nothing is left to pick");

        undo(&mut harness);
        assert!(picked(&harness).is_empty());

        // What was picked by hand is not the one to stay.
        harness.get_by_label("z.zip").click();
        harness.run_steps(3);
        click(&mut harness, "Select extras");
        assert_eq!(picked(&harness), ["backup/a copy.mp4", "backup/old/a.mp4", "backup/z.zip"]);
    }

    #[test]
    fn one_copy_can_be_chosen_to_stay() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        look_for_them(&mut harness);
        harness.get_by_label("a copy.mp4").click_button(PointerButton::Secondary);
        harness.run_steps(3);
        click(&mut harness, "Keep only this one");
        assert_eq!(picked(&harness), ["a.mp4", "backup/old/a.mp4"]);
    }

    #[test]
    fn extras_cannot_be_picked_when_deleting_is_off() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::Off);
        look_for_them(&mut harness);
        click(&mut harness, "Select extras");
        assert!(picked(&harness).is_empty() && !harness.state().results.picked.is_on());
    }

    #[test]
    fn it_leads_to_the_folder_of_a_copy_and_back() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        look_for_them(&mut harness);
        double_click(&mut harness, "z (1).zip");
        assert!(harness.state().results.tab == Tab::Contents);
        assert_eq!(names(&harness), ["z (1).zip"]);
        click(&mut harness, "Duplicates");
        assert_eq!(names(&harness).len(), 5);
        let results = &harness.state().results;
        assert_eq!(results.name(results.selected.unwrap()), "z (1).zip");
    }

    /// Answers the question about deleting what is picked for good.
    fn delete(harness: &mut Harness<'_, State>) {
        click(harness, "I understand this cannot be undone");
        harness.get_by_label("Delete permanently").click();
        harness.step();
        for _ in 0..1000 {
            if harness.state().results.running.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
        }
        harness.run_steps(3);
    }

    #[test]
    fn deleting_extras_leaves_nothing_twice() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBinAndPermanent);
        look_for_them(&mut harness);
        click(&mut harness, "Select extras");
        click(&mut harness, "Delete 3 items permanently…");
        assert!(harness.query_by_label_contains("every copy").is_none());
        delete(&mut harness);
        let exists = |name: &str| dir.path().join(name).exists();
        assert!(exists("a.mp4") && exists("backup/z.zip") && exists("only.zip"));
        assert!(!exists("backup/a copy.mp4") && !exists("downloads/z (1).zip"));
        assert!(names(&harness).is_empty());
        assert!(harness.query_by_label("Nothing is here twice.").is_some());
    }

    #[test]
    fn deleting_every_copy_comes_with_a_warning() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBinAndPermanent);
        look_for_them(&mut harness);
        click(&mut harness, "Select extras");
        harness.get_by_label("z.zip").click();
        harness.run_steps(3);
        click(&mut harness, "Delete 4 items permanently…");
        assert!(harness.query_by_label_contains("every copy of “z.zip”").is_some());
    }

    #[test]
    fn the_last_copy_is_not_deleted_by_mistake() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBinAndPermanent);
        look_for_them(&mut harness);
        click(&mut harness, "Select extras");
        // Meanwhile, someone deletes one of those that were to stay, and puts
        // something else into an extra copy.
        fs::remove_file(dir.path().join("a.mp4")).unwrap();
        write(&dir.path().join("downloads/z (1).zip"), b'!');
        click(&mut harness, "Delete 3 items permanently…");
        delete(&mut harness);
        for name in ["backup/a copy.mp4", "backup/old/a.mp4", "downloads/z (1).zip"] {
            assert!(dir.path().join(name).exists(), "{name}");
        }
        assert!(harness.query_by_label_contains(NO_LONGER_A_COPY).is_some());
        assert!(names(&harness).is_empty(), "nobody knows any more whether they are copies");
    }

    #[test]
    fn names_tell_which_one_is_a_copy() {
        for name in ["a (1).jpg", "a (12).tar", "a - Copy.jpg", "a copy.jpg", "a copy 2.jpg"] {
            assert!(is_named_like_a_copy(Path::new(name)), "{name}");
        }
        for name in ["a.jpg", "a (b).jpg", "a(1).jpg", "copy.jpg", "photocopy.jpg", "a 2.jpg"] {
            assert!(!is_named_like_a_copy(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn it_can_be_stopped() {
        let dir = sample();
        let mut harness = open(&dir, Deleting::RecycleBin);
        let progress = Arc::new(Comparing::default());
        let shared = progress.clone();
        let endless = move || {
            while !shared.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            None
        };
        let task = Task::spawn(&harness.ctx, endless);
        let since = SystemTime::now();
        harness.state_mut().results.copies.running =
            Some(Running { folder: ROOT, since, progress: progress.clone(), task });
        harness.run_steps(3);
        assert!(harness.query_by_label("Look for duplicates").is_none());
        click(&mut harness, "Stop");
        assert!(progress.is_cancelled());
        assert!(harness.query_by_label("Look for duplicates").is_some());
    }

    #[test]
    fn the_largest_group_comes_first_even_with_few_copies() {
        let tree = Tree::from_files(
            PathBuf::from("root"),
            &[("a", 10), ("b/a", 10), ("c/a", 10), ("big", 100), ("b/big", 100)],
        );
        let id = |path: &str| tree.find(&Path::new("root").join(path)).unwrap();
        let groups = [vec![id("a"), id("b/a"), id("c/a")], vec![id("big"), id("b/big")]];
        let list = |folder| rows(&groups, &tree, folder, Metric::OnDisk, (CopiesBy::Extra, true));
        let all = list(ROOT);
        assert_eq!((all.extra, all.extra_copies), (120, 3));
        assert_eq!(all.groups, [groups[1].clone(), groups[0].clone()]);
        assert_eq!(list(id("c")).groups, [groups[0].clone()]);
    }
}
