//! diskah for the terminal: look around in a folder, or print a list of what
//! takes up the most space in it. Never changes or deletes anything.

mod args;
mod browse;
mod draw;
mod map;
#[cfg(test)]
mod picture;
mod print;

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use diskah_core::{
    Comparing, Metric, NodeId, Progress, ROOT, ScanError, Stage, Tree, WORTH_COMPARING, candidates,
    find_duplicates, format_count, format_size, scan,
};
use ratatui::crossterm::{cursor, execute, style, terminal};

use crate::args::{List, Request};

const METRIC: Metric = Metric::OnDisk;

fn main() -> ExitCode {
    let can_browse = io::stdin().is_terminal() && io::stdout().is_terminal();
    let request = match args::parse(std::env::args_os().skip(1), can_browse) {
        Ok(request) => request,
        Err(problem) => {
            eprintln!("{problem}\nSee diskah-cli --help.");
            return ExitCode::from(2);
        }
    };
    let mut out = io::BufWriter::new(io::stdout().lock());
    let result = match request {
        Request::Help => out.write_all(args::HELP.as_bytes()).map_err(Problem::from),
        Request::Version => {
            writeln!(out, "diskah-cli {}", env!("CARGO_PKG_VERSION")).map_err(Problem::from)
        }
        Request::Browse(folder) => {
            drop(out);
            return finish(browse::run(&folder));
        }
        Request::Print { folder, list, count } => print(&mut out, &folder, &list, count),
    };
    finish(result.and_then(|()| Ok(out.flush()?)))
}

fn finish(result: Result<(), Problem>) -> ExitCode {
    match result {
        Ok(()) | Err(Problem::Scan(ScanError::Cancelled)) => ExitCode::SUCCESS,
        // Whoever was reading has seen enough, as with `| head`.
        Err(Problem::Terminal(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::SUCCESS
        }
        Err(Problem::Terminal(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
        Err(Problem::Scan(error)) => {
            eprintln!("{}", clean(&error.to_string()));
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
enum Problem {
    Terminal(io::Error),
    Scan(ScanError),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Terminal(error)
    }
}

impl From<ScanError> for Problem {
    fn from(error: ScanError) -> Self {
        Self::Scan(error)
    }
}

fn print(out: &mut impl Write, folder: &Path, list: &List, count: usize) -> Result<(), Problem> {
    let progress = Arc::new(Progress::default());
    let scan = with_status(
        || scan(folder, &progress),
        || {
            let (files, size) = (format_count(progress.files()), format_size(progress.allocated()));
            format!("Scanning: {files} files, {size}")
        },
    )?;
    let mut incomplete = scan.unreadable.len() as u64;
    let mut what = ["folder", "folders", "read"];
    if *list == List::Duplicates {
        let files = candidates(&scan.tree, ROOT, WORTH_COMPARING);
        let progress = Comparing::default();
        let found = with_status(
            || find_duplicates(files, &progress),
            || match progress.stage() {
                Stage::Samples { done, files } => {
                    let (done, files) = (format_count(done), format_count(files));
                    format!("Comparing parts of {files} files: {done}")
                }
                Stage::Contents { done, bytes } => {
                    format!("Comparing {}: {}", format_size(bytes), percent(done, bytes))
                }
            },
        )
        .unwrap_or_default();
        (incomplete, what) = (found.unreadable.into(), ["file", "files", "compared"]);
        print::duplicates(out, &scan.tree, found, count)?;
    } else {
        print::list(out, &scan, list, count)?;
    }
    out.flush()?;
    let [one, several, done] = what;
    match incomplete {
        0 => {}
        1 => eprintln!("\n1 {one} could not be {done}."),
        n => eprintln!("\n{} {several} could not be {done}.", format_count(n)),
    }
    Ok(())
}

/// Says how far it is, if there is somebody to read it.
fn with_status<T: Send>(work: impl FnOnce() -> T + Send, status: impl Fn() -> String) -> T {
    let mut out = io::stderr();
    if !out.is_terminal() {
        return work();
    }
    thread::scope(|scope| {
        let waiting = thread::current();
        let work = scope.spawn(move || {
            let result = work();
            waiting.unpark();
            result
        });
        let clear = terminal::Clear(terminal::ClearType::CurrentLine);
        // Nothing to be done if it cannot be written.
        loop {
            thread::park_timeout(Duration::from_millis(200));
            if work.is_finished() {
                let _ = execute!(out, clear, cursor::MoveToColumn(0));
                return work.join().unwrap();
            }
            let status = style::Print(status());
            let _ = execute!(out, cursor::MoveToColumn(0), clear, status);
        }
    })
}

/// A share of the whole, as short as possible.
fn percent(part: u64, whole: u64) -> String {
    match (part as f64 / whole.max(1) as f64 * 100.0).round() as u64 {
        0 if part > 0 => "<1%".to_owned(),
        percent => format!("{percent}%"),
    }
}

/// With a separator at the end if it is a folder.
fn name(tree: &Tree, id: NodeId) -> String {
    let node = tree.node(id);
    let is_folder = node.is_dir() && !node.flags.contains(diskah_core::Flags::LINK);
    let end = if is_folder { std::path::MAIN_SEPARATOR_STR } else { "" };
    clean(&tree.name(id).to_string_lossy()) + end
}

/// Names can contain nearly anything, including commands for the terminal and
/// what turns the direction of the text around.
fn clean(text: &str) -> String {
    let is_odd = |c: char| {
        c.is_control()
            || matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.replace(is_odd, "\u{fffd}")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Tree {
        let files = [
            ("videos/holiday/beach.mp4", 400),
            ("videos/cat.mp4", 100),
            ("music/song.mp3", 100),
            ("music/song.txt", 50),
            ("notes.txt", 50),
        ];
        let mut tree = Tree::from_files("/data".into(), &files);
        let notes = tree.find(Path::new("/data/notes.txt")).unwrap();
        tree.set_modified(notes, 1_700_000_000);
        tree
    }

    #[test]
    fn names_cannot_control_the_terminal() {
        assert_eq!(clean("a\u{1b}[2Jb\n.mp4"), "a\u{fffd}[2Jb\u{fffd}.mp4");
        assert_eq!(clean("gpj\u{202e}.exe"), "gpj\u{fffd}.exe");
        assert_eq!(clean("Müller – 日本.txt"), "Müller – 日本.txt");
    }

    #[test]
    fn shares_are_never_rounded_down_to_nothing() {
        for (part, whole, expected) in
            [(0, 10, "0%"), (1, 1000, "<1%"), (1, 3, "33%"), (5, 5, "100%"), (0, 0, "0%")]
        {
            assert_eq!(percent(part, whole), expected);
        }
    }
}
