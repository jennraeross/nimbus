//! The isolated preview helper: length-prefixed JSON over stdin/stdout. Most previews use
//! one request per process; a PDF document keeps one process for all of its pages. The
//! host runs this binary inside an OS sandbox and kills it after 3 s (8 s per PDF page).
//!
//! Subcommands: PDF page rendering (with text fallback), SVG rendering, extra raster formats,
//! RAW embedded preview, video frames (through `ffmpeg` when it is in PATH), audio tags with
//! cover art, and Office/OpenDocument/RTF text extraction.

pub mod audio;
pub mod embedded;
pub mod images;
pub mod office;
pub mod pdf;
mod probe;
pub mod protocol;
pub mod raw;
pub mod svg;
pub mod video;
mod xml;
mod zip;

use std::io::{self, Read, Write};

use protocol::{Command, EmbeddedImage, ErrorCode, Payload, Request, Response};

/// The size cap for one file read inside the helper (32 MiB).
pub const FILE_LIMIT: usize = 32 * 1024 * 1024;

/// One helper process can handle many requests over the same pipes. The session keeps
/// the last PDF read and parsed, so later page requests skip the read and the parse.
#[derive(Default)]
pub struct Session {
    pdf: Option<(std::path::PathBuf, pdf::Document)>,
}

impl Session {
    /// An empty session.
    pub fn new() -> Self {
        Session::default()
    }

    /// Handles one decoded request.
    pub fn handle(&mut self, request: &Request) -> Response {
        let path = std::path::PathBuf::from(&request.path);
        let max = request.max.clamp(16, 2048);
        match request.command {
            Command::Pdf => {
                let needs_load = !matches!(&self.pdf, Some((cached, _)) if cached == &path);
                if needs_load {
                    match pdf::Document::from_file(&path) {
                        Ok(document) => self.pdf = Some((path.clone(), document)),
                        Err(message) => {
                            return Response::Error {
                                code: ErrorCode::Invalid,
                                message,
                            };
                        }
                    }
                }
                let Some((_, document)) = self.pdf.as_mut() else {
                    return Response::Error {
                        code: ErrorCode::Invalid,
                        message: "The PDF is not loaded".into(),
                    };
                };
                match document.preview_page(max, request.page) {
                    Ok(pdf::Preview::Page { page, total }) => Response::Ok(Payload::Pages {
                        pages: vec![EmbeddedImage {
                            width: page.width,
                            height: page.height,
                            rgba: protocol::base64_encode(&page.rgba),
                        }],
                        total,
                    }),
                    Ok(pdf::Preview::Text(text)) => Response::Ok(Payload::Text { text }),
                    Err(message) => Response::Error {
                        code: ErrorCode::Invalid,
                        message,
                    },
                }
            }
            Command::Svg => match svg::preview(&path, max) {
                Ok((width, height, rgba)) => ok_image(width, height, &rgba, None),
                Err(message) => Response::Error {
                    code: ErrorCode::Invalid,
                    message,
                },
            },
            Command::Image => match images::preview(&path, max) {
                Ok((width, height, rgba)) => ok_image(width, height, &rgba, None),
                Err(message) => Response::Error {
                    code: ErrorCode::Invalid,
                    message,
                },
            },
            Command::Raw => match raw::preview(&path, max) {
                Ok((width, height, rgba)) => ok_image(width, height, &rgba, None),
                Err((code, message)) => Response::Error { code, message },
            },
            Command::VideoFrame => match video::preview(&path, max) {
                Ok(preview) => ok_image(
                    preview.width,
                    preview.height,
                    &preview.rgba,
                    preview.caption,
                ),
                Err((code, message)) => Response::Error { code, message },
            },
            Command::Audio => match audio::preview(&path) {
                Ok(preview) => {
                    let art = preview
                        .art
                        .as_deref()
                        .and_then(|bytes| decode_image_capped(bytes, 512).ok())
                        .map(|(width, height, rgba)| EmbeddedImage {
                            width,
                            height,
                            rgba: protocol::base64_encode(&rgba),
                        });
                    Response::Ok(Payload::Audio {
                        title: preview.meta.title,
                        artist: preview.meta.artist,
                        album: preview.meta.album,
                        duration_ms: preview.meta.duration_ms,
                        art,
                    })
                }
                Err(message) => Response::Error {
                    code: ErrorCode::Invalid,
                    message,
                },
            },
            Command::Office => match office::preview(&path) {
                Ok(document) => Response::Ok(Payload::Document {
                    text: document.text,
                    caption: Some(document.caption),
                }),
                Err((code, message)) => Response::Error { code, message },
            },
        }
    }
}

/// Handles one decoded request without keeping a session.
pub fn handle_request(request: &Request) -> Response {
    Session::new().handle(request)
}

fn ok_image(width: u32, height: u32, rgba: &[u8], caption: Option<String>) -> Response {
    Response::Ok(Payload::Image {
        width,
        height,
        rgba: protocol::base64_encode(rgba),
        caption,
    })
}

/// Decodes image bytes with a 64 MiB allocation cap and an 8192 px side cap, then scales to
/// fit `max` on the long edge. This is the helper's memory cap for untrusted images.
pub fn decode_image_capped(
    bytes: &[u8],
    max: u32,
) -> Result<(u32, u32, Vec<u8>), image::ImageError> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    reader.limits(limits);
    let rgba = reader.decode()?.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    let raw = rgba.into_raw();
    let (width, height, pixels) =
        resize_rgba_to_fit(&raw, width, height, max).unwrap_or((width, height, raw));
    Ok((width, height, pixels))
}

/// The size that fits `width` by `height` inside `max` on the long edge, keeping the aspect
/// ratio and at least one pixel per side.
pub fn fit_dimensions(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }
    let max = max.max(1);
    let long = width.max(height);
    if long <= max {
        return (width, height);
    }
    if width >= height {
        let scaled = (u64::from(height) * u64::from(max) + u64::from(width) / 2) / u64::from(width);
        (max, (scaled as u32).max(1).min(height))
    } else {
        let scaled =
            (u64::from(width) * u64::from(max) + u64::from(height) / 2) / u64::from(height);
        ((scaled as u32).max(1).min(width), max)
    }
}

/// Scales straight RGBA pixels to fit `max` on the long edge with bilinear sampling.
/// This is much cheaper than the general filter path for large photos and embedded previews.
pub fn resize_rgba_to_fit(
    rgba: &[u8],
    width: u32,
    height: u32,
    max: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let expected = usize::try_from(width)
        .ok()?
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return None;
    }
    let (out_w, out_h) = fit_dimensions(width, height, max);
    if out_w == width && out_h == height {
        return Some((width, height, rgba.to_vec()));
    }
    let mut out = vec![0u8; out_w as usize * out_h as usize * 4];
    let mut x_samples: Vec<(usize, usize, f32)> = Vec::with_capacity(out_w as usize);
    for ox in 0..out_w {
        let sx =
            ((ox as f32 + 0.5) * width as f32 / out_w as f32 - 0.5).clamp(0.0, width as f32 - 1.0);
        let x0 = sx.floor() as usize;
        let x1 = (x0 + 1).min(width as usize - 1);
        x_samples.push((x0, x1, sx - x0 as f32));
    }
    for oy in 0..out_h {
        let sy = ((oy as f32 + 0.5) * height as f32 / out_h as f32 - 0.5)
            .clamp(0.0, height as f32 - 1.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(height as usize - 1);
        let wy = sy - y0 as f32;
        let row0 = y0 * width as usize;
        let row1 = y1 * width as usize;
        for (ox, &(x0, x1, wx)) in x_samples.iter().enumerate() {
            let top_left = (row0 + x0) * 4;
            let top_right = (row0 + x1) * 4;
            let bottom_left = (row1 + x0) * 4;
            let bottom_right = (row1 + x1) * 4;
            let target = (oy as usize * out_w as usize + ox) * 4;
            for channel in 0..4 {
                let top = f32::from(rgba[top_left + channel]) * (1.0 - wx)
                    + f32::from(rgba[top_right + channel]) * wx;
                let bottom = f32::from(rgba[bottom_left + channel]) * (1.0 - wx)
                    + f32::from(rgba[bottom_right + channel]) * wx;
                out[target + channel] =
                    (top * (1.0 - wy) + bottom * wy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some((out_w, out_h, out))
}

/// Reads one request, handles it and writes one response. Runs in the helper process.
pub fn run<R: Read, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let response = match protocol::read_message::<_, Request>(&mut reader) {
        Ok(request) => handle_request(&request),
        Err(err) => Response::Error {
            code: ErrorCode::Invalid,
            message: format!("Bad request: {err}"),
        },
    };
    protocol::write_message(&mut writer, &response)
}

/// Serves requests until the input closes. One session keeps the PDF bytes between
/// page requests, so the file is read once per document.
pub fn serve<R: Read, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let mut session = Session::new();
    loop {
        match protocol::read_message::<_, Request>(&mut reader) {
            Ok(request) => {
                let response = session.handle(&request);
                protocol::write_message(&mut writer, &response)?;
            }
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(err) => {
                let response = Response::Error {
                    code: ErrorCode::Invalid,
                    message: format!("Bad request: {err}"),
                };
                protocol::write_message(&mut writer, &response)?;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_request_gets_a_clean_error_response() {
        let input = b"\0\0\0\x02{}".to_vec();
        let mut output = Vec::new();
        run(&input[..], &mut output).expect("run");
        let response: Response = protocol::read_message(&mut &output[..]).expect("response");
        assert!(matches!(
            response,
            Response::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
    }

    #[test]
    fn a_missing_pdf_is_an_error_not_a_panic() {
        let request = Request {
            command: Command::Pdf,
            path: "/definitely/not/here.pdf".into(),
            max: 512,
            page: 0,
        };
        match handle_request(&request) {
            Response::Error { code, message } => {
                assert_eq!(code, ErrorCode::Invalid);
                assert!(!message.is_empty());
            }
            _ => panic!("expected an error"),
        }
    }

    #[test]
    fn serve_answers_multiple_requests_until_eof() {
        let mut input = Vec::new();
        for _ in 0..2 {
            let request = Request {
                command: Command::Pdf,
                path: "/definitely/not/here.pdf".into(),
                max: 128,
                page: 0,
            };
            protocol::write_message(&mut input, &request).expect("write");
        }
        let mut output = Vec::new();
        serve(&input[..], &mut output).expect("serve");
        let mut cursor = &output[..];
        for _ in 0..2 {
            let response: Response = protocol::read_message(&mut cursor).expect("response");
            assert!(matches!(
                response,
                Response::Error {
                    code: ErrorCode::Invalid,
                    ..
                }
            ));
        }
    }

    #[test]
    fn bilinear_resize_keeps_aspect_and_colour() {
        let pixels = [20u8, 40, 60, 255].repeat(400 * 100);
        let (width, height, resized) = resize_rgba_to_fit(&pixels, 400, 100, 100).expect("resize");
        assert_eq!((width, height), (100, 25));
        assert_eq!(resized.len(), 100 * 25 * 4);
        assert_eq!(&resized[..4], &[20, 40, 60, 255]);
    }

    #[test]
    fn office_requests_return_document_payloads() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("bad.docx");
        std::fs::write(&path, b"not a zip").expect("write");
        let request = Request {
            command: Command::Office,
            path: path.display().to_string(),
            max: 512,
            page: 0,
        };
        assert!(matches!(
            handle_request(&request),
            Response::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
    }
}
