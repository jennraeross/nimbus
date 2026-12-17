//! Video frame preview: asks `ffmpeg` for one scaled PNG frame and decodes it. When
//! `ffprobe` is in PATH, the frame is taken a little into the video and the caption
//! carries resolution and duration. When `ffmpeg` is not installed the helper reports
//! `Unavailable`, so the UI can say the preview is unavailable.

use std::path::Path;
use std::process::Command;

use crate::probe;
use crate::protocol::ErrorCode;

/// A decoded video frame and a short metadata line.
pub struct VideoPreview {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Straight RGBA pixels.
    pub rgba: Vec<u8>,
    /// Optional line such as "1920×1080 · 1:23".
    pub caption: Option<String>,
}

struct Metadata {
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<f64>,
}

fn metadata(path: &Path) -> Metadata {
    let mut meta = Metadata {
        width: None,
        height: None,
        duration: None,
    };
    let Some(output) = probe::ffprobe(
        path,
        &[
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ],
    ) else {
        return meta;
    };
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "width" => meta.width = value.parse::<u32>().ok().filter(|width| *width > 0),
            "height" => meta.height = value.parse::<u32>().ok().filter(|height| *height > 0),
            "duration" => {
                meta.duration = value
                    .parse::<f64>()
                    .ok()
                    .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            }
            _ => {}
        }
    }
    meta
}

/// Returns a scaled RGBA image and caption from a video.
pub fn preview(path: &Path, max: u32) -> Result<VideoPreview, (ErrorCode, String)> {
    let Some(ffmpeg) = probe::find_in_path("ffmpeg") else {
        return Err((
            ErrorCode::Unavailable,
            "Video frames need ffmpeg in PATH".into(),
        ));
    };
    let meta = metadata(path);
    let seek = meta
        .duration
        .map(|seconds| (seconds * 0.1).clamp(0.0, 5.0))
        .unwrap_or(0.0);
    let png = match frame(&ffmpeg, path, max, seek) {
        Some(bytes) => Some(bytes),
        None if seek > 0.0 => frame(&ffmpeg, path, max, 0.0),
        None => None,
    };
    let Some(png) = png else {
        return Err((ErrorCode::Invalid, "Could not decode a video frame".into()));
    };
    let (width, height, rgba) = crate::decode_image_capped(&png, max).map_err(|err| {
        (
            ErrorCode::Invalid,
            format!("Cannot decode the video frame: {err}"),
        )
    })?;
    let mut parts: Vec<String> = Vec::new();
    if let (Some(w), Some(h)) = (meta.width, meta.height) {
        parts.push(format!("{w}×{h}"));
    }
    if let Some(duration) = meta.duration.and_then(probe::duration_text) {
        parts.push(duration);
    }
    let caption = (!parts.is_empty()).then(|| parts.join(" · "));
    Ok(VideoPreview {
        width,
        height,
        rgba,
        caption,
    })
}

fn frame(ffmpeg: &Path, path: &Path, max: u32, seek: f64) -> Option<Vec<u8>> {
    let mut command = Command::new(ffmpeg);
    command.args(["-v", "error", "-nostdin"]);
    if seek > 0.0 {
        command.arg("-ss").arg(format!("{seek:.3}"));
    }
    command
        .arg("-i")
        .arg(path)
        .args(["-frames:v", "1"])
        .arg("-vf")
        .arg(format!(
            "scale={max}:{max}:force_original_aspect_ratio=decrease"
        ))
        .args(["-f", "image2pipe", "-vcodec", "png", "-"]);
    let output = command.output().ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    Some(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_video_file_is_a_clean_error() {
        let dir = tempfile::tempdir().expect("temp");
        let result = preview(&dir.path().join("missing.mp4"), 128);
        assert!(result.is_err());
    }
}
