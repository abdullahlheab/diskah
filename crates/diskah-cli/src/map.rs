//! The treemap, with two pixels on top of each other in every character.

use diskah_core::treemap::{Content, Map, Options, Rect as Place, Tile, View};
use diskah_core::{Kind, extension};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use crate::browse::Browser;
use crate::{METRIC, draw, name};

const BACKGROUND: u8 = 235;
const SELECTED: u8 = 231;
/// What is not searched for, and the edge of it.
const FADED: (u8, u8) = (238, 236);

/// From the 256 colours that nearly every terminal has.
fn colors(kind: Kind) -> (u8, u8) {
    match kind {
        Kind::Media => (33, 25),
        Kind::Apps => (208, 130),
        Kind::Archives => (36, 29),
        Kind::Other => (247, 241),
    }
}

pub fn color(kind: Kind) -> Color {
    Color::Indexed(colors(kind).0)
}

pub fn draw(buffer: &mut Buffer, area: Rect, browser: &Browser) {
    let (width, height) = (usize::from(area.width), usize::from(area.height) * 2);
    let options = Options {
        padding: 0.0,
        header: 0.0,
        header_min: (f64::INFINITY, f64::INFINITY),
        min_area: 4.0,
    };
    let map = Map {
        tree: &browser.scan.tree,
        kinds: &browser.kinds,
        folder: browser.folder,
        metric: METRIC,
        window: Place { x: 0.0, y: 0.0, w: width as f64, h: height as f64 },
        options,
    };
    let tiles = map.tiles(&View::default());
    let mut pixels = Pixels { colors: vec![BACKGROUND; width * height], width, height };
    for tile in &tiles {
        let is_folder = tile.content == Content::Item && browser.scan.tree.node(tile.node).is_dir();
        if !is_folder {
            let (inside, edge) = if is_lit(browser, tile) { colors(tile.kind) } else { FADED };
            pixels.fill(&tile.rect, inside, Some(edge));
        }
    }
    if let Some(tile) = selected(browser, &tiles) {
        pixels.outline(&tile.rect, SELECTED);
    }
    for y in 0..area.height {
        for x in 0..area.width {
            let color = |y: usize| Color::Indexed(pixels.at(x.into(), y));
            let (upper, lower) = (color(usize::from(y) * 2), color(usize::from(y) * 2 + 1));
            buffer[(area.x + x, area.y + y)]
                .set_symbol("▀")
                .set_style(Style::new().fg(upper).bg(lower));
        }
    }
    write_names(buffer, area, browser, &tiles);
}

/// Whether it is what is searched for, or there is no search.
fn is_lit(browser: &Browser, tile: &Tile) -> bool {
    if let Some(search) = &browser.search {
        return tile.content == Content::Item && search.matches.includes(tile.node)
            || search.text.trim().is_empty();
    }
    match browser.types.get(browser.selected) {
        Some(of_type) => {
            let name = browser.scan.tree.name(tile.node);
            tile.content == Content::Item && extension(name) == of_type.extension
        }
        None => true,
    }
}

/// Where the selected item is, or the small items it is one of.
fn selected<'a>(browser: &Browser, tiles: &'a [Tile]) -> Option<&'a Tile> {
    let id = browser.item()?;
    let parent = browser.scan.tree.node(id).parent;
    let rest = || {
        let is_rest = |tile: &&Tile| tile.content != Content::Item && tile.node == parent;
        tiles.iter().find(is_rest)
    };
    tiles.iter().find(|tile| tile.content == Content::Item && tile.node == id).or_else(rest)
}

/// Of what is directly in the folder, where there is room.
fn write_names(buffer: &mut Buffer, area: Rect, browser: &Browser, tiles: &[Tile]) {
    const SHORTEST: usize = 6;
    for tile in tiles.iter().filter(|tile| tile.depth == 0 && tile.content == Content::Item) {
        let Some((left, top, right, bottom)) = corners(&tile.rect) else { continue };
        let (row, width) = (top.div_ceil(2), (right - left).min(usize::from(area.width) - left));
        if width < SHORTEST || (row + 1) * 2 > bottom.min(usize::from(area.height) * 2) {
            continue;
        }
        let name = name(&browser.scan.tree, tile.node);
        let name = draw::fit(&name, width - 1);
        let style = Style::new().fg(Color::Indexed(255)).bg(Color::Indexed(BACKGROUND));
        let place = (area.x + left as u16, area.y + row as u16);
        buffer.set_string(place.0, place.1, name.trim_end(), style);
    }
}

/// Left, top, right and bottom in whole pixels. None if nothing is left.
fn corners(rect: &Place) -> Option<(usize, usize, usize, usize)> {
    let round = |value: f64| value.round().max(0.0) as usize;
    let (left, top) = (round(rect.x), round(rect.y));
    let (right, bottom) = (round(rect.x + rect.w), round(rect.y + rect.h));
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

struct Pixels {
    colors: Vec<u8>,
    width: usize,
    height: usize,
}

impl Pixels {
    fn at(&self, x: usize, y: usize) -> u8 {
        self.colors[y * self.width + x]
    }

    fn set(&mut self, x: usize, y: usize, color: u8) {
        if x < self.width && y < self.height {
            self.colors[y * self.width + x] = color;
        }
    }

    /// With a darker edge at the right and bottom, to tell tiles apart.
    fn fill(&mut self, rect: &Place, inside: u8, edge: Option<u8>) {
        let Some((left, top, right, bottom)) = corners(rect) else { return };
        for y in top..bottom {
            for x in left..right {
                let is_edge =
                    (x + 1 == right && right - left > 1) || (y + 1 == bottom && bottom - top > 1);
                self.set(x, y, edge.filter(|_| is_edge).unwrap_or(inside));
            }
        }
    }

    fn outline(&mut self, rect: &Place, color: u8) {
        let Some((left, top, right, bottom)) = corners(rect) else { return };
        for y in top..bottom {
            for x in left..right {
                if x == left || x + 1 == right || y == top || y + 1 == bottom {
                    self.set(x, y, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::tests::{browser, keys};

    const AREA: Rect = Rect { x: 0, y: 0, width: 40, height: 12 };

    /// How many pixels have which colour.
    fn count(browser: &Browser, color: u8) -> usize {
        let mut buffer = Buffer::empty(AREA);
        draw(&mut buffer, AREA, browser);
        let cells = buffer.content.iter().filter(|cell| cell.symbol() == "▀");
        let pixels = cells.flat_map(|cell| [cell.fg, cell.bg]);
        pixels.filter(|&pixel| pixel == Color::Indexed(color)).count()
    }

    #[test]
    fn tiles_take_up_their_share() {
        let mut browser = browser();
        keys(&mut browser, "G");
        let of_kind = |kind| {
            let (inside, edge) = colors(kind);
            count(&browser, inside) + count(&browser, edge)
        };
        // Media is 600 of 700 bytes. Some of it is hidden by names.
        let media = of_kind(Kind::Media) as f64 / f64::from(AREA.area() * 2);
        assert!((0.7..0.87).contains(&media), "{media}");
        assert!(of_kind(Kind::Other) > 0);
        assert_eq!(of_kind(Kind::Apps), 0);
    }

    #[test]
    fn what_is_selected_has_an_outline() {
        let mut browser = browser();
        let large = count(&browser, SELECTED);
        keys(&mut browser, "G");
        let small = count(&browser, SELECTED);
        assert!(0 < small && small < large, "{small} {large}");
    }

    #[test]
    fn a_search_fades_the_rest() {
        let mut browser = browser();
        assert_eq!(count(&browser, FADED.0), 0);
        keys(&mut browser, "/");
        assert_eq!(count(&browser, FADED.0), 0, "nothing is searched for yet");
        keys(&mut browser, "song.mp3");
        assert!(count(&browser, FADED.0) > 0);
        keys(&mut browser, "⎋\t\t");
        assert!(count(&browser, FADED.0) > 0, "other types than the selected one");
    }

    #[test]
    fn names_are_written_on_what_is_large_enough() {
        let browser = browser();
        let mut buffer = Buffer::empty(AREA);
        draw(&mut buffer, AREA, &browser);
        let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("videos") && text.contains("music"), "{text}");
    }
}
