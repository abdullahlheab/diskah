# Plan

## Now: 0.2

- [x] Parallel scanner that needs no administrator rights
- [x] Real space on the drive: compression, hard links, links, online-only files, long paths
- [x] Treemap with nested folders, merged small files and highlighting by kind or type
- [x] Zooming into the treemap, down to single small files
- [x] Contents, largest files and file types
- [x] Hidden space as its own block, so totals match what Windows says is used
- [x] All drives scanned at the same time on start
- [x] Recycle Bin and optional permanent deletion
- [x] Selecting several files and folders and deleting them together
- [x] Light and dark
- [x] Installer, releases on GitHub and updates from within the app

## Next: 0.3, instant scans

NTFS keeps a list of every file on the drive, the master file table. Reading that list directly
instead of walking through folders is how WizTree scans a drive in seconds.

- [ ] Read the master file table when running as administrator
- [ ] "Restart as administrator" button, with the current scanner as the fallback
- [ ] See into protected folders, and tell restore points apart from the rest of the hidden space
- [ ] Correct the outdated sizes Windows lists for some files

## Later

- [ ] Rescan only what changed
- [ ] Compare two scans: what grew since last month?
- [ ] Search by name
- [ ] Find duplicate files
- [ ] Terminal version on top of `diskah-core`
- [ ] Linux and macOS. The scanner already works on Linux, the app does not

## Decisions

**Own directory walker.** It asks Windows for whole folders at a time, including the space each file
takes and its hard-link identity. The usual libraries need an extra system call per file for that.

**Four colours.** More than three hues plus grey can no longer be told apart by colour-blind people
when any two can end up side by side, as they do in a treemap. The file types list has the detail.

**Windows does the deleting.** Deletion goes through the same Windows component Explorer uses, so
restoring from the Recycle Bin works as usual. Windows asks first if something would not fit in it.
