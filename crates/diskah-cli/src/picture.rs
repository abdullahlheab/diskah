//! A picture for the README, drawn from made-up files:
//!
//! ```text
//! cargo test -p diskah-cli picture -- --ignored
//! ```

use std::fmt::Write;
use std::path::Path;

use diskah_core::{ROOT, Scan, Tree};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};

use crate::browse::Browser;
use crate::browse::tests::keys;
use crate::{METRIC, draw};

const WIDTH: f64 = 8.4;
const HEIGHT: f64 = 18.0;
const MARGIN: f64 = 12.0;
const INK: &str = "#e4e4e4";
const PAPER: &str = "#161616";

fn sample() -> Tree {
    let mut files = Vec::new();
    let mut put = |folder: &str, names: &[&str], count: u64, gb: f64| {
        for i in 0..count {
            let name = names[i as usize % names.len()].replace('#', &format!("{:02}", i + 1));
            let size = gb * 1e9 / count as f64 * 2.0 * (count - i) as f64 / (count + 1) as f64;
            files.push((format!("{folder}/{name}"), size as u64));
        }
    };
    put("media/films", &["film_#.mkv"], 14, 88.0);
    put("media/series", &["episode_#.mkv"], 40, 61.0);
    put("media/music", &["track_#.flac"], 90, 12.0);
    put("backups/database", &["dump_#.sql.gz"], 12, 47.0);
    put("backups/photos", &["photos_#.tar"], 5, 33.0);
    put("containers/images", &["layer_#.tar"], 22, 24.0);
    put("containers/volumes", &["data_#.db", "index_#.db"], 9, 18.5);
    put("builds/nightly", &["app_#.apk", "server_#.deb"], 24, 16.0);
    put("builds/cache", &["object_#.o"], 60, 9.0);
    put("logs", &["access_#.log", "error_#.log"], 30, 7.5);
    put("home", &["notes_#.pdf", "scan_#.jpg"], 24, 4.0);
    let files: Vec<_> = files.iter().map(|(path, size)| (path.as_str(), *size)).collect();
    let mut tree = Tree::from_files("/srv".into(), &files);
    for (i, id) in (0..).zip(tree.largest_files(ROOT, METRIC, 1000)) {
        tree.set_modified(id, 1_780_000_000 - i * 7919 % 400 * 86_400);
    }
    tree
}

/// As red, green and blue.
fn rgb(color: Color, otherwise: &str) -> String {
    let Color::Indexed(index) = color else { return otherwise.to_owned() };
    let [r, g, b] = match index {
        232.. => [8 + (index - 232) * 10; 3],
        _ => {
            let level = |part: u8| if part == 0 { 0 } else { 55 + part * 40 };
            let index = index - 16;
            [level(index / 36), level(index / 6 % 6), level(index % 6)]
        }
    };
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn colors(cell: &Cell) -> (String, String) {
    let (ink, paper) = (rgb(cell.fg, INK), rgb(cell.bg, PAPER));
    match cell.modifier.contains(Modifier::REVERSED) {
        true => (paper, ink),
        false => (ink, paper),
    }
}

fn to_svg(buffer: &Buffer) -> String {
    let area = buffer.area;
    let width = f64::from(area.width) * WIDTH + 2.0 * MARGIN;
    let height = f64::from(area.height) * HEIGHT + 2.0 * MARGIN;
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width:.0} {height:.0}\" \
         font-family=\"ui-monospace, Consolas, Menlo, 'DejaVu Sans Mono', monospace\" \
         font-size=\"14\">\n<rect width=\"100%\" height=\"100%\" rx=\"8\" fill=\"{PAPER}\"/>\n"
    );
    // Blocks are drawn as such, since fonts leave gaps between them.
    let block = |svg: &mut String, x: f64, y: f64, w: f64, h: f64, fill: &str| {
        writeln!(
            svg,
            "<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{fill}\" \
             shape-rendering=\"crispEdges\"/>"
        )
        .unwrap();
    };
    for y in 0..area.height {
        let top = MARGIN + f64::from(y) * HEIGHT;
        let mut x = 0;
        while x < area.width {
            let cell = &buffer[(x, y)];
            let same = |x: u16| {
                let other = &buffer[(x, y)];
                let is_text = |cell: &Cell| cell.symbol() != " " && eighths(cell).is_none();
                other.style() == cell.style()
                    && match is_text(cell) {
                        true => is_text(other) || other.symbol() == " ",
                        false => other.symbol() == cell.symbol(),
                    }
            };
            let end = (x..area.width).find(|&x| !same(x)).unwrap_or(area.width);
            let left = MARGIN + f64::from(x) * WIDTH;
            let wide = f64::from(end - x) * WIDTH;
            let (ink, paper) = colors(cell);
            if paper != PAPER {
                block(&mut svg, left, top, wide, HEIGHT, &paper);
            }
            let text: String = (x..end).map(|x| buffer[(x, y)].symbol()).collect();
            match eighths(cell) {
                Some((8, down)) => {
                    block(&mut svg, left, top, wide, HEIGHT * down, &ink);
                }
                Some((across, _)) => {
                    let part = WIDTH * f64::from(across) / 8.0;
                    block(&mut svg, left, top + 4.0, part, HEIGHT - 8.0, &ink);
                }
                None if text.trim().is_empty() => {}
                None => {
                    let text = text.trim_end();
                    let length = text.chars().count() as f64 * WIDTH;
                    let weight = match cell.modifier.contains(Modifier::BOLD) {
                        true => " font-weight=\"bold\"",
                        false => "",
                    };
                    let faint = match cell.modifier.contains(Modifier::DIM) {
                        true => " opacity=\"0.6\"",
                        false => "",
                    };
                    // It shows Linux, wherever it was drawn.
                    let text = text.replace('\\', "/").replace('&', "&amp;").replace('<', "&lt;");
                    writeln!(
                        svg,
                        "<text x=\"{left:.1}\" y=\"{:.1}\" fill=\"{ink}\"{weight}{faint} \
                         textLength=\"{length:.1}\" lengthAdjust=\"spacingAndGlyphs\" \
                         xml:space=\"preserve\">{text}</text>",
                        top + 13.5
                    )
                    .unwrap();
                }
            }
            x = end;
        }
    }
    svg + "</svg>\n"
}

/// How much of the character is filled: eighths from the left, and the share
/// from the top.
fn eighths(cell: &Cell) -> Option<(u8, f64)> {
    Some(match cell.symbol() {
        "▀" => (8, 0.5),
        "█" => (8, 1.0),
        "▉" => (7, 1.0),
        "▊" => (6, 1.0),
        "▋" => (5, 1.0),
        "▌" => (4, 1.0),
        "▍" => (3, 1.0),
        "▎" => (2, 1.0),
        "▏" => (1, 1.0),
        _ => return None,
    })
}

#[test]
#[ignore = "writes the README's picture"]
fn picture() {
    let mut browser = Browser::new(Scan::of(sample()));
    keys(&mut browser, "↓");
    let mut terminal = Terminal::new(TestBackend::new(132, 30)).unwrap();
    terminal.draw(|frame| draw::browser(frame, &mut browser)).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/images/terminal.svg");
    std::fs::write(file, to_svg(terminal.backend().buffer())).unwrap();
}
