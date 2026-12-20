//! What was asked for on the command line.

use std::ffi::OsString;
use std::path::PathBuf;

pub const HELP: &str = "\
See what is taking up space, in the terminal. Never changes or deletes anything.

Usage: diskah-cli [OPTIONS] [FOLDER]

Without an option, it opens FOLDER, or else the current one, to look around in.
With one of these, it prints a list and is done:

  -l, --list         What is in the folder, largest first
      --largest      The largest files in it, at any depth
      --types        File types by the space they take
      --find TEXT    Files and folders with TEXT in their name, or like *.mp4
      --duplicates   Files with the same contents. Reads many of them to compare

  -n, --count N      How many lines to print at most. 20 if left out
  -h, --help         Print this
  -V, --version      Print the version
";

const DEFAULT_COUNT: usize = 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Help,
    Version,
    /// To look around in.
    Browse(PathBuf),
    Print {
        folder: PathBuf,
        list: List,
        count: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum List {
    Contents,
    Largest,
    Types,
    Find(String),
    Duplicates,
}

/// `can_browse` is false if there is nobody to look around, as in a script.
pub fn parse(
    args: impl IntoIterator<Item = OsString>,
    can_browse: bool,
) -> Result<Request, String> {
    let mut args = args.into_iter();
    let (mut folder, mut list, mut count) = (None, None, None);
    let mut only_folders = false;
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy().into_owned();
        if only_folders || !text.starts_with('-') || text == "-" {
            if folder.replace(to_folder(arg)).is_some() {
                return Err("Only one folder at a time.".to_owned());
            }
            continue;
        }
        let (option, attached) = match text.split_once('=') {
            Some((option, value)) if text.starts_with("--") => (option, Some(value.to_owned())),
            _ => (text.as_str(), None),
        };
        let takes_value = matches!(option, "--find" | "--count" | "-n");
        if attached.is_some() && !takes_value {
            return Err(format!("{option} takes no value."));
        }
        let mut value = || {
            let next = || args.next().map(|value| value.to_string_lossy().into_owned());
            attached.clone().or_else(next).ok_or_else(|| format!("{option} needs a value."))
        };
        let wanted = match option {
            "--" => {
                only_folders = true;
                continue;
            }
            "-h" | "--help" => return Ok(Request::Help),
            "-V" | "--version" => return Ok(Request::Version),
            "-n" | "--count" => {
                let value = value()?;
                let number = value.parse().ok().filter(|&number| number > 0);
                count = Some(number.ok_or_else(|| format!("“{value}” is not a number of lines."))?);
                continue;
            }
            "-l" | "--list" => List::Contents,
            "--largest" => List::Largest,
            "--types" => List::Types,
            "--find" => List::Find(value()?),
            "--duplicates" => List::Duplicates,
            _ => return Err(format!("There is no option {option}.")),
        };
        if list.replace(wanted).is_some() {
            return Err("Only one list at a time.".to_owned());
        }
    }
    let folder = folder.unwrap_or_else(|| PathBuf::from("."));
    if list.is_none() && count.is_none() && can_browse {
        return Ok(Request::Browse(folder));
    }
    let (list, count) = (list.unwrap_or(List::Contents), count.unwrap_or(DEFAULT_COUNT));
    Ok(Request::Print { folder, list, count })
}

/// On Windows, `"C:\"` arrives as `C:"`, since the backslash is taken to belong
/// to the quote.
fn to_folder(arg: OsString) -> PathBuf {
    if cfg!(windows)
        && let Some(path) = arg.to_str().and_then(|arg| arg.strip_suffix('"'))
    {
        return PathBuf::from(format!(r"{path}\"));
    }
    PathBuf::from(arg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &str) -> Result<Request, String> {
        parse(args.split_whitespace().map(OsString::from), true)
    }

    fn print(folder: &str, list: List, count: usize) -> Result<Request, String> {
        Ok(Request::Print { folder: folder.into(), list, count })
    }

    #[test]
    fn without_options_it_is_for_looking_around() {
        assert_eq!(read(""), Ok(Request::Browse(".".into())));
        assert_eq!(read("some/folder"), Ok(Request::Browse("some/folder".into())));
        assert_eq!(parse([], false), print(".", List::Contents, 20));
    }

    #[test]
    fn options_go_before_and_after_the_folder() {
        assert_eq!(read("--largest here"), print("here", List::Largest, 20));
        assert_eq!(read("here --types -n 5"), print("here", List::Types, 5));
        assert_eq!(read("--find=*.mp4 --count=7"), print(".", List::Find("*.mp4".into()), 7));
        assert_eq!(read("--find a=b"), print(".", List::Find("a=b".into()), 20));
        assert_eq!(read("-n 3"), print(".", List::Contents, 3));
        assert_eq!(read("--duplicates -- -odd"), print("-odd", List::Duplicates, 20));
        assert_eq!(read("--list --help"), Ok(Request::Help));
        assert_eq!(read("-V"), Ok(Request::Version));
    }

    #[test]
    fn mistakes_are_explained() {
        for (args, expected) in [
            ("--bigest", "There is no option --bigest."),
            ("a b", "Only one folder at a time."),
            ("--types --largest", "Only one list at a time."),
            ("--find", "--find needs a value."),
            ("-n", "-n needs a value."),
            ("-n 0", "“0” is not a number of lines."),
            ("--count=many", "“many” is not a number of lines."),
            ("--types=5", "--types takes no value."),
        ] {
            assert_eq!(read(args), Err(expected.to_owned()), "{args}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_quoted_drive_is_still_a_drive() {
        assert_eq!(read("C:\""), Ok(Request::Browse(r"C:\".into())));
    }
}
