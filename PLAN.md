# Implementation plan: a cross-platform Strata-like file manager

Rust + egui, built on [craft-libs](https://github.com/storytold/craft-libs).
Reference app: [Strata](https://stratafiles.io/) (Linux, GPL-3.0-or-later).

This file is the working plan. It records the order of work. Each step says what to
build, which craft API to use, and how to know the step is done. Do the steps in
order. Do not start a later phase before its phase gate passes.

Working name: **Nimbus**. Change it in one place: `AppInfo.id`, `Settings::APP_ID`
and the config folder name.

## Status after the first implementation pass

| Phase | State | Notes |
| --- | --- | --- |
| 0 Repository, toolchain, build | done | Rust 1.99.1, craft pin `63fdfec`; CI file added for Linux, macOS and Windows |
| 1 Shell, settings, host, theme bridge | done | craft-settings for `config.toml`; theme library with a `notify` watcher; settings window |
| 2 Core model | done | `fm-core`: entries, listing, natural sort, pane state machine, selection, history, ops, undo, fuzzy search; 22 tests |
| 3 Filesystem layer | done | folder watch with a 250 ms debounce and a `Ctrl+R` fallback notice; main columns read and sort on a two-worker newest-wins listing queue with a 32-folder cache; preview folder listings and text reads run on worker threads; typed paths accept `~`, `$HOME`, quotes, relative paths and `.`/`..`, with an inline error; `Reveal in File Manager` per OS in `fm-fs`; one `FsError` kind and message; native file clipboard read/write on macOS, Windows and Linux (X11/Wayland); the cut flag is app-local; file operations, Trash and search run on workers |
| 4 Miller columns UI | done | three views, focus, per-column scroll and selection, rightmost preview column, preview pane, status bar; 100k rows virtualised |
| 5 Theming depth | mostly | Strata TOML importer, craft JSON files, live reload, catalog, export; 17 built-ins, not 95; no in-app palette editor |
| 6 Keys and Vim | done | three sets, overrides, vim `gg`/`dd`/counts, command palette, menus, `F1`; dispatch is app-side, `Chord` is craft-keymap's |
| 7 Previews | done | `Space` opens a centered Quick Look overlay (arrows/vim movement browse, Space/Esc/click-outside close) with large image/PDF/SVG/raster/RAW previews, text, folder listings, office documents, audio cover art/tags and video frames; side preview pane stays on `Ctrl+Shift+E`; images in-process on workers with EXIF orientation; on-disk thumbnail cache under the user cache folder with a 256 MiB LRU cap, size shown and Clear in Advanced; text previews are monospace with syntect and two-face highlighting (about 220 languages), 1 MiB cap, 16 KiB line cap, wrapped at pane width and virtualised by wrapped row, on workers; Markdown (`.md`, `.markdown`) rendered with `pulldown-cmark` (headings, lists, quotes, code blocks, tables, inline styles) with wrapping paragraphs and code blocks, fenced code blocks highlighted with syntect by info string, and Strata TOML `syntax_*` colours applied when set; `nimbus-preview` helper with 3 s timeout (8 s per PDF page), bounded reads and decode cap: PDF renders up to 100 pages in the background, one helper process and one file read per document, one page per request, stacked in a vertical scroll so page 1 shows first (text extraction fallback), SVG rendered with `craft-svg`, extra raster formats via `craft-image-codecs` (HEIC/HEIF, AVIF, JXL, JP2, EXR, TGA, PNM, DDS, PCX, XPM, IFF, FITS, JPEG-LS, HDR), RAW embedded JPEG (or rawler decode with a bilinear demosaic and orientation when there is none), video frame at 10% of the video with `ffprobe` resolution/duration caption via `ffmpeg`, audio tags/duration and cover art with `ffprobe` fallback and in-app playback through rodio (Play/Pause, Stop, position), Office/OpenDocument/RTF text extraction including legacy `.doc`/`.xls`/`.ppt` streams, video keeps a Play in player button that opens the default app (no in-app video); macOS `sandbox-exec`, Linux `bwrap`, Windows reports Unavailable; preview actions Open, Open with, Reveal, Copy path, Edit, Print |
| 8 Tabs, panes, pins, history, file work | done | two panes, tabs with reorder, middle-click close and context menu, optional session restore, pins, recent folders, history and breadcrumbs, filter, right-click menu, worker-backed copy/cut/paste with conflict, merge, progress, cancel, retry and apply-to-all, rename, batch rename, Trash view with restore, undo, properties/permissions, OS drag-in, native OS drag-out on macOS and Windows, internal drag-and-drop and zip extraction; Linux keeps internal drag only |
| 9 Polish, packaging, release | partial | README, docs, sample themes, CI on three OSes, app icons, macOS app bundle and DMG script, Settings update check; no translations, automatic update install, or Linux/Windows store builds |

A tiling window manager is a first-class case: no position is requested or restored, the minimum
size is 380×260, the sidebar hides below 720 px and the preview below 820 px, and `Ctrl+B` toggles
the sidebar by hand. See "Tiling window managers" in `README.md`.

Deviations are listed in `README.md` under "craft-libs at work". The biggest: `craft-ui` and its
egui fork were not used, `craft-theme-store` and `craft-browse` were replaced by app code, and the
preview helper runs sandboxed on macOS and Linux but not Windows; PDF preview renders up to 100
pages in a scroll, Markdown previews render with
`pulldown-cmark`, audio plays inside the app through rodio (tags, cover art, Play/Pause, Stop,
position), and video keeps a Play in player button (Quick Look shows a frame with metadata).

---

## 0. Ground rules

Read this before step 0.1. These rules apply to every step.

1. **One dependency.** Only `craft`, pinned to one tag or rev. Never add a second
   egui: use `craft::egui` and `craft::ui`. A second egui gives two sets of types
   that do not mix.
2. **Toolchain.** Rust 1.95 or later (craft-libs needs it). Current machine has
   1.99.1 on arm64 macOS, so this passes. Pin with `rust-toolchain.toml`.
3. **Framework conventions.** Components go where the framework puts them. App
   code reads services from `Host::of(ui)`, never as function parameters. Features
   return edit events; the app owns undo. Dialogs are values on `DialogHost`.
4. **Threads.** No file I/O, stat, decode or copy on the UI thread. Use
   `craft_host::queue::JobQueue`.
5. **No source copying.** Strata is GPL-3.0-or-later and uses Rune, not egui. Do not
   copy its code. Palette data comes from the MIT Tinted Theming schemes.
6. **Names.** Crates `nimbus-*` or short `fm-*`; pick one and keep it. Public
   types carry their full name (plan §B.3 of the craft docs).
7. **Every step ends green.** `cargo build`, `cargo test`, `cargo clippy -- -D warnings`
   and `cargo fmt --check` pass before you move on. A UI step also needs a story
   snapshot or a manual note in `docs/manual-checks.md`.
8. **Platform suffix.** A path or behaviour that differs per OS lives in its own
   small module (`fm_fs::platform::{unix, windows, macos}`), chosen once by `cfg`.

### Definition of done for the whole app

The app is done when a user on each of Linux, macOS and Windows can:

- open it, see their home folder in Miller columns, and move with `h j k l`;
- open a second pane, two tabs, and use pins and back/forward;
- switch views between Miller, grid and a sortable column list;
- copy, move, rename, delete to Trash, and undo, across a restart-free session;
- preview an image and a text file without leaving the window;
- pick any of the shipped palettes, or drop in a Strata-style theme file, and see
  the whole window change, including open windows, without a restart;
- pick the Vim shortcut set, edit it, export it, import it.

---

## Phase 0 — Repository, toolchain, build loop

### 0.1 Create the workspace

- `Cargo.toml` workspace, edition 2024, resolver 3.
- Members: `crates/fm-core`, `crates/fm-fs`, `crates/fm-theme`, `crates/fm-keymap`,
  `crates/fm-ui`, `apps/nimbus`.
- Workspace `[workspace.dependencies]` for `craft` and every third-party crate, so
  versions are set once. Shared `[lints]` with `unsafe_code = "forbid"`.
- `rust-toolchain.toml` with the channel and `rustfmt`, `clippy`.
- `rustfmt.toml`, `.gitignore` (`target/`), `LICENSE`, `README.md`,
  `THIRD_PARTY_LICENSES.md`.

Done when: `cargo build` on an empty workspace works.

### 0.2 Pin craft-libs and prove it builds

- Add `craft` with `features = ["ui", "browse", "theme-store", "keymap", "settings", "i18n", "menu"]`.
- Write `apps/nimbus/src/main.rs` that only opens an empty `eframe` window through
  the craft shell entry and paints a label with the resolved tokens.
- Run the craft gallery once (`cargo run -p craft-ui-gallery`, or the `cl` loop the
  docs describe) to confirm the pin, fonts and egui fork behave on this machine.

Done when: a window opens, closes cleanly, and the label shows token colours.

**Gate 0:** record the exact `craft` rev/tag in `README.md`. Note any patch the fork
needs on macOS. If the pin does not build, stop and pick a newer tag before writing
app code.

### 0.3 CI

- GitHub Actions matrix: ubuntu-latest, macos-14, windows-latest.
- Steps: fmt, clippy, test, `cargo build --release`.
- Linux job installs what egui/winit need (`libxkbcommon`, `libwayland`, x11 devel).
- Cache `~/.cargo` and `target`.

Done when: all three jobs pass on a trivial commit.

### 0.4 App identity

- `AppInfo { id: "nimbus", name: "Nimbus", version: env!("CARGO_PKG_VERSION") }`.
- Icon asset, plus `icon_png` on the builder.
- `docs/manual-checks.md` with one checklist per OS.

Done when: the window title, About panel and config folder all use the same name.

---

## Phase 1 — App shell, settings, host, theme bridge

This phase gives the app a spine: one window, one settings file, one theme, one
place to hang commands. No file listing yet.

### 1.1 Settings type

- `apps/nimbus/src/settings.rs` with `Prefs` (top-level fields become TOML sections):
  `general`, `appearance`, `files`, `keys`, `window`, `recent`, `places`.
- Implement `craft_settings::Settings`: `APP_ID = "nimbus"`, `SCHEMA_VERSION = 1`,
  `migrate` returns `Ok(())`.
- `#[serde(default)]` on every struct. No `deny_unknown_fields`.
- `FilePrefs`: default view, sort, show hidden, density, column width, preview on,
  confirm delete, follow system appearance.
- `Appearance`: `last_suite` (`Accepted`), text size, radius/glow/transparency
  overrides (see 5.6), icon pack.
- `Files`: placed pins (Vec), recent paths, trash vs permanent delete, thumbnail size.

Done when: `SettingsStore::<Prefs>::open(Location::Auto)` writes `config.toml` on first
flush and reloads it. A test with `Location::Memory` covers defaults and merge.

### 1.2 Host

- Build `Host::builder(AppInfo{..}).icon_png(..).settings(sections).i18n(i18n).build()`.
- Implement `SectionStore` over the settings store, so every craft feature's settings
  section lands in our `config.toml`.
- Install with `host.install(&ctx)` in `App::update` (idempotent guard).
- Give the app a `Jobs` implementation: keep the default `ThreadJobs`; for tests use
  `ManualJobs`, which the framework provides.

Done when: `Host::of(ui)` returns the host from inside a story, and a feature settings
section survives a restart.

### 1.3 Shell and window

- `craft_ui::shell::AppShell` with the app's slots: title bar, left rail/sidebar,
  centre body, status bar. Use the craft title bar, not a custom one; on Windows it
  answers hit tests through `embed::before_ui`.
- Window: initial 1280x820, minimum 900x560, restore from `window` section,
  `MergeRule::Whole` for that key.
- `before_ui` call for the root frame; `CloseDecision` handler that flushes settings
  and saves window size.
- Title bar shows the focused path (like Strata's breadcrumb strip) and the selection
  count in the status bar.

Done when: window opens at the saved size, and reopening restores position.

### 1.4 Theme: client, defaults, first paint

- `SuiteDir::resolve(false)`, `StoreOptions::new("nimbus <ver>").last_accepted(prefs.last_suite.clone())`,
  `SuiteWatch::open(dir, options, move || ctx.request_repaint())`, `SuiteClient::new(watch)`.
- Each frame: `if client.sync() || choice_changed { ... }`. Load one atomic every
  frame; rebuild styles only when `generation()` changes.
- `AppDefaults`: theme pair (dark default), mode `system`, size Comfortable,
  `AppSizes` from the app's own `sizes.json`, so row height, gaps and radius follow
  one file.
- `resolve_selection(...)` → tokens → `craft_ui::style` → egui style. Never touch
  `ctx.set_style` by hand elsewhere.
- Store `client.accepted()` in `prefs.last_suite` on change.

Done when: editing `selection.json` by hand while the app runs changes the window
within a second, with no restart.

### 1.5 Appearance page

- Add a Settings window (craft preferences pattern) with pages: General, Appearance,
  Files, Keyboard, Advanced.
- Appearance uses the suite `AppearancePage` (theme chips, light/dark rows, mode,
  size, contrast, motion, text size).
- Add our own rows below: density (Compact/Comfortable, writes `size`), transparency
  (surface alpha), corner radius, glow. They write into the suite selection or our
  settings section, never into egui directly.

Done when: changing size or text size in the page repaints the whole window and
survives restart.

### 1.6 Crash and error surface

- One `Notices` channel from jobs to the status bar (craft notice component).
- Startup `LoadReport` problems: show one line in the status bar and a details popover.
- Panic hook writes a log file to the cache dir (no telemetry, no network).

Done when: a corrupt `config.toml` is moved aside and the app opens with defaults and
a visible notice.

**Gate 1:** the app has identity, settings, a suite theme and a settings window. Run
it on all three OSes once; fix platform-specific window problems here, not later.

---

## Phase 2 — Core model (no egui)

`fm-core` is pure data and functions, so the navigation logic is testable without a
window. This is the most important phase for correctness. Write tests as you go.

### 2.1 Entry and identity

```rust
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,          // Dir | File | Symlink { dir: bool } | Special
    pub size: Option<u64>,        // None for dirs and unknown
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>, // None on Linux where unavailable
    pub ext: Option<String>,
    pub hidden: bool,
    pub is_link: bool,
}
```

- Never store an open `File` handle or metadata struct in the model.
- `EntryId(u64)` assigned by the listing, stable while the listing lives, so
  selection survives a refresh by path lookup, not by index.
- `EntryKind` decides the icon, the open action and whether `l` descends.

Done when: unit tests cover a file, a dir, a broken symlink, a symlink to a dir, a
socket/device.

### 2.2 Column and pane state machine

- `Pane { columns: Vec<Column>, focus: usize, view: ViewMode, sort: Sort, filter, history }`.
- `Column { path, entries: Arc<[Entry]>, selected: BTreeSet<EntryId>, cursor, anchor, scroll, loading }`.
- Operations, all pure functions returning a new state or an intent:

| Function | Effect |
| --- | --- |
| `enter(&mut self, id)` | If dir: truncate columns after focus, push new column with `path/id`, focus it. If file: return `Intent::Open(path)`. |
| `back(&mut self)` | Pop columns after focus-1, keep the popped path's cursor. At column 0, use `history.back()`. |
| `move_cursor(delta)` | Move within the focused column, clamp, clear multi-select unless extending. |
| `select_toggle`, `select_range`, `select_all`, `select_none` | Per-column selection. |
| `refresh(path)` | Replace entries, keep selection by path, drop gone entries. |
| `locate(path)` | If `path` is under the current column path, rebuild the stack to it. Used by search, pins and `Ctrl+L`. |

- History: `Vec<PathBuf>` back and forward, capped (e.g. 100), deduplicated on push.

Done when: table-driven tests cover enter/back/refresh/locate, including a directory
that disappears under the cursor and a symlink loop (depth cap).

### 2.3 Sorting and grouping

- `SortKey::{Name, Size, Modified, Kind, Extension, None}`, direction, `DirsFirst`,
  `group_by_kind` flag, `case_sensitive`, natural number ordering (`file2` before
  `file10`).
- Filter: case-insensitive substring first (Strata calls it "filter the current
  pane"), fuzzy score later in 6.6.
- Sorting runs on indices (`u32`) off-thread, so the UI keeps a stable order while the
  list changes. Never re-sort on the UI thread for big folders.

Done when: tests cover natural order, `._` and dotfiles under hidden rules, `.tar.gz`
extension grouping, and 100k synthetic entries sorted in a benchmark under 100 ms.

### 2.4 Selection and cursor rules

- Single click selects; `Ctrl`-click toggles; `Shift`-click extends from anchor;
  `j`/`k` moves the cursor and replaces selection; `Shift+J/K` extends it.
- Moving the cursor scrolls the row into view (the UI reads the intent, not the model).
- Entering a folder clears the parent's multi-select but keeps its cursor, so `h`
  returns to the row you left.

Done when: tests encode these rules; they are the ones users notice.

### 2.5 Operation log (undo model)

- `Op::{Move{from,to}, Copy{..}, Rename{from,to}, Trash{paths, trashed_to}, Rm, Mkdir, NewFile}`.
- `UndoStack` holds inverted ops, capped at 100, session-scoped in v1.
- Conflict policy is data: `OnConflict::{Ask, Replace, Skip, KeepBoth, Rename}` plus
  "apply to all".
- `Progress { op_id, done, total, current }` events.

Done when: tests invert each op and check the round trip on a temp folder (except
permanent delete, which is not undoable and says so).

### 2.6 Fuzzy matcher

- Small path/name scorer: subsequence match, bonuses for word starts, basename, and
  path separators; cap candidate work per keystroke.
- `SearchRequest { query, roots, max_results, include_hidden, ignore }`.

Done when: `theme.rs` / `docs` style queries rank the same files Strata's demo ranks
first for a fixed fixture.

---

## Phase 3 — Filesystem layer

### 3.1 `Directories` implementation

- Implement craft-browse's `Directories` trait over the real filesystem
  (`SystemDirectories` may already do it — check before writing).
- Listing: `read_dir`, `symlink_metadata` per entry, batched into chunks of ~512 for
  streaming, first chunk delivered as soon as it is ready.
- Error mapping to one `FsError` (PermissionDenied, NotFound, NotADirectory, Busy,
  Other) with a display string and a "show in log" action.

Done when: a folder with an unreadable subfolder lists the readable rows and marks
the error, without failing the whole listing.

### 3.2 Folder cache with watch

- Use `craft_browse::places::{FolderCache, FileWatch}`. One cache per pane, entries
  refreshed when the watch reports a change, debounced (250 ms).
- Watch limits: if the OS watch limit is hit (Linux inotify), log once and fall back
  to a manual refresh key (`Ctrl+R`) and refresh-on-focus.

Done when: creating a file in another app shows it in the pane within ~300 ms; over
the watch limit the pane still works with manual refresh.

### 3.3 Job wiring

- `JobQueue` keys: `listing:<path>`, `thumb:<path>`, `search:<query>`, `op:<id>`.
  One job per key, newest wins. Each frame the UI drains results.
- Priority: visible column listings > thumbnails of visible rows > search > prefetch
  of adjacent columns.

Done when: rapidly pressing `l l l` never queues stale listings; only the last one
lands.

### 3.4 Platform module

- `fm-fs::platform`: trash, open-with-default, reveal-in-file-manager, drive/volume
  list, home/documents/downloads paths, executable bit (macOS/Linux only), hidden
  rules (`.` on Unix, hidden attribute on Windows), case sensitivity note in search.
- Trash: `trash` crate. Open: `open` crate. Reveal: Explorer `/select`, Finder
  `open -R`, Linux file manager D-Bus with fallback to opening the parent.

Done when: a cross-platform test binary moves a temp file to Trash on each OS and
restores it.

### 3.5 Path editing and validation

- Accept `~`, `$HOME`, relative paths from the current column, quoted paths, and
  drag-and-drop of a folder onto a column (drop target rules belong to `fm-ui`).
- `Ctrl+L` field content is pre-filled and fully selected, like a shell.

Done when: tests cover `~`, trailing spaces, inside-quotes spaces, and a nonexistent
path (error shown inline, no state change).

### 3.6 Clipboard

- `arboard` plus native file lists: Windows `CF_HDROP`, macOS `NSPasteboard` with
  `NSFilenamesPboardType`/`file-url`, Linux `text/uri-list` and `x-special/gnome-copied-files`.
- Cut vs copy flag; do not mutate files on paste of a cut until the paste succeeds.

Done when: copy in Finder/Explorer pastes into the app, and the reverse works, on all
three OSes.

---

## Phase 4 — Miller columns UI

This is the heart. Do it in the order below; each step is visible proof.

### 4.1 Column layout

- Centre body: one horizontal `ScrollArea` holding N columns, each a fixed width
  token (`files.column.width`, default 280, min 180, resizable by dragging the divider).
- Resize persists per view in settings (not in the model).
- Horizontal scroll position is layout state, stored per pane in the layout memory
  (`craft_ui::runtime` layout memory), not in `fm-core`.

Done when: five nested folders show five columns, and the focused one is fully
visible.

### 4.2 Row rendering and virtualization

- Use `craft_ui::contract` primitives (`PaintUi`, `Surface`, state layers, focus
  ring) and the widget list for rows; every row is one `Entry` with icon, name,
  optional size/date sub-line in comfortable density.
- Virtualize: draw visible rows plus one screen. Use the list step rule from the
  contract crate. Row height comes from the size tokens, so density changes are free.
- Icons: type icons from the theme icon pack; folder icons follow the accent colour.

Done when: a 100k-entry folder scrolls at frame rate, and a profile shows no per-frame
layout of off-screen rows.

### 4.3 Cursor, selection and focus

- Wire `fm-core` intents to clicks, modifiers, arrows and Tab. Focus ring on the
  active column; inactive columns show a selected row with a muted fill.
- `Tab` cycles: sidebar → columns → preview → status; `Escape` returns to columns.
- Space toggles the preview stage (4.8).

Done when: clicking a parent column changes focus without changing the stack; the
keyboard follows focus.

### 4.4 Open, enter, back

- `l`/`Enter` on a dir pushes a column; on a file returns `Intent::Open`.
- `h`/`Backspace` pops. Keep the cursor of the parent on the folder you left.
- Double-click behaves as `l`. Enter on a file opens with the system handler.

Done when: a keyboard-only session can walk 8 levels deep and return to the start in
8 presses.

### 4.5 Empty, loading, error states

- Loading column: three shimmer rows, not a spinner that shifts layout.
- Empty folder: one line of text and the two actions ("New folder", "Show hidden").
- Error column: message, path, retry button.

Done when: each state has a story in the story renderer.

### 4.6 Hover peek

- Hover a folder row for 400 ms → floating panel listing the first 20 children, with
  a "peek" header showing count.
- Draw it in the overlay layer so it can pass the column edge, flip side near the
  window edge, and close on pointer leave, `Escape` or scroll.
- It uses the same cached listing (3.2), so it is cheap; cancel the timer on any
  cursor move.

Done when: hovering never changes selection, focus, history or disk state.

### 4.7 Grid view

- Thumbnail grid for the focused column only: cells of `files.grid.cell` size,
  label under the cell, selection and cursor rules shared with Miller.
- Keyboard: same `hjkl` mapped to a grid cursor (left/right by cell, up/down by row).
- Thumbnails arrive later (Phase 7); until then the type icon fills the cell.

Done when: switching views keeps selection and path; no re-read happens on switch.

### 4.8 Preview pane

- Right-hand pane, width by token, toggle with `Space`, close with `Escape`.
- Shows name, kind, size, dates, dimensions (images), permissions (Unix only), and a
  text fallback of the first bytes for unknown types.
- Media/text content arrives in Phase 7; step 4.8 builds the panel and metadata.
- Preview of a folder: its count and total size, computed on the job queue.

Done when: preview updates on cursor move with no flicker for a 60-row sweep.

### 4.9 Columns (sortable list) view

- A table of the focused folder: name, size, modified, kind, with sort headers; reuse
  `craft-ui` table widgets or `craft-table` if its model fits.
- No Miller stack; parent navigation goes through breadcrumbs and history.
- Same selection model; clicking a folder row enters it.

Done when: sorting by each column matches the Miller order for the same folder.

### 4.10 Finder-style scroll behaviour

- When focus moves right, scroll the new column into view; when it moves left, keep
  the parent aligned. Animate only if reduced motion is off (tokens say so).

Done when: 10 rapid `l` presses land with the last column flush right.

**Gate 4:** Miller columns are usable with only a keyboard and only a mouse, in a
large folder, with grid and column views switched at will. Screen-test stories cover
the three states (loading, empty, error) and one 8-column tree.

---

## Phase 5 — Theming depth

The framework gives tokens and a store. Our work is Strata compatibility, the
catalog, and the app-level extras.

### 5.1 Theme mapping table

Strata has nine colours. craft-theme has seeds (`neutral`, `accent`, `status.*`) plus
pins on dotted tokens. Map like this, in one file `fm-theme/src/map.rs`:

| Strata key | craft-theme target |
| --- | --- |
| `background` | pin `surface.canvas` (window), pin `surface.panel` if a pane needs a lift |
| `surface` | pin `surface.panel` |
| `text` | pin `text.normal` |
| `dim_text` | pin `text.muted` |
| `muted` | pin `state.hover` |
| `highlight` | pin `state.selected` |
| `border` | pin `line.focus` is NOT right: use a border pin token (`line.*`) and keep focus separate |
| `accent` | seed `accent` |
| `danger` | seed `status.bad` |
| `syntax_*` | stored beside the theme as our own extension, read by the preview |

Rules: surfaces must be opaque (the format refuses translucent surfaces). Pins go in
the mode map that matches the theme's brightness, or both if the palette is neutral.
High contrast gets no pins from us; let craft-theme repair.

Done when: a test resolves a Strata TOML and asserts the mapped tokens round-trip
within one sRGB step.

### 5.2 Strata TOML importer

- Read `name`, the nine keys, optional `syntax_*`; validate hex `#rrggbb`/`#rrggbbaa`.
- Generate `craft-design-theme` v1 JSON: `id` from the name (lowercase, ASCII letters
  and digits, other runs to `-`, fallback `custom-theme`), `seeds.neutral` derived
  from `background`/`text` (OKLab midpoint if missing), six `status` seeds from
  `danger` plus derived info/warn/good.
- Write with `craft-theme`'s `format::write` so validation runs. Never overwrite:
  `id-2`, `id-3` as Strata does.
- Accept files from `~/.config/nimbus/themes/*.toml` at startup (one-shot import,
  watched for additions) and from a drag-and-drop onto the Appearance page.

Done when: all nine Strata documented sample themes import, appear in the catalog,
and pass `craft-theme check` with no errors.

### 5.3 Built-in palette catalog

- Script `xtask/src/themes.rs`: reads Tinted Theming scheme YAML/JSON (MIT, pinned
  revision) and writes `assets/themes/<slug>.json` in craft format, with ids
  `tinted.<slug>` and `craft.` never used.
- Mapping for Base16: `base00`→background, `base01`→surface, `base05`→text,
  `base0D`→accent, `base08`→danger, `base02`→muted/highlight, `base03`→border,
  `base04`→dim text, `base0E`→keyword, `base0B`→string, `base09`→constant,
  `base0A`→type, `base0C`→preprocessor.
- Text-contrast floors as Strata does: text ≥ 4.5:1 on background, ≥ 3:1 on surface;
  dim text lifted until the floor, staying dimmer than text.
- On first run, import the shipped themes into the suite library (bulk, one revision
  bump each; skip if already present). Record provenance in `THIRD_PARTY_LICENSES.md`.
- Catalog UI: searchable list, light/dark filter, favourites (our own settings key),
  preview chips resolved through `client.preview(id)`.

Done when: the catalog lists every generated theme, and picking one shows it live in
all open windows.

### 5.4 Live reload and external generators

- Rely on `SuiteWatch`: 500 ms stamps, 10 s byte compare, wake callback for repaint.
- Document the "generator writes one file" path in `docs/themes.md`, using a matugen
  template with our nine keys, so a wallpaper change recolours the app.
- Add `--theme <id>` and `CRAFT_SUITE_DIR=""` for tests and demos.

Done when: rewriting the active theme file from a script recolours the app in < 1 s.

### 5.5 Theme editor

- The appearance editor: start from the selected theme's resolved tokens, edit the
  nine keys plus syntax colours with `craft_color_ui` pickers, live preview,
  Cancel restores, Save writes a **copy** with the next free id.
- Esc, click-outside and window close all behave as Cancel, as in Strata.

Done when: an edit preview survives a size/glow change and is discarded by Esc.

### 5.6 App-level look extras

- Density writes the suite `size` (Compact/Comfortable); text size writes `text_size`.
- Transparency: apply surface alpha to window and raised chrome only, keeping text,
  icons and media opaque. No backdrop blur in v1 (not portable in egui).
- Radius and glow: pin tokens through `sizes.json` / app pins (`apps.nimbus`), not
  by patching the egui style directly.
- System appearance: map macOS/Windows/Linux dark-mode signals to the suite `mode`
  when `general.follow_system` is on. On Linux, read the freedesktop portal, then
  GSettings, then default light, as Strata does; never read widget themes.

Done when: toggling the OS dark mode flips the app when following is on, and does not
when off.

### 5.7 Contrast and accessibility check

- Run `craft-theme check` over shipped themes in CI; fail on errors, print warnings.
- Add a high-contrast pass screenshot story for the file list and the dialog.

Done when: CI rejects a theme with a bad surface or an unknown pin path.

**Gate 5:** three ways to get a theme (suite picker, Strata TOML import, live
rewrite), all live, with readable contrast, and no restart anywhere.

---

## Phase 6 — Keyboard, commands and Vim

### 6.1 Command catalog

- `fm-keymap/src/catalog.rs`: `CommandDef` per action, with path for the menu
  (`File > New Folder`), scope, default chord, and a kind (tool vs action).
- Scopes: `app`, `Files`, `Location`, `Rename`, `Search`, `Preview`. Panel scopes use
  `Scopes::new().with_panel("Files")`; text contexts gate plain keys via
  `Active::typing`.
- Command names are stable strings (`file.new_folder`, `nav.enter`) because user
  overrides and imported sets store them.

Done when: the shortcuts dialog lists every command, grouped, with conflicts shown.

### 6.2 Keymap and dispatch

- `Keymap::new(catalog, scopes, Platform::current())` with overrides from settings.
- One `ui::router` per pass: focus gate and key owners. The file list owns `Files`
  only when it has focus; a text field reports `typing`.
- Translate `Lookup::{Run, Cycle, None}` into app `Action`s; run them after the UI
  pass, so a command never mutates state mid-layout.
- `Chord::display(Platform)` for menus and tooltips; layout-aware matching via
  `craft_keymap::layout` so `j`/`k` work on Cyrillic/Greek layouts.

Done when: binding a command to a chord in the dialog works immediately, and typing
`j` in the search field types `j` rather than moving the cursor.

### 6.3 Shortcut sets

- `Profiles` with built-ins: `Default`, `Vim`, `Strata`.
- `reconcile` on startup, so a new built-in appears without losing user copies.
- Export/import as JSON (`{"format":"craft-keymap",...}`); duplicates named
  `Vim 2`.
- Settings key `keys.shortcut_sets`.

Done when: switching sets changes the live bindings, and a restart keeps the choice.

### 6.4 Default set

| Key | Action |
| --- | --- |
| arrows, `Enter`, `Backspace` | cursor, open, parent |
| `Ctrl+C/X/V`, `Ctrl+Z` | copy, cut, paste, undo |
| `F2`, `Delete`/`Shift+Delete` | rename, trash/permanent delete |
| `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab` | new tab, close tab, next tab |
| `Ctrl+K`, `Ctrl+L`, `Ctrl+H` | search, location, hidden files |
| `Space`, `F1` | preview, shortcuts |
| `Ctrl+1/2/3` | Miller, grid, columns view |
| `Ctrl+R`, `F5` | refresh |

### 6.5 Vim set

- Same commands, Vim chords: `hjkl`, `gg`/`G`, `Ctrl+U/D`, `Space`, `o`/`O`, `q`,
  `y`/`d`/`p`/`P`, `/`, `n`/`N`, `J`/`K`, `v`/`V`, `.`, `Ctrl+L`, `Ctrl+H`.
- Plain-letter commands must not fire while typing (6.2 covers this) and must not
  steal OS chords (`craft_keymap::reserved`).
- `S` for sort menu, `Z` for view menu, `zi` later if sequences land.

### 6.6 Pending-sequence layer

`craft-keymap` matches single chords, double presses (`d d` with `A A`) and holds
(`Hold H`), but not arbitrary sequences. Build one small state machine:

- `Vim::Pending` holds an operator (`d`, `y`, `c`) and waits for a motion or a repeat.
- Motion keys arrive as pressed keys from the keymap router *before* command dispatch;
  the pending layer consumes them when non-empty.
- Supported: `dd`, `yy`, `gg`, `g`+`g`, counts (`3j`, `2d`), `d w` (next row) and `d }`
  (to end) as simple motions.
- Timeout 1 s, shown in the status bar ("pending: d"), cleared by `Escape`.
- Keep this the only place that buffers keys, so tests cover one behaviour.

Done when: `3j`, `dd`, `gg` and a timeout all behave in tests with `ManualJobs` and a
fake input sequence.

### 6.7 Menus and context menus

- `craft-menu`: macOS menu bar layout (App, File, Edit, View, Go, Window, Help),
  Windows/Linux in-window menu bar, context menu on rows from the command catalog
  with only the enabled commands.
- Shortcut text comes from the keymap and updates when the set changes.

Done when: every menu item runs the same action as its chord, and disabled states
match (no Paste with an empty clipboard).

### 6.8 Command palette and fuzzy find dialog

- `Ctrl+K`: overlay with an input, results from the recursive fuzzy job, preview of
  the highlighted path, `Enter` locates the item (reveals it in the pane), `Ctrl+Enter`
  opens it.
- Same overlay hosts the command palette (`Ctrl+Shift+P`) with the command list.

Done when: searching a 100k-file tree returns the first 50 results in under 150 ms
after typing stops, and `Enter` lands the cursor on the file.

**Gate 6:** a full browse/copy/rename session is possible with Vim keys only. Every
action is reachable from a menu and from the palette. No plain key steals typing.

---

## Phase 7 — Previews and thumbnails

### 7.1 Thumbnail pipeline

- Implement `craft_browse::thumbs::ThumbDecoder` for images (with EXIF orientation)
  and `ThumbStore` for an on-disk cache.
- `FileThumbSource` → `craft_ui::canvas::textures::Thumbnails` (LRU, worker threads,
  visible-first queue). Texture budget from settings; evict large thumbnails first.
- Sizes: grid needs one small size per cell; preview needs a large size. Cache both.

Done when: a 2,000-image folder fills visible cells within 2 s and scrolling does not
stall; memory stays under a set ceiling.

### 7.2 Text and code preview

- Read at most 1 MiB in-process (Strata's cap); detect binary, cap line length at
  16 KiB between fallback rows.
- Highlight with `syntect` using the theme's syntax colours; virtualize lines.
- No syntax for unknown extensions: plain text.

Done when: a 1 MiB Rust file scrolls smoothly, and a binary shows "binary file".

### 7.3 Isolated native parsers

- One helper binary `nimbus-preview` with subcommands (`pdf`, `raw`, `video-frame`).
- Transport: length-prefixed JSON over stdin/stdout, one request per process for most
  previews and one process per PDF document, hard timeout (3 s, 8 s per PDF page) and memory
  cap.
- Sandbox per OS: Linux `bwrap` if present (no net, ro input, tmpfs `/tmp`, seccomp
  optional); macOS `sandbox_init` profile (no net, read-only paths); Windows job
  object with memory/CPU limits, no inherited handles, and `AppContainer` if
  practical.
- If the sandbox cannot start: return `Unavailable`, and show a "preview not isolated"
  notice. Never parse untrusted input unsandboxed.

Done when: a malformed PDF in a security fixture returns a clean error and the app
stays up, on all three OSes.

### 7.4 Audio and video

- v1: audio metadata and a play/pause via `symphonia`/`rodio` in the helper, no
  waveform.
- Video: first frame via the helper; playback is out of scope, with a "Open in
  player" action.

### 7.5 Preview actions

- "Open", "Open with", "Reveal", "Copy path", "Print" (where the platform dialog
  exists), "Edit in external editor".

### 7.6 Cache housekeeping

- Cache folder under `paths::cache_dir`; size cap and "Clear thumbnail cache" in
  Advanced settings; LRU on startup.

**Gate 7:** images, text and one native format (PDF) preview on all three OSes, each
through the sandboxed path or a clear failure.

---

## Phase 8 — Tabs, panes, pins, history, file work

### 8.1 Tabs

- `Tab { title, pane_state, view, preview_on }`; tabs per window; `Ctrl+T`,
  `Ctrl+W`, `Ctrl+Tab`, middle-click close, drag to reorder.
- Tab title = focused folder name; tooltip = full path.
- Restore tabs on launch only if `general.restore_session` (off by default).

### 8.2 Split panes

- Two panes side by side, each with its own Miller stack and history; drag the divider
  to resize; a drop between panes moves (same volume) or copies.
- Strata calls them "multiple Miller-column panes" (not independent splits); match
  that: two panes, not N.

### 8.3 Sidebar, pins and volumes

- `craft_browse::places::PlacesTree` for Home, Documents, Downloads, Pictures, Trash,
  volumes; `PlacesSettings` for hidden/kept lists; our own pinned paths from
  `Prefs.places.pins`.
- Drag a folder onto the sidebar to pin; context menu to unpin/rename.
- Volumes: list mount points (Linux `/proc/mounts`-style via `sysinfo` or platform
  APIs, macOS `NSURLVolume`, Windows `GetLogicalDrives` + drive types); eject where
  available.

### 8.4 History and breadcrumbs

- Breadcrumb bar for the focused column, click any parent; `Alt+Left/Right` history;
  `Ctrl+L` for a raw path.
- History survives tab switch, not restart (v1).

### 8.5 File operations UI

- Ops from commands and drag and drop; a progress row per op in the status bar with
  cancel and speed; one undo entry per completed op.
- Conflict dialog: replace/skip/keep both, "apply to all", and a preview of the two
  names.
- Delete: trash by default; `Shift+Delete` permanent, with a typed confirmation for
  folders over a size threshold.
- Rename inline in the row, prefilled with the name without extension selected
  (Strata-like), `Enter` commits, `Escape` cancels, invalid characters flagged per OS.

### 8.6 New file, new folder, templates

- `n`/`Ctrl+Shift+N` new folder, `N`/`Ctrl+Shift+T`-style new file with an extension
  prompt, and templates from `~/.config/nimbus/templates/` (copy on create).

### 8.7 Drag and drop

- Internal drag (rows → column, rows → sidebar, rows → other pane): draw a ghost,
  use `overlay.ghost` tokens.
- External drop: files from Finder/Explorer/Nautilus, and folders onto a column.
- Drag out: publish real files with `arboard`/platform drag protocols (Windows
  `IDropSource`, macOS `NSDraggingSource`). If out-drag is too costly, ship it in
  Phase 10 and say so.

### 8.8 Trash view and restore

- Trash place lists items with original paths; "Restore" uses `trash`'s restore or a
  per-OS fallback; "Empty trash" with confirmation.

**Gate 8:** the Phase-5-of-definition-of-done list works on one OS, then on all three.
Run the manual checklist on each before starting Phase 9.

---

## Phase 9 — Polish, packaging, release

### 9.1 i18n

- English first, through `craft-i18n` and the host. Extract every visible string.
- Add one second language (German or French) as proof that no string is hardcoded.
- Layout-aware shortcuts already handled in 6.2; add a note for RTL (framework
  mirrors automatically, chords never mirror).

### 9.2 Performance pass

- Profiles: 100k-entry folder, 2,000 JPEG folder, 8-deep tree, 1 GiB copy.
- Targets: idle CPU 0 %, no per-frame allocations in the list path, first paint of a
  cached folder under 50 ms, thumbnails non-blocking.
- Record numbers in `docs/performance.md` with the fixture list, so claims are
  reproducible.

### 9.3 Updates

- `craft-update` with opt-in check, channel (stable/preview/nightly), verified download
  and an explicit install step. No silent update.

### 9.4 Packaging

- Linux: AppImage or tarball for x86_64 and aarch64; desktop file and icons.
- macOS: universal `.app` bundle, signed and notarised (or clearly unsigned in v1),
  `LSUIElement` false, no sandbox entitlements yet.
- Windows: `.exe` plus a portable zip; MSI/MSIX later.

### 9.5 Documentation

- `README.md`: what it is, screenshots, install, theme authoring, shortcuts.
- `docs/themes.md`: nine-key format, mapping table, generator example.
- `docs/shortcuts.md`: both sets, generated from the catalog.
- `docs/manual-checks.md`: per-OS checklist used by every release.

### 9.6 Release checklist

- All gates met; CI green on three OSes; themes pass `craft-theme check`; no
  `unsafe` outside the sanctioned modules; licences complete; manual checks signed
  off per OS.

---

## Test strategy

| Layer | Tool | What it covers |
| --- | --- | --- |
| `fm-core` | plain `#[test]` | state machine, sorting, selection, undo inversion, fuzzy ranks |
| `fm-fs` | `tempfile` + real FS | listing errors, watch, trash, clipboard round trip |
| `fm-theme` | fixture files | Strata TOML import, mapping, contrast floors, id collisions |
| `fm-keymap` | `ManualJobs` + fake keys | dispatch, typing gate, pending sequences, set switching |
| `fm-ui` | `craft_ui::testing` stories + snapshots | column states, grid, preview, dialogs, menus |
| app | manual checklist per OS | window restore, drag out, native previews, menus |

Rules: no test writes outside a temp folder; no network in tests; snapshots are
reviewed like code. Screen tests use the `screen-testing` feature and do not replace
the per-OS manual list.

## Risks, with the step that answers each

| Risk | Answer |
| --- | --- |
| craft-libs is v0.1.0 with its own egui fork | Gate 0: pin and prove the build before any feature work |
| `craft-browse`'s in-app browser is still "planned" | Phase 4 builds it; places, cache and thumbs are reused |
| No multi-key sequences in `craft-keymap` | Step 6.6 pending layer, the only key buffer |
| Theme files are JSON, not Strata's TOML | Step 5.1/5.2 importer; JSON in the suite library |
| 95 palettes ship from upstream | Step 5.3 generator, pinned revision, MIT attribution |
| Sandboxing differs per OS | Step 7.3, fail closed, one helper binary |
| Trash/clipboard/watch quirks | Phase 3.4 and 3.6 early, Phase 8.8 later |
| Two egui versions creep in | Ground rule 1 and CI check for a second `egui` in `cargo tree` |

## Appendix A — settings shape

```toml
schema_version = 1

[general]
language = "en"
restore_session = false
follow_system = true

[appearance]
density = "comfortable"
text_size = "default"
surface_alpha = 1.0
radius = 4
glow = false

[files]
default_view = "miller"
show_hidden = false
column_width = 280
thumbnail_size = 96
confirm_permanent_delete = true

[places]
pins = ["~/Work", "~/Pictures/2026"]

[keys]
active_set = "Vim"

[window]
w = 1280
h = 820
x = 0
y = 0
```

## Appendix B — workspace tree

```text
apps/nimbus/          main.rs, app.rs, shell.rs, settings.rs, notices.rs
crates/fm-core/       entry.rs, pane.rs, sort.rs, select.rs, ops.rs, fuzzy.rs
crates/fm-fs/         listing.rs, watch.rs, platform/{unix,windows,macos}.rs, clipboard.rs
crates/fm-theme/      map.rs, strata_import.rs, catalog.rs, contrast.rs
crates/fm-keymap/     catalog.rs, default_set.rs, vim_set.rs, pending.rs, router.rs
crates/fm-ui/         miller.rs, grid.rs, columns_view.rs, sidebar.rs, preview.rs,
                      breadcrumb.rs, dialogs.rs, status.rs
crates/nimbus-preview/  main.rs, pdf.rs, raw.rs, sandbox/*.rs
xtask/                themes.rs, shortcuts.rs
assets/themes/        tinted.*.json (generated)
docs/                 themes.md, shortcuts.md, performance.md, manual-checks.md
```

## Appendix C — step order at a glance

```text
0.1 .. 0.4   workspace, pin, CI, identity        (gate 0)
1.1 .. 1.6   settings, host, shell, theme, pages (gate 1)
2.1 .. 2.6   model: state, sort, selection, undo, fuzzy
3.1 .. 3.6   filesystem, watch, jobs, platform, clipboard
4.1 .. 4.10  Miller columns, grid, preview, columns view (gate 4)
5.1 .. 5.7   mapping, importer, catalog, reload, editor (gate 5)
6.1 .. 6.8   catalog, dispatch, sets, vim, sequences, menus, palette (gate 6)
7.1 .. 7.6   thumbnails, text, sandboxed native previews (gate 7)
8.1 .. 8.8   tabs, panes, places, history, ops, drag, trash (gate 8)
9.1 .. 9.6   i18n, performance, updates, packaging, docs, release
```
