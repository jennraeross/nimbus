# Shortcuts

Three sets ship. Pick one in `F1` or Settings → Keys. `Default` and `Strata` bind arrows; `Vim` binds
`hjkl` and turns on sequences.

## Default

| Command | Keys |
| --- | --- |
| Up / down | `↑` `↓` |
| Page | `PageUp` `PageDown` |
| Open / enter | `Enter` |
| Go up | `Backspace` |
| History | `Alt+Left` `Alt+Right` |
| Home folder | `Ctrl+Shift+H` |
| First / last | `Home` `End` |
| Show hidden | `Ctrl+H` |
| Quick Look | `Space` |
| Preview pane | `Ctrl+Shift+E` |
| Sidebar | `Ctrl+B` |
| Filter this folder | `Ctrl+F` |
| Views | `Ctrl+1` `Ctrl+2` `Ctrl+3` |
| Cycle sort | `Ctrl+S` |
| New / close tab | `Ctrl+T` `Ctrl+W` |
| Next / previous tab | `Ctrl+Tab` `Ctrl+Shift+Tab` |
| Copy / cut / paste | `Ctrl+C` `Ctrl+X` `Ctrl+V` |
| Rename | `F2` |
| Delete to Trash | `Delete` |
| Undo | `Ctrl+Z` |
| New folder / file | `Ctrl+Shift+N` `Ctrl+N` |
| Open with default app | `Alt+Enter` |
| Reveal in file manager | `Ctrl+Enter` |
| Find files | `Ctrl+K` |
| Go to path | `Ctrl+L` |
| Command palette | `Ctrl+Shift+P` |
| Pin folder | `Ctrl+D` |
| Select all / one | `Ctrl+A` `Escape` |
| Refresh | `Ctrl+R` |
| Next theme / flip mode | `F6` `Ctrl+Shift+L` |
| Second pane | `F3` |
| Shortcuts / settings | `F1` `Ctrl+,` |

## Vim

Pick the `Vim` set in `F1`, the command palette or Settings → Keys. Vim sequences turn on with it.

| Command | Keys |
| --- | --- |
| Down / up | `j` `k` |
| Open / enter | `l` |
| Go up | `h` |
| First / last | `gg` / `G` |
| Half page | `Ctrl+U` `Ctrl+D` (a count works: `3j`, `5k`) |
| Hide files | `gh` |
| Quick Look | `Space` |
| Copy / cut / paste | `yy` / `dd` / `p` |
| Rename / Trash | `r` / `D` |
| Undo | `u` |
| New folder / file | `n` `N` |
| Find files | `/` |
| Command palette | `:` |
| New / close tab | `t` / `q` |
| Next / previous tab | `gt` / `gT` |
| Views | `Ctrl+1` `Ctrl+2` `Ctrl+3` |
| Cycle sort | `s` |
| Pin folder | `Ctrl+Shift+D` |
| History | `Ctrl+O` `Ctrl+I` |
| Select all / none | `V` / `Escape` |
| Refresh | `Ctrl+R` |

Sequences: `gg`, `G`, `gh`, `gt`, `gT`, `yy`, `dd`, and a count before `j`/`k` (`3j`). A pending key
waits for the next key; press `Escape` to cancel. Letters keep their case: `g` starts a sequence,
`G` goes to the last row.

Keys not listed here keep their Default bindings inside the Vim set, for example `F1`, `F2`,
`Ctrl+Enter` and `Alt+Enter`.

## Strata

The bindings the Strata site documents: arrows, `Space`, `Ctrl+K`, `Ctrl+L`, `F1`, `F2`, `Delete`,
`Ctrl+C/X/V/Z`, `Ctrl+Shift+N`, `Ctrl+H`.

## Notes

- In Columns (Miller) view, selecting a folder shows its contents in the next column. Selecting a
  file shows it in the preview column. Hover never changes the selection.
- `Space` opens the Quick Look overlay for the cursor row in every view. Arrow keys and vim
  movement keep it open and preview the new row. `Space`, `Escape` or a click outside closes it.
  The side preview pane (`Ctrl+Shift+E` or View → Preview Pane) still opens beside Icons and List
  views. In Quick Look, pinch to zoom an image or PDF/Office page, drag to pan it, and
  double-click to return to fit.
- Chords match the primary modifier: `Ctrl` in a set means `⌘` on macOS.
- While a text field has the keyboard, plain keys type and do not run commands.
- Sets are stored by command id in `config.toml`. Editing a set in the app clears its overrides.
