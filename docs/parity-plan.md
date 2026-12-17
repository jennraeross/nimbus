# Parity work plan

This file records the gaps that keep Nimbus below a full file manager. Work goes in
priority order. Each item lists the gap and what done means.

1. **Off-thread file operations.** (done)
   - Copy, move, delete, trash and search run through worker jobs, not the UI thread.
   - Progress, cancel, conflict choices, merge, retry and "apply to all" exist.
   - Undo covers Trash and delete where the OS allows it.
   - Copy preserves symlinks and links are not dereferenced.
   - Permanent delete has a shortcut and a clear warning.
2. **Trash view.** (done)
   - A Trash place lists items with original paths.
   - Restore and Empty Trash work.
3. **Archives, volumes and network locations.** (done)
   - Browse and extract zip archives.
   - Sidebar lists volumes and drives, with eject where supported.
   - Network locations appear as places, with a Connect dialog for SMB/SFTP-style targets.
4. **Content search and batch rename.** (done)
   - Search can match file text, with size and depth limits.
   - Batch rename has a preview and applies in one step.
5. **Drag out and internal drag-and-drop.** (done on macOS and Windows)
   - Rows drag to other rows, columns, sidebar and other panes. Done.
   - Dragging past the window starts a native drag out to Finder and Explorer through the
     `drag` crate. Done on macOS and Windows. Linux keeps internal drag-and-drop only,
     because the crate needs a GTK window and winit does not expose one.
6. **Properties, permissions and window model.** (done)
   - A properties dialog shows type, size, dates, permissions and path, and changes
     permissions where the OS supports it.
   - Tabs reorder by drag, close on middle click and have a context menu.
   - A second window opens as a separate process at the current folder.
7. **Smaller gaps.** (done)
   - Sort by extension and folder size.
   - Recent folders list and persisted sidebar and preview widths.
   - Hover peek follows its setting.
   - Focus refresh acts as a watch fallback.
8. **Preview, platform and packaging gaps.** (partial)
   - PDF previews render up to 100 pages; printing works on Windows through PowerShell and
     on macOS and Linux through `lp`.
   - RAW files without an embedded JPEG are decoded with rawler, bilinearly demosaiced and
     oriented.
   - Legacy binary `.doc`, `.xls` and `.ppt` files show extracted text.
   - Audio plays inside the app with Play/Pause, Stop and position; video still opens in the
     system player.
   - Settings → Updates checks a JSON release feed with `curl`; download and install stay
     manual.
   - macOS packaging builds `Nimbus.app` with the helper, icon and Info.plist, signs it
     ad-hoc and makes a DMG; CI also packages macOS.
   - CI runs on Linux, macOS and Windows.
   - Not built: Windows preview sandbox, in-app video playback, translations, Linux drag-out,
     store packaging for the three stores (the macOS app bundle and DMG are not an App Store
     package), and packaging for Linux and Windows.

## Status

| # | Item | State |
| --- | --- | --- |
| 1 | Off-thread file operations | done |
| 2 | Trash view | done |
| 3 | Archives, volumes, network | done |
| 4 | Content search, batch rename | done |
| 5 | Drag out, internal drag | done (macOS and Windows) |
| 6 | Properties, permissions, window model | done |
| 7 | Smaller gaps | done |
| 8 | Preview, platform, packaging | partial |
