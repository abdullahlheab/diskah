//! Nested squarified treemap: every file and folder becomes a rectangle whose
//! area matches its size, kept as close to square as possible.
//!
//! The row-building rule is from Bruls, Huizing and van Wijk, "Squarified
//! Treemaps" (2000).

use crate::kind::{Kind, Kinds};
use crate::tree::{Metric, NodeId, Tree};

// Coordinates are `f64` because a map can be a million points wide when zoomed
// in, with tiles that still have to line up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn area(&self) -> f64 {
        self.w * self.h
    }

    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    fn short_side(&self) -> f64 {
        self.w.min(self.h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    /// The file or folder, or where the items of a [`Content::Rest`] are.
    pub node: NodeId,
    pub content: Content,
    /// What it is or, for folders and leftovers, mostly consists of.
    pub kind: Kind,
    pub rect: Rect,
    /// Nesting level below the folder being shown.
    pub depth: u16,
    /// Room at the top for the folder's name, or zero.
    pub header: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Content {
    Item,
    /// Files and folders directly inside `node` that are too small to be
    /// shown one by one.
    Rest {
        items: u32,
        weight: u64,
        /// The weight of the largest of them. Everything else in the folder
        /// weighs more than that or nothing at all.
        largest: u64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Space between the edge of a folder with a title and its contents.
    pub padding: f64,
    /// Height of a folder's title strip.
    pub header: f64,
    /// Folders smaller than this, in either direction, get no title strip.
    pub header_min: (f64, f64),
    /// Anything that would cover less than this is merged into the rest.
    pub min_area: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { padding: 2.0, header: 18.0, header_min: (56.0, 40.0), min_area: 20.0 }
    }
}

/// Which part of a map is in view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// How many times larger than the window the map is. 1 shows all of it.
    pub zoom: f64,
    /// The top left corner of the part in view, as a share of the whole map.
    pub x: f64,
    pub y: f64,
}

impl Default for View {
    fn default() -> Self {
        Self { zoom: 1.0, x: 0.0, y: 0.0 }
    }
}

impl View {
    /// Enough to read the name of a 4 KB file on a drive of a few terabytes.
    pub const MAX_ZOOM: f64 = 1000.0;

    /// Where the whole map is while `window` shows this part of it.
    fn map(&self, window: &Rect) -> Rect {
        let (w, h) = (window.w * self.zoom, window.h * self.zoom);
        Rect { x: window.x - self.x * w, y: window.y - self.y * h, w, h }
    }

    /// Moves the map by a distance on screen, up to its edges.
    pub fn moved(&self, window: &Rect, (dx, dy): (f64, f64)) -> Self {
        let map = self.map(window);
        let last = 1.0 - 1.0 / self.zoom;
        Self {
            zoom: self.zoom,
            x: (self.x - dx / map.w).clamp(0.0, last),
            y: (self.y - dy / map.h).clamp(0.0, last),
        }
    }

    /// Part of the way to another view: 0 is here, 1 is there. Gets closer at
    /// a steady pace and heads straight for the target.
    pub fn toward(&self, goal: &View, share: f64) -> Self {
        let zoom = self.zoom * (goal.zoom / self.zoom).powf(share);
        // In proportion to how much is in view, not to the zoom.
        let (here, there) = (1.0 / self.zoom, 1.0 / goal.zoom);
        let moved = if here == there { share } else { (here - 1.0 / zoom) / (here - there) };
        Self { zoom, x: self.x + (goal.x - self.x) * moved, y: self.y + (goal.y - self.y) * moved }
    }
}

/// Everything below `folder`, to be shown in `window`.
pub struct Map<'a> {
    pub tree: &'a Tree,
    pub kinds: &'a Kinds,
    pub folder: NodeId,
    pub metric: Metric,
    pub window: Rect,
    pub options: Options,
}

/// Where the contents of a folder go.
#[derive(Clone, Copy)]
struct Space {
    rect: Rect,
    /// Its width and height without zoom. Rows are chosen for this size, so
    /// that nothing changes places while zooming: titles and gaps stay the same
    /// size, so the proportions of `rect` do change.
    unzoomed: (f64, f64),
}

/// What is too small to be shown one by one.
struct Rest {
    items: u32,
    weight: u64,
    largest: u64,
    kind: Kind,
    rect: Rect,
}

impl Map<'_> {
    /// The tiles in view.
    ///
    /// Enclosing folders come before their contents, so drawing in order paints
    /// children on top, and the last tile containing a point is the innermost.
    pub fn tiles(&self, view: &View) -> Vec<Tile> {
        let mut tiles = Vec::new();
        self.fill(self.folder, self.space(view), 0, &mut tiles);
        tiles
    }

    /// The view after zooming by `factor`, with whatever is at the point `from`
    /// ending up at `to`, or as close to it as the edges of the map allow.
    pub fn zoomed(&self, view: &View, factor: f64, from: (f64, f64), to: (f64, f64)) -> View {
        let mut zoom = (view.zoom * factor).clamp(1.0, View::MAX_ZOOM);
        if zoom < 1.001 {
            zoom = 1.0;
        }
        let next = View { zoom, ..*view };
        // Titles don't grow, so things move relative to the map as a whole but
        // not relative to the folder they are in.
        let (before, after) = self
            .folders_at(from, view)
            .into_iter()
            .rev()
            .find_map(|(folder, rect)| Some((rect, self.contents(folder, &next)?)))
            .unwrap_or_else(|| (view.map(&self.window), next.map(&self.window)));
        let x = after.x + (from.0 - before.x) / before.w * after.w;
        let y = after.y + (from.1 - before.y) / before.h * after.h;
        next.moved(&self.window, (to.0 - x, to.1 - y))
    }

    /// The folders around a point, outermost first, and where their contents are.
    fn folders_at(&self, point: (f64, f64), view: &View) -> Vec<(NodeId, Rect)> {
        let mut space = self.space(view);
        let mut folders = vec![(self.folder, space.rect)];
        while let Some(&(folder, _)) = folders.last() {
            let mut next = None;
            self.arrange(folder, &space, |node, space| {
                if self.tree.node(node).is_dir() && space.rect.contains(point) {
                    next = Some((node, self.open(space).1));
                }
            });
            match next {
                Some((node, inside)) if inside.rect.contains(point) => {
                    space = inside;
                    folders.push((node, inside.rect));
                }
                _ => break,
            }
        }
        folders
    }

    /// Where the contents of a folder are, unless it is too small to be shown.
    fn contents(&self, folder: NodeId, view: &View) -> Option<Rect> {
        let mut path: Vec<_> =
            self.tree.ancestors(folder).take_while(|&id| id != self.folder).collect();
        let (mut parent, mut space) = (self.folder, self.space(view));
        while let Some(next) = path.pop() {
            let mut found = None;
            self.arrange(parent, &space, |node, space| {
                if node == next {
                    found = Some(space);
                }
            });
            (parent, space) = (next, self.open(found?).1);
        }
        Some(space.rect)
    }

    fn space(&self, view: &View) -> Space {
        Space { rect: view.map(&self.window), unzoomed: (self.window.w, self.window.h) }
    }

    fn fill(&self, folder: NodeId, space: Space, depth: u16, tiles: &mut Vec<Tile>) {
        let rest = self.arrange(folder, &space, |node, space| {
            if !space.rect.overlaps(&self.window) {
                return;
            }
            let is_dir = self.tree.node(node).is_dir();
            let (header, inside) = if is_dir { self.open(space) } else { (0.0, space) };
            tiles.push(Tile {
                node,
                content: Content::Item,
                kind: self.kinds.of(node),
                rect: space.rect,
                depth,
                header,
            });
            if is_dir {
                self.fill(node, inside, depth + 1, tiles);
            }
        });
        if let Some(Rest { items, weight, largest, kind, rect }) = rest
            && rect.overlaps(&self.window)
        {
            let content = Content::Rest { items, weight, largest };
            tiles.push(Tile { node: folder, content, kind, rect, depth, header: 0.0 });
        }
    }

    /// Room for the title of a folder, or zero, and for its contents.
    fn open(&self, mut space: Space) -> (f64, Space) {
        let Options { padding, header, header_min: (min_w, min_h), .. } = self.options;
        // Without a title there is no point in a frame either. Small nested
        // folders would be nothing but frames.
        let titled = |w, h| w >= min_w && h >= min_h;
        let (w, h) = &mut space.unzoomed;
        if titled(*w, *h) {
            *w -= 2.0 * padding;
            *h -= header + padding;
        }
        let Rect { x, y, w, h } = space.rect;
        if !titled(w, h) {
            return (0.0, space);
        }
        space.rect =
            Rect { x: x + padding, y: y + header, w: w - 2.0 * padding, h: h - header - padding };
        (header, space)
    }

    /// Finds a place for everything directly inside `folder`.
    fn arrange(
        &self,
        folder: NodeId,
        space: &Space,
        mut place: impl FnMut(NodeId, Space),
    ) -> Option<Rest> {
        let Space { rect, unzoomed: (width, height) } = *space;
        let total = self.tree.node(folder).weight(self.metric);
        if total == 0 || width <= 0.0 || height <= 0.0 || rect.w <= 0.0 || rect.h <= 0.0 {
            return None;
        }
        let per_byte = width * height / total as f64;
        let least = (self.options.min_area / rect.area() * total as f64).max(f64::MIN_POSITIVE);
        let mut items: Vec<(NodeId, f64)> = Vec::new();
        let (mut rest_items, mut rest_weight, mut rest_largest) = (0, 0, 0);
        let mut rest_kinds = [0; Kind::ALL.len()];
        for id in self.tree.children(folder) {
            let weight = self.tree.node(id).weight(self.metric);
            if weight as f64 >= least {
                items.push((id, weight as f64 * per_byte));
            } else if weight > 0 {
                rest_items += 1;
                rest_weight += weight;
                rest_largest = weight.max(rest_largest);
                rest_kinds[self.kinds.of(id) as usize] += weight;
            }
        }
        items.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        let (scale_x, scale_y) = (rect.w / width, rect.h / height);
        let zoom = |part: Rect| Rect {
            x: rect.x + part.x * scale_x,
            y: rect.y + part.y * scale_y,
            w: part.w * scale_x,
            h: part.h * scale_y,
        };
        let free = Rect { x: 0.0, y: 0.0, w: width, h: height };
        // Rows fill up the space from the biggest item down, so what remains
        // is exactly as large as everything left out.
        let remaining = squarify(&items, free, |node, part| {
            place(node, Space { rect: zoom(part), unzoomed: (part.w, part.h) });
        });
        let rect = zoom(remaining);
        (rest_items > 0 && rect.area() >= self.options.min_area).then(|| Rest {
            items: rest_items,
            weight: rest_weight,
            largest: rest_largest,
            kind: Kind::largest(&rest_kinds),
            rect,
        })
    }
}

/// Splits `free` into rows of near-square rectangles. `items` must be sorted
/// by area, biggest first, and together cover no more than `free`. Returns what
/// is left of it.
fn squarify(items: &[(NodeId, f64)], mut free: Rect, mut place: impl FnMut(NodeId, Rect)) -> Rect {
    let mut rest = items;
    while !rest.is_empty() {
        let side = free.short_side();
        if side <= 0.0 {
            break;
        }
        // Grow the row for as long as that makes its worst tile squarer.
        let mut count = 1;
        let mut sum = rest[0].1;
        let mut worst = worst_ratio(rest[0].1, rest[0].1, sum, side);
        while let Some(&(_, next)) = rest.get(count) {
            let candidate = worst_ratio(rest[0].1, next, sum + next, side);
            if candidate > worst {
                break;
            }
            worst = candidate;
            sum += next;
            count += 1;
        }

        let (row, remaining) = rest.split_at(count);
        rest = remaining;
        let stacked = free.w >= free.h;
        let thickness = (sum / side).min(free.w.max(free.h));
        let mut offset = 0.0;
        for &(node, area) in row {
            let length = (area / sum * side).min(side - offset);
            let rect = if stacked {
                Rect { x: free.x, y: free.y + offset, w: thickness, h: length }
            } else {
                Rect { x: free.x + offset, y: free.y, w: length, h: thickness }
            };
            offset += length;
            place(node, rect);
        }
        if stacked {
            free.x += thickness;
            free.w -= thickness;
        } else {
            free.y += thickness;
            free.h -= thickness;
        }
    }
    free
}

/// The longest-to-shortest side ratio of the least square tile in a row.
fn worst_ratio(largest: f64, smallest: f64, sum: f64, side: f64) -> f64 {
    let side = side * side;
    let sum = sum * sum;
    (side * largest / sum).max(sum / (side * smallest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ROOT;
    use crate::tree::tests::sample;

    const WINDOW: Rect = Rect { x: 10.0, y: 20.0, w: 600.0, h: 400.0 };
    const FLAT: Options =
        Options { padding: 0.0, header: 0.0, header_min: (0.0, 0.0), min_area: 1.0 };

    fn with_map<T>(tree: &Tree, options: Options, use_map: impl FnOnce(&Map<'_>) -> T) -> T {
        let kinds = &Kinds::new(tree);
        let metric = Metric::OnDisk;
        use_map(&Map { tree, kinds, folder: ROOT, metric, window: WINDOW, options })
    }

    fn tiles(tree: &Tree, options: Options) -> Vec<Tile> {
        with_map(tree, options, |map| map.tiles(&View::default()))
    }

    fn inside(inner: &Rect, outer: &Rect) -> bool {
        const SLACK: f64 = 1e-6;
        inner.x >= outer.x - SLACK
            && inner.y >= outer.y - SLACK
            && inner.x + inner.w <= outer.x + outer.w + SLACK
            && inner.y + inner.h <= outer.y + outer.h + SLACK
    }

    fn overlap(a: &Rect, b: &Rect) -> f64 {
        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        w.max(0.0) * h.max(0.0)
    }

    #[test]
    fn areas_match_sizes_and_never_overlap() {
        let files = [("a", 600), ("b", 600), ("c", 400), ("d", 300), ("e", 200), ("f", 100)];
        let tree = sample(&files);
        let tiles = tiles(&tree, FLAT);
        assert_eq!(tiles.len(), files.len());
        for (i, tile) in tiles.iter().enumerate() {
            let expected = tree.node(tile.node).size as f64 / 2200.0 * WINDOW.area();
            assert!((tile.rect.area() - expected).abs() < 1e-6);
            assert!(inside(&tile.rect, &WINDOW));
            for other in &tiles[i + 1..] {
                assert!(overlap(&tile.rect, &other.rect) < 1e-6);
            }
        }
    }

    #[test]
    fn contents_stay_inside_their_folder_and_come_after_it() {
        let tree = sample(&[("x/a", 500), ("x/y/b", 300), ("x/y/c", 200), ("z", 400)]);
        let view = View { zoom: 1.4, x: 0.0, y: 0.0 };
        for view in [View::default(), view] {
            let tiles = with_map(&tree, Options::default(), |map| map.tiles(&view));
            assert_eq!(tiles.len(), 6);
            for (i, tile) in tiles.iter().enumerate() {
                let parent = tree.node(tile.node).parent;
                if parent != ROOT {
                    let found = tiles.iter().position(|t| t.node == parent).unwrap();
                    assert!(found < i);
                    assert!(inside(&tile.rect, &tiles[found].rect));
                    assert!(tile.rect.y >= tiles[found].rect.y + tiles[found].header);
                    assert_eq!(tile.depth, tiles[found].depth + 1);
                }
            }
        }
    }

    #[test]
    fn specks_and_empty_files_are_left_out() {
        let tree = sample(&[("big", 1_000_000_000), ("speck", 1), ("empty", 0)]);
        let tiles = tiles(&tree, Options::default());
        assert_eq!(tiles.len(), 1);
        assert_eq!(tree.name(tiles[0].node), "big");
    }

    /// Half of it one file, the other half 5000 equally small ones.
    fn one_big_and_many_small() -> Tree {
        let mut files = vec![("big.mp4".to_owned(), 50_000)];
        files.extend((0..5000).map(|i| (format!("{i}.zip"), 10)));
        let files: Vec<_> = files.iter().map(|(name, size)| (name.as_str(), *size)).collect();
        sample(&files)
    }

    #[test]
    fn small_items_are_merged_so_no_space_stays_empty() {
        let tree = one_big_and_many_small();
        let covered: f64 = tiles(&tree, FLAT).iter().map(|tile| tile.rect.area()).sum();
        assert!((covered - WINDOW.area()).abs() < 1e-3);

        let tiles = tiles(&tree, Options { min_area: 100.0, ..FLAT });
        let [big, rest] = tiles[..] else { panic!("{} tiles", tiles.len()) };
        assert_eq!((big.content, big.kind), (Content::Item, Kind::Media));
        assert_eq!(rest.content, Content::Rest { items: 5000, weight: 50_000, largest: 10 });
        assert_eq!((rest.node, rest.kind), (ROOT, Kind::Archives));
        assert!((rest.rect.area() - WINDOW.area() / 2.0).abs() < 1e-3);
    }

    #[test]
    fn zooming_in_splits_up_small_items_but_only_those_in_view() {
        let tree = one_big_and_many_small();
        with_map(&tree, Options { min_area: 100.0, ..FLAT }, |map| {
            let rest = map.tiles(&View::default())[1].rect;
            let point = (rest.x + rest.w / 2.0, rest.y + rest.h / 2.0);
            let tiles = map.tiles(&map.zoomed(&View::default(), 8.0, point, point));
            assert!(tiles.iter().all(|tile| tile.content == Content::Item));
            assert!(tiles.iter().all(|tile| tile.rect.overlaps(&WINDOW)));
            assert!((50..500).contains(&tiles.len()), "{} tiles", tiles.len());
        });
    }

    fn nested() -> Tree {
        let mut files = Vec::new();
        for i in 1..40 {
            files.push((format!("games/data/level {i}.pak"), 9000 / i));
            files.push((format!("games/data/textures/{i}.png"), 5000 / i));
            files.push((format!("photos/{i}.jpg"), 4000 / i));
            files.push((format!("photos/old/{i}/a.jpg"), 900 / i));
            files.push((format!("photos/old/{i}/b.jpg"), 400 / i));
        }
        let files: Vec<_> = files.iter().map(|(name, size)| (name.as_str(), *size)).collect();
        sample(&files)
    }

    fn file_at(map: &Map<'_>, view: &View, point: (f64, f64)) -> Option<NodeId> {
        let is_file =
            |tile: &&Tile| tile.content == Content::Item && !map.tree.node(tile.node).is_dir();
        let mut found = map.tiles(view).into_iter().rev().filter(|t| t.rect.contains(point));
        found.next().filter(|tile| is_file(&tile)).map(|tile| tile.node)
    }

    #[test]
    fn what_is_under_the_pointer_stays_there_while_zooming() {
        with_map(&nested(), Options::default(), |map| {
            let mut checked = 0;
            for i in 0..600 {
                let point = (
                    WINDOW.x + f64::from(i * 37 % 600) + 0.5,
                    WINDOW.y + f64::from(i * 91 % 400) + 0.5,
                );
                let mut view = View::default();
                let Some(file) = file_at(map, &view, point) else { continue };
                let size = map.tiles(&view).iter().find(|t| t.node == file).unwrap().rect.area();
                // The last row of a folder can still change when smaller items
                // join it.
                if size < 100.0 {
                    continue;
                }
                checked += 1;
                for factor in [1.1, 1.5, 4.0, 20.0, 0.1, 0.5] {
                    view = map.zoomed(&view, factor, point, point);
                    assert_eq!(file_at(map, &view, point), Some(file), "{point:?} {view:?}");
                }
            }
            assert!(checked > 100, "{checked}");
        });
    }

    #[test]
    fn the_view_never_leaves_the_map() {
        with_map(&nested(), Options::default(), |map| {
            let corner = (WINDOW.x, WINDOW.y);
            let center = (WINDOW.x + WINDOW.w / 2.0, WINDOW.y + WINDOW.h / 2.0);
            let close = map.zoomed(&View::default(), 4.0, corner, center);
            assert_eq!(close, View { zoom: 4.0, x: 0.0, y: 0.0 });
            let moved = close.moved(&WINDOW, (-600.0, 30.0));
            assert_eq!(moved, View { zoom: 4.0, x: 0.25, y: 0.0 });
            let far = close.moved(&WINDOW, (-1e9, -1e9));
            assert_eq!(far, View { zoom: 4.0, x: 0.75, y: 0.75 });
            assert_eq!(map.zoomed(&far, 0.01, corner, corner), View::default());
            assert_eq!(map.zoomed(&far, 1e9, corner, corner).zoom, View::MAX_ZOOM);
        });
    }

    #[test]
    fn the_way_to_another_view_stays_on_the_map() {
        let (from, to) = (View::default(), View { zoom: 64.0, x: 0.9, y: 0.1 });
        for (from, to) in [(from, to), (to, from), (to, View { x: 0.2, ..to })] {
            for step in 0..=10 {
                let view = from.toward(&to, f64::from(step) / 10.0);
                let last = 1.0 - 1.0 / view.zoom + 1e-9;
                assert!((1.0 - 1e-9..=64.0 + 1e-9).contains(&view.zoom));
                assert!((-1e-9..=last).contains(&view.x) && (-1e-9..=last).contains(&view.y));
            }
            let end = from.toward(&to, 1.0);
            assert!((end.x - to.x).abs() < 1e-9 && (end.zoom - to.zoom).abs() < 1e-9);
        }
    }

    #[test]
    fn degenerate_input_yields_nothing() {
        assert!(tiles(&sample(&[]), FLAT).is_empty());
        with_map(&sample(&[("a", 5)]), FLAT, |map| {
            let flat = Map { window: Rect { h: 0.0, ..WINDOW }, ..*map };
            assert!(flat.tiles(&View::default()).is_empty());
        });
    }
}
