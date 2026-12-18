use std::cmp::Reverse;
use std::path::PathBuf;

use diskah_core::treemap::View;
use diskah_core::{
    Flags, Kind, KindTotal, Kinds, Metric, NodeId, ROOT, Scan, Tree, format_count, format_size,
    totals_by_extension,
};
use eframe::egui::{
    self, Align, Align2, CornerRadius, Key, Label, Layout, Modifiers, Panel, Rect, RichText, Sense,
    Ui, vec2,
};
use egui_extras::{Column, TableBuilder};

use crate::app::top_bar;
use crate::delete::{self, Method, Owner};
use crate::hidden;
use crate::home::usage_bar;
use crate::settings::{Deleting, Settings};
use crate::shell;
use crate::task::Task;
use crate::theme;
use crate::treemap::{Highlight, Scene, Treemap};

const LARGEST: usize = 500;
const ROW_HEIGHT: f32 = 24.0;

/// Reasons to leave the results screen.
pub enum Exit {
    Home,
    Rescan(PathBuf),
    OpenSettings,
}

/// Something the user asked for, from a button, key, click or menu.
enum Action {
    Select(NodeId),
    Enter(NodeId),
    Up,
    Open(NodeId),
    Reveal(NodeId),
    CopyPath(NodeId),
    AskToDelete(NodeId, Method),
    Delete(NodeId, Method),
    Leave(Exit),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Contents,
    LargestFiles,
    FileTypes,
}

/// A question waiting for an answer before anything is deleted.
struct Question {
    id: NodeId,
    method: Method,
    /// Ticked by hand before a permanent deletion.
    understood: bool,
}

struct Running {
    id: NodeId,
    method: Method,
    task: Task<Result<(), String>>,
}

/// The finished scan: a table on the left and the treemap on the right.
pub struct Results {
    scan: Scan,
    kinds: Kinds,
    /// Counts changes to the tree, to know when cached lists are outdated.
    revision: u32,
    folder: NodeId,
    selected: Option<NodeId>,
    scroll_to_selected: bool,
    highlight: Option<Highlight>,
    tab: Tab,
    lists: Lists,
    treemap: Treemap,
    question: Option<Question>,
    running: Option<Running>,
    notice: Option<(String, bool)>,
}

/// Table contents, recomputed only when what they depend on changes.
#[derive(Default)]
struct Lists {
    items: Option<(ListKey, Vec<NodeId>)>,
    types: Option<(ListKey, Vec<KindTotal>)>,
}

type ListKey = (u32, NodeId, Metric, bool);

impl Results {
    /// Takes a moment for big scans, so not for the UI thread.
    pub fn new(scan: Scan) -> Self {
        Self {
            kinds: Kinds::new(&scan.tree),
            scan,
            revision: 0,
            folder: ROOT,
            selected: None,
            scroll_to_selected: false,
            highlight: None,
            tab: Tab::Contents,
            lists: Lists::default(),
            treemap: Treemap::default(),
            question: None,
            running: None,
            notice: None,
        }
    }

    pub fn files(&self) -> u64 {
        self.scan.tree.node(ROOT).files.into()
    }

    pub fn show(&mut self, ui: &mut Ui, settings: &Settings) -> Option<Exit> {
        self.finish_deletion();
        self.refresh_lists(settings.metric);

        let mut actions = Vec::new();
        if self.question.is_none() && self.running.is_none() {
            self.keyboard(ui, settings, &mut actions);
        }
        self.navigation(ui, settings, &mut actions);
        self.status(ui);
        self.table_panel(ui, settings, &mut actions);
        self.treemap_panel(ui, settings, &mut actions);
        self.deletion_dialog(ui, settings, &mut actions);

        let mut exit = None;
        for action in actions {
            exit = self.perform(ui.ctx(), action).or(exit);
        }
        exit
    }

    fn perform(&mut self, ctx: &egui::Context, action: Action) -> Option<Exit> {
        let tree = &self.scan.tree;
        match action {
            Action::Select(id) => {
                self.selected = Some(id);
                self.notice = None;
            }
            Action::Enter(id) => {
                let folder = if tree.node(id).is_dir() { id } else { tree.node(id).parent };
                self.selected = None;
                if folder != id {
                    // A file: show it among its neighbours.
                    self.selected = Some(id);
                    self.tab = Tab::Contents;
                    self.scroll_to_selected = true;
                }
                self.folder = folder;
            }
            Action::Up => {
                if self.folder != ROOT {
                    self.selected = Some(self.folder);
                    self.scroll_to_selected = true;
                    self.folder = tree.node(self.folder).parent;
                }
            }
            Action::Open(id) => self.report(shell::open(&tree.path(id))),
            Action::Reveal(id) => self.report(shell::reveal(&tree.path(id))),
            Action::CopyPath(id) => ctx.copy_text(tree.path(id).display().to_string()),
            Action::AskToDelete(id, method) => {
                self.notice = None;
                self.question = Some(Question { id, method, understood: false });
            }
            Action::Delete(id, method) => {
                let (path, owner) = (tree.path(id), Owner::current());
                let task = Task::spawn(ctx, move || delete::delete(&path, method, owner));
                self.question = None;
                self.running = Some(Running { id, method, task });
            }
            Action::Leave(exit) => return Some(exit),
        }
        None
    }

    fn report(&mut self, result: std::io::Result<()>) {
        if let Err(error) = result {
            self.notice = Some((error.to_string(), true));
        }
    }

    fn finish_deletion(&mut self) {
        let Some(running) = &self.running else { return };
        let Some(result) = running.task.poll() else { return };
        let (id, method) = (running.id, running.method);
        self.running = None;

        let tree = &mut self.scan.tree;
        let name = tree.name(id).to_string_lossy().into_owned();
        let size = format_size(tree.node(id).allocated);
        match result {
            Ok(()) => {
                if tree.ancestors(self.folder).any(|folder| folder == id) {
                    self.folder = tree.node(id).parent;
                }
                tree.remove(id);
                self.revision += 1;
                self.selected = None;
                let text = match method {
                    Method::RecycleBin => {
                        format!("Moved “{name}” to the Recycle Bin. Empty the bin to free {size}.")
                    }
                    Method::Permanent => format!("Deleted “{name}” ({size})."),
                };
                self.notice = Some((text, false));
            }
            Err(error) => {
                let hint = if tree.node(id).is_dir() && method == Method::Permanent {
                    " Some of it may be gone already. Rescan to see what is left."
                } else {
                    ""
                };
                self.notice = Some((format!("Could not delete “{name}”: {error}{hint}"), true));
            }
        }
    }

    fn refresh_lists(&mut self, metric: Metric) {
        let key = (self.revision, self.folder, metric, self.tab == Tab::LargestFiles);
        let tree = &self.scan.tree;
        if self.tab == Tab::FileTypes {
            if self.lists.types.as_ref().is_none_or(|(old, _)| *old != key) {
                self.lists.types = Some((key, totals_by_extension(tree, self.folder, metric)));
            }
        } else if self.lists.items.as_ref().is_none_or(|(old, _)| *old != key) {
            let items = if self.tab == Tab::LargestFiles {
                tree.largest_files(self.folder, metric, LARGEST)
            } else {
                let mut items: Vec<NodeId> = tree.children(self.folder).collect();
                items.sort_by_cached_key(|&id| {
                    (Reverse(tree.node(id).weight(metric)), tree.name(id).to_ascii_lowercase())
                });
                items
            };
            self.lists.items = Some((key, items));
        }
    }

    fn items(&self) -> &[NodeId] {
        self.lists.items.as_ref().map_or(&[], |(_, items)| items)
    }

    /// The row of the selected item, or of the folder it is somewhere in.
    fn selected_row(&self) -> Option<NodeId> {
        let tree = &self.scan.tree;
        let selected = self.selected?;
        if self.tab == Tab::LargestFiles {
            return Some(selected);
        }
        tree.ancestors(selected).find(|&id| id != ROOT && tree.node(id).parent == self.folder)
    }

    fn keyboard(&mut self, ui: &Ui, settings: &Settings, actions: &mut Vec<Action>) {
        // Leave keys alone while a menu or the settings are open.
        if egui::Popup::is_any_open(ui.ctx())
            || ui.memory(|memory| memory.top_modal_layer()).is_some()
        {
            return;
        }
        let pressed = |modifiers, key| ui.ctx().input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::NONE, Key::Backspace) || pressed(Modifiers::ALT, Key::ArrowLeft) {
            actions.push(Action::Up);
        }
        if pressed(Modifiers::NONE, Key::F5) {
            actions.push(Action::Leave(Exit::Rescan(self.scan.tree.root_path().to_owned())));
        }
        if let Some(id) = self.selected {
            if pressed(Modifiers::SHIFT, Key::Delete) {
                if settings.deleting == Deleting::RecycleBinAndPermanent
                    && self.refusal(id).is_none()
                {
                    actions.push(Action::AskToDelete(id, Method::Permanent));
                }
            } else if pressed(Modifiers::NONE, Key::Delete)
                && settings.deleting != Deleting::Off
                && self.refusal(id).is_none()
            {
                actions.push(Action::AskToDelete(id, Method::RecycleBin));
            }
            if pressed(Modifiers::NONE, Key::Enter) {
                actions.push(Action::Enter(id));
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
        if self.tab == Tab::FileTypes {
            return;
        }
        let step = i32::from(pressed(Modifiers::NONE, Key::ArrowDown))
            - i32::from(pressed(Modifiers::NONE, Key::ArrowUp));
        if step != 0 && !self.items().is_empty() {
            let selected = self.selected_row();
            let current = self.items().iter().position(|&id| Some(id) == selected);
            let last = self.items().len() - 1;
            let next = match current {
                Some(row) if step > 0 => (row + 1).min(last),
                Some(row) => row.saturating_sub(1),
                None => 0,
            };
            actions.push(Action::Select(self.items()[next]));
            self.scroll_to_selected = true;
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
                if ui.button("Rescan").on_hover_text("F5").clicked() {
                    right.push(Action::Leave(Exit::Rescan(tree.root_path().to_owned())));
                }
                let total = tree.node(self.folder).weight(settings.metric);
                ui.strong(format_size(total));
            },
        );
        actions.extend(left.into_iter().chain(right));
    }

    fn status(&self, ui: &mut Ui) {
        let palette = theme::palette(ui);
        let frame =
            egui::Frame::new().fill(palette.surface).inner_margin(egui::Margin::symmetric(12, 6));
        Panel::bottom("status").frame(frame).show(ui, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let root = self.scan.tree.node(ROOT);
                let summary = format!(
                    "{} files, scanned in {:.1} s",
                    format_count(root.files.into()),
                    self.scan.elapsed.as_secs_f32()
                );
                ui.label(RichText::new(summary).small().color(palette.ink_soft));
                self.unreadable_folders(ui);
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
            });
        });
    }

    /// Says what the scan could not see, so totals are not mistaken for all.
    fn unreadable_folders(&self, ui: &mut Ui) {
        let unreadable = self.scan.unreadable.len();
        if unreadable == 0 {
            return;
        }
        let folders = match unreadable {
            1 => "1 folder could not be read".to_owned(),
            n => format!("{} folders could not be read", format_count(n as u64)),
        };
        let label = ui.add(Label::new(RichText::new(folders).small()).sense(Sense::hover()));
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
            ui.label("Running diskah as administrator may show more.");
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

    fn table_panel(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        let frame = egui::Frame::new()
            .fill(theme::palette(ui).surface)
            .inner_margin(egui::Margin { left: 12, right: 8, top: 4, bottom: 0 });
        Panel::left("table").frame(frame).default_size(430.0).min_size(300.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Contents, "Contents");
                ui.selectable_value(&mut self.tab, Tab::LargestFiles, "Largest files");
                ui.selectable_value(&mut self.tab, Tab::FileTypes, "File types");
            });
            ui.add_space(2.0);
            self.refresh_lists(settings.metric);
            if self.tab == Tab::FileTypes {
                self.types_table(ui);
            } else {
                self.items_table(ui, settings, actions);
            }
        });
    }

    fn items_table(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        let tree = &self.scan.tree;
        let items = self.lists.items.as_ref().map_or(&[][..], |(_, items)| items);
        if items.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| ui.weak("Nothing here."));
            return;
        }
        let total = tree.node(self.folder).weight(settings.metric);
        let selected = self.selected_row();
        let scroll_to = std::mem::take(&mut self.scroll_to_selected)
            .then(|| items.iter().position(|&id| Some(id) == selected))
            .flatten();

        let mut table = table(ui, self.tab as usize)
            .column(Column::remainder().at_least(120.0).clip(true))
            .column(Column::exact(72.0))
            .column(Column::exact(84.0));
        if let Some(row) = scroll_to {
            table = table.scroll_to_row(row, None);
        }
        table.header(22.0, header(["Name", "Size", "Share"])).body(|body| {
            body.rows(ROW_HEIGHT, items.len(), |mut row| {
                let id = items[row.index()];
                let weight = tree.node(id).weight(settings.metric);
                row.set_selected(selected == Some(id));
                row.col(|ui| name_cell(ui, tree, id));
                row.col(|ui| number(ui, format_size(weight)));
                row.col(|ui| share_cell(ui, weight, total));

                let response = row.response();
                if response.clicked() || response.secondary_clicked() {
                    actions.push(Action::Select(id));
                }
                if response.double_clicked() {
                    actions.push(Action::Enter(id));
                }
                response.context_menu(|ui| self.menu(ui, settings, id, actions));
                if tree.node(id).is_hidden() {
                    response.on_hover_text(hidden::explain(tree, id));
                } else if self.tab == Tab::LargestFiles {
                    response.on_hover_text(tree.path(id).display().to_string());
                }
            });
        });
    }

    fn types_table(&mut self, ui: &mut Ui) {
        let types = self.lists.types.as_ref().map_or(&[][..], |(_, types)| types);
        let total = types.iter().map(|t| t.weight).sum();
        let highlight = &mut self.highlight;
        table(ui, self.tab as usize)
            .column(Column::remainder().at_least(90.0).clip(true))
            .column(Column::exact(72.0))
            .column(Column::exact(72.0))
            .column(Column::exact(84.0))
            .header(22.0, header(["Type", "Files", "Size", "Share"]))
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
            let scene = Scene {
                tree: &self.scan.tree,
                kinds: &self.kinds,
                revision: self.revision,
                folder: self.folder,
                metric: settings.metric,
                selected: self.selected,
                highlight: self.highlight.as_ref(),
            };
            let (response, target) = self.treemap.show(ui, &scene);
            let Some(id) = target.map(|tile| tile.node) else { return };
            if response.clicked() || response.secondary_clicked() {
                actions.push(Action::Select(id));
                self.scroll_to_selected = true;
            }
            if response.double_clicked() {
                actions.push(Action::Enter(id));
            }
            response.context_menu(|ui| self.menu(ui, settings, id, actions));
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

    fn refusal(&self, id: NodeId) -> Option<&'static str> {
        let node = self.scan.tree.node(id);
        if id == ROOT {
            Some("This is the folder being shown.")
        } else if node.is_hidden() {
            Some("This is not a file or folder.")
        } else if node.flags.contains(Flags::LINK) {
            Some("This is a link to somewhere else.")
        } else {
            delete::refusal(&self.scan.tree.path(id))
        }
    }

    fn menu(&self, ui: &mut Ui, settings: &Settings, id: NodeId, actions: &mut Vec<Action>) {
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
        item(ui, "Show in Explorer", Action::Reveal(id));
        item(ui, "Copy path", Action::CopyPath(id));
        if settings.deleting == Deleting::Off {
            return;
        }
        ui.separator();
        if let Some(reason) = self.refusal(id) {
            ui.add_enabled(false, egui::Button::new("Cannot be deleted here"))
                .on_disabled_hover_text(reason);
            return;
        }
        item(ui, "Move to Recycle Bin…", Action::AskToDelete(id, Method::RecycleBin));
        if settings.deleting == Deleting::RecycleBinAndPermanent {
            item(ui, "Delete permanently…", Action::AskToDelete(id, Method::Permanent));
        }
    }

    fn deletion_dialog(&mut self, ui: &mut Ui, settings: &Settings, actions: &mut Vec<Action>) {
        if let Some(running) = &self.running {
            theme::modal(ui.ctx(), "deleting").show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let name = self.scan.tree.name(running.id).to_string_lossy();
                    ui.label(format!("Deleting “{name}”…"));
                });
            });
            return;
        }
        let Some(question) = &mut self.question else { return };
        let (id, method) = (question.id, question.method);
        let (tree, palette) = (&self.scan.tree, theme::palette(ui));
        let (node, path) = (tree.node(id), tree.path(id));
        let permanent = method == Method::Permanent;

        let response = theme::modal(ui.ctx(), "delete").show(ui.ctx(), |ui| {
            ui.set_width(420.0);
            ui.heading(if permanent { "Delete permanently?" } else { "Move to the Recycle Bin?" });
            ui.add_space(8.0);
            ui.add(Label::new(RichText::new(path.display().to_string()).strong()).wrap());
            let size = format_size(node.weight(settings.metric));
            ui.label(match node.is_dir() {
                true => format!("{size}, {} files", format_count(node.files.into())),
                false => size,
            });
            if delete::is_synced(&path) {
                ui.add_space(8.0);
                ui.label(
                    "This is synced with OneDrive. It will also be deleted from OneDrive and \
                     from your other devices.",
                );
            }
            if permanent {
                ui.add_space(8.0);
                ui.checkbox(&mut question.understood, "I understand this cannot be undone");
            }
            ui.add_space(14.0);
            let mut cancelled = false;
            ui.horizontal(|ui| {
                let (label, fill) = match permanent {
                    true => ("Delete permanently", palette.danger),
                    false => ("Move to Recycle Bin", palette.accent),
                };
                let button = egui::Button::new(RichText::new(label).color(theme::ink_on(fill)));
                let allowed = !permanent || question.understood;
                if ui.add_enabled(allowed, button.fill(fill)).clicked() {
                    actions.push(Action::Delete(id, method));
                }
                cancelled = ui.button("Cancel").clicked();
            });
            cancelled
        });
        if response.inner || response.should_close() {
            self.question = None;
        }
    }
}

fn table(ui: &mut Ui, salt: usize) -> TableBuilder<'_> {
    TableBuilder::new(ui)
        .id_salt(salt)
        .striped(false)
        .sense(Sense::click())
        .auto_shrink(false)
        .cell_layout(Layout::left_to_right(Align::Center))
}

/// Column titles: the first on the left, numbers on the right.
fn header<const N: usize>(titles: [&'static str; N]) -> impl FnOnce(egui_extras::TableRow<'_, '_>) {
    move |mut row| {
        for (i, title) in titles.into_iter().enumerate() {
            row.col(|ui| {
                let title = RichText::new(title).small().weak();
                if i == 0 || i == N - 1 {
                    ui.label(title);
                } else {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(title));
                }
            });
        }
    }
}

fn number(ui: &mut Ui, text: String) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(text));
}

/// Percentage and bar.
fn share_cell(ui: &mut Ui, weight: u64, total: u64) {
    let share = if total == 0 { 0.0 } else { weight as f32 / total as f32 };
    let (rect, _) = ui.allocate_exact_size(vec2(32.0, ROW_HEIGHT), Sense::hover());
    let text = if share > 0.0 && share < 0.01 {
        "<1%".to_owned()
    } else {
        format!("{:.0}%", share * 100.0)
    };
    let font = egui::TextStyle::Small.resolve(ui.style());
    let color = theme::palette(ui).ink_soft;
    ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, text, font, color);
    usage_bar(ui, share, 5.0);
}

fn name_cell(ui: &mut Ui, tree: &Tree, id: NodeId) {
    let node = tree.node(id);
    let name = tree.name(id);
    if node.is_hidden() {
        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        let mark = Rect::from_center_size(rect.center(), vec2(12.0, 12.0));
        theme::fill_hidden(ui.painter(), theme::palette(ui), mark, 2.0, false);
    } else if node.is_dir() {
        folder_icon(ui);
    } else {
        swatch(ui, Kind::of(name));
    }
    let remark = [
        (Flags::LINK, "link"),
        (Flags::UNREADABLE, "no access"),
        (Flags::ONLINE_ONLY, "online-only"),
        (Flags::EXTRA_LINK, "counted elsewhere"),
    ]
    .into_iter()
    .find(|&(flag, _)| node.flags.contains(flag));
    if let Some((_, remark)) = remark {
        ui.label(RichText::new(remark).small().weak());
    }
    ui.add(Label::new(name.to_string_lossy()).truncate());
}

fn swatch(ui: &mut Ui, kind: Kind) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let mark = Rect::from_center_size(rect.center(), vec2(10.0, 10.0));
    ui.painter().rect_filled(mark, CornerRadius::same(2), theme::palette(ui).kind(kind));
}

fn folder_icon(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let color = theme::palette(ui).ink_soft;
    let body = Rect::from_min_max(rect.min + vec2(0.5, 3.5), rect.max - vec2(0.5, 1.5));
    let tab = Rect::from_min_size(rect.min + vec2(0.5, 1.5), vec2(6.0, 4.0));
    ui.painter().rect_filled(tab, CornerRadius::same(1), color);
    ui.painter().rect_filled(body, CornerRadius::same(2), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use diskah_core::treemap::Content;
    use diskah_core::{Hidden, HiddenSpace};
    use eframe::egui::{PointerButton, pos2};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    struct State {
        results: Results,
        settings: Settings,
    }

    fn harness(tree: Tree, deleting: Deleting) -> Harness<'static, State> {
        let scan =
            Scan { tree, elapsed: Duration::from_secs(1), unreadable: Vec::new(), folder_lists: 0 };
        let state = State {
            results: Results::new(scan),
            settings: Settings { deleting, ..Settings::default() },
        };
        let mut harness = Harness::builder().with_size([1100.0, 700.0]).build_ui_state(
            |ui, state: &mut State| {
                state.results.show(ui, &state.settings);
            },
            state,
        );
        theme::install(&harness.ctx);
        harness.run_steps(3);
        harness
    }

    fn sample() -> Tree {
        Tree::from_files(
            PathBuf::from(r"D:\stuff"),
            &[("movies/a.mp4", 600), ("movies/b.mp4", 300), ("backup.zip", 400), ("notes", 50)],
        )
    }

    fn names(harness: &Harness<'_, State>) -> Vec<String> {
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
        for action in ["Open", "Show in Explorer", "Copy path", "Move to Recycle Bin…"] {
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
            assert!(harness.query_by_label("Show in Explorer").is_some());
            assert_eq!(harness.query_by_label("Move to Recycle Bin…").is_some(), bin);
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
}
