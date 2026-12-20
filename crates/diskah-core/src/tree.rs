use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Index of a file or folder inside a [`Tree`].
pub type NodeId = u32;

/// The scanned folder itself.
pub const ROOT: NodeId = 0;

/// Which size to show and compare by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Metric {
    /// Space really taken on the drive. Online-only cloud files count as
    /// nothing, and data shared by several hard links or clones counts once.
    #[default]
    OnDisk,
    /// File length, as if every file were stored in full.
    Logical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(u16);

impl Flags {
    pub const DIR: Flags = Flags(1);
    /// Symlink, junction or mount point. Listed, but never followed.
    pub const LINK: Flags = Flags(1 << 1);
    /// Folder that could not be listed, or only in part.
    pub const UNREADABLE: Flags = Flags(1 << 2);
    /// Another name or a clone of a file already counted elsewhere in this tree.
    pub const EXTRA_LINK: Flags = Flags(1 << 3);
    /// Cloud file whose contents are not stored on this PC.
    pub const ONLINE_ONLY: Flags = Flags(1 << 4);
    pub(crate) const REMOVED: Flags = Flags(1 << 5);
    /// Stands for used space that is no file or folder anyone could open. Its
    /// path leads nowhere. See [`Tree::add_hidden`].
    pub const HIDDEN: Flags = Flags(1 << 6);

    pub const fn contains(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) fn insert(&mut self, other: Flags) {
        self.0 |= other.0;
    }

    /// Without what only became clear later on in a scan.
    pub(crate) fn as_listed(self) -> Flags {
        Flags(self.0 & (Self::DIR.0 | Self::LINK.0 | Self::ONLINE_ONLY.0))
    }

    pub(crate) fn is_file(self) -> bool {
        self.0 & (Self::DIR.0 | Self::HIDDEN.0) == 0
    }
}

/// One file or folder. For folders, sizes and counts cover everything inside.
#[derive(Clone, Debug)]
pub struct Node {
    pub size: u64,
    pub allocated: u64,
    pub parent: NodeId,
    first_child: NodeId,
    child_count: u32,
    /// Files at or below this node.
    pub files: u32,
    /// Last change, in seconds since 1970. Zero when unknown. For folders, the
    /// latest change of anything inside.
    pub modified: u32,
    name_start: u32,
    name_len: u16,
    pub flags: Flags,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.flags.contains(Flags::DIR)
    }

    pub fn is_hidden(&self) -> bool {
        self.flags.contains(Flags::HIDDEN)
    }

    pub fn is_file(&self) -> bool {
        self.flags.is_file()
    }

    pub fn weight(&self, metric: Metric) -> u64 {
        match metric {
            Metric::OnDisk => self.allocated,
            Metric::Logical => self.size,
        }
    }
}

/// What a platform backend reports about one folder's contents.
#[derive(Default)]
pub(crate) struct Listing {
    pub entries: Vec<Entry>,
    /// Space the folder's own list of contents takes. Zero if unknown.
    pub own_size: u64,
    /// Names of all entries back to back, as `OsStr` encoded bytes.
    names: Vec<u8>,
}

pub(crate) struct Entry {
    /// Filled in by [`Listing::push`].
    pub name_len: u16,
    pub size: u64,
    pub allocated: u64,
    pub modified: u32,
    /// Identifies the underlying file on its volume. Zero when hard links and
    /// clones are impossible or already ruled out.
    pub file_id: u64,
    pub flags: Flags,
}

impl Listing {
    pub fn push(&mut self, name: &OsStr, mut entry: Entry) {
        let bytes = name.as_encoded_bytes();
        entry.name_len = bytes.len().try_into().expect("file name longer than 64 KiB");
        self.names.extend_from_slice(bytes);
        self.entries.push(entry);
    }

    /// Entries paired with their names, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&OsStr, &Entry)> {
        let mut start = 0;
        self.entries.iter().map(move |entry| {
            let end = start + usize::from(entry.name_len);
            let bytes = &self.names[start..end];
            start = end;
            // SAFETY: `names` is only written by `push`, one whole name at a
            // time, and `name_len` marks the boundaries.
            (unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }, entry)
        })
    }
}

/// Used space that cannot be seen as files, for [`Tree::add_hidden`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hidden {
    pub name: String,
    pub space: HiddenSpace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HiddenSpace {
    Bytes(u64),
    Parts(Vec<Hidden>),
}

/// A scanned folder and everything below it.
///
/// Nodes live in one flat array. A folder's children are contiguous and always
/// come after the folder itself, so totals are a single backwards pass.
#[derive(Clone, Debug)]
pub struct Tree {
    root_path: PathBuf,
    nodes: Vec<Node>,
    names: Vec<u8>,
    /// One more child of the root, added after all others.
    hidden: Option<NodeId>,
}

impl Default for Tree {
    fn default() -> Self {
        Self::new(PathBuf::new())
    }
}

impl Tree {
    pub(crate) fn new(root_path: PathBuf) -> Self {
        let root = Node {
            size: 0,
            allocated: 0,
            parent: ROOT,
            first_child: 0,
            child_count: 0,
            files: 0,
            modified: 0,
            name_start: 0,
            name_len: 0,
            flags: Flags::DIR,
        };
        Self { root_path, nodes: vec![root], names: Vec::new(), hidden: None }
    }

    /// Adds a folder's contents and returns the id of the first child.
    pub(crate) fn append(&mut self, parent: NodeId, listing: &Listing) -> NodeId {
        let first = index(self.nodes.len());
        let mut name_start = index(self.names.len());
        self.names.extend_from_slice(&listing.names);
        index(self.names.len());
        self.nodes.extend(listing.entries.iter().map(|entry| {
            let node = Node {
                size: entry.size,
                allocated: entry.allocated,
                parent,
                first_child: 0,
                child_count: 0,
                files: u32::from(entry.flags.is_file()),
                modified: entry.modified,
                name_start,
                name_len: entry.name_len,
                flags: entry.flags,
            };
            name_start += u32::from(entry.name_len);
            node
        }));
        let folder = &mut self.nodes[parent as usize];
        folder.first_child = first;
        folder.child_count = index(listing.entries.len());
        first
    }

    pub(crate) fn flag(&mut self, id: NodeId, flags: Flags) {
        self.nodes[id as usize].flags.insert(flags);
    }

    /// For a file, before anything is added up.
    pub(crate) fn set_size(&mut self, id: NodeId, (size, allocated): (u64, u64)) {
        let node = &mut self.nodes[id as usize];
        (node.size, node.allocated) = (size, allocated);
    }

    /// Counts each hard-linked file once. `links` maps file ids to nodes, and is
    /// sorted.
    ///
    /// The name closest to the root keeps the size, so the result does not
    /// depend on the order the scan happened to visit folders in. Returns the
    /// space of the others, which is zero from then on.
    pub(crate) fn count_links_once(&mut self, links: &[(u64, NodeId)]) -> HashMap<NodeId, u64> {
        let mut shared = HashMap::new();
        for group in links.chunk_by(|a, b| a.0 == b.0).filter(|group| group.len() > 1) {
            let owner = group
                .iter()
                .map(|&(_, id)| id)
                .min_by_key(|&id| (self.ancestors(id).count(), self.path(id)));
            for &(_, id) in group {
                if Some(id) != owner {
                    let node = &mut self.nodes[id as usize];
                    shared.insert(id, std::mem::take(&mut node.allocated));
                    node.flags.insert(Flags::EXTRA_LINK);
                }
            }
        }
        shared
    }

    /// Adds every node's size to its parent's, and passes on the latest change.
    pub(crate) fn add_up(&mut self) {
        self.add_up_from(1);
    }

    fn add_up_from(&mut self, first: usize) {
        for i in (first..self.nodes.len()).rev() {
            let Node { size, allocated, files, modified, parent, .. } = self.nodes[i];
            let parent = &mut self.nodes[parent as usize];
            parent.size += size;
            parent.allocated += allocated;
            parent.files += files;
            parent.modified = parent.modified.max(modified);
        }
    }

    /// Adds an item to the top folder for used space that the scan could not
    /// see, so that the totals cover it. It counts no files.
    ///
    /// # Panics
    /// If called twice.
    pub fn add_hidden(&mut self, hidden: &Hidden) {
        assert!(self.hidden.is_none(), "hidden space was already added");
        // `append` would make it the root's only child.
        let Node { first_child, child_count, .. } = *self.node(ROOT);
        let id = self.append_hidden(ROOT, std::slice::from_ref(hidden));
        let root = &mut self.nodes[ROOT as usize];
        (root.first_child, root.child_count) = (first_child, child_count);
        self.hidden = Some(id);
        self.add_up_from(id as usize);
    }

    fn append_hidden(&mut self, parent: NodeId, items: &[Hidden]) -> NodeId {
        let mut listing = Listing::default();
        for item in items {
            let (bytes, flags) = match item.space {
                HiddenSpace::Bytes(bytes) => (bytes, Flags::HIDDEN),
                HiddenSpace::Parts(_) => (0, Flags(Flags::HIDDEN.0 | Flags::DIR.0)),
            };
            let entry = Entry {
                name_len: 0,
                size: bytes,
                allocated: bytes,
                modified: 0,
                file_id: 0,
                flags,
            };
            listing.push(item.name.as_ref(), entry);
        }
        let first = self.append(parent, &listing);
        for (id, item) in (first..).zip(items) {
            if let HiddenSpace::Parts(parts) = &item.space {
                self.append_hidden(id, parts);
            }
        }
        first
    }

    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    /// Number of files and folders, including ones removed since the scan.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.children(ROOT).next().is_none()
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    /// File or folder name. For [`ROOT`] this is the full path.
    pub fn name(&self, id: NodeId) -> &OsStr {
        if id == ROOT {
            return self.root_path.as_os_str();
        }
        let node = self.node(id);
        let start = node.name_start as usize;
        let bytes = &self.names[start..start + usize::from(node.name_len)];
        // SAFETY: the range is exactly one name copied from a `Listing`.
        unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }
    }

    /// The file or folder at `path`, ignoring upper and lower case.
    pub fn find(&self, path: &Path) -> Option<NodeId> {
        let below = path.strip_prefix(&self.root_path).ok()?;
        below.components().try_fold(ROOT, |folder, name| {
            self.children(folder).find(|&id| {
                !self.node(id).is_hidden() && self.name(id).eq_ignore_ascii_case(name.as_os_str())
            })
        })
    }

    /// Meaningless for [hidden](Flags::HIDDEN) items.
    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut chain: Vec<NodeId> = self.ancestors(id).filter(|&id| id != ROOT).collect();
        chain.reverse();
        let mut path = self.root_path.clone();
        path.extend(chain.into_iter().map(|id| self.name(id)));
        path
    }

    /// The node itself, then each enclosing folder up to the root.
    pub fn ancestors(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        std::iter::successors(Some(id), |&id| (id != ROOT).then(|| self.node(id).parent))
    }

    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let node = self.node(id);
        (node.first_child..node.first_child + node.child_count)
            .chain(self.hidden.filter(|_| id == ROOT))
            .filter(|&id| !self.node(id).flags.contains(Flags::REMOVED))
    }

    /// True while neither the node nor a folder around it has been removed.
    pub fn exists(&self, id: NodeId) -> bool {
        self.ancestors(id).all(|id| !self.node(id).flags.contains(Flags::REMOVED))
    }

    /// Everything still in the tree below `id`, folders before their contents.
    pub fn descendants(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut pending: Vec<NodeId> = self.children(id).collect();
        std::iter::from_fn(move || {
            let next = pending.pop()?;
            pending.extend(self.children(next));
            Some(next)
        })
    }

    /// The largest files below `id`, biggest first.
    pub fn largest_files(&self, id: NodeId, metric: Metric, limit: usize) -> Vec<NodeId> {
        let mut top = BinaryHeap::with_capacity(limit + 1);
        for id in self.descendants(id) {
            let node = self.node(id);
            let weight = node.weight(metric);
            if !node.is_file() || weight == 0 {
                continue;
            }
            top.push(Reverse((weight, Reverse(id))));
            if top.len() > limit {
                top.pop();
            }
        }
        top.into_sorted_vec().into_iter().map(|Reverse((_, Reverse(id)))| id).collect()
    }

    /// Takes a deleted file or folder out of the tree and its totals.
    ///
    /// # Panics
    /// If `id` is [`ROOT`].
    pub fn remove(&mut self, id: NodeId) {
        assert_ne!(id, ROOT, "the scanned folder itself cannot be removed");
        if !self.exists(id) {
            return;
        }
        let Node { size, allocated, files, .. } = *self.node(id);
        let enclosing: Vec<NodeId> = self.ancestors(id).skip(1).collect();
        for folder in enclosing {
            let folder = &mut self.nodes[folder as usize];
            folder.size -= size;
            folder.allocated -= allocated;
            folder.files -= files;
        }
        self.flag(id, Flags::REMOVED);
    }
}

fn index(value: usize) -> u32 {
    u32::try_from(value).expect("folder too large: more than 4 billion entries or 4 GiB of names")
}

#[cfg(any(test, feature = "test-support"))]
impl Tree {
    /// Builds a tree from `(path, size)` pairs, with `/` between folders.
    pub fn from_files(root_path: PathBuf, files: &[(&str, u64)]) -> Tree {
        let mut tree = Tree::new(root_path);
        add_files(&mut tree, ROOT, files);
        tree.add_up();
        tree
    }

    pub fn set_modified(&mut self, id: NodeId, seconds: u32) {
        for id in self.ancestors(id).collect::<Vec<_>>() {
            let node = &mut self.nodes[id as usize];
            node.modified = node.modified.max(seconds);
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
fn entry(size: u64, flags: Flags) -> Entry {
    Entry { name_len: 0, size, allocated: size, modified: 0, file_id: 0, flags }
}

#[cfg(any(test, feature = "test-support"))]
fn add_files(tree: &mut Tree, parent: NodeId, files: &[(&str, u64)]) {
    let mut listing = Listing::default();
    let mut folders: Vec<(&str, Vec<(&str, u64)>)> = Vec::new();
    for &(path, size) in files {
        match path.split_once('/') {
            None => listing.push(path.as_ref(), entry(size, Flags::default())),
            Some((folder, rest)) => match folders.iter_mut().find(|f| f.0 == folder) {
                Some(found) => found.1.push((rest, size)),
                None => folders.push((folder, vec![(rest, size)])),
            },
        }
    }
    let direct = index(listing.entries.len());
    for (folder, _) in &folders {
        listing.push(folder.as_ref(), entry(0, Flags::DIR));
    }
    let first = tree.append(parent, &listing);
    for (i, (_, contents)) in folders.iter().enumerate() {
        add_files(tree, first + direct + index(i), contents);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample(files: &[(&str, u64)]) -> Tree {
        Tree::from_files(PathBuf::from("root"), files)
    }

    fn find(tree: &Tree, path: &str) -> NodeId {
        path.split('/').fold(ROOT, |folder, name| {
            tree.children(folder).find(|&id| tree.name(id) == name).expect("missing node")
        })
    }

    #[test]
    fn folder_totals_cover_everything_inside() {
        let tree = sample(&[("a", 1), ("x/b", 10), ("x/y/c", 100), ("z/d", 1000)]);
        assert_eq!(tree.node(ROOT).size, 1111);
        assert_eq!(tree.node(ROOT).files, 4);
        assert_eq!(tree.node(find(&tree, "x")).size, 110);
        assert_eq!(tree.node(find(&tree, "x")).files, 2);
        let expected = Path::new("root").join("x").join("y").join("c");
        assert_eq!(tree.path(find(&tree, "x/y/c")), expected);
    }

    #[test]
    fn removing_a_folder_updates_every_enclosing_folder() {
        let mut tree = sample(&[("a", 1), ("x/b", 10), ("x/y/c", 100), ("x/y/d", 200)]);
        let (y, c) = (find(&tree, "x/y"), find(&tree, "x/y/c"));
        tree.remove(y);
        assert_eq!(tree.node(ROOT).size, 11);
        assert_eq!(tree.node(ROOT).files, 2);
        assert_eq!(tree.node(find(&tree, "x")).size, 10);
        assert!(!tree.exists(c));
        assert_eq!(tree.descendants(ROOT).count(), 3);

        tree.remove(c);
        tree.remove(y);
        assert_eq!(tree.node(ROOT).size, 11, "removing twice must not subtract twice");
    }

    #[test]
    fn largest_files_are_sorted_and_limited() {
        let tree = sample(&[("a", 5), ("x/b", 50), ("x/y/c", 500), ("empty", 0), ("d", 20)]);
        let names: Vec<_> =
            tree.largest_files(ROOT, Metric::Logical, 3).iter().map(|&id| tree.name(id)).collect();
        assert_eq!(names, ["c", "b", "d"]);
        assert_eq!(tree.largest_files(ROOT, Metric::Logical, 99).len(), 4);
    }

    #[test]
    fn hidden_space_counts_towards_the_total_but_not_as_files() {
        let mut tree = sample(&[("a", 1), ("x/b", 10)]);
        let bytes =
            |name: &str, bytes| Hidden { name: name.to_owned(), space: HiddenSpace::Bytes(bytes) };
        tree.add_hidden(&Hidden {
            name: "hidden".to_owned(),
            space: HiddenSpace::Parts(vec![
                bytes("index", 100),
                Hidden {
                    name: "apps".to_owned(),
                    space: HiddenSpace::Parts(vec![bytes("one.mp4", 1000), bytes("two", 2000)]),
                },
            ]),
        });
        let names: Vec<_> = tree.children(ROOT).map(|id| tree.name(id)).collect();
        assert_eq!(names, ["a", "x", "hidden"]);
        assert_eq!((tree.node(ROOT).size, tree.node(ROOT).allocated), (3111, 3111));
        assert_eq!(tree.node(ROOT).files, 2);
        let apps = find(&tree, "hidden/apps");
        assert_eq!((tree.node(apps).allocated, tree.node(apps).files), (3000, 0));
        assert!(tree.node(apps).is_hidden() && tree.node(apps).is_dir());
        assert_eq!(tree.children(apps).count(), 2);

        let largest = tree.largest_files(ROOT, Metric::OnDisk, 99);
        assert_eq!(largest.len(), 2, "hidden space is not a file");
        assert_eq!(tree.find(&Path::new("root").join("hidden")), None);

        tree.remove(find(&tree, "x"));
        assert_eq!(tree.node(ROOT).allocated, 3101);
    }

    #[test]
    fn items_are_found_by_path() {
        let tree = sample(&[("a", 1), ("x/Y/b", 10)]);
        let root = Path::new("root");
        assert_eq!(tree.find(root), Some(ROOT));
        assert_eq!(tree.find(&root.join("X").join("y")), Some(find(&tree, "x/Y")));
        assert_eq!(tree.find(&root.join("x").join("missing")), None);
        assert_eq!(tree.find(Path::new("elsewhere")), None);
    }

    #[test]
    fn hard_links_count_once_at_the_shallowest_path() {
        let mut tree = Tree::new(PathBuf::from("root"));
        let mut listing = Listing::default();
        listing.push("deep".as_ref(), entry(0, Flags::DIR));
        listing.push("near".as_ref(), entry(100, Flags::default()));
        let first = tree.append(ROOT, &listing);
        let mut listing = Listing::default();
        listing.push("far".as_ref(), entry(100, Flags::default()));
        let far = tree.append(first, &listing);

        tree.count_links_once(&[(7, first + 1), (7, far)]);
        tree.add_up();
        assert_eq!(tree.node(ROOT).allocated, 100);
        assert_eq!(tree.node(ROOT).size, 200);
        assert!(tree.node(far).flags.contains(Flags::EXTRA_LINK));
        assert!(!tree.node(first + 1).flags.contains(Flags::EXTRA_LINK));
    }
}
