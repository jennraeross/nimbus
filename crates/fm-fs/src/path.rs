//! Reads a typed path: quotes, `~`, `$HOME`, relative paths and `.`/`..`.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Why typed text is not a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The text is empty.
    Empty,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Empty => write!(f, "Enter a folder or file path"),
        }
    }
}

impl std::error::Error for PathError {}

/// Expands typed text into an absolute path.
///
/// Outer spaces are dropped unless the path is quoted. A matching pair of `"` or `'`
/// protects spaces inside. `~` and `$HOME` at the start use `home`. A relative path is
/// joined to `cwd`. `.` and `..` are resolved without touching the disk.
pub fn expand_path(text: &str, cwd: &Path, home: Option<&Path>) -> Result<PathBuf, PathError> {
    let trimmed = text.trim();
    let text = match unquote(trimmed) {
        Some(inner) => inner,
        None => trimmed.trim_end(),
    };
    if text.is_empty() {
        return Err(PathError::Empty);
    }
    let expanded = if let Some(home) = home {
        if text == "~" || text == "$HOME" {
            home.to_path_buf()
        } else if let Some(rest) = text
            .strip_prefix("~/")
            .or_else(|| text.strip_prefix("$HOME/"))
        {
            home.join(rest)
        } else {
            PathBuf::from(text)
        }
    } else {
        PathBuf::from(text)
    };
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    };
    Ok(normalize(&joined))
}

fn unquote(text: &str) -> Option<&str> {
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            return Some(&text[1..text.len() - 1]);
        }
    }
    None
}

fn normalize(path: &Path) -> PathBuf {
    let absolute = path.is_absolute();
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !absolute {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        if absolute {
            PathBuf::from("/")
        } else {
            PathBuf::from(".")
        }
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_and_home_expand() {
        let home = Path::new("/home/ada");
        let cwd = Path::new("/tmp/work");
        assert_eq!(
            expand_path("~/notes", cwd, Some(home)).expect("path"),
            PathBuf::from("/home/ada/notes")
        );
        assert_eq!(
            expand_path("$HOME/pics/a.png", cwd, Some(home)).expect("path"),
            PathBuf::from("/home/ada/pics/a.png")
        );
        assert_eq!(
            expand_path("~", cwd, Some(home)).expect("path"),
            PathBuf::from("/home/ada")
        );
    }

    #[test]
    fn trailing_spaces_are_ignored_but_quoted_spaces_stay() {
        let cwd = Path::new("/tmp/work");
        assert_eq!(
            expand_path("  notes  ", cwd, None).expect("path"),
            PathBuf::from("/tmp/work/notes")
        );
        assert_eq!(
            expand_path("\"  spaced name \"", cwd, None).expect("path"),
            PathBuf::from("/tmp/work/  spaced name ")
        );
        assert_eq!(
            expand_path("'dir with spaces/file.txt'", cwd, None).expect("path"),
            PathBuf::from("/tmp/work/dir with spaces/file.txt")
        );
    }

    #[test]
    fn relative_paths_join_cwd_and_dots_resolve() {
        let cwd = Path::new("/tmp/work");
        assert_eq!(
            expand_path("../other/./a.txt", cwd, None).expect("path"),
            PathBuf::from("/tmp/other/a.txt")
        );
        assert_eq!(
            expand_path("sub/../../x", cwd, None).expect("path"),
            PathBuf::from("/tmp/x")
        );
        assert_eq!(
            expand_path("../../x", cwd, None).expect("path"),
            PathBuf::from("/x")
        );
    }

    #[test]
    fn empty_text_is_an_error_and_nonexistent_paths_pass_through() {
        let cwd = Path::new("/tmp/work");
        assert_eq!(expand_path("   ", cwd, None), Err(PathError::Empty));
        assert_eq!(
            expand_path("/no/such/place", cwd, None).expect("path"),
            PathBuf::from("/no/such/place")
        );
    }
}
