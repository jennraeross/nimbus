//! File operations and the undo log.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What to do when a destination exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Conflict {
    /// Ask the user.
    #[default]
    Ask,
    /// Overwrite the destination.
    Replace,
    /// Leave the destination and do nothing.
    Skip,
    /// Keep both, by renaming the new file (`name-2`).
    KeepBoth,
}

/// One completed step that can be reverted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UndoStep {
    /// Delete a path this app created (a copy's destination, a new folder).
    Remove(PathBuf),
    /// Move a path back.
    Move {
        /// Where it is now.
        from: PathBuf,
        /// Where it was.
        to: PathBuf,
    },
    /// Restore one item from the platform Trash.
    RestoreTrash {
        /// Where the item belongs.
        path: PathBuf,
        /// The platform Trash id, or the trashed path on macOS.
        id: OsString,
    },
}

/// One item in the platform Trash, in a form the UI can show and restore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashEntry {
    /// The platform Trash id.
    pub id: OsString,
    /// The file name.
    pub name: String,
    /// Where the item was before it went to Trash.
    pub original_path: PathBuf,
    /// Seconds since the Unix epoch, when known.
    pub time_deleted: Option<i64>,
}

/// A stack of completed operations, newest last.
#[derive(Clone, Debug, Default)]
pub struct UndoStack {
    steps: Vec<Vec<UndoStep>>,
    limit: usize,
}

impl UndoStack {
    /// A stack that keeps at most `limit` operations.
    pub fn new(limit: usize) -> Self {
        UndoStack {
            steps: Vec::new(),
            limit,
        }
    }

    /// Records one operation.
    pub fn push(&mut self, steps: Vec<UndoStep>) {
        if steps.is_empty() {
            return;
        }
        self.steps.push(steps);
        if self.steps.len() > self.limit {
            self.steps.remove(0);
        }
    }

    /// Whether anything can be undone.
    pub fn can_undo(&self) -> bool {
        !self.steps.is_empty()
    }

    /// The name of the newest undoable operation, for the menu.
    pub fn last_label(&self) -> Option<String> {
        self.steps.last().map(|steps| match steps.as_slice() {
            [UndoStep::Move { from, .. }] => format!("Undo move of {}", name_of(from)),
            [UndoStep::Remove(path)] => format!("Undo creating {}", name_of(path)),
            [UndoStep::RestoreTrash { path, .. }] => format!("Undo trash of {}", name_of(path)),
            many => format!("Undo {} steps", many.len()),
        })
    }

    /// Reverts the newest operation. Returns what could not be reverted.
    pub fn undo(&mut self) -> Vec<String> {
        let Some(steps) = self.steps.pop() else {
            return Vec::new();
        };
        let mut problems = Vec::new();
        for step in steps.into_iter().rev() {
            let result = match step {
                UndoStep::Remove(path) => remove_path(&path),
                UndoStep::Move { from, to } => move_path(&from, &to).map(|_| ()),
                UndoStep::RestoreTrash { path, id } => restore_trash_item(&path, &id),
            };
            if let Err(err) = result {
                problems.push(err.to_string());
            }
        }
        problems
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// A free name in `dir` for `name`: `name`, then `name-2`, `name-3` and so on.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
    for n in 2..10_000 {
        let candidate = match &ext {
            Some(ext) => format!("{stem}-{n}.{ext}"),
            None => format!("{stem}-{n}"),
        };
        let candidate = dir.join(candidate);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-copy"))
}

/// Where `name` should land inside `dir` under `policy`. `None` means skip this file.
/// `Replace` keeps the destination name; `KeepBoth` counts up (`name-2`); `Skip` returns none.
pub fn resolve_target(dir: &Path, name: &str, policy: Conflict) -> Option<PathBuf> {
    let target = dir.join(name);
    if !target.exists() {
        return Some(target);
    }
    match policy {
        Conflict::Replace => Some(target),
        Conflict::Skip | Conflict::Ask => None,
        Conflict::KeepBoth => Some(unique_path(dir, name)),
    }
}

/// Copies a file or a folder tree. Symlinks are copied as links, not as their targets.
/// Existing destination folders are merged instead of being deleted first.
pub fn copy_path(from: &Path, to: &Path) -> io::Result<()> {
    copy_path_with(from, to, &mut |_, _| true)
}

enum CopyJob {
    File {
        from: PathBuf,
        to: PathBuf,
        bytes: u64,
    },
    Symlink {
        from: PathBuf,
        to: PathBuf,
    },
}

impl CopyJob {
    fn target(&self) -> &Path {
        match self {
            CopyJob::File { to, .. } | CopyJob::Symlink { to, .. } => to,
        }
    }
}

/// Copies a path and calls `on_entry(path, bytes)` for each file. Returning `false` from
/// `on_entry` cancels the copy with an `Interrupted` error.
///
/// A folder tree is copied on several worker threads. Files are spread across destination
/// folders so workers usually write to different directories. A replaced file is written
/// under a temporary name in its destination folder and then renamed over the target.
pub fn copy_path_with<F>(from: &Path, to: &Path, on_entry: &mut F) -> io::Result<()>
where
    F: FnMut(&Path, u64) -> bool + Send,
{
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        copy_symlink(from, to)?;
        if !on_entry(from, 0) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        return Ok(());
    }
    if !meta.is_dir() {
        let callback: ProgressCallback<'_> = Mutex::new(on_entry);
        return copy_file_job(from, to, meta.len(), &callback, &AtomicBool::new(false));
    }
    let mut jobs: Vec<CopyJob> = Vec::new();
    plan_tree(from, to, &mut jobs)?;
    if jobs.is_empty() {
        return Ok(());
    }
    // Interleave jobs by destination folder, so workers do not all write to one folder.
    let mut buckets: HashMap<PathBuf, Vec<CopyJob>> = HashMap::new();
    for job in jobs {
        let parent = job
            .target()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        buckets.entry(parent).or_default().push(job);
    }
    let mut queues: VecDeque<Vec<CopyJob>> = buckets.into_values().collect();
    let mut ordered: Vec<CopyJob> = Vec::new();
    while !queues.is_empty() {
        let Some(bucket) = queues.front_mut() else {
            break;
        };
        if let Some(job) = bucket.pop() {
            ordered.push(job);
        }
        if bucket.is_empty() {
            queues.pop_front();
        } else {
            queues.rotate_left(1);
        }
    }

    let callback: ProgressCallback<'_> = Mutex::new(on_entry);
    let cancelled = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    let first_error: Mutex<Option<io::Error>> = Mutex::new(None);
    let workers = worker_count(ordered.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if cancelled.load(Ordering::Relaxed)
                        || first_error.lock().is_ok_and(|e| e.is_some())
                    {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = ordered.get(index) else {
                        break;
                    };
                    let result = match job {
                        CopyJob::File { from, to, bytes } => {
                            copy_file_job(from, to, *bytes, &callback, &cancelled)
                        }
                        CopyJob::Symlink { from, to } => {
                            copy_symlink_job(from, to, &callback, &cancelled)
                        }
                    };
                    match result {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                            cancelled.store(true, Ordering::Relaxed);
                            break;
                        }
                        Err(err) => {
                            if let Ok(mut slot) = first_error.lock()
                                && slot.is_none()
                            {
                                *slot = Some(err);
                            }
                            cancelled.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            });
        }
    });
    if let Some(err) = first_error.into_inner().unwrap_or(None) {
        return Err(err);
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    Ok(())
}

fn worker_count(jobs: usize) -> usize {
    let available = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(4);
    available.clamp(1, 8).min(jobs.max(1))
}

/// Creates the destination folders and collects one copy job per file or symlink.
fn plan_tree(from: &Path, to: &Path, jobs: &mut Vec<CopyJob>) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        jobs.push(CopyJob::Symlink {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        });
        return Ok(());
    }
    if meta.is_dir() {
        prepare_dir(to)?;
        for item in fs::read_dir(from)? {
            let item = item?;
            plan_tree(&item.path(), &to.join(item.file_name()), jobs)?;
        }
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    jobs.push(CopyJob::File {
        from: from.to_path_buf(),
        to: to.to_path_buf(),
        bytes: meta.len(),
    });
    Ok(())
}

/// Makes `dir` a real folder, merging it when it is already a folder.
fn prepare_dir(dir: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.is_dir() && !meta.file_type().is_symlink() {
            return Ok(());
        }
        remove_path(dir)?;
    }
    fs::create_dir_all(dir)
}

type ProgressCallback<'a> = Mutex<&'a mut (dyn FnMut(&Path, u64) -> bool + Send)>;

fn notify(callback: &ProgressCallback<'_>, path: &Path, bytes: u64) -> io::Result<()> {
    let proceed = callback
        .lock()
        .map(|mut on_entry| on_entry(path, bytes))
        .unwrap_or(false);
    if proceed {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    }
}

fn temp_sibling(target: &Path) -> PathBuf {
    let name = target.file_name().map(OsString::from).unwrap_or_default();
    let mut temp = OsString::from(".");
    temp.push(name);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    temp.push(format!(".nimbus-{}-{counter}.tmp", std::process::id()));
    target.with_file_name(temp)
}

/// Copies a file. When the target already exists, the bytes go to a temporary sibling and
/// a rename puts them in place, so readers never see a half-written file.
fn copy_file_job(
    from: &Path,
    to: &Path,
    bytes: u64,
    callback: &ProgressCallback<'_>,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    let target_exists = fs::symlink_metadata(to).is_ok();
    if !target_exists {
        fs::copy(from, to)?;
        return notify(callback, from, bytes);
    }
    let target_meta = fs::symlink_metadata(to)?;
    if target_meta.is_dir() && !target_meta.file_type().is_symlink() {
        remove_path(to)?;
    }
    let temp = temp_sibling(to);
    let result = (|| {
        fs::copy(from, &temp)?;
        swap_into_place(&temp, to)?;
        notify(callback, from, bytes)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn swap_into_place(temp: &Path, target: &Path) -> io::Result<()> {
    if fs::symlink_metadata(target).is_ok() {
        remove_path(target)?;
    }
    fs::rename(temp, target)
}

#[cfg(not(windows))]
fn swap_into_place(temp: &Path, target: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(target)
        && meta.is_dir()
        && !meta.file_type().is_symlink()
    {
        remove_path(target)?;
    }
    fs::rename(temp, target)
}

fn copy_symlink_job(
    from: &Path,
    to: &Path,
    callback: &ProgressCallback<'_>,
    cancelled: &AtomicBool,
) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    copy_symlink(from, to)?;
    notify(callback, from, 0)
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::symlink_metadata(to).is_ok() {
        remove_path(to)?;
    }
    std::os::unix::fs::symlink(target, to)
}

#[cfg(windows)]
fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    let target = fs::read_link(from)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::symlink_metadata(to).is_ok() {
        remove_path(to)?;
    }
    let points_to_dir = fs::metadata(from).map(|m| m.is_dir()).unwrap_or(false);
    if points_to_dir {
        std::os::windows::fs::symlink_dir(target, to)
    } else {
        std::os::windows::fs::symlink_file(target, to)
    }
}

#[cfg(not(any(unix, windows)))]
fn copy_symlink(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(from, to).map(|_| ())
}

/// Moves a file or a folder, by rename when the two are on one volume and by copy then
/// delete when they are not.
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    move_path_with(from, to, &mut |_, _| true)
}

/// Moves a path with a callback per copied file, for progress and cancel across volumes.
pub fn move_path_with<F>(from: &Path, to: &Path, on_entry: &mut F) -> io::Result<()>
where
    F: FnMut(&Path, u64) -> bool + Send,
{
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            copy_path_with(from, to, on_entry)?;
            remove_path(from)
        }
        Err(err) => Err(err),
    }
}

/// Deletes a file or a whole tree.
pub fn remove_path(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// Moves paths to the platform Trash.
pub fn trash_paths(paths: &[PathBuf]) -> Result<(), String> {
    for path in paths {
        trash::delete(path).map_err(|err| format!("{}: {err}", path.display()))?;
    }
    Ok(())
}

/// Moves paths to the platform Trash and returns undo steps that restore them.
pub fn trash_paths_with_undo(paths: &[PathBuf]) -> Result<Vec<UndoStep>, String> {
    let mut steps = Vec::new();
    for path in paths {
        trash::delete(path).map_err(|err| format!("{}: {err}", path.display()))?;
        steps.push(trash_step_for(path)?);
    }
    Ok(steps)
}

#[cfg(not(target_os = "macos"))]
fn trash_step_for(path: &Path) -> Result<UndoStep, String> {
    let items =
        trash::os_limited::list().map_err(|err| format!("Could not read the Trash: {err}"))?;
    let name = path
        .file_name()
        .ok_or_else(|| "path has no file name".to_string())?;
    let parent = path
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .unwrap_or_else(|| path.parent().unwrap_or(path).to_path_buf());
    let item = items
        .into_iter()
        .rev()
        .find(|item| {
            item.name == name
                && (item.original_parent == parent
                    || item.original_path() == path
                    || item.original_path() == parent.join(name))
        })
        .ok_or_else(|| format!("Could not find {} in the Trash", path.display()))?;
    Ok(UndoStep::RestoreTrash {
        path: path.to_path_buf(),
        id: item.id,
    })
}

#[cfg(target_os = "macos")]
fn mac_trash_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".Trash")
}

#[cfg(target_os = "macos")]
fn trash_step_for(path: &Path) -> Result<UndoStep, String> {
    let name = path
        .file_name()
        .ok_or_else(|| "path has no file name".to_string())?;
    let dir = mac_trash_dir();
    let mut candidate = dir.join(name);
    if !candidate.exists() {
        // Finder and the trash crate may rename a duplicate. Use the newest item with
        // the same extension or name prefix in the Trash folder.
        let stem = name.to_string_lossy();
        let newest = fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                let value = entry.file_name().to_string_lossy().into_owned();
                value == *stem || value.starts_with(&format!("{stem} "))
            })
            .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok());
        if let Some(entry) = newest {
            candidate = entry.path();
        }
    }
    Ok(UndoStep::RestoreTrash {
        path: path.to_path_buf(),
        id: candidate.into_os_string(),
    })
}

/// Lists the items in the platform Trash.
pub fn list_trash() -> Result<Vec<TrashEntry>, String> {
    #[cfg(not(target_os = "macos"))]
    {
        let items =
            trash::os_limited::list().map_err(|err| format!("Could not read the Trash: {err}"))?;
        let mut entries: Vec<TrashEntry> = items
            .into_iter()
            .map(|item| {
                let original_path = item.original_path();
                TrashEntry {
                    id: item.id,
                    name: item.name.to_string_lossy().into_owned(),
                    original_path,
                    time_deleted: Some(item.time_deleted),
                }
            })
            .collect();
        entries.sort_by(|a, b| {
            b.time_deleted
                .cmp(&a.time_deleted)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }
    #[cfg(target_os = "macos")]
    {
        let dir = mac_trash_dir();
        let mut entries = Vec::new();
        let Ok(read) = fs::read_dir(&dir) else {
            return Ok(entries);
        };
        for item in read.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let time_deleted = item
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);
            entries.push(TrashEntry {
                id: item.path().into_os_string(),
                original_path: PathBuf::from("/").join(&name),
                name,
                time_deleted,
            });
        }
        Ok(entries)
    }
}

/// Restores Trash items by id to their original locations.
pub fn restore_trash_entries(ids: &[OsString]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let items: Vec<_> = trash::os_limited::list()
            .map_err(|err| format!("Could not read the Trash: {err}"))?
            .into_iter()
            .filter(|item| ids.contains(&item.id))
            .collect();
        trash::os_limited::restore_all(items).map_err(|err| format!("Restore failed: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        for id in ids {
            let from = PathBuf::from(id);
            let Some(name) = from.file_name() else {
                continue;
            };
            let to = home.join(name);
            if to.exists() {
                return Err(format!("{} already exists", to.display()));
            }
            fs::rename(&from, &to)
                .map_err(|err| format!("Could not restore {}: {err}", from.display()))?;
        }
        Ok(())
    }
}

/// Permanently deletes Trash items by id.
pub fn purge_trash_entries(ids: &[OsString]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let items: Vec<_> = trash::os_limited::list()
            .map_err(|err| format!("Could not read the Trash: {err}"))?
            .into_iter()
            .filter(|item| ids.contains(&item.id))
            .collect();
        trash::os_limited::purge_all(items).map_err(|err| format!("Empty Trash failed: {err}"))
    }
    #[cfg(target_os = "macos")]
    {
        for id in ids {
            let path = PathBuf::from(id);
            remove_path(&path)
                .map_err(|err| format!("Could not delete {}: {err}", path.display()))?;
        }
        Ok(())
    }
}

fn restore_trash_item(path: &Path, id: &OsString) -> io::Result<()> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        let items: Vec<_> = trash::os_limited::list()
            .map_err(|err| io::Error::other(err.to_string()))?
            .into_iter()
            .filter(|item| item.id == *id)
            .collect();
        if items.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the item is no longer in the Trash",
            ));
        }
        trash::os_limited::restore_all(items).map_err(|err| io::Error::other(err.to_string()))
    }
    #[cfg(target_os = "macos")]
    {
        let from = PathBuf::from(id);
        if path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already exists", path.display()),
            ));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&from, path)
    }
}

/// Creates a folder inside `dir` and returns its path.
pub fn create_folder(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let path = unique_path(dir, name);
    fs::create_dir(&path)?;
    Ok(path)
}

/// Creates an empty file inside `dir` and returns its path.
pub fn create_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let path = unique_path(dir, name);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    Ok(path)
}

/// Renames a row inside its own folder. Refuses a name with a path separator.
pub fn rename_to(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let name = new_name.trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid name"));
    }
    let target = path.with_file_name(name);
    if target == path {
        return Ok(path.to_path_buf());
    }
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "a row with that name exists",
        ));
    }
    fs::rename(path, &target)?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_tree_then_undo_removes_the_copy() {
        let dir = tempfile::tempdir().expect("temp");
        let src = dir.path().join("src");
        fs::create_dir_all(src.join("inner")).expect("dirs");
        fs::write(src.join("inner").join("a.txt"), b"a").expect("file");
        let dest = dir.path().join("dest");
        copy_path(&src, &dest).expect("copy");
        assert!(dest.join("inner").join("a.txt").is_file());
        let mut stack = UndoStack::new(10);
        stack.push(vec![UndoStep::Remove(dest.clone())]);
        assert!(stack.can_undo());
        assert!(stack.undo().is_empty());
        assert!(!dest.exists());
    }

    #[test]
    fn copy_replaces_files_without_leaving_temp_files() {
        let dir = tempfile::tempdir().expect("temp");
        let src = dir.path().join("src");
        let dest = dir.path().join("dest");
        fs::create_dir_all(src.join("sub")).expect("dirs");
        fs::create_dir_all(dest.join("sub")).expect("dirs");
        fs::write(src.join("sub").join("a.txt"), b"new").expect("write");
        fs::write(dest.join("sub").join("a.txt"), b"old").expect("write");
        fs::write(dest.join("keep.txt"), b"keep").expect("write");
        copy_path(&src, &dest).expect("copy");
        assert_eq!(
            fs::read(dest.join("sub").join("a.txt")).expect("read"),
            b"new"
        );
        assert!(dest.join("keep.txt").is_file());
        let leftovers: Vec<_> = fs::read_dir(dest.join("sub"))
            .expect("read dir")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn move_then_undo_moves_back() {
        let dir = tempfile::tempdir().expect("temp");
        let from = dir.path().join("a.txt");
        let to = dir.path().join("b.txt");
        fs::write(&from, b"a").expect("file");
        move_path(&from, &to).expect("move");
        let mut stack = UndoStack::new(10);
        stack.push(vec![UndoStep::Move {
            from: to.clone(),
            to: from.clone(),
        }]);
        stack.undo();
        assert!(from.is_file());
        assert!(!to.exists());
    }

    #[test]
    fn unique_names_count_up() {
        let dir = tempfile::tempdir().expect("temp");
        fs::write(dir.path().join("note.txt"), b"x").expect("file");
        assert_eq!(
            unique_path(dir.path(), "note.txt"),
            dir.path().join("note-2.txt")
        );
    }

    #[test]
    fn conflict_policies_pick_a_target() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("a.txt"), b"x").expect("write");
        assert_eq!(
            resolve_target(dir.path(), "a.txt", Conflict::Replace),
            Some(dir.path().join("a.txt"))
        );
        assert_eq!(
            resolve_target(dir.path(), "a.txt", Conflict::KeepBoth),
            Some(dir.path().join("a-2.txt"))
        );
        assert_eq!(resolve_target(dir.path(), "a.txt", Conflict::Skip), None);
        assert_eq!(
            resolve_target(dir.path(), "b.txt", Conflict::Skip),
            Some(dir.path().join("b.txt"))
        );
    }

    #[test]
    fn rename_refuses_separators_and_existing_names() {
        let dir = tempfile::tempdir().expect("temp");
        let path = dir.path().join("a.txt");
        fs::write(&path, b"a").expect("file");
        fs::write(dir.path().join("b.txt"), b"b").expect("file");
        assert!(rename_to(&path, "../escape").is_err());
        assert!(rename_to(&path, "b.txt").is_err());
        assert_eq!(
            rename_to(&path, "c.txt").expect("rename"),
            dir.path().join("c.txt")
        );
    }
}
