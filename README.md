# diskah

See what is taking up space on your drives.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark.png">
  <img alt="diskah showing a drive: a list of folders by size on the left, and a treemap on the right where every file is a rectangle as large as its share of the space" src="docs/images/light.png">
</picture>

Every rectangle is a file, as big as its share of the space, inside the folders it sits in. The
colour says what kind of file it is.

- **Fast.** 1.46 million files on an NVMe drive take about 10 seconds, or a little under a minute
  the first time, before Windows has the folders in memory. No administrator rights needed.
- **All drives at once.** Every drive is scanned as soon as diskah starts, side by side, so each is
  ready by the time you open it.
- **Honest sizes.** Counts the space files really take on the drive: compressed and sparse files at
  their true size, hard links once, online-only OneDrive files as nothing.
- **Nothing missing.** Space that ordinary programs cannot look into gets its own striped block, so
  the total for a drive matches what Windows says is used.
- **Three ways in.** Browse folder by folder, list the 500 largest files, or pick a file type and see
  where all of it is.
- **Down to the smallest file.** Files too small to draw are merged into one block. Zoom in and the
  block splits up into single files, each still in its place.
- **Clean up in one go.** Press Ctrl once and every click adds a file or folder to the selection.
  Then move it all to the Recycle Bin together.
- **Careful deleting.** To the Recycle Bin by default. The settings can turn deleting off, or add
  permanent deletion. Windows itself, whole drives and your user folder are always refused.

![The same drive with all .pak files highlighted](docs/images/file-types.png)

## Getting it

**[Download diskah-setup.exe](https://github.com/abdullahlheab/diskah/releases/latest/download/diskah-setup.exe)**
for Windows 10 or 11 and open it. It installs for your account only, so it needs no administrator
rights, and you can remove it in the Windows settings like any other app.

The installer is not signed, because certificates for that cost money every year. Windows may
therefore say that it protected your PC. If you trust this download, choose **More info**, then
**Run anyway**.

To get a newer version, open **Settings** in diskah and press **Check for updates**.

### Building it yourself

You need [Rust](https://rustup.rs) 1.95 or newer, and the Visual Studio Build Tools that the Rust
installer offers to set up.

```powershell
cargo install --git https://github.com/abdullahlheab/diskah diskah
```

Then run `diskah`, or `diskah D:\some\folder` to scan just one folder.

## Using it

| | |
|---|---|
| Click | Select |
| Double-click, <kbd>Enter</kbd> | Look inside a folder, or go to the folder a file is in |
| Right-click | Open, show in Explorer, copy path, delete |
| <kbd>Ctrl</kbd> | Press once to select several: from then on, every click adds |
| <kbd>Ctrl</kbd>+click | Add to the selection, or take out what is already selected |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> | Undo the last change to the selection |
| Mouse wheel, <kbd>+</kbd> <kbd>-</kbd> | Zoom the map |
| Drag | Move around when zoomed in |
| <kbd>0</kbd> | Show the whole map again |
| <kbd>Backspace</kbd> | Up one folder |
| <kbd>↑</kbd> <kbd>↓</kbd> | Move through the list |
| <kbd>Del</kbd>, <kbd>Shift</kbd>+<kbd>Del</kbd> | Delete, after asking. The second is permanent, if allowed in the settings |
| <kbd>F5</kbd> | Scan again |

While several items are selected, the bar at the bottom shows how many there are and how much space
they take, next to the button that moves them all to the Recycle Bin. A plain click never takes
anything out, not even a second click on the same item. Hold <kbd>Ctrl</kbd> and click an item to
take it out, and press <kbd>Ctrl</kbd>+<kbd>Z</kbd> if that was a mistake. Before anything is
deleted, diskah lists everything, and you can still remove single items from that list.

## Good to know

- A scan is kept until you close diskah or scan again, so it does not show what changed since. The
  start screen says how old each one is.
- Network drives are only scanned when you click them, since they can be huge and slow.
- "Hidden by Windows" is the difference between what Windows says is used and what diskah could
  read. Microsoft Store apps and the drive's own file index are measured and listed separately. The
  rest is restore points and folders that only administrators may read, and diskah cannot tell those
  apart. The block appears when you scan a whole NTFS drive, and nothing in it can be deleted from
  diskah.
- Windows sometimes lists an old size for a file that has been changed but not opened since. diskah
  shows what Windows lists, since opening every file to check would be many times slower.
- Links to other folders are shown but not followed, so nothing is counted twice.
- It only uses the internet when you press **Check for updates**, to ask GitHub for the newest
  version. Nothing about you or your files is sent.
- It never causes OneDrive to download anything.

## The code

| | |
|---|---|
| [`crates/diskah-core`](crates/diskah-core) | Scanning, sizes and treemap layout. No interface, and never changes a file. |
| [`crates/diskah`](crates/diskah) | The Windows app, built with [egui](https://github.com/emilk/egui). |

```powershell
cargo run --release                                     # the app
cargo run --release -p diskah-core --example scan D:\   # just a summary in the terminal
cargo test --workspace
```

What comes next is in [docs/PLAN.md](docs/PLAN.md), and how to publish a new version in
[docs/RELEASING.md](docs/RELEASING.md).

## License

[MIT](LICENSE)
