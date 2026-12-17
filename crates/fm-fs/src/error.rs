//! One error type for filesystem reads and operations.

use std::fmt;
use std::io;
use std::path::Path;

/// The broad reason a filesystem call failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsErrorKind {
    /// The user or process may not read or change the path.
    PermissionDenied,
    /// The path does not exist.
    NotFound,
    /// A path component is not a folder.
    NotADirectory,
    /// The path or volume is busy or locked.
    Busy,
    /// Any other failure.
    Other,
}

/// A filesystem failure with a display string for the status bar or a column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError {
    /// The broad reason.
    pub kind: FsErrorKind,
    /// Text shown to the user.
    pub message: String,
}

impl FsError {
    /// Wraps an OS error and the path it belongs to.
    pub fn from_io(err: &io::Error, path: &Path) -> Self {
        let kind = match err.kind() {
            io::ErrorKind::PermissionDenied => FsErrorKind::PermissionDenied,
            io::ErrorKind::NotFound => FsErrorKind::NotFound,
            io::ErrorKind::NotADirectory => FsErrorKind::NotADirectory,
            io::ErrorKind::WouldBlock => FsErrorKind::Busy,
            _ => FsErrorKind::Other,
        };
        FsError {
            kind,
            message: format!("{}: {err}", path.display()),
        }
    }

    /// Builds an error from a fixed message.
    pub fn new(kind: FsErrorKind, message: impl Into<String>) -> Self {
        FsError {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for FsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn io_errors_map_to_categories() {
        let path = Path::new("/tmp/nope");
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(
            FsError::from_io(&denied, path).kind,
            FsErrorKind::PermissionDenied
        );
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(FsError::from_io(&missing, path).kind, FsErrorKind::NotFound);
        let not_dir = io::Error::from(io::ErrorKind::NotADirectory);
        assert_eq!(
            FsError::from_io(&not_dir, path).kind,
            FsErrorKind::NotADirectory
        );
        let busy = io::Error::from(io::ErrorKind::WouldBlock);
        assert_eq!(FsError::from_io(&busy, path).kind, FsErrorKind::Busy);
        let other = io::Error::from(io::ErrorKind::InvalidData);
        assert_eq!(FsError::from_io(&other, path).kind, FsErrorKind::Other);
        assert!(
            FsError::from_io(&missing, path)
                .to_string()
                .contains("nope")
        );
    }
}
