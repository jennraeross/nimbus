//! Isolated native previews: locate the `nimbus-preview` helper, run it inside the OS
//! sandbox, send one length-prefixed JSON request, enforce a timeout (3 s, or 8 s for PDF
//! pages), and cache the decoded result per path and size.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use nimbus_preview::protocol::{
    self, Command as HelperCommand, ErrorCode, Payload, Request, Response,
};

/// How long one helper request may run before the process is killed.
pub const TIMEOUT: Duration = Duration::from_secs(3);
/// PDF requests may render several pages, so they get a longer limit.
pub const PDF_TIMEOUT: Duration = Duration::from_secs(8);
/// Longest edge of the quick first PDF page, shown while the full-size page renders.
const PDF_FAST_MAX: u32 = 512;

/// macOS sandbox profile: no network, read-only file access, no writes outside `/private/tmp`.
#[cfg(target_os = "macos")]
pub const MACOS_PROFILE: &str = "(version 1)(deny default)(allow process*)(allow file-read*)(allow file-write* (subpath \"/private/tmp\"))(allow sysctl-read)(allow mach-lookup)(allow signal (target self))";

/// Which helper subcommand previews a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeKind {
    /// Rendered PDF pages (or extracted text as a fallback).
    Pdf,
    /// Rendered SVG or SVGZ.
    Svg,
    /// Extra raster image format through craft-image-codecs.
    Raster,
    /// Camera RAW embedded preview.
    Raw,
    /// A frame of a video, with metadata as a caption.
    VideoFrame,
    /// Audio tags, duration and cover art.
    Audio,
    /// Extracted text from an Office, OpenDocument or RTF document.
    Office,
}

impl NativeKind {
    /// The native preview kind for `path`, by extension.
    pub fn for_path(path: &Path) -> Option<NativeKind> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "pdf" => Some(NativeKind::Pdf),
            "svg" | "svgz" => Some(NativeKind::Svg),
            "heic" | "heif" | "hif" | "avif" | "jxl" | "jp2" | "j2k" | "j2c" | "jpf" | "jpx"
            | "tga" | "icb" | "vda" | "vst" | "qoi" | "hdr" | "pnm" | "pbm" | "pgm" | "ppm"
            | "pam" | "pfm" | "pcx" | "xpm" | "dds" | "fits" | "fit" | "fts" | "dpx" | "cin"
            | "dcm" | "dicom" | "dc3" | "iff" | "lbm" | "ilbm" | "sgi" | "rgb" | "rgba" | "bw"
            | "ras" | "sun" | "jls" | "exr" => Some(NativeKind::Raster),
            "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "raf" | "pef" | "srw"
            | "sr2" => Some(NativeKind::Raw),
            "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv"
            | "3gp" | "ogv" => Some(NativeKind::VideoFrame),
            "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "aiff" | "aif" => {
                Some(NativeKind::Audio)
            }
            "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm" | "odt" | "ods" | "odp" | "rtf"
            | "doc" | "xls" | "ppt" => Some(NativeKind::Office),
            _ => None,
        }
    }

    fn command(self) -> HelperCommand {
        match self {
            NativeKind::Pdf => HelperCommand::Pdf,
            NativeKind::Svg => HelperCommand::Svg,
            NativeKind::Raster => HelperCommand::Image,
            NativeKind::Raw => HelperCommand::Raw,
            NativeKind::VideoFrame => HelperCommand::VideoFrame,
            NativeKind::Audio => HelperCommand::Audio,
            NativeKind::Office => HelperCommand::Office,
        }
    }
}

/// Why a native preview did not arrive. `unavailable` means the sandbox or a tool is missing,
/// not that the file is bad; the UI shows the "preview not isolated" notice for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The sandbox, helper or a needed tool is not present.
    pub unavailable: bool,
    /// A short line for the user.
    pub message: String,
}

/// Audio tags read by the helper.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioInfo {
    /// Track title.
    pub title: Option<String>,
    /// Artist.
    pub artist: Option<String>,
    /// Album.
    pub album: Option<String>,
    /// Duration in milliseconds.
    pub duration_ms: Option<u64>,
}

/// What a ready native preview holds.
pub enum NativeOutcome {
    /// A decoded image texture with an optional caption.
    Image {
        /// The texture to draw.
        texture: TextureHandle,
        /// A short line shown under the image.
        caption: Option<String>,
    },
    /// Rendered PDF pages, in order, with the total page count.
    Pages {
        /// Page textures, in order.
        pages: Vec<TextureHandle>,
        /// All pages in the document.
        total: usize,
    },
    /// Plain text, used when a PDF cannot be rendered.
    Text(String),
    /// Extracted office document text with a short description.
    Document {
        /// Markdown-like text with `#`/`##` headings.
        text: String,
        /// Short line describing the document.
        caption: Option<String>,
    },
    /// Audio tags and optional cover art.
    Audio {
        /// Tags and duration.
        info: AudioInfo,
        /// Embedded cover art, when the file has one.
        art: Option<TextureHandle>,
    },
    /// No preview, with the reason.
    Failed(Failure),
}

/// The state of one native preview request.
pub enum NativeState<'a> {
    /// The helper is still working.
    Pending,
    /// The preview is ready, or failed with a stored reason.
    Ready(&'a NativeOutcome),
}

type NativeKey = (PathBuf, u32, Option<SystemTime>, u64);

fn native_key(path: &Path, max: u32) -> NativeKey {
    let meta = std::fs::metadata(path).ok();
    (
        path.to_path_buf(),
        max,
        meta.as_ref().and_then(|meta| meta.modified().ok()),
        meta.as_ref().map(|meta| meta.len()).unwrap_or(0),
    )
}

struct PendingNative {
    rx: Receiver<Result<Response, Failure>>,
}

struct PdfPending {
    rx: Receiver<(usize, Result<Response, Failure>)>,
    cancel: Arc<AtomicBool>,
}

/// Decoded native previews, kept for the last few paths, sizes and file stamps.
pub struct NativeCache {
    entries: HashMap<NativeKey, NativeOutcome>,
    pending: HashMap<NativeKey, PendingNative>,
    pdf_pending: HashMap<NativeKey, PdfPending>,
    order: Vec<NativeKey>,
    capacity: usize,
}

impl NativeCache {
    /// A cache that keeps `capacity` results.
    pub fn new(capacity: usize) -> Self {
        NativeCache {
            entries: HashMap::new(),
            pending: HashMap::new(),
            pdf_pending: HashMap::new(),
            order: Vec::new(),
            capacity,
        }
    }

    /// The preview for `path` at most `max` pixels on the long edge. Starts a helper process
    /// on a worker thread when there is no result yet. PDF pages arrive one at a time in the
    /// background, so the first page shows while the rest render. The cache key includes
    /// the file's modification time and length, so an edited file runs the helper again.
    pub fn preview(&mut self, ctx: &Context, path: &Path, max: u32) -> NativeState<'_> {
        if NativeKind::for_path(path) == Some(NativeKind::Pdf) {
            return self.pdf_preview(ctx, path, max);
        }
        let key = native_key(path, max);
        if !self.entries.contains_key(&key) {
            if self.pending.contains_key(&key) {
                let received = self.pending.get(&key).map(|pending| pending.rx.try_recv());
                match received {
                    Some(Ok(result)) => {
                        self.pending.remove(&key);
                        let outcome = outcome_from(ctx, path, max, result);
                        self.insert(key.clone(), outcome);
                    }
                    Some(Err(TryRecvError::Empty)) => {
                        self.wake(ctx);
                        return NativeState::Pending;
                    }
                    Some(Err(TryRecvError::Disconnected)) => {
                        self.pending.remove(&key);
                        let outcome = NativeOutcome::Failed(Failure {
                            unavailable: false,
                            message: "the preview helper stopped".into(),
                        });
                        self.insert(key.clone(), outcome);
                    }
                    None => {}
                }
            } else if self.pending.len() < 4 {
                let (tx, rx) = mpsc::channel();
                let source = path.to_path_buf();
                let kind = NativeKind::for_path(path);
                std::thread::spawn(move || {
                    let result = match kind {
                        Some(kind) => request(kind, &source, max),
                        None => Err(Failure {
                            unavailable: false,
                            message: "no native preview for this type".into(),
                        }),
                    };
                    let _ = tx.send(result);
                });
                self.pending.insert(key.clone(), PendingNative { rx });
                self.wake(ctx);
            }
        }
        match self.entries.get(&key) {
            Some(outcome) => NativeState::Ready(outcome),
            None => NativeState::Pending,
        }
    }

    fn pdf_preview(&mut self, ctx: &Context, path: &Path, max: u32) -> NativeState<'_> {
        let key = native_key(path, max);
        if !self.entries.contains_key(&key) && !self.pdf_pending.contains_key(&key) {
            // Stop older PDF jobs so they do not render pages nobody sees and fill helper slots.
            self.cancel_pdf_pending();
            let (tx, rx) = mpsc::channel();
            let source = path.to_path_buf();
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&cancel);
            std::thread::spawn(move || {
                let mut helper = match HelperProcess::spawn() {
                    Ok(helper) => helper,
                    Err(failure) => {
                        let _ = tx.send((0, Err(failure)));
                        return;
                    }
                };
                let mut total = 1usize;
                // Render a low-resolution page 0 first so a preview shows sooner.
                if max > PDF_FAST_MAX {
                    let fast = helper.exchange_until(
                        NativeKind::Pdf,
                        &source,
                        PDF_FAST_MAX,
                        0,
                        PDF_TIMEOUT,
                        Some(&flag),
                    );
                    if flag.load(Ordering::Relaxed) {
                        helper.finish();
                        return;
                    }
                    match &fast {
                        Ok(Response::Ok(Payload::Pages { total: count, .. })) => {
                            total = (*count).clamp(1, nimbus_preview::pdf::MAX_PAGES);
                            if tx.send((0, fast)).is_err() {
                                helper.finish();
                                return;
                            }
                        }
                        Ok(Response::Ok(Payload::Text { .. })) => {
                            let _ = tx.send((0, fast));
                            helper.finish();
                            return;
                        }
                        _ => {}
                    }
                }
                let mut page = 0usize;
                while page < total {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = helper.exchange_until(
                        NativeKind::Pdf,
                        &source,
                        max,
                        page,
                        PDF_TIMEOUT,
                        Some(&flag),
                    );
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if page == 0 {
                        total = match &result {
                            Ok(Response::Ok(Payload::Pages { total: count, .. })) => {
                                (*count).clamp(1, nimbus_preview::pdf::MAX_PAGES)
                            }
                            _ => 1,
                        };
                    }
                    let is_page = matches!(&result, Ok(Response::Ok(Payload::Pages { .. })));
                    if tx.send((page, result)).is_err() {
                        break;
                    }
                    if !is_page {
                        break;
                    }
                    page += 1;
                }
                helper.finish();
            });
            self.pdf_pending
                .insert(key.clone(), PdfPending { rx, cancel });
            ctx.request_repaint_after(Duration::from_millis(30));
            return NativeState::Pending;
        }
        let (updates, done) = if let Some(pending) = self.pdf_pending.get(&key) {
            let mut updates = Vec::new();
            let mut done = false;
            loop {
                match pending.rx.try_recv() {
                    Ok(update) => updates.push(update),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
            (updates, done)
        } else {
            (Vec::new(), false)
        };
        for (page_index, result) in updates {
            self.apply_pdf_update(ctx, path, max, &key, page_index, result);
        }
        if done {
            self.pdf_pending.remove(&key);
        } else if self.pdf_pending.contains_key(&key) {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        match self.entries.get(&key) {
            Some(outcome) => NativeState::Ready(outcome),
            None => NativeState::Pending,
        }
    }

    fn apply_pdf_update(
        &mut self,
        ctx: &Context,
        path: &Path,
        max: u32,
        key: &NativeKey,
        page_index: usize,
        result: Result<Response, Failure>,
    ) {
        match result {
            Ok(Response::Ok(Payload::Pages { pages, total })) => {
                let Some(image) = pages.first() else {
                    if page_index == 0
                        && !matches!(self.entries.get(key), Some(NativeOutcome::Pages { .. }))
                    {
                        self.insert(
                            key.clone(),
                            NativeOutcome::Failed(Failure {
                                unavailable: false,
                                message: "the preview helper returned no PDF pages".into(),
                            }),
                        );
                    }
                    return;
                };
                let name = format!("native:page:{page_index}:{}@{max}", path.display());
                let Some(texture) = embedded_texture(ctx, name, image) else {
                    if page_index == 0 {
                        self.insert(
                            key.clone(),
                            NativeOutcome::Failed(Failure {
                                unavailable: false,
                                message: "the preview helper returned bad image data".into(),
                            }),
                        );
                    }
                    return;
                };
                if let Some(NativeOutcome::Pages {
                    pages: existing,
                    total: existing_total,
                }) = self.entries.get_mut(key)
                {
                    if page_index < existing.len() {
                        existing[page_index] = texture;
                    } else {
                        existing.push(texture);
                    }
                    *existing_total = (*existing_total).max(total);
                } else {
                    self.insert(
                        key.clone(),
                        NativeOutcome::Pages {
                            pages: vec![texture],
                            total: total.max(page_index + 1),
                        },
                    );
                }
            }
            Ok(Response::Ok(Payload::Text { text }))
                if page_index == 0
                    && !matches!(self.entries.get(key), Some(NativeOutcome::Pages { .. })) =>
            {
                self.insert(key.clone(), NativeOutcome::Text(text));
            }
            Err(failure)
                if page_index == 0
                    && !matches!(self.entries.get(key), Some(NativeOutcome::Pages { .. })) =>
            {
                self.insert(key.clone(), NativeOutcome::Failed(failure));
            }
            _ => {}
        }
    }

    fn wake(&self, ctx: &Context) {
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    /// Stops every pending PDF job and frees its helper process.
    fn cancel_pdf_pending(&mut self) {
        for pending in self.pdf_pending.values() {
            pending.cancel.store(true, Ordering::Relaxed);
        }
        self.pdf_pending.clear();
    }

    fn insert(&mut self, key: NativeKey, outcome: NativeOutcome) {
        self.order.retain(|entry| entry != &key);
        self.order.push(key.clone());
        self.entries.insert(key, outcome);
        while self.order.len() > self.capacity {
            let oldest = self.order.remove(0);
            self.entries.remove(&oldest);
            if let Some(pending) = self.pdf_pending.remove(&oldest) {
                pending.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Forgets every result, so changed files run the helper again.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
        self.cancel_pdf_pending();
        self.order.clear();
    }

    /// Forgets pending work without touching finished results.
    #[allow(dead_code)]
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

fn outcome_from(
    ctx: &Context,
    path: &Path,
    max: u32,
    result: Result<Response, Failure>,
) -> NativeOutcome {
    let response = match result {
        Ok(response) => response,
        Err(failure) => return NativeOutcome::Failed(failure),
    };
    match response {
        Response::Ok(Payload::Image {
            width,
            height,
            rgba,
            caption,
        }) => {
            let Some(bytes) = protocol::base64_decode(&rgba) else {
                return NativeOutcome::Failed(Failure {
                    unavailable: false,
                    message: "the preview helper returned bad image data".into(),
                });
            };
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(4));
            if width == 0
                || height == 0
                || width > 4096
                || height > 4096
                || expected != Some(bytes.len())
            {
                return NativeOutcome::Failed(Failure {
                    unavailable: false,
                    message: "the preview helper returned a bad image size".into(),
                });
            }
            let image =
                ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &bytes);
            let name = format!("native:{}@{max}", path.display());
            let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
            NativeOutcome::Image {
                texture,
                caption: caption.filter(|line| !line.trim().is_empty()),
            }
        }
        Response::Ok(Payload::Pages { pages, total }) => {
            if pages.is_empty() || total == 0 {
                return NativeOutcome::Failed(Failure {
                    unavailable: false,
                    message: "the preview helper returned no PDF pages".into(),
                });
            }
            let mut textures = Vec::with_capacity(pages.len());
            for (index, image) in pages.iter().enumerate() {
                let Some(texture) = embedded_texture(
                    ctx,
                    format!("native:page:{index}:{}@{max}", path.display()),
                    image,
                ) else {
                    return NativeOutcome::Failed(Failure {
                        unavailable: false,
                        message: "the preview helper returned bad image data".into(),
                    });
                };
                textures.push(texture);
            }
            NativeOutcome::Pages {
                pages: textures,
                total: total.max(pages.len()),
            }
        }
        Response::Ok(Payload::Text { text }) => NativeOutcome::Text(text),
        Response::Ok(Payload::Audio {
            title,
            artist,
            album,
            duration_ms,
            art,
        }) => {
            let art = art.and_then(|image| {
                embedded_texture(ctx, format!("native:art:{}@{max}", path.display()), &image)
            });
            NativeOutcome::Audio {
                info: AudioInfo {
                    title,
                    artist,
                    album,
                    duration_ms,
                },
                art,
            }
        }
        Response::Ok(Payload::Document { text, caption }) => NativeOutcome::Document {
            text,
            caption: caption.filter(|line| !line.trim().is_empty()),
        },
        Response::Error { code, message } => NativeOutcome::Failed(Failure {
            unavailable: code == ErrorCode::Unavailable,
            message,
        }),
    }
}

fn embedded_texture(
    ctx: &Context,
    name: String,
    image: &protocol::EmbeddedImage,
) -> Option<TextureHandle> {
    let bytes = protocol::base64_decode(&image.rgba)?;
    let expected = (image.width as usize)
        .checked_mul(image.height as usize)
        .and_then(|pixels| pixels.checked_mul(4))?;
    if image.width == 0
        || image.height == 0
        || image.width > 4096
        || image.height > 4096
        || expected != bytes.len()
    {
        return None;
    }
    let color =
        ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &bytes);
    Some(ctx.load_texture(name, color, TextureOptions::LINEAR))
}

/// Finds the helper binary: the `NIMBUS_PREVIEW_HELPER` override, a sibling of this
/// executable, a sibling of the parent (`target/debug` while running tests), or PATH.
pub fn helper_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NIMBUS_PREVIEW_HELPER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = format!("nimbus-preview{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&name);
        if sibling.is_file() {
            return Some(sibling);
        }
        if let Some(parent) = dir.parent() {
            let parent_sibling = parent.join(&name);
            if parent_sibling.is_file() {
                return Some(parent_sibling);
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

/// Wraps the helper in the platform sandbox. Returns `Unavailable` when the sandbox cannot
/// start; the helper must never run unsandboxed.
pub fn sandboxed_command(helper: &Path) -> Result<Command, Failure> {
    #[cfg(target_os = "macos")]
    {
        let sandbox = Path::new("/usr/bin/sandbox-exec");
        if !sandbox.is_file() {
            return Err(Failure {
                unavailable: true,
                message: "the macOS sandbox tool (sandbox-exec) is missing".into(),
            });
        }
        let mut command = Command::new(sandbox);
        command.args(["-p", MACOS_PROFILE]).arg(helper);
        Ok(command)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let Some(bwrap) = find_program("bwrap") else {
            return Err(Failure {
                unavailable: true,
                message: "the preview sandbox (bwrap) is not installed".into(),
            });
        };
        let mut command = Command::new(bwrap);
        command
            .args([
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp",
                "--unshare-net",
                "--unshare-pid",
                "--die-with-parent",
            ])
            .arg("--")
            .arg(helper);
        Ok(command)
    }
    #[cfg(windows)]
    {
        let _ = helper;
        Err(Failure {
            unavailable: true,
            message: "the preview sandbox is not available on Windows".into(),
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn find_program(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// One sandboxed helper process that can answer several requests over the same pipes.
struct HelperProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<std::io::Result<Response>>,
}

impl HelperProcess {
    fn spawn() -> Result<Self, Failure> {
        let helper = helper_path().ok_or_else(|| Failure {
            unavailable: true,
            message: "the preview helper is missing; build with cargo build --workspace".into(),
        })?;
        let mut command = sandboxed_command(&helper)?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().map_err(|err| Failure {
            unavailable: true,
            message: format!("could not start the preview sandbox: {err}"),
        })?;
        let stdin = child.stdin.take();
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failure {
                unavailable: false,
                message: "the preview helper has no output pipe".into(),
            });
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let result = protocol::read_message::<_, Response>(&mut stdout);
                let failed = result.is_err();
                if tx.send(result).is_err() || failed {
                    break;
                }
            }
        });
        Ok(HelperProcess { child, stdin, rx })
    }

    fn exchange(
        &mut self,
        kind: NativeKind,
        path: &Path,
        max: u32,
        page: usize,
        timeout: Duration,
    ) -> Result<Response, Failure> {
        self.exchange_until(kind, path, max, page, timeout, None)
    }

    /// Sends one request and waits up to `timeout`. Checks `cancel` every 25 ms so a
    /// superseded PDF job can stop its helper during a long page render.
    fn exchange_until(
        &mut self,
        kind: NativeKind,
        path: &Path,
        max: u32,
        page: usize,
        timeout: Duration,
        cancel: Option<&AtomicBool>,
    ) -> Result<Response, Failure> {
        let request = Request {
            command: kind.command(),
            path: path.display().to_string(),
            max,
            page,
        };
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(Failure {
                unavailable: false,
                message: "the preview helper has no input pipe".into(),
            });
        };
        if let Err(err) = protocol::write_message(stdin, &request) {
            return Err(Failure {
                unavailable: false,
                message: format!("could not send the preview request: {err}"),
            });
        }
        let started = Instant::now();
        let outcome = loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                break Err(Failure {
                    unavailable: false,
                    message: "the preview was cancelled".into(),
                });
            }
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                break Err(Failure {
                    unavailable: false,
                    message: format!(
                        "the preview helper timed out after {} seconds",
                        timeout.as_secs()
                    ),
                });
            }
            let wait = (timeout - elapsed).min(Duration::from_millis(25));
            match self.rx.recv_timeout(wait) {
                Ok(Ok(response)) => break Ok(response),
                Ok(Err(err)) => {
                    break Err(Failure {
                        unavailable: false,
                        message: format!("the preview helper failed: {err}"),
                    });
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(Failure {
                        unavailable: false,
                        message: "the preview helper stopped".into(),
                    });
                }
            }
        };
        let response = outcome?;
        match response {
            Response::Error { code, message } => Err(Failure {
                unavailable: code == ErrorCode::Unavailable,
                message,
            }),
            other => Ok(other),
        }
    }

    fn finish(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Renders a macOS Quick Look page image for an Office file. Quick Look cannot start inside
/// the helper's sandbox, so this runs in the host worker; failures fall back to the helper's
/// sandboxed text extraction.
#[cfg(target_os = "macos")]
fn rendered_office(path: &Path, max: u32) -> Option<Response> {
    let (width, height, rgba) = nimbus_preview::office::rendered_page(path, max)?;
    Some(Response::Ok(Payload::Pages {
        pages: vec![protocol::EmbeddedImage {
            width,
            height,
            rgba: protocol::base64_encode(&rgba),
        }],
        total: 1,
    }))
}

/// Runs one helper request inside the sandbox and waits at most [`TIMEOUT`] for the answer.
pub fn request(kind: NativeKind, path: &Path, max: u32) -> Result<Response, Failure> {
    #[cfg(target_os = "macos")]
    if kind == NativeKind::Office
        && let Some(response) = rendered_office(path, max)
    {
        return Ok(response);
    }
    let mut helper = HelperProcess::spawn()?;
    let timeout = if matches!(kind, NativeKind::Pdf | NativeKind::Office) {
        PDF_TIMEOUT
    } else {
        TIMEOUT
    };
    let result = helper.exchange(kind, path, max, 0, timeout);
    helper.finish();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_kinds_follow_common_extensions() {
        assert_eq!(
            NativeKind::for_path(Path::new("/a/doc.PDF")),
            Some(NativeKind::Pdf)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/logo.SVG")),
            Some(NativeKind::Svg)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/photo.heic")),
            Some(NativeKind::Raster)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/shot.cr2")),
            Some(NativeKind::Raw)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/clip.mp4")),
            Some(NativeKind::VideoFrame)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/song.mp3")),
            Some(NativeKind::Audio)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/report.DOCX")),
            Some(NativeKind::Office)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/budget.xlsx")),
            Some(NativeKind::Office)
        );
        assert_eq!(
            NativeKind::for_path(Path::new("/a/slides.pptx")),
            Some(NativeKind::Office)
        );
        assert_eq!(NativeKind::for_path(Path::new("/a/notes.rs")), None);
        assert_eq!(NativeKind::for_path(Path::new("/a/noext")), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_profile_denies_network_by_default() {
        assert!(MACOS_PROFILE.contains("(deny default)"));
        assert!(!MACOS_PROFILE.contains("network"));
        let command = sandboxed_command(Path::new("/bin/echo")).expect("sandbox command");
        let program = command.get_program().to_string_lossy().into_owned();
        assert_eq!(program, "/usr/bin/sandbox-exec");
    }

    #[cfg(windows)]
    #[test]
    fn windows_reports_the_sandbox_as_unavailable() {
        let failure = sandboxed_command(Path::new("C:\\preview.exe")).expect_err("no sandbox");
        assert!(failure.unavailable);
    }
}
