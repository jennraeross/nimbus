//! SVG previews through `craft-svg`: bounded parsing with usvg and bounded drawing with
//! resvg, scaled to the requested long edge and converted to straight RGBA.

use std::io::Read;
use std::path::Path;

use craft_svg::tree::{Limits, draw, parse, usvg};

const READ_LIMIT: usize = 16 * 1024 * 1024;
const DRAW_BUDGET: u64 = 64 * 1024 * 1024;

/// Renders the SVG at `path` to fit `max` pixels on the long edge.
pub fn preview(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|err| format!("Cannot open the SVG: {err}"))?;
    let mut bytes = Vec::new();
    file.take((READ_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Cannot read the SVG: {err}"))?;
    if bytes.is_empty() {
        return Err("The SVG is empty".into());
    }
    if bytes.len() > READ_LIMIT {
        return Err("The SVG is larger than 16 MiB".into());
    }
    let limits = Limits {
        bytes: READ_LIMIT,
        depth: 128,
        tree_depth: 128,
        ..Limits::default()
    };
    let mut options = usvg::Options {
        font_family: "sans-serif".to_string(),
        ..usvg::Options::default()
    };
    options.fontdb_mut().load_system_fonts();
    let tree =
        parse(&bytes, &limits, &options).map_err(|err| format!("Cannot read the SVG: {err}"))?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err("The SVG has no usable size".into());
    }
    let scale = (max as f32 / width.max(height)).min(64.0);
    let target_w = ((width * scale).ceil() as u32).clamp(1, max);
    let target_h = ((height * scale).ceil() as u32).clamp(1, max);
    let transform = usvg::Transform::from_scale(scale, scale);
    let pixmap = draw::render(&tree, transform, target_w, target_h, 0, DRAW_BUDGET)
        .map_err(|refusal| format!("Cannot draw the SVG: {}", refusal.message))?;
    let mut rgba = Vec::with_capacity((target_w as usize) * (target_h as usize) * 4);
    for pixel in pixmap.pixels() {
        let color = pixel.demultiply();
        rgba.extend_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Ok((target_w, target_h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_svg_draws_to_rgba_pixels() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("red.svg");
        std::fs::write(
            &path,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="#ff0000"/></svg>"##,
        )
        .expect("write");
        let (width, height, rgba) = preview(&path, 64).expect("render");
        assert_eq!((width, height), (64, 32));
        assert_eq!(rgba.len(), width as usize * height as usize * 4);
        assert_eq!(&rgba[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn svgz_is_rendered_too() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("red.svgz");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#00ff00"/></svg>"##;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, svg).expect("write");
        std::fs::write(&path, encoder.finish().expect("finish")).expect("write");
        let (_, _, rgba) = preview(&path, 16).expect("render");
        assert_eq!(&rgba[..4], &[0, 255, 0, 255]);
    }

    #[test]
    fn malformed_and_missing_svgs_are_clean_errors() {
        let dir = tempfile::tempdir().expect("temp");
        let bad = dir.path().join("bad.svg");
        std::fs::write(&bad, b"<svg><rect></svg>").expect("write");
        assert!(preview(&bad, 64).is_err());
        assert!(preview(&dir.path().join("missing.svg"), 64).is_err());
        let sized = dir.path().join("zero.svg");
        std::fs::write(
            &sized,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="0"/>"#,
        )
        .expect("write");
        assert!(preview(&sized, 64).is_err());
    }
}
