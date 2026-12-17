//! Helpers for running `ffprobe` with a bounded output read.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const OUTPUT_LIMIT: usize = 64 * 1024;

/// Finds an executable in `PATH`.
pub fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let file = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path)
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

/// Runs `ffprobe` with `args` and `path`, returning at most 64 KiB of standard output.
/// Returns `None` when `ffprobe` is missing or fails to start.
pub fn ffprobe(path: &Path, args: &[&str]) -> Option<String> {
    use std::io::Read;
    let ffprobe = find_in_path("ffprobe")?;
    let mut command = Command::new(ffprobe);
    command
        .arg("-v")
        .arg("error")
        .args(args)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Inherit stderr: opening /dev/null for writing is denied by the macOS sandbox profile.
        .stderr(Stdio::inherit());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let mut bytes = Vec::new();
    let _ = stdout
        .by_ref()
        .take((OUTPUT_LIMIT + 1) as u64)
        .read_to_end(&mut bytes);
    let _ = child.wait();
    if bytes.len() > OUTPUT_LIMIT {
        bytes.truncate(OUTPUT_LIMIT);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Formats a duration in seconds as `m:ss` or `h:mm:ss`.
pub fn duration_text(seconds: f64) -> Option<String> {
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let total = seconds.round() as u64;
    let (hours, minutes, secs) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        Some(format!("{hours}:{minutes:02}:{secs:02}"))
    } else {
        Some(format!("{minutes}:{secs:02}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_format_with_and_without_hours() {
        assert_eq!(duration_text(83.0).as_deref(), Some("1:23"));
        assert_eq!(duration_text(3723.0).as_deref(), Some("1:02:03"));
        assert_eq!(duration_text(f64::NAN), None);
    }
}
