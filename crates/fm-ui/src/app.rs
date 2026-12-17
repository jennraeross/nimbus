//! The window: tabs, panes, Miller columns, preview, dialogs and the actions behind keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craft_settings::{Location, Settings, SettingsStore};
use egui::{Align, Color32, FontId, Key, Layout, Pos2, Sense, Stroke, StrokeKind, Vec2};
use fm_core::entry::{age_text, human_size};
use fm_core::fuzzy;
use fm_core::ops::{self, Conflict, UndoStack, UndoStep};
use fm_core::pane::Intent;
use fm_core::pane::{Column, Pane, ViewMode};
use fm_core::sort::{SortKey, SortSpec};
use notify::Watcher;

use crate::cache::{self, CacheStats, ThumbStore};
use crate::commands::{Action, COMMANDS, Dispatcher, Pending, ShortcutSet};
use crate::drag_out::DragOut;
use crate::icons;
use crate::jobs::{ListingJobs, SearchJobs, SearchRequest};
use crate::markdown::{Block as MdBlock, Inline as MdInline};
use crate::native::{NativeCache, NativeKind, NativeOutcome, NativeState};
use crate::ops_jobs::{FileOpJobs, OpEvent, OpProgress, RetryTask, TransferTask};
use crate::palette::{self, Palette};
use crate::player::AudioPlayer;
use crate::preview::{self, FolderCache, TextCache, ThumbCache};
use crate::settings::{FilesPrefs, Prefs};
use crate::themes::{ModePref, ThemeLibrary, is_bundled_theme};
use crate::update::{self, UpdateCheck};

/// One tab: one or two panes and which one is active.
struct Tab {
    panes: Vec<Pane>,
    active: usize,
}

impl Tab {
    fn new(pane: Pane) -> Self {
        Tab {
            panes: vec![pane],
            active: 0,
        }
    }
}

/// The app clipboard: paths plus whether they were cut.
#[derive(Clone)]
struct Clipboard {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// The files carried by an internal drag.
#[derive(Clone)]
struct DragFiles {
    paths: Vec<PathBuf>,
}

/// A drop of internal files on a folder.
struct DropAction {
    sources: Vec<PathBuf>,
    dest: PathBuf,
    copy: bool,
}

/// A paste waiting on the user's answer about existing names.
struct PastePlan {
    paths: Vec<PathBuf>,
    cut: bool,
    dest: PathBuf,
    conflicts: Vec<PathBuf>,
    decisions: BTreeMap<PathBuf, Conflict>,
    apply_all: bool,
}

/// The find-files dialog state.
struct SearchState {
    query: String,
    hits: Vec<fuzzy::Hit>,
    selected: usize,
    contents: bool,
    running: bool,
    id: u64,
}

/// A running worker operation shown in the status bar.
struct ActiveOp {
    progress: OpProgress,
    cancel: Arc<AtomicBool>,
}

/// The Trash window state.
struct TrashState {
    items: Vec<ops::TrashEntry>,
    selected: Option<usize>,
    error: Option<String>,
    confirm_empty: bool,
}

/// Result sent by the network connect worker.
type ConnectOutcome = Result<(String, Option<PathBuf>), String>;

/// The archive dialog state.
struct ArchiveState {
    path: PathBuf,
    entries: Vec<fm_fs::archive::ArchiveEntry>,
    dest: String,
    error: Option<String>,
}

/// The compress dialog state.
struct CompressState {
    sources: Vec<PathBuf>,
    folder: PathBuf,
    name: String,
    error: Option<String>,
}

/// The batch rename dialog state.
#[derive(Clone)]
struct BatchRenameState {
    paths: Vec<PathBuf>,
    find: String,
    replace: String,
    prefix: String,
    suffix: String,
    error: Option<String>,
}

/// Read-only properties of one path.
#[derive(Clone)]
struct FileProperties {
    kind: String,
    size: Option<u64>,
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    accessed: Option<std::time::SystemTime>,
    link_target: Option<PathBuf>,
    permission_text: String,
    mode: Option<u32>,
}

/// The properties and permissions dialog state.
struct PropertiesState {
    path: PathBuf,
    info: FileProperties,
    read_only: bool,
    mode_text: String,
    error: Option<String>,
    message: Option<String>,
    folder_size_rx: Option<std::sync::mpsc::Receiver<(u64, bool)>>,
    folder_size_partial: bool,
}

/// A drawn window button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum TitlebarButton {
    Minimize,
    Maximize,
    Close,
}

/// The look of drawn window buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum ButtonStyle {
    Windows,
    Gnome,
}

/// Which side of the titlebar holds a group of window buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonSide {
    Left,
    Right,
}

/// The window buttons to draw on the titlebar.
#[derive(Clone)]
struct TitlebarButtons {
    left: Vec<TitlebarButton>,
    right: Vec<TitlebarButton>,
    style: ButtonStyle,
}

impl Default for TitlebarButtons {
    fn default() -> Self {
        TitlebarButtons {
            left: Vec::new(),
            right: Vec::new(),
            style: ButtonStyle::Windows,
        }
    }
}

/// One page of the Settings window.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SettingsPage {
    #[default]
    General,
    Themes,
    Files,
    Keys,
    Advanced,
    Updates,
}

impl SettingsPage {
    fn label(self) -> &'static str {
        match self {
            SettingsPage::General => "General",
            SettingsPage::Themes => "Themes",
            SettingsPage::Files => "Files",
            SettingsPage::Keys => "Keys",
            SettingsPage::Advanced => "Advanced",
            SettingsPage::Updates => "Updates",
        }
    }

    fn description(self) -> &'static str {
        match self {
            SettingsPage::General => "Titlebar, density and text size.",
            SettingsPage::Themes => "Pick a theme, its mode, or manage theme files.",
            SettingsPage::Files => "Listing behavior and column sizing.",
            SettingsPage::Keys => "Shortcut set and Vim sequences.",
            SettingsPage::Advanced => "Cache, settings storage and diagnostics.",
            SettingsPage::Updates => "Check for a newer version of Nimbus.",
        }
    }
}

/// The one axis a scroll gesture is allowed to move.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollAxis {
    Horizontal,
    Vertical,
}

/// Which part of the window has the keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum Focus {
    Sidebar,
    Files,
    Preview,
}

/// What a drawn pane asks the app to do after the frame.
#[derive(Default)]
struct PaneOutput {
    open: Option<PathBuf>,
    locate: Option<PathBuf>,
    rename: Option<PathBuf>,
    context_action: Option<Action>,
    focus_pane: Option<usize>,
    status: Option<String>,
    sort: Option<SortSpec>,
    view: Option<ViewMode>,
    pin: Option<PathBuf>,
    path_action: Option<(Action, PathBuf)>,
    drops: Vec<DropAction>,
    recenter: bool,
}

const TOPBAR_H: f32 = 48.0;
const TOOLBAR_H: f32 = 52.0;
const STATUSBAR_H: f32 = 32.0;
const PREVIEW_W: f32 = 360.0;

/// The file manager.
pub struct Nimbus {
    ctx: egui::Context,
    prefs: Prefs,
    store: Option<SettingsStore<Prefs>>,
    store_problem: Option<String>,
    library: ThemeLibrary,
    tabs: Vec<Tab>,
    active_tab: usize,
    dispatcher: Dispatcher,
    pending: Pending,
    undo: UndoStack,
    clipboard: Option<Clipboard>,
    status: String,
    focus: Focus,
    renaming: Option<PathBuf>,
    rename_text: String,
    creating: Option<bool>,
    new_name: String,
    search: Option<SearchState>,
    palette_open: bool,
    palette_query: String,
    palette_selected: usize,
    settings_open: bool,
    import_open: bool,
    shortcuts_open: bool,
    location_open: bool,
    location_text: String,
    context: Option<PathBuf>,
    thumbs: ThumbCache,
    texts: TextCache,
    folders: FolderCache,
    native: NativeCache,
    player: AudioPlayer,
    os_drag: DragOut,
    update_status: Option<String>,
    update_rx: Option<std::sync::mpsc::Receiver<Result<UpdateCheck, String>>>,
    update_busy: bool,
    cache_stats: Arc<std::sync::Mutex<CacheStats>>,
    thumb_store: Option<ThumbStore>,
    jobs: ListingJobs,
    op_jobs: FileOpJobs,
    active_ops: BTreeMap<u64, ActiveOp>,
    failed_op: Option<RetryTask>,
    search_jobs: SearchJobs,
    trash: Option<TrashState>,
    pending_delete: Option<Vec<PathBuf>>,
    archive: Option<ArchiveState>,
    archive_rx: Option<std::sync::mpsc::Receiver<Result<(PathBuf, usize), String>>>,
    compress: Option<CompressState>,
    compress_rx: Option<std::sync::mpsc::Receiver<Result<(PathBuf, usize), String>>>,
    volumes: Vec<fm_fs::Volume>,
    network_locations: Vec<fm_fs::NetworkLocation>,
    connect_open: bool,
    connect_text: String,
    connect_busy: bool,
    connect_rx: Option<std::sync::mpsc::Receiver<ConnectOutcome>>,
    batch_rename: Option<BatchRenameState>,
    properties: Option<PropertiesState>,
    dragging_tab: Option<usize>,
    last_path: PathBuf,
    window_focused: bool,
    _watcher: Option<notify::RecommendedWatcher>,
    watch_flag: Arc<AtomicBool>,
    folder_watch: Option<notify::RecommendedWatcher>,
    folder_flag: Arc<AtomicBool>,
    watched_folder: PathBuf,
    look_key: String,
    prefs_dirty: bool,
    theme_import: String,
    filter_open: bool,
    filter_text: String,
    pending_paste: Option<PastePlan>,
    folder_changed_at: Option<std::time::Instant>,
    folder_watch_problem: Arc<AtomicBool>,
    location_error: Option<String>,
    quick_look: bool,
    quick_look_key: Option<PathBuf>,
    quick_look_zoom: f32,
    quick_look_pan: Vec2,
    scroll_axis: Option<ScrollAxis>,
    drawn_titlebar: bool,
    titlebar_buttons: TitlebarButtons,
    settings_page: SettingsPage,
    settings_theme_query: String,
}

fn view_from(text: &str) -> ViewMode {
    match text {
        "grid" => ViewMode::Grid,
        "list" => ViewMode::Columns,
        _ => ViewMode::Miller,
    }
}

fn view_to(view: ViewMode) -> &'static str {
    match view {
        ViewMode::Miller => "miller",
        ViewMode::Grid => "grid",
        ViewMode::Columns => "list",
    }
}

fn sort_from(text: &str) -> SortKey {
    match text {
        "size" => SortKey::Size,
        "modified" => SortKey::Modified,
        "kind" => SortKey::Kind,
        "extension" => SortKey::Extension,
        "folder_size" => SortKey::FolderSize,
        _ => SortKey::Name,
    }
}

fn sort_to(key: SortKey) -> &'static str {
    match key {
        SortKey::Name => "name",
        SortKey::Size => "size",
        SortKey::Modified => "modified",
        SortKey::Kind => "kind",
        SortKey::Extension => "extension",
        SortKey::FolderSize => "folder_size",
    }
}

impl Nimbus {
    /// Builds the app: settings, theme library, the first tab and the theme watcher.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (store, report) = SettingsStore::<Prefs>::open(Location::Auto);
        let mut prefs = store.get().clone();
        let store_problem = report
            .has_problems()
            .then(|| "settings had a problem; defaults were used".to_string());
        if prefs.appearance.theme.is_empty() {
            prefs.appearance.theme = "craft.adwaita".to_string();
        }
        if prefs.keys.active_set.is_empty() {
            prefs.keys.active_set = "Default".to_string();
        }
        let mut library = ThemeLibrary::open(
            ThemeLibrary::default_dir(),
            &prefs.appearance.theme,
            prefs.appearance.mode,
            prefs.appearance.size(),
            prefs.appearance.craft_text_size(),
        );
        if library.active().is_none() {
            library.cycle(1);
        }
        prefs.appearance.theme = library.current.clone();
        let mut tabs: Vec<Tab> = Vec::new();
        if prefs.general.restore_session {
            for path in &prefs.general.session_tabs {
                let path = PathBuf::from(path);
                if path.is_dir() {
                    tabs.push(Tab::new(pane_at(path, &prefs)));
                }
            }
        }
        if tabs.is_empty() {
            tabs.push(Tab::new(pane_at(start_folder(), &prefs)));
        }

        let flag = Arc::new(AtomicBool::new(false));
        let watcher = watch_themes(&library.dir, flag.clone());
        let set =
            ShortcutSet::by_name(&prefs.keys.active_set).with_overrides(&prefs.keys.overrides);
        let dispatcher = Dispatcher::new(set);
        let thumb_store = cache::default_dir().map(ThumbStore::new);
        let cache_stats = Arc::new(std::sync::Mutex::new(CacheStats::default()));
        if let Some(store) = thumb_store.clone() {
            let stats = cache_stats.clone();
            let ctx = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                let _ = store.enforce_cap(cache::DEFAULT_CAP_BYTES);
                if let Ok(mut guard) = stats.lock() {
                    *guard = store.usage();
                }
                ctx.request_repaint();
            });
        }
        let thumbs = match thumb_store.clone() {
            Some(store) => ThumbCache::with_store(220, store),
            None => ThumbCache::new(220),
        };

        let drawn_titlebar = prefs.appearance.drawn_titlebar();
        let titlebar_buttons = platform_titlebar_buttons();
        let mut app = Nimbus {
            ctx: cc.egui_ctx.clone(),
            prefs,
            store: Some(store),
            store_problem,
            library,
            tabs,
            active_tab: 0,
            dispatcher,
            pending: Pending::default(),
            undo: UndoStack::new(100),
            clipboard: None,
            status: String::new(),
            focus: Focus::Files,
            renaming: None,
            rename_text: String::new(),
            creating: None,
            new_name: String::new(),
            search: None,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            settings_open: false,
            import_open: false,
            shortcuts_open: false,
            location_open: false,
            location_text: String::new(),
            context: None,
            thumbs,
            texts: TextCache::new(8),
            folders: FolderCache::new(12),
            native: NativeCache::new(16),
            player: AudioPlayer::new(),
            os_drag: DragOut::new(cc.winit_window().cloned()),
            update_status: None,
            update_rx: None,
            update_busy: false,
            cache_stats,
            thumb_store,
            jobs: ListingJobs::new(2, 32),
            op_jobs: FileOpJobs::new(),
            active_ops: BTreeMap::new(),
            failed_op: None,
            search_jobs: SearchJobs::new(),
            trash: None,
            pending_delete: None,
            archive: None,
            archive_rx: None,
            compress: None,
            compress_rx: None,
            volumes: fm_fs::volumes(),
            network_locations: fm_fs::network_locations(),
            connect_open: false,
            connect_text: String::new(),
            connect_busy: false,
            connect_rx: None,
            batch_rename: None,
            properties: None,
            dragging_tab: None,
            last_path: PathBuf::new(),
            window_focused: true,
            _watcher: watcher,
            watch_flag: flag,
            folder_watch: None,
            folder_flag: Arc::new(AtomicBool::new(false)),
            watched_folder: PathBuf::new(),
            look_key: String::new(),
            prefs_dirty: false,
            theme_import: String::new(),
            filter_open: false,
            filter_text: String::new(),
            pending_paste: None,
            folder_changed_at: None,
            folder_watch_problem: Arc::new(AtomicBool::new(false)),
            location_error: None,
            quick_look: false,
            quick_look_key: None,
            quick_look_zoom: 1.0,
            quick_look_pan: Vec2::ZERO,
            scroll_axis: None,
            drawn_titlebar,
            titlebar_buttons,
            settings_page: SettingsPage::default(),
            settings_theme_query: String::new(),
        };
        app.apply_look(&cc.egui_ctx);
        app
    }

    /// Watches the focused folder, so files made by another app appear without a manual refresh.
    fn ensure_folder_watch(&mut self) {
        let path = self.pane_ref().path();
        if path == self.watched_folder {
            return;
        }
        self.watched_folder = path.clone();
        self.folder_watch_problem.store(false, Ordering::SeqCst);
        self.folder_changed_at = None;
        self.folder_watch = watch_folder(
            &path,
            self.folder_flag.clone(),
            self.folder_watch_problem.clone(),
        );
        if self.folder_watch.is_none() && path.exists() {
            self.folder_watch_problem.store(true, Ordering::SeqCst);
        }
    }

    /// Drops cached thumbnails, text previews and folder listings after a change on disk.
    fn clear_caches(&mut self) {
        self.thumbs.clear();
        self.texts.clear();
        self.folders.clear();
        self.native.clear();
        self.jobs.clear();
    }

    /// Reads folders again on workers after a file change in the active pane.
    fn reload_after_change(&mut self) {
        self.clear_caches();
        self.pane().reload_pending();
    }

    /// Shows or hides dotfiles and lets workers re-read every column with the new rule.
    fn set_show_hidden(&mut self, show: bool) {
        self.pane().show_hidden = show;
        self.pane().reload_pending();
        self.jobs.invalidate_pending();
        self.prefs.files.show_hidden = show;
        self.mark_dirty();
    }

    /// Applies finished worker listings, then starts jobs and cache hits for loading columns.
    fn pump_listings(&mut self, ctx: &egui::Context) {
        for (path, listing) in self.jobs.drain() {
            let mut remaining = self
                .tabs
                .iter()
                .flat_map(|tab| tab.panes.iter())
                .flat_map(|pane| pane.columns.iter())
                .filter(|column| column.loading && column.path == path)
                .count();
            if remaining == 0 {
                continue;
            }
            let mut owned = Some(listing);
            for tab in &mut self.tabs {
                for pane in &mut tab.panes {
                    let mut index = 0;
                    while index < pane.columns.len() {
                        if pane.columns[index].loading && pane.columns[index].path == path {
                            let value = if remaining == 1 {
                                owned.take()
                            } else {
                                owned.clone()
                            };
                            let Some(value) = value else {
                                break;
                            };
                            remaining = remaining.saturating_sub(1);
                            pane.apply_listing_at(index, &path, value);
                            if let Some(error) = pane.columns[index].error.clone() {
                                log::warn!("folder read error: {error}");
                            }
                        }
                        index += 1;
                    }
                }
            }
        }
        let jobs = &mut self.jobs;
        let mut changed = false;
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                let spec = pane.spec;
                let show_hidden = pane.show_hidden;
                let mut index = 0;
                while index < pane.columns.len() {
                    if pane.columns[index].loading {
                        let path = pane.columns[index].path.clone();
                        if let Some(listing) = jobs.cached(&path, spec, show_hidden) {
                            pane.apply_listing_at(index, &path, listing);
                            changed = true;
                        } else {
                            jobs.request(ctx, &path, spec, show_hidden);
                        }
                    }
                    index += 1;
                }
            }
        }
        if changed {
            ctx.request_repaint();
        }
    }

    /// Starts a copy or move on a worker and shows its progress in the status bar.
    fn start_transfer_task(&mut self, task: TransferTask) {
        let verb = if task.cut { "Move" } else { "Copy" };
        let total = task.sources.len() as u64;
        let (id, cancel) = self.op_jobs.start_transfer(&self.ctx, task);
        self.active_ops.insert(
            id,
            ActiveOp {
                progress: OpProgress {
                    id,
                    verb,
                    done: 0,
                    total,
                    current: "Starting…".into(),
                    bytes_done: 0,
                    bytes_total: 0,
                },
                cancel,
            },
        );
        self.note(format!("{verb} started"));
    }

    /// Moves or copies files dropped inside the app onto a folder.
    fn start_internal_drop(&mut self, sources: Vec<PathBuf>, dest: PathBuf, copy: bool) {
        let sources: Vec<PathBuf> = sources
            .into_iter()
            .filter(|source| {
                if source.parent() == Some(dest.as_path()) || dest == *source {
                    return false;
                }
                if !copy && dest.starts_with(source) && source.is_dir() {
                    return false;
                }
                true
            })
            .collect();
        if sources.is_empty() {
            return;
        }
        self.start_transfer_task(TransferTask {
            sources,
            dest,
            cut: !copy,
            policy: Conflict::KeepBoth,
            decisions: BTreeMap::new(),
        });
    }

    /// Starts a Trash or permanent delete on a worker.
    fn start_delete_task(&mut self, paths: Vec<PathBuf>, trash: bool) {
        let verb = if trash { "Trash" } else { "Delete" };
        let total = paths.len() as u64;
        let (id, cancel) = self.op_jobs.start_delete(&self.ctx, paths, trash);
        self.active_ops.insert(
            id,
            ActiveOp {
                progress: OpProgress {
                    id,
                    verb,
                    done: 0,
                    total,
                    current: "Starting…".into(),
                    bytes_done: 0,
                    bytes_total: 0,
                },
                cancel,
            },
        );
        self.note(format!("{verb} started"));
    }

    /// Applies finished operation events, undo steps and status text.
    fn pump_ops(&mut self) {
        let events = self.op_jobs.drain();
        for event in events {
            match event {
                OpEvent::Progress(progress) => {
                    if let Some(active) = self.active_ops.get_mut(&progress.id) {
                        active.progress = progress;
                    }
                }
                OpEvent::Finished(result) => {
                    self.active_ops.remove(&result.id);
                    self.undo.push(result.steps);
                    if result.clear_clipboard {
                        self.clipboard = None;
                    }
                    for message in &result.messages {
                        log::warn!("file operation failed: {message}");
                    }
                    self.reload_after_change();
                    if result.cancelled {
                        self.note(format!(
                            "{} cancelled after {} item(s)",
                            result.verb, result.completed
                        ));
                    } else if !result.failed.is_empty() {
                        self.note(format!(
                            "{}: {} failed, {} done",
                            result.verb,
                            result.failed.len(),
                            result.completed
                        ));
                        self.failed_op = result.retry;
                    } else {
                        self.failed_op = None;
                        let skipped = if result.skipped > 0 {
                            format!(", {} skipped", result.skipped)
                        } else {
                            String::new()
                        };
                        self.note(format!(
                            "{} {} item(s){}",
                            result.verb, result.completed, skipped
                        ));
                    }
                    self.ctx.request_repaint();
                }
            }
        }
    }

    /// Retries the failed items of the last operation.
    fn retry_failed_op(&mut self) {
        let Some(task) = self.failed_op.take() else {
            return;
        };
        match task {
            RetryTask::Transfer(task) => self.start_transfer_task(task),
            RetryTask::Delete(task) => self.start_delete_task(task.paths, task.trash),
        }
    }

    fn record_recent(&mut self, path: &Path) {
        let text = path.display().to_string();
        self.prefs.files.recent.retain(|entry| entry != &text);
        self.prefs.files.recent.push(text);
        if self.prefs.files.recent.len() > 20 {
            let drop = self.prefs.files.recent.len() - 20;
            self.prefs.files.recent.drain(0..drop);
        }
        self.mark_dirty();
    }

    /// Reads the current volumes and network mounts.
    fn refresh_places(&mut self) {
        self.volumes = fm_fs::volumes();
        self.network_locations = fm_fs::network_locations();
    }

    /// Opens the archive dialog for a zip file.
    fn open_archive(&mut self, path: PathBuf) {
        match fm_fs::archive::list_zip(&path) {
            Ok(entries) => {
                let dest = path.with_extension("").display().to_string();
                self.archive = Some(ArchiveState {
                    path,
                    entries,
                    dest,
                    error: None,
                });
            }
            Err(err) => self.note(format!("Could not open archive: {err}")),
        }
    }

    /// Opens the compress dialog for the selected items.
    fn start_compress(&mut self) {
        let sources = self.selected_paths();
        if sources.is_empty() {
            self.note("Select items to compress");
            return;
        }
        let folder = self.pane_ref().path();
        let default = if sources.len() == 1 {
            sources[0]
                .file_stem()
                .map(|stem| format!("{}.zip", stem.to_string_lossy()))
                .unwrap_or_else(|| "Archive.zip".to_string())
        } else {
            folder
                .file_name()
                .map(|name| format!("{}.zip", name.to_string_lossy()))
                .unwrap_or_else(|| "Archive.zip".to_string())
        };
        let name = ops::unique_path(&folder, &default)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(default);
        self.compress = Some(CompressState {
            sources,
            folder,
            name,
            error: None,
        });
    }

    /// Compresses items into a zip archive on a worker thread.
    fn start_compress_task(&mut self, sources: Vec<PathBuf>, dest: PathBuf) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.compress_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = fm_fs::archive::compress_paths(&sources, &dest).map(|count| (dest, count));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.note("Compressing…");
    }

    /// Extracts a zip archive on a worker thread.
    fn start_extract(&mut self, path: PathBuf, dest: PathBuf) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.archive_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result = fm_fs::archive::extract_zip(&path, &dest).map(|count| (dest, count));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.note("Extracting…");
    }

    /// Connects to a network URI on a worker thread.
    fn start_connect_target(&mut self, target: String) {
        if self.connect_busy {
            return;
        }
        let target = target.trim().to_string();
        if target.is_empty() {
            return;
        }
        self.connect_busy = true;
        let (tx, rx) = std::sync::mpsc::channel();
        self.connect_rx = Some(rx);
        let ctx = self.ctx.clone();
        let sent = target.clone();
        std::thread::spawn(move || {
            let result = fm_fs::mount_network(&sent)
                .map(|path| (sent.clone(), path))
                .map_err(|err| err.to_string());
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.note(format!("Connecting to {target}…"));
    }

    /// Applies finished archive extraction and network mount results.
    fn pump_archive_connect(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let archive_result = match self.archive_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("Extract worker stopped".to_string()))
            }
            _ => None,
        };
        if let Some(result) = archive_result {
            self.archive_rx = None;
            match result {
                Ok((dest, count)) => {
                    self.archive = None;
                    self.note(format!("Extracted {count} file(s) to {}", dest.display()));
                    self.reload_after_change();
                    if let Some(parent) = dest.parent() {
                        self.pane().locate_pending(parent);
                    }
                }
                Err(err) => {
                    if let Some(archive) = &mut self.archive {
                        archive.error = Some(err.clone());
                    }
                    self.note(format!("Extract failed: {err}"));
                }
            }
        }
        let compress_result = match self.compress_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("Compress worker stopped".to_string()))
            }
            _ => None,
        };
        if let Some(result) = compress_result {
            self.compress_rx = None;
            match result {
                Ok((dest, count)) => {
                    self.compress = None;
                    self.note(format!(
                        "Created {} with {count} file(s)",
                        dest.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| dest.display().to_string())
                    ));
                    self.reload_after_change();
                }
                Err(err) => {
                    if let Some(compress) = &mut self.compress {
                        compress.error = Some(err.clone());
                    }
                    self.note(format!("Compress failed: {err}"));
                }
            }
        }
        let connect_result = match self.connect_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("Connect worker stopped".to_string()))
            }
            _ => None,
        };
        if let Some(result) = connect_result {
            self.connect_rx = None;
            self.connect_busy = false;
            match result {
                Ok((target, path)) => {
                    if !self.prefs.places.network.contains(&target) {
                        self.prefs.places.network.push(target.clone());
                        self.mark_dirty();
                    }
                    self.refresh_places();
                    self.connect_open = false;
                    if let Some(path) = path {
                        self.pane().locate_pending(&path);
                        self.sync_tab_title();
                        self.note(format!("Opened {}", path.display()));
                    } else {
                        self.note(format!("Connected to {target}"));
                    }
                }
                Err(err) => {
                    self.note(format!("Connect failed: {err}"));
                }
            }
        }
    }

    /// Shows the Trash window with a fresh list.
    fn open_trash(&mut self) {
        match ops::list_trash() {
            Ok(items) => {
                let selected = (!items.is_empty()).then_some(0);
                self.trash = Some(TrashState {
                    items,
                    selected,
                    error: None,
                    confirm_empty: false,
                });
            }
            Err(err) => {
                self.trash = Some(TrashState {
                    items: Vec::new(),
                    selected: None,
                    error: Some(err),
                    confirm_empty: false,
                });
            }
        }
    }

    /// Paints a small label following the pointer during an internal drag.
    fn draw_drag_ghost(&self, ctx: &egui::Context) {
        let Some(payload) = egui::DragAndDrop::payload::<DragFiles>(ctx) else {
            return;
        };
        let Some(pos) = ctx.pointer_interact_pos() else {
            return;
        };
        let palette = self.library.palette;
        let label = if payload.paths.len() == 1 {
            payload.paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "1 item".to_string())
        } else {
            format!("{} items", payload.paths.len())
        };
        egui::Area::new(egui::Id::NULL.with("drag-ghost"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pos + Vec2::new(14.0, 14.0))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(palette.raised)
                    .stroke(Stroke::new(1.0, palette.accent_border))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(label).small().color(palette.text));
                    });
            });
    }

    fn apply_look(&mut self, ctx: &egui::Context) {
        let key = format!(
            "{}|{}|{}|{}|{}",
            self.library.current,
            self.prefs.appearance.mode as u8,
            self.prefs.appearance.text_size,
            self.prefs.appearance.density_scale,
            self.prefs.appearance.compact
        );
        if key == self.look_key {
            return;
        }
        self.look_key = key;
        let scale = [0.88f32, 1.0, 1.12, 1.26][self.prefs.appearance.text_size.min(3)];
        let density = self.prefs.appearance.density_scale.clamp(0.8, 1.4)
            * if self.prefs.appearance.compact {
                0.86
            } else {
                1.0
            };
        palette::apply(ctx, &self.library.palette, scale, density);
    }

    fn pane(&mut self) -> &mut Pane {
        let tab = self.active_tab.min(self.tabs.len() - 1);
        let active = self.tabs[tab].active.min(self.tabs[tab].panes.len() - 1);
        &mut self.tabs[tab].panes[active]
    }

    fn pane_ref(&self) -> &Pane {
        let tab = self.active_tab.min(self.tabs.len() - 1);
        let active = self.tabs[tab].active.min(self.tabs[tab].panes.len() - 1);
        &self.tabs[tab].panes[active]
    }

    fn mark_dirty(&mut self) {
        self.prefs_dirty = true;
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        let pane = self.pane_ref();
        let mut paths: Vec<PathBuf> = pane
            .focused()
            .selected_entries()
            .iter()
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty()
            && let Some(entry) = pane.focused().cursor_entry()
        {
            paths.push(entry.path.clone());
        }
        paths
    }

    fn note(&mut self, text: impl Into<String>) {
        self.status = text.into();
    }

    /// Applies the preview's sort choice to the focused pane and saves it.
    fn apply_sort(&mut self, sort: SortSpec) {
        self.pane().set_sort(sort);
        self.jobs.invalidate_pending();
        self.prefs.files.sort = sort_to(sort.key).into();
        self.prefs.files.sort_descending = sort.descending;
        self.mark_dirty();
    }

    /// Runs a path-specific action from the preview pane or Quick Look.
    fn run_path_action(&mut self, action: Action, path: &Path) {
        match action {
            Action::OpenDefault => {
                if let Err(err) = open::that(path) {
                    self.note(format!("Could not open: {err}"));
                }
            }
            Action::Reveal => {
                if let Err(err) = fm_fs::reveal(path) {
                    self.note(format!("Could not reveal: {err}"));
                }
            }
            Action::OpenWith => {
                if let Err(err) = fm_fs::open_with(path) {
                    self.note(format!("Could not open with: {err}"));
                }
            }
            Action::CopyPath => {
                let text = path.display().to_string();
                match fm_fs::clipboard::write_text(&text) {
                    Ok(()) => self.note("Copied path"),
                    Err(err) => self.note(format!("Could not copy the path: {err}")),
                }
            }
            Action::EditExternal => {
                if let Err(err) = fm_fs::edit(path) {
                    self.note(format!("Could not edit: {err}"));
                }
            }
            Action::Print => {
                if let Err(err) = fm_fs::print(path) {
                    self.note(format!("Could not print: {err}"));
                }
            }
            Action::Pin => {
                let text = path.display().to_string();
                if !self.prefs.places.pins.contains(&text) {
                    self.prefs.places.pins.push(text);
                    self.mark_dirty();
                    self.note("Pinned");
                }
            }
            _ => {}
        }
    }

    // ---- actions -------------------------------------------------------------------------

    fn handle_action(&mut self, action: Action, count: u32) {
        let step = count.max(1) as isize;
        match action {
            Action::Up => self.pane().focused_mut().move_cursor(-step),
            Action::Down => self.pane().focused_mut().move_cursor(step),
            Action::PageUp => self.pane().focused_mut().move_cursor(-step * 10),
            Action::PageDown => self.pane().focused_mut().move_cursor(step * 10),
            Action::Top => self.pane().focused_mut().set_cursor_visible(0),
            Action::Bottom => {
                let last = self.pane_ref().focused().visible.len().saturating_sub(1);
                self.pane().focused_mut().set_cursor_visible(last);
            }
            Action::Enter => self.enter_cursor(),
            Action::Back => {
                self.pane().back();
                self.sync_tab_title();
            }
            Action::Home => {
                if let Some(home) = dirs::home_dir() {
                    self.pane().locate_pending(&home);
                    self.sync_tab_title();
                }
            }
            Action::HistoryBack => {
                self.pane().go_back_pending();
                self.sync_tab_title();
            }
            Action::HistoryForward => {
                self.pane().go_forward_pending();
                self.sync_tab_title();
            }
            Action::ToggleHidden => {
                let show = !self.pane_ref().show_hidden;
                self.set_show_hidden(show);
            }
            Action::QuickLook => {
                if self.quick_look {
                    self.quick_look = false;
                } else if self.pane_ref().focused().cursor_entry().is_some() {
                    self.quick_look = true;
                } else {
                    self.note("Nothing to preview");
                }
            }
            Action::TogglePreview => {
                let on = !self.pane_ref().preview;
                self.pane().preview = on;
                self.prefs.files.preview = on;
                self.mark_dirty();
            }
            Action::ViewMiller => self.set_view(ViewMode::Miller),
            Action::ViewGrid => self.set_view(ViewMode::Grid),
            Action::ViewList => self.set_view(ViewMode::Columns),
            Action::SortCycle => {
                let key = self.pane_ref().spec.key;
                let next = match key {
                    SortKey::Name => SortKey::Modified,
                    SortKey::Modified => SortKey::Size,
                    SortKey::Size => SortKey::Kind,
                    SortKey::Kind => SortKey::Extension,
                    SortKey::Extension => SortKey::FolderSize,
                    SortKey::FolderSize => SortKey::Name,
                };
                let spec = SortSpec {
                    key: next,
                    ..self.pane_ref().spec
                };
                self.pane().set_sort(spec);
                self.jobs.invalidate_pending();
                self.prefs.files.sort = sort_to(next).into();
                self.mark_dirty();
                self.note(format!("Sorted by {}", next.label()));
            }
            Action::NewTab => {
                let path = self.pane_ref().path();
                let mut pane = pane_at(path, &self.prefs);
                pane.spec = self.pane_ref().spec;
                self.tabs.push(Tab::new(pane));
                self.active_tab = self.tabs.len() - 1;
            }
            Action::CloseTab => {
                if self.tabs.len() > 1 {
                    self.tabs.remove(self.active_tab);
                    self.active_tab = self.active_tab.min(self.tabs.len() - 1);
                }
            }
            Action::NextTab => self.active_tab = (self.active_tab + 1) % self.tabs.len(),
            Action::PrevTab => {
                self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len()
            }
            Action::Copy => self.copy_selection(false),
            Action::Cut => self.copy_selection(true),
            Action::Paste => self.paste(),
            Action::Rename => self.start_rename(),
            Action::NewFolder => {
                self.creating = Some(true);
                self.new_name = "untitled folder".into();
            }
            Action::NewFile => {
                self.creating = Some(false);
                self.new_name = "untitled.txt".into();
            }
            Action::Delete => self.delete_selection(false),
            Action::DeletePermanent => self.delete_selection(true),
            Action::Undo => {
                let problems = self.undo.undo();
                self.reload_after_change();
                if problems.is_empty() {
                    self.note("Undone");
                } else {
                    self.note(format!("Undo failed: {}", problems.join("; ")));
                }
            }
            Action::Refresh => {
                self.reload_after_change();
                self.note("Refreshed");
            }
            Action::Search => {
                self.search = Some(SearchState {
                    query: String::new(),
                    hits: Vec::new(),
                    selected: 0,
                    contents: false,
                    running: false,
                    id: 0,
                });
            }
            Action::Palette => {
                self.palette_open = true;
                self.palette_query.clear();
                self.palette_selected = 0;
            }
            Action::Location => {
                self.location_open = true;
                self.location_error = None;
                self.location_text = self.pane_ref().path().display().to_string();
            }
            Action::Shortcuts => self.shortcuts_open = true,
            Action::Settings => self.settings_open = true,
            Action::ThemeNext => {
                self.library.cycle(1);
                self.sync_theme_prefs();
            }
            Action::ThemeFlip => {
                self.library.flip_mode();
                self.prefs.appearance.mode = self.library.mode;
                self.mark_dirty();
            }
            Action::SplitPane => {
                let tab = self.active_tab.min(self.tabs.len() - 1);
                if self.tabs[tab].panes.len() == 1 {
                    let path = self.pane_ref().path();
                    let second = pane_at(path, &self.prefs);
                    self.tabs[tab].panes.push(second);
                    self.tabs[tab].active = 1;
                } else {
                    self.tabs[tab].panes.truncate(1);
                    self.tabs[tab].active = 0;
                }
            }
            Action::Pin => {
                let path = self.pane_ref().path().display().to_string();
                if !self.prefs.places.pins.contains(&path) {
                    self.prefs.places.pins.push(path);
                    self.mark_dirty();
                    self.note("Pinned");
                }
            }
            Action::ToggleSidebar => {
                self.prefs.files.show_sidebar = !self.prefs.files.show_sidebar;
                self.mark_dirty();
            }
            Action::Filter => {
                self.filter_open = true;
                self.filter_text = self.pane_ref().filter.clone();
            }
            Action::SelectAll => self.pane().focused_mut().select_all(),
            Action::SelectOne => {
                if let Some(cursor) = self.pane_ref().focused().cursor {
                    self.pane().focused_mut().select_only(cursor);
                }
            }
            Action::OpenDefault => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if let Err(err) = open::that(&path) {
                        self.note(format!("Could not open: {err}"));
                    }
                }
            }
            Action::Reveal => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if let Err(err) = fm_fs::reveal(&path) {
                        self.note(format!("Could not reveal: {err}"));
                    }
                }
            }
            Action::OpenWith => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if let Err(err) = fm_fs::open_with(&path) {
                        self.note(format!("Could not open with: {err}"));
                    }
                }
            }
            Action::CopyPath => {
                let paths = self.selected_paths();
                if !paths.is_empty() {
                    let text = paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    match fm_fs::clipboard::write_text(&text) {
                        Ok(()) => self.note(format!("Copied {} path(s)", paths.len())),
                        Err(err) => self.note(format!("Could not copy the path: {err}")),
                    }
                }
            }
            Action::EditExternal => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if let Err(err) = fm_fs::edit(&path) {
                        self.note(format!("Could not edit: {err}"));
                    }
                }
            }
            Action::Print => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if let Err(err) = fm_fs::print(&path) {
                        self.note(format!("Could not print: {err}"));
                    }
                }
            }
            Action::ExtractArchive => {
                if let Some(entry) = self.pane_ref().focused().cursor_entry() {
                    let path = entry.path.clone();
                    if fm_fs::archive::is_archive(&path) {
                        self.open_archive(path);
                    } else {
                        self.note("Select a .zip archive to extract");
                    }
                }
            }
            Action::Compress => self.start_compress(),
            Action::ConnectNetwork => {
                self.connect_open = true;
                self.connect_text.clear();
            }
            Action::BatchRename => self.start_batch_rename(),
            Action::Properties => self.open_properties(),
            Action::NewWindow => self.open_new_window(),
        }
    }

    fn set_view(&mut self, view: ViewMode) {
        self.pane().view = view;
        self.pane().focused_mut().scroll_to_cursor = true;
        self.prefs.files.view = view_to(view).into();
        self.mark_dirty();
    }

    fn enter_cursor(&mut self) {
        match self.pane().enter_pending() {
            Intent::Open(path) => {
                if let Err(err) = open::that(&path) {
                    self.note(format!("Could not open {}: {err}", path.display()));
                }
            }
            Intent::Changed => self.sync_tab_title(),
            Intent::None => {}
        }
    }

    fn sync_tab_title(&mut self) {
        let path = self.pane_ref().path();
        if let Some(name) = path.file_name() {
            self.status = name.to_string_lossy().into_owned();
        }
    }

    fn sync_theme_prefs(&mut self) {
        self.prefs.appearance.theme = self.library.current.clone();
        self.prefs.appearance.mode = self.library.mode;
        self.mark_dirty();
    }

    fn copy_selection(&mut self, cut: bool) {
        let paths = self.selected_paths();
        let n = paths.len();
        if n == 0 {
            return;
        }
        self.clipboard = Some(Clipboard {
            paths: paths.clone(),
            cut,
        });
        let verb = if cut { "Cut" } else { "Copied" };
        match fm_fs::clipboard::write_files(&paths) {
            Ok(()) => self.note(format!("{verb} {n} item(s)")),
            Err(err) => {
                log::warn!("system clipboard write failed: {err}");
                self.note(format!("{verb} {n} item(s) in Nimbus only ({err})"));
            }
        }
    }

    /// The app's clipboard, unless the system clipboard now holds a different file list.
    fn current_clipboard(&self) -> Option<Clipboard> {
        let external: Vec<PathBuf> = fm_fs::clipboard::read_files()
            .unwrap_or_default()
            .into_iter()
            .filter(|path| path.exists())
            .collect();
        if let Some(clip) = &self.clipboard {
            if external.is_empty() || external == clip.paths {
                return Some(clip.clone());
            }
            return Some(Clipboard {
                paths: external,
                cut: false,
            });
        }
        (!external.is_empty()).then_some(Clipboard {
            paths: external,
            cut: false,
        })
    }

    fn paste(&mut self) {
        let Some(clip) = self.current_clipboard() else {
            self.note("Clipboard is empty");
            return;
        };
        let dest = self.pane_ref().path();
        let conflicts: Vec<PathBuf> = clip
            .paths
            .iter()
            .filter_map(|source| source.file_name().map(|name| dest.join(name)))
            .filter(|target| target.exists())
            .collect();
        if conflicts.is_empty() {
            self.perform_paste(clip, dest, Conflict::KeepBoth, BTreeMap::new());
        } else {
            self.pending_paste = Some(PastePlan {
                paths: clip.paths,
                cut: clip.cut,
                dest,
                conflicts,
                decisions: BTreeMap::new(),
                apply_all: true,
            });
        }
    }

    fn perform_paste(
        &mut self,
        clip: Clipboard,
        dest: PathBuf,
        policy: Conflict,
        decisions: BTreeMap<PathBuf, Conflict>,
    ) {
        let task = TransferTask {
            sources: clip.paths,
            dest,
            cut: clip.cut,
            policy,
            decisions,
        };
        self.start_transfer_task(task);
    }

    fn delete_selection(&mut self, permanent: bool) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            return;
        }
        if permanent || !self.prefs.general.use_trash {
            self.pending_delete = Some(paths);
        } else {
            self.start_delete_task(paths, true);
        }
    }

    fn confirm_delete(&mut self) {
        if let Some(paths) = self.pending_delete.take() {
            self.start_delete_task(paths, false);
        }
    }

    fn start_rename(&mut self) {
        let Some((name, path)) = self
            .pane_ref()
            .focused()
            .cursor_entry()
            .map(|e| (e.name.clone(), e.path.clone()))
        else {
            return;
        };
        self.rename_text = name;
        self.renaming = Some(path);
    }

    fn commit_rename(&mut self) {
        let Some(path) = self.renaming.take() else {
            return;
        };
        let new_name = self.rename_text.clone();
        match ops::rename_to(&path, &new_name) {
            Ok(target) => {
                self.undo.push(vec![UndoStep::Move {
                    from: target,
                    to: path,
                }]);
                self.reload_after_change();
                self.note("Renamed");
            }
            Err(err) => self.note(format!("Rename failed: {err}")),
        }
    }

    fn commit_create(&mut self) {
        let Some(is_folder) = self.creating.take() else {
            return;
        };
        let dir = self.pane_ref().path();
        let name = self.new_name.clone();
        let result = if is_folder {
            ops::create_folder(&dir, &name)
        } else {
            ops::create_file(&dir, &name)
        };
        match result {
            Ok(path) => {
                self.undo.push(vec![UndoStep::Remove(path.clone())]);
                self.reload_after_change();
                self.note(format!("Created {}", path.display()));
            }
            Err(err) => self.note(format!("Could not create: {err}")),
        }
    }

    fn run_search(&mut self) {
        let root = self.pane_ref().path();
        let hidden = self.pane_ref().show_hidden;
        let Some(search) = &mut self.search else {
            return;
        };
        search.running = true;
        let query = search.query.clone();
        let contents = search.contents;
        let id = self.search_jobs.request(
            &self.ctx,
            SearchRequest {
                root,
                query,
                include_hidden: hidden,
                contents,
            },
        );
        search.id = id;
    }

    /// Applies finished search hits from the worker when they are the newest request.
    fn pump_search(&mut self) {
        if let Some(hits) = self.search_jobs.drain()
            && let Some(search) = &mut self.search
        {
            search.hits = hits;
            search.selected = 0;
            search.running = false;
        }
    }

    fn open_hit(&mut self, path: &Path) {
        self.pane().locate_pending(path);
        self.search = None;
        self.sync_tab_title();
    }

    // ---- keyboard ------------------------------------------------------------------------

    fn on_keys(&mut self, ctx: &egui::Context) {
        // A text field (rename, find, filter...) owns the keyboard while it has focus.
        // Escape still closes the dialog or filter.
        if ctx.text_edit_focused() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.escape();
            }
            self.pending.clear();
            return;
        }
        // egui gives keyboard focus to any clicked button or row. Drop that focus, so
        // Space and Enter do not press the widget again and the file keys stay live.
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if key == Key::Escape && !repeat {
                if self.quick_look {
                    self.quick_look = false;
                } else {
                    self.escape();
                }
                continue;
            }
            if self.quick_look && !repeat && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                let delta = if key == Key::ArrowLeft { -1 } else { 1 };
                self.pane().focused_mut().move_cursor(delta);
                continue;
            }
            let pressed = chord_text(key, modifiers);
            let plain = !modifiers.command && !modifiers.ctrl && !modifiers.alt;
            if !repeat
                && self.prefs.keys.active_set == "Vim"
                && self.prefs.keys.vim_pending
                && plain
            {
                if let Some(result) = self.pending.feed(&plain_key(key, modifiers)) {
                    self.handle_action(result.action, result.count);
                    continue;
                }
                if !self.pending.is_empty() {
                    continue;
                }
            }
            if let Some(action) = self.dispatcher.lookup(&pressed) {
                self.handle_action(action, 1);
            }
        }
    }

    /// Closes the open dialog, filter or menu. Escape uses this.
    fn escape(&mut self) {
        if self.filter_open || !self.pane_ref().filter.is_empty() {
            self.filter_open = false;
            self.filter_text.clear();
            self.pane().set_filter(String::new());
        }
        self.pending.clear();
        self.search = None;
        self.palette_open = false;
        self.quick_look = false;
        self.context = None;
        self.location_open = false;
        self.renaming = None;
        self.creating = None;
        self.settings_open = false;
        self.import_open = false;
        self.shortcuts_open = false;
        self.pending_delete = None;
        self.trash = None;
        self.focus = Focus::Files;
    }

    // ---- drawing -------------------------------------------------------------------------

    fn draw_top(&mut self, root: &mut egui::Ui, frame: &eframe::Frame) {
        #[cfg(not(target_os = "macos"))]
        let _ = frame;
        let palette = self.library.palette;
        let full_w = root.available_width();
        let compact = full_w < 720.0;
        let mut dragging_tab = self.dragging_tab;
        let drawn = self.drawn_titlebar;
        let controls = if drawn && !cfg!(target_os = "macos") {
            self.titlebar_buttons.clone()
        } else {
            TitlebarButtons::default()
        };
        let leading = if drawn && cfg!(target_os = "macos") {
            78.0
        } else if drawn && !controls.left.is_empty() {
            titlebar_controls_width(&controls.left, controls.style)
        } else {
            10.0
        };
        #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
        let panel = egui::Panel::top("top")
            .exact_size(TOPBAR_H)
            .frame(egui::Frame::NONE.fill(palette.sidebar))
            .show(root, |ui| {
                let rect = ui.max_rect();
                ui.painter().rect_filled(rect, 0, palette.sidebar);
                ui.painter().hline(
                    rect.x_range(),
                    rect.max.y - 0.5,
                    Stroke::new(1.0, palette.border),
                );
                ui.horizontal_centered(|ui| {
                    ui.add_space(leading);
                    let (menu_rect, menu_resp) =
                        ui.allocate_exact_size(Vec2::new(28.0, 32.0), Sense::click());
                    if menu_resp.hovered() {
                        ui.painter().rect_filled(menu_rect, 8, palette.fill_quiet);
                    }
                    icons::menu(
                        ui.painter(),
                        egui::Rect::from_center_size(menu_rect.center(), Vec2::splat(15.0)),
                        palette.muted,
                        1.6,
                    );
                    egui::Popup::menu(&menu_resp).show(|ui| self.draw_menu_popup(ui));
                    ui.add_space(4.0);
                    let tabs: Vec<(String, bool)> = self
                        .tabs
                        .iter()
                        .enumerate()
                        .map(|(index, tab)| {
                            let pane = &tab.panes[tab.active.min(tab.panes.len() - 1)];
                            let title = pane
                                .path()
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "/".into());
                            (title, index == self.active_tab)
                        })
                        .collect();
                    let count = tabs.len();
                    let mut activate: Option<usize> = None;
                    let mut close_tab: Option<usize> = None;
                    let mut close_others: Option<usize> = None;
                    let mut new_tab_here = false;
                    let mut tab_rects: Vec<egui::Rect> = Vec::new();
                    let mut drag_stopped = false;
                    for (index, (title, active)) in tabs.iter().enumerate() {
                        let size = if *active {
                            13.0
                        } else if compact {
                            12.0
                        } else {
                            12.5
                        };
                        let galley = ui.painter().layout_no_wrap(
                            title.clone(),
                            FontId::proportional(size),
                            palette.text,
                        );
                        let text_w = galley.size().x;
                        let close_w = if count > 1 { 20.0 } else { 0.0 };
                        let tab_w = 34.0 + text_w + 8.0 + close_w + 10.0;
                        let (tab_rect, response) =
                            ui.allocate_exact_size(Vec2::new(tab_w, 36.0), Sense::click_and_drag());
                        tab_rects.push(tab_rect);
                        let close_rect = egui::Rect::from_center_size(
                            Pos2::new(tab_rect.right() - 19.0, tab_rect.center().y),
                            Vec2::splat(18.0),
                        );
                        let over_close = count > 1
                            && response
                                .hover_pos()
                                .is_some_and(|pos| close_rect.contains(pos));
                        if *active {
                            ui.painter().rect_filled(tab_rect, 9, palette.fill_strong);
                            ui.painter().rect_stroke(
                                tab_rect,
                                9,
                                Stroke::new(1.5, palette.accent_border),
                                StrokeKind::Inside,
                            );
                        } else {
                            let fill = if response.hovered() && !over_close {
                                palette.raised
                            } else {
                                palette.column
                            };
                            ui.painter().rect_filled(tab_rect, 9, fill);
                            ui.painter().rect_stroke(
                                tab_rect,
                                9,
                                Stroke::new(1.0, palette.border),
                                StrokeKind::Inside,
                            );
                        }
                        let icon_rect = egui::Rect::from_center_size(
                            Pos2::new(tab_rect.left() + 19.0, tab_rect.center().y),
                            Vec2::splat(14.0),
                        );
                        icons::folder(
                            ui.painter(),
                            icon_rect,
                            if *active {
                                palette.amber
                            } else {
                                palette.muted
                            },
                        );
                        let text_color = if *active { palette.text } else { palette.muted };
                        ui.painter().galley(
                            Pos2::new(
                                tab_rect.left() + 34.0,
                                tab_rect.center().y - galley.size().y / 2.0,
                            ),
                            galley,
                            text_color,
                        );
                        if count > 1 {
                            let ccolor = if over_close {
                                palette.text
                            } else {
                                palette.faint
                            };
                            icons::close(
                                ui.painter(),
                                egui::Rect::from_center_size(
                                    close_rect.center(),
                                    Vec2::splat(10.0),
                                ),
                                ccolor,
                                1.6,
                            );
                        }
                        if response.clicked() {
                            if over_close {
                                close_tab = Some(index);
                            } else {
                                activate = Some(index);
                            }
                        }
                        if response.middle_clicked() {
                            close_tab = Some(index);
                        }
                        if response.drag_started() {
                            dragging_tab = Some(index);
                        }
                        if response.drag_stopped() {
                            drag_stopped = true;
                        }
                        response.context_menu(|ui| {
                            if ui.button("Close tab").clicked() {
                                close_tab = Some(index);
                                ui.close();
                            }
                            if ui.button("Close other tabs").clicked() {
                                close_others = Some(index);
                                ui.close();
                            }
                            if ui.button("New tab").clicked() {
                                new_tab_here = true;
                                ui.close();
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if let Some(from) = dragging_tab
                        && (drag_stopped || ui.input(|i| i.pointer.any_released()))
                    {
                        if let Some(pos) = ui.input(|i| i.pointer.latest_pos())
                            && let Some(to) = tab_rects.iter().position(|rect| rect.contains(pos))
                            && to != from
                            && from < self.tabs.len()
                            && to < self.tabs.len()
                        {
                            let active = self.active_tab;
                            let new_active = if active == from {
                                to
                            } else if active > from && active <= to {
                                active - 1
                            } else if active < from && active >= to {
                                active + 1
                            } else {
                                active
                            };
                            let tab = self.tabs.remove(from);
                            self.tabs.insert(to, tab);
                            self.active_tab = new_active.min(self.tabs.len() - 1);
                        }
                        dragging_tab = None;
                    }
                    if let Some(index) = activate {
                        self.active_tab = index.min(self.tabs.len() - 1);
                    }
                    if let Some(index) = close_others
                        && index < self.tabs.len()
                    {
                        let tab = self.tabs.remove(index);
                        self.tabs.clear();
                        self.tabs.push(tab);
                        self.active_tab = 0;
                    }
                    if let Some(index) = close_tab
                        && self.tabs.len() > 1
                        && index < self.tabs.len()
                    {
                        self.tabs.remove(index);
                        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
                    }
                    if new_tab_here {
                        self.handle_action(Action::NewTab, 1);
                    }
                    let (plus_rect, plus_resp) =
                        ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                    let pbg = if plus_resp.hovered() {
                        palette.raised
                    } else {
                        palette.column
                    };
                    ui.painter().rect_filled(plus_rect, 7, pbg);
                    ui.painter().rect_stroke(
                        plus_rect,
                        7,
                        Stroke::new(1.0, palette.border),
                        StrokeKind::Inside,
                    );
                    icons::plus(
                        ui.painter(),
                        egui::Rect::from_center_size(plus_rect.center(), Vec2::splat(12.0)),
                        palette.muted,
                        1.8,
                    );
                    if plus_resp.on_hover_text("New tab (Ctrl+T)").clicked() {
                        self.handle_action(Action::NewTab, 1);
                    }
                    if drawn {
                        let right_w = titlebar_controls_width(&controls.right, controls.style);
                        let drag_w = (ui.available_width() - right_w).max(0.0);
                        if drag_w > 0.0 {
                            let (_, drag_resp) = ui.allocate_exact_size(
                                Vec2::new(drag_w, 28.0),
                                Sense::click_and_drag(),
                            );
                            if drag_resp.drag_started() {
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                            }
                            if drag_resp.double_clicked() {
                                let maximized =
                                    ui.input(|i| i.viewport().maximized.unwrap_or(false));
                                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(
                                    !maximized,
                                ));
                            }
                        }
                        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                        let action = draw_titlebar_controls(
                            ui,
                            &palette,
                            rect,
                            &controls.left,
                            ButtonSide::Left,
                            controls.style,
                            maximized,
                        )
                        .or_else(|| {
                            draw_titlebar_controls(
                                ui,
                                &palette,
                                rect,
                                &controls.right,
                                ButtonSide::Right,
                                controls.style,
                                maximized,
                            )
                        });
                        if let Some(button) = action {
                            match button {
                                TitlebarButton::Minimize => ui
                                    .ctx()
                                    .send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                                TitlebarButton::Maximize => ui.ctx().send_viewport_cmd(
                                    egui::ViewportCommand::Maximized(!maximized),
                                ),
                                TitlebarButton::Close => {
                                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close)
                                }
                            }
                        }
                    }
                });
            });
        #[cfg(target_os = "macos")]
        if drawn {
            frame.set_traffic_lights_position(root.ctx(), panel.response.rect.y_range(), 14.0);
        }
        self.dragging_tab = dragging_tab;
    }

    fn draw_menu_popup(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(150.0);
        ui.menu_button("File", |ui| {
            self.menu_item(ui, Action::NewTab);
            self.menu_item(ui, Action::NewFolder);
            self.menu_item(ui, Action::NewFile);
            self.menu_item(ui, Action::ExtractArchive);
            self.menu_item(ui, Action::Compress);
            ui.separator();
            self.menu_item(ui, Action::Rename);
            self.menu_item(ui, Action::BatchRename);
            self.menu_item(ui, Action::Properties);
            self.menu_item(ui, Action::Delete);
            self.menu_item(ui, Action::DeletePermanent);
            ui.separator();
            self.menu_item(ui, Action::Reveal);
            self.menu_item(ui, Action::OpenDefault);
            self.menu_item(ui, Action::OpenWith);
            self.menu_item(ui, Action::CopyPath);
            self.menu_item(ui, Action::EditExternal);
            if fm_fs::can_print() {
                self.menu_item(ui, Action::Print);
            }
            ui.separator();
            self.menu_item(ui, Action::Settings);
        });
        ui.menu_button("Edit", |ui| {
            self.menu_item(ui, Action::Copy);
            self.menu_item(ui, Action::Cut);
            self.menu_item(ui, Action::Paste);
            ui.separator();
            self.menu_item(ui, Action::Undo);
            self.menu_item(ui, Action::SelectAll);
        });
        ui.menu_button("View", |ui| {
            self.menu_item(ui, Action::ViewMiller);
            self.menu_item(ui, Action::ViewGrid);
            self.menu_item(ui, Action::ViewList);
            ui.separator();
            self.menu_item(ui, Action::QuickLook);
            self.menu_item(ui, Action::TogglePreview);
            self.menu_item(ui, Action::ToggleSidebar);
            self.menu_item(ui, Action::Filter);
            self.menu_item(ui, Action::ToggleHidden);
            self.menu_item(ui, Action::SortCycle);
            ui.separator();
            self.menu_item(ui, Action::ThemeNext);
            self.menu_item(ui, Action::ThemeFlip);
        });
        ui.menu_button("Go", |ui| {
            self.menu_item(ui, Action::Search);
            self.menu_item(ui, Action::Location);
            self.menu_item(ui, Action::ConnectNetwork);
            self.menu_item(ui, Action::Home);
            self.menu_item(ui, Action::HistoryBack);
            self.menu_item(ui, Action::HistoryForward);
            self.menu_item(ui, Action::Back);
            ui.separator();
            self.menu_item(ui, Action::Pin);
        });
        ui.menu_button("Window", |ui| {
            self.menu_item(ui, Action::NewWindow);
            self.menu_item(ui, Action::SplitPane);
            self.menu_item(ui, Action::NextTab);
            self.menu_item(ui, Action::CloseTab);
        });
        ui.menu_button("Help", |ui| {
            self.menu_item(ui, Action::Shortcuts);
            if ui.button("About").clicked() {
                self.status = format!(
                    "Nimbus {} · built with craft-libs",
                    env!("CARGO_PKG_VERSION")
                );
                ui.close();
            }
        });
    }

    fn menu_item(&mut self, ui: &mut egui::Ui, action: Action) {
        let label = COMMANDS
            .iter()
            .find(|c| c.action == action)
            .map(|c| c.label)
            .unwrap_or("");
        let hint = self.dispatcher.hint(action);
        let text = if hint.is_empty() {
            label.to_string()
        } else {
            format!("{label}\t{hint}")
        };
        if ui.button(text).clicked() {
            self.handle_action(action, 1);
            ui.close();
        }
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui) {
        let palette = self.library.palette;
        let width = ui.available_width();
        let current = self.pane_ref().path();
        let mut go: Option<PathBuf> = None;
        let mut unpin: Option<String> = None;
        let mut pin_now = false;
        let mut open_trash = false;
        let mut eject_volume: Option<PathBuf> = None;
        let mut connect_target: Option<String> = None;
        let mut open_connect = false;
        let mut drops: Vec<(Vec<PathBuf>, PathBuf, bool)> = Vec::new();
        let mut trash_drops: Option<Vec<PathBuf>> = None;
        let row_bg = |ui: &egui::Ui, rect: egui::Rect, selected: bool, hovered: bool| {
            let inner = egui::Rect::from_min_max(
                Pos2::new(rect.left() + 12.0, rect.top() + 1.0),
                Pos2::new(rect.right() - 12.0, rect.bottom() - 1.0),
            );
            if selected {
                ui.painter().rect_filled(inner, 8, palette.accent_soft);
                ui.painter().rect_stroke(
                    inner,
                    8,
                    Stroke::new(1.0, palette.accent_border),
                    StrokeKind::Inside,
                );
                let rail = egui::Rect::from_min_size(
                    Pos2::new(inner.left(), inner.top() + 8.0),
                    Vec2::new(3.0, inner.height() - 16.0),
                );
                ui.painter().rect_filled(rail, 1.5, palette.accent);
            } else if hovered {
                ui.painter().rect_filled(inner, 8, palette.fill_quiet);
            }
            inner
        };
        ui.add_space(8.0);
        let (places_head, _) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
        let places_label =
            ui.painter()
                .layout_no_wrap("PLACES".into(), FontId::proportional(10.5), palette.muted);
        ui.painter().galley(
            Pos2::new(
                places_head.left() + 18.0,
                places_head.center().y - places_label.size().y / 2.0,
            ),
            places_label,
            palette.muted,
        );
        ui.add_space(6.0);
        let places: Vec<(String, PathBuf, Color32, u8)> = [
            ("Home", dirs::home_dir(), palette.blue, 0u8),
            ("Desktop", dirs::desktop_dir(), palette.amber, 1),
            ("Documents", dirs::document_dir(), palette.violet, 2),
            ("Downloads", dirs::download_dir(), palette.green, 3),
            ("Pictures", dirs::picture_dir(), palette.pink, 4),
        ]
        .into_iter()
        .filter_map(|(name, path, color, kind)| {
            path.map(|path| (name.to_string(), path, color, kind))
        })
        .collect();
        for (name, path, color, kind) in &places {
            let selected = *path == current;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
            let inner = row_bg(ui, rect, selected, response.hovered());
            let icon_rect = egui::Rect::from_center_size(
                Pos2::new(inner.left() + 16.0, rect.center().y),
                Vec2::splat(17.0),
            );
            draw_place_icon(ui.painter(), icon_rect, *color, *kind);
            let color_text = if selected {
                palette.text
            } else {
                text_secondary(&palette)
            };
            let gal =
                ui.painter()
                    .layout_no_wrap(name.clone(), FontId::proportional(12.8), color_text);
            ui.painter().galley(
                Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                gal,
                color_text,
            );
            if response.dnd_hover_payload::<DragFiles>().is_some() {
                ui.painter().rect_stroke(
                    inner,
                    8,
                    Stroke::new(1.5, palette.accent),
                    StrokeKind::Inside,
                );
            }
            if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                drops.push((
                    payload.paths.clone(),
                    path.clone(),
                    ui.input(|i| i.modifiers.alt),
                ));
            }
            if response.clicked() {
                go = Some(path.clone());
            }
        }
        {
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
            let inner = row_bg(ui, rect, false, response.hovered());
            let icon_rect = egui::Rect::from_center_size(
                Pos2::new(inner.left() + 16.0, rect.center().y),
                Vec2::splat(17.0),
            );
            draw_place_icon(ui.painter(), icon_rect, palette.muted, 5);
            let gal = ui.painter().layout_no_wrap(
                "Trash".into(),
                FontId::proportional(12.8),
                text_secondary(&palette),
            );
            ui.painter().galley(
                Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                gal,
                text_secondary(&palette),
            );
            if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                trash_drops = Some(payload.paths.clone());
            }
            if response.dnd_hover_payload::<DragFiles>().is_some() {
                ui.painter().rect_stroke(
                    inner,
                    8,
                    Stroke::new(1.5, palette.danger),
                    StrokeKind::Inside,
                );
            }
            if response.on_hover_text("Open Trash").clicked() {
                open_trash = true;
            }
        }
        ui.add_space(8.0);
        let (div_rect, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
        ui.painter().hline(
            div_rect.left() + 18.0..=div_rect.right() - 18.0,
            div_rect.center().y,
            Stroke::new(1.0, palette.divider),
        );
        ui.add_space(10.0);
        // PINNED heading with add button
        let (head_rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
        let label =
            ui.painter()
                .layout_no_wrap("PINNED".into(), FontId::proportional(10.5), palette.muted);
        ui.painter().galley(
            Pos2::new(
                head_rect.left() + 18.0,
                head_rect.center().y - label.size().y / 2.0,
            ),
            label,
            palette.muted,
        );
        let add_rect = egui::Rect::from_min_size(
            Pos2::new(head_rect.right() - 34.0, head_rect.center().y - 11.0),
            Vec2::splat(22.0),
        );
        let add_resp = ui.interact(add_rect, ui.scope_id().with("pin-add"), Sense::click());
        let add_bg = if add_resp.hovered() {
            palette.raised
        } else {
            palette.fill_quiet
        };
        ui.painter().rect_filled(add_rect, 6, add_bg);
        ui.painter().rect_stroke(
            add_rect,
            6,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        icons::plus(
            ui.painter(),
            egui::Rect::from_center_size(add_rect.center(), Vec2::splat(12.0)),
            palette.muted,
            1.8,
        );
        if add_resp.on_hover_text("Pin the current folder").clicked() {
            pin_now = true;
        }
        ui.add_space(4.0);
        let pins = self.prefs.places.pins.clone();
        for pin in &pins {
            let path = PathBuf::from(pin);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| pin.clone());
            let selected = path == current;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
            let inner = row_bg(ui, rect, selected, response.hovered());
            let icon_rect = egui::Rect::from_center_size(
                Pos2::new(inner.left() + 16.0, rect.center().y),
                Vec2::splat(16.0),
            );
            if path.is_dir() {
                icons::folder(
                    ui.painter(),
                    icon_rect,
                    entry_color_name(&name, true, &palette),
                );
            } else {
                let color = entry_color_name(&name, false, &palette);
                icons::file(
                    ui.painter(),
                    icon_rect,
                    color,
                    palette.icon_paper,
                    palette.icon_edge,
                );
            }
            let color_text = if selected {
                palette.text
            } else {
                text_secondary(&palette)
            };
            let gal = ui
                .painter()
                .layout_no_wrap(name, FontId::proportional(12.5), color_text);
            ui.painter().galley(
                Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                gal,
                color_text,
            );
            if selected {
                icons::pin(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        Pos2::new(inner.right() - 16.0, rect.center().y),
                        Vec2::splat(12.0),
                    ),
                    palette.accent,
                    1.5,
                );
            }
            if response.dnd_hover_payload::<DragFiles>().is_some() {
                ui.painter().rect_stroke(
                    inner,
                    8,
                    Stroke::new(1.5, palette.accent),
                    StrokeKind::Inside,
                );
            }
            if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                drops.push((
                    payload.paths.clone(),
                    path.clone(),
                    ui.input(|i| i.modifiers.alt),
                ));
            }
            if response.clicked() {
                go = Some(path.clone());
            }
            if response.secondary_clicked() {
                unpin = Some(pin.clone());
            }
        }
        // Recent folders
        let recent: Vec<PathBuf> = self
            .prefs
            .files
            .recent
            .iter()
            .rev()
            .map(PathBuf::from)
            .filter(|path| {
                path.is_dir()
                    && *path != current
                    && !pins.iter().any(|pin| Path::new(pin) == path.as_path())
            })
            .take(6)
            .collect();
        if !recent.is_empty() {
            ui.add_space(10.0);
            let (head_rect, _) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
            let label = ui.painter().layout_no_wrap(
                "RECENT".into(),
                FontId::proportional(10.5),
                palette.muted,
            );
            ui.painter().galley(
                Pos2::new(
                    head_rect.left() + 18.0,
                    head_rect.center().y - label.size().y / 2.0,
                ),
                label,
                palette.muted,
            );
            ui.add_space(4.0);
            for path in recent {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
                let inner = row_bg(ui, rect, false, response.hovered());
                let icon_rect = egui::Rect::from_center_size(
                    Pos2::new(inner.left() + 16.0, rect.center().y),
                    Vec2::splat(15.0),
                );
                icons::folder(
                    ui.painter(),
                    icon_rect,
                    entry_color_name(&name, true, &palette),
                );
                let gal = fit_text(
                    ui,
                    &name,
                    &FontId::proportional(12.2),
                    text_secondary(&palette),
                    (width - 58.0).max(40.0),
                );
                ui.painter().galley(
                    Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                    gal,
                    text_secondary(&palette),
                );
                if response.dnd_hover_payload::<DragFiles>().is_some() {
                    ui.painter().rect_stroke(
                        inner,
                        8,
                        Stroke::new(1.5, palette.accent),
                        StrokeKind::Inside,
                    );
                }
                if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                    drops.push((
                        payload.paths.clone(),
                        path.clone(),
                        ui.input(|i| i.modifiers.alt),
                    ));
                }
                if response.clicked() {
                    go = Some(path.clone());
                }
            }
        }
        // Volumes
        if !self.volumes.is_empty() {
            ui.add_space(10.0);
            let (head_rect, _) = ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
            let label = ui.painter().layout_no_wrap(
                "VOLUMES".into(),
                FontId::proportional(10.5),
                palette.muted,
            );
            ui.painter().galley(
                Pos2::new(
                    head_rect.left() + 18.0,
                    head_rect.center().y - label.size().y / 2.0,
                ),
                label,
                palette.muted,
            );
            ui.add_space(4.0);
            for volume in self.volumes.clone() {
                let selected = current == volume.path
                    || (volume.path != Path::new("/") && current.starts_with(&volume.path));
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
                let inner = row_bg(ui, rect, selected, response.hovered());
                let icon_rect = egui::Rect::from_center_size(
                    Pos2::new(inner.left() + 16.0, rect.center().y),
                    Vec2::splat(16.0),
                );
                draw_place_icon(ui.painter(), icon_rect, palette.blue, 6);
                let color = if selected {
                    palette.text
                } else {
                    text_secondary(&palette)
                };
                let name_w = (width - 64.0).max(40.0);
                let gal = fit_text(ui, &volume.name, &FontId::proportional(12.5), color, name_w);
                ui.painter().galley(
                    Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                    gal,
                    color,
                );
                let mut eject_clicked = false;
                if volume.ejectable {
                    let eject_rect = egui::Rect::from_min_size(
                        Pos2::new(inner.right() - 42.0, rect.center().y - 10.0),
                        Vec2::new(38.0, 20.0),
                    );
                    let eject_resp = ui.interact(
                        eject_rect,
                        ui.scope_id().with(("eject", &volume.path)),
                        Sense::click(),
                    );
                    if eject_resp.hovered() {
                        ui.painter()
                            .rect_filled(eject_rect, 5.0, palette.fill_quiet);
                    }
                    ui.painter().galley(
                        Pos2::new(eject_rect.left() + 3.0, rect.center().y - 6.0),
                        ui.painter().layout_no_wrap(
                            "Eject".into(),
                            FontId::proportional(9.5),
                            palette.muted,
                        ),
                        palette.muted,
                    );
                    if eject_resp.clicked() {
                        eject_clicked = true;
                        eject_volume = Some(volume.path.clone());
                    }
                }
                if response.dnd_hover_payload::<DragFiles>().is_some() {
                    ui.painter().rect_stroke(
                        inner,
                        8,
                        Stroke::new(1.5, palette.accent),
                        StrokeKind::Inside,
                    );
                }
                if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                    drops.push((
                        payload.paths.clone(),
                        volume.path.clone(),
                        ui.input(|i| i.modifiers.alt),
                    ));
                }
                if response.clicked() && !eject_clicked {
                    go = Some(volume.path.clone());
                }
            }
        }
        // Network locations
        ui.add_space(10.0);
        let mut network_rows: Vec<(String, Option<PathBuf>, String)> = self
            .network_locations
            .iter()
            .map(|loc| (loc.name.clone(), loc.path.clone(), loc.target.clone()))
            .collect();
        for saved in &self.prefs.places.network {
            if !network_rows.iter().any(|(_, _, target)| target == saved) {
                network_rows.push((saved.clone(), None, saved.clone()));
            }
        }
        {
            let (head_rect, _) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::hover());
            let label = ui.painter().layout_no_wrap(
                "NETWORK".into(),
                FontId::proportional(10.5),
                palette.muted,
            );
            ui.painter().galley(
                Pos2::new(
                    head_rect.left() + 18.0,
                    head_rect.center().y - label.size().y / 2.0,
                ),
                label,
                palette.muted,
            );
            let add_rect = egui::Rect::from_min_size(
                Pos2::new(head_rect.right() - 34.0, head_rect.center().y - 10.0),
                Vec2::splat(20.0),
            );
            let add_resp = ui.interact(add_rect, ui.scope_id().with("connect-add"), Sense::click());
            let bg = if add_resp.hovered() {
                palette.raised
            } else {
                palette.fill_quiet
            };
            ui.painter().rect_filled(add_rect, 6.0, bg);
            icons::plus(
                ui.painter(),
                egui::Rect::from_center_size(add_rect.center(), Vec2::splat(10.0)),
                palette.muted,
                1.8,
            );
            if add_resp.on_hover_text("Connect to server").clicked() {
                open_connect = true;
            }
        }
        ui.add_space(2.0);
        for (name, path, target) in network_rows {
            let selected = path
                .as_ref()
                .is_some_and(|path| current == *path || current.starts_with(path));
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
            let inner = row_bg(ui, rect, selected, response.hovered());
            let icon_rect = egui::Rect::from_center_size(
                Pos2::new(inner.left() + 16.0, rect.center().y),
                Vec2::splat(16.0),
            );
            draw_place_icon(ui.painter(), icon_rect, palette.green, 7);
            let color = if selected {
                palette.text
            } else {
                text_secondary(&palette)
            };
            let gal = fit_text(
                ui,
                &name,
                &FontId::proportional(12.2),
                color,
                (width - 58.0).max(40.0),
            );
            ui.painter().galley(
                Pos2::new(inner.left() + 34.0, rect.center().y - gal.size().y / 2.0),
                gal,
                color,
            );
            if path.is_some() && response.dnd_hover_payload::<DragFiles>().is_some() {
                ui.painter().rect_stroke(
                    inner,
                    8,
                    Stroke::new(1.5, palette.accent),
                    StrokeKind::Inside,
                );
            }
            if let Some(payload) = response.dnd_release_payload::<DragFiles>()
                && let Some(path) = &path
            {
                drops.push((
                    payload.paths.clone(),
                    path.clone(),
                    ui.input(|i| i.modifiers.alt),
                ));
            }
            if response.clicked() {
                if let Some(path) = path {
                    go = Some(path);
                } else {
                    connect_target = Some(target);
                }
            }
        }
        if !self.library.notices.is_empty() {
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} theme file(s) skipped",
                    self.library.notices.len()
                ))
                .small()
                .color(palette.danger),
            );
        }
        if let Some(path) = go {
            self.pane().locate_pending(&path);
            self.sync_tab_title();
        }
        if let Some(pin) = unpin
            && let Some(index) = self.prefs.places.pins.iter().position(|p| *p == pin)
        {
            self.prefs.places.pins.remove(index);
            self.mark_dirty();
        }
        if pin_now {
            self.handle_action(Action::Pin, 1);
        }
        if open_trash {
            self.open_trash();
        }
        if let Some(path) = eject_volume {
            match fm_fs::eject(&path) {
                Ok(()) => {
                    self.refresh_places();
                    self.note(format!("Ejected {}", path.display()));
                }
                Err(err) => self.note(format!("Eject failed: {err}")),
            }
        }
        if let Some(target) = connect_target {
            self.start_connect_target(target);
        }
        if open_connect {
            self.connect_open = true;
            self.connect_text.clear();
        }
        if let Some(paths) = trash_drops {
            self.start_delete_task(paths, true);
        }
        for (sources, dest, copy) in drops {
            self.start_internal_drop(sources, dest, copy);
        }
    }

    fn draw_status(&mut self, root: &mut egui::Ui) {
        let palette = self.library.palette;
        let mut open_shortcuts = false;
        let mut cancel_op: Option<u64> = None;
        let mut retry_op = false;
        egui::Panel::bottom("status")
            .exact_size(STATUSBAR_H)
            .frame(egui::Frame::NONE.fill(palette.sidebar))
            .show(root, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter().clone();
                painter.rect_filled(rect, 0, palette.sidebar);
                painter.hline(
                    rect.x_range(),
                    rect.top() + 0.5,
                    Stroke::new(1.0, palette.border),
                );
                let cy = rect.center().y;
                let pane = self.pane_ref();
                let focus = pane.focused();
                let selected = focus.selected.len();
                let total = focus.entries.len();
                let bytes: u64 = focus.selected_entries().iter().filter_map(|e| e.size).sum();
                let mut x = rect.left() + 16.0;
                painter.circle_filled(Pos2::new(x, cy), 3.0, palette.green);
                x += 10.0;
                x = draw_status_text(
                    &painter,
                    x,
                    cy,
                    &format!("{total} ITEMS"),
                    10.5,
                    true,
                    palette.muted,
                ) + 12.0;
                painter.vline(x, cy - 8.0..=cy + 8.0, Stroke::new(1.0, palette.border));
                x += 12.0;
                if selected >= 1 {
                    x = draw_status_text(
                        &painter,
                        x,
                        cy,
                        &format!("{selected} selected"),
                        11.5,
                        false,
                        text_secondary(&palette),
                    ) + 6.0;
                    if bytes > 0 {
                        x = draw_status_text(&painter, x, cy, "·", 11.5, false, palette.faint)
                            + 6.0;
                        x = draw_status_text(
                            &painter,
                            x,
                            cy,
                            &human_size(bytes),
                            11.5,
                            false,
                            palette.muted,
                        ) + 10.0;
                    }
                    painter.vline(x, cy - 8.0..=cy + 8.0, Stroke::new(1.0, palette.border));
                    x += 12.0;
                } else {
                    x += 2.0;
                }
                let rel = relative_path_label(&focus.path);
                if rect.right() - x > 320.0 {
                    draw_status_text(&painter, x, cy, &rel, 11.5, false, palette.muted);
                }
                // Right side: key set pill, F1 key, Shortcuts label.
                let short_gal = painter.layout_no_wrap(
                    "Shortcuts".into(),
                    FontId::proportional(11.5),
                    palette.muted,
                );
                let short_w = short_gal.size().x;
                let short_left = rect.right() - 12.0 - short_w;
                painter.galley(
                    Pos2::new(short_left, cy - short_gal.size().y / 2.0),
                    short_gal,
                    palette.muted,
                );
                let f1_rect = egui::Rect::from_min_size(
                    Pos2::new(short_left - 8.0 - 28.0, cy - 10.0),
                    Vec2::new(28.0, 20.0),
                );
                paint_keycap(&painter, &palette, "F1", f1_rect, 10.0);
                let set_name = self.prefs.keys.active_set.to_uppercase();
                let set_gal = painter.layout_no_wrap(
                    set_name,
                    FontId::proportional(10.0),
                    palette.accent_text,
                );
                let pill_w = set_gal.size().x + 16.0;
                let pill_rect = egui::Rect::from_min_size(
                    Pos2::new(f1_rect.left() - 8.0 - pill_w, cy - 11.0),
                    Vec2::new(pill_w, 22.0),
                );
                painter.rect_filled(pill_rect, 6, palette.accent_soft);
                painter.rect_stroke(
                    pill_rect,
                    6,
                    Stroke::new(1.0, palette.accent_border),
                    StrokeKind::Inside,
                );
                painter.galley(
                    Pos2::new(
                        pill_rect.center().x - set_gal.size().x / 2.0,
                        cy - set_gal.size().y / 2.0,
                    ),
                    set_gal,
                    palette.accent_text,
                );
                let hit = egui::Rect::from_min_max(
                    f1_rect.min,
                    Pos2::new(rect.right() - 8.0, f1_rect.bottom()),
                );
                let response =
                    ui.interact(hit, ui.scope_id().with("status-shortcuts"), Sense::click());
                if response.on_hover_text("Keyboard shortcuts (F1)").clicked() {
                    open_shortcuts = true;
                }
                let active_info = self
                    .active_ops
                    .values()
                    .next()
                    .map(|active| (active.progress.clone(), active.progress.id));
                let right_limit = pill_rect.left() - 14.0;
                if let Some((progress, id)) = &active_info {
                    if right_limit > x + 180.0 {
                        let id = *id;
                        let label = format!(
                            "{} {} ({}/{})",
                            progress.verb, progress.current, progress.done, progress.total
                        );
                        let bar_w = 100.0f32.min((right_limit - x - 180.0).max(40.0));
                        let button_w = 58.0;
                        let cancel_rect = egui::Rect::from_min_size(
                            Pos2::new(right_limit - button_w, cy - 11.0),
                            Vec2::new(button_w, 22.0),
                        );
                        let bar_rect = egui::Rect::from_min_size(
                            Pos2::new(cancel_rect.left() - 8.0 - bar_w, cy - 4.0),
                            Vec2::new(bar_w, 8.0),
                        );
                        let frac = if progress.bytes_total > 0 {
                            progress.bytes_done as f32 / progress.bytes_total as f32
                        } else if progress.total > 0 {
                            progress.done as f32 / progress.total as f32
                        } else {
                            0.0
                        };
                        painter.rect_filled(bar_rect, 4.0, palette.fill_strong);
                        if frac > 0.0 {
                            let fill = egui::Rect::from_min_size(
                                bar_rect.min,
                                Vec2::new(
                                    bar_rect.width() * frac.clamp(0.0, 1.0),
                                    bar_rect.height(),
                                ),
                            );
                            painter.rect_filled(fill, 4.0, palette.accent);
                        }
                        let label_left = x + 8.0;
                        let max_w = (bar_rect.left() - 10.0 - label_left).max(0.0);
                        if max_w > 20.0 {
                            let gal = fit_text(
                                ui,
                                &label,
                                &FontId::proportional(11.0),
                                palette.accent_text,
                                max_w,
                            );
                            painter.galley(
                                Pos2::new(label_left, cy - gal.size().y / 2.0),
                                gal,
                                palette.accent_text,
                            );
                        }
                        if ui
                            .put(
                                cancel_rect,
                                egui::Button::new(egui::RichText::new("Cancel").small()),
                            )
                            .clicked()
                        {
                            cancel_op = Some(id);
                        }
                    }
                } else if self.failed_op.is_some() && right_limit > x + 150.0 {
                    let retry_rect = egui::Rect::from_min_size(
                        Pos2::new(right_limit - 58.0, cy - 11.0),
                        Vec2::new(58.0, 22.0),
                    );
                    draw_status_text(
                        &painter,
                        x + 8.0,
                        cy,
                        "Last operation failed",
                        11.0,
                        false,
                        palette.danger,
                    );
                    if ui
                        .put(
                            retry_rect,
                            egui::Button::new(egui::RichText::new("Retry").small()),
                        )
                        .clicked()
                    {
                        retry_op = true;
                    }
                }
                if !self.status.is_empty() && active_info.is_none() && self.failed_op.is_none() {
                    let msg_w = painter
                        .layout_no_wrap(
                            self.status.clone(),
                            FontId::proportional(11.5),
                            palette.accent_text,
                        )
                        .size()
                        .x;
                    let msg_left = pill_rect.left() - 14.0 - msg_w;
                    if msg_left > x + 12.0 {
                        draw_status_text(
                            &painter,
                            msg_left,
                            cy,
                            &self.status,
                            11.5,
                            false,
                            palette.accent_text,
                        );
                    }
                }
            });
        if open_shortcuts {
            self.shortcuts_open = true;
        }
        if let Some(id) = cancel_op {
            if let Some(active) = self.active_ops.get(&id) {
                active.cancel.store(true, Ordering::SeqCst);
            }
            self.note("Cancelling…");
        }
        if retry_op {
            self.retry_failed_op();
        }
    }

    fn draw_toolbar(&mut self, ui: &mut egui::Ui) {
        let palette = self.library.palette;
        let width = ui.available_width();
        let compact = width < 660.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, TOOLBAR_H), Sense::hover());
        ui.painter().rect_filled(rect, 0, palette.column);
        ui.painter().hline(
            rect.x_range(),
            rect.max.y - 0.5,
            Stroke::new(1.0, palette.border),
        );
        let path = self.pane_ref().path();
        let view = self.pane_ref().view;
        let preview_on = self.pane_ref().preview;
        let spec = self.pane_ref().spec;
        let show_sidebar = self.prefs.files.show_sidebar;
        let filter_active = self.filter_open || !self.pane_ref().filter.is_empty();
        let view_w: f32 = if compact { 96.0 } else { 146.0 };
        let sort_w: f32 = if compact { 34.0 } else { 92.0 };
        let preview_w: f32 = if compact { 34.0 } else { 98.0 };
        let filter_w: f32 = 34.0;
        let search_w: f32 = 34.0;
        let gaps: f32 = 30.0;
        let right_total = (view_w + sort_w + preview_w + filter_w + search_w + gaps + 24.0)
            .min((width - 100.0).max(150.0));
        let right_rect = egui::Rect::from_min_max(
            Pos2::new(rect.max.x - right_total, rect.min.y),
            Pos2::new(rect.max.x, rect.max.y),
        );
        let left_rect =
            egui::Rect::from_min_max(rect.min, Pos2::new(right_rect.left(), rect.max.y));
        let mut go: Option<PathBuf> = None;
        let mut open_location = false;
        let mut pin_now = false;
        {
            let mut left = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(left_rect.shrink2(Vec2::new(14.0, 0.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let (toggle_rect, toggle_resp) =
                left.allocate_exact_size(Vec2::new(30.0, 32.0), Sense::click());
            if toggle_resp.hovered() {
                left.painter()
                    .rect_filled(toggle_rect, 8, palette.fill_quiet);
            }
            icons::sidebar(
                left.painter(),
                egui::Rect::from_center_size(toggle_rect.center(), Vec2::splat(16.0)),
                if show_sidebar {
                    palette.text
                } else {
                    palette.muted
                },
                1.5,
            );
            if toggle_resp.on_hover_text("Sidebar (Ctrl+B)").clicked() {
                self.handle_action(Action::ToggleSidebar, 1);
            }
            left.add_space(8.0);
            let crumb_w = (left.available_width() - 4.0).max(60.0);
            let (crumb_rect, _) =
                left.allocate_exact_size(Vec2::new(crumb_w, 30.0), Sense::hover());
            let mut crumbs_ui = left.new_child(
                egui::UiBuilder::new()
                    .max_rect(crumb_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            egui::ScrollArea::horizontal()
                .id_salt("crumbs")
                .max_width(crumb_w)
                .max_height(30.0)
                .auto_shrink([false, false])
                .show(&mut crumbs_ui, |ui| {
                    ui.set_min_height(30.0);
                    ui.horizontal_centered(|ui| {
                        let home = dirs::home_dir();
                        let mut parts: Vec<PathBuf> =
                            path.ancestors().map(Path::to_path_buf).collect();
                        parts.reverse();
                        let in_home = home.as_ref().is_some_and(|h| path.starts_with(h));
                        let mut start = 0usize;
                        if in_home && parts.len() > 1 && parts[0].parent().is_none() {
                            let (hrect, hresp) =
                                ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::click());
                            if hresp.hovered() {
                                ui.painter().rect_filled(hrect, 7, palette.fill_quiet);
                            }
                            icons::home(
                                ui.painter(),
                                egui::Rect::from_center_size(hrect.center(), Vec2::splat(16.0)),
                                palette.muted,
                                1.5,
                            );
                            if hresp.on_hover_text("Home").clicked()
                                && let Some(home) = &home
                            {
                                go = Some(home.clone());
                            }
                            ui.add_space(4.0);
                            start = 1;
                        }
                        let crumbs = &parts[start..];
                        for (i, part) in crumbs.iter().enumerate() {
                            let is_last = i + 1 == crumbs.len();
                            let name = if part.parent().is_none() {
                                "/".to_string()
                            } else {
                                part.file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| part.display().to_string())
                            };
                            if is_last {
                                let gal = ui.painter().layout_no_wrap(
                                    name.clone(),
                                    FontId::proportional(12.5),
                                    palette.text,
                                );
                                let pw = gal.size().x + 12.0 + 9.0 + 11.0 + 8.0;
                                let (prect, presp) =
                                    ui.allocate_exact_size(Vec2::new(pw, 30.0), Sense::click());
                                let bg = if presp.hovered() {
                                    palette.raised
                                } else {
                                    palette.fill_quiet
                                };
                                ui.painter().rect_filled(prect, 8, bg);
                                ui.painter().rect_stroke(
                                    prect,
                                    8,
                                    Stroke::new(1.0, palette.border),
                                    StrokeKind::Inside,
                                );
                                ui.painter().galley(
                                    Pos2::new(
                                        prect.left() + 12.0,
                                        prect.center().y - gal.size().y / 2.0,
                                    ),
                                    gal,
                                    palette.text,
                                );
                                icons::chevron_down(
                                    ui.painter(),
                                    egui::Rect::from_center_size(
                                        Pos2::new(prect.right() - 16.0, prect.center().y),
                                        Vec2::splat(9.0),
                                    ),
                                    palette.muted,
                                    1.8,
                                );
                                egui::Popup::menu(&presp).show(|ui| {
                                    if ui.button("Go to path…").clicked() {
                                        open_location = true;
                                        ui.close();
                                    }
                                    if ui.button("Pin this folder").clicked() {
                                        pin_now = true;
                                        ui.close();
                                    }
                                });
                            } else {
                                let gal = ui.painter().layout_no_wrap(
                                    name.clone(),
                                    FontId::proportional(12.5),
                                    palette.muted,
                                );
                                let bw = gal.size().x + 10.0;
                                let (brect, bresp) =
                                    ui.allocate_exact_size(Vec2::new(bw, 26.0), Sense::click());
                                if bresp.hovered() {
                                    ui.painter().rect_filled(brect, 6, palette.fill_quiet);
                                }
                                let color = if bresp.hovered() {
                                    palette.accent_text
                                } else {
                                    palette.muted
                                };
                                ui.painter().galley(
                                    Pos2::new(
                                        brect.left() + 5.0,
                                        brect.center().y - gal.size().y / 2.0,
                                    ),
                                    gal,
                                    color,
                                );
                                if bresp.clicked() {
                                    go = Some(part.clone());
                                }
                                let (crect, _) =
                                    ui.allocate_exact_size(Vec2::new(14.0, 20.0), Sense::hover());
                                icons::chevron_right(
                                    ui.painter(),
                                    egui::Rect::from_center_size(crect.center(), Vec2::splat(9.0)),
                                    palette.faint,
                                    1.6,
                                );
                            }
                        }
                    });
                });
        }
        let mut new_view: Option<ViewMode> = None;
        let mut new_sort: Option<SortSpec> = None;
        let mut toggle_preview = false;
        let mut toggle_filter = false;
        let mut open_search = false;
        {
            let mut right = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(right_rect.shrink2(Vec2::new(12.0, 0.0)))
                    .layout(Layout::right_to_left(Align::Center)),
            );
            let (srect, sresp) = right.allocate_exact_size(Vec2::new(34.0, 32.0), Sense::click());
            let sbg = if sresp.hovered() {
                palette.raised
            } else {
                palette.column
            };
            right.painter().rect_filled(srect, 9, sbg);
            right.painter().rect_stroke(
                srect,
                9,
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            icons::search(
                right.painter(),
                egui::Rect::from_center_size(srect.center(), Vec2::splat(15.0)),
                palette.text,
                1.5,
            );
            if sresp
                .on_hover_text("Find files or commands (Ctrl+K)")
                .clicked()
            {
                open_search = true;
            }
            right.add_space(6.0);
            let (frect, fresp) =
                right.allocate_exact_size(Vec2::new(filter_w, 32.0), Sense::click());
            let fbg = if filter_active {
                palette.accent_soft
            } else if fresp.hovered() {
                palette.raised
            } else {
                palette.column
            };
            right.painter().rect_filled(frect, 9, fbg);
            right.painter().rect_stroke(
                frect,
                9,
                Stroke::new(
                    1.0,
                    if filter_active {
                        palette.accent_border
                    } else {
                        palette.border
                    },
                ),
                StrokeKind::Inside,
            );
            icons::filter(
                right.painter(),
                egui::Rect::from_center_size(frect.center(), Vec2::splat(15.0)),
                if filter_active {
                    palette.accent_text
                } else {
                    palette.text
                },
                1.5,
            );
            if fresp.on_hover_text("Filter this folder (Ctrl+F)").clicked() {
                toggle_filter = true;
            }
            right.add_space(6.0);
            let (prect, presp) =
                right.allocate_exact_size(Vec2::new(preview_w, 32.0), Sense::click());
            let pbg = if preview_on {
                palette.accent_soft
            } else if presp.hovered() {
                palette.raised
            } else {
                palette.column
            };
            right.painter().rect_filled(prect, 9, pbg);
            right.painter().rect_stroke(
                prect,
                9,
                Stroke::new(
                    1.0,
                    if preview_on {
                        palette.accent_border
                    } else {
                        palette.border
                    },
                ),
                StrokeKind::Inside,
            );
            let pcolor = if preview_on {
                palette.accent_text
            } else {
                palette.text
            };
            let picon = if preview_on {
                palette.accent
            } else {
                palette.text
            };
            if compact {
                icons::eye(
                    right.painter(),
                    egui::Rect::from_center_size(prect.center(), Vec2::splat(15.0)),
                    picon,
                    1.5,
                );
            } else {
                icons::eye(
                    right.painter(),
                    egui::Rect::from_center_size(
                        Pos2::new(prect.left() + 17.0, prect.center().y),
                        Vec2::splat(15.0),
                    ),
                    picon,
                    1.5,
                );
                let gal = right.painter().layout_no_wrap(
                    "Preview".into(),
                    FontId::proportional(12.0),
                    pcolor,
                );
                right.painter().galley(
                    Pos2::new(prect.left() + 34.0, prect.center().y - gal.size().y / 2.0),
                    gal,
                    pcolor,
                );
            }
            if presp.on_hover_text("Preview pane (Ctrl+Shift+E)").clicked() {
                toggle_preview = true;
            }
            right.add_space(6.0);
            let (srect, sresp) = right.allocate_exact_size(Vec2::new(sort_w, 32.0), Sense::click());
            let sbg = if sresp.hovered() {
                palette.raised
            } else {
                palette.column
            };
            right.painter().rect_filled(srect, 9, sbg);
            right.painter().rect_stroke(
                srect,
                9,
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            if compact {
                icons::sort_arrow(
                    right.painter(),
                    egui::Rect::from_center_size(srect.center(), Vec2::splat(13.0)),
                    palette.muted,
                    1.6,
                    spec.descending,
                );
            } else {
                let gal = right.painter().layout_no_wrap(
                    spec.key.label().to_string(),
                    FontId::proportional(12.0),
                    palette.text,
                );
                right.painter().galley(
                    Pos2::new(srect.left() + 12.0, srect.center().y - gal.size().y / 2.0),
                    gal,
                    palette.text,
                );
                icons::sort_arrow(
                    right.painter(),
                    egui::Rect::from_center_size(
                        Pos2::new(srect.right() - 18.0, srect.center().y),
                        Vec2::splat(13.0),
                    ),
                    palette.muted,
                    1.6,
                    spec.descending,
                );
            }
            egui::Popup::menu(&sresp).show(|ui| {
                for key in SortKey::ALL {
                    if ui.selectable_label(spec.key == key, key.label()).clicked() {
                        new_sort = Some(SortSpec { key, ..spec });
                        ui.close();
                    }
                }
                ui.separator();
                if ui.selectable_label(spec.descending, "Descending").clicked() {
                    new_sort = Some(SortSpec {
                        descending: !spec.descending,
                        ..spec
                    });
                    ui.close();
                }
                if ui
                    .selectable_label(spec.dirs_first, "Folders first")
                    .clicked()
                {
                    new_sort = Some(SortSpec {
                        dirs_first: !spec.dirs_first,
                        ..spec
                    });
                    ui.close();
                }
            });
            right.add_space(6.0);
            let (vrect, vresp) = right.allocate_exact_size(Vec2::new(view_w, 32.0), Sense::click());
            right.painter().rect_filled(vrect, 9, palette.column);
            right.painter().rect_stroke(
                vrect,
                9,
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            let seg_w = (view_w - 6.0) / 3.0;
            let views = [ViewMode::Miller, ViewMode::Grid, ViewMode::Columns];
            for (index, mode) in views.iter().enumerate() {
                let seg = egui::Rect::from_min_size(
                    Pos2::new(vrect.left() + 3.0 + index as f32 * seg_w, vrect.top() + 3.0),
                    Vec2::new(seg_w, vrect.height() - 6.0),
                );
                let active = view == *mode;
                if active {
                    right.painter().rect_filled(seg, 7, palette.accent_soft);
                    right.painter().rect_stroke(
                        seg,
                        7,
                        Stroke::new(1.0, palette.accent_border),
                        StrokeKind::Inside,
                    );
                }
                let color = if active {
                    palette.accent
                } else {
                    palette.muted
                };
                let irect = egui::Rect::from_center_size(seg.center(), Vec2::splat(14.0));
                match mode {
                    ViewMode::Miller => icons::columns(right.painter(), irect, color),
                    ViewMode::Grid => icons::grid(right.painter(), irect, color),
                    ViewMode::Columns => icons::list(right.painter(), irect, color),
                }
            }
            if vresp.clicked()
                && let Some(pos) = vresp.interact_pointer_pos()
            {
                let idx =
                    (((pos.x - vrect.left() - 3.0) / seg_w).floor() as isize).clamp(0, 2) as usize;
                new_view = Some(views[idx]);
            }
        }
        if let Some(view) = new_view {
            self.set_view(view);
        }
        if let Some(sort) = new_sort {
            self.apply_sort(sort);
        }
        if open_search {
            self.handle_action(Action::Search, 1);
        }
        if toggle_preview {
            self.handle_action(Action::TogglePreview, 1);
        }
        if toggle_filter {
            if self.filter_open {
                self.filter_open = false;
                self.filter_text.clear();
                self.pane().set_filter(String::new());
            } else {
                self.filter_open = true;
                self.filter_text = self.pane_ref().filter.clone();
            }
        }
        if open_location {
            self.location_open = true;
            self.location_error = None;
            self.location_text = self.pane_ref().path().display().to_string();
        }
        if pin_now {
            self.handle_action(Action::Pin, 1);
        }
        if let Some(path) = go {
            self.pane().locate_pending(&path);
            self.sync_tab_title();
        }
    }

    fn draw_filter(&mut self, ui: &mut egui::Ui) {
        let palette = self.library.palette;
        let width = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 42.0), Sense::hover());
        ui.painter().rect_filled(rect, 0, palette.column);
        ui.painter().hline(
            rect.x_range(),
            rect.max.y - 0.5,
            Stroke::new(1.0, palette.divider),
        );
        let inner = rect.shrink2(Vec2::new(16.0, 4.0));
        let mut clear = false;
        let mut changed = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.label(
                    egui::RichText::new("Filter")
                        .size(11.5)
                        .color(palette.muted),
                );
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.filter_text)
                        .hint_text("part of a name")
                        .desired_width((inner.width() - 160.0).clamp(80.0, 320.0)),
                );
                if !response.has_focus() {
                    response.request_focus();
                }
                if response.changed() {
                    changed = true;
                }
                let (crect, cresp) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::click());
                if cresp.hovered() {
                    ui.painter().rect_filled(crect, 7, palette.fill_quiet);
                }
                icons::close(
                    ui.painter(),
                    egui::Rect::from_center_size(crect.center(), Vec2::splat(12.0)),
                    palette.muted,
                    1.6,
                );
                if cresp.on_hover_text("Clear the filter (Esc)").clicked() {
                    clear = true;
                }
            },
        );
        if changed {
            let text = self.filter_text.clone();
            self.pane().set_filter(text);
        }
        if clear {
            self.filter_open = false;
            self.filter_text.clear();
            self.pane().set_filter(String::new());
        }
    }

    fn draw_central(&mut self, root: &mut egui::Ui) {
        let palette = self.library.palette;
        let files = self.prefs.files.clone();
        let ctx = root.ctx().clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.column))
            .show(root, |ui| {
                self.draw_toolbar(ui);
                if self.filter_open {
                    self.draw_filter(ui);
                }
                let tab_index = self.active_tab.min(self.tabs.len() - 1);
                let pane_count = self.tabs[tab_index].panes.len();
                let mut out = PaneOutput::default();
                if pane_count == 1 {
                    let active = self.tabs[tab_index].active.min(pane_count - 1);
                    draw_pane(
                        ui,
                        &mut self.tabs[tab_index].panes[active],
                        &palette,
                        &files,
                        &mut self.thumbs,
                        &mut self.texts,
                        &mut self.folders,
                        &mut self.native,
                        &mut self.player,
                        &ctx,
                        &mut out,
                    );
                } else {
                    let gap = ui.spacing().item_spacing.x;
                    let width = (ui.available_width() - gap) / 2.0;
                    ui.horizontal_top(|ui| {
                        for index in 0..pane_count.min(2) {
                            let active = self.tabs[tab_index].active == index;
                            let response = ui
                                .allocate_ui_with_layout(
                                    Vec2::new(width, ui.available_height()),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(width);
                                        let mut pane_out = PaneOutput::default();
                                        draw_pane(
                                            ui,
                                            &mut self.tabs[tab_index].panes[index],
                                            &palette,
                                            &files,
                                            &mut self.thumbs,
                                            &mut self.texts,
                                            &mut self.folders,
                                            &mut self.native,
                                            &mut self.player,
                                            &ctx,
                                            &mut pane_out,
                                        );
                                        if pane_out.open.is_some()
                                            || pane_out.locate.is_some()
                                            || pane_out.rename.is_some()
                                            || pane_out.context_action.is_some()
                                            || pane_out.path_action.is_some()
                                            || !pane_out.drops.is_empty()
                                        {
                                            out = pane_out;
                                        }
                                        ui.allocate_space(ui.available_size());
                                    },
                                )
                                .response;
                            if active {
                                ui.painter().rect_stroke(
                                    response.rect,
                                    0,
                                    Stroke::new(1.0, palette.divider),
                                    StrokeKind::Inside,
                                );
                            }
                            if response.interact(Sense::click()).clicked() {
                                self.tabs[tab_index].active = index;
                            }
                        }
                    });
                }
                ui.allocate_space(ui.available_size());
                if let Some(path) = out.open
                    && let Err(err) = open::that(&path)
                {
                    self.status = format!("Could not open: {err}");
                }
                if let Some(path) = out.locate {
                    self.pane().locate_pending(&path);
                    self.sync_tab_title();
                }
                if let Some(path) = out.rename {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    self.rename_text = name;
                    self.renaming = Some(path);
                }
                if let Some(sort) = out.sort {
                    self.pane().set_sort(sort);
                    self.jobs.invalidate_pending();
                    self.prefs.files.sort = sort_to(sort.key).into();
                    self.prefs.files.sort_descending = sort.descending;
                    self.mark_dirty();
                }
                if let Some(view) = out.view {
                    self.set_view(view);
                }
                if let Some(path) = out.pin {
                    let text = path.display().to_string();
                    if !self.prefs.places.pins.contains(&text) {
                        self.prefs.places.pins.push(text);
                        self.mark_dirty();
                    }
                }
                if let Some(index) = out.focus_pane {
                    self.tabs[tab_index].active = index;
                }
                if let Some(action) = out.context_action {
                    self.handle_action(action, 1);
                }
                if let Some(status) = out.status {
                    self.status = status;
                }
                if let Some((action, path)) = out.path_action {
                    self.run_path_action(action, &path);
                }
                for drop in out.drops.drain(..) {
                    self.start_internal_drop(drop.sources, drop.dest, drop.copy);
                }
            });
    }

    // ---- dialogs -------------------------------------------------------------------------

    fn draw_dialogs(&mut self, ctx: &egui::Context) {
        self.draw_paste_conflict(ctx);
        self.draw_delete_confirm(ctx);
        self.draw_trash(ctx);
        self.draw_archive(ctx);
        self.draw_compress(ctx);
        self.draw_connect(ctx);
        self.draw_batch_rename(ctx);
        self.draw_properties(ctx);
        self.draw_rename(ctx);
        self.draw_create(ctx);
        self.draw_search(ctx);
        self.draw_palette(ctx);
        self.draw_location(ctx);
        self.draw_settings(ctx);
        self.draw_shortcuts(ctx);
    }

    fn draw_paste_conflict(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(plan) = &self.pending_paste else {
            return;
        };
        let current = plan.conflicts.first().cloned();
        let remaining = plan.conflicts.len();
        let resolved = plan.decisions.len();
        let dest = plan.dest.display().to_string();
        let mut apply_all = plan.apply_all;
        let mut choice: Option<Conflict> = None;
        let mut cancel = false;
        let mut apply_changed = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Items already exist", 500.0, bounds, |ui| {
            ui.label(
                egui::RichText::new("PASTE CONFLICT")
                    .size(9.5)
                    .strong()
                    .color(palette.accent_text),
            );
            ui.add_space(6.0);
            let heading = format!(
                "{} item{} already exists",
                remaining,
                if remaining == 1 { "" } else { "s" }
            );
            ui.label(
                egui::RichText::new(heading)
                    .size(18.0)
                    .strong()
                    .color(palette.text),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("in {dest}"))
                    .size(11.5)
                    .color(palette.muted),
            );
            ui.add_space(16.0);
            let name = current
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let full = current
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            let card_w = ui.available_width();
            let text_max = (card_w - 46.0 - 16.0 - 58.0 - 14.0).max(60.0);
            let name_gal = fit_text(
                ui,
                &name,
                &FontId::proportional(13.0),
                palette.text,
                text_max,
            );
            let path_gal = fit_text(
                ui,
                &full,
                &FontId::proportional(10.5),
                palette.muted,
                text_max,
            );
            dialog_card_paint(ui, &palette, 64.0, |painter, rect| {
                let icon_rect = egui::Rect::from_center_size(
                    Pos2::new(rect.left() + 28.0, rect.center().y),
                    Vec2::new(16.0, 20.0),
                );
                dialog_file_icon(painter, &palette, icon_rect, &name, false);
                painter.galley(
                    Pos2::new(rect.left() + 48.0, rect.top() + 15.0),
                    name_gal,
                    palette.text,
                );
                painter.galley(
                    Pos2::new(rect.left() + 48.0, rect.top() + 37.0),
                    path_gal,
                    palette.muted,
                );
                let badge = egui::Rect::from_min_size(
                    Pos2::new(rect.right() - 16.0 - 58.0, rect.center().y - 11.0),
                    Vec2::new(58.0, 22.0),
                );
                dialog_badge(
                    painter,
                    &palette,
                    badge,
                    &format!("{} of {}", resolved + 1, resolved + remaining),
                    true,
                );
            });
            ui.add_space(14.0);
            ui.label(
                    egui::RichText::new(
                        "Replace merges folders and overwrites matching files. Keep both adds a number.",
                    )
                    .size(11.5)
                    .color(palette.muted),
                );
            ui.add_space(16.0);
            if dialog_checkbox(ui, &palette, &mut apply_all, "Apply to all remaining items") {
                apply_changed = true;
            }
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    84.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Keep both",
                        104.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        choice = Some(Conflict::KeepBoth);
                    }
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Replace",
                        96.0,
                        36.0,
                        DialogButtonKind::Secondary,
                        true,
                    ) {
                        choice = Some(Conflict::Replace);
                    }
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Skip",
                        70.0,
                        36.0,
                        DialogButtonKind::Secondary,
                        true,
                    ) {
                        choice = Some(Conflict::Skip);
                    }
                });
            });
        });
        if apply_changed && let Some(plan) = &mut self.pending_paste {
            plan.apply_all = apply_all;
        }
        if cancel || !open {
            self.pending_paste = None;
            return;
        }
        if let Some(policy) = choice {
            let mut ready: Option<PastePlan> = None;
            if let Some(plan) = &mut self.pending_paste {
                if !plan.conflicts.is_empty() {
                    let target = plan.conflicts.remove(0);
                    plan.decisions.insert(target, policy);
                    if plan.apply_all {
                        for target in plan.conflicts.drain(..) {
                            plan.decisions.insert(target, policy);
                        }
                    }
                }
                if plan.conflicts.is_empty() {
                    ready = self.pending_paste.take();
                }
            }
            if let Some(plan) = ready {
                self.perform_paste(
                    Clipboard {
                        paths: plan.paths,
                        cut: plan.cut,
                    },
                    plan.dest,
                    Conflict::KeepBoth,
                    plan.decisions,
                );
            }
        }
    }

    fn draw_delete_confirm(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(paths) = &self.pending_delete else {
            return;
        };
        let count = paths.len();
        let names: Vec<String> = paths
            .iter()
            .take(4)
            .map(|path| {
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .collect();
        let mut confirm = false;
        let mut cancel = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Delete permanently", 460.0, bounds, |ui| {
            let danger_bg = palette::mix(palette.column, palette.danger, 0.12);
            let danger_border = palette::mix(palette.border, palette.danger, 0.45);
            let danger_icon = palette::mix(palette.danger, palette.text, 0.35);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let (circle, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                let painter = ui.painter();
                painter.circle_filled(circle.center(), 22.0, danger_bg);
                painter.circle_stroke(circle.center(), 22.0, Stroke::new(1.0, danger_border));
                paint_dialog_icon(
                    painter,
                    &palette,
                    egui::Rect::from_center_size(circle.center(), Vec2::splat(20.0)),
                    DialogIcon::Warning,
                    danger_icon,
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.add_space(5.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Delete {count} item{} permanently?",
                            if count == 1 { "" } else { "s" }
                        ))
                        .size(16.5)
                        .strong()
                        .color(palette.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("This action cannot be undone.")
                            .size(11.5)
                            .color(palette.muted),
                    );
                });
            });
            ui.add_space(16.0);
            let visible = names.len() + usize::from(count > names.len());
            let list_h = 12.0 + visible as f32 * 34.0 + 6.0;
            dialog_card_paint(ui, &palette, list_h, |painter, rect| {
                let mut y = rect.top() + 10.0;
                for (i, name) in names.iter().enumerate() {
                    let cy = y + 17.0;
                    let icon_rect = egui::Rect::from_center_size(
                        Pos2::new(rect.left() + 22.0, cy),
                        Vec2::new(15.0, 18.0),
                    );
                    dialog_file_icon(painter, &palette, icon_rect, name, false);
                    painter.text(
                        Pos2::new(rect.left() + 42.0, cy),
                        egui::Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(12.0),
                        palette.text,
                    );
                    if i + 1 < visible {
                        painter.hline(
                            (rect.left() + 14.0)..=(rect.right() - 14.0),
                            y + 34.0,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    y += 34.0;
                }
                if count > names.len() {
                    painter.text(
                        Pos2::new(rect.left() + 42.0, y + 17.0),
                        egui::Align2::LEFT_CENTER,
                        format!("…and {} more", count - names.len()),
                        FontId::proportional(11.5),
                        palette.muted,
                    );
                }
            });
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    88.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Delete permanently",
                        172.0,
                        36.0,
                        DialogButtonKind::Danger,
                        true,
                    ) {
                        confirm = true;
                    }
                });
            });
        });
        if confirm {
            self.confirm_delete();
        } else if cancel || !open {
            self.pending_delete = None;
        }
    }

    fn draw_trash(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(state) = self.trash.as_mut() else {
            return;
        };
        let mut restore: Option<std::ffi::OsString> = None;
        let mut empty_now = false;
        let mut refresh = false;
        let count = state.items.len();
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Trash", 620.0, bounds, |ui| {
            if let Some(error) = &state.error {
                ui.label(egui::RichText::new(error).size(11.5).color(palette.danger));
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    let title = if count == 0 {
                        "Trash is empty".to_string()
                    } else {
                        format!(
                            "{} item{} in Trash",
                            count,
                            if count == 1 { "" } else { "s" }
                        )
                    };
                    ui.label(
                        egui::RichText::new(title)
                            .size(13.0)
                            .strong()
                            .color(palette.text),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        egui::RichText::new("Items stay here until you empty the Trash.")
                            .size(11.0)
                            .color(palette.muted),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Empty Trash",
                        108.0,
                        32.0,
                        DialogButtonKind::Secondary,
                        count > 0,
                    ) {
                        state.confirm_empty = true;
                    }
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Refresh",
                        80.0,
                        32.0,
                        DialogButtonKind::Secondary,
                        true,
                    ) {
                        refresh = true;
                    }
                });
            });
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    if state.items.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 96.0),
                            Sense::hover(),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Trash is empty",
                            FontId::proportional(12.0),
                            palette.muted,
                        );
                    } else {
                        let mut clicked_row: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .max_height(208.0)
                            .auto_shrink([false, false])
                            .id_salt("trash-list")
                            .show(ui, |ui| {
                                for (index, item) in state.items.iter().enumerate() {
                                    let selected = state.selected == Some(index);
                                    let row_h = if selected { 44.0 } else { 40.0 };
                                    let row_w = ui.available_width();
                                    let (rect, response) = ui.allocate_exact_size(
                                        Vec2::new(row_w, row_h),
                                        Sense::click(),
                                    );
                                    let painter = ui.painter();
                                    if selected {
                                        painter.rect_filled(rect, 8.0, palette.accent_soft);
                                        painter.rect_stroke(
                                            rect,
                                            8.0,
                                            Stroke::new(1.0, palette.accent_border),
                                            StrokeKind::Inside,
                                        );
                                        painter.rect_filled(
                                            egui::Rect::from_min_size(
                                                Pos2::new(rect.left(), rect.top() + 7.0),
                                                Vec2::new(3.0, rect.height() - 14.0),
                                            ),
                                            1.5,
                                            palette.accent,
                                        );
                                    } else if response.hovered() {
                                        painter.rect_filled(rect, 8.0, palette.fill_quiet);
                                    }
                                    let ix = rect.left() + if selected { 16.0 } else { 8.0 };
                                    let icon_rect = egui::Rect::from_center_size(
                                        Pos2::new(ix, rect.center().y),
                                        Vec2::new(15.0, 18.0),
                                    );
                                    dialog_file_icon(
                                        painter, &palette, icon_rect, &item.name, false,
                                    );
                                    let tx = ix + 24.0;
                                    let max_w = (rect.right() - tx - 12.0).max(40.0);
                                    let name_gal = fit_text(
                                        ui,
                                        &item.name,
                                        &FontId::proportional(12.5),
                                        palette.text,
                                        max_w,
                                    );
                                    let name_y =
                                        rect.center().y - if selected { 17.0 } else { 16.0 };
                                    painter.galley(Pos2::new(tx, name_y), name_gal, palette.text);
                                    let path_text = item.original_path.display().to_string();
                                    let path_gal = fit_text(
                                        ui,
                                        &path_text,
                                        &FontId::proportional(10.5),
                                        palette.muted,
                                        max_w,
                                    );
                                    painter.galley(
                                        Pos2::new(tx, rect.center().y + 3.0),
                                        path_gal,
                                        palette.muted,
                                    );
                                    if response.on_hover_text(&path_text).clicked() {
                                        clicked_row = Some(index);
                                    }
                                }
                            });
                        if let Some(index) = clicked_row {
                            state.selected = Some(index);
                        }
                    }
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let detail =
                    if let Some(item) = state.selected.and_then(|index| state.items.get(index)) {
                        format!("Original path: {}", item.original_path.display())
                    } else {
                        "Select an item to restore.".to_string()
                    };
                ui.label(egui::RichText::new(detail).size(11.0).color(palette.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_restore = state
                        .selected
                        .and_then(|index| state.items.get(index))
                        .is_some();
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Restore",
                        104.0,
                        34.0,
                        DialogButtonKind::Primary,
                        can_restore,
                    ) && let Some(item) = state.selected.and_then(|i| state.items.get(i))
                    {
                        restore = Some(item.id.clone());
                    }
                });
            });
            if state.confirm_empty {
                ui.add_space(10.0);
                let bg = palette::mix(palette.column, palette.danger, 0.12);
                let border = palette::mix(palette.border, palette.danger, 0.45);
                let danger_icon = palette::mix(palette.danger, palette.text, 0.35);
                egui::Frame::new()
                    .fill(bg)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(10)
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (irect, _) =
                                ui.allocate_exact_size(Vec2::new(18.0, 18.0), Sense::hover());
                            paint_dialog_icon(
                                ui.painter(),
                                &palette,
                                irect,
                                DialogIcon::Warning,
                                danger_icon,
                            );
                            ui.label(
                                egui::RichText::new("Empty Trash permanently?")
                                    .size(13.0)
                                    .strong()
                                    .color(danger_icon),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "This deletes all {} items and cannot be undone.",
                                state.items.len()
                            ))
                            .size(11.5)
                            .color(palette.muted),
                        );
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if dialog_button_size(
                                    ui,
                                    &palette,
                                    "Confirm Empty Trash",
                                    180.0,
                                    34.0,
                                    DialogButtonKind::Danger,
                                    true,
                                ) {
                                    empty_now = true;
                                }
                                if dialog_button_size(
                                    ui,
                                    &palette,
                                    "Cancel",
                                    82.0,
                                    34.0,
                                    DialogButtonKind::Secondary,
                                    true,
                                ) {
                                    state.confirm_empty = false;
                                }
                            });
                        });
                    });
            }
        });
        if let Some(id) = restore {
            match ops::restore_trash_entries(&[id]) {
                Ok(()) => {
                    self.note("Restored item from Trash");
                    self.reload_after_change();
                    self.open_trash();
                }
                Err(err) => {
                    self.note(format!("Restore failed: {err}"));
                }
            }
        }
        if empty_now {
            let ids: Vec<std::ffi::OsString> = self
                .trash
                .as_ref()
                .map(|state| state.items.iter().map(|item| item.id.clone()).collect())
                .unwrap_or_default();
            match ops::purge_trash_entries(&ids) {
                Ok(()) => {
                    self.note("Emptied Trash");
                    self.open_trash();
                }
                Err(err) => self.note(format!("Empty Trash failed: {err}")),
            }
        }
        if refresh {
            self.open_trash();
        }
        if !open {
            self.trash = None;
        }
    }

    fn draw_archive(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let busy = self.archive_rx.is_some();
        let Some(archive) = self.archive.as_mut() else {
            return;
        };
        let mut extract = false;
        let mut cancel = false;
        let total: u64 = archive.entries.iter().map(|entry| entry.size).sum();
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Archive", 620.0, bounds, |ui| {
            let filename = archive
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| archive.path.display().to_string());
            let meta = format!(
                "{} entries  ·  {}",
                archive.entries.len(),
                human_size(total)
            );
            let ext = archive
                .path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_uppercase())
                .filter(|ext| !ext.is_empty())
                .unwrap_or_else(|| "ARCHIVE".to_string());
            let badge_w = if ext.len() <= 4 { 46.0 } else { 64.0 };
            let text_w = (ui.available_width() - 64.0 - 16.0 - badge_w - 12.0).max(60.0);
            let name_gal = fit_text(
                ui,
                &filename,
                &FontId::proportional(13.0),
                palette.text,
                text_w,
            );
            let meta_gal = fit_text(
                ui,
                &meta,
                &FontId::proportional(10.5),
                palette.muted,
                text_w,
            );
            dialog_card_paint(ui, &palette, 64.0, |painter, rect| {
                let icon_box = egui::Rect::from_min_size(
                    Pos2::new(rect.left() + 16.0, rect.top() + 14.0),
                    Vec2::splat(36.0),
                );
                painter.rect_filled(icon_box, 8.0, palette.accent_soft);
                painter.rect_stroke(
                    icon_box,
                    8.0,
                    Stroke::new(1.0, palette.accent_border),
                    StrokeKind::Inside,
                );
                paint_dialog_icon(
                    painter,
                    &palette,
                    egui::Rect::from_center_size(icon_box.center(), Vec2::splat(20.0)),
                    DialogIcon::Archive,
                    palette.accent_text,
                );
                painter.galley(
                    Pos2::new(rect.left() + 64.0, rect.top() + 12.0),
                    name_gal,
                    palette.text,
                );
                painter.galley(
                    Pos2::new(rect.left() + 64.0, rect.top() + 35.0),
                    meta_gal,
                    palette.muted,
                );
                let badge = egui::Rect::from_min_size(
                    Pos2::new(rect.right() - 16.0 - badge_w, rect.center().y - 11.0),
                    Vec2::new(badge_w, 22.0),
                );
                dialog_badge(painter, &palette, badge, &ext, true);
            });
            if let Some(error) = &archive.error {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(error).size(11.5).color(palette.danger));
            }
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    let (head, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.text(
                            Pos2::new(head.left() + 4.0, head.center().y),
                            egui::Align2::LEFT_CENTER,
                            "CONTENTS",
                            FontId::proportional(9.5),
                            palette.muted,
                        );
                        painter.text(
                            Pos2::new(head.right() - 4.0, head.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("{} entries", archive.entries.len()),
                            FontId::proportional(10.0),
                            palette.faint,
                        );
                        painter.hline(
                            (head.left() + 4.0)..=(head.right() - 4.0),
                            head.bottom() - 0.5,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .auto_shrink([false, false])
                        .id_salt("archive-entries")
                        .show(ui, |ui| {
                            for entry in archive.entries.iter().take(500) {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 30.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                let icon_rect = egui::Rect::from_center_size(
                                    Pos2::new(rect.left() + 16.0, rect.center().y),
                                    Vec2::new(15.0, 17.0),
                                );
                                dialog_file_icon(
                                    painter,
                                    &palette,
                                    icon_rect,
                                    &entry.name,
                                    entry.is_dir,
                                );
                                let size = if entry.is_dir {
                                    String::new()
                                } else {
                                    human_size(entry.size)
                                };
                                let size_w = if size.is_empty() { 0.0 } else { 64.0 };
                                let max_w = (rect.width() - 44.0 - size_w - 12.0).max(40.0);
                                let name_gal = fit_text(
                                    ui,
                                    &entry.name,
                                    &FontId::proportional(12.0),
                                    palette.text,
                                    max_w,
                                );
                                painter.galley(
                                    Pos2::new(
                                        rect.left() + 38.0,
                                        rect.center().y - name_gal.size().y / 2.0,
                                    ),
                                    name_gal,
                                    palette.text,
                                );
                                if !size.is_empty() {
                                    painter.text(
                                        Pos2::new(rect.right() - 6.0, rect.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        size,
                                        FontId::proportional(10.5),
                                        palette.faint,
                                    );
                                }
                            }
                            if archive.entries.len() > 500 {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 28.0),
                                    Sense::hover(),
                                );
                                ui.painter().text(
                                    Pos2::new(rect.left() + 38.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    format!("…and {} more", archive.entries.len() - 500),
                                    FontId::proportional(11.0),
                                    palette.muted,
                                );
                            }
                        });
                });
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new("Extract to folder")
                            .size(11.5)
                            .color(palette.muted),
                    );
                    ui.add_space(4.0);
                    let width = ui.available_width();
                    dialog_field(ui, &palette, &mut archive.dest, "", width, 36.0, None);
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("Creates the folder if it does not exist.")
                            .size(10.5)
                            .color(palette.faint),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if dialog_button_size(
                            ui,
                            &palette,
                            "Cancel",
                            78.0,
                            34.0,
                            DialogButtonKind::Secondary,
                            true,
                        ) {
                            cancel = true;
                        }
                        if busy {
                            ui.label(
                                egui::RichText::new("Extracting…")
                                    .size(11.0)
                                    .color(palette.muted),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if dialog_button_size(
                                ui,
                                &palette,
                                "Extract",
                                100.0,
                                34.0,
                                DialogButtonKind::Primary,
                                !busy,
                            ) {
                                extract = true;
                            }
                        });
                    });
                });
        });
        if cancel || !open {
            self.archive = None;
            return;
        }
        if extract {
            let Some(archive) = self.archive.as_ref() else {
                return;
            };
            let path = archive.path.clone();
            let text = archive.dest.clone();
            let cwd = self.pane_ref().path();
            let home = dirs::home_dir();
            match fm_fs::expand_path(&text, &cwd, home.as_deref()) {
                Ok(dest) => self.start_extract(path, dest),
                Err(err) => {
                    if let Some(archive) = &mut self.archive {
                        archive.error = Some(err.to_string());
                    }
                }
            }
        }
    }

    fn draw_compress(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let busy = self.compress_rx.is_some();
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let Some(compress) = self.compress.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let open = dialog_window(ctx, &palette, "Compress", 520.0, bounds, |ui| {
            ui.label(
                egui::RichText::new("Compress selected items")
                    .size(16.5)
                    .strong()
                    .color(palette.text),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "{} item{} into one .zip archive.",
                    compress.sources.len(),
                    if compress.sources.len() == 1 { "" } else { "s" }
                ))
                .size(11.5)
                .color(palette.muted),
            );
            ui.add_space(14.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    let (head, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.text(
                            Pos2::new(head.left() + 4.0, head.center().y),
                            egui::Align2::LEFT_CENTER,
                            "ITEMS",
                            FontId::proportional(9.5),
                            palette.muted,
                        );
                        painter.text(
                            Pos2::new(head.right() - 4.0, head.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("{} selected", compress.sources.len()),
                            FontId::proportional(10.0),
                            palette.faint,
                        );
                        painter.hline(
                            (head.left() + 4.0)..=(head.right() - 4.0),
                            head.bottom() - 0.5,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .auto_shrink([false, false])
                        .id_salt("compress-items")
                        .show(ui, |ui| {
                            for source in compress.sources.iter().take(200) {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 28.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                let icon_rect = egui::Rect::from_center_size(
                                    Pos2::new(rect.left() + 16.0, rect.center().y),
                                    Vec2::new(15.0, 17.0),
                                );
                                dialog_file_icon(
                                    painter,
                                    &palette,
                                    icon_rect,
                                    source.to_string_lossy().as_ref(),
                                    source.is_dir(),
                                );
                                let name = source
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| source.display().to_string());
                                let name_gal = fit_text(
                                    ui,
                                    &name,
                                    &FontId::proportional(12.0),
                                    palette.text,
                                    (rect.width() - 44.0).max(40.0),
                                );
                                painter.galley(
                                    Pos2::new(
                                        rect.left() + 38.0,
                                        rect.center().y - name_gal.size().y / 2.0,
                                    ),
                                    name_gal,
                                    palette.text,
                                );
                            }
                            if compress.sources.len() > 200 {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 26.0),
                                    Sense::hover(),
                                );
                                ui.painter().text(
                                    Pos2::new(rect.left() + 38.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    format!("…and {} more", compress.sources.len() - 200),
                                    FontId::proportional(11.0),
                                    palette.muted,
                                );
                            }
                        });
                });
            if let Some(error) = &compress.error {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(error).size(11.5).color(palette.danger));
            }
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new("Archive name")
                            .size(11.5)
                            .color(palette.muted),
                    );
                    ui.add_space(4.0);
                    let width = ui.available_width();
                    dialog_field(
                        ui,
                        &palette,
                        &mut compress.name,
                        "Archive.zip",
                        width,
                        36.0,
                        None,
                    );
                    if ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    ui.add_space(8.0);
                    let target = compress.folder.join(compress.name.trim());
                    ui.label(
                        egui::RichText::new(format!("Saves to {}", target.display()))
                            .size(10.5)
                            .color(palette.faint),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if dialog_button_size(
                            ui,
                            &palette,
                            "Cancel",
                            84.0,
                            36.0,
                            DialogButtonKind::Secondary,
                            true,
                        ) {
                            cancel = true;
                        }
                        if busy {
                            ui.label(
                                egui::RichText::new("Compressing…")
                                    .size(11.0)
                                    .color(palette.muted),
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let enabled = !busy && !compress.name.trim().is_empty();
                            if dialog_button_size(
                                ui,
                                &palette,
                                "Compress",
                                104.0,
                                36.0,
                                DialogButtonKind::Primary,
                                enabled,
                            ) {
                                submit = true;
                            }
                        });
                    });
                });
        });
        if cancel || !open {
            if !busy {
                self.compress = None;
            }
            return;
        }
        if submit && !busy {
            let Some(compress) = self.compress.as_ref() else {
                return;
            };
            let folder = compress.folder.clone();
            let sources = compress.sources.clone();
            let mut name = compress.name.trim().to_string();
            if name.is_empty() {
                return;
            }
            if name.contains('/') || name.contains('\\') {
                if let Some(compress) = &mut self.compress {
                    compress.error = Some("The name can not contain a path separator".to_string());
                }
                return;
            }
            if !name.to_ascii_lowercase().ends_with(".zip") {
                name.push_str(".zip");
            }
            let dest = ops::unique_path(&folder, &name);
            if let Some(compress) = &mut self.compress {
                compress.error = None;
            }
            self.start_compress_task(sources, dest);
        }
    }

    fn draw_connect(&mut self, ctx: &egui::Context) {
        if !self.connect_open {
            return;
        }
        let palette = self.library.palette;
        let mut submit = false;
        let mut cancel = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Connect to Server", 480.0, bounds, |ui| {
            ui.label(
                egui::RichText::new("Connect to network storage")
                    .size(16.5)
                    .strong()
                    .color(palette.text),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Enter an SMB or SFTP address, or a mounted folder path.")
                    .size(11.5)
                    .color(palette.muted),
            );
            ui.add_space(20.0);
            let width = ui.available_width();
            dialog_field(
                ui,
                &palette,
                &mut self.connect_text,
                "smb://host/share",
                width,
                40.0,
                Some(DialogIcon::Globe),
            );
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                submit = true;
            }
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("Examples: smb://host/share  ·  sftp://user@host/path")
                    .size(10.5)
                    .color(palette.faint),
            );
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    84.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                if self.connect_busy {
                    ui.label(
                        egui::RichText::new("Connecting…")
                            .size(11.0)
                            .color(palette.muted),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let enabled = !self.connect_busy && !self.connect_text.trim().is_empty();
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Connect",
                        104.0,
                        36.0,
                        DialogButtonKind::Primary,
                        enabled,
                    ) {
                        submit = true;
                    }
                });
            });
        });
        if submit && !self.connect_busy {
            let target = self.connect_text.clone();
            self.start_connect_target(target);
        }
        if cancel || !open {
            self.connect_open = false;
        }
    }

    fn start_batch_rename(&mut self) {
        let paths = self.selected_paths();
        if paths.is_empty() {
            self.note("Select files to rename");
            return;
        }
        self.batch_rename = Some(BatchRenameState {
            paths,
            find: String::new(),
            replace: String::new(),
            prefix: String::new(),
            suffix: String::new(),
            error: None,
        });
    }

    fn apply_batch_rename(&mut self) {
        let Some(state) = self.batch_rename.clone() else {
            return;
        };
        let names = batch_names(&state);
        let mut steps: Vec<UndoStep> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for (path, new_name) in names {
            let current = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if current == new_name {
                continue;
            }
            match ops::rename_to(&path, &new_name) {
                Ok(target) => steps.push(UndoStep::Move {
                    from: target,
                    to: path,
                }),
                Err(err) => errors.push(format!("{current}: {err}")),
            }
        }
        if !steps.is_empty() {
            self.undo.push(steps);
            self.reload_after_change();
        }
        if errors.is_empty() {
            self.batch_rename = None;
            self.note("Renamed selected items");
        } else if let Some(rename) = &mut self.batch_rename {
            rename.error = Some(errors.join("; "));
        }
    }

    fn draw_batch_rename(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(state) = self.batch_rename.as_mut() else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let names = batch_names(state);
        let count = state.paths.len();
        let parent = state
            .paths
            .first()
            .and_then(|path| path.parent())
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Batch Rename", 640.0, bounds, |ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{} item{} selected",
                    count,
                    if count == 1 { "" } else { "s" }
                ))
                .size(13.0)
                .strong()
                .color(palette.text),
            );
            if !parent.is_empty() {
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(format!("in {parent}"))
                        .size(11.0)
                        .color(palette.muted),
                );
            }
            ui.add_space(12.0);
            dialog_card(ui, &palette, |ui| {
                ui.label(
                    egui::RichText::new("Rename rules")
                        .size(13.5)
                        .strong()
                        .color(palette.text),
                );
                ui.add_space(10.0);
                let col_w = ((ui.available_width() - 16.0) / 2.0).floor();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(egui::RichText::new("Find").size(10.5).color(palette.muted));
                        ui.add_space(4.0);
                        dialog_field(ui, &palette, &mut state.find, "", col_w, 34.0, None);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(
                            egui::RichText::new("Replace with")
                                .size(10.5)
                                .color(palette.muted),
                        );
                        ui.add_space(4.0);
                        dialog_field(
                            ui,
                            &palette,
                            &mut state.replace,
                            "Nothing",
                            col_w,
                            34.0,
                            None,
                        );
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(
                            egui::RichText::new("Prefix")
                                .size(10.5)
                                .color(palette.muted),
                        );
                        ui.add_space(4.0);
                        dialog_field(ui, &palette, &mut state.prefix, "", col_w, 34.0, None);
                    });
                    ui.vertical(|ui| {
                        ui.set_width(col_w);
                        ui.label(
                            egui::RichText::new("Suffix (before extension)")
                                .size(10.5)
                                .color(palette.muted),
                        );
                        ui.add_space(4.0);
                        dialog_field(ui, &palette, &mut state.suffix, "", col_w, 34.0, None);
                    });
                });
            });
            if let Some(error) = &state.error {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(error).size(11.5).color(palette.danger));
            }
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    let (head, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.text(
                            Pos2::new(head.left(), head.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Preview",
                            FontId::proportional(13.5),
                            palette.text,
                        );
                        painter.text(
                            Pos2::new(head.right(), head.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("{} items", names.len()),
                            FontId::proportional(10.5),
                            palette.muted,
                        );
                        painter.hline(
                            head.x_range(),
                            head.bottom() - 0.5,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(170.0)
                        .auto_shrink([false, false])
                        .id_salt("batch-rename-preview")
                        .show(ui, |ui| {
                            for (path, new_name) in names.iter().take(200) {
                                let old = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 28.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                let old_w = (rect.width() * 0.45).max(80.0);
                                let old_gal = fit_text(
                                    ui,
                                    &old,
                                    &FontId::proportional(11.5),
                                    palette.muted,
                                    old_w,
                                );
                                painter.galley(
                                    Pos2::new(
                                        rect.left(),
                                        rect.center().y - old_gal.size().y / 2.0,
                                    ),
                                    old_gal,
                                    palette.muted,
                                );
                                let arrow_x = rect.left() + old_w + 18.0;
                                painter.text(
                                    Pos2::new(arrow_x, rect.center().y),
                                    egui::Align2::CENTER_CENTER,
                                    "→",
                                    FontId::proportional(12.0),
                                    palette.accent,
                                );
                                let new_x = arrow_x + 24.0;
                                let new_gal = fit_text(
                                    ui,
                                    new_name,
                                    &FontId::proportional(11.5),
                                    palette.text,
                                    (rect.right() - new_x).max(40.0),
                                );
                                painter.galley(
                                    Pos2::new(new_x, rect.center().y - new_gal.size().y / 2.0),
                                    new_gal,
                                    palette.text,
                                );
                            }
                            if names.len() > 200 {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 28.0),
                                    Sense::hover(),
                                );
                                ui.painter().text(
                                    Pos2::new(rect.left(), rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    format!("…and {} more", names.len() - 200),
                                    FontId::proportional(11.0),
                                    palette.muted,
                                );
                            }
                        });
                });
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    84.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Rename",
                        108.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        apply = true;
                    }
                });
            });
        });
        if cancel || !open {
            self.batch_rename = None;
        } else if apply {
            self.apply_batch_rename();
        }
    }

    fn open_properties(&mut self) {
        let Some(entry) = self.pane_ref().focused().cursor_entry().cloned() else {
            return;
        };
        let path = entry.path.clone();
        match read_properties(&path) {
            Ok(info) => {
                let read_only = std::fs::metadata(&path)
                    .map(|meta| meta.permissions().readonly())
                    .unwrap_or(false);
                let mode_text = info
                    .mode
                    .map(|mode| format!("{:o}", mode & 0o777))
                    .unwrap_or_default();
                let is_dir = std::fs::symlink_metadata(&path)
                    .map(|meta| meta.file_type().is_dir())
                    .unwrap_or(false);
                let folder_size_rx = if is_dir {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = self.ctx.clone();
                    let probe = path.clone();
                    std::thread::spawn(move || {
                        let (bytes, complete) = folder_size(&probe);
                        let _ = tx.send((bytes, complete));
                        ctx.request_repaint();
                    });
                    Some(rx)
                } else {
                    None
                };
                self.properties = Some(PropertiesState {
                    path,
                    info,
                    read_only,
                    mode_text,
                    error: None,
                    message: None,
                    folder_size_rx,
                    folder_size_partial: false,
                });
            }
            Err(err) => self.note(format!("Properties failed: {err}")),
        }
    }

    fn apply_properties(&mut self) {
        let Some(state) = self.properties.as_mut() else {
            return;
        };
        let path = state.path.clone();
        let mut result: Result<(), String> = Ok(());
        #[cfg(unix)]
        if let Ok(mode) = u32::from_str_radix(state.mode_text.trim(), 8) {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(mode & 0o7777);
            if let Err(err) = std::fs::set_permissions(&path, permissions) {
                result = Err(err.to_string());
            }
        }
        if result.is_ok()
            && let Ok(meta) = std::fs::metadata(&path)
        {
            let mut permissions = meta.permissions();
            if permissions.readonly() != state.read_only {
                permissions.set_readonly(state.read_only);
                if let Err(err) = std::fs::set_permissions(&path, permissions) {
                    result = Err(err.to_string());
                }
            }
        }
        match result {
            Ok(()) => {
                if let Ok(mut info) = read_properties(&path) {
                    if info.size.is_none() {
                        info.size = state.info.size;
                    }
                    state.info = info.clone();
                    state.mode_text = info
                        .mode
                        .map(|mode| format!("{:o}", mode & 0o777))
                        .unwrap_or_default();
                }
                state.error = None;
                state.message = Some("Permissions saved".to_string());
                self.reload_after_change();
                self.note("Properties saved");
            }
            Err(err) => {
                state.error = Some(err);
                state.message = None;
            }
        }
    }

    fn draw_properties(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(state) = self.properties.as_mut() else {
            return;
        };
        let mut apply = false;
        let received = state.folder_size_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(result) = received {
            match result {
                Ok((bytes, complete)) => {
                    state.info.size = Some(bytes);
                    state.folder_size_partial = !complete;
                    state.folder_size_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    state.folder_size_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let size_text = if let Some(size) = state.info.size {
            if state.folder_size_partial {
                format!("{} (partial)", human_size(size))
            } else {
                human_size(size)
            }
        } else if state.folder_size_rx.is_some() {
            "Calculating…".to_string()
        } else {
            "Folder".to_string()
        };
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let is_folder = state.info.kind == "Folder";
        let display_name = state
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| state.path.display().to_string());
        let path_text = state.path.display().to_string();
        let mut rows: Vec<(&str, String)> = vec![
            ("Kind", state.info.kind.clone()),
            ("Size", size_text.clone()),
            ("Modified", time_label(state.info.modified)),
            ("Created", time_label(state.info.created)),
            ("Accessed", time_label(state.info.accessed)),
            ("Permissions", state.info.permission_text.clone()),
        ];
        if let Some(target) = &state.info.link_target {
            rows.push(("Link target", target.display().to_string()));
        }
        let open = dialog_window(ctx, &palette, "Properties", 580.0, bounds, |ui| {
            let badge_label = if is_folder {
                "FOLDER".to_string()
            } else {
                state
                    .path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.to_ascii_uppercase())
                    .filter(|ext| !ext.is_empty())
                    .unwrap_or_else(|| "FILE".to_string())
            };
            let badge_w = if badge_label.len() <= 4 { 50.0 } else { 64.0 };
            let text_w = (ui.available_width() - 56.0 - 16.0 - badge_w - 12.0).max(60.0);
            let name_gal = fit_text(
                ui,
                &display_name,
                &FontId::proportional(13.5),
                palette.text,
                text_w,
            );
            let path_gal = fit_text(
                ui,
                &path_text,
                &FontId::proportional(10.5),
                palette.muted,
                text_w,
            );
            dialog_card_paint(ui, &palette, 72.0, |painter, rect| {
                let icon_rect = egui::Rect::from_center_size(
                    Pos2::new(rect.left() + 28.0, rect.center().y),
                    Vec2::new(18.0, 22.0),
                );
                dialog_file_icon(painter, &palette, icon_rect, &display_name, is_folder);
                painter.galley(
                    Pos2::new(rect.left() + 56.0, rect.top() + 16.0),
                    name_gal,
                    palette.text,
                );
                painter.galley(
                    Pos2::new(rect.left() + 56.0, rect.top() + 39.0),
                    path_gal,
                    palette.muted,
                );
                let badge = egui::Rect::from_min_size(
                    Pos2::new(rect.right() - 16.0 - badge_w, rect.center().y - 11.0),
                    Vec2::new(badge_w, 22.0),
                );
                dialog_badge(painter, &palette, badge, &badge_label, true);
            });
            ui.add_space(12.0);
            dialog_card(ui, &palette, |ui| {
                ui.label(
                    egui::RichText::new("Details")
                        .size(13.5)
                        .strong()
                        .color(palette.text),
                );
                ui.add_space(8.0);
                for (label, value) in &rows {
                    let (row, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::hover());
                    let painter = ui.painter();
                    painter.text(
                        Pos2::new(row.left(), row.center().y),
                        egui::Align2::LEFT_CENTER,
                        *label,
                        FontId::proportional(11.5),
                        palette.muted,
                    );
                    let value_gal = fit_text(
                        ui,
                        value,
                        &FontId::proportional(11.5),
                        palette.text,
                        (row.width() - 120.0).max(60.0),
                    );
                    painter.galley(
                        Pos2::new(
                            row.right() - value_gal.size().x,
                            row.center().y - value_gal.size().y / 2.0,
                        ),
                        value_gal,
                        palette.text,
                    );
                }
            });
            ui.add_space(12.0);
            dialog_card(ui, &palette, |ui| {
                ui.label(
                    egui::RichText::new("Permissions")
                        .size(13.5)
                        .strong()
                        .color(palette.text),
                );
                ui.add_space(8.0);
                dialog_toggle_row(ui, &palette, "Read-only", &mut state.read_only);
                ui.add_space(6.0);
                #[cfg(unix)]
                {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(
                            egui::RichText::new("Mode (octal)")
                                .size(11.5)
                                .color(palette.muted),
                        );
                        dialog_field(ui, &palette, &mut state.mode_text, "", 84.0, 32.0, None);
                        ui.label(
                            egui::RichText::new("Unix permission bits")
                                .size(10.5)
                                .color(palette.faint),
                        );
                    });
                }
                if let Some(error) = &state.error {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(error).size(11.0).color(palette.danger));
                }
                if let Some(message) = &state.message {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(message).size(11.0).color(palette.green));
                }
                ui.add_space(12.0);
                if dialog_button_size(
                    ui,
                    &palette,
                    "Apply permissions",
                    164.0,
                    34.0,
                    DialogButtonKind::Primary,
                    true,
                ) {
                    apply = true;
                }
            });
        });
        if apply {
            self.apply_properties();
        }
        if !open {
            self.properties = None;
        }
    }

    fn open_new_window(&mut self) {
        let path = self.pane_ref().path();
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                self.note(format!("Could not open a window: {err}"));
                return;
            }
        };
        match std::process::Command::new(exe).arg(&path).spawn() {
            Ok(_) => self.note(format!("Opened new window at {}", path.display())),
            Err(err) => self.note(format!("Could not open a window: {err}")),
        }
    }

    fn draw_rename(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(path) = self.renaming.clone() else {
            return;
        };
        let mut commit = false;
        let mut cancel = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Rename", 460.0, bounds, |ui| {
            let path_text = path.display().to_string();
            ui.label(
                egui::RichText::new(path_text)
                    .size(11.0)
                    .color(palette.muted),
            );
            ui.add_space(20.0);
            ui.label(
                egui::RichText::new("New name")
                    .size(11.5)
                    .color(palette.text),
            );
            ui.add_space(4.0);
            let width = ui.available_width();
            let response = dialog_field(ui, &palette, &mut self.rename_text, "", width, 38.0, None);
            response.request_focus();
            if ui.input(|i| i.key_pressed(Key::Enter)) && !response.changed() {
                commit = true;
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Press Enter to rename.")
                    .size(10.5)
                    .color(palette.faint),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    84.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Rename",
                        100.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        commit = true;
                    }
                });
            });
        });
        if commit {
            self.commit_rename();
        } else if cancel || !open {
            self.renaming = None;
        }
    }

    fn draw_create(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let Some(folder) = self.creating else {
            return;
        };
        let mut commit = false;
        let mut cancel = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let title = if folder { "New Folder" } else { "New File" };
        let label = if folder { "Folder name" } else { "File name" };
        let helper = if folder {
            "Creates the folder in the current directory."
        } else {
            "Creates the file in the current directory."
        };
        let open = dialog_window(ctx, &palette, title, 440.0, bounds, |ui| {
            ui.label(egui::RichText::new(label).size(11.5).color(palette.text));
            ui.add_space(4.0);
            let width = ui.available_width();
            let response = dialog_field(ui, &palette, &mut self.new_name, "", width, 38.0, None);
            response.request_focus();
            if ui.input(|i| i.key_pressed(Key::Enter)) && !response.changed() {
                commit = true;
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new(helper).size(11.0).color(palette.muted));
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_button_size(
                    ui,
                    &palette,
                    "Cancel",
                    84.0,
                    36.0,
                    DialogButtonKind::Secondary,
                    true,
                ) {
                    cancel = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Create",
                        100.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        commit = true;
                    }
                });
            });
        });
        if commit {
            self.commit_create();
        } else if cancel || !open {
            self.creating = None;
        }
    }

    fn draw_search(&mut self, ctx: &egui::Context) {
        if self.search.is_none() {
            return;
        }
        let palette = self.library.palette;
        let mut open_hit: Option<PathBuf> = None;
        let mut run = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Find Files", 640.0, bounds, |ui| {
            let Some(search) = &mut self.search else {
                return;
            };
            let width = ui.available_width();
            let response = dialog_field(
                ui,
                &palette,
                &mut search.query,
                "Search files or folders",
                width,
                40.0,
                Some(DialogIcon::Search),
            );
            response.request_focus();
            if response.changed() {
                run = true;
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                if let Some(hit) = search.hits.get(search.selected) {
                    open_hit = Some(hit.path.clone());
                } else {
                    run = true;
                }
            }
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                search.selected = (search.selected + 1).min(search.hits.len().saturating_sub(1));
            }
            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                search.selected = search.selected.saturating_sub(1);
            }
            ui.add_space(10.0);
            let mut clear = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if dialog_checkbox(ui, &palette, &mut search.contents, "Search file contents") {
                    run = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Clear",
                        80.0,
                        30.0,
                        DialogButtonKind::Secondary,
                        !search.query.is_empty() || !search.hits.is_empty(),
                    ) {
                        clear = true;
                    }
                });
            });
            if clear {
                search.query.clear();
                search.hits.clear();
                search.selected = 0;
                search.running = false;
                run = true;
            }
            ui.add_space(10.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    let (head, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.text(
                            Pos2::new(head.left() + 4.0, head.center().y),
                            egui::Align2::LEFT_CENTER,
                            "RESULTS",
                            FontId::proportional(9.5),
                            palette.muted,
                        );
                        let count_text = if search.running {
                            "Searching…".to_string()
                        } else {
                            format!("{} hits", search.hits.len())
                        };
                        painter.text(
                            Pos2::new(head.right() - 4.0, head.center().y),
                            egui::Align2::RIGHT_CENTER,
                            count_text,
                            FontId::proportional(10.5),
                            palette.faint,
                        );
                        painter.hline(
                            (head.left() + 4.0)..=(head.right() - 4.0),
                            head.bottom() - 0.5,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    ui.add_space(4.0);
                    if search.hits.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 80.0),
                            Sense::hover(),
                        );
                        let message = if search.running {
                            "Searching…"
                        } else if search.query.trim().is_empty() {
                            "Type a name or phrase to search."
                        } else {
                            "No matching files."
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            message,
                            FontId::proportional(11.5),
                            palette.muted,
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .auto_shrink([false, false])
                            .id_salt("find-results")
                            .show(ui, |ui| {
                                for (index, hit) in search.hits.iter().enumerate() {
                                    let selected = index == search.selected;
                                    let name = hit
                                        .path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    let parent = hit
                                        .path
                                        .parent()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_default();
                                    let row_h = if hit.snippet.is_some() { 54.0 } else { 42.0 };
                                    let (rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), row_h),
                                        Sense::click(),
                                    );
                                    let painter = ui.painter();
                                    if selected {
                                        painter.rect_filled(rect, 8.0, palette.accent_soft);
                                        painter.rect_stroke(
                                            rect,
                                            8.0,
                                            Stroke::new(1.0, palette.accent_border),
                                            StrokeKind::Inside,
                                        );
                                        painter.rect_filled(
                                            egui::Rect::from_min_size(
                                                Pos2::new(rect.left(), rect.top() + 7.0),
                                                Vec2::new(3.0, rect.height() - 14.0),
                                            ),
                                            1.5,
                                            palette.accent,
                                        );
                                    } else if row_resp.hovered() {
                                        painter.rect_filled(rect, 8.0, palette.fill_quiet);
                                    }
                                    let ix = rect.left() + if selected { 20.0 } else { 8.0 };
                                    let icon_rect = egui::Rect::from_center_size(
                                        Pos2::new(ix, rect.center().y),
                                        Vec2::new(15.0, 18.0),
                                    );
                                    dialog_file_icon(
                                        painter,
                                        &palette,
                                        icon_rect,
                                        &name,
                                        hit.path.is_dir(),
                                    );
                                    let tx = ix + 24.0;
                                    let max_w = (rect.right() - tx - 12.0).max(40.0);
                                    let name_color = palette.text;
                                    let name_gal = fit_text(
                                        ui,
                                        &name,
                                        &FontId::proportional(12.5),
                                        name_color,
                                        max_w,
                                    );
                                    painter.galley(
                                        Pos2::new(tx, rect.top() + 6.0),
                                        name_gal,
                                        name_color,
                                    );
                                    let parent_gal = fit_text(
                                        ui,
                                        &parent,
                                        &FontId::proportional(10.5),
                                        palette.muted,
                                        max_w,
                                    );
                                    painter.galley(
                                        Pos2::new(tx, rect.top() + 23.0),
                                        parent_gal,
                                        palette.muted,
                                    );
                                    if let Some(snippet) = &hit.snippet {
                                        let snippet_gal = fit_text(
                                            ui,
                                            snippet,
                                            &FontId::proportional(10.0),
                                            palette.faint,
                                            max_w,
                                        );
                                        painter.galley(
                                            Pos2::new(tx, rect.top() + 38.0),
                                            snippet_gal,
                                            palette.faint,
                                        );
                                    }
                                    if row_resp.clicked() {
                                        open_hit = Some(hit.path.clone());
                                    }
                                }
                            });
                    }
                });
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("↑↓ Navigate   ·   Enter Open   ·   Esc Close")
                    .size(11.0)
                    .color(palette.muted),
            );
        });
        if run {
            self.run_search();
        }
        if let Some(path) = open_hit {
            self.open_hit(&path);
        }
        if !open {
            self.search = None;
        }
    }

    fn draw_palette(&mut self, ctx: &egui::Context) {
        if !self.palette_open {
            return;
        }
        let palette = self.library.palette;
        let mut chosen: Option<Action> = None;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Commands", 540.0, bounds, |ui| {
            let width = ui.available_width();
            let response = dialog_field(
                ui,
                &palette,
                &mut self.palette_query,
                "Search commands",
                width,
                40.0,
                Some(DialogIcon::Search),
            );
            response.request_focus();
            if response.changed() {
                self.palette_selected = 0;
            }
            let needle = self.palette_query.to_lowercase();
            let entries: Vec<_> = COMMANDS
                .iter()
                .filter(|command| {
                    needle.is_empty() || command.label.to_lowercase().contains(&needle)
                })
                .map(|command| (command, self.dispatcher.hint(command.action)))
                .collect();
            if entries.is_empty() {
                self.palette_selected = 0;
            } else if self.palette_selected >= entries.len() {
                self.palette_selected = entries.len() - 1;
            }
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) && !entries.is_empty() {
                self.palette_selected = (self.palette_selected + 1).min(entries.len() - 1);
            }
            if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                self.palette_selected = self.palette_selected.saturating_sub(1);
            }
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                chosen = entries
                    .get(self.palette_selected)
                    .map(|(command, _)| command.action);
            }
            let selected_idx = self.palette_selected;
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    if entries.is_empty() {
                        let (rect, _) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 72.0),
                            Sense::hover(),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "No matching commands",
                            FontId::proportional(11.5),
                            palette.muted,
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(372.0)
                            .auto_shrink([false, false])
                            .id_salt("palette")
                            .show(ui, |ui| {
                                for (idx, (command, hint)) in entries.iter().enumerate() {
                                    let selected = idx == selected_idx;
                                    let (rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), 34.0),
                                        Sense::click(),
                                    );
                                    let painter = ui.painter();
                                    if selected {
                                        painter.rect_filled(rect, 8.0, palette.accent_soft);
                                        painter.rect_stroke(
                                            rect,
                                            8.0,
                                            Stroke::new(1.0, palette.accent_border),
                                            StrokeKind::Inside,
                                        );
                                        painter.rect_filled(
                                            egui::Rect::from_min_size(
                                                Pos2::new(rect.left(), rect.top() + 7.0),
                                                Vec2::new(3.0, rect.height() - 14.0),
                                            ),
                                            1.5,
                                            palette.accent,
                                        );
                                    } else if row_resp.hovered() {
                                        painter.rect_filled(rect, 8.0, palette.fill_quiet);
                                    }
                                    let color = if selected {
                                        palette.accent_text
                                    } else {
                                        palette.text
                                    };
                                    let label_x = rect.left() + if selected { 22.0 } else { 12.0 };
                                    painter.text(
                                        Pos2::new(label_x, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        command.label,
                                        FontId::proportional(12.0),
                                        color,
                                    );
                                    if !hint.is_empty() {
                                        let hint_gal = painter.layout_no_wrap(
                                            hint.clone(),
                                            FontId::proportional(9.5),
                                            palette.muted,
                                        );
                                        let kw = (hint_gal.size().x + 16.0).max(26.0);
                                        let key_rect = egui::Rect::from_min_size(
                                            Pos2::new(
                                                rect.right() - 12.0 - kw,
                                                rect.center().y - 11.0,
                                            ),
                                            Vec2::new(kw, 22.0),
                                        );
                                        paint_keycap(painter, &palette, hint, key_rect, 9.5);
                                    }
                                    if row_resp.clicked() {
                                        chosen = Some(command.action);
                                    }
                                }
                            });
                    }
                });
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("↑↓ Select   ·   Enter Run   ·   Esc Close")
                    .size(11.0)
                    .color(palette.muted),
            );
        });
        if let Some(action) = chosen {
            self.handle_action(action, 1);
            self.palette_open = false;
        }
        if !open {
            self.palette_open = false;
        }
    }

    fn draw_location(&mut self, ctx: &egui::Context) {
        if !self.location_open {
            return;
        }
        let palette = self.library.palette;
        let mut go = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Go to Path", 520.0, bounds, |ui| {
            ui.label(
                egui::RichText::new("Path or folder")
                    .size(11.5)
                    .color(palette.text),
            );
            ui.add_space(4.0);
            let width = ui.available_width();
            let response = dialog_field(
                ui,
                &palette,
                &mut self.location_text,
                "~/Documents/Projects",
                width,
                40.0,
                Some(DialogIcon::Folder),
            );
            response.request_focus();
            if ui.input(|i| i.key_pressed(Key::Enter)) && !response.changed() {
                go = true;
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Paths and ~ are supported. Press Enter to go.")
                    .size(11.0)
                    .color(palette.muted),
            );
            if let Some(error) = &self.location_error {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(error).size(11.0).color(palette.danger));
            }
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Go",
                        96.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        go = true;
                    }
                });
            });
        });
        if go {
            let cwd = self.pane_ref().path();
            let home = dirs::home_dir();
            match fm_fs::expand_path(&self.location_text, &cwd, home.as_deref()) {
                Ok(path) if path.is_dir() || path.is_file() => {
                    self.pane().locate_pending(&path);
                    self.sync_tab_title();
                    self.location_error = None;
                    self.location_open = false;
                }
                Ok(path) => {
                    self.location_error = Some(format!("Not found: {}", path.display()));
                }
                Err(err) => self.location_error = Some(err.to_string()),
            }
        }
        if !open {
            self.location_open = false;
            self.location_error = None;
        }
    }

    fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let palette = self.library.palette;
        let mut import = false;
        let mut page = self.settings_page;
        let content_h = (ctx.content_rect().height() - 180.0).clamp(420.0, 600.0);
        egui::Window::new("Settings")
            .open(&mut open)
            .constrain_to(dialog_bounds(ctx, self.drawn_titlebar))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(580.0, 650.0))
            .min_width(540.0)
            .max_width(580.0)
            .show(ctx, |ui| {
                let body = ui.available_rect_before_wrap();
                let side_rect = egui::Rect::from_min_size(body.min, Vec2::new(156.0, content_h));
                ui.painter().rect_filled(side_rect, 0.0, palette.sidebar);
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        Pos2::new(side_rect.right(), body.top()),
                        Vec2::new(1.0, content_h),
                    ),
                    0.0,
                    palette.divider,
                );
                let mut side_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(side_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                side_ui.set_clip_rect(side_rect);
                draw_settings_sidebar(&mut side_ui, &palette, side_rect, &mut page);
                let content_rect = egui::Rect::from_min_size(
                    Pos2::new(body.left() + 176.0, body.top()),
                    Vec2::new(384.0, content_h),
                );
                let mut content_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(content_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                content_ui.set_clip_rect(body);
                egui::ScrollArea::vertical()
                    .max_width(384.0)
                    .max_height(content_h)
                    .id_salt("settings-scroll")
                    .auto_shrink([false, false])
                    .show(&mut content_ui, |ui| {
                        ui.set_width(384.0);
                        ui.add_space(16.0);
                        ui.label(
                            egui::RichText::new(page.label())
                                .size(20.0)
                                .strong()
                                .color(palette.text),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new(page.description())
                                .size(11.5)
                                .color(palette.muted),
                        );
                        ui.add_space(14.0);
                        match page {
                                SettingsPage::General => {
                                    let drawn = self.prefs.appearance.drawn_titlebar();
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Titlebar",
                                            Some("Pick app-drawn controls or the system titlebar."),
                                        );
                                        let mut choice: Option<bool> = None;
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 10.0;
                                            let tile_w =
                                                ((ui.available_width() - 10.0) / 2.0).floor();
                                            if settings_titlebar_tile(
                                                ui, &palette, tile_w, drawn, true,
                                            ) {
                                                choice = Some(true);
                                            }
                                            if settings_titlebar_tile(
                                                ui, &palette, tile_w, !drawn, false,
                                            ) {
                                                choice = Some(false);
                                            }
                                        });
                                        if let Some(drawn) = choice {
                                            self.set_drawn_titlebar(drawn, ctx);
                                        }
                                        ui.add_space(10.0);
                                        let note = if cfg!(target_os = "macos") {
                                            "Drawn keeps tabs in the titlebar area. On macOS, changes apply after restart."
                                        } else {
                                            "Drawn uses app-drawn window buttons. System uses the native titlebar."
                                        };
                                        ui.label(
                                            egui::RichText::new(note)
                                                .size(11.0)
                                                .color(palette.muted),
                                        );
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Layout",
                                            Some("Row density, text size and spacing."),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Row density")
                                                    .size(12.0)
                                                    .color(palette.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let active = usize::from(
                                                        self.prefs.appearance.compact,
                                                    );
                                                    if let Some(idx) = settings_segmented(
                                                        ui,
                                                        &palette,
                                                        &["Comfortable", "Compact"],
                                                        active,
                                                        160.0,
                                                    ) {
                                                        self.prefs.appearance.compact = idx == 1;
                                                        self.library.set_size(
                                                            self.prefs.appearance.size(),
                                                        );
                                                        self.mark_dirty();
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(8.0);
                                        let text_size = self.prefs.appearance.text_size;
                                        let text_size_label =
                                            ["Small", "Default", "Large", "Larger"]
                                                .get(text_size)
                                                .copied()
                                                .unwrap_or("Default");
                                        let mut text_size_f = text_size as f32;
                                        if settings_slider(
                                            ui,
                                            &palette,
                                            "Text size",
                                            text_size_label,
                                            &mut text_size_f,
                                            0.0..=3.0,
                                            1.0,
                                        ) {
                                            self.prefs.appearance.text_size =
                                                text_size_f.round().clamp(0.0, 3.0) as usize;
                                            self.library.set_text_size(
                                                self.prefs.appearance.craft_text_size(),
                                            );
                                            self.mark_dirty();
                                        }
                                        let mut density = self.prefs.appearance.density_scale;
                                        let density_label = format!("{density:.1}×");
                                        if settings_slider(
                                            ui,
                                            &palette,
                                            "Row spacing",
                                            &density_label,
                                            &mut density,
                                            0.8..=1.4,
                                            0.05,
                                        ) {
                                            self.prefs.appearance.density_scale = density;
                                            self.mark_dirty();
                                        }
                                    });
                                }
                                SettingsPage::Themes => {
                                    settings_panel(ui, &palette, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Theme mode")
                                                        .strong()
                                                        .size(13.5)
                                                        .color(palette.text),
                                                );
                                                ui.add_space(2.0);
                                                ui.label(
                                                    egui::RichText::new("Choose a light or dark palette.")
                                                        .size(11.0)
                                                        .color(palette.muted),
                                                );
                                            });
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let light_ok = self
                                                        .library
                                                        .supports_mode(ModePref::Light);
                                                    let dark_ok = self
                                                        .library
                                                        .supports_mode(ModePref::Dark);
                                                    let active = match self.library.mode {
                                                        ModePref::Dark if dark_ok => 0,
                                                        ModePref::Light if light_ok => 1,
                                                        _ if light_ok && !dark_ok => 1,
                                                        _ => 0,
                                                    };
                                                    if let Some(idx) =
                                                        settings_segmented_disabled(
                                                            ui,
                                                            &palette,
                                                            &["Dark", "Light"],
                                                            active,
                                                            160.0,
                                                            &[!dark_ok, !light_ok],
                                                        )
                                                    {
                                                        let mode = if idx == 0 {
                                                            ModePref::Dark
                                                        } else {
                                                            ModePref::Light
                                                        };
                                                        self.library.set_mode(mode);
                                                        self.sync_theme_prefs();
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(14.0);
                                        let active_name = self.library.active_name();
                                        let active_preview =
                                            self.library.preview(&self.library.current);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            settings_swatch(
                                                ui,
                                                &palette,
                                                active_preview.as_ref(),
                                                22.0,
                                            );
                                            ui.label(
                                                egui::RichText::new(&active_name)
                                                    .size(12.0)
                                                    .color(palette.text),
                                            );
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new("Current theme")
                                                    .size(10.5)
                                                    .color(palette.faint),
                                            );
                                        });
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Installed themes")
                                                    .strong()
                                                    .size(13.5)
                                                    .color(palette.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{} themes",
                                                            self.library.themes.len()
                                                        ))
                                                        .size(11.0)
                                                        .color(palette.muted),
                                                    );
                                                },
                                            );
                                        });
                                        ui.add_space(10.0);
                                        egui::Frame::new()
                                            .fill(palette.sunken)
                                            .stroke(Stroke::new(1.0, palette.border))
                                            .corner_radius(8)
                                            .inner_margin(egui::Margin::symmetric(8, 5))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 8.0;
                                                    let (icon_rect, _) = ui.allocate_exact_size(
                                                        Vec2::splat(14.0),
                                                        Sense::hover(),
                                                    );
                                                    icons::search(
                                                        ui.painter(),
                                                        icon_rect,
                                                        palette.muted,
                                                        1.4,
                                                    );
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut self.settings_theme_query,
                                                        )
                                                        .id_salt("settings-theme-search")
                                                        .frame(egui::Frame::NONE)
                                                        .hint_text(
                                                            egui::RichText::new("Search themes")
                                                                .color(palette.faint),
                                                        )
                                                        .desired_width(ui.available_width()),
                                                    );
                                                });
                                            });
                                        ui.add_space(10.0);
                                        let query = self
                                            .settings_theme_query
                                            .trim()
                                            .to_lowercase();
                                        let current = self.library.current.clone();
                                        let entries: Vec<(
                                            String,
                                            String,
                                            String,
                                            Option<Palette>,
                                            bool,
                                        )> = self
                                            .library
                                            .themes
                                            .iter()
                                            .filter(|theme| {
                                                query.is_empty()
                                                    || theme.name.to_lowercase().contains(&query)
                                                    || theme
                                                        .id
                                                        .as_str()
                                                        .to_lowercase()
                                                        .contains(&query)
                                            })
                                            .map(|theme| {
                                                let id = theme.id.as_str().to_string();
                                                let selected = id == current;
                                                let builtin = is_bundled_theme(&id);
                                                let kind = match (builtin, selected) {
                                                    (true, true) => "Built-in · Current",
                                                    (true, false) => "Built-in",
                                                    (false, true) => "Custom · Current",
                                                    (false, false) => "Custom",
                                                };
                                                (
                                                    id.clone(),
                                                    theme.name.clone(),
                                                    kind.to_string(),
                                                    self.library.preview(&id),
                                                    selected,
                                                )
                                            })
                                            .collect();
                                        if entries.is_empty() {
                                            ui.label(
                                                egui::RichText::new("No themes match.")
                                                    .size(11.0)
                                                    .color(palette.muted),
                                            );
                                        } else {
                                            let mut pick: Option<String> = None;
                                            egui::ScrollArea::vertical()
                                                .max_height(246.0)
                                                .id_salt("settings-themes")
                                                .auto_shrink([false, true])
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    let tile_w = ((ui.available_width()
                                                        - 12.0
                                                        - 8.0)
                                                        / 2.0)
                                                        .floor()
                                                        .max(120.0);
                                                    ui.spacing_mut().item_spacing.y = 10.0;
                                                    let mut index = 0;
                                                    while index < entries.len() {
                                                        ui.horizontal(|ui| {
                                                            ui.spacing_mut().item_spacing.x = 12.0;
                                                            for slot in 0..2 {
                                                                let Some((
                                                                    id,
                                                                    name,
                                                                    kind,
                                                                    preview,
                                                                    selected,
                                                                )) = entries.get(index + slot)
                                                                else {
                                                                    continue;
                                                                };
                                                                if settings_theme_tile(
                                                                    ui,
                                                                    &palette,
                                                                    tile_w,
                                                                    name,
                                                                    kind,
                                                                    *selected,
                                                                    preview.as_ref(),
                                                                ) {
                                                                    pick = Some(id.clone());
                                                                }
                                                            }
                                                        });
                                                        index += 2;
                                                    }
                                                });
                                            if let Some(id) = pick {
                                                self.library.select(&id);
                                                self.sync_theme_prefs();
                                            }
                                        }
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Theme files",
                                            Some("Drop a TOML or craft JSON file, or import one here."),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            if settings_button_sized(
                                                ui,
                                                &palette,
                                                "Import theme file…",
                                                140.0,
                                                true,
                                                true,
                                            ) {
                                                import = true;
                                            }
                                            if settings_button_sized(
                                                ui, &palette, "Open folder", 96.0, false, true,
                                            ) {
                                                let _ = std::fs::create_dir_all(&self.library.dir);
                                                let _ = open::that(&self.library.dir);
                                            }
                                            if settings_button_sized(
                                                ui,
                                                &palette,
                                                "Export current",
                                                100.0,
                                                false,
                                                true,
                                            ) {
                                                match self.library.export_active() {
                                                    Ok(text) => {
                                                        let dir = self.library.dir.join("library");
                                                        let _ = std::fs::create_dir_all(&dir);
                                                        let path = dir.join(format!(
                                                            "export-{}.json",
                                                            self.library.current.replace('.', "-")
                                                        ));
                                                        match std::fs::write(&path, text) {
                                                            Ok(()) => {
                                                                self.status = format!(
                                                                    "Exported to {}",
                                                                    path.display()
                                                                )
                                                            }
                                                            Err(err) => self.status =
                                                                format!("Export failed: {err}"),
                                                        }
                                                    }
                                                    Err(err) => {
                                                        self.status = format!("Export failed: {err}")
                                                    }
                                                }
                                            }
                                        });
                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Drop a TOML (Strata nine colours) or craft JSON theme file in the theme folder.",
                                            )
                                            .size(10.5)
                                            .color(palette.muted),
                                        );
                                    });
                                }
                                SettingsPage::Files => {
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(ui, &palette, "Behavior", None);
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        let hidden = self.prefs.files.show_hidden;
                                        if settings_toggle_row(
                                            ui,
                                            &palette,
                                            "Show hidden files",
                                            "Show dotfiles and hidden folders.",
                                            hidden,
                                        ) {
                                            self.set_show_hidden(!hidden);
                                        }
                                        settings_divider(ui, &palette);
                                        let peek = self.prefs.files.hover_peek;
                                        if settings_toggle_row(
                                            ui,
                                            &palette,
                                            "Peek into folders on hover",
                                            "Show a quick preview of folder contents.",
                                            peek,
                                        ) {
                                            self.prefs.files.hover_peek = !peek;
                                            self.mark_dirty();
                                        }
                                        settings_divider(ui, &palette);
                                        let trash = self.prefs.general.use_trash;
                                        if settings_toggle_row(
                                            ui,
                                            &palette,
                                            "Move deleted files to Trash",
                                            "Use the system Trash instead of deleting at once.",
                                            trash,
                                        ) {
                                            self.prefs.general.use_trash = !trash;
                                            self.mark_dirty();
                                        }
                                        settings_divider(ui, &palette);
                                        let restore = self.prefs.general.restore_session;
                                        if settings_toggle_row(
                                            ui,
                                            &palette,
                                            "Restore tabs on start",
                                            "Reopen tabs from the last session.",
                                            restore,
                                        ) {
                                            self.prefs.general.restore_session = !restore;
                                            self.mark_dirty();
                                        }
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Columns",
                                            Some("Width of each file column in Miller and list views."),
                                        );
                                        let mut width = self.prefs.files.column_width;
                                        let label = format!("{width:.0} px");
                                        if settings_slider(
                                            ui,
                                            &palette,
                                            "Column width",
                                            &label,
                                            &mut width,
                                            180.0..=480.0,
                                            10.0,
                                        ) {
                                            self.prefs.files.column_width = width.round();
                                            self.mark_dirty();
                                        }
                                    });
                                }
                                SettingsPage::Keys => {
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Shortcut set",
                                            Some("Choose the key set for the keyboard shortcuts."),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Key set")
                                                    .size(12.0)
                                                    .color(palette.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let sets: Vec<String> =
                                                        ShortcutSet::builtins()
                                                            .into_iter()
                                                            .map(|set| set.name)
                                                            .collect();
                                                    let mut active =
                                                        self.prefs.keys.active_set.clone();
                                                    egui::ComboBox::from_id_salt(
                                                        "settings-shortcut-set",
                                                    )
                                                    .width(160.0)
                                                    .selected_text(active.clone())
                                                    .show_ui(ui, |ui| {
                                                        for name in &sets {
                                                            ui.selectable_value(
                                                                &mut active,
                                                                name.clone(),
                                                                name,
                                                            );
                                                        }
                                                    });
                                                    if active != self.prefs.keys.active_set {
                                                        self.prefs.keys.active_set =
                                                            active.clone();
                                                        self.prefs.keys.overrides.clear();
                                                        if active == "Vim" {
                                                            self.prefs.keys.vim_pending = true;
                                                        }
                                                        self.dispatcher = Dispatcher::new(
                                                            ShortcutSet::by_name(&active),
                                                        );
                                                        self.mark_dirty();
                                                    }
                                                },
                                            );
                                        });
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Vim sequences",
                                            Some("Use gg, dd, counts and other Vim keys."),
                                        );
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        let vim = self.prefs.keys.vim_pending;
                                        if settings_toggle_row(
                                            ui,
                                            &palette,
                                            "Enable Vim sequences",
                                            "Turn on Vim key sequences.",
                                            vim,
                                        ) {
                                            self.prefs.keys.vim_pending = !vim;
                                            self.mark_dirty();
                                        }
                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Vim: h j k l, gg, G, yy, dd, p, D, r, u, n, N, q, t, gt/gT, gh, V, / and :.",
                                            )
                                            .size(10.5)
                                            .color(palette.muted),
                                        );
                                    });
                                }
                                SettingsPage::Advanced => {
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Thumbnail cache",
                                            Some("Cached previews speed up browsing."),
                                        );
                                        let cache_dir_text = cache::default_dir()
                                            .map(|dir| dir.display().to_string())
                                            .unwrap_or_else(|| "unavailable".to_string());
                                        ui.label(
                                            egui::RichText::new(cache_dir_text)
                                                .size(10.5)
                                                .color(palette.muted),
                                        );
                                        ui.add_space(4.0);
                                        let stats = self
                                            .cache_stats
                                            .lock()
                                            .map(|guard| *guard)
                                            .unwrap_or_default();
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} files · {}",
                                                stats.files,
                                                human_size(stats.bytes)
                                            ))
                                            .size(12.0)
                                            .color(palette.text),
                                        );
                                        ui.add_space(12.0);
                                        if settings_button(
                                            ui,
                                            &palette,
                                            "Clear thumbnail cache",
                                            false,
                                            true,
                                        ) {
                                            self.thumbs.clear();
                                            if let Some(store) = self.thumb_store.clone() {
                                                let stats = self.cache_stats.clone();
                                                let repaint = ctx.clone();
                                                std::thread::spawn(move || {
                                                    let _ = store.clear();
                                                    if let Ok(mut guard) = stats.lock() {
                                                        *guard = store.usage();
                                                    }
                                                    repaint.request_repaint();
                                                });
                                            }
                                            self.status = "Cleared thumbnail cache".into();
                                        }
                                    });
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Storage",
                                            Some("Where Nimbus keeps settings and theme files."),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Settings folder: {}",
                                                crate::settings::Prefs::APP_ID
                                            ))
                                            .size(12.0)
                                            .color(palette.text),
                                        );
                                        if let Some(problem) = &self.store_problem {
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(problem)
                                                    .size(11.0)
                                                    .color(palette.danger),
                                            );
                                        }
                                        if !self.library.notices.is_empty() {
                                            ui.add_space(6.0);
                                            for notice in &self.library.notices {
                                                ui.label(
                                                    egui::RichText::new(notice)
                                                        .size(10.5)
                                                        .color(palette.danger),
                                                );
                                            }
                                        }
                                    });
                                }
                                SettingsPage::Updates => {
                                    settings_panel(ui, &palette, |ui| {
                                        settings_section_header(
                                            ui,
                                            &palette,
                                            "Version",
                                            Some("Check for a newer version of Nimbus."),
                                        );
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Current version: {}",
                                                env!("CARGO_PKG_VERSION")
                                            ))
                                            .size(12.0)
                                            .color(palette.text),
                                        );
                                        ui.add_space(12.0);
                                        let busy = self.update_busy;
                                        let label = if busy {
                                            "Checking…"
                                        } else {
                                            "Check for updates"
                                        };
                                        if settings_button(ui, &palette, label, true, !busy) {
                                            self.update_busy = true;
                                            self.update_status =
                                                Some("Checking for updates…".into());
                                            let (tx, rx) = std::sync::mpsc::channel();
                                            std::thread::spawn(move || {
                                                let _ = tx.send(update::check(env!(
                                                    "CARGO_PKG_VERSION"
                                                )));
                                            });
                                            self.update_rx = Some(rx);
                                        }
                                        if let Some(status) = &self.update_status {
                                            ui.add_space(8.0);
                                            ui.label(
                                                egui::RichText::new(status)
                                                    .size(10.5)
                                                    .color(palette.muted),
                                            );
                                        }
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Set NIMBUS_UPDATE_URL to use a different JSON feed. Download and install stay manual.",
                                            )
                                            .size(10.5)
                                            .color(palette.muted),
                                        );
                                    });
                                }
                            }
                    });
                let _ = ui.allocate_space(Vec2::new(560.0, content_h));
            });
        if self.settings_page != page {
            self.settings_page = page;
        }
        if import {
            self.import_open = true;
        }
        if self.import_open {
            self.import_dialog(ctx);
        }
        if !open {
            self.settings_open = false;
            self.import_open = false;
        }
    }

    fn import_dialog(&mut self, ctx: &egui::Context) {
        let palette = self.library.palette;
        let mut do_import = false;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Import theme", 520.0, bounds, |ui| {
            ui.label(
                egui::RichText::new("Import a theme file")
                    .size(16.5)
                    .strong()
                    .color(palette.text),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Choose a Strata TOML or craft JSON theme file.")
                    .size(11.5)
                    .color(palette.muted),
            );
            ui.add_space(20.0);
            ui.label(
                egui::RichText::new("Theme file path")
                    .size(11.5)
                    .color(palette.text),
            );
            ui.add_space(4.0);
            let width = ui.available_width();
            let response = dialog_field(
                ui,
                &palette,
                &mut self.theme_import,
                "~/Downloads/everforest.toml",
                width,
                38.0,
                Some(DialogIcon::Document),
            );
            if ui.input(|i| i.key_pressed(Key::Enter)) && !response.changed() {
                do_import = true;
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Accepted formats: .toml (Strata) and .json (craft).")
                    .size(10.5)
                    .color(palette.faint),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dialog_button_size(
                        ui,
                        &palette,
                        "Import",
                        100.0,
                        36.0,
                        DialogButtonKind::Primary,
                        true,
                    ) {
                        do_import = true;
                    }
                });
            });
        });
        if do_import {
            let path = fm_fs::expand_path(
                &self.theme_import,
                &self.pane_ref().path(),
                dirs::home_dir().as_deref(),
            )
            .unwrap_or_else(|_| PathBuf::from(self.theme_import.trim()));
            match self.library.import_file(&path) {
                Ok(id) => {
                    self.library.select(&id);
                    self.sync_theme_prefs();
                    self.status = format!("Imported {id}");
                    self.import_open = false;
                }
                Err(err) => self.status = format!("Import failed: {err}"),
            }
        } else if !open {
            self.import_open = false;
        }
    }

    fn draw_shortcuts(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let palette = self.library.palette;
        let mut chosen: Option<String> = None;
        let bounds = dialog_bounds(ctx, self.drawn_titlebar);
        let open = dialog_window(ctx, &palette, "Keyboard Shortcuts", 660.0, bounds, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (name, width) in [("Default", 84.0), ("Vim", 62.0), ("Strata", 74.0)] {
                    let active = self.prefs.keys.active_set == name;
                    if dialog_tab(ui, &palette, name, width, active) {
                        chosen = Some(name.to_string());
                    }
                }
            });
            ui.add_space(12.0);
            egui::Frame::new()
                .fill(palette.column)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(10)
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    ui.set_width(ui.available_width());
                    let (head, _) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::hover());
                    {
                        let painter = ui.painter();
                        painter.text(
                            Pos2::new(head.left() + 2.0, head.center().y),
                            egui::Align2::LEFT_CENTER,
                            "COMMAND",
                            FontId::proportional(9.5),
                            palette.muted,
                        );
                        painter.text(
                            Pos2::new(head.right() - 2.0, head.center().y),
                            egui::Align2::RIGHT_CENTER,
                            "SHORTCUT",
                            FontId::proportional(9.5),
                            palette.muted,
                        );
                        painter.hline(
                            head.x_range(),
                            head.bottom() - 0.5,
                            Stroke::new(1.0, palette.divider),
                        );
                    }
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(400.0)
                        .auto_shrink([false, false])
                        .id_salt("shortcut-list")
                        .show(ui, |ui| {
                            let total = COMMANDS.len();
                            for (index, command) in COMMANDS.iter().enumerate() {
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 31.0),
                                    Sense::hover(),
                                );
                                let painter = ui.painter();
                                painter.text(
                                    Pos2::new(rect.left() + 2.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    command.label,
                                    FontId::proportional(12.0),
                                    palette.text,
                                );
                                let hint = self.dispatcher.hint(command.action);
                                if !hint.is_empty() {
                                    let hint_gal = painter.layout_no_wrap(
                                        hint.clone(),
                                        FontId::proportional(9.5),
                                        palette.muted,
                                    );
                                    let kw = (hint_gal.size().x + 16.0).max(26.0);
                                    let key_rect = egui::Rect::from_min_size(
                                        Pos2::new(rect.right() - 2.0 - kw, rect.center().y - 11.0),
                                        Vec2::new(kw, 22.0),
                                    );
                                    paint_keycap(painter, &palette, &hint, key_rect, 9.5);
                                }
                                if index + 1 < total {
                                    painter.hline(
                                        (rect.left() + 2.0)..=(rect.right() - 2.0),
                                        rect.bottom() - 0.5,
                                        Stroke::new(1.0, palette.divider),
                                    );
                                }
                            }
                        });
                });
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("Shortcuts follow the active set. Changes save automatically.")
                    .size(10.5)
                    .color(palette.faint),
            );
        });
        if let Some(name) = chosen {
            self.prefs.keys.active_set = name.clone();
            self.prefs.keys.overrides.clear();
            if name == "Vim" {
                self.prefs.keys.vim_pending = true;
            }
            self.dispatcher = Dispatcher::new(ShortcutSet::by_name(&name));
            self.mark_dirty();
        }
        if !open {
            self.shortcuts_open = false;
        }
    }

    fn draw_preview(&mut self, root: &mut egui::Ui) {
        // In the Miller view the rightmost column is the preview, so the side pane steps aside.
        if self.pane_ref().view == ViewMode::Miller {
            return;
        }
        if !preview_visible(self.pane_ref().preview, root.available_width()) {
            return;
        }
        let palette = self.library.palette;
        let Some(entry) = self.pane_ref().focused().cursor_entry().cloned() else {
            return;
        };
        let ctx = root.ctx().clone();
        let tab_index = self.active_tab.min(self.tabs.len() - 1);
        let pane_index = self.tabs[tab_index]
            .active
            .min(self.tabs[tab_index].panes.len() - 1);
        let pane = &self.tabs[tab_index].panes[pane_index];
        let mut result = PreviewCardResult::default();
        let default_width = self.prefs.files.preview_width.clamp(260.0, 520.0);
        let preview_panel = egui::Panel::right("preview")
            .resizable(true)
            .default_size(default_width)
            .size_range(260.0..=520.0)
            .frame(egui::Frame::NONE.fill(palette.preview))
            .show(root, |ui| {
                let rect = ui.max_rect();
                ui.painter().rect_filled(rect, 0, palette.preview);
                ui.painter().vline(
                    rect.left() + 0.5,
                    rect.y_range(),
                    Stroke::new(1.0, palette.border),
                );
                let inner = rect.shrink2(Vec2::new(20.0, 14.0));
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                result = draw_preview_card(
                    &mut child,
                    pane,
                    &palette,
                    &mut self.thumbs,
                    &mut self.texts,
                    &mut self.folders,
                    &mut self.native,
                    &mut self.player,
                    &ctx,
                    Some(&entry),
                    inner.width().max(120.0),
                    true,
                    "preview-pane",
                );
            });
        let preview_width = preview_panel.response.rect.width();
        if (preview_width - self.prefs.files.preview_width).abs() > 1.5 {
            self.prefs.files.preview_width = preview_width;
            self.mark_dirty();
        }
        if result.close {
            self.pane().preview = false;
            self.prefs.files.preview = false;
            self.mark_dirty();
        }
        if let Some((action, path)) = result.path_action {
            self.run_path_action(action, &path);
        }
    }

    /// The Quick Look overlay: a large, centered preview of the cursor row. Space or
    /// Escape closes it; arrow keys and vim movement keep it open and preview the new row.
    fn draw_quick_look(&mut self, ctx: &egui::Context) {
        if !self.quick_look {
            self.quick_look_key = None;
            return;
        }
        let Some(entry) = self.pane_ref().focused().cursor_entry().cloned() else {
            self.quick_look = false;
            self.quick_look_key = None;
            return;
        };
        if self.quick_look_key.as_deref() != Some(entry.path.as_path()) {
            self.quick_look_key = Some(entry.path.clone());
            self.quick_look_zoom = 1.0;
            self.quick_look_pan = Vec2::ZERO;
        }
        let palette = self.library.palette;
        let screen = ctx.content_rect();
        let max_w = (screen.width() * 0.94)
            .clamp(360.0, 1600.0)
            .min((screen.width() - 16.0).max(300.0));
        let max_h = (screen.height() * 0.92)
            .clamp(260.0, 1100.0)
            .min((screen.height() - 16.0).max(224.0));
        let header_h = 46.0;
        let footer_h = 40.0;
        let mut close = false;
        egui::Area::new(egui::Id::unique("quick-look-backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    palette::alpha(Color32::from_rgb(5, 7, 11), 221),
                );
                if response.clicked() {
                    close = true;
                }
            });
        let mut action: Option<Action> = None;
        let mut path_action: Option<(Action, PathBuf)> = None;
        let mut move_cursor: isize = 0;
        let mut dimensions: Option<(u32, u32)> = None;
        if !entry.is_dir()
            && preview::is_image(&entry.path)
            && let Some(texture) = self
                .thumbs
                .texture(ctx, &entry.path, preview::QUICK_LOOK_MAX)
        {
            let size = texture.size_vec2();
            dimensions = Some((size.x.round() as u32, size.y.round() as u32));
        }
        let mut meta_parts: Vec<String> = Vec::new();
        if let Some((w, h)) = dimensions {
            meta_parts.push(format!("{w} × {h}"));
        }
        meta_parts.push(kind_chip(&entry));
        if let Some(size) = entry.size {
            meta_parts.push(human_size(size));
        }
        let mut meta_text = meta_parts.join("  ·  ");
        // Size the window to the image when there is one, so it does not fill
        // the screen for small or wide images.
        let (width, height) = if let Some((iw, ih)) = dimensions {
            let body_max_w = (max_w - 72.0).max(120.0);
            let body_max_h = (max_h - header_h - footer_h - 10.0).max(80.0);
            let scale = (body_max_w / iw.max(1) as f32)
                .min(body_max_h / ih.max(1) as f32)
                .min(2.0);
            let w = (iw as f32 * scale + 72.0).clamp(320.0, max_w);
            let h = (ih as f32 * scale + header_h + footer_h + 10.0).clamp(180.0, max_h);
            (w, h)
        } else {
            (max_w, max_h)
        };
        let card = Vec2::new(width, height);
        egui::Window::new("quick-look")
            .constrain_to(dialog_bounds(ctx, self.drawn_titlebar))
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(card)
            .default_size(card)
            .frame(
                egui::Frame::new()
                    .fill(palette::mix(palette.column, palette.raised, 0.75))
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(egui::CornerRadius::same(18))
                    .inner_margin(egui::Margin::same(0)),
            )
            .show(ctx, |ui| {
                // Everything below is painted by hand. Claim the full card area so the
                // window reports its real size, the frame covers the content, and the
                // centre anchor places the card in the middle of the window.
                let rect = ui.max_rect();
                ui.allocate_exact_size(rect.size(), Sense::hover());
                let width = rect.width();
                let height = rect.height();
                let origin = rect.min;
                let at = |x: f32, y: f32| Pos2::new(origin.x + x, origin.y + y);
                let boxed = |x: f32, y: f32, w: f32, h: f32| {
                    egui::Rect::from_min_size(at(x, y), Vec2::new(w, h))
                };
                let hy = header_h / 2.0;
                let icon_rect = egui::Rect::from_center_size(at(26.0, hy), Vec2::new(18.0, 22.0));
                if entry.is_dir() {
                    icons::folder(ui.painter(), icon_rect, entry_color(&entry, &palette));
                } else {
                    icons::file(
                        ui.painter(),
                        icon_rect,
                        entry_color(&entry, &palette),
                        palette.icon_paper,
                        palette.icon_edge,
                    );
                }
                // Header buttons from the right.
                let mut bx = width - 12.0;
                let close_rect = boxed(bx - 26.0, hy - 13.0, 26.0, 26.0);
                let cresp = ui.interact(
                    close_rect,
                    ui.scope_id().with("quick-look-close"),
                    Sense::click(),
                );
                let cbg = if cresp.hovered() {
                    palette.raised
                } else {
                    palette::mix(palette.column, palette.raised, 0.45)
                };
                ui.painter().rect_filled(close_rect, 7, cbg);
                ui.painter().rect_stroke(
                    close_rect,
                    7,
                    Stroke::new(1.0, palette.border),
                    StrokeKind::Inside,
                );
                icons::close(
                    ui.painter(),
                    egui::Rect::from_center_size(close_rect.center(), Vec2::splat(12.0)),
                    text_secondary(&palette),
                    1.6,
                );
                if cresp.on_hover_text("Close (Space or Esc)").clicked() {
                    close = true;
                }
                bx = close_rect.left() - 4.0;
                let wide = width >= 600.0;
                let mut header_buttons: Vec<(&str, Action)> = Vec::new();
                if wide {
                    if fm_fs::can_print() {
                        header_buttons.push(("Print", Action::Print));
                    }
                    header_buttons.push(("Edit", Action::EditExternal));
                    header_buttons.push(("Reveal", Action::Reveal));
                    header_buttons.push(("Copy path", Action::CopyPath));
                    header_buttons.push(("Open with", Action::OpenWith));
                } else {
                    header_buttons.push(("Copy path", Action::CopyPath));
                }
                for (label, act) in &header_buttons {
                    let bw = ui
                        .painter()
                        .layout_no_wrap(
                            (*label).to_owned(),
                            FontId::proportional(10.5),
                            palette.text,
                        )
                        .size()
                        .x
                        + 16.0;
                    let brect = boxed(bx - bw, hy - 12.0, bw, 24.0);
                    let resp = ui.interact(
                        brect,
                        ui.scope_id().with(("ql-head", label)),
                        Sense::click(),
                    );
                    let bg = if resp.hovered() {
                        palette.raised
                    } else {
                        palette::mix(palette.column, palette.raised, 0.45)
                    };
                    ui.painter().rect_filled(brect, 7, bg);
                    ui.painter().rect_stroke(
                        brect,
                        7,
                        Stroke::new(1.0, palette.border),
                        StrokeKind::Inside,
                    );
                    let gal = ui.painter().layout_no_wrap(
                        (*label).to_owned(),
                        FontId::proportional(10.5),
                        text_secondary(&palette),
                    );
                    ui.painter().galley(
                        Pos2::new(
                            brect.center().x - gal.size().x / 2.0,
                            brect.center().y - gal.size().y / 2.0,
                        ),
                        gal,
                        text_secondary(&palette),
                    );
                    if resp.clicked() {
                        path_action = Some((*act, entry.path.clone()));
                    }
                    bx = brect.left() - 4.0;
                }
                let title_max = (bx - 48.0).max(60.0);
                let title = fit_text(
                    ui,
                    &entry.name,
                    &FontId::proportional(14.5),
                    palette.text,
                    title_max,
                );
                ui.painter().galley(at(44.0, 7.0), title, palette.text);
                let parent = entry
                    .path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let parent_gal = fit_text(
                    ui,
                    &parent,
                    &FontId::proportional(10.5),
                    palette.muted,
                    title_max,
                );
                ui.painter()
                    .galley(at(44.0, 26.0), parent_gal, palette.muted);
                ui.painter().hline(
                    origin.x..=origin.x + width,
                    origin.y + header_h - 0.5,
                    Stroke::new(1.0, palette.divider),
                );
                // Body
                let body_h = (height - header_h - footer_h).max(80.0);
                let inner = egui::Rect::from_min_max(
                    at(36.0, header_h + 6.0),
                    at(width - 36.0, header_h + body_h - 4.0),
                );
                let mut body = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                body.set_width(inner.width());
                body.set_height(inner.height());
                if entry.is_dir() {
                    match self.folders.listing(ctx, &entry.path) {
                        Some(listing) => {
                            if let Some(error) = &listing.error {
                                ui.painter().text(
                                    inner.left_top(),
                                    egui::Align2::LEFT_TOP,
                                    error.to_string(),
                                    FontId::proportional(11.5),
                                    palette.danger,
                                );
                            }
                            egui::ScrollArea::vertical()
                                .id_salt(("quick-look-folder", entry.path.clone()))
                                .auto_shrink([false, false])
                                .show(&mut body, |ui| {
                                    for child in listing.entries.iter().take(1000) {
                                        let (row, _) = ui.allocate_exact_size(
                                            Vec2::new(ui.available_width(), 24.0),
                                            Sense::hover(),
                                        );
                                        let irect = egui::Rect::from_center_size(
                                            Pos2::new(row.left() + 11.0, row.center().y),
                                            Vec2::splat(14.0),
                                        );
                                        icons::entry_icon(
                                            ui.painter(),
                                            irect,
                                            child,
                                            entry_color(child, &palette),
                                            &palette,
                                        );
                                        let gal = fit_text(
                                            ui,
                                            &child.name,
                                            &FontId::proportional(11.5),
                                            palette.text,
                                            row.width() - 34.0,
                                        );
                                        ui.painter().galley(
                                            Pos2::new(
                                                row.left() + 24.0,
                                                row.center().y - gal.size().y / 2.0,
                                            ),
                                            gal,
                                            palette.text,
                                        );
                                    }
                                });
                        }
                        None => {
                            body.painter().text(
                                inner.center(),
                                egui::Align2::CENTER_CENTER,
                                "Loading folder…",
                                FontId::proportional(11.5),
                                palette.muted,
                            );
                        }
                    }
                } else if preview::is_image(&entry.path) {
                    if let Some(texture) =
                        self.thumbs
                            .texture(ctx, &entry.path, preview::QUICK_LOOK_MAX)
                    {
                        let frame = inner;
                        let size = texture.size_vec2();
                        let box_size = Vec2::new(
                            (frame.width() - 12.0).max(20.0),
                            (frame.height() - 12.0).max(20.0),
                        );
                        let fit = (box_size.x / size.x.max(1.0))
                            .min(box_size.y / size.y.max(1.0))
                            .min(4.0);
                        let resp = ui.interact(
                            frame,
                            ui.scope_id().with("ql-image"),
                            Sense::click_and_drag(),
                        );
                        let pointer = ctx.input(|i| i.pointer.hover_pos());
                        let over = pointer.is_some_and(|p| frame.contains(p));
                        let mut zoom = self.quick_look_zoom.max(1.0);
                        let mut pan = self.quick_look_pan;
                        if over {
                            let delta = ctx.input(|i| i.zoom_delta());
                            if (delta - 1.0).abs() > f32::EPSILON {
                                let pivot = pointer.unwrap_or(frame.center());
                                (zoom, pan) =
                                    zoom_image_view(zoom, pan, delta, pivot, frame.center());
                            }
                            let scroll = ctx.input(|i| i.smooth_scroll_delta());
                            if scroll != Vec2::ZERO && zoom > 1.0 {
                                pan += scroll;
                                ctx.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
                            }
                        }
                        if resp.dragged() {
                            pan += resp.drag_delta();
                        }
                        if resp.double_clicked() {
                            zoom = 1.0;
                            pan = Vec2::ZERO;
                        }
                        let shown = size * fit * zoom;
                        pan = clamp_image_pan(pan, shown, frame.size());
                        if zoom <= 1.0 {
                            zoom = 1.0;
                            pan = Vec2::ZERO;
                        }
                        self.quick_look_zoom = zoom;
                        self.quick_look_pan = pan;
                        body.painter().rect_filled(frame, 12, palette.bg);
                        let image_rect = egui::Rect::from_center_size(frame.center() + pan, shown);
                        body.painter().with_clip_rect(frame.shrink(1.0)).image(
                            texture.id(),
                            image_rect,
                            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        body.painter().rect_stroke(
                            frame,
                            12,
                            Stroke::new(1.0, palette.border),
                            StrokeKind::Inside,
                        );
                        if over && zoom > 1.0 {
                            ctx.set_cursor_icon(if resp.dragged() {
                                egui::CursorIcon::Grabbing
                            } else {
                                egui::CursorIcon::Grab
                            });
                        }
                        meta_text = if zoom > 1.0 {
                            format!("{meta_text}  ·  {:.0}%", zoom * 100.0)
                        } else {
                            meta_text
                        };
                    } else if self.thumbs.is_pending(&entry.path, preview::QUICK_LOOK_MAX) {
                        body.painter().text(
                            inner.center(),
                            egui::Align2::CENTER_CENTER,
                            "Loading image…",
                            FontId::proportional(11.5),
                            palette.muted,
                        );
                    } else {
                        body.painter().text(
                            inner.center(),
                            egui::Align2::CENTER_CENTER,
                            "Cannot decode this image",
                            FontId::proportional(11.5),
                            palette.danger,
                        );
                    }
                } else if NativeKind::for_path(&entry.path).is_some() {
                    let body_size = inner.size();
                    draw_quick_native(
                        &mut body,
                        &palette,
                        &mut self.native,
                        &mut self.player,
                        ctx,
                        &entry,
                        preview::QUICK_LOOK_MAX,
                        body_size,
                    );
                } else {
                    // Unknown files, including extensionless config files, try text preview.
                    draw_text_preview(
                        &mut body,
                        &palette,
                        &mut self.texts,
                        ctx,
                        &entry,
                        "quick-look-text",
                    );
                }
                // Prev / next arrows
                let arrow_cy = header_h + body_h / 2.0;
                for (dir, cx) in [(-1isize, 20.0f32), (1isize, width - 20.0)] {
                    let arect = egui::Rect::from_center_size(at(cx, arrow_cy), Vec2::splat(30.0));
                    let resp =
                        ui.interact(arect, ui.scope_id().with(("ql-arrow", dir)), Sense::click());
                    let bg = if resp.hovered() {
                        palette.raised
                    } else {
                        palette::mix(palette.column, palette.raised, 0.5)
                    };
                    ui.painter().circle_filled(arect.center(), 15.0, bg);
                    ui.painter().circle_stroke(
                        arect.center(),
                        15.0,
                        Stroke::new(1.0, palette.border),
                    );
                    let irect = egui::Rect::from_center_size(arect.center(), Vec2::splat(12.0));
                    if dir < 0 {
                        icons::chevron_left(ui.painter(), irect, palette.text, 1.6);
                    } else {
                        icons::chevron_right(ui.painter(), irect, palette.text, 1.6);
                    }
                    if resp.clicked() {
                        move_cursor = dir;
                    }
                }
                // Footer
                let foot_top = height - footer_h;
                ui.painter().hline(
                    origin.x..=origin.x + width,
                    origin.y + foot_top + 0.5,
                    Stroke::new(1.0, palette.divider),
                );
                let fcy = foot_top + footer_h / 2.0;
                let meta_gal = fit_text(
                    ui,
                    &meta_text,
                    &FontId::proportional(10.5),
                    palette.muted,
                    (width - 240.0).max(80.0),
                );
                ui.painter().galley(
                    at(18.0, fcy - meta_gal.size().y / 2.0),
                    meta_gal,
                    palette.muted,
                );
                // Open button
                let orect = boxed(width - 16.0 - 78.0, fcy - 14.0, 78.0, 28.0);
                let oresp = ui.interact(orect, ui.scope_id().with("ql-open"), Sense::click());
                let obg = if oresp.hovered() {
                    palette::mix(palette.accent, Color32::WHITE, 0.12)
                } else {
                    palette.accent
                };
                ui.painter().rect_filled(orect, 7, obg);
                let ogal = ui.painter().layout_no_wrap(
                    "Open".into(),
                    FontId::proportional(11.5),
                    palette.on_accent,
                );
                ui.painter().galley(
                    Pos2::new(
                        orect.center().x - ogal.size().x / 2.0,
                        orect.center().y - ogal.size().y / 2.0,
                    ),
                    ogal,
                    palette.on_accent,
                );
                if oresp.clicked() {
                    action = Some(Action::OpenDefault);
                }
                // Key hints, centered when there is room.
                if width >= 560.0 && orect.left() > 340.0 {
                    let mut kx = width / 2.0 - 100.0;
                    for (label, key_w) in [("Left", 30.0), ("Right", 34.0)] {
                        let krect = boxed(kx, fcy - 9.0, key_w, 18.0);
                        paint_keycap(ui.painter(), &palette, label, krect, 9.0);
                        kx += key_w + 3.0;
                    }
                    let bgal = ui.painter().layout_no_wrap(
                        "Browse".into(),
                        FontId::proportional(10.5),
                        palette.muted,
                    );
                    let browse_w = bgal.size().x;
                    ui.painter()
                        .galley(at(kx, fcy - bgal.size().y / 2.0), bgal, palette.muted);
                    kx += browse_w + 10.0;
                    let erect = boxed(kx, fcy - 9.0, 28.0, 18.0);
                    paint_keycap(ui.painter(), &palette, "Esc", erect, 9.0);
                    let cgal = ui.painter().layout_no_wrap(
                        "Close".into(),
                        FontId::proportional(10.5),
                        palette.muted,
                    );
                    ui.painter().galley(
                        at(kx + 33.0, fcy - cgal.size().y / 2.0),
                        cgal,
                        palette.muted,
                    );
                }
            });
        if let Some((act, path)) = path_action {
            self.run_path_action(act, &path);
        } else if let Some(act) = action {
            self.handle_action(act, 1);
        }
        if move_cursor != 0 {
            self.pane().focused_mut().move_cursor(move_cursor);
        }
        if close {
            self.quick_look = false;
        }
    }

    fn pump_update(&mut self, ctx: &egui::Context) {
        let received = self.update_rx.as_ref().map(|rx| rx.try_recv());
        match received {
            Some(Ok(result)) => {
                self.update_rx = None;
                self.update_busy = false;
                self.update_status = Some(match result {
                    Ok(check) => check.message(),
                    Err(err) => err,
                });
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(150));
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.update_rx = None;
                self.update_busy = false;
                self.update_status = Some("The update check stopped".into());
            }
            None => {}
        }
    }

    fn sync_store(&mut self, ctx: &egui::Context) {
        if self.prefs_dirty {
            self.prefs_dirty = false;
            let prefs = self.prefs.clone();
            if let Some(store) = &mut self.store {
                store.update(|current| *current = prefs);
            }
            self.look_key.clear();
        }
        if let Some(store) = &mut self.store {
            let tick = store.tick(std::time::Instant::now());
            if let Some(deadline) = tick.next_deadline {
                let now = std::time::Instant::now();
                if deadline > now {
                    ctx.request_repaint_after(deadline - now);
                }
            }
        }
    }
}

impl Nimbus {
    /// Keeps one trackpad or wheel gesture on its stronger axis, so horizontal Miller panning
    /// cannot move the column vertically at the same time (and the reverse).
    fn set_drawn_titlebar(&mut self, drawn: bool, ctx: &egui::Context) {
        let value = if drawn { "drawn" } else { "system" };
        if self.prefs.appearance.titlebar == value {
            return;
        }
        self.prefs.appearance.titlebar = value.to_string();
        self.mark_dirty();
        #[cfg(target_os = "macos")]
        {
            let _ = ctx;
            self.note("Titlebar change applies after restart");
        }
        #[cfg(not(target_os = "macos"))]
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(!drawn));
            self.drawn_titlebar = drawn;
        }
    }

    /// Adds edge drag areas for borderless drawn titlebar mode.
    fn draw_window_resize_edges(&self, ctx: &egui::Context) {
        if !self.drawn_titlebar || cfg!(target_os = "macos") {
            return;
        }
        let screen = ctx.content_rect();
        let edge = 6.0;
        let corner = 12.0;
        let (l, t, r, b) = (screen.left(), screen.top(), screen.right(), screen.bottom());
        let strips = [
            (
                egui::Rect::from_min_max(Pos2::new(l + corner, t), Pos2::new(r - corner, t + edge)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::North),
                egui::CursorIcon::ResizeVertical,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(l + corner, b - edge), Pos2::new(r - corner, b)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::South),
                egui::CursorIcon::ResizeVertical,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(l, t + corner), Pos2::new(l + edge, b - corner)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::West),
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(r - edge, t + corner), Pos2::new(r, b - corner)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::East),
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(l, t), Pos2::new(l + corner, t + corner)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::NorthWest),
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(r - corner, t), Pos2::new(r, t + corner)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::NorthEast),
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(l, b - corner), Pos2::new(l + corner, b)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthWest),
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                egui::Rect::from_min_max(Pos2::new(r - corner, b - corner), Pos2::new(r, b)),
                egui::ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast),
                egui::CursorIcon::ResizeNwSe,
            ),
        ];
        for (index, (rect, command, cursor)) in strips.into_iter().enumerate() {
            let response = egui::Area::new(egui::Id::unique(("window-resize-edge", index)))
                .order(egui::Order::Foreground)
                .fixed_pos(rect.min)
                .show(ctx, |ui| {
                    let (_, response) = ui.allocate_exact_size(rect.size(), Sense::drag());
                    response
                })
                .inner;
            if response.hovered() {
                ctx.set_cursor_icon(cursor);
            }
            if response.drag_started() {
                ctx.send_viewport_cmd(command);
            }
        }
    }

    fn lock_scroll_axis(&mut self, ctx: &egui::Context) {
        let (delta, scrolling) = ctx.input(|i| (i.smooth_scroll_delta(), i.is_scrolling()));
        if !scrolling {
            self.scroll_axis = None;
            return;
        }
        if delta == Vec2::ZERO {
            return;
        }
        let axis = *self.scroll_axis.get_or_insert_with(|| {
            if delta.x.abs() > delta.y.abs() {
                ScrollAxis::Horizontal
            } else {
                ScrollAxis::Vertical
            }
        });
        ctx.input_mut(|i| match axis {
            ScrollAxis::Horizontal => i.smooth_scroll_delta.y = 0.0,
            ScrollAxis::Vertical => i.smooth_scroll_delta.x = 0.0,
        });
    }
}

impl eframe::App for Nimbus {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.watch_flag.swap(false, Ordering::SeqCst) {
            self.library.rescan();
            self.library.resolve();
            self.clear_caches();
            self.look_key.clear();
        }
        self.apply_look(&ctx);
        let window_focused = ctx.input(|i| i.focused);
        if window_focused && !self.window_focused {
            self.refresh_places();
            self.clear_caches();
            self.pane().reload_focused_pending();
        }
        self.window_focused = window_focused;
        let current_path = self.pane_ref().path();
        if current_path != self.last_path {
            self.last_path = current_path.clone();
            self.record_recent(&current_path);
        }
        self.ensure_folder_watch();
        if self.folder_watch_problem.swap(false, Ordering::SeqCst) {
            self.note("Folder watch unavailable here. Press Ctrl+R to refresh.");
        }
        if self.folder_flag.swap(false, Ordering::SeqCst) {
            self.folder_changed_at = Some(std::time::Instant::now());
        }
        if let Some(changed) = self.folder_changed_at {
            const FOLDER_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(250);
            let elapsed = changed.elapsed();
            if elapsed >= FOLDER_DEBOUNCE {
                self.folder_changed_at = None;
                log::debug!(
                    "folder changed on disk, re-reading: {}",
                    self.watched_folder.display()
                );
                self.clear_caches();
                self.pane().reload_focused_pending();
            } else {
                ctx.request_repaint_after(FOLDER_DEBOUNCE - elapsed);
            }
        }
        self.lock_scroll_axis(&ctx);
        self.on_keys(&ctx);
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            let dest = self.pane_ref().path();
            let mut sources = Vec::new();
            let mut decisions = BTreeMap::new();
            for source in dropped {
                let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned())
                else {
                    continue;
                };
                let target = dest.join(&name);
                if std::fs::symlink_metadata(&target).is_ok() {
                    decisions.insert(target, Conflict::KeepBoth);
                }
                sources.push(source);
            }
            if !sources.is_empty() {
                self.start_transfer_task(TransferTask {
                    sources,
                    dest,
                    cut: false,
                    policy: Conflict::KeepBoth,
                    decisions,
                });
            }
        }
        self.pump_listings(&ctx);
        self.pump_ops();
        self.pump_search();
        self.pump_archive_connect();
        self.pump_update(&ctx);
        self.draw_top(ui, frame);
        self.draw_status(ui);
        // Tiling window managers give the app any size the layout has left. Below these widths the
        // sidebar and the preview step aside so the columns keep their room.
        let width = ui.available_width();
        let sidebar = sidebar_visible(self.prefs.files.show_sidebar, width);
        let sidebar_bg = self.library.palette.sidebar;
        self.draw_preview(ui);
        if sidebar {
            let default_width = self.prefs.files.sidebar_width.clamp(180.0, 340.0);
            let panel = egui::Panel::left("places")
                .resizable(true)
                .default_size(default_width)
                .size_range(180.0..=340.0)
                .frame(egui::Frame::NONE.fill(sidebar_bg))
                .show(ui, |ui| {
                    ui.painter().rect_filled(ui.max_rect(), 0, sidebar_bg);
                    self.draw_sidebar(ui);
                });
            let width = panel.response.rect.width();
            if (width - self.prefs.files.sidebar_width).abs() > 1.5 {
                self.prefs.files.sidebar_width = width;
                self.mark_dirty();
            }
        }
        self.draw_central(ui);
        self.player.refresh();
        let drag_paths =
            egui::DragAndDrop::payload::<DragFiles>(&ctx).map(|payload| payload.paths.clone());
        if let Some(problem) = self.os_drag.tick(&ctx, drag_paths) {
            self.note(problem);
        }
        self.draw_drag_ghost(&ctx);
        self.draw_dialogs(&ctx);
        self.draw_quick_look(&ctx);
        self.draw_window_resize_edges(&ctx);
        self.pump_listings(&ctx);
        self.sync_store(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let tabs: Vec<String> = self
            .tabs
            .iter()
            .map(|tab| {
                let index = tab.active.min(tab.panes.len() - 1);
                tab.panes[index].path().display().to_string()
            })
            .collect();
        if let Some(store) = &mut self.store {
            store.update(|prefs| prefs.general.session_tabs = tabs);
            let _ = store.flush();
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {}
}

// ---- free drawing helpers -----------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn draw_pane(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    palette: &Palette,
    files: &FilesPrefs,
    thumbs: &mut ThumbCache,
    texts: &mut TextCache,
    folders: &mut FolderCache,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    out: &mut PaneOutput,
) {
    match pane.view {
        ViewMode::Miller => draw_miller(
            ui, pane, palette, files, thumbs, texts, folders, native, player, ctx, out,
        ),
        ViewMode::Grid => draw_grid(ui, pane, palette, files, thumbs, ctx, out),
        ViewMode::Columns => draw_list(ui, pane, palette, files, out),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_miller(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    palette: &Palette,
    files: &FilesPrefs,
    thumbs: &mut ThumbCache,
    texts: &mut TextCache,
    folders: &mut FolderCache,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    out: &mut PaneOutput,
) {
    egui::ScrollArea::horizontal()
        .id_salt("miller-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let mut focused_rect: Option<egui::Rect> = None;
                let mut folder_rect: Option<egui::Rect> = None;
                let recenter = pane.columns.iter().any(|column| column.scroll_to_cursor);
                let cursor_entry = pane.focused().cursor_entry().cloned();
                let cursor_dir = cursor_entry
                    .as_ref()
                    .filter(|entry| entry.is_dir())
                    .map(|entry| entry.path.clone());
                match cursor_dir.clone() {
                    Some(dir) => {
                        let next_matches = pane
                            .columns
                            .get(pane.focus + 1)
                            .is_some_and(|column| column.path == dir);
                        if !next_matches {
                            pane.columns.truncate(pane.focus + 1);
                            pane.columns.push(Column::new(dir));
                        }
                    }
                    None if !pane.columns.is_empty() => {
                        pane.columns.truncate(pane.focus + 1);
                    }
                    None => {}
                }
                // A click in a parent column can drop or open columns, so the count can change
                // while the columns are drawn.
                let mut index = 0;
                while index < pane.columns.len() {
                    let rect = draw_column(ui, pane, index, palette, files, folders, ctx, out);
                    if index == pane.focus {
                        focused_rect = Some(rect);
                    } else if index == pane.focus + 1 {
                        folder_rect = Some(rect);
                    }
                    index += 1;
                }
                let target = cursor_entry;
                let is_selected_folder = target.as_ref().is_some_and(|entry| {
                    entry.is_dir() && cursor_dir.as_ref() == Some(&entry.path)
                });
                let preview_rect = if pane.preview && !is_selected_folder {
                    Some(draw_preview_column(
                        ui,
                        pane,
                        palette,
                        files,
                        thumbs,
                        texts,
                        folders,
                        native,
                        player,
                        ctx,
                        target.as_ref(),
                        out,
                    ))
                } else {
                    None
                };
                let follow_rect = if is_selected_folder {
                    folder_rect
                } else {
                    preview_rect
                };
                let keep = match (focused_rect, follow_rect) {
                    (Some(a), Some(b)) => Some(a.union(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                if (recenter || out.recenter)
                    && let Some(keep) = keep
                {
                    ui.scroll_to_rect(keep, None);
                }
                ui.allocate_space(Vec2::new(
                    ui.available_width().max(40.0),
                    ui.available_height(),
                ));
            });
        });
}

fn draw_entry_context_menu(
    ui: &mut egui::Ui,
    path: &Path,
    is_dir: bool,
) -> (Option<Action>, Option<(Action, PathBuf)>) {
    let target = path.to_path_buf();
    let mut action: Option<Action> = None;
    let mut path_action: Option<(Action, PathBuf)> = None;
    let mut path_item = |ui: &mut egui::Ui, label: &str, act: Action| {
        if ui.button(label).clicked() {
            path_action = Some((act, target.clone()));
            ui.close();
        }
    };
    if ui.button("Open").clicked() {
        action = Some(Action::Enter);
        ui.close();
    }
    path_item(ui, "Open with the default app", Action::OpenDefault);
    path_item(ui, "Reveal in File Manager", Action::Reveal);
    path_item(ui, "Open with…", Action::OpenWith);
    path_item(ui, "Copy path", Action::CopyPath);
    path_item(ui, "Edit in external editor", Action::EditExternal);
    if fm_fs::can_print() {
        path_item(ui, "Print", Action::Print);
    }
    ui.separator();
    if ui.button("Copy").clicked() {
        action = Some(Action::Copy);
        ui.close();
    }
    if ui.button("Cut").clicked() {
        action = Some(Action::Cut);
        ui.close();
    }
    if ui.button("Paste").clicked() {
        action = Some(Action::Paste);
        ui.close();
    }
    ui.separator();
    if ui.button("Rename").clicked() {
        action = Some(Action::Rename);
        ui.close();
    }
    if ui.button("Move to Trash").clicked() {
        action = Some(Action::Delete);
        ui.close();
    }
    if ui.button("Delete permanently").clicked() {
        action = Some(Action::DeletePermanent);
        ui.close();
    }
    ui.separator();
    if ui.button("New folder here").clicked() {
        action = Some(Action::NewFolder);
        ui.close();
    }
    if ui.button("Extract archive…").clicked() {
        action = Some(Action::ExtractArchive);
        ui.close();
    }
    if ui.button("Compress…").clicked() {
        action = Some(Action::Compress);
        ui.close();
    }
    if ui.button("Batch rename…").clicked() {
        action = Some(Action::BatchRename);
        ui.close();
    }
    if ui.button("Properties").clicked() {
        action = Some(Action::Properties);
        ui.close();
    }
    if ui
        .button(if is_dir {
            "Pin this folder"
        } else {
            "Pin this file"
        })
        .clicked()
    {
        path_action = Some((Action::Pin, target));
        ui.close();
    }
    (action, path_action)
}

#[allow(clippy::too_many_arguments)]
fn draw_column(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    index: usize,
    palette: &Palette,
    files: &FilesPrefs,
    folders: &mut FolderCache,
    ctx: &egui::Context,
    out: &mut PaneOutput,
) -> egui::Rect {
    let width = files.column_width;
    let focused = pane.focus == index;
    let row_h = 32.0 * ui_density(ui);
    let height = ui.available_height().max(row_h * 4.0);
    let mut open: Option<PathBuf> = None;
    let mut sort: Option<SortSpec> = None;
    let mut dropped_on_row = false;
    let column_path = pane.columns[index].path.clone();
    let next_path = pane
        .columns
        .get(index + 1)
        .map(|column| column.path.clone());

    let inner = ui
        .allocate_ui_with_layout(
            Vec2::new(width, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                ui.set_height(height);
                ui.spacing_mut().item_spacing.y = 0.0;
                let bg = if index.is_multiple_of(2) {
                    palette.column
                } else {
                    palette::mix(palette.column, palette.raised, 0.12)
                };
                ui.painter().rect_filled(ui.max_rect(), 0, bg);
                ui.painter().vline(
                    ui.max_rect().right() - 0.5,
                    ui.max_rect().y_range(),
                    Stroke::new(1.0, palette.border),
                );
                let header = column_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| column_path.display().to_string());
                let header = truncate(&header, 40).to_uppercase();
                let visible_len = pane.columns[index].visible.len();
                let (head_rect, head_resp) =
                    ui.allocate_exact_size(Vec2::new(width, 39.0), Sense::click());
                if head_resp.hovered() {
                    ui.painter().rect_filled(head_rect, 0, palette.fill_quiet);
                }
                let label_gal =
                    ui.painter()
                        .layout_no_wrap(header, FontId::proportional(10.5), palette.muted);
                ui.painter().galley(
                    Pos2::new(
                        head_rect.left() + 16.0,
                        head_rect.center().y - label_gal.size().y / 2.0,
                    ),
                    label_gal,
                    palette.muted,
                );
                let count_gal = ui.painter().layout_no_wrap(
                    visible_len.to_string(),
                    FontId::proportional(10.0),
                    palette.faint,
                );
                ui.painter().galley(
                    Pos2::new(
                        head_rect.right() - 32.0 - count_gal.size().x,
                        head_rect.center().y - count_gal.size().y / 2.0,
                    ),
                    count_gal,
                    palette.faint,
                );
                icons::chevron_down(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        Pos2::new(head_rect.right() - 20.0, head_rect.center().y),
                        Vec2::splat(10.0),
                    ),
                    palette.faint,
                    1.6,
                );
                ui.painter().hline(
                    head_rect.x_range(),
                    head_rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.border),
                );
                let spec = pane.spec;
                egui::Popup::menu(&head_resp).show(|ui| {
                    for key in SortKey::ALL {
                        if ui.selectable_label(spec.key == key, key.label()).clicked() {
                            sort = Some(SortSpec { key, ..spec });
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.selectable_label(spec.descending, "Descending").clicked() {
                        sort = Some(SortSpec {
                            descending: !spec.descending,
                            ..spec
                        });
                        ui.close();
                    }
                    if ui
                        .selectable_label(spec.dirs_first, "Folders first")
                        .clicked()
                    {
                        sort = Some(SortSpec {
                            dirs_first: !spec.dirs_first,
                            ..spec
                        });
                        ui.close();
                    }
                });
                let mut folder_action: Option<Action> = None;
                let mut folder_path_action: Option<(Action, PathBuf)> = None;
                egui::Popup::context_menu(&head_resp)
                    .id(head_resp.id.with("folder-menu"))
                    .show(|ui| {
                        let (action, path_action) = draw_entry_context_menu(ui, &column_path, true);
                        folder_action = action;
                        folder_path_action = path_action;
                    });
                if head_resp.secondary_clicked() && index > 0 {
                    let parent_index = index - 1;
                    if let Some(pos) = pane.columns[parent_index]
                        .entries
                        .iter()
                        .position(|entry| entry.path == column_path)
                    {
                        pane.focus = parent_index;
                        out.recenter = true;
                        out.focus_pane = Some(parent_index);
                        if !pane.columns[parent_index].selected.contains(&pos) {
                            pane.columns[parent_index].select_only(pos);
                        }
                    }
                }
                if let Some(action) = folder_action {
                    out.context_action = Some(action);
                    if index > 0 {
                        out.focus_pane = Some(index - 1);
                    }
                }
                if let Some((action, path)) = folder_path_action {
                    out.path_action = Some((action, path));
                }
                let cursor_visible = pane.columns[index].cursor.and_then(|cursor| {
                    pane.columns[index]
                        .visible
                        .iter()
                        .position(|i| *i == cursor)
                });
                let scroll_to_cursor = pane.columns[index].scroll_to_cursor;
                if visible_len == 0 {
                    let message = if pane.columns[index].loading {
                        "Loading…"
                    } else if pane.columns[index].filter.is_empty() {
                        "This folder is empty"
                    } else {
                        "No name matches the filter"
                    };
                    let gal = ui.painter().layout_no_wrap(
                        message.into(),
                        FontId::proportional(11.5),
                        palette.muted,
                    );
                    ui.painter().galley(
                        Pos2::new(ui.cursor().left() + 16.0, ui.cursor().top() + 14.0),
                        gal,
                        palette.muted,
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt(("column", index))
                    .auto_shrink([false, false])
                    .show_rows(ui, row_h, visible_len, |ui, range| {
                        if scroll_to_cursor && let Some(position) = cursor_visible {
                            let step = row_h + ui.spacing().item_spacing.y;
                            let top = ui.cursor().top()
                                + position.saturating_sub(range.start) as f32 * step;
                            let rect = egui::Rect::from_min_size(
                                Pos2::new(ui.cursor().left(), top),
                                Vec2::new(width, row_h),
                            );
                            ui.scroll_to_rect(rect, None);
                        }
                        for position in range {
                            let entry_index = match pane.columns[index].visible.get(position) {
                                Some(index) => *index,
                                None => continue,
                            };
                            let entry = match pane.columns[index].entries.get(entry_index) {
                                Some(entry) => entry.clone(),
                                None => continue,
                            };
                            let selected = pane.columns[index].selected.contains(&entry_index);
                            let primary = selected && focused;
                            let ancestor = !primary
                                && (selected
                                    || (entry.is_dir() && next_path.as_ref() == Some(&entry.path)));
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(width, row_h),
                                Sense::click_and_drag(),
                            );
                            let inner = egui::Rect::from_min_max(
                                Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
                                Pos2::new(rect.right() - 4.0, rect.bottom() - 2.0),
                            );
                            if primary {
                                ui.painter().rect_filled(inner, 8, palette.fill_strong);
                                ui.painter().rect_stroke(
                                    inner,
                                    8,
                                    Stroke::new(1.0, palette.accent_border),
                                    StrokeKind::Inside,
                                );
                            } else if ancestor || response.hovered() {
                                ui.painter().rect_filled(inner, 8, palette.fill_quiet);
                            }
                            let color = entry_color(&entry, palette);
                            let icon_rect = egui::Rect::from_center_size(
                                Pos2::new(inner.left() + 24.0, rect.center().y),
                                Vec2::splat(16.0),
                            );
                            icons::entry_icon(ui.painter(), icon_rect, &entry, color, palette);
                            let text_color = if primary || ancestor {
                                palette.text
                            } else {
                                text_secondary(palette)
                            };
                            let show_meta = entry.size.is_some() && !ancestor;
                            let meta = entry.size.map(human_size).unwrap_or_default();
                            let meta_gal = show_meta.then(|| {
                                ui.painter().layout_no_wrap(
                                    meta,
                                    FontId::proportional(10.5),
                                    palette.faint,
                                )
                            });
                            let right_reserve = if ancestor {
                                24.0
                            } else if let Some(gal) = &meta_gal {
                                gal.size().x + 22.0
                            } else {
                                12.0
                            };
                            let name_width = (width - 42.0 - right_reserve).max(24.0);
                            let font = FontId::proportional(12.5);
                            let name = fit_text(ui, &entry.name, &font, text_color, name_width);
                            ui.painter().galley(
                                Pos2::new(
                                    inner.left() + 34.0,
                                    rect.center().y - name.size().y / 2.0,
                                ),
                                name,
                                text_color,
                            );
                            if ancestor {
                                icons::chevron_right(
                                    ui.painter(),
                                    egui::Rect::from_center_size(
                                        Pos2::new(inner.right() - 14.0, rect.center().y),
                                        Vec2::splat(10.0),
                                    ),
                                    palette.accent,
                                    1.8,
                                );
                            } else if let Some(gal) = meta_gal {
                                ui.painter().galley(
                                    Pos2::new(
                                        inner.right() - 12.0 - gal.size().x,
                                        rect.center().y - gal.size().y / 2.0,
                                    ),
                                    gal,
                                    palette.faint,
                                );
                            }
                            if response.clicked() {
                                pane.focus = index;
                                out.recenter = true;
                                if index + 1 < pane.columns.len() {
                                    pane.columns.truncate(index + 1);
                                }
                                let modifiers = ui.input(|i| i.modifiers);
                                if modifiers.shift {
                                    pane.columns[index].extend_to(entry_index);
                                } else if modifiers.command || modifiers.ctrl {
                                    pane.columns[index].toggle(entry_index);
                                } else {
                                    pane.columns[index].select_only(entry_index);
                                    if entry.is_dir() {
                                        open = Some(entry.path.clone());
                                    }
                                }
                            }
                            if response.double_clicked() {
                                pane.focus = index;
                                out.recenter = true;
                                pane.columns[index].select_only(entry_index);
                                if entry.is_dir() {
                                    open = Some(entry.path.clone());
                                } else {
                                    out.open = Some(entry.path.clone());
                                }
                            }
                            let drag_paths: Vec<PathBuf> =
                                if pane.columns[index].selected.contains(&entry_index) {
                                    pane.columns[index]
                                        .selected_entries()
                                        .iter()
                                        .map(|row| row.path.clone())
                                        .collect()
                                } else {
                                    vec![entry.path.clone()]
                                };
                            response.dnd_set_drag_payload(DragFiles { paths: drag_paths });
                            if entry.is_dir() {
                                if response.dnd_hover_payload::<DragFiles>().is_some() {
                                    ui.painter().rect_stroke(
                                        inner,
                                        8,
                                        Stroke::new(1.5, palette.accent),
                                        StrokeKind::Inside,
                                    );
                                }
                                if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                                    let copy = ui.input(|i| i.modifiers.alt);
                                    out.drops.push(DropAction {
                                        sources: payload.paths.clone(),
                                        dest: entry.path.clone(),
                                        copy,
                                    });
                                    dropped_on_row = true;
                                }
                            }
                            if response.secondary_clicked() {
                                pane.focus = index;
                                out.recenter = true;
                                out.focus_pane = Some(index);
                                if !pane.columns[index].selected.contains(&entry_index) {
                                    pane.columns[index].select_only(entry_index);
                                }
                            }
                            let mut menu_action: Option<Action> = None;
                            let mut menu_path_action: Option<(Action, PathBuf)> = None;
                            response.context_menu(|ui| {
                                let (action, path_action) =
                                    draw_entry_context_menu(ui, &entry.path, entry.is_dir());
                                menu_action = action;
                                menu_path_action = path_action;
                            });
                            if let Some(action) = menu_action {
                                out.context_action = Some(action);
                                out.focus_pane = Some(index);
                            }
                            if let Some((action, path)) = menu_path_action {
                                out.path_action = Some((action, path));
                                out.focus_pane = Some(index);
                            }
                            if files.hover_peek && entry.is_dir() {
                                let peek_path = entry.path.clone();
                                let _ = response.on_hover_ui(|ui| {
                                    if let Some(listing) = folders.listing(ctx, &peek_path) {
                                        ui.label(format!("{} item(s)", listing.entries.len()));
                                        for row in listing.entries.iter().take(20) {
                                            let suffix = if row.is_dir() { "/" } else { "" };
                                            ui.label(format!("{}{suffix}", row.name));
                                        }
                                        if listing.entries.len() > 20 {
                                            ui.label(format!(
                                                "…and {} more",
                                                listing.entries.len() - 20
                                            ));
                                        }
                                    } else {
                                        ui.label("Loading…");
                                    }
                                });
                            }
                        }
                    });
                if pane.columns[index].scroll_to_cursor {
                    pane.columns[index].scroll_to_cursor = false;
                }
                if let Some(error) = pane.columns[index].error.clone() {
                    ui.label(
                        egui::RichText::new(error.to_string())
                            .small()
                            .color(palette.danger),
                    );
                }
            },
        )
        .response;

    if !dropped_on_row
        && let Some(payload) = inner.dnd_release_payload::<DragFiles>()
        && let Some(column) = pane.columns.get(index)
    {
        let copy = ui.input(|i| i.modifiers.alt);
        out.drops.push(DropAction {
            sources: payload.paths.clone(),
            dest: column.path.clone(),
            copy,
        });
    }
    if let Some(spec) = sort {
        out.sort = Some(spec);
    }
    if let Some(path) = open {
        pane.focus = index;
        pane.open_folder_pending(path);
    }
    inner.rect
}

fn draw_grid(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    palette: &Palette,
    _files: &FilesPrefs,
    thumbs: &mut ThumbCache,
    ctx: &egui::Context,
    out: &mut PaneOutput,
) {
    let index = pane.focus;
    let mut dropped_on_row = false;
    let available = ui.available_width();
    let cell = 104.0 * ui_density(ui).clamp(0.75, 1.35);
    let per_row = ((available / cell).floor() as usize).max(1);
    let len = pane.columns[index].visible.len();
    let loading = pane.columns[index].loading;
    let error = pane.columns[index].error.clone();
    if len == 0 && loading {
        ui.label(egui::RichText::new("Loading…").small().color(palette.muted));
    }
    if let Some(error) = error {
        ui.label(
            egui::RichText::new(error.to_string())
                .small()
                .color(palette.danger),
        );
    }
    let rows = len.div_ceil(per_row);
    let row_h = cell + 10.0;
    let scroll_to_cursor = pane.columns[index].scroll_to_cursor;
    let cursor_row = pane.columns[index].cursor.and_then(|cursor| {
        pane.columns[index]
            .visible
            .iter()
            .position(|i| *i == cursor)
            .map(|position| position / per_row)
    });
    egui::ScrollArea::vertical()
        .id_salt("grid")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, rows, |ui, range| {
            if scroll_to_cursor && let Some(row) = cursor_row {
                let step = row_h + ui.spacing().item_spacing.y;
                let top = ui.cursor().top() + row.saturating_sub(range.start) as f32 * step;
                let rect = egui::Rect::from_min_size(
                    Pos2::new(ui.cursor().left(), top),
                    Vec2::new(ui.available_width(), cell + 6.0),
                );
                ui.scroll_to_rect(rect, None);
            }
            for row in range {
                ui.horizontal(|ui| {
                    for column in 0..per_row {
                        let position = row * per_row + column;
                        let Some(entry_index) = pane.columns[index].visible.get(position).copied()
                        else {
                            continue;
                        };
                        let Some(entry) = pane.columns[index].entries.get(entry_index).cloned()
                        else {
                            continue;
                        };
                        let selected = pane.columns[index].selected.contains(&entry_index);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(cell, cell + 6.0),
                            Sense::click_and_drag(),
                        );
                        if selected {
                            ui.painter().rect_filled(rect, 8, palette.fill_strong);
                            ui.painter().rect_stroke(
                                rect,
                                8,
                                Stroke::new(1.0, palette.accent_border),
                                StrokeKind::Inside,
                            );
                        } else if response.hovered() {
                            ui.painter().rect_filled(rect, 8, palette.fill_quiet);
                        }
                        let icon_area = egui::Rect::from_min_size(
                            rect.min + Vec2::new(6.0, 4.0),
                            Vec2::splat(cell - 12.0),
                        );
                        if preview::is_image(&entry.path) {
                            if let Some(texture) =
                                thumbs.texture(ctx, &entry.path, preview::THUMB_MAX)
                            {
                                let size = texture.size_vec2();
                                let scale = (icon_area.width() / size.x)
                                    .min(icon_area.height() / size.y)
                                    .min(1.5);
                                let image_rect =
                                    egui::Rect::from_center_size(icon_area.center(), size * scale);
                                ui.painter().image(
                                    texture.id(),
                                    image_rect,
                                    egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                        } else {
                            icons::entry_icon(
                                ui.painter(),
                                egui::Rect::from_center_size(icon_area.center(), Vec2::splat(34.0)),
                                &entry,
                                entry_color(&entry, palette),
                                palette,
                            );
                        }
                        let color = if selected {
                            palette.text
                        } else {
                            text_secondary(palette)
                        };
                        let font = FontId::proportional(12.0);
                        let galley = fit_text(ui, &entry.name, &font, color, cell - 10.0);
                        let text_pos = Pos2::new(
                            rect.center().x - galley.size().x / 2.0,
                            rect.max.y - galley.size().y - 1.0,
                        );
                        ui.painter().galley(text_pos, galley, color);
                        let drag_paths: Vec<PathBuf> = if selected {
                            pane.columns[index]
                                .selected_entries()
                                .iter()
                                .map(|row| row.path.clone())
                                .collect()
                        } else {
                            vec![entry.path.clone()]
                        };
                        response.dnd_set_drag_payload(DragFiles { paths: drag_paths });
                        if entry.is_dir() {
                            if response.dnd_hover_payload::<DragFiles>().is_some() {
                                ui.painter().rect_stroke(
                                    rect,
                                    8,
                                    Stroke::new(1.5, palette.accent),
                                    StrokeKind::Inside,
                                );
                            }
                            if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                                let copy = ui.input(|i| i.modifiers.alt);
                                out.drops.push(DropAction {
                                    sources: payload.paths.clone(),
                                    dest: entry.path.clone(),
                                    copy,
                                });
                                dropped_on_row = true;
                            }
                        }
                        if response.clicked() {
                            pane.focus = index;
                            pane.columns[index].select_only(entry_index);
                        }
                        if response.double_clicked() {
                            if entry.is_dir() {
                                pane.open_folder_pending(entry.path.clone());
                            } else {
                                let _ = open::that(&entry.path);
                            }
                        }
                    }
                });
            }
        });
    if pane.columns[index].scroll_to_cursor {
        pane.columns[index].scroll_to_cursor = false;
    }
    if !dropped_on_row {
        let bg = ui.interact(
            ui.max_rect(),
            ui.scope_id().with(("grid-drop-bg", index)),
            Sense::hover(),
        );
        if let Some(payload) = bg.dnd_release_payload::<DragFiles>() {
            let copy = ui.input(|i| i.modifiers.alt);
            out.drops.push(DropAction {
                sources: payload.paths.clone(),
                dest: pane.columns[index].path.clone(),
                copy,
            });
        }
    }
}

fn draw_list(
    ui: &mut egui::Ui,
    pane: &mut Pane,
    palette: &Palette,
    _files: &FilesPrefs,
    out: &mut PaneOutput,
) {
    let index = pane.focus;
    let row_h = 30.0 * ui_density(ui);
    let len = pane.columns[index].visible.len();
    let loading = pane.columns[index].loading;
    let error = pane.columns[index].error.clone();
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_space(26.0);
        for (label, key) in [
            ("Name", SortKey::Name),
            ("Size", SortKey::Size),
            ("Modified", SortKey::Modified),
            ("Kind", SortKey::Kind),
        ] {
            let active = pane.spec.key == key;
            let color = if active {
                palette.accent_text
            } else {
                palette.muted
            };
            if ui
                .selectable_label(active, egui::RichText::new(label).small().color(color))
                .clicked()
            {
                out.sort = Some(SortSpec {
                    key,
                    descending: active && !pane.spec.descending,
                    ..pane.spec
                });
            }
            ui.add_space(8.0);
        }
    });
    ui.separator();
    if let Some(error) = error {
        ui.label(
            egui::RichText::new(error.to_string())
                .small()
                .color(palette.danger),
        );
    }
    if len == 0 && loading {
        ui.label(egui::RichText::new("Loading…").small().color(palette.muted));
    }
    let mut open: Option<PathBuf> = None;
    let mut dropped_on_row = false;
    let scroll_to_cursor = pane.columns[index].scroll_to_cursor;
    let cursor_pos = pane.columns[index].cursor.and_then(|cursor| {
        pane.columns[index]
            .visible
            .iter()
            .position(|i| *i == cursor)
    });
    egui::ScrollArea::vertical()
        .id_salt("list")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, len, |ui, range| {
            if scroll_to_cursor && let Some(position) = cursor_pos {
                let step = row_h + ui.spacing().item_spacing.y;
                let top = ui.cursor().top() + position.saturating_sub(range.start) as f32 * step;
                let rect = egui::Rect::from_min_size(
                    Pos2::new(ui.cursor().left(), top),
                    Vec2::new(width, row_h),
                );
                ui.scroll_to_rect(rect, None);
            }
            for position in range {
                let Some(entry_index) = pane.columns[index].visible.get(position).copied() else {
                    continue;
                };
                let Some(entry) = pane.columns[index].entries.get(entry_index).cloned() else {
                    continue;
                };
                let selected = pane.columns[index].selected.contains(&entry_index);
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click_and_drag());
                let inner = egui::Rect::from_min_max(
                    Pos2::new(rect.left() + 4.0, rect.top() + 1.0),
                    Pos2::new(rect.right() - 4.0, rect.bottom() - 1.0),
                );
                if selected {
                    ui.painter().rect_filled(inner, 8, palette.fill_strong);
                    ui.painter().rect_stroke(
                        inner,
                        8,
                        Stroke::new(1.0, palette.accent_border),
                        StrokeKind::Inside,
                    );
                } else if response.hovered() {
                    ui.painter().rect_filled(inner, 8, palette.fill_quiet);
                }
                let color = if selected {
                    palette.text
                } else {
                    text_secondary(palette)
                };
                icons::entry_icon(
                    ui.painter(),
                    egui::Rect::from_center_size(
                        Pos2::new(inner.left() + 24.0, rect.center().y),
                        Vec2::splat(16.0),
                    ),
                    &entry,
                    entry_color(&entry, palette),
                    palette,
                );
                let name = fit_text(
                    ui,
                    &entry.name,
                    &FontId::proportional(12.5),
                    color,
                    width * 0.55,
                );
                ui.painter().galley(
                    Pos2::new(inner.left() + 34.0, rect.center().y - name.size().y / 2.0),
                    name,
                    color,
                );
                let size = entry.size.map(human_size).unwrap_or_default();
                let size_galley =
                    ui.painter()
                        .layout_no_wrap(size, FontId::proportional(12.0), palette.muted);
                ui.painter().galley(
                    Pos2::new(
                        rect.min.x + width * 0.62,
                        rect.min.y + (row_h - size_galley.size().y) / 2.0,
                    ),
                    size_galley,
                    palette.muted,
                );
                let age = age_text(entry.modified, std::time::SystemTime::now());
                let age_galley =
                    ui.painter()
                        .layout_no_wrap(age, FontId::proportional(12.0), palette.muted);
                ui.painter().galley(
                    Pos2::new(
                        rect.min.x + width * 0.74,
                        rect.min.y + (row_h - age_galley.size().y) / 2.0,
                    ),
                    age_galley,
                    palette.muted,
                );
                let drag_paths: Vec<PathBuf> = if selected {
                    pane.columns[index]
                        .selected_entries()
                        .iter()
                        .map(|row| row.path.clone())
                        .collect()
                } else {
                    vec![entry.path.clone()]
                };
                response.dnd_set_drag_payload(DragFiles { paths: drag_paths });
                if entry.is_dir() {
                    if response.dnd_hover_payload::<DragFiles>().is_some() {
                        ui.painter().rect_stroke(
                            inner,
                            8,
                            Stroke::new(1.5, palette.accent),
                            StrokeKind::Inside,
                        );
                    }
                    if let Some(payload) = response.dnd_release_payload::<DragFiles>() {
                        let copy = ui.input(|i| i.modifiers.alt);
                        out.drops.push(DropAction {
                            sources: payload.paths.clone(),
                            dest: entry.path.clone(),
                            copy,
                        });
                        dropped_on_row = true;
                    }
                }
                if response.clicked() {
                    pane.focus = index;
                    pane.columns[index].select_only(entry_index);
                }
                if response.double_clicked() {
                    if entry.is_dir() {
                        open = Some(entry.path.clone());
                    } else {
                        out.open = Some(entry.path.clone());
                    }
                }
            }
        });
    if !dropped_on_row {
        let bg = ui.interact(
            ui.max_rect(),
            ui.scope_id().with("list-drop-bg"),
            Sense::hover(),
        );
        if let Some(payload) = bg.dnd_release_payload::<DragFiles>() {
            let copy = ui.input(|i| i.modifiers.alt);
            out.drops.push(DropAction {
                sources: payload.paths.clone(),
                dest: pane.columns[index].path.clone(),
                copy,
            });
        }
    }
    if pane.columns[index].scroll_to_cursor {
        pane.columns[index].scroll_to_cursor = false;
    }
    if let Some(path) = open {
        pane.open_folder_pending(path);
    }
}

/// The rightmost Miller column. It previews the folder or file under the mouse, or the
/// selected row when nothing is hovered.
#[allow(clippy::too_many_arguments)]
fn draw_preview_column(
    ui: &mut egui::Ui,
    pane: &Pane,
    palette: &Palette,
    _files: &FilesPrefs,
    thumbs: &mut ThumbCache,
    texts: &mut TextCache,
    folders: &mut FolderCache,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    target: Option<&fm_core::Entry>,
    out: &mut PaneOutput,
) -> egui::Rect {
    let width = PREVIEW_W;
    let height = ui.available_height().max(120.0);
    let inner = ui
        .allocate_ui_with_layout(
            Vec2::new(width, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                ui.set_height(height);
                ui.painter().rect_filled(ui.max_rect(), 0, palette.preview);
                ui.painter().vline(
                    ui.max_rect().left() + 0.5,
                    ui.max_rect().y_range(),
                    Stroke::new(1.0, palette.border),
                );
                let card_rect = ui.max_rect().shrink2(Vec2::new(20.0, 14.0));
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(card_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                let result = draw_preview_card(
                    &mut child,
                    pane,
                    palette,
                    thumbs,
                    texts,
                    folders,
                    native,
                    player,
                    ctx,
                    target,
                    (width - 40.0).max(120.0),
                    true,
                    "preview-column",
                );
                if result.close {
                    out.context_action = Some(Action::TogglePreview);
                }
                if let Some((action, path)) = result.path_action {
                    out.path_action = Some((action, path));
                }
            },
        )
        .response;
    inner.rect
}

#[derive(Default)]
struct PreviewCardResult {
    close: bool,
    path_action: Option<(Action, PathBuf)>,
}

fn kind_chip(entry: &fm_core::Entry) -> String {
    match entry.kind {
        fm_core::EntryKind::Dir => "FOLDER".to_string(),
        fm_core::EntryKind::Symlink => "LINK".to_string(),
        fm_core::EntryKind::Special => "SPECIAL".to_string(),
        fm_core::EntryKind::File => entry
            .ext()
            .map(|ext| ext.to_uppercase())
            .unwrap_or_else(|| "FILE".into()),
    }
}

fn kind_detail(entry: &fm_core::Entry) -> String {
    match entry.kind {
        fm_core::EntryKind::Dir => "Folder".to_string(),
        fm_core::EntryKind::Symlink => "Link".to_string(),
        fm_core::EntryKind::Special => "Special file".to_string(),
        fm_core::EntryKind::File => {
            let Some(ext) = entry.ext() else {
                return "File".into();
            };
            let lower = ext.to_ascii_lowercase();
            match lower.as_str() {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tiff" | "tif" | "ico"
                | "heic" | "heif" | "avif" => format!("{} image", ext.to_uppercase()),
                "md" | "markdown" => "Markdown file".into(),
                "rs" => "Rust source".into(),
                "toml" => "TOML file".into(),
                "json" => "JSON file".into(),
                "pdf" => "PDF document".into(),
                _ => format!("{} file", ext.to_uppercase()),
            }
        }
    }
}

fn draw_chip(ui: &mut egui::Ui, palette: &Palette, text: &str, accent: bool) {
    let color = if accent {
        palette.accent_text
    } else {
        text_secondary(palette)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(10.5), color);
    let w = galley.size().x + 14.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 24.0), Sense::hover());
    let fill = if accent {
        palette.accent_soft
    } else {
        palette::mix(palette.preview, palette.raised, 0.45)
    };
    let border = if accent {
        palette.accent_border
    } else {
        palette.border
    };
    ui.painter().rect_filled(rect, 6, fill);
    ui.painter()
        .rect_stroke(rect, 6, Stroke::new(1.0, border), StrokeKind::Inside);
    ui.painter().galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
}

fn card_heading(ui: &mut egui::Ui, palette: &Palette, card_w: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(card_w, 16.0), Sense::hover());
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(10.5), palette.muted);
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley,
        palette.muted,
    );
}

/// The preview card shared by the Miller preview column and the side preview pane.
#[allow(clippy::too_many_arguments)]
fn draw_preview_card(
    ui: &mut egui::Ui,
    pane: &Pane,
    palette: &Palette,
    thumbs: &mut ThumbCache,
    texts: &mut TextCache,
    folders: &mut FolderCache,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    entry: Option<&fm_core::Entry>,
    card_w: f32,
    show_close: bool,
    id_salt: &'static str,
) -> PreviewCardResult {
    let mut result = PreviewCardResult::default();
    let viewport_h = ui.available_height().max(0.0);
    egui::ScrollArea::vertical()
        .id_salt((id_salt, "preview-card"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(card_w);
            let (head, _) = ui.allocate_exact_size(Vec2::new(card_w, 22.0), Sense::hover());
            let label = ui.painter().layout_no_wrap(
                "PREVIEW".into(),
                FontId::proportional(10.5),
                palette.muted,
            );
            ui.painter().galley(
                Pos2::new(head.left(), head.center().y - label.size().y / 2.0),
                label,
                palette.muted,
            );
            if show_close {
                let close_rect = egui::Rect::from_center_size(
                    Pos2::new(head.right() - 10.0, head.center().y),
                    Vec2::splat(22.0),
                );
                let cresp = ui.interact(
                    close_rect,
                    ui.scope_id().with(("preview-close", id_salt)),
                    Sense::click(),
                );
                if cresp.hovered() {
                    ui.painter().rect_filled(close_rect, 6, palette.fill_quiet);
                }
                icons::sidebar(
                    ui.painter(),
                    egui::Rect::from_center_size(close_rect.center(), Vec2::splat(15.0)),
                    if cresp.hovered() {
                        palette.text
                    } else {
                        palette.muted
                    },
                    1.5,
                );
                if cresp.on_hover_text("Hide preview (Ctrl+Shift+E)").clicked() {
                    result.close = true;
                }
            }
            let Some(entry) = entry else {
                ui.add_space(14.0);
                let galley = ui.painter().layout_no_wrap(
                    "Nothing to preview".into(),
                    FontId::proportional(12.0),
                    palette.muted,
                );
                ui.painter().galley(
                    Pos2::new(ui.cursor().left(), ui.cursor().top()),
                    galley,
                    palette.muted,
                );
                return;
            };
            ui.add_space(6.0);
            let title = fit_text(
                ui,
                &entry.name,
                &FontId::proportional(17.0),
                palette.text,
                card_w,
            );
            let (trect, _) =
                ui.allocate_exact_size(Vec2::new(card_w, title.size().y), Sense::hover());
            ui.painter().galley(
                Pos2::new(trect.left(), trect.center().y - title.size().y / 2.0),
                title,
                palette.text,
            );
            ui.add_space(2.0);
            let parent = entry
                .path
                .parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_default();
            let parent_galley = fit_text(
                ui,
                &parent,
                &FontId::proportional(11.5),
                palette.muted,
                card_w,
            );
            let (prect, _) =
                ui.allocate_exact_size(Vec2::new(card_w, parent_galley.size().y), Sense::hover());
            ui.painter().galley(
                Pos2::new(
                    prect.left(),
                    prect.center().y - parent_galley.size().y / 2.0,
                ),
                parent_galley,
                palette.muted,
            );
            ui.add_space(14.0);
            let content_h: f32 = if entry.is_dir() {
                190.0
            } else if preview::is_image(&entry.path) {
                (viewport_h - 190.0).clamp(200.0, 720.0)
            } else if NativeKind::for_path(&entry.path).is_some() {
                200.0
            } else {
                280.0
            };
            let (crect, _) = ui.allocate_exact_size(Vec2::new(card_w, content_h), Sense::hover());
            let mut dimensions: Option<(u32, u32)> = None;
            if entry.is_dir() {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(crect)
                        .layout(Layout::top_down(Align::Min)),
                );
                child.set_width(card_w);
                draw_folder_preview(
                    &mut child,
                    pane,
                    palette,
                    folders,
                    ctx,
                    entry,
                    card_w,
                    26.0 * ui_density(ui),
                );
            } else if preview::is_image(&entry.path) {
                if let Some(texture) = thumbs.texture(ctx, &entry.path, preview::PREVIEW_MAX) {
                    let size = texture.size_vec2();
                    dimensions = Some((size.x.round() as u32, size.y.round() as u32));
                    ui.painter().rect_filled(crect, 10, palette.bg);
                    ui.painter().rect_stroke(
                        crect,
                        10,
                        Stroke::new(1.0, palette.border),
                        StrokeKind::Inside,
                    );
                    let box_w = card_w - 2.0;
                    let box_h = content_h - 2.0;
                    let scale = (box_w / size.x.max(1.0))
                        .min(box_h / size.y.max(1.0))
                        .min(4.0);
                    let image_rect = egui::Rect::from_center_size(crect.center(), size * scale);
                    ui.painter().image(
                        texture.id(),
                        image_rect,
                        egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else if thumbs.is_pending(&entry.path, preview::PREVIEW_MAX) {
                    ui.painter().text(
                        crect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Loading image…",
                        FontId::proportional(11.5),
                        palette.muted,
                    );
                } else {
                    ui.painter().text(
                        crect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Cannot decode this image",
                        FontId::proportional(11.5),
                        palette.danger,
                    );
                }
            } else {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(crect)
                        .layout(Layout::top_down(Align::Min)),
                );
                child.set_width(card_w);
                child.set_height(content_h);
                if NativeKind::for_path(&entry.path).is_some() {
                    draw_native_preview(
                        &mut child,
                        palette,
                        native,
                        player,
                        ctx,
                        entry,
                        preview::PREVIEW_MAX,
                    );
                } else {
                    // Unknown files, including extensionless config files, try text preview.
                    draw_text_preview(&mut child, palette, texts, ctx, entry, "preview-card-text");
                }
            }
            ui.add_space(12.0);
            {
                let mut row = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(egui::Rect::from_min_size(
                            ui.cursor().min,
                            Vec2::new(card_w, 24.0),
                        ))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                row.spacing_mut().item_spacing.x = 6.0;
                draw_chip(&mut row, palette, &kind_chip(entry), true);
                if let Some((w, h)) = dimensions {
                    draw_chip(&mut row, palette, &format!("{w} × {h}"), false);
                }
                if let Some(size) = entry.size {
                    draw_chip(&mut row, palette, &human_size(size), false);
                }
                ui.add_space(24.0);
            }
            ui.add_space(12.0);
            {
                let (div, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
                ui.painter().hline(
                    div.x_range(),
                    div.center().y,
                    Stroke::new(1.0, palette.divider),
                );
            }
            ui.add_space(12.0);
            card_heading(ui, palette, card_w, "DETAILS");
            ui.add_space(8.0);
            let mut details: Vec<(String, String)> = vec![
                ("Kind".into(), kind_detail(entry)),
                (
                    "Size".into(),
                    entry.size.map(human_size).unwrap_or_else(|| "—".into()),
                ),
            ];
            if let Some((w, h)) = dimensions {
                details.push(("Dimensions".into(), format!("{w} × {h}")));
            }
            details.push((
                "Modified".into(),
                age_text(entry.modified, std::time::SystemTime::now()),
            ));
            for (label, value) in details {
                let (row, _) = ui.allocate_exact_size(Vec2::new(card_w, 26.0), Sense::hover());
                let lgal =
                    ui.painter()
                        .layout_no_wrap(label, FontId::proportional(12.0), palette.muted);
                ui.painter().galley(
                    Pos2::new(row.left(), row.center().y - lgal.size().y / 2.0),
                    lgal,
                    palette.muted,
                );
                let vgal = fit_text(
                    ui,
                    &value,
                    &FontId::proportional(12.0),
                    palette.text,
                    card_w * 0.62,
                );
                let vx = row.right() - vgal.size().x;
                ui.painter().galley(
                    Pos2::new(vx, row.center().y - vgal.size().y / 2.0),
                    vgal,
                    palette.text,
                );
            }
            ui.add_space(12.0);
            {
                let (div, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
                ui.painter().hline(
                    div.x_range(),
                    div.center().y,
                    Stroke::new(1.0, palette.divider),
                );
            }
            ui.add_space(12.0);
            card_heading(ui, palette, card_w, "ACTIONS");
            ui.add_space(8.0);
            let (orect, oresp) = ui.allocate_exact_size(Vec2::new(card_w, 40.0), Sense::click());
            let obg = if oresp.hovered() {
                palette::mix(palette.accent, Color32::WHITE, 0.12)
            } else {
                palette.accent
            };
            ui.painter().rect_filled(orect, 9, obg);
            ui.painter().rect_stroke(
                orect,
                9,
                Stroke::new(1.0, palette::alpha(palette.accent, 220)),
                StrokeKind::Inside,
            );
            let ogal = ui.painter().layout_no_wrap(
                "Open".into(),
                FontId::proportional(13.0),
                palette.on_accent,
            );
            ui.painter().galley(
                Pos2::new(
                    orect.center().x - ogal.size().x / 2.0,
                    orect.center().y - ogal.size().y / 2.0,
                ),
                ogal,
                palette.on_accent,
            );
            if oresp.clicked() {
                result.path_action = Some((Action::OpenDefault, entry.path.clone()));
            }
            ui.add_space(8.0);
            let gap = 8.0;
            let bw = (card_w - gap * 2.0) / 3.0;
            let is_dir = entry.is_dir();
            let buttons = [
                ("Reveal", Action::Reveal),
                ("Copy path", Action::CopyPath),
                (
                    if is_dir { "Open with…" } else { "Edit" },
                    if is_dir {
                        Action::OpenWith
                    } else {
                        Action::EditExternal
                    },
                ),
            ];
            let (row_rect, _) = ui.allocate_exact_size(Vec2::new(card_w, 34.0), Sense::hover());
            for (i, (label, action)) in buttons.iter().enumerate() {
                let brect = egui::Rect::from_min_size(
                    Pos2::new(row_rect.left() + i as f32 * (bw + gap), row_rect.top()),
                    Vec2::new(bw, 34.0),
                );
                let resp = ui.interact(
                    brect,
                    ui.scope_id().with(("preview-btn", id_salt, i)),
                    Sense::click(),
                );
                let bg = if resp.hovered() {
                    palette.raised
                } else {
                    palette::mix(palette.preview, palette.raised, 0.55)
                };
                ui.painter().rect_filled(brect, 8, bg);
                ui.painter().rect_stroke(
                    brect,
                    8,
                    Stroke::new(1.0, palette.border),
                    StrokeKind::Inside,
                );
                let gal = fit_text(
                    ui,
                    label,
                    &FontId::proportional(11.5),
                    text_secondary(palette),
                    bw - 10.0,
                );
                let gal_color = if resp.hovered() {
                    palette.text
                } else {
                    text_secondary(palette)
                };
                ui.painter().galley(
                    Pos2::new(
                        brect.center().x - gal.size().x / 2.0,
                        brect.center().y - gal.size().y / 2.0,
                    ),
                    gal,
                    gal_color,
                );
                if resp.clicked() {
                    result.path_action = Some((*action, entry.path.clone()));
                }
            }
            ui.add_space(12.0);
            let (hrect, _) = ui.allocate_exact_size(Vec2::new(card_w, 40.0), Sense::hover());
            let hfill = palette::mix(palette.preview, palette.raised, 0.5);
            ui.painter().rect_filled(hrect, 10, hfill);
            ui.painter().rect_stroke(
                hrect,
                10,
                Stroke::new(1.0, palette.divider),
                StrokeKind::Inside,
            );
            let key_rect = egui::Rect::from_min_size(
                Pos2::new(hrect.left() + 12.0, hrect.center().y - 11.0),
                Vec2::new(46.0, 22.0),
            );
            paint_keycap(ui.painter(), palette, "Space", key_rect, 10.5);
            let ql = ui.painter().layout_no_wrap(
                "Quick Look".into(),
                FontId::proportional(12.0),
                text_secondary(palette),
            );
            ui.painter().galley(
                Pos2::new(hrect.left() + 68.0, hrect.center().y - ql.size().y / 2.0),
                ql,
                text_secondary(palette),
            );
            if hrect.width() > 200.0 {
                let hint = ui.painter().layout_no_wrap(
                    "Open with…".into(),
                    FontId::proportional(11.0),
                    palette.muted,
                );
                ui.painter().galley(
                    Pos2::new(
                        hrect.right() - 12.0 - hint.size().x,
                        hrect.center().y - hint.size().y / 2.0,
                    ),
                    hint,
                    palette.muted,
                );
            }
            ui.add_space(8.0);
        });
    result
}

#[allow(clippy::too_many_arguments)]
fn draw_folder_preview(
    ui: &mut egui::Ui,
    pane: &Pane,
    palette: &Palette,
    folders: &mut FolderCache,
    ctx: &egui::Context,
    entry: &fm_core::Entry,
    width: f32,
    row_h: f32,
) {
    let Some(listing) = folders.listing(ctx, &entry.path) else {
        ui.painter().text(
            Pos2::new(ui.cursor().left(), ui.cursor().top()),
            egui::Align2::LEFT_TOP,
            "Loading folder…",
            FontId::proportional(11.5),
            palette.muted,
        );
        return;
    };
    let mut entries = listing.entries.clone();
    if !pane.show_hidden {
        entries.retain(|child| !child.hidden);
    }
    let spec = pane.spec;
    spec.apply(&mut entries);
    if let Some(error) = &listing.error {
        ui.label(
            egui::RichText::new(error.to_string())
                .small()
                .color(palette.danger),
        );
    }
    if entries.is_empty() {
        if listing.error.is_none() {
            ui.label(
                egui::RichText::new("This folder is empty")
                    .small()
                    .color(palette.muted),
            );
        }
        return;
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt(("preview-folder", entry.path.clone()))
        .auto_shrink([false, false])
        .show_rows(ui, row_h, entries.len(), |ui, range| {
            for position in range {
                let Some(child) = entries.get(position) else {
                    continue;
                };
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, row_h), Sense::hover());
                let inner = egui::Rect::from_min_max(
                    Pos2::new(rect.left(), rect.top() + 1.0),
                    Pos2::new(rect.right(), rect.bottom() - 1.0),
                );
                if response.hovered() {
                    ui.painter().rect_filled(inner, 6, palette.fill_quiet);
                }
                let icon_rect = egui::Rect::from_center_size(
                    Pos2::new(inner.left() + 12.0, rect.center().y),
                    Vec2::splat(15.0),
                );
                icons::entry_icon(
                    ui.painter(),
                    icon_rect,
                    child,
                    entry_color(child, palette),
                    palette,
                );
                let font = FontId::proportional(12.5);
                let name = fit_text(
                    ui,
                    &child.name,
                    &font,
                    text_secondary(palette),
                    width - 34.0,
                );
                ui.painter().galley(
                    Pos2::new(inner.left() + 26.0, rect.center().y - name.size().y / 2.0),
                    name,
                    text_secondary(palette),
                );
            }
        });
}

/// A preview through the isolated helper: a rendered image for PDF, SVG, extra image formats,
/// RAW and video, plain text for a PDF that cannot be rendered, tags for audio, or a clear
/// failure. An unavailable sandbox shows the "not isolated" notice.
fn draw_native_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    entry: &fm_core::Entry,
    max: u32,
) {
    match native.preview(ctx, &entry.path, max) {
        NativeState::Pending => {
            ui.label(
                egui::RichText::new("Loading preview…")
                    .small()
                    .color(palette.muted),
            );
        }
        NativeState::Ready(outcome) => match outcome {
            NativeOutcome::Image { texture, caption } => {
                let available = ui.available_width().max(60.0);
                let size = texture.size_vec2();
                let scale = (available / size.x).min(1.0);
                let hint = egui::load::SizedTexture::new(texture.id(), size * scale);
                egui::ScrollArea::vertical()
                    .id_salt(("native-image", entry.path.clone()))
                    .show(ui, |ui| {
                        ui.add(egui::Image::new(hint).max_width(available));
                        if let Some(caption) = caption {
                            ui.label(egui::RichText::new(caption).small().color(palette.muted));
                        }
                    });
            }
            NativeOutcome::Pages { pages, total } => {
                draw_pages_preview(ui, palette, pages, *total, entry, "native-pages");
            }
            NativeOutcome::Text(text) => {
                draw_plain_text_preview(ui, palette, text, entry, "native-text")
            }
            NativeOutcome::Document { text, caption } => {
                draw_document_preview(ui, palette, text, caption.as_deref(), entry, "native-doc")
            }
            NativeOutcome::Audio { info, art } => {
                if let Some(art) = art {
                    let available = ui.available_width().clamp(60.0, 260.0);
                    let size = art.size_vec2();
                    let scale = (available / size.x).min(1.0);
                    let hint = egui::load::SizedTexture::new(art.id(), size * scale);
                    ui.add(egui::Image::new(hint).max_width(available));
                }
                let mut any = false;
                for (label, value) in [
                    ("Title", &info.title),
                    ("Artist", &info.artist),
                    ("Album", &info.album),
                ] {
                    if let Some(value) = value {
                        ui.label(
                            egui::RichText::new(format!("{label}: {value}"))
                                .small()
                                .color(palette.text),
                        );
                        any = true;
                    }
                }
                if let Some(ms) = info.duration_ms {
                    ui.label(
                        egui::RichText::new(format!("Duration: {}", format_duration_ms(ms)))
                            .small()
                            .color(palette.text),
                    );
                    any = true;
                }
                if !any {
                    ui.label(
                        egui::RichText::new("No tags found in this audio file")
                            .small()
                            .color(palette.muted),
                    );
                }
                draw_audio_controls(ui, palette, player, entry, info.duration_ms);
            }
            NativeOutcome::Failed(failure) => {
                let (text, color) = if failure.unavailable {
                    (
                        format!("Preview not isolated: {}", failure.message),
                        palette.muted,
                    )
                } else {
                    (
                        format!("Cannot preview: {}", failure.message),
                        palette.danger,
                    )
                };
                ui.label(egui::RichText::new(text).small().color(color));
            }
        },
    }
}

/// In-app audio controls shared by Quick Look and the preview card: Play/Pause, Stop,
/// position and a fallback Open in player button.
fn draw_audio_controls(
    ui: &mut egui::Ui,
    palette: &Palette,
    player: &mut AudioPlayer,
    entry: &fm_core::Entry,
    duration_ms: Option<u64>,
) {
    let path = entry.path.as_path();
    let current = player.is_current(path);
    let playing = player.is_playing(path);
    let paused = player.is_paused(path);
    ui.horizontal(|ui| {
        let label = if playing {
            "Pause"
        } else if paused {
            "Resume"
        } else {
            "Play"
        };
        if ui.button(label).clicked() {
            let _ = player.toggle(path);
        }
        if current && ui.button("Stop").clicked() {
            player.stop();
        }
        if ui.small_button("Open in player").clicked() {
            let _ = open::that(path);
        }
    });
    if current && let Some(position) = player.position_ms(path) {
        let total = duration_ms
            .map(format_duration_ms)
            .unwrap_or_else(|| "?".into());
        ui.label(
            egui::RichText::new(format!("{} / {}", format_duration_ms(position), total))
                .small()
                .color(palette.muted),
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    if let Some(err) = player.error() {
        ui.label(egui::RichText::new(err).small().color(palette.danger));
    }
}

/// Plain monospace text, virtualised by line. Used for PDF text from the helper.
fn draw_plain_text_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    entry: &fm_core::Entry,
    id_salt: &'static str,
) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        ui.label(
            egui::RichText::new("Empty document")
                .small()
                .color(palette.muted),
        );
        return;
    }
    let size = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Small)
        .map(|font| font.size)
        .unwrap_or(11.0);
    let font = FontId::new(size, egui::FontFamily::Monospace);
    let line_h = ui
        .painter()
        .layout_no_wrap("Ag".to_owned(), font.clone(), palette.text)
        .size()
        .y
        + 1.0;
    egui::ScrollArea::both()
        .id_salt((id_salt, entry.path.clone()))
        .auto_shrink([false, false])
        .show_rows(ui, line_h, lines.len(), |ui, range| {
            for index in range {
                let Some(line) = lines.get(index) else {
                    continue;
                };
                let galley =
                    ui.painter()
                        .layout_no_wrap((*line).to_owned(), font.clone(), palette.text);
                let width = galley.size().x.max(1.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, line_h), Sense::hover());
                ui.painter().galley(rect.min, galley, palette.text);
            }
        });
}

/// Draws rendered PDF or Office pages one above another. Pinch or Ctrl+scroll zooms, dragging
/// pans, and a double-click returns to fit width.
fn draw_pages_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    pages: &[egui::TextureHandle],
    total: usize,
    entry: &fm_core::Entry,
    id_salt: &'static str,
) {
    if pages.is_empty() {
        ui.label(
            egui::RichText::new("No pages to show")
                .small()
                .color(palette.muted),
        );
        return;
    }
    let office = NativeKind::for_path(&entry.path) == Some(NativeKind::Office);
    let mut summary = if office {
        "Rendered preview".to_string()
    } else if pages.len() < total {
        format!("Showing {} of {} pages", pages.len(), total)
    } else if total == 1 {
        "1 page".to_string()
    } else {
        format!("{total} pages")
    };
    let zoom_id = ui
        .scope_id()
        .with((id_salt, entry.path.clone(), "pages-zoom"));
    let offset_id = ui
        .scope_id()
        .with((id_salt, entry.path.clone(), "pages-offset"));
    let mut zoom = ui
        .memory(|m| m.data.get_temp::<f32>(zoom_id))
        .unwrap_or(1.0);
    let prev_offset = ui
        .memory(|m| m.data.get_temp::<Vec2>(offset_id))
        .unwrap_or(Vec2::ZERO);
    let view_rect = ui.available_rect_before_wrap();
    let pointer = ui.ctx().input(|i| i.pointer.hover_pos());
    let over = pointer.is_some_and(|p| view_rect.contains(p));
    let mut zoom_scroll = Vec2::ZERO;
    let mut reset = false;
    if over {
        let delta = ui.ctx().input(|i| i.zoom_delta());
        if (delta - 1.0).abs() > 1e-4 {
            let new_zoom = (zoom * delta).clamp(1.0, 16.0);
            if (new_zoom - zoom).abs() > 1e-4 && new_zoom > 1.0 {
                let k = new_zoom / zoom.max(1.0);
                let local = pointer.unwrap_or(view_rect.center()) - view_rect.min;
                let anchor = prev_offset + local;
                zoom_scroll = -anchor * (k - 1.0);
            }
            zoom = new_zoom;
            ui.memory_mut(|m| m.data.insert_temp(zoom_id, zoom));
        }
    }
    if zoom > 1.0 {
        summary.push_str(&format!("  ·  {:.0}%  ·  drag to pan", zoom * 100.0));
    }
    ui.label(egui::RichText::new(summary).small().color(palette.muted));
    let view_width = ui.available_width().max(60.0);
    let content_width = view_width * zoom;
    let scroll = egui::ScrollArea::both()
        .id_salt((id_salt, entry.path.clone(), "pages"))
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Always,
            ..Default::default()
        })
        .show(ui, |ui| {
            if zoom_scroll != Vec2::ZERO {
                ui.scroll_with_delta(zoom_scroll);
            }
            ui.set_min_width(content_width);
            for (index, texture) in pages.iter().enumerate() {
                let size = texture.size_vec2();
                let scale = content_width / size.x.max(1.0);
                let shown = size * scale;
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(content_width, shown.y.max(1.0)),
                    Sense::click(),
                );
                ui.painter().image(
                    texture.id(),
                    rect,
                    egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                if response.double_clicked() {
                    reset = true;
                }
                if !office {
                    let caption = format!("Page {} of {total}", index + 1);
                    let (cap_rect, _) =
                        ui.allocate_exact_size(Vec2::new(content_width, 18.0), Sense::hover());
                    let gal = ui.painter().layout_no_wrap(
                        caption,
                        FontId::proportional(10.5),
                        palette.muted,
                    );
                    ui.painter().galley(
                        Pos2::new(
                            cap_rect.center().x - gal.size().x / 2.0,
                            cap_rect.center().y - gal.size().y / 2.0,
                        ),
                        gal,
                        palette.muted,
                    );
                }
                ui.add_space(10.0);
            }
        });
    ui.memory_mut(|m| m.data.insert_temp(offset_id, scroll.state.clamped_offset()));
    if reset {
        zoom = 1.0;
        ui.memory_mut(|m| m.data.insert_temp(zoom_id, zoom));
    }
    if over && zoom > 1.0 {
        let dragging = ui.ctx().input(|i| i.pointer.primary_down());
        ui.ctx().set_cursor_icon(if dragging {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    }
}

/// Zooms a Quick Look image around `pivot` so the point under the pointer stays still.
fn zoom_image_view(zoom: f32, pan: Vec2, delta: f32, pivot: Pos2, center: Pos2) -> (f32, Vec2) {
    let new_zoom = (zoom * delta).clamp(1.0, 16.0);
    if new_zoom <= 1.0 {
        return (1.0, Vec2::ZERO);
    }
    let k = new_zoom / zoom.max(1.0);
    let new_pan = pan * k + (1.0 - k) * (pivot - center);
    (new_zoom, new_pan)
}

/// Keeps a zoomed image inside its frame so no edge is dragged into view.
fn clamp_image_pan(pan: Vec2, shown: Vec2, frame: Vec2) -> Vec2 {
    let half = ((shown - frame) / 2.0).max(Vec2::ZERO);
    Vec2::new(pan.x.clamp(-half.x, half.x), pan.y.clamp(-half.y, half.y))
}

/// Draws a texture centered in the available width, scaled to fit the given box.
fn draw_fit_image(ui: &mut egui::Ui, texture: &egui::TextureHandle, max: Vec2) {
    let size = texture.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 || max.x <= 0.0 || max.y <= 0.0 {
        return;
    }
    let scale = (max.x / size.x).min(max.y / size.y).clamp(0.01, 1.0);
    let show = size * scale;
    ui.vertical_centered(|ui| {
        let hint = egui::load::SizedTexture::new(texture.id(), show);
        ui.add(egui::Image::new(hint));
    });
}

fn format_duration_ms(ms: u64) -> String {
    let total = ms / 1000;
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The current interface density from the egui style, set by `palette::apply`.
fn ui_density(ui: &egui::Ui) -> f32 {
    (ui.spacing().interact_size.y / 24.0).clamp(0.6, 1.6)
}

fn strong_text(palette: &Palette) -> Color32 {
    let target = if palette.is_dark() {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    mix_color(palette.text, target, 0.35)
}

fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// One wrapping layout job for a run of styled Markdown text.
fn markdown_job(
    palette: &Palette,
    spans: &[MdInline],
    size: f32,
    wrap_width: f32,
    base: Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for span in spans {
        let font_id = if span.code {
            FontId::new(size * 0.92, egui::FontFamily::Monospace)
        } else {
            FontId::new(size, egui::FontFamily::Proportional)
        };
        let color = if span.link {
            palette.accent_text
        } else if span.code {
            palette.text
        } else if span.bold {
            strong_text(palette)
        } else {
            base
        };
        let underline = if span.link {
            Stroke::new(1.0, palette.accent_text)
        } else {
            Stroke::NONE
        };
        let strikethrough = if span.strike {
            Stroke::new(1.0, color)
        } else {
            Stroke::NONE
        };
        job.append(
            &span.text,
            0.0,
            egui::text::TextFormat {
                font_id,
                color,
                background: if span.code {
                    palette.sunken
                } else {
                    Color32::TRANSPARENT
                },
                expand_bg: if span.code { 2.0 } else { 1.0 },
                italics: span.italic,
                underline,
                strikethrough,
                ..Default::default()
            },
        );
    }
    job
}

/// Widest line of rendered Markdown, so long lines stay readable in wide panes.
const MARKDOWN_MAX_WIDTH: f32 = 760.0;

/// A rendered Markdown preview with headings, lists, quotes, code blocks and tables.
fn draw_markdown(
    ui: &mut egui::Ui,
    palette: &Palette,
    blocks: &[MdBlock],
    entry: &fm_core::Entry,
    id_salt: &'static str,
) {
    let body = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .map(|font| font.size)
        .unwrap_or(13.5);
    egui::ScrollArea::vertical()
        .id_salt((id_salt, entry.path.clone()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let content_width = ui.available_width().clamp(60.0, MARKDOWN_MAX_WIDTH);
            ui.set_max_width(content_width);
            let mut table_index = 0usize;
            for block in blocks.iter().take(4000) {
                match block {
                    MdBlock::Heading { level, spans } => {
                        let factor = match level {
                            1 => 1.6,
                            2 => 1.35,
                            3 => 1.2,
                            4 => 1.1,
                            _ => 1.0,
                        };
                        ui.add_space(4.0);
                        let width = ui.available_width().max(60.0);
                        ui.add(
                            egui::Label::new(markdown_job(
                                palette,
                                spans,
                                body * factor,
                                width,
                                palette.text,
                            ))
                            .wrap(),
                        );
                        ui.add_space(6.0);
                    }
                    MdBlock::Paragraph(spans) => {
                        let width = ui.available_width().max(60.0);
                        ui.add(
                            egui::Label::new(markdown_job(
                                palette,
                                spans,
                                body,
                                width,
                                palette.text,
                            ))
                            .wrap(),
                        );
                        ui.add_space(6.0);
                    }
                    MdBlock::Quote(spans) => {
                        let width = (ui.available_width() - 24.0).max(60.0);
                        egui::Frame::new()
                            .fill(palette.sunken)
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(markdown_job(
                                        palette,
                                        spans,
                                        body,
                                        width,
                                        palette.muted,
                                    ))
                                    .wrap(),
                                );
                            });
                        ui.add_space(6.0);
                    }
                    MdBlock::ListItem {
                        depth,
                        marker,
                        spans,
                    } => {
                        let indent = (*depth as f32 * 16.0).min(ui.available_width() * 0.4);
                        ui.horizontal_top(|ui| {
                            ui.add_space(indent);
                            if !marker.is_empty() {
                                ui.label(egui::RichText::new(marker).color(palette.muted));
                            }
                            let width = ui.available_width().max(60.0);
                            ui.add(
                                egui::Label::new(markdown_job(
                                    palette,
                                    spans,
                                    body,
                                    width,
                                    palette.text,
                                ))
                                .wrap(),
                            );
                        });
                        ui.add_space(2.0);
                    }
                    MdBlock::Code { text, spans, .. } => {
                        egui::Frame::new()
                            .fill(palette.sunken)
                            .corner_radius(egui::CornerRadius::same(4))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                let mut job = egui::text::LayoutJob::default();
                                job.wrap.max_width = ui.available_width().max(60.0);
                                job.wrap.break_anywhere = true;
                                let font_id = FontId::new(body * 0.9, egui::FontFamily::Monospace);
                                if spans.is_empty() {
                                    job.append(
                                        text,
                                        0.0,
                                        egui::text::TextFormat {
                                            font_id,
                                            color: palette.text,
                                            ..Default::default()
                                        },
                                    );
                                } else {
                                    for (index, line) in spans.iter().enumerate() {
                                        if index > 0 {
                                            job.append(
                                                "\n",
                                                0.0,
                                                egui::text::TextFormat {
                                                    font_id: font_id.clone(),
                                                    color: palette.text,
                                                    ..Default::default()
                                                },
                                            );
                                        }
                                        for span in line {
                                            job.append(
                                                &span.text,
                                                0.0,
                                                egui::text::TextFormat {
                                                    font_id: font_id.clone(),
                                                    color: preview::class_color(
                                                        palette, span.class,
                                                    ),
                                                    ..Default::default()
                                                },
                                            );
                                        }
                                    }
                                }
                                ui.add(egui::Label::new(job).wrap());
                            });
                        ui.add_space(6.0);
                    }
                    MdBlock::Rule => {
                        ui.separator();
                    }
                    MdBlock::Table { header, rows } => {
                        let cols = header
                            .len()
                            .max(rows.iter().map(|row| row.len()).max().unwrap_or(0));
                        if cols == 0 {
                            continue;
                        }
                        let available = ui.available_width().max(60.0);
                        let cell_w = ((available - 20.0) / cols as f32).clamp(70.0, 260.0);
                        egui::ScrollArea::horizontal()
                            .id_salt((id_salt, entry.path.clone(), "md-table", table_index))
                            .max_width(available)
                            .show(ui, |ui| {
                                egui::Grid::new((
                                    id_salt,
                                    entry.path.clone(),
                                    "md-grid",
                                    table_index,
                                ))
                                .max_col_width(cell_w)
                                .striped(true)
                                .show(ui, |ui| {
                                    for cell in header {
                                        ui.add(
                                            egui::Label::new(markdown_job(
                                                palette,
                                                cell,
                                                body,
                                                cell_w,
                                                strong_text(palette),
                                            ))
                                            .wrap(),
                                        );
                                    }
                                    ui.end_row();
                                    let empty: Vec<MdInline> = Vec::new();
                                    for row in rows {
                                        for index in 0..cols {
                                            let cell = row.get(index).unwrap_or(&empty);
                                            ui.add(
                                                egui::Label::new(markdown_job(
                                                    palette,
                                                    cell,
                                                    body,
                                                    cell_w,
                                                    palette.text,
                                                ))
                                                .wrap(),
                                            );
                                        }
                                        ui.end_row();
                                    }
                                });
                            });
                        table_index += 1;
                        ui.add_space(6.0);
                    }
                }
            }
        });
}

/// A document preview with heading lines from office extraction. Text wraps in a scroll
/// area and uses the proportional body font, unlike the monospace code preview.
fn draw_document_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &str,
    caption: Option<&str>,
    entry: &fm_core::Entry,
    id_salt: &'static str,
) {
    if let Some(caption) = caption {
        ui.label(egui::RichText::new(caption).small().color(palette.muted));
    }
    if text.trim().is_empty() {
        ui.label(
            egui::RichText::new("Empty document")
                .small()
                .color(palette.muted),
        );
        return;
    }
    let body = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .map(|font| font.size)
        .unwrap_or(13.5);
    egui::ScrollArea::vertical()
        .id_salt((id_salt, entry.path.clone()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for line in text.lines().take(2000) {
                if let Some(rest) = line.strip_prefix("## ") {
                    ui.label(
                        egui::RichText::new(rest)
                            .strong()
                            .size(body * 1.15)
                            .color(palette.text),
                    );
                } else if let Some(rest) = line.strip_prefix("# ") {
                    ui.label(
                        egui::RichText::new(rest)
                            .strong()
                            .size(body * 1.35)
                            .color(palette.text),
                    );
                } else if line.is_empty() {
                    ui.add_space(4.0);
                } else {
                    ui.add(
                        egui::Label::new(egui::RichText::new(line).size(body).color(palette.text))
                            .wrap(),
                    );
                }
            }
        });
}

/// The Quick Look body for helper-backed previews: image/video frame, PDF fallback text,
/// office document, audio card, or a clear failure.
#[allow(clippy::too_many_arguments)]
fn draw_quick_native(
    ui: &mut egui::Ui,
    palette: &Palette,
    native: &mut NativeCache,
    player: &mut AudioPlayer,
    ctx: &egui::Context,
    entry: &fm_core::Entry,
    max: u32,
    body: Vec2,
) {
    match native.preview(ctx, &entry.path, max) {
        NativeState::Pending => {
            ui.label(
                egui::RichText::new("Loading preview…")
                    .small()
                    .color(palette.muted),
            );
        }
        NativeState::Ready(outcome) => match outcome {
            NativeOutcome::Image { texture, caption } => {
                let is_video = NativeKind::for_path(&entry.path) == Some(NativeKind::VideoFrame);
                let cap_h = if caption.is_some() { 24.0 } else { 0.0 };
                let play_h = if is_video { 34.0 } else { 0.0 };
                draw_fit_image(
                    ui,
                    texture,
                    Vec2::new(body.x, (body.y - cap_h - play_h - 8.0).max(40.0)),
                );
                ui.vertical_centered(|ui| {
                    if let Some(caption) = caption {
                        ui.label(egui::RichText::new(caption).small().color(palette.muted));
                    }
                    if is_video && ui.button("Play in player").clicked() {
                        let _ = open::that(&entry.path);
                    }
                });
            }
            NativeOutcome::Pages { pages, total } => {
                draw_pages_preview(ui, palette, pages, *total, entry, "quick-look-pages");
            }
            NativeOutcome::Text(text) => {
                draw_plain_text_preview(ui, palette, text, entry, "quick-look-raw-text")
            }
            NativeOutcome::Document { text, caption } => draw_document_preview(
                ui,
                palette,
                text,
                caption.as_deref(),
                entry,
                "quick-look-doc",
            ),
            NativeOutcome::Audio { info, art } => {
                let art_h = (body.y * 0.45).clamp(80.0, 320.0);
                if let Some(art) = art {
                    draw_fit_image(ui, art, Vec2::new((body.x * 0.6).min(420.0), art_h));
                }
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    let title = info.title.clone().unwrap_or_else(|| entry.name.clone());
                    ui.label(egui::RichText::new(title).heading().color(palette.text));
                    if let Some(artist) = &info.artist {
                        ui.label(egui::RichText::new(artist).color(palette.text));
                    }
                    if let Some(album) = &info.album {
                        ui.label(egui::RichText::new(album).small().color(palette.muted));
                    }
                    if let Some(ms) = info.duration_ms {
                        ui.label(
                            egui::RichText::new(format_duration_ms(ms))
                                .small()
                                .color(palette.muted),
                        );
                    }
                    if info.title.is_none()
                        && info.artist.is_none()
                        && info.album.is_none()
                        && info.duration_ms.is_none()
                    {
                        ui.label(
                            egui::RichText::new("No tags found in this audio file")
                                .small()
                                .color(palette.muted),
                        );
                    }
                    ui.add_space(4.0);
                    draw_audio_controls(ui, palette, player, entry, info.duration_ms);
                });
            }
            NativeOutcome::Failed(failure) => {
                let (text, color) = if failure.unavailable {
                    (
                        format!("Preview not isolated: {}", failure.message),
                        palette.muted,
                    )
                } else {
                    (
                        format!("Cannot preview: {}", failure.message),
                        palette.danger,
                    )
                };
                ui.label(egui::RichText::new(text).small().color(color));
            }
        },
    }
}

/// A monospace text preview with syntax colours, virtualised by line. Shared by the Miller
/// preview column and the side preview pane.
fn draw_text_preview(
    ui: &mut egui::Ui,
    palette: &Palette,
    texts: &mut TextCache,
    ctx: &egui::Context,
    entry: &fm_core::Entry,
    id_salt: &'static str,
) {
    let font_size = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Small)
        .map(|font| font.size)
        .unwrap_or(11.0);
    let font = FontId::new(font_size, egui::FontFamily::Monospace);
    let char_width = ui
        .painter()
        .layout_no_wrap("M".to_owned(), font.clone(), palette.text)
        .size()
        .x
        .max(1.0);
    let wrap_width = (ui.available_width() - 16.0).max(40.0);
    let cols = ((wrap_width / char_width).floor() as usize).max(8);
    match texts.preview(ctx, &entry.path, entry.modified, entry.size, cols) {
        preview::TextState::Pending => {
            ui.label(
                egui::RichText::new("Loading text…")
                    .small()
                    .color(palette.muted),
            );
        }
        preview::TextState::Ready(text) => {
            if text.unreadable {
                ui.label(
                    egui::RichText::new("Cannot read this file")
                        .small()
                        .color(palette.danger),
                );
                return;
            }
            if text.binary {
                let message = if preview::is_text(&entry.path) {
                    "Binary file"
                } else {
                    "No preview for this type"
                };
                ui.label(egui::RichText::new(message).small().color(palette.muted));
                return;
            }
            if text.truncated {
                ui.label(
                    egui::RichText::new("Showing the first 1 MiB")
                        .small()
                        .color(palette.muted),
                );
            }
            if let Some(blocks) = &text.markdown {
                if blocks.is_empty() {
                    ui.label(
                        egui::RichText::new("Empty file")
                            .small()
                            .color(palette.muted),
                    );
                } else {
                    draw_markdown(ui, palette, blocks, entry, id_salt);
                }
                return;
            }
            if text.lines.is_empty() {
                ui.label(
                    egui::RichText::new("Empty file")
                        .small()
                        .color(palette.muted),
                );
                return;
            }
            let line_h = ui
                .painter()
                .layout_no_wrap("Ag".to_owned(), font.clone(), palette.text)
                .size()
                .y
                + 1.0;
            let lines = text
                .wrapped
                .last()
                .map(|(_, rows)| rows.as_slice())
                .unwrap_or(&text.lines);
            egui::ScrollArea::vertical()
                .id_salt((id_salt, entry.path.clone()))
                .auto_shrink([false, false])
                .show_rows(ui, line_h, lines.len(), |ui, range| {
                    for index in range {
                        let Some(line) = lines.get(index) else {
                            continue;
                        };
                        let mut job = egui::text::LayoutJob::default();
                        job.wrap.max_width = f32::INFINITY;
                        for span in line {
                            job.append(
                                &span.text,
                                0.0,
                                egui::TextFormat {
                                    font_id: font.clone(),
                                    color: preview::class_color(palette, span.class),
                                    ..Default::default()
                                },
                            );
                        }
                        let galley = ui.painter().layout_job(job);
                        let width = galley.size().x.max(1.0);
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::new(width, line_h), Sense::hover());
                        ui.painter().galley(rect.min, galley, palette.text);
                    }
                });
        }
    }
}

fn text_secondary(palette: &Palette) -> Color32 {
    palette::mix(palette.text, palette.muted, 0.4)
}

/// A stable accent colour for a name: ignored folders stay muted, images pink, archives amber.
fn entry_color_name(name: &str, is_dir: bool, palette: &Palette) -> Color32 {
    const MUTED_DIRS: &[&str] = &[
        "target",
        "node_modules",
        ".git",
        "dist",
        "build",
        "out",
        "vendor",
        "__pycache__",
    ];
    if is_dir && MUTED_DIRS.contains(&name) {
        return palette.icon_muted;
    }
    if !is_dir {
        let lower = name.to_ascii_lowercase();
        if let Some((_, ext)) = lower.rsplit_once('.') {
            match ext {
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "heic" | "avif" => {
                    return palette.pink;
                }
                "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "dmg" | "iso" => {
                    return palette.amber;
                }
                "md" | "txt" | "pdf" | "doc" | "docx" | "rtf" | "odt" | "rst" => {
                    return palette.violet;
                }
                _ => {}
            }
        }
    }
    let mut hash: u32 = 0;
    for byte in name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(byte as u32);
    }
    [
        palette.amber,
        palette.blue,
        palette.violet,
        palette.green,
        palette.pink,
    ][(hash % 5) as usize]
}

fn entry_color(entry: &fm_core::Entry, palette: &Palette) -> Color32 {
    entry_color_name(&entry.name, entry.is_dir(), palette)
}

fn batch_names(state: &BatchRenameState) -> Vec<(PathBuf, String)> {
    state
        .paths
        .iter()
        .map(|path| {
            let original = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let replaced = if state.find.is_empty() {
                original
            } else {
                original.replace(&state.find, &state.replace)
            };
            let parsed = Path::new(&replaced);
            let stem = parsed
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| replaced.clone());
            let ext = parsed.extension().map(|e| e.to_string_lossy().into_owned());
            let mut name = format!("{}{}{}", state.prefix, stem, state.suffix);
            if let Some(ext) = ext {
                name.push('.');
                name.push_str(&ext);
            }
            (path.clone(), name)
        })
        .collect()
}

/// Total bytes in a folder tree, with a visit cap so huge trees finish in bounded time.
fn folder_size(path: &Path) -> (u64, bool) {
    let mut stack = vec![path.to_path_buf()];
    let mut total = 0u64;
    let mut visited = 0usize;
    const MAX_VISITS: usize = 1_000_000;
    while let Some(dir) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            if visited >= MAX_VISITS {
                return (total, false);
            }
            visited += 1;
            let Ok(meta) = std::fs::symlink_metadata(item.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(item.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    (total, true)
}

fn titlebar_controls_width(buttons: &[TitlebarButton], style: ButtonStyle) -> f32 {
    if buttons.is_empty() {
        return 0.0;
    }
    match style {
        ButtonStyle::Windows => buttons.len() as f32 * 46.0,
        ButtonStyle::Gnome => {
            let count = buttons.len() as f32;
            20.0 + count * 24.0 + (count - 1.0) * 8.0
        }
    }
}

fn draw_titlebar_controls(
    ui: &mut egui::Ui,
    palette: &Palette,
    bar_rect: egui::Rect,
    buttons: &[TitlebarButton],
    side: ButtonSide,
    style: ButtonStyle,
    maximized: bool,
) -> Option<TitlebarButton> {
    if buttons.is_empty() {
        return None;
    }
    let mut clicked = None;
    let (width, height, gap, margin) = match style {
        ButtonStyle::Windows => (46.0, bar_rect.height(), 0.0, 0.0),
        ButtonStyle::Gnome => (24.0, 24.0, 8.0, 10.0),
    };
    let count = buttons.len() as f32;
    let group_w = count * width + (count - 1.0).max(0.0) * gap;
    let start_x = match side {
        ButtonSide::Left => bar_rect.left() + margin,
        ButtonSide::Right => bar_rect.right() - margin - group_w,
    };
    for (index, button) in buttons.iter().enumerate() {
        let x = start_x + index as f32 * (width + gap);
        let min = match style {
            ButtonStyle::Windows => Pos2::new(x, bar_rect.top()),
            ButtonStyle::Gnome => Pos2::new(x, bar_rect.center().y - height / 2.0),
        };
        let rect = egui::Rect::from_min_size(min, Vec2::new(width, height));
        let response = ui.interact(
            rect,
            ui.scope_id()
                .with(("titlebar-button", side == ButtonSide::Left, index)),
            Sense::click(),
        );
        let hovered = response.hovered();
        match style {
            ButtonStyle::Windows => {
                if hovered {
                    let fill = if *button == TitlebarButton::Close {
                        Color32::from_rgb(0xC4, 0x2B, 0x1C)
                    } else {
                        palette.fill_quiet
                    };
                    ui.painter().rect_filled(rect, 0, fill);
                }
                let color = if hovered && *button == TitlebarButton::Close {
                    Color32::WHITE
                } else {
                    palette.text
                };
                draw_window_glyph(ui.painter(), rect.center(), *button, color, maximized, 10.0);
            }
            ButtonStyle::Gnome => {
                let fill = if hovered {
                    palette::mix(palette.raised, palette.text, 0.14)
                } else {
                    palette.raised
                };
                ui.painter().circle_filled(rect.center(), 12.0, fill);
                ui.painter()
                    .circle_stroke(rect.center(), 12.0, Stroke::new(1.0, palette.border));
                draw_window_glyph(
                    ui.painter(),
                    rect.center(),
                    *button,
                    palette.text,
                    maximized,
                    8.0,
                );
            }
        }
        if response.clicked() {
            clicked = Some(*button);
        }
    }
    clicked
}

fn draw_window_glyph(
    painter: &egui::Painter,
    center: Pos2,
    button: TitlebarButton,
    color: Color32,
    maximized: bool,
    size: f32,
) {
    let stroke = Stroke::new(1.3, color);
    let half = size / 2.0;
    match button {
        TitlebarButton::Minimize => {
            painter.line_segment(
                [
                    Pos2::new(center.x - half, center.y),
                    Pos2::new(center.x + half, center.y),
                ],
                stroke,
            );
        }
        TitlebarButton::Maximize => {
            if maximized {
                let back = egui::Rect::from_min_size(
                    Pos2::new(center.x - half, center.y - half + 2.0),
                    Vec2::splat(size - 2.0),
                );
                let front = egui::Rect::from_min_size(
                    Pos2::new(center.x - half + 2.0, center.y - half),
                    Vec2::splat(size - 2.0),
                );
                painter.rect_stroke(back, 1.0, stroke, StrokeKind::Inside);
                painter.rect_stroke(front, 1.0, stroke, StrokeKind::Inside);
            } else {
                painter.rect_stroke(
                    egui::Rect::from_center_size(center, Vec2::splat(size)),
                    1.0,
                    stroke,
                    StrokeKind::Inside,
                );
            }
        }
        TitlebarButton::Close => {
            painter.line_segment(
                [
                    Pos2::new(center.x - half, center.y - half),
                    Pos2::new(center.x + half, center.y + half),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(center.x + half, center.y - half),
                    Pos2::new(center.x - half, center.y + half),
                ],
                stroke,
            );
        }
    }
}

fn platform_titlebar_buttons() -> TitlebarButtons {
    #[cfg(target_os = "windows")]
    {
        TitlebarButtons {
            left: Vec::new(),
            right: vec![
                TitlebarButton::Minimize,
                TitlebarButton::Maximize,
                TitlebarButton::Close,
            ],
            style: ButtonStyle::Windows,
        }
    }
    #[cfg(target_os = "linux")]
    {
        let layout = std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.wm.preferences", "button-layout"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok());
        parse_button_layout(layout.as_deref().unwrap_or(""))
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        TitlebarButtons::default()
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse_button_layout(raw: &str) -> TitlebarButtons {
    let fallback = || TitlebarButtons {
        left: Vec::new(),
        right: vec![
            TitlebarButton::Minimize,
            TitlebarButton::Maximize,
            TitlebarButton::Close,
        ],
        style: ButtonStyle::Gnome,
    };
    let raw = raw.trim().trim_matches('\'').trim_matches('"');
    if raw.is_empty() {
        return fallback();
    }
    let (left_text, right_text) = raw.split_once(':').unwrap_or(("", raw));
    let parse = |text: &str| {
        text.split(',')
            .filter_map(|part| match part.trim() {
                "minimize" => Some(TitlebarButton::Minimize),
                "maximize" => Some(TitlebarButton::Maximize),
                "close" => Some(TitlebarButton::Close),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let left = parse(left_text);
    let right = parse(right_text);
    if left.is_empty() && right.is_empty() {
        return fallback();
    }
    TitlebarButtons {
        left,
        right,
        style: ButtonStyle::Gnome,
    }
}

/// One rounded card inside the Settings window.
fn settings_panel(ui: &mut egui::Ui, palette: &Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(palette.column)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(14.0);
}

fn settings_section_header(ui: &mut egui::Ui, palette: &Palette, title: &str, desc: Option<&str>) {
    ui.label(
        egui::RichText::new(title)
            .strong()
            .size(13.5)
            .color(palette.text),
    );
    if let Some(desc) = desc {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(desc).size(11.0).color(palette.muted));
    }
    ui.add_space(12.0);
}

fn settings_divider(ui: &mut egui::Ui, palette: &Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, palette.divider);
}

fn settings_button_sized(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    width: f32,
    primary: bool,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), sense);
    let hovered = enabled && response.hovered();
    let (bg, stroke, fg) = if !enabled {
        (palette.raised, palette.border, palette.muted)
    } else if primary {
        (
            if hovered {
                palette::mix(palette.accent, palette.text, 0.12)
            } else {
                palette.accent
            },
            palette::mix(palette.accent, palette.text, 0.25),
            palette.on_accent,
        )
    } else {
        (
            if hovered {
                palette::mix(palette.raised, palette.text, 0.08)
            } else {
                palette.raised
            },
            palette.border,
            palette.text,
        )
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, bg);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), fg);
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    enabled && response.clicked()
}

fn settings_button(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    primary: bool,
    enabled: bool,
) -> bool {
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(11.5), palette.text)
        .size()
        .x;
    settings_button_sized(
        ui,
        palette,
        label,
        (width + 26.0).max(72.0),
        primary,
        enabled,
    )
}

fn settings_segmented(
    ui: &mut egui::Ui,
    palette: &Palette,
    options: &[&str],
    active: usize,
    width: f32,
) -> Option<usize> {
    settings_segmented_disabled(ui, palette, options, active, width, &[])
}

fn settings_segmented_disabled(
    ui: &mut egui::Ui,
    palette: &Palette,
    options: &[&str],
    active: usize,
    width: f32,
    disabled: &[bool],
) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, palette.sunken);
    painter.rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, palette.border),
        StrokeKind::Inside,
    );
    let font = FontId::proportional(11.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|label| {
            let galley = painter.layout_no_wrap((*label).to_string(), font.clone(), palette.text);
            (galley.size().x + 16.0).max(32.0)
        })
        .collect();
    let total: f32 = widths.iter().sum();
    let inner_w = (rect.width() - 4.0).max(1.0);
    let pointer = response.hover_pos();
    let click_pos = response.interact_pointer_pos();
    let mut clicked = None;
    let mut x = rect.left() + 2.0;
    for (i, label) in options.iter().enumerate() {
        let is_disabled = disabled.get(i).copied().unwrap_or(false);
        let w = inner_w * (widths[i] / total);
        let seg = egui::Rect::from_min_size(
            Pos2::new(x, rect.top() + 2.0),
            Vec2::new(w, rect.height() - 4.0),
        );
        if i == active {
            painter.rect_filled(seg, 6.0, palette.accent_soft);
            painter.rect_stroke(
                seg,
                6.0,
                Stroke::new(1.0, palette.accent_border),
                StrokeKind::Inside,
            );
        } else if !is_disabled && pointer.is_some_and(|p| seg.contains(p)) {
            painter.rect_filled(seg, 6.0, palette.fill_quiet);
        }
        let color = if is_disabled {
            palette.faint
        } else if i == active {
            palette.accent_text
        } else {
            palette.muted
        };
        let galley = painter.layout_no_wrap((*label).to_string(), font.clone(), color);
        painter.galley(
            Pos2::new(
                seg.center().x - galley.size().x / 2.0,
                seg.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
        if !is_disabled && response.clicked() && click_pos.is_some_and(|p| seg.contains(p)) {
            clicked = Some(i);
        }
        x += w;
    }
    clicked
}

fn settings_titlebar_tile(
    ui: &mut egui::Ui,
    palette: &Palette,
    width: f32,
    selected: bool,
    drawn: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
    let painter = ui.painter();
    let fill = if selected {
        palette.accent_soft
    } else if response.hovered() {
        palette.fill_quiet
    } else {
        palette.sunken
    };
    let stroke = if selected {
        palette.accent_border
    } else {
        palette.border
    };
    painter.rect_filled(rect, 10.0, fill);
    painter.rect_stroke(rect, 10.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let mini = egui::Rect::from_min_size(
        Pos2::new(rect.left() + 12.0, rect.top() + 18.0),
        Vec2::new(38.0, 24.0),
    );
    painter.rect_filled(mini, 5.0, if drawn { palette.bg } else { palette.raised });
    painter.rect_stroke(
        mini,
        5.0,
        Stroke::new(1.0, palette.border),
        StrokeKind::Inside,
    );
    if drawn {
        for (i, color) in [
            (0.0, palette.danger),
            (6.0, palette.amber),
            (12.0, palette.green),
        ] {
            painter.circle_filled(
                Pos2::new(mini.left() + 6.0 + i, mini.top() + 6.0),
                2.0,
                color,
            );
        }
        painter.rect_filled(
            egui::Rect::from_min_size(
                Pos2::new(mini.left() + 6.0, mini.top() + 15.0),
                Vec2::new(26.0, 2.0),
            ),
            1.0,
            palette.divider,
        );
    } else {
        painter.rect_filled(
            egui::Rect::from_min_size(
                Pos2::new(mini.left() + 5.0, mini.top() + 5.0),
                Vec2::new(28.0, 3.0),
            ),
            1.5,
            palette.muted,
        );
        painter.circle_filled(
            Pos2::new(mini.right() - 7.0, mini.bottom() - 7.0),
            2.0,
            palette.muted,
        );
    }
    let text_x = rect.left() + 56.0;
    let (title, subtitle) = if drawn {
        ("Drawn", "Tabs in the bar")
    } else {
        ("System", "Native frame")
    };
    painter.text(
        Pos2::new(text_x, rect.top() + 20.0),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.5),
        palette.text,
    );
    painter.text(
        Pos2::new(text_x, rect.top() + 38.0),
        egui::Align2::LEFT_CENTER,
        subtitle,
        FontId::proportional(10.5),
        palette.muted,
    );
    response.clicked()
}

fn settings_swatch(ui: &mut egui::Ui, palette: &Palette, preview: Option<&Palette>, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    if let Some(p) = preview {
        painter.rect_filled(rect, 6.0, p.bg);
        painter.rect_stroke(rect, 6.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
        painter.circle_filled(rect.center(), size * 0.18, p.accent);
    } else {
        painter.rect_filled(rect, 6.0, palette.bg);
        painter.rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        painter.circle_filled(rect.center(), size * 0.18, palette.accent);
    }
}

fn settings_toggle_row(
    ui: &mut egui::Ui,
    palette: &Palette,
    title: &str,
    desc: &str,
    on: bool,
) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(rect, 6.0, palette.fill_quiet);
    }
    let title_galley =
        painter.layout_no_wrap(title.to_owned(), FontId::proportional(12.5), palette.text);
    painter.galley(
        Pos2::new(rect.left(), rect.top() + 7.0),
        title_galley,
        palette.text,
    );
    let desc_galley =
        painter.layout_no_wrap(desc.to_owned(), FontId::proportional(10.5), palette.muted);
    painter.galley(
        Pos2::new(rect.left(), rect.top() + 26.0),
        desc_galley,
        palette.muted,
    );
    let center = Pos2::new(rect.right() - 17.0, rect.top() + 28.0);
    let track = egui::Rect::from_center_size(center, Vec2::new(34.0, 20.0));
    painter.rect_filled(
        track,
        10.0,
        if on { palette.accent } else { palette.raised },
    );
    painter.rect_stroke(
        track,
        10.0,
        Stroke::new(
            1.0,
            if on {
                palette.accent_text
            } else {
                palette.border
            },
        ),
        StrokeKind::Inside,
    );
    let knob_x = if on {
        track.right() - 10.0
    } else {
        track.left() + 10.0
    };
    painter.circle_filled(
        Pos2::new(knob_x, center.y),
        7.0,
        if on { palette.on_accent } else { palette.muted },
    );
    response.clicked()
}

fn settings_slider(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    value_text: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
    let label_w = 92.0;
    let value_w = 52.0;
    let track_x = rect.left() + label_w;
    let track_w = (width - label_w - value_w - 8.0).max(40.0);
    let track = egui::Rect::from_min_size(
        Pos2::new(track_x, rect.center().y - 2.0),
        Vec2::new(track_w, 4.0),
    );
    let response = ui.interact(
        egui::Rect::from_min_max(
            Pos2::new(track_x - 4.0, rect.top()),
            Pos2::new(track_x + track_w + 4.0, rect.bottom()),
        ),
        ui.scope_id().with(("settings-slider", label)),
        Sense::click_and_drag(),
    );
    let min = *range.start();
    let max = *range.end();
    let mut changed = false;
    if (response.dragged() || response.clicked())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let mut next = min + t * (max - min);
        if step > 0.0 {
            next = (next / step).round() * step;
        }
        let next = next.clamp(min, max);
        if (*value - next).abs() > f32::EPSILON {
            *value = next;
            changed = true;
        }
    }
    let painter = ui.painter();
    let label_galley =
        painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), palette.muted);
    painter.galley(
        Pos2::new(rect.left(), rect.center().y - label_galley.size().y / 2.0),
        label_galley,
        palette.muted,
    );
    painter.rect_filled(track, 2.0, palette.raised);
    let frac = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    if frac > 0.0 {
        painter.rect_filled(
            egui::Rect::from_min_size(track.min, Vec2::new(track.width() * frac, track.height())),
            2.0,
            palette.accent,
        );
    }
    let knob = Pos2::new(track.left() + track.width() * frac, track.center().y);
    painter.circle_filled(knob, 7.0, palette.text);
    painter.circle_stroke(knob, 7.0, Stroke::new(1.0, palette.accent_border));
    let value_galley = painter.layout_no_wrap(
        value_text.to_owned(),
        FontId::proportional(11.0),
        palette.muted,
    );
    painter.galley(
        Pos2::new(
            rect.right() - value_galley.size().x,
            rect.center().y - value_galley.size().y / 2.0,
        ),
        value_galley,
        palette.muted,
    );
    changed
}

fn settings_theme_tile(
    ui: &mut egui::Ui,
    palette: &Palette,
    width: f32,
    name: &str,
    kind: &str,
    selected: bool,
    preview: Option<&Palette>,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 74.0), Sense::click());
    let painter = ui.painter();
    let fill = if selected {
        palette.accent_soft
    } else if response.hovered() {
        palette.fill_quiet
    } else {
        palette.sunken
    };
    let stroke = if selected {
        palette.accent_border
    } else {
        palette.border
    };
    painter.rect_filled(rect, 10.0, fill);
    painter.rect_stroke(rect, 10.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let swatch = egui::Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.top() + 16.0),
        Vec2::splat(42.0),
    );
    if let Some(p) = preview {
        painter.rect_filled(swatch, 7.0, p.bg);
        painter.rect_stroke(swatch, 7.0, Stroke::new(1.0, p.border), StrokeKind::Inside);
        painter.circle_filled(swatch.center(), 7.0, p.accent);
    } else {
        painter.rect_filled(swatch, 7.0, palette.bg);
        painter.rect_stroke(
            swatch,
            7.0,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        painter.circle_filled(swatch.center(), 7.0, palette.accent);
    }
    let name_right = rect.right() - if selected { 24.0 } else { 8.0 };
    let clip = egui::Rect::from_min_max(
        Pos2::new(rect.left() + 60.0, rect.top() + 6.0),
        Pos2::new(name_right, rect.bottom() - 6.0),
    );
    let clipped = painter.with_clip_rect(clip);
    let name_galley =
        clipped.layout_no_wrap(name.to_owned(), FontId::proportional(11.5), palette.text);
    clipped.galley(
        Pos2::new(rect.left() + 60.0, rect.top() + 15.0),
        name_galley,
        palette.text,
    );
    let kind_galley =
        painter.layout_no_wrap(kind.to_owned(), FontId::proportional(10.0), palette.muted);
    painter.galley(
        Pos2::new(rect.left() + 60.0, rect.top() + 36.0),
        kind_galley,
        palette.muted,
    );
    if selected {
        let center = Pos2::new(rect.right() - 18.0, rect.top() + 18.0);
        painter.circle_filled(center, 8.0, palette.accent);
        icons::check(
            painter,
            egui::Rect::from_center_size(center, Vec2::splat(9.0)),
            palette.on_accent,
            1.7,
        );
    }
    response.on_hover_text(name).clicked()
}

fn settings_sidebar_item(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: egui::Rect,
    top: f32,
    item: SettingsPage,
    label: &str,
    page: &mut SettingsPage,
) {
    let item_rect = egui::Rect::from_min_size(
        Pos2::new(rect.left() + 12.0, rect.top() + top),
        Vec2::new(132.0, 34.0),
    );
    let response = ui.interact(
        item_rect,
        ui.scope_id().with(("settings-nav", label)),
        Sense::click(),
    );
    let painter = ui.painter();
    let selected = *page == item;
    if selected {
        painter.rect_filled(item_rect, 8.0, palette.accent_soft);
        painter.rect_stroke(
            item_rect,
            8.0,
            Stroke::new(1.0, palette.accent_border),
            StrokeKind::Inside,
        );
        painter.rect_filled(
            egui::Rect::from_min_size(
                Pos2::new(item_rect.left(), item_rect.top() + 8.0),
                Vec2::new(3.0, 18.0),
            ),
            1.5,
            palette.accent,
        );
    } else if response.hovered() {
        painter.rect_filled(item_rect, 8.0, palette.fill_quiet);
    }
    let color = if selected {
        palette.accent_text
    } else {
        palette.muted
    };
    let icon_rect = egui::Rect::from_center_size(
        Pos2::new(item_rect.left() + 19.0, item_rect.center().y),
        Vec2::splat(15.0),
    );
    match label {
        "General" => icons::sliders(painter, icon_rect, color, 1.6),
        "Themes" => icons::grid(painter, icon_rect, color),
        "Files" => icons::folder(painter, icon_rect, color),
        "Keys" => icons::keyboard(painter, icon_rect, color, 1.6),
        "Advanced" => icons::gear(painter, icon_rect, color, 1.6),
        _ => icons::download(painter, icon_rect, color, 1.6),
    }
    painter.text(
        Pos2::new(item_rect.left() + 34.0, item_rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        if selected {
            palette.accent_text
        } else {
            palette.text
        },
    );
    if response.clicked() {
        *page = item;
    }
}

fn draw_settings_sidebar(
    ui: &mut egui::Ui,
    palette: &Palette,
    rect: egui::Rect,
    page: &mut SettingsPage,
) {
    {
        let painter = ui.painter();
        let icon = egui::Rect::from_min_size(
            Pos2::new(rect.left() + 18.0, rect.top() + 20.0),
            Vec2::splat(26.0),
        );
        painter.rect_filled(icon, 8.0, palette.accent_soft);
        painter.rect_stroke(
            icon,
            8.0,
            Stroke::new(1.0, palette.accent_border),
            StrokeKind::Inside,
        );
        painter.text(
            icon.center(),
            egui::Align2::CENTER_CENTER,
            "N",
            FontId::proportional(13.0),
            palette.accent_text,
        );
        painter.text(
            Pos2::new(rect.left() + 54.0, rect.top() + 31.0),
            egui::Align2::LEFT_CENTER,
            "Nimbus",
            FontId::proportional(14.0),
            palette.text,
        );
        painter.text(
            Pos2::new(rect.left() + 54.0, rect.top() + 47.0),
            egui::Align2::LEFT_CENTER,
            "v0.1.0",
            FontId::proportional(10.5),
            palette.faint,
        );
        painter.text(
            Pos2::new(rect.left() + 18.0, rect.top() + 82.0),
            egui::Align2::LEFT_CENTER,
            "GENERAL",
            FontId::proportional(9.5),
            palette.faint,
        );
        painter.text(
            Pos2::new(rect.left() + 18.0, rect.top() + 266.0),
            egui::Align2::LEFT_CENTER,
            "SYSTEM",
            FontId::proportional(9.5),
            palette.faint,
        );
    }
    settings_sidebar_item(
        ui,
        palette,
        rect,
        94.0,
        SettingsPage::General,
        "General",
        page,
    );
    settings_sidebar_item(
        ui,
        palette,
        rect,
        132.0,
        SettingsPage::Themes,
        "Themes",
        page,
    );
    settings_sidebar_item(ui, palette, rect, 170.0, SettingsPage::Files, "Files", page);
    settings_sidebar_item(ui, palette, rect, 208.0, SettingsPage::Keys, "Keys", page);
    settings_sidebar_item(
        ui,
        palette,
        rect,
        278.0,
        SettingsPage::Advanced,
        "Advanced",
        page,
    );
    settings_sidebar_item(
        ui,
        palette,
        rect,
        316.0,
        SettingsPage::Updates,
        "Updates",
        page,
    );
    {
        let painter = ui.painter();
        let bottom = rect.bottom();
        painter.rect_filled(
            egui::Rect::from_min_size(
                Pos2::new(rect.left() + 18.0, bottom - 76.0),
                Vec2::new(120.0, 1.0),
            ),
            0.0,
            palette.divider,
        );
        painter.text(
            Pos2::new(rect.left() + 18.0, bottom - 56.0),
            egui::Align2::LEFT_CENTER,
            format!("Nimbus {}", env!("CARGO_PKG_VERSION")),
            FontId::proportional(11.0),
            palette.muted,
        );
        painter.circle_filled(
            Pos2::new(rect.left() + 21.0, bottom - 32.0),
            3.0,
            palette.green,
        );
        painter.text(
            Pos2::new(rect.left() + 30.0, bottom - 32.0),
            egui::Align2::LEFT_CENTER,
            "Saved automatically",
            FontId::proportional(10.5),
            palette.faint,
        );
    }
}

const DIALOG_HEADER_H: f32 = 46.0;

#[derive(Clone, Copy)]
enum DialogIcon {
    Search,
    Folder,
    Document,
    Warning,
    Archive,
    Globe,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogButtonKind {
    Secondary,
    Primary,
    Danger,
}

/// One dialog shell: centered card, custom title bar with close dot, and a padded body.
fn dialog_window(
    ctx: &egui::Context,
    palette: &Palette,
    title: &str,
    width: f32,
    bounds: egui::Rect,
    add_body: impl FnOnce(&mut egui::Ui),
) -> bool {
    let mut open = true;
    let frame = egui::Frame::new()
        .fill(palette.panel)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(16)
        .inner_margin(egui::Margin::same(0))
        .shadow(egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: palette.shadow,
        });
    egui::Window::new(title)
        .title_bar(false)
        .constrain_to(bounds)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .movable(false)
        .frame(frame)
        .default_width(width)
        .min_width(width)
        .max_width(width)
        .show(ctx, |ui| {
            let header_rect =
                egui::Rect::from_min_size(ui.cursor().min, Vec2::new(width, DIALOG_HEADER_H));
            ui.allocate_rect(header_rect, Sense::hover());
            let cy = header_rect.top() + DIALOG_HEADER_H / 2.0;
            let close_center = Pos2::new(header_rect.left() + 26.0, cy);
            let close_rect = egui::Rect::from_center_size(close_center, Vec2::splat(24.0));
            let close_resp = ui.interact(
                close_rect,
                ui.make_persistent_id(("dialog-close", title)),
                Sense::click(),
            );
            {
                let painter = ui.painter();
                for (i, color) in [
                    (0.0, palette.danger),
                    (20.0, palette.amber),
                    (40.0, palette.green),
                ] {
                    painter.circle_filled(Pos2::new(header_rect.left() + 26.0 + i, cy), 6.0, color);
                }
                if close_resp.hovered() {
                    painter.circle_stroke(close_center, 7.5, Stroke::new(1.0, palette.text));
                }
                painter.text(
                    Pos2::new(header_rect.center().x, cy),
                    egui::Align2::CENTER_CENTER,
                    title,
                    FontId::proportional(12.5),
                    palette.muted,
                );
                painter.hline(
                    header_rect.x_range(),
                    header_rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.divider),
                );
            }
            if close_resp.on_hover_text("Close").clicked() {
                open = false;
            }
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 24,
                    right: 24,
                    top: 20,
                    bottom: 24,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
                    add_body(ui);
                });
        });
    open
}

fn dialog_card_paint(
    ui: &mut egui::Ui,
    palette: &Palette,
    height: f32,
    add: impl FnOnce(&egui::Painter, egui::Rect),
) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    {
        let painter = ui.painter();
        painter.rect_filled(rect, 10.0, palette.column);
        painter.rect_stroke(
            rect,
            10.0,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        add(painter, rect);
    }
    response
}

fn dialog_card<R>(ui: &mut egui::Ui, palette: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(palette.column)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 0.0);
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn dialog_button_size(
    ui: &mut egui::Ui,
    palette: &Palette,
    label: &str,
    width: f32,
    height: f32,
    kind: DialogButtonKind,
    enabled: bool,
) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let hovered = enabled && response.hovered();
    let (bg, stroke, fg) = if !enabled {
        (palette.raised, palette.border, palette.faint)
    } else {
        match kind {
            DialogButtonKind::Primary => (
                if hovered {
                    palette::mix(palette.accent, palette.text, 0.12)
                } else {
                    palette.accent
                },
                palette::mix(palette.accent, palette.text, 0.25),
                palette.on_accent,
            ),
            DialogButtonKind::Danger => (
                if hovered {
                    palette::mix(palette.danger, palette.text, 0.12)
                } else {
                    palette.danger
                },
                palette::mix(palette.danger, palette.text, 0.25),
                palette.bg,
            ),
            DialogButtonKind::Secondary => (
                if hovered {
                    palette::mix(palette.raised, palette.text, 0.08)
                } else {
                    palette.raised
                },
                palette.border,
                palette.text,
            ),
        }
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, bg);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), fg);
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    enabled && response.clicked()
}

fn dialog_field(
    ui: &mut egui::Ui,
    palette: &Palette,
    text: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    icon: Option<DialogIcon>,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let left = if let Some(icon) = icon {
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, palette.sunken);
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        let icon_rect = egui::Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Vec2::splat(14.0),
        );
        paint_dialog_icon(painter, palette, icon_rect, icon, palette.muted);
        34.0
    } else {
        let painter = ui.painter();
        painter.rect_filled(rect, 8.0, palette.sunken);
        painter.rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        12.0
    };
    let edit_rect = egui::Rect::from_min_max(
        Pos2::new(rect.left() + left, rect.top() + 1.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 1.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let pad = (((height - 18.0) / 2.0).round().clamp(0.0, 12.0)) as i8;
    let response = child.add(
        egui::TextEdit::singleline(text)
            .frame(egui::Frame::NONE)
            .background_color(Color32::TRANSPARENT)
            .text_color(palette.text)
            .font(FontId::proportional(12.5))
            .hint_text(egui::RichText::new(hint).color(palette.faint))
            .margin(egui::Margin::symmetric(0, pad))
            .desired_width(edit_rect.width().max(1.0)),
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            8.0,
            Stroke::new(1.0, palette.focus),
            StrokeKind::Inside,
        );
    }
    response
}

fn dialog_checkbox(ui: &mut egui::Ui, palette: &Palette, checked: &mut bool, label: &str) -> bool {
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.0), palette.text)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(text_w + 28.0, 22.0), Sense::click());
    let painter = ui.painter();
    let box_rect = egui::Rect::from_center_size(
        Pos2::new(rect.left() + 9.0, rect.center().y),
        Vec2::splat(18.0),
    );
    painter.rect_filled(
        box_rect,
        5.0,
        if *checked {
            palette.accent
        } else {
            palette.sunken
        },
    );
    painter.rect_stroke(
        box_rect,
        5.0,
        Stroke::new(
            1.0,
            if *checked {
                palette::mix(palette.accent, palette.text, 0.25)
            } else {
                palette.border
            },
        ),
        StrokeKind::Inside,
    );
    if *checked {
        icons::check(painter, box_rect.shrink(3.0), palette.on_accent, 1.7);
    }
    painter.text(
        Pos2::new(rect.left() + 26.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        palette.text,
    );
    if response.clicked() {
        *checked = !*checked;
        true
    } else {
        false
    }
}

fn dialog_toggle_row(ui: &mut egui::Ui, palette: &Palette, label: &str, on: &mut bool) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let painter = ui.painter();
    painter.text(
        Pos2::new(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        palette.text,
    );
    let center = Pos2::new(rect.right() - 17.0, rect.center().y);
    let track = egui::Rect::from_center_size(center, Vec2::new(34.0, 20.0));
    painter.rect_filled(
        track,
        10.0,
        if *on { palette.accent } else { palette.raised },
    );
    painter.rect_stroke(
        track,
        10.0,
        Stroke::new(
            1.0,
            if *on {
                palette.accent_text
            } else {
                palette.border
            },
        ),
        StrokeKind::Inside,
    );
    let knob_x = if *on {
        track.right() - 10.0
    } else {
        track.left() + 10.0
    };
    painter.circle_filled(
        Pos2::new(knob_x, center.y),
        7.0,
        if *on {
            palette.on_accent
        } else {
            palette.muted
        },
    );
    if response.clicked() {
        *on = !*on;
        true
    } else {
        false
    }
}

fn dialog_tab(ui: &mut egui::Ui, palette: &Palette, label: &str, width: f32, active: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let painter = ui.painter();
    let fill = if active {
        palette.accent_soft
    } else if response.hovered() {
        palette.fill_quiet
    } else {
        palette::mix(palette.panel, palette.raised, 0.5)
    };
    let stroke = if active {
        palette.accent_border
    } else {
        palette.border
    };
    painter.rect_filled(rect, 8.0, fill);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    let color = if active {
        palette.accent_text
    } else {
        palette.muted
    };
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(11.5), color);
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
    response.clicked()
}

fn dialog_badge(
    painter: &egui::Painter,
    palette: &Palette,
    rect: egui::Rect,
    label: &str,
    accent: bool,
) {
    let fill = if accent {
        palette.accent_soft
    } else {
        palette.raised
    };
    let stroke = if accent {
        palette.accent_border
    } else {
        palette.border
    };
    let color = if accent {
        palette.accent_text
    } else {
        palette.muted
    };
    painter.rect_filled(rect, 6.0, fill);
    painter.rect_stroke(rect, 6.0, Stroke::new(1.0, stroke), StrokeKind::Inside);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(9.5),
        color,
    );
}

fn dialog_file_color(palette: &Palette, name: &str) -> Color32 {
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "xlsx" | "xls" | "csv" | "json" => palette.green,
        "png" | "jpg" | "jpeg" | "gif" | "webp" => palette.pink,
        "md" | "txt" | "toml" | "yaml" | "yml" => palette.violet,
        _ => palette.blue,
    }
}

fn dialog_file_icon(
    painter: &egui::Painter,
    palette: &Palette,
    rect: egui::Rect,
    name: &str,
    is_dir: bool,
) {
    if is_dir {
        icons::folder(painter, rect, palette.blue);
    } else {
        icons::file(
            painter,
            rect,
            dialog_file_color(palette, name),
            palette.icon_paper,
            palette.icon_edge,
        );
    }
}

fn paint_dialog_icon(
    painter: &egui::Painter,
    _palette: &Palette,
    rect: egui::Rect,
    kind: DialogIcon,
    color: Color32,
) {
    match kind {
        DialogIcon::Search => icons::search(painter, rect, color, 1.5),
        DialogIcon::Folder => icons::folder(painter, rect, color),
        DialogIcon::Document => icons::document(painter, rect, color, 1.4),
        DialogIcon::Warning => {
            let at = |x: f32, y: f32| {
                Pos2::new(
                    rect.left() + x / 16.0 * rect.width(),
                    rect.top() + y / 16.0 * rect.height(),
                )
            };
            painter.add(egui::Shape::closed_line(
                vec![at(8.0, 2.0), at(14.6, 13.2), at(1.4, 13.2)],
                Stroke::new(1.7, color),
            ));
            painter.line_segment([at(8.0, 6.0), at(8.0, 9.4)], Stroke::new(1.7, color));
            painter.circle_filled(at(8.0, 11.4), 1.0, color);
        }
        DialogIcon::Archive => {
            let at = |x: f32, y: f32| {
                Pos2::new(
                    rect.left() + x / 16.0 * rect.width(),
                    rect.top() + y / 16.0 * rect.height(),
                )
            };
            let top = egui::Rect::from_min_max(at(2.0, 3.0), at(14.0, 6.0));
            let body = egui::Rect::from_min_max(at(3.2, 6.0), at(12.8, 13.0));
            painter.rect_stroke(top, 1.0, Stroke::new(1.5, color), StrokeKind::Inside);
            painter.rect_stroke(body, 1.0, Stroke::new(1.5, color), StrokeKind::Inside);
            painter.line_segment([at(6.5, 8.5), at(9.5, 8.5)], Stroke::new(1.5, color));
        }
        DialogIcon::Globe => {
            let c = rect.center();
            let r = rect.width().min(rect.height()) * 0.42;
            painter.circle_stroke(c, r, Stroke::new(1.5, color));
            painter.line_segment(
                [Pos2::new(c.x - r, c.y), Pos2::new(c.x + r, c.y)],
                Stroke::new(1.4, color),
            );
            painter.line_segment(
                [Pos2::new(c.x, c.y - r), Pos2::new(c.x, c.y + r)],
                Stroke::new(1.4, color),
            );
        }
    }
}

/// The area dialogs can use: below the app titlebar on macOS, so they cannot cover the
/// traffic light buttons.
fn dialog_bounds(ctx: &egui::Context, drawn_titlebar: bool) -> egui::Rect {
    let rect = ctx.content_rect();
    let top = if drawn_titlebar { TOPBAR_H } else { 0.0 };
    egui::Rect::from_min_max(Pos2::new(rect.min.x, rect.min.y + top), rect.max)
}

fn read_properties(path: &Path) -> std::io::Result<FileProperties> {
    let meta = std::fs::symlink_metadata(path)?;
    let file_type = meta.file_type();
    let is_symlink = file_type.is_symlink();
    let link_target = if is_symlink {
        std::fs::read_link(path).ok()
    } else {
        None
    };
    let kind = if is_symlink {
        "Symbolic link".to_string()
    } else if file_type.is_dir() {
        "Folder".to_string()
    } else {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if !ext.is_empty() => format!("File (.{ext})"),
            _ => "File".to_string(),
        }
    };
    let size = if file_type.is_dir() {
        None
    } else {
        Some(meta.len())
    };
    let permission_text = permission_text(&meta);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode())
    };
    #[cfg(not(unix))]
    let mode = None;
    Ok(FileProperties {
        kind,
        size,
        modified: meta.modified().ok(),
        created: meta.created().ok(),
        accessed: meta.accessed().ok(),
        link_target,
        permission_text,
        mode,
    })
}

fn permission_text(meta: &std::fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        let mut text = String::new();
        for shift in [6, 3, 0] {
            let bits = (mode >> shift) & 0o7;
            text.push(if bits & 0o4 != 0 { 'r' } else { '-' });
            text.push(if bits & 0o2 != 0 { 'w' } else { '-' });
            text.push(if bits & 0o1 != 0 { 'x' } else { '-' });
        }
        format!("{:o} ({text})", mode)
    }
    #[cfg(not(unix))]
    {
        if meta.permissions().readonly() {
            "Read-only".to_string()
        } else {
            "Read and write".to_string()
        }
    }
}

fn time_label(time: Option<std::time::SystemTime>) -> String {
    match time {
        Some(time) => age_text(Some(time), std::time::SystemTime::now()),
        None => "Unknown".to_string(),
    }
}

fn draw_place_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32, kind: u8) {
    match kind {
        0 => icons::home(painter, rect, color, 1.6),
        1 => icons::desktop(painter, rect, color, 1.6),
        2 => icons::document(painter, rect, color, 1.6),
        3 => icons::download(painter, rect, color, 1.6),
        5 => {
            let body = egui::Rect::from_min_max(
                Pos2::new(rect.left() + 3.0, rect.top() + 5.0),
                Pos2::new(rect.right() - 3.0, rect.bottom() - 2.0),
            );
            painter.rect_stroke(body, 2.0, Stroke::new(1.6, color), StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(rect.left() + 1.5, rect.top() + 5.0),
                    Pos2::new(rect.right() - 1.5, rect.top() + 5.0),
                ],
                Stroke::new(1.6, color),
            );
            painter.line_segment(
                [
                    Pos2::new(rect.center().x, rect.top() + 2.0),
                    Pos2::new(rect.center().x, rect.top() + 5.0),
                ],
                Stroke::new(1.6, color),
            );
            for step in [-3.0f32, 0.0, 3.0] {
                painter.line_segment(
                    [
                        Pos2::new(rect.center().x + step, body.top() + 3.0),
                        Pos2::new(rect.center().x + step, body.bottom() - 3.0),
                    ],
                    Stroke::new(1.2, color),
                );
            }
        }
        6 => {
            let body = egui::Rect::from_min_max(
                Pos2::new(rect.left() + 2.0, rect.top() + 3.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0),
            );
            painter.rect_stroke(body, 2.0, Stroke::new(1.6, color), StrokeKind::Inside);
            painter.circle_filled(Pos2::new(rect.center().x, body.bottom() - 4.0), 1.5, color);
            painter.line_segment(
                [
                    Pos2::new(body.left() + 3.0, body.top() + 4.0),
                    Pos2::new(body.right() - 3.0, body.top() + 4.0),
                ],
                Stroke::new(1.2, color),
            );
        }
        7 => {
            painter.circle_stroke(rect.center(), rect.width() / 2.0, Stroke::new(1.5, color));
            painter.line_segment(
                [
                    Pos2::new(rect.left(), rect.center().y),
                    Pos2::new(rect.right(), rect.center().y),
                ],
                Stroke::new(1.2, color),
            );
            let inner = egui::Rect::from_center_size(
                rect.center(),
                Vec2::new(rect.width() * 0.55, rect.height()),
            );
            painter.rect_stroke(inner, 4.0, Stroke::new(1.2, color), StrokeKind::Inside);
        }
        _ => icons::image(painter, rect, color, 1.6),
    }
}

fn draw_status_text(
    painter: &egui::Painter,
    x: f32,
    cy: f32,
    text: &str,
    size: f32,
    _strong: bool,
    color: Color32,
) -> f32 {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let width = galley.size().x;
    painter.galley(Pos2::new(x, cy - galley.size().y / 2.0), galley, color);
    x + width
}

fn paint_keycap(
    painter: &egui::Painter,
    palette: &Palette,
    label: &str,
    rect: egui::Rect,
    size: f32,
) {
    let bg = palette::mix(palette.column, palette.raised, 0.6);
    painter.rect_filled(rect, 5.0, bg);
    painter.rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, palette.border),
        StrokeKind::Inside,
    );
    let color = text_secondary(palette);
    let galley = painter.layout_no_wrap(label.to_owned(), FontId::proportional(size), color);
    painter.galley(
        Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        color,
    );
}

fn relative_path_label(path: &Path) -> String {
    let mut names: Vec<String> = Vec::new();
    for part in path.ancestors().take(2) {
        if let Some(name) = part.file_name() {
            names.push(name.to_string_lossy().into_owned());
        }
    }
    names.reverse();
    if names.is_empty() {
        path.display().to_string()
    } else {
        names.join(" / ")
    }
}

fn fit_text(
    ui: &egui::Ui,
    text: &str,
    font: &FontId,
    color: Color32,
    width: f32,
) -> Arc<egui::Galley> {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if galley.size().x <= width {
        return galley;
    }
    let mut cut: Vec<char> = text.chars().collect();
    while !cut.is_empty() {
        cut.pop();
        let candidate = format!("{}…", cut.iter().collect::<String>());
        let galley = painter.layout_no_wrap(candidate, font.clone(), color);
        if galley.size().x <= width {
            return galley;
        }
    }
    painter.layout_no_wrap("…".to_owned(), font.clone(), color)
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let cut: String = text.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

/// The key press as chord text: `Cmd+K`, `Shift+Tab`, `j`, `G`, `Space`.
/// A plain letter is lowercase; with Shift it is the uppercase letter.
fn chord_text(key: Key, modifiers: egui::Modifiers) -> String {
    let name = key.name();
    let letter = name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic());
    let plain_shift =
        letter && modifiers.shift && !modifiers.command && !modifiers.ctrl && !modifiers.alt;
    let mut text = String::new();
    if modifiers.command {
        text.push_str("Cmd+");
    }
    if modifiers.ctrl && !modifiers.command {
        text.push_str("Ctrl+");
    }
    if modifiers.alt {
        text.push_str("Alt+");
    }
    if modifiers.shift && !plain_shift {
        text.push_str("Shift+");
    }
    if letter {
        if modifiers.shift {
            text.push_str(&name.to_ascii_uppercase());
        } else {
            text.push_str(&name.to_ascii_lowercase());
        }
    } else {
        text.push_str(name);
    }
    text
}

/// The plain key for vim sequences: its letter with case, or its own name.
fn plain_key(key: Key, modifiers: egui::Modifiers) -> String {
    let name = key.name();
    if name.chars().count() == 1 {
        if modifiers.shift {
            name.to_ascii_uppercase()
        } else {
            name.to_ascii_lowercase()
        }
    } else {
        name.to_string()
    }
}

/// Whether the sidebar has room. A tile narrower than this shows the columns only.
fn sidebar_visible(enabled: bool, width: f32) -> bool {
    enabled && width >= 720.0
}

/// Whether the preview has room beside the columns.
fn preview_visible(open: bool, width: f32) -> bool {
    open && width >= 820.0
}

fn pane_at(path: PathBuf, prefs: &Prefs) -> Pane {
    let mut pane = Pane::new_pending(path);
    pane.show_hidden = prefs.files.show_hidden;
    pane.view = view_from(&prefs.files.view);
    pane.preview = prefs.files.preview;
    pane.spec = SortSpec {
        key: sort_from(&prefs.files.sort),
        descending: prefs.files.sort_descending,
        ..SortSpec::default()
    };
    pane
}

fn start_folder() -> PathBuf {
    if let Some(arg) = std::env::args_os().nth(1) {
        let path = PathBuf::from(arg);
        if path.is_dir() {
            return path;
        }
    }
    if let Ok(cwd) = std::env::current_dir()
        && cwd.is_dir()
    {
        return cwd;
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Watches one folder without descending into it. A watch error sets `problem`, so the app
/// can tell the user to use the manual refresh key.
fn watch_folder(
    dir: &Path,
    flag: Arc<AtomicBool>,
    problem: Arc<AtomicBool>,
) -> Option<notify::RecommendedWatcher> {
    use notify::RecursiveMode;
    let mut watcher = notify::recommended_watcher(
        move |event: Result<notify::Event, notify::Error>| match event {
            Ok(event) => {
                if !event.kind.is_access() {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Err(_) => problem.store(true, Ordering::SeqCst),
        },
    )
    .ok()?;
    watcher.watch(dir, RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

fn watch_themes(dir: &Path, flag: Arc<AtomicBool>) -> Option<notify::RecommendedWatcher> {
    use notify::RecursiveMode;
    let _ = std::fs::create_dir_all(dir);
    let mut watcher =
        notify::recommended_watcher(move |event: Result<notify::Event, notify::Error>| {
            if let Ok(event) = event
                && !event.kind.is_access()
            {
                flag.store(true, Ordering::SeqCst);
            }
        })
        .ok()?;
    watcher.watch(dir, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

#[allow(dead_code)]
fn dummy(_: &BTreeMap<String, String>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_tile_drops_the_sidebar_and_the_preview() {
        assert!(sidebar_visible(true, 1280.0));
        assert!(!sidebar_visible(true, 719.0));
        assert!(!sidebar_visible(false, 1280.0));
        assert!(preview_visible(true, 900.0));
        assert!(!preview_visible(true, 819.0));
        assert!(!preview_visible(false, 900.0));
    }

    #[test]
    fn the_smallest_window_still_shows_columns() {
        let width = 380.0;
        assert!(!sidebar_visible(true, width));
        assert!(!preview_visible(true, width));
    }

    #[test]
    fn a_folder_watch_opens_for_a_real_folder_only() {
        let dir = tempfile::tempdir().expect("temp");
        let flag = Arc::new(AtomicBool::new(false));
        let problem = Arc::new(AtomicBool::new(false));
        assert!(watch_folder(dir.path(), flag.clone(), problem.clone()).is_some());
        assert!(watch_folder(&dir.path().join("missing"), flag, problem).is_none());
    }

    #[test]
    fn image_zoom_keeps_the_point_under_the_pointer() {
        let center = Pos2::new(100.0, 100.0);
        let pivot = Pos2::new(150.0, 100.0);
        let (zoom, pan) = zoom_image_view(1.0, Vec2::ZERO, 2.0, pivot, center);
        assert!((zoom - 2.0).abs() < 1e-5);
        assert!((pan - Vec2::new(-50.0, 0.0)).length() < 1e-4);
        let (zoom, pan) = zoom_image_view(zoom, pan, 0.5, pivot, center);
        assert_eq!((zoom, pan), (1.0, Vec2::ZERO));
    }

    #[test]
    fn image_pan_stays_inside_the_frame() {
        let clamped = clamp_image_pan(
            Vec2::new(500.0, -500.0),
            Vec2::new(400.0, 300.0),
            Vec2::new(200.0, 200.0),
        );
        assert_eq!(clamped, Vec2::new(100.0, -50.0));
        let fitted = clamp_image_pan(
            Vec2::new(10.0, 10.0),
            Vec2::new(150.0, 180.0),
            Vec2::new(200.0, 200.0),
        );
        assert_eq!(fitted, Vec2::ZERO);
    }

    #[test]
    fn vim_sequences_are_bound_in_the_vim_set_only() {
        let vim = Dispatcher::new(ShortcutSet::by_name("Vim"));
        assert_eq!(vim.lookup("Ctrl+B"), Some(Action::ToggleSidebar));
        let default = Dispatcher::new(ShortcutSet::by_name("Default"));
        assert_eq!(default.lookup("Ctrl+B"), Some(Action::ToggleSidebar));
    }

    #[test]
    fn gnome_button_layout_follows_side_and_order() {
        let buttons = parse_button_layout("'appmenu:minimize,maximize,close'");
        assert!(buttons.left.is_empty());
        assert_eq!(
            buttons.right,
            vec![
                TitlebarButton::Minimize,
                TitlebarButton::Maximize,
                TitlebarButton::Close
            ]
        );
        let buttons = parse_button_layout("close,minimize,maximize:");
        assert_eq!(
            buttons.left,
            vec![
                TitlebarButton::Close,
                TitlebarButton::Minimize,
                TitlebarButton::Maximize
            ]
        );
        assert!(buttons.right.is_empty());
        let buttons = parse_button_layout(":close");
        assert_eq!(buttons.right, vec![TitlebarButton::Close]);
        let fallback = parse_button_layout("");
        assert_eq!(
            fallback.right,
            vec![
                TitlebarButton::Minimize,
                TitlebarButton::Maximize,
                TitlebarButton::Close
            ]
        );
    }
}
