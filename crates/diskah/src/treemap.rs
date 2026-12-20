use std::collections::HashSet;
use std::sync::Arc;

use diskah_core::treemap::{Content, Map, Options, Rect as Area, Tile, View};
use diskah_core::{
    Kind, Kinds, Matches, Metric, NodeId, Tree, extension, format_count, format_date, format_size,
};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Color32, CursorIcon, FontId, Galley, Painter, PointerButton, Pos2, Rangef, Rect,
    Response, Sense, Stroke, StrokeKind, Ui, vec2,
};

use crate::sys::hidden;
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
    /// Several items to be deleted together.
    pub picked: &'a [NodeId],
    /// Everything shown is part of a picked folder.
    pub inside_picked: bool,
    pub highlight: Option<&'a Highlight>,
    pub lit: Option<Lit<'a>>,
}

/// What lights up while everything else fades, like what the search found.
#[derive(Clone, Copy)]
pub struct Lit<'a> {
    pub items: &'a Matches,
    /// Differs from that of anything else that was lit up before.
    pub key: (Reason, u32),
}

/// Why something lights up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Searched,
    Grown,
    Duplicate,
}

impl Reason {
    /// For small items that can only be seen from closer up.
    fn explain(self) -> &'static str {
        match self {
            Self::Searched => "Some of what you search for is here.",
            Self::Grown => "Some of what has grown is here.",
            Self::Duplicate => "Some of these are there twice.",
        }
    }
}

/// How much a tile stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Normal,
    /// Not what is highlighted or lit up.
    Faded,
    /// What is searched for, or lit up for another [`Reason`].
    Found,
}

impl Scene<'_> {
    fn look(&self, tile: &Tile) -> Look {
        let (tree, id) = (self.tree, tile.node);
        if tile.content == Content::Item && tree.node(id).is_dir() {
            return match self.lit {
                Some(Lit { items, .. }) if items.is_match(id) => Look::Found,
                Some(Lit { items, .. }) if !items.includes(id) && !items.any_in(id) => Look::Faded,
                _ => Look::Normal,
            };
        }
        let highlighted = self.highlight.is_none_or(|wanted| wanted.matches(tree, tile));
        match self.lit {
            Some(lit) if highlighted && self.is_found(lit.items, tile) => Look::Found,
            None if highlighted => Look::Normal,
            _ => Look::Faded,
        }
    }

    /// Whether this file, or any of these small items, is or has a match.
    fn is_found(&self, matches: &Matches, tile: &Tile) -> bool {
        let id = tile.node;
        match tile.content {
            Content::Item => matches.includes(id),
            Content::Rest { largest, .. } => {
                let is_small = |id| (1..=largest).contains(&self.tree.node(id).weight(self.metric));
                let mut items = self.tree.children(id).filter(|&id| is_small(id));
                matches.includes(id)
                    || matches.any_in(id)
                        && items.any(|id| matches.is_match(id) || matches.any_in(id))
            }
        }
    }
}

/// The treemap widget. Remembers its layout, which is slow to compute for
/// folders with many files.
#[derive(Default)]
pub struct Treemap {
    key: Option<Key>,
    tiles: Vec<Tile>,
    /// One for each tile, and the highlight and lit items they are for.
    looks: Vec<Look>,
    wanted: (Option<Highlight>, Option<(Reason, u32)>),
    /// The tile a click or context menu refers to.
    target: Option<Tile>,
    view: View,
    /// Where the view is on its way to.
    goal: Option<View>,
    /// Zooming asked for by a button or key since the last frame.
    steps: Option<f64>,
}

#[derive(PartialEq)]
struct Key {
    revision: u32,
    folder: NodeId,
    metric: Metric,
    window: Rect,
    view: View,
}

impl Treemap {
    /// Draws the treemap into all remaining space. The returned tile is the
    /// one last pointed at, which the response's clicks and menu apply to.
    pub fn show(&mut self, ui: &mut Ui, scene: &Scene<'_>) -> (Response, Option<Tile>) {
        let (mut response, painter) =
            ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let window = response.rect;
        let palette = theme::palette(ui);
        self.arrange(ui, &response, scene);

        painter.rect_filled(window, 0.0, palette.folder[1]);
        let tiles = || self.tiles.iter().zip(self.looks.iter().copied());
        let stuck: Vec<(&Tile, Look, Rect)> = tiles()
            .filter_map(|(tile, look)| Some((tile, look, self.stuck_title(tile, window)?)))
            .collect();
        for (tile, look) in tiles() {
            // Labels keep clear of the titles drawn on top of them.
            let rect = to_screen(tile.rect, window);
            let covered = stuck
                .iter()
                .map(|(.., strip)| strip.intersect(rect))
                .filter(|covered| covered.is_positive())
                .map(|covered| covered.bottom());
            let top = covered.fold(window.top(), f32::max);
            draw(&painter, palette, scene, window.with_min_y(top), rect, tile, look);
        }
        for (i, (tile, look, strip)) in stuck.iter().enumerate() {
            painter.rect_filled(*strip, 0.0, folder_fill(palette, tile, *look));
            let inner = stuck[i + 1..].iter().map(|(.., inner)| *inner);
            let room = uncovered(*strip, inner).shrink2(vec2(5.0, 0.0));
            if room.width() >= 24.0 {
                draw_title(&painter, palette, scene, tile.node, *look, room);
            }
        }

        self.draw_picked(&painter, palette, scene, window);

        let moving = response.dragged() && self.zoomed_in();
        if moving {
            ui.set_cursor_icon(CursorIcon::Grabbing);
        }
        let hovered = response
            .hover_pos()
            .filter(|_| !moving)
            .and_then(|pos| self.tile_at(pos, window))
            .copied();
        if let Some(tile) = hovered {
            painter.rect_stroke(
                to_screen(tile.rect, window),
                2.0,
                Stroke::new(2.0, palette.ink),
                StrokeKind::Inside,
            );
        }
        // While a context menu is open, keep its target.
        if !response.context_menu_opened() {
            self.target = hovered;
        }
        if let Some(selected) = scene.selected
            && let Some((tile, is_exact)) = self.tile_of(scene, selected)
        {
            let rect = to_screen(tile.rect, window);
            let width = if is_exact { 2.5 } else { 1.5 };
            // Two tones, so it shows on any fill.
            for (width, color) in [(width + 1.5, palette.surface), (width, palette.ink)] {
                let stroke = Stroke::new(width, color);
                painter.rect_stroke(rect, 2.0, stroke, StrokeKind::Inside);
            }
        }
        if let Some(tile) = hovered {
            response = response.on_hover_ui_at_pointer(|ui| describe(ui, scene, &tile));
        }
        (response, self.target)
    }

    fn draw_picked(&self, painter: &Painter, palette: &Palette, scene: &Scene<'_>, window: Rect) {
        let outline = |rect: Rect| {
            painter.rect_filled(rect, 2.0, palette.accent.gamma_multiply(0.3));
            painter.rect_stroke(rect, 2.0, Stroke::new(5.0, palette.surface), StrokeKind::Inside);
            painter.rect_stroke(rect, 2.0, Stroke::new(3.0, palette.accent), StrokeKind::Inside);
        };
        if scene.inside_picked {
            outline(window);
            return;
        }
        if scene.picked.is_empty() {
            return;
        }
        let picked: HashSet<NodeId> = scene.picked.iter().copied().collect();
        for tile in &self.tiles {
            if tile.content != Content::Item || !picked.contains(&tile.node) {
                continue;
            }
            let rect = to_screen(tile.rect, window);
            let visible = rect.intersect(window);
            if rect.width().min(rect.height()) < 18.0 {
                // Hollow, to stand out from the filled tiles around it.
                painter.rect_filled(rect, 1.0, palette.surface);
                painter.rect_stroke(
                    rect,
                    1.0,
                    Stroke::new(2.0, palette.accent),
                    StrokeKind::Inside,
                );
                continue;
            }
            outline(rect);
            if visible.width() >= 30.0 && visible.height() >= 30.0 {
                let center = visible.right_bottom() - vec2(14.0, 14.0);
                painter.circle_filled(center, 10.0, palette.surface);
                theme::tick(painter, center, 8.0, palette.accent);
            }
        }
    }

    /// The tile of an item and true or, if it is too small to have one, the
    /// smallest tile it is somewhere in.
    fn tile_of(&self, scene: &Scene<'_>, id: NodeId) -> Option<(&Tile, bool)> {
        let tree = scene.tree;
        tree.ancestors(id).take_while(|&at| at != scene.folder).find_map(|at| {
            let (node, weight) = (tree.node(at), tree.node(at).weight(scene.metric));
            let tile = self.tiles.iter().find(|tile| match tile.content {
                Content::Item => tile.node == at,
                Content::Rest { largest, .. } => {
                    tile.node == node.parent && (1..=largest).contains(&weight)
                }
            });
            tile.map(|tile| (tile, tile.node == id))
        })
    }

    /// Whether `pos` is on the thin frame of a folder, right next to what is in
    /// it. Nobody aims for that, so it should not count as a click on the folder.
    pub fn on_frame(&self, tile: &Tile, pos: Pos2, window: Rect) -> bool {
        let (top, y) = (tile.rect.y, f64::from(pos.y));
        let on_title = y < top + tile.header
            || self.stuck_title(tile, window).is_some_and(|title| title.contains(pos));
        tile.header > 0.0 && !on_title
    }

    /// Follows the mouse and lays out what is then in view.
    fn arrange(&mut self, ui: &Ui, response: &Response, scene: &Scene<'_>) {
        let window = response.rect;
        let map = Map {
            tree: scene.tree,
            kinds: scene.kinds,
            folder: scene.folder,
            metric: scene.metric,
            window: Area {
                x: window.left().into(),
                y: window.top().into(),
                w: window.width().into(),
                h: window.height().into(),
            },
            options: Options::default(),
        };
        if self.key.as_ref().is_some_and(|key| key.folder != scene.folder) {
            (self.view, self.goal) = (View::default(), None);
        }
        if window.is_positive() {
            self.navigate(ui, response, &map);
        }
        let key = Key {
            revision: scene.revision,
            folder: scene.folder,
            metric: scene.metric,
            window,
            view: self.view,
        };
        let is_new = self.key.as_ref() != Some(&key);
        if is_new {
            self.tiles = map.tiles(&self.view);
            self.key = Some(key);
        }
        let lit = scene.lit.map(|lit| lit.key);
        if is_new || (self.wanted.0.as_ref(), self.wanted.1) != (scene.highlight, lit) {
            self.looks = self.tiles.iter().map(|tile| scene.look(tile)).collect();
            self.wanted = (scene.highlight.cloned(), lit);
        }
    }

    fn navigate(&mut self, ui: &Ui, response: &Response, map: &Map<'_>) {
        if let Some(factor) = self.steps.take() {
            let center = point(response.rect.center());
            let from = self.goal.unwrap_or(self.view);
            self.goal = Some(map.zoomed(&from, factor, center, center));
        }
        if let Some(goal) = self.goal {
            // Most of the way within a fifth of a second.
            let share = 1.0 - (-14.0 * f64::from(ui.input(|i| i.stable_dt))).exp();
            self.view = self.view.toward(&goal, share);
            if (goal.zoom / self.view.zoom).ln().abs() < 0.005 {
                (self.view, self.goal) = (goal, None);
            } else {
                ui.ctx().request_repaint();
            }
        }
        if response.context_menu_opened() {
            return;
        }
        if response.dragged_by(PointerButton::Primary) || response.dragged_by(PointerButton::Middle)
        {
            let distance = response.drag_delta();
            self.view = self.view.moved(&map.window, (distance.x.into(), distance.y.into()));
            self.goal = None;
        }
        if let Some(pos) = response.hover_pos() {
            let factor = ui.input(|i| {
                // One notch of a mouse wheel is 40 points.
                f64::from(i.zoom_delta()) * (f64::from(i.smooth_scroll_delta().y) / 130.0).exp()
            });
            if factor != 1.0 {
                self.view = map.zoomed(&self.view, factor, point(pos), point(pos));
                self.goal = None;
            }
        }
    }

    /// Zooms in or out around the middle.
    pub fn zoom_by(&mut self, factor: f64) {
        self.steps = Some(self.steps.unwrap_or(1.0) * factor);
    }

    pub fn show_all(&mut self) {
        (self.goal, self.steps) = (Some(View::default()), None);
    }

    pub fn zoom(&self) -> f64 {
        self.view.zoom
    }

    pub fn zoomed_in(&self) -> bool {
        self.view.zoom > 1.0
    }

    #[cfg(test)]
    pub fn target(&self) -> Option<Tile> {
        self.target
    }

    /// The innermost tile, since contents come after their folder.
    #[cfg(test)]
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    #[cfg(test)]
    pub fn looks(&self) -> &[Look] {
        &self.looks
    }

    fn tile_at(&self, pos: Pos2, window: Rect) -> Option<&Tile> {
        let mut tiles = self.tiles.iter().rev();
        let title = |tile: &&Tile| self.stuck_title(tile, window).is_some_and(|r| r.contains(pos));
        tiles.clone().find(title).or_else(|| tiles.find(|tile| tile.rect.contains(point(pos))))
    }

    /// Where to put the title of a folder whose top is out of view, so it stays
    /// clear what its contents belong to. The titles right below move over it
    /// and take its place.
    fn stuck_title(&self, tile: &Tile, window: Rect) -> Option<Rect> {
        let top = f64::from(window.top());
        if !self.zoomed_in() || tile.header == 0.0 || tile.rect.y >= top + tile.header {
            return None;
        }
        // The end of the folder pushes its title out.
        let last = tile.rect.y + tile.rect.h - tile.header;
        let top = (tile.rect.y + 1.0).max(top).min(last) as f32;
        let x = to_screen(tile.rect, window).x_range().shrink(1.0).intersection(window.x_range());
        Some(Rect::from_x_y_ranges(x, top..=top + tile.header as f32))
    }
}

/// The widest part of a title that the titles of inner folders leave free.
fn uncovered(strip: Rect, inner: impl Iterator<Item = Rect>) -> Rect {
    let mut covers: Vec<_> = inner
        .filter(|inner| inner.y_range().contains(strip.center().y))
        .map(|inner| inner.x_range().intersection(strip.x_range()))
        .filter(|cover| cover.span() > 0.0)
        .collect();
    covers.sort_by(|a, b| a.min.total_cmp(&b.min));
    let mut widest = Rangef::new(strip.left(), strip.left());
    let mut start = strip.left();
    for cover in covers.into_iter().chain([Rangef::point(strip.right())]) {
        if cover.min - start > widest.span() {
            widest = Rangef::new(start, cover.min);
        }
        start = start.max(cover.max);
    }
    Rect::from_x_y_ranges(widest, strip.y_range())
}

fn point(pos: Pos2) -> (f64, f64) {
    (pos.x.into(), pos.y.into())
}

/// Cut off a little outside the window, because the edges of a tile can be a
/// million points away, which is more than drawing it can handle.
fn to_screen(area: Area, window: Rect) -> Rect {
    let window = window.expand(32.0);
    let x = |x: f64| x.clamp(window.left().into(), window.right().into()) as f32;
    let y = |y: f64| y.clamp(window.top().into(), window.bottom().into()) as f32;
    Rect::from_min_max(
        Pos2::new(x(area.x), y(area.y)),
        Pos2::new(x(area.x + area.w), y(area.y + area.h)),
    )
}

/// `clear` is the part of the window where labels can be read.
fn draw(
    painter: &Painter,
    palette: &Palette,
    scene: &Scene<'_>,
    clear: Rect,
    full: Rect,
    tile: &Tile,
    look: Look,
) {
    // Half the gap on each side. Tiny tiles would vanish behind a full gap.
    let rect = full.shrink(if full.width().min(full.height()) > 8.0 { 1.0 } else { 0.4 });
    let rounding = if rect.width().min(rect.height()) > 14.0 { 2.0 } else { 0.0 };

    if tile.content == Content::Item && scene.tree.node(tile.node).is_dir() {
        painter.rect_filled(rect, rounding, folder_fill(palette, tile, look));
        if tile.header > 0.0 {
            let title = Rect::from_min_size(rect.min, vec2(rect.width(), tile.header as f32));
            let x = title.x_range().intersection(clear.x_range()).shrink(5.0);
            let title = Rect::from_x_y_ranges(x, title.y_range());
            draw_title(painter, palette, scene, tile.node, look, title);
        }
        return;
    }

    let mut fill = palette.kind(tile.kind);
    let faded = look == Look::Faded;
    if scene.tree.node(tile.node).is_hidden() {
        theme::fill_hidden(painter, palette, rect, rounding, faded);
        fill = palette.surface;
    } else {
        if look == Look::Found && tile.kind == Kind::Other {
            // Gray alone is hard to tell from what is faded.
            fill = fill.lerp_to_gamma(palette.ink, 0.35);
        }
        if faded {
            fill = fill.lerp_to_gamma(palette.surface, 0.82);
        } else if tile.content != Content::Item {
            // Set apart from single files.
            fill = fill.lerp_to_gamma(palette.surface, if look == Look::Found { 0.3 } else { 0.5 });
        }
        painter.rect_filled(rect, rounding, fill);
    }

    // Labels move along to stay in view.
    let space = rect.intersect(clear).shrink2(vec2(5.0, 3.0));
    if !faded && space.width() >= 34.0 && space.height() >= 13.0 {
        let ink = theme::ink_on(fill);
        let (name, weight) = match tile.content {
            Content::Item => (
                scene.tree.name(tile.node).to_string_lossy(),
                scene.tree.node(tile.node).weight(scene.metric),
            ),
            Content::Rest { items, weight, .. } => (small_items(items).into(), weight),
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

fn folder_fill(palette: &Palette, tile: &Tile, look: Look) -> Color32 {
    let fill = palette.folder[usize::from(tile.depth % 2)];
    if look == Look::Found { fill.lerp_to_gamma(palette.accent, 0.35) } else { fill }
}

/// Folder name on the left and, if there is room, its size on the right.
fn draw_title(
    painter: &Painter,
    palette: &Palette,
    scene: &Scene<'_>,
    id: NodeId,
    look: Look,
    rect: Rect,
) {
    let (ink, ink_soft) = match look {
        Look::Normal => (palette.ink, palette.ink_soft),
        Look::Found => (palette.ink, palette.ink),
        Look::Faded => [palette.ink, palette.ink_soft]
            .map(|ink| ink.lerp_to_gamma(palette.surface, 0.6))
            .into(),
    };
    let mut room = rect.width();
    if room > 150.0 {
        let size = format_size(scene.tree.node(id).weight(scene.metric));
        let size = one_line(painter, &size, 11.0, ink_soft, room);
        let pos = Pos2::new(rect.right() - size.size().x, rect.center().y - size.size().y / 2.0);
        room -= size.size().x + 8.0;
        painter.galley(pos, size, ink_soft);
    }
    let name = scene.tree.name(id).to_string_lossy();
    let name = one_line(painter, &name, 11.5, ink, room);
    let pos = Pos2::new(rect.left(), rect.center().y - name.size().y / 2.0);
    painter.galley(pos, name, ink);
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
        Content::Rest { items, weight, .. } => (small_items(items), weight, Some(path.as_path())),
    };
    ui.strong(title);

    let total = tree.node(scene.folder).weight(scene.metric).max(1);
    let share = match weight as f64 / total as f64 * 100.0 {
        share if share < 0.05 => "<0.1%".to_owned(),
        share => format!("{share:.1}%"),
    };
    let mut facts = format!("{}  ·  {share}", format_size(weight));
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
    if tile.content != Content::Item {
        let mut text = "Zoom in with the mouse wheel to see them".to_owned();
        if let Some(lit) = scene.lit.filter(|lit| scene.is_found(lit.items, tile)) {
            text = format!("{} {text}", lit.key.0.explain());
        }
        ui.label(egui::RichText::new(text).small().weak());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(x: std::ops::RangeInclusive<f32>, top: f32) -> Rect {
        Rect::from_x_y_ranges(x, top..=top + 18.0)
    }

    #[test]
    fn titles_are_written_where_inner_titles_leave_room() {
        let outer = strip(0.0..=300.0, 0.0);
        let free = |inner: &[Rect]| {
            let x = uncovered(outer, inner.iter().copied()).x_range();
            (x.min, x.max)
        };
        assert_eq!(free(&[]), (0.0, 300.0));
        assert_eq!(free(&[strip(0.0..=100.0, 0.0)]), (100.0, 300.0));
        assert_eq!(free(&[strip(250.0..=300.0, 0.0), strip(40.0..=100.0, 0.0)]), (100.0, 250.0));
        // Inner folders of inner folders cover the same part twice.
        assert_eq!(free(&[strip(0.0..=200.0, 0.0), strip(20.0..=90.0, 0.0)]), (200.0, 300.0));
        assert_eq!(free(&[strip(-20.0..=400.0, 0.0)]), (0.0, 0.0));
        // Almost pushed out, or only just arriving from below.
        assert_eq!(free(&[strip(0.0..=100.0, -12.0), strip(0.0..=100.0, 12.0)]), (0.0, 300.0));
    }
}
