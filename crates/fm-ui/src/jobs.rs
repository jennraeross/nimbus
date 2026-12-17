//! Worker jobs for main column listings: one job per folder path, newest wins, with a
//! small cache of finished listings. No folder is read or sorted on the UI thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use egui::Context;
use fm_core::entry::list_dir_until;
use fm_core::fuzzy::{self, Hit};
use fm_core::{Listing, SortSpec};

struct Job {
    id: u64,
    path: PathBuf,
    spec: SortSpec,
    show_hidden: bool,
    preloaded: Option<Listing>,
    ctx: Context,
}

struct Done {
    id: u64,
    path: PathBuf,
    listing: Listing,
    raw: Listing,
}

struct Pending {
    id: u64,
    spec: SortSpec,
    show_hidden: bool,
}

struct Cached {
    path: PathBuf,
    spec: SortSpec,
    show_hidden: bool,
    listing: Listing,
}

struct CachedRaw {
    path: PathBuf,
    show_hidden: bool,
    listing: Listing,
}

/// Reads folders on a small worker pool and returns finished listings to the UI.
pub struct ListingJobs {
    tx: Sender<Job>,
    rx: Receiver<Done>,
    latest: HashMap<PathBuf, Pending>,
    latest_shared: Arc<std::sync::Mutex<HashMap<PathBuf, u64>>>,
    next_id: u64,
    cache: Vec<Cached>,
    raw_cache: Vec<CachedRaw>,
    capacity: usize,
}

impl ListingJobs {
    /// Starts `workers` threads (at least one) and an empty cache of `capacity` listings.
    pub fn new(workers: usize, capacity: usize) -> Self {
        let (tx, job_rx) = mpsc::channel::<Job>();
        let (done_tx, rx) = mpsc::channel::<Done>();
        let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
        let latest_shared: Arc<std::sync::Mutex<HashMap<PathBuf, u64>>> =
            Arc::new(std::sync::Mutex::new(HashMap::new()));
        for _ in 0..workers.max(1) {
            let job_rx = Arc::clone(&job_rx);
            let done_tx = done_tx.clone();
            let latest_shared = Arc::clone(&latest_shared);
            thread::spawn(move || {
                let still_latest = |id: u64, path: &Path| {
                    latest_shared
                        .lock()
                        .map(|latest| latest.get(path) == Some(&id))
                        .unwrap_or(false)
                };
                loop {
                    let job = {
                        let Ok(receiver) = job_rx.lock() else {
                            return;
                        };
                        receiver.recv()
                    };
                    let Ok(job) = job else {
                        return;
                    };
                    let raw = match job.preloaded {
                        Some(raw) => raw,
                        None => {
                            let mut raw =
                                list_dir_until(&job.path, || still_latest(job.id, &job.path));
                            if !still_latest(job.id, &job.path) {
                                continue;
                            }
                            if !job.show_hidden {
                                raw.entries.retain(|entry| !entry.hidden);
                            }
                            raw
                        }
                    };
                    if !still_latest(job.id, &job.path) {
                        continue;
                    }
                    let mut listing = raw.clone();
                    job.spec.apply(&mut listing.entries);
                    if !still_latest(job.id, &job.path) {
                        continue;
                    }
                    let done_path = job.path;
                    if done_tx
                        .send(Done {
                            id: job.id,
                            path: done_path.clone(),
                            listing,
                            raw,
                        })
                        .is_err()
                    {
                        return;
                    }
                    if let Ok(mut shared) = latest_shared.lock()
                        && shared.get(&done_path) == Some(&job.id)
                    {
                        shared.remove(&done_path);
                    }
                    job.ctx.request_repaint();
                }
            });
        }
        ListingJobs {
            tx,
            rx,
            latest: HashMap::new(),
            latest_shared,
            next_id: 0,
            cache: Vec::new(),
            raw_cache: Vec::new(),
            capacity,
        }
    }

    /// Returns a cached listing for the same folder and sort settings.
    pub fn cached(&mut self, path: &Path, spec: SortSpec, show_hidden: bool) -> Option<Listing> {
        let position = self.cache.iter().position(|entry| {
            entry.path == path && entry.spec == spec && entry.show_hidden == show_hidden
        })?;
        let entry = self.cache.remove(position);
        let listing = entry.listing.clone();
        self.cache.push(entry);
        Some(listing)
    }

    /// Queues a read for `path`. The newest request for a path wins; duplicate requests
    /// with the same settings while one is in flight are skipped. When the raw listing is
    /// cached, the worker re-sorts it without a disk read.
    pub fn request(&mut self, ctx: &Context, path: &Path, spec: SortSpec, show_hidden: bool) {
        if let Some(pending) = self.latest.get(path)
            && pending.spec == spec
            && pending.show_hidden == show_hidden
        {
            return;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.latest.insert(
            path.to_path_buf(),
            Pending {
                id,
                spec,
                show_hidden,
            },
        );
        if let Ok(mut shared) = self.latest_shared.lock() {
            shared.insert(path.to_path_buf(), id);
        }
        let preloaded = self
            .raw_cache
            .iter()
            .rev()
            .find(|entry| entry.path == path && entry.show_hidden == show_hidden)
            .map(|entry| entry.listing.clone());
        let _ = self.tx.send(Job {
            id,
            path: path.to_path_buf(),
            spec,
            show_hidden,
            preloaded,
            ctx: ctx.clone(),
        });
    }

    /// Takes every finished listing that is still the newest request for its path.
    pub fn drain(&mut self) -> Vec<(PathBuf, Listing)> {
        let mut done = Vec::new();
        while let Ok(result) = self.rx.try_recv() {
            let Some(pending) = self.latest.get(&result.path) else {
                continue;
            };
            if pending.id != result.id {
                continue;
            }
            let pending = self.latest.remove(&result.path).expect("pending exists");
            self.remember(
                result.path.clone(),
                pending.spec,
                pending.show_hidden,
                result.listing.clone(),
            );
            self.remember_raw(result.path.clone(), pending.show_hidden, result.raw);
            done.push((result.path, result.listing));
        }
        done
    }

    fn remember(&mut self, path: PathBuf, spec: SortSpec, show_hidden: bool, listing: Listing) {
        if self.capacity == 0 {
            return;
        }
        self.cache.retain(|entry| {
            !(entry.path == path && entry.spec == spec && entry.show_hidden == show_hidden)
        });
        self.cache.push(Cached {
            path,
            spec,
            show_hidden,
            listing,
        });
        while self.cache.len() > self.capacity {
            self.cache.remove(0);
        }
    }

    fn remember_raw(&mut self, path: PathBuf, show_hidden: bool, listing: Listing) {
        if self.capacity == 0 {
            return;
        }
        self.raw_cache
            .retain(|entry| !(entry.path == path && entry.show_hidden == show_hidden));
        self.raw_cache.push(CachedRaw {
            path,
            show_hidden,
            listing,
        });
        while self.raw_cache.len() > self.capacity {
            self.raw_cache.remove(0);
        }
    }

    /// Drops finished listings and in-flight handles, so changed folders are read again.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.raw_cache.clear();
        self.latest.clear();
        if let Ok(mut shared) = self.latest_shared.lock() {
            shared.clear();
        }
    }

    /// Drops in-flight handles only. Cached listings stay valid for later reuse.
    pub fn invalidate_pending(&mut self) {
        self.latest.clear();
        if let Ok(mut shared) = self.latest_shared.lock() {
            shared.clear();
        }
    }

    /// Whether a request for `path` is in flight.
    pub fn is_pending(&self, path: &Path) -> bool {
        self.latest.contains_key(path)
    }
}

/// One async fuzzy search request.
pub struct SearchRequest {
    /// Folder tree root.
    pub root: PathBuf,
    /// Search text.
    pub query: String,
    /// Include hidden files.
    pub include_hidden: bool,
    /// Match file contents as well as names.
    pub contents: bool,
}

struct SearchJob {
    id: u64,
    request: SearchRequest,
    ctx: Context,
    cancel: Arc<AtomicBool>,
}

struct SearchDone {
    id: u64,
    hits: Vec<Hit>,
}

/// Runs fuzzy and content searches on worker threads, newest request wins.
pub struct SearchJobs {
    tx: Sender<SearchJob>,
    rx: Receiver<SearchDone>,
    latest: Option<u64>,
    next_id: u64,
    cancel: Option<Arc<AtomicBool>>,
}

impl SearchJobs {
    /// Starts one search dispatcher; each search fans out over its own worker pool.
    pub fn new() -> Self {
        let (tx, job_rx) = mpsc::channel::<SearchJob>();
        let (done_tx, rx) = mpsc::channel::<SearchDone>();
        thread::spawn(move || {
            while let Ok(job) = job_rx.recv() {
                if job.cancel.load(Ordering::Relaxed) {
                    continue;
                }
                let hits = if job.request.contents {
                    fuzzy::search_with_content_cancellable(
                        &job.request.root,
                        &job.request.query,
                        200,
                        job.request.include_hidden,
                        8_000,
                        2_000,
                        &job.cancel,
                    )
                } else {
                    fuzzy::search_cancellable(
                        &job.request.root,
                        &job.request.query,
                        200,
                        job.request.include_hidden,
                        8_000,
                        &job.cancel,
                    )
                };
                if job.cancel.load(Ordering::Relaxed) {
                    continue;
                }
                if done_tx.send(SearchDone { id: job.id, hits }).is_err() {
                    return;
                }
                job.ctx.request_repaint();
            }
        });
        SearchJobs {
            tx,
            rx,
            latest: None,
            next_id: 1,
            cancel: None,
        }
    }

    /// Queues a search and returns its id. Earlier searches are cancelled and their
    /// results are dropped.
    pub fn request(&mut self, ctx: &Context, request: SearchRequest) -> u64 {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.latest = Some(id);
        let _ = self.tx.send(SearchJob {
            id,
            request,
            ctx: ctx.clone(),
            cancel,
        });
        id
    }

    /// Takes the finished hits if they belong to the newest request.
    pub fn drain(&mut self) -> Option<Vec<Hit>> {
        let mut latest_hits = None;
        while let Ok(done) = self.rx.try_recv() {
            if self.latest == Some(done.id) {
                latest_hits = Some(done.hits);
                self.latest = None;
                self.cancel = None;
            }
        }
        latest_hits
    }
}

impl Default for SearchJobs {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(jobs: &mut ListingJobs, path: &Path) -> Listing {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            for (done_path, listing) in jobs.drain() {
                if done_path == path {
                    return listing;
                }
            }
            assert!(Instant::now() < deadline, "listing job did not finish");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_worker_lists_sorts_and_caches_a_folder() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("file10.txt"), b"x").expect("write");
        std::fs::write(dir.path().join("file2.txt"), b"x").expect("write");
        let ctx = Context::default();
        let mut jobs = ListingJobs::new(1, 4);
        jobs.request(&ctx, dir.path(), SortSpec::default(), false);
        assert!(jobs.is_pending(dir.path()));
        let listing = wait_for(&mut jobs, dir.path());
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[0].name, "file2.txt");
        assert_eq!(listing.entries[1].name, "file10.txt");
        assert!(!jobs.is_pending(dir.path()));
        let cached = jobs
            .cached(dir.path(), SortSpec::default(), false)
            .expect("cached");
        assert_eq!(cached.entries.len(), 2);
    }

    #[test]
    fn newest_request_for_a_folder_wins() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("shown.txt"), b"x").expect("write");
        std::fs::write(dir.path().join(".hidden"), b"x").expect("write");
        let ctx = Context::default();
        let mut jobs = ListingJobs::new(1, 4);
        jobs.request(&ctx, dir.path(), SortSpec::default(), true);
        jobs.request(&ctx, dir.path(), SortSpec::default(), false);
        let listing = wait_for(&mut jobs, dir.path());
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "shown.txt");
    }

    #[test]
    fn a_new_sort_reuses_the_raw_listing_without_a_disk_read() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("small.txt"), b"x").expect("write");
        std::fs::write(dir.path().join("large.txt"), b"xxxxxxxxxx").expect("write");
        let ctx = Context::default();
        let mut jobs = ListingJobs::new(1, 4);
        jobs.request(&ctx, dir.path(), SortSpec::default(), false);
        let first = wait_for(&mut jobs, dir.path());
        assert_eq!(first.entries.len(), 2);
        std::fs::remove_file(dir.path().join("large.txt")).expect("remove");
        let by_size = SortSpec {
            key: fm_core::SortKey::Size,
            ..SortSpec::default()
        };
        jobs.request(&ctx, dir.path(), by_size, false);
        let second = wait_for(&mut jobs, dir.path());
        assert_eq!(second.entries.len(), 2, "raw cache was reused");
        assert_eq!(second.entries[0].name, "small.txt");
        assert_eq!(second.entries[1].name, "large.txt");
    }

    #[test]
    fn clearing_discards_old_results() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("a.txt"), b"x").expect("write");
        let ctx = Context::default();
        let mut jobs = ListingJobs::new(1, 4);
        jobs.request(&ctx, dir.path(), SortSpec::default(), false);
        jobs.clear();
        std::thread::sleep(Duration::from_millis(80));
        assert!(jobs.drain().is_empty());
        assert!(
            jobs.cached(dir.path(), SortSpec::default(), false)
                .is_none()
        );
    }
}
