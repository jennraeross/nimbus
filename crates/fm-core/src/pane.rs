//! A pane: the stack of Miller columns, its focus, selection and history.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use fm_fs::FsError;

use crate::entry::{Entry, Listing, list_dir};
use crate::sort::SortSpec;

/// The three ways a pane shows a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewMode {
    /// Finder-style columns: every folder opens a new column.
    #[default]
    Miller,
    /// Thumbnail cells.
    Grid,
    /// One sortable list.
    Columns,
}

impl ViewMode {
    /// Label for menus and the status bar.
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Miller => "Columns (Miller)",
            ViewMode::Grid => "Icons",
            ViewMode::Columns => "List",
        }
    }

    /// The three modes in menu order.
    pub const ALL: [ViewMode; 3] = [ViewMode::Miller, ViewMode::Grid, ViewMode::Columns];
}

/// Where the keyboard is after an action, for the app to act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    /// Nothing to do.
    None,
    /// Open this path with the OS handler.
    Open(PathBuf),
    /// The columns changed; the pane needs a repaint.
    Changed,
}

/// One column: a folder and the rows it shows.
#[derive(Clone, Debug)]
pub struct Column {
    /// The folder.
    pub path: PathBuf,
    /// Every row, sorted.
    pub entries: Vec<Entry>,
    /// Indices into `entries` that pass the filter, in display order.
    pub visible: Vec<usize>,
    /// The selected rows, as indices into `entries`.
    pub selected: BTreeSet<usize>,
    /// The keyboard row, as an index into `entries`.
    pub cursor: Option<usize>,
    /// Where a shift-range starts.
    pub anchor: Option<usize>,
    /// Why the folder did not load fully.
    pub error: Option<FsError>,
    /// The filter text this column was last filtered with.
    pub filter: String,
    /// Ask the UI to scroll the cursor into view on the next frame.
    pub scroll_to_cursor: bool,
    /// A worker is reading this folder right now.
    pub loading: bool,
}

impl Column {
    /// An empty column for `path`.
    pub fn new(path: PathBuf) -> Self {
        Column {
            path,
            entries: Vec::new(),
            visible: Vec::new(),
            selected: BTreeSet::new(),
            cursor: None,
            anchor: None,
            error: None,
            filter: String::new(),
            scroll_to_cursor: true,
            loading: true,
        }
    }

    /// Reads the folder from disk and sorts it.
    pub fn load(&mut self, spec: &SortSpec, show_hidden: bool, filter: &str) {
        let mut listing = list_dir(&self.path);
        if !show_hidden {
            listing.entries.retain(|e| !e.hidden);
        }
        spec.apply(&mut listing.entries);
        self.apply_listing(listing, filter);
    }

    /// Replaces the rows with a listing already read, filtered and sorted by a worker.
    /// Selection and cursor stay on the same paths when they still exist.
    pub fn apply_listing(&mut self, listing: Listing, filter: &str) {
        let previous: Vec<PathBuf> = self
            .selected
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .map(|e| e.path.clone())
            .collect();
        let cursor_path = self
            .cursor
            .and_then(|i| self.entries.get(i))
            .map(|e| e.path.clone());
        self.error = listing.error;
        self.entries = listing.entries;
        self.selected.clear();
        for path in previous {
            if let Some(index) = self.entries.iter().position(|e| e.path == path) {
                self.selected.insert(index);
            }
        }
        self.cursor = match cursor_path {
            Some(path) => self.entries.iter().position(|e| e.path == path),
            None if !self.entries.is_empty() => Some(0),
            None => None,
        };
        self.filter = filter.to_string();
        self.recompute_visible();
        self.anchor = self.cursor;
        self.loading = false;
    }

    /// Rebuilds the visible list from the filter, keeping the cursor on its row.
    pub fn recompute_visible(&mut self) {
        let needle = self.filter.to_lowercase();
        self.visible = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| needle.is_empty() || e.name.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
        if let Some(cursor) = self.cursor
            && !self.visible.contains(&cursor)
        {
            self.cursor = self.visible.first().copied();
        }
    }

    /// The row under the keyboard.
    pub fn cursor_entry(&self) -> Option<&Entry> {
        self.cursor.and_then(|i| self.entries.get(i))
    }

    /// The selected rows, in display order.
    pub fn selected_entries(&self) -> Vec<&Entry> {
        self.selected
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .collect()
    }

    /// The path the column is showing.
    pub fn display_path(&self) -> PathBuf {
        self.cursor_entry()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
            .unwrap_or_else(|| self.path.clone())
    }

    /// Selects one row and puts the keyboard on it.
    pub fn select_only(&mut self, index: usize) {
        self.selected.clear();
        self.selected.insert(index);
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Adds or removes one row from the selection.
    pub fn toggle(&mut self, index: usize) {
        if !self.selected.remove(&index) {
            self.selected.insert(index);
        }
        self.cursor = Some(index);
        self.anchor = Some(index);
    }

    /// Extends the selection from the anchor to `index`.
    pub fn extend_to(&mut self, index: usize) {
        let anchor = self.anchor.unwrap_or(index);
        let Some(from) = self.visible.iter().position(|i| *i == anchor) else {
            self.select_only(index);
            return;
        };
        let Some(to) = self.visible.iter().position(|i| *i == index) else {
            self.select_only(index);
            return;
        };
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        self.selected = self.visible[low..=high].iter().copied().collect();
        self.cursor = Some(index);
    }

    /// Selects every visible row.
    pub fn select_all(&mut self) {
        self.selected = self.visible.iter().copied().collect();
        if self.cursor.is_none() {
            self.cursor = self.visible.first().copied();
        }
    }

    /// Clears the selection but keeps the cursor.
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// Moves the keyboard `delta` rows through the visible list, clamped at the ends.
    pub fn move_cursor(&mut self, delta: isize) {
        if self.visible.is_empty() {
            self.cursor = None;
            return;
        }
        let current = self
            .cursor
            .and_then(|index| self.visible.iter().position(|i| *i == index))
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, self.visible.len() as isize - 1) as usize;
        let index = self.visible[next];
        self.cursor = Some(index);
        self.anchor = Some(index);
        self.selected.clear();
        self.selected.insert(index);
        self.scroll_to_cursor = true;
    }

    /// Sets the keyboard row by its place in the visible list.
    pub fn set_cursor_visible(&mut self, pos: usize) {
        if let Some(index) = self.visible.get(pos).copied() {
            self.select_only(index);
            self.scroll_to_cursor = true;
        }
    }
}

/// Back and forward lists of folders.
#[derive(Clone, Debug, Default)]
pub struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    /// Records a visit to `path`.
    pub fn push(&mut self, path: PathBuf) {
        if self.back.last() == Some(&path) {
            return;
        }
        self.back.push(path);
        if self.back.len() > 100 {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    /// The previous folder, if any.
    pub fn back(&mut self, current: &Path) -> Option<PathBuf> {
        while let Some(path) = self.back.pop() {
            if path != current {
                self.forward.push(current.to_path_buf());
                return Some(path);
            }
        }
        None
    }

    /// The next folder, if any.
    pub fn forward(&mut self, current: &Path) -> Option<PathBuf> {
        while let Some(path) = self.forward.pop() {
            if path != current {
                self.back.push(current.to_path_buf());
                return Some(path);
            }
        }
        None
    }

    /// Whether a back step exists.
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }
}

/// One pane: a Miller stack, its focus and its settings.
#[derive(Clone, Debug)]
pub struct Pane {
    /// Left to right. Never empty.
    pub columns: Vec<Column>,
    /// The index of the focused column.
    pub focus: usize,
    /// How the pane draws.
    pub view: ViewMode,
    /// Sort rules, shared by every column.
    pub spec: SortSpec,
    /// Show dotfiles.
    pub show_hidden: bool,
    /// Filter text, shared by every column.
    pub filter: String,
    /// Folder history.
    pub history: History,
    /// Preview pane visible.
    pub preview: bool,
    /// A row to select when the focused column finishes loading (for search, location).
    pub pending_select: Option<PathBuf>,
}

impl Pane {
    /// A pane at `path`, loaded on the calling thread. Used by tests and small tools.
    pub fn new(path: PathBuf) -> Self {
        let mut pane = Pane::new_pending(path);
        pane.load();
        pane
    }

    /// A pane at `path` with no disk read yet. The UI requests a worker listing.
    pub fn new_pending(path: PathBuf) -> Self {
        Pane {
            columns: vec![Column::new(path)],
            focus: 0,
            view: ViewMode::Miller,
            spec: SortSpec::default(),
            show_hidden: false,
            filter: String::new(),
            history: History::default(),
            preview: false,
            pending_select: None,
        }
    }

    /// Where the pane is, as a path.
    pub fn path(&self) -> PathBuf {
        self.focused().path.clone()
    }

    /// The focused column.
    pub fn focused(&self) -> &Column {
        &self.columns[self.focus.min(self.columns.len() - 1)]
    }

    /// The focused column, mutable.
    pub fn focused_mut(&mut self) -> &mut Column {
        let focus = self.focus.min(self.columns.len() - 1);
        &mut self.columns[focus]
    }

    /// Re-reads every column, keeping selection and cursor by path.
    pub fn load(&mut self) {
        let spec = self.spec;
        for column in &mut self.columns {
            column.load(&spec, self.show_hidden, &self.filter);
        }
    }

    /// Re-reads only the focused column.
    pub fn refresh_focused(&mut self) {
        let spec = self.spec;
        let show_hidden = self.show_hidden;
        let filter = self.filter.clone();
        self.focused_mut().load(&spec, show_hidden, &filter);
    }

    /// Marks every column for a worker re-read. Old rows stay visible until new ones land.
    pub fn reload_pending(&mut self) {
        for column in &mut self.columns {
            column.loading = true;
        }
    }

    /// Marks the focused column for a worker re-read.
    pub fn reload_focused_pending(&mut self) {
        self.focused_mut().loading = true;
    }

    /// Applies a worker listing to column `index`. Keeps parent columns pointing at their
    /// child folder, selects a pending target path, and selects the first row in a new column.
    pub fn apply_listing_at(&mut self, index: usize, path: &Path, listing: Listing) -> bool {
        if index >= self.columns.len() || self.columns[index].path != path {
            return false;
        }
        let was_empty = self.columns[index].entries.is_empty();
        let filter = self.filter.clone();
        self.columns[index].apply_listing(listing, &filter);
        let child = self
            .columns
            .get(index + 1)
            .map(|column| column.path.clone());
        if let Some(child) = child {
            if let Some(position) = self.columns[index]
                .entries
                .iter()
                .position(|entry| entry.is_dir() && entry.path == child)
            {
                self.columns[index].select_only(position);
                self.columns[index].scroll_to_cursor = true;
            }
        } else if index == self.focus {
            let target = self.pending_select.take();
            let selected = target.and_then(|path| {
                self.columns[index]
                    .entries
                    .iter()
                    .position(|entry| entry.path == path)
            });
            if let Some(position) = selected {
                self.columns[index].select_only(position);
                self.columns[index].scroll_to_cursor = true;
            } else if was_empty
                && self.columns[index].selected.is_empty()
                && let Some(first) = self.columns[index].visible.first().copied()
            {
                self.columns[index].select_only(first);
            }
        }
        true
    }

    /// Sets the filter and re-filters every column without touching the disk.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter.clone();
        for column in &mut self.columns {
            column.filter = filter.clone();
            column.recompute_visible();
        }
    }

    /// Rewrites the sort rules and re-sorts what is loaded.
    pub fn set_sort(&mut self, spec: SortSpec) {
        self.spec = spec;
        for column in &mut self.columns {
            spec.apply(&mut column.entries);
            column.recompute_visible();
        }
    }

    /// Shows or hides dotfiles.
    pub fn set_show_hidden(&mut self, show: bool) {
        self.show_hidden = show;
        self.load();
    }

    /// `l` or `Enter`: descends into a folder, or asks the app to open a file.
    pub fn enter(&mut self) -> Intent {
        let intent = self.enter_pending();
        if intent == Intent::Changed {
            let spec = self.spec;
            let filter = self.filter.clone();
            let show_hidden = self.show_hidden;
            self.focused_mut().load(&spec, show_hidden, &filter);
            self.select_first_after_load();
        }
        intent
    }

    /// Like `enter`, but leaves a new folder column empty for a worker to fill.
    pub fn enter_pending(&mut self) -> Intent {
        let Some((path, is_dir)) = self
            .focused()
            .cursor_entry()
            .map(|e| (e.path.clone(), e.is_dir()))
        else {
            return Intent::None;
        };
        if is_dir {
            self.open_folder_pending(path);
            Intent::Changed
        } else {
            Intent::Open(path)
        }
    }

    /// Descends into `path` from the focused column.
    pub fn open_folder(&mut self, path: PathBuf) {
        self.open_folder_pending(path);
        let spec = self.spec;
        let filter = self.filter.clone();
        let show_hidden = self.show_hidden;
        self.focused_mut().load(&spec, show_hidden, &filter);
        self.select_first_after_load();
    }

    /// Adds a pending folder column for `path` without reading the disk.
    pub fn open_folder_pending(&mut self, path: PathBuf) {
        self.history.push(path.clone());
        self.columns.truncate(self.focus + 1);
        self.columns.push(Column::new(path));
        self.focus = self.columns.len() - 1;
        self.pending_select = None;
    }

    fn select_first_after_load(&mut self) {
        let column = self.focused_mut();
        column.cursor = None;
        column.selected.clear();
        column.anchor = None;
        if let Some(cursor) = column.visible.first().copied() {
            column.select_only(cursor);
        }
    }

    /// `h` or `Backspace`: up one column, then through history.
    pub fn back(&mut self) -> Intent {
        if self.focus > 0 {
            let left_path = self.columns[self.focus].path.clone();
            self.focus -= 1;
            if let Some(index) = self.columns[self.focus]
                .entries
                .iter()
                .position(|e| e.is_dir() && e.path == left_path)
            {
                self.columns[self.focus].select_only(index);
                self.columns[self.focus].scroll_to_cursor = true;
            }
            self.columns.truncate(self.focus + 1);
            return Intent::Changed;
        }
        self.go_back()
    }

    /// Walks the history back one step.
    pub fn go_back(&mut self) -> Intent {
        let current = self.path();
        if let Some(path) = self.history.back(&current) {
            self.locate_inner(&path, false);
            return Intent::Changed;
        }
        Intent::None
    }

    /// Walks the history back one step, loading folders on workers.
    pub fn go_back_pending(&mut self) -> Intent {
        let current = self.path();
        if let Some(path) = self.history.back(&current) {
            self.locate_inner_with(&path, false, false);
            return Intent::Changed;
        }
        Intent::None
    }

    /// Walks the history forward one step.
    pub fn go_forward(&mut self) -> Intent {
        let current = self.path();
        if let Some(path) = self.history.forward(&current) {
            self.locate_inner(&path, false);
            return Intent::Changed;
        }
        Intent::None
    }

    /// Walks the history forward one step, loading folders on workers.
    pub fn go_forward_pending(&mut self) -> Intent {
        let current = self.path();
        if let Some(path) = self.history.forward(&current) {
            self.locate_inner_with(&path, false, false);
            return Intent::Changed;
        }
        Intent::None
    }

    /// Moves focus one column left.
    pub fn focus_left(&mut self) -> Intent {
        if self.focus > 0 {
            self.focus -= 1;
            Intent::Changed
        } else {
            Intent::None
        }
    }

    /// Moves focus one column right into the folder the current column points at.
    pub fn focus_right(&mut self) -> Intent {
        if self.focus + 1 < self.columns.len() {
            self.focus += 1;
            Intent::Changed
        } else {
            self.enter()
        }
    }

    /// Rebuilds the stack so that `path` is the focused folder, with every parent column
    /// present. Used by the location field, the sidebar, search results and pins.
    pub fn locate(&mut self, path: &Path) {
        self.locate_inner(path, true);
    }

    /// Like `locate`, but leaves new columns empty for workers to fill. A file path
    /// selects that file in its parent folder once the listing arrives.
    pub fn locate_pending(&mut self, path: &Path) {
        self.locate_inner_with(path, true, false);
    }

    fn locate_inner(&mut self, path: &Path, record: bool) {
        self.locate_inner_with(path, record, true);
    }

    fn locate_inner_with(&mut self, path: &Path, record: bool, load: bool) {
        let mut path = path.to_path_buf();
        if !path.is_absolute() {
            path = self.focused().path.join(path);
        }
        self.pending_select = None;
        if !path.is_dir() {
            match path.parent().map(Path::to_path_buf) {
                Some(parent) if parent.is_dir() => {
                    if !load {
                        self.pending_select = Some(path.clone());
                    }
                    path = parent;
                }
                _ => return,
            }
        }
        let mut chain: Vec<PathBuf> = path.ancestors().map(Path::to_path_buf).collect();
        chain.reverse();
        let mut reuse = 0usize;
        for (column, wanted) in self.columns.iter().zip(chain.iter()) {
            if column.path == *wanted {
                reuse += 1;
            } else {
                break;
            }
        }
        self.columns.truncate(reuse);
        if load {
            let spec = self.spec;
            let filter = self.filter.clone();
            let show_hidden = self.show_hidden;
            if self.columns.is_empty() {
                self.columns.push(Column::new(chain[0].clone()));
            } else {
                let last = self.columns.len() - 1;
                self.columns[last].load(&spec, show_hidden, &filter);
            }
            for wanted in chain.iter().skip(reuse.max(1)) {
                let mut column = Column::new(wanted.clone());
                column.load(&spec, show_hidden, &filter);
                self.columns.push(column);
            }
        } else {
            if self.columns.is_empty() {
                self.columns.push(Column::new(chain[0].clone()));
            }
            for wanted in chain.iter().skip(reuse.max(1)) {
                self.columns.push(Column::new(wanted.clone()));
            }
        }
        self.focus = self.columns.len() - 1;
        if self.focus > 0 {
            let target = self.columns[self.focus].path.clone();
            if let Some(index) = self.columns[self.focus - 1]
                .entries
                .iter()
                .position(|e| e.is_dir() && e.path == target)
            {
                self.columns[self.focus - 1].select_only(index);
                self.columns[self.focus - 1].scroll_to_cursor = true;
            }
        }
        if !load
            && !self.focused().loading
            && let Some(target) = self.pending_select.take()
        {
            let found = self
                .focused()
                .entries
                .iter()
                .position(|entry| entry.path == target);
            if let Some(position) = found {
                self.focused_mut().select_only(position);
                self.focused_mut().scroll_to_cursor = true;
            }
        }
        if record {
            self.history.push(path);
        }
    }

    /// Points the pane at the folder the cursor is on, without committing.
    pub fn peek_path(&self) -> Option<PathBuf> {
        self.focused()
            .cursor_entry()
            .filter(|e| e.is_dir())
            .map(|e| e.path.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp");
        fs::create_dir(dir.path().join("alpha")).expect("a");
        fs::create_dir(dir.path().join("beta")).expect("b");
        fs::write(dir.path().join("one.txt"), b"1").expect("1");
        fs::write(dir.path().join("two.txt"), b"22").expect("2");
        fs::create_dir(dir.path().join("alpha").join("inner")).expect("inner");
        fs::write(dir.path().join("alpha").join("x.md"), b"x").expect("x");
        dir
    }

    #[test]
    fn pane_starts_with_one_column_and_selects_the_first_row() {
        let dir = fixture();
        let pane = Pane::new(dir.path().to_path_buf());
        assert_eq!(pane.columns.len(), 1);
        assert!(pane.focused().cursor.is_some());
        assert_eq!(pane.focused().entries.len(), 4);
    }

    #[test]
    fn enter_descends_and_back_returns_to_the_same_row() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        let alpha = pane
            .focused()
            .entries
            .iter()
            .position(|e| e.name == "alpha")
            .expect("alpha");
        pane.focused_mut().select_only(alpha);
        assert_eq!(pane.enter(), Intent::Changed);
        assert_eq!(pane.columns.len(), 2);
        assert_eq!(pane.focused().path, dir.path().join("alpha"));
        assert_eq!(pane.focused().entries.len(), 2);
        pane.back();
        assert_eq!(pane.columns.len(), 1);
        assert_eq!(
            pane.focused().cursor_entry().map(|e| e.name.as_str()),
            Some("alpha")
        );
    }

    #[test]
    fn files_ask_the_app_to_open_them() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        let one = pane
            .focused()
            .entries
            .iter()
            .position(|e| e.name == "one.txt")
            .expect("one");
        pane.focused_mut().select_only(one);
        assert_eq!(pane.enter(), Intent::Open(dir.path().join("one.txt")));
        assert_eq!(pane.columns.len(), 1);
    }

    #[test]
    fn filter_hides_rows_and_keeps_the_cursor_inside() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.set_filter("t".into());
        assert!(pane.focused().visible.len() < pane.focused().entries.len());
        let cursor = pane.focused().cursor.expect("cursor");
        assert!(pane.focused().visible.contains(&cursor));
    }

    #[test]
    fn hidden_rows_follow_the_toggle() {
        let dir = fixture();
        fs::write(dir.path().join(".secret"), b"s").expect("hidden");
        let mut pane = Pane::new(dir.path().to_path_buf());
        assert!(!pane.focused().entries.iter().any(|e| e.name == ".secret"));
        pane.set_show_hidden(true);
        assert!(pane.focused().entries.iter().any(|e| e.name == ".secret"));
    }

    #[test]
    fn locate_builds_the_parent_columns() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.locate(&dir.path().join("alpha").join("inner"));
        let paths: Vec<_> = pane.columns.iter().map(|c| c.path.clone()).collect();
        assert!(paths.len() >= 3);
        assert_eq!(paths[paths.len() - 2], dir.path().join("alpha"));
        assert_eq!(
            paths[paths.len() - 1],
            dir.path().join("alpha").join("inner")
        );
        assert_eq!(pane.focus, paths.len() - 1);
    }

    #[test]
    fn selection_range_covers_the_visible_rows_between() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.focused_mut().set_cursor_visible(0);
        let last = pane.focused().visible.len() - 1;
        let last_index = pane.focused().visible[last];
        pane.focused_mut().extend_to(last_index);
        assert_eq!(pane.focused().selected.len(), last + 1);
    }

    #[test]
    fn a_filter_carries_into_the_new_column() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.set_filter("in".into());
        pane.locate(&dir.path().join("alpha"));
        assert_eq!(pane.filter, "in");
        assert_eq!(pane.focused().filter, "in");
        let visible: Vec<&str> = pane
            .focused()
            .visible
            .iter()
            .filter_map(|index| pane.focused().entries.get(*index))
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(visible, vec!["inner"]);
    }

    #[test]
    fn keyboard_moves_ask_the_view_to_scroll_to_the_cursor() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.focused_mut().scroll_to_cursor = false;
        pane.focused_mut().move_cursor(1);
        assert!(pane.focused().scroll_to_cursor);
        pane.focused_mut().scroll_to_cursor = false;
        pane.focused_mut().set_cursor_visible(0);
        assert!(pane.focused().scroll_to_cursor);
        let alpha = pane
            .focused()
            .entries
            .iter()
            .position(|e| e.name == "alpha")
            .expect("alpha");
        pane.focused_mut().select_only(alpha);
        pane.enter();
        assert!(
            pane.focused().scroll_to_cursor,
            "new column scrolls to its row"
        );
        pane.back();
        assert!(
            pane.focused().scroll_to_cursor,
            "parent column keeps its row in view"
        );
    }

    #[test]
    fn pending_columns_load_without_blocking_and_keep_parent_selection() {
        let dir = fixture();
        let mut pane = Pane::new_pending(dir.path().to_path_buf());
        assert!(pane.focused().loading);
        assert!(pane.focused().entries.is_empty());
        let listing = list_dir(&pane.focused().path);
        pane.apply_listing_at(0, dir.path(), listing);
        assert!(!pane.focused().loading);
        assert!(pane.focused().selected.contains(&0));
        let alpha = pane
            .focused()
            .entries
            .iter()
            .position(|e| e.name == "alpha")
            .expect("alpha");
        pane.focused_mut().select_only(alpha);
        assert_eq!(pane.enter_pending(), Intent::Changed);
        assert!(pane.focused().loading);
        assert_eq!(pane.columns.len(), 2);
        let child_path = pane.focused().path.clone();
        let child_listing = list_dir(&child_path);
        pane.apply_listing_at(1, &child_path, child_listing);
        assert_eq!(
            pane.columns[0].cursor_entry().map(|e| e.name.as_str()),
            Some("alpha")
        );
        pane.back();
        assert_eq!(pane.columns.len(), 1);
    }

    #[test]
    fn locating_a_file_selects_it_after_its_folder_loads() {
        let dir = fixture();
        let file = dir.path().join("two.txt");
        let mut pane = Pane::new_pending(dir.path().to_path_buf());
        pane.locate_pending(&file);
        assert!(pane.focused().loading);
        let paths: Vec<PathBuf> = pane.columns.iter().map(|c| c.path.clone()).collect();
        for (index, path) in paths.iter().enumerate() {
            let listing = list_dir(path);
            assert!(pane.apply_listing_at(index, path, listing));
        }
        assert_eq!(
            pane.focused().cursor_entry().map(|e| e.name.as_str()),
            Some("two.txt")
        );
    }

    #[test]
    fn moving_the_cursor_clamps_at_the_ends() {
        let dir = fixture();
        let mut pane = Pane::new(dir.path().to_path_buf());
        pane.focused_mut().move_cursor(-5);
        assert_eq!(
            pane.focused().cursor,
            pane.focused().visible.first().copied()
        );
        pane.focused_mut().move_cursor(99);
        assert_eq!(
            pane.focused().cursor,
            pane.focused().visible.last().copied()
        );
    }
}
