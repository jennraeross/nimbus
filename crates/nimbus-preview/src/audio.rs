//! Audio metadata: ID3v2 tags and cover art for MP3, WAV header, FLAC STREAMINFO and
//! FLAC PICTURE blocks. When a field is missing and `ffprobe` is in PATH, ffprobe fills
//! in tags and duration for other containers (M4A, OGG, Opus, and more). Unknown files
//! still produce an empty metadata record so the UI can show an audio card.

use std::io::Read;
use std::path::Path;

use crate::probe;

const READ_LIMIT: usize = 8 * 1024 * 1024;

/// Tags, duration and optional cover art bytes read from an audio file.
pub struct AudioPreview {
    /// Parsed tags and duration.
    pub meta: AudioMeta,
    /// Raw cover art bytes (usually JPEG or PNG).
    pub art: Option<Vec<u8>>,
}

/// Tags and duration read from an audio file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioMeta {
    /// Track title.
    pub title: Option<String>,
    /// Artist.
    pub artist: Option<String>,
    /// Album.
    pub album: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: Option<u64>,
}

/// Reads the first part of `path`, parses its tags and cover art, and asks ffprobe for
/// missing fields.
pub fn preview(path: &Path) -> Result<AudioPreview, String> {
    let file = std::fs::File::open(path).map_err(|err| format!("Cannot open the file: {err}"))?;
    let mut bytes = Vec::new();
    file.take((READ_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Cannot read the file: {err}"))?;
    if bytes.len() > READ_LIMIT {
        bytes.truncate(READ_LIMIT);
    }
    let (mut meta, art) = parse_all(&bytes);
    if meta.title.is_none()
        || meta.artist.is_none()
        || meta.album.is_none()
        || meta.duration_ms.is_none()
    {
        fill_from_ffprobe(path, &mut meta);
    }
    Ok(AudioPreview {
        meta,
        art: art.map(|bytes| bytes.to_vec()),
    })
}

/// Reads tags and duration only (used by tests and callers that do not need art).
pub fn metadata(path: &Path) -> Result<AudioMeta, String> {
    preview(path).map(|preview| preview.meta)
}

/// Parses tags from the start of an audio file.
pub fn parse(bytes: &[u8]) -> AudioMeta {
    parse_all(bytes).0
}

fn parse_all(bytes: &[u8]) -> (AudioMeta, Option<&[u8]>) {
    if bytes.starts_with(b"ID3") {
        return parse_id3(bytes);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WAVE" {
        return (parse_wav(bytes), None);
    }
    if bytes.starts_with(b"fLaC") {
        return parse_flac(bytes);
    }
    (AudioMeta::default(), None)
}

fn fill_from_ffprobe(path: &Path, meta: &mut AudioMeta) {
    let Some(output) = probe::ffprobe(
        path,
        &[
            "-show_entries",
            "format=duration:format_tags=title,artist,album",
            "-of",
            "default=noprint_wrappers=1",
        ],
    ) else {
        return;
    };
    for line in output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value == "N/A" {
            continue;
        }
        match key.trim().to_ascii_lowercase().as_str() {
            "duration" => {
                if meta.duration_ms.is_none()
                    && let Ok(seconds) = value.parse::<f64>()
                    && seconds.is_finite()
                    && seconds >= 0.0
                {
                    meta.duration_ms = Some((seconds * 1000.0).round() as u64);
                }
            }
            "tag:title" if meta.title.is_none() => meta.title = Some(value.to_string()),
            "tag:artist" if meta.artist.is_none() => meta.artist = Some(value.to_string()),
            "tag:album" if meta.album.is_none() => meta.album = Some(value.to_string()),
            _ => {}
        }
    }
}

fn parse_id3(bytes: &[u8]) -> (AudioMeta, Option<&[u8]>) {
    let mut meta = AudioMeta::default();
    let mut art = None;
    if bytes.len() < 10 {
        return (meta, art);
    }
    let version = bytes[3];
    let flags = bytes[5];
    let Some(tag_size) = syncsafe(&bytes[6..10]) else {
        return (meta, art);
    };
    let tag_end = (10 + tag_size).min(bytes.len());
    let mut pos = 10usize;
    if flags & 0x40 != 0 && pos + 4 <= tag_end {
        let Some(ext_size) = syncsafe(&bytes[pos..pos + 4]) else {
            return (meta, art);
        };
        pos += 4 + ext_size;
    }
    while pos + 10 <= tag_end {
        let id = &bytes[pos..pos + 4];
        if id[0] == 0 {
            break;
        }
        let size = if version >= 4 {
            syncsafe(&bytes[pos + 4..pos + 8])
        } else {
            Some(u32::from_be_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]) as usize)
        };
        let Some(size) = size else {
            break;
        };
        let data_start = pos + 10;
        let data_end = data_start.saturating_add(size).min(tag_end);
        let data = &bytes[data_start..data_end];
        match id {
            b"APIC" => {
                if art.is_none() {
                    art = apic_image(data);
                }
            }
            _ => {
                let text = decode_text_frame(data);
                match id {
                    b"TIT2" => meta.title = text,
                    b"TPE1" => meta.artist = text,
                    b"TALB" => meta.album = text,
                    _ => {}
                }
            }
        }
        pos = data_start.saturating_add(size);
        if size == 0 {
            break;
        }
    }
    (meta, art)
}

/// Finds the image bytes inside an ID3 APIC frame.
fn apic_image(data: &[u8]) -> Option<&[u8]> {
    let (&encoding, mut rest) = data.split_first()?;
    let mime_end = rest.iter().position(|byte| *byte == 0)?;
    rest = &rest[mime_end + 1..];
    if rest.is_empty() {
        return None;
    }
    rest = &rest[1..]; // Picture type.
    let description_end = match encoding {
        1 | 2 => rest
            .as_chunks::<2>()
            .0
            .iter()
            .position(|pair| pair[0] == 0 && pair[1] == 0)
            .map(|index| (index + 1) * 2),
        _ => rest
            .iter()
            .position(|byte| *byte == 0)
            .map(|index| index + 1),
    }?;
    rest = &rest[description_end..];
    (!rest.is_empty()).then_some(rest)
}

fn syncsafe(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 4 || bytes[..4].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    Some(
        (usize::from(bytes[0]) << 21)
            | (usize::from(bytes[1]) << 14)
            | (usize::from(bytes[2]) << 7)
            | usize::from(bytes[3]),
    )
}

fn decode_text_frame(data: &[u8]) -> Option<String> {
    let (&encoding, rest) = data.split_first()?;
    let text = match encoding {
        0 | 3 => String::from_utf8_lossy(rest).into_owned(),
        1 => {
            if rest.len() >= 2 && rest[0] == 0xfe && rest[1] == 0xff {
                utf16(&rest[2..], true)
            } else if rest.len() >= 2 && rest[0] == 0xff && rest[1] == 0xfe {
                utf16(&rest[2..], false)
            } else {
                utf16(rest, true)
            }
        }
        2 => utf16(rest, true),
        _ => return None,
    };
    let trimmed = text.trim_matches('\0').trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn utf16(bytes: &[u8], big_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if big_endian {
                u16::from_be_bytes([pair[0], pair[1]])
            } else {
                u16::from_le_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16_lossy(&units)
}

fn parse_wav(bytes: &[u8]) -> AudioMeta {
    let mut meta = AudioMeta::default();
    let mut pos = 12usize;
    let mut byte_rate = 0u64;
    let mut data_size = 0u64;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = pos + 8;
        if id == b"fmt " && body + 12 <= bytes.len() {
            byte_rate = u32::from_le_bytes([
                bytes[body + 8],
                bytes[body + 9],
                bytes[body + 10],
                bytes[body + 11],
            ]) as u64;
        } else if id == b"data" {
            data_size = size as u64;
            break;
        }
        pos = body.saturating_add(size).saturating_add(size & 1);
    }
    if byte_rate > 0 && data_size > 0 {
        meta.duration_ms = Some(data_size.saturating_mul(1000) / byte_rate);
    }
    meta
}

fn parse_flac(bytes: &[u8]) -> (AudioMeta, Option<&[u8]>) {
    let mut meta = AudioMeta::default();
    let mut art = None;
    let mut pos = 4usize;
    while pos + 4 <= bytes.len() {
        let header = bytes[pos];
        let last = header & 0x80 != 0;
        let kind = header & 0x7f;
        let length = u32::from_be_bytes([
            bytes[pos + 1],
            bytes[pos + 2],
            bytes[pos + 3],
            bytes[pos + 4],
        ]) as usize;
        let body_start = pos + 4;
        let body_end = body_start.saturating_add(length).min(bytes.len());
        let body = &bytes[body_start..body_end];
        match kind {
            0 if body.len() >= 18 => {
                let packed = u64::from_be_bytes([
                    body[10], body[11], body[12], body[13], body[14], body[15], body[16], body[17],
                ]);
                let sample_rate = (packed >> 44) & 0x000f_ffff;
                let total_samples = packed & 0x0000_000f_ffff_ffff;
                if sample_rate > 0 && total_samples > 0 {
                    meta.duration_ms = Some(total_samples.saturating_mul(1000) / sample_rate);
                }
            }
            6 if art.is_none() => art = flac_picture(body),
            _ => {}
        }
        pos = body_end;
        if last {
            break;
        }
    }
    (meta, art)
}

/// Finds the image bytes inside a FLAC PICTURE metadata block.
fn flac_picture(block: &[u8]) -> Option<&[u8]> {
    let mut at = 4usize; // Picture type, then MIME length.
    let mime_len = be_u32(block, at)? as usize;
    at = at.checked_add(4)?.checked_add(mime_len)?;
    let desc_len = be_u32(block, at)? as usize;
    at = at.checked_add(4)?.checked_add(desc_len)?.checked_add(16)?;
    let data_len = be_u32(block, at)? as usize;
    at = at.checked_add(4)?;
    let end = at.checked_add(data_len)?;
    block.get(at..end)
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let value = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([value[0], value[1], value[2], value[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id3_tags_are_decoded() {
        let mut bytes = b"ID3\x03\x00\x00\x00\x00\x00\x2b".to_vec();
        bytes.extend_from_slice(b"TIT2");
        bytes.extend_from_slice(&[0, 0, 0, 6, 0, 0]);
        bytes.extend_from_slice(b"\x00Song!");
        bytes.extend_from_slice(b"TPE1");
        bytes.extend_from_slice(&[0, 0, 0, 5, 0, 0]);
        bytes.extend_from_slice(b"\x00Band");
        let meta = parse(&bytes);
        assert_eq!(meta.title.as_deref(), Some("Song!"));
        assert_eq!(meta.artist.as_deref(), Some("Band"));
    }

    #[test]
    fn wav_duration_comes_from_the_data_chunk() {
        let mut bytes = b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec();
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&[1, 0, 2, 0]);
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&176400u32.to_le_bytes());
        bytes.extend_from_slice(&[4, 0, 16, 0]);
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&352800u32.to_le_bytes());
        let meta = parse(&bytes);
        assert_eq!(meta.duration_ms, Some(2000));
    }

    #[test]
    fn unknown_files_have_empty_metadata() {
        assert_eq!(parse(b"random bytes"), AudioMeta::default());
    }

    #[test]
    fn a_missing_audio_file_is_an_error() {
        let dir = tempfile::tempdir().expect("temp");
        assert!(metadata(&dir.path().join("missing.mp3")).is_err());
    }
}
