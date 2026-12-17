//! A small worker pool for image previews with a priority queue and stale-job dropping.
//!
//! Large previews (Quick Look, side pane, Miller preview) run before grid thumbnails.
//! Duplicate jobs are skipped, and queued large-preview jobs for an older path are dropped
//! when a newer path is requested.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use crate::cache::ThumbStore;
use crate::preview::load_or_decode;

/// Priority of a grid thumbnail.
pub(crate) const PRIORITY_THUMB: u8 = 1;
/// Priority of Quick Look, the side pane and the Miller preview column.
pub(crate) const PRIORITY_PREVIEW: u8 = 2;

/// The result of one image job.
pub(crate) enum DecodeResult {
    /// Decoded RGBA pixels.
    Ready(usize, usize, Vec<u8>),
    /// The file is not an image or could not be decoded.
    Failed,
    /// Another request replaced this job before it started decoding.
    Cancelled,
}

struct QueuedJob {
    priority: u8,
    seq: u64,
    epoch: u64,
    path: PathBuf,
    max: u32,
    tx: Sender<DecodeResult>,
}

impl PartialEq for QueuedJob {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
    }
}

impl Eq for QueuedJob {}

impl Ord for QueuedJob {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

impl PartialOrd for QueuedJob {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Default)]
struct State {
    queue: BinaryHeap<QueuedJob>,
    latest: HashMap<(PathBuf, u32), u64>,
    latest_preview: Option<PathBuf>,
    epoch: u64,
}

/// A fixed set of image decode workers shared by every thumbnail and preview request.
pub(crate) struct ImagePool {
    state: Arc<(Mutex<State>, Condvar)>,
    next_seq: u64,
}

impl ImagePool {
    /// Starts `workers` threads (at least one).
    pub(crate) fn new(workers: usize, store: Option<ThumbStore>) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        for _ in 0..workers.max(1) {
            let state = Arc::clone(&state);
            let store = store.clone();
            thread::spawn(move || worker_loop(state, store));
        }
        ImagePool { state, next_seq: 1 }
    }

    /// Queues one image job. `priority` is [`PRIORITY_THUMB`] or [`PRIORITY_PREVIEW`].
    pub(crate) fn submit(
        &mut self,
        path: PathBuf,
        max: u32,
        priority: u8,
        tx: Sender<DecodeResult>,
    ) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        let Ok(mut state) = self.state.0.lock() else {
            let _ = tx.send(DecodeResult::Cancelled);
            return seq;
        };
        let epoch = state.epoch;
        state.latest.insert((path.clone(), max), seq);
        if priority >= PRIORITY_PREVIEW {
            let changed_path = state.latest_preview.as_ref() != Some(&path);
            state.latest_preview = Some(path.clone());
            if changed_path {
                let queue = std::mem::take(&mut state.queue).into_vec();
                let mut keep = Vec::with_capacity(queue.len());
                for job in queue {
                    if job.priority >= PRIORITY_PREVIEW && job.path != path {
                        let _ = job.tx.send(DecodeResult::Cancelled);
                    } else {
                        keep.push(job);
                    }
                }
                state.queue = BinaryHeap::from(keep);
            }
        }
        state.queue.push(QueuedJob {
            priority,
            seq,
            epoch,
            path,
            max,
            tx,
        });
        self.state.1.notify_one();
        seq
    }

    /// Cancels every queued job. Jobs that are already decoding finish, but their results
    /// go to dropped receivers.
    pub(crate) fn cancel_pending(&mut self) {
        let Ok(mut state) = self.state.0.lock() else {
            return;
        };
        state.epoch = state.epoch.wrapping_add(1);
        let queue = std::mem::take(&mut state.queue).into_vec();
        for job in queue {
            let _ = job.tx.send(DecodeResult::Cancelled);
        }
        state.latest.clear();
        state.latest_preview = None;
        self.state.1.notify_all();
    }
}

fn worker_loop(state: Arc<(Mutex<State>, Condvar)>, store: Option<ThumbStore>) {
    loop {
        let job = {
            let Ok(mut guard) = state.0.lock() else {
                return;
            };
            loop {
                if let Some(job) = guard.queue.pop() {
                    break job;
                }
                let Ok(next) = state.1.wait(guard) else {
                    return;
                };
                guard = next;
            }
        };
        let current = {
            match state.0.lock() {
                Ok(mut guard) => {
                    let key = (job.path.clone(), job.max);
                    let latest = guard.latest.get(&key).copied() == Some(job.seq);
                    let preview_current = job.priority < PRIORITY_PREVIEW
                        || guard.latest_preview.as_ref() == Some(&job.path);
                    if latest && preview_current && guard.epoch == job.epoch {
                        guard.latest.remove(&key);
                        true
                    } else {
                        false
                    }
                }
                Err(_) => false,
            }
        };
        if !current {
            let _ = job.tx.send(DecodeResult::Cancelled);
            continue;
        }
        let result = match load_or_decode(&job.path, job.max, store.as_ref()) {
            Some((width, height, rgba)) => DecodeResult::Ready(width, height, rgba),
            None => DecodeResult::Failed,
        };
        let _ = job.tx.send(result);
    }
}
