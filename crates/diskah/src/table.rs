//! What the tables next to the map are made of.

use diskah_core::{Flags, Kind, NodeId, Tree};
use eframe::egui::{
    self, Align, Align2, CornerRadius, Label, Layout, Rect, RichText, Sense, Shape, Stroke, Ui,
    vec2,
};
use egui_extras::{TableBuilder, TableRow};

use crate::home::usage_bar;
use crate::theme;

pub const ROW_HEIGHT: f32 = 24.0;
pub const HEADER_HEIGHT: f32 = 22.0;

pub fn table(ui: &mut Ui, salt: usize) -> TableBuilder<'_> {
    TableBuilder::new(ui)
        .id_salt(salt)
        .striped(false)
        .sense(Sense::click())
        .auto_shrink(false)
        .cell_layout(Layout::left_to_right(Align::Center))
}

/// The title of a column, and what a click on it sorts by.
pub struct Title<T> {
    pub text: &'static str,
    pub by: T,
    pub hint: &'static str,
    pub align: Align,
}

/// Returns the column to sort by if one was clicked. `sorted` is the current
/// one, and whether it runs from high to low.
pub fn header<T: Copy + PartialEq>(
    mut row: TableRow<'_, '_>,
    titles: &[Title<T>],
    sorted: (T, bool),
) -> Option<T> {
    let mut clicked = None;
    // Two columns can stand for the same order, like a size and its share.
    let active = titles.iter().position(|title| title.by == sorted.0);
    for (i, title) in titles.iter().enumerate() {
        let is_active = active == Some(i);
        let contents = |ui: &mut Ui| {
            let palette = theme::palette(ui);
            let hovered = ui.rect_contains_pointer(ui.max_rect());
            let color = if is_active || hovered { palette.ink } else { palette.ink_soft };
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add(Label::new(RichText::new(title.text).small().color(color)).extend());
            if is_active {
                let (rect, _) = ui.allocate_exact_size(vec2(7.0, 5.0), Sense::hover());
                let (base, tip) = match sorted.1 {
                    true => (rect.top(), rect.bottom()),
                    false => (rect.bottom(), rect.top()),
                };
                let points = [(rect.left(), base), (rect.right(), base), (rect.center().x, tip)];
                let points = points.map(|(x, y)| egui::pos2(x, y)).to_vec();
                ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
        };
        let (_, response) = row.col(|ui| match title.align {
            Align::Max => {
                ui.with_layout(Layout::right_to_left(Align::Center), contents);
            }
            _ => contents(ui),
        });
        if response.on_hover_text(title.hint).clicked() {
            clicked = Some(title.by);
        }
    }
    clicked
}

pub fn number(ui: &mut Ui, text: impl Into<egui::WidgetText>) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(text));
}

/// Percentage and bar.
pub fn share_cell(ui: &mut Ui, weight: u64, total: u64) {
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

/// How an item relates to the ones picked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Picked,
    /// It is in a picked folder.
    Included,
    /// Something in this folder is picked.
    Partly,
}

/// Icon and name, or a mark in place of the icon. What is special about the
/// item goes before its name, where it cannot be cut off.
pub fn name_cell(
    ui: &mut Ui,
    tree: &Tree,
    id: NodeId,
    mark: Option<Mark>,
    remark: Option<&'static str>,
) {
    let node = tree.node(id);
    let name = tree.name(id);
    if let Some(mark) = mark {
        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        let (palette, center) = (theme::palette(ui), rect.center());
        match mark {
            Mark::Picked => theme::tick(ui.painter(), center, 7.5, palette.accent),
            Mark::Included => {
                let faded = palette.surface.lerp_to_gamma(palette.accent, 0.45);
                theme::tick(ui.painter(), center, 7.5, faded);
            }
            Mark::Partly => {
                ui.painter().circle_stroke(center, 6.5, Stroke::new(1.5, palette.accent));
                ui.painter().circle_filled(center, 3.0, palette.accent);
            }
        }
    } else if node.is_hidden() {
        let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        let mark = Rect::from_center_size(rect.center(), vec2(12.0, 12.0));
        theme::fill_hidden(ui.painter(), theme::palette(ui), mark, 2.0, false);
    } else if node.is_dir() {
        folder_icon(ui);
    } else {
        swatch(ui, Kind::of(name));
    }
    let special = [
        (Flags::LINK, "link"),
        (Flags::UNREADABLE, "no access"),
        (Flags::ONLINE_ONLY, "online-only"),
        (Flags::EXTRA_LINK, "counted elsewhere"),
    ]
    .into_iter()
    .find(|&(flag, _)| node.flags.contains(flag));
    for remark in remark.into_iter().chain(special.map(|(_, remark)| remark)) {
        ui.label(RichText::new(remark).small().weak());
    }
    ui.add(Label::new(name.to_string_lossy()).truncate());
}

pub fn swatch(ui: &mut Ui, kind: Kind) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let mark = Rect::from_center_size(rect.center(), vec2(10.0, 10.0));
    ui.painter().rect_filled(mark, CornerRadius::same(2), theme::palette(ui).kind(kind));
}

pub fn folder_icon(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let color = theme::palette(ui).ink_soft;
    let body = Rect::from_min_max(rect.min + vec2(0.5, 3.5), rect.max - vec2(0.5, 1.5));
    let tab = Rect::from_min_size(rect.min + vec2(0.5, 1.5), vec2(6.0, 4.0));
    ui.painter().rect_filled(tab, CornerRadius::same(1), color);
    ui.painter().rect_filled(body, CornerRadius::same(2), color);
}
