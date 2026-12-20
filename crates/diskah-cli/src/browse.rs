//! Looking around in a folder with the keyboard.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use diskah_core::{
    KindTotal, Kinds, Matches, NodeId, Progress, Query, ROOT, Scan, ScanError, Sort, SortBy,
    rescan, scan, totals_by_extension,
};
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::{METRIC, Problem, draw};

/// Enough to find what matters, and few enough to sort at once.
const LARGEST: usize = 500;
const FOUND: usize = 10_000;

pub fn run(folder: &Path) -> Result<(), Problem> {
    let mut terminal = ratatui::try_init()?;
    let result = look_around(&mut terminal, folder.to_owned());
    ratatui::restore();
    result
}

fn look_around(terminal: &mut DefaultTerminal, folder: PathBuf) -> Result<(), Problem> {
    let first = wait_for(terminal, move |progress| scan(&folder, progress))?;
    let mut browser = Browser::new(first);
    loop {
        terminal.draw(|frame| draw::browser(frame, &mut browser))?;
        let Event::Key(key) = event::read()? else { continue };
        match browser.press(key) {
            Next::Stay => {}
            Next::Quit => return Ok(()),
            Next::Rescan => {
                let old = browser.scan.clone();
                let again = wait_for(terminal, move |progress| {
                    rescan(&old.tree, old.memory.as_ref(), progress)
                });
                match again {
                    Ok(new) => browser.replace(new),
                    Err(Problem::Scan(ScanError::Cancelled)) => {}
                    Err(problem) => return Err(problem),
                }
            }
        }
    }
}

/// Shows how far it is, and lets it be stopped.
fn wait_for(
    terminal: &mut DefaultTerminal,
    work: impl FnOnce(&Progress) -> Result<Scan, ScanError> + Send + 'static,
) -> Result<Scan, Problem> {
    let progress = Arc::new(Progress::default());
    let shared = progress.clone();
    let work = thread::spawn(move || work(&shared));
    while !work.is_finished() {
        terminal.draw(|frame| draw::progress(frame, &progress))?;
        if event::poll(Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
            && (is_interrupt(key) || matches!(shortcut(key), KeyCode::Char('q') | KeyCode::Esc))
        {
            progress.cancel();
        }
    }
    let result = work.join().map_err(|_| io::Error::other("The scan ended unexpectedly."))?;
    Ok(result?)
}

fn is_interrupt(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && shortcut(key) == KeyCode::Char('c')
}

/// Keys for shortcuts, and what the same keys type on other keyboards.
const KEYS: &str = "cdghjklmnrsuq/";
const OTHER_KEYBOARDS: [&str; 5] = [
    // Arabic and Hebrew. Written out, they would be shown from right to left.
    "\u{624}\u{64a}\u{644}\u{627}\u{62a}\u{646}\u{645}\u{629}\u{649}\u{642}\u{633}\u{639}\u{636}\u{638}",
    "\u{5d1}\u{5d2}\u{5e2}\u{5d9}\u{5d7}\u{5dc}\u{5da}\u{5e6}\u{5de}\u{5e8}\u{5d3}\u{5d5}",
    // Russian, Ukrainian and Greek.
    "свпролдьткыгй",
    "свпролдьткігй",
    "ψδγηξκλμνρσθ",
];

/// Which shortcut a key is for, also if another alphabet or Caps Lock is on.
fn shortcut(key: KeyEvent) -> KeyCode {
    let KeyCode::Char(typed) = key.code else { return key.code };
    if typed == 'G' {
        return key.code;
    }
    let typed = typed.to_lowercase().next().unwrap_or(typed);
    let same_key = OTHER_KEYBOARDS.iter().find_map(|keyboard| {
        let at = keyboard.chars().position(|c| c == typed)?;
        KEYS.chars().nth(at)
    });
    KeyCode::Char(same_key.unwrap_or(typed))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Stay,
    Quit,
    Rescan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Contents,
    Largest,
    Types,
}

impl Tab {
    pub const ALL: [(Tab, &str); 3] =
        [(Tab::Contents, "Contents"), (Tab::Largest, "Largest files"), (Tab::Types, "File types")];
}

pub struct Search {
    pub text: String,
    /// Whether keys go into the text.
    pub typing: bool,
    pub matches: Matches,
    /// How many there are, and the space they take. Not all may be listed.
    pub found: (usize, u64),
}

pub struct Browser {
    pub scan: Arc<Scan>,
    pub kinds: Kinds,
    pub folder: NodeId,
    pub tab: Tab,
    pub sort: Sort,
    /// Takes the place of the tabs.
    pub search: Option<Search>,
    /// What is listed, except for types.
    pub items: Vec<NodeId>,
    pub types: Vec<KindTotal>,
    /// The line in the list, not what is on it.
    pub selected: usize,
    /// The first line in view, and how many fit. Set when drawing.
    pub top: usize,
    pub height: usize,
    pub map: bool,
}

impl Browser {
    pub fn new(scan: Scan) -> Self {
        let mut browser = Self {
            kinds: Kinds::new(&scan.tree),
            scan: Arc::new(scan),
            folder: ROOT,
            tab: Tab::Contents,
            sort: Sort::LARGEST_FIRST,
            search: None,
            items: Vec::new(),
            types: Vec::new(),
            selected: 0,
            top: 0,
            height: 10,
            map: true,
        };
        browser.list(None);
        browser
    }

    /// Goes on with a newer scan in the same place, or the closest there is.
    fn replace(&mut self, scan: Scan) {
        let (old, new) = (&self.scan.tree, &scan.tree);
        let selected = self.item().and_then(|id| new.find(&old.path(id)));
        let folder = old.path(self.folder);
        let is_folder = |&id: &NodeId| new.node(id).is_dir();
        self.folder =
            folder.ancestors().find_map(|path| new.find(path).filter(is_folder)).unwrap_or(ROOT);
        self.kinds = Kinds::new(new);
        self.scan = Arc::new(scan);
        if let Some(search) = self.search.take() {
            self.search_for(search.text, search.typing);
        }
        self.list(selected);
    }

    /// What is selected. None on an empty list and on a file type.
    pub fn item(&self) -> Option<NodeId> {
        self.items.get(self.selected).copied()
    }

    pub fn lines(&self) -> usize {
        self.items.len().max(self.types.len())
    }

    /// Works out what is listed, with `selected` selected if it is there.
    fn list(&mut self, selected: Option<NodeId>) {
        (self.items, self.types) = (Vec::new(), Vec::new());
        let tree = &self.scan.tree;
        let mut limit = FOUND;
        match (&mut self.search, self.tab) {
            (Some(search), _) => {
                let found = search.matches.below(tree, self.folder, METRIC);
                search.found = (found.items.len(), found.weight);
                self.items = found.items;
            }
            (None, Tab::Contents) => {
                self.items = tree.children(self.folder).collect();
                limit = self.items.len();
            }
            (None, Tab::Largest) => {
                self.items = tree.largest_files(self.folder, METRIC, LARGEST);
            }
            (None, Tab::Types) => self.types = totals_by_extension(tree, self.folder, METRIC),
        }
        self.items = self.sort.first(tree, METRIC, &self.items, limit);
        let line = selected.and_then(|id| self.items.iter().position(|&item| item == id));
        self.selected = line.unwrap_or(0);
        self.top = 0;
    }

    fn search_for(&mut self, text: String, typing: bool) {
        let matches = Matches::new(&self.scan.tree, &Query::new(&text));
        self.search = Some(Search { text, typing, matches, found: (0, 0) });
    }

    pub fn press(&mut self, key: KeyEvent) -> Next {
        if key.kind == KeyEventKind::Release {
            return Next::Stay;
        }
        if is_interrupt(key) {
            return Next::Quit;
        }
        match shortcut(key) {
            KeyCode::Up => self.step(-1),
            KeyCode::Down => self.step(1),
            KeyCode::PageUp => self.step(1 - self.height as isize),
            KeyCode::PageDown => self.step(self.height as isize - 1),
            _ if self.search.as_ref().is_some_and(|search| search.typing) => self.type_in(key),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.selected = self.lines().saturating_sub(1),
            KeyCode::Char('k') => self.step(-1),
            KeyCode::Char('j') => self.step(1),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.enter(),
            KeyCode::Esc if self.search.is_some() => self.end_search(),
            KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h' | 'u') => self.leave(),
            KeyCode::Tab => self.turn_to(1),
            KeyCode::BackTab => self.turn_to(Tab::ALL.len() - 1),
            KeyCode::Char('/') => match &mut self.search {
                Some(search) => search.typing = true,
                None => {
                    self.search_for(String::new(), true);
                    self.list(None);
                }
            },
            KeyCode::Char('n') => self.sort_by(SortBy::Name),
            KeyCode::Char('s') => self.sort_by(SortBy::Size),
            KeyCode::Char('d') => self.sort_by(SortBy::Date),
            KeyCode::Char('m') => self.map = !self.map,
            KeyCode::Char('r') => return Next::Rescan,
            KeyCode::Char('q') => return Next::Quit,
            _ => {}
        }
        Next::Stay
    }

    fn type_in(&mut self, key: KeyEvent) {
        let Some(search) = &mut self.search else { return };
        let mut text = search.text.clone();
        match key.code {
            KeyCode::Esc => return self.end_search(),
            KeyCode::Enter => {
                search.typing = false;
                if text.trim().is_empty() {
                    self.end_search();
                }
                return;
            }
            KeyCode::Backspace if text.is_empty() => return self.end_search(),
            KeyCode::Backspace => {
                text.pop();
            }
            // AltGr counts as both.
            KeyCode::Char(c)
                if key.modifiers.contains(KeyModifiers::ALT)
                    == key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                text.push(c);
            }
            _ => return,
        }
        self.search_for(text, true);
        self.list(None);
    }

    fn end_search(&mut self) {
        self.search = None;
        self.list(None);
    }

    fn step(&mut self, lines: isize) {
        let last = self.lines().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(lines).min(last);
    }

    fn turn_to(&mut self, steps: usize) {
        let at = Tab::ALL.iter().position(|(tab, _)| *tab == self.tab).unwrap_or(0);
        self.tab = Tab::ALL[(at + steps) % Tab::ALL.len()].0;
        self.search = None;
        self.list(None);
    }

    fn sort_by(&mut self, by: SortBy) {
        let descending = match self.sort.by == by {
            true => !self.sort.descending,
            false => by != SortBy::Name,
        };
        self.sort = Sort { by, descending };
        let selected = self.item();
        if self.tab != Tab::Types || self.search.is_some() {
            self.list(selected);
        }
    }

    /// Opens a folder, goes to where a file is, or lists all files of a type.
    fn enter(&mut self) {
        if let Some(of_type) = self.types.get(self.selected) {
            if !of_type.extension.is_empty() {
                self.search_for(format!("*.{}", of_type.extension), false);
                self.list(None);
            }
            return;
        }
        let Some(id) = self.item() else { return };
        let node = self.scan.tree.node(id);
        let is_listed_here = self.search.is_none() && self.tab == Tab::Contents;
        let (folder, selected) = match (node.is_dir(), is_listed_here) {
            (true, _) => (id, None),
            (false, true) => return,
            (false, false) => (node.parent, Some(id)),
        };
        (self.folder, self.tab, self.search) = (folder, Tab::Contents, None);
        self.list(selected);
    }

    /// Ends the search, or else goes up one folder.
    fn leave(&mut self) {
        if self.search.is_some() {
            return self.end_search();
        }
        if self.folder != ROOT {
            let left = self.folder;
            self.folder = self.scan.tree.node(left).parent;
            self.list(Some(left));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::tests::sample;

    pub fn browser() -> Browser {
        Browser::new(Scan::of(sample()))
    }

    /// Each character is a key.
    pub fn keys(browser: &mut Browser, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\t' => KeyCode::Tab,
                '←' => KeyCode::Left,
                '↓' => KeyCode::Down,
                '⌫' => KeyCode::Backspace,
                '⎋' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            assert_eq!(browser.press(code.into()), Next::Stay);
        }
    }

    fn names(browser: &Browser) -> Vec<String> {
        browser.items.iter().map(|&id| crate::name(&browser.scan.tree, id)).collect()
    }

    fn folder(browser: &Browser) -> String {
        browser.scan.tree.name(browser.folder).to_string_lossy().into_owned()
    }

    fn selected(browser: &Browser) -> String {
        browser.scan.tree.name(browser.item().unwrap()).to_string_lossy().into_owned()
    }

    #[test]
    fn folders_are_opened_and_left_again() {
        let mut browser = browser();
        assert_eq!(selected(&browser), "videos");
        keys(&mut browser, "↓\n");
        assert_eq!((folder(&browser).as_str(), selected(&browser).as_str()), ("music", "song.mp3"));
        keys(&mut browser, "\n");
        assert_eq!(folder(&browser), "music", "a file cannot be opened");
        keys(&mut browser, "←");
        assert_eq!(selected(&browser), "music");
        keys(&mut browser, "←←G");
        assert_eq!(selected(&browser), "notes.txt");
        keys(&mut browser, "jjg");
        assert_eq!(selected(&browser), "videos");
    }

    #[test]
    fn the_largest_files_lead_to_where_they_are() {
        let mut browser = browser();
        keys(&mut browser, "\t");
        assert_eq!(selected(&browser), "beach.mp4");
        keys(&mut browser, "\n");
        assert_eq!(folder(&browser), "holiday");
        assert_eq!(selected(&browser), "beach.mp4");
        assert_eq!(browser.tab, Tab::Contents);
    }

    #[test]
    fn a_type_leads_to_all_of_its_files() {
        let mut browser = browser();
        keys(&mut browser, "\t\t");
        assert_eq!(browser.types[0].extension, "mp4");
        keys(&mut browser, "\n");
        assert_eq!(names(&browser), ["beach.mp4", "cat.mp4"]);
        keys(&mut browser, "←");
        assert_eq!(browser.tab, Tab::Types);
        assert!(browser.search.is_none());
    }

    #[test]
    fn searching_takes_every_key_until_enter() {
        let mut browser = browser();
        keys(&mut browser, "/sonqg⌫⌫g");
        assert_eq!(names(&browser), ["song.mp3", "song.txt"]);
        assert_eq!(browser.search.as_ref().unwrap().found, (2, 150));
        keys(&mut browser, "\n↓\n");
        assert_eq!(folder(&browser), "music");
        assert_eq!(selected(&browser), "song.txt");
        assert!(browser.search.is_none());

        keys(&mut browser, "/⌫/x⎋");
        assert!(browser.search.is_none());
        assert_eq!(browser.lines(), 2);
        assert_eq!(browser.press(KeyCode::Char('q').into()), Next::Quit);
    }

    #[test]
    fn shortcuts_are_the_same_keys_on_other_keyboards() {
        let control = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        // Arabic, Hebrew, Russian and Greek.
        for (name, interrupt) in
            [('\u{649}', '\u{624}'), ('\u{5de}', '\u{5d1}'), ('т', 'с'), ('ν', 'ψ'), ('N', 'C')]
        {
            let mut browser = browser();
            assert_eq!(browser.press(KeyCode::Char(name).into()), Next::Stay);
            assert_eq!(browser.sort.by, SortBy::Name);
            // A search is for what was typed.
            keys(&mut browser, &format!("/{name}"));
            assert_eq!(browser.search.as_ref().unwrap().text, name.to_string());
            assert_eq!(browser.press(control(interrupt)), Next::Quit);
        }
        for quit in ['q', 'Q', '\u{636}', 'й'] {
            assert_eq!(browser().press(KeyCode::Char(quit).into()), Next::Quit);
        }
        assert!(OTHER_KEYBOARDS.iter().all(|keys| (12..=14).contains(&keys.chars().count())));
    }

    #[test]
    fn it_is_sorted_by_any_column() {
        let mut browser = browser();
        keys(&mut browser, "n");
        assert_eq!(names(&browser)[0], crate::name(&browser.scan.tree, browser.items[0]));
        assert!(names(&browser)[0].starts_with("music"));
        assert_eq!(selected(&browser), "videos", "stays on what was selected");
        keys(&mut browser, "n");
        assert!(names(&browser)[0].starts_with("videos"));
        keys(&mut browser, "ss");
        assert_eq!(names(&browser)[0], "notes.txt");
        keys(&mut browser, "d");
        assert_eq!(names(&browser)[0], "notes.txt", "the only one with a date");
    }

    #[test]
    fn another_scan_goes_on_in_the_same_place() {
        let mut browser = browser();
        keys(&mut browser, "\n↓");
        assert_eq!(selected(&browser), "cat.mp4");
        browser.replace(Scan::of(sample()));
        assert_eq!((folder(&browser).as_str(), selected(&browser).as_str()), ("videos", "cat.mp4"));
        keys(&mut browser, "\t");
        let mut smaller = sample();
        smaller.remove(browser.folder);
        browser.replace(Scan::of(smaller));
        assert_eq!(browser.folder, ROOT);
    }

    #[test]
    fn an_empty_folder_can_be_looked_at() {
        let mut browser = Browser::new(Scan::of(diskah_core::Tree::from_files("/x".into(), &[])));
        keys(&mut browser, "jk\n←\t\n\t\n/a\n⎋nsdG");
        assert_eq!(browser.lines(), 0);
    }
}
