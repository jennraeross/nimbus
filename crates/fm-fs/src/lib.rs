//! Filesystem helpers outside the core model: typed paths, errors, native file clipboard
//! and platform actions.

pub mod archive;
pub mod clipboard;
pub mod error;
pub mod path;
pub mod platform;

pub use error::{FsError, FsErrorKind};
pub use path::{PathError, expand_path};
pub use platform::{
    NetworkLocation, Volume, can_print, edit, eject, mount_network, network_locations, open_with,
    print, reveal, volumes,
};
