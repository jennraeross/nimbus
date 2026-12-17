//! Worker jobs for copy, move, Trash and permanent delete. Each job reports progress,
//! can be cancelled, and returns undo steps for the completed items.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use egui::Context;
use fm_core::ops::{self, Conflict, UndoStep};

/// Where a copy or move should place its files, and how to resolve names that exist.
#[derive(Clone, Debug)]
pub struct TransferTask {
    /// The selected files and folders.
    pub sources: Vec<PathBuf>,
    /// The destination folder.
    pub dest: PathBuf,
    /// Cut (move) instead of copy.
    pub cut: bool,
    /// The default conflict choice for targets not in `decisions`.
    pub policy: Conflict,
    /// Per-target choices from the conflict dialog, keyed by destination path.
    pub decisions: BTreeMap<PathBuf, Conflict>,
}

/// Delete paths to Trash or delete them permanently.
#[derive(Clone, Debug)]
pub struct DeleteTask {
    /// Paths to remove.
    pub paths: Vec<PathBuf>,
    /// Move to Trash instead of permanent delete.
    pub trash: bool,
}

/// A failed operation that can be tried again with only the failed items.
#[derive(Clone, Debug)]
pub enum RetryTask {
    /// Retry a paste with the same destination and conflict choices.
    Transfer(TransferTask),
    /// Retry a delete of the failed paths.
    Delete(DeleteTask),
}

/// Live progress for one operation.
#[derive(Clone, Debug)]
pub struct OpProgress {
    /// Job id.
    pub id: u64,
    /// Verb for the status bar: Copy, Move, Trash or Delete.
    pub verb: &'static str,
    /// Finished top-level items.
    pub done: u64,
    /// Total top-level items.
    pub total: u64,
    /// The file being worked on now.
    pub current: String,
    /// Bytes copied or moved so far.
    pub bytes_done: u64,
    /// Total bytes for the job.
    pub bytes_total: u64,
}

/// The finished result of one operation.
#[derive(Clone, Debug)]
pub struct OpResult {
    /// Job id.
    pub id: u64,
    /// Verb for the status message.
    pub verb: &'static str,
    /// Undo steps for completed items.
    pub steps: Vec<UndoStep>,
    /// Completed top-level items.
    pub completed: usize,
    /// Items left alone because of a skip choice.
    pub skipped: usize,
    /// Failed source paths.
    pub failed: Vec<PathBuf>,
    /// Failure messages, one per failed item.
    pub messages: Vec<String>,
    /// The user cancelled the job.
    pub cancelled: bool,
    /// The operation was a cut and finished cleanly, so the app clipboard can be cleared.
    pub clear_clipboard: bool,
    /// Retry job for the failed items, when there are any.
    pub retry: Option<RetryTask>,
}

/// An event sent from an operation worker to the UI.
#[derive(Debug)]
pub enum OpEvent {
    /// New progress numbers.
    Progress(OpProgress),
    /// The operation finished.
    Finished(OpResult),
}

/// Starts file-operation worker threads and collects their events.
pub struct FileOpJobs {
    tx: Sender<OpEvent>,
    rx: Receiver<OpEvent>,
    next_id: u64,
}

impl FileOpJobs {
    /// Creates an empty job pool.
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        FileOpJobs { tx, rx, next_id: 1 }
    }

    /// Starts a copy or move. Returns its id and cancel flag.
    pub fn start_transfer(&mut self, ctx: &Context, task: TransferTask) -> (u64, Arc<AtomicBool>) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let worker_cancel = cancel.clone();
        thread::spawn(move || {
            let result = run_transfer(id, &task, &worker_cancel, &tx, &ctx);
            let _ = tx.send(OpEvent::Finished(result));
            ctx.request_repaint();
        });
        (id, cancel)
    }

    /// Starts a Trash or permanent delete. Returns its id and cancel flag.
    pub fn start_delete(
        &mut self,
        ctx: &Context,
        paths: Vec<PathBuf>,
        trash: bool,
    ) -> (u64, Arc<AtomicBool>) {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        let worker_cancel = cancel.clone();
        thread::spawn(move || {
            let result = run_delete(id, &paths, trash, &worker_cancel, &tx, &ctx);
            let _ = tx.send(OpEvent::Finished(result));
            ctx.request_repaint();
        });
        (id, cancel)
    }

    /// Takes every queued event.
    pub fn drain(&mut self) -> Vec<OpEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Default for FileOpJobs {
    fn default() -> Self {
        Self::new()
    }
}

fn measure(path: &Path, cancel: &AtomicBool) -> (u64, u64) {
    if cancel.load(Ordering::Relaxed) {
        return (0, 0);
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return (0, 0);
    };
    if meta.file_type().is_symlink() {
        return (1, 0);
    }
    if meta.is_dir() {
        let mut files = 0u64;
        let mut bytes = 0u64;
        if let Ok(read) = std::fs::read_dir(path) {
            for item in read.flatten() {
                let (f, b) = measure(&item.path(), cancel);
                files += f;
                bytes += b;
            }
        }
        (files, bytes)
    } else {
        (1, meta.len())
    }
}

#[allow(clippy::too_many_arguments)]
fn send_progress(
    tx: &Sender<OpEvent>,
    ctx: &Context,
    id: u64,
    verb: &'static str,
    done: u64,
    total: u64,
    current: &str,
    bytes_done: u64,
    bytes_total: u64,
) {
    let _ = tx.send(OpEvent::Progress(OpProgress {
        id,
        verb,
        done,
        total,
        current: current.to_string(),
        bytes_done,
        bytes_total,
    }));
    ctx.request_repaint();
}

fn run_transfer(
    id: u64,
    task: &TransferTask,
    cancel: &AtomicBool,
    tx: &Sender<OpEvent>,
    ctx: &Context,
) -> OpResult {
    let verb = if task.cut { "Move" } else { "Copy" };
    let total_items = task.sources.len() as u64;
    let mut total_bytes = 0u64;
    let mut source_measures = Vec::with_capacity(task.sources.len());
    for source in &task.sources {
        let (files, bytes) = measure(source, cancel);
        source_measures.push((files, bytes));
        total_bytes += bytes;
    }
    send_progress(
        tx,
        ctx,
        id,
        verb,
        0,
        total_items,
        "Starting…",
        0,
        total_bytes,
    );

    let mut steps: Vec<UndoStep> = Vec::new();
    let mut completed = 0usize;
    let mut skipped = 0usize;
    let mut failed: Vec<PathBuf> = Vec::new();
    let mut messages: Vec<String> = Vec::new();
    let mut cancelled = false;
    let mut bytes_done = 0u64;
    let mut files_done = 0u64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    for (index, source) in task.sources.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            failed.push(source.clone());
            messages.push(format!("{}: no file name", source.display()));
            continue;
        };
        let initial_target = task.dest.join(&name);
        let mut target = initial_target.clone();
        if std::fs::symlink_metadata(&target).is_ok() {
            let choice = task
                .decisions
                .get(&initial_target)
                .copied()
                .unwrap_or(task.policy);
            match choice {
                Conflict::Skip => {
                    skipped += 1;
                    send_progress(
                        tx,
                        ctx,
                        id,
                        verb,
                        (index + 1) as u64,
                        total_items,
                        &name,
                        bytes_done,
                        total_bytes,
                    );
                    continue;
                }
                Conflict::KeepBoth | Conflict::Ask => target = ops::unique_path(&task.dest, &name),
                Conflict::Replace => {}
            }
        }

        let files_before = files_done;
        let bytes_before = bytes_done;
        let mut on_entry = |path: &Path, bytes: u64| {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            files_done = files_done.saturating_add(1);
            bytes_done = bytes_done.saturating_add(bytes);
            if last_emit.elapsed() >= Duration::from_millis(60) {
                last_emit = Instant::now();
                let current = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| name.clone());
                send_progress(
                    tx,
                    ctx,
                    id,
                    verb,
                    index as u64,
                    total_items,
                    &current,
                    bytes_done.min(total_bytes),
                    total_bytes,
                );
            }
            true
        };
        let result = if task.cut {
            ops::move_path_with(source, &target, &mut on_entry)
        } else {
            ops::copy_path_with(source, &target, &mut on_entry)
        };
        match result {
            Ok(()) => {
                let (files, bytes) = source_measures.get(index).copied().unwrap_or((0, 0));
                // A same-volume rename does not call the callback, so count its files now.
                if files_done == files_before {
                    files_done = files_done.saturating_add(files);
                }
                if bytes_done == bytes_before {
                    bytes_done = bytes_done.saturating_add(bytes);
                }
                completed += 1;
                if task.cut {
                    steps.push(UndoStep::Move {
                        from: target,
                        to: source.clone(),
                    });
                } else {
                    steps.push(UndoStep::Remove(target));
                }
                send_progress(
                    tx,
                    ctx,
                    id,
                    verb,
                    (index + 1) as u64,
                    total_items,
                    &name,
                    bytes_done.min(total_bytes),
                    total_bytes,
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {
                cancelled = true;
                break;
            }
            Err(err) => {
                failed.push(source.clone());
                messages.push(format!("{name}: {err}"));
                send_progress(
                    tx,
                    ctx,
                    id,
                    verb,
                    (index + 1) as u64,
                    total_items,
                    &name,
                    bytes_done.min(total_bytes),
                    total_bytes,
                );
            }
        }
    }

    let retry = (!failed.is_empty()).then(|| {
        RetryTask::Transfer(TransferTask {
            sources: failed.clone(),
            dest: task.dest.clone(),
            cut: task.cut,
            policy: task.policy,
            decisions: task.decisions.clone(),
        })
    });
    let clear_clipboard = task.cut && messages.is_empty() && !cancelled;
    OpResult {
        id,
        verb,
        steps,
        completed,
        skipped,
        failed,
        messages,
        cancelled,
        clear_clipboard,
        retry,
    }
}

fn run_delete(
    id: u64,
    paths: &[PathBuf],
    trash: bool,
    cancel: &AtomicBool,
    tx: &Sender<OpEvent>,
    ctx: &Context,
) -> OpResult {
    let verb = if trash { "Trash" } else { "Delete" };
    let total = paths.len() as u64;
    send_progress(tx, ctx, id, verb, 0, total, "Starting…", 0, 0);
    let mut steps: Vec<UndoStep> = Vec::new();
    let mut completed = 0usize;
    let mut failed: Vec<PathBuf> = Vec::new();
    let mut messages: Vec<String> = Vec::new();
    let mut cancelled = false;

    for (index, path) in paths.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let result: Result<Option<UndoStep>, String> = if trash {
            ops::trash_paths_with_undo(std::slice::from_ref(path)).map(|mut made| made.pop())
        } else {
            ops::remove_path(path)
                .map(|_| None)
                .map_err(|err| err.to_string())
        };
        match result {
            Ok(step) => {
                if let Some(step) = step {
                    steps.push(step);
                }
                completed += 1;
            }
            Err(err) => {
                failed.push(path.clone());
                messages.push(format!("{name}: {err}"));
            }
        }
        send_progress(tx, ctx, id, verb, (index + 1) as u64, total, &name, 0, 0);
    }

    let retry = (!failed.is_empty()).then(|| {
        RetryTask::Delete(DeleteTask {
            paths: failed.clone(),
            trash,
        })
    });
    OpResult {
        id,
        verb,
        steps,
        completed,
        skipped: 0,
        failed,
        messages,
        cancelled,
        clear_clipboard: false,
        retry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for_result(jobs: &mut FileOpJobs) -> OpResult {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            for event in jobs.drain() {
                if let OpEvent::Finished(result) = event {
                    return result;
                }
            }
            assert!(Instant::now() < deadline, "operation did not finish");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_transfer_runs_on_a_worker_and_returns_an_undo_step() {
        let dir = tempfile::tempdir().expect("temp");
        let source = dir.path().join("a.txt");
        std::fs::write(&source, b"hello").expect("write");
        let dest = dir.path().join("dest");
        std::fs::create_dir(&dest).expect("mkdir");
        let ctx = Context::default();
        let mut jobs = FileOpJobs::new();
        jobs.start_transfer(
            &ctx,
            TransferTask {
                sources: vec![source],
                dest: dest.clone(),
                cut: false,
                policy: Conflict::KeepBoth,
                decisions: BTreeMap::new(),
            },
        );
        let result = wait_for_result(&mut jobs);
        assert!(result.failed.is_empty());
        assert_eq!(result.completed, 1);
        assert!(dest.join("a.txt").is_file());
        assert_eq!(result.steps.len(), 1);
    }

    #[test]
    fn replace_merges_folder_contents() {
        let dir = tempfile::tempdir().expect("temp");
        let source = dir.path().join("src");
        std::fs::create_dir(&source).expect("mkdir");
        std::fs::write(source.join("new.txt"), b"new").expect("write");
        let dest = dir.path().join("dest");
        std::fs::create_dir(&dest).expect("mkdir");
        std::fs::write(dest.join("keep.txt"), b"keep").expect("write");
        let ctx = Context::default();
        let mut jobs = FileOpJobs::new();
        let mut decisions = BTreeMap::new();
        decisions.insert(dest.join("src"), Conflict::Replace);
        jobs.start_transfer(
            &ctx,
            TransferTask {
                sources: vec![source],
                dest: dest.clone(),
                cut: false,
                policy: Conflict::Replace,
                decisions,
            },
        );
        let result = wait_for_result(&mut jobs);
        assert!(result.failed.is_empty());
        assert!(dest.join("src").join("new.txt").is_file());
        assert!(dest.join("keep.txt").is_file());
    }
}
