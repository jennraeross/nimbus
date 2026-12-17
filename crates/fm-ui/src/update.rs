//! Update checking: fetch a small JSON feed with `curl`, read the latest version and compare
//! it with the running version. Downloading and installing stay manual; the app opens the
//! releases page when a newer version exists.

use std::process::Command;

/// Default release feed: the latest release JSON from GitHub.
pub const DEFAULT_FEED: &str = "https://api.github.com/repos/jennraeross/nimbus/releases/latest";

/// The result of one update check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateCheck {
    /// The running version is at least as new as the feed version.
    UpToDate(String),
    /// The feed has a newer version.
    Available(String),
}

impl UpdateCheck {
    /// A short line for the Settings dialog.
    pub fn message(&self) -> String {
        match self {
            UpdateCheck::UpToDate(version) => format!("You are up to date (latest is {version})."),
            UpdateCheck::Available(version) => {
                format!("Version {version} is available. Download it from the releases page.")
            }
        }
    }
}

/// The feed URL: `NIMBUS_UPDATE_URL` overrides the default.
pub fn feed_url() -> String {
    std::env::var("NIMBUS_UPDATE_URL")
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_FEED.to_string())
}

/// Reads the latest version from a release JSON object. Accepts `tag_name` (GitHub) or
/// `version` (plain feed) and removes a leading `v`.
pub fn latest_version(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let raw = value
        .get("tag_name")
        .or_else(|| value.get("version"))
        .and_then(|value| value.as_str())?
        .trim();
    let version = raw.trim_start_matches(['v', 'V']).to_string();
    (!version.is_empty()).then_some(version)
}

/// Compares dotted numeric versions; a missing part counts as zero, and a release is
/// newer than a pre-release with the same numbers.
pub fn is_newer(latest: &str, current: &str) -> bool {
    fn parts(version: &str) -> (Vec<u64>, bool) {
        let version = version.trim_start_matches(['v', 'V']);
        let without_build = version.split('+').next().unwrap_or(version);
        let mut split = without_build.splitn(2, '-');
        let numbers = split.next().unwrap_or("");
        let prerelease = split.next().is_some();
        let parts = numbers
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect();
        (parts, prerelease)
    }
    let (latest_parts, latest_pre) = parts(latest);
    let (current_parts, current_pre) = parts(current);
    let length = latest_parts.len().max(current_parts.len());
    for index in 0..length {
        let left = latest_parts.get(index).copied().unwrap_or(0);
        let right = current_parts.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    !latest_pre && current_pre
}

/// Fetches the feed URL and compares it with `current`.
pub fn check_url(url: &str, current: &str) -> Result<UpdateCheck, String> {
    let body = fetch(url)?;
    let latest =
        latest_version(&body).ok_or_else(|| "The update feed has no version field".to_string())?;
    if is_newer(&latest, current) {
        Ok(UpdateCheck::Available(latest))
    } else {
        Ok(UpdateCheck::UpToDate(latest))
    }
}

/// Fetches the configured feed and compares it with `current`.
pub fn check(current: &str) -> Result<UpdateCheck, String> {
    check_url(&feed_url(), current)
}

fn fetch(url: &str) -> Result<String, String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "10", url])
        .output()
        .map_err(|err| format!("Update check needs curl: {err}"))?;
    if !output.status.success() {
        return Err("The update feed could not be reached".into());
    }
    String::from_utf8(output.stdout).map_err(|_| "The update feed is not valid UTF-8".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_json_gives_the_latest_version() {
        assert_eq!(
            latest_version(r#"{"tag_name":"v0.2.0","html_url":"https://example.invalid"}"#),
            Some("0.2.0".into())
        );
        assert_eq!(
            latest_version(r#"{"version":"1.4.2"}"#),
            Some("1.4.2".into())
        );
        assert_eq!(latest_version(r#"{"tag_name":""}"#), None);
        assert_eq!(latest_version("not json"), None);
    }

    #[test]
    fn newer_versions_compare_numerically() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.1.0", "0.1.0-rc1"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("v0.2.0", "0.2"));
    }

    #[test]
    fn a_local_file_feed_is_read() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("latest.json");
        std::fs::write(&path, r#"{"version":"9.9.9"}"#).expect("write");
        let url = format!("file://{}", path.display());
        let result = check_url(&url, "0.1.0").expect("check");
        assert_eq!(result, UpdateCheck::Available("9.9.9".into()));
        assert!(result.message().contains("9.9.9"));
    }
}
