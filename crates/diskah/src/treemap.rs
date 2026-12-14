use std::sync::Arc;

use diskah_core::treemap::{Content, Options, Rect as Area, Tile, layout};
use diskah_core::{
    Kind, Kinds, Metric, NodeId, Tree, extension, format_count, format_date, format_size,
};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Color32, FontId, Galley, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    vec2,
};

use crate::hidden;
use crate::theme::{self, Palette};

/// Files to stand out while the rest fades.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Highlight {
    Kind(Kind),
    Extension(String),
}

impl Highlight {
    fn matches(&self, tree: &Tree, tile: &Tile) -> bool {
        if tree.node(tile.node).is_hidden() {
            return false;
        }
        match self {
            Highlight::Kind(kind) => tile.kind == *kind,
            Highlight::Extension(wanted) => {
                tile.content == Content::Item && extension(tree.name(tile.node)) == *wanted
            }
        }
    }
}

/// What the treemap shows.
pub struct Scene<'a> {
    pub tree: &'a Tree,
    pub kinds: &'a Kinds,
    /// Changes whenever the tree does.
    pub revision: u32,
    pub folder: NodeId,
    pub metric: Metric,
    pub selected: Option<NodeId>,
    pub highlight: Option<&'a Highlight>,
}

/// The treemap widget. Remembers its layout, which is slow to compute for
/// folders with many files.
#[derive(Default)]
pub struct Treemap {
    key: Option<Key>,
    tiles: Vec<Tile>,
    /// The tile a click or context menu refers to.
    target: Option<NodeId>,
}

#[derive(PartialEq)]
struct Key {
    revision: u32,
    folder: NodeId,
    metric: Metric,
    rect: Rect,
}

impl Treemap {
    /// Draws the treemap into all remaining space. The returned item is the
    /// one last pointed at, which the response's clicks and menu apply to.
    pub fn show(&mut self, ui: &mut Ui, scene: &Scene<'_>) -> (Response, Option<NodeId>) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
        let palette = theme::palette(ui);
        self.arrange(scene, response.rect);

        painter.rect_filled(response.rect, 0.0, palette.folder[1]);
        for tile in &self.tiles {
            draw(&painter, palette, scene, tile);
        }

        let hovered = response.hover_pos().and_then(|pos| self.tile_at(pos)).copied();
        if let Some(tile) = hovered {
            painter.rect_stroke(
                to_screen(tile.rect),
                2.0,
                Stroke::new(2.0, palette.ink),
                StrokeKind::Inside,
            );
        }
        // While a context menu is open, keep its target.
        if !response.context_menu_opened() {
            self.target = hovered.map(|tile| tile.node);
        }
        if let Some(selected) = scene.selected {
            for tile in self
                .tiles
                .iter()
                .filter(|tile| tile.node == selected && tile.content == Content::Item)
            {
                let rect = to_screen(tile.rect);
                // Two tones, so it shows on any fill.
                painter.rect_stroke(
                    rect,
                    2.0,
                    Stroke::new(4.0, palette.surface),
                    StrokeKind::Inside,
                );
                painter.rect_stroke(rect, 2.0, Stroke::new(2.5, palette.ink), StrokeKind::Inside);
            }
        }
        let response = match hovered {
            Some(tile) => response.on_hover_ui_at_pointer(|ui| describe(ui, scene, &tile)),
            None => response,
        };
        (response, self.target)
    }

    fn arrange(&mut self, scene: &Scene<'_>, rect: Rect) {
        let key =
            Key { revision: scene.revision, folder: scene.folder, metric: scene.metric, rect };
        if self.key.as_ref() != Some(&key) {
            let area = Area { x: rect.left(), y: rect.top(), w: rect.width(), h: rect.height() };
            self.tiles = layout(
                scene.tree,
                scene.kinds,
                scene.folder,
                scene.metric,
                area,
                &Options::default(),
            );
            self.key = Some(key);
        }
    }

    /// The innermost tile, since contents come after their folder.
    fn tile_at(&self, pos: Pos2) -> Option<&Tile> {
        self.tiles.iter().rev().find(|tile| to_screen(tile.rect).contains(pos))
    }
}

fn to_screen(area: Area) -> Rect {
    Rect::from_min_size(Pos2::new(area.x, area.y), vec2(area.w, area.h))
}

fn draw(painter: &Painter, palette: &Palette, scene: &Scene<'_>, tile: &Tile) {
    let full = to_screen(tile.rect);
    // Half the gap on each side. Tiny tiles would vanish behind a full gap.
    let rect = full.shrink(if full.width().min(full.height()) > 8.0 { 1.0 } else { 0.4 });
    let rounding = if rect.width().min(rect.height()) > 14.0 { 2.0 } else { 0.0 };

    if tile.content == Content::Item && scene.tree.node(tile.node).is_dir() {
        painter.rect_filled(rect, rounding, palette.folder[usize::from(tile.depth % 2)]);
        if tile.header > 0.0 {
            let title = Rect::from_min_size(rect.min, vec2(rect.width(), tile.header));
            draw_title(painter, palette, scene, tile.node, title.shrink2(vec2(5.0, 0.0)));
        }
        return;
    }

    let mut fill = palette.kind(tile.kind);
    let faded = scene.highlight.is_some_and(|wanted| !wanted.matches(scene.tree, tile));
    if scene.tree.node(tile.node).is_hidden() {
        theme::fill_hidden(painter, palette, rect, rounding, faded);
        fill = palette.surface;
    } else {
        if faded {
            fill = fill.lerp_to_gamma(palette.surface, 0.82);
        } else if tile.content != Content::Item {
            // Set apart from single files.
            fill = fill.lerp_to_gamma(palette.surface, 0.5);
        }
        painter.rect_filled(rect, rounding, fill);
    }

    let space = rect.shrink2(vec2(5.0, 3.0));
    if !faded && space.width() >= 34.0 && space.height() >= 13.0 {
        let ink = theme::ink_on(fill);
        let (name, weight) = match tile.content {
            Content::Item => (
                scene.tree.name(tile.node).to_string_lossy(),
                scene.tree.node(tile.node).weight(scene.metric),
            ),
            Content::Rest { items, weight } => (small_items(items).into(), weight),
        };
        let label = one_line(painter, &name, 11.5, ink, space.width());
        let below = space.min + vec2(0.0, label.size().y);
        painter.galley(space.min, label, ink);
        if space.height() >= 30.0 {
            let size = one_line(painter, &format_size(weight), 11.0, ink, space.width());
            painter.galley(below, size, ink);
        }
    }
}

/// Folder name on the left and, if there is room, its size on the right.
fn draw_title(painter: &Painter, palette: &Palette, scene: &Scene<'_>, id: NodeId, rect: Rect) {
    let mut room = rect.width();
    if room > 150.0 {
        let size = format_size(scene.tree.node(id).weight(scene.metric));
        let size = one_line(painter, &size, 11.0, palette.ink_soft, room);
        let pos = Pos2::new(rect.right() - size.size().x, rect.center().y - size.size().y / 2.0);
        room -= size.size().x + 8.0;
        painter.galley(pos, size, palette.ink_soft);
    }
    let name = scene.tree.name(id).to_string_lossy();
    let name = one_line(painter, &name, 11.5, palette.ink, room);
    let pos = Pos2::new(rect.left(), rect.center().y - name.size().y / 2.0);
    painter.galley(pos, name, palette.ink);
}

/// Text cut off with an ellipsis at `width`.
fn one_line(painter: &Painter, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let font = FontId::proportional(size);
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}

fn small_items(count: u32) -> String {
    match count {
        1 => "1 small item".to_owned(),
        _ => format!("{} small items", format_count(count.into())),
    }
}

/// Hover text.
fn describe(ui: &mut Ui, scene: &Scene<'_>, tile: &Tile) {
    ui.set_max_width(360.0);
    let (tree, node) = (scene.tree, scene.tree.node(tile.node));
    let path = tree.path(tile.node);
    let (title, weight, folder) = match tile.content {
        Content::Item => {
            let name = tree.name(tile.node).to_string_lossy().into_owned();
            (name, node.weight(scene.metric), path.parent())
        }
        Content::Rest { items, weight } => (small_items(items), weight, Some(path.as_path())),
    };
    ui.strong(title);

    let total = tree.node(scene.folder).weight(scene.metric).max(1);
    let mut facts =
        format!("{}  ·  {:.1}%", format_size(weight), weight as f64 / total as f64 * 100.0);
    if tile.content == Content::Item && !node.is_hidden() {
        if node.is_dir() {
            facts += &format!("  ·  {} files", format_count(node.files.into()));
        } else if node.modified > 0 {
            facts += &format!("  ·  changed {}", format_date(node.modified));
        }
    }
    ui.label(facts);
    if node.is_hidden() {
        ui.label(egui::RichText::new(hidden::explain(tree, tile.node)).small().weak());
    } else if let Some(folder) = folder {
        ui.add(egui::Label::new(egui::RichText::new(folder.display().to_string()).small().weak()));
    }
}
