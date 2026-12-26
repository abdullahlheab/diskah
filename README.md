# diskah

See what is taking up space on your drives. For Windows, macOS and Linux.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark.png">
  <img alt="diskah showing a drive: a list of folders by size on the left, and a treemap on the right where every file is a rectangle as large as its share of the space" src="docs/images/light.png">
</picture>

Every rectangle is a file, as big as its share of the space, inside the folders it sits in. The
colour says what kind of file it is.

- **Fast.** On Windows, 1.46 million files on an NVMe drive take about 10 seconds, or a little under
  a minute the first time, before the folders are in memory. No administrator rights needed, but
  with them diskah reads the drive's own list of files instead of going through the folders.
- **Faster the second time.** On Windows, a rescan asks the drive what has changed and only looks
  there. For the same 1.46 million files that takes less than a second.
- **All drives at once.** Every drive is scanned as soon as diskah starts, side by side, so each is
  ready by the time you open it.
- **Honest sizes.** Counts the space files really take on the drive: compressed and sparse files at
  their true size, hard links and a Mac's space-saving copies once, files that are only in OneDrive
  or iCloud as nothing.
- **Nothing missing.** Space that ordinary programs cannot look into gets its own striped block, so
  the total for a drive matches what the system says is used.
- **Three ways in.** Browse folder by folder, list the 500 largest files, or pick a file type and see
  where all of it is. Click a column to sort files by name, size or date.
- **Search that shows you where.** Type part of a name, and everything found is listed and lights up
  on the map while the rest fades.
- **What has grown?** diskah remembers its scans, so it can show what takes more or less space than
  yesterday, last month or last year.
- **Duplicates.** Finds files with the same contents, whatever they are called, and selects all but
  one of each for you.
- **Down to the smallest file.** Files too small to draw are merged into one block. Zoom in and the
  block splits up into single files, each still in its place.
- **Clean up in one go.** Press Ctrl once and every click adds a file or folder to the selection.
  Then move it all to the Recycle Bin or Trash together.
- **Copy, cut and paste.** Move files to where there is room without leaving diskah, or to and from
  Explorer, Finder and other file managers. The map follows along without another scan.
- **Careful deleting.** To the Recycle Bin or Trash by default. The settings can turn deleting off,
  or add permanent deletion. The system itself, whole drives and your user folder are always
  refused.
- **In the terminal too.** [A second version](#in-the-terminal) works without a window, also on
  servers.

![A search for "track" lists what it found, and those files stand out on the map](docs/images/search.png)

![The same drive with all .pak files highlighted](docs/images/file-types.png)

![The same drive compared with a month ago. What is new or has grown stands out on the map](docs/images/changes.png)

![Files that exist more than once, with the extra copies selected](docs/images/duplicates.png)

## Getting it

| | |
|---|---|
| Windows 10 or 11 | **[diskah-setup.exe](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-setup.exe)** |
| macOS 11 or newer, Apple and Intel | **[diskah-mac.dmg](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-mac.dmg)** |
| Linux, 64-bit Intel and AMD | **[diskah-linux-x86_64.AppImage](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-linux-x86_64.AppImage)** |
| Linux, 64-bit ARM | **[diskah-linux-aarch64.AppImage](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-linux-aarch64.AppImage)** |

None of them is signed, because certificates for that cost money every year. Windows and macOS
therefore warn you the first time. Below is how to open diskah anyway, if you trust the download.

To get a newer version on any of them, open **Settings** in diskah and press **Check for updates**.

The version for the terminal is [further down](#in-the-terminal).

### Windows

Open the file. If Windows says that it protected your PC, choose **More info**, then **Run anyway**.
It installs for your account only, so it needs no administrator rights, and you can remove it in the
Windows settings like any other app.

### macOS

1. Open the file and drag diskah onto **Applications**.
2. Open diskah from there. macOS refuses, and you close that message.
3. Go to **System Settings**, **Privacy & Security**, scroll down, and press **Open Anyway** next to
   the line about diskah. On macOS 14 or older you can instead right-click diskah and choose **Open**.

macOS then asks whether diskah may look into your Documents, Downloads and so on. To answer once for
everything, and to see what it would otherwise leave out, turn diskah on under **Privacy &
Security**, **Full Disk Access**. Since diskah is not signed, macOS may ask again after an update.

### Linux

Allow the file to run, either in its properties or like this, and open it:

```sh
chmod +x diskah-linux-x86_64.AppImage
./diskah-linux-x86_64.AppImage
```

On ARM, write `aarch64` instead of `x86_64`.

It needs a system from 2022 or newer, such as Ubuntu 22.04 or Debian 12. If it does not start, for
example because your system lacks FUSE, add `--appimage-extract-and-run` to the second line. There is
nothing to install, so to remove diskah, delete the file.

### Building it yourself

You need [Rust](https://rustup.rs) 1.95 or newer and a C compiler. On Windows that is the Visual
Studio Build Tools, which the Rust installer offers to set up, and on a Mac `xcode-select --install`.

```sh
cargo install --git https://github.com/abdullahlheab/diskah diskah
```

Then run `diskah`, or `diskah some/folder` to scan just one folder. For the terminal version, put
`diskah-cli` at the end of that line instead of `diskah`.

## Using it

On a Mac, use <kbd>Cmd</kbd> wherever it says <kbd>Ctrl</kbd> here.

| | |
|---|---|
| Click | Select |
| Double-click, <kbd>Enter</kbd> | Look inside a folder, or go to the folder a file is in |
| Right-click | Open, show in Explorer or Finder, copy path, copy, cut, paste, delete |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search. <kbd>Esc</kbd> ends it |
| Click the title of a column | Sort by it. Click again to turn the order around |
| <kbd>Ctrl</kbd> | Press once to select several: from then on, every click adds |
| <kbd>Ctrl</kbd>+click | Add to the selection, or take out what is already selected |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo the last change to the selection |
| <kbd>Ctrl</kbd>+<kbd>C</kbd>, <kbd>Ctrl</kbd>+<kbd>X</kbd> | Copy or cut what is selected |
| <kbd>Ctrl</kbd>+<kbd>V</kbd> | Paste into the folder you are in |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>C</kbd> | Copy the path as text |
| Mouse wheel, <kbd>+</kbd> <kbd>-</kbd> | Zoom the map |
| Drag | Move around when zoomed in |
| <kbd>0</kbd> | Show the whole map again |
| <kbd>Backspace</kbd> | Up one folder |
| <kbd>↑</kbd> <kbd>↓</kbd> | Move through the list |
| <kbd>Del</kbd>, <kbd>Shift</kbd>+<kbd>Del</kbd> | Delete, after asking. The second is permanent, if allowed in the settings |
| <kbd>F5</kbd>, on a Mac <kbd>Cmd</kbd>+<kbd>R</kbd> | Scan again. With <kbd>Shift</kbd>, read everything instead of only what changed |

A search looks through the names of all files and folders in the folder you are in, and a button
extends it to the whole scan. Capitals make no difference, and several words can be in any order.
`*` stands for anything and `?` for one character, so `*.mp4` finds all MP4 videos. Where a match is
too small to have its own rectangle, the block of small files it is in lights up instead.

While several items are selected, the bar at the bottom shows how many there are and how much space
they take, next to the buttons that copy them, cut them or move them all to the bin. A plain click
never takes anything out, not even a second click on the same item. Hold <kbd>Ctrl</kbd> and click
an item to take it out, and press <kbd>Ctrl</kbd>+<kbd>Z</kbd> if that was a mistake. Before
anything is deleted, diskah lists everything, and you can still remove single items from that list.

What you have copied or cut waits in the bar at the bottom. Open the folder that it is for and press
**Paste**, or right-click a folder to paste into it without opening it. <kbd>Esc</kbd> calls it off.
Nothing moves before you paste, and files that were cut can go to another drive as well: each one
only leaves its old place when it is complete in the new one. If a name is already taken, you are
asked whether to replace what is there, keep both or skip it. On Windows, that question and the
progress come from Windows itself.

**Changes** compares with an earlier scan, the one closest to a month ago unless you pick another.
There is nothing to compare with after the very first scan, so it starts to be useful after a while.

**Duplicates** first compares files by size, then a few small parts of them, and only reads those in
full that still look the same. It leaves out files under 1 MB. **Select extras** selects all copies
but one, and prefers to keep the one that is not in Downloads and not called something like
"report (1).pdf". Right before anything is deleted, diskah checks that the copy to be kept is still
there and unchanged.

## In the terminal

`diskah-cli` is a small program of its own. It shows what takes up space in a folder, and never
changes or deletes anything.

![A folder in the terminal, with a list on the left and a treemap drawn with coloured blocks on the right](docs/images/terminal.svg)

| | |
|---|---|
| Windows | [diskah-cli-windows.zip](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-cli-windows.zip) |
| macOS, Apple and Intel | [diskah-cli-mac.tar.gz](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-cli-mac.tar.gz) |
| Linux, 64-bit Intel and AMD | [diskah-cli-linux-x86_64.tar.gz](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-cli-linux-x86_64.tar.gz) |
| Linux, 64-bit ARM | [diskah-cli-linux-aarch64.tar.gz](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-cli-linux-aarch64.tar.gz) |

On Linux it needs nothing else and also runs on old systems. This downloads and starts it:

```sh
curl -L https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-cli-linux-x86_64.tar.gz | tar xz diskah-cli
./diskah-cli
```

It opens the current folder, or the one you name, and the line at the bottom says which keys there
are. With one of these it prints a list instead:

```sh
diskah-cli --list some/folder         # what is in it, largest first
diskah-cli --largest some/folder      # the largest files, at any depth
diskah-cli --types some/folder        # file types by the space they take
diskah-cli --find "*.mp4" some/folder # files and folders by name
diskah-cli --duplicates some/folder   # files with the same contents
```

It prints 20 lines unless you ask for another number, as in `-n 100`. To update it, download it
again.

## Good to know

- A scan is kept until you close diskah or scan again. The start screen says how old each one is.
- To compare with later, diskah remembers the names and sizes of everything over 1 MB, about 2 MB for
  a drive with a million files. That stays on your computer. The settings can turn it off, which also
  deletes what it has remembered.
- **Restart as administrator** on the start screen is for Windows. A whole NTFS drive is then read
  from its own list of files, which takes seconds even the first time, and diskah sees into folders
  that are otherwise closed. Nothing else needs it.
- Network drives are only scanned when you click them, since they can be huge and slow.
- "Hidden by Windows" is the difference between what Windows says is used and what diskah could
  read. Microsoft Store apps and the drive's own file index are measured and listed separately. The
  rest is restore points and folders that only administrators may read. As administrator, diskah looks
  into those folders and lists the restore points on their own. The block appears when you scan a whole
  NTFS drive, and nothing in it can be deleted from diskah.
- "Not visible" is the same on macOS and Linux: what is in use minus what diskah could read. It is
  mostly folders of the system and of other people, and on a Mac also snapshots.
- Windows only writes down the new size of a file in its folder once the file is closed. diskah
  therefore asks large files, and those that a program is still writing to, for their size one by
  one.
- Links to other folders are shown but not followed, so nothing is counted twice.
- Sizes are written the way each system does: 1 KB is 1024 bytes on Windows and 1000 on macOS and
  Linux.
- It only uses the internet when you press **Check for updates**, to ask GitHub for the newest
  version. Nothing about you or your files is sent.
- Scanning never causes OneDrive or iCloud to download anything. Copying a file that is only there
  does, as it would in Explorer or Finder.
- The system itself and your user folder can be copied but never moved.
- On a Mac and on Linux, cutting is only for moving files within diskah. When they go to or come from
  another program, they are copied. Keep diskah open until you have pasted: what was copied in it can
  be gone once it is closed.
- On Linux, two file managers do not take files that were copied in diskah: Nemo, which comes with
  Linux Mint, and Caja. The other way round works with both.

## The code

| | |
|---|---|
| [`crates/diskah-core`](crates/diskah-core) | Scanning, sizes and treemap layout. No interface, and never changes a file. |
| [`crates/diskah`](crates/diskah) | The app, built with [egui](https://github.com/emilk/egui). What differs between Windows, macOS and Linux is in `src/sys`. |
| [`crates/diskah-cli`](crates/diskah-cli) | The terminal version, built with [Ratatui](https://ratatui.rs). |
| [`installer`](installer) | What turns the program into the downloads above, and tests them. |

```sh
cargo run --release                            # the app
cargo run --release -p diskah-cli some/folder  # the terminal version
cargo test --workspace
```

What comes next is in [docs/PLAN.md](docs/PLAN.md), and how to publish a new version in
[docs/RELEASING.md](docs/RELEASING.md).

## License

[MIT](LICENSE)
