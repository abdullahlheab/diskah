//! Nested squarified treemap: every file and folder becomes a rectangle whose
//! area matches its size, kept as close to square as possible.
//!
//! The row-building rule is from Bruls, Huizing and van Wijk, "Squarified
//! Treemaps" (2000).

use crate::kind::{Kind, Kinds};
use crate::tree::{Metric, NodeId, Tree};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn area(&self) -> f32 {
        self.w * self.h
    }

    fn short_side(&self) -> f32 {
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
    pub header: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Content {
    Item,
    /// Files and folders directly inside `node` that are too small to be
    /// shown one by one.
    Rest {
        items: u32,
        weight: u64,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Space between the edge of a folder with a title and its contents.
    pub padding: f32,
    /// Height of a folder's title strip.
    pub header: f32,
    /// Folders smaller than this, in either direction, get no title strip.
    pub header_min: (f32, f32),
    /// Anything that would cover less than this is merged into the rest.
    pub min_area: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self { padding: 2.0, header: 18.0, header_min: (56.0, 40.0), min_area: 20.0 }
    }
}

/// Lays out everything below `folder` inside `bounds`.
///
/// Enclosing folders come before their contents, so drawing in order paints
/// children on top, and the last tile containing a point is the innermost.
pub fn layout(
    tree: &Tree,
    kinds: &Kinds,
    folder: NodeId,
    metric: Metric,
    bounds: Rect,
    options: &Options,
) -> Vec<Tile> {
    let mut layout = Layout { tree, kinds, metric, options, tiles: Vec::new() };
    layout.fill(folder, bounds, 0);
    layout.tiles
}

struct Layout<'a> {
    tree: &'a Tree,
    kinds: &'a Kinds,
    metric: Metric,
    options: &'a Options,
    tiles: Vec<Tile>,
}

impl Layout<'_> {
    fn fill(&mut self, folder: NodeId, bounds: Rect, depth: u16) {
        let total = self.tree.node(folder).weight(self.metric);
        if total == 0 || bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }
        let scale = f64::from(bounds.area()) / total as f64;
        let mut items: Vec<(NodeId, f32)> = Vec::new();
        let (mut rest_items, mut rest_weight) = (0, 0);
        let mut rest_kinds = [0; Kind::ALL.len()];
        for id in self.tree.children(folder) {
            let weight = self.tree.node(id).weight(self.metric);
            let area = (weight as f64 * scale) as f32;
            if area >= self.options.min_area {
                items.push((id, area));
            } else if weight > 0 {
                rest_items += 1;
                rest_weight += weight;
                rest_kinds[self.kinds.of(id) as usize] += weight;
            }
        }
        items.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));

        // Rows fill up the space from the biggest item down, so what remains
        // is exactly as large as everything left out.
        let remaining = squarify(&items, bounds, |node, rect| self.place(node, rect, depth));
        if remaining.area() >= self.options.min_area && rest_items > 0 {
            self.tiles.push(Tile {
                node: folder,
                content: Content::Rest { items: rest_items, weight: rest_weight },
                kind: Kind::largest(&rest_kinds),
                rect: remaining,
                depth,
                header: 0.0,
            });
        }
    }

    fn place(&mut self, node: NodeId, rect: Rect, depth: u16) {
        let Options { padding, header, header_min: (min_w, min_h), .. } = *self.options;
        let is_dir = self.tree.node(node).is_dir();
        let titled = is_dir && rect.w >= min_w && rect.h >= min_h;
        let header = if titled { header } else { 0.0 };
        let kind = self.kinds.of(node);
        self.tiles.push(Tile { node, content: Content::Item, kind, rect, depth, header });
        if !is_dir {
            return;
        }
        // Without a title there is no point in a frame either. Small nested
        // folders would be nothing but frames.
        let inner = if titled {
            Rect {
                x: rect.x + padding,
                y: rect.y + header,
                w: rect.w - 2.0 * padding,
                h: rect.h - header - padding,
            }
        } else {
            rect
        };
        self.fill(node, inner, depth + 1);
    }
}

/// Splits `free` into rows of near-square rectangles. `items` must be sorted
/// by area, biggest first, and together cover no more than `free`. Returns what
/// is left of it.
fn squarify(items: &[(NodeId, f32)], mut free: Rect, mut place: impl FnMut(NodeId, Rect)) -> Rect {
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
fn worst_ratio(largest: f32, smallest: f32, sum: f32, side: f32) -> f32 {
    let side = side * side;
    let sum = sum * sum;
    (side * largest / sum).max(sum / (side * smallest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ROOT;
    use crate::tree::tests::sample;

    const BOUNDS: Rect = Rect { x: 10.0, y: 20.0, w: 600.0, h: 400.0 };
    const FLAT: Options =
        Options { padding: 0.0, header: 0.0, header_min: (0.0, 0.0), min_area: 1.0 };

    fn tiles(tree: &Tree, bounds: Rect, options: &Options) -> Vec<Tile> {
        layout(tree, &Kinds::new(tree), ROOT, Metric::OnDisk, bounds, options)
    }

    fn inside(inner: &Rect, outer: &Rect) -> bool {
        const SLACK: f32 = 0.01;
        inner.x >= outer.x - SLACK
            && inner.y >= outer.y - SLACK
            && inner.x + inner.w <= outer.x + outer.w + SLACK
            && inner.y + inner.h <= outer.y + outer.h + SLACK
    }

    fn overlap(a: &Rect, b: &Rect) -> f32 {
        let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
        let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
        w.max(0.0) * h.max(0.0)
    }

    #[test]
    fn areas_match_sizes_and_never_overlap() {
        let files = [("a", 600), ("b", 600), ("c", 400), ("d", 300), ("e", 200), ("f", 100)];
        let tree = sample(&files);
        let tiles = tiles(&tree, BOUNDS, &FLAT);
        assert_eq!(tiles.len(), files.len());
        for (i, tile) in tiles.iter().enumerate() {
            let expected = tree.node(tile.node).size as f32 / 2200.0 * BOUNDS.area();
            assert!((tile.rect.area() - expected).abs() < expected * 0.001);
            assert!(inside(&tile.rect, &BOUNDS));
            for other in &tiles[i + 1..] {
                assert!(overlap(&tile.rect, &other.rect) < 0.1);
            }
        }
    }

    #[test]
    fn contents_stay_inside_their_folder_and_come_after_it() {
        let tree = sample(&[("x/a", 500), ("x/y/b", 300), ("x/y/c", 200), ("z", 400)]);
        let tiles = tiles(&tree, BOUNDS, &Options::default());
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

    #[test]
    fn specks_and_empty_files_are_left_out() {
        let tree = sample(&[("big", 1_000_000_000), ("speck", 1), ("empty", 0)]);
        let tiles = tiles(&tree, BOUNDS, &Options::default());
        assert_eq!(tiles.len(), 1);
        assert_eq!(tree.name(tiles[0].node), "big");
    }

    #[test]
    fn small_items_are_merged_so_no_space_stays_empty() {
        let mut files = vec![("big.mp4".to_owned(), 50_000)];
        files.extend((0..5000).map(|i| (format!("{i}.zip"), 10)));
        let files: Vec<_> = files.iter().map(|(name, size)| (name.as_str(), *size)).collect();
        let tree = sample(&files);
        let tiles = tiles(&tree, BOUNDS, &FLAT);
        let covered: f32 = tiles.iter().map(|tile| tile.rect.area()).sum();
        assert!((covered - BOUNDS.area()).abs() < 1.0);

        let options = Options { min_area: 100.0, ..FLAT };
        let tiles =
            super::layout(&tree, &Kinds::new(&tree), ROOT, Metric::OnDisk, BOUNDS, &options);
        let [big, rest] = tiles[..] else { panic!("{} tiles", tiles.len()) };
        assert_eq!((big.content, big.kind), (Content::Item, Kind::Media));
        assert_eq!(rest.content, Content::Rest { items: 5000, weight: 50_000 });
        assert_eq!((rest.node, rest.kind), (ROOT, Kind::Archives));
        assert!((rest.rect.area() - BOUNDS.area() / 2.0).abs() < 1.0);
    }

    #[test]
    fn degenerate_input_yields_nothing() {
        let empty = sample(&[]);
        assert!(tiles(&empty, BOUNDS, &FLAT).is_empty());
        let tree = sample(&[("a", 5)]);
        let flat = Rect { h: 0.0, ..BOUNDS };
        assert!(tiles(&tree, flat, &FLAT).is_empty());
    }
}
