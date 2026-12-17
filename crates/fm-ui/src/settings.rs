//! The app's settings file, stored with craft-settings.

use craft_settings::{DocumentMut, Location, MigrateError, OpenOptions, Settings, SettingsStore};
use craft_theme::{Size, TextSize};
use serde::{Deserialize, Serialize};

use crate::themes::ModePref;

/// Everything the app remembers between runs.
#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Prefs {
    /// Language and behavior switches.
    pub general: General,
    /// Theme and look.
    pub appearance: AppearancePrefs,
    /// How folders are listed.
    pub files: FilesPrefs,
    /// Shortcut sets.
    pub keys: KeysPrefs,
    /// Window place and size.
    pub window: WindowPrefs,
    /// Pinned folders.
    pub places: PlacesPrefs,
}

/// Startup behavior.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct General {
    /// Language tag, `en` for now.
    pub language: String,
    /// Move to Trash instead of deleting.
    pub use_trash: bool,
    /// Open the last session's tabs on start.
    pub restore_session: bool,
    /// Folder paths of the tabs at the last exit, in order.
    pub session_tabs: Vec<String>,
}

impl Default for General {
    fn default() -> Self {
        General {
            language: "en".into(),
            use_trash: true,
            restore_session: false,
            session_tabs: Vec::new(),
        }
    }
}

/// Theme and look.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct AppearancePrefs {
    /// Theme id.
    pub theme: String,
    /// Light or dark.
    pub mode: ModePref,
    /// Density.
    pub compact: bool,
    /// Text size step: 0 small, 1 default, 2 large, 3 larger.
    pub text_size: usize,
    /// Vertical density multiplier.
    pub density_scale: f32,
    /// Window titlebar: `drawn`, `system`, or empty for the platform default.
    pub titlebar: String,
}

impl Default for AppearancePrefs {
    fn default() -> Self {
        AppearancePrefs {
            theme: "craft.adwaita".into(),
            mode: ModePref::Dark,
            compact: false,
            text_size: 1,
            density_scale: 1.0,
            titlebar: String::new(),
        }
    }
}

impl AppearancePrefs {
    /// Whether the app draws its own titlebar and window buttons.
    pub fn drawn_titlebar(&self) -> bool {
        match self.titlebar.as_str() {
            "drawn" => true,
            "system" => false,
            _ => cfg!(any(target_os = "macos", target_os = "windows")),
        }
    }

    /// The craft-theme size preset.
    pub fn size(&self) -> Size {
        if self.compact {
            Size::Compact
        } else {
            Size::Comfortable
        }
    }

    /// The craft-theme text size.
    pub fn craft_text_size(&self) -> TextSize {
        match self.text_size {
            0 => TextSize::Small,
            2 => TextSize::Medium,
            3 => TextSize::Large,
            _ => TextSize::Small,
        }
    }
}

/// Listing defaults.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct FilesPrefs {
    /// The default view: miller, grid or list.
    pub view: String,
    /// Show dotfiles.
    pub show_hidden: bool,
    /// Sort key, as `name`, `size`, `modified` or `kind`.
    pub sort: String,
    /// Sort descending.
    pub sort_descending: bool,
    /// Column width in points.
    pub column_width: f32,
    /// Peek on hover.
    pub hover_peek: bool,
    /// Preview pane open.
    pub preview: bool,
    /// Sidebar shown when the window is wide enough.
    pub show_sidebar: bool,
    /// Sidebar width in points.
    pub sidebar_width: f32,
    /// Preview pane width in points.
    pub preview_width: f32,
    /// Folders opened recently, newest last.
    pub recent: Vec<String>,
}

impl Default for FilesPrefs {
    fn default() -> Self {
        FilesPrefs {
            view: "miller".into(),
            show_hidden: false,
            sort: "name".into(),
            sort_descending: false,
            column_width: 280.0,
            hover_peek: false,
            preview: true,
            show_sidebar: true,
            sidebar_width: 224.0,
            preview_width: 360.0,
            recent: Vec::new(),
        }
    }
}

/// Shortcut storage. The keymap itself lives in `commands`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default)]
pub struct KeysPrefs {
    /// The active set name.
    pub active_set: String,
    /// The overrides of the active set, as `command` to chord text.
    pub overrides: std::collections::BTreeMap<String, String>,
    /// Whether vim key sequences are on.
    pub vim_pending: bool,
}

/// Window place.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct WindowPrefs {
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
    /// Left.
    pub x: f32,
    /// Top.
    pub y: f32,
    /// Maximized.
    pub maximized: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        WindowPrefs {
            width: 1280.0,
            height: 820.0,
            x: 40.0,
            y: 40.0,
            maximized: false,
        }
    }
}

/// Pinned folders.
#[derive(Serialize, Deserialize, Clone, PartialEq, Default, Debug)]
#[serde(default)]
pub struct PlacesPrefs {
    /// Absolute paths, most recent last.
    pub pins: Vec<String>,
    /// Network URIs such as `smb://host/share` or `sftp://user@host/path`.
    pub network: Vec<String>,
}

/// Reads the titlebar preference before the window is created.
pub fn startup_drawn_titlebar() -> bool {
    let (prefs, _) = SettingsStore::<Prefs>::read(&OpenOptions::new(Location::Auto));
    prefs.appearance.drawn_titlebar()
}

impl Settings for Prefs {
    const APP_ID: &'static str = "nimbus";
    const SCHEMA_VERSION: u32 = 1;

    fn migrate(_from: u32, _doc: &mut DocumentMut) -> Result<(), MigrateError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip_through_toml() {
        let prefs = Prefs::default();
        let text = toml::to_string(&prefs).expect("toml");
        let back: Prefs = toml::from_str(&text).expect("parse");
        assert_eq!(prefs, back);
    }

    #[test]
    fn unknown_keys_and_missing_sections_load() {
        let text = "schema_version = 1\n[unknown]\nx = 1\n[appearance]\ntheme = \"craft.nord\"\n";
        let prefs: Prefs = toml::from_str(text).expect("parse");
        assert_eq!(prefs.appearance.theme, "craft.nord");
    }

    #[test]
    fn titlebar_choice_reads_drawn_and_system() {
        let mut appearance = AppearancePrefs::default();
        assert_eq!(
            appearance.drawn_titlebar(),
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
        appearance.titlebar = "drawn".into();
        assert!(appearance.drawn_titlebar());
        appearance.titlebar = "system".into();
        assert!(!appearance.drawn_titlebar());
    }
}
