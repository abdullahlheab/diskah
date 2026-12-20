//! What the browser looks like.

use diskah_core::{NodeId, Progress, SortBy, format_count, format_date, format_size};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::browse::{Browser, Tab};
use crate::{METRIC, clean, map, name, percent, print};

/// With less than this, there is no map next to the list.
const WIDE: u16 = 96;

const SIZE: usize = 10;
const SHARE: usize = 5;
const BAR: usize = 10;
const DATE: usize = 12;

const KEYS: [&str; 9] = [
    "↑↓ Move",
    "Enter Open",
    "← Back",
    "Tab Lists",
    "/ Search",
    "N S D Sort",
    "M Map",
    "R Rescan",
    "Q Quit",
];

pub fn browser(frame: &mut Frame, browser: &mut Browser) {
    let rows = [Constraint::Length(1), Constraint::Length(2), Constraint::Fill(1)];
    let [title, tabs, body, keys] =
        Layout::vertical([rows[0], rows[1], rows[2], Constraint::Length(1)]).areas(frame.area());
    let tree = &browser.scan.tree;
    let folder = tree.node(browser.folder);
    let total = format!(
        "  {} in {}",
        format_size(folder.weight(METRIC)),
        print::files(folder.files.into())
    );
    let path = clean(&tree.path(browser.folder).to_string_lossy());
    let room = usize::from(title.width).saturating_sub(width(&total));
    // The end says more than the beginning.
    frame.render_widget(Line::from(vec![fit_end(&path, room).bold(), total.dim()]), title);
    frame.render_widget(tabs_line(browser), tabs);

    let has_map = browser.map && body.width >= WIDE && browser.lines() > 0;
    let [list, beside] = match has_map {
        true => {
            Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).spacing(2).areas(body)
        }
        false => [body, Rect::ZERO],
    };
    draw_list(frame, list, browser);
    if has_map {
        map::draw(frame.buffer_mut(), beside, browser);
    }

    let mut shown = Vec::new();
    let mut room = usize::from(keys.width);
    for key in KEYS {
        if !(key == "M Map" && keys.width < WIDE) && width(key) + 3 <= room {
            room -= width(key) + 3;
            shown.push(Span::from(format!("{key}   ")).dim());
        }
    }
    frame.render_widget(Line::from(shown), keys);
}

pub fn progress(frame: &mut Frame, progress: &Progress) {
    let area = frame.area();
    let files = format_count(progress.files());
    let current = clean(&progress.current().to_string_lossy());
    let lines = vec![
        Line::from(format!("{files} files, {}", format_size(progress.allocated()))).bold(),
        Line::from(fit_end(&current, area.width.saturating_sub(4).into())).dim(),
        Line::from(""),
        Line::from("Q Stop").dim(),
    ];
    let [_, middle, _] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(4), Constraint::Fill(1)])
            .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}

fn tabs_line(browser: &Browser) -> Line<'static> {
    if let Some(search) = &browser.search {
        let (items, weight) = search.found;
        let mut line = vec!["Search: ".into(), clean(&search.text).bold()];
        if search.typing {
            line.push(Span::from(" ").reversed());
        }
        if !search.text.trim().is_empty() {
            let found = format!("   {} found, {}", format_count(items as u64), format_size(weight));
            line.push(found.dim());
        }
        return Line::from(line);
    }
    let tab = |(tab, label): (Tab, &str)| {
        let label = Span::from(format!(" {label} "));
        [if tab == browser.tab { label.reversed() } else { label }, Span::from(" ")]
    };
    Line::from(Tab::ALL.into_iter().flat_map(tab).collect::<Vec<_>>())
}

/// What goes into one line of the list.
struct Row {
    mark: Span<'static>,
    name: String,
    /// Where it is or what is special about it.
    note: String,
    weight: u64,
    last: String,
}

fn draw_list(frame: &mut Frame, area: Rect, browser: &mut Browser) {
    let [header, body] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    if browser.lines() == 0 {
        let is_waiting =
            browser.search.as_ref().is_some_and(|search| search.text.trim().is_empty());
        let text = match (is_waiting, &browser.search) {
            (true, _) => "Type part of a name, or something like *.mp4",
            (false, Some(_)) => "Nothing found.",
            (false, None) => "There is nothing here.",
        };
        frame.render_widget(Line::from(text).dim(), body);
        return;
    }
    browser.height = usize::from(body.height).max(1);
    let last_top = browser.lines().saturating_sub(browser.height);
    let lowest_top = browser.selected.saturating_sub(browser.height - 1);
    browser.top = browser.top.clamp(lowest_top, browser.selected).min(last_top);

    let room = usize::from(area.width);
    let has_date = room >= 46;
    let has_bar = room >= 60;
    let used = SIZE + SHARE + if has_bar { BAR + 1 } else { 0 } + if has_date { DATE } else { 0 };
    let names = room.saturating_sub(used);

    let are_types = !browser.types.is_empty();
    let title = |text: &str, by: SortBy| {
        let arrow = match browser.sort.by == by && !are_types {
            true if browser.sort.descending => "▼ ",
            true => "▲ ",
            false => "",
        };
        format!("{arrow}{text}")
    };
    let mut titles = fit(&format!("  {}", title("Name", SortBy::Name)), names);
    titles += &format!("{:>SIZE$}{:>SHARE$}", title("Size", SortBy::Size), "");
    if has_bar {
        titles += &" ".repeat(BAR + 1);
    }
    if has_date {
        let last = if are_types { "Files".to_owned() } else { title("Changed", SortBy::Date) };
        titles += &format!("{last:>DATE$}");
    }
    frame.render_widget(Line::from(titles).dim(), header);

    let total = browser.scan.tree.node(browser.folder).weight(METRIC);
    for (line, at) in (browser.top..browser.lines()).take(browser.height).enumerate() {
        let row = match browser.types.get(at) {
            Some(of_type) => Row {
                mark: Span::from("■ ").fg(map::color(of_type.kind)),
                name: match of_type.extension.as_str() {
                    "" => "no extension".to_owned(),
                    extension => clean(&format!(".{extension}")),
                },
                note: String::new(),
                weight: of_type.weight,
                last: format_count(of_type.files.into()),
            },
            None => item(browser, browser.items[at]),
        };
        let mut spans = vec![row.mark];
        let names = names.saturating_sub(2);
        let name = fit(&row.name, names);
        let left = names.saturating_sub(width(&row.name) + 2);
        if row.note.is_empty() || left < 8 {
            spans.push(name.into());
        } else {
            spans.push(format!("{}  ", row.name).into());
            spans.push(fit(&row.note, left).dim());
        }
        spans.push(format!("{:>SIZE$}", format_size(row.weight)).into());
        spans.push(format!("{:>SHARE$}", percent(row.weight, total)).dim());
        if has_bar {
            let share = row.weight as f64 / total.max(1) as f64;
            spans.push(" ".into());
            spans.push(Span::from(bar(share)).style(Style::new().fg(Color::Indexed(33))));
        }
        if has_date {
            spans.push(format!("{:>DATE$}", row.last).dim());
        }
        if at == browser.selected {
            // In one colour, or else the parts end up in different ones.
            for span in &mut spans {
                span.style = Style::new().add_modifier(Modifier::REVERSED);
            }
        }
        let place = Rect { y: body.y + line as u16, height: 1, ..body };
        frame.render_widget(Line::from(spans), place);
    }
}

fn item(browser: &Browser, id: NodeId) -> Row {
    let tree = &browser.scan.tree;
    let node = tree.node(id);
    let is_listed_here = browser.search.is_none() && browser.tab == Tab::Contents;
    let note = match is_listed_here {
        true => print::remark(tree, id).trim().to_owned(),
        false => {
            let (base, folder) = (tree.path(browser.folder), tree.path(node.parent));
            clean(&folder.strip_prefix(base).unwrap_or(&folder).to_string_lossy())
        }
    };
    Row {
        mark: match node.is_dir() {
            true => Span::from("▸ ").dim(),
            false => Span::from("■ ").fg(map::color(browser.kinds.of(id))),
        },
        name: name(tree, id),
        note,
        weight: node.weight(METRIC),
        last: if node.modified > 0 { format_date(node.modified) } else { String::new() },
    }
}

/// In steps of an eighth of a character.
fn bar(share: f64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (share.clamp(0.0, 1.0) * (BAR * 8) as f64).round() as usize;
    let bar = "█".repeat(eighths / 8) + PARTS[eighths % 8];
    format!("{bar:<BAR$}")
}

fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// Exactly this wide, shortened at the end if needed.
pub fn fit(text: &str, room: usize) -> String {
    let mut text = text.to_owned();
    if width(&text) > room {
        while !text.is_empty() && width(&text) + 1 > room {
            text.pop();
        }
        if room > 0 {
            text.push('…');
        }
    }
    let missing = room.saturating_sub(width(&text));
    text + &" ".repeat(missing)
}

/// Shortened at the beginning if needed.
fn fit_end(text: &str, room: usize) -> String {
    if width(text) <= room {
        return text.to_owned();
    }
    let mut end = text;
    while !end.is_empty() && width(end) + 1 > room {
        let mut rest = end.chars();
        rest.next();
        end = rest.as_str();
    }
    if room > 0 { format!("…{end}") } else { String::new() }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::browse::tests::{browser as sample, keys};

    fn drawn(browser: &mut Browser, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| super::browser(frame, browser)).unwrap();
        let buffer = terminal.backend().buffer();
        let line = |y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        (0..height).map(|y| line(y).replace('\\', "/").trim_end().to_owned()).collect()
    }

    #[test]
    fn the_list_has_aligned_columns() {
        let mut browser = sample();
        let lines = drawn(&mut browser, 70, 8);
        assert!(lines[0].ends_with("700 B in 5 files"), "{lines:#?}");
        assert_eq!(lines[1], " Contents   Largest files   File types");
        assert_eq!(
            lines[3..7],
            [
                "  Name                              ▼ Size                     Changed",
                "▸ videos/                            500 B  71% ███████▏",
                "▸ music/                             150 B  21% ██▏",
                "■ notes.txt                           50 B   7% ▊           2023-11-14",
            ]
        );
    }

    #[test]
    fn it_fits_into_any_window() {
        let mut browser = sample();
        for tab in 0..3 {
            for (width, height) in [(1, 1), (5, 3), (20, 5), (47, 10), (96, 4), (120, 3), (300, 90)]
            {
                let lines = drawn(&mut browser, width, height);
                assert_eq!(lines.len(), usize::from(height), "{tab}");
            }
            keys(&mut browser, "\t");
        }
    }

    #[test]
    fn the_selected_line_stays_in_view() {
        let files: Vec<String> = (0..50).map(|i| format!("file {i}")).collect();
        let files: Vec<(&str, u64)> =
            files.iter().enumerate().map(|(i, name)| (name.as_str(), 100 - i as u64)).collect();
        let tree = diskah_core::Tree::from_files("/x".into(), &files);
        let mut browser = Browser::new(diskah_core::Scan::of(tree));
        let has = |lines: &[String], name: &str| lines.iter().any(|line| line.contains(name));
        assert!(has(&drawn(&mut browser, 60, 12), "file 0 "));
        keys(&mut browser, "G");
        let lines = drawn(&mut browser, 60, 12);
        assert!(has(&lines, "file 49 ") && has(&lines, "file 43 "), "{lines:#?}");
        keys(&mut browser, "kkk");
        assert!(has(&drawn(&mut browser, 60, 12), "file 49 "), "does not scroll without need");
        keys(&mut browser, "g");
        assert!(has(&drawn(&mut browser, 60, 12), "file 0 "));
    }

    #[test]
    fn a_search_says_what_it_found_and_where() {
        let mut browser = sample();
        keys(&mut browser, "/beach");
        let lines = drawn(&mut browser, 80, 10);
        assert!(lines[1].starts_with("Search: beach") && lines[1].ends_with("1 found, 400 B"));
        assert!(lines[4].starts_with("■ beach.mp4  videos/holiday"), "{lines:#?}");
        keys(&mut browser, "x");
        assert_eq!(drawn(&mut browser, 80, 10)[4], "Nothing found.");
    }

    #[test]
    fn text_is_shortened_to_fit() {
        assert_eq!(fit("holiday", 4), "hol…");
        assert_eq!(fit("日本語", 4), "日… ");
        assert_eq!(fit("a", 3), "a  ");
        assert_eq!(fit("abc", 0), "");
        assert_eq!(fit_end("/home/videos", 7), "…videos");
        assert_eq!(fit_end("/home", 5), "/home");
    }

    #[test]
    fn bars_grow_in_small_steps() {
        assert_eq!(bar(0.0).trim(), "");
        assert_eq!(bar(1.0), "█".repeat(BAR));
        assert_eq!(bar(0.55).trim(), "█████▌");
    }
}
