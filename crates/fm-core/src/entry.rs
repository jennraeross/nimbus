//! One row of a folder, and reading a folder into rows.

use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fm_fs::FsError;

/// What a row is, as far as the UI cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    /// A folder. `l` descends into it.
    Dir,
    /// A regular file.
    File,
    /// A symbolic link (to a folder or a file).
    Symlink,
    /// A socket, device, FIFO and so on.
    Special,
}

/// One folder row.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Absolute path.
    pub path: PathBuf,
    /// File name only, used for display and sorting.
    pub name: String,
    /// What it is.
    pub kind: EntryKind,
    /// Size in bytes: `None` for folders and unknown.
    pub size: Option<u64>,
    /// Last write time.
    pub modified: Option<SystemTime>,
    /// Dotfile on Unix, hidden attribute on Windows.
    pub hidden: bool,
}

impl Entry {
    /// Builds a row from a path and its metadata.
    pub fn new(path: PathBuf, meta: &Metadata) -> Self {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        Self::from_parts(path, name, meta)
    }

    fn from_parts(path: PathBuf, name: String, meta: &Metadata) -> Self {
        let file_type = meta.file_type();
        let kind = if file_type.is_symlink() {
            EntryKind::Symlink
        } else if file_type.is_dir() {
            EntryKind::Dir
        } else if file_type.is_file() {
            EntryKind::File
        } else {
            EntryKind::Special
        };
        let size = if file_type.is_file() {
            Some(meta.len())
        } else {
            None
        };
        Entry {
            hidden: is_hidden(&name) || hidden_by_attribute(meta),
            path,
            name,
            kind,
            size,
            modified: meta.modified().ok(),
        }
    }

    /// Whether `l` descends into this row.
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }

    /// Whether a click opens it with the OS handler rather than descending.
    pub fn is_file(&self) -> bool {
        self.kind == EntryKind::File
    }

    /// The extension, lowercased.
    pub fn ext(&self) -> Option<String> {
        Path::new(&self.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
    }
}

/// Strata and every Unix shell treat a leading dot as hidden.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// On Windows a file or folder with the hidden attribute is hidden too.
fn hidden_by_attribute(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// The result of reading one folder. A permission error does not hide the rows that did load.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    /// Rows, unsorted.
    pub entries: Vec<Entry>,
    /// Why the folder could not be read in full, if it could not.
    pub error: Option<FsError>,
}

/// Reads one folder without sorting. Symlinks keep their own metadata, so a link to a
/// folder does not list as a folder and can not be entered by accident.
pub fn list_dir(dir: &Path) -> Listing {
    list_dir_until(dir, || true)
}

/// Like [`list_dir`], but calls `keep_going` between batches of entries. When it returns
/// false, the read stops early and returns the rows it has so far.
pub fn list_dir_until<F>(dir: &Path, mut keep_going: F) -> Listing
where
    F: FnMut() -> bool,
{
    let mut listing = Listing::default();
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(err) => {
            listing.error = Some(FsError::from_io(&err, dir));
            return listing;
        }
    };
    for (index, item) in read.enumerate() {
        if index % 64 == 0 && !keep_going() {
            break;
        }
        let item = match item {
            Ok(item) => item,
            Err(err) => {
                listing
                    .error
                    .get_or_insert_with(|| FsError::from_io(&err, dir));
                continue;
            }
        };
        let path = item.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        listing.entries.push(Entry::new(path, &meta));
    }
    listing
}

/// Bytes as a short human string, in the style of a file manager.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A short relative age, such as "just now", "3 h ago" or "12 d ago".
pub fn age_text(modified: Option<SystemTime>, now: SystemTime) -> String {
    let Some(modified) = modified else {
        return String::new();
    };
    let Ok(delta) = now.duration_since(modified) else {
        return "now".into();
    };
    let seconds = delta.as_secs();
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        86_400..=2_591_999 => format!("{} d ago", seconds / 86_400),
        _ => {
            let years = delta.as_secs() / 31_557_600;
            if years >= 1 {
                format!("{years} y ago")
            } else {
                format!("{} mo ago", seconds / 2_592_000)
            }
        }
    }
}

/// A duration as "3.2 s".
pub fn seconds_text(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_decimal_steps() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1500), "1.5 KB");
        assert_eq!(human_size(2_400_000), "2.4 MB");
    }

    #[test]
    fn dots_are_hidden() {
        assert!(is_hidden(".config"));
        assert!(!is_hidden("config"));
    }

    #[test]
    fn listing_reads_a_temp_folder() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("a.txt"), b"x").expect("write");
        std::fs::create_dir(dir.path().join("sub")).expect("mkdir");
        #[cfg(unix)]
        let expected = {
            let mut expected = 2;
            if std::os::unix::fs::symlink(dir.path().join("sub"), dir.path().join("link")).is_ok() {
                expected = 3;
            }
            expected
        };
        #[cfg(not(unix))]
        let expected = 2;
        let listing = list_dir(dir.path());
        assert!(listing.error.is_none());
        assert_eq!(listing.entries.len(), expected);
        let dirs: Vec<_> = listing.entries.iter().filter(|e| e.is_dir()).collect();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].name, "sub");
    }

    #[test]
    fn missing_folder_reports_the_error() {
        let listing = list_dir(Path::new("/definitely/not/here/nimbus"));
        assert!(listing.entries.is_empty());
        assert!(listing.error.is_some());
    }
}
