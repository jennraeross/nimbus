//! PDF previews through `craft-pdf`: one page is rendered per request with the bounded Hayro
//! rasterizer, within a pixel budget. If page 0 fails, a small text extractor (plain or Flate
//! content streams) still gives a readable fallback. File sizes and stream lengths are always
//! bounded.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use craft_pdf::interpret::InterpreterSettings;
use craft_pdf::raster::{self, Error as RasterError, Options, RenderCache};
use craft_pdf::syntax::Pdf;
use flate2::read::ZlibDecoder;

const READ_LIMIT: usize = 32 * 1024 * 1024;
const STREAM_LIMIT: usize = 4 * 1024 * 1024;
const TEXT_LIMIT: usize = 64 * 1024;
const STREAM_COUNT_LIMIT: usize = 400;
/// Most pages the app renders for one document.
pub const MAX_PAGES: usize = 100;
/// Raw RGBA byte budget for one page; keeps each response small and fast to decode.
const PAGE_BYTES_BUDGET: usize = 5 * 1024 * 1024;

/// One rendered PDF page.
pub struct Page {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Straight RGBA pixels.
    pub rgba: Vec<u8>,
}

/// What a PDF preview produced.
pub enum Preview {
    /// One rendered page and the total page count in the document.
    Page {
        /// The rendered page.
        page: Page,
        /// All pages in the document.
        total: usize,
    },
    /// Extracted text, used when page 0 cannot be rendered.
    Text(String),
}

/// One PDF file read and parsed once, so later page requests skip the read and the
/// document parse.
pub struct Document {
    bytes: Arc<Vec<u8>>,
    pdf: Option<Pdf>,
    open_error: Option<String>,
}

impl Document {
    /// Opens `path` within the 32 MiB cap and parses it when possible.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let bytes = read_file(path)?;
        Self::from_bytes(bytes)
    }

    /// Parses `bytes`. Malformed files keep the open error for a text fallback.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() {
            return Err("The PDF is empty".into());
        }
        if find(&bytes[..bytes.len().min(1024)], b"%PDF-").is_none() {
            return Err("Not a valid PDF file".into());
        }
        let bytes = Arc::new(bytes);
        match craft_pdf::open(bytes.clone(), None) {
            Ok(pdf) => Ok(Document {
                bytes,
                pdf: Some(pdf),
                open_error: None,
            }),
            Err(err) => Ok(Document {
                bytes,
                pdf: None,
                open_error: Some(format!("Cannot open the PDF: {err}")),
            }),
        }
    }

    /// Renders page `index` to fit `max` pixels on the long edge, within the page pixel
    /// budget. Page 0 falls back to text when rendering fails.
    pub fn preview_page(&mut self, max: u32, index: usize) -> Result<Preview, String> {
        let rendered = self.pdf.as_ref().map(|pdf| render_page(pdf, max, index));
        let mut render_error = self.open_error.clone();
        match rendered {
            Some(Ok(preview)) => return Ok(preview),
            Some(Err(err)) => {
                if err.discard {
                    self.pdf = None;
                }
                render_error = Some(err.message);
            }
            None => {}
        }
        if index == 0
            && let Ok(text) = parse(&self.bytes)
        {
            return Ok(Preview::Text(text));
        }
        Err(render_error.unwrap_or_else(|| "Cannot open the PDF".into()))
    }
}

/// Reads `path` and renders page `index` to fit `max` pixels on the long edge, within the
/// page pixel budget. Page 0 falls back to text when rendering fails.
pub fn preview_page(path: &Path, max: u32, index: usize) -> Result<Preview, String> {
    let mut document = Document::from_file(path)?;
    document.preview_page(max, index)
}

/// Like [`preview_page`], but uses PDF bytes already read by the caller. This lets one
/// helper process render every page of a document without reading the file again.
pub fn preview_page_bytes(bytes: &[u8], max: u32, index: usize) -> Result<Preview, String> {
    let mut document = Document::from_bytes(bytes.to_vec())?;
    document.preview_page(max, index)
}

/// Reads a PDF file within the 32 MiB cap.
pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|err| format!("Cannot open the PDF: {err}"))?;
    let mut bytes = Vec::new();
    file.take((READ_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Cannot read the PDF: {err}"))?;
    if bytes.is_empty() {
        return Err("The PDF is empty".into());
    }
    if bytes.len() > READ_LIMIT {
        bytes.truncate(READ_LIMIT);
    }
    Ok(bytes)
}

struct RenderFailure {
    message: String,
    discard: bool,
}

impl RenderFailure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            discard: false,
        }
    }
}

/// Renders one page through craft-pdf's bounded rasterizer.
fn render_page(pdf: &Pdf, max: u32, index: usize) -> Result<Preview, RenderFailure> {
    let pages = pdf.pages();
    let count = pages.len();
    if count == 0 {
        return Err(RenderFailure::new("This PDF has no readable pages"));
    }
    let Some(page) = pages.get(index) else {
        return Err(RenderFailure::new(format!(
            "This PDF has no page {}",
            index + 1
        )));
    };
    let (width, height) = page.render_dimensions();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(RenderFailure::new("This PDF has no readable pages"));
    }
    let edge_scale = max as f32 / width.max(height);
    // Keep one page within the pixel budget by scaling it down when needed.
    let area = 4.0 * f64::from(width) * f64::from(height);
    let area_scale = (PAGE_BYTES_BUDGET as f64 / area).sqrt() as f32;
    let scale = edge_scale.min(area_scale).min(8.0);
    if !scale.is_finite() || scale <= 0.0 {
        return Err(RenderFailure::new("This PDF has no readable pages"));
    }
    let options = Options {
        scale: [scale, scale],
        background: [255, 255, 255, 255],
        ..Options::default()
    };
    let cache = RenderCache::new();
    let settings = InterpreterSettings {
        preview: true,
        ..InterpreterSettings::default()
    };
    let raster = match raster::render(page, &cache, &settings, &options) {
        Ok(raster) => raster,
        Err(err) => {
            return Err(RenderFailure {
                message: format!("Cannot render the PDF: {err}"),
                discard: matches!(err, RasterError::BackendPanic),
            });
        }
    };
    // The raster is premultiplied RGBA8; the opaque white background makes it straight.
    Ok(Preview::Page {
        page: Page {
            width: raster.width,
            height: raster.height,
            rgba: raster.bytes().to_vec(),
        },
        total: count,
    })
}

/// Parses PDF bytes into a text preview (fallback when rendering fails).
pub fn parse(bytes: &[u8]) -> Result<String, String> {
    let header_window = &bytes[..bytes.len().min(1024)];
    if find(header_window, b"%PDF-").is_none() {
        return Err("Not a valid PDF file".into());
    }
    let pages = count_pages(bytes);
    if pages == 0 {
        return Err("This PDF has no readable pages".into());
    }
    let text = extract_text(bytes);
    let mut out = format!("{pages} page{}", if pages == 1 { "" } else { "s" });
    if text.trim().is_empty() {
        out.push_str("\n\nNo extractable text on these pages (a scanned or image-only PDF).");
    } else {
        out.push_str("\n\n");
        out.push_str(text.trim());
    }
    Ok(out)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0x00)
}

/// Counts `/Type /Page` dictionaries, with `/Count` as a fallback for object streams.
fn count_pages(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut index = 0usize;
    while let Some(found) = find(&bytes[index..], b"/Type") {
        let mut pos = index + found + 5;
        index = pos;
        while pos < bytes.len() && is_space(bytes[pos]) {
            pos += 1;
        }
        if bytes.get(pos..pos + 5) == Some(b"/Page") {
            let next = bytes.get(pos + 5).copied().unwrap_or(b' ');
            if !next.is_ascii_alphabetic() {
                count += 1;
            }
        }
    }
    if count > 0 {
        return count;
    }
    // Compressed page trees hide the objects; take the largest declared /Count.
    let mut best = 0usize;
    let mut index = 0usize;
    while let Some(found) = find(&bytes[index..], b"/Count") {
        let mut pos = index + found + 6;
        index = pos;
        while pos < bytes.len() && is_space(bytes[pos]) {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos > start
            && let Ok(text) = std::str::from_utf8(&bytes[start..pos])
            && let Ok(value) = text.parse::<usize>()
        {
            best = best.max(value);
        }
    }
    best
}

/// Walks every stream and pulls printable strings from content streams.
fn extract_text(bytes: &[u8]) -> String {
    let mut out = String::new();
    let mut index = 0usize;
    let mut streams = 0usize;
    while let Some(found) = find(&bytes[index..], b"stream") {
        let keyword = index + found;
        index = keyword + 6;
        streams += 1;
        if streams > STREAM_COUNT_LIMIT || out.len() >= TEXT_LIMIT {
            break;
        }
        // The dictionary sits between the nearest `<<` (or `obj`) and the keyword.
        // Only look back a bounded window so many streams do not scan the whole file.
        let window_start = keyword.saturating_sub(2048);
        let before = &bytes[window_start..keyword];
        let dict_start = before
            .windows(2)
            .rposition(|w| w == b"<<")
            .map(|position| window_start + position)
            .unwrap_or_else(|| keyword.saturating_sub(1024));
        let dict = &bytes[dict_start..keyword];
        if find(dict, b"/Image").is_some()
            || find(dict, b"/DCTDecode").is_some()
            || find(dict, b"/JPXDecode").is_some()
            || find(dict, b"/FontFile").is_some()
        {
            continue;
        }
        let mut data_start = keyword + 6;
        if bytes.get(data_start) == Some(&b'\r') {
            data_start += 1;
        }
        if bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        }
        let Some(end) = find(&bytes[data_start..], b"endstream") else {
            break;
        };
        let data = &bytes[data_start..data_start + end];
        index = data_start + end + 9;
        let decoded;
        let content: &[u8] = if find(dict, b"/FlateDecode").is_some() {
            let mut decoder = ZlibDecoder::new(data).take(STREAM_LIMIT as u64);
            let mut buffer = Vec::new();
            if decoder.read_to_end(&mut buffer).is_err() {
                continue;
            }
            decoded = buffer;
            &decoded
        } else {
            &data[..data.len().min(STREAM_LIMIT)]
        };
        if find(content, b"BT").is_none()
            && find(content, b"Tj").is_none()
            && find(content, b"TJ").is_none()
        {
            continue;
        }
        extract_content(content, &mut out);
    }
    out
}

/// Pulls text strings and line-break operators from one content stream.
fn extract_content(content: &[u8], out: &mut String) {
    let mut index = 0usize;
    let mut word = Vec::new();
    while index < content.len() && out.len() < TEXT_LIMIT {
        let byte = content[index];
        match byte {
            b'(' => {
                let (text, next) = parse_literal(content, index + 1);
                append_text(out, &text);
                index = next;
                word.clear();
            }
            b'<' if content.get(index + 1) != Some(&b'<') => {
                if let Some((text, next)) = parse_hex(content, index + 1) {
                    append_text(out, &text);
                    index = next;
                } else {
                    index += 1;
                }
                word.clear();
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'*' | b'\'' | b'"' => {
                word.push(byte);
                index += 1;
                if matches!(
                    word.as_slice(),
                    b"Td" | b"TD" | b"T*" | b"Tm" | b"ET" | b"'"
                ) {
                    newline(out);
                    word.clear();
                } else if word.len() > 4 {
                    word.clear();
                }
            }
            _ => {
                index += 1;
                word.clear();
            }
        }
    }
}

fn append_text(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !out.is_empty() && !out.ends_with(['\n', ' ']) && !text.starts_with(' ') {
        out.push(' ');
    }
    let room = TEXT_LIMIT.saturating_sub(out.len());
    if room == 0 {
        return;
    }
    out.push_str(&text.chars().take(room).collect::<String>());
}

fn newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Parses a PDF literal string starting after `(`. Returns the text and the next index.
fn parse_literal(content: &[u8], mut index: usize) -> (String, usize) {
    let mut bytes = Vec::new();
    let mut depth = 1usize;
    while index < content.len() {
        let byte = content[index];
        index += 1;
        match byte {
            b'(' => {
                depth += 1;
                bytes.push(byte);
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                bytes.push(byte);
            }
            b'\\' => {
                if index >= content.len() {
                    break;
                }
                let next = content[index];
                index += 1;
                match next {
                    b'n' => bytes.push(b'\n'),
                    b'r' => bytes.push(b'\r'),
                    b't' => bytes.push(b'\t'),
                    b'b' => bytes.push(0x08),
                    b'f' => bytes.push(0x0c),
                    b'(' | b')' | b'\\' => bytes.push(next),
                    b'\r' => {
                        if content.get(index) == Some(&b'\n') {
                            index += 1;
                        }
                    }
                    b'\n' => {}
                    b'0'..=b'7' => {
                        let mut value = u32::from(next - b'0');
                        for _ in 0..2 {
                            if let Some(digit) = content.get(index)
                                && matches!(digit, b'0'..=b'7')
                            {
                                value = value * 8 + u32::from(digit - b'0');
                                index += 1;
                            } else {
                                break;
                            }
                        }
                        bytes.push((value & 0xff) as u8);
                    }
                    other => bytes.push(other),
                }
            }
            _ => bytes.push(byte),
        }
    }
    (decode_string(&bytes), index)
}

/// Parses a PDF hex string starting after `<`. Returns `None` when it is not closed.
fn parse_hex(content: &[u8], mut index: usize) -> Option<(String, usize)> {
    let mut nibbles = Vec::new();
    while index < content.len() {
        let byte = content[index];
        index += 1;
        if byte == b'>' {
            break;
        }
        if let Some(value) = hex_value(byte) {
            nibbles.push(value);
        }
    }
    if index > content.len() {
        return None;
    }
    let mut bytes = Vec::with_capacity(nibbles.len() / 2);
    let mut pair = 0usize;
    for (position, nibble) in nibbles.iter().enumerate() {
        if position % 2 == 0 {
            pair = usize::from(*nibble) << 4;
        } else {
            bytes.push((pair | usize::from(*nibble)) as u8);
        }
    }
    if nibbles.len() % 2 == 1 {
        bytes.push(pair as u8);
    }
    Some((decode_string(&bytes), index))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes a PDF text string: UTF-16 with a BOM, or Latin-1 bytes.
fn decode_string(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xfe && bytes[1] == 0xff {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes
        .iter()
        .filter_map(|&byte| match byte {
            0 => None,
            b'\r' => Some('\n'),
            other => Some(char::from(other)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;

    const MINIMAL: &[u8] = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >> endobj\n4 0 obj << /Length 44 >>\nstream\nBT /F1 12 Tf 72 720 Td (Hello PDF) Tj ET\n0 0 1 rg 20 20 160 60 re f\nendstream\nendobj\n";
    const TWO_PAGES: &[u8] = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >> endobj\n4 0 obj << /Length 44 >>\nstream\nBT /F1 12 Tf 20 50 Td (Page One) Tj ET\n0 0 1 rg 20 20 160 60 re f\nendstream\nendobj\n5 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 6 0 R >> endobj\n6 0 obj << /Length 44 >>\nstream\nBT /F1 12 Tf 20 50 Td (Page Two) Tj ET\n0 1 0 rg 20 20 160 60 re f\nendstream\nendobj\n";

    #[test]
    fn a_pdf_page_renders_to_an_image() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("page.pdf");
        std::fs::write(&path, MINIMAL).expect("write");
        let preview = preview_page(&path, 256, 0).expect("render");
        let Preview::Page { page, total } = preview else {
            panic!("expected a rendered page, got text");
        };
        assert_eq!(total, 1);
        assert_eq!(page.width.max(page.height), 256);
        assert_eq!((page.width, page.height), (256, 128));
        assert_eq!(
            page.rgba.len(),
            page.width as usize * page.height as usize * 4
        );
        assert!(
            page.rgba
                .chunks(4)
                .any(|pixel| pixel[0] < 50 && pixel[2] > 200),
            "expected the blue rectangle to be visible"
        );
    }

    #[test]
    fn pages_render_on_request_in_order() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("two.pdf");
        std::fs::write(&path, TWO_PAGES).expect("write");
        let Preview::Page { page, total } = preview_page(&path, 256, 0).expect("page 0") else {
            panic!("expected a rendered page, got text");
        };
        assert_eq!(total, 2);
        assert_eq!(
            page.rgba.len(),
            page.width as usize * page.height as usize * 4
        );
        assert!(
            page.rgba
                .chunks(4)
                .any(|pixel| pixel[0] < 50 && pixel[2] > 200),
            "expected the blue first page"
        );
        let Preview::Page { page, total } = preview_page(&path, 256, 1).expect("page 1") else {
            panic!("expected a rendered page, got text");
        };
        assert_eq!(total, 2);
        assert_eq!(
            page.rgba.len(),
            page.width as usize * page.height as usize * 4
        );
        assert!(
            page.rgba
                .chunks(4)
                .any(|pixel| pixel[0] < 50 && pixel[1] > 200),
            "expected the green second page"
        );
        assert!(preview_page(&path, 256, 2).is_err());
    }

    #[test]
    fn plain_pdf_text_is_extracted() {
        let text = parse(MINIMAL).expect("parse");
        assert!(text.starts_with("1 page"), "{text}");
        assert!(text.contains("Hello PDF"), "{text}");
    }

    #[test]
    fn flate_content_and_hex_strings_are_extracted() {
        let content = b"BT 72 720 Td <48656c6c6f> Tj 0 -14 Td (Second \\(line\\)) Tj ET";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(content).expect("write");
        let compressed = encoder.finish().expect("finish");
        let mut pdf = b"%PDF-1.7\n1 0 obj << /Type /Page /Contents 2 0 R >> endobj\n2 0 obj << /Length 1 /Filter /FlateDecode >>\nstream\n".to_vec();
        pdf.extend_from_slice(&compressed);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");
        let text = parse(&pdf).expect("parse");
        assert!(text.contains("Hello"), "{text}");
        assert!(text.contains("Second (line)"), "{text}");
    }

    #[test]
    fn malformed_pdfs_return_clean_errors() {
        assert!(parse(b"not a pdf at all").is_err());
        assert!(parse(b"%PDF-1.4\nnothing else here").is_err());
        assert!(parse(b"").is_err());
        let dir = tempfile::tempdir().expect("temp");
        let bad = dir.path().join("bad.pdf");
        std::fs::write(&bad, b"%PDF-1.4\nnothing else here").expect("write");
        assert!(preview_page(&bad, 256, 0).is_err());
        let junk = dir.path().join("junk.pdf");
        std::fs::write(&junk, b"not a pdf").expect("write");
        assert!(preview_page(&junk, 256, 0).is_err());
    }

    #[test]
    fn a_missing_file_is_an_error() {
        let dir = tempfile::tempdir().expect("temp");
        assert!(preview_page(&dir.path().join("missing.pdf"), 256, 0).is_err());
    }
}
