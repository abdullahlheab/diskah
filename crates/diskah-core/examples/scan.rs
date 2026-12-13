//! Scans a folder and prints a summary. Handy for timing and cross-checking:
//!
//! `cargo run --release -p diskah-core --example scan -- C:\`

use std::path::PathBuf;

use diskah_core::{Metric, Progress, ROOT, format_count, format_size, scan};

fn main() {
    let path = std::env::args_os().nth(1).map_or_else(|| PathBuf::from("."), PathBuf::from);
    let progress = Progress::default();
    let result = scan(&path, &progress).unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(1);
    });
    let tree = &result.tree;
    let root = tree.node(ROOT);

    println!("{}", tree.root_path().display());
    println!("  on disk     {} ({} bytes)", format_size(root.allocated), root.allocated);
    println!("  logical     {} ({} bytes)", format_size(root.size), root.size);
    println!("  files       {}", format_count(root.files.into()));
    println!("  folders     {}", format_count(progress.folders()));
    println!("  unreadable  {}", format_count(result.unreadable.len() as u64));
    println!("  time        {:.2?}", result.elapsed);

    let mut children: Vec<_> = tree.children(ROOT).collect();
    children.sort_unstable_by_key(|&id| std::cmp::Reverse(tree.node(id).weight(Metric::OnDisk)));
    println!("\nLargest inside:");
    for id in children.into_iter().take(10) {
        let size = format_size(tree.node(id).allocated);
        println!("  {size:>10}  {}", tree.name(id).display());
    }
}
