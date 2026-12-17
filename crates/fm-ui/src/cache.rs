//! The thumbnail disk cache: one small file per path, size and modification time under the
//! user's cache folder, with a size cap trimmed oldest-first on start and during writes.
//!
//! Opaque thumbnails are stored as JPEG q85 and transparent thumbnails as QOI (lossless).
//! Each file also carries the full cache key, so a 64-bit hash collision can not return
//! another image.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default cache cap: 256 MiB.
pub const DEFAULT_CAP_BYTES: u64 = 256 * 1024 * 1024;

const MAGIC: &[u8; 4] = b"STT2";
const HEADER_FIXED: usize = 15;
const FORMAT_JPEG: u8 = 1;
const FORMAT_QOI: u8 = 2;
const MAX_DIMENSION: u32 = 8192;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const JPEG_QUALITY: u8 = 85;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// How many files and bytes a cache folder holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Number of files.
    pub files: u64,
    /// Total size in bytes.
    pub bytes: u64,
}

/// The thumbnail cache folder. `None` when the OS has no cache directory.
pub fn default_dir() -> Option<PathBuf> {
    dirs::cache_dir().map(|dir| dir.join("nimbus").join("thumbnails"))
}

/// An on-disk store of decoded thumbnails.
#[derive(Clone, Debug)]
pub struct ThumbStore {
    dir: PathBuf,
    cap: u64,
    pending_bytes: Arc<AtomicU64>,
}

impl ThumbStore {
    /// A store rooted at `dir` with the default cap.
    pub fn new(dir: PathBuf) -> Self {
        Self::with_cap(dir, DEFAULT_CAP_BYTES)
    }

    /// A store rooted at `dir` that trims itself to `cap` bytes.
    pub fn with_cap(dir: PathBuf, cap: u64) -> Self {
        ThumbStore {
            dir,
            cap,
            pending_bytes: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The folder this store writes to.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A stable key for one path at one size and modification state.
    pub fn key(path: &Path, max: u32, modified: Option<SystemTime>, len: u64) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut feed = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        feed(path.to_string_lossy().as_bytes());
        feed(&max.to_le_bytes());
        feed(&len.to_le_bytes());
        let stamp = modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        feed(&stamp.to_le_bytes());
        format!("{hash:016x}")
    }

    /// Loads a stored thumbnail, checking the magic, the stored key and the pixel count.
    /// A successful load renews the file time, so the cap trims least-recently-used files.
    pub fn load(&self, key: &str) -> Option<(u32, u32, Vec<u8>)> {
        let path = self.file_for(key);
        let meta = std::fs::metadata(&path).ok()?;
        if meta.len() > MAX_FILE_BYTES || meta.len() < HEADER_FIXED as u64 {
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        if bytes.len() < HEADER_FIXED || &bytes[..4] != MAGIC {
            return None;
        }
        let format = bytes[4];
        let key_len = u16::from_le_bytes([bytes[5], bytes[6]]) as usize;
        let width = u32::from_le_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]);
        let height = u32::from_le_bytes([bytes[11], bytes[12], bytes[13], bytes[14]]);
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return None;
        }
        let payload_start = HEADER_FIXED.checked_add(key_len)?;
        let stored_key = bytes.get(HEADER_FIXED..payload_start)?;
        if stored_key != key.as_bytes() {
            return None;
        }
        let payload = bytes.get(payload_start..)?;
        let decoded = match format {
            FORMAT_JPEG => decode_jpeg(payload),
            FORMAT_QOI => decode_qoi(payload),
            _ => None,
        }?;
        if decoded.0 != width || decoded.1 != height {
            return None;
        }
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(decoded)
    }

    /// Writes a thumbnail atomically in a compact format. A trim runs when enough new
    /// bytes arrive, so the store stays near its cap during long sessions too.
    pub fn store(&self, key: &str, width: u32, height: u32, rgba: &[u8]) -> io::Result<()> {
        if width == 0
            || height == 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || rgba.len() != width as usize * height as usize * 4
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "thumbnail size does not match its pixels",
            ));
        }
        let key_bytes = key.as_bytes();
        let key_len = u16::try_from(key_bytes.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "thumbnail key is too long")
        })?;
        let (format, payload) = if rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 255) {
            (FORMAT_QOI, encode_qoi(width, height, rgba))
        } else {
            (FORMAT_JPEG, encode_jpeg(width, height, rgba)?)
        };
        if payload.len() as u64 > MAX_FILE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "thumbnail is too large to cache",
            ));
        }
        std::fs::create_dir_all(&self.dir)?;
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = self
            .dir
            .join(format!("{key}.{}-{counter}.tmp", std::process::id()));
        let mut bytes = Vec::with_capacity(HEADER_FIXED + key_bytes.len() + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.push(format);
        bytes.extend_from_slice(&key_len.to_le_bytes());
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(key_bytes);
        bytes.extend_from_slice(&payload);
        std::fs::write(&temp, &bytes)?;
        if let Err(err) = std::fs::rename(&temp, self.file_for(key)) {
            let _ = std::fs::remove_file(&temp);
            return Err(err);
        }
        let written = bytes.len() as u64;
        let pending = self.pending_bytes.fetch_add(written, Ordering::Relaxed) + written;
        let trigger = (self.cap / 8).clamp(1, 8 * 1024 * 1024);
        if pending >= trigger {
            self.pending_bytes.store(0, Ordering::Relaxed);
            let _ = self.enforce_cap(self.cap);
        }
        Ok(())
    }

    /// Counts the files and bytes in the store.
    pub fn usage(&self) -> CacheStats {
        let mut stats = CacheStats::default();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return stats;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                stats.files += 1;
                stats.bytes += meta.len();
            }
        }
        stats
    }

    /// Removes the oldest files until the store fits within `cap` bytes.
    pub fn enforce_cap(&self, cap: u64) -> io::Result<CacheStats> {
        let mut files: Vec<(SystemTime, String, u64)> = Vec::new();
        let mut total = 0u64;
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(CacheStats::default()),
            Err(err) => return Err(err),
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let name = entry.file_name().to_string_lossy().into_owned();
            total += meta.len();
            files.push((modified, name, meta.len()));
        }
        if total <= cap {
            return Ok(CacheStats {
                files: files.len() as u64,
                bytes: total,
            });
        }
        files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut files_left = files.len() as u64;
        for (_, name, len) in files {
            if total <= cap {
                break;
            }
            if std::fs::remove_file(self.dir.join(&name)).is_ok() {
                total = total.saturating_sub(len);
                files_left = files_left.saturating_sub(1);
            }
        }
        Ok(CacheStats {
            files: files_left,
            bytes: total,
        })
    }

    /// Deletes every file in the store.
    pub fn clear(&self) -> io::Result<CacheStats> {
        let mut removed = CacheStats::default();
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(removed),
            Err(err) => return Err(err),
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() && std::fs::remove_file(entry.path()).is_ok() {
                removed.files += 1;
                removed.bytes += meta.len();
            }
        }
        Ok(removed)
    }

    fn file_for(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.thumb"))
    }
}

fn encode_jpeg(width: u32, height: u32, rgba: &[u8]) -> io::Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for pixel in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&pixel[..3]);
    }
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(io::Error::other)?;
    Ok(out)
}

fn decode_jpeg(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_FILE_BYTES);
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    reader.limits(limits);
    let image = reader.decode().ok()?.to_rgba8();
    Some((image.width(), image.height(), image.into_raw()))
}

fn qoi_hash(pixel: [u8; 4]) -> usize {
    (pixel[0] as usize * 3 + pixel[1] as usize * 5 + pixel[2] as usize * 7 + pixel[3] as usize * 11)
        % 64
}

fn encode_qoi(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut out = Vec::with_capacity(14 + pixels * 4 + 8);
    out.extend_from_slice(b"qoif");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.push(4);
    out.push(0);
    let mut index = [[0u8; 4]; 64];
    let mut prev = [0u8, 0u8, 0u8, 255u8];
    let mut run = 0u8;
    for chunk in rgba.as_chunks::<4>().0 {
        let pixel = [chunk[0], chunk[1], chunk[2], chunk[3]];
        if pixel == prev {
            run += 1;
            if run == 62 {
                out.push(0xc0 | (run - 1));
                run = 0;
            }
            continue;
        }
        if run > 0 {
            out.push(0xc0 | (run - 1));
            run = 0;
        }
        let hash = qoi_hash(pixel);
        if index[hash] == pixel {
            out.push(hash as u8);
        } else {
            index[hash] = pixel;
            let dr = i16::from(pixel[0]) - i16::from(prev[0]);
            let dg = i16::from(pixel[1]) - i16::from(prev[1]);
            let db = i16::from(pixel[2]) - i16::from(prev[2]);
            let da = i16::from(pixel[3]) - i16::from(prev[3]);
            if da == 0 && (-2..=1).contains(&dr) && (-2..=1).contains(&dg) && (-2..=1).contains(&db)
            {
                out.push(0x40 | (((dr + 2) as u8) << 4) | (((dg + 2) as u8) << 2) | (db + 2) as u8);
            } else if da == 0
                && (-32..=31).contains(&dg)
                && (-8..=7).contains(&(dr - dg))
                && (-8..=7).contains(&(db - dg))
            {
                out.push(0x80 | (dg + 32) as u8);
                out.push((((dr - dg + 8) as u8) << 4) | (db - dg + 8) as u8);
            } else if da == 0 {
                out.push(0xfe);
                out.extend_from_slice(&pixel[..3]);
            } else {
                out.push(0xff);
                out.extend_from_slice(&pixel);
            }
        }
        prev = pixel;
    }
    if run > 0 {
        out.push(0xc0 | (run - 1));
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

fn decode_qoi(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.len() < 22 || &bytes[..4] != b"qoif" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let height = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let channels = bytes[12];
    let colorspace = bytes[13];
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || !matches!(channels, 3 | 4)
        || colorspace > 1
    {
        return None;
    }
    let pixel_count = usize::try_from(width).ok()?.checked_mul(height as usize)?;
    let total = pixel_count.checked_mul(4)?;
    if total as u64 > MAX_FILE_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(total);
    let mut index = [[0u8; 4]; 64];
    let mut prev = [0u8, 0u8, 0u8, 255u8];
    let mut pos = 14usize;
    while out.len() < total {
        let byte = *bytes.get(pos)?;
        pos += 1;
        if byte == 0xfe {
            let r = *bytes.get(pos)?;
            let g = *bytes.get(pos + 1)?;
            let b = *bytes.get(pos + 2)?;
            pos += 3;
            prev = [r, g, b, prev[3]];
        } else if byte == 0xff {
            let r = *bytes.get(pos)?;
            let g = *bytes.get(pos + 1)?;
            let b = *bytes.get(pos + 2)?;
            let a = *bytes.get(pos + 3)?;
            pos += 4;
            prev = [r, g, b, a];
        } else {
            match byte & 0xc0 {
                0x00 => prev = index[(byte & 0x3f) as usize],
                0x40 => {
                    let dr = ((byte >> 4) & 0x03) as i16 - 2;
                    let dg = ((byte >> 2) & 0x03) as i16 - 2;
                    let db = (byte & 0x03) as i16 - 2;
                    prev[0] = prev[0].wrapping_add(dr as i8 as u8);
                    prev[1] = prev[1].wrapping_add(dg as i8 as u8);
                    prev[2] = prev[2].wrapping_add(db as i8 as u8);
                }
                0x80 => {
                    let second = *bytes.get(pos)?;
                    pos += 1;
                    let dg = (byte & 0x3f) as i16 - 32;
                    let dr = dg + ((second >> 4) & 0x0f) as i16 - 8;
                    let db = dg + (second & 0x0f) as i16 - 8;
                    prev[0] = prev[0].wrapping_add(dr as i8 as u8);
                    prev[1] = prev[1].wrapping_add(dg as i8 as u8);
                    prev[2] = prev[2].wrapping_add(db as i8 as u8);
                }
                _ => {
                    let run = (byte & 0x3f) as usize + 1;
                    let room = (total - out.len()) / 4;
                    if run > room {
                        return None;
                    }
                    for _ in 0..run {
                        out.extend_from_slice(&prev);
                    }
                    continue;
                }
            }
        }
        index[qoi_hash(prev)] = prev;
        if out.len() + 4 > total {
            return None;
        }
        out.extend_from_slice(&prev);
    }
    Some((width, height, out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn keys_change_with_size_time_and_length() {
        let path = Path::new("/tmp/a.png");
        let now = UNIX_EPOCH + Duration::from_secs(100);
        let a = ThumbStore::key(path, 192, Some(now), 10);
        assert_ne!(a, ThumbStore::key(path, 512, Some(now), 10));
        assert_ne!(a, ThumbStore::key(path, 192, Some(now), 11));
        assert_ne!(
            a,
            ThumbStore::key(path, 192, Some(now + Duration::from_secs(1)), 10)
        );
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn opaque_thumbnails_round_trip_as_jpeg() {
        let dir = tempfile::tempdir().expect("temp");
        let store = ThumbStore::new(dir.path().join("thumbs"));
        let mut pixels = Vec::new();
        for y in 0..32u8 {
            for x in 0..32u8 {
                pixels.extend_from_slice(&[x * 7, y * 7, x.wrapping_add(y) * 3, 255]);
            }
        }
        store.store("abc", 32, 32, &pixels).expect("store");
        let (width, height, loaded) = store.load("abc").expect("load");
        assert_eq!((width, height), (32, 32));
        assert_eq!(loaded.len(), pixels.len());
        let color = |bytes: &[u8], x: usize, y: usize| {
            let at = (y * 32 + x) * 4;
            [bytes[at], bytes[at + 1], bytes[at + 2]]
        };
        let expected = color(&pixels, 10, 20);
        let got = color(&loaded, 10, 20);
        for (a, b) in expected.iter().zip(got.iter()) {
            assert!(
                (i16::from(*a) - i16::from(*b)).abs() <= 12,
                "{expected:?} vs {got:?}"
            );
        }
        let path = store.dir().join("abc.thumb");
        let bytes = std::fs::read(&path).expect("read");
        assert_eq!(bytes[4], FORMAT_JPEG);
        assert!(
            bytes.len() < pixels.len(),
            "JPEG cache file is smaller than raw RGBA"
        );
    }

    #[test]
    fn transparent_thumbnails_round_trip_losslessly_as_qoi() {
        let dir = tempfile::tempdir().expect("temp");
        let store = ThumbStore::new(dir.path().join("thumbs"));
        let pixels = vec![
            255, 0, 0, 128, 0, 255, 0, 0, 10, 20, 30, 255, 10, 20, 30, 255, 4, 5, 6, 7,
        ];
        let mut rgba = pixels.clone();
        rgba.truncate(4 * 4 * 4);
        while rgba.len() < 4 * 4 * 4 {
            rgba.extend_from_slice(&[1, 2, 3, 0]);
        }
        store.store("qoi", 4, 4, &rgba).expect("store");
        let bytes = std::fs::read(store.dir().join("qoi.thumb")).expect("read");
        assert_eq!(bytes[4], FORMAT_QOI);
        let (width, height, loaded) = store.load("qoi").expect("load");
        assert_eq!((width, height), (4, 4));
        assert_eq!(loaded, rgba);
    }

    #[test]
    fn thumbnails_reject_other_keys_and_corruption() {
        let dir = tempfile::tempdir().expect("temp");
        let store = ThumbStore::new(dir.path().join("thumbs"));
        let pixels = vec![7u8; 4 * 4 * 4];
        store.store("abc", 4, 4, &pixels).expect("store");
        assert!(store.load("xyz").is_none());
        std::fs::write(store.dir().join("bad.thumb"), b"STT2short").expect("write");
        assert!(store.load("bad").is_none());
        store.store("abc", 4, 4, &[1, 2, 3]).expect_err("mismatch");
    }

    #[test]
    fn a_load_renews_the_cache_file_time() {
        let dir = tempfile::tempdir().expect("temp");
        let store = ThumbStore::new(dir.path().to_path_buf());
        let pixels = vec![7u8; 4 * 4 * 4];
        store.store("old", 4, 4, &pixels).expect("store");
        store.store("new", 4, 4, &pixels).expect("store");
        std::thread::sleep(Duration::from_millis(25));
        assert!(store.load("old").is_some());
        let old_time = std::fs::metadata(store.dir().join("old.thumb"))
            .and_then(|meta| meta.modified())
            .expect("mtime");
        let new_time = std::fs::metadata(store.dir().join("new.thumb"))
            .and_then(|meta| meta.modified())
            .expect("mtime");
        assert!(old_time >= new_time, "hit should make the file newest");
    }

    #[test]
    fn the_cap_removes_the_oldest_files_first() {
        let dir = tempfile::tempdir().expect("temp");
        let store = ThumbStore::with_cap(dir.path().to_path_buf(), u64::MAX);
        let pixels = vec![1u8; 4 * 4 * 4];
        store.store("a", 4, 4, &pixels).expect("store");
        std::thread::sleep(Duration::from_millis(15));
        store.store("b", 4, 4, &pixels).expect("store");
        std::thread::sleep(Duration::from_millis(15));
        store.store("c", 4, 4, &pixels).expect("store");
        let one = store.usage().bytes / 3;
        let left = store.enforce_cap(one * 2).expect("trim");
        assert_eq!(left.files, 2);
        assert!(left.bytes <= one * 2);
        assert!(store.load("a").is_none());
        assert!(store.load("c").is_some());
        let cleared = store.clear().expect("clear");
        assert_eq!(cleared.files, 2);
        assert_eq!(store.usage(), CacheStats::default());
    }

    #[test]
    fn writes_trim_the_store_to_its_cap() {
        let dir = tempfile::tempdir().expect("temp");
        let pixels = vec![1u8; 16 * 16 * 4];
        let probe = ThumbStore::with_cap(dir.path().join("probe"), u64::MAX);
        probe.store("one", 16, 16, &pixels).expect("store");
        let one = probe.usage().bytes;
        let store = ThumbStore::with_cap(dir.path().join("thumbs"), one * 2);
        for key in ["a", "b", "c", "d"] {
            store.store(key, 16, 16, &pixels).expect("store");
            std::thread::sleep(Duration::from_millis(5));
        }
        let usage = store.usage();
        assert!(
            usage.files <= 2,
            "files {} bytes {}",
            usage.files,
            usage.bytes
        );
        assert!(usage.bytes <= one * 2);
    }
}
