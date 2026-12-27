use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::cli::{Args, SortField};
use crate::config::{load_named_theme, load_user_config, ExitBehavior, LoadedConfig, ThemeLoadOutcome};
use crate::fs_entry::{current_uid, read_directory_with_cache, FileEntry, IdentityCache};
use crate::fs_ops;
use crate::keybinds::{Keybinds, NormalAction};
use crate::metadata::{
    collect_tier1_metadata, needs_async_collection, MetadataData, MetadataRequest,
    MetadataRuntimeConfig, MetadataWorker,
};
use crate::openers::{
    collect_valid_targets, is_likely_text_file, spawn_background_command, Openers, ResolvedOpener,
};
#[cfg(feature = "image-preview")]
use crate::preview::is_image_extension;
use crate::preview::{
    create_image_picker, picker_uses_kitty, ImagePickerHandle, ImageProtocol, PreviewConfig,
    PreviewData, PreviewRequest, PreviewWorker,
};
use crate::search::{score_match, SearchEntry, SearchEvent, SearchRequest, SearchWorker};
use crate::theme::{Theme, ThemeName};

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

/// Current input mode for the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Search,
    Find,
    Help,
    OpenWith,
    ConfirmDelete,
    CreateItem,
    RenameItem,
}

/// Operation mode for yanked/cut clipboard items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardMode {
    Copy,
    Cut,
}

/// Active right-hand side pane in the interactive TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidePane {
    #[default]
    None,
    Preview,
    Metadata,
}

/// Clipboard storing paths marked for copy (`y`) or cut (`x`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clipboard {
    pub mode: ClipboardMode,
    pub paths: Vec<PathBuf>,
}

/// Default display lifetime for transient per-entry inline row notifications.
pub const ENTRY_MESSAGE_TTL: Duration = Duration::from_secs(2);

/// Default lifetime of transient footer status notifications before auto-clearing.
pub const STATUS_MESSAGE_TTL: Duration = Duration::from_secs(3);

/// Semantic kind determining color styling for an inline entry notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Success,
    Alert,
}

/// Per-entry inline notification rendered after the item name in the file table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMessage {
    pub kind: MessageKind,
    pub text: String,
    pub expires_at: Option<Instant>,
}

impl EntryMessage {
    /// Creates a new inline notification with an optional time-to-live.
    pub fn new(kind: MessageKind, text: impl Into<String>, ttl: Option<Duration>) -> Self {
        Self {
            kind,
            text: text.into(),
            expires_at: ttl.map(|d| Instant::now() + d),
        }
    }

    /// Returns `true` when this message has passed its expiration timestamp.
    pub fn is_expired_at(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|exp| now >= exp)
    }
}

/// Action requested by `App` that the outer terminal loop should execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppAction {
    None,
    Quit {
        change_dir: bool,
        exit_behavior: ExitBehavior,
    },
    RunOpener {
        opener: ResolvedOpener,
        paths: Vec<PathBuf>,
    },
}

/// Entry in the back/forward directory navigation stacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    pub dir: PathBuf,
    pub selected_name: Option<String>,
}

/// Application state for the interactive `lsi` explorer.
pub struct App {
    pub current_dir: PathBuf,
    pub all_entries: Vec<FileEntry>,
    pub visible_entries: Vec<FileEntry>,
    pub table_state: TableState,

    pub back_stack: Vec<HistoryItem>,
    pub forward_stack: Vec<HistoryItem>,
    pub dir_selection_memory: HashMap<PathBuf, String>,

    pub show_hidden: bool,
    pub show_permissions: bool,
    pub show_ownership: bool,
    pub show_time: bool,
    pub show_size: bool,
    pub show_icons: bool,
    pub side_pane: SidePane,
    pub show_borders: bool,
    pub show_footer: bool,
    pub on_exit: ExitBehavior,
    pub max_rows: u16,

    pub theme_name: ThemeName,
    pub custom_theme: Option<Theme>,
    pub custom_theme_name: Option<String>,
    pub keybinds: Keybinds,
    pub openers: Openers,
    pub sort_field: SortField,
    pub sort_reverse: bool,
    pub dirs_first: bool,

    pub input_mode: InputMode,
    pub help_scroll: u16,
    help_content_lines: u16,
    help_viewport_height: u16,
    pub search_query: String,
    pub create_input: String,
    pub rename_input: String,
    pub rename_cursor: usize,
    pub rename_target: Option<PathBuf>,
    pub status_message: Option<String>,
    pub(crate) status_message_expires_at: Option<Instant>,

    pub selected_paths: HashSet<PathBuf>,
    pub clipboard: Option<Clipboard>,
    pub entry_messages: HashMap<PathBuf, EntryMessage>,
    pub pending_delete: Vec<PathBuf>,
    pub open_with_targets: Vec<PathBuf>,
    pub open_with_choices: Vec<ResolvedOpener>,
    pub open_with_selected: usize,
    trash_dir_override: Option<PathBuf>,

    pub current_uid: u32,
    pub identity_cache: IdentityCache,

    preview_path: Option<PathBuf>,
    pub preview_data: PreviewData,
    pub preview_config: PreviewConfig,
    pub preview_scroll: u16,
    preview_area: (u16, u16),
    preview_req_id: u64,
    pub preview_in_flight: bool,
    preview_started_at: Option<Instant>,
    preview_worker: Option<PreviewWorker>,
    metadata_config: MetadataRuntimeConfig,
    metadata_path: Option<PathBuf>,
    pub metadata_data: MetadataData,
    metadata_req_id: u64,
    pub metadata_in_flight: bool,
    metadata_worker: Option<MetadataWorker>,
    pub find_active: bool,
    pub find_query: String,
    pub find_respect_gitignore: bool,
    pub find_in_flight: bool,
    pub find_truncated: bool,
    find_index: Vec<SearchEntry>,
    find_rel_dirs: HashMap<PathBuf, String>,
    find_worker: Option<SearchWorker>,
    find_generation: u64,
    find_cancel: Option<Arc<AtomicBool>>,
    image_picker: Option<Arc<ImagePickerHandle>>,
    image_picker_probed: bool,
    uses_kitty_graphics: bool,
    pending_graphics_clear: bool,
}

impl App {
    /// Initializes `App` from parsed CLI arguments and user config under `$HOME/.config/lsi`.
    pub fn new(args: Args) -> Result<Self> {
        Self::new_with_config(args, load_user_config())
    }

    /// Initializes `App` by merging `args` over `loaded` config and hard-coded defaults.
    pub fn new_with_config(args: Args, loaded: LoadedConfig) -> Result<Self> {
        let (start_dir, initial_select) = resolve_initial_path(args.path.as_deref())?;
        let cfg = &loaded.config;

        let show_hidden = args.all || cfg.show_hidden.unwrap_or(false);
        let long = args.long || cfg.long.unwrap_or(false);
        let show_permissions = long || args.permissions || cfg.show_permissions.unwrap_or(false);
        let show_ownership = long || args.ownership || cfg.show_ownership.unwrap_or(false);
        let show_time = long || args.time || cfg.show_time.unwrap_or(false);
        let show_size = if args.no_size {
            false
        } else if args.size || long {
            true
        } else {
            cfg.show_size.unwrap_or(true)
        };
        let show_icons = args.show_icons_override().or(cfg.show_icons).unwrap_or(true);
        let side_pane = if args.metadata {
            SidePane::Metadata
        } else if args.preview {
            SidePane::Preview
        } else if cfg.show_metadata.unwrap_or(false) {
            SidePane::Metadata
        } else if cfg.show_preview.unwrap_or(false) {
            SidePane::Preview
        } else {
            SidePane::None
        };
        let show_borders = args
            .show_borders_override()
            .or(cfg.show_borders)
            .unwrap_or(true);
        let show_footer = args
            .show_footer_override()
            .or(cfg.show_footer)
            .unwrap_or(true);
        let on_exit = args
            .on_exit_override()
            .or(cfg.on_exit)
            .unwrap_or_default();
        let dirs_first = args.dirs_first_override().or(cfg.dirs_first).unwrap_or(true);
        let sort_reverse = args.reverse || cfg.reverse.unwrap_or(false);
        let sort_field = args.sort.or(cfg.sort).unwrap_or(SortField::Name);
        let max_rows = args.max_rows.or(cfg.max_rows).unwrap_or(20).max(3);

        let mut custom_theme = loaded.custom_theme;
        let mut custom_theme_name = loaded.custom_theme_name;
        let mut status_message = loaded.warning.map(|w| format!("Config warning: {w}"));

        let theme_name = if let Some(cli_theme) = args.theme.as_deref() {
            let trimmed = cli_theme.trim();
            if let Some(builtin) = ThemeName::parse_builtin(trimmed) {
                builtin
            } else if custom_theme.is_some() && custom_theme_name.as_deref() == Some(trimmed) {
                ThemeName::Custom
            } else if let Some(ref themes_dir) = loaded.themes_dir {
                match load_named_theme(themes_dir, trimmed) {
                    ThemeLoadOutcome::Builtin(b) => b,
                    ThemeLoadOutcome::Custom { name, theme } => {
                        custom_theme = Some(theme);
                        custom_theme_name = Some(name);
                        ThemeName::Custom
                    }
                    ThemeLoadOutcome::NotFound { name } => {
                        status_message =
                            Some(format!("Theme '{name}' not found; falling back to eza-dark"));
                        ThemeName::EzaDark
                    }
                    ThemeLoadOutcome::Invalid { error } => {
                        status_message = Some(format!("Config warning: {error}"));
                        ThemeName::EzaDark
                    }
                }
            } else {
                status_message = Some(format!(
                    "Theme '{trimmed}' not found; falling back to eza-dark"
                ));
                ThemeName::EzaDark
            }
        } else if let Some(cfg_theme) = cfg.theme.as_deref() {
            if let Some(builtin) = ThemeName::parse_builtin(cfg_theme) {
                builtin
            } else if custom_theme.is_some() {
                ThemeName::Custom
            } else {
                if status_message.is_none() {
                    status_message = Some(format!(
                        "Theme '{}' not found; falling back to eza-dark",
                        cfg_theme.trim()
                    ));
                }
                ThemeName::EzaDark
            }
        } else {
            ThemeName::EzaDark
        };

        let preview_config = PreviewConfig {
            syntax_highlight: cfg.syntax_highlight.unwrap_or(true),
            syntax_theme: loaded.syntax_theme,
            image_preview: cfg.image_preview.unwrap_or(true),
            video_preview: cfg.video_preview.unwrap_or(true),
            image_protocol: cfg.image_protocol.unwrap_or(ImageProtocol::Auto),
            max_file_bytes: cfg
                .preview_max_file_mb
                .unwrap_or(20)
                .max(1)
                .saturating_mul(1024 * 1024),
        };
        let metadata_max_mb = cfg
            .metadata_max_file_mb
            .or(cfg.preview_max_file_mb)
            .unwrap_or(20)
            .max(1);
        let metadata_config = MetadataRuntimeConfig {
            fields: cfg.metadata.clone(),
            max_file_bytes: metadata_max_mb.saturating_mul(1024 * 1024),
        };
        let initial_picker = if preview_config.image_preview
            && preview_config.image_protocol != ImageProtocol::Off
        {
            create_image_picker(ImageProtocol::Halfblocks, false).map(Arc::new)
        } else {
            None
        };

        let mut app = Self {
            current_dir: start_dir,
            all_entries: Vec::new(),
            visible_entries: Vec::new(),
            table_state: TableState::default(),
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            dir_selection_memory: HashMap::new(),
            show_hidden,
            show_permissions,
            show_ownership,
            show_time,
            show_size,
            show_icons,
            side_pane,
            show_borders,
            show_footer,
            on_exit,
            max_rows,
            theme_name,
            custom_theme,
            custom_theme_name,
            keybinds: loaded.keybinds,
            openers: loaded.openers,
            sort_field,
            sort_reverse,
            dirs_first,
            input_mode: InputMode::Normal,
            help_scroll: 0,
            help_content_lines: 0,
            help_viewport_height: 0,
            search_query: String::new(),
            create_input: String::new(),
            rename_input: String::new(),
            rename_cursor: 0,
            rename_target: None,
            status_message,
            status_message_expires_at: None,
            selected_paths: HashSet::new(),
            clipboard: None,
            entry_messages: HashMap::new(),
            pending_delete: Vec::new(),
            open_with_targets: Vec::new(),
            open_with_choices: Vec::new(),
            open_with_selected: 0,
            trash_dir_override: None,
            current_uid: current_uid(),
            identity_cache: IdentityCache::new(),
            preview_path: None,
            preview_data: PreviewData::Empty,
            preview_config,
            preview_scroll: 0,
            preview_area: (40, 18),
            preview_req_id: 0,
            preview_in_flight: false,
            preview_started_at: None,
            preview_worker: None,
            metadata_config,
            metadata_path: None,
            metadata_data: MetadataData::Empty,
            metadata_req_id: 0,
            metadata_in_flight: false,
            metadata_worker: None,
            find_active: false,
            find_query: String::new(),
            find_respect_gitignore: true,
            find_in_flight: false,
            find_truncated: false,
            find_index: Vec::new(),
            find_rel_dirs: HashMap::new(),
            find_worker: None,
            find_generation: 0,
            find_cancel: None,
            image_picker: initial_picker,
            image_picker_probed: false,
            uses_kitty_graphics: false,
            pending_graphics_clear: false,
        };

        app.load_directory(initial_select.as_deref())?;
        Ok(app)
    }

    /// Returns the active color palette.
    pub fn theme(&self) -> Theme {
        if self.theme_name == ThemeName::Custom {
            self.custom_theme
                .unwrap_or_else(|| ThemeName::EzaDark.palette())
        } else {
            self.theme_name.palette()
        }
    }

    /// Human-readable label for the active theme (using the custom filename stem when custom).
    pub fn active_theme_label(&self) -> &str {
        if self.theme_name == ThemeName::Custom {
            self.custom_theme_name.as_deref().unwrap_or("custom")
        } else {
            self.theme_name.as_str()
        }
    }

    /// Returns the currently highlighted `FileEntry`, if any.
    pub fn selected_entry(&self) -> Option<&FileEntry> {
        let idx = self.table_state.selected()?;
        self.visible_entries.get(idx)
    }

    /// Returns whether the preview pane is currently active.
    pub const fn show_preview(&self) -> bool {
        matches!(self.side_pane, SidePane::Preview)
    }

    /// Returns `true` when at least one metadata column (permissions, ownership, time, or size) is visible.
    pub const fn has_metadata_columns(&self) -> bool {
        self.show_permissions || self.show_ownership || self.show_time || self.show_size
    }

    /// Returns the root-relative parent directory prefix for `path` when recursive find is active.
    pub fn find_rel_dir(&self, path: &Path) -> Option<&str> {
        if self.find_active {
            self.find_rel_dirs.get(path).map(String::as_str)
        } else {
            None
        }
    }

    fn active_entries(&self) -> &[FileEntry] {
        if self.find_active {
            &self.visible_entries
        } else {
            &self.all_entries
        }
    }

    /// Computes the desired inline viewport height based on visible entries, capped at `max_rows`.
    pub fn desired_inline_height(&self) -> u16 {
        if self.input_mode == InputMode::Help
            || self.side_pane != SidePane::None
            || self.find_active
        {
            return self.max_rows;
        }
        let entry_rows = u16::try_from(self.visible_entries.len().max(1)).unwrap_or(u16::MAX);
        let compact = self.max_rows < 6;
        let border_rows: u16 = if self.show_borders && !compact { 2 } else { 0 };
        let footer_rows: u16 = if self.show_footer {
            if compact {
                1
            } else {
                2
            }
        } else if matches!(
            self.input_mode,
            InputMode::Search
                | InputMode::Find
                | InputMode::ConfirmDelete
                | InputMode::CreateItem
                | InputMode::RenameItem
        ) {
            1
        } else {
            0
        };
        let chrome_rows: u16 = 1_u16 + border_rows + footer_rows;
        let min_open_with_rows = if self.input_mode == InputMode::OpenWith {
            u16::try_from(self.open_with_choices.len().max(1).saturating_add(2))
                .unwrap_or(self.max_rows)
                .min(16)
                .min(self.max_rows)
        } else {
            0
        };
        chrome_rows
            .saturating_add(entry_rows)
            .min(self.max_rows)
            .max(chrome_rows.saturating_add(1).min(self.max_rows))
            .max(min_open_with_rows)
    }

    /// Reloads entries from `self.current_dir`, optionally selecting `preferred_name`.
    pub fn load_directory(&mut self, preferred_name: Option<&str>) -> Result<()> {
        let entries = read_directory_with_cache(&self.current_dir, &mut self.identity_cache)?;
        self.clear_entry_messages();
        if let Some(ref worker) = self.metadata_worker {
            worker.clear_cache();
        }
        self.all_entries = entries;
        if self.find_active {
            let present: HashSet<&Path> = self
                .all_entries
                .iter()
                .map(|e| e.path.as_path())
                .chain(self.find_index.iter().map(|se| se.entry.path.as_path()))
                .collect();
            self.selected_paths.retain(|p| present.contains(p.as_path()));
            self.start_find_walk();
        } else {
            let present: HashSet<&Path> = self.all_entries.iter().map(|e| e.path.as_path()).collect();
            self.selected_paths.retain(|p| present.contains(p.as_path()));
            self.refresh_visible_entries(preferred_name);
        }
        self.update_side_pane(true);
        Ok(())
    }

    /// Re-filters and re-sorts `visible_entries` from `all_entries`.
    pub fn refresh_visible_entries(&mut self, preferred_name: Option<&str>) {
        let current_selected = preferred_name
            .map(ToOwned::to_owned)
            .or_else(|| self.selected_entry().map(|e| e.name.clone()))
            .or_else(|| self.dir_selection_memory.get(&self.current_dir).cloned());

        let query = self.search_query.to_ascii_lowercase();
        let mut filtered: Vec<FileEntry> = self
            .all_entries
            .iter()
            .filter(|entry| self.show_hidden || !entry.is_hidden)
            .filter(|entry| query.is_empty() || entry.name.to_ascii_lowercase().contains(&query))
            .cloned()
            .collect();

        sort_entries(
            &mut filtered,
            self.sort_field,
            self.sort_reverse,
            self.dirs_first,
        );

        self.visible_entries = filtered;
        if self.visible_entries.is_empty() {
            self.table_state.select(None);
        } else if let Some(name) = current_selected {
            let idx = self
                .visible_entries
                .iter()
                .position(|e| e.name == name)
                .unwrap_or(0);
            self.table_state.select(Some(idx));
        } else {
            self.table_state.select(Some(0));
        }

        self.remember_current_selection();
        self.update_side_pane(false);
    }

    fn remember_current_selection(&mut self) {
        if let Some(name) = self.selected_entry().map(|e| e.name.clone()) {
            self.dir_selection_memory
                .insert(self.current_dir.clone(), name);
        }
    }

    fn current_history_item(&self) -> HistoryItem {
        HistoryItem {
            dir: self.current_dir.clone(),
            selected_name: self.selected_entry().map(|e| e.name.clone()),
        }
    }

    /// Navigates to `target_dir`, updating history stacks and restoring selection.
    /// Starts a fresh recursive search walk across `self.current_dir`.
    pub fn start_find_walk(&mut self) {
        if let Some(cancel) = self.find_cancel.take() {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
        self.find_index.clear();
        self.find_rel_dirs.clear();
        self.find_truncated = false;
        self.find_generation = self.find_generation.wrapping_add(1);

        let cancel = Arc::new(AtomicBool::new(false));
        let worker = self.find_worker.get_or_insert_with(SearchWorker::new);
        worker.request(SearchRequest {
            generation: self.find_generation,
            root: self.current_dir.clone(),
            show_hidden: self.show_hidden,
            respect_gitignore: self.find_respect_gitignore,
            cancel: Arc::clone(&cancel),
        });
        self.find_cancel = Some(cancel);
        self.find_in_flight = true;
        self.refresh_find_results(None);
    }

    /// Cancels any in-flight recursive search walk while preserving current results.
    pub fn cancel_find_walk(&mut self) {
        if let Some(cancel) = self.find_cancel.take() {
            cancel.store(true, AtomicOrdering::Relaxed);
        }
        self.find_in_flight = false;
    }

    /// Cancels any in-flight search walk and clears all recursive search state.
    pub fn clear_find(&mut self) {
        self.cancel_find_walk();
        self.find_active = false;
        self.find_query.clear();
        self.find_index.clear();
        self.find_rel_dirs.clear();
        self.find_truncated = false;
    }

    /// Drains streamed results from the background search worker.
    /// Returns `true` if any events for the active generation were applied.
    pub fn poll_find_results(&mut self) -> bool {
        let Some(ref worker) = self.find_worker else {
            return false;
        };
        let events = worker.drain_events();
        if events.is_empty() {
            return false;
        }

        let mut updated = false;
        for evt in events {
            match evt {
                SearchEvent::Batch {
                    generation,
                    entries,
                } if generation == self.find_generation => {
                    for se in entries {
                        self.find_rel_dirs
                            .insert(se.entry.path.clone(), se.rel_dir.clone());
                        self.find_index.push(se);
                    }
                    updated = true;
                }
                SearchEvent::Finished {
                    generation,
                    truncated,
                } if generation == self.find_generation => {
                    self.find_in_flight = false;
                    self.find_truncated = truncated;
                    updated = true;
                }
                _ => {}
            }
        }

        if updated && self.find_active {
            self.refresh_find_results(None);
        }
        updated
    }

    /// Re-filters and ranks `visible_entries` from `find_index` using `find_query`.
    pub fn refresh_find_results(&mut self, preferred_path: Option<&Path>) {
        let current_selected = preferred_path
            .map(Path::to_path_buf)
            .or_else(|| self.selected_entry().map(|e| e.path.clone()));

        let trimmed = self.find_query.trim();
        let results: Vec<FileEntry> = if trimmed.is_empty() {
            let mut entries: Vec<FileEntry> =
                self.find_index.iter().map(|se| se.entry.clone()).collect();
            sort_entries(
                &mut entries,
                self.sort_field,
                self.sort_reverse,
                self.dirs_first,
            );
            entries
        } else {
            let mut scored: Vec<(i32, usize, &SearchEntry)> = self
                .find_index
                .iter()
                .filter_map(|se| score_match(trimmed, se).map(|s| (s, se.rel_path.len(), se)))
                .collect();
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| a.1.cmp(&b.1))
                    .then_with(|| a.2.rel_path.cmp(&b.2.rel_path))
            });
            scored.into_iter().map(|(_, _, se)| se.entry.clone()).collect()
        };

        self.visible_entries = results;
        if self.visible_entries.is_empty() {
            self.table_state.select(None);
        } else if let Some(target) = current_selected {
            let idx = self
                .visible_entries
                .iter()
                .position(|e| e.path == target)
                .unwrap_or(0);
            self.table_state.select(Some(idx));
        } else {
            self.table_state.select(Some(0));
        }

        self.update_side_pane(false);
    }

    fn navigate_to(
        &mut self,
        target_dir: PathBuf,
        preferred_name: Option<String>,
        record_history: bool,
    ) {
        let current = self.current_history_item();
        let prev_dir = self.current_dir.clone();
        let prev_query = std::mem::take(&mut self.search_query);
        let prev_find = self.find_active;
        self.find_active = false;

        self.current_dir = target_dir;
        match self.load_directory(preferred_name.as_deref()) {
            Ok(()) => {
                self.clear_find();
                if record_history {
                    self.back_stack.push(current);
                    self.forward_stack.clear();
                }
                self.clear_status_message();
            }
            Err(err) => {
                self.current_dir = prev_dir;
                self.search_query = prev_query;
                self.find_active = prev_find;
                self.set_status_message(format!("Cannot open directory: {err}"));
            }
        }
    }

    /// Navigates up to the parent directory, selecting the folder we exited.
    pub fn go_parent(&mut self) {
        let Some(parent) = self.current_dir.parent().map(Path::to_path_buf) else {
            self.set_status_message("Already at filesystem root");
            return;
        };
        let child_name = self
            .current_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        self.navigate_to(parent, child_name, true);
    }

    /// Navigates back in history (`back_stack` -> `forward_stack`).
    pub fn go_back(&mut self) {
        let Some(prev) = self.back_stack.pop() else {
            self.set_status_message("No previous directory in history");
            return;
        };
        let current = self.current_history_item();
        let fallback_dir = self.current_dir.clone();
        let prev_find = self.find_active;
        self.find_active = false;
        self.search_query.clear();
        self.current_dir = prev.dir;

        match self.load_directory(prev.selected_name.as_deref()) {
            Ok(()) => {
                self.clear_find();
                self.forward_stack.push(current);
                self.clear_status_message();
            }
            Err(err) => {
                self.current_dir = fallback_dir;
                self.find_active = prev_find;
                self.set_status_message(format!("History target unavailable: {err}"));
            }
        }
    }

    /// Navigates forward in history (`forward_stack` -> `back_stack`).
    pub fn go_forward(&mut self) {
        let Some(next) = self.forward_stack.pop() else {
            self.set_status_message("No forward directory in history");
            return;
        };
        let current = self.current_history_item();
        let fallback_dir = self.current_dir.clone();
        let prev_find = self.find_active;
        self.find_active = false;
        self.search_query.clear();
        self.current_dir = next.dir;

        match self.load_directory(next.selected_name.as_deref()) {
            Ok(()) => {
                self.clear_find();
                self.back_stack.push(current);
                self.clear_status_message();
            }
            Err(err) => {
                self.current_dir = fallback_dir;
                self.find_active = prev_find;
                self.set_status_message(format!("History target unavailable: {err}"));
            }
        }
    }

    /// Opens the currently selected folder or file(s) using the first matching `[open]` rule.
    pub fn open_selected(&mut self) -> AppAction {
        if let Some(entry) = self.selected_entry().cloned() {
            if entry.is_dir
                && (self.selected_paths.is_empty()
                    || (!self.selected_paths.contains(&entry.path)
                        && !self
                            .selected_paths
                            .iter()
                            .any(|p| self.find_entry_by_path(p).is_some_and(|e| !e.is_dir))))
            {
                let remembered = self.dir_selection_memory.get(&entry.path).cloned();
                self.navigate_to(entry.path, remembered, true);
                return AppAction::None;
            }
        }

        if !self.selected_paths.is_empty() {
            let targets = self.collect_target_paths();
            let valid = collect_valid_targets(self.active_entries(), &targets);
            if valid.is_empty() {
                self.selected_paths.clear();
                self.set_status_message("No valid items selected");
                return AppAction::None;
            }
            if valid.len() == 1 {
                if let Some(entry) = self.find_entry_by_path(&valid[0]).cloned() {
                    if entry.is_dir {
                        self.selected_paths.clear();
                        let remembered = self.dir_selection_memory.get(&entry.path).cloned();
                        self.navigate_to(entry.path, remembered, true);
                        return AppAction::None;
                    }
                }
            }
            let primary = valid
                .iter()
                .filter_map(|p| self.find_entry_by_path(p))
                .find(|e| !e.is_dir)
                .cloned()
                .or_else(|| self.find_entry_by_path(&valid[0]).cloned())
                .or_else(|| self.selected_entry().cloned());
            let Some(primary) = primary else {
                return AppAction::None;
            };
            let open_paths: Vec<PathBuf> = if primary.is_dir {
                valid
            } else {
                let non_dirs: Vec<PathBuf> = valid
                    .iter()
                    .filter(|p| !self.find_entry_by_path(p).is_some_and(|e| e.is_dir))
                    .cloned()
                    .collect();
                if non_dirs.is_empty() {
                    valid
                } else {
                    non_dirs
                }
            };
            self.selected_paths.clear();
            let choices = self.openers.resolve_for_entry(&primary);
            if let Some(first) = choices.into_iter().next() {
                return self.dispatch_opener(first, open_paths);
            }
            self.set_status_message(format!("No opener configured for {}", primary.name));
            return AppAction::None;
        }

        let Some(entry) = self.selected_entry().cloned() else {
            return AppAction::None;
        };

        if entry.is_dir {
            let remembered = self.dir_selection_memory.get(&entry.path).cloned();
            self.navigate_to(entry.path, remembered, true);
            return AppAction::None;
        }

        if entry.symlink_broken {
            self.set_status_message(format!("Broken symlink: {}", entry.name));
            return AppAction::None;
        }

        let choices = self.openers.resolve_for_entry(&entry);
        if let Some(first) = choices.into_iter().next() {
            self.dispatch_opener(first, vec![entry.path])
        } else {
            self.set_status_message(format!("No opener configured for {}", entry.name));
            AppAction::None
        }
    }

    /// Opens the interactive "Open with…" chooser modal for the highlighted or multi-selected item(s).
    pub fn open_with_selected(&mut self) {
        let targets = if !self.selected_paths.is_empty() {
            let collected = self.collect_target_paths();
            let valid = collect_valid_targets(self.active_entries(), &collected);
            if valid.is_empty() {
                self.set_status_message("No valid items selected");
                return;
            }
            valid
        } else {
            let Some(entry) = self.selected_entry() else {
                return;
            };
            if entry.symlink_broken {
                self.set_status_message(format!("Broken symlink: {}", entry.name));
                return;
            }
            vec![entry.path.clone()]
        };

        let primary = self
            .find_entry_by_path(&targets[0])
            .cloned()
            .or_else(|| self.selected_entry().cloned());
        let Some(primary) = primary else {
            return;
        };

        let choices = self.openers.resolve_for_entry(&primary);
        if choices.is_empty() {
            self.set_status_message(format!("No openers configured for {}", primary.name));
            return;
        }

        self.open_with_targets = targets;
        self.open_with_choices = choices;
        self.open_with_selected = 0;
        self.clear_kitty_for_overlay();
        self.input_mode = InputMode::OpenWith;
    }

    /// Opens the currently selected file(s) unconditionally in the `edit` opener (or navigates if directory).
    pub fn open_in_editor(&mut self) -> AppAction {
        if !self.selected_paths.is_empty() {
            let collected = self.collect_target_paths();
            let valid = collect_valid_targets(self.active_entries(), &collected);
            let files: Vec<PathBuf> = valid
                .into_iter()
                .filter(|p| !self.find_entry_by_path(p).is_some_and(|e| e.is_dir))
                .collect();
            if files.is_empty() {
                self.set_status_message("No files selected to edit");
                return AppAction::None;
            }
            self.selected_paths.clear();
            let editor = self.openers.resolve_editor();
            return self.dispatch_opener(editor, files);
        }

        let Some(entry) = self.selected_entry().cloned() else {
            return AppAction::None;
        };

        if entry.is_dir {
            let remembered = self.dir_selection_memory.get(&entry.path).cloned();
            self.navigate_to(entry.path, remembered, true);
            return AppAction::None;
        }

        if entry.symlink_broken {
            self.set_status_message(format!("Broken symlink: {}", entry.name));
            return AppAction::None;
        }

        let editor = self.openers.resolve_editor();
        self.dispatch_opener(editor, vec![entry.path])
    }

    fn find_entry_by_path(&self, path: &Path) -> Option<&FileEntry> {
        self.visible_entries
            .iter()
            .find(|e| e.path == path)
            .or_else(|| self.all_entries.iter().find(|e| e.path == path))
    }

    fn dispatch_opener(&mut self, opener: ResolvedOpener, paths: Vec<PathBuf>) -> AppAction {
        if paths.is_empty() {
            return AppAction::None;
        }

        if opener.is_blocking() {
            return AppAction::RunOpener { opener, paths };
        }

        match opener {
            ResolvedOpener::BuiltinSystem => {
                let label = format_target_label(&paths);
                let has_gui_display = !cfg!(target_os = "linux")
                    || std::env::var_os("DISPLAY").is_some()
                    || std::env::var_os("WAYLAND_DISPLAY").is_some();

                if !has_gui_display {
                    if paths.len() == 1 && is_likely_text_file(&paths[0]) {
                        return AppAction::RunOpener {
                            opener: ResolvedOpener::BuiltinEdit,
                            paths,
                        };
                    }
                    self.set_side_pane(SidePane::Preview);
                    self.set_status_message(format!(
                        "No GUI display detected; previewing {label}"
                    ));
                    return AppAction::None;
                }

                for path in &paths {
                    if let Err(err) = open::that_detached(path) {
                        if paths.len() == 1 && is_likely_text_file(path) {
                            return AppAction::RunOpener {
                                opener: ResolvedOpener::BuiltinEdit,
                                paths,
                            };
                        }
                        self.set_side_pane(SidePane::Preview);
                        self.set_status_message(format!(
                            "Could not launch opener ({err}); previewing {label}"
                        ));
                        return AppAction::None;
                    }
                }
                self.set_status_message(format!("Opened {label}"));
                AppAction::None
            }
            ResolvedOpener::Command {
                ref run,
                orphan,
                ref desc,
                block: false,
            } => {
                let label = format_target_label(&paths);
                match spawn_background_command(run, &paths, orphan) {
                    Ok(()) => {
                        self.set_status_message(format!("Opened {label} with {desc}"));
                    }
                    Err(err) => {
                        self.set_status_message(format!("Opener error ({desc}): {err}"));
                    }
                }
                AppAction::None
            }
            ResolvedOpener::BuiltinEdit | ResolvedOpener::Command { block: true, .. } => {
                AppAction::RunOpener { opener, paths }
            }
        }
    }

    /// Moves selection by `delta` rows, wrapping between the first and last visible entries at boundaries.
    pub fn move_selection(&mut self, delta: isize) {
        if self.visible_entries.is_empty() {
            self.table_state.select(None);
            return;
        }
        let last = self.visible_entries.len() - 1;
        let next = match self.table_state.selected() {
            None => {
                if delta < 0 {
                    last
                } else {
                    0
                }
            }
            Some(current) if delta > 0 && current >= last => 0,
            Some(current) if delta < 0 && current == 0 => last,
            Some(current) => (current as isize + delta).clamp(0, last as isize) as usize,
        };
        self.table_state.select(Some(next));
        self.remember_current_selection();
        self.update_side_pane(false);
    }

    /// Selects the first visible entry.
    pub fn select_first(&mut self) {
        if self.visible_entries.is_empty() {
            self.table_state.select(None);
        } else {
            self.table_state.select(Some(0));
            self.remember_current_selection();
            self.update_side_pane(false);
        }
    }

    /// Selects the last visible entry.
    pub fn select_last(&mut self) {
        if self.visible_entries.is_empty() {
            self.table_state.select(None);
        } else {
            self.table_state
                .select(Some(self.visible_entries.len() - 1));
            self.remember_current_selection();
            self.update_side_pane(false);
        }
    }

    /// Handles a keyboard event and returns any requested outer action.
    pub fn handle_key(&mut self, key: KeyEvent) -> AppAction {
        match self.input_mode {
            InputMode::Search => self.handle_search_key(key),
            InputMode::Find => self.handle_find_key(key),
            InputMode::Help => self.handle_help_key(key),
            InputMode::OpenWith => self.handle_open_with_key(key),
            InputMode::ConfirmDelete => self.handle_confirm_delete_key(key),
            InputMode::CreateItem => self.handle_create_item_key(key),
            InputMode::RenameItem => self.handle_rename_item_key(key),
            InputMode::Normal => self.handle_normal_key(key),
        }
    }

    fn handle_open_with_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        let len = self.open_with_choices.len();
        if len == 0 {
            self.input_mode = InputMode::Normal;
            self.open_with_targets.clear();
            self.restore_kitty_after_overlay();
            return AppAction::None;
        }

        if Keybinds::matches(&self.keybinds.cancel, key)
            || matches!(key.code, KeyCode::Esc | KeyCode::Char('q'))
        {
            self.input_mode = InputMode::Normal;
            self.open_with_targets.clear();
            self.open_with_choices.clear();
            self.open_with_selected = 0;
            self.restore_kitty_after_overlay();
            return AppAction::None;
        }

        if Keybinds::matches(&self.keybinds.move_down, key)
            || matches!(key.code, KeyCode::Down | KeyCode::Char('j'))
        {
            self.open_with_selected = (self.open_with_selected + 1) % len;
            return AppAction::None;
        }

        if Keybinds::matches(&self.keybinds.move_up, key)
            || matches!(key.code, KeyCode::Up | KeyCode::Char('k'))
        {
            self.open_with_selected = if self.open_with_selected == 0 {
                len - 1
            } else {
                self.open_with_selected - 1
            };
            return AppAction::None;
        }

        if key.code == KeyCode::Enter {
            let idx = self.open_with_selected.min(len - 1);
            let chosen = self.open_with_choices[idx].clone();
            let targets = std::mem::take(&mut self.open_with_targets);
            self.open_with_choices.clear();
            self.open_with_selected = 0;
            self.input_mode = InputMode::Normal;
            self.selected_paths.clear();
            let action = self.dispatch_opener(chosen, targets);
            if matches!(action, AppAction::None) {
                self.restore_kitty_after_overlay();
            }
            return action;
        }

        if let KeyCode::Char(c @ '1'..='9') = key.code {
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let idx = (c as usize) - ('1' as usize);
                if let Some(chosen) = self.open_with_choices.get(idx).cloned() {
                    let targets = std::mem::take(&mut self.open_with_targets);
                    self.open_with_choices.clear();
                    self.open_with_selected = 0;
                    self.input_mode = InputMode::Normal;
                    self.selected_paths.clear();
                    let action = self.dispatch_opener(chosen, targets);
                    if matches!(action, AppAction::None) {
                        self.restore_kitty_after_overlay();
                    }
                    return action;
                }
            }
        }

        AppAction::None
    }

    fn quit_action(&self, change_dir: bool) -> AppAction {
        AppAction::Quit {
            change_dir,
            exit_behavior: self.on_exit,
        }
    }

    fn handle_confirm_delete_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.confirm_delete, key) {
            self.execute_permanent_delete();
            self.input_mode = InputMode::Normal;
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.cancel_delete, key) {
            self.pending_delete.clear();
            self.input_mode = InputMode::Normal;
            self.set_status_message("Delete cancelled");
            return AppAction::None;
        }
        AppAction::None
    }

    fn handle_help_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.toggle_help, key)
            || Keybinds::matches(&self.keybinds.close_help, key)
        {
            self.input_mode = InputMode::Normal;
            self.restore_kitty_after_overlay();
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.quit_cd, key) {
            return self.quit_action(true);
        }
        if Keybinds::matches(&self.keybinds.exit_list, key) {
            return AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::List,
            };
        }
        if Keybinds::matches(&self.keybinds.quit, key) {
            return self.quit_action(false);
        }
        let page_step = i32::from(self.help_viewport_height.saturating_sub(1).max(1));
        if Keybinds::matches(&self.keybinds.move_down, key)
            || matches!(key.code, KeyCode::Down | KeyCode::Char('j'))
        {
            self.scroll_help(1);
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.move_up, key)
            || matches!(key.code, KeyCode::Up | KeyCode::Char('k'))
        {
            self.scroll_help(-1);
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.page_down, key) || key.code == KeyCode::PageDown {
            self.scroll_help(page_step);
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.page_up, key) || key.code == KeyCode::PageUp {
            self.scroll_help(-page_step);
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.jump_top, key) || key.code == KeyCode::Home {
            self.help_scroll = 0;
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.jump_bottom, key) || key.code == KeyCode::End {
            self.help_scroll = self.help_max_scroll();
            return AppAction::None;
        }
        AppAction::None
    }

    fn help_max_scroll(&self) -> u16 {
        self.help_content_lines
            .saturating_sub(self.help_viewport_height.max(1))
    }

    /// Updates help modal layout bounds and clamps `help_scroll` after terminal resizes.
    pub fn set_help_scroll_bounds(&mut self, content_lines: usize, viewport_height: u16) {
        self.help_content_lines = u16::try_from(content_lines).unwrap_or(u16::MAX);
        self.help_viewport_height = viewport_height.max(1);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll());
    }

    /// Scrolls the help modal vertically within its valid content bounds.
    pub fn scroll_help(&mut self, delta: i32) {
        let max_scroll = self.help_max_scroll();
        if delta >= 0 {
            let step = u16::try_from(delta).unwrap_or(u16::MAX);
            self.help_scroll = self.help_scroll.saturating_add(step).min(max_scroll);
        } else {
            let step = u16::try_from(delta.saturating_abs()).unwrap_or(u16::MAX);
            self.help_scroll = self.help_scroll.saturating_sub(step);
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.search_cancel, key) {
            self.search_query.clear();
            self.input_mode = InputMode::Normal;
            self.refresh_visible_entries(None);
            self.set_status_message("Filter cleared");
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.search_confirm, key) {
            self.input_mode = InputMode::Normal;
            return AppAction::None;
        }
        match key.code {
            KeyCode::Backspace => {
                self.search_query.pop();
                self.refresh_visible_entries(None);
                AppAction::None
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.search_query.push(ch);
                self.refresh_visible_entries(None);
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn handle_find_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.find_cancel, key) {
            self.clear_find();
            self.input_mode = InputMode::Normal;
            self.refresh_visible_entries(None);
            self.set_status_message("Find cleared");
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.find_confirm, key) {
            self.input_mode = InputMode::Normal;
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.find_toggle_ignore, key) {
            self.find_respect_gitignore = !self.find_respect_gitignore;
            self.start_find_walk();
            self.set_status_message(if self.find_respect_gitignore {
                "Find ignore rules: gitignore"
            } else {
                "Find ignore rules: off (all files)"
            });
            return AppAction::None;
        }
        match key.code {
            KeyCode::Up => {
                self.move_selection(-1);
                AppAction::None
            }
            KeyCode::Down => {
                self.move_selection(1);
                AppAction::None
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(-1);
                AppAction::None
            }
            KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.move_selection(1);
                AppAction::None
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.find_query.clear();
                self.refresh_find_results(None);
                AppAction::None
            }
            KeyCode::Backspace => {
                self.find_query.pop();
                self.refresh_find_results(None);
                AppAction::None
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.find_query.push(ch);
                self.refresh_find_results(None);
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn handle_normal_key(&mut self, key: KeyEvent) -> AppAction {
        let Some(action) = self.keybinds.resolve_normal(key) else {
            return AppAction::None;
        };

        match action {
            NormalAction::QuitCd => self.quit_action(true),
            NormalAction::ExitList => AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::List,
            },
            NormalAction::Quit => self.quit_action(false),

            // Vertical scrolling
            NormalAction::MoveDown => {
                self.move_selection(1);
                AppAction::None
            }
            NormalAction::MoveUp => {
                self.move_selection(-1);
                AppAction::None
            }
            NormalAction::PageDown => {
                self.move_selection(10);
                AppAction::None
            }
            NormalAction::PageUp => {
                self.move_selection(-10);
                AppAction::None
            }
            NormalAction::JumpTop => {
                self.select_first();
                AppAction::None
            }
            NormalAction::JumpBottom => {
                self.select_last();
                AppAction::None
            }

            // Tree navigation & opening
            NormalAction::GoParent => {
                self.go_parent();
                AppAction::None
            }
            NormalAction::Open => self.open_selected(),
            NormalAction::OpenWith => {
                self.open_with_selected();
                AppAction::None
            }
            NormalAction::OpenEditor => self.open_in_editor(),

            // Back / forward history
            NormalAction::HistoryBack => {
                self.go_back();
                AppAction::None
            }
            NormalAction::HistoryForward => {
                self.go_forward();
                AppAction::None
            }

            // Home jump & reload
            NormalAction::JumpHome => {
                let home_opt = std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
                    .map(PathBuf::from);
                if let Some(home) = home_opt {
                    if home.is_dir() {
                        let remembered = self.dir_selection_memory.get(&home).cloned();
                        self.navigate_to(home, remembered, true);
                    }
                }
                AppAction::None
            }
            NormalAction::Refresh => {
                self.refresh_directory();
                AppAction::None
            }

            // Column & view toggles
            NormalAction::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                if self.find_active {
                    self.start_find_walk();
                } else {
                    self.refresh_visible_entries(None);
                }
                self.set_status_message(format!(
                    "Hidden files: {}",
                    if self.show_hidden { "shown" } else { "hidden" }
                ));
                AppAction::None
            }
            NormalAction::CreateItem => {
                self.create_input.clear();
                self.input_mode = InputMode::CreateItem;
                AppAction::None
            }
            NormalAction::RenameItem => {
                self.start_rename();
                AppAction::None
            }
            NormalAction::TogglePermissions => {
                self.show_permissions = !self.show_permissions;
                AppAction::None
            }
            NormalAction::ToggleOwnership => {
                self.show_ownership = !self.show_ownership;
                AppAction::None
            }
            NormalAction::ToggleTime => {
                self.show_time = !self.show_time;
                AppAction::None
            }
            NormalAction::ToggleSize => {
                self.show_size = !self.show_size;
                AppAction::None
            }
            NormalAction::ToggleIcons => {
                self.show_icons = !self.show_icons;
                AppAction::None
            }
            NormalAction::ToggleBorders => {
                self.show_borders = !self.show_borders;
                self.set_status_message(format!(
                    "Borders: {}",
                    if self.show_borders { "shown" } else { "hidden" }
                ));
                AppAction::None
            }
            NormalAction::ToggleFooter => {
                self.show_footer = !self.show_footer;
                AppAction::None
            }
            NormalAction::ToggleLong => {
                let all_on = self.show_permissions
                    && self.show_ownership
                    && self.show_time
                    && self.show_size;
                let next = !all_on;
                self.show_permissions = next;
                self.show_ownership = next;
                self.show_time = next;
                self.show_size = next;
                AppAction::None
            }

            // Selection & file operations
            NormalAction::ToggleSelect => {
                self.toggle_select_current();
                AppAction::None
            }
            NormalAction::Yank => {
                self.yank_or_cut(ClipboardMode::Copy);
                AppAction::None
            }
            NormalAction::CopyPath => {
                self.copy_path_to_clipboard();
                AppAction::None
            }
            NormalAction::Cut => {
                self.yank_or_cut(ClipboardMode::Cut);
                AppAction::None
            }
            NormalAction::Paste => {
                self.paste_clipboard();
                AppAction::None
            }
            NormalAction::Trash => {
                self.trash_selected();
                AppAction::None
            }
            NormalAction::PermanentDelete => {
                self.request_permanent_delete();
                AppAction::None
            }

            // Themes & sorting
            NormalAction::CycleTheme => {
                self.theme_name = self.theme_name.next(self.custom_theme.is_some());
                self.set_status_message(format!("Theme: {}", self.active_theme_label()));
                if self.show_preview() {
                    self.update_preview(true);
                }
                AppAction::None
            }
            NormalAction::CycleSort => {
                self.sort_field = self.sort_field.next();
                if self.find_active {
                    self.refresh_find_results(None);
                } else {
                    self.refresh_visible_entries(None);
                }
                self.set_status_message(format!("Sort: {}", self.sort_field.as_str()));
                AppAction::None
            }
            NormalAction::ToggleReverseSort => {
                self.sort_reverse = !self.sort_reverse;
                if self.find_active {
                    self.refresh_find_results(None);
                } else {
                    self.refresh_visible_entries(None);
                }
                self.set_status_message(format!(
                    "Sort order: {}",
                    if self.sort_reverse {
                        "descending"
                    } else {
                        "ascending"
                    }
                ));
                AppAction::None
            }
            NormalAction::ToggleDirsFirst => {
                self.dirs_first = !self.dirs_first;
                if self.find_active {
                    self.refresh_find_results(None);
                } else {
                    self.refresh_visible_entries(None);
                }
                self.set_status_message(format!(
                    "Directories first: {}",
                    if self.dirs_first { "on" } else { "off" }
                ));
                AppAction::None
            }

            // Preview, metadata, search, help
            NormalAction::TogglePreview => {
                let next = if self.side_pane == SidePane::Preview {
                    SidePane::None
                } else {
                    SidePane::Preview
                };
                self.set_side_pane(next);
                AppAction::None
            }
            NormalAction::ToggleMetadata => {
                let next = if self.side_pane == SidePane::Metadata {
                    SidePane::None
                } else {
                    SidePane::Metadata
                };
                self.set_side_pane(next);
                AppAction::None
            }
            NormalAction::PreviewScrollDown => {
                self.scroll_preview(3);
                AppAction::None
            }
            NormalAction::PreviewScrollUp => {
                self.scroll_preview(-3);
                AppAction::None
            }
            NormalAction::Search => {
                if self.find_active {
                    self.clear_find();
                    self.refresh_visible_entries(None);
                }
                self.input_mode = InputMode::Search;
                AppAction::None
            }
            NormalAction::Find => {
                self.search_query.clear();
                self.input_mode = InputMode::Find;
                if !self.find_active || (self.find_index.is_empty() && !self.find_in_flight) {
                    self.find_active = true;
                    self.start_find_walk();
                }
                AppAction::None
            }
            NormalAction::Cancel => {
                if !self.selected_paths.is_empty() {
                    self.selected_paths.clear();
                    self.set_status_message("Selection cleared");
                    AppAction::None
                } else if !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.refresh_visible_entries(None);
                    self.set_status_message("Filter cleared");
                    AppAction::None
                } else if self.find_active {
                    self.clear_find();
                    self.refresh_visible_entries(None);
                    self.set_status_message("Find cleared");
                    AppAction::None
                } else if let Some(clip) = self.clipboard.take() {
                    self.set_status_message(match clip.mode {
                        ClipboardMode::Copy => "Yank cancelled",
                        ClipboardMode::Cut => "Cut cancelled",
                    });
                    AppAction::None
                } else {
                    self.quit_action(false)
                }
            }
            NormalAction::ToggleHelp => {
                self.help_scroll = 0;
                self.clear_kitty_for_overlay();
                self.input_mode = InputMode::Help;
                AppAction::None
            }
        }
    }

    /// Returns the paths targeted by an operation: multi-selected items if any, else the current item.
    pub fn collect_target_paths(&self) -> Vec<PathBuf> {
        if !self.selected_paths.is_empty() {
            let mut ordered = Vec::with_capacity(self.selected_paths.len());
            let mut seen = HashSet::with_capacity(self.selected_paths.len());
            for entry in &self.visible_entries {
                if self.selected_paths.contains(&entry.path) && seen.insert(entry.path.clone()) {
                    ordered.push(entry.path.clone());
                }
            }
            let mut rest: Vec<PathBuf> = self
                .selected_paths
                .iter()
                .filter(|p| !seen.contains(*p))
                .cloned()
                .collect();
            rest.sort();
            ordered.extend(rest);
            return ordered;
        }
        self.selected_entry()
            .map(|e| vec![e.path.clone()])
            .unwrap_or_default()
    }

    /// Returns paths to copy to the system clipboard (targeted entries, or `current_dir` if empty).
    pub fn collect_copy_paths(&self) -> Vec<PathBuf> {
        let targets = self.collect_target_paths();
        if targets.is_empty() {
            vec![self.current_dir.clone()]
        } else {
            targets
        }
    }

    /// Attaches an inline row notification to `path`, replacing any prior message on that entry.
    pub fn set_entry_message(
        &mut self,
        path: PathBuf,
        kind: MessageKind,
        text: impl Into<String>,
        ttl: Option<Duration>,
    ) {
        self.entry_messages
            .insert(path, EntryMessage::new(kind, text, ttl));
    }

    /// Attaches an identical inline row notification to each path in `paths`.
    pub fn set_entry_messages(
        &mut self,
        paths: &[PathBuf],
        kind: MessageKind,
        text: impl Into<String>,
        ttl: Option<Duration>,
    ) {
        let text = text.into();
        for path in paths {
            self.set_entry_message(path.clone(), kind, text.as_str(), ttl);
        }
    }

    /// Returns the active (unexpired) inline notification for `path`, if any.
    pub fn entry_message(&self, path: &Path) -> Option<&EntryMessage> {
        let now = Instant::now();
        self.entry_messages
            .get(path)
            .filter(|msg| !msg.is_expired_at(now))
    }

    /// Clears all inline entry notifications.
    pub fn clear_entry_messages(&mut self) {
        self.entry_messages.clear();
    }

    /// Removes expired inline notifications and returns `true` if any were pruned.
    pub fn prune_expired_entry_messages(&mut self) -> bool {
        if self.entry_messages.is_empty() {
            return false;
        }
        let now = Instant::now();
        let before = self.entry_messages.len();
        self.entry_messages.retain(|_, msg| !msg.is_expired_at(now));
        self.entry_messages.len() != before
    }

    /// Returns the shortest remaining duration until any active inline notification expires.
    pub fn next_entry_message_expiry(&self) -> Option<Duration> {
        let now = Instant::now();
        self.entry_messages
            .values()
            .filter_map(|msg| msg.expires_at)
            .map(|exp| exp.saturating_duration_since(now))
            .min()
    }

    /// Sets a transient footer status notification that auto-clears after `STATUS_MESSAGE_TTL`.
    pub fn set_status_message(&mut self, msg: impl Into<String>) {
        self.status_message = Some(msg.into());
        self.status_message_expires_at = Some(Instant::now() + STATUS_MESSAGE_TTL);
    }

    /// Clears any active footer status notification and its expiry deadline.
    pub fn clear_status_message(&mut self) {
        self.status_message = None;
        self.status_message_expires_at = None;
    }

    /// Clears the active footer status notification if its TTL has elapsed.
    /// Returns `true` if the status message was cleared.
    pub fn prune_expired_status_message(&mut self) -> bool {
        if self.status_message.is_none() {
            self.status_message_expires_at = None;
            return false;
        }
        let Some(expires_at) = self.status_message_expires_at else {
            return false;
        };
        if Instant::now() >= expires_at {
            self.status_message = None;
            self.status_message_expires_at = None;
            return true;
        }
        false
    }

    /// Returns the remaining duration until the active footer status notification expires.
    pub fn next_status_message_expiry(&self) -> Option<Duration> {
        self.status_message.as_ref()?;
        let expires_at = self.status_message_expires_at?;
        Some(expires_at.saturating_duration_since(Instant::now()))
    }

    /// Formats targeted paths and passes the clipboard payload to `copy_fn`, updating `status_message` and row messages.
    pub fn copy_paths_with<F>(&mut self, copy_fn: F)
    where
        F: FnOnce(&str) -> Result<(), String>,
    {
        let paths = self.collect_copy_paths();
        let entry_paths: Vec<PathBuf> = paths
            .iter()
            .filter(|p| self.active_entries().iter().any(|e| &e.path == *p))
            .cloned()
            .collect();
        let formatted: Vec<String> = paths
            .iter()
            .map(|p| crate::clipboard::format_path_for_clipboard(p))
            .collect();
        let payload = formatted.join("\n");
        self.clear_entry_messages();
        match copy_fn(&payload) {
            Ok(()) => {
                self.selected_paths.clear();
                self.set_entry_messages(
                    &entry_paths,
                    MessageKind::Success,
                    "✓ path copied",
                    Some(ENTRY_MESSAGE_TTL),
                );
                self.set_status_message(if paths.len() == 1 {
                    format!("Copied path: {}", formatted[0])
                } else {
                    format!("Copied {} paths", paths.len())
                });
            }
            Err(err) => {
                self.set_entry_messages(
                    &entry_paths,
                    MessageKind::Alert,
                    "✗ copy failed",
                    Some(ENTRY_MESSAGE_TTL),
                );
                self.set_status_message(format!("Clipboard error: {err}"));
            }
        }
    }

    fn copy_path_to_clipboard(&mut self) {
        self.copy_paths_with(crate::clipboard::copy_text);
    }

    fn toggle_select_current(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let path = entry.path.clone();
        if !self.selected_paths.remove(&path) {
            self.selected_paths.insert(path);
        }
        if self
            .table_state
            .selected()
            .is_some_and(|idx| idx + 1 < self.visible_entries.len())
        {
            self.move_selection(1);
        }
        let count = self.selected_paths.len();
        self.set_status_message(if count == 0 {
            "Selection cleared".to_string()
        } else {
            format!("{count} item(s) selected")
        });
    }

    fn yank_or_cut(&mut self, mode: ClipboardMode) {
        let targets = self.collect_target_paths();
        if targets.is_empty() {
            self.set_status_message("Nothing to select");
            return;
        }
        self.selected_paths.clear();
        self.clipboard = Some(Clipboard {
            mode,
            paths: targets,
        });
        self.clear_status_message();
    }

    fn paste_clipboard(&mut self) {
        let Some(clipboard) = self.clipboard.clone() else {
            self.set_status_message("Clipboard is empty");
            return;
        };
        if clipboard.paths.is_empty() {
            self.clipboard = None;
            self.set_status_message("Clipboard is empty");
            return;
        }

        let mut last_name: Option<String> = None;
        let mut succeeded = 0_usize;
        let mut skipped = 0_usize;
        let mut remaining_cut = Vec::new();
        let mut errors = Vec::new();

        for src in &clipboard.paths {
            match clipboard.mode {
                ClipboardMode::Copy => match fs_ops::copy_entry(src, &self.current_dir) {
                    Ok(dest) => {
                        succeeded += 1;
                        if let Some(name) = dest.file_name() {
                            last_name = Some(name.to_string_lossy().into_owned());
                        }
                    }
                    Err(err) => errors.push(err.to_string()),
                },
                ClipboardMode::Cut => match fs_ops::move_entry(src, &self.current_dir) {
                    Ok(Some(dest)) => {
                        succeeded += 1;
                        if let Some(name) = dest.file_name() {
                            last_name = Some(name.to_string_lossy().into_owned());
                        }
                    }
                    Ok(None) => {
                        skipped += 1;
                    }
                    Err(err) => {
                        remaining_cut.push(src.clone());
                        errors.push(err.to_string());
                    }
                },
            }
        }

        if clipboard.mode == ClipboardMode::Cut {
            if remaining_cut.is_empty() {
                self.clipboard = None;
            } else {
                self.clipboard = Some(Clipboard {
                    mode: ClipboardMode::Cut,
                    paths: remaining_cut,
                });
            }
        }

        if let Err(err) = self.load_directory(last_name.as_deref()) {
            self.set_status_message(format!("Paste completed, refresh failed: {err}"));
            return;
        }

        let action_word = match clipboard.mode {
            ClipboardMode::Copy => "Copied",
            ClipboardMode::Cut => "Moved",
        };
        self.set_status_message(format_batch_status(
            action_word,
            succeeded,
            skipped,
            &errors,
        ));
    }

    fn trash_selected(&mut self) {
        let targets = self.collect_target_paths();
        if targets.is_empty() {
            return;
        }

        let prev_idx = self.table_state.selected().unwrap_or(0);
        let prev_name = self.selected_entry().map(|e| e.name.clone());
        let mut trashed = Vec::new();
        let mut errors = Vec::new();

        for path in &targets {
            let res = match &self.trash_dir_override {
                Some(dir) => fs_ops::move_to_trash_in(path, dir),
                None => fs_ops::move_to_trash(path),
            };
            match res {
                Ok(_) => trashed.push(path.clone()),
                Err(err) => errors.push(err.to_string()),
            }
        }

        self.prune_paths_from_state(&trashed);
        self.reload_after_removal(prev_idx, prev_name.as_deref());

        let mut msg = format!("Moved {} item(s) to Trash", trashed.len());
        if let Some(first_err) = errors.first() {
            msg = format!("{msg} ({} error(s): {first_err})", errors.len());
        }
        self.set_status_message(msg);
    }

    fn request_permanent_delete(&mut self) {
        let targets = self.collect_target_paths();
        if targets.is_empty() {
            return;
        }
        self.pending_delete = targets;
        self.input_mode = InputMode::ConfirmDelete;
    }

    fn execute_permanent_delete(&mut self) {
        let targets = std::mem::take(&mut self.pending_delete);
        if targets.is_empty() {
            return;
        }

        let prev_idx = self.table_state.selected().unwrap_or(0);
        let prev_name = self.selected_entry().map(|e| e.name.clone());
        let mut deleted = Vec::new();
        let mut errors = Vec::new();

        for path in &targets {
            match fs_ops::permanent_delete(path) {
                Ok(()) => deleted.push(path.clone()),
                Err(err) => errors.push(err.to_string()),
            }
        }

        self.prune_paths_from_state(&deleted);
        self.reload_after_removal(prev_idx, prev_name.as_deref());

        let mut msg = format!("Permanently deleted {} item(s)", deleted.len());
        if let Some(first_err) = errors.first() {
            msg = format!("{msg} ({} error(s): {first_err})", errors.len());
        }
        self.set_status_message(msg);
    }

    fn handle_create_item_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.create_cancel, key) {
            self.create_input.clear();
            self.input_mode = InputMode::Normal;
            self.set_status_message("Create cancelled");
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.create_confirm, key) {
            self.create_from_input();
            self.create_input.clear();
            self.input_mode = InputMode::Normal;
            return AppAction::None;
        }
        match key.code {
            KeyCode::Backspace => {
                self.create_input.pop();
                AppAction::None
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.create_input.push(c);
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn create_from_input(&mut self) {
        let trimmed = self.create_input.trim();
        if trimmed.is_empty() {
            self.set_status_message("Create cancelled (empty name)");
            return;
        }
        let is_dir = trimmed.ends_with('/');
        match fs_ops::create_entry(&self.current_dir, trimmed) {
            Ok(created) => {
                let top_level = created
                    .strip_prefix(&self.current_dir)
                    .ok()
                    .and_then(|rel| rel.components().next())
                    .map(|c| c.as_os_str().to_string_lossy().into_owned());
                if let Err(err) = self.load_directory(top_level.as_deref()) {
                    self.set_status_message(format!("Created, reload failed: {err}"));
                } else {
                    let kind = if is_dir { "folder" } else { "file" };
                    let rel_display = created
                        .strip_prefix(&self.current_dir)
                        .unwrap_or(&created)
                        .display();
                    self.set_status_message(format!("Created {kind}: {rel_display}"));
                }
            }
            Err(err) => {
                self.set_status_message(format!("Create failed: {err}"));
            }
        }
    }

    /// Returns `(before_cursor, after_cursor)` slices of `rename_input`.
    pub fn split_rename_input(&self) -> (&str, &str) {
        let byte_idx = char_to_byte_idx(&self.rename_input, self.rename_cursor);
        self.rename_input.split_at(byte_idx)
    }

    fn refresh_directory(&mut self) {
        if let Err(err) = self.load_directory(None) {
            self.set_status_message(format!("Refresh failed: {err}"));
        } else {
            self.set_status_message("Directory refreshed");
        }
    }

    fn start_rename(&mut self) {
        let Some((path, name)) = self
            .selected_entry()
            .map(|entry| (entry.path.clone(), entry.name.clone()))
        else {
            self.set_status_message("Nothing to rename");
            return;
        };
        self.rename_target = Some(path);
        self.rename_input = name;
        self.rename_cursor = self.rename_input.chars().count();
        self.input_mode = InputMode::RenameItem;
    }

    fn handle_rename_item_key(&mut self, key: KeyEvent) -> AppAction {
        if self.keybinds.matches_force_quit(key) {
            return self.quit_action(false);
        }
        if Keybinds::matches(&self.keybinds.rename_clear, key) {
            let byte_idx = char_to_byte_idx(&self.rename_input, self.rename_cursor);
            self.rename_input.drain(..byte_idx);
            self.rename_cursor = 0;
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.rename_cancel, key) {
            self.rename_input.clear();
            self.rename_cursor = 0;
            self.rename_target = None;
            self.input_mode = InputMode::Normal;
            self.set_status_message("Rename cancelled");
            return AppAction::None;
        }
        if Keybinds::matches(&self.keybinds.rename_confirm, key) {
            self.rename_from_input();
            self.rename_input.clear();
            self.rename_cursor = 0;
            self.rename_target = None;
            self.input_mode = InputMode::Normal;
            return AppAction::None;
        }
        match key.code {
            KeyCode::Left => {
                self.rename_cursor = self.rename_cursor.saturating_sub(1);
                AppAction::None
            }
            KeyCode::Right => {
                let max_chars = self.rename_input.chars().count();
                if self.rename_cursor < max_chars {
                    self.rename_cursor += 1;
                }
                AppAction::None
            }
            KeyCode::Home => {
                self.rename_cursor = 0;
                AppAction::None
            }
            KeyCode::End => {
                self.rename_cursor = self.rename_input.chars().count();
                AppAction::None
            }
            KeyCode::Backspace => {
                if self.rename_cursor > 0 {
                    self.rename_cursor -= 1;
                    let byte_idx = char_to_byte_idx(&self.rename_input, self.rename_cursor);
                    self.rename_input.remove(byte_idx);
                }
                AppAction::None
            }
            KeyCode::Delete => {
                let max_chars = self.rename_input.chars().count();
                if self.rename_cursor < max_chars {
                    let byte_idx = char_to_byte_idx(&self.rename_input, self.rename_cursor);
                    self.rename_input.remove(byte_idx);
                }
                AppAction::None
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let byte_idx = char_to_byte_idx(&self.rename_input, self.rename_cursor);
                self.rename_input.insert(byte_idx, c);
                self.rename_cursor += 1;
                AppAction::None
            }
            _ => AppAction::None,
        }
    }

    fn rename_from_input(&mut self) {
        let Some(old_path) = self.rename_target.take() else {
            return;
        };
        let trimmed = self.rename_input.trim().to_string();
        if trimmed.is_empty() {
            self.set_status_message("Rename cancelled (empty name)");
            return;
        }
        if old_path.file_name().and_then(|n| n.to_str()) == Some(trimmed.as_str()) {
            self.set_status_message("Rename unchanged");
            return;
        }

        match fs_ops::rename_entry(&old_path, &trimmed) {
            Ok(new_path) => {
                if self.selected_paths.remove(&old_path) {
                    self.selected_paths.insert(new_path.clone());
                }
                if let Some(ref mut clip) = self.clipboard {
                    for path in &mut clip.paths {
                        if *path == old_path {
                            *path = new_path.clone();
                        }
                    }
                }
                if let Some(mem) = self.dir_selection_memory.remove(&old_path) {
                    self.dir_selection_memory.insert(new_path.clone(), mem);
                }
                if self.find_active {
                    let new_rel_path = new_path
                        .strip_prefix(&self.current_dir)
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| trimmed.clone());
                    let new_rel_dir = match new_rel_path.rfind('/') {
                        Some(idx) => new_rel_path[..=idx].to_string(),
                        None => String::new(),
                    };
                    if let Some(se) = self
                        .find_index
                        .iter_mut()
                        .find(|se| se.entry.path == old_path)
                    {
                        se.entry.path = new_path.clone();
                        se.entry.name = trimmed.clone();
                        se.entry.extension = if se.entry.is_dir {
                            String::new()
                        } else {
                            Path::new(&trimmed)
                                .extension()
                                .and_then(|e| e.to_str())
                                .map(str::to_ascii_lowercase)
                                .unwrap_or_default()
                        };
                        se.entry.is_hidden = trimmed.starts_with('.');
                        se.rel_path = new_rel_path;
                        se.rel_dir = new_rel_dir.clone();
                    }
                    self.find_rel_dirs.remove(&old_path);
                    self.find_rel_dirs.insert(new_path.clone(), new_rel_dir);
                    self.refresh_find_results(Some(&new_path));
                    self.set_status_message(format!("Renamed to: {trimmed}"));
                } else if let Err(err) = self.load_directory(Some(&trimmed)) {
                    self.set_status_message(format!("Renamed, reload failed: {err}"));
                } else {
                    self.set_status_message(format!("Renamed to: {trimmed}"));
                }
            }
            Err(err) => {
                self.set_status_message(format!("Rename failed: {err}"));
            }
        }
    }

    fn prune_paths_from_state(&mut self, removed: &[PathBuf]) {
        if removed.is_empty() {
            return;
        }
        let removed_set: HashSet<&PathBuf> = removed.iter().collect();
        self.selected_paths.retain(|p| !removed_set.contains(p));
        if !self.find_index.is_empty() {
            self.find_index
                .retain(|se| !removed_set.contains(&se.entry.path));
        }
        for path in removed {
            self.entry_messages.remove(path);
            self.find_rel_dirs.remove(path);
        }
        if let Some(ref mut clip) = self.clipboard {
            clip.paths.retain(|p| !removed_set.contains(p));
            if clip.paths.is_empty() {
                self.clipboard = None;
            }
        }
    }

    fn reload_after_removal(&mut self, prev_idx: usize, prev_name: Option<&str>) {
        if self.find_active {
            self.refresh_find_results(None);
            if self.visible_entries.is_empty() {
                return;
            }
            let clamped = prev_idx.min(self.visible_entries.len() - 1);
            self.table_state.select(Some(clamped));
            self.update_side_pane(false);
            return;
        }
        if let Err(err) = self.load_directory(None) {
            self.set_status_message(format!("Reload failed: {err}"));
            return;
        }
        if self.visible_entries.is_empty() {
            return;
        }
        let still_present = prev_name
            .map(|name| self.visible_entries.iter().any(|e| e.name == name))
            .unwrap_or(false);
        if !still_present {
            let clamped = prev_idx.min(self.visible_entries.len() - 1);
            self.table_state.select(Some(clamped));
            self.remember_current_selection();
            self.update_side_pane(true);
        }
    }

    /// Writes `current_dir` to `cwd_file` when exiting with `change_dir == true`.
    fn format_cwd_for_shell(path: &Path) -> String {
        let raw = path.to_string_lossy();
        #[cfg(windows)]
        {
            crate::term_cwd::clean_windows_path(&raw)
        }
        #[cfg(not(windows))]
        {
            raw.into_owned()
        }
    }

    pub fn write_cwd_file(&self, cwd_file: Option<&Path>, change_dir: bool) -> Result<()> {
        if change_dir {
            if let Some(path) = cwd_file {
                fs::write(path, Self::format_cwd_for_shell(&self.current_dir).as_bytes())?;
            }
        }
        Ok(())
    }

    /// Cleans transient interactive UI state before clearing the TUI on exit when `list_on_exit` is enabled.
    pub fn prepare_list_on_exit(&mut self) {
        self.cancel_find_walk();
        self.side_pane = SidePane::None;
        self.preview_path = None;
        self.preview_data = PreviewData::Empty;
        self.preview_scroll = 0;
        self.preview_in_flight = false;
        self.preview_started_at = None;
        self.metadata_path = None;
        self.metadata_data = MetadataData::Empty;
        self.metadata_in_flight = false;
        self.pending_graphics_clear = false;

        self.show_borders = false;
        self.show_footer = false;

        self.input_mode = InputMode::Normal;
        self.pending_delete.clear();
        self.open_with_targets.clear();
        self.open_with_choices.clear();
        self.open_with_selected = 0;
        self.clear_status_message();
        self.selected_paths.clear();
        self.clipboard = None;
        self.entry_messages.clear();

        self.table_state.select(None);
        *self.table_state.offset_mut() = 0;
    }

    /// Lazily probes terminal image protocol capabilities once on a live TTY when preview opens.
    pub fn ensure_image_picker_ready(&mut self) {
        if !self.show_preview()
            || self.image_picker_probed
            || !self.preview_config.image_preview
            || self.preview_config.image_protocol == ImageProtocol::Off
        {
            return;
        }
        self.image_picker_probed = true;
        let probed = create_image_picker(self.preview_config.image_protocol, true).map(Arc::new);
        self.uses_kitty_graphics = probed.as_deref().is_some_and(picker_uses_kitty);
        self.image_picker = probed.clone();
        if let Some(ref worker) = self.preview_worker {
            worker.update_picker(probed);
            self.update_preview(true);
        }
    }

    /// Returns whether the active terminal image protocol uses Kitty graphics overlays.
    pub const fn uses_kitty_graphics(&self) -> bool {
        self.uses_kitty_graphics
    }

    /// Returns `true` once when Kitty graphics overlays should be deleted from stdout.
    pub fn take_pending_graphics_clear(&mut self) -> bool {
        std::mem::take(&mut self.pending_graphics_clear)
    }

    /// Clears the background worker's preview cache (for example after clearing Kitty placements).
    pub fn clear_preview_cache(&mut self) {
        if let Some(ref worker) = self.preview_worker {
            worker.clear_cache();
        }
    }

    /// Clears cached preview graphics after terminal image storage has been purged (e.g., Kitty `d=A`).
    pub fn handle_graphics_cleared(&mut self) {
        self.clear_preview_cache();
        if is_preview_image_data(&self.preview_data) {
            self.preview_data = PreviewData::Empty;
            if self.show_preview() {
                self.update_preview(true);
            }
        }
    }

    fn schedule_kitty_clear(&mut self) {
        if self.uses_kitty_graphics {
            self.pending_graphics_clear = true;
            self.clear_preview_cache();
            if is_preview_image_data(&self.preview_data) {
                self.preview_data = PreviewData::Empty;
            }
        }
    }

    fn clear_kitty_for_overlay(&mut self) {
        if self.uses_kitty_graphics && is_preview_image_data(&self.preview_data) {
            self.schedule_kitty_clear();
        }
    }

    fn restore_kitty_after_overlay(&mut self) {
        if self.uses_kitty_graphics && self.show_preview() {
            self.update_preview(true);
        }
    }

    /// Records the preview inner dimensions and refreshes image scaling when resized.
    pub fn set_preview_area(&mut self, width: u16, height: u16) {
        let next = (width.max(1), height.max(1));
        if self.preview_area == next {
            return;
        }
        self.preview_area = next;
        #[cfg(feature = "image-preview")]
        if self.show_preview()
            && (matches!(self.preview_data, PreviewData::Image { .. })
                || (self.preview_in_flight
                    && self.selected_entry().is_some_and(|e| {
                        !e.is_dir
                            && (is_image_extension(&e.extension)
                                || (self.preview_config.video_preview
                                    && crate::video_preview::is_video_extension(&e.extension)))
                    })))
        {
            self.update_preview(true);
        }
    }

    /// Returns `true` when an async preview build has been pending long enough to show a notice.
    pub fn should_show_preview_loading(&self) -> bool {
        self.preview_in_flight
            && self
                .preview_started_at
                .is_some_and(|started| started.elapsed() >= Duration::from_millis(30))
    }

    /// Switches the active right-hand side pane cleanly, clearing Kitty graphics if needed.
    pub fn set_side_pane(&mut self, next: SidePane) {
        if self.side_pane == next {
            return;
        }
        if self.side_pane == SidePane::Preview {
            self.preview_path = None;
            self.preview_data = PreviewData::Empty;
            self.preview_in_flight = false;
            self.preview_started_at = None;
            if self.uses_kitty_graphics {
                self.pending_graphics_clear = true;
                self.clear_preview_cache();
            }
        } else if self.side_pane == SidePane::Metadata {
            self.metadata_path = None;
            self.metadata_data = MetadataData::Empty;
            self.metadata_in_flight = false;
        }
        self.preview_scroll = 0;
        self.side_pane = next;
        self.update_side_pane(true);
    }

    /// Refreshes whichever right-hand pane (`Preview` or `Metadata`) is currently active.
    pub fn update_side_pane(&mut self, force: bool) {
        match self.side_pane {
            SidePane::None => {}
            SidePane::Preview => self.update_preview(force),
            SidePane::Metadata => self.update_metadata(force),
        }
    }

    /// Scrolls preview or metadata pane content vertically by `delta` rows.
    pub fn scroll_preview(&mut self, delta: i32) {
        if self.side_pane == SidePane::None {
            return;
        }
        let total_lines = match self.side_pane {
            SidePane::None => 0,
            SidePane::Preview => match &self.preview_data {
                PreviewData::Text {
                    lines, truncated, ..
                } => lines.len() + usize::from(*truncated),
                PreviewData::Directory {
                    entries,
                    total_count,
                } => entries.len() + usize::from(*total_count > entries.len()),
                PreviewData::Metadata { rows, note, .. } => {
                    1 + rows.len() + if note.is_some() { 2 } else { 0 }
                }
                _ => 0,
            },
            SidePane::Metadata => match &self.metadata_data {
                MetadataData::Entries(rows) => rows.len(),
                MetadataData::Loading(rows) => rows.len() + 2,
                MetadataData::Error(_) => 1,
                MetadataData::Empty => 0,
            },
        };
        let visible_rows = usize::from(self.preview_area.1.max(1));
        let max_scroll =
            u16::try_from(total_lines.saturating_sub(visible_rows)).unwrap_or(u16::MAX);
        if delta >= 0 {
            let step = u16::try_from(delta).unwrap_or(u16::MAX);
            self.preview_scroll = self.preview_scroll.saturating_add(step).min(max_scroll);
        } else {
            let step = u16::try_from(delta.saturating_abs()).unwrap_or(u16::MAX);
            self.preview_scroll = self.preview_scroll.saturating_sub(step);
        }
    }

    /// Dispatches an asynchronous preview update if `SidePane::Preview` is active and target changed or forced.
    pub fn update_preview(&mut self, force: bool) {
        if !self.show_preview() {
            return;
        }
        let Some(selected) = self.selected_entry().cloned() else {
            self.preview_path = None;
            self.schedule_kitty_clear();
            self.preview_data = PreviewData::Empty;
            self.preview_scroll = 0;
            self.preview_in_flight = false;
            self.preview_started_at = None;
            return;
        };

        let same_path = self.preview_path.as_ref() == Some(&selected.path);
        if !force && same_path {
            return;
        }
        if !same_path {
            self.preview_scroll = 0;
        }
        if is_preview_image_data(&self.preview_data) {
            self.schedule_kitty_clear();
        }

        self.preview_path = Some(selected.path.clone());
        self.preview_req_id = self.preview_req_id.wrapping_add(1);
        self.preview_in_flight = true;
        self.preview_started_at = Some(Instant::now());

        if self.preview_worker.is_none() {
            self.preview_worker = Some(PreviewWorker::spawn(self.image_picker.clone()));
        }

        if let Some(ref worker) = self.preview_worker {
            worker.send_request(PreviewRequest {
                req_id: self.preview_req_id,
                entry: selected,
                pane_size: self.preview_area,
                show_hidden: self.show_hidden,
                ui_theme_name: self.theme_name,
                is_light_theme: self.theme().is_light(),
                config: self.preview_config.clone(),
            });
        }
    }

    /// Drains completed responses from the background preview worker, returning `true` if updated.
    pub fn poll_preview_results(&mut self) -> bool {
        let mut updated = false;
        let mut disconnected = false;
        if let Some(ref worker) = self.preview_worker {
            loop {
                match worker.try_recv() {
                    Ok(resp) => {
                        if resp.req_id != self.preview_req_id {
                            continue;
                        }
                        if self.preview_path.as_ref() == Some(&resp.path) {
                            if self.uses_kitty_graphics
                                && is_preview_image_data(&self.preview_data)
                                && !is_preview_image_data(&resp.data)
                            {
                                self.pending_graphics_clear = true;
                                worker.clear_cache();
                            }
                            self.preview_data = resp.data;
                            self.preview_in_flight = false;
                            self.preview_started_at = None;
                            updated = true;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.preview_worker = None;
            if self.preview_in_flight {
                self.preview_in_flight = false;
                self.preview_started_at = None;
                self.preview_data =
                    PreviewData::Error("Preview worker stopped unexpectedly".to_string());
                updated = true;
            }
        }
        updated
    }

    #[cfg(test)]
    pub fn wait_for_preview_for_test(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.preview_in_flight && Instant::now() < deadline {
            if self.poll_preview_results() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Updates the metadata pane using instant Tier 1 data and optional Tier 2 background worker.
    pub fn update_metadata(&mut self, force: bool) {
        if self.side_pane != SidePane::Metadata {
            return;
        }
        let Some(selected) = self.selected_entry().cloned() else {
            self.metadata_path = None;
            self.metadata_data = MetadataData::Empty;
            self.preview_scroll = 0;
            self.metadata_in_flight = false;
            return;
        };

        let same_path = self.metadata_path.as_ref() == Some(&selected.path);
        if !force && same_path {
            return;
        }
        if !same_path {
            self.preview_scroll = 0;
        }

        self.metadata_path = Some(selected.path.clone());
        let (kind, tier1_rows) = collect_tier1_metadata(&selected, &self.metadata_config.fields);

        if !needs_async_collection(kind, &self.metadata_config.fields) {
            self.metadata_data = MetadataData::Entries(tier1_rows);
            self.metadata_in_flight = false;
            return;
        }

        self.metadata_data = MetadataData::Loading(tier1_rows);
        self.metadata_req_id = self.metadata_req_id.wrapping_add(1);
        self.metadata_in_flight = true;

        if self.metadata_worker.is_none() {
            self.metadata_worker = Some(MetadataWorker::spawn());
        }
        if let Some(ref worker) = self.metadata_worker {
            worker.send_request(MetadataRequest {
                req_id: self.metadata_req_id,
                entry: selected,
                show_hidden: self.show_hidden,
                config: self.metadata_config.clone(),
            });
        }
    }

    /// Drains completed responses from the background metadata worker, returning `true` if updated.
    pub fn poll_metadata_results(&mut self) -> bool {
        let mut updated = false;
        let mut disconnected = false;
        if let Some(ref worker) = self.metadata_worker {
            loop {
                match worker.try_recv() {
                    Ok(resp) => {
                        if resp.req_id != self.metadata_req_id {
                            continue;
                        }
                        if self.metadata_path.as_ref() == Some(&resp.path) {
                            self.metadata_data = resp.data;
                            self.metadata_in_flight = false;
                            updated = true;
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.metadata_worker = None;
            if self.metadata_in_flight {
                self.metadata_in_flight = false;
                self.metadata_data =
                    MetadataData::Error("Metadata worker stopped unexpectedly".to_string());
                updated = true;
            }
        }
        updated
    }

    #[cfg(test)]
    pub fn wait_for_metadata_for_test(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        while self.metadata_in_flight && Instant::now() < deadline {
            if self.poll_metadata_results() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

const fn is_preview_image_data(data: &PreviewData) -> bool {
    #[cfg(feature = "image-preview")]
    {
        matches!(data, PreviewData::Image { .. })
    }
    #[cfg(not(feature = "image-preview"))]
    {
        let _ = data;
        false
    }
}

fn format_target_label(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        paths[0]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| paths[0].display().to_string())
    } else {
        format!("{} items", paths.len())
    }
}

fn resolve_initial_path(arg_path: Option<&Path>) -> Result<(PathBuf, Option<String>)> {
    let cwd = std::env::current_dir()?;
    let target = match arg_path {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(p) => cwd.join(p),
        None => cwd,
    };

    if !target.exists() && fs::symlink_metadata(&target).is_err() {
        bail!("Path does not exist: '{}'", target.display());
    }

    if target.is_dir() {
        let dir = fs::canonicalize(&target).unwrap_or(target);
        Ok((dir, None))
    } else {
        let file_name = target.file_name().map(|n| n.to_string_lossy().into_owned());
        let parent = target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = fs::canonicalize(&parent).unwrap_or(parent);
        Ok((dir, file_name))
    }
}

pub(crate) fn sort_entries(
    entries: &mut [FileEntry],
    field: SortField,
    reverse: bool,
    dirs_first: bool,
) {
    entries.sort_by(|a, b| {
        if dirs_first && a.is_dir != b.is_dir {
            return if a.is_dir {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }

        let cmp = match field {
            SortField::Name => compare_names(&a.name, &b.name),
            SortField::Size => a
                .size
                .cmp(&b.size)
                .then_with(|| compare_names(&a.name, &b.name)),
            SortField::Modified => a
                .modified
                .cmp(&b.modified)
                .then_with(|| compare_names(&a.name, &b.name)),
            SortField::Extension => a
                .extension
                .cmp(&b.extension)
                .then_with(|| compare_names(&a.name, &b.name)),
            SortField::Type => type_rank(a)
                .cmp(&type_rank(b))
                .then_with(|| a.extension.cmp(&b.extension))
                .then_with(|| compare_names(&a.name, &b.name)),
        };

        if reverse {
            cmp.reverse()
        } else {
            cmp
        }
    });
}

fn compare_names(a: &str, b: &str) -> Ordering {
    a.to_ascii_lowercase()
        .cmp(&b.to_ascii_lowercase())
        .then_with(|| a.cmp(b))
}

const fn type_rank(entry: &FileEntry) -> u8 {
    if entry.is_dir {
        0
    } else if entry.is_symlink {
        1
    } else if entry.is_executable {
        2
    } else {
        3
    }
}

fn format_batch_status(verb: &str, succeeded: usize, skipped: usize, errors: &[String]) -> String {
    let mut parts = Vec::new();
    if succeeded > 0 {
        parts.push(format!("{verb} {succeeded} item(s)"));
    }
    if skipped > 0 {
        parts.push(format!("{skipped} already here"));
    }
    if let Some(first_err) = errors.first() {
        parts.push(format!("{} error(s): {first_err}", errors.len()));
    }
    if parts.is_empty() {
        "Nothing changed".to_string()
    } else {
        parts.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn make_test_tree() -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "lsi_app_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("alpha_dir/nested")).unwrap();
        fs::create_dir_all(base.join("beta_dir")).unwrap();
        fs::create_dir_all(base.join(".hidden_dir")).unwrap();
        fs::write(base.join("alpha_dir/inner.txt"), "hello preview\nline 2\n").unwrap();
        fs::write(base.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(base.join(".env"), "SECRET=1\n").unwrap();
        base
    }

    #[test]
    fn app_navigation_history_toggles_and_quit() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Hidden files hidden by default
        assert!(!app.show_hidden);
        assert!(app.visible_entries.iter().all(|e| !e.is_hidden));

        // Toggle hidden files with '.'
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert!(app.show_hidden);
        assert!(app.visible_entries.iter().any(|e| e.name == ".env"));

        // Toggle back off
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert!(!app.show_hidden);

        // First item should be alpha_dir (dirs_first = true, sorted by name)
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");

        // Enter alpha_dir
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(
            app.current_dir,
            fs::canonicalize(root.join("alpha_dir")).unwrap()
        );
        assert_eq!(app.back_stack.len(), 1);

        // Go back to parent with 'h'
        app.handle_key(KeyEvent::from(KeyCode::Char('h')));
        assert_eq!(app.current_dir, fs::canonicalize(&root).unwrap());
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");

        // History back/forward ('-' goes back to alpha_dir because 'h' pushed alpha_dir onto back_stack)
        app.handle_key(KeyEvent::from(KeyCode::Char('-')));
        assert_eq!(
            app.current_dir,
            fs::canonicalize(root.join("alpha_dir")).unwrap()
        );
        assert_eq!(app.forward_stack.len(), 1);

        // '+' goes forward back to root
        app.handle_key(KeyEvent::from(KeyCode::Char('+')));
        assert_eq!(app.current_dir, fs::canonicalize(&root).unwrap());

        // Cycle themes with 'T'
        let initial_theme = app.theme_name;
        app.handle_key(KeyEvent::from(KeyCode::Char('T')));
        assert_eq!(app.theme_name, initial_theme.next(false));

        // Search filtering
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        assert_eq!(app.input_mode, InputMode::Search);
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        assert_eq!(app.visible_entries.len(), 1);
        assert_eq!(app.visible_entries[0].name, "main.rs");
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert_eq!(app.visible_entries.len(), 3);

        // Help modal and quit with 'q' or Ctrl+l
        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        assert_eq!(app.input_mode, InputMode::Help);
        assert_eq!(
            app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL)),
            AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::List,
            }
        );
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Char('q'))),
            AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::Keep,
            }
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn initial_file_argument_selects_file_in_parent_dir() {
        let root = make_test_tree();
        let file_path = root.join("main.rs");
        let args = Args::try_parse_from(["lsi", file_path.to_str().unwrap()]).unwrap();
        let app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        assert_eq!(app.current_dir, fs::canonicalize(&root).unwrap());
        assert_eq!(app.selected_entry().unwrap().name, "main.rs");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn desired_inline_height_scales_and_caps_at_max_rows() {
        let root = make_test_tree();
        // root has 3 non-hidden entries: alpha_dir, beta_dir, main.rs
        let args = Args::try_parse_from(["lsi", "-n", "9", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        assert_eq!(app.visible_entries.len(), 3);
        assert_eq!(app.desired_inline_height(), 8);

        // Hiding borders drops 2 rows, hiding footer drops 2 more rows
        app.handle_key(KeyEvent::from(KeyCode::Char('B')));
        assert!(!app.show_borders);
        assert_eq!(app.desired_inline_height(), 6);
        app.handle_key(KeyEvent::from(KeyCode::Char('F')));
        assert!(!app.show_footer);
        assert_eq!(app.desired_inline_height(), 4);
        // Searching when footer is hidden adds 1 row for search prompt
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        assert_eq!(app.desired_inline_height(), 5);
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        app.handle_key(KeyEvent::from(KeyCode::Char('B')));
        app.handle_key(KeyEvent::from(KeyCode::Char('F')));
        assert_eq!(app.desired_inline_height(), 8);

        // Showing hidden adds .hidden_dir and .env -> 5 entries => 5 + 5 = 10, capped at 9
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert_eq!(app.visible_entries.len(), 5);
        assert_eq!(app.desired_inline_height(), 9);

        // Help or preview uses full max_rows
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert_eq!(app.desired_inline_height(), 8);
        app.handle_key(KeyEvent::from(KeyCode::Char('v')));
        assert_eq!(app.desired_inline_height(), 9);
        app.handle_key(KeyEvent::from(KeyCode::Char('v')));
        assert_eq!(app.desired_inline_height(), 8);
        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        assert_eq!(app.desired_inline_height(), 9);

        // Small max_rows (< 6) uses compact chrome (2)
        let small_args = Args::try_parse_from(["lsi", "-n", "5", root.to_str().unwrap()]).unwrap();
        let small_app = App::new_with_config(small_args, LoadedConfig::default()).unwrap();
        assert_eq!(small_app.desired_inline_height(), 5);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn enter_and_l_open_text_files_in_editor() {
        let root = make_test_tree();
        let file_path = fs::canonicalize(root.join("main.rs")).unwrap();
        let args = Args::try_parse_from(["lsi", file_path.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        assert_eq!(app.selected_entry().unwrap().name, "main.rs");
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Enter)),
            AppAction::RunOpener {
                opener: ResolvedOpener::BuiltinEdit,
                paths: vec![file_path.clone()],
            }
        );
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Char('l'))),
            AppAction::RunOpener {
                opener: ResolvedOpener::BuiltinEdit,
                paths: vec![file_path],
            }
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn config_precedence_and_custom_theme_default_and_cycle() {
        use crate::config::load_from_dir;
        use ratatui::style::Color;

        let root = make_test_tree();
        let cfg_dir = make_test_tree();
        fs::create_dir_all(cfg_dir.join("themes")).unwrap();
        fs::write(
            cfg_dir.join("config.toml"),
            r#"
show_borders = false
show_footer = false
on_exit = "list"
show_hidden = true
show_permissions = true
show_size = false
max_rows = 15
theme = "catppuccin-mocha-mauve"
"#,
        )
        .unwrap();
        fs::write(
            cfg_dir.join("themes/catppuccin-mocha-mauve.toml"),
            "accent = \"#123456\"\n",
        )
        .unwrap();
        fs::write(
            cfg_dir.join("themes/catppuccin.toml"),
            "accent = \"#abcdef\"\n",
        )
        .unwrap();
        fs::write(
            cfg_dir.join("themes/cli-custom.toml"),
            "accent = \"#654321\"\n",
        )
        .unwrap();

        let loaded = load_from_dir(&cfg_dir);

        // Without CLI overrides: config wins and loads themes/catppuccin-mocha-mauve.toml
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, loaded.clone()).unwrap();
        assert!(!app.show_borders);
        assert!(!app.show_footer);
        assert_eq!(app.on_exit, ExitBehavior::List);
        assert!(app.show_hidden);
        assert!(app.show_permissions);
        assert!(!app.show_size);
        assert_eq!(app.max_rows, 15);
        assert_eq!(app.theme_name, ThemeName::Custom);
        assert_eq!(app.active_theme_label(), "catppuccin-mocha-mauve");
        assert_eq!(app.theme().accent, Color::Rgb(0x12, 0x34, 0x56));
        assert_eq!(app.theme().code_fg, ThemeName::EzaDark.palette().code_fg);

        // Cycling moves through built-in themes and back to Custom
        app.handle_key(KeyEvent::from(KeyCode::Char('T')));
        assert_eq!(app.theme_name, ThemeName::EzaDark);
        for _ in 0..ThemeName::BUILTIN.len() {
            app.handle_key(KeyEvent::from(KeyCode::Char('T')));
        }
        assert_eq!(app.theme_name, ThemeName::Custom);
        assert_eq!(app.active_theme_label(), "catppuccin-mocha-mauve");

        // Explicit CLI flags override config.toml (built-in and named custom from themes/)
        let cli_override = Args::try_parse_from([
            "lsi",
            "--borders",
            "--footer",
            "--no-list-on-exit",
            "--size",
            "--theme",
            "nord",
            "-n",
            "30",
            root.to_str().unwrap(),
        ])
        .unwrap();
        let app_cli = App::new_with_config(cli_override, loaded.clone()).unwrap();
        assert!(app_cli.show_borders);
        assert!(app_cli.show_footer);
        assert_eq!(app_cli.on_exit, ExitBehavior::Keep);
        assert!(app_cli.show_size);
        assert_eq!(app_cli.theme_name, ThemeName::Nord);
        assert_eq!(app_cli.max_rows, 30);

        let cli_custom = Args::try_parse_from([
            "lsi",
            "--theme",
            "cli-custom",
            root.to_str().unwrap(),
        ])
        .unwrap();
        let app_cli_custom = App::new_with_config(cli_custom, loaded).unwrap();
        assert_eq!(app_cli_custom.theme_name, ThemeName::Custom);
        assert_eq!(app_cli_custom.active_theme_label(), "cli-custom");
        assert_eq!(app_cli_custom.theme().accent, Color::Rgb(0x65, 0x43, 0x21));

        // Built-in theme names ignore matching files in themes/ (catppuccin.toml is ignored)
        fs::write(cfg_dir.join("config.toml"), "theme = \"catppuccin\"\n").unwrap();
        let cat_loaded = load_from_dir(&cfg_dir);
        let app_cat = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            cat_loaded,
        )
        .unwrap();
        assert_eq!(app_cat.theme_name, ThemeName::Catppuccin);
        assert_eq!(app_cat.theme().accent, ThemeName::Catppuccin.palette().accent);

        // Missing custom theme falls back to eza-dark
        fs::write(cfg_dir.join("config.toml"), "theme = \"nonexistent\"\n").unwrap();
        let missing_loaded = load_from_dir(&cfg_dir);
        let app_missing = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            missing_loaded,
        )
        .unwrap();
        assert_eq!(app_missing.theme_name, ThemeName::EzaDark);

        let _ = fs::remove_dir_all(&cfg_dir);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn quit_change_dir_and_cwd_file_behavior() {
        let root = make_test_tree();
        let cwd_file = root.join("lsi-cwd.txt");
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Enter alpha_dir so current_dir differs from root
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        let alpha_dir = fs::canonicalize(root.join("alpha_dir")).unwrap();
        assert_eq!(app.current_dir, alpha_dir);

        // 'Q' quits without changing dir and does not write cwd_file
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Char('Q'))),
            AppAction::Quit {
                change_dir: false,
                exit_behavior: ExitBehavior::Keep,
            }
        );
        app.write_cwd_file(Some(&cwd_file), false).unwrap();
        assert!(!cwd_file.exists());

        // With locked search filter in Normal mode, first Esc clears filter, second Esc quits (no cd)
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        app.handle_key(KeyEvent::from(KeyCode::Char('i')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert_eq!(app.search_query, "i");
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.search_query.is_empty());
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::Quit {
                change_dir: false,
                exit_behavior: ExitBehavior::Keep,
            }
        );

        // 'q' quits with change_dir: true and writes current_dir to cwd_file
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Char('q'))),
            AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::Keep,
            }
        );
        app.write_cwd_file(Some(&cwd_file), true).unwrap();
        let written = fs::read_to_string(&cwd_file).unwrap();
        assert_eq!(PathBuf::from(written), alpha_dir);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn space_multiselect_esc_priority_and_permissions_shift_p() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // 'P' toggles permissions column; 'p' is paste (leaves permissions unchanged)
        assert!(!app.show_permissions);
        app.handle_key(KeyEvent::from(KeyCode::Char('p')));
        assert!(!app.show_permissions);
        app.handle_key(KeyEvent::from(KeyCode::Char('P')));
        assert!(app.show_permissions);

        // Activate a search filter first, then multi-select with Space
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.visible_entries.len(), 2); // alpha_dir, beta_dir

        // Space selects alpha_dir and advances to beta_dir
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 1);
        assert_eq!(app.selected_entry().unwrap().name, "beta_dir");

        // Space selects beta_dir
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 2);

        // Esc 1: clears multi-selection first (keeps filter active)
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.selected_paths.is_empty());
        assert_eq!(app.search_query, "d");

        // Esc 2: clears search filter
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.search_query.is_empty());

        // Esc 3: quits without cd
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::Quit {
                change_dir: false,
                exit_behavior: ExitBehavior::Keep,
            }
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn esc_cancels_yank_and_cut_after_selection_and_filter() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // 1. Yank item, then activate filter and multi-select: Esc clears selection -> filter -> yank -> quit
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Copy);

        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 1);
        assert_eq!(app.search_query, "d");
        assert!(app.clipboard.is_some());

        // Esc 1: clears selection only
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.selected_paths.is_empty());
        assert_eq!(app.search_query, "d");
        assert!(app.clipboard.is_some());
        assert_eq!(app.status_message.as_deref(), Some("Selection cleared"));

        // Esc 2: clears search filter only
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.search_query.is_empty());
        assert!(app.clipboard.is_some());
        assert_eq!(app.status_message.as_deref(), Some("Filter cleared"));

        // Esc 3: cancels yank without quitting
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.clipboard.is_none());
        assert_eq!(app.status_message.as_deref(), Some("Yank cancelled"));

        // Esc 4: quits without cd once selection, filter, and clipboard are clear
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::Quit {
                change_dir: false,
                exit_behavior: ExitBehavior::Keep,
            }
        );

        // 2. Cut item, then press Esc -> clears cut clipboard without quitting
        app.handle_key(KeyEvent::from(KeyCode::Char('x')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Cut);
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Esc)),
            AppAction::None
        );
        assert!(app.clipboard.is_none());
        assert_eq!(app.status_message.as_deref(), Some("Cut cancelled"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_cut_paste_trash_and_permanent_delete() {
        let root = make_test_tree();
        let trash_dir = root.join(".test_trash");
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.trash_dir_override = Some(trash_dir.clone());

        // Select main.rs (3rd visible entry: alpha_dir, beta_dir, main.rs)
        app.move_selection(2);
        assert_eq!(app.selected_entry().unwrap().name, "main.rs");

        // Yank ('y') and paste ('p') in same directory creates main_copy.rs
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Copy);
        app.handle_key(KeyEvent::from(KeyCode::Char('p')));
        assert!(root.join("main_copy.rs").is_file());
        assert!(root.join("main.rs").is_file());
        // Clipboard remains intact after copy-paste
        assert!(app.clipboard.is_some());

        // Select main_copy.rs, cut ('x'), navigate into beta_dir, and paste ('p')
        assert_eq!(app.selected_entry().unwrap().name, "main_copy.rs");
        app.handle_key(KeyEvent::from(KeyCode::Char('x')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Cut);

        app.select_first();
        app.move_selection(1); // beta_dir
        assert_eq!(app.selected_entry().unwrap().name, "beta_dir");
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        app.handle_key(KeyEvent::from(KeyCode::Char('p')));
        assert!(root.join("beta_dir/main_copy.rs").is_file());
        assert!(!root.join("main_copy.rs").exists());
        assert!(app.clipboard.is_none());

        // Delete moves beta_dir/main_copy.rs to trash_dir
        app.handle_key(KeyEvent::from(KeyCode::Delete));
        assert!(!root.join("beta_dir/main_copy.rs").exists());
        assert!(trash_dir.join("files/main_copy.rs").is_file());
        assert!(trash_dir.join("info/main_copy.rs.trashinfo").is_file());

        // Go back up to root, add an extra file, test Shift+Delete cancel ('n') then confirm ('y')
        app.handle_key(KeyEvent::from(KeyCode::Char('h')));
        fs::write(root.join("doomed.txt"), "bye").unwrap();
        app.load_directory(Some("doomed.txt")).unwrap();
        assert_eq!(app.selected_entry().unwrap().name, "doomed.txt");

        app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        assert_eq!(app.input_mode, InputMode::ConfirmDelete);
        assert_eq!(app.desired_inline_height(), app.desired_inline_height());
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(root.join("doomed.txt").is_file());

        app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        assert_eq!(app.input_mode, InputMode::ConfirmDelete);
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(!root.join("doomed.txt").exists());
        assert!(!trash_dir.join("files/doomed.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn create_new_file_and_folder_via_a_key_and_toggle_hidden_via_dot() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        assert!(!app.show_hidden);

        // '.' still toggles hidden files
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert!(app.show_hidden);
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert!(!app.show_hidden);

        // 'a' opens CreateItem prompt without toggling hidden files
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        assert_eq!(app.input_mode, InputMode::CreateItem);
        assert!(!app.show_hidden);

        // Esc cancels creation and leaves filesystem untouched
        app.handle_key(KeyEvent::from(KeyCode::Char('x')));
        app.handle_key(KeyEvent::from(KeyCode::Backspace));
        for ch in "temp.txt".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        assert_eq!(app.create_input, "temp.txt");
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(app.create_input.is_empty());
        assert!(!root.join("temp.txt").exists());

        // Create a new file via 'a' + name + Enter
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        for ch in "notes.md".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(root.join("notes.md").is_file());
        assert_eq!(app.selected_entry().unwrap().name, "notes.md");

        // Create a new folder via 'a' + trailing '/' + Enter
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        for ch in "newdir/".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(root.join("newdir").is_dir());
        assert_eq!(app.selected_entry().unwrap().name, "newdir");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rename_file_extension_folder_cursor_editing_and_reassigned_keys() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Highlight main.rs (visible: alpha_dir, beta_dir, main.rs) and rename its extension to .md
        app.move_selection(2);
        assert_eq!(app.selected_entry().unwrap().name, "main.rs");
        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert_eq!(app.input_mode, InputMode::RenameItem);
        assert_eq!(app.rename_input, "main.rs");
        assert_eq!(app.rename_cursor, "main.rs".chars().count());

        app.handle_key(KeyEvent::from(KeyCode::Backspace));
        app.handle_key(KeyEvent::from(KeyCode::Backspace));
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));

        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(!root.join("main.rs").exists());
        assert!(root.join("main.md").is_file());
        let renamed = app.selected_entry().unwrap();
        assert_eq!(renamed.name, "main.md");
        assert_eq!(renamed.extension, "md");

        // Mark alpha_dir in both selected_paths and clipboard, then rename via Left/Home/Delete/Ctrl+u
        app.select_first();
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");
        let old_alpha_path = app.selected_entry().unwrap().path.clone();
        app.selected_paths.insert(old_alpha_path.clone());
        app.clipboard = Some(Clipboard {
            mode: ClipboardMode::Copy,
            paths: vec![old_alpha_path.clone()],
        });

        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert_eq!(app.rename_input, "alpha_dir");
        // Move left across "_dir" (4 chars) and delete to test Left/Home/Delete/Ctrl+u/UTF-8
        for _ in 0..4 {
            app.handle_key(KeyEvent::from(KeyCode::Left));
        }
        assert_eq!(app.split_rename_input(), ("alpha", "_dir"));
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.split_rename_input(), ("", "_dir"));
        for ch in "café".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Home));
        app.handle_key(KeyEvent::from(KeyCode::Delete)); // remove 'c' -> "afé_dir"
        app.handle_key(KeyEvent::from(KeyCode::Char('c'))); // restore 'c' -> "café_dir"
        app.handle_key(KeyEvent::from(KeyCode::End));
        app.handle_key(KeyEvent::from(KeyCode::Enter));

        assert!(root.join("café_dir").is_dir());
        assert!(!root.join("alpha_dir").exists());
        let expected_new_path = old_alpha_path.parent().unwrap().join("café_dir");
        assert_eq!(app.selected_entry().unwrap().name, "café_dir");
        assert!(app.selected_paths.contains(&expected_new_path));
        assert!(!app.selected_paths.contains(&old_alpha_path));
        assert_eq!(
            app.clipboard.as_ref().unwrap().paths,
            vec![expected_new_path]
        );

        // Esc cancels rename without modifying disk
        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        app.handle_key(KeyEvent::from(KeyCode::Backspace));
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(root.join("café_dir").is_dir());

        // 'R' toggles reverse sort order
        assert!(!app.sort_reverse);
        app.handle_key(KeyEvent::from(KeyCode::Char('R')));
        assert!(app.sort_reverse);
        app.handle_key(KeyEvent::from(KeyCode::Char('R')));
        assert!(!app.sort_reverse);

        // Ctrl+r and F5 refresh directory contents
        fs::write(root.join("external_ctrl_r.txt"), "1").unwrap();
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert!(app
            .visible_entries
            .iter()
            .any(|e| e.name == "external_ctrl_r.txt"));

        fs::write(root.join("external_f5.txt"), "2").unwrap();
        app.handle_key(KeyEvent::from(KeyCode::F(5)));
        assert!(app
            .visible_entries
            .iter()
            .any(|e| e.name == "external_f5.txt"));

        // Pressing 'r' in an empty directory stays in Normal mode
        let empty_dir = root.join("empty_sub");
        fs::create_dir(&empty_dir).unwrap();
        app.load_directory(Some("empty_sub")).unwrap();
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(app.visible_entries.is_empty());
        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert_eq!(app.input_mode, InputMode::Normal);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_keybinds_override_and_unbind_actions() {
        let root = make_test_tree();
        let keybinds = Keybinds::from_toml_str(
            r#"
create_item = "c"
rename_item = "F2"
move_down = "n"
toggle_hidden = []
confirm_delete = "d"
rename_clear = "Ctrl+k"
"#,
        )
        .unwrap();
        let loaded = LoadedConfig {
            keybinds,
            ..LoadedConfig::default()
        };
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        // 'n' moves down (remapped move_down)
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        assert_eq!(app.selected_entry().unwrap().name, "beta_dir");

        // '.' is unbound and does nothing
        assert!(!app.show_hidden);
        app.handle_key(KeyEvent::from(KeyCode::Char('.')));
        assert!(!app.show_hidden);

        // 'c' now opens CreateItem instead of cycling theme (while 'T' still cycles theme)
        let theme_before = app.theme_name;
        app.handle_key(KeyEvent::from(KeyCode::Char('T')));
        assert_ne!(app.theme_name, theme_before);
        app.handle_key(KeyEvent::from(KeyCode::Char('c')));
        assert_eq!(app.input_mode, InputMode::CreateItem);
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);

        // 'F2' opens RenameItem and Ctrl+k clears the prefilled input
        app.handle_key(KeyEvent::from(KeyCode::F(2)));
        assert_eq!(app.input_mode, InputMode::RenameItem);
        assert_eq!(app.rename_input, "beta_dir");
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(app.rename_input.is_empty());
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);

        // 'd' confirms permanent delete when remapped
        app.move_selection(1); // main.rs
        assert_eq!(app.selected_entry().unwrap().name, "main.rs");
        app.handle_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::SHIFT));
        assert_eq!(app.input_mode, InputMode::ConfirmDelete);
        app.handle_key(KeyEvent::from(KeyCode::Char('d')));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(!root.join("main.rs").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn async_preview_worker_loads_and_scrolls_and_clears_stale_state() {
        let root = make_test_tree();
        let mut long_code = String::new();
        for idx in 1..=60 {
            long_code.push_str(&format!("let v_{idx} = {idx};\n"));
        }
        fs::write(root.join("long.rs"), long_code).unwrap();

        let args = Args::try_parse_from(["lsi", "--preview", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.set_preview_area(40, 10);

        // Initial selection is alpha_dir
        app.wait_for_preview_for_test(Duration::from_secs(2));
        assert!(!app.preview_in_flight);
        assert!(matches!(app.preview_data, PreviewData::Directory { .. }));

        // Move to long.rs (visible: alpha_dir, beta_dir, long.rs, main.rs)
        app.move_selection(2);
        assert_eq!(app.selected_entry().unwrap().name, "long.rs");
        app.wait_for_preview_for_test(Duration::from_secs(2));
        match &app.preview_data {
            PreviewData::Text {
                lines, truncated, ..
            } => {
                assert!(!truncated);
                assert_eq!(lines.len(), 60);
            }
            other => panic!("expected Text preview for long.rs, got {other:?}"),
        }

        // Scroll preview down and up via 'J' / 'K'
        app.handle_key(KeyEvent::from(KeyCode::Char('J')));
        assert_eq!(app.preview_scroll, 3);
        app.handle_key(KeyEvent::from(KeyCode::Char('K')));
        assert_eq!(app.preview_scroll, 0);

        // Scrolling down clamps cleanly and resets when moving selection
        for _ in 0..30 {
            app.handle_key(KeyEvent::from(KeyCode::Char('J')));
        }
        assert_eq!(app.preview_scroll, 50);
        app.move_selection(1); // main.rs
        assert_eq!(app.preview_scroll, 0);
        app.wait_for_preview_for_test(Duration::from_secs(2));

        // Toggling preview off clears preview_path and preview_data immediately
        app.handle_key(KeyEvent::from(KeyCode::Char('v')));
        assert!(!app.show_preview());
        assert!(app.preview_path.is_none());
        assert!(matches!(app.preview_data, PreviewData::Empty));
        assert_eq!(app.preview_scroll, 0);

        #[cfg(feature = "image-preview")]
        {
            let img: image::ImageBuffer<image::Rgba<u8>, Vec<u8>> =
                image::ImageBuffer::from_pixel(64, 64, image::Rgba([20, 180, 90, 255]));
            img.save(root.join("photo.png")).unwrap();
            app.load_directory(Some("photo.png")).unwrap();
            assert_eq!(app.selected_entry().unwrap().name, "photo.png");

            app.set_preview_area(40, 18);
            app.handle_key(KeyEvent::from(KeyCode::Char('v')));
            assert!(app.show_preview());
            assert!(app.preview_in_flight);
            let req_before = app.preview_req_id;

            // Resizing the pane while an image preview is still in-flight re-dispatches with the new dimensions.
            app.set_preview_area(20, 10);
            assert_eq!(app.preview_req_id, req_before + 1);
            app.wait_for_preview_for_test(Duration::from_secs(2));
            match &app.preview_data {
                PreviewData::Image {
                    protocol,
                    width,
                    height,
                    ..
                } => {
                    assert_eq!((*width, *height), (64, 64));
                    assert!(protocol
                        .needs_placeholder(ratatui::layout::Rect::new(0, 0, 20, 10))
                        .is_none());
                }
                other => panic!("expected Image preview for photo.png, got {other:?}"),
            }

            app.handle_graphics_cleared();
            assert!(matches!(app.preview_data, PreviewData::Empty));
            assert!(app.preview_in_flight);
            app.wait_for_preview_for_test(Duration::from_secs(2));
            assert!(matches!(app.preview_data, PreviewData::Image { .. }));
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn on_exit_precedence_exit_list_and_prepare_list_on_exit_clears_state() {
        let root = make_test_tree();

        // Default on_exit is Keep
        let default_app = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            LoadedConfig::default(),
        )
        .unwrap();
        assert_eq!(default_app.on_exit, ExitBehavior::Keep);

        // Config "clear" applies to q / Q / Esc, while Ctrl+l (exit_list) forces List + cd
        let mut clear_loaded = LoadedConfig::default();
        clear_loaded.config.on_exit = Some(ExitBehavior::Clear);
        let mut clear_app = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            clear_loaded.clone(),
        )
        .unwrap();
        assert_eq!(clear_app.on_exit, ExitBehavior::Clear);
        assert_eq!(
            clear_app.handle_key(KeyEvent::from(KeyCode::Char('q'))),
            AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::Clear,
            }
        );
        assert_eq!(
            clear_app.handle_key(KeyEvent::from(KeyCode::Char('Q'))),
            AppAction::Quit {
                change_dir: false,
                exit_behavior: ExitBehavior::Clear,
            }
        );
        assert_eq!(
            clear_app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL)),
            AppAction::Quit {
                change_dir: true,
                exit_behavior: ExitBehavior::List,
            }
        );

        // --no-list-on-exit overrides config "clear" to Keep
        let override_keep = App::new_with_config(
            Args::try_parse_from(["lsi", "--no-list-on-exit", root.to_str().unwrap()]).unwrap(),
            clear_loaded,
        )
        .unwrap();
        assert_eq!(override_keep.on_exit, ExitBehavior::Keep);

        // --list-on-exit overrides default to List, with borders/footer/preview enabled
        let args = Args::try_parse_from([
            "lsi",
            "--preview",
            "--list-on-exit",
            "-n",
            "8",
            root.to_str().unwrap(),
        ])
        .unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        assert_eq!(app.on_exit, ExitBehavior::List);
        assert!(app.show_preview());
        assert!(app.show_borders);
        assert!(app.show_footer);
        app.wait_for_preview_for_test(Duration::from_secs(2));

        // Populate interactive markers, modal, status, and scroll offset
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        app.pending_delete.push(root.join("main.rs"));
        app.status_message = Some("Temp status".to_string());
        app.input_mode = InputMode::Help;
        *app.table_state.offset_mut() = 3;

        app.prepare_list_on_exit();

        assert!(!app.show_preview());
        assert!(app.preview_path.is_none());
        assert!(matches!(app.preview_data, PreviewData::Empty));
        assert_eq!(app.preview_scroll, 0);
        assert!(!app.preview_in_flight);
        assert!(!app.show_borders);
        assert!(!app.show_footer);
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(app.pending_delete.is_empty());
        assert!(app.status_message.is_none());
        assert!(app.selected_paths.is_empty());
        assert!(app.clipboard.is_none());
        assert_eq!(app.table_state.selected(), None);
        assert_eq!(app.table_state.offset(), 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn selection_cycles_between_first_and_last_entries() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Visible entries: alpha_dir (0), beta_dir (1), main.rs (2)
        assert_eq!(app.visible_entries.len(), 3);
        assert_eq!(app.table_state.selected(), Some(0));
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");

        // Moving up from the first line wraps to the last line ('k' and Up)
        app.handle_key(KeyEvent::from(KeyCode::Char('k')));
        assert_eq!(app.table_state.selected(), Some(2));
        assert_eq!(app.selected_entry().unwrap().name, "main.rs");

        // Moving down from the last line wraps to the first line ('j' and Down)
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        assert_eq!(app.table_state.selected(), Some(0));
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");

        app.handle_key(KeyEvent::from(KeyCode::Up));
        assert_eq!(app.table_state.selected(), Some(2));
        app.handle_key(KeyEvent::from(KeyCode::Down));
        assert_eq!(app.table_state.selected(), Some(0));

        // Mid-list PageDown clamps to the last line first; pressing again at the boundary wraps
        app.move_selection(1); // index 1 (beta_dir)
        assert_eq!(app.table_state.selected(), Some(1));
        app.handle_key(KeyEvent::from(KeyCode::PageDown));
        assert_eq!(app.table_state.selected(), Some(2));
        app.handle_key(KeyEvent::from(KeyCode::PageDown));
        assert_eq!(app.table_state.selected(), Some(0));

        // Mid-list PageUp clamps to the first line first; pressing again at the boundary wraps
        app.move_selection(1); // index 1 (beta_dir)
        assert_eq!(app.table_state.selected(), Some(1));
        app.handle_key(KeyEvent::from(KeyCode::PageUp));
        assert_eq!(app.table_state.selected(), Some(0));
        app.handle_key(KeyEvent::from(KeyCode::PageUp));
        assert_eq!(app.table_state.selected(), Some(2));

        // Space on the last entry toggles selection without wrapping back to row 0
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 1);
        assert_eq!(app.table_state.selected(), Some(2));

        // Single-entry directory stays at index 0 cleanly
        let single_dir = root.join("single_sub");
        fs::create_dir(&single_dir).unwrap();
        fs::write(single_dir.join("only.txt"), "1\n").unwrap();
        let single_args = Args::try_parse_from(["lsi", single_dir.to_str().unwrap()]).unwrap();
        let mut single_app = App::new_with_config(single_args, LoadedConfig::default()).unwrap();
        assert_eq!(single_app.visible_entries.len(), 1);
        single_app.move_selection(-1);
        assert_eq!(single_app.table_state.selected(), Some(0));
        single_app.move_selection(1);
        assert_eq!(single_app.table_state.selected(), Some(0));

        // Empty directory stays None cleanly
        let empty_dir = root.join("empty_sub");
        fs::create_dir(&empty_dir).unwrap();
        let empty_args = Args::try_parse_from(["lsi", empty_dir.to_str().unwrap()]).unwrap();
        let mut empty_app = App::new_with_config(empty_args, LoadedConfig::default()).unwrap();
        assert!(empty_app.visible_entries.is_empty());
        empty_app.move_selection(-1);
        assert_eq!(empty_app.table_state.selected(), None);
        empty_app.move_selection(1);
        assert_eq!(empty_app.table_state.selected(), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn custom_openers_dispatch_open_with_modal_and_multiselect() {
        use crate::config::load_from_dir;

        let root = make_test_tree();
        fs::write(root.join("manual.pdf"), "%PDF-1.4\n").unwrap();
        fs::write(root.join("extra.rs"), "fn extra() {}\n").unwrap();

        let cfg_dir = make_test_tree();
        fs::write(
            cfg_dir.join("config.toml"),
            r#"
[opener]
pdf_view = [
  { run = "zathura %s1", orphan = true, desc = "Zathura" },
  { run = "pdftotext %s1 -", block = true, desc = "PDF Text" },
]
term_edit = [
  { run = "nvim \"$@\"", block = true, desc = "Neovim" },
]

[open]
prepend_rules = [
  { url = "*.pdf", use = ["pdf_view", "open"] },
  { url = "*/", use = ["term_edit", "open"] },
]
"#,
        )
        .unwrap();

        let loaded = load_from_dir(&cfg_dir);
        assert!(loaded.warning.is_none());

        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, loaded).unwrap();

        // Enter on a directory still navigates into it even when a `*/` rule exists
        assert_eq!(app.selected_entry().unwrap().name, "alpha_dir");
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Enter)),
            AppAction::None
        );
        assert_eq!(
            app.current_dir,
            fs::canonicalize(root.join("alpha_dir")).unwrap()
        );
        app.handle_key(KeyEvent::from(KeyCode::Char('h')));

        // Shift+Enter on directory opens "Open with..." modal matching the `*/` rule
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(app.input_mode, InputMode::OpenWith);
        assert_eq!(app.open_with_choices.len(), 2);
        assert_eq!(app.open_with_choices[0].desc(), "Neovim");
        assert_eq!(app.open_with_choices[1], ResolvedOpener::BuiltinSystem);

        // Esc cancels modal cleanly
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(app.open_with_choices.is_empty());

        // Move to manual.pdf and press 'O' -> modal lists Zathura, PDF Text, Open (system)
        let pdf_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "manual.pdf")
            .unwrap();
        app.select_first();
        app.move_selection(pdf_idx as isize);
        app.handle_key(KeyEvent::from(KeyCode::Char('O')));
        assert_eq!(app.input_mode, InputMode::OpenWith);
        assert_eq!(app.open_with_choices.len(), 3);
        assert_eq!(app.open_with_selected, 0);

        // Wrap up to last item, then down to 2nd item (PDF Text), press Enter -> blocking RunOpener
        app.handle_key(KeyEvent::from(KeyCode::Char('k')));
        assert_eq!(app.open_with_selected, 2);
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        assert_eq!(app.open_with_selected, 0);
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        assert_eq!(app.open_with_selected, 1);

        let pdf_path = fs::canonicalize(root.join("manual.pdf")).unwrap();
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Enter)),
            AppAction::RunOpener {
                opener: ResolvedOpener::Command {
                    run: "pdftotext %s1 -".to_string(),
                    block: true,
                    orphan: false,
                    desc: "PDF Text".to_string(),
                },
                paths: vec![pdf_path],
            }
        );
        assert_eq!(app.input_mode, InputMode::Normal);

        // Multi-select extra.rs and main.rs with Space, then press Enter -> BuiltinEdit with both paths
        let extra_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "extra.rs")
            .unwrap();
        let main_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "main.rs")
            .unwrap();
        app.select_first();
        app.move_selection(extra_idx as isize);
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        app.select_first();
        app.move_selection(main_idx as isize);
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 2);

        let extra_path = fs::canonicalize(root.join("extra.rs")).unwrap();
        let main_path = fs::canonicalize(root.join("main.rs")).unwrap();
        assert_eq!(
            app.handle_key(KeyEvent::from(KeyCode::Enter)),
            AppAction::RunOpener {
                opener: ResolvedOpener::BuiltinEdit,
                paths: vec![extra_path, main_path],
            }
        );
        assert!(app.selected_paths.is_empty());

        let _ = fs::remove_dir_all(&cfg_dir);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copy_paths_with_handles_single_multi_empty_dir_and_errors() {
        let root = make_test_tree();
        fs::write(root.join("alpha.txt"), "a\n").unwrap();
        fs::write(root.join("beta.txt"), "b\n").unwrap();
        let empty_dir = root.join("empty_sub");
        fs::create_dir_all(&empty_dir).unwrap();

        let mut app = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            LoadedConfig::default(),
        )
        .unwrap();

        // 1. Single selected file copies its full path
        let alpha_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "alpha.txt")
            .unwrap();
        app.select_first();
        app.move_selection(alpha_idx as isize);
        let mut copied = String::new();
        app.copy_paths_with(|text| {
            copied = text.to_string();
            Ok(())
        });
        let alpha_canon = fs::canonicalize(root.join("alpha.txt")).unwrap();
        let alpha_expected = crate::clipboard::format_path_for_clipboard(&alpha_canon);
        assert_eq!(copied, alpha_expected);
        assert_eq!(
            app.status_message.as_deref(),
            Some(format!("Copied path: {alpha_expected}").as_str())
        );
        let alpha_msg = app.entry_message(&alpha_canon).unwrap();
        assert_eq!(alpha_msg.kind, MessageKind::Success);
        assert_eq!(alpha_msg.text, "✓ path copied");

        // 2. Multi-selected entries copy newline-separated in display order and clear selection
        app.select_first();
        app.move_selection(alpha_idx as isize);
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        let beta_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "beta.txt")
            .unwrap();
        app.select_first();
        app.move_selection(beta_idx as isize);
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert_eq!(app.selected_paths.len(), 2);

        let mut multi_copied = String::new();
        app.copy_paths_with(|text| {
            multi_copied = text.to_string();
            Ok(())
        });
        let beta_canon = fs::canonicalize(root.join("beta.txt")).unwrap();
        let beta_expected = crate::clipboard::format_path_for_clipboard(&beta_canon);
        assert_eq!(multi_copied, format!("{alpha_expected}\n{beta_expected}"));
        assert!(app.selected_paths.is_empty());
        assert_eq!(app.status_message.as_deref(), Some("Copied 2 paths"));
        assert_eq!(app.entry_message(&alpha_canon).unwrap().kind, MessageKind::Success);
        assert_eq!(app.entry_message(&beta_canon).unwrap().text, "✓ path copied");

        // 3. Clipboard failure sets alert message on target row without crashing
        app.select_first();
        app.move_selection(beta_idx as isize);
        app.copy_paths_with(|_| Err("clipboard missing".to_string()));
        assert_eq!(
            app.status_message.as_deref(),
            Some("Clipboard error: clipboard missing")
        );
        assert!(app.entry_message(&alpha_canon).is_none());
        let fail_msg = app.entry_message(&beta_canon).unwrap();
        assert_eq!(fail_msg.kind, MessageKind::Alert);
        assert_eq!(fail_msg.text, "✗ copy failed");

        // 4. Empty directory falls back to copying current_dir with no row message
        let empty_canon = fs::canonicalize(&empty_dir).unwrap();
        let mut empty_app = App::new_with_config(
            Args::try_parse_from(["lsi", empty_canon.to_str().unwrap()]).unwrap(),
            LoadedConfig::default(),
        )
        .unwrap();
        let mut dir_copied = String::new();
        empty_app.copy_paths_with(|text| {
            dir_copied = text.to_string();
            Ok(())
        });
        let dir_expected = crate::clipboard::format_path_for_clipboard(&empty_canon);
        assert_eq!(dir_copied, dir_expected);
        assert!(empty_app.entry_messages.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn entry_messages_prune_expiry_and_clear_on_lifecycle_events() {
        let root = make_test_tree();
        fs::write(root.join("one.txt"), "1\n").unwrap();
        fs::write(root.join("two.txt"), "2\n").unwrap();

        let mut app = App::new_with_config(
            Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap(),
            LoadedConfig::default(),
        )
        .unwrap();

        let one = fs::canonicalize(root.join("one.txt")).unwrap();
        let two = fs::canonicalize(root.join("two.txt")).unwrap();

        // Already-expired message is hidden by entry_message() and pruned cleanly
        app.entry_messages.insert(
            one.clone(),
            EntryMessage {
                kind: MessageKind::Success,
                text: "expired".to_string(),
                expires_at: Some(Instant::now() - Duration::from_secs(1)),
            },
        );
        app.set_entry_message(
            two.clone(),
            MessageKind::Alert,
            "active",
            Some(Duration::from_secs(5)),
        );
        assert!(app.entry_message(&one).is_none());
        assert_eq!(app.entry_message(&two).unwrap().text, "active");
        assert!(app.next_entry_message_expiry().is_some());

        assert!(app.prune_expired_entry_messages());
        assert!(!app.entry_messages.contains_key(&one));
        assert!(app.entry_messages.contains_key(&two));
        assert!(!app.prune_expired_entry_messages());

        // Pruning removed path drops its entry message
        app.prune_paths_from_state(std::slice::from_ref(&two));
        assert!(!app.entry_messages.contains_key(&two));

        // Directory reload clears messages
        app.set_entry_message(one.clone(), MessageKind::Success, "keep", None);
        app.load_directory(None).unwrap();
        assert!(app.entry_messages.is_empty());
        assert!(app.next_entry_message_expiry().is_none());

        // prepare_list_on_exit clears messages
        app.set_entry_message(one, MessageKind::Success, "transient", None);
        app.prepare_list_on_exit();
        assert!(app.entry_messages.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_message_auto_expires_and_yank_cut_omit_footer_message() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        app.set_status_message("Directory refreshed");
        assert_eq!(app.status_message.as_deref(), Some("Directory refreshed"));
        assert!(app.status_message_expires_at.is_some());
        assert!(app.next_status_message_expiry().is_some());
        assert!(!app.prune_expired_status_message());

        // Move deadline into the past and confirm auto-clear
        app.status_message_expires_at = Some(Instant::now() - Duration::from_secs(1));
        assert!(app.prune_expired_status_message());
        assert!(app.status_message.is_none());
        assert!(app.status_message_expires_at.is_none());
        assert!(app.next_status_message_expiry().is_none());

        // Yank ('y') sets clipboard without populating footer status_message
        app.set_status_message("Old message");
        app.handle_key(KeyEvent::from(KeyCode::Char('y')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Copy);
        assert!(app.status_message.is_none());
        assert!(app.status_message_expires_at.is_none());

        // Cut ('x') sets clipboard without populating footer status_message
        app.set_status_message("Old message");
        app.handle_key(KeyEvent::from(KeyCode::Char('x')));
        assert_eq!(app.clipboard.as_ref().unwrap().mode, ClipboardMode::Cut);
        assert!(app.status_message.is_none());
        assert!(app.status_message_expires_at.is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn find_recursive_search_filters_locks_ignores_cancels_and_operates_on_nested_items() {
        let root = std::env::temp_dir().join(format!("lsi_app_find_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sub/deep")).unwrap();
        fs::create_dir_all(root.join("sub/other_dir")).unwrap();
        fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        fs::write(root.join("alpha.txt"), "root").unwrap();
        fs::write(root.join("sub/deep/target_file.rs"), "fn main() {}").unwrap();
        fs::write(root.join("sub/deep/debug.log"), "ignored").unwrap();
        fs::write(root.join("sub/other_dir/inside.txt"), "inside").unwrap();

        let wait_find = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(3);
            while app.find_in_flight && Instant::now() < deadline {
                app.poll_find_results();
                if app.find_in_flight {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            assert!(!app.find_in_flight, "find worker did not finish in time");
        };

        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Launch recursive search with 'f'
        app.handle_key(KeyEvent::from(KeyCode::Char('f')));
        assert_eq!(app.input_mode, InputMode::Find);
        assert!(app.find_active);
        assert!(app.find_respect_gitignore);
        wait_find(&mut app);

        assert!(app
            .find_index
            .iter()
            .any(|se| se.rel_path == "sub/deep/target_file.rs"));
        assert!(!app
            .find_index
            .iter()
            .any(|se| se.rel_path == "sub/deep/debug.log"));

        // Type query to filter matched nested file
        for ch in "target".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        assert_eq!(app.visible_entries.len(), 1);
        assert_eq!(app.visible_entries[0].name, "target_file.rs");
        assert_eq!(
            app.find_rel_dir(&app.visible_entries[0].path),
            Some("sub/deep/")
        );

        // Toggle .gitignore off via Alt+i and verify debug.log is discovered
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::ALT));
        assert!(!app.find_respect_gitignore);
        wait_find(&mut app);
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for ch in "debug.log".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        assert_eq!(app.visible_entries.len(), 1);
        assert_eq!(app.visible_entries[0].name, "debug.log");

        // Enter locks results in Normal mode
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.input_mode, InputMode::Normal);
        assert!(app.find_active);

        // Rename nested matched file in place
        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert_eq!(app.input_mode, InputMode::RenameItem);
        app.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for ch in "renamed_debug.log".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(root.join("sub/deep/renamed_debug.log").exists());
        assert_eq!(app.visible_entries.len(), 1);
        assert_eq!(app.visible_entries[0].name, "renamed_debug.log");
        assert_eq!(
            app.find_rel_dir(&app.visible_entries[0].path),
            Some("sub/deep/")
        );

        // Esc in Normal mode clears active find and restores root directory entries
        let esc_action = app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert!(matches!(esc_action, AppAction::None));
        assert!(!app.find_active);
        assert!(app.visible_entries.iter().any(|e| e.name == "alpha.txt"));

        // Enter on a matched directory navigates into it and exits find
        app.handle_key(KeyEvent::from(KeyCode::Char('f')));
        wait_find(&mut app);
        for ch in "other_dir".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(ch)));
        }
        app.handle_key(KeyEvent::from(KeyCode::Enter)); // lock
        assert!(app.find_active);
        assert_eq!(app.selected_entry().unwrap().name, "other_dir");
        app.handle_key(KeyEvent::from(KeyCode::Enter)); // enter matched directory
        assert!(!app.find_active);
        assert!(app.current_dir.ends_with("other_dir"));
        assert!(app.visible_entries.iter().any(|e| e.name == "inside.txt"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn metadata_pane_toggles_clears_kitty_graphics_and_scrolls() {
        let root = make_test_tree();
        fs::write(root.join("readme.md"), "# Header\nLine 2\n").unwrap();

        let args = Args::try_parse_from(["lsi", "--metadata", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.set_preview_area(40, 3);
        assert_eq!(app.side_pane, SidePane::Metadata);
        assert_eq!(app.desired_inline_height(), app.max_rows);

        // Directory initially selected -> waits for async item_count worker
        app.wait_for_metadata_for_test(Duration::from_secs(2));
        assert!(!app.metadata_in_flight);
        assert!(matches!(app.metadata_data, MetadataData::Entries(_)));

        // Move to readme.md (Tier 1 sync text metadata) and test scrolling
        let readme_idx = app
            .visible_entries
            .iter()
            .position(|e| e.name == "readme.md")
            .unwrap();
        app.select_first();
        app.move_selection(readme_idx as isize);
        assert!(!app.metadata_in_flight);
        app.handle_key(KeyEvent::from(KeyCode::Char('J')));
        assert!(app.preview_scroll > 0);

        // Switch Metadata -> Preview -> Metadata with Kitty graphics enabled -> pending_graphics_clear set
        app.handle_key(KeyEvent::from(KeyCode::Char('v')));
        assert_eq!(app.side_pane, SidePane::Preview);
        assert_eq!(app.preview_scroll, 0);
        assert!(matches!(app.metadata_data, MetadataData::Empty));

        app.uses_kitty_graphics = true;
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        assert_eq!(app.side_pane, SidePane::Metadata);
        assert!(app.take_pending_graphics_clear());

        // Toggling 'm' again closes the metadata pane
        app.handle_key(KeyEvent::from(KeyCode::Char('m')));
        assert_eq!(app.side_pane, SidePane::None);
        assert!(matches!(app.metadata_data, MetadataData::Empty));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn navigating_directories_prunes_stale_selected_paths() {
        let root = make_test_tree();
        let nested = root.join("alpha_dir").join("inner.txt");
        fs::write(&nested, "nested").unwrap();

        let args = Args::try_parse_from(["lsi", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        // Select beta_dir while positioned on alpha_dir, then enter alpha_dir.
        app.move_selection(1);
        let beta_path = root.join("beta_dir");
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert!(app.selected_paths.contains(&beta_path));

        // Navigating into alpha_dir drops selections from the previous directory.
        app.select_first();
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.current_dir, root.join("alpha_dir"));
        assert!(app.selected_paths.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn deleting_entry_refreshes_metadata_pane_for_replacement_selection() {
        let root = make_test_tree();
        let trash_dir = root.join(".test_trash");

        let args = Args::try_parse_from(["lsi", "--metadata", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();
        app.trash_dir_override = Some(trash_dir);

        // Move past the first item to a second directory and trash it.
        app.move_selection(1);
        let removed_name = app.selected_entry().unwrap().name.clone();
        assert_eq!(removed_name, "beta_dir");

        app.handle_key(KeyEvent::from(KeyCode::Delete));
        let current = app.selected_entry().unwrap();
        assert_ne!(current.name, "beta_dir");
        assert_eq!(app.metadata_path.as_ref(), Some(&current.path));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn help_modal_scrolls_and_resets_and_kitty_clears_on_overlay() {
        let root = make_test_tree();
        let args = Args::try_parse_from(["lsi", "--preview", root.to_str().unwrap()]).unwrap();
        let mut app = App::new_with_config(args, LoadedConfig::default()).unwrap();

        #[cfg(feature = "image-preview")]
        {
            if let Some(picker) =
                crate::preview::create_image_picker(ImageProtocol::Halfblocks, false)
            {
                let dyn_img = image::DynamicImage::new_rgba8(2, 2);
                app.preview_data = crate::preview::encode_image_for_pane(
                    dyn_img,
                    2,
                    2,
                    "PNG".to_string(),
                    &picker,
                    (10, 10),
                );
                app.uses_kitty_graphics = true;
            }
        }

        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        assert_eq!(app.input_mode, InputMode::Help);
        #[cfg(feature = "image-preview")]
        if app.uses_kitty_graphics {
            assert!(app.take_pending_graphics_clear());
        }

        app.set_help_scroll_bounds(30, 10);
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        assert_eq!(app.help_scroll, 1);
        app.handle_key(KeyEvent::from(KeyCode::PageDown));
        assert_eq!(app.help_scroll, 10);
        app.handle_key(KeyEvent::from(KeyCode::Char('G')));
        assert_eq!(app.help_scroll, 20);
        app.handle_key(KeyEvent::from(KeyCode::Char('g')));
        assert_eq!(app.help_scroll, 0);

        // Re-opening Help resets scroll position
        app.handle_key(KeyEvent::from(KeyCode::Char('j')));
        assert_eq!(app.help_scroll, 1);
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert_eq!(app.input_mode, InputMode::Normal);
        app.handle_key(KeyEvent::from(KeyCode::Char('?')));
        assert_eq!(app.help_scroll, 0);

        let _ = fs::remove_dir_all(&root);
    }
}
