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
- **Honest sizes.** Counts the space files really take on the drive: compressed and sparse files at
  their true size, hard links once, online-only OneDrive files as nothing. It also says how much it
  could not see.
- **Three ways in.** Browse folder by folder, list the 500 largest files, or pick a file type and see
  where all of it is.
- **Careful deleting.** To the Recycle Bin by default. The settings can turn deleting off, or add
  permanent deletion. Windows itself, whole drives and your user folder are always refused.

![The same drive with all .pak files highlighted](docs/images/file-types.png)

## Getting it

There is no download yet. To build it you need Windows 10 or 11, [Rust](https://rustup.rs) 1.95 or
newer, and the Visual Studio Build Tools that the Rust installer offers to set up.

```powershell
cargo install --git https://github.com/abdullahlheab/diskah diskah
```

Then run `diskah`, or `diskah D:\some\folder` to go straight to one folder.

## Using it

| | |
|---|---|
| Click | Select |
| Double-click, <kbd>Enter</kbd> | Look inside a folder, or go to the folder a file is in |
| Right-click | Open, show in Explorer, copy path, delete |
| <kbd>Backspace</kbd> | Up one folder |
| <kbd>↑</kbd> <kbd>↓</kbd> | Move through the list |
| <kbd>Del</kbd>, <kbd>Shift</kbd>+<kbd>Del</kbd> | Delete, after asking. The second is permanent, if allowed in the settings |
| <kbd>F5</kbd> | Scan again |

## Good to know

- Some folders belong to Windows and cannot be read, so the total is lower than what Explorer shows
  as used. The status bar says how many there are, and the difference when you scan a whole drive.
- Windows sometimes lists an old size for a file that has been changed but not opened since. diskah
  shows what Windows lists, since opening every file to check would be many times slower.
- Links to other folders are shown but not followed, so nothing is counted twice.
- It never contacts the internet, and never causes OneDrive to download anything.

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

What comes next is in [docs/PLAN.md](docs/PLAN.md).

## License

[MIT](LICENSE)
