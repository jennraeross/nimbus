# Manual checks

Automated tests cover the model, the theme import and the command dispatch. These are the things
only a person on a real desktop can confirm. Run the list before a release. Copy it per OS.

## Window and layout

- [ ] Window opens at a usable size, remembers nothing stale, and closes cleanly.
- [ ] On macOS the tab strip sits in the titlebar area with Drawn selected: traffic lights are
      centered, dragging empty bar space moves the window, and Settings and Help are in the menu.
- [ ] In Settings → Appearance, System shows the native titlebar; on Windows and Linux, Drawn
      shows the drawn buttons and drag-to-resize edges. On Linux the GNOME buttons match the
      system side and include the configured buttons.
- [ ] In a tiling WM: the tile opens at the layout's size, never fights the WM for geometry, and the
      window id `nimbus` matches a compositor rule.
- [ ] At 700 px wide the sidebar hides; at 820 px the preview hides; widening brings both back.
- [ ] At the 380×260 minimum the window is still usable and no panel overlaps.
- [ ] Sidebar, columns, preview and status bar never overlap as the window resizes narrow.
- [ ] The focused column is always fully visible after `l`, `h`, tab switch and pane switch.
- [ ] Second pane (`F3`) resizes by its divider and each pane keeps its own path.

## Miller columns

- [ ] Walking eight folders deep leaves a readable stack; `h` returns through it.
- [ ] Selection and scroll of a parent column survive a round trip into a child.
- [ ] A 10,000-file folder opens without freezing the window: columns show "Loading…", then rows.
- [ ] Pressing `l` three times quickly opens the last folder only; old listings do not replace it.
- [ ] Empty folder, permission-denied folder and a folder that disappears show a message, not a panic.
- [ ] Selecting a folder shows its contents in the next Miller column instead of a preview card.
- [ ] Selecting a file shows its preview in the rightmost column. Hover does not change the
      selection or the preview.
- [ ] Clicking a row in a parent column drops the columns to its right.
- [ ] In a long folder, `j`/`k`, `PageDown`, `End` and the arrow keys always scroll the cursor
      row into view, in Miller columns, Icons and List.
- [ ] Switching views scrolls the cursor row into view.

## Views and sorting

- [ ] Switching views keeps the path, cursor and selection.
- [ ] Grid shows thumbnails for images, icons for the rest, and stays aligned while scrolling.
- [ ] List headers sort, and a second click reverses.

## Themes

- [ ] Each built-in applies with readable text on rows, menus and the status bar.
- [ ] Light and dark both look right; text stays readable on the selection.
- [ ] Dropping a Strata `.toml` in the theme folder adds it after a second, with no restart.
- [ ] Editing an active theme file recolours the window live.
- [ ] Import via Settings works for a `.toml` and a `.json`.
- [ ] Export writes a file that imports back.

## Keys

- [ ] `j`/`k` in the Vim set move the cursor; `j` typed into Find types `j`.
- [ ] `gg`, `dd`, `3j` behave, and `Escape` cancels a pending key.
- [ ] Every menu item sets a status line and does what its label says.
- [ ] Switching sets takes effect at once and survives a restart.

## File work

- [ ] Copy and paste into the same folder creates `name-2`.
- [ ] Copy in Nimbus, then paste in Finder/Explorer/a Linux file manager, copies the same files.
- [ ] Copy files in Finder/Explorer/a Linux file manager, then paste in Nimbus, copies them here.
- [ ] Cut then paste moves; undo moves it back.
- [ ] Rename rejects `/`, an empty name and an existing name, with a message.
- [ ] Delete goes to Trash, and the Trash shows the file.
- [ ] Dropping files from Finder/Explorer into the window copies them here.
- [ ] A read-only folder fails the operation with a clear message.
- [ ] A large copy shows progress in the status bar and Cancel stops it; Retry retries failed items.
- [ ] Paste over a folder offers merge (Keep both/Replace) and does not delete destination files.
- [ ] `Shift+Delete` asks before permanent delete and warns it cannot be undone.
- [ ] Trash view lists deleted items with original paths; Restore puts them back; Empty Trash clears them.
- [ ] Batch rename previews names and applies them in one undo step.
- [ ] Properties shows type, size, dates, permissions and path; changing read-only or mode updates the file.
- [ ] A zip file opens in the extract dialog and extracts into the chosen folder.
- [ ] Sidebar Volumes lists mounted drives; eject works where supported; Network shows a Connect dialog.
- [ ] Sorting by Extension and Folder size gives a stable order; Recent lists visited folders.
- [ ] Sidebar and preview widths survive a restart; hover peek can be turned on and off in Settings.
- [ ] Tabs reorder by drag, close on middle click and show a context menu; New Window opens at the folder.
- [ ] Internal drag moves rows to a folder or sidebar place; Alt-drag copies; drop highlight shows the target.
- [ ] Dragging a row past the window starts a native drag; Finder or Explorer receives the files on macOS and Windows. Linux keeps internal drag only.
- [ ] When the OS watch cannot start, focusing the window refreshes the folder.
- [ ] Creating several files quickly in another app refreshes once, within a second, with no refresh.
- [ ] `Ctrl+L` accepts `~/...`, a path in quotes with spaces, and a relative path; a missing path
      shows an inline error and leaves the dialog open.
- [ ] Right-click opens a context menu, and its actions run on the clicked row.
- [ ] Paste over an existing name offers Keep both, Replace and Skip.
- [ ] With Restore tabs on, two tabs come back after a restart.
- [ ] In the Vim set: `j`/`k` move, `gg` and `G` go to the ends, `3j` moves three rows, `gt` and
  `gT` change tabs, `gh` toggles dotfiles, `yy` copies, `dd` cuts and `p` pastes.
- [ ] Switching to Vim in Settings or `F1` turns on "Vim sequences" by itself.

## Previews

- [ ] A large JPEG previews without freezing the UI, with EXIF rotation shown upright in the
      grid, the Miller preview column and the side pane.
- [ ] The Miller preview column shows an image, text, a folder listing and a binary message at
      the column width without pushing the layout.
- [ ] A Rust/JSON/TOML file previews in monospace with coloured keywords, strings, numbers and
      comments, and the colours stay readable in light and dark themes.
- [ ] Long code and plain-text lines wrap at the pane width with no horizontal scroll, and
      stay aligned when the pane is resized or the text scrolls.
- [ ] Large photos preview quickly; the grid thumbnail shows while the sharp preview loads,
      and moving between Quick Look, the side pane and the Miller column does not re-decode
      the same image.
- [ ] In Quick Look, pinch on the trackpad zooms an image around the pointer, two-finger scroll
      or drag pans it within the frame, the footer shows the zoom percent, and a double-click
      returns to fit. Moving to another file resets the zoom and pan.
- [ ] A file over 1 MiB shows "Showing the first 1 MiB"; a line over 16 KiB is cut with an
      ellipsis; long files scroll smoothly by line.
- [ ] Folder previews show "Loading folder…" briefly and do not freeze on a big folder.
- [ ] `Space` opens a large centered Quick Look overlay for the cursor row in Miller, Icons and
      List views; `Space`, `Escape` or a click outside closes it.
- [ ] While Quick Look is open, arrows (and `j`/`k` in Vim) move the cursor behind it and the
      preview follows the new row with no flicker.
- [ ] Quick Look stays inside a narrow tile and does not cover the status bar with unreadable
      content at the 380×260 minimum.
- [ ] `Ctrl+Shift+E` or View → Preview Pane opens the side preview pane in Icons and List views,
      and the preview follows the cursor with no flicker.
- [ ] `Ctrl+Enter` or the context menu reveals the cursor row in Finder/Explorer.
- [ ] A multi-page PDF shows page 1 quickly, then later pages fill in for a vertical scroll,
      each fitted to the width with a "Page N of M" caption; a file over 100 pages shows the
      first 100 with a "Showing 100 of M pages" line; a plain-text-only or unrenderable PDF falls
      back to text; a malformed PDF shows a clean error and the app stays up.
- [ ] A `.md` or `.markdown` file shows rendered headings, paragraphs, lists, quotes, code
      blocks, tables and inline bold/italic/code/links in Quick Look and the side pane, with
      paragraphs, list items, code blocks and table cells wrapped to a readable width and
      scrollable. Fenced code blocks show syntax colours, and an unknown language stays plain.
- [ ] A source file previews with syntax colours; a Tokyo Night TOML theme changes the
      keyword, string, constant, type and preprocessor colours.
- [ ] TypeScript, TOML, Kotlin, Swift, Zig and Dockerfile previews show syntax colours, and
      `Dockerfile`, `Makefile`, `.gitignore`, `Cargo.lock` and `go.mod` open as highlighted text.
- [ ] Markdown fenced code blocks with `ts`, `tsx`, `toml`, `shell` or `docker` info strings
      show colours; an unknown language stays plain.
- [ ] An SVG renders (with text where system fonts exist); a broken SVG shows a clean error.
- [ ] A HEIC, AVIF or JPEG XL photo shows a scaled preview; a huge or malformed file fails
      cleanly without freezing the app.
- [ ] A camera RAW file shows its embedded JPEG; a RAW file without an embedded JPEG shows a
      demosaiced image in the right orientation.
- [ ] With `ffmpeg` in PATH a video shows a frame with resolution and duration in the caption
      and a "Play in player" button. An MP3 with cover art shows the art, tags and duration plus
      Play/Pause, Stop and position that play inside the app; a FLAC or M4A shows its tags and
      duration (ffprobe fills in M4A/OGG tags when in PATH).
- [ ] On macOS a `.docx`, `.xlsx`, `.pptx`, `.odt`, `.ods`, `.odp` or `.rtf` opens in Quick Look as
      a rendered first-page image that can zoom and pan; elsewhere, or when rendering fails, it opens as
      readable text with headings, sheet/slide titles, tables and paragraphs; a legacy `.doc`,
      `.xls` or `.ppt` shows extracted text without a crash.
- [ ] An extensionless config file, such as `~/.ssh/config`, renders as text; an extensionless
      binary file says it has no preview.
- [ ] A malformed or password-protected Office file fails cleanly and the app stays up.
- [ ] On macOS and Linux the helper runs sandboxed (no network). On Linux without `bwrap`, or on
      Windows, the preview shows "Preview not isolated" and the app stays up.
- [ ] Settings → Updates with `NIMBUS_UPDATE_URL` set to a local JSON file reports either up
      to date or a newer version; an unreachable feed shows a clean message.
- [ ] A helper request that hangs stops after about 3 seconds with a timeout message (PDF
      after 8 seconds).
- [ ] With Settings → Advanced open, the thumbnail cache size is shown; after browsing a folder
      of images the count grows; Clear thumbnail cache empties it and thumbnails rebuild.
- [ ] Restart with an over-cap cache folder: the oldest files are removed and the folder fits the
      cap.
- [ ] Open, Open with, Reveal, Copy path, Edit in external editor and Print (when `lp` exists)
      work from the File menu, the context menu and the side preview buttons.

## Per OS

| OS | Extra checks |
| --- | --- |
| macOS | Menu bar shortcuts show `⌘`; Retina text is sharp; drag from Finder works; drag rows out to Finder works; `packaging/macos/package.sh` makes a `Nimbus.app` that launches and finds its preview helper, and the DMG mounts. |
| Linux (Wayland + X11) | Window decorations, HiDPI scale, and `Ctrl` chords work on a non-Latin layout. |
| Windows | `%APPDATA%` theme folder, `Delete` goes to the Recycle Bin, drag from Explorer works. |
