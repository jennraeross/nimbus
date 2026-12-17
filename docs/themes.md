# Themes

Nimbus draws every colour from craft-theme tokens. A theme is a few seeds plus optional pins;
craft-theme derives the rest with a contrast pass. `fm-ui/src/palette.rs` maps the tokens the file
manager needs.

## Where theme files live

| OS | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/nimbus/themes/` |
| Linux | `~/.config/nimbus/themes/` |
| Windows | `%APPDATA%\nimbus\themes\` |

Files in `themes/` and in `themes/library/` are read. The folder is watched: a change re-scans and
repaints in about a second, so a wallpaper generator can rewrite one file and the window follows.

- `<name>.toml` — Strata's nine-colour format. Imported once to `library/<id>.json`.
- `<name>.json` — craft `craft-design-theme` version 1. Read directly.

An import never overwrites a file: a second `Ocean Blue` becomes `strata.ocean-blue-2`.

## Strata TOML format

```toml
name = "Ocean Blue"
background = "#0c1a2b"
surface = "#122438"
text = "#c9deed"
accent = "#4fd6ff"
danger = "#ff6b7a"
muted = "#1e3a52"
highlight = "#244d68"
border = "#315b75"
dim_text = "#6f8da3"
```

Optional `syntax_keyword`, `syntax_string`, `syntax_constant`, `syntax_type`,
`syntax_preprocessor` colour the preview highlighter. Missing keys, and craft JSON themes, use
the built-in syntax colours.

## Mapping to craft-theme

| Strata key | craft-theme token(s) |
| --- | --- |
| `background` | `surface.background`, `surface.canvas`, `surface.sunken` |
| `surface` | `surface.panel`, `surface.chrome` |
| `muted` | `surface.raised` |
| `highlight` | `surface.control`, `state.hover`, `state.pressed`, `state.selected` |
| `text` | `text.normal`, `text.on_selected` |
| `dim_text` | `text.muted`, `text.faint`, and the `neutral` seed |
| `border` | `line.border`, `line.divider` |
| `accent` | the `accent` seed, `accent.solid`, `accent.text`, `line.focus` |
| `danger` | `status.bad` seed, `status.bad.solid` |

The pins are written to both the `light` and `dark` maps, because a Strata theme has one palette,
not two. Status seeds `good`, `warn` and `info` are fixed defaults; change them in the imported JSON
if you want other hues.

## Craft theme JSON

The full format is in the craft-libs docs (`docs/suite-themes.md`). The minimum:

```json
{
  "schema": "craft-design-theme",
  "schema_version": 1,
  "id": "user.navy",
  "name": "Navy",
  "seeds": {
    "neutral": "#535353",
    "accent": "#78ADF6",
    "status": {"good": "#85DC6A", "warn": "#E8B046", "bad": "#FF8080", "info": "#78ADF6"}
  },
  "dark": {"surface.panel": "#1b2436", "text.normal": "#eef3ff"},
  "light": {"surface.panel": "#f4f7ff", "text.normal": "#1b2230"}
}
```

Rules that bite:

- ids start with a lowercase letter or digit: `[a-z0-9][a-z0-9._-]{1,63}`. `craft.` is reserved.
- surfaces must be opaque.
- `variants` is `both`, `light` or `dark`.
- a pin map for a mode the theme lacks is an error.

## Wallpaper-driven themes

Any tool that writes the file works. A shell hook that rewrites
`themes/library/user.wall.json` on wallpaper change is enough; the window reloads on its own.

```sh
#!/bin/sh
# crude example: pull the dominant colour from the wallpaper with ImageMagick
bg=$(convert "$1" -resize 1x1 -format '#%02x%02x%02x' info:)
cat > "$HOME/Library/Application Support/nimbus/themes/library/user.wall.json" <<EOF
{"schema":"craft-design-theme","schema_version":1,"id":"user.wall","name":"Wallpaper",
 "seeds":{"neutral":"#777777","accent":"$bg",
          "status":{"good":"#3fb950","warn":"#d29922","bad":"#e5484d","info":"$bg"}},
 "dark":{"surface.background":"$bg"}}
EOF
```

## Editor

Settings → Themes lists every loaded theme with a colour chip, applies on click, and has Import
theme file, Open theme folder and Export current theme. Export writes the active theme as craft
JSON, which is the starting point for an edited copy.
