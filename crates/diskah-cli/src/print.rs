//! Lists to read or to hand on to another program.

use std::io::{self, Write};
use std::path::Path;

use diskah_core::{
    Duplicates, Flags, Matches, Metric, NodeId, Query, ROOT, Scan, Sort, Tree, format_count,
    format_size, totals_by_extension,
};

use crate::args::List;
use crate::{METRIC, clean, name, percent};

/// Duplicates are left to [`duplicates`], as they take longer to find.
pub fn list(out: &mut impl Write, scan: &Scan, list: &List, count: usize) -> io::Result<()> {
    let tree = &scan.tree;
    let total = tree.node(ROOT).weight(METRIC);
    match list {
        List::Contents => {
            let items: Vec<NodeId> = tree.children(ROOT).collect();
            summary(out, tree)?;
            for id in shown(tree, &items, count) {
                let weight = tree.node(id).weight(METRIC);
                let name = format!("{}{}", name(tree, id), remark(tree, id));
                writeln!(out, "{:>9}  {:>4}  {name}", format_size(weight), percent(weight, total))?;
            }
            more(out, items.len(), count)
        }
        List::Largest => {
            summary(out, tree)?;
            let files = tree.node(ROOT).files as usize;
            let largest = tree.largest_files(ROOT, METRIC, count.min(files));
            for &id in &largest {
                let weight = tree.node(id).weight(METRIC);
                let path = below(tree, id);
                writeln!(out, "{:>9}  {:>4}  {path}", format_size(weight), percent(weight, total))?;
            }
            more(out, files, count)
        }
        List::Types => {
            let types = totals_by_extension(tree, ROOT, METRIC);
            summary(out, tree)?;
            for of_type in types.iter().take(count) {
                let extension = match of_type.extension.as_str() {
                    "" => "without one".to_owned(),
                    extension => clean(&format!(".{extension}")),
                };
                let size = format_size(of_type.weight);
                let share = percent(of_type.weight, total);
                let files = files(of_type.files.into());
                writeln!(out, "{size:>9}  {share:>4}  {extension:<14}  {files}")?;
            }
            more(out, types.len(), count)
        }
        List::Find(text) => {
            let found = Matches::new(tree, &Query::new(text)).below(tree, ROOT, Metric::default());
            let items = format_count(found.items.len() as u64);
            writeln!(out, "{items} found, {}\n", format_size(found.weight))?;
            for id in shown(tree, &found.items, count) {
                let size = format_size(tree.node(id).weight(METRIC));
                writeln!(out, "{size:>9}  {}{}", below(tree, id), remark(tree, id))?;
            }
            more(out, found.items.len(), count)
        }
        List::Duplicates => Ok(()),
    }
}

/// What could be freed comes first.
pub fn duplicates(
    out: &mut impl Write,
    tree: &Tree,
    found: Duplicates,
    count: usize,
) -> io::Result<()> {
    let mut groups: Vec<(u64, u64, Vec<NodeId>)> = found
        .groups
        .into_iter()
        .map(|mut group| {
            let weights = || group.iter().map(|&id| tree.node(id).weight(METRIC));
            let (all, each) = (weights().sum::<u64>(), weights().max().unwrap_or(0));
            group.sort_by_cached_key(|&id| tree.path(id));
            (all - each, each, group)
        })
        .collect();
    groups.sort_by_key(|(extra, _, group)| (std::cmp::Reverse(*extra), group[0]));
    let extra: u64 = groups.iter().map(|(extra, ..)| extra).sum();
    let copies: usize = groups.iter().map(|(.., group)| group.len() - 1).sum();
    match copies {
        0 => writeln!(out, "Nothing is here twice.")?,
        1 => writeln!(out, "{} in 1 extra copy", format_size(extra))?,
        n => writeln!(out, "{} in {} extra copies", format_size(extra), format_count(n as u64))?,
    }
    for (_, each, group) in groups.iter().take(count) {
        writeln!(out, "\n{} copies, {} each", group.len(), format_size(*each))?;
        for &id in group {
            writeln!(out, "  {}", below(tree, id))?;
        }
    }
    more(out, groups.len(), count)
}

fn summary(out: &mut impl Write, tree: &Tree) -> io::Result<()> {
    let root = tree.node(ROOT);
    let path = clean(&tree.root_path().to_string_lossy());
    let (size, files) = (format_size(root.weight(METRIC)), files(root.files.into()));
    writeln!(out, "{path}\n{size} in {files}\n")
}

pub fn files(count: u64) -> String {
    match count {
        1 => "1 file".to_owned(),
        n => format!("{} files", format_count(n)),
    }
}

fn shown(tree: &Tree, items: &[NodeId], count: usize) -> Vec<NodeId> {
    Sort::LARGEST_FIRST.first(tree, METRIC, items, count.min(items.len()))
}

/// Says that the list goes on.
fn more(out: &mut impl Write, all: usize, count: usize) -> io::Result<()> {
    match all.saturating_sub(count) {
        0 => Ok(()),
        n => writeln!(out, "\nand {} more. Use --count to see them.", format_count(n as u64)),
    }
}

/// Where it is, seen from the folder that was asked for.
fn below(tree: &Tree, id: NodeId) -> String {
    let path = tree.path(id);
    let path: &Path = path.strip_prefix(tree.root_path()).unwrap_or(&path);
    clean(&path.to_string_lossy())
}

/// Why something is smaller than one might think.
pub fn remark(tree: &Tree, id: NodeId) -> &'static str {
    let flags = tree.node(id).flags;
    if flags.contains(Flags::LINK) {
        "  (link)"
    } else if flags.contains(Flags::UNREADABLE) {
        "  (not all of it can be read)"
    } else if flags.contains(Flags::ONLINE_ONLY) {
        "  (online only)"
    } else if flags.contains(Flags::EXTRA_LINK) {
        "  (counted elsewhere)"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample;

    fn printed(wanted: &List, count: usize) -> Vec<String> {
        let mut out = Vec::new();
        list(&mut out, &Scan::of(sample()), wanted, count).unwrap();
        lines(out)
    }

    fn lines(out: Vec<u8>) -> Vec<String> {
        let text = String::from_utf8(out).unwrap().replace('\\', "/");
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn contents_come_largest_first() {
        let lines = printed(&List::Contents, 20);
        assert_eq!(lines[1], "700 B in 5 files");
        assert_eq!(
            lines[3..],
            ["    500 B   71%  videos/", "    150 B   21%  music/", "     50 B    7%  notes.txt"]
        );
    }

    #[test]
    fn a_long_list_says_that_it_goes_on() {
        let lines = printed(&List::Contents, 1);
        assert_eq!(
            lines[3..],
            ["    500 B   71%  videos/", "", "and 2 more. Use --count to see them."]
        );
        let lines = printed(&List::Largest, 2);
        assert_eq!(
            lines[3..],
            [
                "    400 B   57%  videos/holiday/beach.mp4",
                "    100 B   14%  videos/cat.mp4",
                "",
                "and 3 more. Use --count to see them.",
            ]
        );
    }

    #[test]
    fn types_and_finds_are_added_up() {
        let lines = printed(&List::Types, 20);
        assert_eq!(lines[3], "    500 B   71%  .mp4            2 files");
        let lines = printed(&List::Find("*.mp4".to_owned()), 20);
        assert_eq!(lines[0], "2 found, 500 B");
        assert_eq!(lines[2], "    400 B  videos/holiday/beach.mp4");
    }

    #[test]
    fn duplicates_are_grouped() {
        let tree = sample();
        let find = |path: &str| tree.find(&tree.root_path().join(path)).unwrap();
        let copies = vec![find("videos/cat.mp4"), find("music/song.mp3")];
        let mut out = Vec::new();
        let found = Duplicates { groups: vec![copies], unreadable: 0 };
        duplicates(&mut out, &tree, found, 20).unwrap();
        assert_eq!(
            lines(out),
            [
                "100 B in 1 extra copy",
                "",
                "2 copies, 100 B each",
                "  music/song.mp3",
                "  videos/cat.mp4"
            ]
        );
        let mut out = Vec::new();
        duplicates(&mut out, &tree, Duplicates::default(), 20).unwrap();
        assert_eq!(lines(out), ["Nothing is here twice."]);
    }
}
