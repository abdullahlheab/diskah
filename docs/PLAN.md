# Plan

## Now

- [x] Parallel scanner that needs no administrator rights
- [x] Real space on the drive: compression, hard links, links, online-only files, long paths
- [x] Treemap with nested folders, merged small files and highlighting by kind or type
- [x] Zooming into the treemap, down to single small files
- [x] Contents, largest files and file types, sorted by any column
- [x] Search by name, with everything found highlighted in the treemap
- [x] Hidden space as its own block, so totals match what the system says is used
- [x] All drives scanned at the same time on start
- [x] Recycle Bin or Trash and optional permanent deletion
- [x] Selecting several files and folders and deleting them together
- [x] macOS and Linux
- [x] Light and dark
- [x] Downloads for each system, releases on GitHub and updates from within the app

## Next: instant scans

NTFS keeps a list of every file on the drive, the master file table. Reading that list directly
instead of walking through folders is how WizTree scans a drive in seconds.

- [ ] Read the master file table when running as administrator
- [ ] "Restart as administrator" button, with the current scanner as the fallback
- [ ] See into protected folders, and tell restore points apart from the rest of the hidden space
- [ ] Correct the outdated sizes Windows lists for some files

## Later

- [ ] Rescan only what changed
- [ ] Compare two scans: what grew since last month?
- [ ] Find duplicate files
- [ ] Terminal version on top of `diskah-core`
- [ ] Linux on ARM
- [ ] Signed downloads, so that Windows and macOS open them without a warning

## Decisions

**Own directory walker.** On Windows it asks for whole folders at a time, including the space each file
takes and its hard-link identity. The usual libraries need an extra system call per file for that.

**Four colours.** More than three hues plus grey can no longer be told apart by colour-blind people
when any two can end up side by side, as they do in a treemap. The file types list has the detail.

**The system does the deleting.** On Windows and macOS, deletion goes through the same component that
Explorer and Finder use, so putting things back works as usual. Windows asks first if something would
not fit in the Recycle Bin. Linux has no such component, so diskah follows the
[Trash specification](https://specifications.freedesktop.org/trash-spec/latest/) that file managers
share.

**One folder per system.** Everything that differs between Windows, macOS and Linux is in
`crates/diskah/src/sys`, behind the same functions, so that the rest of the app rarely has to care.
