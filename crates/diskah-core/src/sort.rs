//! Putting files and folders in order.

use std::cmp::Ordering;

use rayon::prelude::*;

use crate::tree::{Metric, NodeId, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    /// When it was last changed.
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub descending: bool,
}

impl Sort {
    pub const LARGEST_FIRST: Sort = Sort { by: SortBy::Size, descending: true };

    /// The first `limit` of these items, in order.
    pub fn first(self, tree: &Tree, metric: Metric, items: &[NodeId], limit: usize) -> Vec<NodeId> {
        let compare = |a: &NodeId, b: &NodeId| self.compare(tree, metric, *a, *b);
        let best = |mut items: Vec<NodeId>| {
            if items.len() > limit {
                items.select_nth_unstable_by(limit, compare);
                items.truncate(limit);
            }
            items
        };
        let join = |mut a: Vec<NodeId>, b: Vec<NodeId>| {
            a.extend(b);
            best(a)
        };
        let parts = items.par_chunks(1 << 15).map(|part| best(part.to_vec()));
        let mut first = parts.reduce(Vec::new, join);
        first.par_sort_unstable_by(compare);
        first
    }

    fn compare(self, tree: &Tree, metric: Metric, a: NodeId, b: NodeId) -> Ordering {
        let (x, y) = (tree.node(a), tree.node(b));
        let names =
            || compare_names(tree.name(a).as_encoded_bytes(), tree.name(b).as_encoded_bytes());
        let directed = |order: Ordering| if self.descending { order.reverse() } else { order };
        let order = match self.by {
            SortBy::Name => directed(names()),
            SortBy::Size => directed(x.weight(metric).cmp(&y.weight(metric))).then_with(names),
            // An unknown date is neither old nor new.
            SortBy::Date => (x.modified == 0)
                .cmp(&(y.modified == 0))
                .then_with(|| directed(x.modified.cmp(&y.modified)))
                .then_with(names),
        };
        order.then(a.cmp(&b))
    }
}

/// The way file managers do it: upper and lower case are the same, and numbers
/// are in order of their value, so that 2 comes before 10.
pub fn compare_names(mut a: &[u8], mut b: &[u8]) -> Ordering {
    loop {
        let order = match (a, b) {
            ([], _) | (_, []) => return a.len().cmp(&b.len()),
            ([b'0'..=b'9', ..], [b'0'..=b'9', ..]) => {
                let (x, y);
                (x, a) = split_number(a);
                (y, b) = split_number(b);
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            ([x, rest_a @ ..], [y, rest_b @ ..]) => {
                (a, b) = (rest_a, rest_b);
                x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
            }
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// The digits at the start, without zeros in front, and what follows them.
fn split_number(name: &[u8]) -> (&[u8], &[u8]) {
    let end = name.iter().position(|c| !c.is_ascii_digit()).unwrap_or(name.len());
    let (digits, rest) = name.split_at(end);
    let zeros = digits.iter().take_while(|&&c| c == b'0').count();
    (&digits[zeros..], rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ROOT;
    use crate::tree::tests::sample;

    #[test]
    fn names_are_compared_like_in_a_file_manager() {
        let sorted = [
            "",
            "007",
            "8",
            "10",
            "a",
            "B",
            "clip 2.mp4",
            "Clip 10.mp4",
            "clip 10b.mp4",
            "clip.mp4",
            "x1y",
            "x1y2",
            "é",
        ];
        for (i, a) in sorted.iter().enumerate() {
            for (j, b) in sorted.iter().enumerate() {
                let order = compare_names(a.as_bytes(), b.as_bytes());
                assert_eq!(order, i.cmp(&j), "{a:?} and {b:?}");
            }
        }
        assert_eq!(compare_names(b"A01", b"a1"), Ordering::Equal);
        assert_eq!(compare_names(b"0", b"000"), Ordering::Equal);
    }

    #[test]
    fn sorts_both_ways_with_equal_ones_by_name() {
        let mut tree = sample(&[("b", 10), ("a", 10), ("c", 30), ("d", 5)]);
        for (name, date) in [("a", 100), ("b", 300), ("c", 200)] {
            let id = tree.children(ROOT).find(|&id| tree.name(id) == name).unwrap();
            tree.set_modified(id, date);
        }
        let items: Vec<NodeId> = tree.children(ROOT).collect();
        for (by, descending, expected) in [
            (SortBy::Name, false, "abcd"),
            (SortBy::Name, true, "dcba"),
            (SortBy::Size, false, "dabc"),
            (SortBy::Size, true, "cabd"),
            (SortBy::Date, false, "acbd"),
            (SortBy::Date, true, "bcad"),
        ] {
            let sort = Sort { by, descending };
            for limit in [1, 2, 4, 100] {
                let first = sort.first(&tree, Metric::OnDisk, &items, limit);
                let names: String =
                    first.iter().map(|&id| tree.name(id).to_str().unwrap()).collect();
                assert_eq!(names, expected[..limit.min(4)], "{sort:?} {limit}");
            }
        }
    }

    #[test]
    fn only_the_first_of_many() {
        let files: Vec<_> = (0..100_000u64).map(|i| (i.to_string(), i * 7919 % 100_003)).collect();
        let files: Vec<_> = files.iter().map(|(name, size)| (name.as_str(), *size)).collect();
        let tree = sample(&files);
        let items: Vec<NodeId> = tree.children(ROOT).collect();
        let first = Sort::LARGEST_FIRST.first(&tree, Metric::OnDisk, &items, 300);
        let sizes: Vec<u64> = first.iter().map(|&id| tree.node(id).size).collect();
        let mut expected: Vec<u64> = files.iter().map(|&(_, size)| size).collect();
        expected.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(sizes, expected[..300]);
    }
}
