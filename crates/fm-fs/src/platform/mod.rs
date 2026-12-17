//! Platform actions: show a file in the system file manager, open it with the system
//! chooser, open it in an editor, and print it.

use std::io;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(all(not(target_os = "macos"), not(windows)))]
pub mod unix;
#[cfg(windows)]
pub mod windows;

/// A mounted disk or removable volume shown in the sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// Display name.
    pub name: String,
    /// Mount folder.
    pub path: PathBuf,
    /// Whether the platform can eject it.
    pub ejectable: bool,
}

/// A mounted network share or a network URI saved by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkLocation {
    /// Display name.
    pub name: String,
    /// URI or mount target to pass to mount when clicked.
    pub target: String,
    /// Mounted folder when one exists.
    pub path: Option<PathBuf>,
}

/// Shows `path` selected in the system file manager.
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::reveal(path)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::reveal(path)
    }
    #[cfg(windows)]
    {
        windows::reveal(path)
    }
}

/// Opens `path` with the platform's "open with" chooser where one exists, or the default
/// handler when it does not.
pub fn open_with(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::open_with(path)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::open_with(path)
    }
    #[cfg(windows)]
    {
        windows::open_with(path)
    }
}

/// Whether this platform has a print command the app can call.
pub fn can_print() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::can_print()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::can_print()
    }
    #[cfg(windows)]
    {
        windows::can_print()
    }
}

/// Prints `path` through the platform print command (`lp`), or returns an error.
pub fn print(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::print(path)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::print(path)
    }
    #[cfg(windows)]
    {
        windows::print(path)
    }
}

/// Lists mounted disks and removable volumes.
pub fn volumes() -> Vec<Volume> {
    #[cfg(target_os = "macos")]
    {
        macos::volumes()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::volumes()
    }
    #[cfg(windows)]
    {
        windows::volumes()
    }
}

/// Lists network mounts that are currently available.
pub fn network_locations() -> Vec<NetworkLocation> {
    #[cfg(target_os = "macos")]
    {
        macos::network_locations()
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::network_locations()
    }
    #[cfg(windows)]
    {
        windows::network_locations()
    }
}

/// Ejects or unmounts `path` where the platform supports it.
pub fn eject(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::eject(path)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::eject(path)
    }
    #[cfg(windows)]
    {
        windows::eject(path)
    }
}

/// Mounts or opens a network URI. Returns the mounted folder when it is known.
pub fn mount_network(target: &str) -> io::Result<Option<PathBuf>> {
    #[cfg(target_os = "macos")]
    {
        macos::mount_network(target)
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        unix::mount_network(target)
    }
    #[cfg(windows)]
    {
        windows::mount_network(target)
    }
}

/// Opens `path` in `$VISUAL` or `$EDITOR`, falling back to the default handler.
pub fn edit(path: &Path) -> io::Result<()> {
    match editor_command(path) {
        Some((program, args)) => std::process::Command::new(program)
            .args(args)
            .spawn()
            .map(|_| ()),
        None => open::that(path),
    }
}

fn editor_command(path: &Path) -> Option<(String, Vec<String>)> {
    let raw = std::env::var("VISUAL")
        .ok()
        .or_else(|| std::env::var("EDITOR").ok())?;
    let mut parts = raw.split_whitespace().map(str::to_string);
    let program = parts.next()?;
    let mut args: Vec<String> = parts.collect();
    args.push(path.display().to_string());
    Some((program, args))
}

/// Whether `program` can be found in `PATH`.
pub(crate) fn in_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let file = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path)
        .map(|dir| dir.join(&file))
        .any(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_platform_names_a_reveal_command() {
        let (program, _args) = {
            #[cfg(target_os = "macos")]
            {
                macos::reveal_command(Path::new("/tmp/a.txt"))
            }
            #[cfg(all(not(target_os = "macos"), not(windows)))]
            {
                unix::reveal_command(Path::new("/tmp/a.txt"))
            }
            #[cfg(windows)]
            {
                windows::reveal_command(Path::new("C:\\a.txt"))
            }
        };
        assert!(!program.is_empty());
    }

    #[test]
    fn each_platform_names_an_open_with_command() {
        let (program, _args) = {
            #[cfg(target_os = "macos")]
            {
                macos::open_with_command(Path::new("/tmp/a.txt"))
            }
            #[cfg(all(not(target_os = "macos"), not(windows)))]
            {
                unix::open_with_command(Path::new("/tmp/a.txt"))
            }
            #[cfg(windows)]
            {
                windows::open_with_command(Path::new("C:\\a.txt"))
            }
        };
        assert!(!program.is_empty());
    }
}
