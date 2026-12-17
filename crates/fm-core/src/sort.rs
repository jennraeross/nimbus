//! Sort rules for a folder: natural order, folders first, grouping by kind.

use std::cmp::Ordering;

use crate::entry::{Entry, EntryKind};

/// What to sort by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    /// File name, natural order (`file2` before `file10`).
    Name,
    /// Size in bytes.
    Size,
    /// Last write time.
    Modified,
    /// Folder, file, link, then extension.
    Kind,
    /// File extension, then name.
    Extension,
    /// Total size of a folder tree, or file size for files.
    FolderSize,
}

impl SortKey {
    /// The name shown in menus.
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Size => "Size",
            SortKey::Modified => "Modified",
            SortKey::Kind => "Kind",
            SortKey::Extension => "Extension",
            SortKey::FolderSize => "Folder size",
        }
    }

    /// Every key, for menus.
    pub const ALL: [SortKey; 6] = [
        SortKey::Name,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Kind,
        SortKey::Extension,
        SortKey::FolderSize,
    ];
}

/// The ordering of one folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    /// The key.
    pub key: SortKey,
    /// Descending when true.
    pub descending: bool,
    /// Folders before files, whatever the key says.
    pub dirs_first: bool,
    /// Draw a header between folders and files.
    pub group_by_kind: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        SortSpec {
            key: SortKey::Name,
            descending: false,
            dirs_first: true,
            group_by_kind: false,
        }
    }
}

impl SortSpec {
    /// Sorts in place. Stable, so equal rows keep the listing order.
    pub fn apply(&self, entries: &mut [Entry]) {
        if self.key == SortKey::FolderSize {
            let sizes: Vec<u64> = entries
                .iter()
                .map(|entry| {
                    if entry.is_dir() {
                        directory_size(&entry.path)
                    } else {
                        entry.size.unwrap_or(0)
                    }
                })
                .collect();
            let mut indices: Vec<usize> = (0..entries.len()).collect();
            indices.sort_by(|&a, &b| {
                self.compare_with_size(&entries[a], &entries[b], sizes[a], sizes[b])
            });
            let sorted: Vec<Entry> = indices.into_iter().map(|i| entries[i].clone()).collect();
            entries.clone_from_slice(&sorted);
            return;
        }
        entries.sort_by(|a, b| self.compare(a, b));
    }

    fn compare_with_size(&self, a: &Entry, b: &Entry, size_a: u64, size_b: u64) -> Ordering {
        if self.dirs_first {
            let rank = |e: &Entry| match e.kind {
                EntryKind::Dir => 0,
                _ => 1,
            };
            let by_rank = rank(a).cmp(&rank(b));
            if by_rank != Ordering::Equal {
                return by_rank;
            }
        }
        let order = size_a.cmp(&size_b);
        let order = if self.descending {
            order.reverse()
        } else {
            order
        };
        if order == Ordering::Equal {
            natural_cmp(&a.name, &b.name)
        } else {
            order
        }
    }

    fn compare(&self, a: &Entry, b: &Entry) -> Ordering {
        if self.dirs_first {
            let rank = |e: &Entry| match e.kind {
                EntryKind::Dir => 0,
                _ => 1,
            };
            let by_rank = rank(a).cmp(&rank(b));
            if by_rank != Ordering::Equal {
                return by_rank;
            }
        }
        let order = match self.key {
            SortKey::Name => natural_cmp(&a.name, &b.name),
            SortKey::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
            SortKey::Modified => match (a.modified, b.modified) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            SortKey::Kind => {
                let rank = |e: &Entry| (e.kind, e.ext().unwrap_or_default());
                rank(a).cmp(&rank(b))
            }
            SortKey::Extension => {
                let ea = a.ext().unwrap_or_default();
                let eb = b.ext().unwrap_or_default();
                natural_cmp(&ea, &eb)
            }
            SortKey::FolderSize => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
        };
        let order = if self.descending {
            order.reverse()
        } else {
            order
        };
        if order == Ordering::Equal {
            natural_cmp(&a.name, &b.name)
        } else {
            order
        }
    }
}

/// Total bytes in a folder tree, with a visit cap so huge trees do not stall the worker.
fn directory_size(path: &std::path::Path) -> u64 {
    let mut stack = vec![path.to_path_buf()];
    let mut total = 0u64;
    let mut visited = 0usize;
    const MAX_VISITS: usize = 50_000;
    while let Some(dir) = stack.pop() {
        if visited >= MAX_VISITS {
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            visited += 1;
            if visited >= MAX_VISITS {
                break;
            }
            let Ok(meta) = std::fs::symlink_metadata(item.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(item.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Compares two names so that digit runs compare as numbers, and letters ignore case.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                if x.is_ascii_digit() && y.is_ascii_digit() {
                    let mut xv: u64 = 0;
                    while let Some(d) = left.peek().copied().filter(char::is_ascii_digit) {
                        xv = xv.saturating_mul(10).saturating_add(d as u64 - b'0' as u64);
                        left.next();
                    }
                    let mut yv: u64 = 0;
                    while let Some(d) = right.peek().copied().filter(char::is_ascii_digit) {
                        yv = yv.saturating_mul(10).saturating_add(d as u64 - b'0' as u64);
                        right.next();
                    }
                    match xv.cmp(&yv) {
                        Ordering::Equal => continue,
                        other => return other,
                    }
                }
                left.next();
                right.next();
                let (xl, yl) = (x.to_lowercase().next(), y.to_lowercase().next());
                match xl.cmp(&yl) {
                    Ordering::Equal => {
                        if x != y {
                            // Same letter in another case: prefer the uppercase-first spelling,
                            // which matches how Finder groups names.
                            let by_case = y.is_uppercase().cmp(&x.is_uppercase());
                            if by_case != Ordering::Equal {
                                return by_case;
                            }
                        }
                    }
                    other => return other,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::path::PathBuf;

    fn entry(name: &str, kind: EntryKind, size: u64) -> Entry {
        Entry {
            path: PathBuf::from("/tmp").join(name),
            name: name.into(),
            kind,
            size: Some(size),
            modified: None,
            hidden: name.starts_with('.'),
        }
    }

    #[test]
    fn natural_order_reads_numbers() {
        let mut names = vec!["file10", "file2", "File1", "file1b"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, vec!["File1", "file1b", "file2", "file10"]);
    }

    #[test]
    fn folders_come_first_then_names() {
        let mut rows = vec![
            entry("b.txt", EntryKind::File, 10),
            entry("zdir", EntryKind::Dir, 0),
            entry("a.txt", EntryKind::File, 30),
            entry("adir", EntryKind::Dir, 0),
        ];
        SortSpec::default().apply(&mut rows);
        let names: Vec<_> = rows.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["adir", "zdir", "a.txt", "b.txt"]);
    }

    #[test]
    fn descending_keeps_folders_first() {
        let mut rows = vec![
            entry("a.txt", EntryKind::File, 1),
            entry("zdir", EntryKind::Dir, 0),
        ];
        let spec = SortSpec {
            descending: true,
            ..SortSpec::default()
        };
        spec.apply(&mut rows);
        assert_eq!(rows[0].name, "zdir");
    }

    #[test]
    fn size_orders_by_bytes() {
        let mut rows = vec![
            entry("big", EntryKind::File, 900),
            entry("small", EntryKind::File, 10),
        ];
        SortSpec {
            key: SortKey::Size,
            ..SortSpec::default()
        }
        .apply(&mut rows);
        assert_eq!(rows[0].name, "small");
    }
}
