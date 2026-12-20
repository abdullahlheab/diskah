//! What has changed since an earlier scan of the same folder.

use std::cmp::Ordering;

use diskah_core::{
    Change, Changed, Kind, Matches, Metric, NodeId, Snapshot, Tree, compare_names, format_size,
};
use eframe::egui::{self, Align, ComboBox, Label, Layout, RichText, Ui, vec2};
use egui_extras::Column;

use super::{Action, Results, next_sort};
use crate::history::{self, DAY, Earlier};
use crate::settings::Settings;
use crate::sys::hidden;
use crate::table::{
    HEADER_HEIGHT, ROW_HEIGHT, Title, folder_icon, header, name_cell, number, swatch, table,
};
use crate::task::Task;
use crate::theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangesBy {
    Name,
    Change,
    Size,
}

pub struct Comparison {
    /// None if scans are not remembered.
    earlier: Option<Earlier>,
    /// Of the earlier scans, the latest first.
    times: Vec<u64>,
    /// When the scan on the screen was made.
    now: u64,
    /// The time of the earlier scan the user wants to see.
    pub chosen: Option<u64>,
    pub sort: (ChangesBy, bool),
    loading: Option<(u64, Task<Option<Snapshot>>)>,
    loaded: Option<(u64, Snapshot)>,
    rows: Option<(RowsKey, Rows)>,
    /// What has grown anywhere, to light up on the map.
    grown: Option<(GrownKey, Matches)>,
    /// Counts how often that has changed.
    revision: u32,
}

/// Folder, order, revision of the tree and time of the earlier scan.
type RowsKey = (NodeId, (ChangesBy, bool), u32, Metric, u64);
type GrownKey = (u32, Metric, u64);

struct Rows {
    before: Option<u64>,
    now: u64,
    difference: i64,
    changes: Vec<Change>,
    /// Those of the changes that are still there, in the same order.
    ids: Vec<NodeId>,
    /// What is too small to be listed adds up to this.
    small: i64,
}

impl Default for Comparison {
    fn default() -> Self {
        Self {
            earlier: None,
            times: Vec::new(),
            now: 0,
            chosen: None,
            sort: (ChangesBy::Change, true),
            loading: None,
            loaded: None,
            rows: None,
            grown: None,
            revision: 0,
        }
    }
}

impl Comparison {
    /// For a scan made `now`, before that is among the `earlier` ones.
    pub fn new(earlier: Earlier, now: u64) -> Self {
        let times = earlier.times(now);
        Self { earlier: Some(earlier), times, now, ..Self::default() }
    }

    /// Which earlier scan to compare with: a month is a good time to look back
    /// on, unless the user wants something else.
    fn time(&self) -> Option<u64> {
        let month_ago = self.now.saturating_sub(30 * DAY);
        let closest = || self.times.iter().copied().min_by_key(|time| time.abs_diff(month_ago));
        self.chosen.filter(|time| self.times.contains(time)).or_else(closest)
    }

    fn load(&mut self, ctx: &egui::Context) {
        let (Some(time), Some(earlier)) = (self.time(), &self.earlier) else { return };
        let loading = self.loading.as_ref().map(|(time, _)| *time);
        let loaded = self.loaded.as_ref().map(|(time, _)| *time);
        if ![loading, loaded].contains(&Some(time)) {
            let earlier = earlier.clone();
            self.loading = Some((time, Task::spawn(ctx, move || earlier.load(time))));
        }
    }

    pub fn refresh(&mut self, tree: &Tree, folder: NodeId, revision: u32, metric: Metric) {
        if let Some((time, task)) = &self.loading
            && let Some(loaded) = task.poll()
        {
            match loaded {
                Some(snapshot) => self.loaded = Some((*time, snapshot)),
                // There is nothing to see there, so on to the next best one.
                None => self.times.retain(|other| other != time),
            }
            self.loading = None;
        }
        let wanted = self.time();
        let Some((time, snapshot)) = self.loaded.as_ref().filter(|(time, _)| Some(*time) == wanted)
        else {
            (self.rows, self.grown) = (None, None);
            return;
        };
        let key = (folder, self.sort, revision, metric, *time);
        if self.rows.as_ref().is_none_or(|(old, _)| *old != key) {
            self.rows = Some((key, rows(snapshot, tree, folder, metric, self.sort)));
        }
        let key = (revision, metric, *time);
        if self.grown.as_ref().is_none_or(|(old, _)| *old != key) {
            let grown = snapshot.grown(tree, metric);
            self.grown = Some((key, Matches::of(tree, &grown)));
            self.revision += 1;
        }
    }

    /// What is listed and still there.
    pub fn items(&self) -> &[NodeId] {
        self.rows.as_ref().map_or(&[], |(_, rows)| &rows.ids)
    }

    /// What has grown, and a number that changes with it.
    pub fn grown(&self) -> Option<(&Matches, u32)> {
        self.grown.as_ref().map(|(_, matches)| (matches, self.revision))
    }
}

fn rows(
    snapshot: &Snapshot,
    tree: &Tree,
    folder: NodeId,
    metric: Metric,
    (by, descending): (ChangesBy, bool),
) -> Rows {
    let changes = snapshot.changes(tree, folder, metric);
    let (before, now, small) = (changes.before, changes.now, changes.small);
    let difference = changes.difference();
    let name = |change: &Change| match &change.item {
        Changed::Here { id, .. } => tree.name(*id).to_string_lossy().into_owned(),
        Changed::Gone { name, .. } => name.clone(),
    };
    let mut items: Vec<_> =
        changes.items.into_iter().map(|change| (name(&change), change)).collect();
    let directed = |order: Ordering| if descending { order.reverse() } else { order };
    items.sort_by(|(a_name, a), (b_name, b)| {
        let names = compare_names(a_name.as_bytes(), b_name.as_bytes());
        match by {
            ChangesBy::Name => directed(names),
            ChangesBy::Change => directed(a.difference().cmp(&b.difference())).then(names),
            ChangesBy::Size => directed(a.now.cmp(&b.now)).then(names),
        }
    });
    let changes: Vec<Change> = items.into_iter().map(|(_, change)| change).collect();
    let ids = changes.iter().filter_map(id).collect();
    Rows { before, now, difference, changes, ids, small }
}

/// Unless it is gone.
fn id(change: &Change) -> Option<NodeId> {
    match change.item {
        Changed::Here { id, .. } => Some(id),
        Changed::Gone { .. } => None,
    }
}

/// With a sign.
fn format_difference(bytes: i64) -> String {
    let sign = match bytes {
        0 => "",
        1.. => "+",
        _ => "−",
    };
    format!("{sign}{}", format_size(bytes.unsigned_abs()))
}

fn then_and_now(before: Option<u64>, now: Option<u64>) -> String {
    let before = before.map_or("not there".to_owned(), format_size);
    format!("Then {before}, now {}", now.map_or("gone".to_owned(), format_size))
}

impl Results {
    /// Keeps the scan for later, and makes the `earlier` ones of the same folder
    /// available to compare it with.
    pub fn remember(&mut self, earlier: Earlier) {
        let now = history::now();
        self.comparison = Comparison::new(earlier.clone(), now);
        let snapshot = Snapshot::new(&self.scan.tree, now, self.sees_everything());
        // Nobody needs to wait for that. If it fails, there is less to compare
        // with, which is not worth a message.
        std::thread::spawn(move || earlier.save(&snapshot));
    }

    fn sees_everything(&self) -> bool {
        self.scan.unreadable.is_empty()
    }

    pub(super) fn changes_table(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        actions: &mut Vec<Action>,
    ) {
        self.comparison.load(ui.ctx());
        let Some(time) = self.comparison.time() else {
            let text = match self.comparison.earlier {
                Some(_) => {
                    "Nothing to compare with yet. From now on, every scan is remembered, so the \
                     next one shows here what has changed."
                }
                None => "To see what has changed, turn on “Remember scans” in the settings.",
            };
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.set_max_width(300.0);
                ui.weak(text);
            });
            return;
        };
        self.earlier_scan(ui, time);
        self.comparison.refresh(&self.scan.tree, self.folder, self.revision, settings.metric);
        let Some((_, rows)) = &self.comparison.rows else { return };
        if rows.changes.is_empty() && rows.small == 0 {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| ui.weak("Nothing has changed here."));
            return;
        }

        let tree = &self.scan.tree;
        let selected = self.selected.and_then(|id| self.row_of(id));
        let scroll_to = self.scroll_to.and_then(|id| self.row_of(id));
        let scroll_to = scroll_to
            .and_then(|row| rows.changes.iter().position(|change| id(change) == Some(row)));
        let partly = self.partly_picked();
        let title = |text, by, hint, align| Title { text, by, hint, align };
        let titles = [
            title("Name", ChangesBy::Name, "Sort by name", Align::Min),
            title("Change", ChangesBy::Change, "Sort by change", Align::Max),
            title("Size", ChangesBy::Size, "Sort by size now", Align::Max),
        ];
        let mut table = table(ui, self.tab as usize)
            .column(Column::remainder().at_least(100.0).clip(true))
            .column(Column::exact(80.0))
            .column(Column::exact(72.0));
        let seen = (self.folder, self.comparison.sort, time);
        if self.lists.seen_changes != Some(seen) {
            table = table.vertical_scroll_offset(0.0);
        }
        if let Some(row) = scroll_to {
            table = table.scroll_to_row(row, None);
        }
        let mut sort_by = None;
        let count = rows.changes.len() + usize::from(rows.small != 0);
        let table = table.header(HEADER_HEIGHT, |row| {
            sort_by = header(row, &titles, self.comparison.sort);
        });
        table.body(|body| {
            body.rows(ROW_HEIGHT, count, |mut row| {
                let Some(change) = rows.changes.get(row.index()) else {
                    row.col(|ui| {
                        ui.weak("Smaller things");
                    });
                    row.col(|ui| number(ui, RichText::new(format_difference(rows.small)).weak()));
                    row.col(|_| {});
                    row.response().on_hover_text(
                        "Files and folders below 1 MB are not remembered one by one. This is the \
                         change of all of them together.",
                    );
                    return;
                };
                let (id, mostly) = match &change.item {
                    Changed::Here { id, mostly } => (*id, *mostly),
                    Changed::Gone { name, is_dir } => {
                        row.col(|ui| {
                            match is_dir {
                                true => folder_icon(ui),
                                false => swatch(ui, Kind::of(name.as_ref())),
                            }
                            ui.label(RichText::new("gone").small().weak());
                            ui.add(Label::new(RichText::new(name).weak()).truncate());
                        });
                        row.col(|ui| number(ui, format_difference(change.difference())));
                        row.col(|_| {});
                        row.response().on_hover_text(then_and_now(change.before, None));
                        return;
                    }
                };
                row.set_selected(selected == Some(id) || self.picked.contains(id));
                row.col(|ui| {
                    let remark = change.before.is_none().then_some("new");
                    name_cell(ui, tree, id, self.mark(id, &partly), remark);
                    if let Some(mostly) = mostly
                        && let Ok(way) = tree.path(mostly).strip_prefix(tree.path(id))
                        && ui.available_width() > 60.0
                    {
                        let text = format!("mostly {}", way.display());
                        ui.add(Label::new(RichText::new(text).small().weak()).truncate());
                    }
                });
                row.col(|ui| number(ui, format_difference(change.difference())));
                row.col(|ui| number(ui, format_size(change.now)));

                let response = row.response();
                self.click(&response, id, actions);
                response.context_menu(|ui| {
                    if let Some(mostly) = mostly
                        && ui.button(format!("Go to “{}”", self.name(mostly))).clicked()
                    {
                        actions.push(Action::Enter(mostly));
                        ui.close();
                    }
                    self.menu(ui, settings, id, true, actions);
                });
                response.on_hover_ui(|ui| {
                    ui.set_max_width(380.0);
                    ui.label(then_and_now(change.before, Some(change.now)));
                    let text = if tree.node(id).is_hidden() {
                        hidden::explain(tree, id).to_owned()
                    } else if let Some(mostly) = mostly {
                        format!("Most of the change is in {}", tree.path(mostly).display())
                    } else {
                        tree.path(id).display().to_string()
                    };
                    ui.label(RichText::new(text).small().weak());
                });
            });
        });
        self.scroll_to = None;
        self.lists.seen_changes = Some(seen);
        if let Some(wanted) = sort_by {
            let sort = next_sort(self.comparison.sort, wanted, wanted != ChangesBy::Name);
            self.comparison.sort = sort;
        }
    }

    /// Which one to compare with, and the change of the whole folder.
    fn earlier_scan(&mut self, ui: &mut Ui, time: u64) {
        let now = history::now();
        let sees_everything = self.sees_everything();
        let comparison = &mut self.comparison;
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.set_min_size(size);
            match &comparison.rows {
                Some((_, rows)) => {
                    let hint = then_and_now(rows.before, Some(rows.now));
                    ui.strong(format_difference(rows.difference)).on_hover_text(hint);
                }
                None => {
                    ui.spinner();
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label("Since");
                let list = ComboBox::from_id_salt("earlier scan")
                    .width((ui.available_width() - 8.0).min(210.0))
                    .selected_text(history::describe(time, now));
                list.show_ui(ui, |ui| {
                    for &other in &comparison.times {
                        let text = history::describe(other, now);
                        if ui.selectable_label(other == time, text).clicked() {
                            comparison.chosen = Some(other);
                        }
                    }
                });
            });
        });
        // With administrator rights, a scan sees more.
        let saw_everything = match &comparison.loaded {
            Some((at, snapshot)) if *at == time => snapshot.complete,
            _ => return,
        };
        let note = match (saw_everything, sees_everything) {
            (false, true) => {
                "That scan could not see into every folder, so what looks new may have been there."
            }
            (true, false) => {
                "This scan cannot see into every folder, so what looks gone may still be there."
            }
            _ => return,
        };
        ui.label(RichText::new(note).small().color(theme::palette(ui).ink_soft));
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use eframe::egui::{Key, PointerButton, Role};
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{State, click, double_click, harness, look, names, press, search};
    use super::*;
    use crate::history::History;
    use crate::settings::Deleting;
    use crate::treemap::Look;

    const MB: u64 = 1 << 20;

    fn tree(files: &[(&str, u64)]) -> Tree {
        let files: Vec<_> = files.iter().map(|&(path, size)| (path, size * MB)).collect();
        Tree::from_files(PathBuf::from(if cfg!(windows) { r"D:\stuff" } else { "/stuff" }), &files)
    }

    fn before() -> Tree {
        tree(&[("movies/a.mp4", 600), ("movies/old/c.mp4", 90), ("backup.zip", 400), ("notes", 5)])
    }

    /// The results of a scan after some changes, with an earlier one for each of
    /// these numbers of days ago.
    fn compared(earlier: &[(u64, Tree)]) -> (tempfile::TempDir, Harness<'static, State>) {
        let dir = tempfile::tempdir().unwrap();
        let kept = History::new(dir.path().to_owned()).of(Path::new("stuff"), None);
        let now = history::now();
        for (days, tree) in earlier {
            kept.save(&Snapshot::new(tree, now - days * DAY - 60, true)).unwrap();
        }
        let after = tree(&[
            ("movies/a.mp4", 600),
            ("movies/new/b.mp4", 300),
            ("backup.zip", 380),
            ("notes", 5),
            ("game.iso", 50),
        ]);
        let mut harness = harness(after, Deleting::RecycleBin);
        harness.state_mut().results.comparison = Comparison::new(kept, now);
        click(&mut harness, "Changes");
        (dir, harness)
    }

    fn wait(harness: &mut Harness<'_, State>) {
        for _ in 0..500 {
            harness.run_steps(2);
            if harness.state().results.comparison.rows.is_some() {
                harness.run_steps(2);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the earlier scan was not loaded");
    }

    /// Name and change in MB of each row.
    fn listed(harness: &Harness<'_, State>) -> Vec<(String, i64)> {
        let results = &harness.state().results;
        let (_, rows) = results.comparison.rows.as_ref().unwrap();
        let name = |change: &Change| match &change.item {
            Changed::Here { id, .. } => results.name(*id),
            Changed::Gone { name, .. } => format!("-{name}"),
        };
        let in_mb = |change: &Change| change.difference() / MB as i64;
        rows.changes.iter().map(|change| (name(change), in_mb(change))).collect()
    }

    fn list(items: &[(&str, i64)]) -> Vec<(String, i64)> {
        items.iter().map(|&(name, by)| (name.to_owned(), by)).collect()
    }

    #[test]
    fn what_grew_most_comes_first_and_lights_up_on_the_map() {
        let (_dir, mut harness) = compared(&[(30, before())]);
        wait(&mut harness);
        let expected = [("movies", 210), ("game.iso", 50), ("backup.zip", -20)];
        assert_eq!(listed(&harness), list(&expected));
        harness.get_by_label(&format_difference(240 * MB as i64));
        assert!(harness.query_all_by_label("new").count() > 0);
        for (name, wanted) in [
            ("b.mp4", Look::Found),
            ("game.iso", Look::Found),
            ("a.mp4", Look::Faded),
            ("backup.zip", Look::Faded),
        ] {
            assert_eq!(look(&harness, name), wanted, "{name}");
        }

        double_click(&mut harness, "movies");
        assert_eq!(listed(&harness), list(&[("new", 300), ("-old", -90)]));
        harness.get_by_label("gone");

        click(&mut harness, "Contents");
        assert_eq!(look(&harness, "a.mp4"), Look::Normal);
    }

    #[test]
    fn it_can_be_sorted_by_any_column() {
        let (_dir, mut harness) = compared(&[(30, before())]);
        wait(&mut harness);
        for (title, first, second) in [
            ("Name", ["backup.zip", "game.iso", "movies"], ["movies", "game.iso", "backup.zip"]),
            ("Size", ["movies", "backup.zip", "game.iso"], ["game.iso", "backup.zip", "movies"]),
            ("Change", ["movies", "game.iso", "backup.zip"], ["backup.zip", "game.iso", "movies"]),
        ] {
            click(&mut harness, title);
            assert_eq!(names(&harness), first, "{title}");
            click(&mut harness, title);
            assert_eq!(names(&harness), second, "{title} again");
        }
    }

    #[test]
    fn a_month_ago_is_shown_unless_something_else_is_chosen() {
        let today = tree(&[("movies/a.mp4", 600), ("movies/new/b.mp4", 300), ("backup.zip", 380)]);
        let (_dir, mut harness) = compared(&[(100, before()), (28, before()), (0, today)]);
        wait(&mut harness);
        let since = |harness: &Harness<'_, State>| {
            let list = harness.get_by_role(Role::ComboBox);
            list.accesskit_node().value().unwrap_or_default()
        };
        assert!(since(&harness).starts_with("28 days ago, "), "{}", since(&harness));

        harness.get_by_role(Role::ComboBox).click();
        harness.run_steps(3);
        click(&mut harness, "1 minute ago");
        wait(&mut harness);
        assert_eq!(since(&harness), "1 minute ago");
        assert_eq!(listed(&harness), list(&[("game.iso", 50), ("notes", 5)]));
    }

    #[test]
    fn keys_go_through_what_is_still_there() {
        let (_dir, mut harness) = compared(&[(30, before())]);
        wait(&mut harness);
        double_click(&mut harness, "movies");
        for _ in 0..3 {
            press(&mut harness, Key::ArrowDown);
        }
        assert_eq!(names(&harness), ["new"]);
        let results = &harness.state().results;
        assert_eq!(results.selected.map(|id| results.name(id)).as_deref(), Some("new"));
        press(&mut harness, Key::Enter);
        assert_eq!(listed(&harness), list(&[("b.mp4", 300)]));
    }

    #[test]
    fn the_menu_leads_to_where_the_change_is() {
        let grown = tree(&[("home/me/cache/x", 1), ("home/me/y", 20)]);
        let dir = tempfile::tempdir().unwrap();
        let kept = History::new(dir.path().to_owned()).of(Path::new("stuff"), None);
        let now = history::now();
        kept.save(&Snapshot::new(&grown, now - DAY, true)).unwrap();
        let after = tree(&[("home/me/cache/x", 200), ("home/me/y", 20)]);
        let mut harness = harness(after, Deleting::Off);
        harness.state_mut().results.comparison = Comparison::new(kept, now);
        click(&mut harness, "Changes");
        wait(&mut harness);
        harness.get_by_label_contains("mostly me");
        harness.get_by_label("home").click_button(PointerButton::Secondary);
        harness.run_steps(3);
        click(&mut harness, "Go to “x”");
        let results = &harness.state().results;
        assert_eq!(results.name(results.folder), "cache");
        assert_eq!(results.selected.map(|id| results.name(id)).as_deref(), Some("x"));
    }

    #[test]
    fn a_search_and_the_changes_do_not_get_in_each_others_way() {
        let (_dir, mut harness) = compared(&[(30, before())]);
        wait(&mut harness);
        search(&mut harness, "backup");
        assert_eq!(look(&harness, "backup.zip"), Look::Found);
        assert_eq!(look(&harness, "game.iso"), Look::Faded);
        click(&mut harness, "Changes");
        assert_eq!(look(&harness, "backup.zip"), Look::Faded);
        assert_eq!(look(&harness, "game.iso"), Look::Found);
        click(&mut harness, "Found");
        assert_eq!(look(&harness, "backup.zip"), Look::Found);
    }

    #[test]
    fn scans_that_cannot_be_read_are_passed_over() {
        let (dir, mut harness) = compared(&[(90, before()), (30, before())]);
        let folder = std::fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap().path();
        let mut files: Vec<_> =
            std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().path()).collect();
        files.sort();
        std::fs::write(files.last().unwrap(), "broken").unwrap();
        let kept = harness.state().results.comparison.earlier.clone().unwrap();
        harness.state_mut().results.comparison = Comparison::new(kept, history::now());
        wait(&mut harness);
        assert_eq!(harness.state().results.comparison.times.len(), 1);
        assert_eq!(listed(&harness).len(), 3);
    }

    #[test]
    fn without_earlier_scans_it_says_why_there_is_nothing() {
        let (_dir, harness) = compared(&[]);
        harness.get_by_label_contains("Nothing to compare with yet");
        let mut harness = super::super::tests::harness(before(), Deleting::Off);
        click(&mut harness, "Changes");
        harness.get_by_label_contains("turn on “Remember scans”");
    }
}
