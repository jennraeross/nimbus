# Nimbus

**A calm, fast file manager for macOS, Windows and Linux.**

Nimbus makes it easy to see where you are, find what you need, and move files without worry. Miller columns keep the path in view, Quick Look shows previews right away, and the keyboard stays in charge. It is built with Rust and egui.

![Nimbus showing the sidebar, Miller columns, preview pane and status bar](docs/screenshot.png)

## What you can do

### Browse your way

- **Miller columns** show each folder beside its parent, so you can walk through folders and go back without losing your place.
- Switch to an **icon grid** or a **sortable list** with `Ctrl+1`, `Ctrl+2` and `Ctrl+3`.
- Use the **sidebar** for Home, Desktop, Documents, Downloads, Pictures, pinned folders, drives and network locations.
- Open **tabs** with `Ctrl+T` and split a tab into **two panes** with `F3`.
- Keep the **preview pane** open, or press `Space` for a large **Quick Look** overlay.
- The open folder refreshes when another app changes it. No manual reload needed.

### Find anything

- Press `Space` to preview images, code with syntax colours, Markdown, PDFs, SVGs, RAW photos, video frames, audio and Office documents.
- `Ctrl+K` fuzzy-finds files below the current folder. It can also search inside files.
- `Ctrl+F` filters the current folder by name.
- `Ctrl+Shift+P` opens the command palette.
- `Ctrl+L` jumps to a path. It accepts `~`, `$HOME`, quoted paths and relative paths.

### Move and organise files safely

- Copy, cut, paste and drag files from Finder or Explorer. You can also drag files out to Finder or Explorer on macOS and Windows.
- When a name already exists, choose **Keep both**, **Replace** or **Skip**. You can apply one choice to all items.
- Rename, batch rename, create folders and files, and view file properties and permissions.
- Move files to **Trash**, restore them from the Trash view, or delete permanently with a clear warning.
- **Undo** copy, move and Trash actions.
- **Compress** selected items into a zip archive and extract existing zip archives.
- Long operations run in the background. You can cancel them, retry failed items, and follow progress in the status bar.

### Make it yours

- Choose from built-in themes, including **Everforest, Catppuccin, Rosé Pine, Dracula, Nord, One Dark and Solarized**, plus the craft-theme collection.
- Switch between light and dark, adjust text size and row density, and choose the drawn or system titlebar in **Settings**.
- Import a theme or write your own. Files in the theme folder reload in about a second. See the [theme guide](docs/themes.md).
- Pick a keyboard set: **Default**, **Vim** or **Strata**. Vim sequences such as `gg`, `G`, `yy` and `dd` work too. Press `F1` to see every shortcut.

## Install and run

Nimbus does not have downloadable release builds yet. Build it from source. You need Rust 1.95 or later. Release builds are created by the release workflow when a version tag is pushed; see the [packaging guide](docs/packaging.md).

```sh
git clone https://github.com/jennraeross/nimbus.git
cd nimbus
cargo run -p nimbus
```

### macOS app bundle

```sh
packaging/macos/package.sh
```

This builds `package/Nimbus.app` and a DMG. The app is signed ad-hoc. On first launch, right-click the app and choose **Open**.

Linux and Windows build steps are in the [packaging guide](docs/packaging.md).

## Quick keys

| Action | Keys |
| --- | --- |
| Move the cursor | `↑` `↓` or `j` `k` in Vim |
| Open or enter | `Enter` |
| Go back | `Backspace` or `h` in Vim |
| Quick Look | `Space` |
| Find files | `Ctrl+K` |
| Filter this folder | `Ctrl+F` |
| Command palette | `Ctrl+Shift+P` |
| Go to path | `Ctrl+L` |
| Rename | `F2` |
| Move to Trash | `Delete` |
| Undo | `Ctrl+Z` |
| Settings | `Ctrl+,` |
| All shortcuts | `F1` |

More details: [shortcuts guide](docs/shortcuts.md).

## Documentation

- [Shortcuts](docs/shortcuts.md)
- [Themes](docs/themes.md)
- [Packaging and build steps](docs/packaging.md)
- [Manual checks](docs/manual-checks.md)

## Feedback and contributions

Found a bug or have an idea? [Open an issue](https://github.com/jennraeross/nimbus/issues). Pull requests are welcome. Run `cargo test --workspace` before you send a change.

## Credits and licence

Nimbus is free and open source under **MIT OR Apache-2.0**. It is built with Rust, egui and [craft-libs](https://github.com/storytold/craft-libs), which also provides theme tokens, PDF and SVG previews, and extra image format support.

Theme colours in `themes/` follow published palettes and are data, not code. The RAW preview fallback links `rawler` (LGPL-2.1). Syntax highlighting uses `syntect` and the `two-face` syntax bundle. Strata is GPL-3.0-or-later; no Strata source code is copied here.
