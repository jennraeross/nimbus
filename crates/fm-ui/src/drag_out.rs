//! OS drag-out: when rows are dragged past the window edge, start a native drag so Finder,
//! Explorer and other apps can receive the files. macOS and Windows use the `drag` crate;
//! other platforms keep internal drag-and-drop only.

use std::path::PathBuf;
use std::sync::Arc;

/// Holds the window handle used to start a native drag, and a guard so one press starts one drag.
pub struct DragOut {
    window: Option<Arc<winit::window::Window>>,
    started: bool,
}

impl DragOut {
    /// Stores the window handle when the platform started one.
    pub fn new(window: Option<Arc<winit::window::Window>>) -> Self {
        DragOut {
            window,
            started: false,
        }
    }

    /// Starts an OS drag when the pointer carries `paths` outside the window. Returns a short
    /// status line if the drag could not start.
    pub fn tick(&mut self, ctx: &egui::Context, paths: Option<Vec<PathBuf>>) -> Option<String> {
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if !pointer_down {
            self.started = false;
            return None;
        }
        if self.started {
            return None;
        }
        let paths = paths.filter(|paths| !paths.is_empty())?;
        let outside = ctx
            .input(|i| i.pointer.latest_pos())
            .is_some_and(|pos| !ctx.content_rect().contains(pos));
        if !outside {
            return None;
        }
        let window = self.window.clone()?;
        self.started = true;
        egui::DragAndDrop::clear_payload(ctx);
        start_native(&window, paths).err()
    }
}

#[cfg(any(target_os = "macos", windows))]
fn start_native(window: &Arc<winit::window::Window>, paths: Vec<PathBuf>) -> Result<(), String> {
    let item = drag::DragItem::Files(paths);
    let image = drag::Image::Raw(drag_icon());
    drag::start_drag(
        window.as_ref(),
        item,
        image,
        |_result, _position| {},
        drag::Options::default(),
    )
    .map_err(|err| format!("Could not start the drag: {err}"))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn start_native(_window: &Arc<winit::window::Window>, _paths: Vec<PathBuf>) -> Result<(), String> {
    Err("Drag out of the window is not available on this platform".into())
}

#[cfg(any(target_os = "macos", windows))]
fn drag_icon() -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    let pixels = image::RgbaImage::from_pixel(32, 32, image::Rgba([76, 132, 220, 220]));
    let _ = image::DynamicImage::ImageRgba8(pixels).write_to(&mut buffer, image::ImageFormat::Png);
    buffer.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_out_without_a_window_does_nothing() {
        let mut drag = DragOut::new(None);
        assert!(!drag.started);
        assert!(
            drag.tick(&egui::Context::default(), Some(vec!["/tmp".into()]))
                .is_none()
        );
    }
}
