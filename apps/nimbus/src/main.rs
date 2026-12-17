//! Nimbus: a cross-platform file manager with Miller columns, themes and vim keys.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let drawn_titlebar = fm_ui::settings::startup_drawn_titlebar();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Nimbus")
        .with_app_id("nimbus")
        // Only a hint: a tiling window manager decides the real size. The app stays usable in
        // a narrow tile, where the sidebar and preview hide themselves.
        .with_inner_size([1100.0, 760.0])
        .with_min_inner_size([380.0, 260.0]);
    if let Some(icon) = fm_ui::app_icon() {
        viewport = viewport.with_icon(icon);
    }
    #[cfg(not(target_os = "macos"))]
    {
        viewport = viewport.with_decorations(!drawn_titlebar);
    }
    #[cfg(target_os = "macos")]
    if drawn_titlebar {
        // Let the tab bar sit in the titlebar area. Keep the traffic lights and place them in
        // draw_top; hide the title text and make the titlebar background transparent.
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_title_shown(false)
            .with_titlebar_shown(false);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Nimbus",
        options,
        Box::new(|cc| Ok(Box::new(fm_ui::app::Nimbus::new(cc)))),
    )
}
