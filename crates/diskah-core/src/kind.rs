use std::collections::HashMap;
use std::ffi::OsStr;

use crate::tree::{Metric, NodeId, Tree};

/// Broad family a file belongs to, judged by its extension.
///
/// Deliberately few: each gets its own treemap colour, and only three hues can
/// be told apart in any pairing by colour-blind readers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Video, pictures and sound.
    Media,
    /// Programs, libraries and game data.
    Apps,
    /// Compressed files, disk images and backups.
    Archives,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Media, Kind::Apps, Kind::Archives, Kind::Other];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Media => "Media",
            Kind::Apps => "Apps & games",
            Kind::Archives => "Archives & images",
            Kind::Other => "Other",
        }
    }

    /// The kind with the highest total, given one total per kind in the order
    /// of [`Kind::ALL`].
    pub(crate) fn largest(totals: &[u64; Self::ALL.len()]) -> Kind {
        let largest = totals.iter().max().filter(|&&total| total > 0);
        Self::ALL
            .into_iter()
            .find(|&kind| Some(&totals[kind as usize]) == largest)
            .unwrap_or(Kind::Other)
    }

    pub fn of(name: &OsStr) -> Kind {
        Self::of_extension(&extension(name))
    }

    fn of_extension(extension: &str) -> Kind {
        match extension {
            // Video
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" | "mpg" | "mpeg" | "m2ts"
            | "mts" | "flv" | "3gp" | "vob" | "ogv" | "prproj" | "braw"
            // Pictures
            | "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "avif" | "bmp" | "tif"
            | "tiff" | "psd" | "psb" | "svg" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng"
            | "orf" | "rw2" | "exr" | "hdr" | "tga" | "dds" | "ico" | "blend" | "kra"
            // Sound
            | "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "aiff" | "aif"
            | "mid" | "flp" | "als" | "bank" | "bnk" | "wem" => Kind::Media,

            "exe" | "dll" | "sys" | "msi" | "msix" | "appx" | "msixbundle" | "appxbundle"
            | "msp" | "msu" | "ocx" | "drv" | "efi" | "mui" | "winmd" | "so" | "dylib" | "node"
            | "pyd" | "lib" | "a" | "o" | "obj" | "pdb" | "rlib" | "rmeta" | "jar" | "class"
            | "apk" | "aab" | "wasm" | "deb" | "rpm" | "appimage" | "pkg" | "snap" | "flatpak"
            | "ko" | "kext"
            // Game data
            | "pak" | "ucas" | "utoc" | "vpk" | "assets" | "ress" | "bundle" | "unity3d"
            | "bdt" | "cpk" | "mpq" | "pk3" | "pk4" | "tfc" | "pck" | "bsa" | "ba2" | "rpf" | "forge" | "wad" | "upk" | "uasset" | "gcf" => {
                Kind::Apps
            }

            "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "lz4" | "br"
            | "cab" | "wim" | "esd" | "iso" | "img" | "vhd" | "vhdx" | "avhdx" | "vmdk" | "vdi"
            | "qcow" | "qcow2" | "dmg" | "xip" | "sparseimage" | "bak" | "tib" | "tibx" | "mrimg" | "gho" | "swm" => Kind::Archives,

            _ => Kind::Other,
        }
    }
}

/// Lower-case extension without the dot. Empty if there is none, or if what
/// follows the last dot is too long to be one.
pub fn extension(name: &OsStr) -> String {
    const LONGEST: usize = 12;
    let name = name.to_string_lossy();
    match name.rsplit_once('.') {
        Some((stem, extension))
            if !stem.is_empty()
                && (1..=LONGEST).contains(&extension.len())
                && !extension.contains(' ') =>
        {
            extension.to_lowercase()
        }
        _ => String::new(),
    }
}

/// The kind of every file, and for folders the kind that takes up the most space
/// in them. Worked out once since a treemap asks for thousands per frame.
pub struct Kinds(Vec<Kind>);

impl Kinds {
    pub fn new(tree: &Tree) -> Self {
        let mut kinds = vec![Kind::Other; tree.len()];
        let mut totals: HashMap<NodeId, [u64; Kind::ALL.len()]> = HashMap::new();
        // Contents come after their folder, so each folder is complete by the
        // time it is reached from the back.
        for id in (0..tree.len() as NodeId).rev() {
            let node = tree.node(id);
            let inside = if node.is_dir() {
                let inside = totals.remove(&id).unwrap_or_default();
                kinds[id as usize] = Kind::largest(&inside);
                inside
            } else {
                let kind = if node.is_file() { Kind::of(tree.name(id)) } else { Kind::Other };
                kinds[id as usize] = kind;
                let mut inside = [0; Kind::ALL.len()];
                inside[kind as usize] = node.allocated;
                inside
            };
            let parent = totals.entry(node.parent).or_default();
            for (total, part) in parent.iter_mut().zip(inside) {
                *total += part;
            }
        }
        Self(kinds)
    }

    /// After what is in `folder` has changed, or something was put into it.
    pub fn update(&mut self, tree: &Tree, folder: NodeId) {
        let added = self.0.len() as NodeId..tree.len() as NodeId;
        self.0.resize(tree.len(), Kind::Other);
        for id in added.clone().filter(|&id| tree.node(id).is_file()) {
            self.0[id as usize] = Kind::of(tree.name(id));
        }
        for id in added.rev().filter(|&id| tree.node(id).is_dir()) {
            self.0[id as usize] = Kind::largest(&self.totals(tree, tree.descendants(id)));
        }

        let mut totals = [0; Kind::ALL.len()];
        let mut inside = None;
        for folder in tree.ancestors(folder) {
            let others = tree.children(folder).filter(|&id| Some(id) != inside);
            let others = others.flat_map(|id| std::iter::once(id).chain(tree.descendants(id)));
            let others = self.totals(tree, others);
            for (total, part) in totals.iter_mut().zip(others) {
                *total += part;
            }
            self.0[folder as usize] = Kind::largest(&totals);
            inside = Some(folder);
        }
    }

    /// Space taken by the files among some items, for each kind.
    fn totals(&self, tree: &Tree, ids: impl Iterator<Item = NodeId>) -> [u64; Kind::ALL.len()] {
        let mut totals = [0; Kind::ALL.len()];
        for id in ids {
            let node = tree.node(id);
            if !node.is_dir() {
                totals[self.of(id) as usize] += node.allocated;
            }
        }
        totals
    }

    pub fn of(&self, id: NodeId) -> Kind {
        self.0[id as usize]
    }
}

/// Everything with one extension, added up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KindTotal {
    pub extension: String,
    pub kind: Kind,
    pub weight: u64,
    pub files: u32,
}

/// Totals per extension below a folder, biggest first.
pub fn totals_by_extension(tree: &Tree, folder: NodeId, metric: Metric) -> Vec<KindTotal> {
    let mut totals: HashMap<String, (u64, u32)> = HashMap::new();
    for id in tree.descendants(folder) {
        let node = tree.node(id);
        if node.is_file() {
            let total = totals.entry(extension(tree.name(id))).or_default();
            total.0 += node.weight(metric);
            total.1 += 1;
        }
    }
    let mut totals: Vec<KindTotal> = totals
        .into_iter()
        .map(|(extension, (weight, files))| {
            let kind = Kind::of_extension(&extension);
            KindTotal { extension, kind, weight, files }
        })
        .collect();
    totals.sort_unstable_by(|a, b| {
        b.weight.cmp(&a.weight).then_with(|| a.extension.cmp(&b.extension))
    });
    totals
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ROOT;
    use crate::tree::tests::sample;

    #[test]
    fn extensions() {
        for (name, expected) in [
            ("a.TXT", "txt"),
            ("a.tar.gz", "gz"),
            (".gitignore", ""),
            ("README", ""),
            ("trailing.", ""),
            ("v1.0 final draft", ""),
            ("x.averyveryverylongsuffix", ""),
        ] {
            assert_eq!(extension(name.as_ref()), expected, "{name}");
        }
    }

    #[test]
    fn folders_have_the_kind_that_takes_up_most_space_in_them() {
        let tree = sample(&[("x/a.mp4", 10), ("x/y/b.zip", 9), ("x/y/c.txt", 2), ("z/empty", 0)]);
        let kinds = Kinds::new(&tree);
        let kind = |name| (0..tree.len() as NodeId).find(|&id| tree.name(id) == name);
        let kind = |name| kinds.of(kind(name).unwrap());
        assert_eq!(kind("x"), Kind::Media);
        assert_eq!(kind("y"), Kind::Archives);
        assert_eq!(kind("c.txt"), Kind::Other);
        assert_eq!(kind("z"), Kind::Other);
    }

    #[test]
    fn kinds_follow_when_a_folder_changes() {
        let mut tree = sample(&[("x/a.mp4", 10), ("x/y/b.zip", 9), ("w/c.mp4", 1)]);
        let mut kinds = Kinds::new(&tree);
        let find = |tree: &Tree, name| {
            let mut ids = (0..tree.len() as NodeId).rev();
            ids.find(|&id| tree.name(id) == name).unwrap()
        };
        let y = find(&tree, "y");
        tree.replace(y, |_| false, &sample(&[("new/deep/d.exe", 30), ("new/e.zip", 2)]));
        kinds.update(&tree, y);
        let expected = Kinds::new(&tree);
        for id in 0..tree.len() as NodeId {
            assert_eq!(kinds.of(id), expected.of(id), "{:?}", tree.name(id));
        }
        assert_eq!(kinds.of(find(&tree, "deep")), Kind::Apps);
        assert_eq!(kinds.of(find(&tree, "x")), Kind::Apps);
        assert_eq!(kinds.of(ROOT), Kind::Apps);

        tree.remove(find(&tree, "new"));
        kinds.update(&tree, y);
        assert_eq!(kinds.of(find(&tree, "x")), Kind::Media);
    }

    #[test]
    fn totals_are_grouped_and_sorted() {
        let tree = sample(&[("a.mp4", 10), ("x/b.MP4", 20), ("x/c.zip", 25), ("d", 1)]);
        let totals = totals_by_extension(&tree, ROOT, Metric::OnDisk);
        let summary: Vec<_> =
            totals.iter().map(|t| (t.extension.as_str(), t.kind, t.weight, t.files)).collect();
        assert_eq!(
            summary,
            [("mp4", Kind::Media, 30, 2), ("zip", Kind::Archives, 25, 1), ("", Kind::Other, 1, 1)]
        );
    }
}
