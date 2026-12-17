//! Linux and other Unix systems: open the parent folder with the default handler,
//! "Open with" through `mimeopen -a` when available, print through CUPS `lp`.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{NetworkLocation, Volume};

/// The command used to open the parent folder, for tests.
pub fn reveal_command(path: &Path) -> (String, Vec<String>) {
    let parent = path.parent().unwrap_or(path);
    ("xdg-open".to_string(), vec![parent.display().to_string()])
}

/// Opens `path`'s parent folder in the system file manager.
pub fn reveal(path: &Path) -> io::Result<()> {
    let parent = path.parent().unwrap_or(path);
    open::that(parent)
}

/// The command for the "Open with" chooser.
pub fn open_with_command(path: &Path) -> (String, Vec<String>) {
    (
        "mimeopen".to_string(),
        vec!["-a".to_string(), path.display().to_string()],
    )
}

/// Shows the application chooser when `mimeopen` is installed, else opens the default app.
pub fn open_with(path: &Path) -> io::Result<()> {
    if super::in_path("mimeopen") {
        let (program, args) = open_with_command(path);
        Command::new(program).args(args).spawn().map(|_| ())
    } else {
        open::that(path)
    }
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

fn unescape_mount(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' && chars.peek().is_some_and(|c| c.is_ascii_digit()) {
            let digits: String = chars.by_ref().take(3).collect();
            if let Ok(code) = u8::from_str_radix(&digits, 8) {
                out.push(code as char);
                continue;
            }
            out.push('\\');
            out.push_str(&digits);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Lists real mount points from `/proc/mounts`.
pub fn volumes() -> Vec<Volume> {
    let mut out: Vec<Volume> = Vec::new();
    let Ok(text) = std::fs::read_to_string("/proc/mounts") else {
        return out;
    };
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(_device) = parts.next() else {
            continue;
        };
        let Some(mount) = parts.next() else {
            continue;
        };
        let Some(fstype) = parts.next() else {
            continue;
        };
        let mount = unescape_mount(mount);
        let removable = mount.starts_with("/media/")
            || mount.starts_with("/mnt/")
            || mount.starts_with("/run/media/");
        let physical = matches!(
            fstype,
            "ext2"
                | "ext3"
                | "ext4"
                | "btrfs"
                | "xfs"
                | "vfat"
                | "exfat"
                | "ntfs"
                | "ntfs3"
                | "fuseblk"
                | "hfsplus"
                | "apfs"
                | "iso9660"
                | "udf"
                | "zfs"
        );
        if mount != "/" && !removable && !physical {
            continue;
        }
        if out
            .iter()
            .any(|volume| volume.path == PathBuf::from(&mount))
        {
            continue;
        }
        let name = if mount == "/" {
            "Root".to_string()
        } else {
            Path::new(&mount)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| mount.clone())
        };
        out.push(Volume {
            name,
            path: PathBuf::from(mount),
            ejectable: removable,
        });
    }
    out.sort_by(|a, b| {
        (a.path != Path::new("/"))
            .cmp(&(b.path != Path::new("/")))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Lists GVFS and KIO mounts, such as SMB and SFTP shares.
pub fn network_locations() -> Vec<NetworkLocation> {
    let mut out = Vec::new();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", std::process::id())));
    for base in [runtime.join("gvfs"), runtime.join("kio")] {
        let Ok(read) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            out.push(NetworkLocation {
                name: network_label(&name),
                target: path.display().to_string(),
                path: Some(path),
            });
        }
    }
    out
}

fn network_label(name: &str) -> String {
    let label = name
        .trim_start_matches("smb-share:")
        .trim_start_matches("sftp:")
        .trim_start_matches("dav:")
        .replace("=,serve:", " on ")
        .replace(',', " ");
    if label.is_empty() {
        name.to_string()
    } else {
        label
    }
}

/// Unmounts a removable volume or a GVFS mount.
pub fn eject(path: &Path) -> io::Result<()> {
    let text = path.display().to_string();
    if text.starts_with("/media/") || text.starts_with("/mnt/") || text.starts_with("/run/media/") {
        if super::in_path("umount") {
            let status = Command::new("umount").arg(path).status()?;
            if !status.success() {
                return Err(io::Error::other(format!("umount failed for {text}")));
            }
            return Ok(());
        }
    }
    if super::in_path("gio") {
        let status = Command::new("gio")
            .arg("mount")
            .arg("-u")
            .arg(path)
            .status()?;
        if status.success() {
            return Ok(());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "This volume cannot be ejected here",
    ))
}

/// Mounts a network URI with `gio mount`. The sidebar then shows the new GVFS folder.
pub fn mount_network(target: &str) -> io::Result<Option<PathBuf>> {
    let path = PathBuf::from(target);
    if path.is_dir() {
        return Ok(Some(path));
    }
    if !super::in_path("gio") {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Network shares need gio (gvfs)",
        ));
    }
    let status = Command::new("gio").arg("mount").arg(target).status()?;
    if !status.success() {
        return Err(io::Error::other(format!("Could not mount {target}")));
    }
    Ok(None)
}
