//! UI for Nimbus: the theme bridge, the theme library, settings, commands and the egui views.

pub mod app;
pub mod cache;
pub mod commands;
pub mod drag_out;
pub mod icons;
pub mod jobs;
pub mod markdown;
pub mod native;
pub mod ops_jobs;
pub mod palette;
pub mod player;
pub mod preview;
mod preview_pool;
pub mod settings;
pub mod themes;
pub mod update;

pub use app::Nimbus;
pub use commands::{Action, COMMANDS, Dispatcher, Pending, ShortcutSet};
pub use palette::Palette;
pub use settings::Prefs;
pub use themes::{ModePref, ThemeLibrary};

/// The app icon as window icon data, decoded from the platform PNG.
pub fn app_icon() -> Option<egui::IconData> {
    #[cfg(target_os = "macos")]
    let bytes: &'static [u8] = include_bytes!("../../../assets/icon-macos.png");
    #[cfg(target_os = "windows")]
    let bytes: &'static [u8] = include_bytes!("../../../assets/icon-windows.png");
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let bytes: &'static [u8] = include_bytes!("../../../assets/icon-256.png");
    let image = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}
