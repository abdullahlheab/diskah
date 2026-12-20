//! Remembering how large everything was, to see later what has changed.

use std::ffi::OsStr;
use std::ops::Range;

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

use crate::tree::{Metric, Node, NodeId, ROOT, Tree};

/// Files and folders below this size are not remembered one by one. That leaves
/// a few in a hundred, with nearly all of the space.
const SMALLEST: u64 = 1 << 20;

/// Changes whenever older versions cannot read it any more.
const FORMAT: &[u8] = b"diskah scan 1\n";
/// Far more than any drive needs, so that a broken file cannot fill the memory.
const MAX_LENGTH: usize = 1 << 30;

/// The larger files and folders of a scan, small enough to keep many of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// When it was made, in seconds since 1970.
    pub time: u64,
    /// Whether nothing was left out for lack of permission.
    pub complete: bool,
    items: Vec<Item>,
    names: Vec<u8>,
}

/// The first one is the scanned folder.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    name: Range<usize>,
    is_dir: bool,
    size: u64,
    allocated: u64,
    /// Next to each other, in order of their names.
    children: Range<usize>,
}

impl Item {
    fn weight(&self, metric: Metric) -> u64 {
        match metric {
            Metric::OnDisk => self.allocated,
            Metric::Logical => self.size,
        }
    }
}

/// How a folder differs from a [`Snapshot`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// None if it was not there, or too small to be remembered.
    pub before: Option<u64>,
    pub now: u64,
    /// In no particular order.
    pub items: Vec<Change>,
    /// What all that is too small to be remembered adds up to.
    pub small: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub item: Changed,
    /// None if it was not there, or too small to be remembered.
    pub before: Option<u64>,
    pub now: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changed {
    Here {
        id: NodeId,
        /// Where in it most of the change is, if that is in a single place.
        mostly: Option<NodeId>,
    },
    Gone {
        name: String,
        is_dir: bool,
    },
}

impl Change {
    pub fn difference(&self) -> i64 {
        difference(self.before, self.now)
    }
}

impl Changes {
    pub fn difference(&self) -> i64 {
        difference(self.before, self.now)
    }
}

fn difference(before: Option<u64>, now: u64) -> i64 {
    now as i64 - before.unwrap_or(0) as i64
}

fn is_large(node: &Node) -> bool {
    node.size.max(node.allocated) >= SMALLEST
}

impl Snapshot {
    pub fn new(tree: &Tree, time: u64, complete: bool) -> Self {
        let item = |name, node: &Node| Item {
            name,
            is_dir: node.is_dir(),
            size: node.size,
            allocated: node.allocated,
            children: 0..0,
        };
        let mut items = vec![item(0..0, tree.node(ROOT))];
        let mut names = Vec::new();
        let mut ids = vec![ROOT];
        let mut next = 0;
        while let Some(&folder) = ids.get(next) {
            let mut children: Vec<NodeId> =
                tree.children(folder).filter(|&id| is_large(tree.node(id))).collect();
            children.sort_unstable_by_key(|&id| tree.name(id));
            items[next].children = items.len()..items.len() + children.len();
            for &id in &children {
                let start = names.len();
                names.extend_from_slice(tree.name(id).as_encoded_bytes());
                items.push(item(start..names.len(), tree.node(id)));
            }
            ids.extend(children);
            next += 1;
        }
        Self { time, complete, items, names }
    }

    /// For [`Self::from_bytes`].
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut data = Vec::new();
        put(&mut data, self.time);
        put(&mut data, self.complete.into());
        put(&mut data, self.items.len() as u64);
        for item in &self.items {
            put(&mut data, item.is_dir.into());
            put(&mut data, item.name.len() as u64);
            put(&mut data, item.size);
            put(&mut data, item.allocated);
            put(&mut data, item.children.len() as u64);
        }
        data.extend_from_slice(&self.names);
        [FORMAT, &compress_to_vec(&data, 6)].concat()
    }

    /// None if it is from another version, or broken.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let data = decompress_to_vec_with_limit(bytes.strip_prefix(FORMAT)?, MAX_LENGTH).ok()?;
        let data = &mut &data[..];
        let (time, complete) = (take(data)?, take(data)? != 0);
        // Every item takes at least five bytes.
        let count = usize::try_from(take(data)?).ok().filter(|&count| count <= data.len() / 5)?;
        let mut items = Vec::with_capacity(count);
        let (mut name, mut child) = (0, 1);
        let range = |end: &mut usize, length: u64| {
            let start = *end;
            *end = start.checked_add(usize::try_from(length).ok()?)?;
            Some(start..*end)
        };
        for _ in 0..count {
            items.push(Item {
                is_dir: take(data)? != 0,
                name: range(&mut name, take(data)?)?,
                size: take(data)?,
                allocated: take(data)?,
                children: range(&mut child, take(data)?)?,
            });
        }
        let fits = name == data.len() && child == count.max(1) && count > 0;
        fits.then(|| Self { time, complete, items, names: data.to_vec() })
    }

    fn name(&self, item: &Item) -> &[u8] {
        &self.names[item.name.clone()]
    }

    fn children(&self, item: Option<&Item>) -> &[Item] {
        item.map_or(&[], |item| &self.items[item.children.clone()])
    }

    /// The one of these items that has this name.
    fn named(&self, items: &[Item], name: &OsStr) -> Option<usize> {
        items.binary_search_by(|item| self.name(item).cmp(name.as_encoded_bytes())).ok()
    }

    /// The same folder as in `tree`, if it is there.
    fn find(&self, tree: &Tree, folder: NodeId) -> Option<&Item> {
        let mut way: Vec<NodeId> = tree.ancestors(folder).filter(|&id| id != ROOT).collect();
        way.reverse();
        way.into_iter().try_fold(&self.items[0], |item, id| {
            let children = self.children(Some(item));
            self.named(children, tree.name(id)).map(|index| &children[index])
        })
    }

    /// What is different about the contents of a folder now.
    pub fn changes(&self, tree: &Tree, folder: NodeId, metric: Metric) -> Changes {
        let item = self.find(tree, folder);
        let (before, now) =
            (item.map(|item| item.weight(metric)), tree.node(folder).weight(metric));
        let earlier = self.children(item);
        let mut is_gone = vec![true; earlier.len()];
        let mut items = Vec::new();
        for (id, before) in self.compare(tree, folder, item, &mut is_gone) {
            let now = tree.node(id).weight(metric);
            let weight = before.map(|item| item.weight(metric));
            if weight == Some(now) || weight.is_none() && now < SMALLEST {
                continue;
            }
            let mostly = before.and_then(|item| self.mostly(tree, id, item, metric));
            items.push(Change { item: Changed::Here { id, mostly }, before: weight, now });
        }
        for (item, _) in earlier.iter().zip(is_gone).filter(|&(_, is_gone)| is_gone) {
            let name = String::from_utf8_lossy(self.name(item)).into_owned();
            let item_ = Changed::Gone { name, is_dir: item.is_dir };
            items.push(Change { item: item_, before: Some(item.weight(metric)), now: 0 });
        }
        let listed: i64 = items.iter().map(Change::difference).sum();
        Changes { before, now, items, small: difference(before, now) - listed }
    }

    /// Everything in a folder, with what it was before. Unmarks what is still
    /// there.
    fn compare<'a>(
        &'a self,
        tree: &'a Tree,
        folder: NodeId,
        item: Option<&'a Item>,
        is_gone: &'a mut [bool],
    ) -> impl Iterator<Item = (NodeId, Option<&'a Item>)> + 'a {
        let earlier = self.children(item);
        tree.children(folder).map(move |id| {
            let index = self.named(earlier, tree.name(id));
            let index = index.filter(|&i| earlier[i].is_dir == tree.node(id).is_dir());
            if let Some(is_gone) = index.and_then(|index| is_gone.get_mut(index)) {
                *is_gone = false;
            }
            (id, index.map(|index| &earlier[index]))
        })
    }

    /// Goes further down as long as there is one thing that most of the change
    /// is in.
    fn mostly(&self, tree: &Tree, id: NodeId, item: &Item, metric: Metric) -> Option<NodeId> {
        let change = |id, item: Option<&Item>| {
            difference(item.map(|item| item.weight(metric)), tree.node(id).weight(metric))
        };
        let (mut at, mut then) = (id, Some(item));
        while tree.node(at).is_dir()
            && let total = change(at, then)
            && let Some((next, before)) = self
                .compare(tree, at, then, &mut [])
                .max_by_key(|&(id, item)| change(id, item).saturating_mul(total.signum()))
            && change(next, before).saturating_mul(total.signum()) >= total.abs() / 4 * 3
            // Something new is all in one place by itself.
            && then.is_some()
        {
            (at, then) = (next, before);
        }
        (at != id).then_some(at)
    }

    /// All files that have become noticeably larger, or were not there at all.
    pub fn grown(&self, tree: &Tree, metric: Metric) -> Vec<NodeId> {
        let mut grown = Vec::new();
        let mut pending = vec![(ROOT, Some(&self.items[0]))];
        while let Some((folder, item)) = pending.pop() {
            for (id, before) in self.compare(tree, folder, item, &mut []) {
                let node = tree.node(id);
                if !is_large(node) {
                    continue;
                }
                if node.is_dir() {
                    pending.push((id, before));
                } else if difference(before.map(|item| item.weight(metric)), node.weight(metric))
                    >= SMALLEST as i64
                {
                    grown.push(id);
                }
            }
        }
        grown
    }
}

/// Seven bits at a time, the lowest first, so that small numbers are short.
fn put(out: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        out.push(number as u8 | 0x80);
        number >>= 7;
    }
    out.push(number as u8);
}

fn take(data: &mut &[u8]) -> Option<u64> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        number |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(number);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::tree::{Hidden, HiddenSpace};

    const MB: u64 = 1 << 20;

    fn tree(files: &[(&str, u64)]) -> Tree {
        let files: Vec<_> = files.iter().map(|&(path, size)| (path, size * MB / 10)).collect();
        Tree::from_files(PathBuf::from("/"), &files)
    }

    /// Name and difference in tenths of a MB, for the folder at `path`.
    fn changes(old: &Tree, new: &Tree, path: &str) -> (Vec<(String, i64)>, i64) {
        let snapshot = Snapshot::new(old, 0, true);
        let folder = new.find(&new.root_path().join(path)).unwrap();
        let changes = snapshot.changes(new, folder, Metric::OnDisk);
        let tenths = |bytes: i64| (bytes as f64 * 10.0 / MB as f64).round() as i64;
        let mut items: Vec<_> = changes
            .items
            .iter()
            .map(|change| {
                let name = match &change.item {
                    Changed::Here { id, mostly: None } => {
                        new.name(*id).to_string_lossy().into_owned()
                    }
                    Changed::Here { id, mostly: Some(mostly) } => {
                        let path = new.path(*mostly);
                        let path = path.strip_prefix(new.path(new.node(*id).parent)).unwrap();
                        path.display().to_string().replace('\\', "/")
                    }
                    Changed::Gone { name, .. } => format!("-{name}"),
                };
                (name, tenths(change.difference()))
            })
            .collect();
        items.sort();
        (items, tenths(changes.small))
    }

    fn list(items: &[(&str, i64)]) -> Vec<(String, i64)> {
        items.iter().map(|&(name, by)| (name.to_owned(), by)).collect()
    }

    #[test]
    fn everything_that_changed_is_found_and_adds_up() {
        let old = tree(&[
            ("same", 30),
            ("grown", 20),
            ("shrunk", 50),
            ("gone", 40),
            ("was small", 5),
            ("is small now", 15),
            ("small", 1),
            ("folder/a", 10),
        ]);
        let new = tree(&[
            ("same", 30),
            ("grown", 35),
            ("shrunk", 20),
            ("was small", 12),
            ("is small now", 5),
            ("small", 4),
            ("small too", 2),
            ("folder/a", 10),
            ("new/b", 11),
        ]);
        let expected = [
            ("-gone", -40),
            ("grown", 15),
            ("is small now", -10),
            ("new", 11),
            ("shrunk", -30),
            // All of it, since nobody remembers.
            ("was small", 12),
        ];
        // The small ones, less what was not new after all.
        assert_eq!(changes(&old, &new, ""), (list(&expected), 5 - 5));
        assert_eq!(changes(&old, &new, "folder"), (vec![], 0));
        assert_eq!(changes(&old, &new, "new"), (list(&[("b", 11)]), 0));
        assert_eq!(changes(&new, &new, ""), (vec![], 0));
    }

    #[test]
    fn a_file_in_place_of_a_folder_is_something_else() {
        let (old, new) = (tree(&[("a/b", 20)]), tree(&[("a", 30)]));
        assert_eq!(changes(&old, &new, ""), (list(&[("-a", -20), ("a", 30)]), 0));
    }

    #[test]
    fn it_says_where_most_of_a_change_is() {
        let old = tree(&[("home/me/cache/x", 20), ("home/me/y", 20), ("log/a", 20), ("log/b", 20)]);
        let new = tree(&[
            ("home/me/cache/x", 20),
            ("home/me/cache/new/z", 300),
            ("home/me/y", 30),
            ("log/a", 30),
            ("log/b", 35),
        ]);
        let expected = [("home/me/cache/new", 310), ("log", 25)];
        assert_eq!(changes(&old, &new, ""), (list(&expected), 0));
        let expected = [("cache", -300), ("y", -10)];
        assert_eq!(changes(&new, &old, "home/me"), (list(&expected), 0));
    }

    #[test]
    fn grown_files_are_found_at_every_level() {
        let old = tree(&[("a/same", 20), ("a/grown", 20), ("a/log", 20), ("shrunk", 30)]);
        let new = tree(&[
            ("a/same", 20),
            ("a/grown", 30),
            ("a/log", 21),
            ("shrunk", 20),
            ("b/new", 20),
            ("b/small", 5),
        ]);
        let grown = Snapshot::new(&old, 0, true).grown(&new, Metric::OnDisk);
        let mut names: Vec<_> = grown.iter().map(|&id| new.name(id)).collect();
        names.sort();
        assert_eq!(names, ["grown", "new"]);
    }

    #[test]
    fn snapshots_survive_being_saved() {
        let mut tree = tree(&[("a/b/c", 7000), ("a/ü", 20), ("small", 1)]);
        let part = Hidden { name: "Index".to_owned(), space: HiddenSpace::Bytes(5 * MB) };
        let space = HiddenSpace::Parts(vec![part]);
        tree.add_hidden(&Hidden { name: "Hidden".to_owned(), space });
        let snapshot = Snapshot::new(&tree, 1_800_000_000, false);
        assert_eq!(snapshot.items.len(), 7);
        let bytes = snapshot.to_bytes();
        assert_eq!(Snapshot::from_bytes(&bytes), Some(snapshot));
    }

    #[test]
    fn broken_files_are_refused() {
        let snapshot = Snapshot::new(&tree(&[("a/b", 20), ("a/c", 30)]), 5, true);
        let bytes = snapshot.to_bytes();
        for end in 0..bytes.len() {
            assert_eq!(Snapshot::from_bytes(&bytes[..end]), None, "{end}");
        }
        let data = decompress_to_vec_with_limit(&bytes[FORMAT.len()..], MAX_LENGTH).unwrap();
        for i in 0..data.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut data = data.clone();
                data[i] = value;
                // It must not matter what comes out, as long as it can be used.
                let bytes = [FORMAT, &compress_to_vec(&data, 1)].concat();
                if let Some(snapshot) = Snapshot::from_bytes(&bytes) {
                    snapshot.changes(&tree(&[("a/b", 20)]), ROOT, Metric::OnDisk);
                }
            }
        }
    }
}
