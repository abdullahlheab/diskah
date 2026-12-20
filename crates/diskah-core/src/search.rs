//! Finding files and folders by name.

use std::ffi::OsStr;

use rayon::prelude::*;
use unicode_normalization::UnicodeNormalization;

use crate::tree::{Flags, Metric, NodeId, ROOT, Tree};

/// What to look for, as typed by someone.
///
/// All words have to be somewhere in the name, in any order. If there is a `*`
/// or `?` in it, the whole name has to fit instead, as with `*.mp4`. Upper and
/// lower case make no difference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    words: Vec<String>,
    /// Instead of `words`.
    pattern: Option<Vec<char>>,
}

impl Query {
    pub fn new(text: &str) -> Self {
        let text = plain(text.trim());
        if text.contains(['*', '?']) {
            return Self { words: Vec::new(), pattern: Some(text.chars().collect()) };
        }
        Self { words: text.split_whitespace().map(str::to_owned).collect(), pattern: None }
    }

    /// Asks for nothing, and therefore matches nothing.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.pattern.is_none()
    }

    pub fn matches(&self, name: &OsStr) -> bool {
        let bytes = name.as_encoded_bytes();
        if let Some(pattern) = &self.pattern {
            if bytes.is_ascii() {
                return fits(pattern, bytes.len(), |i| bytes[i].to_ascii_lowercase().into());
            }
            let name: Vec<char> = plain(&name.to_string_lossy()).chars().collect();
            return fits(pattern, name.len(), |i| name[i]);
        }
        let mut full = None;
        !self.words.is_empty()
            && self.words.iter().all(|word| {
                if word.is_ascii() {
                    return contains(bytes, word.as_bytes());
                }
                // Much slower, but few names get here.
                !bytes.is_ascii()
                    && full.get_or_insert_with(|| plain(&name.to_string_lossy())).contains(word)
            })
    }
}

/// Lower case, and with accents always written the same way. Names that come
/// from a Mac usually have them as separate characters.
fn plain(text: &str) -> String {
    if text.is_ascii() { text.to_ascii_lowercase() } else { text.to_lowercase().nfc().collect() }
}

/// `word` must be lower case.
fn contains(name: &[u8], word: &[u8]) -> bool {
    let Some((first, rest)) = word.split_first() else { return true };
    let Some(last) = name.len().checked_sub(word.len()) else { return false };
    (0..=last).any(|start| {
        name[start].to_ascii_lowercase() == *first
            && name[start + 1..][..rest.len()].eq_ignore_ascii_case(rest)
    })
}

/// Whether the pattern covers all characters of a name that is this long.
fn fits(pattern: &[char], len: usize, character: impl Fn(usize) -> char) -> bool {
    let (mut p, mut n) = (0, 0);
    // The last `*`, and how much of the name it covers so far.
    let mut star = None;
    while n < len {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == character(n) => {
                p += 1;
                n += 1;
            }
            _ => {
                let Some((at, covered)) = star else { return false };
                star = Some((at, covered + 1));
                (p, n) = (at + 1, covered + 1);
            }
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// Its name matches.
const MATCH: u8 = 1;
/// It is somewhere in a folder that matches.
const WITHIN: u8 = 1 << 1;
/// There is a match somewhere in it.
const AROUND: u8 = 1 << 2;

/// Where in a tree the matches are. Outdated once something is removed.
pub struct Matches(Vec<u8>);

/// Matches below a folder.
#[derive(Default)]
pub struct Found {
    /// In no particular order.
    pub items: Vec<NodeId>,
    /// Counts what is in a matching folder only once.
    pub weight: u64,
}

impl Matches {
    /// The scanned folder itself never matches, and neither does hidden space.
    pub fn new(tree: &Tree, query: &Query) -> Self {
        let marks = (0..tree.len() as NodeId)
            .into_par_iter()
            .map(|id| {
                let is_match =
                    id != ROOT && !tree.node(id).is_hidden() && query.matches(tree.name(id));
                if is_match { MATCH } else { 0 }
            })
            .collect();
        Self::around(tree, marks)
    }

    /// As if exactly these had been searched for.
    pub fn of(tree: &Tree, items: &[NodeId]) -> Self {
        let mut marks = vec![0; tree.len()];
        for &id in items {
            marks[id as usize] = MATCH;
        }
        Self::around(tree, marks)
    }

    /// Marks what is in and around all that is marked as a match.
    fn around(tree: &Tree, mut marks: Vec<u8>) -> Self {
        // Contents come after their folder.
        for id in 1..tree.len() {
            if marks[tree.node(id as NodeId).parent as usize] & (MATCH | WITHIN) != 0 {
                marks[id] |= WITHIN;
            }
        }
        for id in (1..tree.len()).rev() {
            let node = tree.node(id as NodeId);
            if marks[id] & (MATCH | AROUND) != 0 && !node.flags.contains(Flags::REMOVED) {
                marks[node.parent as usize] |= AROUND;
            }
        }
        Self(marks)
    }

    fn has(&self, id: NodeId, marks: u8) -> bool {
        self.0[id as usize] & marks != 0
    }

    pub fn is_match(&self, id: NodeId) -> bool {
        self.has(id, MATCH)
    }

    /// Whether it matches, or is somewhere in a folder that does.
    pub fn includes(&self, id: NodeId) -> bool {
        self.has(id, MATCH | WITHIN)
    }

    /// Whether anything in this folder matches, at any depth.
    pub fn any_in(&self, folder: NodeId) -> bool {
        self.has(folder, AROUND)
    }

    pub fn below(&self, tree: &Tree, folder: NodeId, metric: Metric) -> Found {
        let mut found = Found::default();
        let mut pending = vec![(folder, false)];
        while let Some((folder, counted)) = pending.pop() {
            for id in tree.children(folder) {
                let is_match = self.is_match(id);
                if is_match {
                    found.items.push(id);
                    if !counted {
                        found.weight += tree.node(id).weight(metric);
                    }
                }
                if self.any_in(id) {
                    pending.push((id, counted || is_match));
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::tests::sample;
    use crate::tree::{Hidden, HiddenSpace};

    fn matches(query: &str, name: &str) -> bool {
        Query::new(query).matches(name.as_ref())
    }

    #[test]
    fn every_word_has_to_be_in_the_name() {
        for (query, name, expected) in [
            ("holiday", "My Holiday 2025.mp4", true),
            ("HOLIDAY", "my holiday 2025.mp4", true),
            ("2025 holiday", "My Holiday 2025.mp4", true),
            ("  holiday   .mp4 ", "Holiday.MP4", true),
            ("holiday 2024", "My Holiday 2025.mp4", false),
            ("holidays", "holiday", false),
            ("day", "holiday", true),
            ("aab", "aaab", true),
            ("", "holiday", false),
            ("  ", "holiday", false),
        ] {
            assert_eq!(matches(query, name), expected, "{query:?} in {name:?}");
        }
    }

    #[test]
    fn case_and_accents_do_not_depend_on_how_a_name_is_stored() {
        assert!(matches("ÜBER", "Das über.txt"));
        assert!(matches("résumé", "RÉSUMÉ.pdf"));
        // Accents as separate characters, as a Mac stores them.
        assert!(matches("résumé", "re\u{301}sume\u{301}.pdf"));
        assert!(matches("re\u{301}sume\u{301}", "résumé.pdf"));
        assert!(matches("résumé *", "re\u{301}sume\u{301} 2.pdf"));
        assert!(matches("أحمد", "ا\u{654}حمد.docx"));
        assert!(!matches("über", "uber.txt"));
    }

    #[test]
    fn with_a_star_or_question_mark_the_whole_name_has_to_fit() {
        for (query, name, expected) in [
            ("*.mp4", "Clip.MP4", true),
            ("*.mp4", "clip.mp4.part", false),
            ("clip*", "clip.mp4", true),
            ("clip*", "my clip.mp4", false),
            ("my clip ?.mp4", "My clip 1.mp4", true),
            ("my clip ?.mp4", "My clip 10.mp4", false),
            ("*a*b*", "xxaxxbaxx", true),
            ("*a*b*", "xxbxxa", false),
            ("*aab", "aaab", true),
            ("*", "anything", true),
            ("?", "", false),
            ("***", "", true),
        ] {
            assert_eq!(matches(query, name), expected, "{query:?} in {name:?}");
        }
    }

    #[test]
    fn finds_files_and_folders_and_counts_their_space_once() {
        let mut tree = sample(&[
            ("movies/holiday.mp4", 600),
            ("movies/party.mp4", 300),
            ("docs/movies.txt", 50),
            ("old movies/more movies/a.mp4", 20),
            ("notes", 5),
        ]);
        tree.add_hidden(&Hidden { name: "movies".to_owned(), space: HiddenSpace::Bytes(7) });
        let id = |name: &str| (0..tree.len() as NodeId).find(|&id| tree.name(id) == name).unwrap();
        let matches = Matches::new(&tree, &Query::new("movies"));

        let found = |folder| {
            let Found { items, weight } = matches.below(&tree, folder, Metric::OnDisk);
            let mut names: Vec<_> =
                items.iter().map(|&id| tree.name(id).to_str().unwrap()).collect();
            names.sort_unstable();
            (names, weight)
        };
        let all = vec!["more movies", "movies", "movies.txt", "old movies"];
        assert_eq!(found(ROOT), (all, 970));
        assert_eq!(found(id("docs")), (vec!["movies.txt"], 50));
        assert_eq!(found(id("old movies")), (vec!["more movies"], 20));
        assert_eq!(found(id("more movies")), (vec![], 0));

        assert!(matches.includes(id("holiday.mp4")) && !matches.is_match(id("holiday.mp4")));
        assert!(
            matches.any_in(ROOT) && matches.any_in(id("docs")) && !matches.includes(id("docs"))
        );
        assert!(!matches.any_in(id("movies")) && !matches.includes(id("notes")));
    }

    #[test]
    fn removed_files_are_not_found() {
        let mut tree = sample(&[("x/a.mp4", 10), ("x/y/b.mp4", 20), ("z/c.mp4", 5)]);
        let id = |tree: &Tree, name: &str| {
            (0..tree.len() as NodeId).find(|&id| tree.name(id) == name).unwrap()
        };
        let y = id(&tree, "y");
        tree.remove(y);
        let z = id(&tree, "z");
        tree.remove(z);
        let matches = Matches::new(&tree, &Query::new("mp4"));
        let found = matches.below(&tree, ROOT, Metric::OnDisk);
        assert_eq!((found.items, found.weight), (vec![id(&tree, "a.mp4")], 10));
    }
}
