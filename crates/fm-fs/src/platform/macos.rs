//! macOS: Finder selects the file with `open -R`; printing goes through CUPS `lp`.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{NetworkLocation, Volume};

/// The command that reveals `path`, for tests and for `reveal`.
pub fn reveal_command(path: &Path) -> (String, Vec<String>) {
    (
        "open".to_string(),
        vec!["-R".to_string(), path.display().to_string()],
    )
}

/// Shows `path` in Finder.
pub fn reveal(path: &Path) -> io::Result<()> {
    let (program, args) = reveal_command(path);
    Command::new(program).args(args).spawn().map(|_| ())
}

/// The command for "Open with…". macOS has no scriptable chooser, so this opens the
/// default handler.
pub fn open_with_command(path: &Path) -> (String, Vec<String>) {
    ("open".to_string(), vec![path.display().to_string()])
}

/// Opens `path` with the default app.
pub fn open_with(path: &Path) -> io::Result<()> {
    let (program, args) = open_with_command(path);
    Command::new(program).args(args).spawn().map(|_| ())
}

/// Whether CUPS `lp` is available.
pub fn can_print() -> bool {
    super::in_path("lp")
}

/// Sends `path` to the default printer with `lp`.
pub fn print(path: &Path) -> io::Result<()> {
    if !can_print() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Printing needs lp (CUPS)",
        ));
    }
    Command::new("lp").arg(path).spawn().map(|_| ())
}

/// Lists the root disk and every folder under `/Volumes`.
pub fn volumes() -> Vec<Volume> {
    let mut out = vec![Volume {
        name: "Macintosh HD".to_string(),
        path: PathBuf::from("/"),
        ejectable: false,
    }];
    if let Ok(read) = std::fs::read_dir("/Volumes") {
        for entry in read.flatten() {
            let path = entry.path();
            if path == Path::new("/") || !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            out.push(Volume {
                name,
                path,
                ejectable: true,
            });
        }
    }
    out
}

/// Network shares mounted by Finder appear under `/Volumes`.
pub fn network_locations() -> Vec<NetworkLocation> {
    Vec::new()
}

/// Ejects a volume with `diskutil`.
pub fn eject(path: &Path) -> io::Result<()> {
    Command::new("diskutil")
        .arg("eject")
        .arg(path)
        .spawn()
        .map(|_| ())
}

/// Opens a network URI in Finder, which mounts SMB, AFP and SFTP shares.
pub fn mount_network(target: &str) -> io::Result<Option<PathBuf>> {
    open::that(target)?;
    Ok(None)
}
