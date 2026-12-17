//! Preview content and caches: images and text on worker threads, folder listings on
//! worker threads, and syntax colour classes mapped from the active palette.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, SystemTime};

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use fm_core::Listing;
use fm_fs::{FsError, FsErrorKind};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

use crate::cache::ThumbStore;
use crate::palette::Palette;
use crate::preview_pool::{DecodeResult, ImagePool, PRIORITY_PREVIEW, PRIORITY_THUMB};

/// Most bytes read from a text file for a preview (1 MiB, as in the plan).
pub const TEXT_LIMIT: usize = 1024 * 1024;

/// Longest line kept, in bytes. Longer lines are cut with an ellipsis.
pub const LINE_LIMIT: usize = 16 * 1024;

/// Longest edge for grid thumbnails.
pub const THUMB_MAX: u32 = 192;
/// Longest edge for side pane and Miller preview images.
pub const PREVIEW_MAX: u32 = 1024;
/// Longest edge for Quick Look images, which can fill a larger card.
pub const QUICK_LOOK_MAX: u32 = 2048;

/// Default memory budget for decoded preview textures (64 MiB).
const MEMORY_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// One image being decoded by the shared worker pool.
struct Pending {
    rx: Receiver<DecodeResult>,
}

struct CachedTexture {
    texture: Option<TextureHandle>,
    bytes: usize,
}

/// Decoded image textures, one per path and size, least-recently-used dropped first.
/// Decoding runs on a small worker pool, so a folder of large photos does not stall the
/// frame. Memory is bounded by texture count and by a 64 MiB byte budget.
pub struct ThumbCache {
    textures: HashMap<(PathBuf, u32), CachedTexture>,
    pending: HashMap<(PathBuf, u32), Pending>,
    order: Vec<(PathBuf, u32)>,
    capacity: usize,
    budget_bytes: usize,
    used_bytes: usize,
    pool: ImagePool,
}

impl ThumbCache {
    /// A memory-only cache that keeps `capacity` textures.
    pub fn new(capacity: usize) -> Self {
        ThumbCache {
            textures: HashMap::new(),
            pending: HashMap::new(),
            order: Vec::new(),
            capacity,
            budget_bytes: MEMORY_BUDGET_BYTES,
            used_bytes: 0,
            pool: ImagePool::new(image_workers(), None),
        }
    }

    /// A cache that keeps `capacity` textures and also reads and writes the disk store.
    pub fn with_store(capacity: usize, store: ThumbStore) -> Self {
        ThumbCache {
            textures: HashMap::new(),
            pending: HashMap::new(),
            order: Vec::new(),
            capacity,
            budget_bytes: MEMORY_BUDGET_BYTES,
            used_bytes: 0,
            pool: ImagePool::new(image_workers(), Some(store)),
        }
    }

    /// The texture for `path`, decoded at most `max` pixels on the long edge. `None` while the
    /// decode is still running, and for files that are not images or cannot be decoded.
    pub fn texture(&mut self, ctx: &Context, path: &Path, max: u32) -> Option<TextureHandle> {
        let key = (path.to_path_buf(), max);
        if let Some(found) = self.cached_texture(&key) {
            return found;
        }
        // A decoded preview texture is sharp enough for the small grid thumbnail.
        if max == THUMB_MAX
            && let Some(found) = self.cached_texture(&(path.to_path_buf(), PREVIEW_MAX))
        {
            return found;
        }
        // While the sharp preview decodes, show the small grid thumbnail if it is ready.
        let fallback = if max == PREVIEW_MAX {
            self.cached_texture(&(path.to_path_buf(), THUMB_MAX))
                .flatten()
        } else {
            None
        };
        if let Some(pending) = self.pending.get(&key) {
            match pending.rx.try_recv() {
                Ok(DecodeResult::Ready(width, height, rgba)) => {
                    self.pending.remove(&key);
                    let name = format!("{}@{max}", path.display());
                    let image = ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                    let texture = ctx.load_texture(name, image, TextureOptions::LINEAR);
                    self.insert(key, Some(texture.clone()), width * height * 4);
                    return Some(texture);
                }
                Ok(DecodeResult::Failed) => {
                    self.pending.remove(&key);
                    self.insert(key, None, 0);
                    return fallback;
                }
                Ok(DecodeResult::Cancelled) => {
                    self.pending.remove(&key);
                    ctx.request_repaint();
                    return fallback;
                }
                Err(TryRecvError::Empty) => {
                    self.wake(ctx);
                    return fallback;
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending.remove(&key);
                    self.insert(key, None, 0);
                    return fallback;
                }
            }
        }
        let high_priority = max > THUMB_MAX;
        if self.pending.len() < 8 || high_priority {
            let (tx, rx) = mpsc::channel();
            let priority = if high_priority {
                PRIORITY_PREVIEW
            } else {
                PRIORITY_THUMB
            };
            self.pool.submit(path.to_path_buf(), max, priority, tx);
            self.pending.insert(key, Pending { rx });
            self.wake(ctx);
        }
        fallback
    }

    fn cached_texture(&mut self, key: &(PathBuf, u32)) -> Option<Option<TextureHandle>> {
        let texture = self.textures.get(key)?.texture.clone();
        self.touch(key);
        Some(texture)
    }

    fn wake(&self, ctx: &Context) {
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn touch(&mut self, key: &(PathBuf, u32)) {
        if let Some(position) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(position);
            self.order.push(key.clone());
        }
    }

    fn insert(&mut self, key: (PathBuf, u32), texture: Option<TextureHandle>, pixel_bytes: usize) {
        if let Some(old) = self.textures.remove(&key) {
            self.used_bytes = self.used_bytes.saturating_sub(old.bytes);
        }
        self.order.retain(|entry| entry != &key);
        self.order.push(key.clone());
        self.textures.insert(
            key,
            CachedTexture {
                texture,
                bytes: pixel_bytes,
            },
        );
        self.used_bytes = self.used_bytes.saturating_add(pixel_bytes);
        while self.order.len() > self.capacity || self.used_bytes > self.budget_bytes {
            if self.order.is_empty() {
                break;
            }
            let oldest = self.order.remove(0);
            if let Some(old) = self.textures.remove(&oldest) {
                self.used_bytes = self.used_bytes.saturating_sub(old.bytes);
            }
        }
    }

    /// Whether a decode for this path and size is still running.
    pub fn is_pending(&self, path: &Path, max: u32) -> bool {
        self.pending.contains_key(&(path.to_path_buf(), max))
    }

    /// Forgets everything, so changed files show their new content.
    pub fn clear(&mut self) {
        self.textures.clear();
        self.pending.clear();
        self.order.clear();
        self.used_bytes = 0;
        self.pool.cancel_pending();
    }

    /// How many textures are held.
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    /// Whether no textures are held.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// How many decodes are running.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

fn image_workers() -> usize {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(2)
        .clamp(1, 4)
}

/// A folder listing read on a worker thread, kept for the preview column and side pane.
pub struct FolderCache {
    entries: HashMap<PathBuf, Listing>,
    pending: HashMap<PathBuf, Receiver<Listing>>,
    order: Vec<PathBuf>,
    capacity: usize,
}

impl FolderCache {
    /// A cache that keeps `capacity` listings.
    pub fn new(capacity: usize) -> Self {
        FolderCache {
            entries: HashMap::new(),
            pending: HashMap::new(),
            order: Vec::new(),
            capacity,
        }
    }

    /// The listing for `path`, or `None` while a worker is reading it. Never reads on the
    /// calling thread.
    pub fn listing(&mut self, ctx: &Context, path: &Path) -> Option<&Listing> {
        if self.entries.contains_key(path) {
            return self.entries.get(path);
        }
        if self.pending.contains_key(path) {
            let received = self.pending.get(path).map(|rx| rx.try_recv());
            match received {
                Some(Ok(listing)) => {
                    self.pending.remove(path);
                    self.insert(path.to_path_buf(), listing);
                }
                Some(Err(TryRecvError::Empty)) => {
                    self.wake(ctx);
                    return None;
                }
                Some(Err(TryRecvError::Disconnected)) => {
                    self.pending.remove(path);
                    self.insert(
                        path.to_path_buf(),
                        Listing {
                            entries: Vec::new(),
                            error: Some(FsError::new(
                                FsErrorKind::Other,
                                "Could not read this folder",
                            )),
                        },
                    );
                }
                None => {}
            }
            return self.entries.get(path);
        }
        if self.pending.len() < 4 {
            let (tx, rx) = mpsc::channel();
            let source = path.to_path_buf();
            std::thread::spawn(move || {
                let _ = tx.send(fm_core::list_dir(&source));
            });
            self.pending.insert(path.to_path_buf(), rx);
            self.wake(ctx);
        }
        None
    }

    fn wake(&self, ctx: &Context) {
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn insert(&mut self, path: PathBuf, listing: Listing) {
        self.order.retain(|p| p != &path);
        self.order.push(path.clone());
        self.entries.insert(path, listing);
        while self.entries.len() > self.capacity {
            let Some(oldest) = self.order.first().cloned() else {
                break;
            };
            self.order.remove(0);
            self.entries.remove(&oldest);
        }
    }

    /// How many listings are held.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no listings are held.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Forgets every listing, so changed folders are read again.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
        self.order.clear();
    }
}

/// The syntax role of a piece of text, independent of the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Unclassified text.
    Plain,
    /// A comment.
    Comment,
    /// A keyword or storage word such as `fn`, `let` or `if`.
    Keyword,
    /// A string or character literal.
    String,
    /// A number.
    Number,
    /// A type or class name.
    Type,
    /// A function name.
    Function,
    /// A constant or enum value.
    Constant,
    /// A macro name.
    Macro,
    /// An operator.
    Operator,
}

/// One styled run of text on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// How to colour the run.
    pub class: Class,
    /// The text itself.
    pub text: String,
}

/// A text file read for preview: a byte cap, a binary check and per-line spans.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextPreview {
    /// The file has a NUL byte in its first 4 KiB.
    pub binary: bool,
    /// The file was larger than the cap and only the start is shown.
    pub truncated: bool,
    /// The file could not be read.
    pub unreadable: bool,
    /// Lines of styled spans, capped at `LINE_LIMIT` bytes each.
    pub lines: Vec<Vec<Span>>,
    /// Parsed Markdown blocks for `.md` and `.markdown` files.
    pub markdown: Option<Vec<crate::markdown::Block>>,
    /// Wrapped rows cached per column width, with the last used width at the end.
    pub wrapped: Vec<(usize, Vec<Vec<Span>>)>,
}

impl TextPreview {
    /// A preview for a file that could not be read.
    pub fn unreadable() -> Self {
        TextPreview {
            unreadable: true,
            ..Default::default()
        }
    }

    /// Wrapped rows for `cols` monospace characters, cached for a few widths.
    pub fn wrapped_rows(&mut self, cols: usize) -> &[Vec<Span>] {
        if self.markdown.is_some() {
            return &[];
        }
        let cols = cols.max(8);
        if let Some(index) = self.wrapped.iter().rposition(|(width, _)| *width == cols) {
            let entry = self.wrapped.remove(index);
            self.wrapped.push(entry);
        } else {
            let rows = wrap_lines(&self.lines, cols);
            self.wrapped.push((cols, rows));
            if self.wrapped.len() > 4 {
                self.wrapped.remove(0);
            }
        }
        match self.wrapped.last() {
            Some((_, rows)) => rows,
            None => &[],
        }
    }
}

/// What the cache has for a text file right now.
pub enum TextState<'a> {
    /// The preview is ready.
    Ready(&'a TextPreview),
    /// A worker is still reading or highlighting the file.
    Pending,
}

struct TextEntry {
    modified: Option<SystemTime>,
    size: Option<u64>,
    preview: TextPreview,
}

struct TextPending {
    modified: Option<SystemTime>,
    size: Option<u64>,
    rx: Receiver<TextPreview>,
}

/// Text previews, read and highlighted on worker threads and kept for the last files seen.
pub struct TextCache {
    entries: HashMap<PathBuf, TextEntry>,
    pending: HashMap<PathBuf, TextPending>,
    order: Vec<PathBuf>,
    capacity: usize,
}

impl TextCache {
    /// A cache that keeps `capacity` previews.
    pub fn new(capacity: usize) -> Self {
        TextCache {
            entries: HashMap::new(),
            pending: HashMap::new(),
            order: Vec::new(),
            capacity,
        }
    }

    /// The preview for `path`. When the file is new or changed, a worker starts and this
    /// call returns `Pending`.
    pub fn preview(
        &mut self,
        ctx: &Context,
        path: &Path,
        modified: Option<SystemTime>,
        size: Option<u64>,
        cols: usize,
    ) -> TextState<'_> {
        let fresh = self
            .entries
            .get(path)
            .is_some_and(|entry| entry.modified == modified && entry.size == size);
        if !fresh {
            let same_pending = self
                .pending
                .get(path)
                .is_some_and(|pending| pending.modified == modified && pending.size == size);
            if same_pending {
                let received = self.pending.get(path).map(|pending| pending.rx.try_recv());
                match received {
                    Some(Ok(preview)) => {
                        self.pending.remove(path);
                        self.insert(path.to_path_buf(), modified, size, preview);
                    }
                    Some(Err(TryRecvError::Disconnected)) => {
                        self.pending.remove(path);
                        self.insert(
                            path.to_path_buf(),
                            modified,
                            size,
                            TextPreview::unreadable(),
                        );
                    }
                    Some(Err(TryRecvError::Empty)) | None => {}
                }
            } else if self.pending.contains_key(path) {
                self.pending.remove(path);
            }
            let has_pending = self
                .pending
                .get(path)
                .is_some_and(|pending| pending.modified == modified && pending.size == size);
            let has_entry = self
                .entries
                .get(path)
                .is_some_and(|entry| entry.modified == modified && entry.size == size);
            if !has_pending && !has_entry && self.pending.len() < 4 {
                let (tx, rx) = mpsc::channel();
                let source = path.to_path_buf();
                std::thread::spawn(move || {
                    let _ = tx.send(load_text(&source));
                });
                self.pending
                    .insert(path.to_path_buf(), TextPending { modified, size, rx });
            }
        }
        if self
            .pending
            .get(path)
            .is_some_and(|pending| pending.modified == modified && pending.size == size)
        {
            self.wake(ctx);
        }
        if let Some(entry) = self.entries.get_mut(path)
            && entry.modified == modified
            && entry.size == size
        {
            entry.preview.wrapped_rows(cols);
        }
        match self.entries.get(path) {
            Some(entry) if entry.modified == modified && entry.size == size => {
                TextState::Ready(&entry.preview)
            }
            _ => TextState::Pending,
        }
    }

    fn wake(&self, ctx: &Context) {
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn insert(
        &mut self,
        path: PathBuf,
        modified: Option<SystemTime>,
        size: Option<u64>,
        preview: TextPreview,
    ) {
        self.order.retain(|p| p != &path);
        self.order.push(path.clone());
        self.entries.insert(
            path,
            TextEntry {
                modified,
                size,
                preview,
            },
        );
        while self.entries.len() > self.capacity {
            let Some(oldest) = self.order.first().cloned() else {
                break;
            };
            self.order.remove(0);
            self.entries.remove(&oldest);
        }
    }

    /// Forgets every preview, so changed files are read again.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
        self.order.clear();
    }
}

fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    // two-face bundles Sublime's defaults plus bat's extra languages (TypeScript, TOML,
    // Dockerfile, Kotlin and more), so previews highlight far more file types.
    SET.get_or_init(two_face::syntax::extra_newlines)
}

/// Reads a text file with the byte cap, refuses binary input, splits lines, caps long
/// lines and highlights with syntect. Runs on a worker thread.
pub fn load_text(path: &Path) -> TextPreview {
    let Ok(file) = std::fs::File::open(path) else {
        return TextPreview::unreadable();
    };
    let mut bytes = Vec::new();
    if file
        .take((TEXT_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return TextPreview::unreadable();
    }
    if bytes.is_empty() {
        return TextPreview::default();
    }
    if looks_binary(&bytes) {
        return TextPreview {
            binary: true,
            ..Default::default()
        };
    }
    let truncated = bytes.len() > TEXT_LIMIT;
    if truncated {
        bytes.truncate(TEXT_LIMIT);
    }
    let text = String::from_utf8_lossy(&bytes);
    let set = syntax_set();
    let syntax = find_syntax_for_file(set, path, &text);
    let lines = highlight_source(set, &text, syntax);
    let mut markdown = is_markdown(path).then(|| crate::markdown::parse(&text));
    if let Some(blocks) = &mut markdown {
        highlight_markdown(set, blocks);
    }
    TextPreview {
        binary: false,
        truncated,
        unreadable: false,
        lines,
        markdown,
        wrapped: Vec::new(),
    }
}

/// Whether the start of a file looks like binary data: a NUL byte, or many control bytes.
fn looks_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(4096)];
    if sample.is_empty() {
        return false;
    }
    if sample.contains(&0) {
        return true;
    }
    let control = sample
        .iter()
        .filter(|&&b| b < 0x09 || (b > 0x0d && b < 0x20) || b == 0x7f)
        .count();
    control * 10 > sample.len()
}

/// Fills the highlighted spans of every Markdown code block.
pub fn highlight_markdown(set: &SyntaxSet, blocks: &mut [crate::markdown::Block]) {
    for block in blocks {
        if let crate::markdown::Block::Code {
            language,
            text,
            spans,
        } = block
        {
            let syntax = find_syntax_for_language(set, language.as_deref());
            *spans = highlight_source(set, text, syntax);
        }
    }
}

fn usable(syntax: Option<&SyntaxReference>) -> Option<&SyntaxReference> {
    syntax.filter(|syntax| syntax.name != "Plain Text")
}

/// Maps common file extensions and Markdown language names to a token or extension that the
/// bundled syntax set knows.
fn syntax_alias(name: &str) -> &str {
    match name {
        "js" | "mjs" | "cjs" | "jsx" | "node" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "py" | "py3" | "python3" => "python",
        "sh" | "shell" | "zsh" | "console" => "bash",
        "rb" => "ruby",
        "yml" => "yaml",
        "md" | "mdx" => "markdown",
        "c++" | "cc" | "cxx" | "hpp" | "hxx" | "h++" => "cpp",
        "cs" | "csharp" => "c#",
        "kt" | "kts" => "kotlin",
        "rs" => "rust",
        "golang" => "go",
        "docker" => "dockerfile",
        "make" => "makefile",
        "jsonc" | "json5" => "json",
        "dotenv" => "env",
        "hcl" | "tf" | "tfvars" => "terraform",
        "proto" => "protobuf",
        "gql" => "graphql",
        "tex" | "latex" | "ltx" => "latex",
        "bib" => "bibtex",
        "objc" => "objective-c",
        "objc++" => "objective-c++",
        "fsharp" => "f#",
        "ex" | "exs" => "elixir",
        "cljs" | "cljc" | "edn" => "clojure",
        "sol" => "solidity",
        "jl" => "julia",
        "asm" | "nasm" | "yasm" | "s" => "asm",
        "sv" => "systemverilog",
        "vhd" => "vhdl",
        "sc" => "scala",
        "gvy" => "groovy",
        "phtml" => "php",
        _ => name,
    }
}

fn find_syntax_for_file<'a>(
    set: &'a SyntaxSet,
    path: &Path,
    text: &str,
) -> Option<&'a SyntaxReference> {
    // Full names first: Dockerfile, Makefile, CMakeLists.txt, Cargo.lock, .gitignore, go.mod.
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_ascii_lowercase());
    if let Some(syntax) = usable(
        name.as_deref()
            .and_then(|name| set.find_syntax_by_token(name)),
    ) {
        return Some(syntax);
    }
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if let Some(syntax) = usable(extension.as_deref().and_then(|ext| {
        let alias = syntax_alias(ext);
        set.find_syntax_by_token(alias)
            .or_else(|| set.find_syntax_by_extension(ext))
            .or_else(|| set.find_syntax_by_extension(alias))
    })) {
        return Some(syntax);
    }
    let first = text.lines().next().unwrap_or_default();
    usable(set.find_syntax_by_first_line(first))
}

fn find_syntax_for_language<'a>(
    set: &'a SyntaxSet,
    language: Option<&str>,
) -> Option<&'a SyntaxReference> {
    let raw = language?.trim().trim_start_matches('.');
    let language = raw
        .split([',', '{'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_lowercase();
    if language.is_empty() {
        return None;
    }
    let alias = match language.as_str() {
        "fs" | "fsharp" => "f#",
        _ => syntax_alias(&language),
    };
    usable(set.find_syntax_by_token(alias))
        .or_else(|| usable(set.find_syntax_by_extension(alias)))
        .or_else(|| usable(set.find_syntax_by_token(&language)))
        .or_else(|| usable(set.find_syntax_by_extension(&language)))
}

/// Splits text into lines and highlights each line, preserving parser state across lines.
fn highlight_source(
    set: &SyntaxSet,
    text: &str,
    syntax: Option<&SyntaxReference>,
) -> Vec<Vec<Span>> {
    let mut state = syntax.map(ParseState::new);
    let mut stack = ScopeStack::new();
    let mut lines: Vec<Vec<Span>> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let newline = rest.find('\n');
        let (piece, next) = match newline {
            Some(index) => (&rest[..index], &rest[index + 1..]),
            None => (rest, ""),
        };
        let piece = piece.strip_suffix('\r').unwrap_or(piece);
        let line = cap_line(piece);
        let mut spans = Vec::new();
        match state.as_mut() {
            Some(parser) => highlight_line(
                parser,
                set,
                &mut stack,
                &line,
                newline.is_some(),
                &mut spans,
            ),
            None => push_span(&mut spans, Class::Plain, &line),
        }
        lines.push(spans);
        rest = next;
    }
    lines
}

/// Splits each line into monospace rows of at most `cols` characters, keeping span styles.
fn wrap_lines(lines: &[Vec<Span>], cols: usize) -> Vec<Vec<Span>> {
    let cols = cols.max(1);
    let mut rows = Vec::new();
    for line in lines {
        let mut row: Vec<Span> = Vec::new();
        let mut count = 0usize;
        for span in line {
            for ch in span.text.chars() {
                if count >= cols {
                    rows.push(std::mem::take(&mut row));
                    count = 0;
                }
                push_char(&mut row, span.class, ch);
                count += 1;
            }
        }
        rows.push(row);
    }
    rows
}

fn push_char(row: &mut Vec<Span>, class: Class, ch: char) {
    if let Some(last) = row.last_mut()
        && last.class == class
    {
        last.text.push(ch);
        return;
    }
    row.push(Span {
        class,
        text: ch.to_string(),
    });
}

fn cap_line(line: &str) -> Cow<'_, str> {
    if line.len() <= LINE_LIMIT {
        return Cow::Borrowed(line);
    }
    let mut end = LINE_LIMIT;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    Cow::Owned(format!("{}…", &line[..end]))
}

fn highlight_line(
    parser: &mut ParseState,
    set: &SyntaxSet,
    stack: &mut ScopeStack,
    line: &str,
    had_newline: bool,
    out: &mut Vec<Span>,
) {
    let with_newline;
    let source: &str = if had_newline {
        with_newline = format!("{line}\n");
        &with_newline
    } else {
        line
    };
    let Ok(ops) = parser.parse_line(source, set) else {
        push_span(out, Class::Plain, line);
        return;
    };
    let display_len = line.len();
    let mut cursor = 0usize;
    for (index, op) in ops {
        let end = index.min(display_len);
        if end > cursor {
            push_span(out, class_of(stack), &line[cursor..end]);
            cursor = end;
        }
        let _ = stack.apply(&op);
    }
    if cursor < display_len {
        push_span(out, class_of(stack), &line[cursor..]);
    }
}

fn push_span(out: &mut Vec<Span>, class: Class, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.class == class
    {
        last.text.push_str(text);
        return;
    }
    out.push(Span {
        class,
        text: text.to_string(),
    });
}

fn class_of(stack: &ScopeStack) -> Class {
    for scope in stack.as_slice().iter().rev() {
        let name = format!("{scope}");
        let name = name.as_str();
        if name.starts_with("comment") {
            return Class::Comment;
        }
        if name.starts_with("string") || name.starts_with("constant.character") {
            return Class::String;
        }
        if name.starts_with("constant.numeric") {
            return Class::Number;
        }
        if name.starts_with("constant") {
            return Class::Constant;
        }
        if name.starts_with("keyword.operator") {
            return Class::Operator;
        }
        if name.starts_with("keyword") || name.starts_with("storage") {
            return Class::Keyword;
        }
        if name.starts_with("entity.name.function")
            || name.starts_with("support.function")
            || name.starts_with("variable.function")
        {
            return Class::Function;
        }
        if name.starts_with("entity.name.macro") || name.starts_with("support.macro") {
            return Class::Macro;
        }
        if name.starts_with("entity.name.type")
            || name.starts_with("entity.name.class")
            || name.starts_with("support.type")
            || name.starts_with("support.class")
        {
            return Class::Type;
        }
    }
    Class::Plain
}

/// The colour for a syntax class in the active palette.
pub fn class_color(palette: &Palette, class: Class) -> Color32 {
    if let Some(syntax) = palette.syntax {
        let chosen = match class {
            Class::Keyword => syntax.keyword,
            Class::String => syntax.string,
            Class::Number | Class::Constant => syntax.constant,
            Class::Type => syntax.type_name,
            Class::Macro => syntax.preprocessor,
            _ => None,
        };
        if let Some(color) = chosen {
            return color;
        }
    }
    let (dark, light) = match class {
        Class::Plain => return palette.text,
        Class::Comment => return palette.muted,
        Class::Keyword => ([198, 120, 221], [124, 58, 237]),
        Class::String => ([152, 195, 121], [46, 125, 50]),
        Class::Number => ([209, 154, 102], [180, 83, 9]),
        Class::Type => ([229, 192, 123], [161, 98, 7]),
        Class::Function => ([97, 175, 239], [29, 78, 216]),
        Class::Constant => ([247, 140, 108], [194, 65, 12]),
        Class::Macro => ([86, 182, 194], [14, 116, 144]),
        Class::Operator => ([137, 221, 255], [8, 145, 178]),
    };
    let rgb = if palette.is_dark() { dark } else { light };
    // Pull the hue a little toward the theme's text colour, so it sits on any background.
    mix(
        Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        palette.text,
        0.15,
    )
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// Whether a path has an extension the image decoder is built for.
pub fn is_image(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico")
    )
}

/// Whether a path should be shown as rendered Markdown.
pub fn is_markdown(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown")
    )
}

/// Whether a path should be shown as text.
pub fn is_text(path: &Path) -> bool {
    let is_extension = matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some(
            "txt"
                | "text"
                | "md"
                | "mdown"
                | "markdown"
                | "mdx"
                | "rs"
                | "toml"
                | "json"
                | "jsonc"
                | "json5"
                | "jsonnet"
                | "yaml"
                | "yml"
                | "hcl"
                | "tf"
                | "tfvars"
                | "tfstate"
                | "xml"
                | "xsd"
                | "xsl"
                | "xslt"
                | "svg"
                | "xaml"
                | "rss"
                | "opml"
                | "html"
                | "htm"
                | "xhtml"
                | "shtml"
                | "vue"
                | "svelte"
                | "css"
                | "scss"
                | "sass"
                | "less"
                | "styl"
                | "stylus"
                | "js"
                | "mjs"
                | "cjs"
                | "jsx"
                | "ts"
                | "mts"
                | "cts"
                | "tsx"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "cxx"
                | "hpp"
                | "hxx"
                | "hh"
                | "inl"
                | "ipp"
                | "cs"
                | "csx"
                | "java"
                | "kt"
                | "kts"
                | "scala"
                | "sc"
                | "groovy"
                | "gradle"
                | "gvy"
                | "swift"
                | "dart"
                | "zig"
                | "zon"
                | "nim"
                | "cr"
                | "d"
                | "di"
                | "go"
                | "odin"
                | "v"
                | "sv"
                | "svh"
                | "vh"
                | "vhd"
                | "vhdl"
                | "py"
                | "pyi"
                | "pyw"
                | "pyx"
                | "rb"
                | "php"
                | "phtml"
                | "pl"
                | "pm"
                | "pod"
                | "t"
                | "lua"
                | "r"
                | "rd"
                | "jl"
                | "m"
                | "mm"
                | "matlab"
                | "sol"
                | "vy"
                | "gd"
                | "qml"
                | "hs"
                | "lhs"
                | "ml"
                | "mli"
                | "clj"
                | "cljs"
                | "cljc"
                | "edn"
                | "ex"
                | "exs"
                | "erl"
                | "hrl"
                | "el"
                | "lisp"
                | "cl"
                | "scm"
                | "rkt"
                | "sml"
                | "fs"
                | "fsi"
                | "fsx"
                | "elm"
                | "purs"
                | "idr"
                | "lean"
                | "pas"
                | "pp"
                | "dpr"
                | "ada"
                | "adb"
                | "ads"
                | "cob"
                | "cbl"
                | "ccp"
                | "f"
                | "f77"
                | "for"
                | "f90"
                | "f95"
                | "f03"
                | "f08"
                | "asm"
                | "s"
                | "nasm"
                | "yasm"
                | "inc"
                | "awk"
                | "sh"
                | "bash"
                | "zsh"
                | "fish"
                | "bat"
                | "cmd"
                | "ps1"
                | "psm1"
                | "vim"
                | "zshrc"
                | "ini"
                | "cfg"
                | "conf"
                | "properties"
                | "env"
                | "editorconfig"
                | "gitconfig"
                | "gitignore"
                | "gitattributes"
                | "gitmodules"
                | "gitlog"
                | "mailmap"
                | "log"
                | "csv"
                | "tsv"
                | "http"
                | "rest"
                | "diff"
                | "patch"
                | "lock"
                | "make"
                | "mk"
                | "mak"
                | "cmake"
                | "nix"
                | "ninja"
                | "bazel"
                | "bzl"
                | "tex"
                | "ltx"
                | "sty"
                | "cls"
                | "bib"
                | "rst"
                | "adoc"
                | "ad"
                | "asciidoc"
                | "org"
                | "textile"
                | "typ"
                | "wgsl"
                | "glsl"
                | "vert"
                | "frag"
                | "geom"
                | "comp"
                | "vsh"
                | "fsh"
                | "cue"
                | "rego"
                | "proto"
                | "protobuf"
                | "pbtxt"
                | "graphql"
                | "graphqls"
                | "gql"
                | "sql"
                | "ddl"
                | "dml"
                | "dot"
                | "gv"
                | "groff"
                | "troff"
                | "man"
                | "jq"
                | "tcl"
                | "adp"
                | "asp"
                | "asa"
                | "cfm"
                | "cfc"
                | "cfml"
                | "twig"
                | "j2"
                | "jinja"
                | "jinja2"
                | "erb"
                | "rhtml"
                | "haml"
                | "slim"
                | "builder"
                | "rxml"
                | "cson"
                | "coffee"
                | "robot"
                | "resource"
        )
    );
    if is_extension {
        return true;
    }
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| is_text_file_name(&name.to_ascii_lowercase()))
}

/// Whether a file name with no useful extension is a text file.
fn is_text_file_name(name: &str) -> bool {
    name.starts_with(".env")
        || matches!(
            name,
            "dockerfile"
                | "makefile"
                | "gnumakefile"
                | "cmakelists.txt"
                | "cargo.lock"
                | "pipfile"
                | "go.mod"
                | "go.sum"
                | "gemfile"
                | "rakefile"
                | "vagrantfile"
                | "podfile"
                | "jenkinsfile"
                | "brewfile"
                | "fastfile"
                | "appfile"
                | "thorfile"
                | "snakefile"
                | "sconstruct"
                | "sconscript"
                | "requirements.txt"
                | "requirements.in"
                | "caddyfile"
                | "pkgbuild"
                | "config.ru"
                | ".gitignore"
                | ".gitattributes"
                | ".gitconfig"
                | ".gitmodules"
                | ".mailmap"
                | ".editorconfig"
                | ".bashrc"
                | ".bash_profile"
                | ".bash_aliases"
                | ".bash_functions"
                | ".zshrc"
                | ".zprofile"
                | ".zshenv"
                | ".zlogin"
                | ".profile"
                | ".vimrc"
                | ".gvimrc"
                | ".exrc"
                | ".nvimrc"
                | ".htaccess"
                | "ssh_config"
                | "sshd_config"
                | "authorized_keys"
                | "known_hosts"
        )
}

/// Decodes an image to straight RGBA, honouring EXIF orientation, scaled to fit `max` on
/// the long edge. Reads and writes the disk cache when a store is given.
pub(crate) fn load_or_decode(
    path: &Path,
    max: u32,
    store: Option<&ThumbStore>,
) -> Option<(usize, usize, Vec<u8>)> {
    let key = store.map(|_| {
        let meta = std::fs::metadata(path).ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        ThumbStore::key(path, max, modified, len)
    });
    if let (Some(store), Some(key)) = (store, &key)
        && let Some((width, height, rgba)) = store.load(key)
    {
        return Some((width as usize, height as usize, rgba));
    }
    let decoded = decode_rgba(path, max)?;
    if let (Some(store), Some(key)) = (store, &key) {
        let _ = store.store(key, decoded.0 as u32, decoded.1 as u32, &decoded.2);
    }
    Some(decoded)
}

/// Decodes an image to straight RGBA, applies its EXIF orientation, and scales it to fit
/// `max` on the long edge.
fn decode_rgba(path: &Path, max: u32) -> Option<(usize, usize, Vec<u8>)> {
    use image::ImageDecoder;
    let is_jpeg = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg")
        });
    if is_jpeg
        && let Some((width, height, rgba)) = nimbus_preview::embedded::jpeg_preview(path, max)
    {
        return Some((width as usize, height as usize, rgba));
    }
    let mut reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let rgba = image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    let raw = rgba.into_raw();
    let (width, height, raw) = nimbus_preview::resize_rgba_to_fit(&raw, width, height, max)
        .unwrap_or((width, height, raw));
    Some((width as usize, height as usize, raw))
}

/// The first `max_bytes` of a text file, or `None` when it looks binary or cannot be read.
pub fn text_head(path: &Path, max_bytes: usize) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut bytes).ok()?;
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_files_are_read_up_to_the_cap() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("note.txt");
        std::fs::write(&path, b"hello world").expect("write");
        assert_eq!(text_head(&path, 5).as_deref(), Some("hello"));
    }

    #[test]
    fn binary_files_are_refused() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("blob.bin");
        std::fs::write(&path, [0u8, 1, 2, 3]).expect("write");
        assert!(text_head(&path, 1024).is_none());
    }

    #[test]
    fn extensions_are_recognised() {
        assert!(is_image(Path::new("/a/b.png")));
        assert!(!is_image(Path::new("/a/b.rs")));
        assert!(is_text(Path::new("/a/b.rs")));
        assert!(is_text(Path::new("/a/b.tsx")));
        assert!(is_text(Path::new("/a/b.toml")));
        assert!(is_text(Path::new("/a/b.kt")));
    }

    #[test]
    fn more_source_languages_are_highlighted() {
        let dir = tempfile::tempdir().expect("temp");
        let cases = [
            ("main.ts", "const answer: number = 42;\n// note\n"),
            (
                "App.tsx",
                "export const App = () => <div className=\"x\">hi</div>;\n",
            ),
            ("Cargo.toml", "name = \"demo\"\ncount = 1\n"),
            ("Dockerfile", "# build\nFROM rust:1\n"),
            ("Main.kt", "fun main() { println(\"hi\") }\n"),
            ("Main.swift", "let answer = 42\nprint(\"hi\")\n"),
            ("main.zig", "const std = @import(\"std\");\n"),
            ("config.yaml", "key: \"value\"\n"),
            ("index.jsx", "const x = <div>{1}</div>;\n"),
            ("script.mjs", "const n = 1;\n"),
        ];
        for (name, body) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, body).expect("write");
            let preview = load_text(&path);
            let colored = preview
                .lines
                .iter()
                .flatten()
                .any(|span| span.class != Class::Plain);
            assert!(colored, "{name} was not highlighted");
        }
    }

    #[test]
    fn extra_file_names_and_language_aliases_are_recognised() {
        for name in [
            "Dockerfile",
            "Makefile",
            "CMakeLists.txt",
            "Cargo.lock",
            ".gitignore",
            ".env.local",
            "go.mod",
            "Gemfile",
            "requirements.txt",
        ] {
            let path = Path::new("/a").join(name);
            assert!(is_text(&path), "{name} is text");
            let set = syntax_set();
            assert!(
                find_syntax_for_file(set, &path, "").is_some(),
                "{name} has a syntax"
            );
        }
        let set = syntax_set();
        for (language, expected) in [
            ("ts", "TypeScript"),
            ("tsx", "TypeScriptReact"),
            ("jsx", "JavaScript"),
            ("shell", "Bourne Again Shell (bash)"),
            ("docker", "Dockerfile"),
            ("jsonc", "JSON"),
            ("csharp", "C#"),
            ("golang", "Go"),
            ("fsharp", "F#"),
            ("objc", "Objective-C"),
            ("toml", "TOML"),
            ("kotlin", "Kotlin"),
            ("swift", "Swift"),
            ("proto", "Protocol Buffer"),
        ] {
            let syntax = find_syntax_for_language(set, Some(language)).expect(language);
            assert_eq!(syntax.name, expected, "{language}");
        }
    }

    #[test]
    fn markdown_code_blocks_highlight_alias_languages() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("notes.md");
        std::fs::write(
            &path,
            "```ts\nconst n: number = 1;\n```\n\n```toml\nkey = \"value\"\n```\n\n```jsonc\n{\"a\": 1}\n```\n",
        )
        .expect("write");
        let preview = load_text(&path);
        let blocks = preview.markdown.expect("blocks");
        let mut code = blocks.iter().filter_map(|block| match block {
            crate::markdown::Block::Code { spans, .. } => Some(spans),
            _ => None,
        });
        for _ in 0..3 {
            let spans = code.next().expect("code block");
            assert!(
                spans
                    .iter()
                    .flatten()
                    .any(|span| span.class != Class::Plain),
                "code block was not highlighted"
            );
        }
    }

    #[test]
    fn markdown_previews_parse_rendered_blocks() {
        assert!(is_markdown(Path::new("/a/readme.MD")));
        assert!(is_markdown(Path::new("/a/notes.markdown")));
        assert!(!is_markdown(Path::new("/a/notes.txt")));
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("notes.md");
        std::fs::write(&path, "# Heading\n\n- item\n\n**bold** text\n").expect("write");
        let preview = load_text(&path);
        let blocks = preview.markdown.expect("markdown blocks");
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, crate::markdown::Block::Heading { level: 1, .. }))
        );
        assert!(
            blocks
                .iter()
                .any(|block| matches!(block, crate::markdown::Block::ListItem { .. }))
        );
    }

    #[test]
    fn markdown_code_blocks_are_highlighted() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("notes.md");
        std::fs::write(
            &path,
            "# Notes\n\n```rust\nfn main() {\n    let x = 42;\n    let s = \"hi\";\n}\n```\n",
        )
        .expect("write");
        let preview = load_text(&path);
        let blocks = preview.markdown.expect("markdown blocks");
        let crate::markdown::Block::Code {
            language,
            text,
            spans,
        } = blocks
            .iter()
            .find(|block| matches!(block, crate::markdown::Block::Code { .. }))
            .expect("code block")
        else {
            panic!("expected a code block");
        };
        assert_eq!(language.as_deref(), Some("rust"));
        assert!(text.contains("let x = 42;"));
        let classes: Vec<Class> = spans.iter().flatten().map(|span| span.class).collect();
        assert!(classes.contains(&Class::Keyword), "keyword highlighted");
        assert!(classes.contains(&Class::Number), "number highlighted");
        assert!(classes.contains(&Class::String), "string highlighted");
    }

    #[test]
    fn syntax_colours_come_from_the_theme_when_set() {
        let mut palette = Palette::placeholder(true);
        palette.syntax = Some(crate::palette::SyntaxColors {
            keyword: Some(Color32::from_rgb(1, 2, 3)),
            string: None,
            constant: None,
            type_name: None,
            preprocessor: None,
        });
        assert_eq!(
            class_color(&palette, Class::Keyword),
            Color32::from_rgb(1, 2, 3)
        );
        assert_ne!(
            class_color(&palette, Class::String),
            Color32::from_rgb(1, 2, 3)
        );
    }

    #[test]
    fn an_image_decodes_to_pixels_and_a_non_image_does_not() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("pixel.png");
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        image.save(&path).expect("save png");
        let (width, height, rgba) = decode_rgba(&path, 8).expect("decode");
        assert!(width <= 8 && height <= 8, "scaled down");
        assert_eq!(rgba.len(), width * height * 4);
        std::fs::write(dir.path().join("nope.png"), b"not an image").expect("write");
        assert!(decode_rgba(&dir.path().join("nope.png"), 8).is_none());
    }

    #[test]
    fn decoding_does_not_change_the_aspect_ratio() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("wide.png");
        let image = image::RgbaImage::from_pixel(400, 100, image::Rgba([200, 100, 0, 255]));
        image.save(&path).expect("save png");
        let (width, height, _) = decode_rgba(&path, 100).expect("decode");
        assert_eq!((width, height), (100, 25));
    }

    #[test]
    fn code_previews_are_highlighted_by_class() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("main.rs");
        std::fs::write(
            &path,
            "// note\nfn main() {\n    let x = 42;\n    let s = \"hi\";\n}\n",
        )
        .expect("write");
        let preview = load_text(&path);
        assert!(!preview.binary && !preview.unreadable && !preview.truncated);
        assert_eq!(preview.lines.len(), 5);
        let classes: Vec<Class> = preview
            .lines
            .iter()
            .flatten()
            .map(|span| span.class)
            .collect();
        assert!(classes.contains(&Class::Comment), "comment highlighted");
        assert!(classes.contains(&Class::Keyword), "keyword highlighted");
        assert!(classes.contains(&Class::Number), "number highlighted");
        assert!(classes.contains(&Class::String), "string highlighted");
        let text: String = preview
            .lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|span| span.text.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("let x = 42;"));
    }

    #[test]
    fn long_lines_wrap_at_the_column_width() {
        let lines = vec![
            vec![Span {
                class: Class::Keyword,
                text: "abcdefghij".into(),
            }],
            Vec::new(),
        ];
        let rows = wrap_lines(&lines, 4);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0][0].text, "abcd");
        assert_eq!(rows[1][0].text, "efgh");
        assert_eq!(rows[2][0].text, "ij");
        assert!(rows[2][0].class == Class::Keyword);
        assert!(rows[3].is_empty());
    }

    #[test]
    fn plain_text_previews_have_no_parser_needed() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "one\ntwo\n").expect("write");
        let preview = load_text(&path);
        assert_eq!(preview.lines.len(), 2);
        assert!(
            preview
                .lines
                .iter()
                .flatten()
                .all(|span| span.class == Class::Plain)
        );
    }

    #[test]
    fn binary_and_missing_files_report_their_state() {
        let dir = tempfile::tempdir().expect("temp");
        let binary = dir.path().join("blob.dat");
        std::fs::write(&binary, [1u8, 0, 2, 0]).expect("write");
        assert!(load_text(&binary).binary);
        let missing = dir.path().join("missing.rs");
        assert!(load_text(&missing).unreadable);
    }

    #[test]
    fn text_previews_stop_at_the_byte_cap_and_line_cap() {
        let dir = tempfile::tempdir().expect("temp");
        let big = dir.path().join("big.txt");
        let block = "a".repeat(TEXT_LIMIT);
        std::fs::write(&big, format!("{block}{block}")).expect("write");
        let preview = load_text(&big);
        assert!(preview.truncated);
        let shown: usize = preview
            .lines
            .iter()
            .flatten()
            .map(|span| span.text.len())
            .sum();
        assert!(shown <= TEXT_LIMIT, "shown {shown}");

        let long = dir.path().join("long.txt");
        let huge_line = "x".repeat(LINE_LIMIT * 2);
        std::fs::write(&long, huge_line).expect("write");
        let preview = load_text(&long);
        let shown: usize = preview
            .lines
            .iter()
            .flatten()
            .map(|span| span.text.len())
            .sum();
        assert!(shown <= LINE_LIMIT + 4, "long line was not capped: {shown}");
    }

    #[test]
    fn syntax_colours_use_the_palette() {
        let dark = Palette::placeholder(true);
        let light = Palette::placeholder(false);
        assert_eq!(class_color(&dark, Class::Plain), dark.text);
        assert_eq!(class_color(&dark, Class::Comment), dark.muted);
        assert_ne!(
            class_color(&dark, Class::Keyword),
            class_color(&dark, Class::Plain)
        );
        assert_ne!(
            class_color(&dark, Class::Keyword),
            class_color(&light, Class::Keyword)
        );
    }

    #[test]
    fn the_text_cache_reads_on_a_worker_and_clears() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("lib.rs");
        std::fs::write(&path, "pub fn a() {}\n").expect("write");
        let meta = std::fs::metadata(&path).expect("meta");
        let ctx = Context::default();
        let mut cache = TextCache::new(4);
        let started = std::time::Instant::now();
        let mut ready = false;
        while started.elapsed() < Duration::from_secs(5) {
            if let TextState::Ready(preview) =
                cache.preview(&ctx, &path, meta.modified().ok(), Some(meta.len()), 80)
            {
                assert!(!preview.lines.is_empty());
                assert!(!preview.wrapped.is_empty());
                ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ready, "worker did not finish in time");
        cache.clear();
        assert!(cache.entries.is_empty());
    }

    #[test]
    fn decoded_thumbnails_use_the_disk_store() {
        let dir = tempfile::tempdir().expect("temp");
        let image_path = dir.path().join("photo.png");
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        image.save(&image_path).expect("save png");
        let store = ThumbStore::new(dir.path().join("thumbs"));
        let first = load_or_decode(&image_path, 16, Some(&store)).expect("decode");
        assert_eq!(store.usage().files, 1);
        let second = load_or_decode(&image_path, 16, Some(&store)).expect("cached");
        assert_eq!(first, second);
        assert!(first.0 <= 16 && first.1 <= 16);
    }

    #[test]
    fn memory_budget_evicts_least_recently_used_textures() {
        let mut cache = ThumbCache::new(10);
        cache.budget_bytes = 30;
        let k1 = (PathBuf::from("/a"), 192);
        let k2 = (PathBuf::from("/b"), 192);
        let k3 = (PathBuf::from("/c"), 192);
        let k4 = (PathBuf::from("/d"), 192);
        cache.insert(k1.clone(), None, 10);
        cache.insert(k2.clone(), None, 10);
        cache.insert(k3.clone(), None, 10);
        assert_eq!(cache.len(), 3);
        cache.touch(&k1);
        cache.insert(k4.clone(), None, 10);
        assert_eq!(cache.used_bytes, 30);
        assert!(cache.textures.contains_key(&k1));
        assert!(!cache.textures.contains_key(&k2));
        assert!(cache.textures.contains_key(&k3));
        assert!(cache.textures.contains_key(&k4));
    }

    #[test]
    fn the_folder_cache_lists_on_a_worker_and_clears() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("a.txt"), b"a").expect("write");
        let ctx = Context::default();
        let mut cache = FolderCache::new(4);
        let started = std::time::Instant::now();
        let mut count = None;
        while started.elapsed() < Duration::from_secs(5) {
            if let Some(listing) = cache.listing(&ctx, dir.path()) {
                count = Some(listing.entries.len());
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(count, Some(1));
        assert_eq!(cache.len(), 1);
        cache.clear();
        assert_eq!(cache.len(), 0);
    }
}
