//! Fuzzy matching and a bounded recursive search.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// Scores `query` against `target`. Higher is better. `None` when a character is missing.
pub fn score(query: &str, target: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    if query.is_ascii() && target.is_ascii() {
        return score_ascii(query.as_bytes(), target.as_bytes());
    }
    score_unicode(query, target)
}

/// ASCII scoring reads bytes directly, with no per-candidate allocation.
fn score_ascii(query: &[u8], target: &[u8]) -> Option<i32> {
    if query.len() > target.len() {
        return None;
    }
    let mut score = 0i32;
    let mut search_from = 0usize;
    let mut previous: Option<usize> = None;
    for &wanted in query {
        let wanted = wanted.to_ascii_lowercase();
        let mut found = None;
        for (index, &candidate) in target.iter().enumerate().skip(search_from) {
            if candidate.to_ascii_lowercase() == wanted {
                found = Some(index);
                break;
            }
        }
        let index = found?;
        score += 10;
        if let Some(prev) = previous {
            if index == prev + 1 {
                score += 15;
            }
        } else if index == 0 {
            score += 20;
        }
        let before = if index == 0 { b'/' } else { target[index - 1] };
        if matches!(before, b'/' | b'\\' | b'_' | b'-' | b'.' | b' ') {
            score += 12;
        }
        previous = Some(index);
        search_from = index + 1;
    }
    score -= (target.len().saturating_sub(query.len()) as i32) / 4;
    Some(score)
}

fn score_unicode(query: &str, target: &str) -> Option<i32> {
    let query_lower: Vec<char> = query.to_lowercase().chars().collect();
    let target_chars: Vec<char> = target.chars().collect();
    let target_lower: Vec<char> = target.to_lowercase().chars().collect();
    if query_lower.len() > target_lower.len() {
        return None;
    }
    let mut score = 0i32;
    let mut search_from = 0usize;
    let mut previous: Option<usize> = None;
    for wanted in &query_lower {
        let mut found = None;
        for (index, candidate) in target_lower.iter().enumerate().skip(search_from) {
            if candidate == wanted {
                found = Some(index);
                break;
            }
        }
        let index = found?;
        score += 10;
        if let Some(prev) = previous {
            if index == prev + 1 {
                score += 15;
            }
        } else if index == 0 {
            score += 20;
        }
        let before = if index == 0 {
            '/'
        } else {
            target_chars[index - 1]
        };
        if matches!(before, '/' | '\\' | '_' | '-' | '.' | ' ') {
            score += 12;
        }
        previous = Some(index);
        search_from = index + 1;
    }
    // Shorter names with the same match are better.
    score -= (target_lower.len().saturating_sub(query_lower.len()) as i32) / 4;
    Some(score)
}

/// One search hit.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The file or folder.
    pub path: PathBuf,
    /// The score.
    pub score: i32,
    /// A matching line when the hit came from file content.
    pub snippet: Option<String>,
}

/// Visits every folder under `root` and keeps the best `limit` names that match `query`.
/// Bounded by depth and by the number of folders visited, so a huge disk can not hang it.
pub fn search(
    root: &Path,
    query: &str,
    limit: usize,
    include_hidden: bool,
    max_visited: usize,
) -> Vec<Hit> {
    let cancel = AtomicBool::new(false);
    search_impl(
        root,
        query,
        limit,
        include_hidden,
        max_visited,
        false,
        0,
        &cancel,
    )
}

/// Like [`search`], but stops when `cancel` becomes true.
pub fn search_cancellable(
    root: &Path,
    query: &str,
    limit: usize,
    include_hidden: bool,
    max_visited: usize,
    cancel: &AtomicBool,
) -> Vec<Hit> {
    search_impl(
        root,
        query,
        limit,
        include_hidden,
        max_visited,
        false,
        0,
        cancel,
    )
}

/// Like [`search`], but also looks inside small text files for `query`.
/// `max_file_bytes` limits the bytes read from each file.
pub fn search_with_content(
    root: &Path,
    query: &str,
    limit: usize,
    include_hidden: bool,
    max_visited: usize,
    max_file_bytes: usize,
) -> Vec<Hit> {
    let cancel = AtomicBool::new(false);
    search_with_content_cancellable(
        root,
        query,
        limit,
        include_hidden,
        max_visited,
        max_file_bytes,
        &cancel,
    )
}

/// Like [`search_with_content`], but stops when `cancel` becomes true.
pub fn search_with_content_cancellable(
    root: &Path,
    query: &str,
    limit: usize,
    include_hidden: bool,
    max_visited: usize,
    max_file_bytes: usize,
    cancel: &AtomicBool,
) -> Vec<Hit> {
    search_impl(
        root,
        query,
        limit,
        include_hidden,
        max_visited,
        true,
        max_file_bytes,
        cancel,
    )
}

/// Build and cache folders that are rarely what a search wants.
fn skipped_dir(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | "target"
            | "__pycache__"
            | ".git"
            | ".svn"
            | ".hg"
            | ".cache"
            | ".venv"
            | "bower_components"
    )
}

#[allow(clippy::too_many_arguments)]
fn search_impl(
    root: &Path,
    query: &str,
    limit: usize,
    include_hidden: bool,
    max_visited: usize,
    contents: bool,
    max_file_bytes: usize,
    cancel: &AtomicBool,
) -> Vec<Hit> {
    if limit == 0 || max_visited == 0 || cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let needle = query.to_lowercase();
    let queue: Mutex<VecDeque<(PathBuf, usize)>> =
        Mutex::new(VecDeque::from([(root.to_path_buf(), 0usize)]));
    let wake = Condvar::new();
    let pending = AtomicUsize::new(1);
    let visited = AtomicUsize::new(0);
    let mut collected: Vec<Hit> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut hits: Vec<Hit> = Vec::new();
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let item = {
                        let Ok(mut guard) = queue.lock() else {
                            break;
                        };
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                break None;
                            }
                            if let Some(item) = guard.pop_front() {
                                break Some(item);
                            }
                            if pending.load(Ordering::Relaxed) == 0 {
                                break None;
                            }
                            let Ok((next, _)) = wake.wait_timeout(guard, Duration::from_millis(25))
                            else {
                                break None;
                            };
                            guard = next;
                        }
                    };
                    let Some((dir, depth)) = item else {
                        break;
                    };
                    if depth <= 12
                        && visited.fetch_add(1, Ordering::Relaxed) < max_visited
                        && !cancel.load(Ordering::Relaxed)
                    {
                        let mut children: Vec<(PathBuf, usize)> = Vec::new();
                        if let Ok(read) = std::fs::read_dir(&dir) {
                            for item in read.flatten() {
                                if cancel.load(Ordering::Relaxed) {
                                    break;
                                }
                                let path = item.path();
                                let name = item.file_name().to_string_lossy().into_owned();
                                if !include_hidden && name.starts_with('.') {
                                    continue;
                                }
                                let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
                                if is_dir && !skipped_dir(&name) {
                                    children.push((path.clone(), depth + 1));
                                }
                                let relative = path
                                    .strip_prefix(root)
                                    .unwrap_or(&path)
                                    .to_string_lossy()
                                    .into_owned();
                                if let Some(score) = score(query, &relative) {
                                    hits.push(Hit {
                                        path,
                                        score,
                                        snippet: None,
                                    });
                                    trim_hits(&mut hits, limit);
                                } else if contents
                                    && !is_dir
                                    && !query.is_empty()
                                    && let Some(snippet) =
                                        content_match(&path, &needle, max_file_bytes)
                                {
                                    hits.push(Hit {
                                        path,
                                        score: 5 + query.len() as i32,
                                        snippet: Some(snippet),
                                    });
                                    trim_hits(&mut hits, limit);
                                }
                            }
                        }
                        if !children.is_empty()
                            && !cancel.load(Ordering::Relaxed)
                            && let Ok(mut guard) = queue.lock()
                        {
                            pending.fetch_add(children.len(), Ordering::Relaxed);
                            guard.extend(children);
                            wake.notify_all();
                        }
                    }
                    pending.fetch_sub(1, Ordering::Relaxed);
                    wake.notify_all();
                }
                hits
            }));
        }
        for handle in handles {
            if let Ok(hits) = handle.join() {
                collected.extend(hits);
            }
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    collected.retain(|hit| seen.insert(hit.path.clone()));
    sort_hits(&mut collected);
    collected.truncate(limit);
    collected
}

fn trim_hits(hits: &mut Vec<Hit>, limit: usize) {
    if hits.len() > limit.saturating_mul(8) {
        sort_hits(hits);
        hits.truncate(limit);
    }
}

fn sort_hits(hits: &mut [Hit]) {
    hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.cmp(&b.path)));
}

/// Looks for `needle` (already lowercased) in a small text file and returns the matching line.
fn content_match(path: &Path, needle: &str, max_file_bytes: usize) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() as usize > max_file_bytes {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        if line.to_lowercase().contains(needle) {
            let trimmed = line.trim();
            let mut end = trimmed.len().min(160);
            while end > 0 && !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            return Some(trimmed[..end].to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_in_order_and_scores_contiguous_higher() {
        assert!(score("thms", "themes").is_some());
        assert!(score("zzz", "themes").is_none());
        let contiguous = score("the", "theme.rs").expect("a");
        let scattered = score("the", "t-h-e.rs").expect("b");
        assert!(contiguous > scattered);
    }

    #[test]
    fn content_search_finds_a_line_inside_a_text_file() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("notes.txt"), b"first line\nneedle here\n").expect("write");
        let hits = search_with_content(dir.path(), "needle", 10, false, 10_000, 1_000_000);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].snippet.as_deref(), Some("needle here"));
    }

    #[test]
    fn search_skips_build_and_cache_folders() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(dir.path().join("node_modules").join("pkg")).expect("dirs");
        std::fs::write(
            dir.path()
                .join("node_modules")
                .join("pkg")
                .join("needle.js"),
            b"x",
        )
        .expect("file");
        std::fs::write(dir.path().join("needle.txt"), b"x").expect("file");
        let hits = search(dir.path(), "needle", 10, false, 10_000);
        assert!(hits.iter().any(|hit| hit.path.ends_with("needle.txt")));
        assert!(
            hits.iter()
                .all(|hit| !hit.path.to_string_lossy().contains("node_modules"))
        );
    }

    #[test]
    fn cancelled_searches_return_nothing() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("a.txt"), b"x").expect("write");
        let cancel = AtomicBool::new(true);
        assert!(search_cancellable(dir.path(), "a", 10, false, 10_000, &cancel).is_empty());
    }

    #[test]
    fn search_finds_a_nested_file_and_honours_hidden() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(dir.path().join("docs").join("inner")).expect("dirs");
        std::fs::write(
            dir.path().join("docs").join("inner").join("themes.md"),
            b"x",
        )
        .expect("file");
        std::fs::write(dir.path().join("docs").join(".hidden.md"), b"x").expect("hidden");
        let hits = search(dir.path(), "themes", 10, false, 10_000);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("themes.md"));
        let hidden = search(dir.path(), "hidden", 10, false, 10_000);
        assert!(hidden.is_empty());
        let hidden = search(dir.path(), "hidden", 10, true, 10_000);
        assert_eq!(hidden.len(), 1);
    }
}
