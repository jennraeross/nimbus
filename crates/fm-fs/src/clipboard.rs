//! Native file clipboard: read and write file lists as Finder, Explorer and Linux file
//! managers expect them.

use std::io;
use std::path::{Path, PathBuf};

use clipboard_rs::{Clipboard, ClipboardContext};

/// Reads paths from the system clipboard's file list. An empty list means the clipboard
/// holds no files; a text-only clipboard is not an error.
pub fn read_files() -> io::Result<Vec<PathBuf>> {
    let ctx = ClipboardContext::new().map_err(os_error)?;
    let files = ctx.get_files().unwrap_or_default();
    Ok(files
        .iter()
        .map(|item| path_from_clipboard(item))
        .filter(|path| !path.as_os_str().is_empty())
        .collect())
}

/// Writes `paths` to the system clipboard as a native file list.
pub fn write_files(paths: &[PathBuf]) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let entries: Vec<String> = paths.iter().map(|path| clipboard_string(path)).collect();
    let ctx = ClipboardContext::new().map_err(os_error)?;
    ctx.set_files(entries).map_err(os_error)
}

/// Writes plain text to the system clipboard.
pub fn write_text(text: &str) -> io::Result<()> {
    let ctx = ClipboardContext::new().map_err(os_error)?;
    ctx.set_text(text.to_string()).map_err(os_error)
}

fn os_error<E: std::fmt::Display>(err: E) -> io::Error {
    io::Error::other(err.to_string())
}

/// The string form given to the clipboard backend for one path.
#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_string(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// macOS and Windows take local paths for their native file formats.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn clipboard_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Turns one clipboard entry into a path. Linux reports `file://` URIs, possibly with
/// percent-escaped bytes; macOS and Windows report local paths.
fn path_from_clipboard(text: &str) -> PathBuf {
    let Some(rest) = text.strip_prefix("file://") else {
        return PathBuf::from(text);
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = percent_decode(rest);
    #[cfg(windows)]
    {
        // file:///C:/dir becomes C:/dir on Windows.
        let trimmed = if bytes.len() > 2 && bytes[0] == b'/' && bytes[2] == b':' {
            &bytes[1..]
        } else {
            &bytes[..]
        };
        PathBuf::from(String::from_utf8_lossy(trimmed).into_owned())
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        {
            use std::ffi::OsString;
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(OsString::from_vec(bytes))
        }
        #[cfg(not(unix))]
        {
            PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
        }
    }
}

fn percent_decode(text: &str) -> Vec<u8> {
    let source = text.as_bytes();
    let mut out = Vec::with_capacity(source.len());
    let mut index = 0;
    while index < source.len() {
        if source[index] == b'%'
            && index + 2 < source.len()
            && let (Some(high), Some(low)) = (hex(source[index + 1]), hex(source[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(source[index]);
        index += 1;
    }
    out
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_pass_through() {
        assert_eq!(
            path_from_clipboard("/tmp/a b.txt"),
            PathBuf::from("/tmp/a b.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_uris_are_decoded() {
        assert_eq!(
            path_from_clipboard("file:///tmp/with%20space/%C3%A9.txt"),
            PathBuf::from("/tmp/with space/é.txt")
        );
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn unix_paths_become_escaped_file_uris() {
        assert_eq!(
            clipboard_string(Path::new("/tmp/with space/é.txt")),
            "file:///tmp/with%20space/%C3%A9.txt"
        );
    }
}
