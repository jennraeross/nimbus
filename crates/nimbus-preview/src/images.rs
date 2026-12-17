//! Extra raster image formats through `craft-image-codecs`: HEIC/HEIF, AVIF, JPEG XL,
//! JPEG 2000, OpenEXR, TGA, PNM, DDS, PCX, XPM, IFF, FITS, JPEG-LS and Radiance HDR.
//! Decoding uses the codec crate's bounded limits; the result is scaled to fit the
//! requested long edge.

use std::io::Read;
use std::path::Path;

use craft_image_codecs::{DecodeOptions, Limits, decode_with};

const READ_LIMIT: usize = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 16_000_000;
const MAX_ALLOC: u64 = 64 * 1024 * 1024;

/// Decodes the image at `path` and returns straight RGBA, scaled to fit `max`.
pub fn preview(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|err| format!("Cannot open the image: {err}"))?;
    let mut bytes = Vec::new();
    file.take((READ_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Cannot read the image: {err}"))?;
    if bytes.is_empty() {
        return Err("The image is empty".into());
    }
    if bytes.len() > READ_LIMIT {
        return Err("The image file is larger than 32 MiB".into());
    }
    let limits = Limits::new(MAX_SIDE, MAX_SIDE, MAX_PIXELS, MAX_ALLOC);
    let options = DecodeOptions {
        limits,
        keep_orientation: false,
    };
    let image =
        decode_with(&bytes, &options).map_err(|err| format!("Cannot decode this image: {err}"))?;
    let (width, height) = (image.width(), image.height());
    let rgba = image
        .into_rgba8(&limits)
        .map_err(|err| format!("Cannot decode this image: {err}"))?;
    let buffer = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "The decoded image has a bad size".to_string())?;
    let buffer = if width > max || height > max {
        let scale = f64::from(max) / f64::from(width.max(height));
        let target_w = ((f64::from(width) * scale).round() as u32).max(1);
        let target_h = ((f64::from(height) * scale).round() as u32).max(1);
        image::imageops::thumbnail(&buffer, target_w, target_h)
    } else {
        buffer
    };
    let (width, height) = (buffer.width(), buffer.height());
    Ok((width, height, buffer.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extra_format_decodes_to_rgba_pixels() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("pixels.ppm");
        std::fs::write(&path, b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00").expect("write");
        let (width, height, rgba) = preview(&path, 64).expect("decode");
        assert_eq!((width, height), (2, 1));
        assert_eq!(rgba, vec![255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn large_extra_format_images_scale_down() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("wide.ppm");
        let mut ppm = b"P6\n100 10\n255\n".to_vec();
        ppm.extend(std::iter::repeat_n([0u8, 0, 255], 1000).flatten());
        std::fs::write(&path, ppm).expect("write");
        let (width, height, _) = preview(&path, 20).expect("decode");
        assert_eq!((width, height), (20, 2));
    }

    #[test]
    fn malformed_and_missing_images_are_clean_errors() {
        let dir = tempfile::tempdir().expect("temp");
        let bad = dir.path().join("bad.heic");
        std::fs::write(&bad, b"not an image").expect("write");
        assert!(preview(&bad, 64).is_err());
        assert!(preview(&dir.path().join("missing.jxl"), 64).is_err());
    }
}
