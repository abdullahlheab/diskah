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

## File explorer

From looking at files to working with them, one step at a time:

- [x] Copy, cut and paste, within diskah and to and from Explorer, Finder and other file managers
- [ ] New folder and renaming
- [ ] Copying from diskah to Nemo and Caja, which only take files in a format of their own
- [ ] Undoing the latest copy, move, rename or deletion
- [ ] Dragging onto folders, and to and from other programs
- [ ] Back and forward, and going to a folder by typing its path
- [ ] Changes by other programs showing up by themselves
- [ ] Bookmarks for folders that are often needed
- [ ] Properties: exact sizes, dates, attributes and who may do what
- [ ] Previews of pictures, and thumbnails in the treemap
- [ ] Opening with another program than the usual one, and a terminal in the current folder
- [ ] Packing into a zip file and unpacking it
- [ ] Hiding and showing system files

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

**Windows does its own copying, elsewhere diskah does.** On Windows it goes through the same component
that Explorer uses, with its progress window and its questions about names that are taken. Linux has
no such component, and the one on a Mac leaves the progress and the questions to the program. So
there, diskah copies everything under another name first and renames it once it is complete. That way
nothing is ever half a file, and nothing is replaced or moved before its copy is there.

**One folder per system.** Everything that differs between Windows, macOS and Linux is in
`crates/diskah/src/sys`, behind the same functions, so that the rest of the app rarely has to care.
