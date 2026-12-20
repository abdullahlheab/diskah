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
- [x] Reading a drive's own list of files as administrator, with the folders as the fallback
- [x] Seeing into protected folders, and restore points apart from the rest of the hidden space
- [x] Rescanning only what changed, on Windows
- [x] Comparing with an earlier scan: what grew since last month?
- [x] Finding duplicate files
- [x] Terminal version on top of `diskah-core`
- [x] Linux on ARM

## Later

- [ ] Signed downloads, so that Windows and macOS open them without a warning. Certificates cost
      money every year and are issued to a person, after checking who that is

## Decisions

**Own directory walker.** On Windows it asks for whole folders at a time, including the space each file
takes and its hard-link identity. The usual libraries need an extra system call per file for that.

**The master file table needs an administrator.** NTFS keeps a list of every file on the drive there,
and reading it at once takes seconds where going through the folders can take minutes. But Windows
only lets administrators read it, so diskah offers to restart that way and works without it too.

**Four colours.** More than three hues plus grey can no longer be told apart by colour-blind people
when any two can end up side by side, as they do in a treemap. The file types list has the detail.

**The system does the deleting.** On Windows and macOS, deletion goes through the same component that
Explorer and Finder use, so putting things back works as usual. Windows asks first if something would
not fit in the Recycle Bin. Linux has no such component, so diskah follows the
[Trash specification](https://specifications.freedesktop.org/trash-spec/latest/) that file managers
share.

**One folder per system.** Everything that differs between Windows, macOS and Linux is in
`crates/diskah/src/sys`, behind the same functions, so that the rest of the app rarely has to care.
