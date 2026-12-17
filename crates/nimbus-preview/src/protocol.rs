//! Length-prefixed JSON messages and the small base64 codec used for image pixels.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Largest message either side accepts (64 MiB). A 2048 px RGBA image is under 17 MiB.
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// One helper subcommand.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    /// Render the pages of a PDF (falls back to text extraction).
    Pdf,
    /// Render an SVG or SVGZ file.
    Svg,
    /// Decode an extra raster image format (HEIC, AVIF, JXL, EXR, TGA, PNM, and more).
    Image,
    /// Decode the embedded preview image of a camera RAW file.
    Raw,
    /// Decode a frame of a video (through `ffmpeg`) with stream metadata as a caption.
    VideoFrame,
    /// Read tags, duration and cover art from an audio file.
    Audio,
    /// Extract text from an Office, OpenDocument or RTF document.
    Office,
}

/// One request sent to the helper over stdin.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// What to preview.
    pub command: Command,
    /// Absolute path to the file.
    pub path: String,
    /// Longest image edge, in pixels.
    pub max: u32,
    /// Zero-based PDF page to render. Other commands ignore this value.
    #[serde(default)]
    pub page: usize,
}

/// Straight RGBA pixels, base64 encoded, inside a larger response.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA bytes, base64 encoded.
    pub rgba: String,
}

/// The payload of a successful response.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Payload {
    /// Straight RGBA pixels, base64 encoded.
    Image {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// RGBA bytes, base64 encoded.
        rgba: String,
        /// Optional line shown under the image, such as "Page 1 of 4".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    /// Rendered PDF pages, with the total page count in the document.
    Pages {
        /// Rendered pages, in order.
        pages: Vec<EmbeddedImage>,
        /// All pages in the document.
        total: usize,
    },
    /// Plain text, such as the text of a PDF.
    Text {
        /// The extracted text.
        text: String,
    },
    /// Audio tags, duration and optional cover art.
    Audio {
        /// Track title.
        title: Option<String>,
        /// Artist.
        artist: Option<String>,
        /// Album.
        album: Option<String>,
        /// Duration in milliseconds.
        duration_ms: Option<u64>,
        /// Embedded cover art, scaled to fit the host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        art: Option<EmbeddedImage>,
    },
    /// Extracted text from an office document with a short description.
    Document {
        /// Markdown-like plain text with `#`/`##` headings.
        text: String,
        /// Optional line describing the document.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
}

/// Why the helper could not make a preview.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ErrorCode {
    /// The file is malformed or cannot be decoded.
    Invalid,
    /// The input is valid but this helper cannot preview it.
    Unsupported,
    /// A tool or sandbox the helper needs is missing.
    Unavailable,
    /// An internal failure.
    Internal,
}

/// One response from the helper over stdout.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// A preview is ready.
    Ok(Payload),
    /// No preview, with a clean code and message.
    Error {
        /// The kind of failure.
        code: ErrorCode,
        /// A short line for the user.
        message: String,
    },
}

/// Writes one length-prefixed JSON message.
pub fn write_message<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
    let body = serde_json::to_vec(value).map_err(io::Error::other)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    writer.write_all(&(body.len() as u32).to_be_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one length-prefixed JSON message.
pub fn read_message<R: Read, T: DeserializeOwned>(reader: &mut R) -> io::Result<T> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header)?;
    let length = u32::from_be_bytes(header) as usize;
    if length > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(a >> 2) as usize] as char);
        out.push(ALPHABET[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(c & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes standard base64 with or without padding. `None` on an invalid character or length.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in bytes {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for data in [
            &b""[..],
            &b"f"[..],
            &b"fo"[..],
            &b"foo"[..],
            &b"foobar"[..],
            &[0u8, 255, 10, 20, 30][..],
        ] {
            let encoded = base64_encode(data);
            assert_eq!(base64_decode(&encoded).as_deref(), Some(data));
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert!(base64_decode("!!").is_none());
    }

    #[test]
    fn messages_round_trip_with_a_length_prefix() {
        let request = Request {
            command: Command::Pdf,
            path: "/tmp/a b.pdf".into(),
            max: 512,
            page: 1,
        };
        let mut wire = Vec::new();
        write_message(&mut wire, &request).expect("write");
        assert_eq!(wire[..4], ((wire.len() - 4) as u32).to_be_bytes());
        let back: Request = read_message(&mut &wire[..]).expect("read");
        assert_eq!(back, request);
    }

    #[test]
    fn audio_and_document_payloads_round_trip() {
        let response = Response::Ok(Payload::Audio {
            title: Some("Song".into()),
            artist: None,
            album: None,
            duration_ms: Some(1000),
            art: Some(EmbeddedImage {
                width: 1,
                height: 1,
                rgba: "AAAA".into(),
            }),
        });
        let mut wire = Vec::new();
        write_message(&mut wire, &response).expect("write");
        let back: Response = read_message(&mut &wire[..]).expect("read");
        assert_eq!(back, response);
        let response = Response::Ok(Payload::Document {
            text: "# Title\nBody".into(),
            caption: Some("Word document".into()),
        });
        let mut wire = Vec::new();
        write_message(&mut wire, &response).expect("write");
        let back: Response = read_message::<_, Response>(&mut &wire[..]).expect("read");
        assert_eq!(back, response);
        let response = Response::Ok(Payload::Pages {
            pages: vec![EmbeddedImage {
                width: 1,
                height: 1,
                rgba: "AAAA".into(),
            }],
            total: 3,
        });
        let mut wire = Vec::new();
        write_message(&mut wire, &response).expect("write");
        let back: Response = read_message(&mut &wire[..]).expect("read");
        assert_eq!(back, response);
    }

    #[test]
    fn an_oversize_message_is_rejected() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&(MAX_MESSAGE as u32 + 1).to_be_bytes());
        assert!(read_message::<_, Request>(&mut &wire[..]).is_err());
    }
}
