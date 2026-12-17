//! Embedded previews inside camera RAW and JPEG files.
//!
//! A RAW file often carries one or more JPEG previews. Reading the 256 KiB head and
//! walking the TIFF/EXIF directories finds the preview byte ranges; only the smallest
//! preview that covers the requested size is read. A streaming scan is the fallback
//! when a RAW file keeps its directory outside the head. JPEG files are checked for
//! EXIF thumbnails and MPF secondary images before falling back to the main image.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const HEAD_LIMIT: usize = 256 * 1024;
const HEADER_LIMIT: usize = 128 * 1024;
const SCAN_CHUNK: usize = 1024 * 1024;
const SCAN_LIMIT: u64 = 64 * 1024 * 1024;
const READ_LIMIT: usize = 64 * 1024 * 1024;

/// Returns a preview from an embedded JPEG in a RAW file, scaled to fit `max`.
/// `None` when the file has no embedded JPEG that covers `max`.
pub fn raw_preview(path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (head, file_len, _) = read_head(path)?;
    let mut candidates = Vec::new();
    let mut orientation = 1u16;
    for tiff_start in tiff_starts(&head) {
        let parsed = parse_tiff(&head, tiff_start);
        if orientation == 1 && parsed.orientation != 1 {
            orientation = parsed.orientation;
        }
        candidates.extend(parsed.candidates);
    }
    let mut chosen = choose_candidate(path, file_len, &candidates, max, false);
    if chosen.is_none() {
        let scanned = scan_jpegs(path);
        chosen = choose_candidate(path, file_len, &scanned, max, false);
    }
    let (offset, len) = chosen?;
    decode_range(path, offset, len, max, orientation)
}

/// Returns a preview from an EXIF thumbnail or an MPF secondary image in a JPEG file,
/// scaled to fit `max`. `None` when there is no embedded preview that covers `max`.
pub fn jpeg_preview(path: &Path, max: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (head, file_len, _) = read_head(path)?;
    if head.len() < 4 || head[0] != 0xff || head[1] != 0xd8 {
        return None;
    }
    let (candidates, orientation) = jpeg_candidates(&head);
    let (offset, len) = choose_candidate(path, file_len, &candidates, max, true)?;
    decode_range(path, offset, len, max, orientation)
}

fn read_head(path: &Path) -> Option<(Vec<u8>, u64, File)> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let count = len.min(HEAD_LIMIT as u64) as usize;
    let mut head = vec![0u8; count];
    file.read_exact(&mut head).ok()?;
    Some((head, len, file))
}

fn is_tiff_magic(head: &[u8], at: usize) -> bool {
    matches!(head.get(at..at + 4), Some(b"II*\0") | Some(b"MM\0*"))
}

fn tiff_starts(head: &[u8]) -> Vec<usize> {
    if head.len() < 8 {
        return Vec::new();
    }
    if is_tiff_magic(head, 0) {
        return vec![0];
    }
    let mut starts = Vec::new();
    for at in 0..head.len().saturating_sub(7) {
        if is_tiff_magic(head, at) {
            starts.push(at);
            if starts.len() >= 8 {
                break;
            }
        }
    }
    starts
}

fn get_u16(data: &[u8], at: usize, little: bool) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(if little {
        u16::from_le_bytes([bytes[0], bytes[1]])
    } else {
        u16::from_be_bytes([bytes[0], bytes[1]])
    })
}

fn get_u32(data: &[u8], at: usize, little: bool) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(if little {
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    } else {
        u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    })
}

struct ParsedTiff {
    orientation: u16,
    candidates: Vec<(u64, u64)>,
}

fn parse_tiff(head: &[u8], tiff_start: usize) -> ParsedTiff {
    let mut result = ParsedTiff {
        orientation: 1,
        candidates: Vec::new(),
    };
    let Some(order) = head.get(tiff_start..tiff_start + 2) else {
        return result;
    };
    let little = match order {
        b"II" => true,
        b"MM" => false,
        _ => return result,
    };
    if get_u16(head, tiff_start + 2, little) != Some(42) {
        return result;
    }
    let Some(ifd0) = get_u32(head, tiff_start + 4, little) else {
        return result;
    };
    let mut parser = TiffParser {
        head,
        tiff_start,
        little,
        visited: HashSet::new(),
        orientation: 1,
        candidates: Vec::new(),
    };
    parser.walk(ifd0, 0, true);
    result.orientation = parser.orientation;
    result.candidates = parser.candidates;
    result
}

struct TiffParser<'a> {
    head: &'a [u8],
    tiff_start: usize,
    little: bool,
    visited: HashSet<usize>,
    orientation: u16,
    candidates: Vec<(u64, u64)>,
}

impl TiffParser<'_> {
    fn entry_data(&self, entry: usize, ty: u16, count: u32) -> Option<&[u8]> {
        let size = match ty {
            1 | 2 | 6 | 7 => 1usize,
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        let total = size.checked_mul(usize::try_from(count).ok()?)?;
        if total <= 4 {
            return self.head.get(entry + 8..entry + 8 + total);
        }
        let offset = get_u32(self.head, entry + 8, self.little)? as usize;
        let start = self.tiff_start.checked_add(offset)?;
        self.head.get(start..start.checked_add(total)?)
    }

    fn entry_u32(&self, entry: usize, ty: u16, count: u32) -> Option<u32> {
        let data = self.entry_data(entry, ty, count)?;
        value_u32(self.little, ty, data)
    }

    fn walk(&mut self, ifd: u32, depth: usize, first: bool) {
        if depth > 4 || ifd == 0 || self.visited.len() >= 24 {
            return;
        }
        let relative = ifd as usize;
        if !self.visited.insert(relative) {
            return;
        }
        let Some(at) = self.tiff_start.checked_add(relative) else {
            return;
        };
        if at + 2 > self.head.len() {
            return;
        }
        let Some(count) = get_u16(self.head, at, self.little).map(usize::from) else {
            return;
        };
        if count > 512 {
            return;
        }
        let Some(table_end) = at
            .checked_add(2)
            .and_then(|value| value.checked_add(count * 12))
            .and_then(|value| value.checked_add(4))
        else {
            return;
        };
        if table_end > self.head.len() {
            return;
        }
        let mut jpeg_offset = None;
        let mut jpeg_len = None;
        let mut strip_offset = None;
        let mut strip_len = None;
        let mut compression = None;
        let mut sub_ifds: Vec<u32> = Vec::new();
        let mut exif_ifd = None;
        for index in 0..count {
            let entry = at + 2 + index * 12;
            let Some(tag) = get_u16(self.head, entry, self.little) else {
                continue;
            };
            let Some(ty) = get_u16(self.head, entry + 2, self.little) else {
                continue;
            };
            let Some(tag_count) = get_u32(self.head, entry + 4, self.little) else {
                continue;
            };
            match tag {
                0x0112 if tag_count >= 1 => {
                    if let Some(data) = self.entry_data(entry, ty, tag_count)
                        && let Some(value) = value_u32(self.little, ty, data)
                        && self.orientation == 1
                    {
                        self.orientation = (value & 0xffff) as u16;
                    }
                }
                0x0111 if tag_count >= 1 => {
                    strip_offset = self.entry_u32(entry, ty, tag_count);
                }
                0x0117 if tag_count >= 1 => {
                    strip_len = self.entry_u32(entry, ty, tag_count);
                }
                0x0103 if tag_count >= 1 => {
                    compression = self.entry_u32(entry, ty, tag_count);
                }
                0x0201 if tag_count >= 1 => {
                    jpeg_offset = self.entry_u32(entry, ty, tag_count);
                }
                0x0202 if tag_count >= 1 => {
                    jpeg_len = self.entry_u32(entry, ty, tag_count);
                }
                0x014a => {
                    if let Some(data) = self.entry_data(entry, ty, tag_count) {
                        for chunk in data.as_chunks::<4>().0 {
                            if let Some(offset) = value_u32(self.little, 4, chunk) {
                                sub_ifds.push(offset);
                            }
                        }
                    }
                }
                0x8769 if tag_count >= 1 => {
                    exif_ifd = self.entry_u32(entry, ty, tag_count);
                }
                0xb002 => {
                    if let Some(data) = self.entry_data(entry, ty, tag_count) {
                        let mut found = Vec::new();
                        for chunk in data.as_chunks::<16>().0 {
                            let size = value_u32(self.little, 4, &chunk[4..8]).unwrap_or(0);
                            let offset = value_u32(self.little, 4, &chunk[8..12]).unwrap_or(0);
                            if size > 0 && offset > 0 {
                                found.push((
                                    self.tiff_start as u64 + u64::from(offset),
                                    u64::from(size),
                                ));
                            }
                        }
                        self.candidates.extend(found);
                    }
                }
                _ => {}
            }
        }
        if let (Some(offset), Some(len)) = (jpeg_offset, jpeg_len)
            && offset > 0
            && len > 0
        {
            self.candidates
                .push((self.tiff_start as u64 + u64::from(offset), u64::from(len)));
        }
        if let (Some(offset), Some(len), Some(compression)) = (strip_offset, strip_len, compression)
            && offset > 0
            && len > 0
            && matches!(compression, 6 | 7)
        {
            self.candidates
                .push((self.tiff_start as u64 + u64::from(offset), u64::from(len)));
        }
        for sub in sub_ifds {
            self.walk(sub, depth + 1, false);
        }
        if let Some(exif) = exif_ifd {
            self.walk(exif, depth + 1, false);
        }
        if first
            && let Some(next) = get_u32(self.head, at + 2 + count * 12, self.little)
            && next != 0
        {
            self.walk(next, depth + 1, false);
        }
    }
}

fn value_u32(little: bool, ty: u16, data: &[u8]) -> Option<u32> {
    match ty {
        1 | 7 => data.first().map(|value| u32::from(*value)),
        3 => get_u16(data, 0, little).map(u32::from),
        4 | 9 => get_u32(data, 0, little),
        _ => None,
    }
}

fn jpeg_candidates(head: &[u8]) -> (Vec<(u64, u64)>, u16) {
    let mut candidates = Vec::new();
    let mut orientation = 1u16;
    let mut pos = 2usize;
    while pos + 3 <= head.len() {
        if head[pos] != 0xff {
            break;
        }
        while pos < head.len() && head[pos] == 0xff {
            pos += 1;
        }
        if pos >= head.len() {
            break;
        }
        let marker = head[pos];
        pos += 1;
        if marker == 0xda || marker == 0xd9 {
            break;
        }
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if pos + 2 > head.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([head[pos], head[pos + 1]]));
        if seg_len < 2 {
            break;
        }
        let data_start = pos + 2;
        let Some(data_end) = pos.checked_add(seg_len) else {
            break;
        };
        if data_end > head.len() {
            break;
        }
        if marker == 0xe1
            && data_end - data_start >= 6
            && &head[data_start..data_start + 6] == b"Exif\0\0"
        {
            let tiff_start = data_start + 6;
            if tiff_start + 8 <= head.len() {
                let parsed = parse_tiff(head, tiff_start);
                if orientation == 1 && parsed.orientation != 1 {
                    orientation = parsed.orientation;
                }
                candidates.extend(parsed.candidates);
            }
        } else if marker == 0xe2
            && data_end - data_start >= 4
            && &head[data_start..data_start + 4] == b"MPF\0"
        {
            let tiff_start = data_start + 4;
            if tiff_start + 8 <= head.len() {
                let parsed = parse_tiff(head, tiff_start);
                candidates.extend(parsed.candidates);
            }
        }
        pos = data_end;
    }
    (candidates, orientation)
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xff {
            pos += 1;
            continue;
        }
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xd8 || marker == 0xd9 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if marker == 0xda {
            break;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 {
            break;
        }
        if matches!(marker, 0xc0..=0xcf) && marker != 0xc4 && marker != 0xc8 && marker != 0xcc {
            if pos + 7 > bytes.len() {
                break;
            }
            let height = u32::from(u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]));
            let width = u32::from(u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]));
            if width > 0 && height > 0 {
                return Some((width, height));
            }
            return None;
        }
        pos = pos.checked_add(seg_len)?;
    }
    None
}

fn choose_candidate(
    path: &Path,
    file_len: u64,
    candidates: &[(u64, u64)],
    max: u32,
    skip_primary: bool,
) -> Option<(u64, u64)> {
    let max = max.clamp(16, 2048);
    let mut file = File::open(path).ok()?;
    let mut seen = HashSet::new();
    let mut eligible: Vec<(u64, u64, u32, u32)> = Vec::new();
    for &(offset, len) in candidates {
        if !seen.insert((offset, len)) {
            continue;
        }
        if skip_primary && offset == 0 {
            continue;
        }
        if len < 4
            || len > READ_LIMIT as u64
            || offset.checked_add(len).is_none_or(|end| end > file_len)
        {
            continue;
        }
        let header_len = usize::try_from(len.min(HEADER_LIMIT as u64)).ok()?;
        if file.seek(SeekFrom::Start(offset)).is_err() {
            continue;
        }
        let mut header = vec![0u8; header_len];
        if file.read_exact(&mut header).is_err() {
            continue;
        }
        if !header.starts_with(&[0xff, 0xd8, 0xff]) {
            continue;
        }
        let Some((width, height)) = jpeg_dimensions(&header) else {
            continue;
        };
        if width > 16384 || height > 16384 || width == 0 || height == 0 {
            continue;
        }
        if width.max(height) >= max {
            eligible.push((offset, len, width, height));
        }
    }
    eligible.sort_by_key(|&(_, len, width, height)| {
        (width.max(height), u64::from(width) * u64::from(height), len)
    });
    eligible.first().map(|&(offset, len, _, _)| (offset, len))
}

fn decode_range(
    path: &Path,
    offset: u64,
    len: u64,
    max: u32,
    orientation: u16,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = vec![0u8; usize::try_from(len).ok()?];
    file.read_exact(&mut bytes).ok()?;
    let (width, height, rgba) = crate::decode_image_capped(&bytes, max).ok()?;
    Some(apply_orientation(width, height, rgba, orientation))
}

fn apply_orientation(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    orientation: u16,
) -> (u32, u32, Vec<u8>) {
    if !(2..=8).contains(&orientation) || width == 0 || height == 0 {
        return (width, height, rgba);
    }
    let swapped = orientation >= 5;
    let (out_w, out_h) = if swapped {
        (height as usize, width as usize)
    } else {
        (width as usize, height as usize)
    };
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0u8; rgba.len()];
    for y in 0..out_h {
        for x in 0..out_w {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            let source = (sy * w + sx) * 4;
            let target = (y * out_w + x) * 4;
            if source + 4 <= rgba.len() && target + 4 <= out.len() {
                out[target..target + 4].copy_from_slice(&rgba[source..source + 4]);
            }
        }
    }
    (out_w as u32, out_h as u32, out)
}

/// Streams through the file in chunks looking for complete JPEG SOI/EOI ranges.
fn scan_jpegs(path: &Path) -> Vec<(u64, u64)> {
    let mut ranges = Vec::new();
    let Ok(file) = File::open(path) else {
        return ranges;
    };
    let mut reader = std::io::BufReader::new(file).take(SCAN_LIMIT);
    let mut buffer = vec![0u8; SCAN_CHUNK];
    let mut offset = 0u64;
    let mut previous_two: Option<u8> = None;
    let mut previous_one: Option<u8> = None;
    let mut start: Option<u64> = None;
    while let Ok(read) = reader.read(&mut buffer) {
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if start.is_none()
                && previous_two == Some(0xff)
                && previous_one == Some(0xd8)
                && byte == 0xff
            {
                start = Some(offset.saturating_sub(2));
            }
            if start.is_some()
                && previous_one == Some(0xff)
                && byte == 0xd9
                && let Some(begin) = start.take()
            {
                let len = offset.saturating_sub(begin) + 1;
                if len >= 4 {
                    ranges.push((begin, len));
                    if ranges.len() >= 64 {
                        return ranges;
                    }
                }
            }
            previous_two = previous_one;
            previous_one = Some(byte);
            offset += 1;
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let pixels = [rgb[0], rgb[1], rgb[2]].repeat((width * height) as usize);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
        encoder
            .encode(&pixels, width, height, image::ExtendedColorType::Rgb8)
            .expect("encode");
        out
    }

    fn raw_with_tiff_preview(preview: &[u8], orientation: u16) -> Vec<u8> {
        let preview_offset = 8 + 2 + 3 * 12 + 4;
        let mut data = Vec::new();
        data.extend_from_slice(b"II*\0");
        data.extend_from_slice(&8u32.to_le_bytes());
        data.extend_from_slice(&3u16.to_le_bytes());
        // Orientation (SHORT, count 1).
        data.extend_from_slice(&0x0112u16.to_le_bytes());
        data.extend_from_slice(&3u16.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&orientation.to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        // JPEGInterchangeFormat (LONG, count 1).
        data.extend_from_slice(&0x0201u16.to_le_bytes());
        data.extend_from_slice(&4u16.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&(preview_offset as u32).to_le_bytes());
        // JPEGInterchangeFormatLength (LONG, count 1).
        data.extend_from_slice(&0x0202u16.to_le_bytes());
        data.extend_from_slice(&4u16.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&(preview.len() as u32).to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(data.len(), preview_offset);
        data.extend_from_slice(preview);
        data
    }

    #[test]
    fn raw_preview_reads_only_the_embedded_jpeg_range() {
        let dir = tempfile::tempdir().expect("temp");
        let preview = jpeg(32, 16, [200, 10, 20]);
        let mut raw = raw_with_tiff_preview(&preview, 1);
        // Trailing bytes outside the preview range must not be needed.
        raw.extend_from_slice(&vec![0u8; 128 * 1024]);
        let path = dir.path().join("shot.dng");
        std::fs::write(&path, &raw).expect("write");
        let (width, height, pixels) = raw_preview(&path, 16).expect("preview");
        assert_eq!((width, height), (16, 8));
        assert_eq!(pixels.len(), 16 * 8 * 4);
        assert!(pixels[0] > 150 && pixels[1] < 80);
    }

    #[test]
    fn raw_preview_applies_orientation_from_the_tiff() {
        let dir = tempfile::tempdir().expect("temp");
        let preview = jpeg(32, 16, [10, 200, 20]);
        let raw = raw_with_tiff_preview(&preview, 6);
        let path = dir.path().join("rotated.dng");
        std::fs::write(&path, &raw).expect("write");
        let (width, height, _) = raw_preview(&path, 32).expect("preview");
        assert_eq!((width, height), (16, 32));
    }

    #[test]
    fn jpeg_preview_uses_an_mpf_secondary_image() {
        let dir = tempfile::tempdir().expect("temp");
        let main = jpeg(96, 64, [180, 180, 180]);
        let preview = jpeg(40, 20, [20, 30, 220]);
        let payload_len = 4 + 8 + 2 + 3 * 12 + 4 + 2 * 16;
        let seg_len = 2 + payload_len;
        let inserted = 2 + 2 + payload_len;
        let tiff_start = 2 + 2 + 2 + 4;
        let secondary_offset = inserted + main.len() - tiff_start;
        let mut payload = Vec::new();
        payload.extend_from_slice(b"MPF\0");
        payload.extend_from_slice(b"II*\0");
        payload.extend_from_slice(&8u32.to_le_bytes());
        payload.extend_from_slice(&3u16.to_le_bytes());
        // MPFVersion (UNDEFINED, count 4).
        payload.extend_from_slice(&0xb000u16.to_le_bytes());
        payload.extend_from_slice(&7u16.to_le_bytes());
        payload.extend_from_slice(&4u32.to_le_bytes());
        payload.extend_from_slice(b"0100");
        // NumberOfImages (LONG, count 1).
        payload.extend_from_slice(&0xb001u16.to_le_bytes());
        payload.extend_from_slice(&4u16.to_le_bytes());
        payload.extend_from_slice(&1u32.to_le_bytes());
        payload.extend_from_slice(&2u32.to_le_bytes());
        // MPEntry (UNDEFINED, count 32, offset 50).
        payload.extend_from_slice(&0xb002u16.to_le_bytes());
        payload.extend_from_slice(&7u16.to_le_bytes());
        payload.extend_from_slice(&32u32.to_le_bytes());
        payload.extend_from_slice(&50u32.to_le_bytes());
        payload.extend_from_slice(&0u32.to_le_bytes());
        let mut entry = Vec::new();
        // Primary image entry: offset 0.
        entry.extend_from_slice(&0x0003_0000u32.to_le_bytes());
        entry.extend_from_slice(&(main.len() as u32).to_le_bytes());
        entry.extend_from_slice(&0u32.to_le_bytes());
        entry.extend_from_slice(&[0, 0, 0, 0]);
        // Secondary image entry.
        entry.extend_from_slice(&0x0000_0000u32.to_le_bytes());
        entry.extend_from_slice(&(preview.len() as u32).to_le_bytes());
        entry.extend_from_slice(&(secondary_offset as u32).to_le_bytes());
        entry.extend_from_slice(&[0, 0, 0, 0]);
        payload.extend_from_slice(&entry);
        assert_eq!(payload.len(), payload_len);
        let mut file = Vec::new();
        file.extend_from_slice(&main[..2]);
        file.extend_from_slice(&[0xff, 0xe2]);
        file.extend_from_slice(&(seg_len as u16).to_be_bytes());
        file.extend_from_slice(&payload);
        file.extend_from_slice(&main[2..]);
        assert_eq!(file.len(), inserted + main.len());
        file.extend_from_slice(&preview);
        let path = dir.path().join("photo.jpg");
        std::fs::write(&path, &file).expect("write");
        let (width, height, pixels) = jpeg_preview(&path, 20).expect("preview");
        assert_eq!((width, height), (20, 10));
        // The secondary image is blue, not the gray main image.
        assert!(pixels[2] > 150 && pixels[0] < 80);
    }

    #[test]
    fn jpeg_preview_falls_back_when_no_preview_covers_the_size() {
        let dir = tempfile::tempdir().expect("temp");
        let main = jpeg(96, 64, [100, 100, 100]);
        let path = dir.path().join("plain.jpg");
        std::fs::write(&path, &main).expect("write");
        assert!(jpeg_preview(&path, 192).is_none());
    }

    #[test]
    fn a_raw_file_without_directories_is_scanned() {
        let dir = tempfile::tempdir().expect("temp");
        let preview = jpeg(64, 32, [30, 80, 200]);
        let mut raw = b"II*\0raw header".to_vec();
        raw.extend_from_slice(&preview);
        let path = dir.path().join("scan.nef");
        std::fs::write(&path, &raw).expect("write");
        let (width, height, _) = raw_preview(&path, 16).expect("streamed preview");
        assert_eq!((width, height), (16, 8));
    }
}
