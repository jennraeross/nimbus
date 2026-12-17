//! Camera RAW preview: most RAW files carry an embedded JPEG; find the largest one and
//! decode it. When there is no embedded JPEG, decode the sensor data with rawler, apply
//! black/white levels, interpolate the colour filter array with a small bilinear demosaic
//! and apply the EXIF orientation.

use std::path::Path;

use crate::protocol::ErrorCode;
use rawler::{Orientation, RawImage, RawImageData};

/// Returns a scaled RGBA image from the embedded JPEG inside a RAW file, or from a
/// demosaiced decode when the file has no embedded preview that covers `max`.
pub fn preview(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), (ErrorCode, String)> {
    if let Some(preview) = crate::embedded::raw_preview(path, max) {
        return Ok(preview);
    }
    demosaic_file(path, max)
}

/// Finds the largest complete JPEG segment (`FF D8 FF` ... `FF D9`).
pub fn largest_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    let mut best: Option<&[u8]> = None;
    let mut index = 0usize;
    while index + 3 <= bytes.len() {
        if bytes[index] == 0xff && bytes[index + 1] == 0xd8 && bytes[index + 2] == 0xff {
            let start = index;
            let mut scan = index + 3;
            while scan + 1 < bytes.len() {
                if bytes[scan] == 0xff && bytes[scan + 1] == 0xd9 {
                    let end = scan + 2;
                    let candidate = &bytes[start..end];
                    if best.is_none_or(|old| candidate.len() > old.len()) {
                        best = Some(candidate);
                    }
                    index = end;
                    break;
                }
                scan += 1;
            }
            if index == start {
                index += 2;
            }
        } else {
            index += 1;
        }
    }
    best
}

fn invalid(message: impl Into<String>) -> (ErrorCode, String) {
    (ErrorCode::Invalid, message.into())
}

fn demosaic_file(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>), (ErrorCode, String)> {
    let mut raw = rawler::decode_file(path)
        .map_err(|err| invalid(format!("Cannot decode this RAW file: {err}")))?;
    raw.apply_scaling()
        .map_err(|err| invalid(format!("Cannot scale this RAW file: {err}")))?;
    let (width, height) = (raw.width, raw.height);
    if width == 0 || height == 0 {
        return Err(invalid("The RAW file has no image data"));
    }
    let values: &[f32] = match &raw.data {
        RawImageData::Float(values) => values.as_slice(),
        RawImageData::Integer(_) => {
            return Err(invalid("Cannot scale this RAW file"));
        }
    };
    let (x0, y0, crop_w, crop_h) = raw_crop(&raw, width, height);
    let max = max.clamp(16, 2048) as usize;
    let step = crop_w.max(crop_h).div_ceil(max).max(1);
    let out_w = crop_w.div_ceil(step).max(1);
    let out_h = crop_h.div_ceil(step).max(1);
    let mut rgba = vec![0u8; out_w * out_h * 4];
    match raw.cpp {
        1 => {
            let bounds = (x0, y0, x0 + crop_w, y0 + crop_h);
            for oy in 0..out_h {
                let r = (y0 + oy * step).min(y0 + crop_h - 1);
                for ox in 0..out_w {
                    let c = (x0 + ox * step).min(x0 + crop_w - 1);
                    let rgb = demosaic_at(values, width, height, &raw.camera.cfa, bounds, r, c);
                    let at = (oy * out_w + ox) * 4;
                    rgba[at] = to_u8(rgb[0]);
                    rgba[at + 1] = to_u8(rgb[1]);
                    rgba[at + 2] = to_u8(rgb[2]);
                    rgba[at + 3] = 255;
                }
            }
        }
        3 => {
            for oy in 0..out_h {
                let sy = (y0 + oy * step).min(y0 + crop_h - 1);
                for ox in 0..out_w {
                    let sx = (x0 + ox * step).min(x0 + crop_w - 1);
                    let index = (sy * width + sx) * 3;
                    let at = (oy * out_w + ox) * 4;
                    if let Some(pixel) = values.get(index..index + 3) {
                        rgba[at] = to_u8(pixel[0]);
                        rgba[at + 1] = to_u8(pixel[1]);
                        rgba[at + 2] = to_u8(pixel[2]);
                        rgba[at + 3] = 255;
                    }
                }
            }
        }
        _ => {
            return Err((
                ErrorCode::Unsupported,
                "This RAW file has an unsupported channel layout".into(),
            ));
        }
    }
    let (out_w, out_h, rgba) = orient(out_w, out_h, rgba, raw.orientation);
    Ok((out_w as u32, out_h as u32, rgba))
}

fn raw_crop(raw: &RawImage, width: usize, height: usize) -> (usize, usize, usize, usize) {
    let area = raw.active_area.as_ref().or(raw.crop_area.as_ref());
    if let Some(rect) = area {
        let x = rect.x().min(width.saturating_sub(1));
        let y = rect.y().min(height.saturating_sub(1));
        let w = rect.width().min(width - x);
        let h = rect.height().min(height - y);
        if w > 0 && h > 0 {
            return (x, y, w, h);
        }
    }
    (0, 0, width, height)
}

fn channel(color: usize) -> usize {
    match color {
        0 => 0,
        2 => 2,
        _ => 1,
    }
}

fn to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Bilinear-style demosaic at raw pixel (r, c): each output channel is the weighted
/// average of the nearby sensor pixels that carry that colour.
fn demosaic_at(
    values: &[f32],
    width: usize,
    height: usize,
    cfa: &rawler::CFA,
    bounds: (usize, usize, usize, usize),
    r: usize,
    c: usize,
) -> [f32; 3] {
    let (x0, y0, x1, y1) = bounds;
    let mut sum = [0.0f32; 3];
    let mut count = [0.0f32; 3];
    for dy in -1i32..=1 {
        for dx in -1i32..=1 {
            let rr = r as i32 + dy;
            let cc = c as i32 + dx;
            if rr < y0 as i32 || cc < x0 as i32 || rr >= y1 as i32 || cc >= x1 as i32 {
                continue;
            }
            let rr = rr as usize;
            let cc = cc as usize;
            if rr >= height || cc >= width {
                continue;
            }
            let Some(&value) = values.get(rr * width + cc) else {
                continue;
            };
            let color = channel(cfa.color_at(rr, cc));
            let weight = if rr == r && cc == c { 4.0 } else { 1.0 };
            sum[color] += value.clamp(0.0, 1.0) * weight;
            count[color] += weight;
        }
    }
    let fallback = values
        .get(r * width + c)
        .copied()
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let mut rgb = [fallback; 3];
    for (index, channel_value) in rgb.iter_mut().enumerate() {
        if count[index] > 0.0 {
            *channel_value = sum[index] / count[index];
        }
    }
    rgb
}

fn orient(
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    orientation: Orientation,
) -> (usize, usize, Vec<u8>) {
    let swapped = matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Transpose
            | Orientation::Transverse
    );
    let (out_w, out_h) = if swapped {
        (height, width)
    } else {
        (width, height)
    };
    if matches!(orientation, Orientation::Normal | Orientation::Unknown) {
        return (width, height, rgba);
    }
    let mut out = vec![0u8; rgba.len()];
    for y in 0..out_h {
        for x in 0..out_w {
            let (sx, sy) = match orientation {
                Orientation::HorizontalFlip => (width - 1 - x, y),
                Orientation::Rotate180 => (width - 1 - x, height - 1 - y),
                Orientation::VerticalFlip => (x, height - 1 - y),
                Orientation::Transpose => (y, x),
                Orientation::Rotate90 => (y, height - 1 - x),
                Orientation::Rotate270 => (width - 1 - y, x),
                Orientation::Transverse => (width - 1 - y, height - 1 - x),
                Orientation::Normal | Orientation::Unknown => (x, y),
            };
            let source = (sy * width + sx) * 4;
            let target = (y * out_w + x) * 4;
            if source + 4 <= rgba.len() && target + 4 <= out.len() {
                out[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
            }
        }
    }
    (out_w, out_h, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_largest_embedded_jpeg_in_bytes() {
        let mut data = b"header".to_vec();
        data.extend_from_slice(&[0xff, 0xd8, 0xff, 1, 2, 0xff, 0xd9]);
        data.extend_from_slice(b"gap");
        data.extend_from_slice(&[0xff, 0xd8, 0xff, 3, 4, 5, 6, 0xff, 0xd9]);
        let found = largest_jpeg(&data).expect("jpeg");
        assert_eq!(found.len(), 9);
        assert!(largest_jpeg(b"no jpeg here").is_none());
    }

    #[test]
    fn raw_preview_decodes_the_embedded_jpeg() {
        let dir = tempfile::tempdir().expect("temp");
        let jpg = dir.path().join("embedded.jpg");
        let image = image::RgbImage::from_pixel(64, 32, image::Rgb([200, 10, 20]));
        image.save(&jpg).expect("save");
        let jpeg = std::fs::read(&jpg).expect("read");
        let mut raw = b"II*\0raw header".to_vec();
        raw.extend_from_slice(&jpeg);
        let raw_path = dir.path().join("shot.cr2");
        std::fs::write(&raw_path, &raw).expect("write");
        let (width, height, pixels) = preview(&raw_path, 16).expect("preview");
        assert!(width <= 16 && height <= 16);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
    }

    #[test]
    fn raw_without_a_jpeg_is_a_clean_error() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("empty.nef");
        std::fs::write(&path, b"nothing useful").expect("write");
        let (code, _) = preview(&path, 256).expect_err("error");
        assert_eq!(code, ErrorCode::Invalid);
    }

    #[test]
    fn a_bayer_pattern_demosaics_to_colour() {
        let cfa = rawler::CFA::new("RGGB");
        let mut values = vec![0.0f32; 16];
        for r in 0..4 {
            for c in 0..4 {
                values[r * 4 + c] = match cfa.color_at(r, c) {
                    0 => 0.9,
                    2 => 0.1,
                    _ => 0.5,
                };
            }
        }
        let rgb = demosaic_at(&values, 4, 4, &cfa, (0, 0, 4, 4), 1, 1);
        assert!((rgb[0] - 0.9).abs() < 0.01, "red: {}", rgb[0]);
        assert!((rgb[1] - 0.5).abs() < 0.01, "green: {}", rgb[1]);
        assert!((rgb[2] - 0.1).abs() < 0.01, "blue: {}", rgb[2]);
        let rgb = demosaic_at(&values, 4, 4, &cfa, (0, 0, 4, 4), 0, 0);
        assert!(rgb[0] > 0.8 && (rgb[1] - 0.5).abs() < 0.01 && (rgb[2] - 0.1).abs() < 0.01);
    }

    #[test]
    fn orientation_rotates_and_flips_pixels() {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // red, green
        ];
        let (w, h, out) = orient(2, 1, rgba, Orientation::Rotate90);
        assert_eq!((w, h), (1, 2));
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out[4..8], &[0, 255, 0, 255]);
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // red, green
        ];
        let (w, h, out) = orient(2, 1, rgba, Orientation::HorizontalFlip);
        assert_eq!((w, h), (2, 1));
        assert_eq!(&out[0..4], &[0, 255, 0, 255]);
    }
}
