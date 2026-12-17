//! Theme library: craft-theme built-ins, user theme files, Strata imports and live reload.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use craft_theme::{
    Appearance, Contrast, Mode, Size, TextSize, ThemeDef, ThemeId, Variants, builtins, format,
    resolve,
};
use serde::{Deserialize, Serialize};

use crate::palette::{Palette, SyntaxColors};

/// The user's light/dark preference for the palette they picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModePref {
    /// Dark.
    #[default]
    Dark,
    /// Light.
    Light,
}

impl ModePref {
    /// The craft-theme mode.
    pub fn mode(self) -> Mode {
        match self {
            ModePref::Dark => Mode::Dark,
            ModePref::Light => Mode::Light,
        }
    }

    /// The other one.
    pub fn flip(self) -> Self {
        match self {
            ModePref::Dark => ModePref::Light,
            ModePref::Light => ModePref::Dark,
        }
    }
}

/// Built-in themes that Nimbus no longer lists.
const REMOVED_THEMES: [&str; 7] = [
    "craft.artcraft",
    "craft.classic",
    "craft.pro-light-gray",
    "craft.soft",
    "craft.studio",
    "craft.vectorcraft-modern",
    "craft.vectorcraft-modern-medium",
];

/// Built-in themes that Nimbus replaces with combined light/dark versions.
const REPLACED_THEMES: [&str; 4] = [
    "craft.nord",
    "craft.one-dark",
    "craft.solarized-dark",
    "craft.solarized-light",
];

/// Extra bundled themes, embedded in the binary.
const EXTRA_SOURCES: [(&str, &str); 7] = [
    ("everforest", include_str!("../themes/everforest.json")),
    ("catppuccin", include_str!("../themes/catppuccin.json")),
    ("rose-pine", include_str!("../themes/rose-pine.json")),
    ("dracula", include_str!("../themes/dracula.json")),
    ("nord", include_str!("../themes/nord.json")),
    ("one-dark", include_str!("../themes/one-dark.json")),
    ("solarized", include_str!("../themes/solarized.json")),
];

static EXTRA_THEMES: LazyLock<Vec<ThemeDef>> = LazyLock::new(|| {
    EXTRA_SOURCES
        .iter()
        .map(|(name, text)| {
            craft_theme::format::parse(text.as_bytes())
                .unwrap_or_else(|err| panic!("bundled theme {name}.json is invalid: {err:?}"))
                .theme
        })
        .collect()
});

/// The extra themes Nimbus bundles beside the craft-theme built-ins.
pub fn extra_themes() -> &'static [ThemeDef] {
    &EXTRA_THEMES
}

/// Whether a theme id is one of the themes Nimbus bundles.
pub fn is_bundled_theme(id: &str) -> bool {
    builtins().iter().any(|theme| {
        theme.id.as_str() == id && !REMOVED_THEMES.contains(&id) && !REPLACED_THEMES.contains(&id)
    }) || extra_themes().iter().any(|theme| theme.id.as_str() == id)
}

/// The theme catalog: the built-ins plus everything in the theme folder.
pub struct ThemeLibrary {
    /// Every theme, sorted by name.
    pub themes: Vec<ThemeDef>,
    /// The id of the active theme.
    pub current: String,
    /// Light or dark appearance.
    pub mode: ModePref,
    /// Compact or comfortable sizes.
    pub size: Size,
    /// Text size step.
    pub text_size: TextSize,
    /// Contrast level.
    pub contrast: Contrast,
    /// Colours for the active theme.
    pub palette: Palette,
    /// What the last scan could not read.
    pub notices: Vec<String>,
    /// The theme folder.
    pub dir: PathBuf,
    /// Syntax colours from imported Strata TOML themes, by theme id.
    syntax: std::collections::HashMap<String, SyntaxColors>,
}

impl ThemeLibrary {
    /// Reads the built-ins and the theme folder.
    pub fn open(
        dir: PathBuf,
        current: &str,
        mode: ModePref,
        size: Size,
        text_size: TextSize,
    ) -> Self {
        let mut library = ThemeLibrary {
            themes: Vec::new(),
            current: current.to_string(),
            mode,
            size,
            text_size,
            contrast: Contrast::Standard,
            palette: Palette::placeholder(mode == ModePref::Dark),
            notices: Vec::new(),
            dir,
            syntax: std::collections::HashMap::new(),
        };
        library.rescan();
        if matches!(
            library.current.as_str(),
            "craft.solarized-dark" | "craft.solarized-light"
        ) {
            library.current = "craft.solarized".to_string();
        }
        if !library
            .themes
            .iter()
            .any(|t| t.id.as_str() == library.current)
            && let Some(first) = library.themes.first()
        {
            library.current = first.id.as_str().to_string();
        }
        library.resolve();
        library
    }

    /// The theme folder used by default: `<config>/themes`.
    pub fn default_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("nimbus")
            .join("themes")
    }

    /// Re-reads every theme file. Imports Strata `.toml` files it has not seen.
    pub fn rescan(&mut self) {
        let previous = self.current.clone();
        let mut all: Vec<ThemeDef> = builtins()
            .iter()
            .filter(|theme| {
                let id = theme.id.as_str();
                !REMOVED_THEMES.contains(&id) && !REPLACED_THEMES.contains(&id)
            })
            .cloned()
            .collect();
        all.extend(extra_themes().iter().cloned());
        self.notices.clear();
        self.syntax.clear();
        for sub in ["", "library"] {
            let dir = if sub.is_empty() {
                self.dir.clone()
            } else {
                self.dir.join(sub)
            };
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                if path.extension().is_some_and(|e| e == "toml")
                    && let Err(err) = self.import_strata_file(&path)
                {
                    self.notices.push(err);
                }
            }
        }
        for sub in ["", "library"] {
            let dir = if sub.is_empty() {
                self.dir.clone()
            } else {
                self.dir.join(sub)
            };
            let Ok(read) = std::fs::read_dir(&dir) else {
                continue;
            };
            for item in read.flatten() {
                let path = item.path();
                if !path.extension().is_some_and(|e| e == "json") {
                    continue;
                }
                match std::fs::read(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| format::parse(&bytes).map_err(|e| format!("{e:?}")))
                {
                    Ok(file) => {
                        if all.iter().any(|t| t.id.as_str() == file.theme.id.as_str()) {
                            if let Some(slot) = all
                                .iter_mut()
                                .find(|t| t.id.as_str() == file.theme.id.as_str())
                            {
                                *slot = file.theme;
                            }
                        } else {
                            all.push(file.theme);
                        }
                    }
                    Err(err) => self.notices.push(format!("{}: {err}", path.display())),
                }
            }
        }
        all.sort_by_key(|a| a.name.to_lowercase());
        self.themes = all;
        let previous = match previous.as_str() {
            "craft.solarized-dark" | "craft.solarized-light" => "craft.solarized".to_string(),
            _ => previous,
        };
        if !self.themes.iter().any(|t| t.id.as_str() == previous)
            && let Some(first) = self.themes.first()
        {
            self.current = first.id.as_str().to_string();
        }
    }

    /// The active theme, if it is loaded.
    pub fn active(&self) -> Option<&ThemeDef> {
        self.themes.iter().find(|t| t.id.as_str() == self.current)
    }

    /// The active theme's display name.
    pub fn active_name(&self) -> String {
        self.active()
            .map(|t| t.name.clone())
            .unwrap_or_else(|| self.current.clone())
    }

    /// Picks a theme by id and repaints.
    pub fn select(&mut self, id: &str) {
        if self.themes.iter().any(|t| t.id.as_str() == id) {
            self.current = id.to_string();
            self.resolve();
        }
    }

    /// Moves through the catalog by `delta`.
    pub fn cycle(&mut self, delta: isize) {
        if self.themes.is_empty() {
            return;
        }
        let index = self
            .themes
            .iter()
            .position(|t| t.id.as_str() == self.current)
            .unwrap_or(0);
        let len = self.themes.len() as isize;
        let next = ((index as isize + delta) % len + len) % len;
        self.current = self.themes[next as usize].id.as_str().to_string();
        self.resolve();
    }

    /// Whether the active theme has a variant for `mode`.
    pub fn supports_mode(&self, mode: ModePref) -> bool {
        match self.active().map(|theme| theme.variants) {
            Some(Variants::Both) | None => true,
            Some(Variants::LightOnly) => mode == ModePref::Light,
            Some(Variants::DarkOnly) => mode == ModePref::Dark,
        }
    }

    /// Whether the active theme has a light and a dark variant.
    pub fn has_both_modes(&self) -> bool {
        matches!(
            self.active().map(|theme| theme.variants),
            Some(Variants::Both) | None
        )
    }

    /// Sets light or dark and resolves the palette.
    pub fn set_mode(&mut self, mode: ModePref) {
        if self.mode != mode {
            self.mode = mode;
            self.resolve();
        }
    }

    /// Flips light and dark.
    pub fn flip_mode(&mut self) {
        self.set_mode(self.mode.flip());
    }

    /// Sets compact or comfortable sizes.
    pub fn set_size(&mut self, size: Size) {
        self.size = size;
        self.resolve();
    }

    /// Sets the text size step.
    pub fn set_text_size(&mut self, text_size: TextSize) {
        self.text_size = text_size;
        self.resolve();
    }

    /// Resolves the active theme into colours.
    pub fn resolve(&mut self) {
        let appearance = self.appearance();
        let theme = self.active().cloned();
        match theme {
            Some(theme) => {
                let resolved = resolve(&theme, appearance, None);
                let syntax = self.syntax.get(&self.current).copied();
                self.palette = Palette::from_tokens(&resolved.tokens);
                self.palette.syntax = syntax;
            }
            None => self.palette = Palette::placeholder(self.mode == ModePref::Dark),
        }
    }

    /// The appearance currently asked for.
    pub fn appearance(&self) -> Appearance {
        Appearance {
            mode: self.mode.mode(),
            contrast: self.contrast,
            size: self.size,
            text_size: self.text_size,
            reduced_motion: false,
        }
    }

    /// The palette a theme resolves to at the current appearance, for catalog cards.
    pub fn preview(&self, id: &str) -> Option<Palette> {
        let theme = self.themes.iter().find(|t| t.id.as_str() == id)?;
        let resolved = resolve(theme, self.appearance(), None);
        let mut palette = Palette::from_tokens(&resolved.tokens);
        palette.syntax = self.syntax.get(id).copied();
        Some(palette)
    }

    /// Writes the active theme as a craft theme file text.
    pub fn export_active(&self) -> Result<String, String> {
        let theme = self.active().ok_or("no theme selected")?;
        let file = format::to_file(theme).map_err(|e| format!("{e:?}"))?;
        format::write(&file).map_err(|e| format!("{e:?}"))
    }

    /// Imports a theme file: Strata TOML or craft JSON.
    pub fn import_file(&mut self, path: &Path) -> Result<String, String> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("toml") => self.import_strata_file(path),
            Some("json") => {
                let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
                let file = format::parse(&bytes).map_err(|e| format!("{e:?}"))?;
                self.store_theme(file.theme)
            }
            _ => Err(format!(
                "{}: expected a .toml or .json theme",
                path.display()
            )),
        }
    }

    /// Reads a Strata theme file (`name` plus nine colours) and stores the imported copy.
    fn import_strata_file(&mut self, path: &Path) -> Result<String, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (id, json) =
            strata_toml_to_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Ok(value) = toml::from_str::<toml::Value>(&text) {
            let syntax = SyntaxColors::from_toml(&value);
            if !syntax.is_empty() {
                self.syntax.insert(id.clone(), syntax);
            }
        }
        let target_dir = self.dir.join("library");
        let target = target_dir.join(format!("{id}.json"));
        if target.exists() {
            return Ok(id);
        }
        std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
        std::fs::write(&target, json).map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// Stores a parsed theme under a free file name and selects it.
    pub fn store_theme(&mut self, theme: ThemeDef) -> Result<String, String> {
        let id = theme.id.as_str().to_string();
        let dir = self.dir.join("library");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file = format::to_file(&theme).map_err(|e| format!("{e:?}"))?;
        let text = format::write(&file).map_err(|e| format!("{e:?}"))?;
        let mut target = dir.join(format!("{}.json", id.replace(':', "-")));
        let mut n = 2;
        while target.exists() {
            target = dir.join(format!("{}-{n}.json", id.replace(':', "-")));
            n += 1;
        }
        std::fs::write(&target, text).map_err(|e| e.to_string())?;
        self.rescan();
        self.select(&id);
        Ok(id)
    }
}

/// Turns a Strata theme file into a craft theme file: the nine colours become seeds and pins.
/// Returns the theme id and the JSON text.
pub fn strata_toml_to_json(text: &str) -> Result<(String, String), String> {
    let value: toml::Value = toml::from_str(text).map_err(|e| e.to_string())?;
    let get = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let name = get("name").ok_or("missing name")?;
    let background = get("background").ok_or("missing background")?;
    let surface = get("surface").unwrap_or_else(|| background.clone());
    let text_color = get("text").ok_or("missing text")?;
    let accent = get("accent").ok_or("missing accent")?;
    let danger = get("danger").unwrap_or_else(|| "#e5484d".into());
    let muted = get("muted").unwrap_or_else(|| surface.clone());
    let highlight = get("highlight").unwrap_or_else(|| surface.clone());
    let border = get("border").unwrap_or_else(|| muted.clone());
    let dim = get("dim_text").unwrap_or_else(|| text_color.clone());
    let id = format!("strata.{}", slug(&name));

    let pins = serde_json::json!({
        "surface.background": background,
        "surface.canvas": background,
        "surface.panel": surface,
        "surface.chrome": surface,
        "surface.raised": muted,
        "surface.sunken": background,
        "surface.control": highlight,
        "text.normal": text_color,
        "text.muted": dim,
        "text.faint": dim,
        "line.border": border,
        "line.divider": border,
        "line.focus": accent,
        "state.hover": highlight,
        "state.pressed": highlight,
        "state.selected": highlight,
        "text.on_selected": text_color,
        "accent.solid": accent,
        "accent.text": accent,
        "status.bad.solid": danger
    });
    let json = serde_json::json!({
        "schema": "craft-design-theme",
        "schema_version": 1,
        "id": id,
        "name": name,
        "version": 1,
        "variants": "both",
        "seeds": {
            "neutral": dim,
            "accent": accent,
            "status": {"good": "#3fb950", "warn": "#d29922", "bad": danger, "info": accent}
        },
        "light": pins.clone(),
        "dark": pins
    });
    Ok((
        id,
        serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?,
    ))
}

/// A theme file id from a display name: lowercase ASCII letters and digits, other runs to `-`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "custom-theme".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Parses a theme id, reporting an id the format refuses.
pub fn theme_id(id: &str) -> Option<ThemeId> {
    ThemeId::parse(id).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strata_theme_becomes_a_craft_theme() {
        let text = r##"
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
"##;
        let (id, json) = strata_toml_to_json(text).expect("import");
        assert_eq!(id, "strata.ocean-blue");
        let file = format::parse(json.as_bytes()).expect("parses");
        assert_eq!(file.theme.name, "Ocean Blue");
        assert_eq!(file.theme.id.as_str(), "strata.ocean-blue");
    }

    #[test]
    fn an_imported_theme_resolves_to_the_strata_background() {
        let text = r##"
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
"##;
        let (_, json) = strata_toml_to_json(text).expect("import");
        let theme = format::parse(json.as_bytes()).expect("parses").theme;
        let resolved = resolve(
            &theme,
            Appearance {
                mode: Mode::Dark,
                contrast: Contrast::Standard,
                size: Size::Comfortable,
                text_size: TextSize::Small,
                reduced_motion: false,
            },
            None,
        );
        let palette = Palette::from_tokens(&resolved.tokens);
        assert_eq!(palette.bg, egui::Color32::from_rgb(0x0c, 0x1a, 0x2b));
        assert!(palette.is_dark());
    }

    #[test]
    fn toml_syntax_colours_reach_the_palette() {
        let dir = tempfile::tempdir().expect("temp");
        let themes = dir.path().join("themes");
        std::fs::create_dir_all(&themes).expect("dirs");
        std::fs::write(
            themes.join("custom.toml"),
            r##"
name = "Custom"
background = "#101010"
surface = "#181818"
text = "#eeeeee"
accent = "#44aaff"
syntax_keyword = "#bb9af7"
syntax_string = "#9ece6a"
syntax_constant = "#ff9e64"
syntax_type = "#2ac3de"
syntax_preprocessor = "#565f89"
"##,
        )
        .expect("write");
        let mut library = ThemeLibrary::open(
            themes,
            "craft.adwaita",
            ModePref::Dark,
            Size::Comfortable,
            TextSize::Small,
        );
        library.select("strata.custom");
        let syntax = library.palette.syntax.expect("syntax colours");
        assert_eq!(
            syntax.keyword,
            Some(egui::Color32::from_rgb(0xbb, 0x9a, 0xf7))
        );
        assert_eq!(
            syntax.string,
            Some(egui::Color32::from_rgb(0x9e, 0xce, 0x6a))
        );
        assert_eq!(
            syntax.constant,
            Some(egui::Color32::from_rgb(0xff, 0x9e, 0x64))
        );
        assert_eq!(
            syntax.type_name,
            Some(egui::Color32::from_rgb(0x2a, 0xc3, 0xde))
        );
        assert_eq!(
            syntax.preprocessor,
            Some(egui::Color32::from_rgb(0x56, 0x5f, 0x89))
        );
        assert_eq!(
            crate::preview::class_color(&library.palette, crate::preview::Class::Keyword),
            egui::Color32::from_rgb(0xbb, 0x9a, 0xf7)
        );
        let preview = library.preview("strata.custom").expect("preview palette");
        assert_eq!(preview.syntax, Some(syntax));
    }

    #[test]
    fn names_become_ids() {
        assert_eq!(slug("Ocean Blue"), "ocean-blue");
        assert_eq!(slug("Tokyo  Night!"), "tokyo-night");
        assert_eq!(slug("日本語"), "custom-theme");
    }

    #[test]
    fn the_sample_themes_import() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
        let mut count = 0;
        for entry in std::fs::read_dir(dir).expect("themes folder") {
            let path = entry.expect("entry").path();
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                let text = std::fs::read_to_string(&path).expect("read");
                let (id, json) = strata_toml_to_json(&text).expect("import");
                let theme = format::parse(json.as_bytes()).expect("craft theme").theme;
                assert_eq!(theme.id.as_str(), id);
                count += 1;
            }
        }
        assert!(
            count >= 3,
            "expected at least three sample themes, found {count}"
        );
    }

    #[test]
    fn a_theme_folder_imports_its_toml_files() {
        let dir = tempfile::tempdir().expect("temp");
        let themes = dir.path().join("themes");
        std::fs::create_dir_all(&themes).expect("dirs");
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/ocean-blue.toml");
        std::fs::copy(sample, themes.join("ocean-blue.toml")).expect("copy");
        let library = ThemeLibrary::open(
            themes.clone(),
            "craft.adwaita",
            ModePref::Dark,
            Size::Comfortable,
            TextSize::Small,
        );
        assert!(
            library
                .themes
                .iter()
                .any(|t| t.id.as_str() == "strata.ocean-blue"),
            "imported theme is listed"
        );
        assert!(
            themes
                .join("library")
                .join("strata.ocean-blue.json")
                .is_file(),
            "import wrote the craft JSON"
        );
    }

    #[test]
    fn removed_themes_are_gone_and_extra_themes_are_listed() {
        let dir = tempfile::tempdir().expect("temp");
        let library = ThemeLibrary::open(
            dir.path().join("themes"),
            "craft.adwaita",
            ModePref::Dark,
            Size::Comfortable,
            TextSize::Small,
        );
        for id in REMOVED_THEMES {
            assert!(
                !library.themes.iter().any(|theme| theme.id.as_str() == id),
                "{id} must be gone"
            );
        }
        for id in [
            "craft.everforest",
            "craft.catppuccin",
            "craft.rose-pine",
            "craft.dracula",
        ] {
            assert!(
                library.themes.iter().any(|theme| theme.id.as_str() == id),
                "{id} must be listed"
            );
            assert!(is_bundled_theme(id));
        }
    }

    #[test]
    fn light_and_dark_variants_are_combined_into_one_theme() {
        let dir = tempfile::tempdir().expect("temp");
        let library = ThemeLibrary::open(
            dir.path().join("themes"),
            "craft.adwaita",
            ModePref::Dark,
            Size::Comfortable,
            TextSize::Small,
        );
        assert!(!library.themes.iter().any(|theme| matches!(
            theme.id.as_str(),
            "craft.solarized-dark" | "craft.solarized-light"
        )));
        let solarized = library
            .themes
            .iter()
            .find(|theme| theme.id.as_str() == "craft.solarized")
            .expect("combined Solarized theme");
        assert_eq!(solarized.variants, Variants::Both);
        for id in ["craft.nord", "craft.one-dark"] {
            let theme = library
                .themes
                .iter()
                .find(|theme| theme.id.as_str() == id)
                .expect("theme");
            assert_eq!(theme.variants, Variants::Both, "{id} has both modes");
        }
        for id in [
            "craft.everforest",
            "craft.catppuccin",
            "craft.rose-pine",
            "craft.dracula",
        ] {
            let theme = library
                .themes
                .iter()
                .find(|theme| theme.id.as_str() == id)
                .expect("theme");
            assert_eq!(theme.variants, Variants::Both, "{id} has both modes");
        }
    }

    #[test]
    fn mode_and_palette_follow_set_mode() {
        let dir = tempfile::tempdir().expect("temp");
        let mut library = ThemeLibrary::open(
            dir.path().join("themes"),
            "craft.everforest",
            ModePref::Dark,
            Size::Comfortable,
            TextSize::Small,
        );
        assert!(library.palette.is_dark());
        library.set_mode(ModePref::Light);
        assert!(!library.palette.is_dark());
        library.set_mode(ModePref::Dark);
        assert!(library.palette.is_dark());
    }

    #[test]
    fn every_builtin_resolves_without_a_panic() {
        for theme in builtins().iter().chain(extra_themes()) {
            let resolved = resolve(
                theme,
                Appearance {
                    mode: Mode::Dark,
                    contrast: Contrast::Standard,
                    size: Size::Compact,
                    text_size: TextSize::Small,
                    reduced_motion: false,
                },
                None,
            );
            let palette = Palette::from_tokens(&resolved.tokens);
            assert!(
                palette.bg.a() > 0,
                "{} has a transparent background",
                theme.name
            );
        }
    }
}
