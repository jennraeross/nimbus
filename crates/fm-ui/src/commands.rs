//! Commands, shortcut sets (default, vim, strata) and key dispatch.

use std::collections::BTreeMap;

use craft_keymap::{Chord, Platform};

/// One thing the app can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    /// Move the cursor up.
    Up,
    /// Move the cursor down.
    Down,
    /// Move the cursor up a page.
    PageUp,
    /// Move the cursor down a page.
    PageDown,
    /// Open the row (folder: enter, file: OS handler).
    Enter,
    /// Go to the parent folder.
    Back,
    /// Go to the home folder.
    Home,
    /// History back.
    HistoryBack,
    /// History forward.
    HistoryForward,
    /// First row.
    Top,
    /// Last row.
    Bottom,
    /// Show or hide dotfiles.
    ToggleHidden,
    /// Open or close the Quick Look overlay for the cursor row.
    QuickLook,
    /// Show or hide the side preview pane.
    TogglePreview,
    /// Switch the three views.
    ViewMiller,
    /// Icon grid.
    ViewGrid,
    /// Sortable list.
    ViewList,
    /// Cycle the sort key.
    SortCycle,
    /// New tab.
    NewTab,
    /// Close tab.
    CloseTab,
    /// Next tab.
    NextTab,
    /// Previous tab.
    PrevTab,
    /// Copy the selection.
    Copy,
    /// Cut the selection.
    Cut,
    /// Paste.
    Paste,
    /// Rename the cursor row.
    Rename,
    /// New folder.
    NewFolder,
    /// New empty file.
    NewFile,
    /// Delete to Trash.
    Delete,
    /// Delete permanently, with no Trash copy.
    DeletePermanent,
    /// Undo the last file operation.
    Undo,
    /// Re-read the folder.
    Refresh,
    /// Fuzzy find.
    Search,
    /// Edit the path.
    Location,
    /// Command palette.
    Palette,
    /// Shortcuts dialog.
    Shortcuts,
    /// Settings dialog.
    Settings,
    /// Next theme.
    ThemeNext,
    /// Flip light and dark.
    ThemeFlip,
    /// Second pane.
    SplitPane,
    /// Show or hide the sidebar.
    ToggleSidebar,
    /// Filter the current pane by name.
    Filter,
    /// Pin the folder.
    Pin,
    /// Select every row.
    SelectAll,
    /// Only the cursor row.
    SelectOne,
    /// Open with the OS handler.
    OpenDefault,
    /// Show the row selected in the system file manager.
    Reveal,
    /// Open with the system's application chooser.
    OpenWith,
    /// Copy the path as text.
    CopyPath,
    /// Open in an external editor ($VISUAL or $EDITOR).
    EditExternal,
    /// Print the file.
    Print,
    /// List and extract a zip archive.
    ExtractArchive,
    /// Compress selected items into a zip archive.
    Compress,
    /// Connect to a network share (SMB, SFTP, WebDAV).
    ConnectNetwork,
    /// Rename several rows from one dialog.
    BatchRename,
    /// Show file properties and permissions.
    Properties,
    /// Open another app window.
    NewWindow,
}

/// One command, its label, its action and its default chord.
pub struct Command {
    /// Stable id, stored in shortcut sets.
    pub id: &'static str,
    /// Label shown in menus and the shortcuts dialog.
    pub label: &'static str,
    /// What it does.
    pub action: Action,
    /// Its chord in the default set.
    pub default: &'static str,
}

/// Every command, in menu order.
pub const COMMANDS: &[Command] = &[
    Command {
        id: "nav.up",
        label: "Up",
        action: Action::Up,
        default: "Up",
    },
    Command {
        id: "nav.down",
        label: "Down",
        action: Action::Down,
        default: "Down",
    },
    Command {
        id: "nav.page_up",
        label: "Page Up",
        action: Action::PageUp,
        default: "PageUp",
    },
    Command {
        id: "nav.page_down",
        label: "Page Down",
        action: Action::PageDown,
        default: "PageDown",
    },
    Command {
        id: "nav.enter",
        label: "Open / Enter",
        action: Action::Enter,
        default: "Enter",
    },
    Command {
        id: "nav.back",
        label: "Go Up",
        action: Action::Back,
        default: "Backspace",
    },
    Command {
        id: "go.home",
        label: "Home Folder",
        action: Action::Home,
        default: "Ctrl+Shift+H",
    },
    Command {
        id: "nav.history_back",
        label: "Back",
        action: Action::HistoryBack,
        default: "Alt+Left",
    },
    Command {
        id: "nav.history_forward",
        label: "Forward",
        action: Action::HistoryForward,
        default: "Alt+Right",
    },
    Command {
        id: "nav.top",
        label: "First Row",
        action: Action::Top,
        default: "Home",
    },
    Command {
        id: "nav.bottom",
        label: "Last Row",
        action: Action::Bottom,
        default: "End",
    },
    Command {
        id: "view.hidden",
        label: "Show Hidden Files",
        action: Action::ToggleHidden,
        default: "Ctrl+H",
    },
    Command {
        id: "view.quick_look",
        label: "Quick Look",
        action: Action::QuickLook,
        default: "Space",
    },
    Command {
        id: "view.preview",
        label: "Preview Pane",
        action: Action::TogglePreview,
        default: "Ctrl+Shift+E",
    },
    Command {
        id: "view.miller",
        label: "Miller Columns",
        action: Action::ViewMiller,
        default: "Ctrl+1",
    },
    Command {
        id: "view.grid",
        label: "Icons",
        action: Action::ViewGrid,
        default: "Ctrl+2",
    },
    Command {
        id: "view.list",
        label: "List",
        action: Action::ViewList,
        default: "Ctrl+3",
    },
    Command {
        id: "view.sort",
        label: "Cycle Sort",
        action: Action::SortCycle,
        default: "Ctrl+S",
    },
    Command {
        id: "tab.new",
        label: "New Tab",
        action: Action::NewTab,
        default: "Ctrl+T",
    },
    Command {
        id: "tab.close",
        label: "Close Tab",
        action: Action::CloseTab,
        default: "Ctrl+W",
    },
    Command {
        id: "tab.next",
        label: "Next Tab",
        action: Action::NextTab,
        default: "Ctrl+Tab",
    },
    Command {
        id: "tab.prev",
        label: "Previous Tab",
        action: Action::PrevTab,
        default: "Ctrl+Shift+Tab",
    },
    Command {
        id: "edit.copy",
        label: "Copy",
        action: Action::Copy,
        default: "Ctrl+C",
    },
    Command {
        id: "edit.cut",
        label: "Cut",
        action: Action::Cut,
        default: "Ctrl+X",
    },
    Command {
        id: "edit.paste",
        label: "Paste",
        action: Action::Paste,
        default: "Ctrl+V",
    },
    Command {
        id: "edit.rename",
        label: "Rename",
        action: Action::Rename,
        default: "F2",
    },
    Command {
        id: "edit.delete",
        label: "Move to Trash",
        action: Action::Delete,
        default: "Delete",
    },
    Command {
        id: "edit.delete_permanent",
        label: "Delete Permanently",
        action: Action::DeletePermanent,
        default: "Shift+Delete",
    },
    Command {
        id: "edit.undo",
        label: "Undo",
        action: Action::Undo,
        default: "Ctrl+Z",
    },
    Command {
        id: "file.new_folder",
        label: "New Folder",
        action: Action::NewFolder,
        default: "Ctrl+Shift+N",
    },
    Command {
        id: "file.new_file",
        label: "New File",
        action: Action::NewFile,
        default: "Ctrl+N",
    },
    Command {
        id: "file.open_default",
        label: "Open with Default App",
        action: Action::OpenDefault,
        default: "Alt+Enter",
    },
    Command {
        id: "file.reveal",
        label: "Reveal in File Manager",
        action: Action::Reveal,
        default: "Ctrl+Enter",
    },
    Command {
        id: "file.open_with",
        label: "Open With…",
        action: Action::OpenWith,
        default: "",
    },
    Command {
        id: "file.copy_path",
        label: "Copy Path",
        action: Action::CopyPath,
        default: "",
    },
    Command {
        id: "file.edit_external",
        label: "Edit in External Editor",
        action: Action::EditExternal,
        default: "",
    },
    Command {
        id: "file.print",
        label: "Print",
        action: Action::Print,
        default: "",
    },
    Command {
        id: "file.extract_archive",
        label: "Extract Archive…",
        action: Action::ExtractArchive,
        default: "",
    },
    Command {
        id: "file.compress",
        label: "Compress Selected…",
        action: Action::Compress,
        default: "",
    },
    Command {
        id: "file.properties",
        label: "Properties",
        action: Action::Properties,
        default: "Ctrl+I",
    },
    Command {
        id: "edit.batch_rename",
        label: "Batch Rename…",
        action: Action::BatchRename,
        default: "Ctrl+Shift+R",
    },
    Command {
        id: "go.search",
        label: "Find Files",
        action: Action::Search,
        default: "Ctrl+K",
    },
    Command {
        id: "go.location",
        label: "Go to Path",
        action: Action::Location,
        default: "Ctrl+L",
    },
    Command {
        id: "go.palette",
        label: "Command Palette",
        action: Action::Palette,
        default: "Ctrl+Shift+P",
    },
    Command {
        id: "go.connect_network",
        label: "Connect to Server…",
        action: Action::ConnectNetwork,
        default: "",
    },
    Command {
        id: "window.new",
        label: "New Window",
        action: Action::NewWindow,
        default: "Ctrl+Alt+N",
    },
    Command {
        id: "go.pin",
        label: "Pin Folder",
        action: Action::Pin,
        default: "Ctrl+D",
    },
    Command {
        id: "select.all",
        label: "Select All",
        action: Action::SelectAll,
        default: "Ctrl+A",
    },
    Command {
        id: "select.one",
        label: "Select Only This",
        action: Action::SelectOne,
        default: "Escape",
    },
    Command {
        id: "app.refresh",
        label: "Refresh",
        action: Action::Refresh,
        default: "Ctrl+R",
    },
    Command {
        id: "app.theme_next",
        label: "Next Theme",
        action: Action::ThemeNext,
        default: "F6",
    },
    Command {
        id: "app.theme_flip",
        label: "Light / Dark",
        action: Action::ThemeFlip,
        default: "Ctrl+Shift+L",
    },
    Command {
        id: "app.split",
        label: "Second Pane",
        action: Action::SplitPane,
        default: "F3",
    },
    Command {
        id: "view.filter",
        label: "Filter This Folder",
        action: Action::Filter,
        default: "Ctrl+F",
    },
    Command {
        id: "view.sidebar",
        label: "Sidebar",
        action: Action::ToggleSidebar,
        default: "Ctrl+B",
    },
    Command {
        id: "app.shortcuts",
        label: "Keyboard Shortcuts",
        action: Action::Shortcuts,
        default: "F1",
    },
    Command {
        id: "app.settings",
        label: "Settings",
        action: Action::Settings,
        default: "Ctrl+,",
    },
];

/// The vim set: the same commands, bound the way a vim user expects.
///
/// Letters keep their case: `g` starts a sequence, `G` is its own key.
pub const VIM: &[(&str, &str)] = &[
    ("nav.up", "k"),
    ("nav.down", "j"),
    ("nav.enter", "l"),
    ("nav.back", "h"),
    ("nav.top", "gg"),
    ("nav.bottom", "G"),
    ("nav.page_up", "Ctrl+U"),
    ("nav.page_down", "Ctrl+D"),
    ("view.quick_look", "Space"),
    ("view.hidden", "Ctrl+H"),
    ("view.miller", "Ctrl+1"),
    ("view.grid", "Ctrl+2"),
    ("view.list", "Ctrl+3"),
    ("view.sort", "s"),
    ("edit.copy", "yy"),
    ("edit.cut", "dd"),
    ("edit.paste", "p"),
    ("edit.rename", "r"),
    ("edit.delete", "D"),
    ("edit.undo", "u"),
    ("file.new_folder", "n"),
    ("file.new_file", "N"),
    ("go.search", "/"),
    ("go.location", "Ctrl+L"),
    ("go.palette", ":"),
    ("go.pin", "Ctrl+Shift+D"),
    ("tab.new", "t"),
    ("tab.close", "q"),
    ("tab.next", "gt"),
    ("tab.prev", "gT"),
    ("nav.history_back", "Ctrl+O"),
    ("nav.history_forward", "Ctrl+I"),
    ("select.all", "V"),
    ("app.refresh", "Ctrl+R"),
];

/// The Strata set: arrow keys and the site's documented bindings.
pub const STRATA: &[(&str, &str)] = &[
    ("nav.up", "Up"),
    ("nav.down", "Down"),
    ("nav.enter", "Right"),
    ("nav.back", "Left"),
    ("view.quick_look", "Space"),
    ("go.search", "Ctrl+K"),
    ("go.location", "Ctrl+L"),
    ("edit.rename", "F2"),
    ("edit.delete", "Delete"),
    ("edit.copy", "Ctrl+C"),
    ("edit.cut", "Ctrl+X"),
    ("edit.paste", "Ctrl+V"),
    ("edit.undo", "Ctrl+Z"),
    ("file.new_folder", "Ctrl+Shift+N"),
    ("view.hidden", "Ctrl+H"),
    ("app.shortcuts", "F1"),
];

/// A named set of chords, one chord per command id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutSet {
    /// The set's name.
    pub name: String,
    /// Command id to chord text.
    pub chords: BTreeMap<String, String>,
}

impl ShortcutSet {
    /// The built-in sets, default first.
    pub fn builtins() -> Vec<ShortcutSet> {
        let base: BTreeMap<String, String> = COMMANDS
            .iter()
            .map(|c| (c.id.to_string(), c.default.to_string()))
            .collect();
        let apply = |name: &str, patch: &[(&str, &str)]| {
            let mut chords = base.clone();
            for (id, chord) in patch {
                chords.insert((*id).to_string(), (*chord).to_string());
            }
            ShortcutSet {
                name: name.to_string(),
                chords,
            }
        };
        let default = ShortcutSet {
            name: "Default".into(),
            chords: base.clone(),
        };
        vec![default, apply("Vim", VIM), apply("Strata", STRATA)]
    }

    /// Finds the set called `name`, or the default set.
    pub fn by_name(name: &str) -> ShortcutSet {
        let sets = Self::builtins();
        sets.into_iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| ShortcutSet::builtins().remove(0))
    }

    /// The set with user changes applied.
    pub fn with_overrides(&self, overrides: &BTreeMap<String, String>) -> ShortcutSet {
        let mut set = self.clone();
        for (id, chord) in overrides {
            set.chords.insert(id.clone(), chord.clone());
        }
        set
    }

    /// The chord for `action`, as text, if the set binds it.
    pub fn chord_text(&self, action: Action) -> Option<String> {
        let id = COMMANDS.iter().find(|c| c.action == action)?.id;
        self.chords.get(id).cloned()
    }

    /// Every action bound in this set, with its display chord.
    pub fn effective(&self) -> Vec<(Action, String)> {
        let mut out = Vec::new();
        for command in COMMANDS {
            let Some(text) = self.chords.get(command.id) else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            out.push((command.action, readable(text)));
        }
        out
    }
}

/// The text a chord should show on this platform, in plain ASCII so every font has it.
pub fn readable(text: &str) -> String {
    let Some(_) = parse_chord(text) else {
        return text.to_string();
    };
    let normalized = normalize_chord(text);
    if Platform::current().is_mac() {
        normalized
    } else {
        normalized.replacen("Cmd+", "Ctrl+", 1)
    }
}

fn parse_chord(text: &str) -> Option<Chord> {
    Chord::parse(text).ok()
}

/// Matches a key press to an action.
pub struct Dispatcher {
    bindings: Vec<(Action, String)>,
    /// The same, by text, for the shortcuts dialog.
    pub active_set: ShortcutSet,
}

impl Dispatcher {
    /// Builds the lookup for one set.
    pub fn new(set: ShortcutSet) -> Self {
        let mut bindings = Vec::new();
        for command in COMMANDS {
            let Some(text) = set.chords.get(command.id) else {
                continue;
            };
            if is_sequence(text) {
                // A vim sequence, handled by `Pending`.
                continue;
            }
            let normalized = normalize_chord(text);
            if !normalized.is_empty() {
                bindings.push((command.action, normalized));
            }
        }
        Dispatcher {
            bindings,
            active_set: set,
        }
    }

    /// The action bound to a press such as `Cmd+K` or `J`. Single presses only; vim
    /// sequences are handled by [`Pending`].
    pub fn lookup(&self, pressed: &str) -> Option<Action> {
        let pressed = normalize_chord(pressed);
        self.bindings
            .iter()
            .find(|(_, bound)| *bound == pressed)
            .map(|(action, _)| *action)
    }

    /// The chord text that runs `action`.
    pub fn hint(&self, action: Action) -> String {
        self.active_set
            .chord_text(action)
            .map(|t| readable(&t))
            .unwrap_or_default()
    }
}

/// Whether a chord text is a vim sequence such as `gg` or `gT`, not a single key.
fn is_sequence(text: &str) -> bool {
    matches!(text, "gg" | "gh" | "gt" | "gT" | "dd" | "yy") || text.contains(' ')
}

/// Canonical chord text, so `Ctrl+K` and `Cmd+K` and `CMD+k` all match: modifiers in the
/// order Cmd, Ctrl, Alt, Shift, then the key. A plain letter keeps its case.
pub fn normalize_chord(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.contains(' ') {
        return String::new();
    }
    let mut parts: Vec<String> = text
        .split('+')
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    let key = parts.pop().unwrap_or_default();
    let (mut cmd, mut ctrl, mut alt, mut shift) = (false, false, false, false);
    for modifier in parts {
        match modifier.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" | "ctrl" | "control" => {
                // The primary modifier: ⌘ on macOS, Ctrl elsewhere.
                cmd = true;
            }
            "alt" | "option" | "opt" => alt = true,
            "shift" => shift = true,
            _ => ctrl = true,
        }
    }
    let mut out = String::new();
    if cmd {
        out.push_str("Cmd+");
    }
    if ctrl {
        out.push_str("Ctrl+");
    }
    if alt {
        out.push_str("Alt+");
    }
    let letter = key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic());
    // Shift on a plain letter is the letter's case: `Shift+G` is `G`, not `Shift+g`.
    let shifted_letter = letter && shift && !cmd && !ctrl && !alt;
    if shift && !shifted_letter {
        out.push_str("Shift+");
    }
    let typed = key.clone();
    let lowercase_letter = letter && (cmd || ctrl || alt || shift);
    let key = match key.to_ascii_lowercase().as_str() {
        "space" | " " => "Space".to_string(),
        "enter" | "return" => "Enter".to_string(),
        "esc" | "escape" => "Escape".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" | "del" => "Delete".to_string(),
        "up" | "arrowup" => "Up".to_string(),
        "down" | "arrowdown" => "Down".to_string(),
        "left" | "arrowleft" => "Left".to_string(),
        "right" | "arrowright" => "Right".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" | "page_up" => "PageUp".to_string(),
        "pagedown" | "page_down" => "PageDown".to_string(),
        "+" => "Plus".to_string(),
        "-" => "Minus".to_string(),
        other if other.len() == 1 => {
            if other.chars().all(|c| c.is_ascii_alphabetic()) {
                if shifted_letter {
                    other.to_ascii_uppercase()
                } else if lowercase_letter {
                    other.to_ascii_lowercase()
                } else {
                    typed.to_string()
                }
            } else {
                other.to_string()
            }
        }
        other => other.to_string(),
    };
    out.push_str(&key);
    out
}

/// A vim-style pending key buffer: `gg`, `dd`, and a count such as `3j`.
#[derive(Clone, Debug, Default)]
pub struct Pending {
    /// Keys typed since the last complete command.
    pub buffer: String,
    /// A count typed before the key.
    pub count: u32,
}

impl Pending {
    /// Whether anything is waiting.
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty() && self.count == 0
    }

    /// Clears the buffer.
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.count = 0;
    }

    /// Feeds one key. `None` means the key is incomplete and must wait.
    pub fn feed(&mut self, key: &str) -> Option<PendingResult> {
        if key.chars().all(|c| c.is_ascii_digit()) && key.len() == 1 {
            let digit = key.chars().next()?.to_digit(10)?;
            self.count = self.count.saturating_mul(10).saturating_add(digit);
            return None;
        }
        if self.count > 0 && numeric_action(key).is_some() {
            let count = self.count;
            self.clear();
            return numeric_action(key).map(|action| PendingResult {
                action,
                count,
                direct: false,
            });
        }
        let buffer = format!("{}{}", self.buffer, key);
        let complete = match buffer.as_str() {
            "gg" => Some(Action::Top),
            "dd" => Some(Action::Cut),
            "yy" => Some(Action::Copy),
            "gh" => Some(Action::ToggleHidden),
            "gt" => Some(Action::NextTab),
            "gT" => Some(Action::PrevTab),
            _ => None,
        };
        if let Some(action) = complete {
            self.clear();
            return Some(PendingResult {
                action,
                count: 1,
                direct: true,
            });
        }
        let is_prefix = ["gg", "gh", "gt", "gT", "dd", "yy"]
            .iter()
            .any(|seq| seq.starts_with(&buffer));
        if is_prefix && key.chars().count() == 1 {
            self.buffer = buffer;
            return None;
        }
        self.clear();
        match key {
            "G" => Some(PendingResult {
                action: Action::Bottom,
                count: 1,
                direct: true,
            }),
            _ => None,
        }
    }
}

fn numeric_action(key: &str) -> Option<Action> {
    match key {
        "j" | "Down" => Some(Action::Down),
        "k" | "Up" => Some(Action::Up),
        _ => None,
    }
}

/// One complete key, and how many rows it covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingResult {
    /// What it runs.
    pub action: Action,
    /// A count typed before it.
    pub count: u32,
    /// True for `dd`/`gg`/`yy`, which ignore the count selector.
    pub direct: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_set_binds_open_and_delete() {
        let set = ShortcutSet::by_name("Default");
        let dispatcher = Dispatcher::new(set);
        assert_eq!(dispatcher.lookup("Enter"), Some(Action::Enter));
        assert_eq!(dispatcher.lookup("F2"), Some(Action::Rename));
        assert_eq!(dispatcher.lookup("Ctrl+K"), Some(Action::Search));
        assert_eq!(dispatcher.lookup("Space"), Some(Action::QuickLook));
        assert_eq!(
            dispatcher.lookup("Ctrl+Shift+E"),
            Some(Action::TogglePreview)
        );
    }

    #[test]
    fn shortcut_labels_use_plain_ascii() {
        for chord in ["Ctrl+K", "Ctrl+Shift+N", "Up", "Alt+Left", "Escape"] {
            let text = readable(chord);
            assert!(
                text.is_ascii(),
                "{chord} shows non-ASCII shortcut text {text:?}"
            );
        }
    }

    #[test]
    fn home_has_a_shortcut() {
        let set = ShortcutSet::by_name("Default");
        assert!(set.chord_text(Action::Home).is_some());
    }

    #[test]
    fn vim_set_moves_with_hjkl() {
        let dispatcher = Dispatcher::new(ShortcutSet::by_name("Vim"));
        assert_eq!(dispatcher.lookup("j"), Some(Action::Down));
        assert_eq!(dispatcher.lookup("h"), Some(Action::Back));
        assert_eq!(dispatcher.lookup("l"), Some(Action::Enter));
    }

    #[test]
    fn vim_letters_keep_their_case() {
        let dispatcher = Dispatcher::new(ShortcutSet::by_name("Vim"));
        assert_eq!(dispatcher.lookup("G"), Some(Action::Bottom));
        assert_eq!(dispatcher.lookup("g"), None);
        assert_eq!(dispatcher.lookup("Shift+G"), Some(Action::Bottom));
        assert_eq!(dispatcher.lookup("D"), Some(Action::Delete));
        assert_eq!(dispatcher.lookup("V"), Some(Action::SelectAll));
        assert_eq!(normalize_chord("g"), "g");
        assert_eq!(normalize_chord("G"), "G");
        assert_eq!(normalize_chord("Ctrl+Shift+L"), "Cmd+Shift+l");
    }

    #[test]
    fn user_overrides_win() {
        let set = ShortcutSet::by_name("Vim");
        let mut overrides = BTreeMap::new();
        overrides.insert("nav.down".to_string(), "n".to_string());
        let dispatcher = Dispatcher::new(set.with_overrides(&overrides));
        assert_eq!(dispatcher.lookup("n"), Some(Action::Down));
        assert_eq!(dispatcher.lookup("j"), None);
    }

    #[test]
    fn pending_reads_vim_sequences_and_counts() {
        let mut pending = Pending::default();
        assert_eq!(pending.feed("g"), None);
        assert_eq!(pending.feed("g").expect("gg").action, Action::Top);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("d"), None);
        assert_eq!(pending.feed("d").expect("dd").action, Action::Cut);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("y"), None);
        assert_eq!(pending.feed("y").expect("yy").action, Action::Copy);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("g"), None);
        assert_eq!(pending.feed("h").expect("gh").action, Action::ToggleHidden);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("g"), None);
        assert_eq!(pending.feed("t").expect("gt").action, Action::NextTab);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("g"), None);
        assert_eq!(pending.feed("T").expect("gT").action, Action::PrevTab);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("G").expect("G").action, Action::Bottom);
        let mut pending = Pending::default();
        assert_eq!(pending.feed("3"), None);
        let done = pending.feed("j").expect("3j");
        assert_eq!((done.action, done.count), (Action::Down, 3));
        let mut pending = Pending::default();
        assert_eq!(pending.feed("d"), None);
        assert_eq!(pending.feed("j"), None);
        assert!(pending.is_empty());
    }

    #[test]
    fn every_command_has_a_readable_default_and_unique_id() {
        let mut ids = std::collections::BTreeSet::new();
        for command in COMMANDS {
            assert!(ids.insert(command.id), "duplicate id {}", command.id);
            assert!(!command.label.is_empty());
            if !command.default.is_empty() {
                assert!(
                    parse_chord(command.default).is_some(),
                    "{} has unparsable chord {}",
                    command.id,
                    command.default
                );
                assert!(!normalize_chord(command.default).is_empty());
            }
        }
    }
}
