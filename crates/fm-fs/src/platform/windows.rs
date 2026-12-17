//! Windows: Explorer selects the file with `/select,`; "Open with" uses the system
//! `OpenAs_RunDLL` chooser.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{NetworkLocation, Volume};

/// The command that reveals `path`, for tests and for `reveal`.
pub fn reveal_command(path: &Path) -> (String, Vec<String>) {
    (
        "explorer".to_string(),
        vec![format!("/select,{}", path.display())],
    )
}

/// Shows `path` in Explorer.
pub fn reveal(path: &Path) -> io::Result<()> {
    let (program, args) = reveal_command(path);
    Command::new(program).args(args).spawn().map(|_| ())
}

/// The command that opens the "Open with" dialog.
pub fn open_with_command(path: &Path) -> (String, Vec<String>) {
    (
        "rundll32.exe".to_string(),
        vec![
            "shell32.dll,OpenAs_RunDLL".to_string(),
            path.display().to_string(),
        ],
    )
}

/// Shows the Windows "Open with" dialog for `path`.
pub fn open_with(path: &Path) -> io::Result<()> {
    let (program, args) = open_with_command(path);
    Command::new(program).args(args).spawn().map(|_| ())
}

/// Lists the drive letters that exist.
pub fn volumes() -> Vec<Volume> {
    let mut out = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        let path = PathBuf::from(&root);
        if path.is_dir() {
            out.push(Volume {
                name: format!("{}:", letter as char),
                path,
                ejectable: false,
            });
        }
    }
    out
}

/// Mapped network drives already appear in the volume list.
pub fn network_locations() -> Vec<NetworkLocation> {
    Vec::new()
}

/// Prints through the registered print verb with PowerShell.
pub fn print(path: &Path) -> io::Result<()> {
    let script = format!(
        "Start-Process -FilePath '{}' -Verb Print",
        path.display().to_string().replace('\'', "''")
    );
    Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .spawn()
        .map(|_| ())
}

/// Whether PowerShell is available for the print verb.
pub fn can_print() -> bool {
    super::in_path("powershell")
}

/// Eject is not exposed through the standard library.
pub fn eject(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Eject is not available on Windows yet",
    ))
}

/// Opens a network URI in Explorer.
pub fn mount_network(target: &str) -> io::Result<Option<PathBuf>> {
    let path = PathBuf::from(target);
    if path.is_dir() {
        return Ok(Some(path));
    }
    Command::new("explorer.exe").arg(target).spawn()?;
    Ok(None)
}
