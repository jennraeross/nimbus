# Nimbus

A cross-platform file manager in Rust + egui, built on [craft-libs](https://github.com/storytold/craft-libs).
It takes the parts of [Strata](https://stratafiles.io/) that make a file manager worth using:
Miller columns, a theme system you can live in, and first-class keyboard control.

![The window: sidebar, Miller columns, status bar](docs/screenshot.png)

## What works

- **Miller columns.** Every folder opens a new column. Parent columns stay visible and clickable.
  Selecting a folder opens its contents in the next column. Selecting a file shows it in the
  preview column. `h`/`l`, `Enter`, `Backspace` and double-click move through them. Focus
  follows the column. Hover never changes the selection.
- **Three views.** Miller columns, an icon grid with thumbnails, and a sortable list. `Ctrl+1/2/3`.
- **Two panes.** `F3` splits a tab into two independent panes.
- **Tabs and windows.** `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab`. Each tab keeps its own column stack and
  history. Tabs reorder by drag, close on middle click and have a context menu. New Window
  opens another Nimbus process at the current folder.
- **Themes.** 17 craft-theme built-ins, any craft theme file, and any Strata-style nine-colour TOML.
  Files are watched, so an edit applies in about a second without a restart.
- **Keyboards.** Three shortcut sets (Default, Vim, Strata), and vim sequences (`gg`, `G`, `gh`,
  `gt`/`gT`, `yy`, `dd`, counts). Letters keep their case. Plain keys go to text fields while you
  type.
- **File work.** Copy, cut, paste with a conflict prompt (keep both, replace, skip, apply to all),
  folder merge, rename, new folder, new file, Trash, permanent delete (`Shift+Delete`), undo for
  copy/move/rename/Trash, symlink-preserving copy, and drag-and-drop from Finder/Explorer.
  Dragging rows past the window starts a native drag out to Finder or Explorer on macOS and
  Windows; Linux keeps internal drag-and-drop only.
  Copy, move, delete and Trash run on worker threads with progress, cancel and retry in the
  status bar. Copy also writes a native file list to the system clipboard, so Finder, Explorer
  and Linux file managers can paste the same files; Paste reads file lists copied there.
  `Reveal in File Manager` shows the row in Finder or Explorer. `Ctrl+L` accepts `~`, `$HOME`,
  quoted paths and relative paths, and shows a bad path inline without closing.
- **Context menus.** Right-click a row for open, copy, cut, paste, rename, Trash, properties,
  extract archive, batch rename, new folder and pin.
- **Previews and Quick Look.** The rightmost Miller column previews the selected file. `Space`
  opens a large centered Quick Look overlay for the cursor row in every view,
  like Finder's Quick Look: arrows and vim movement keep it open and preview the next row,
  `Space`, `Escape` or a click outside closes it, and Open, Open with, Reveal, Copy path, Edit
  and Print sit in its header and footer. The side preview pane (`Ctrl+Shift+E`) stays available
  in Icons and List views. Code and text previews are monospace with syntax highlighting for
  about 220 languages through syntect and the two-face syntax bundle (including TypeScript,
  TOML, Kotlin, Swift, Zig and Dockerfile), read up to
  1 MiB with 16 KiB line caps, virtualised by line and kept off the UI thread. Markdown files
  (`.md`, `.markdown`) show a rendered view with headings, paragraphs, lists, quotes, code
  blocks, rules, tables and inline bold/italic/code/links, wrapped at a readable width of up to
  760 px including list items and table cells. Markdown fenced code blocks get syntax colours
  from their info string, and Strata TOML themes can set `syntax_*` colours for the highlighter.
  Folder previews
  are listed on worker threads. Image thumbnails decode on a small priority worker pool with
  EXIF orientation and are cached on disk under the user cache folder (256 MiB cap, trimmed
  oldest-first on start and during writes; compact JPEG/QOI files with a full key check;
  Settings → Advanced shows its size and has Clear thumbnail cache). Preview images use
  one shared 1024 px decode per file across Quick Look, the side pane and the Miller column,
  and the grid thumbnail shows while the sharp decode runs. Text and code previews wrap at the
  pane width, and Markdown code blocks wrap too. PDF pages are rendered with `craft-pdf` in one
  helper process per document (the file is read once, one page per request in the background),
  so page 1 shows first and later pages fill in for
  a vertical scroll of up to 100 pages, with page-number captions and text extraction as a
  fallback; SVGs with
  `craft-svg`, and extra image formats through `craft-image-codecs` (HEIC/HEIF, AVIF, JPEG XL,
  JPEG 2000, OpenEXR, TGA, PNM, DDS, PCX, XPM, IFF, FITS, JPEG-LS, Radiance HDR). The
  `nimbus-preview` helper also handles RAW files (the embedded JPEG when present; otherwise
  rawler decodes the sensor data, demosaics it and applies orientation), video frames (via
  `ffmpeg`, with resolution and duration from `ffprobe`), audio tags, duration and cover art,
  and Office documents (on macOS `.docx`/`.docm`, `.xlsx`/`.xlsm`, `.pptx`/`.pptm`, `.odt`,
  `.ods`, `.odp`, `.rtf` render a page preview through Quick Look when available; otherwise they
  show extracted text with headings, tables, sheets and slides, as do legacy `.doc`, `.xls`
  and `.ppt`). Unknown and extensionless files fall back to text when they are not binary. The
  helper runs inside `sandbox-exec` on macOS and `bwrap` on Linux with a 3 s timeout (8 s for
  PDF pages and Office rendering); when the sandbox is missing the preview says "Preview not
  isolated". Audio plays inside the app with Play/Pause, Stop and
  position, plus an Open in player button; video shows a frame with a "Play in player" button
  that opens the default app. Preview actions Open, Open with, Reveal, Copy path, Edit in
  external editor and Print are in the File menu, the context menu, Quick Look and under the
  side preview.
- **Live folders.** Main columns are read and sorted on worker threads through a newest-wins
  listing queue with a small folder cache, so opening a large folder does not block the window.
  The open folder is watched with a 250 ms debounce, so a file made by another app appears within
  a second with no refresh. If the OS watch cannot start, the status bar says to press `Ctrl+R`.
- **Search and filter.** `Ctrl+K` fuzzy find below the current folder (with a content search
  option, bounded by file size and depth), `Ctrl+F` filters the open panes by name, and
  `Ctrl+Shift+P` is a command palette.
- **Trash and archives.** A Trash view lists deleted items with original paths and can restore
  or empty Trash where the OS allows it. Zip archives open in an extract dialog.
- **Places and organization.** The sidebar lists Home, Recent, Volumes and Network places,
  with eject on volumes where supported and a Connect dialog for network targets. Batch rename
  previews names before applying, Properties shows dates, size, type, path and permissions, and
  copy/move progress can be cancelled and retried. Sort by extension and folder size, hover a
  folder to peek inside, and divider widths are saved.
- **Session.** Tabs, panes and the current folder come back on start when Restore tabs is on.
- **Updates.** Settings → Updates checks a JSON release feed with `curl` and says whether a
  newer version exists. `NIMBUS_UPDATE_URL` sets another feed; download and install stay
  manual.
- **Pins** in the sidebar, history, hidden files, sort by name/size/date/kind, filter per pane.
- **Window layout.** A top bar holds the menu and tab strip. Settings → Appearance chooses a drawn
  or system titlebar; drawn is the default on macOS and Windows, and system is the default on
  Linux. Drawn uses traffic lights on macOS, Windows buttons on Windows, and GNOME-style buttons
  on Linux that follow the system button layout. A toolbar below holds the sidebar toggle, breadcrumb, view switch,
  sort, Preview toggle, filter and search. Help and Settings live in the menu. The
  sidebar lists Places and Pinned items only; themes live in Settings, the command palette and the
  `☰` menu. Folder rows and places use coloured icons, the selected row gets an accent fill and
  rail, and open parent folders stay quiet with an arrow. The preview card shows the title,
  preview, kind/size/dimension chips, Details and actions, with a Quick Look hint at the bottom.
  The status bar shows item counts, selection size, the path, the active key set and Shortcuts.

## Tiling window managers

The app never asks for a window position, and the inner size in `main.rs` is only a hint. It works
in a tile as narrow as 380×260:

- Below 720 px of width the sidebar hides itself. Below 820 px the preview pane stays closed, so
  the columns keep their room. Widen the tile and both come back.
- `Ctrl+B` (View → Sidebar) shows and hides the sidebar on any size, which is the useful one in a
  tile that shares the screen.
- The minimum column width is 180 px (Settings → Files → Column width), and columns scroll
  horizontally, so a narrow tile shows fewer columns rather than squashed ones.
- On Wayland the window sets the app id `nimbus`, so compositor rules can match it.
- No window position or size is restored. The layout is the window manager's job. Tabs come back
  only when Restore tabs is on.

## Build and run

Needs Rust 1.95 or later.

```sh
cargo build -p nimbus   # builds nimbus and the nimbus-preview helper beside it
cargo run -p nimbus
```

```sh
cargo test --workspace   # 163 tests
cargo build --release -p nimbus
```

```sh
packaging/macos/package.sh   # macOS: package/Nimbus.app and package/nimbus-<version>.dmg
```

## Keys

The same actions are in the menus and the command palette. `F1` lists them.

| Action | Default | Vim |
| --- | --- | --- |
| Move the cursor | `↑` `↓` | `j` `k` |
| Open / enter | `Enter` | `l` |
| Go up a column | `Backspace` | `h` |
| Home folder | `Ctrl+Shift+H` | `Ctrl+Shift+H` |
| First / last row | `Home` `End` | `gg` / `G` |
| Quick Look | `Space` | `Space` |
| Preview pane | `Ctrl+Shift+E` | `Ctrl+Shift+E` |
| Filter this folder | `Ctrl+F` | `Ctrl+F` |
| Sidebar | `Ctrl+B` | `Ctrl+B` |
| Copy / cut / paste | `Ctrl+C` `Ctrl+X` `Ctrl+V` | `yy` / `dd` / `p` |
| Rename / delete | `F2` / `Delete` | `r` / `D` |
| New folder / file | `Ctrl+Shift+N` `Ctrl+N` | `n` / `N` |
| Find files | `Ctrl+K` | `/` |
| Command palette | `Ctrl+Shift+P` | `:` |
| New / close tab | `Ctrl+T` `Ctrl+W` | `t` / `q` |
| Next / previous tab | `Ctrl+Tab` `Ctrl+Shift+Tab` | `gt` / `gT` |
| Hide files | `Ctrl+H` | `gh` |
| Cycle sort | `Ctrl+S` | `s` |
| Second pane | `F3` | `F3` |
| Undo | `Ctrl+Z` | `u` |
| Select all | `Ctrl+A` | `V` |

Pick a set in Settings or in `F1`. Picking Vim turns on "Vim sequences": `gg`, `G`, `gh`, `gt`,
`gT`, `yy`, `dd`, and counts like `3j`. Keys not in the Vim column keep their Default binding.

## Themes

Built-ins come from craft-theme; the default is Adwaita Dark. To add your own:

1. Copy a file from `themes/` in this repo, or write a craft theme JSON file.
2. Put it in the theme folder (Settings → Open theme folder):
   - macOS: `~/Library/Application Support/nimbus/themes/`
   - Linux: `~/.config/nimbus/themes/`
   - Windows: `%APPDATA%\nimbus\themes\`
3. A `.toml` in the Strata nine-colour format is imported to craft JSON in `themes/library/`.
4. A `.json` in the craft `craft-design-theme` format is read directly.

Format, mapping table and a wallpaper-generator example: [docs/themes.md](docs/themes.md).

## Layout

```text
crates/fm-core/       entries, listings, sort, pane state machine, fuzzy search, file ops, undo
crates/fm-fs/         typed paths, FsError, native file clipboard, platform actions
crates/fm-ui/         palette bridge, theme library, settings, commands, previews, cache, the window
crates/nimbus-preview/ isolated preview helper library: protocol, PDF, RAW, video, audio, office
apps/nimbus/          the binaries (nimbus and nimbus-preview)
packaging/macos/      app bundle script and Info.plist
themes/               sample Strata-format themes
assets/               app icon files
docs/                 themes, shortcuts, manual checks, packaging, performance
```

## craft-libs at work

- `craft-theme`: theme model, seeds and pins, derivation with contrast repair, the
  `craft-design-theme` file format, and the 17 built-ins. Every colour in the window comes from
  resolved tokens (`tokens.color(ColorToken::SurfacePanel)` and so on), through one bridge in
  `fm-ui/src/palette.rs`.
- `craft-keymap`: `Chord` parses and displays user chords per platform. Sets, overrides and dispatch
  are app code in `fm-ui/src/commands.rs`, because the vim sequences need a pending-key layer that
  `craft-keymap` does not model.
- `craft-settings`: `config.toml`, atomic saves, unknown-key preservation, debounced writes.
- `craft-pdf` (raster), `craft-svg` (bounded usvg parse and resvg draw) and
  `craft-image-codecs` run inside the `nimbus-preview` helper for rendered PDF pages, SVG
  previews and extra raster formats. `craft-pdf`'s raster feature takes the pinned patched
  `hayro`, `vello_cpu`, `vello_common` and `kurbo` crates from the same craft-libs revision via
  workspace `[patch.crates-io]`.

Deliberate deviations from the plan in `PLAN.md`:

| Plan | What happened |
| --- | --- |
| `craft` facade, `craft-ui` shell and widgets | Not used. The pinned `craft-ui` needs the craft egui fork; the app builds on egui 0.37 from crates.io. Panels, lists and rows are app-drawn. |
| `craft-theme-store` suite folder | Not used. Themes live in the app's own folder with a `notify` watcher. |
| `craft-browse` places and thumbs | Not used. Listing, places and thumbnails are small enough to own here. |
| `craft_host::JobQueue` | Not used. Main columns use a two-worker newest-wins listing queue with a 32-folder cache; previews keep their own small worker caches; file operations and content search run on worker threads with progress events. |
| Native clipboard | `clipboard-rs` reads and writes file lists on macOS, Windows and Linux (X11 and Wayland). The cut flag stays inside the app, so a cut pasted into another app copies the files. |
| Sandboxed preview helper processes | Built as `nimbus-preview`, run through `sandbox-exec` on macOS and `bwrap` on Linux with a 3 s timeout (8 s for PDF pages) and bounded reads/decode. On Windows the sandbox is not wired in, so the preview shows "Preview not isolated". PDF renders up to 100 pages one per request in the background and stacks them in a vertical scroll, so page 1 appears first (text extraction is the fallback); Markdown previews render headings, lists, quotes, code blocks and tables with `pulldown-cmark`, and fenced code blocks get syntect colours from their language; RAW uses the embedded JPEG, or rawler with a bilinear demosaic and orientation when there is none; video frames need `ffmpeg` in PATH and use `ffprobe` metadata when present; audio shows tags and cover art and plays in the app through rodio (Play/Pause, Stop, position) with Open in player; Office/OpenDocument/RTF files show extracted text, including legacy `.doc`/`.xls`/`.ppt`; video playback stays in the system player. |
| 95 Tinted palettes | Not shipped. The importer reads Strata TOML files, and `themes/` has three samples; the built-ins are craft-theme's 17. |

## Not there yet

Independent splits beyond two panes, a built-in embedded terminal, OS drag-out on Linux,
in-app video playback, translations, automatic update download and install, the Windows preview
sandbox, and store packaging for all three stores. The macOS app bundle and DMG are built by
`packaging/macos/package.sh`, but Mac App Store submission is not built. Multi-window support
opens a separate process rather than sharing one session.

## Licence

MIT OR Apache-2.0. Strata is GPL-3.0-or-later; nothing here is copied from its source. Theme
colours in `themes/` follow published palettes (MIT-licensed families) and are data, not code.
The RAW fallback links `rawler` (LGPL-2.1) as a library dependency. Syntax highlighting uses
`syntect` and the `two-face` syntax bundle (MIT OR Apache-2.0).
