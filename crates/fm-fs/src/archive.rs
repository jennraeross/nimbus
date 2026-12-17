//! Plain zip archive listing and extraction. Paths are checked so an archive can not
//! write outside its destination folder.

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

/// One entry in an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// Path inside the archive.
    pub name: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Compressed size in bytes.
    pub compressed: u64,
    /// Folder flag.
    pub is_dir: bool,
}

/// Whether `path` has a `.zip` extension.
pub fn is_archive(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

/// Lists the entries of a zip archive.
pub fn list_zip(path: &Path) -> Result<Vec<ArchiveEntry>, String> {
    let file = File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|err| format!("Not a zip archive: {err}"))?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|err| format!("Archive entry {index}: {err}"))?;
        entries.push(ArchiveEntry {
            name: entry.name().to_string(),
            size: entry.size(),
            compressed: entry.compressed_size(),
            is_dir: entry.is_dir(),
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// Compresses files and folders into a zip archive at `dest`. Returns the number of files
/// added. Symlinks are skipped.
pub fn compress_paths(sources: &[PathBuf], dest: &Path) -> Result<usize, String> {
    if sources.is_empty() {
        return Err("No items to compress".to_string());
    }
    let file = File::create(dest).map_err(|err| format!("{}: {err}", dest.display()))?;
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut count = 0usize;
    for source in sources {
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if let Err(err) = add_to_zip(&mut writer, source, &name, options, &mut count) {
            drop(writer);
            let _ = std::fs::remove_file(dest);
            return Err(err);
        }
    }
    if let Err(err) = writer.finish() {
        let _ = std::fs::remove_file(dest);
        return Err(format!("Could not finish archive: {err}"));
    }
    Ok(count)
}

fn add_to_zip(
    writer: &mut zip::ZipWriter<File>,
    path: &Path,
    name: &str,
    options: zip::write::SimpleFileOptions,
    count: &mut usize,
) -> Result<(), String> {
    let meta =
        std::fs::symlink_metadata(path).map_err(|err| format!("{}: {err}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        let dir_name = format!("{}/", name.trim_end_matches('/'));
        writer
            .add_directory(dir_name, options)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let mut items: Vec<(String, PathBuf)> = std::fs::read_dir(path)
            .map_err(|err| format!("{}: {err}", path.display()))?
            .flatten()
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(&b.0));
        for (child_name, child_path) in items {
            let child_rel = format!("{}/{}", name.trim_end_matches('/'), child_name);
            add_to_zip(writer, &child_path, &child_rel, options, count)?;
        }
        return Ok(());
    }
    writer
        .start_file(name, options)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let mut input = File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    io::copy(&mut input, writer).map_err(|err| format!("{}: {err}", path.display()))?;
    *count += 1;
    Ok(())
}

/// Extracts every safe file in a zip archive into `dest`. Returns the number of files written.
pub fn extract_zip(path: &Path, dest: &Path) -> Result<usize, String> {
    let file = File::open(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|err| format!("Not a zip archive: {err}"))?;
    std::fs::create_dir_all(dest).map_err(|err| format!("{}: {err}", dest.display()))?;
    let mut written = 0usize;
    let mut total: u64 = 0;
    const MAX_TOTAL: u64 = 8 * 1024 * 1024 * 1024;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|err| format!("Archive entry {index}: {err}"))?;
        let Some(relative) = safe_relative_path(entry.name()) else {
            continue;
        };
        let target = dest.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|err| format!("{}: {err}", target.display()))?;
            continue;
        }
        total = total.saturating_add(entry.size());
        if total > MAX_TOTAL {
            return Err("Archive is larger than the 8 GiB extraction limit".to_string());
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        let mut out =
            File::create(&target).map_err(|err| format!("{}: {err}", target.display()))?;
        io::copy(&mut entry, &mut out).map_err(|err| format!("{}: {err}", target.display()))?;
        written += 1;
    }
    Ok(written)
}

fn safe_relative_path(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_names_are_rejected() {
        assert!(safe_relative_path("../escape").is_none());
        assert!(safe_relative_path("/absolute").is_none());
        assert!(safe_relative_path("a/b.txt").is_some());
    }

    #[test]
    fn lists_and_extracts_a_zip() {
        let dir = tempfile::tempdir().expect("temp");
        let archive_path = dir.path().join("a.zip");
        {
            let file = File::create(&archive_path).expect("file");
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            writer
                .start_file("folder/hello.txt", options)
                .expect("start");
            std::io::Write::write_all(&mut writer, b"hello").expect("write");
            writer.finish().expect("finish");
        }
        let entries = list_zip(&archive_path).expect("list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "folder/hello.txt");
        let out = dir.path().join("out");
        let count = extract_zip(&archive_path, &out).expect("extract");
        assert_eq!(count, 1);
        assert_eq!(
            std::fs::read(out.join("folder").join("hello.txt")).expect("read"),
            b"hello"
        );
    }

    #[test]
    fn compresses_files_and_folders() {
        let dir = tempfile::tempdir().expect("temp");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, b"hello").expect("write");
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(folder.join("inner")).expect("mkdir");
        std::fs::write(folder.join("inner").join("b.txt"), b"world").expect("write");
        let archive_path = dir.path().join("out.zip");
        let count = compress_paths(&[file, folder], &archive_path).expect("compress");
        assert_eq!(count, 2);
        let entries = list_zip(&archive_path).expect("list");
        let names: Vec<_> = entries.iter().map(|entry| entry.name.clone()).collect();
        assert!(names.contains(&"a.txt".to_string()));
        assert!(names.contains(&"folder/inner/b.txt".to_string()));
        let out = dir.path().join("out");
        let written = extract_zip(&archive_path, &out).expect("extract");
        assert_eq!(written, 2);
        assert_eq!(std::fs::read(out.join("a.txt")).expect("read"), b"hello");
        assert_eq!(
            std::fs::read(out.join("folder").join("inner").join("b.txt")).expect("read"),
            b"world"
        );
    }
}
