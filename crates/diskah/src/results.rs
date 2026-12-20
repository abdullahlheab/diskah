mod changes;
mod duplicates;

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use diskah_core::treemap::{Content, View};
use diskah_core::{
    Contents, Flags, Found, Kind, KindTotal, Kinds, Metric, NodeId, Progress, ROOT, Scan,
    ScanError, Sort, SortBy, Tree, format_count, format_date, format_size, rescan,
    totals_by_extension,
};
use eframe::egui::{
    self, Align, Color32, Key, Label, Layout, Modifiers, Panel, Response, RichText, ScrollArea,
    Sense, Ui, vec2,
};
use egui_extras::Column;

use crate::app::top_bar;
use crate::clipboard::Held;
use crate::delete::{self, Method, Owner};
use crate::drives;
use crate::files::{self, Files};
use crate::paste;
use crate::picked::{Added, CtrlTap, Keys, Picked, Undone};
use crate::search::{Search, Typed};
use crate::settings::{Deleting, Settings};
use crate::sys::{
    BIN, CTRL, FILE_MANAGER, FULL_RESCAN_KEY, MORE_ACCESS, RESCAN_KEY, admin, hidden, shell,
};
use crate::table::{
    HEADER_HEIGHT, Mark, ROW_HEIGHT, Title, header, name_cell, number, share_cell, swatch, table,
};
use crate::task::Task;
use crate::theme;
use crate::treemap::{Highlight, Lit, Reason, Scene, Treemap};

use changes::{ChangesBy, Comparison};
use duplicates::{Copies, CopiesBy, NO_LONGER_A_COPY, delete_checked};

const LARGEST: usize = 500;
/// More than anyone would scroll through.
const MOST_FOUND: usize = 10_000;

/// Reasons to leave the results screen.
pub enum Exit {
    Home,
    Rescan {
        /// And not only look at what changed, as far as that is known.
        everything: bool,
    },
    /// Start again with administrator rights.
    Administrator,
    OpenSettings,
}

/// Something the user asked for, from a button, key, click or menu.
enum Action {
    Select(NodeId),
    /// Add to the items to delete together.
    Pick(NodeId),
    /// The same for all copies but this one, or but one of each listed file.
    PickExtras(Option<NodeId>),
    TakeOut(NodeId),
    Undo,
    Clear,
    StopPicking,
    DoubleClick(NodeId),
    Enter(NodeId),
    Up,
    Open(NodeId),
    Reveal(NodeId),
    CopyPath(NodeId),
    Copy(Vec<NodeId>),
    Cut(Vec<NodeId>),
    /// Into this folder.
    Paste(NodeId),
    /// Forget what was copied or cut.
    GiveUp,
    AskToDelete(Vec<NodeId>, Method),
    /// What the question was about.
    Delete,
    Tell(String),
    ClearSearch,
    /// Search the whole scan and not only the current folder.
    SearchAll,
    Leave(Exit),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Contents,
    LargestFiles,
    /// What the search found. Only there while something is searched for.
    Found,
    FileTypes,
    /// What has changed since an earlier scan.
    Changes,
    /// Files that are there more than once.
    Duplicates,
}

/// In the order they are in, as many as fit next to each other in a narrow
/// window.
const TABS: [&[(Tab, &str)]; 2] = [
    &[
        (Tab::Contents, "Contents"),
        (Tab::LargestFiles, "Largest files"),
        (Tab::FileTypes, "File types"),
    ],
    &[(Tab::Changes, "Changes"), (Tab::Duplicates, "Duplicates"), (Tab::Found, "Found")],
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum TypesBy {
    Name,
    Files,
    Size,
}

/// A question waiting for an answer before anything is deleted.
struct Question {
    /// Largest first.
    items: Vec<NodeId>,
    /// Shows what was picked, to take things out again. Otherwise it is about
    /// one item.
    list: bool,
    method: Method,
    /// Ticked by hand before a permanent deletion.
    understood: bool,
    /// Where else it would be deleted, if any of it is synced.
    synced: Option<&'static str>,
    /// Says if it would be every copy of something.
    last_copies: Option<String>,
}

struct Running {
    items: Vec<NodeId>,
    method: Method,
    task: Task<Vec<Result<(), String>>>,
}

/// The finished scan: a table on the left and the treemap on the right.
pub struct Results {
    scan: Scan,
    kinds: Kinds,
    /// Counts changes to the tree, to know when cached lists are outdated.
    revision: u32,
    folder: NodeId,
    /// The item that keys apply to. None while several are being picked.
    selected: Option<NodeId>,
    /// Whether `selected` was chosen by the user, and not by moving around.
    chosen: bool,
    picked: Picked,
    ctrl: CtrlTap,
    /// Bring the row of this item into view.
    scroll_to: Option<NodeId>,
    highlight: Option<Highlight>,
    search: Search,
    /// The list, its folder and the item in it, after having looked at that more
    /// closely.
    came_from: Option<(Tab, NodeId, NodeId)>,
    tab: Tab,
    /// How each list of items is sorted.
    sorts: [Sort; 3],
    sort_types: (TypesBy, bool),
    lists: Lists,
    comparison: Comparison,
    copies: Copies,
    treemap: Treemap,
    question: Option<Question>,
    running: Option<Running>,
    /// What folders contain by now, to be taken in.
    changes: Vec<Arc<Contents>>,
    notice: Option<(String, bool)>,
}

/// What is being looked at, to look at the same in another scan.
pub struct Place {
    folder: PathBuf,
    selected: Option<PathBuf>,
    highlight: Option<Highlight>,
    search: Search,
    tab: Tab,
    sorts: [Sort; 3],
    sort_types: (TypesBy, bool),
    /// The earlier scan it is compared with, if that was chosen by the user.
    earlier: Option<u64>,
    sort_changes: (ChangesBy, bool),
    sort_copies: (CopiesBy, bool),
}

#[cfg(test)]
impl Place {
    /// Whether it is the list of largest files in this folder.
    pub fn is_at(&self, folder: &std::path::Path) -> bool {
        // On a Mac, the folder for temporary files is a link.
        let resolved = |path: &std::path::Path| std::fs::canonicalize(path).unwrap();
        resolved(&self.folder) == resolved(folder) && self.tab == Tab::LargestFiles
    }
}

/// Table contents, recomputed only when what they depend on changes.
#[derive(Default)]
struct Lists {
    items: Option<(ItemsKey, Vec<NodeId>)>,
    /// What was seen last in each list, to start at the top if that changes.
    seen: [Option<List>; 3],
    seen_changes: Option<(NodeId, (ChangesBy, bool), u64)>,
    /// How many items the search found, and their space. Not all may be listed.
    found: (usize, u64),
    types: Option<(TypesKey, Vec<KindTotal>)>,
}

type ItemsKey = (Tab, List, u32, Metric);
type TypesKey = (NodeId, (TypesBy, bool), u32, Metric);

/// What a list of items shows.
#[derive(Clone, Copy, PartialEq)]
struct List {
    folder: NodeId,
    sort: Sort,
    /// Which search it is for, if for any.
    search: Option<u32>,
}

impl Results {
    /// Takes a moment for big scans, so not for the UI thread.
    pub fn new(scan: Scan) -> Self {
        Self {
            kinds: Kinds::new(&scan.tree),
            scan,
            revision: 0,
            folder: ROOT,
            selected: None,
            chosen: false,
            picked: Picked::default(),
            ctrl: CtrlTap::default(),
            scroll_to: None,
            highlight: None,
            search: Search::default(),
            came_from: None,
            tab: Tab::Contents,
            sorts: [Sort::LARGEST_FIRST; 3],
            sort_types: (TypesBy::Size, true),
            lists: Lists::default(),
            comparison: Comparison::default(),
            copies: Copies::default(),
            treemap: Treemap::default(),
            question: None,
            running: None,
            changes: Vec::new(),
            notice: None,
        }
    }

    /// Whether [`Self::scan_again`] is any faster than a new scan.
    pub fn can_be_updated(&self) -> bool {
        self.scan.memory.is_some()
    }

    /// Looks only at what changed since the scan.
    pub fn scan_again(&self, progress: &Progress) -> Result<Scan, ScanError> {
        rescan(&self.scan.tree, self.scan.memory.as_ref(), progress)
    }

    pub fn place(&self) -> Place {
        let tree = &self.scan.tree;
        Place {
            folder: tree.path(self.folder),
            selected: self.selected.map(|id| tree.path(id)),
            highlight: self.highlight.clone(),
            search: self.search.without_matches(),
            tab: self.tab,
            sorts: self.sorts,
            sort_types: self.sort_types,
            earlier: self.comparison.chosen,
            sort_changes: self.comparison.sort,
            sort_copies: self.copies.sort,
        }
    }

    /// Shows `place`, or else the closest there still is.
    pub fn go_to(&mut self, place: Place) {
        let tree = &self.scan.tree;
        self.folder = closest_folder(tree, &place.folder);
        self.selected = place.selected.and_then(|path| tree.find(&path)).filter(|&id| id != ROOT);
        self.scroll_to = self.selected;
        self.highlight = place.highlight;
        self.search = place.search;
        (self.tab, self.sorts, self.sort_types) = (place.tab, place.sorts, place.sort_types);
        (self.comparison.chosen, self.comparison.sort) = (place.earlier, place.sort_changes);
        self.copies.sort = place.sort_copies;
    }

    /// Shows what went wrong.
    pub fn complain(&mut self, error: String) {
        self.notice = Some((error, true));
    }

    pub fn files(&self) -> u64 {
        self.scan.tree.node(ROOT).files.into()
    }

    /// Brings the scan up to date with what a folder contains by now, as soon
    /// as it is shown.
    pub fn take_in(&mut self, now: Arc<Contents>) {
        self.changes.push(now);
    }

    pub fn show(&mut self, ui: &mut Ui, settings: &Settings, files: &mut Files) -> Option<Exit> {
        self.finish_deletion();
        self.take_in_changes();
        if let Some(notice) = files.take_notice() {
            self.notice = Some(notice);
        }
        self.refresh_lists(settings.metric);

        let keys = ui.input(|i| self.ctrl.update(i));
        let mut actions = Vec::new();
        if self.running.is_some() {
            self.ctrl.ignore();
        } else if let Some(question) = &self.question {
            self.ctrl.ignore();
            if question.list {
                actions.extend((0..keys.undo).map(|_| Action::Undo));
            }
        } else {
            self.keyboard(ui, settings, files, keys, &mut actions);
        }
        self.navigation(ui, settings, &mut actions);
        self.bottom_bar(ui, settings, files, &mut actions);
        self.table_panel(ui, settings, files, &mut actions);
        self.treemap_panel(ui, settings, &mut actions);
        self.deletion_dialog(ui, settings, &mut actions);

        let mut exit = None;
        for action in actions {
            exit = self.perform(ui.ctx(), settings, files, action).or(exit);
        }
        exit
    }

    fn perform(
        &mut self,
        ctx: &egui::Context,
        settings: &Settings,
        files: &mut Files,
        action: Action,
    ) -> Option<Exit> {
        let tree = &self.scan.tree;
        match action {
            Action::Select(id) => {
                (self.selected, self.chosen) = (Some(id), true);
                self.notice = None;
            }
            Action::Pick(id) => self.pick(id),
            Action::PickExtras(kept) => self.pick_extras(settings, kept),
            Action::TakeOut(id) => {
                let text = format!("Took “{}” out. {CTRL}+Z puts it back.", self.name(id));
                self.notice = Some((text, false));
                self.picked.take_out(id);
                self.picked_changed(settings);
            }
            Action::Undo => {
                if let Some(undone) = self.picked.undo() {
                    self.notice = Some((self.describe_undo(&undone), false));
                    (self.selected, self.chosen) = (None, false);
                    self.picked_changed(settings);
                }
            }
            Action::Clear => {
                self.picked.clear();
                let text = format!("Cleared the selection. {CTRL}+Z brings it back.");
                self.notice = Some((text, false));
            }
            Action::StopPicking => {
                self.picked.turn_off();
                self.notice = None;
            }
            Action::DoubleClick(id) => {
                if self.picked.is_on() {
                    if !tree.node(id).is_dir() {
                        return None;
                    }
                    self.picked.was_double_click(id);
                    self.notice = None;
                }
                return self.perform(ctx, settings, files, Action::Enter(id));
            }
            Action::Enter(id) => {
                let folder = if tree.node(id).is_dir() { id } else { tree.node(id).parent };
                let is_listed = match (self.tab, self.search.matches()) {
                    (Tab::Found, Some(matches)) => matches.is_match(id),
                    (Tab::Duplicates, _) => self.copies.items().contains(&id),
                    _ => false,
                };
                if is_listed {
                    self.came_from = Some((self.tab, self.folder, id));
                }
                (self.selected, self.chosen) = (None, false);
                if is_listed || folder != id {
                    self.tab = Tab::Contents;
                }
                if folder != id {
                    // A file: show it among its neighbours.
                    self.show_item(id);
                }
                self.folder = folder;
            }
            Action::Up => {
                if self.folder != ROOT {
                    let (left, parent) = (self.folder, tree.node(self.folder).parent);
                    self.show_item(left);
                    self.folder = parent;
                }
            }
            Action::Open(id) => self.report(shell::open(&tree.path(id))),
            Action::Reveal(id) => self.report(shell::reveal(&tree.path(id))),
            Action::CopyPath(id) => ctx.copy_text(tree.path(id).display().to_string()),
            Action::Copy(items) => self.put(files, &items, false),
            Action::Cut(items) => self.put(files, &items, true),
            Action::Paste(folder) => {
                self.notice = None;
                match self.not_a_file(folder).filter(|_| folder != ROOT) {
                    Some(reason) => self.complain(reason.to_owned()),
                    None => files.paste(ctx, tree.path(folder)),
                }
            }
            Action::GiveUp => {
                files.give_up();
                self.notice = None;
            }
            Action::AskToDelete(items, method) => {
                self.notice = None;
                let list = items.len() > 1;
                let (understood, synced, last_copies) = (false, None, None);
                let question = Question { items, list, method, understood, synced, last_copies };
                self.ask(settings, question);
            }
            Action::Delete => {
                let Question { items, method, .. } = self.question.take()?;
                let paths: Vec<PathBuf> = items.iter().map(|&id| tree.path(id)).collect();
                let owner = Owner::current();
                let checks = self.copies.checks(tree, &items);
                let task = Task::spawn(ctx, move || delete_checked(&paths, method, owner, &checks));
                self.running = Some(Running { items, method, task });
            }
            Action::Tell(text) => self.notice = Some((text, false)),
            Action::ClearSearch => {
                self.search.clear();
                self.search_changed();
            }
            Action::SearchAll => {
                self.folder = ROOT;
                self.scroll_to = self.selected;
            }
            Action::Leave(exit) => {
                // Only scans of whole drives are still there on return.
                let is_lost = match exit {
                    Exit::Home => drives::at(tree.root_path()).is_none(),
                    Exit::Rescan { .. } | Exit::Administrator => true,
                    Exit::OpenSettings => false,
                };
                if !is_lost || self.picked.items().is_empty() {
                    return Some(exit);
                }
                let text = "This would lose your selection. Clear it first.".to_owned();
                self.notice = Some((text, false));
            }
        }
        None
    }

    fn search_changed(&mut self) {
        self.came_from = self.came_from.filter(|(tab, ..)| *tab != Tab::Found);
        if self.search.is_on() {
            // Nothing that may be out of sight stays selected.
            (self.selected, self.chosen) = (None, false);
            self.tab = Tab::Found;
        } else if self.tab == Tab::Found {
            self.tab = Tab::Contents;
            self.scroll_to = self.selected;
        }
    }

    /// Goes to a list, and back to where it was left to look at something in it.
    fn show_tab(&mut self, tab: Tab) {
        self.tab = tab;
        if let Some((_, folder, item)) = self.came_from.take_if(|(from, ..)| *from == tab) {
            self.folder = folder;
            self.show_item(item);
        }
    }

    /// Points out where the user just came from or wanted to go.
    fn show_item(&mut self, id: NodeId) {
        self.selected = (!self.picked.is_on()).then_some(id);
        self.chosen = false;
        self.scroll_to = Some(id);
    }

    fn name(&self, id: NodeId) -> String {
        self.scan.tree.name(id).to_string_lossy().into_owned()
    }

    /// Copies or cuts all of these, or none if one of them cannot be.
    fn put(&mut self, files: &mut Files, items: &[NodeId], cut: bool) {
        if items.is_empty() {
            return;
        }
        for &id in items {
            if let Some(reason) = self.not_a_file(id) {
                let verb = if cut { "cut" } else { "copied" };
                let text = format!("“{}” cannot be {verb}. {reason}", self.name(id));
                self.notice = Some((text, false));
                return;
            }
            if cut && self.refusal(id).is_some() {
                let text = format!("“{}” cannot be moved, only copied.", self.name(id));
                self.notice = Some((text, false));
                return;
            }
        }
        let paths = items.iter().map(|&id| self.scan.tree.path(id)).collect();
        files.put(Held { paths, cut });
        self.picked.turn_off();
        self.notice = None;
    }

    /// Makes every click add to the selection, starting with what is selected.
    fn start_picking(&mut self) {
        self.notice = None;
        self.picked.turn_on();
        let chosen = self.selected.take().filter(|_| std::mem::take(&mut self.chosen));
        if let Some(id) = chosen.filter(|&id| self.refusal(id).is_none()) {
            self.picked.add(&self.scan.tree, id);
        }
    }

    fn pick(&mut self, id: NodeId) {
        let starting = !self.picked.is_on();
        if starting {
            self.start_picking();
        }
        let name = self.name(id);
        let text = if let Some(reason) = self.refusal(id) {
            format!("“{name}” cannot be selected. {reason}")
        } else {
            match self.picked.add(&self.scan.tree, id) {
                Added::Already if !starting => {
                    format!("“{name}” is already selected. {CTRL}+click takes it out.")
                }
                Added::Within(folder) => {
                    format!("“{name}” is already included in “{}”.", self.name(folder))
                }
                Added::Yes | Added::Already => {
                    self.notice = None;
                    return;
                }
            }
        };
        self.notice = Some((text, false));
    }

    fn describe_undo(&self, undone: &Undone) -> String {
        match undone {
            Undone::TookOut(items) => match items[..] {
                [id] => format!("Took “{}” out.", self.name(id)),
                _ => format!("Took {} out.", count_items(items.len())),
            },
            Undone::PutBack(items) => match items[..] {
                [id] => format!("“{}” is selected again.", self.name(id)),
                _ => format!("{} are selected again.", count_items(items.len())),
            },
        }
    }

    /// Keeps an open question about the picked items up to date.
    fn picked_changed(&mut self, settings: &Settings) {
        let Some(mut question) = self.question.take() else { return };
        // Agreeing to less is included in having agreed to more.
        question.understood &= self.picked.items().len() <= question.items.len();
        question.items = self.picked.items().to_vec();
        self.ask(settings, question);
    }

    fn ask(&mut self, settings: &Settings, mut question: Question) {
        if question.items.is_empty() {
            return;
        }
        let tree = &self.scan.tree;
        question.items.sort_by_key(|&id| Reverse(tree.node(id).weight(settings.metric)));
        question.synced = question.items.iter().find_map(|&id| delete::synced_with(&tree.path(id)));
        question.last_copies = self.copies.warning(tree, &question.items);
        self.question = Some(question);
    }

    fn report(&mut self, result: std::io::Result<()>) {
        if let Err(error) = result {
            self.complain(error.to_string());
        }
    }

    fn finish_deletion(&mut self) {
        let Some(running) = &self.running else { return };
        let Some(results) = running.task.poll() else { return };
        let Some(Running { items, method, .. }) = self.running.take() else { return };

        let (mut gone, mut freed, mut failed) = (Vec::new(), 0, Vec::new());
        for (id, result) in items.into_iter().zip(results) {
            let tree = &mut self.scan.tree;
            match result {
                // What was there had been replaced.
                Ok(()) if !tree.exists(id) => {}
                Ok(()) => {
                    if tree.ancestors(self.folder).any(|folder| folder == id) {
                        self.folder = tree.node(id).parent;
                    }
                    freed += tree.node(id).allocated;
                    tree.remove(id);
                    gone.push(id);
                }
                Err(error) => failed.push((id, error)),
            }
        }
        let text = self.describe_deletion(method, &gone, freed, &failed);
        self.notice = Some((text, !failed.is_empty()));
        let mut changed = !gone.is_empty();
        for (id, _) in failed.iter().filter(|(_, error)| error == NO_LONGER_A_COPY) {
            self.copies.forget(*id);
            changed = true;
        }
        if changed {
            (self.selected, self.chosen) = (None, false);
            self.keep_remaining();
        }
    }

    /// Not while something is being deleted, which would no longer be found.
    fn take_in_changes(&mut self) {
        if self.running.is_some() || self.changes.is_empty() {
            return;
        }
        let folder = self.scan.tree.path(self.folder);
        let mut changed = false;
        for now in std::mem::take(&mut self.changes) {
            if let Some(folder) = self.scan.update(&now) {
                self.kinds.update(&self.scan.tree, folder);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        let tree = &self.scan.tree;
        if !tree.exists(self.folder) {
            // There may be another one of that name by now.
            self.folder = closest_folder(tree, &folder);
        }
        if self.selected.is_some_and(|id| !tree.exists(id)) {
            (self.selected, self.chosen) = (None, false);
        }
        if let Some(mut question) = self.question.take() {
            question.items.retain(|&id| tree.exists(id));
            self.question = Some(question).filter(|question| !question.items.is_empty());
        }
        self.keep_remaining();
    }

    /// After something in the tree has changed.
    fn keep_remaining(&mut self) {
        self.revision += 1;
        self.picked.keep_remaining(&self.scan.tree);
        let exists = |id| self.scan.tree.exists(id);
        self.came_from = self.came_from.filter(|&(_, folder, id)| exists(folder) && exists(id));
        self.scroll_to = self.scroll_to.filter(|&id| exists(id));
    }

    fn describe_deletion(
        &self,
        method: Method,
        gone: &[NodeId],
        freed: u64,
        failed: &[(NodeId, String)],
    ) -> String {
        let size = format_size(freed);
        let Some((id, error)) = failed.first() else {
            let what = match gone {
                [id] => format!("“{}”", self.name(*id)),
                _ => count_items(gone.len()),
            };
            return match method {
                Method::RecycleBin => {
                    format!("Moved {what} to the {BIN}. Empty it to free {size}.")
                }
                Method::Permanent => format!("Deleted {what} ({size})."),
            };
        };
        let mut text = String::new();
        if !gone.is_empty() {
            let all = count_items(gone.len() + failed.len());
            let part = format!("{} of {all}", format_count(gone.len() as u64));
            text = match method {
                Method::RecycleBin => format!("Moved {part} to the {BIN}. "),
                Method::Permanent => format!("Deleted {part}. "),
            };
        }
        let others = match failed.len() - 1 {
            0 => String::new(),
            more => format!(" and {} more", format_count(more as u64)),
        };
        text += &format!("Could not delete “{}”{others}: {error}", self.name(*id));
        let any_folder = failed.iter().any(|&(id, _)| self.scan.tree.node(id).is_dir());
        if method == Method::Permanent && any_folder {
            text += " Some of it may be gone already. Rescan to see what is left.";
        }
        text
    }

    fn refresh_lists(&mut self, metric: Metric) {
        let tree = &self.scan.tree;
        self.search.refresh(tree, self.revision);
        if self.tab == Tab::Changes {
            self.comparison.refresh(tree, self.folder, self.revision, metric);
            return;
        }
        if self.tab == Tab::Duplicates {
            self.copies.refresh(tree, self.folder, self.revision, metric);
            return;
        }
        if self.tab == Tab::FileTypes {
            let key = (self.folder, self.sort_types, self.revision, metric);
            if self.lists.types.as_ref().is_none_or(|(old, _)| *old != key) {
                let mut types = totals_by_extension(tree, self.folder, metric);
                let (by, descending) = self.sort_types;
                types.sort_by(|a, b| {
                    let order = match by {
                        TypesBy::Name => a.extension.cmp(&b.extension),
                        TypesBy::Files => a.files.cmp(&b.files),
                        TypesBy::Size => a.weight.cmp(&b.weight),
                    };
                    if descending { order.reverse() } else { order }
                });
                self.lists.types = Some((key, types));
            }
            return;
        }
        let list = self.list();
        let key = (self.tab, list, self.revision, metric);
        if self.lists.items.as_ref().is_some_and(|(old, _)| *old == key) {
            return;
        }
        let items = match (self.tab, self.search.matches()) {
            (Tab::LargestFiles, _) => tree.largest_files(self.folder, metric, LARGEST),
            (Tab::Found, Some(matches)) => {
                let Found { items, weight } = matches.below(tree, self.folder, metric);
                self.lists.found = (items.len(), weight);
                items
            }
            _ => tree.children(self.folder).collect(),
        };
        let limit = if self.tab == Tab::Found { MOST_FOUND } else { items.len() };
        self.lists.items = Some((key, list.sort.first(tree, metric, &items, limit)));
    }

    /// The list of items that is open, or a meaningless one if none is.
    fn list(&self) -> List {
        List {
            folder: self.folder,
            sort: self.sorts.get(self.tab as usize).copied().unwrap_or(Sort::LARGEST_FIRST),
            search: (self.tab == Tab::Found).then(|| self.search.revision()),
        }
    }

    /// What the arrow keys go through.
    fn items(&self) -> &[NodeId] {
        match self.tab {
            Tab::Contents | Tab::LargestFiles | Tab::Found => {
                self.lists.items.as_ref().map_or(&[], |(_, items)| items)
            }
            Tab::FileTypes => &[],
            Tab::Changes => self.comparison.items(),
            Tab::Duplicates => self.copies.items(),
        }
    }

    /// The folders that some of what is picked is in.
    fn partly_picked(&self) -> HashSet<NodeId> {
        let tree = &self.scan.tree;
        self.picked.items().iter().flat_map(|&id| tree.ancestors(id).skip(1)).collect()
    }

    fn mark(&self, id: NodeId, partly: &HashSet<NodeId>) -> Option<Mark> {
        if self.picked.contains(id) {
            Some(Mark::Picked)
        } else if partly.contains(&id) {
            Some(Mark::Partly)
        } else {
            self.picked.around(&self.scan.tree, id).map(|_| Mark::Included)
        }
    }

    /// The row of an item, or of the folder it is somewhere in.
    fn row_of(&self, id: NodeId) -> Option<NodeId> {
        let tree = &self.scan.tree;
        match self.tab {
            Tab::LargestFiles | Tab::Duplicates => Some(id),
            Tab::Found => {
                let matches = self.search.matches()?;
                tree.ancestors(id).find(|&id| matches.is_match(id))
            }
            _ => tree.ancestors(id).find(|&id| id != ROOT && tree.node(id).parent == self.folder),
        }
    }

    /// Where the selected item, or the folder it is in, is in the list.
    fn selected_row(&self) -> Option<usize> {
        let row = self.row_of(self.selected?)?;
        self.items().iter().position(|&id| id == row)
    }

    fn keyboard(
        &mut self,
        ui: &Ui,
        settings: &Settings,
        files: &Files,
        keys: Keys,
        actions: &mut Vec<Action>,
    ) {
        // Leave keys alone while a menu or the settings are open.
        if egui::Popup::is_any_open(ui.ctx())
            || ui.memory(|memory| memory.top_modal_layer()).is_some()
        {
            self.ctrl.ignore();
            return;
        }
        if keys.tapped && !self.picked.is_on() {
            self.start_picking();
        }

        let pressed = |modifiers, key| ui.ctx().input_mut(|i| i.consume_key(modifiers, key));
        // Without Shift, it would not matter whether that is held down.
        let everything = pressed(Modifiers::SHIFT, Key::F5);
        if everything || pressed(Modifiers::NONE, Key::F5) || pressed(Modifiers::COMMAND, Key::R) {
            actions.push(Action::Leave(Exit::Rescan { everything }));
        }
        if pressed(Modifiers::COMMAND, Key::F) {
            self.search.start_typing(ui.ctx());
        }
        if self.search.is_typing(ui.ctx()) {
            // All other keys are for the text.
            if pressed(Modifiers::NONE, Key::Escape) {
                self.search.stop_typing(ui.ctx());
                actions.push(Action::ClearSearch);
            }
            return;
        }
        actions.extend((0..keys.undo).map(|_| Action::Undo));
        if pressed(Modifiers::NONE, Key::Backspace) || pressed(Modifiers::ALT, Key::ArrowLeft) {
            actions.push(Action::Up);
        }
        // Without Shift, it would not matter whether that is held down.
        if let Some(id) = self.selected
            && pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::C)
        {
            actions.push(Action::CopyPath(id));
        }
        let items = || match self.selected {
            Some(id) => vec![id],
            None => self.picked.items().to_vec(),
        };
        // The second ones are from before there was Ctrl+C, and still in use.
        if pressed(Modifiers::COMMAND, Key::C) || pressed(Modifiers::COMMAND, Key::Insert) {
            actions.push(Action::Copy(items()));
        }
        if pressed(Modifiers::COMMAND, Key::X) {
            actions.push(Action::Cut(items()));
        }
        if pressed(Modifiers::COMMAND, Key::V) || pressed(Modifiers::SHIFT, Key::Insert) {
            actions.push(Action::Paste(self.folder));
        }
        // The second ones are for keyboards without a Delete key, like on a Mac.
        let permanent = pressed(Modifiers::SHIFT, Key::Delete)
            || pressed(Modifiers::COMMAND | Modifiers::ALT, Key::Backspace);
        if permanent
            || pressed(Modifiers::NONE, Key::Delete)
            || pressed(Modifiers::COMMAND, Key::Backspace)
        {
            let method = if permanent { Method::Permanent } else { Method::RecycleBin };
            let items = match self.selected {
                Some(id) if self.refusal(id).is_none() => vec![id],
                Some(_) => Vec::new(),
                None => self.picked.items().to_vec(),
            };
            if methods(settings).contains(&method) && !items.is_empty() {
                actions.push(Action::AskToDelete(items, method));
            }
        }
        for (key, factor) in [(Key::Plus, 2.0), (Key::Equals, 2.0), (Key::Minus, 0.5)] {
            if pressed(Modifiers::NONE, key) {
                self.treemap.zoom_by(factor);
            }
        }
        if pressed(Modifiers::NONE, Key::Num0) {
            self.treemap.show_all();
        }
        if self.picked.is_on() {
            if pressed(Modifiers::NONE, Key::Escape) {
                actions.push(match self.picked.items().is_empty() {
                    true => Action::StopPicking,
                    false => Action::Tell("Still selected. Clear takes everything out.".to_owned()),
                });
            }
            return;
        }
        if self.search.is_on() && pressed(Modifiers::NONE, Key::Escape) {
            actions.push(Action::ClearSearch);
        }
        if files.waiting().is_some() && pressed(Modifiers::NONE, Key::Escape) {
            actions.push(Action::GiveUp);
        }
        if let Some(id) = self.selected
            && pressed(Modifiers::NONE, Key::Enter)
        {
            actions.push(Action::Enter(id));
        }
        let step = i32::from(pressed(Modifiers::NONE, Key::ArrowDown))
            - i32::from(pressed(Modifiers::NONE, Key::ArrowUp));
        if step != 0 && !self.items().is_empty() {
            let last = self.items().len() - 1;
            let next = match self.selected_row() {
                Some(row) if step > 0 => (row + 1).min(last),
                Some(row) => row.saturating_sub(1),
                None => 0,
            };
            let next = self.items()[next];
            actions.push(Action::Select(next));
            self.scroll_to = Some(next);
        }
    }

    /// What a click on a table row or a tile of the map does.
    fn click(&self, response: &Response, id: NodeId, actions: &mut Vec<Action>) {
        let picking = self.picked.is_on();
        if response.clicked() && self.ctrl.clicked_with_ctrl() {
            // Every click counts, however fast they follow each other.
            actions.push(match self.picked.contains(id) {
                true => Action::TakeOut(id),
                false => Action::Pick(id),
            });
        } else if response.double_clicked() {
            actions.push(Action::DoubleClick(id));
        } else if response.clicked() && picking {
            // A third click in a row hits whatever the double-click led to.
            if !response.triple_clicked() {
                actions.push(Action::Pick(id));
            }
        } else if response.clicked() || response.secondary_clicked() && !picking {
            actions.push(Action::Select(id));
        }
    }

    fn navigation(&self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        const SHOWN: usize = 5;
        let tree = &self.scan.tree;
        let mut trail: Vec<NodeId> = tree.ancestors(self.folder).collect();
        trail.reverse();
        let mut left = Vec::new();
        let mut right = Vec::new();
        top_bar(
            ui,
            |ui| {
                if ui.button("Drives").clicked() {
                    left.push(Action::Leave(Exit::Home));
                }
                let up = ui.add_enabled(self.folder != ROOT, egui::Button::new("Up"));
                if up.on_hover_text("Backspace").clicked() {
                    left.push(Action::Up);
                }
                ui.add_space(4.0);
                let skipped = trail.len().saturating_sub(SHOWN);
                for (i, &id) in trail.iter().enumerate() {
                    if i > 0 && i <= skipped {
                        if i == 1 {
                            ui.weak("› …");
                        }
                        continue;
                    }
                    if i > 0 {
                        ui.weak("›");
                    }
                    let name = RichText::new(tree.name(id).to_string_lossy());
                    if id == self.folder {
                        ui.add(Label::new(name.strong()).truncate());
                    } else if ui.add(egui::Button::new(name).frame(false)).clicked() {
                        left.push(Action::Enter(id));
                    }
                }
            },
            |ui| {
                if ui.button("Settings").clicked() {
                    right.push(Action::Leave(Exit::OpenSettings));
                }
                let mut hint = RESCAN_KEY.to_owned();
                if let Some(key) = FULL_RESCAN_KEY.filter(|_| self.can_be_updated()) {
                    hint += &format!(". Looks only at what changed. {key} reads everything again.");
                }
                if ui.button("Rescan").on_hover_text(hint).clicked() {
                    right.push(Action::Leave(Exit::Rescan { everything: false }));
                }
                let total = tree.node(self.folder).weight(settings.metric);
                ui.strong(format_size(total));
            },
        );
        actions.extend(left.into_iter().chain(right));
    }

    fn bottom_bar(
        &self,
        ui: &mut Ui,
        settings: &Settings,
        files: &Files,
        actions: &mut Vec<Action>,
    ) {
        let palette = theme::palette(ui);
        let picking = self.picked.is_on();
        let waiting = files.waiting();
        let fill = match picking || waiting.is_some() {
            true => palette.surface.lerp_to_gamma(palette.accent, 0.16),
            false => palette.surface,
        };
        let frame = egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(12, 6));
        Panel::bottom("status").frame(frame).show(ui, |ui| {
            // Always room for buttons, so that nothing moves under the mouse
            // when they appear.
            let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(size);
                match waiting {
                    _ if picking => self.picked_bar(ui, settings, actions),
                    Some(held) => self.waiting_bar(ui, held, actions),
                    None if files.is_busy() => files.show_progress(ui),
                    None => self.status(ui, actions),
                }
            });
        });
    }

    /// From right to left.
    fn status(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let palette = theme::palette(ui);
        let root = self.scan.tree.node(ROOT);
        let summary = format!(
            "{} files, scanned in {:.1} s",
            format_count(root.files.into()),
            self.scan.elapsed.as_secs_f32()
        );
        ui.label(RichText::new(summary).small().color(palette.ink_soft));
        self.unreadable_folders(ui, actions);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if let Some((text, is_error)) = &self.notice {
                let color = if *is_error { palette.danger } else { palette.ink };
                ui.add(Label::new(RichText::new(text).color(color)).truncate());
            } else if let Some(id) = self.selected {
                let tree = &self.scan.tree;
                let text = match tree.node(id).is_hidden() {
                    true => hidden::explain(tree, id).to_owned(),
                    false => tree.path(id).display().to_string(),
                };
                ui.add(Label::new(RichText::new(text).color(palette.ink_soft)).truncate());
            }
        });
    }

    /// What was copied or cut, and where it would go. From right to left.
    fn waiting_bar(&self, ui: &mut Ui, held: &Held, actions: &mut Vec<Action>) {
        let palette = theme::palette(ui);
        let label = RichText::new(self.paste_label(self.folder));
        let button = egui::Button::new(label.color(theme::ink_on(palette.accent)));
        if ui.add(button.fill(palette.accent)).on_hover_text(format!("{CTRL}+V")).clicked() {
            actions.push(Action::Paste(self.folder));
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let purpose = if held.cut { "move" } else { "copy" };
            let what = match &held.paths[..] {
                [path] => shorten(&paste::name(path)),
                paths => files::describe(paths),
            };
            ui.strong(format!("{what} to {purpose}"));
            if ui.button("Cancel").on_hover_text("Esc").clicked() {
                actions.push(Action::GiveUp);
            }
            let (text, color) = match &self.notice {
                Some((text, true)) => (text.as_str(), palette.danger),
                Some((text, false)) => (text.as_str(), palette.ink),
                None => ("Open the folder to put it into.", palette.ink_soft),
            };
            ui.add(Label::new(RichText::new(text).color(color)).truncate());
        });
    }

    fn paste_label(&self, folder: NodeId) -> String {
        format!("Paste into “{}”", shorten(&paste::name(&self.scan.tree.path(folder))))
    }

    /// The count, and what to do with all of it. From right to left.
    fn picked_bar(&self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        let palette = theme::palette(ui);
        let items = self.picked.items();
        for &method in methods(settings) {
            let label = RichText::new(delete_label(method, items.len()));
            let button = match method {
                Method::RecycleBin => {
                    let label = label.color(theme::ink_on(palette.accent));
                    egui::Button::new(label).fill(palette.accent)
                }
                Method::Permanent => egui::Button::new(label),
            };
            let button = ui.add_enabled(!items.is_empty(), button);
            if button.on_disabled_hover_text(NOTHING_SELECTED).clicked() {
                actions.push(Action::AskToDelete(items.to_vec(), method));
            }
        }
        for (label, key, action) in
            [("Cut", "X", Action::Cut as fn(_) -> _), ("Copy", "C", Action::Copy)]
        {
            let button = ui.add_enabled(!items.is_empty(), egui::Button::new(label));
            let button = button.on_hover_text(format!("{CTRL}+{key}"));
            if button.on_disabled_hover_text(NOTHING_SELECTED).clicked() {
                actions.push(action(items.to_vec()));
            }
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let mut count = format!("{} selected", format_count(items.len() as u64));
            if !items.is_empty() {
                count += &format!(", {}", format_size(self.weight(settings, items)));
            }
            ui.strong(count);
            if items.is_empty() {
                if ui.button("Done").on_hover_text("Esc").clicked() {
                    actions.push(Action::StopPicking);
                }
            } else if ui.button("Clear").clicked() {
                actions.push(Action::Clear);
            }
            let help = match items {
                [] => "Click everything you want to select.".to_owned(),
                _ => format!("Click adds, {CTRL}+click takes out, {CTRL}+Z undoes."),
            };
            let (text, color) = match &self.notice {
                Some((text, true)) => (text.as_str(), palette.danger),
                Some((text, false)) => (text.as_str(), palette.ink),
                None => (help.as_str(), palette.ink_soft),
            };
            ui.add(Label::new(RichText::new(text).color(color)).truncate());
        });
    }

    fn weight(&self, settings: &Settings, items: &[NodeId]) -> u64 {
        items.iter().map(|&id| self.scan.tree.node(id).weight(settings.metric)).sum()
    }

    /// Says what the scan could not see, so totals are not mistaken for all.
    fn unreadable_folders(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let unreadable = self.scan.unreadable.len();
        if unreadable == 0 {
            return;
        }
        let folders = match unreadable {
            1 => "1 folder could not be read".to_owned(),
            n => format!("{} folders could not be read", format_count(n as u64)),
        };
        let folders = RichText::new(folders).small();
        let label = if admin::can_restart() {
            let label = ui.link(folders);
            egui::Popup::menu(&label).show(|ui| {
                if ui.button("Restart as administrator").clicked() {
                    actions.push(Action::Leave(Exit::Administrator));
                }
            });
            label
        } else {
            ui.add(Label::new(folders).sense(Sense::hover()))
        };
        label.on_hover_ui(|ui| {
            ui.set_max_width(380.0);
            let tree = &self.scan.tree;
            let hidden = tree.children(ROOT).find(|&id| tree.node(id).is_hidden());
            ui.label(match hidden {
                Some(id) => {
                    let name = tree.name(id).to_string_lossy();
                    format!("What is in them counts towards “{name}”.")
                }
                None => "What is in them is missing from the totals.".to_owned(),
            });
            ui.label(MORE_ACCESS);
            ui.add_space(4.0);
            for &id in self.scan.unreadable.iter().take(8) {
                let path = self.scan.tree.path(id).display().to_string();
                ui.label(RichText::new(path).small().weak());
            }
            if unreadable > 8 {
                ui.label(RichText::new("…").small().weak());
            }
        });
    }

    fn table_panel(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        files: &Files,
        actions: &mut Vec<Action>,
    ) {
        let frame = egui::Frame::new()
            .fill(theme::palette(ui).surface)
            .inner_margin(egui::Margin { left: 12, right: 8, top: 4, bottom: 0 });
        // Room for all columns, unless that leaves too little for the map.
        let width = (ui.available_width() * 0.4).clamp(340.0, 480.0);
        Panel::left("table").frame(frame).default_size(width).min_size(320.0).show(ui, |ui| {
            self.search_box(ui, settings, actions);
            ui.add_space(2.0);
            self.tabs(ui);
            ui.add_space(2.0);
            self.refresh_lists(settings.metric);
            match self.tab {
                Tab::Contents => {
                    self.empty_space(ui, actions);
                    self.items_table(ui, settings, files, actions);
                }
                Tab::LargestFiles => self.items_table(ui, settings, files, actions),
                Tab::Found => {
                    self.found_summary(ui, actions);
                    self.items_table(ui, settings, files, actions);
                }
                Tab::FileTypes => self.types_table(ui),
                Tab::Changes => self.changes_table(ui, settings, actions),
                Tab::Duplicates => self.duplicates_table(ui, settings, actions),
            }
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        const GAP: f32 = 4.0;
        // Always with room for all of them, so that nothing moves when there is
        // something to be found.
        let font = egui::TextStyle::Button.resolve(ui.style());
        let width = |text: &str| {
            let text = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::BLACK);
            text.size().x + 2.0 * ui.spacing().button_padding.x + GAP
        };
        let all: f32 = TABS.iter().copied().flatten().map(|(_, label)| width(label)).sum();
        let in_one_row = TABS.concat();
        let rows = match all - GAP <= ui.available_width() {
            true => &[&in_one_row[..]][..],
            false => &TABS,
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, 2.0);
            for &row in rows {
                ui.horizontal(|ui| {
                    for &(tab, label) in row {
                        if (tab != Tab::Found || self.search.is_on())
                            && ui.selectable_label(self.tab == tab, label).clicked()
                        {
                            self.show_tab(tab);
                        }
                    }
                });
            }
        });
    }

    fn search_box(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        let was_on = self.search.is_on();
        let Typed { changed, done } = self.search.show(ui);
        if changed {
            if !was_on {
                // It would hide some of what is found.
                self.highlight = None;
            }
            self.search_changed();
        }
        if !done {
            return;
        }
        if self.search.is_on() {
            self.show_tab(Tab::Found);
        }
        self.refresh_lists(settings.metric);
        let Some(&first) = self.items().first() else { return };
        self.search.stop_typing(ui.ctx());
        if !self.picked.is_on() && self.selected_row().is_none() {
            actions.push(Action::Select(first));
            self.scroll_to = Some(first);
        }
    }

    /// How much was found, and how to find more.
    fn found_summary(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let (tree, (count, weight)) = (&self.scan.tree, self.lists.found);
        let root = tree.root_path();
        let root = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy();
        let search_all = format!("Search all of {root}");
        let folder = (self.folder != ROOT).then(|| format!(" in “{}”", self.name(self.folder)));
        if count == 0 {
            let text = format!(
                "Nothing{} is called “{}”.",
                folder.as_deref().unwrap_or_default(),
                self.search.text()
            );
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.weak(text);
                if self.search.matches().is_some_and(|matches| matches.any_in(ROOT)) {
                    ui.add_space(4.0);
                    if ui.button(search_all).clicked() {
                        actions.push(Action::SearchAll);
                    }
                }
            });
            return;
        }
        let mut text = format!("{} found, {}", format_count(count as u64), format_size(weight));
        if count > MOST_FOUND {
            text += &format!(". The first {} are listed", format_count(MOST_FOUND as u64));
        }
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            if let Some(folder) = folder {
                text += &folder;
                if ui.button(search_all).clicked() {
                    actions.push(Action::SearchAll);
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(text).truncate());
            });
        });
    }

    /// Wherever there is no item in the list, the menu is about the folder.
    fn empty_space(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        if self.scan.tree.node(self.folder).is_hidden() {
            return;
        }
        let id = ui.scope_id().with("empty space");
        let space = ui.interact(ui.available_rect_before_wrap(), id, Sense::click());
        space.context_menu(|ui| {
            for (label, action) in [
                (self.paste_label(self.folder), Action::Paste(self.folder)),
                (format!("Show in {FILE_MANAGER}"), Action::Reveal(self.folder)),
                ("Copy path".to_owned(), Action::CopyPath(self.folder)),
            ] {
                if ui.button(label).clicked() {
                    actions.push(action);
                    ui.close();
                }
            }
        });
    }

    fn items_table(
        &mut self,
        ui: &mut Ui,
        settings: &Settings,
        files: &Files,
        actions: &mut Vec<Action>,
    ) {
        let tree = &self.scan.tree;
        let items = self.lists.items.as_ref().map_or(&[][..], |(_, items)| items);
        if items.is_empty() {
            if self.tab != Tab::Found {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| ui.weak("Nothing here."));
            }
            return;
        }
        let (tab, list) = (self.tab, self.list());
        let total = tree.node(self.folder).weight(settings.metric);
        let selected = self.selected.and_then(|id| self.row_of(id));
        let scroll_to = self.scroll_to.take().and_then(|id| self.row_of(id));
        let scroll_to = scroll_to.and_then(|row| items.iter().position(|&id| id == row));
        let partly = self.partly_picked();
        let searched = (tab == Tab::Found).then(|| tree.path(self.folder));
        let show_share = tab != Tab::Found && ui.available_width() >= 390.0;

        let mut titles = vec![
            Title { text: "Name", by: SortBy::Name, hint: "Sort by name", align: Align::Min },
            Title { text: "Size", by: SortBy::Size, hint: "Sort by size", align: Align::Max },
            Title {
                text: "Changed",
                by: SortBy::Date,
                hint: "Sort by last change. For a folder, that is the latest change of anything in \
                       it.",
                align: Align::Max,
            },
        ];
        let mut table = table(ui, tab as usize)
            .column(Column::remainder().at_least(100.0).clip(true))
            .column(Column::exact(72.0));
        if show_share {
            let hint = "Sort by size";
            titles.insert(2, Title { text: "Share", by: SortBy::Size, hint, align: Align::Min });
            table = table.column(Column::exact(84.0));
        }
        table = table.column(Column::exact(74.0));
        if self.lists.seen[tab as usize].replace(list) != Some(list) {
            table = table.vertical_scroll_offset(0.0);
        }
        if let Some(row) = scroll_to {
            table = table.scroll_to_row(row, None);
        }
        let Sort { by, descending } = list.sort;
        let mut sort_by = None;
        let table = table.header(HEADER_HEIGHT, |row| {
            sort_by = header(row, &titles, (by, descending));
        });
        table.body(|body| {
            body.rows(ROW_HEIGHT, items.len(), |mut row| {
                let id = items[row.index()];
                let node = tree.node(id);
                let weight = node.weight(settings.metric);
                let mark = self.mark(id, &partly);
                row.set_selected(selected == Some(id) || mark == Some(Mark::Picked));
                row.col(|ui| {
                    if files.any_cut() && files.is_cut(&tree.path(id)) {
                        ui.multiply_opacity(0.45);
                    }
                    name_cell(ui, tree, id, mark, None);
                    if let Some(searched) = &searched
                        && let Some(folder) = tree.path(id).parent()
                        && let Ok(folder) = folder.strip_prefix(searched)
                        && ui.available_width() > 40.0
                    {
                        let folder = RichText::new(folder.display().to_string()).small().weak();
                        ui.add(Label::new(folder).truncate());
                    }
                });
                row.col(|ui| number(ui, format_size(weight)));
                if show_share {
                    row.col(|ui| share_cell(ui, weight, total));
                }
                row.col(|ui| {
                    if node.modified > 0 {
                        number(ui, RichText::new(format_date(node.modified)).small().weak());
                    }
                });

                let response = row.response();
                self.click(&response, id, actions);
                response.context_menu(|ui| self.menu(ui, settings, id, true, actions));
                if node.is_hidden() {
                    response.on_hover_text(hidden::explain(tree, id));
                } else if tab != Tab::Contents {
                    response.on_hover_text(tree.path(id).display().to_string());
                }
            });
        });
        if let Some(wanted) = sort_by {
            let (by, descending) = next_sort((by, descending), wanted, wanted != SortBy::Name);
            self.sorts[tab as usize] = Sort { by, descending };
        }
    }

    fn types_table(&mut self, ui: &mut Ui) {
        let types = self.lists.types.as_ref().map_or(&[][..], |(_, types)| types);
        let total = types.iter().map(|t| t.weight).sum();
        let highlight = &mut self.highlight;
        let title = |text, by, hint, align| Title { text, by, hint, align };
        let titles = [
            title("Type", TypesBy::Name, "Sort by type", Align::Min),
            title("Files", TypesBy::Files, "Sort by number of files", Align::Max),
            title("Size", TypesBy::Size, "Sort by size", Align::Max),
            title("Share", TypesBy::Size, "Sort by size", Align::Min),
        ];
        let mut sort_by = None;
        table(ui, self.tab as usize)
            .column(Column::remainder().at_least(80.0).clip(true))
            .column(Column::exact(64.0))
            .column(Column::exact(72.0))
            .column(Column::exact(84.0))
            .header(HEADER_HEIGHT, |row| sort_by = header(row, &titles, self.sort_types))
            .body(|body| {
                body.rows(ROW_HEIGHT, types.len(), |mut row| {
                    let entry = &types[row.index()];
                    let this = Highlight::Extension(entry.extension.clone());
                    let active = highlight.as_ref() == Some(&this);
                    row.set_selected(active);
                    row.col(|ui| {
                        swatch(ui, entry.kind);
                        match entry.extension.as_str() {
                            "" => ui.weak("no extension"),
                            name => ui.label(format!(".{name}")),
                        };
                    });
                    row.col(|ui| number(ui, format_count(entry.files.into())));
                    row.col(|ui| number(ui, format_size(entry.weight)));
                    row.col(|ui| share_cell(ui, entry.weight, total));
                    if row.response().clicked() {
                        *highlight = (!active).then_some(this);
                    }
                });
            });
        if let Some(wanted) = sort_by {
            self.sort_types = next_sort(self.sort_types, wanted, wanted != TypesBy::Name);
        }
    }

    fn treemap_panel(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        let palette = theme::palette(ui);
        let frame = egui::Frame::new().fill(palette.surface).inner_margin(egui::Margin {
            left: 4,
            right: 12,
            top: 4,
            bottom: 0,
        });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.zoom_buttons(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.legend(ui));
                });
            });
            ui.add_space(2.0);
            if self.scan.tree.node(self.folder).weight(settings.metric) == 0 {
                ui.centered_and_justified(|ui| ui.weak("Nothing here takes up space."));
                return;
            }
            let found = || Some((self.search.matches()?, Reason::Searched, self.search.revision()));
            let lit = match self.tab {
                Tab::Changes => {
                    self.comparison.grown().map(|(items, count)| (items, Reason::Grown, count))
                }
                Tab::Duplicates => {
                    self.copies.lit().map(|(items, count)| (items, Reason::Duplicate, count))
                }
                _ => found(),
            };
            let scene = Scene {
                tree: &self.scan.tree,
                kinds: &self.kinds,
                revision: self.revision,
                folder: self.folder,
                metric: settings.metric,
                selected: self.selected,
                picked: self.picked.items(),
                inside_picked: self.picked.contains(self.folder)
                    || self.picked.around(&self.scan.tree, self.folder).is_some(),
                highlight: self.highlight.as_ref(),
                lit: lit.map(|(items, reason, count)| Lit { items, key: (reason, count) }),
            };
            let (response, target) = self.treemap.show(ui, &scene);
            let Some(tile) = target else { return };
            let (id, before) = (tile.node, actions.len());
            let is_item = tile.content == Content::Item;
            self.click(&response, id, actions);
            let on_frame = response
                .interact_pointer_pos()
                .is_some_and(|pos| self.treemap.on_frame(&tile, pos, response.rect));
            let unclear = match actions.get(before) {
                Some(Action::Pick(_)) if !is_item => Some(
                    "Zoom in with the mouse wheel to select small items one by one.".to_owned(),
                ),
                Some(Action::Pick(_)) if on_frame => {
                    Some("To select a whole folder, click its name.".to_owned())
                }
                Some(Action::TakeOut(_)) if !is_item || on_frame => {
                    Some(format!("To take out a whole folder, {CTRL}+click its name."))
                }
                _ => None,
            };
            if let Some(text) = unclear {
                actions[before] = Action::Tell(text);
            }
            if actions.len() > before {
                self.scroll_to = Some(id);
            }
            response.context_menu(|ui| self.menu(ui, settings, id, is_item, actions));
        });
    }

    /// From right to left.
    fn zoom_buttons(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let map = &mut self.treemap;
        let size = vec2(28.0, 0.0);
        let button = |text| egui::Button::new(text).min_size(size);
        let closer = ui.add_enabled(map.zoom() < View::MAX_ZOOM, button("+"));
        if closer.on_hover_text("Zoom in. Mouse wheel or +").clicked() {
            map.zoom_by(2.0);
        }
        let back = ui.add_enabled(map.zoomed_in(), button("−"));
        if back.on_hover_text("Zoom out. Mouse wheel or −").clicked() {
            map.zoom_by(0.5);
        }
        if map.zoomed_in() {
            if ui.button("Show all").on_hover_text("0").clicked() {
                map.show_all();
            }
            let decimals = usize::from(map.zoom() < 9.95);
            ui.weak(format!("{:.decimals$}×", map.zoom()));
        }
    }

    /// Doubles as a filter: clicking a kind fades all others.
    fn legend(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.spacing_mut().button_padding.x = 5.0;
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
        for kind in Kind::ALL {
            let this = Highlight::Kind(kind);
            let active = self.highlight.as_ref() == Some(&this);
            swatch(ui, kind);
            let label = ui.selectable_label(active, kind.label());
            if label.on_hover_text("Click to highlight").clicked() {
                self.highlight = (!active).then_some(this);
            }
            ui.add_space(6.0);
        }
        if let Some(Highlight::Extension(extension)) = &self.highlight {
            let name = match extension.as_str() {
                "" => "files without extension".to_owned(),
                name => format!(".{name} files"),
            };
            if ui.button(format!("Showing {name}  ×")).clicked() {
                self.highlight = None;
            }
        }
    }

    /// Why this cannot be selected, deleted or moved.
    fn refusal(&self, id: NodeId) -> Option<&'static str> {
        self.not_a_file(id).or_else(|| delete::refusal(&self.scan.tree.path(id)))
    }

    /// Why this cannot even be copied.
    fn not_a_file(&self, id: NodeId) -> Option<&'static str> {
        let node = self.scan.tree.node(id);
        if id == ROOT {
            Some("This is the folder being shown.")
        } else if node.is_hidden() {
            Some("This is not a file or folder.")
        } else if node.flags.contains(Flags::LINK) {
            Some("This is a link to somewhere else.")
        } else {
            None
        }
    }

    /// `is_item` is false for a tile that stands for small items in `id`.
    fn menu(
        &self,
        ui: &mut Ui,
        settings: &Settings,
        id: NodeId,
        is_item: bool,
        actions: &mut Vec<Action>,
    ) {
        let mut item = |ui: &mut Ui, label: &str, action: Action| {
            if ui.button(label).clicked() {
                actions.push(action);
                ui.close();
            }
        };
        let node = self.scan.tree.node(id);
        if node.is_dir() && id != self.folder {
            item(ui, "Look inside", Action::Enter(id));
        } else if !node.is_dir() && node.parent != self.folder {
            item(ui, "Go to its folder", Action::Enter(id));
        }
        if node.is_hidden() {
            ui.set_max_width(260.0);
            ui.label(RichText::new(hidden::explain(&self.scan.tree, id)).small().weak());
            return;
        }
        item(ui, "Open", Action::Open(id));
        item(ui, &format!("Show in {FILE_MANAGER}"), Action::Reveal(id));
        item(ui, "Copy path", Action::CopyPath(id));
        ui.separator();
        let picked = self.picked.items();
        if !picked.is_empty() || is_item {
            let items = if picked.is_empty() { vec![id] } else { picked.to_vec() };
            let what = match picked.len() {
                0 => String::new(),
                count => format!(" {}", count_items(count)),
            };
            item(ui, &format!("Copy{what}"), Action::Copy(items.clone()));
            item(ui, &format!("Cut{what}"), Action::Cut(items));
        }
        let is_folder = node.is_dir() && !node.flags.contains(Flags::LINK);
        let folder = if is_folder { id } else { node.parent };
        item(ui, &self.paste_label(folder), Action::Paste(folder));
        ui.separator();
        let refusal = self.refusal(id);
        if self.picked.contains(id) {
            item(ui, "Take out of selection", Action::TakeOut(id));
        } else if let Some(folder) = self.picked.around(&self.scan.tree, id) {
            let text = format!("Included in “{}”", self.name(folder));
            ui.add_enabled(false, egui::Button::new(text));
        } else if is_item && refusal.is_none() {
            item(ui, "Add to selection", Action::Pick(id));
        }
        if settings.deleting == Deleting::Off {
            return;
        }
        if let (Some(reason), []) = (refusal, picked) {
            ui.add_enabled(false, egui::Button::new("Cannot be deleted here"))
                .on_disabled_hover_text(reason);
            return;
        }
        for &method in methods(settings) {
            let items = if picked.is_empty() { vec![id] } else { picked.to_vec() };
            let label = delete_label(method, picked.len());
            item(ui, &label, Action::AskToDelete(items, method));
        }
    }

    fn deletion_dialog(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        if let Some(running) = &self.running {
            theme::modal(ui.ctx(), "deleting").show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match running.items[..] {
                        [id] => format!("Deleting “{}”…", self.name(id)),
                        _ => format!("Deleting {}…", count_items(running.items.len())),
                    });
                });
            });
            return;
        }
        let Some(mut question) = self.question.take() else { return };
        let (tree, palette) = (&self.scan.tree, theme::palette(ui));
        let permanent = question.method == Method::Permanent;

        let response = theme::modal(ui.ctx(), "delete").show(ui.ctx(), |ui| {
            ui.set_width(if question.list { 520.0 } else { 420.0 });
            let what = match question.list {
                true => format!(" {}", count_items(question.items.len())),
                false => String::new(),
            };
            ui.heading(match permanent {
                true => format!("Delete{what} permanently?"),
                false => format!("Move{what} to the {BIN}?"),
            });
            ui.add_space(8.0);
            if let ([id], false) = (&question.items[..], question.list) {
                let path = tree.path(*id).display().to_string();
                ui.add(Label::new(RichText::new(path).strong()).wrap());
            }
            let size = format_size(self.weight(settings, &question.items));
            let files = question.items.iter().map(|&id| u64::from(tree.node(id).files)).sum();
            let any_folder = question.items.iter().any(|&id| tree.node(id).is_dir());
            ui.label(match any_folder {
                true => format!("{size}, {} files", format_count(files)),
                false => size,
            });
            if question.list {
                self.question_list(ui, settings, &question.items, actions);
            }
            if let Some(warning) = &question.last_copies {
                ui.add_space(8.0);
                ui.label(RichText::new(warning).color(palette.danger));
            }
            if let Some(service) = question.synced {
                let what = if question.items.len() == 1 { "This" } else { "Some of this" };
                ui.add_space(8.0);
                ui.label(format!(
                    "{what} is synced with {service}. It will also be deleted there and on your \
                     other devices."
                ));
            }
            if permanent {
                ui.add_space(8.0);
                ui.checkbox(&mut question.understood, "I understand this cannot be undone");
            }
            ui.add_space(14.0);
            let mut cancelled = false;
            ui.horizontal(|ui| {
                let (label, fill) = match permanent {
                    true => ("Delete permanently".to_owned(), palette.danger),
                    false => (format!("Move to {BIN}"), palette.accent),
                };
                let button = egui::Button::new(RichText::new(label).color(theme::ink_on(fill)));
                let allowed = !permanent || question.understood;
                if ui.add_enabled(allowed, button.fill(fill)).clicked() {
                    actions.push(Action::Delete);
                }
                cancelled = ui.button("Cancel").clicked();
            });
            cancelled
        });
        if !response.inner && !response.should_close() {
            self.question = Some(question);
        }
    }

    /// Everything that is about to be deleted, with a way to take things out.
    fn question_list(
        &self,
        ui: &mut Ui,
        settings: &Settings,
        items: &[NodeId],
        actions: &mut Vec<Action>,
    ) {
        let tree = &self.scan.tree;
        let room = (ui.ctx().content_rect().height() - 320.0).clamp(3.0 * ROW_HEIGHT, 320.0);
        ui.add_space(4.0);
        let list = ScrollArea::vertical().max_height(room).auto_shrink([false, true]);
        list.show_rows(ui, ROW_HEIGHT, items.len(), |ui, rows| {
            for &id in &items[rows] {
                let path = tree.path(id);
                let size = vec2(ui.available_width(), ROW_HEIGHT);
                ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                    ui.set_min_size(size);
                    ui.add_space(10.0);
                    let button = egui::Button::new("×").min_size(vec2(24.0, 0.0));
                    let button =
                        ui.add(button).on_hover_text(format!("Take out. {CTRL}+Z puts it back"));
                    // The next row moves up, so a second click would hit that.
                    if button.clicked() && !button.double_clicked() && !button.triple_clicked() {
                        actions.push(Action::TakeOut(id));
                    }
                    ui.label(format_size(tree.node(id).weight(settings.metric)));
                    let names = ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        name_cell(ui, tree, id, None, None);
                        if let Some(folder) = path.parent().filter(|_| ui.available_width() > 40.0)
                        {
                            let folder = RichText::new(folder.display().to_string()).small().weak();
                            ui.add(Label::new(folder).truncate());
                        }
                    });
                    names.response.on_hover_text(path.display().to_string());
                });
            }
        });
    }
}

const NOTHING_SELECTED: &str = "Nothing is selected yet.";

/// This folder, or else the next one around it that there is.
fn closest_folder(tree: &Tree, path: &Path) -> NodeId {
    let find = |path| tree.find(path).filter(|&id| tree.node(id).is_dir());
    path.ancestors().find_map(find).unwrap_or(ROOT)
}

/// So that it fits on a button.
fn shorten(name: &str) -> String {
    const LONGEST: usize = 28;
    match name.chars().count() > LONGEST {
        true => name.chars().take(LONGEST - 1).chain(['…']).collect(),
        false => name.to_owned(),
    }
}

/// The ways of deleting that the settings allow.
fn methods(settings: &Settings) -> &'static [Method] {
    match settings.deleting {
        Deleting::Off => &[],
        Deleting::RecycleBin => &[Method::RecycleBin],
        Deleting::RecycleBinAndPermanent => &[Method::RecycleBin, Method::Permanent],
    }
}

/// Clicking a column twice turns the order around.
fn next_sort<T: PartialEq>(sorted: (T, bool), wanted: T, high_first: bool) -> (T, bool) {
    let descending = if sorted.0 == wanted { !sorted.1 } else { high_first };
    (wanted, descending)
}

fn count_items(count: usize) -> String {
    match count {
        1 => "1 item".to_owned(),
        _ => format!("{} items", format_count(count as u64)),
    }
}

/// For a button that asks before deleting `count` picked items, or else the
/// one item the button is about.
fn delete_label(method: Method, count: usize) -> String {
    let what = match count {
        0 => String::new(),
        _ => format!(" {}", count_items(count)),
    };
    match method {
        Method::RecycleBin => format!("Move{what} to {BIN}…"),
        Method::Permanent => format!("Delete{what} permanently…"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use diskah_core::treemap::Content;
    use diskah_core::{Hidden, HiddenSpace};
    use eframe::egui::{PointerButton, Rect, pos2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use crate::clipboard::fake::Fake;
    use crate::sys::CTRL_HELD;
    use crate::treemap::Look;

    pub struct State {
        pub results: Results,
        settings: Settings,
        files: Files,
        clipboard: Fake,
    }

    pub fn harness(tree: Tree, deleting: Deleting) -> Harness<'static, State> {
        let clipboard = Fake::default();
        let state = State {
            results: Results::new(Scan::of(tree)),
            settings: Settings { deleting, ..Settings::default() },
            files: Files::new(Box::new(clipboard.clone())),
            clipboard,
        };
        let mut harness = Harness::builder().with_size([1100.0, 700.0]).build_ui_state(
            |ui, state: &mut State| {
                // What else the app does in every frame.
                state.files.refresh(ui.ctx());
                for now in state.files.take_updates() {
                    state.results.take_in(Arc::new(now));
                }
                state.results.show(ui, &state.settings, &mut state.files);
                state.files.show_dialogs(ui.ctx());
            },
            state,
        );
        theme::install(&harness.ctx);
        harness.run_steps(3);
        harness
    }

    fn sample() -> Tree {
        Tree::from_files(
            PathBuf::from(if cfg!(windows) { r"D:\stuff" } else { "/stuff" }),
            &[("movies/a.mp4", 600), ("movies/b.mp4", 300), ("backup.zip", 400), ("notes", 50)],
        )
    }

    pub fn names(harness: &Harness<'_, State>) -> Vec<String> {
        let results = &harness.state().results;
        let name = |&id| results.scan.tree.name(id).to_string_lossy().into_owned();
        results.items().iter().map(name).collect()
    }

    #[test]
    fn contents_are_sorted_by_size_and_can_be_entered_and_left() {
        let mut harness = harness(sample(), Deleting::Off);
        assert_eq!(names(&harness), ["movies", "backup.zip", "notes"]);

        harness.key_press(Key::ArrowDown);
        harness.run_steps(2);
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        assert_eq!(names(&harness), ["a.mp4", "b.mp4"]);

        harness.key_press(Key::Backspace);
        harness.run_steps(2);
        assert_eq!(names(&harness), ["movies", "backup.zip", "notes"]);
    }

    #[test]
    fn largest_files_come_from_every_level() {
        let mut harness = harness(sample(), Deleting::Off);
        harness.get_by_label("Largest files").click();
        harness.run_steps(3);
        assert_eq!(names(&harness), ["a.mp4", "backup.zip", "b.mp4", "notes"]);
    }

    fn sample_with_hidden_space() -> Tree {
        let part =
            |name: &str, size| Hidden { name: name.to_owned(), space: HiddenSpace::Bytes(size) };
        let mut tree = sample();
        tree.add_hidden(&Hidden {
            name: "Hidden".to_owned(),
            space: HiddenSpace::Parts(vec![part("Apps.zip", 500), part("Index", 200)]),
        });
        tree
    }

    #[test]
    fn hidden_space_is_listed_by_size_but_not_as_files() {
        let mut harness = harness(sample_with_hidden_space(), Deleting::Off);
        assert_eq!(names(&harness), ["movies", "Hidden", "backup.zip", "notes"]);

        harness.key_press(Key::ArrowDown);
        harness.key_press(Key::ArrowDown);
        harness.run_steps(2);
        harness.key_press(Key::Enter);
        harness.run_steps(2);
        assert_eq!(names(&harness), ["Apps.zip", "Index"]);

        harness.get_by_label("Largest files").click();
        harness.key_press(Key::Backspace);
        harness.run_steps(3);
        assert_eq!(names(&harness), ["a.mp4", "backup.zip", "b.mp4", "notes"]);
    }

    #[test]
    fn hidden_space_cannot_be_opened_or_deleted() {
        let mut harness = harness(sample_with_hidden_space(), Deleting::RecycleBinAndPermanent);
        open_menu(&mut harness, "Hidden");
        assert!(harness.query_by_label("Look inside").is_some());
        let (show, bin) = (format!("Show in {FILE_MANAGER}"), format!("Move to {BIN}…"));
        for action in ["Open", &show, "Copy path", &bin] {
            assert!(harness.query_by_label(action).is_none(), "{action}");
        }
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(harness.state().results.selected.is_some());
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            harness.key_press_modifiers(modifiers, Key::Delete);
            harness.run_steps(3);
            assert!(harness.state().results.question.is_none());
        }
    }

    fn open_menu(harness: &mut Harness<'_, State>, name: &str) {
        harness.get_by_label(name).click_button(PointerButton::Secondary);
        harness.run_steps(3);
    }

    #[test]
    fn the_menu_offers_only_what_the_settings_allow() {
        for (deleting, bin, permanent) in [
            (Deleting::Off, false, false),
            (Deleting::RecycleBin, true, false),
            (Deleting::RecycleBinAndPermanent, true, true),
        ] {
            let mut harness = harness(sample(), deleting);
            open_menu(&mut harness, "backup.zip");
            assert!(harness.query_by_label(&format!("Show in {FILE_MANAGER}")).is_some());
            assert_eq!(harness.query_by_label(&format!("Move to {BIN}…")).is_some(), bin);
            assert_eq!(harness.query_by_label("Delete permanently…").is_some(), permanent);
        }
    }

    #[test]
    fn the_delete_key_does_nothing_when_deleting_is_off() {
        let mut harness = harness(sample(), Deleting::Off);
        harness.key_press(Key::ArrowDown);
        harness.run_steps(2);
        harness.key_press(Key::Delete);
        harness.run_steps(2);
        assert!(harness.state().results.question.is_none());
    }

    #[test]
    fn permanent_deletion_needs_the_box_ticked_and_then_updates_the_view() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("doomed.zip"), vec![1; 50_000]).unwrap();
        std::fs::write(dir.path().join("kept.txt"), vec![1; 10_000]).unwrap();
        let tree = diskah_core::scan(dir.path(), &Default::default()).unwrap().tree;

        let mut harness = harness(tree, Deleting::RecycleBinAndPermanent);
        open_menu(&mut harness, "doomed.zip");
        harness.get_by_label("Delete permanently…").click();
        harness.run_steps(3);

        harness.get_by_label("Delete permanently").click();
        harness.run_steps(3);
        assert!(harness.state().results.running.is_none());
        assert!(dir.path().join("doomed.zip").exists());

        harness.get_by_label("I understand this cannot be undone").click();
        harness.run_steps(3);
        harness.get_by_label("Delete permanently").click();
        harness.step();
        for _ in 0..300 {
            if harness.state().results.notice.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
        }
        harness.run_steps(2);
        assert!(!dir.path().join("doomed.zip").exists());
        assert!(dir.path().join("kept.txt").exists());
        assert_eq!(names(&harness), ["kept.txt"]);
    }

    #[test]
    fn cancelling_deletes_nothing() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        harness.key_press(Key::ArrowDown);
        harness.run_steps(2);
        harness.key_press(Key::Delete);
        harness.run_steps(3);
        assert!(harness.state().results.question.is_some());
        harness.get_by_label("Cancel").click();
        harness.run_steps(3);
        assert!(harness.state().results.question.is_none());
        assert!(harness.state().results.running.is_none());
    }

    /// One big file and many that are too small to be shown one by one.
    fn sample_with_small_files() -> Tree {
        let mut files = vec![("big.mp4".to_owned(), 4_000_000)];
        files.extend((0..40_000).map(|i| (format!("small/{i}.zip"), 100)));
        let files: Vec<_> = files.iter().map(|(name, size)| (name.as_str(), *size)).collect();
        Tree::from_files(PathBuf::from(r"D:\stuff"), &files)
    }

    fn scroll(harness: &mut Harness<'_, State>, notches: f32) {
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, notches),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(10);
    }

    #[test]
    fn the_wheel_zooms_in_on_small_files_and_back_out() {
        let mut harness = harness(sample_with_small_files(), Deleting::Off);
        let small = pos2(1000.0, 500.0);
        harness.hover_at(small);
        harness.run_steps(2);
        assert!(harness.query_by_label("Show all").is_none());
        let pointed_at = |harness: &Harness<'_, State>| {
            let results = &harness.state().results;
            let tile = results.treemap.target().unwrap();
            (tile.content, results.scan.tree.name(tile.node).to_string_lossy().into_owned())
        };
        assert!(matches!(pointed_at(&harness).0, Content::Rest { items: 40_000, .. }));

        scroll(&mut harness, 8.0);
        assert!(harness.state().results.treemap.zoom() > 5.0);
        let (content, name) = pointed_at(&harness);
        assert!(content == Content::Item && name.ends_with(".zip"), "{content:?} {name}");
        assert!(harness.query_by_label("Show all").is_some());

        scroll(&mut harness, -20.0);
        assert!(!harness.state().results.treemap.zoomed_in());
        assert!(harness.query_by_label("Show all").is_none());
    }

    #[test]
    fn zoom_buttons_and_keys_work_and_another_folder_starts_afresh() {
        let mut harness = harness(sample(), Deleting::Off);
        let zoom = |harness: &Harness<'_, State>| harness.state().results.treemap.zoom();
        harness.get_by_label("+").click();
        harness.run_steps(10);
        harness.key_press(Key::Plus);
        harness.run_steps(10);
        assert_eq!(zoom(&harness), 4.0);
        harness.get_by_label("−").click();
        harness.run_steps(10);
        assert_eq!(zoom(&harness), 2.0);
        harness.get_by_label("Show all").click();
        harness.run_steps(10);
        assert_eq!(zoom(&harness), 1.0);

        harness.key_press(Key::Plus);
        harness.key_press(Key::ArrowDown);
        harness.run_steps(10);
        assert_eq!(zoom(&harness), 2.0);
        harness.key_press(Key::Enter);
        harness.run_steps(3);
        assert_eq!(names(&harness), ["a.mp4", "b.mp4"]);
        assert_eq!(zoom(&harness), 1.0);
    }

    #[test]
    fn dragging_moves_the_map_and_selects_nothing() {
        let mut harness = harness(sample(), Deleting::Off);
        harness.key_press(Key::Plus);
        harness.run_steps(10);
        let (from, to) = (pos2(700.0, 300.0), pos2(760.0, 350.0));
        harness.hover_at(from);
        harness.run_steps(2);
        let before = harness.state().results.treemap.target().unwrap();
        harness.drag_at(from);
        harness.step();
        harness.hover_at(to);
        harness.run_steps(2);
        harness.drop_at(to);
        harness.hover_at(to);
        harness.run_steps(3);

        let results = &harness.state().results;
        assert_eq!(results.selected, None);
        let after = results.treemap.target().unwrap();
        assert_eq!(after.node, before.node);
        let moved = (after.rect.x - before.rect.x, after.rect.y - before.rect.y);
        assert!((moved.0 - 60.0).abs() < 0.01 && (moved.1 - 50.0).abs() < 0.01, "{moved:?}");

        harness.drag_at(to);
        harness.drop_at(to);
        harness.run_steps(3);
        assert_eq!(harness.state().results.selected, Some(before.node));
    }

    fn tap_ctrl(harness: &mut Harness<'_, State>) {
        harness.event(egui::Event::ModifiersChanged(CTRL_HELD));
        harness.event(egui::Event::ModifiersChanged(Modifiers::NONE));
        harness.run_steps(3);
    }

    pub fn undo(harness: &mut Harness<'_, State>) {
        harness.key_press_modifiers(CTRL_HELD, Key::Z);
        harness.run_steps(3);
    }

    pub fn click(harness: &mut Harness<'_, State>, label: &str) {
        harness.get_by_label(label).click();
        harness.run_steps(3);
    }

    fn ctrl_click(harness: &mut Harness<'_, State>, label: &str) {
        harness.get_by_label(label).click_modifiers(CTRL_HELD);
        harness.run_steps(3);
    }

    fn ctrl_click_at(harness: &mut Harness<'_, State>, pos: egui::Pos2) {
        harness.hover_at(pos);
        for pressed in [true, false] {
            let button = egui::PointerButton::Primary;
            harness.event(egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: CTRL_HELD,
            });
        }
        harness.run_steps(3);
    }

    fn click_at(harness: &mut Harness<'_, State>, pos: egui::Pos2) {
        harness.hover_at(pos);
        harness.drag_at(pos);
        harness.drop_at(pos);
        harness.run_steps(3);
    }

    /// Two clicks in short succession.
    pub fn double_click(harness: &mut Harness<'_, State>, label: &str) {
        let set_delay = |harness: &Harness<'_, State>, delay| {
            harness.ctx.options_mut(|o| o.input_options.max_double_click_delay = delay);
        };
        set_delay(harness, 1.0);
        harness.get_by_label(label).click();
        harness.get_by_label(label).click();
        harness.step();
        set_delay(harness, 0.3);
        harness.run_steps(3);
    }

    fn picked(harness: &Harness<'_, State>) -> Vec<String> {
        let results = &harness.state().results;
        results.picked.items().iter().map(|&id| results.name(id)).collect()
    }

    fn is_picking(harness: &Harness<'_, State>) -> bool {
        harness.state().results.picked.is_on()
    }

    fn notice<'a>(harness: &'a Harness<'_, State>) -> &'a str {
        harness.state().results.notice.as_ref().map_or("", |(text, _)| text)
    }

    fn tile(harness: &Harness<'_, State>, name: &str) -> (NodeId, Rect) {
        let results = &harness.state().results;
        let tile = results.treemap.tiles().iter().find(|tile| results.name(tile.node) == name);
        let tile = tile.unwrap();
        let corner = pos2(tile.rect.x as f32, tile.rect.y as f32);
        (tile.node, Rect::from_min_size(corner, vec2(tile.rect.w as f32, tile.rect.h as f32)))
    }

    #[test]
    fn after_tapping_ctrl_clicks_only_add_and_ctrl_z_takes_the_last_one_back() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        assert!(harness.query_by_label("0 selected").is_some());
        for name in ["notes", "movies", "backup.zip"] {
            click(&mut harness, name);
        }
        assert_eq!(picked(&harness), ["notes", "movies", "backup.zip"]);
        let selected = format!("3 selected, {}", format_size(1350));
        assert!(harness.query_by_label(&selected).is_some());
        assert!(harness.query_by_label(&format!("Move 3 items to {BIN}…")).is_some());

        click(&mut harness, "movies");
        tap_ctrl(&mut harness);
        click(&mut harness, "notes");
        assert_eq!(picked(&harness), ["notes", "movies", "backup.zip"]);
        assert!(notice(&harness).starts_with("“notes” is already selected."));

        undo(&mut harness);
        assert_eq!(picked(&harness), ["notes", "movies"]);
        assert_eq!(notice(&harness), "Took “backup.zip” out.");
        undo(&mut harness);
        undo(&mut harness);
        undo(&mut harness);
        assert!(picked(&harness).is_empty() && is_picking(&harness));

        click(&mut harness, "Done");
        assert!(!is_picking(&harness));
        click(&mut harness, "movies");
        click(&mut harness, "notes");
        assert!(picked(&harness).is_empty());
        let results = &harness.state().results;
        assert_eq!(results.selected.map(|id| results.name(id)).unwrap(), "notes");
    }

    #[test]
    fn ctrl_includes_what_was_clicked_before_but_not_where_one_came_from() {
        let mut first = harness(sample(), Deleting::RecycleBin);
        click(&mut first, "notes");
        tap_ctrl(&mut first);
        assert_eq!(picked(&first), ["notes"]);

        let mut second = harness(sample(), Deleting::RecycleBin);
        click(&mut second, "notes");
        ctrl_click(&mut second, "movies");
        assert_eq!(picked(&second), ["notes", "movies"]);

        let mut same = harness(sample(), Deleting::RecycleBin);
        click(&mut same, "notes");
        ctrl_click(&mut same, "notes");
        assert_eq!(picked(&same), ["notes"]);

        let mut third = harness(sample(), Deleting::RecycleBin);
        double_click(&mut third, "movies");
        third.key_press(Key::Backspace);
        third.run_steps(3);
        assert!(third.state().results.selected.is_some());
        ctrl_click(&mut third, "notes");
        assert_eq!(picked(&third), ["notes"]);
    }

    #[test]
    fn only_ctrl_and_a_click_takes_out_what_is_selected() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        for name in ["notes", "movies", "backup.zip"] {
            ctrl_click(&mut harness, name);
        }
        ctrl_click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "backup.zip"]);
        assert_eq!(notice(&harness), format!("Took “movies” out. {CTRL}+Z puts it back."));
        undo(&mut harness);
        assert_eq!(picked(&harness), ["notes", "movies", "backup.zip"]);

        click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "movies", "backup.zip"]);
        let text = format!("“movies” is already selected. {CTRL}+click takes it out.");
        assert_eq!(notice(&harness), text);

        for name in ["notes", "movies", "backup.zip"] {
            ctrl_click(&mut harness, name);
        }
        assert!(picked(&harness).is_empty() && is_picking(&harness));
        ctrl_click(&mut harness, "notes");
        assert_eq!(picked(&harness), ["notes"]);
    }

    #[test]
    fn fast_clicks_with_ctrl_each_count_and_open_nothing() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        harness.ctx.options_mut(|o| o.input_options.max_double_click_delay = 10.0);
        for (clicks, expected) in [(2, vec![]), (3, vec!["movies"]), (1, vec![])] {
            for _ in 0..clicks {
                harness.get_by_label("movies").click_modifiers(CTRL_HELD);
            }
            harness.run_steps(3);
            assert_eq!(picked(&harness), expected);
            assert_eq!(harness.state().results.folder, ROOT);
        }
    }

    #[test]
    fn ctrl_in_shortcuts_and_zooming_does_not_turn_picking_on() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        harness.key_press_modifiers(CTRL_HELD, Key::A);
        harness.run_steps(3);
        assert!(!is_picking(&harness));
        undo(&mut harness);
        assert!(!is_picking(&harness));
    }

    #[test]
    fn nothing_moves_when_picking_starts_and_ends() {
        for size in [vec2(1100.0, 700.0), vec2(720.0, 460.0)] {
            let mut harness = harness(sample(), Deleting::RecycleBinAndPermanent);
            harness.set_size(size);
            harness.run_steps(3);
            let places = |harness: &Harness<'_, State>| {
                (harness.get_by_label("notes").rect(), tile(harness, "backup.zip").1)
            };
            let before = places(&harness);
            tap_ctrl(&mut harness);
            assert_eq!(places(&harness), before);
            click(&mut harness, "notes");
            assert_eq!(places(&harness), before);

            let window = Rect::from_min_size(pos2(0.0, 0.0), size);
            let mut left = 0.0;
            for label in [
                "1 selected, 50 B",
                "Clear",
                &format!("Click adds, {CTRL}+click takes out, {CTRL}+Z undoes."),
                "Delete 1 item permanently…",
                &format!("Move 1 item to {BIN}…"),
            ] {
                let rect = harness.get_by_label(label).rect();
                assert!(window.contains_rect(rect) && rect.left() >= left, "{label}: {rect:?}");
                left = rect.right();
            }
        }
    }

    #[test]
    fn clearing_can_be_undone_and_esc_never_loses_anything() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        click(&mut harness, "notes");
        click(&mut harness, "movies");
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert_eq!(picked(&harness), ["notes", "movies"]);

        click(&mut harness, "Clear");
        assert!(picked(&harness).is_empty() && is_picking(&harness));
        undo(&mut harness);
        assert_eq!(picked(&harness), ["notes", "movies"]);
        assert_eq!(notice(&harness), "2 items are selected again.");

        click(&mut harness, "Clear");
        harness.key_press(Key::Escape);
        harness.run_steps(3);
        assert!(!is_picking(&harness));
        undo(&mut harness);
        assert!(is_picking(&harness));
        assert_eq!(picked(&harness), ["notes", "movies"]);
    }

    #[test]
    fn items_can_be_picked_across_folders_and_by_looking_inside() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        click(&mut harness, "notes");
        double_click(&mut harness, "movies");
        assert_eq!(names(&harness), ["a.mp4", "b.mp4"]);
        assert_eq!(picked(&harness), ["notes"], "only looked inside");
        double_click(&mut harness, "b.mp4");
        assert_eq!(picked(&harness), ["notes", "b.mp4"]);

        harness.key_press(Key::Backspace);
        harness.run_steps(3);
        assert_eq!(picked(&harness), ["notes", "b.mp4"]);
        click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "movies"], "includes b.mp4");
        double_click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "movies"], "it was picked before");
        click(&mut harness, "a.mp4");
        assert_eq!(picked(&harness), ["notes", "movies"]);
        assert_eq!(notice(&harness), "“a.mp4” is already included in “movies”.");
        undo(&mut harness);
        assert_eq!(picked(&harness), ["notes", "b.mp4"]);
    }

    #[test]
    fn the_map_picks_files_and_titles_but_not_what_is_unclear() {
        let mut harness = harness(sample_with_hidden_space(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        let backup = tile(&harness, "backup.zip").1;
        click_at(&mut harness, backup.center());
        click_at(&mut harness, backup.center() + vec2(9.0, 9.0));
        assert_eq!(picked(&harness), ["backup.zip"]);

        let movies = tile(&harness, "movies").1;
        click_at(&mut harness, movies.left_bottom() + vec2(1.0, -40.0));
        assert_eq!(picked(&harness), ["backup.zip"]);
        assert_eq!(notice(&harness), "To select a whole folder, click its name.");
        click_at(&mut harness, movies.center_top() + vec2(0.0, 8.0));
        assert_eq!(picked(&harness), ["backup.zip", "movies"]);

        ctrl_click_at(&mut harness, movies.left_bottom() + vec2(1.0, -40.0));
        assert_eq!(picked(&harness), ["backup.zip", "movies"]);
        let text = format!("To take out a whole folder, {CTRL}+click its name.");
        assert_eq!(notice(&harness), text);
        ctrl_click_at(&mut harness, movies.center_top() + vec2(0.0, 8.0));
        assert_eq!(picked(&harness), ["backup.zip"]);
        undo(&mut harness);

        let index = tile(&harness, "Index").1;
        click_at(&mut harness, index.center());
        assert_eq!(picked(&harness), ["backup.zip", "movies"]);
        assert!(notice(&harness).starts_with("“Index” cannot be selected."));
    }

    #[test]
    fn many_small_files_drawn_as_one_are_not_picked_as_one() {
        let mut harness = harness(sample_with_small_files(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        let small = pos2(1000.0, 500.0);
        click_at(&mut harness, small);
        assert!(picked(&harness).is_empty());
        assert!(notice(&harness).starts_with("Zoom in"));
        harness.hover_at(small);
        harness.run_steps(2);
        scroll(&mut harness, 8.0);
        click_at(&mut harness, small);
        assert!(picked(&harness)[0].ends_with(".zip"));
    }

    #[test]
    fn the_menu_takes_out_and_adds() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        open_menu(&mut harness, "notes");
        click(&mut harness, "Add to selection");
        click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "movies"]);

        open_menu(&mut harness, "notes");
        assert!(harness.query_by_label("Add to selection").is_none());
        click(&mut harness, "Take out of selection");
        assert_eq!(picked(&harness), ["movies"]);
        undo(&mut harness);
        assert_eq!(picked(&harness), ["notes", "movies"]);

        open_menu(&mut harness, "backup.zip");
        assert_eq!(picked(&harness), ["notes", "movies"], "a right click picks nothing");
        harness.get_all_by_label(&format!("Move 2 items to {BIN}…")).next().unwrap().click();
        harness.run_steps(3);
        let question = harness.state().results.question.as_ref().unwrap();
        assert_eq!(question.items.len(), 2);
    }

    #[test]
    fn what_is_picked_can_be_copied_but_not_deleted_when_deleting_is_off() {
        let mut harness = harness(sample(), Deleting::Off);
        tap_ctrl(&mut harness);
        ctrl_click(&mut harness, "notes");
        click(&mut harness, "movies");
        assert_eq!(picked(&harness), ["notes", "movies"]);
        let offers = |harness: &Harness<'_, State>, label: &str| {
            harness.query_all_by_label_contains(label).count() > 0
        };
        let delete = [BIN, "Delete"];
        assert!(!delete.iter().any(|label| offers(&harness, label)));
        open_menu(&mut harness, "notes");
        assert!(offers(&harness, "Copy 2 items") && offers(&harness, "Take out of selection"));
        assert!(!delete.iter().any(|label| offers(&harness, label)));
        press(&mut harness, Key::Escape);
        press(&mut harness, Key::Delete);
        assert!(harness.state().results.question.is_none());
        click(&mut harness, "Copy");
        assert_eq!(harness.state().clipboard.now().unwrap().paths.len(), 2);
    }

    /// The files in a folder of their own, where they can be moved around.
    fn real(files: &[(&str, usize)]) -> (tempfile::TempDir, Harness<'static, State>) {
        // A scan has no links in its path, and on a Mac this folder is one.
        let temporary = match std::env::temp_dir() {
            folder if cfg!(unix) => std::fs::canonicalize(folder).unwrap(),
            folder => folder,
        };
        let dir = tempfile::tempdir_in(temporary).unwrap();
        for &(path, size) in files {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            let folder = dir.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            if !name.is_empty() {
                std::fs::write(folder.join(name), vec![1; size]).unwrap();
            }
        }
        let tree = diskah_core::scan(dir.path(), &Default::default()).unwrap().tree;
        (dir, harness(tree, Deleting::RecycleBinAndPermanent))
    }

    fn press_ctrl(harness: &mut Harness<'_, State>, key: Key) {
        harness.key_press_modifiers(CTRL_HELD, key);
        harness.run_steps(2);
    }

    /// Until what was started is pasted and shown, which it may be already.
    fn wait_for_paste(harness: &mut Harness<'_, State>) {
        for _ in 0..1000 {
            harness.step();
            if !harness.state().files.is_busy() {
                harness.run_steps(3);
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it took more than 10 seconds");
    }

    /// The folder that is open, seen from where the scan starts.
    fn open_folder(harness: &Harness<'_, State>) -> String {
        let results = &harness.state().results;
        let path = results.scan.tree.path(results.folder);
        let root = results.scan.tree.path(ROOT);
        path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")
    }

    #[test]
    fn keys_copy_and_cut_into_the_folder_that_is_open() {
        let files = [("a/x.bin", 60_000), ("a/y.bin", 20_000), ("b/z.bin", 10_000)];
        let (dir, mut harness) = real(&files);
        double_click(&mut harness, "a");
        click(&mut harness, "x.bin");
        press_ctrl(&mut harness, Key::C);
        let copied = Held { paths: vec![dir.path().join("a").join("x.bin")], cut: false };
        assert_eq!(harness.state().clipboard.now(), Some(copied));
        assert!(harness.query_by_label("x.bin to copy").is_some());
        press(&mut harness, Key::Backspace);
        double_click(&mut harness, "b");
        assert!(harness.query_by_label("Paste into “b”").is_some());

        press_ctrl(&mut harness, Key::V);
        wait_for_paste(&mut harness);
        assert_eq!(notice(&harness), "Copied “x.bin” into “b”.");
        assert_eq!(names(&harness), ["x.bin", "z.bin"]);
        tile(&harness, "x.bin");
        assert_eq!(open_folder(&harness), "b");
        press(&mut harness, Key::Backspace);
        let results = &harness.state().results;
        assert_eq!(results.scan.tree.node(ROOT).files, 4);
        let added = results.scan.tree.find(&dir.path().join("b").join("x.bin")).unwrap();
        assert_eq!(results.kinds.of(added), Kind::of("x.bin".as_ref()));

        double_click(&mut harness, "a");
        click(&mut harness, "y.bin");
        press_ctrl(&mut harness, Key::X);
        assert!(harness.query_by_label("y.bin to move").is_some());
        press(&mut harness, Key::Backspace);
        harness.key_press_modifiers(Modifiers::SHIFT, Key::Insert);
        harness.run_steps(2);
        wait_for_paste(&mut harness);
        assert!(notice(&harness).starts_with("Moved “y.bin” into"), "{}", notice(&harness));
        assert!(dir.path().join("y.bin").exists());
        assert!(!dir.path().join("a").join("y.bin").exists());
        double_click(&mut harness, "a");
        assert_eq!(names(&harness), ["x.bin"]);
        assert_eq!(harness.state().clipboard.now(), None);
    }

    #[test]
    fn the_menu_pastes_into_a_folder_without_opening_it() {
        let files = [("x.bin", 60_000), ("y.bin", 30_000), ("other.bin", 10_000), ("b/", 0)];
        let (dir, mut harness) = real(&files);
        ctrl_click(&mut harness, "x.bin");
        click(&mut harness, "y.bin");
        open_menu(&mut harness, "x.bin");
        click(&mut harness, "Cut 2 items");
        assert!(!is_picking(&harness), "they are on the clipboard now");
        assert!(harness.query_by_label("2 items to move").is_some());
        let files = &harness.state().files;
        assert!(files.is_cut(&dir.path().join("x.bin")) && !files.is_cut(&dir.path().join("b")));

        open_menu(&mut harness, "b");
        click(&mut harness, "Paste into “b”");
        wait_for_paste(&mut harness);
        assert_eq!(notice(&harness), "Moved 2 items into “b”.");
        assert_eq!(names(&harness), ["b", "other.bin"]);
        let results = &harness.state().results;
        let folder = results.scan.tree.find(&dir.path().join("b")).unwrap();
        assert_eq!(results.scan.tree.node(folder).files, 2);
        assert_eq!(open_folder(&harness), "");
    }

    #[test]
    fn the_menu_of_the_list_is_about_the_open_folder() {
        let (dir, mut harness) = real(&[("a/x.bin", 60_000), ("b/y.bin", 30_000)]);
        double_click(&mut harness, "a");
        click(&mut harness, "x.bin");
        press_ctrl(&mut harness, Key::Insert);
        press(&mut harness, Key::Backspace);
        double_click(&mut harness, "b");
        let below = harness.get_by_label("y.bin").rect().center() + vec2(0.0, 150.0);
        harness.hover_at(below);
        for pressed in [true, false] {
            let (button, modifiers) = (PointerButton::Secondary, Modifiers::NONE);
            harness.event(egui::Event::PointerButton { pos: below, button, pressed, modifiers });
        }
        harness.run_steps(3);
        // The other one is the button at the bottom.
        let labels = harness.get_all_by_label("Paste into “b”");
        let in_menu = labels.min_by(|a, b| a.rect().top().total_cmp(&b.rect().top())).unwrap();
        in_menu.click();
        harness.run_steps(2);
        wait_for_paste(&mut harness);
        assert!(dir.path().join("b").join("x.bin").exists());
        assert_eq!(names(&harness), ["x.bin", "y.bin"]);
    }

    #[test]
    fn what_waits_is_given_up_with_escape_or_the_button() {
        for with_key in [true, false] {
            let mut harness = harness(sample(), Deleting::Off);
            click(&mut harness, "notes");
            press_ctrl(&mut harness, Key::X);
            assert!(harness.state().files.any_cut());
            assert!(harness.query_by_label("Paste into “stuff”").is_some());
            match with_key {
                true => press(&mut harness, Key::Escape),
                false => click(&mut harness, "Cancel"),
            }
            harness.run_steps(3);
            assert!(harness.query_by_label_contains("to move").is_none());
            assert!(!harness.state().files.any_cut());
            assert_eq!(harness.state().clipboard.now(), None);
        }
    }

    #[test]
    fn what_is_no_file_cannot_be_copied_and_what_is_needed_cannot_be_moved() {
        let mut harness = harness(sample_with_hidden_space(), Deleting::Off);
        click(&mut harness, "Hidden");
        press_ctrl(&mut harness, Key::C);
        assert!(notice(&harness).starts_with("“Hidden” cannot be copied. "));
        press(&mut harness, Key::Enter);
        press_ctrl(&mut harness, Key::V);
        assert!(!notice(&harness).is_empty() && !harness.state().files.is_busy());
        assert_eq!(harness.state().clipboard.now(), None);

        let home = std::env::home_dir().unwrap();
        let name = home.file_name().unwrap().to_str().unwrap();
        let tree = Tree::from_files(home.parent().unwrap().into(), &[(&format!("{name}/x"), 9)]);
        let mut harness = super::tests::harness(tree, Deleting::Off);
        press(&mut harness, Key::ArrowDown);
        press_ctrl(&mut harness, Key::X);
        assert!(notice(&harness).ends_with("cannot be moved, only copied."));
        assert_eq!(harness.state().clipboard.now(), None);
        press_ctrl(&mut harness, Key::C);
        assert_eq!(harness.state().clipboard.now(), Some(Held { paths: vec![home], cut: false }));
    }

    #[test]
    fn a_path_is_copied_as_text() {
        let mut harness = harness(sample(), Deleting::Off);
        click(&mut harness, "notes");
        harness.event(egui::Event::Key {
            key: Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: CTRL_HELD | Modifiers::SHIFT,
        });
        harness.step();
        let commands = &harness.output().platform_output.commands;
        let path = harness.state().results.scan.tree.path(ROOT).join("notes");
        assert_eq!(commands[..], [egui::OutputCommand::CopyText(path.display().to_string())]);
        assert_eq!(harness.state().clipboard.now(), None);
    }

    #[test]
    fn the_view_stays_where_it_is_as_far_as_that_is_still_there() {
        let files = [("a/b/x.bin", 60_000), ("a/b/y.bin", 30_000), ("z.bin", 10_000)];
        let (dir, mut harness) = real(&files);
        let update = |harness: &mut Harness<'_, State>, folder: &Path, name: &str| {
            let now = Contents::read(folder, &[name.into()], &Progress::default()).unwrap();
            harness.state_mut().results.take_in(Arc::new(now));
            harness.run_steps(3);
        };
        ctrl_click(&mut harness, "z.bin");
        double_click(&mut harness, "a");
        double_click(&mut harness, "b");
        click(&mut harness, "x.bin");
        assert_eq!(picked(&harness), ["z.bin", "x.bin"]);
        press(&mut harness, Key::Delete);
        assert!(harness.state().results.question.is_some());

        // Another folder of the same name takes its place.
        std::fs::rename(dir.path().join("a").join("b"), dir.path().join("c")).unwrap();
        std::fs::create_dir(dir.path().join("a").join("b")).unwrap();
        std::fs::write(dir.path().join("a").join("b").join("new.bin"), vec![1; 50_000]).unwrap();
        update(&mut harness, &dir.path().join("a"), "b");
        assert_eq!(open_folder(&harness), "a/b");
        assert_eq!(names(&harness), ["new.bin"]);
        assert_eq!(picked(&harness), ["z.bin"]);
        let question = harness.state().results.question.as_ref().unwrap();
        assert_eq!(question.items, harness.state().results.picked.items());

        std::fs::remove_dir_all(dir.path().join("a")).unwrap();
        update(&mut harness, dir.path(), "a");
        assert_eq!(open_folder(&harness), "");
        assert_eq!(names(&harness), ["z.bin"], "only what it was told about");
        std::fs::remove_file(dir.path().join("z.bin")).unwrap();
        update(&mut harness, dir.path(), "z.bin");
        assert!(harness.state().results.question.is_none() && picked(&harness).is_empty());
    }

    #[test]
    fn rescanning_does_not_throw_away_a_selection() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        click(&mut harness, "notes");
        for leave in ["Rescan", "Drives"] {
            click(&mut harness, leave);
            assert_eq!(notice(&harness), "This would lose your selection. Clear it first.");
            click(&mut harness, "movies");
            undo(&mut harness);
        }
    }

    #[test]
    fn the_question_lists_everything_and_lets_items_go() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        tap_ctrl(&mut harness);
        for name in ["notes", "movies", "backup.zip"] {
            click(&mut harness, name);
        }
        harness.key_press(Key::Delete);
        harness.run_steps(3);
        assert!(harness.query_by_label(&format!("Move 3 items to the {BIN}?")).is_some());
        let total = format!("{}, 4 files", format_size(1350));
        assert!(harness.query_by_label(&total).is_some());
        let listed = |harness: &Harness<'_, State>| -> Vec<String> {
            let results = &harness.state().results;
            let items = results.question.iter().flat_map(|question| &question.items);
            items.map(|&id| results.name(id)).collect()
        };
        assert_eq!(listed(&harness), ["movies", "backup.zip", "notes"]);

        harness.get_all_by_label("×").nth(1).unwrap().click();
        harness.run_steps(3);
        assert_eq!(listed(&harness), ["movies", "notes"]);
        assert_eq!(picked(&harness), ["notes", "movies"]);
        undo(&mut harness);
        assert_eq!(listed(&harness), ["movies", "backup.zip", "notes"]);

        click(&mut harness, "Cancel");
        assert_eq!(picked(&harness), ["notes", "movies", "backup.zip"]);
        harness.key_press(Key::Delete);
        harness.run_steps(3);
        for _ in 0..3 {
            harness.get_all_by_label("×").next().unwrap().click();
            harness.run_steps(3);
        }
        assert!(harness.state().results.question.is_none() && picked(&harness).is_empty());
        undo(&mut harness);
        assert_eq!(picked(&harness).len(), 1);
    }

    #[test]
    fn deleting_several_removes_them_and_keeps_what_failed_selected() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        // What keeps something from being deleted: on Windows that it is in use,
        // elsewhere that its folder may not be changed.
        let one = if cfg!(windows) { "one" } else { "one/in" };
        std::fs::create_dir(path("folder")).unwrap();
        if !cfg!(windows) {
            std::fs::create_dir(path("one")).unwrap();
        }
        for (name, size) in [("folder/in", 40_000), (one, 30_000), ("two", 20_000), ("kept", 9_000)]
        {
            std::fs::write(path(name), vec![1; size]).unwrap();
        }
        let tree = diskah_core::scan(dir.path(), &Default::default()).unwrap().tree;
        let mut harness = harness(tree, Deleting::RecycleBinAndPermanent);
        tap_ctrl(&mut harness);
        for name in ["folder", "one", "two"] {
            click(&mut harness, name);
        }

        #[cfg(windows)]
        let in_use = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::File::options().read(true).share_mode(0).open(path("one")).unwrap()
        };
        #[cfg(unix)]
        let allow_changes = |allowed: bool| {
            use std::os::unix::fs::PermissionsExt;
            let mode = if allowed { 0o755 } else { 0o555 };
            std::fs::set_permissions(path("one"), PermissionsExt::from_mode(mode)).unwrap();
        };
        #[cfg(unix)]
        allow_changes(false);
        let delete = |harness: &mut Harness<'_, State>, button: &str| {
            click(harness, button);
            click(harness, "Delete permanently");
            assert!(harness.state().results.running.is_none(), "the box is not ticked yet");
            click(harness, "I understand this cannot be undone");
            harness.get_by_label("Delete permanently").click();
            harness.run_steps(3);
            for _ in 0..300 {
                if harness.state().results.running.is_none() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
                harness.step();
            }
            harness.run_steps(2);
        };
        delete(&mut harness, "Delete 3 items permanently…");
        assert_eq!(names(&harness), ["one", "kept"]);
        assert_eq!(picked(&harness), ["one"]);
        let text = notice(&harness);
        assert!(text.starts_with("Deleted 2 of 3 items. Could not delete “one”:"), "{text}");
        assert!(!path("folder").exists() && path("one").exists() && !path("two").exists());

        #[cfg(windows)]
        drop(in_use);
        #[cfg(unix)]
        allow_changes(true);
        delete(&mut harness, "Delete 1 item permanently…");
        assert_eq!(names(&harness), ["kept"]);
        assert!(!path("one").exists() && path("kept").exists());
        assert!(!is_picking(&harness), "all done");
        undo(&mut harness);
        assert!(picked(&harness).is_empty(), "there is nothing to bring back");
    }

    /// Types into the search box, in place of what is there.
    pub fn search(harness: &mut Harness<'_, State>, text: &str) {
        harness.key_press_modifiers(CTRL_HELD, Key::F);
        harness.run_steps(2);
        harness.event(egui::Event::Text(text.to_owned()));
        harness.run_steps(3);
    }

    pub fn press(harness: &mut Harness<'_, State>, key: Key) {
        harness.key_press(key);
        harness.run_steps(3);
    }

    pub fn look(harness: &Harness<'_, State>, name: &str) -> Look {
        let results = &harness.state().results;
        let mut tiles = results.treemap.tiles().iter().zip(results.treemap.looks());
        *tiles.find(|(tile, _)| results.name(tile.node) == name).unwrap().1
    }

    #[test]
    fn searching_lists_what_is_found_and_lights_it_up_on_the_map() {
        let mut harness = harness(sample(), Deleting::Off);
        search(&mut harness, "MP4");
        assert_eq!(names(&harness), ["a.mp4", "b.mp4"]);
        harness.get_by_label("2 found, 900 B");
        for (name, wanted) in [
            ("movies", Look::Normal),
            ("a.mp4", Look::Found),
            ("b.mp4", Look::Found),
            ("backup.zip", Look::Faded),
            ("notes", Look::Faded),
        ] {
            assert_eq!(look(&harness, name), wanted, "{name}");
        }

        // A folder is found by its own name, and everything in it belongs to it.
        search(&mut harness, "movies");
        assert_eq!(names(&harness), ["movies"]);
        assert_eq!(look(&harness, "movies"), Look::Found);
        assert_eq!(look(&harness, "b.mp4"), Look::Found);
        assert_eq!(look(&harness, "backup.zip"), Look::Faded);

        search(&mut harness, "nowhere");
        assert!(names(&harness).is_empty());
        harness.get_by_label("Nothing is called “nowhere”.");
        assert_eq!(look(&harness, "movies"), Look::Faded);

        press(&mut harness, Key::Escape);
        assert_eq!(names(&harness), ["movies", "backup.zip", "notes"]);
        assert!(harness.query_by_label("Found").is_none());
        assert!(harness.state().results.treemap.looks().iter().all(|&look| look == Look::Normal));
    }

    #[test]
    fn what_is_too_small_for_the_map_lights_up_where_it_is() {
        let mut harness = harness(sample_with_small_files(), Deleting::Off);
        let small = |harness: &Harness<'_, State>| {
            let map = &harness.state().results.treemap;
            let is_small = |tile: &diskah_core::treemap::Tile| tile.content != Content::Item;
            map.looks()[map.tiles().iter().position(is_small).unwrap()]
        };
        search(&mut harness, "39999");
        assert_eq!(names(&harness), ["39999.zip"]);
        assert_eq!(small(&harness), Look::Found);
        assert_eq!(look(&harness, "big.mp4"), Look::Faded);
        search(&mut harness, "big");
        assert_eq!(small(&harness), Look::Faded);
        assert_eq!(look(&harness, "big.mp4"), Look::Found);

        // Only so many can be listed, but all are counted.
        search(&mut harness, "*.zip");
        assert_eq!(names(&harness).len(), MOST_FOUND);
        assert_eq!(harness.state().results.lists.found, (40_000, 4_000_000));
    }

    #[test]
    fn a_search_is_about_the_open_folder_until_asked_for_everything() {
        let mut harness = harness(sample(), Deleting::Off);
        double_click(&mut harness, "movies");
        search(&mut harness, "a");
        assert_eq!(names(&harness), ["a.mp4"]);
        harness.get_by_label("1 found, 600 B in “movies”");
        search(&mut harness, "backup");
        assert!(names(&harness).is_empty());
        harness.get_by_label("Nothing in “movies” is called “backup”.");
        click(&mut harness, "Search all of stuff");
        assert_eq!(names(&harness), ["backup.zip"]);
        assert_eq!(look(&harness, "backup.zip"), Look::Found);
        assert!(harness.query_by_label("Search all of stuff").is_none());
    }

    #[test]
    fn what_was_found_can_be_looked_into_and_returned_to() {
        let mut harness = harness(sample(), Deleting::Off);
        search(&mut harness, "m");
        assert_eq!(names(&harness), ["movies", "a.mp4", "b.mp4"]);
        // On to the list with the first key, and through it with the next.
        press(&mut harness, Key::ArrowDown);
        let selected = |harness: &Harness<'_, State>| {
            let results = &harness.state().results;
            results.selected.map(|id| results.name(id))
        };
        assert_eq!(selected(&harness).as_deref(), Some("movies"));
        press(&mut harness, Key::ArrowDown);
        assert_eq!(selected(&harness).as_deref(), Some("a.mp4"));
        press(&mut harness, Key::ArrowUp);

        press(&mut harness, Key::Enter);
        assert_eq!(names(&harness), ["a.mp4", "b.mp4"]);
        assert!(harness.state().results.tab == Tab::Contents);
        assert_eq!(look(&harness, "a.mp4"), Look::Found, "the search stays on");

        click(&mut harness, "Found");
        assert_eq!(names(&harness), ["movies", "a.mp4", "b.mp4"]);
        assert_eq!(selected(&harness).as_deref(), Some("movies"));
        press(&mut harness, Key::Escape);
        assert!(!harness.state().results.search.is_on());
    }

    #[test]
    fn keys_in_the_search_box_are_only_for_its_text() {
        let mut harness = harness(sample(), Deleting::RecycleBinAndPermanent);
        double_click(&mut harness, "movies");
        click(&mut harness, "a.mp4");
        search(&mut harness, "b");
        tap_ctrl(&mut harness);
        click(&mut harness, "b.mp4");
        harness.key_press_modifiers(CTRL_HELD, Key::F);
        harness.run_steps(2);
        press(&mut harness, Key::End);
        for key in [Key::Plus, Key::Minus, Key::Num0, Key::Delete, Key::Backspace, Key::Backspace] {
            press(&mut harness, key);
        }
        harness.key_press_modifiers(Modifiers::SHIFT, Key::Delete);
        for key in [Key::C, Key::X, Key::V] {
            harness.key_press_modifiers(CTRL_HELD, key);
        }
        undo(&mut harness);
        assert_eq!(harness.state().clipboard.now(), None);
        let results = &harness.state().results;
        assert!(results.question.is_none());
        assert_eq!(results.name(results.folder), "movies");
        assert!(!results.treemap.zoomed_in());
        assert_eq!(picked(&harness), ["b.mp4"]);
    }

    #[test]
    fn found_items_are_picked_right_from_the_search_box() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        search(&mut harness, "mp4");
        ctrl_click(&mut harness, "a.mp4");
        assert_eq!(picked(&harness), ["a.mp4"]);
        let on_map = tile(&harness, "b.mp4").1.center();
        ctrl_click_at(&mut harness, on_map);
        assert_eq!(picked(&harness), ["a.mp4", "b.mp4"]);
        // Searching for something else keeps them.
        search(&mut harness, "zip");
        click(&mut harness, "backup.zip");
        assert_eq!(picked(&harness), ["a.mp4", "b.mp4", "backup.zip"]);
        press(&mut harness, Key::Escape);
        assert_eq!(picked(&harness).len(), 3);
    }

    #[test]
    fn the_search_box_is_emptied_with_its_button_and_kept_at_hand() {
        let mut harness = harness(sample(), Deleting::Off);
        click(&mut harness, "notes");
        assert!(harness.query_by_label("Clear search").is_none());
        search(&mut harness, "mp4");
        assert_eq!(harness.state().results.selected, None, "it may be out of sight");
        press(&mut harness, Key::Enter);
        click(&mut harness, "Clear search");
        assert!(!harness.state().results.search.is_on());
        harness.event(egui::Event::Text("zip".to_owned()));
        harness.run_steps(3);
        assert_eq!(names(&harness), ["backup.zip"]);
    }

    #[test]
    fn deleted_items_are_no_longer_found() {
        let mut harness = harness(sample(), Deleting::RecycleBin);
        search(&mut harness, "mp4");
        let (a, _) = tile(&harness, "a.mp4");
        harness.state_mut().results.running = Some(Running {
            items: vec![a],
            method: Method::RecycleBin,
            task: Task::spawn(&harness.ctx.clone(), || vec![Ok(())]),
        });
        for _ in 0..300 {
            if harness.state().results.running.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
        }
        harness.run_steps(2);
        assert_eq!(names(&harness), ["b.mp4"]);
        harness.get_by_label("1 found, 300 B");
    }

    #[test]
    fn searching_moves_nothing_and_fits_into_a_small_window() {
        for size in [vec2(1100.0, 700.0), vec2(720.0, 460.0)] {
            let mut harness = harness(sample(), Deleting::Off);
            harness.set_size(size);
            harness.run_steps(3);
            let places = |harness: &Harness<'_, State>| {
                let map = tile(harness, "backup.zip").1;
                (harness.get_by_label("File types").rect(), map)
            };
            let before = places(&harness);
            search(&mut harness, "mp4");
            assert_eq!(places(&harness), before);
            let map = harness.state().results.treemap.tiles().iter().map(|tile| tile.rect.x);
            let edge = map.fold(f64::MAX, f64::min) as f32;
            for label in ["Clear search", "Found", "Changed"] {
                let rect = harness.get_by_label(label).rect();
                assert!(rect.right() < edge, "{label}: {rect:?} {edge}");
            }
        }
    }

    #[test]
    fn every_column_sorts_both_ways() {
        let mut tree = sample();
        for (path, day) in [("a.mp4", 3), ("b.mp4", 1), ("backup.zip", 2), ("notes", 4)] {
            let files = tree.largest_files(ROOT, Metric::Logical, 10_000);
            let id = files.into_iter().find(|&id| *tree.name(id) == *path).unwrap();
            tree.set_modified(id, day * 86_400);
        }
        let mut harness = harness(tree, Deleting::Off);
        for (title, first, second) in [
            ("Name", ["backup.zip", "movies", "notes"], ["notes", "movies", "backup.zip"]),
            ("Changed", ["notes", "movies", "backup.zip"], ["backup.zip", "movies", "notes"]),
            ("Size", ["movies", "backup.zip", "notes"], ["notes", "backup.zip", "movies"]),
        ] {
            click(&mut harness, title);
            assert_eq!(names(&harness), first, "{title}");
            click(&mut harness, title);
            assert_eq!(names(&harness), second, "{title} again");
        }

        // Each list has its own order.
        click(&mut harness, "Largest files");
        assert_eq!(names(&harness), ["a.mp4", "backup.zip", "b.mp4", "notes"]);
        click(&mut harness, "Changed");
        assert_eq!(names(&harness), ["notes", "a.mp4", "backup.zip", "b.mp4"]);
        search(&mut harness, "b");
        assert_eq!(names(&harness), ["backup.zip", "b.mp4"]);
        click(&mut harness, "Changed");
        click(&mut harness, "Changed");
        assert_eq!(names(&harness), ["b.mp4", "backup.zip"]);
        search(&mut harness, "m");
        assert_eq!(names(&harness), ["b.mp4", "a.mp4", "movies"], "it stays for the next search");
        click(&mut harness, "Contents");
        assert_eq!(names(&harness), ["notes", "backup.zip", "movies"]);
    }

    #[test]
    fn file_types_sort_both_ways() {
        let mut harness = harness(sample(), Deleting::Off);
        click(&mut harness, "File types");
        let types = |harness: &Harness<'_, State>| {
            let types = harness.state().results.lists.types.as_ref().unwrap();
            types.1.iter().map(|entry| entry.extension.clone()).collect::<Vec<_>>()
        };
        assert_eq!(types(&harness), ["mp4", "zip", ""]);
        click(&mut harness, "Size");
        assert_eq!(types(&harness), ["", "zip", "mp4"]);
        click(&mut harness, "Type");
        assert_eq!(types(&harness), ["", "mp4", "zip"]);
        click(&mut harness, "Files");
        assert_eq!(types(&harness)[0], "mp4");
        click(&mut harness, "Files");
        assert_eq!(types(&harness)[2], "mp4");
    }
}
