use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use serde::{Deserialize, Serialize};

use crate::action::{Action, InsertEntry, Motion, VimOperator};
use crate::buffer::{
    PaneBuffer,
    history::Position,
    rope_editor::SelectionKind,
    search::SearchState,
};
use crate::config::{
    self, LoadedConfig,
    settings::{BorderStyle, ClipboardSettings, DiffSettings, EditorSettings, LineNumberStyle, Settings, UiSettings},
    theme::Theme,
};
use crate::diff::{
    CompareMode, DiffAlgorithm, DiffOptions, DiffResult, DiffStats, DisplayMap, DisplayRow, engine,
    merge::{self, MergeDirection},
    merge3::{self, ConflictBlock, MergeChoice},
    patch,
    worker::DiffWorker,
};
use crate::input::{
    keymap::{ChordResolution, KeyContext, KeymapResolver},
    modes::{EditorMode, VimSubMode, parse_ex_command},
};
use crate::io::{
    clipboard::{Clipboard, CopyBackend},
    transform::{self, TransformSpec, TransformTarget},
};
use crate::plugin::{PluginContextSnapshot, PluginEffect, PluginHost, lua_vm::LuaVal};
use crate::syntax::{SyntaxCache, SyntaxLang, SyntaxSpan};
use crate::ui::{
    minimap,
    modals::{
        ActiveModal, ConfirmChoice, ConfirmKind, ConfirmState, FilePickerState, HelpState,
        MenuItem, MenuState, ModalHitboxes, PaletteState, SaveAsState, SaveAsTarget, Toast,
        ToastKind, TransformModalState, help,
    },
    unified_view,
};

const MOUSE_SCROLL_LINES: isize = 3;

/// Identifies one of the split panes (`[A]`/`[LOCAL]`, `[BASE]`/`[MERGED]`, `[B]`/`[REMOTE]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaneId {
    Left,
    Base,
    Right,
}

impl PaneId {
    pub const fn other(self) -> Self {
        match self {
            Self::Left | Self::Base => Self::Right,
            Self::Right => Self::Left,
        }
    }

    pub const fn tag(self) -> &'static str {
        match self {
            Self::Left => "[A]",
            Self::Base => "[MERGED]",
            Self::Right => "[B]",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Base => "base",
            Self::Right => "right",
        }
    }
}

/// Top-level editor input mode selector (used by CLI flags and config).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditorModeKind {
    #[default]
    Vim,
    Standard,
}

/// Visual split layout arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutKind {
    #[default]
    SideBySide,
    TopBottom,
    Unified,
    ThreeWay,
}

impl LayoutKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::SideBySide => "Side-by-Side",
            Self::TopBottom => "Top-Bottom",
            Self::Unified => "Unified",
            Self::ThreeWay => "3-Way Merge",
        }
    }
}

/// Identifies what a single rendered screen row inside a split pane maps to,
/// enabling exact click hit-testing across folded and soft-wrapped rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenRowTarget {
    DocLine {
        line: usize,
        visual_col_offset: usize,
    },
    Fold(usize),
    Filler {
        nearest_line: usize,
    },
    PastEof,
}

/// Recorded screen regions from the latest render pass for accurate mouse hit-testing
/// and cursor-visibility clamping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutRects {
    pub header: Rect,
    pub hamburger: Rect,
    pub panes_area: Rect,
    pub left_pane: Rect,
    pub left_text_area: Rect,
    pub left_row_map: Vec<ScreenRowTarget>,
    pub base_pane: Rect,
    pub base_text_area: Rect,
    pub base_row_map: Vec<ScreenRowTarget>,
    pub right_pane: Rect,
    pub right_text_area: Rect,
    pub right_row_map: Vec<ScreenRowTarget>,
    pub diff_gutter: Rect,
    pub minimap: Rect,
    pub footer: Rect,
    pub modal: ModalHitboxes,
}

impl LayoutRects {
    pub fn contains(rect: Rect, col: u16, row: u16) -> bool {
        rect.width > 0
            && rect.height > 0
            && col >= rect.x
            && col < rect.x.saturating_add(rect.width)
            && row >= rect.y
            && row < rect.y.saturating_add(rect.height)
    }

    pub fn text_area_for(&self, pane: PaneId) -> Rect {
        match pane {
            PaneId::Left => self.left_text_area,
            PaneId::Base => self.base_text_area,
            PaneId::Right => self.right_text_area,
        }
    }

    pub fn set_text_area(&mut self, pane: PaneId, rect: Rect) {
        match pane {
            PaneId::Left => self.left_text_area = rect,
            PaneId::Base => self.base_text_area = rect,
            PaneId::Right => self.right_text_area = rect,
        }
    }

    pub fn row_map_for(&self, pane: PaneId) -> &[ScreenRowTarget] {
        match pane {
            PaneId::Left => &self.left_row_map,
            PaneId::Base => &self.base_row_map,
            PaneId::Right => &self.right_row_map,
        }
    }

    pub fn set_row_map(&mut self, pane: PaneId, map: Vec<ScreenRowTarget>) {
        match pane {
            PaneId::Left => self.left_row_map = map,
            PaneId::Base => self.base_row_map = map,
            PaneId::Right => self.right_row_map = map,
        }
    }
}

/// Transient footer status message (info or error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub text: String,
    pub is_error: bool,
}

/// Tracks multi-key global prefixes such as `Ctrl+w` for pane navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PendingKeyPrefix {
    #[default]
    None,
    CtrlW,
}

/// Initial startup configuration derived from CLI arguments.
#[derive(Debug, Clone, Default)]
pub struct AppConfig {
    pub left_path: Option<PathBuf>,
    pub base_path: Option<PathBuf>,
    pub right_path: Option<PathBuf>,
    pub merge_output_path: Option<PathBuf>,
    pub merge_mode: bool,
    pub stdin_content: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    pub editor_mode: EditorModeKind,
    pub vertical: bool,
    pub ignore_whitespace: bool,
    pub literal: bool,
}

/// Central application state owned by the event loop and read by the UI renderer.
#[derive(Debug)]
pub struct AppState {
    pub active_pane: PaneId,
    pub editor_mode: EditorMode,
    pub layout_kind: LayoutKind,
    pub diff_options: DiffOptions,
    pub diff_result: DiffResult,
    pub diff_stats: DiffStats,
    pub sync_scroll: bool,
    pub shared_scroll_y: usize,
    pub unified_scroll_y: usize,
    pub tab_width: usize,
    pub expand_tabs: bool,
    pub line_numbers: LineNumberStyle,
    pub border_style: BorderStyle,
    pub show_whitespace: bool,
    pub syntax_highlight: bool,
    pub syntax_override: Option<SyntaxLang>,
    pub show_minimap: bool,
    pub show_keyhints: bool,
    pub mouse_enabled: bool,
    pub soft_wrap: bool,
    pub fold_unchanged: bool,
    pub fold_context_lines: usize,
    pub expanded_folds: HashSet<usize>,
    pub split_ratio: u16,
    pub dragging_divider: bool,
    pub dragging_minimap: bool,
    pub search: SearchState,
    pub osc52_fallback: bool,
    pub confirm_quit_dirty: bool,
    pub menu_open: bool,
    pub active_modal: ActiveModal,
    pub toast: Option<Toast>,
    pub should_quit: bool,
    pub exit_code: i32,
    pub needs_redraw: bool,
    pub theme: Theme,
    pub config_dir: PathBuf,
    pub reflex_toml_path: PathBuf,
    pub keymap_resolver: KeymapResolver,
    pub layout_rects: LayoutRects,
    pub left_pane: PaneBuffer,
    pub base_pane: PaneBuffer,
    pub right_pane: PaneBuffer,
    pub merge_base_lines: Vec<String>,
    pub merge_conflicts: Vec<ConflictBlock>,
    pub plugin_host: PluginHost,
    pub pending_prefix: PendingKeyPrefix,
    pub status_message: Option<StatusMessage>,
    pub viewport: (u16, u16),
    pub last_paste_bytes: Option<usize>,
    left_syntax: SyntaxCache,
    base_syntax: SyntaxCache,
    right_syntax: SyntaxCache,
    queued_actions: VecDeque<Action>,
    display_map: DisplayMap,
    diff_worker: DiffWorker,
    diff_generation: u64,
    last_scheduled_key: (u64, u64, u64),
}

impl AppState {
    /// Creates an isolated `AppState` using embedded defaults + `AppConfig` (used by unit tests).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(config: AppConfig) -> Self {
        let mode_override = Some(config.editor_mode);
        Self::from_loaded(config, LoadedConfig::default(), mode_override)
    }

    /// Creates an `AppState` initialized from an XDG `LoadedConfig` with CLI flag overrides.
    pub fn from_loaded(
        config: AppConfig,
        loaded: LoadedConfig,
        cli_mode_override: Option<EditorModeKind>,
    ) -> Self {
        let settings = loaded.settings;
        let mut status_message = None;
        let mut left_pane = load_initial_buffer(
            config.left_path,
            config.stdin_content.as_deref(),
            &mut status_message,
        );
        let mut right_pane = load_initial_buffer(
            config.right_path,
            config.stdin_content.as_deref(),
            &mut status_message,
        );
        let mut base_source_pane = load_initial_buffer(
            config.base_path.clone(),
            None,
            &mut status_message,
        );
        left_pane.editor.set_tab_width(settings.editor.tab_width);
        base_source_pane
            .editor
            .set_tab_width(settings.editor.tab_width);
        right_pane.editor.set_tab_width(settings.editor.tab_width);

        let mut diff_options = settings.diff.to_diff_options();
        if config.ignore_whitespace {
            diff_options.ignore_whitespace = true;
        }
        if config.literal {
            diff_options.compare_mode = CompareMode::Literal;
        }
        let layout_kind = if config.merge_mode {
            LayoutKind::ThreeWay
        } else if config.vertical {
            LayoutKind::TopBottom
        } else {
            settings.ui.layout
        };
        let editor_mode_kind = cli_mode_override.unwrap_or(settings.editor.mode);

        let merge_base_lines = merge3::split_lines_nonempty(&base_source_pane.editor.text());
        let mut base_pane = base_source_pane;
        let mut merge_startup_msg: Option<String> = None;
        if config.merge_mode {
            let (merged_text, summary) = merge3::auto_merge_text(
                &left_pane.editor.text(),
                &base_pane.editor.text(),
                &right_pane.editor.text(),
                &diff_options,
            );
            let output_target = config
                .merge_output_path
                .clone()
                .or(config.base_path.clone());
            base_pane = match output_target {
                Some(out_path) => {
                    let mut pb = PaneBuffer::from_file(out_path).unwrap_or_else(|_| PaneBuffer::new_scratch());
                    pb.editor = crate::buffer::rope_editor::RopeEditor::from_str(&merged_text);
                    pb.editor.set_tab_width(settings.editor.tab_width);
                    pb
                }
                None => {
                    let mut pb = PaneBuffer::new_scratch();
                    pb.editor = crate::buffer::rope_editor::RopeEditor::from_str(&merged_text);
                    pb.editor.set_tab_width(settings.editor.tab_width);
                    pb
                }
            };
            merge_startup_msg = Some(if summary.total_conflicts > 0 {
                format!(
                    "3-Way Merge: {} conflict(s) (Alt+1/2/3/4 to resolve)",
                    summary.total_conflicts
                )
            } else {
                "3-Way Merge: auto-merged cleanly (0 conflicts)".to_string()
            });
        }
        let merge_conflicts = merge3::scan_conflicts(base_pane.rope());
        let initial_active = if config.merge_mode {
            PaneId::Base
        } else {
            PaneId::Left
        };

        let left_rev = left_pane.editor.revision();
        let right_rev = right_pane.editor.revision();
        let diff_result = engine::compute_diff(
            left_pane.rope(),
            right_pane.rope(),
            &diff_options,
            left_rev,
            right_rev,
            0,
        );
        let diff_stats = diff_result.stats;
        let expanded_folds = HashSet::new();
        let display_map = DisplayMap::build(
            &diff_result,
            settings.diff.fold_unchanged,
            settings.diff.fold_context_lines,
            &expanded_folds,
        );

        let startup_toast = if !loaded.warnings.is_empty() {
            let msg = if loaded.warnings.len() == 1 {
                format!("Config: {}", loaded.warnings[0])
            } else {
                format!(
                    "Config ({} warnings): {}",
                    loaded.warnings.len(),
                    loaded.warnings[0]
                )
            };
            Some(Toast::new(msg, ToastKind::Warning))
        } else if let Some(msg) = merge_startup_msg {
            let kind = if merge_conflicts.is_empty() {
                ToastKind::Success
            } else {
                ToastKind::Warning
            };
            Some(Toast::new(msg, kind))
        } else {
            None
        };

        let plugin_host = PluginHost::new(&loaded.config_dir);

        let mut app = Self {
            active_pane: initial_active,
            editor_mode: EditorMode::from_kind(editor_mode_kind),
            layout_kind,
            diff_options,
            diff_result,
            diff_stats,
            sync_scroll: settings.editor.sync_scroll,
            shared_scroll_y: 0,
            unified_scroll_y: 0,
            tab_width: settings.editor.tab_width,
            expand_tabs: settings.editor.expand_tabs,
            line_numbers: settings.editor.line_numbers,
            border_style: settings.ui.border_style,
            show_whitespace: settings.editor.show_whitespace,
            syntax_highlight: settings.editor.syntax_highlight,
            syntax_override: None,
            show_minimap: settings.ui.show_minimap,
            show_keyhints: settings.ui.show_keyhints,
            mouse_enabled: settings.ui.mouse_enabled,
            soft_wrap: settings.editor.soft_wrap,
            fold_unchanged: settings.diff.fold_unchanged,
            fold_context_lines: settings.diff.fold_context_lines,
            expanded_folds,
            split_ratio: 50,
            dragging_divider: false,
            dragging_minimap: false,
            search: SearchState::default(),
            osc52_fallback: settings.clipboard.osc52_fallback,
            confirm_quit_dirty: settings.editor.confirm_quit_dirty,
            menu_open: false,
            active_modal: ActiveModal::None,
            toast: startup_toast,
            should_quit: false,
            exit_code: 0,
            needs_redraw: true,
            theme: loaded.theme,
            config_dir: loaded.config_dir,
            reflex_toml_path: loaded.reflex_toml_path,
            keymap_resolver: KeymapResolver::new(loaded.keymap),
            layout_rects: LayoutRects::default(),
            left_pane,
            base_pane,
            right_pane,
            merge_base_lines,
            merge_conflicts,
            plugin_host,
            pending_prefix: PendingKeyPrefix::None,
            status_message,
            viewport: (0, 0),
            last_paste_bytes: None,
            left_syntax: SyntaxCache::default(),
            base_syntax: SyntaxCache::default(),
            right_syntax: SyntaxCache::default(),
            queued_actions: VecDeque::new(),
            display_map,
            diff_worker: DiffWorker::spawn(),
            diff_generation: 0,
            last_scheduled_key: (left_rev, right_rev, 0),
        };

        // Load optional `<config_dir>/init.lua` plugin script and fire `on_start`.
        app.init_lua_plugins();
        app
    }

    /// Snapshots the current live UI/editor/diff/clipboard toggles into a serializable `Settings`.
    pub fn current_settings(&self) -> Settings {
        Settings {
            editor: EditorSettings {
                mode: self.editor_mode.kind(),
                tab_width: self.tab_width,
                expand_tabs: self.expand_tabs,
                line_numbers: self.line_numbers,
                soft_wrap: self.soft_wrap,
                show_whitespace: self.show_whitespace,
                syntax_highlight: self.syntax_highlight,
                confirm_quit_dirty: self.confirm_quit_dirty,
                sync_scroll: self.sync_scroll,
            },
            diff: DiffSettings {
                compare_mode: self.diff_options.compare_mode,
                algorithm: self.diff_options.algorithm,
                intra_line: self.diff_options.intra_line,
                debounce_ms: self.diff_options.debounce_ms,
                ignore_whitespace: self.diff_options.ignore_whitespace,
                ignore_space_change: self.diff_options.ignore_space_change,
                ignore_case: self.diff_options.ignore_case,
                ignore_blank_lines: self.diff_options.ignore_blank_lines,
                paired_modified: self.diff_options.paired_modified,
                fold_unchanged: self.fold_unchanged,
                fold_context_lines: self.fold_context_lines,
            },
            ui: UiSettings {
                layout: self.layout_kind,
                border_style: self.border_style,
                show_minimap: self.show_minimap,
                show_keyhints: self.show_keyhints,
                mouse_enabled: self.mouse_enabled,
                theme: self.theme.name.clone(),
            },
            clipboard: ClipboardSettings {
                osc52_fallback: self.osc52_fallback,
            },
        }
    }

    pub fn pane(&self, id: PaneId) -> &PaneBuffer {
        match id {
            PaneId::Left => &self.left_pane,
            PaneId::Base => &self.base_pane,
            PaneId::Right => &self.right_pane,
        }
    }

    pub fn pane_mut(&mut self, id: PaneId) -> &mut PaneBuffer {
        match id {
            PaneId::Left => &mut self.left_pane,
            PaneId::Base => &mut self.base_pane,
            PaneId::Right => &mut self.right_pane,
        }
    }

    pub fn active_pane_buf(&self) -> &PaneBuffer {
        self.pane(self.active_pane)
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneBuffer {
        self.pane_mut(self.active_pane)
    }

    pub fn any_dirty(&self) -> bool {
        self.left_pane.is_dirty()
            || self.right_pane.is_dirty()
            || (self.layout_kind == LayoutKind::ThreeWay && self.base_pane.is_dirty())
    }

    /// Refreshes per-pane syntax caches whenever a buffer revision or override changes.
    pub fn refresh_syntax_caches(&mut self) {
        if !self.syntax_highlight {
            return;
        }
        self.left_syntax.ensure_up_to_date(
            self.left_pane.editor.revision(),
            self.left_pane.rope(),
            self.left_pane.path(),
            self.syntax_override,
        );
        self.base_syntax.ensure_up_to_date(
            self.base_pane.editor.revision(),
            self.base_pane.rope(),
            self.base_pane.path(),
            self.syntax_override,
        );
        self.right_syntax.ensure_up_to_date(
            self.right_pane.editor.revision(),
            self.right_pane.rope(),
            self.right_pane.path(),
            self.syntax_override,
        );
    }

    pub fn syntax_spans_for(&self, pane: PaneId, line_idx: usize) -> &[SyntaxSpan] {
        match pane {
            PaneId::Left => self.left_syntax.line_spans(line_idx),
            PaneId::Base => self.base_syntax.line_spans(line_idx),
            PaneId::Right => self.right_syntax.line_spans(line_idx),
        }
    }

    pub fn syntax_lang_for(&self, pane: PaneId) -> SyntaxLang {
        match pane {
            PaneId::Left => self.left_syntax.lang(),
            PaneId::Base => self.base_syntax.lang(),
            PaneId::Right => self.right_syntax.lang(),
        }
    }

    #[allow(dead_code)]
    pub fn editor_mode_kind(&self) -> EditorModeKind {
        self.editor_mode.kind()
    }

    pub fn mode_badge(&self) -> &'static str {
        self.editor_mode.badge()
    }

    pub fn allow_cursor_past_eol(&self) -> bool {
        self.editor_mode.is_insert_like()
    }

    pub fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status_message = Some(StatusMessage {
            text: text.into(),
            is_error,
        });
        self.needs_redraw = true;
    }

    pub fn set_modal(&mut self, modal: ActiveModal) {
        self.menu_open = modal.is_menu();
        self.active_modal = modal;
        self.pending_prefix = PendingKeyPrefix::None;
        self.keymap_resolver.clear_pending();
        self.needs_redraw = true;
    }

    pub fn close_modal(&mut self) {
        if self.active_modal.is_open() || self.menu_open {
            self.active_modal = ActiveModal::None;
            self.menu_open = false;
            self.keymap_resolver.clear_pending();
            self.needs_redraw = true;
        }
    }

    pub fn show_toast(&mut self, message: impl Into<String>, kind: ToastKind) {
        self.toast = Some(Toast::new(message, kind));
        self.needs_redraw = true;
    }

    /// Periodic UI tick called from the event loop to auto-expire transient toasts.
    pub fn tick(&mut self) {
        if self.toast.as_ref().is_some_and(Toast::is_expired) {
            self.toast = None;
            self.needs_redraw = true;
        }
    }

    fn default_working_dir(&self, pane: PaneId) -> PathBuf {
        if let Some(path) = self.pane(pane).path()
            && let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && parent.is_dir()
        {
            return parent.to_path_buf();
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    fn dirty_pane_labels(&self) -> Vec<String> {
        let panes: &[PaneId] = if self.layout_kind == LayoutKind::ThreeWay {
            &[PaneId::Left, PaneId::Base, PaneId::Right]
        } else {
            &[PaneId::Left, PaneId::Right]
        };
        panes
            .iter()
            .copied()
            .filter(|&id| self.pane(id).is_dirty())
            .map(|id| format!("{} {}", id.tag(), self.pane(id).title()))
            .collect()
    }

    fn open_save_as_modal(&mut self, pane: PaneId, then_quit: bool) {
        let base_dir = self.default_working_dir(pane);
        let initial_input = self
            .pane(pane)
            .path()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.set_modal(ActiveModal::SaveAs(SaveAsState::new(
            pane,
            base_dir,
            initial_input,
            then_quit,
        )));
    }

    fn open_file_picker_modal(&mut self) {
        let dir = self.default_working_dir(self.active_pane);
        self.set_modal(ActiveModal::FilePicker(FilePickerState::open(
            self.active_pane,
            dir,
        )));
    }

    /// Cached display-row projection (accounting for optional Unchanged Context Folding `-U3`).
    pub fn display_map(&self) -> &DisplayMap {
        &self.display_map
    }

    fn rebuild_display_map(&mut self) {
        self.display_map = DisplayMap::build(
            &self.diff_result,
            self.fold_unchanged,
            self.fold_context_lines,
            &self.expanded_folds,
        );
        let max_scroll = self.effective_visual_row_count().saturating_sub(1);
        self.shared_scroll_y = self.shared_scroll_y.min(max_scroll);
        self.needs_redraw = true;
    }

    /// Total number of display rows (after folding) including any un-diffed trailing lines
    /// transiently added during the debounce window.
    pub fn effective_visual_row_count(&self) -> usize {
        let base = self.display_map.len();
        let left_tail = self
            .left_pane
            .line_count()
            .saturating_sub(self.diff_result.mapped_line_count(PaneId::Left));
        let right_tail = self
            .right_pane
            .line_count()
            .saturating_sub(self.diff_result.mapped_line_count(PaneId::Right));
        base.saturating_add(left_tail.max(right_tail)).max(1)
    }

    /// Non-blocking drain of background diff results from `DiffWorker`.
    /// Returns `true` if a fresher diff result was installed.
    pub fn poll_diff_results(&mut self) -> bool {
        let Some(result) = self.diff_worker.try_recv_latest() else {
            return false;
        };
        self.apply_diff_result(result);
        true
    }

    /// Synchronously recomputes the diff immediately (used by `:diffupdate` and tests).
    pub fn recompute_diff_now(&mut self) {
        self.diff_worker.cancel_pending();
        let left_rev = self.left_pane.editor.revision();
        let right_rev = self.right_pane.editor.revision();
        let options_gen = self.diff_generation;
        self.last_scheduled_key = (left_rev, right_rev, options_gen);
        let result = engine::compute_diff(
            self.left_pane.rope(),
            self.right_pane.rope(),
            &self.diff_options,
            left_rev,
            right_rev,
            options_gen,
        );
        self.apply_diff_result(result);
    }

    fn apply_diff_result(&mut self, result: DiffResult) {
        if result.options_generation < self.diff_generation {
            return;
        }
        self.diff_stats = result.stats;
        self.diff_result = result;
        self.rebuild_display_map();
        if self.search.has_query() {
            self.recompute_search_matches();
        }
        if self.sync_scroll {
            let max_scroll = self.effective_visual_row_count().saturating_sub(1);
            self.shared_scroll_y = self.shared_scroll_y.min(max_scroll);
            self.ensure_active_cursor_visible();
        }
        self.trigger_lua_hook(
            "on_diff",
            &[
                ("hunks", LuaVal::Number(self.diff_stats.hunks as f64)),
                ("added", LuaVal::Number(self.diff_stats.added as f64)),
                ("removed", LuaVal::Number(self.diff_stats.removed as f64)),
                ("modified", LuaVal::Number(self.diff_stats.modified as f64)),
            ],
        );
        self.refresh_lua_statusline();
        self.needs_redraw = true;
    }

    fn schedule_diff_if_needed(&mut self, immediate: bool) {
        let key = (
            self.left_pane.editor.revision(),
            self.right_pane.editor.revision(),
            self.diff_generation,
        );
        if !immediate && key == self.last_scheduled_key {
            return;
        }
        self.last_scheduled_key = key;
        self.diff_worker.schedule(
            self.left_pane.rope().clone(),
            self.right_pane.rope().clone(),
            key.0,
            key.1,
            self.diff_options,
            key.2,
            immediate,
        );
    }

    pub fn set_sync_scroll(&mut self, enabled: bool) {
        if self.sync_scroll == enabled {
            return;
        }
        if enabled {
            let active_top = self.active_pane_buf().editor.scroll_y();
            let vrow = self
                .diff_result
                .doc_line_to_visual_row(self.active_pane, active_top);
            self.shared_scroll_y = self.display_map.vrow_to_display(vrow);
            self.sync_scroll = true;
            self.ensure_active_cursor_visible();
            self.set_status("Sync scroll: ON", false);
        } else {
            let top_vrow = self.display_map.display_to_vrow(self.shared_scroll_y);
            for id in [PaneId::Left, PaneId::Right] {
                let top_doc = self
                    .diff_result
                    .nearest_doc_line_for_visual_row(id, top_vrow);
                self.pane_mut(id).editor.set_scroll_y(top_doc);
            }
            self.sync_scroll = false;
            self.set_status("Sync scroll: OFF (independent panes)", false);
        }
    }

    pub fn set_diff_algorithm(&mut self, algorithm: DiffAlgorithm) {
        if self.diff_options.algorithm != algorithm {
            self.diff_options.algorithm = algorithm;
            self.diff_generation = self.diff_generation.saturating_add(1);
            self.schedule_diff_if_needed(true);
        }
        self.set_status(format!("Diff algorithm: {}", algorithm.label()), false);
    }

    pub fn set_editor_mode(&mut self, target: EditorModeKind) {
        if self.editor_mode.kind() == target {
            return;
        }
        self.editor_mode = EditorMode::from_kind(target);
        self.pending_prefix = PendingKeyPrefix::None;
        self.keymap_resolver.clear_pending();
        let allow_eol = self.allow_cursor_past_eol();
        for id in [PaneId::Left, PaneId::Base, PaneId::Right] {
            let ed = &mut self.pane_mut(id).editor;
            ed.clear_selection();
            ed.clamp_cursor(allow_eol);
            ed.break_undo_coalescing();
        }
        let label = match target {
            EditorModeKind::Vim => "Switched to VIM mode",
            EditorModeKind::Standard => "Switched to STANDARD mode",
        };
        let mode_str = match target {
            EditorModeKind::Vim => "vim",
            EditorModeKind::Standard => "standard",
        };
        self.trigger_lua_hook("on_mode", &[("mode", LuaVal::Str(mode_str.to_string()))]);
        self.refresh_lua_statusline();
        self.set_status(label, false);
    }

    pub fn toggle_editor_mode(&mut self) {
        let next = match self.editor_mode.kind() {
            EditorModeKind::Vim => EditorModeKind::Standard,
            EditorModeKind::Standard => EditorModeKind::Vim,
        };
        self.set_editor_mode(next);
    }

    fn active_key_context(&self) -> Option<KeyContext> {
        match &self.editor_mode {
            EditorMode::Standard => Some(KeyContext::Standard),
            EditorMode::Vim(state) => match state.sub_mode {
                VimSubMode::Normal => Some(KeyContext::Normal),
                VimSubMode::Insert => Some(KeyContext::Insert),
                VimSubMode::Visual { .. } => Some(KeyContext::Visual),
                VimSubMode::Command => None,
            },
        }
    }

    /// Translate a terminal key event into a typed `Action` using the context-scoped
    /// `keymap.toml` chord engine and active editor mode state machine.
    pub fn map_key_event(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::Noop;
        }

        // Route all keyboard events to the active floating modal first.
        if self.active_modal.is_open() {
            return self.map_modal_key_event(key);
        }

        // Route keyboard events to the live `/` / `Ctrl+F` search bar when focused.
        if self.search.input_active {
            return self.map_search_key_event(key);
        }

        // Complete a pending `Ctrl+w` window-navigation chord.
        if self.pending_prefix == PendingKeyPrefix::CtrlW {
            self.pending_prefix = PendingKeyPrefix::None;
            self.needs_redraw = true;
            return match (key.code, key.modifiers) {
                (KeyCode::Char('h') | KeyCode::Char('H') | KeyCode::Left, _)
                | (KeyCode::Char('k') | KeyCode::Char('K') | KeyCode::Up, _) => {
                    if self.layout_kind == LayoutKind::ThreeWay {
                        let prev = match self.active_pane {
                            PaneId::Right => PaneId::Base,
                            PaneId::Base | PaneId::Left => PaneId::Left,
                        };
                        Action::FocusPane(prev)
                    } else {
                        Action::FocusPane(PaneId::Left)
                    }
                }
                (KeyCode::Char('l') | KeyCode::Char('L') | KeyCode::Right, _)
                | (KeyCode::Char('j') | KeyCode::Char('J') | KeyCode::Down, _) => {
                    if self.layout_kind == LayoutKind::ThreeWay {
                        let next = match self.active_pane {
                            PaneId::Left => PaneId::Base,
                            PaneId::Base | PaneId::Right => PaneId::Right,
                        };
                        Action::FocusPane(next)
                    } else {
                        Action::FocusPane(PaneId::Right)
                    }
                }
                (KeyCode::Char('w') | KeyCode::Char('W'), _) => Action::ToggleFocusPane,
                (KeyCode::Char('q'), m) if m.contains(KeyModifiers::CONTROL) => Action::ForceQuit,
                _ => Action::Noop,
            };
        }

        // Built-in `Ctrl+w` window-navigation prefix (outside Vim Command mode).
        if matches!(key.code, KeyCode::Char('w') | KeyCode::Char('W'))
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
            && !self.editor_mode.is_command_mode()
            && !self.keymap_resolver.has_pending()
        {
            self.pending_prefix = PendingKeyPrefix::CtrlW;
            self.needs_redraw = true;
            return Action::Noop;
        }

        // In Vim Command mode (`:`), keep `[global]` shortcuts working (Ctrl+S/Ctrl+Q)
        // and pass everything else straight to the command-line editor.
        let Some(ctx) = self.active_key_context() else {
            if let ChordResolution::Matched(action) =
                self.keymap_resolver.resolve(KeyContext::Global, key, false)
            {
                return action;
            }
            return self.editor_mode.map_key(key);
        };

        // If Vim already has a pending count/operator (`2d`, `f`, `r`, `g`), allow `[global]`
        // single-key shortcuts (`Ctrl+S`, `Ctrl+Q`) and otherwise let Vim finish its sequence.
        let vim_mid_sequence = self
            .editor_mode
            .vim_state()
            .is_some_and(|v| v.has_pending());
        if vim_mid_sequence && !self.keymap_resolver.has_pending() {
            match self.keymap_resolver.resolve(KeyContext::Global, key, false) {
                ChordResolution::Matched(action) => return action,
                ChordResolution::Pending(_) => {
                    self.needs_redraw = true;
                    return Action::Noop;
                }
                ChordResolution::Unmatched(events) => {
                    return self.replay_to_editor_mode(events);
                }
            }
        }

        // Resolve via the context-scoped `keymap.toml` chord trie (`ctx` + `[global]`).
        match self.keymap_resolver.resolve(ctx, key, true) {
            ChordResolution::Matched(action) => {
                self.needs_redraw = true;
                action
            }
            ChordResolution::Pending(_) => {
                self.needs_redraw = true;
                Action::Noop
            }
            ChordResolution::Unmatched(events) => self.replay_to_editor_mode(events),
        }
    }

    fn replay_to_editor_mode(&mut self, events: Vec<KeyEvent>) -> Action {
        let mut first_action: Option<Action> = None;
        for ev in events {
            let act = self.editor_mode.map_key(ev);
            if !matches!(act, Action::Noop) {
                if first_action.is_none() {
                    first_action = Some(act);
                } else {
                    self.queued_actions.push_back(act);
                }
            }
        }
        self.needs_redraw = true;
        first_action.unwrap_or(Action::Noop)
    }

    fn map_modal_key_event(&mut self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        match &self.active_modal {
            ActiveModal::None => Action::Noop,
            ActiveModal::Menu(_) => {
                if ctrl && matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q')) {
                    return Action::RequestQuit;
                }
                match key.code {
                    KeyCode::Esc | KeyCode::F(2) | KeyCode::Char('q') => Action::Dismiss,
                    KeyCode::Up | KeyCode::Char('k') => Action::MenuMove(-1),
                    KeyCode::Down | KeyCode::Char('j') => Action::MenuMove(1),
                    KeyCode::Char('s') | KeyCode::Char('S') if !ctrl && !alt => Action::SaveConfig,
                    KeyCode::Left | KeyCode::Char('h') => Action::MenuActivateBack,
                    KeyCode::Enter
                    | KeyCode::Char(' ')
                    | KeyCode::Right
                    | KeyCode::Char('l') => Action::MenuActivate,
                    _ => Action::Noop,
                }
            }
            ActiveModal::SaveAs(_) => {
                if ctrl {
                    return match key.code {
                        KeyCode::Char('c') | KeyCode::Char('g') => Action::Dismiss,
                        _ => Action::Noop,
                    };
                }
                if alt {
                    return Action::Noop;
                }
                match key.code {
                    KeyCode::Esc => Action::Dismiss,
                    KeyCode::Enter => Action::SaveAsSubmit,
                    KeyCode::Tab => Action::SaveAsComplete,
                    KeyCode::Backspace => Action::SaveAsBackspace,
                    KeyCode::Delete => Action::SaveAsDelete,
                    KeyCode::Left => Action::SaveAsMoveLeft,
                    KeyCode::Right => Action::SaveAsMoveRight,
                    KeyCode::Home => Action::SaveAsHome,
                    KeyCode::End => Action::SaveAsEnd,
                    KeyCode::Char(c) => Action::SaveAsChar(c),
                    _ => Action::Noop,
                }
            }
            ActiveModal::FilePicker(state) => {
                let query_empty = state.query.is_empty();
                // Check `[picker]` keymap chords first (user-customizable in keymap.toml).
                match self.keymap_resolver.resolve(KeyContext::Picker, key, false) {
                    ChordResolution::Matched(action) => action,
                    ChordResolution::Pending(_) => {
                        self.needs_redraw = true;
                        Action::Noop
                    }
                    ChordResolution::Unmatched(events) => {
                        let Some(ev) = events.into_iter().last() else {
                            return Action::Noop;
                        };
                        let ev_ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
                        let ev_alt = ev.modifiers.contains(KeyModifiers::ALT);
                        if ev_ctrl || ev_alt {
                            return Action::Noop;
                        }
                        match ev.code {
                            KeyCode::Backspace => Action::FilePickerBackspace,
                            KeyCode::Left if query_empty => Action::FilePickerParent,
                            KeyCode::Right if query_empty => Action::FilePickerActivate,
                            KeyCode::Char(c) => Action::FilePickerChar(c),
                            _ => Action::Noop,
                        }
                    }
                }
            }
            ActiveModal::Confirm(state) => {
                if ctrl {
                    return match key.code {
                        KeyCode::Char('q') | KeyCode::Char('Q')
                            if matches!(state.kind, ConfirmKind::QuitDirty) =>
                        {
                            Action::ForceQuit
                        }
                        KeyCode::Char('c') => Action::Dismiss,
                        _ => Action::Noop,
                    };
                }
                if alt {
                    return Action::Noop;
                }
                match key.code {
                    KeyCode::Esc => Action::Dismiss,
                    KeyCode::Left | KeyCode::BackTab | KeyCode::Char('h') => {
                        Action::ConfirmMove(-1)
                    }
                    KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => Action::ConfirmMove(1),
                    KeyCode::Enter | KeyCode::Char(' ') => Action::ConfirmActivate,
                    KeyCode::Char(c) => state
                        .choice_for_shortcut(c)
                        .map(Action::ConfirmChoose)
                        .unwrap_or(Action::Noop),
                    _ => Action::Noop,
                }
            }
            ActiveModal::Palette(_) => {
                if ctrl {
                    return match key.code {
                        KeyCode::Char('c') | KeyCode::Char('p') | KeyCode::Char('P') => {
                            Action::Dismiss
                        }
                        KeyCode::Char('j') | KeyCode::Char('n') => Action::PaletteMove(1),
                        KeyCode::Char('k') => Action::PaletteMove(-1),
                        _ => Action::Noop,
                    };
                }
                if alt {
                    return Action::Noop;
                }
                match key.code {
                    KeyCode::Esc => Action::Dismiss,
                    KeyCode::Enter => Action::PaletteActivate,
                    KeyCode::Up => Action::PaletteMove(-1),
                    KeyCode::Down => Action::PaletteMove(1),
                    KeyCode::PageUp => Action::PaletteMove(-8),
                    KeyCode::PageDown => Action::PaletteMove(8),
                    KeyCode::Backspace => Action::PaletteBackspace,
                    KeyCode::Char(c) => Action::PaletteChar(c),
                    _ => Action::Noop,
                }
            }
            ActiveModal::Help(_) => {
                if ctrl {
                    return match key.code {
                        KeyCode::Char('c') => Action::Dismiss,
                        KeyCode::Char('d') => Action::HelpScroll(8),
                        KeyCode::Char('u') => Action::HelpScroll(-8),
                        _ => Action::Noop,
                    };
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?') | KeyCode::F(1) => {
                        Action::Dismiss
                    }
                    KeyCode::Up | KeyCode::Char('k') => Action::HelpScroll(-1),
                    KeyCode::Down | KeyCode::Char('j') => Action::HelpScroll(1),
                    KeyCode::PageUp => Action::HelpScroll(-10),
                    KeyCode::PageDown | KeyCode::Char(' ') => Action::HelpScroll(10),
                    KeyCode::Home | KeyCode::Char('g') => Action::HelpScroll(-10_000),
                    KeyCode::End | KeyCode::Char('G') => Action::HelpScroll(10_000),
                    _ => Action::Noop,
                }
            }
            ActiveModal::Transform(_) => {
                if ctrl {
                    return match key.code {
                        KeyCode::Char('c') | KeyCode::Char('t') | KeyCode::Char('T') => {
                            Action::Dismiss
                        }
                        KeyCode::Char('j') | KeyCode::Char('n') => Action::TransformMove(1),
                        KeyCode::Char('k') | KeyCode::Char('p') => Action::TransformMove(-1),
                        _ => Action::Noop,
                    };
                }
                if alt {
                    return Action::Noop;
                }
                match key.code {
                    KeyCode::Esc => Action::Dismiss,
                    KeyCode::Enter => Action::TransformActivate,
                    KeyCode::Tab | KeyCode::BackTab => Action::TransformToggleTarget,
                    KeyCode::Up => Action::TransformMove(-1),
                    KeyCode::Down => Action::TransformMove(1),
                    KeyCode::PageUp => Action::TransformMove(-6),
                    KeyCode::PageDown => Action::TransformMove(6),
                    KeyCode::Backspace => Action::TransformBackspace,
                    KeyCode::Char(c) => Action::TransformChar(c),
                    _ => Action::Noop,
                }
            }
        }
    }

    fn map_search_key_event(&self, key: KeyEvent) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        if ctrl {
            return match key.code {
                KeyCode::Char('c') | KeyCode::Char('g') => Action::SearchClear,
                KeyCode::Char('f') | KeyCode::Char('F') => Action::SearchNext,
                KeyCode::Char('n') => Action::SearchNext,
                KeyCode::Char('p') => Action::SearchPrev,
                _ => Action::Noop,
            };
        }
        if alt {
            return match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') => Action::SearchToggleCase,
                KeyCode::Char('s') | KeyCode::Char('S') => Action::SearchToggleScope,
                _ => Action::Noop,
            };
        }

        match key.code {
            KeyCode::Esc => Action::SearchClear,
            KeyCode::Enter if shift => Action::SearchPrev,
            KeyCode::Enter => Action::SearchConfirm,
            KeyCode::Tab => Action::SearchToggleScope,
            KeyCode::Backspace => Action::SearchBackspace,
            KeyCode::Left => Action::SearchMoveLeft,
            KeyCode::Right => Action::SearchMoveRight,
            KeyCode::Home => Action::SearchHome,
            KeyCode::End => Action::SearchEnd,
            KeyCode::F(3) if shift => Action::SearchPrev,
            KeyCode::F(3) => Action::SearchNext,
            KeyCode::Up => Action::SearchPrev,
            KeyCode::Down => Action::SearchNext,
            KeyCode::Char(c) => Action::SearchChar(c),
            _ => Action::Noop,
        }
    }

    /// Translate a terminal mouse event into a typed `Action` using recorded layout hitboxes.
    pub fn map_mouse_event(&self, mouse: MouseEvent) -> Action {
        let col = mouse.column;
        let row = mouse.row;

        // Route mouse clicks & scroll events when a floating modal is open.
        if self.active_modal.is_open() {
            match &self.active_modal {
                ActiveModal::Menu(_) => match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        if LayoutRects::contains(self.layout_rects.hamburger, col, row) {
                            return Action::ToggleMenu;
                        }
                        if let Some(idx) = self.layout_rects.modal.hit_item(col, row) {
                            return Action::MenuClickItem(idx);
                        }
                        if LayoutRects::contains(self.layout_rects.modal.modal_rect, col, row) {
                            return Action::Noop;
                        }
                        // Clicking outside the dropdown falls through so clicking a pane focuses it
                        // and closes the menu in one step.
                    }
                    MouseEventKind::ScrollUp => return Action::MenuMove(-1),
                    MouseEventKind::ScrollDown => return Action::MenuMove(1),
                    _ => return Action::Noop,
                },
                ActiveModal::FilePicker(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = self.layout_rects.modal.hit_item(col, row) {
                                Action::FilePickerClickItem(idx)
                            } else if LayoutRects::contains(
                                self.layout_rects.modal.modal_rect,
                                col,
                                row,
                            ) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        MouseEventKind::ScrollUp => Action::FilePickerMove(-MOUSE_SCROLL_LINES),
                        MouseEventKind::ScrollDown => Action::FilePickerMove(MOUSE_SCROLL_LINES),
                        _ => Action::Noop,
                    };
                }
                ActiveModal::SaveAs(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if LayoutRects::contains(self.layout_rects.modal.modal_rect, col, row) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        _ => Action::Noop,
                    };
                }
                ActiveModal::Confirm(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = self.layout_rects.modal.hit_item(col, row) {
                                Action::ConfirmClickButton(idx)
                            } else if LayoutRects::contains(
                                self.layout_rects.modal.modal_rect,
                                col,
                                row,
                            ) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        _ => Action::Noop,
                    };
                }
                ActiveModal::Palette(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = self.layout_rects.modal.hit_item(col, row) {
                                Action::PaletteClickItem(idx)
                            } else if LayoutRects::contains(
                                self.layout_rects.modal.modal_rect,
                                col,
                                row,
                            ) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        MouseEventKind::ScrollUp => Action::PaletteMove(-MOUSE_SCROLL_LINES),
                        MouseEventKind::ScrollDown => Action::PaletteMove(MOUSE_SCROLL_LINES),
                        _ => Action::Noop,
                    };
                }
                ActiveModal::Help(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if LayoutRects::contains(self.layout_rects.modal.modal_rect, col, row) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        MouseEventKind::ScrollUp => Action::HelpScroll(-MOUSE_SCROLL_LINES),
                        MouseEventKind::ScrollDown => Action::HelpScroll(MOUSE_SCROLL_LINES),
                        _ => Action::Noop,
                    };
                }
                ActiveModal::Transform(_) => {
                    return match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(idx) = self.layout_rects.modal.hit_item(col, row) {
                                Action::TransformClickItem(idx)
                            } else if LayoutRects::contains(
                                self.layout_rects.modal.modal_rect,
                                col,
                                row,
                            ) {
                                Action::Noop
                            } else {
                                Action::Dismiss
                            }
                        }
                        MouseEventKind::ScrollUp => Action::TransformMove(-MOUSE_SCROLL_LINES),
                        MouseEventKind::ScrollDown => Action::TransformMove(MOUSE_SCROLL_LINES),
                        _ => Action::Noop,
                    };
                }
                ActiveModal::None => {}
            }
        }

        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if LayoutRects::contains(self.layout_rects.hamburger, col, row) {
                    return Action::ToggleMenu;
                }
                if LayoutRects::contains(self.layout_rects.minimap, col, row) {
                    return Action::MinimapScrollTo(row);
                }
                if self.layout_kind != LayoutKind::Unified
                    && LayoutRects::contains(self.layout_rects.diff_gutter, col, row)
                {
                    return Action::StartDividerDrag;
                }
                if self.layout_kind == LayoutKind::Unified {
                    return Action::Noop;
                }
                let panes: &[PaneId] = if self.layout_kind == LayoutKind::ThreeWay {
                    &[PaneId::Left, PaneId::Base, PaneId::Right]
                } else {
                    &[PaneId::Left, PaneId::Right]
                };
                for &pane_id in panes {
                    let text_area = self.layout_rects.text_area_for(pane_id);
                    if LayoutRects::contains(text_area, col, row) {
                        let buf = self.pane(pane_id);
                        let rel_row = (row - text_area.y) as usize;
                        let rel_col = (col - text_area.x) as usize;
                        let row_map = self.layout_rects.row_map_for(pane_id);
                        if let Some(&target) = row_map.get(rel_row) {
                            return match target {
                                ScreenRowTarget::Fold(fold_id) => Action::ExpandFold(fold_id),
                                ScreenRowTarget::DocLine {
                                    line,
                                    visual_col_offset,
                                } => Action::ClickPane {
                                    pane: pane_id,
                                    line,
                                    visual_col: visual_col_offset.saturating_add(rel_col),
                                },
                                ScreenRowTarget::Filler { nearest_line } => Action::ClickPane {
                                    pane: pane_id,
                                    line: nearest_line,
                                    visual_col: 0,
                                },
                                ScreenRowTarget::PastEof => Action::FocusPane(pane_id),
                            };
                        }
                        let line = if self.sync_scroll && self.layout_kind != LayoutKind::ThreeWay {
                            let d_idx = self.shared_scroll_y.saturating_add(rel_row);
                            let vrow = self.display_map.display_to_vrow(d_idx);
                            self.diff_result
                                .nearest_doc_line_for_visual_row(pane_id, vrow)
                        } else {
                            buf.editor.scroll_y().saturating_add(rel_row)
                        };
                        let visual_col = buf.editor.scroll_x().saturating_add(rel_col);
                        return Action::ClickPane {
                            pane: pane_id,
                            line,
                            visual_col,
                        };
                    }
                    let pane_rect = match pane_id {
                        PaneId::Left => self.layout_rects.left_pane,
                        PaneId::Base => self.layout_rects.base_pane,
                        PaneId::Right => self.layout_rects.right_pane,
                    };
                    if LayoutRects::contains(pane_rect, col, row) {
                        return Action::FocusPane(pane_id);
                    }
                }
                if self.active_modal.is_menu() {
                    return Action::Dismiss;
                }
                Action::Noop
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.dragging_divider {
                    if let Some(ratio) = self.compute_drag_split_ratio(col, row) {
                        return Action::DragDivider(ratio);
                    }
                    return Action::Noop;
                }
                if self.dragging_minimap {
                    return Action::MinimapScrollTo(row);
                }
                Action::Noop
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if self.dragging_divider || self.dragging_minimap {
                    Action::EndMouseDrag
                } else {
                    Action::Noop
                }
            }
            MouseEventKind::ScrollUp => {
                let target = self.pane_at(col, row).unwrap_or(self.active_pane);
                Action::ScrollPane {
                    pane: target,
                    delta_y: -MOUSE_SCROLL_LINES,
                }
            }
            MouseEventKind::ScrollDown => {
                let target = self.pane_at(col, row).unwrap_or(self.active_pane);
                Action::ScrollPane {
                    pane: target,
                    delta_y: MOUSE_SCROLL_LINES,
                }
            }
            _ => Action::Noop,
        }
    }

    fn compute_drag_split_ratio(&self, col: u16, row: u16) -> Option<u16> {
        let area = self.layout_rects.panes_area;
        match self.layout_kind {
            LayoutKind::SideBySide if area.width > 6 => {
                let rel = col.saturating_sub(area.x) as u32;
                let pct = ((rel * 100) / area.width as u32) as u16;
                Some(pct.clamp(15, 85))
            }
            LayoutKind::TopBottom if area.height > 6 => {
                let rel = row.saturating_sub(area.y) as u32;
                let pct = ((rel * 100) / area.height as u32) as u16;
                Some(pct.clamp(15, 85))
            }
            _ => None,
        }
    }

    fn pane_at(&self, col: u16, row: u16) -> Option<PaneId> {
        if LayoutRects::contains(self.layout_rects.left_pane, col, row) {
            Some(PaneId::Left)
        } else if self.layout_kind == LayoutKind::ThreeWay
            && LayoutRects::contains(self.layout_rects.base_pane, col, row)
        {
            Some(PaneId::Base)
        } else if LayoutRects::contains(self.layout_rects.right_pane, col, row) {
            Some(PaneId::Right)
        } else {
            None
        }
    }

    pub fn ensure_active_cursor_visible_with(&mut self, viewport_height: usize, viewport_width: usize) {
        if viewport_height == 0 || viewport_width == 0 {
            return;
        }
        if self.sync_scroll {
            if !self.soft_wrap {
                self.active_pane_mut()
                    .editor
                    .ensure_horizontal_visible(viewport_width);
            }
            let cursor_line = self.active_pane_buf().editor.cursor().line;
            let vrow = self
                .diff_result
                .doc_line_to_visual_row(self.active_pane, cursor_line);
            let drow = self.display_map.vrow_to_display(vrow);
            if drow < self.shared_scroll_y {
                self.shared_scroll_y = drow;
            } else if drow >= self.shared_scroll_y + viewport_height {
                self.shared_scroll_y = drow + 1 - viewport_height;
            }
            let max_scroll = self
                .effective_visual_row_count()
                .saturating_sub(viewport_height);
            self.shared_scroll_y = self.shared_scroll_y.min(max_scroll);
        } else {
            self.active_pane_mut()
                .editor
                .ensure_cursor_visible(viewport_height, viewport_width);
        }
    }

    fn ensure_active_cursor_visible(&mut self) {
        let text_area = self.layout_rects.text_area_for(self.active_pane);
        self.ensure_active_cursor_visible_with(text_area.height as usize, text_area.width as usize);
    }

    fn page_step(&self) -> usize {
        let h = self.layout_rects.text_area_for(self.active_pane).height as usize;
        if h > 2 { h - 1 } else { 10 }
    }

    /// Central command dispatcher for all state mutations.
    pub fn handle_action(&mut self, action: Action) {
        if matches!(action, Action::Noop) {
            return;
        }

        // Clear any prior transient status message before processing the new action.
        self.status_message = None;

        match action {
            Action::Quit => {
                if self.any_dirty() {
                    self.set_status(
                        "Unsaved changes — use :w to save or :q! / Ctrl+Q to quit",
                        true,
                    );
                } else {
                    self.should_quit = true;
                }
            }
            Action::RequestQuit => {
                if self.confirm_quit_dirty && self.any_dirty() {
                    let dirty = self.dirty_pane_labels();
                    self.set_modal(ActiveModal::Confirm(ConfirmState::quit_dirty(&dirty)));
                } else {
                    self.should_quit = true;
                }
            }
            Action::ForceQuit => {
                self.close_modal();
                self.should_quit = true;
            }
            Action::FocusPane(pane) => {
                self.focus_pane(pane);
            }
            Action::ToggleFocusPane => {
                let next = if self.layout_kind == LayoutKind::ThreeWay {
                    match self.active_pane {
                        PaneId::Left => PaneId::Base,
                        PaneId::Base => PaneId::Right,
                        PaneId::Right => PaneId::Left,
                    }
                } else {
                    self.active_pane.other()
                };
                self.focus_pane(next);
            }
            Action::SwapPanes => {
                std::mem::swap(&mut self.left_pane, &mut self.right_pane);
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.schedule_diff_if_needed(true);
                self.show_toast("Swapped Panes [A ↔ B]", ToastKind::Info);
                self.needs_redraw = true;
            }
            Action::ClickPane {
                pane,
                line,
                visual_col,
            } => {
                self.focus_pane(pane);
                let allow_eol = self.allow_cursor_past_eol();
                let ed = &mut self.active_pane_mut().editor;
                ed.clear_selection();
                ed.set_cursor_visual(line, visual_col, allow_eol);
                if let Some(vim) = self.editor_mode.vim_state_mut()
                    && matches!(vim.sub_mode, VimSubMode::Visual { .. } | VimSubMode::Command)
                {
                    vim.sub_mode = VimSubMode::Normal;
                    vim.reset_pending();
                }
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::ScrollPane { pane, delta_y } => {
                if self.layout_kind == LayoutKind::Unified {
                    self.scroll_unified(delta_y);
                } else if self.sync_scroll {
                    let max_scroll = self.effective_visual_row_count().saturating_sub(1);
                    if delta_y < 0 {
                        self.shared_scroll_y =
                            self.shared_scroll_y.saturating_sub(delta_y.unsigned_abs());
                    } else {
                        self.shared_scroll_y = self
                            .shared_scroll_y
                            .saturating_add(delta_y as usize)
                            .min(max_scroll);
                    }
                } else {
                    self.pane_mut(pane).editor.scroll_vertical(delta_y);
                }
                self.needs_redraw = true;
            }
            Action::ToggleMenu => {
                if self.active_modal.is_menu() {
                    self.close_modal();
                } else {
                    self.set_modal(ActiveModal::Menu(MenuState::default()));
                }
            }
            Action::Dismiss => {
                if self.active_modal.is_open() {
                    self.close_modal();
                } else if self.search.input_active || self.search.has_query() {
                    self.search.clear();
                    self.needs_redraw = true;
                } else {
                    self.pending_prefix = PendingKeyPrefix::None;
                    self.active_pane_mut().editor.clear_selection();
                    if let Some(vim) = self.editor_mode.vim_state_mut() {
                        vim.reset_pending();
                    }
                    self.needs_redraw = true;
                }
            }
            Action::ToggleEditorMode => {
                self.toggle_editor_mode();
            }
            Action::SetEditorMode(kind) => {
                self.set_editor_mode(kind);
            }
            Action::ToggleLayout => {
                let next = match self.layout_kind {
                    LayoutKind::SideBySide => LayoutKind::TopBottom,
                    LayoutKind::TopBottom => LayoutKind::Unified,
                    LayoutKind::Unified => LayoutKind::ThreeWay,
                    LayoutKind::ThreeWay => LayoutKind::SideBySide,
                };
                self.handle_action(Action::SetLayout(next));
            }
            Action::SetLayout(kind) => {
                self.layout_kind = kind;
                if kind == LayoutKind::Unified {
                    self.unified_scroll_y = 0;
                } else if kind == LayoutKind::ThreeWay {
                    if self.base_pane.editor.is_empty()
                        && (!self.left_pane.editor.is_empty() || !self.right_pane.editor.is_empty())
                    {
                        // Initialize 3-way auto-merge from Left/Right when switching interactively.
                        let (merged, _) = merge3::auto_merge_text(
                            &self.left_pane.editor.text(),
                            &self.base_pane.editor.text(),
                            &self.right_pane.editor.text(),
                            &self.diff_options,
                        );
                        self.base_pane.editor.replace_all(&merged);
                    }
                    self.rescan_merge_conflicts();
                } else if self.active_pane == PaneId::Base {
                    self.active_pane = PaneId::Left;
                }
                self.show_toast(
                    format!("Layout: {}", self.layout_kind.label()),
                    ToastKind::Info,
                );
                self.refresh_lua_statusline();
                self.needs_redraw = true;
            }
            Action::ToggleDiffPairing => {
                self.diff_options.paired_modified = !self.diff_options.paired_modified;
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.schedule_diff_if_needed(true);
                let label = if self.diff_options.paired_modified {
                    "Diff style: Git Paired (~)"
                } else {
                    "Diff style: Strict Git (-/+)"
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::ToggleCompareMode => {
                let next = self.diff_options.compare_mode.toggle();
                self.handle_action(Action::SetCompareMode(next));
            }
            Action::SetCompareMode(mode) => {
                self.diff_options.compare_mode = mode;
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.recompute_diff_now();
                let label = match mode {
                    CompareMode::GitDiff => "Compare mode: Git Diff",
                    CompareMode::Literal => "Compare mode: Literal (line-by-line, char-by-char)",
                };
                self.set_status(label, false);
                self.show_toast(label, ToastKind::Info);
            }
            Action::ToggleIgnoreWhitespace => {
                self.diff_options.ignore_whitespace = !self.diff_options.ignore_whitespace;
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.schedule_diff_if_needed(true);
                let label = if self.diff_options.ignore_whitespace {
                    "Ignore whitespace (-w): ON"
                } else {
                    "Ignore whitespace (-w): OFF"
                };
                self.set_status(label, false);
            }
            Action::ToggleIgnoreCase => {
                self.diff_options.ignore_case = !self.diff_options.ignore_case;
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.schedule_diff_if_needed(true);
                let label = if self.diff_options.ignore_case {
                    "Ignore case (-i): ON"
                } else {
                    "Ignore case (-i): OFF"
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::ToggleSyncScroll => {
                self.set_sync_scroll(!self.sync_scroll);
            }
            Action::SetSyncScroll(enabled) => {
                self.set_sync_scroll(enabled);
            }
            Action::ToggleSoftWrap => {
                self.soft_wrap = !self.soft_wrap;
                let label = if self.soft_wrap {
                    "Soft wrap: ON"
                } else {
                    "Soft wrap: OFF"
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::ToggleFoldUnchanged => {
                self.fold_unchanged = !self.fold_unchanged;
                self.expanded_folds.clear();
                self.rebuild_display_map();
                self.ensure_active_cursor_visible();
                let label = if self.fold_unchanged {
                    format!("Fold unchanged (-U{}): ON", self.fold_context_lines)
                } else {
                    "Fold unchanged: OFF".to_string()
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::ExpandFold(fold_id) => {
                if self.expanded_folds.insert(fold_id) {
                    self.rebuild_display_map();
                    self.set_status("Expanded folded region", false);
                }
            }
            Action::ToggleFoldAtCursor => {
                if !self.fold_unchanged {
                    return;
                }
                let cursor_line = self.active_pane_buf().editor.cursor().line;
                let vrow = self
                    .diff_result
                    .doc_line_to_visual_row(self.active_pane, cursor_line);
                if let Some(fold_id) = self.display_map.fold_near_vrow(vrow) {
                    self.expanded_folds.insert(fold_id);
                    self.rebuild_display_map();
                    self.set_status("Expanded unchanged region", false);
                } else if !self.expanded_folds.is_empty() {
                    // Collapse the expanded fold containing `vrow` if any.
                    let before = self.expanded_folds.len();
                    let full_folded = DisplayMap::build(
                        &self.diff_result,
                        true,
                        self.fold_context_lines,
                        &HashSet::new(),
                    );
                    if let Some(fold_id) = full_folded.fold_near_vrow(vrow) {
                        self.expanded_folds.remove(&fold_id);
                    }
                    if self.expanded_folds.len() != before {
                        self.rebuild_display_map();
                        self.set_status("Collapsed unchanged region", false);
                    }
                }
            }
            Action::ExpandAllFolds => {
                if self.fold_unchanged {
                    for row in &self.display_map.rows {
                        if let DisplayRow::Folded { fold_id, .. } = *row {
                            self.expanded_folds.insert(fold_id);
                        }
                    }
                    self.rebuild_display_map();
                    self.show_toast("Expanded all folded regions", ToastKind::Info);
                }
            }
            Action::CollapseAllFolds => {
                self.fold_unchanged = true;
                self.expanded_folds.clear();
                self.rebuild_display_map();
                self.ensure_active_cursor_visible();
                self.show_toast(
                    format!("Collapsed unchanged lines (-U{})", self.fold_context_lines),
                    ToastKind::Info,
                );
            }
            Action::SetDiffAlgorithm(algo) => {
                self.set_diff_algorithm(algo);
            }
            Action::RefreshDiff => {
                self.recompute_diff_now();
                self.set_status("Diff updated", false);
            }

            // --- Configuration, Display & Theme Switching ---
            Action::ThemeNext => {
                self.cycle_theme(1);
            }
            Action::ThemePrev => {
                self.cycle_theme(-1);
            }
            Action::SetTheme(name) => {
                self.apply_named_theme(&name);
            }
            Action::ToggleShowWhitespace => {
                self.show_whitespace = !self.show_whitespace;
                let label = if self.show_whitespace {
                    "Visible whitespace: ON"
                } else {
                    "Visible whitespace: OFF"
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::CycleLineNumbers => {
                self.line_numbers = match self.line_numbers {
                    LineNumberStyle::Absolute => LineNumberStyle::Relative,
                    LineNumberStyle::Relative => LineNumberStyle::None,
                    LineNumberStyle::None => LineNumberStyle::Absolute,
                };
                self.show_toast(
                    format!("Line numbers: {}", self.line_numbers.as_str()),
                    ToastKind::Info,
                );
            }
            Action::CycleBorderStyle => {
                self.border_style = match self.border_style {
                    BorderStyle::Rounded => BorderStyle::Plain,
                    BorderStyle::Plain => BorderStyle::Double,
                    BorderStyle::Double => BorderStyle::Thick,
                    BorderStyle::Thick => BorderStyle::None,
                    BorderStyle::None => BorderStyle::Rounded,
                };
                self.show_toast(
                    format!("Border style: {}", self.border_style.as_str()),
                    ToastKind::Info,
                );
            }
            Action::ToggleMinimap => {
                self.show_minimap = !self.show_minimap;
                let label = if self.show_minimap {
                    "Minimap: ON"
                } else {
                    "Minimap: OFF"
                };
                self.show_toast(label, ToastKind::Info);
            }
            Action::ToggleSyntaxHighlight => {
                self.syntax_highlight = !self.syntax_highlight;
                let label = if self.syntax_highlight {
                    "Syntax highlighting: ON"
                } else {
                    "Syntax highlighting: OFF"
                };
                self.show_toast(label, ToastKind::Info);
                self.needs_redraw = true;
            }
            Action::SetSyntaxLanguage(lang) => {
                self.syntax_override = lang;
                self.syntax_highlight = lang != Some(SyntaxLang::Plain);
                let label = match lang {
                    None => "Syntax: Auto-detect".to_string(),
                    Some(l) => format!("Syntax: {}", l.label()),
                };
                self.show_toast(label, ToastKind::Info);
                self.needs_redraw = true;
            }
            Action::OpenTransformModal => {
                if matches!(self.active_modal, ActiveModal::Transform(_)) {
                    self.close_modal();
                } else {
                    self.set_modal(ActiveModal::Transform(TransformModalState::new()));
                }
            }
            Action::TransformChar(ch) => {
                if let ActiveModal::Transform(ref mut st) = self.active_modal {
                    st.push_char(ch);
                    self.needs_redraw = true;
                }
            }
            Action::TransformBackspace => {
                if let ActiveModal::Transform(ref mut st) = self.active_modal {
                    st.backspace();
                    self.needs_redraw = true;
                }
            }
            Action::TransformMove(delta) => {
                if let ActiveModal::Transform(ref mut st) = self.active_modal {
                    st.move_selection(delta);
                    self.needs_redraw = true;
                }
            }
            Action::TransformToggleTarget => {
                if let ActiveModal::Transform(ref mut st) = self.active_modal {
                    st.toggle_target();
                    self.needs_redraw = true;
                }
            }
            Action::TransformActivate => {
                let picked = if let ActiveModal::Transform(ref st) = self.active_modal {
                    st.resolve_selected_spec(false)
                        .map(|spec| (spec, st.target))
                } else {
                    None
                };
                self.close_modal();
                if let Some((spec, target)) = picked {
                    self.run_pane_transform(&spec, target);
                }
            }
            Action::TransformClickItem(idx) => {
                let mut activate = None;
                if let ActiveModal::Transform(ref mut st) = self.active_modal {
                    if st.selected == idx {
                        activate = st
                            .resolve_selected_spec(true)
                            .map(|spec| (spec, st.target));
                    } else {
                        st.select_index(idx);
                        self.needs_redraw = true;
                    }
                }
                if let Some((spec, target)) = activate {
                    self.close_modal();
                    self.run_pane_transform(&spec, target);
                }
            }
            Action::RunTransform { spec, target } => {
                self.run_pane_transform(&spec, target);
            }
            Action::EvalLua(code) => {
                let snap = self.plugin_snapshot();
                match self.plugin_host.eval_str(&code, &snap) {
                    Ok(effects) => {
                        let had_effects = !effects.is_empty();
                        self.apply_plugin_effects(effects);
                        self.refresh_lua_statusline();
                        if !had_effects {
                            self.set_status("Lua evaluated cleanly", false);
                        }
                    }
                    Err(err) => {
                        let msg = format!("Lua error: {err}");
                        self.set_status(msg.clone(), true);
                        self.show_toast(msg, ToastKind::Error);
                    }
                }
            }
            Action::ReloadLua => {
                let snap = self.plugin_snapshot();
                match self.plugin_host.load_init_lua(&snap) {
                    Ok((true, effects)) => {
                        self.apply_plugin_effects(effects);
                        self.trigger_lua_hook("on_start", &[]);
                        self.refresh_lua_statusline();
                        let count = self.plugin_host.command_list().len();
                        let msg = format!("Reloaded init.lua ({count} custom cmd(s))");
                        self.set_status(msg.clone(), false);
                        self.show_toast(msg, ToastKind::Success);
                    }
                    Ok((false, _)) => {
                        let msg = format!(
                            "No init.lua found at {}",
                            self.plugin_host.init_path().display()
                        );
                        self.set_status(msg.clone(), false);
                        self.show_toast(msg, ToastKind::Info);
                    }
                    Err(err) => {
                        let msg = format!("init.lua error: {err}");
                        self.set_status(msg.clone(), true);
                        self.show_toast(msg, ToastKind::Error);
                    }
                }
            }
            Action::RunLuaCommand { name, arg } => {
                let snap = self.plugin_snapshot();
                match self.plugin_host.run_command(&name, &arg, &snap) {
                    Ok(effects) => {
                        self.apply_plugin_effects(effects);
                        self.refresh_lua_statusline();
                    }
                    Err(err) => {
                        let msg = format!("Lua :{name} error: {err}");
                        self.set_status(msg.clone(), true);
                        self.show_toast(msg, ToastKind::Error);
                    }
                }
            }
            Action::MergeNextConflict => {
                self.jump_to_conflict(true);
            }
            Action::MergePrevConflict => {
                self.jump_to_conflict(false);
            }
            Action::MergeResolveConflict(choice) => {
                self.resolve_merge_conflict(choice);
            }
            Action::AbortMergeQuit => {
                self.close_modal();
                self.exit_code = 1;
                self.should_quit = true;
            }
            Action::SaveConfig => {
                let settings = self.current_settings();
                match config::save_settings(&self.reflex_toml_path, &settings) {
                    Ok(()) => {
                        let msg = format!("Saved settings to {}", self.reflex_toml_path.display());
                        self.set_status(msg.clone(), false);
                        self.show_toast(msg, ToastKind::Success);
                    }
                    Err(err) => {
                        self.set_status(err.clone(), true);
                        self.show_toast(err, ToastKind::Error);
                    }
                }
            }

            // --- Git Hunk Navigation, Merging & Patch Export ---
            Action::DiffNextHunk => {
                self.jump_to_hunk(true);
            }
            Action::DiffPrevHunk => {
                self.jump_to_hunk(false);
            }
            Action::DiffPutHunk => {
                let dir = MergeDirection::put_from(self.active_pane);
                self.merge_hunk_at_cursor(dir);
            }
            Action::DiffObtainHunk => {
                let dir = MergeDirection::obtain_into(self.active_pane);
                self.merge_hunk_at_cursor(dir);
            }
            Action::DiffPushLeftToRight => {
                self.merge_hunk_at_cursor(MergeDirection::LeftToRight);
            }
            Action::DiffPushRightToLeft => {
                self.merge_hunk_at_cursor(MergeDirection::RightToLeft);
            }
            Action::CopyPatch => {
                let patch_text = self.generate_unified_patch();
                if patch_text.is_empty() {
                    self.show_toast("No differences to export", ToastKind::Info);
                } else {
                    let hunks = self.diff_stats.hunks;
                    let label = format!("unified patch ({hunks} hunks)");
                    self.copy_text_to_clipboard(&patch_text, &label);
                }
            }
            Action::OpenExportPatch => {
                let patch_text = self.generate_unified_patch();
                if patch_text.is_empty() {
                    self.show_toast("No differences to export", ToastKind::Info);
                } else {
                    let base_dir = self.default_working_dir(self.active_pane);
                    self.set_modal(ActiveModal::SaveAs(SaveAsState::new_patch(
                        base_dir,
                        "changes.patch".to_string(),
                    )));
                }
            }
            Action::ExportPatchTo(path) => {
                let resolved = crate::io::fs::resolve_path(
                    &path.to_string_lossy(),
                    &self.default_working_dir(self.active_pane),
                );
                self.write_patch_to_path(resolved);
            }

            // --- Search ---
            Action::OpenSearch => {
                self.close_modal();
                self.search.open(self.search.scope);
                self.recompute_search_matches();
                self.needs_redraw = true;
            }
            Action::SearchChar(ch) => {
                self.search.insert_char(ch);
                self.recompute_search_matches();
                if let Some(m) = self.search.current_match() {
                    self.jump_to_search_match(m);
                }
                self.needs_redraw = true;
            }
            Action::SearchBackspace => {
                if !self.search.backspace() && self.search.query.is_empty() {
                    self.search.clear();
                } else {
                    self.recompute_search_matches();
                    if let Some(m) = self.search.current_match() {
                        self.jump_to_search_match(m);
                    }
                }
                self.needs_redraw = true;
            }
            Action::SearchMoveLeft => {
                self.search.move_left();
                self.needs_redraw = true;
            }
            Action::SearchMoveRight => {
                self.search.move_right();
                self.needs_redraw = true;
            }
            Action::SearchHome => {
                self.search.move_home();
                self.needs_redraw = true;
            }
            Action::SearchEnd => {
                self.search.move_end();
                self.needs_redraw = true;
            }
            Action::SearchToggleCase => {
                self.search.case_sensitive = !self.search.case_sensitive;
                self.recompute_search_matches();
                if let Some(m) = self.search.current_match() {
                    self.jump_to_search_match(m);
                }
                self.needs_redraw = true;
            }
            Action::SearchToggleScope => {
                self.search.scope = self.search.scope.toggle();
                self.recompute_search_matches();
                if let Some(m) = self.search.current_match() {
                    self.jump_to_search_match(m);
                }
                self.needs_redraw = true;
            }
            Action::SearchConfirm => {
                self.search.close_input();
                self.recompute_search_matches();
                if let Some(m) = self.search.current_match() {
                    self.jump_to_search_match(m);
                    let idx = self.search.current.map(|i| i + 1).unwrap_or(1);
                    let total = self.search.matches.len();
                    self.set_status(format!("Match {idx}/{total} ({})", m.pane.tag()), false);
                } else if self.search.has_query() {
                    self.set_status(format!("Pattern not found: {}", self.search.query), true);
                }
                self.needs_redraw = true;
            }
            Action::SearchNext => {
                if !self.search.has_query() {
                    self.set_status("No active search — press / or Ctrl+F", false);
                } else {
                    if self.search.matches.is_empty() {
                        self.recompute_search_matches();
                    }
                    if let Some(m) = self.search.step_next() {
                        self.jump_to_search_match(m);
                        let idx = self.search.current.map(|i| i + 1).unwrap_or(1);
                        let total = self.search.matches.len();
                        self.set_status(format!("Match {idx}/{total} ({})", m.pane.tag()), false);
                    } else {
                        self.set_status(format!("Pattern not found: {}", self.search.query), true);
                    }
                }
                self.needs_redraw = true;
            }
            Action::SearchPrev => {
                if !self.search.has_query() {
                    self.set_status("No active search — press / or Ctrl+F", false);
                } else {
                    if self.search.matches.is_empty() {
                        self.recompute_search_matches();
                    }
                    if let Some(m) = self.search.step_prev() {
                        self.jump_to_search_match(m);
                        let idx = self.search.current.map(|i| i + 1).unwrap_or(1);
                        let total = self.search.matches.len();
                        self.set_status(format!("Match {idx}/{total} ({})", m.pane.tag()), false);
                    } else {
                        self.set_status(format!("Pattern not found: {}", self.search.query), true);
                    }
                }
                self.needs_redraw = true;
            }
            Action::SearchClear => {
                self.search.clear();
                self.needs_redraw = true;
            }

            // --- Command Palette & Help ---
            Action::OpenPalette => {
                if matches!(self.active_modal, ActiveModal::Palette(_)) {
                    self.close_modal();
                } else {
                    let themes = Theme::available_names(Some(&self.config_dir));
                    let lua_cmds = self.plugin_host.command_list();
                    self.set_modal(ActiveModal::Palette(PaletteState::new_with_themes_and_lua(
                        &themes, &lua_cmds,
                    )));
                }
            }
            Action::PaletteChar(ch) => {
                if let ActiveModal::Palette(ref mut p) = self.active_modal {
                    p.push_char(ch);
                    self.needs_redraw = true;
                }
            }
            Action::PaletteBackspace => {
                if let ActiveModal::Palette(ref mut p) = self.active_modal {
                    p.backspace();
                    self.needs_redraw = true;
                }
            }
            Action::PaletteMove(delta) => {
                if let ActiveModal::Palette(ref mut p) = self.active_modal {
                    p.move_selection(delta);
                    self.needs_redraw = true;
                }
            }
            Action::PaletteActivate => {
                let action = if let ActiveModal::Palette(ref p) = self.active_modal {
                    p.selected_action()
                } else {
                    None
                };
                self.close_modal();
                if let Some(act) = action {
                    self.handle_action(act);
                }
            }
            Action::PaletteClickItem(idx) => {
                let mut run = false;
                if let ActiveModal::Palette(ref mut p) = self.active_modal {
                    if p.selected == idx {
                        run = true;
                    } else {
                        p.select_index(idx);
                        self.needs_redraw = true;
                    }
                }
                if run {
                    self.handle_action(Action::PaletteActivate);
                }
            }
            Action::ToggleHelp => {
                if matches!(self.active_modal, ActiveModal::Help(_)) {
                    self.close_modal();
                } else {
                    self.set_modal(ActiveModal::Help(HelpState::default()));
                }
            }
            Action::HelpScroll(delta) => {
                let total =
                    help::help_line_count(self.editor_mode.kind(), &self.keymap_resolver.keymap);
                let max_scroll = total.saturating_sub(10);
                if let ActiveModal::Help(ref mut h) = self.active_modal {
                    h.scroll_by(delta, max_scroll);
                    self.needs_redraw = true;
                }
            }

            // --- Divider Drag & Minimap Scrubbing ---
            Action::StartDividerDrag => {
                self.dragging_divider = true;
                self.needs_redraw = true;
            }
            Action::DragDivider(ratio) => {
                self.split_ratio = ratio.clamp(15, 85);
                self.needs_redraw = true;
            }
            Action::ResetSplitRatio => {
                self.split_ratio = 50;
                self.show_toast("Reset split divider (50/50)", ToastKind::Info);
                self.needs_redraw = true;
            }
            Action::MinimapScrollTo(row) => {
                self.dragging_minimap = true;
                let minimap_rect = self.layout_rects.minimap;
                if self.layout_kind == LayoutKind::Unified {
                    let total = unified_view::build_unified_rows(self).len().max(1);
                    let vp = self.layout_rects.left_text_area.height.max(1) as usize;
                    self.unified_scroll_y =
                        minimap::minimap_row_to_scroll(minimap_rect, row, total, vp);
                } else if self.layout_kind == LayoutKind::ThreeWay {
                    let total = self.base_pane.line_count().max(1);
                    let vp = self
                        .layout_rects
                        .text_area_for(PaneId::Base)
                        .height
                        .max(1) as usize;
                    let target = minimap::minimap_row_to_scroll(minimap_rect, row, total, vp);
                    self.base_pane.editor.set_scroll_y(target);
                } else if self.sync_scroll {
                    let total = self.effective_visual_row_count();
                    let vp = self
                        .layout_rects
                        .text_area_for(self.active_pane)
                        .height
                        .max(1) as usize;
                    self.shared_scroll_y =
                        minimap::minimap_row_to_scroll(minimap_rect, row, total, vp);
                } else {
                    let pane = self.active_pane;
                    let total = self.pane(pane).line_count();
                    let vp = self.layout_rects.text_area_for(pane).height.max(1) as usize;
                    let target = minimap::minimap_row_to_scroll(minimap_rect, row, total, vp);
                    self.pane_mut(pane).editor.set_scroll_y(target);
                }
                self.needs_redraw = true;
            }
            Action::EndMouseDrag => {
                self.dragging_divider = false;
                self.dragging_minimap = false;
                self.needs_redraw = true;
            }
            Action::Resize(w, h) => {
                self.viewport = (w, h);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }

            // --- File I/O & Modals ---
            Action::OpenFilePicker => {
                self.open_file_picker_modal();
            }
            Action::OpenSaveAs => {
                self.open_save_as_modal(self.active_pane, false);
            }
            Action::SavePane => {
                self.save_pane_interactive(self.active_pane, false);
            }
            Action::SavePaneAs(path) => {
                let resolved = crate::io::fs::resolve_path(
                    &path.to_string_lossy(),
                    &self.default_working_dir(self.active_pane),
                );
                self.write_pane_to_path(self.active_pane, resolved, false);
            }
            Action::SaveAndQuit { force } => {
                let pane = self.active_pane;
                if self.pane(pane).path().is_none() {
                    self.open_save_as_modal(pane, true);
                } else if self.save_pane_interactive(pane, true) {
                    if force || !self.any_dirty() {
                        self.should_quit = true;
                    } else {
                        self.set_status(
                            "Other pane has unsaved changes — use :wa or :wq!",
                            true,
                        );
                    }
                }
            }
            Action::SaveAll => {
                let mut saved_count = 0usize;
                let mut errors = Vec::new();
                let panes: &[PaneId] = if self.layout_kind == LayoutKind::ThreeWay {
                    &[PaneId::Left, PaneId::Base, PaneId::Right]
                } else {
                    &[PaneId::Left, PaneId::Right]
                };
                for &id in panes {
                    if self.pane(id).path().is_some() {
                        match self.pane_mut(id).save() {
                            Ok(Some(_)) => saved_count += 1,
                            Ok(None) => {}
                            Err(err) => errors.push(format!("{} {err}", id.tag())),
                        }
                    }
                }
                if !errors.is_empty() {
                    let msg = format!("Save errors: {}", errors.join("; "));
                    self.set_status(msg.clone(), true);
                    self.show_toast(msg, ToastKind::Error);
                } else if saved_count == 0 {
                    self.set_status("No file-backed panes to save — use :w <path>", false);
                } else {
                    let msg = format!("Saved {saved_count} file(s)");
                    self.set_status(msg.clone(), false);
                    self.show_toast(msg, ToastKind::Success);
                }
            }
            Action::OpenFile(path) => {
                let resolved = crate::io::fs::resolve_path(
                    &path.to_string_lossy(),
                    &self.default_working_dir(self.active_pane),
                );
                self.load_file_into_pane(self.active_pane, resolved);
            }

            // --- Clipboard ---
            Action::CopySelection => {
                if let Some(sel) = self.active_pane_buf().editor.selected_text() {
                    self.copy_text_to_clipboard(&sel, "selection");
                } else {
                    self.show_toast("Nothing selected (Ctrl+Shift+C copies pane)", ToastKind::Info);
                }
            }
            Action::CutSelection => {
                if let Some(deleted) = self.active_pane_mut().editor.delete_selection() {
                    self.copy_text_to_clipboard(&deleted, "selection");
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                } else {
                    self.show_toast("Nothing selected to cut", ToastKind::Info);
                }
            }
            Action::CopyPaneAll => {
                let pane_id = self.active_pane;
                let text = self.pane(pane_id).editor.text();
                let lines = self.pane(pane_id).line_count();
                let label = format!("Pane {} ({lines} lines)", pane_id.tag());
                self.copy_text_to_clipboard(&text, &label);
            }
            Action::PasteClipboard => match Clipboard::paste() {
                Ok(text) => {
                    self.handle_action(Action::Paste(text));
                }
                Err(err) => {
                    self.show_toast(format!("Clipboard paste failed: {err}"), ToastKind::Error);
                }
            },
            Action::PasteReplacePane => match Clipboard::paste() {
                Ok(text) => {
                    let pane_id = self.active_pane;
                    let allow_eol = self.allow_cursor_past_eol();
                    self.pane_mut(pane_id).editor.replace_all(&text);
                    self.pane_mut(pane_id).editor.clamp_cursor(allow_eol);
                    let lines = self.pane(pane_id).line_count();
                    self.ensure_active_cursor_visible();
                    self.show_toast(
                        format!("Replaced Pane {} ({lines} lines)", pane_id.tag()),
                        ToastKind::Success,
                    );
                    self.needs_redraw = true;
                }
                Err(err) => {
                    self.show_toast(format!("Clipboard paste failed: {err}"), ToastKind::Error);
                }
            },

            // --- Modal Interactions ---
            Action::MenuMove(delta) => {
                if let ActiveModal::Menu(ref mut menu) = self.active_modal {
                    menu.move_selection(delta);
                    self.needs_redraw = true;
                }
            }
            Action::MenuActivate => {
                if let ActiveModal::Menu(menu) = self.active_modal {
                    self.activate_menu_item(menu.selected_item(), 1);
                }
            }
            Action::MenuActivateBack => {
                if let ActiveModal::Menu(menu) = self.active_modal {
                    self.activate_menu_item(menu.selected_item(), -1);
                }
            }
            Action::MenuClickItem(idx) => {
                if let ActiveModal::Menu(ref mut menu) = self.active_modal
                    && idx < MenuItem::ALL.len()
                {
                    menu.selected = idx;
                    let item = menu.selected_item();
                    self.activate_menu_item(item, 1);
                }
            }
            Action::SaveAsChar(ch) => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.insert_char(ch);
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsBackspace => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.backspace();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsDelete => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.delete();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsMoveLeft => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.move_left();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsMoveRight => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.move_right();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsHome => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.move_home();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsEnd => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.move_end();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsComplete => {
                if let ActiveModal::SaveAs(ref mut state) = self.active_modal {
                    state.tab_complete();
                    self.needs_redraw = true;
                }
            }
            Action::SaveAsSubmit => {
                self.submit_save_as();
            }
            Action::FilePickerMove(delta) => {
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    picker.move_selection(delta);
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerChar(ch) => {
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    picker.push_query_char(ch);
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerBackspace => {
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    picker.pop_query_or_go_parent();
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerParent => {
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    picker.go_parent();
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerToggleHidden => {
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    picker.toggle_hidden();
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerActivate => {
                let chosen = if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    let target_pane = picker.target_pane;
                    picker.activate_selected().map(|path| (target_pane, path))
                } else {
                    None
                };
                if let Some((pane, path)) = chosen {
                    self.close_modal();
                    self.load_file_into_pane(pane, path);
                } else {
                    self.needs_redraw = true;
                }
            }
            Action::FilePickerClickItem(idx) => {
                let mut should_activate = false;
                if let ActiveModal::FilePicker(ref mut picker) = self.active_modal {
                    if picker.selected == idx {
                        should_activate = true;
                    } else {
                        picker.select_index(idx);
                        self.needs_redraw = true;
                    }
                }
                if should_activate {
                    self.handle_action(Action::FilePickerActivate);
                }
            }
            Action::ConfirmMove(delta) => {
                if let ActiveModal::Confirm(ref mut state) = self.active_modal {
                    state.move_selection(delta);
                    self.needs_redraw = true;
                }
            }
            Action::ConfirmActivate => {
                let choice = if let ActiveModal::Confirm(ref state) = self.active_modal {
                    Some(state.selected_choice())
                } else {
                    None
                };
                if let Some(choice) = choice {
                    self.resolve_confirm_choice(choice);
                }
            }
            Action::ConfirmChoose(choice) => {
                self.resolve_confirm_choice(choice);
            }
            Action::ConfirmClickButton(idx) => {
                let choice = if let ActiveModal::Confirm(ref mut state) = self.active_modal {
                    state.buttons.get(idx).map(|b| {
                        state.selected = idx;
                        b.choice
                    })
                } else {
                    None
                };
                if let Some(choice) = choice {
                    self.resolve_confirm_choice(choice);
                }
            }

            // --- Bracketed Paste ---
            Action::Paste(text) => {
                self.last_paste_bytes = Some(text.len());
                match &mut self.active_modal {
                    ActiveModal::SaveAs(state) => {
                        state.insert_str(&text);
                        self.needs_redraw = true;
                        return;
                    }
                    ActiveModal::FilePicker(picker) => {
                        for ch in text.chars().filter(|c| *c != '\n' && *c != '\r') {
                            picker.push_query_char(ch);
                        }
                        self.needs_redraw = true;
                        return;
                    }
                    ActiveModal::Palette(p) => {
                        p.insert_str(&text);
                        self.needs_redraw = true;
                        return;
                    }
                    ActiveModal::Transform(t) => {
                        t.insert_str(&text);
                        self.needs_redraw = true;
                        return;
                    }
                    ActiveModal::Menu(_) | ActiveModal::Confirm(_) | ActiveModal::Help(_) => {
                        return;
                    }
                    ActiveModal::None => {}
                }
                if self.search.input_active {
                    self.search.insert_str(&text);
                    self.recompute_search_matches();
                    if let Some(m) = self.search.current_match() {
                        self.jump_to_search_match(m);
                    }
                    self.needs_redraw = true;
                    return;
                }
                if let Some(vim) = self.editor_mode.vim_state_mut()
                    && vim.sub_mode == VimSubMode::Command
                {
                    vim.command_insert_str(&text);
                    self.needs_redraw = true;
                    return;
                }
                let allow_eol = self.allow_cursor_past_eol();
                let ed = &mut self.active_pane_mut().editor;
                ed.insert_paste(&text);
                if !allow_eol {
                    ed.clamp_cursor(false);
                }
                if let Some(vim) = self.editor_mode.vim_state_mut()
                    && matches!(vim.sub_mode, VimSubMode::Visual { .. })
                {
                    vim.sub_mode = VimSubMode::Normal;
                    vim.reset_pending();
                }
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }

            // --- Navigation ---
            Action::Move {
                motion,
                count,
                extend_selection,
            } => {
                if self.layout_kind == LayoutKind::Unified {
                    let page = self.layout_rects.left_text_area.height.max(6) as isize;
                    match motion {
                        Motion::Down => self.scroll_unified(count as isize),
                        Motion::Up => self.scroll_unified(-(count as isize)),
                        Motion::PageDown => self.scroll_unified(page * count as isize),
                        Motion::PageUp => self.scroll_unified(-page * count as isize),
                        Motion::HalfPageDown => {
                            self.scroll_unified((page / 2).max(1) * count as isize)
                        }
                        Motion::HalfPageUp => {
                            self.scroll_unified(-((page / 2).max(1) * count as isize))
                        }
                        Motion::DocStart => self.unified_scroll_y = 0,
                        Motion::DocEnd => self.scroll_unified(100_000),
                        _ => {}
                    }
                    self.needs_redraw = true;
                } else {
                    self.apply_motion(motion, count, extend_selection);
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                }
            }

            // --- Direct Text Editing ---
            Action::InsertChar(ch) => {
                self.active_pane_mut().editor.insert_char(ch);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::InsertNewline => {
                self.active_pane_mut().editor.insert_newline();
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::InsertTab => {
                let expand = self.expand_tabs;
                self.active_pane_mut().editor.insert_tab(expand);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::DeleteBackward => {
                self.active_pane_mut().editor.delete_backward();
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::DeleteForward => {
                self.active_pane_mut().editor.delete_forward();
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::SelectAll => {
                self.active_pane_mut().editor.select_all();
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::Undo => {
                let allow_eol = self.allow_cursor_past_eol();
                let changed = self.active_pane_mut().editor.undo();
                if changed {
                    self.active_pane_mut().editor.clamp_cursor(allow_eol);
                    self.ensure_active_cursor_visible();
                } else {
                    self.set_status("Already at oldest change", false);
                }
                self.needs_redraw = true;
            }
            Action::Redo => {
                let allow_eol = self.allow_cursor_past_eol();
                let changed = self.active_pane_mut().editor.redo();
                if changed {
                    self.active_pane_mut().editor.clamp_cursor(allow_eol);
                    self.ensure_active_cursor_visible();
                } else {
                    self.set_status("Already at newest change", false);
                }
                self.needs_redraw = true;
            }

            // --- Vim Modal Operations ---
            Action::VimEnterInsert(entry) => {
                self.enter_vim_insert(entry);
            }
            Action::VimExitToNormal => {
                self.exit_vim_to_normal();
            }
            Action::VimEnterVisual { linewise } => {
                self.enter_vim_visual(linewise);
            }
            Action::VimEnterCommand => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    vim.sub_mode = VimSubMode::Command;
                    vim.reset_pending();
                    vim.clear_command();
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandChar(ch) => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    vim.command_insert_char(ch);
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandBackspace => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    if vim.command_line.is_empty() {
                        vim.sub_mode = VimSubMode::Normal;
                    } else {
                        vim.command_backspace();
                    }
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandMoveLeft => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    vim.command_cursor = vim.command_cursor.saturating_sub(1);
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandMoveRight => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    let max_pos = vim.command_line.chars().count();
                    vim.command_cursor = (vim.command_cursor + 1).min(max_pos);
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandHome => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    vim.command_cursor = 0;
                    self.needs_redraw = true;
                }
            }
            Action::VimCommandEnd => {
                if let Some(vim) = self.editor_mode.vim_state_mut() {
                    vim.command_cursor = vim.command_line.chars().count();
                    self.needs_redraw = true;
                }
            }
            Action::VimExecuteCommand => {
                let raw_cmd = if let Some(vim) = self.editor_mode.vim_state_mut() {
                    let cmd = vim.command_line.clone();
                    vim.clear_command();
                    vim.sub_mode = VimSubMode::Normal;
                    cmd
                } else {
                    String::new()
                };
                self.needs_redraw = true;
                match parse_ex_command(&raw_cmd) {
                    Ok(cmd_action) => self.handle_action(cmd_action),
                    Err(err_msg) => {
                        // Fall back to user-defined Lua commands (`reflex.command(...)`).
                        let trimmed = raw_cmd.trim().trim_start_matches(':').trim();
                        let mut parts = trimmed.splitn(2, char::is_whitespace);
                        let name = parts.next().unwrap_or("");
                        let arg = parts.next().map(str::trim).unwrap_or("");
                        if !name.is_empty() && self.plugin_host.has_command(name) {
                            self.handle_action(Action::RunLuaCommand {
                                name: name.to_string(),
                                arg: arg.to_string(),
                            });
                        } else {
                            self.set_status(err_msg, true);
                        }
                    }
                }
            }
            Action::VimDeleteCharUnderCursor { count } => {
                let ed = &mut self.active_pane_mut().editor;
                let line_len = ed.line_grapheme_len(ed.cursor().line);
                if ed.cursor().col < line_len {
                    let start = ed.position_to_char_idx(ed.cursor());
                    let end_col = (ed.cursor().col + count).min(line_len);
                    let end = ed.position_to_char_idx(Position::new(ed.cursor().line, end_col));
                    let deleted = ed.delete_char_range(start, end);
                    ed.clamp_cursor(false);
                    self.set_vim_register(deleted, false);
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                }
            }
            Action::VimDeleteCharBeforeCursor { count } => {
                let ed = &mut self.active_pane_mut().editor;
                if ed.cursor().col > 0 {
                    let start_col = ed.cursor().col.saturating_sub(count);
                    let start = ed.position_to_char_idx(Position::new(ed.cursor().line, start_col));
                    let end = ed.position_to_char_idx(ed.cursor());
                    let deleted = ed.delete_char_range(start, end);
                    ed.clamp_cursor(false);
                    self.set_vim_register(deleted, false);
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                }
            }
            Action::VimSubstituteChar { count } => {
                self.handle_action(Action::VimDeleteCharUnderCursor { count });
                self.enter_vim_insert(InsertEntry::AtCursor);
            }
            Action::VimReplaceChar(ch) => {
                if self.active_pane_mut().editor.replace_char_under_cursor(ch) {
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                }
            }
            Action::VimOperatorLines { op, count } => {
                self.apply_vim_operator_lines(op, count);
            }
            Action::VimOperatorMotion { op, motion, count } => {
                self.apply_vim_operator_motion(op, motion, count);
            }
            Action::VimDeleteToEol { enter_insert } => {
                let ed = &mut self.active_pane_mut().editor;
                let line = ed.cursor().line;
                let line_len = ed.line_grapheme_len(line);
                let start = ed.position_to_char_idx(ed.cursor());
                let end = ed.position_to_char_idx(Position::new(line, line_len));
                let deleted = ed.delete_char_range(start, end);
                self.set_vim_register(deleted, false);
                if enter_insert {
                    self.enter_vim_insert(InsertEntry::AtCursor);
                } else {
                    self.active_pane_mut().editor.clamp_cursor(false);
                    self.ensure_active_cursor_visible();
                    self.needs_redraw = true;
                }
            }
            Action::VimVisualOperator(op) => {
                self.apply_vim_visual_operator(op);
            }
            Action::VimPasteRegister { after } => {
                self.apply_vim_paste_register(after);
            }
            Action::VimJoinLines { count } => {
                let ed = &mut self.active_pane_mut().editor;
                for _ in 0..count {
                    if !ed.join_next_line() {
                        break;
                    }
                }
                ed.clamp_cursor(false);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            Action::Noop => {}
        }

        // Automatically trigger a debounced background diff whenever either buffer changed.
        self.schedule_diff_if_needed(false);

        // Keep live 3-way merge conflict list synchronized with `[MERGED]` edits.
        if self.layout_kind == LayoutKind::ThreeWay {
            self.rescan_merge_conflicts();
        }

        // Drain any follow-up actions produced when a non-matching chord prefix replayed.
        while let Some(next_action) = self.queued_actions.pop_front() {
            self.handle_action(next_action);
        }
    }

    fn cycle_theme(&mut self, delta: isize) {
        let names = Theme::available_names(Some(&self.config_dir));
        if names.is_empty() {
            return;
        }
        let cur_idx = names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&self.theme.name))
            .unwrap_or(0) as isize;
        let next_idx = (cur_idx + delta).rem_euclid(names.len() as isize) as usize;
        let next_name = names[next_idx].clone();
        self.apply_named_theme(&next_name);
    }

    fn apply_named_theme(&mut self, name: &str) {
        match Theme::load_by_name(name, Some(&self.config_dir)) {
            Ok(theme) => {
                let applied = theme.name.clone();
                self.theme = theme;
                self.set_status(format!("Theme: {applied}"), false);
                self.show_toast(format!("Theme: {applied}"), ToastKind::Info);
                self.needs_redraw = true;
            }
            Err(err) => {
                self.set_status(err.clone(), true);
                self.show_toast(err, ToastKind::Error);
            }
        }
    }

    fn focus_pane(&mut self, pane: PaneId) {
        if self.active_pane != pane || self.active_modal.is_menu() {
            self.active_pane = pane;
            if self.active_modal.is_menu() {
                self.close_modal();
            }
            self.active_pane_mut().editor.break_undo_coalescing();
            self.needs_redraw = true;
        }
    }

    fn activate_menu_item(&mut self, item: MenuItem, dir: isize) {
        if !item.is_toggle() {
            self.close_modal();
        }
        match item {
            MenuItem::EditorMode => {
                self.toggle_editor_mode();
                let label = match self.editor_mode.kind() {
                    EditorModeKind::Vim => "Editor mode: Vim",
                    EditorModeKind::Standard => "Editor mode: Standard",
                };
                self.show_toast(label, ToastKind::Info);
            }
            MenuItem::CompareMode => self.handle_action(Action::ToggleCompareMode),
            MenuItem::DiffView => {
                if dir < 0 {
                    let prev = match self.layout_kind {
                        LayoutKind::SideBySide => LayoutKind::ThreeWay,
                        LayoutKind::TopBottom => LayoutKind::SideBySide,
                        LayoutKind::Unified => LayoutKind::TopBottom,
                        LayoutKind::ThreeWay => LayoutKind::Unified,
                    };
                    self.handle_action(Action::SetLayout(prev));
                } else {
                    self.handle_action(Action::ToggleLayout);
                }
            }
            MenuItem::DiffStyle => self.handle_action(Action::ToggleDiffPairing),
            MenuItem::IgnoreWhitespace => self.handle_action(Action::ToggleIgnoreWhitespace),
            MenuItem::SyncScroll => self.handle_action(Action::ToggleSyncScroll),
            MenuItem::SoftWrap => self.handle_action(Action::ToggleSoftWrap),
            MenuItem::FoldUnchanged => self.handle_action(Action::ToggleFoldUnchanged),
            MenuItem::SyntaxHighlight => self.handle_action(Action::ToggleSyntaxHighlight),
            MenuItem::Theme => {
                if dir < 0 {
                    self.handle_action(Action::ThemePrev);
                } else {
                    self.handle_action(Action::ThemeNext);
                }
            }
            MenuItem::OpenFile => self.handle_action(Action::OpenFilePicker),
            MenuItem::SavePane => self.handle_action(Action::SavePane),
            MenuItem::SavePaneAs => self.handle_action(Action::OpenSaveAs),
            MenuItem::ExportPatch => self.handle_action(Action::OpenExportPatch),
            MenuItem::TransformPane => self.handle_action(Action::OpenTransformModal),
            MenuItem::CopyPane => self.handle_action(Action::CopyPaneAll),
            MenuItem::PasteReplacePane => self.handle_action(Action::PasteReplacePane),
            MenuItem::SwapPanes => self.handle_action(Action::SwapPanes),
            MenuItem::SaveConfig => self.handle_action(Action::SaveConfig),
            MenuItem::CommandPalette => self.handle_action(Action::OpenPalette),
            MenuItem::Help => self.handle_action(Action::ToggleHelp),
            MenuItem::Quit => self.handle_action(Action::RequestQuit),
        }
    }

    fn jump_to_hunk(&mut self, forward: bool) {
        if self.layout_kind == LayoutKind::ThreeWay {
            self.jump_to_conflict(forward);
            return;
        }
        if self.diff_result.hunks.is_empty() {
            self.set_status("No diff hunks to jump to", false);
            return;
        }

        if self.layout_kind == LayoutKind::Unified {
            if let Some(row) = unified_view::find_unified_hunk_row(self, forward) {
                self.unified_scroll_y = row;
                self.needs_redraw = true;
            }
            return;
        }

        let pane = self.active_pane;
        let cur_line = self.pane(pane).editor.cursor().line;
        let target_hunk = if forward {
            merge::next_hunk(&self.diff_result, pane, cur_line, true)
        } else {
            merge::prev_hunk(&self.diff_result, pane, cur_line, true)
        };

        let Some(hunk) = target_hunk.cloned() else {
            return;
        };

        let line_count = self.pane(pane).line_count();
        let target_line = merge::hunk_jump_line(&hunk, pane, line_count);
        let allow_eol = self.allow_cursor_past_eol();
        self.pane_mut(pane)
            .editor
            .set_cursor(Position::new(target_line, 0), allow_eol);

        if self.sync_scroll {
            let vrow = hunk.visual_range.start;
            let drow = self.display_map.vrow_to_display(vrow);
            let vp_h = self.layout_rects.text_area_for(pane).height as usize;
            if vp_h > 0 {
                let desired = drow.saturating_sub(vp_h / 4);
                let max_scroll = self.effective_visual_row_count().saturating_sub(vp_h);
                self.shared_scroll_y = desired.min(max_scroll);
            } else {
                self.shared_scroll_y = drow;
            }
        }
        self.ensure_active_cursor_visible();
        self.set_status(
            format!(
                "Hunk {}/{} ({})",
                hunk.index + 1,
                self.diff_result.hunks.len(),
                hunk.git_header()
            ),
            false,
        );
        self.needs_redraw = true;
    }

    fn merge_hunk_at_cursor(&mut self, direction: MergeDirection) {
        // Ensure diff matches current buffer revisions before applying line ranges!
        if self.diff_result.left_revision != self.left_pane.editor.revision()
            || self.diff_result.right_revision != self.right_pane.editor.revision()
        {
            self.recompute_diff_now();
        }

        let cur_line = self.active_pane_buf().editor.cursor().line;
        let Some(hunk_idx) = merge::find_hunk_at_line(&self.diff_result, self.active_pane, cur_line)
        else {
            self.show_toast("Cursor is not on a diff hunk", ToastKind::Info);
            return;
        };

        let Some(hunk) = self.diff_result.hunks.get(hunk_idx).cloned() else {
            return;
        };

        let changed = merge::apply_hunk_merge(
            &mut self.left_pane.editor,
            &mut self.right_pane.editor,
            &hunk,
            direction,
        );
        if !changed {
            return;
        }

        let allow_eol = self.allow_cursor_past_eol();
        self.left_pane.editor.clamp_cursor(allow_eol);
        self.right_pane.editor.clamp_cursor(allow_eol);
        self.recompute_diff_now();
        self.ensure_active_cursor_visible();

        let label = format!(
            "Merged hunk {} → {}",
            direction.source_pane().tag(),
            direction.target_pane().tag()
        );
        self.set_status(label.clone(), false);
        self.show_toast(label, ToastKind::Success);
    }

    fn generate_unified_patch(&mut self) -> String {
        if self.diff_result.left_revision != self.left_pane.editor.revision()
            || self.diff_result.right_revision != self.right_pane.editor.revision()
        {
            self.recompute_diff_now();
        }
        patch::format_unified_patch(
            &self.left_pane.title(),
            &self.right_pane.title(),
            self.left_pane.rope(),
            self.right_pane.rope(),
            &self.diff_result,
            self.fold_context_lines,
        )
    }

    fn write_patch_to_path(&mut self, path: PathBuf) -> bool {
        let patch_text = self.generate_unified_patch();
        if patch_text.is_empty() {
            self.show_toast("No differences to export", ToastKind::Info);
            return false;
        }
        match crate::io::fs::atomic_write_str(&path, &patch_text) {
            Ok(_) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                self.set_status(format!("Exported patch to {}", path.display()), false);
                self.show_toast(format!("Exported {name}"), ToastKind::Success);
                true
            }
            Err(err) => {
                let msg = format!("Export patch failed: {err}");
                self.set_status(msg.clone(), true);
                self.show_toast(msg, ToastKind::Error);
                false
            }
        }
    }

    fn recompute_search_matches(&mut self) {
        let cur = self.active_pane_buf().editor.cursor();
        let base_opt = (self.layout_kind == LayoutKind::ThreeWay).then_some(&self.base_pane);
        self.search.recompute_with_base(
            &self.left_pane,
            base_opt,
            &self.right_pane,
            self.active_pane,
            cur.line,
            cur.col,
        );
    }

    fn expand_fold_containing_line(&mut self, pane: PaneId, doc_line: usize) {
        if !self.fold_unchanged {
            return;
        }
        let vrow = self.diff_result.doc_line_to_visual_row(pane, doc_line);
        let d_idx = self.display_map.vrow_to_display(vrow);
        if let Some(DisplayRow::Folded { fold_id, .. }) = self.display_map.get(d_idx)
            && self.expanded_folds.insert(fold_id)
        {
            self.rebuild_display_map();
        }
    }

    fn jump_to_search_match(&mut self, m: crate::buffer::search::SearchMatch) {
        self.active_pane = m.pane;
        self.expand_fold_containing_line(m.pane, m.line);
        let allow_eol = self.allow_cursor_past_eol();
        self.pane_mut(m.pane)
            .editor
            .set_cursor(Position::new(m.line, m.start_col), allow_eol);
        self.ensure_active_cursor_visible();
    }

    fn scroll_unified(&mut self, delta: isize) {
        let total = unified_view::build_unified_rows(self).len();
        let vp_h = self.layout_rects.left_text_area.height.max(1) as usize;
        let max_scroll = total.saturating_sub(vp_h);
        if delta < 0 {
            self.unified_scroll_y = self.unified_scroll_y.saturating_sub(delta.unsigned_abs());
        } else {
            self.unified_scroll_y = self
                .unified_scroll_y
                .saturating_add(delta as usize)
                .min(max_scroll);
        }
    }

    /// Saves `pane` atomically if it is file-backed (checking for external disk modifications
    /// first), or opens the Save As modal if `pane` is a Scratch/Stream buffer.
    fn save_pane_interactive(&mut self, pane: PaneId, then_quit: bool) -> bool {
        let Some(path) = self.pane(pane).path().map(|p| p.to_path_buf()) else {
            self.open_save_as_modal(pane, then_quit);
            return false;
        };

        match self.pane(pane).has_external_disk_change() {
            Ok(true) => {
                self.set_modal(ActiveModal::Confirm(ConfirmState::external_change(
                    pane, path, then_quit,
                )));
                false
            }
            Ok(false) => self.write_pane_to_path(pane, path, then_quit),
            Err(err) => {
                let msg = format!("Could not check {}: {err}", path.display());
                self.set_status(msg.clone(), true);
                self.show_toast(msg, ToastKind::Error);
                false
            }
        }
    }

    fn write_pane_to_path(&mut self, pane: PaneId, path: PathBuf, then_quit: bool) -> bool {
        match self.pane_mut(pane).save_to(path) {
            Ok(saved) => {
                let name = saved
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| saved.display().to_string());
                let lines = self.pane(pane).line_count();
                self.set_status(format!("Saved {}", saved.display()), false);
                self.show_toast(format!("Saved {name}"), ToastKind::Success);
                self.trigger_lua_hook(
                    "on_save",
                    &[
                        ("pane", LuaVal::Str(pane.as_str().to_string())),
                        ("path", LuaVal::Str(saved.display().to_string())),
                        ("lines", LuaVal::Number(lines as f64)),
                    ],
                );
                if then_quit {
                    self.continue_save_and_quit();
                }
                true
            }
            Err(err) => {
                let msg = format!("Save failed: {err}");
                self.set_status(msg.clone(), true);
                self.show_toast(msg, ToastKind::Error);
                false
            }
        }
    }

    fn load_file_into_pane(&mut self, pane: PaneId, path: PathBuf) {
        match self.pane_mut(pane).load_file(path.clone()) {
            Ok(()) => {
                let allow_eol = self.allow_cursor_past_eol();
                self.pane_mut(pane).editor.clamp_cursor(allow_eol);
                self.diff_generation = self.diff_generation.saturating_add(1);
                self.schedule_diff_if_needed(true);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let lines = self.pane(pane).line_count();
                self.set_status(format!("Opened {}", path.display()), false);
                self.show_toast(format!("Opened {name} in {}", pane.tag()), ToastKind::Info);
                self.trigger_lua_hook(
                    "on_open",
                    &[
                        ("pane", LuaVal::Str(pane.as_str().to_string())),
                        ("path", LuaVal::Str(path.display().to_string())),
                        ("lines", LuaVal::Number(lines as f64)),
                    ],
                );
            }
            Err(err) => {
                let msg = format!("Failed to open {}: {err}", path.display());
                self.set_status(msg.clone(), true);
                self.show_toast(msg, ToastKind::Error);
            }
        }
    }

    fn submit_save_as(&mut self) {
        let (target, then_quit, resolved) = {
            let ActiveModal::SaveAs(ref mut state) = self.active_modal else {
                return;
            };
            let Some(resolved) = state.validate_and_resolve() else {
                self.needs_redraw = true;
                return;
            };
            (state.target, state.then_quit, resolved)
        };

        match target {
            SaveAsTarget::Pane(pane) => {
                let same_as_bound = self
                    .pane(pane)
                    .path()
                    .is_some_and(|bound| bound == resolved.as_path());
                if resolved.exists() && !same_as_bound {
                    self.set_modal(ActiveModal::Confirm(ConfirmState::overwrite_file(
                        pane, resolved, then_quit,
                    )));
                    return;
                }
                self.close_modal();
                self.write_pane_to_path(pane, resolved, then_quit);
            }
            SaveAsTarget::Patch => {
                if resolved.exists() {
                    self.set_modal(ActiveModal::Confirm(ConfirmState::overwrite_patch(
                        resolved,
                    )));
                    return;
                }
                self.close_modal();
                self.write_patch_to_path(resolved);
            }
        }
    }

    fn resolve_confirm_choice(&mut self, choice: ConfirmChoice) {
        let kind = match &self.active_modal {
            ActiveModal::Confirm(state) => state.kind.clone(),
            _ => return,
        };
        self.close_modal();

        match (kind, choice) {
            (_, ConfirmChoice::Cancel) => {}
            (ConfirmKind::QuitDirty, ConfirmChoice::DiscardAndQuit) => {
                self.should_quit = true;
            }
            (ConfirmKind::QuitDirty, ConfirmChoice::SaveAndQuit) => {
                self.continue_save_and_quit();
            }
            (
                ConfirmKind::OverwriteFile {
                    pane,
                    path,
                    then_quit,
                },
                ConfirmChoice::Overwrite,
            )
            | (
                ConfirmKind::ExternalChange {
                    pane,
                    path,
                    then_quit,
                },
                ConfirmChoice::Overwrite,
            ) => {
                self.write_pane_to_path(pane, path, then_quit);
            }
            (ConfirmKind::OverwritePatch { path }, ConfirmChoice::Overwrite) => {
                self.write_patch_to_path(path);
            }
            (ConfirmKind::ExternalChange { pane, .. }, ConfirmChoice::Reload) => {
                match self.pane_mut(pane).reload_from_disk() {
                    Ok(reloaded) => {
                        let allow_eol = self.allow_cursor_past_eol();
                        self.pane_mut(pane).editor.clamp_cursor(allow_eol);
                        self.diff_generation = self.diff_generation.saturating_add(1);
                        self.schedule_diff_if_needed(true);
                        let name = reloaded
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| reloaded.display().to_string());
                        self.show_toast(format!("Reloaded {name}"), ToastKind::Info);
                    }
                    Err(err) => {
                        self.show_toast(format!("Reload failed: {err}"), ToastKind::Error);
                    }
                }
            }
            _ => {}
        }
    }

    /// Walks through remaining dirty panes during a Save-and-Quit flow: saves file-backed
    /// panes directly (prompting on external changes), prompts Save As for dirty scratch
    /// panes, and exits once no dirty panes remain.
    fn continue_save_and_quit(&mut self) {
        let panes: &[PaneId] = if self.layout_kind == LayoutKind::ThreeWay {
            &[PaneId::Base, PaneId::Left, PaneId::Right]
        } else {
            &[PaneId::Left, PaneId::Right]
        };
        for &id in panes {
            if self.pane(id).is_dirty() && !self.save_pane_interactive(id, true) {
                return;
            }
        }
        if !self.any_dirty() {
            self.should_quit = true;
        }
    }

    // --- Section 9 Helpers: Transform Pipelines, Lua Plugins & 3-Way Merge ---

    fn run_pane_transform(&mut self, spec: &TransformSpec, target: TransformTarget) {
        let panes: Vec<PaneId> = match target {
            TransformTarget::ActivePane => vec![self.active_pane],
            TransformTarget::BothPanes => vec![PaneId::Left, PaneId::Right],
        };

        let mut results: Vec<(PaneId, String)> = Vec::with_capacity(panes.len());
        for &pane_id in &panes {
            let input = self.pane(pane_id).editor.text();
            match transform::run_transform(spec, &input) {
                Ok(output) => results.push((pane_id, output)),
                Err(err) => {
                    let msg = format!("Transform {} failed: {err}", pane_id.tag());
                    self.set_status(msg.clone(), true);
                    self.show_toast(msg, ToastKind::Error);
                    return;
                }
            }
        }

        let allow_eol = self.allow_cursor_past_eol();
        for (pane_id, output) in results {
            let ed = &mut self.pane_mut(pane_id).editor;
            ed.replace_all(&output);
            ed.clamp_cursor(allow_eol);
        }
        self.diff_generation = self.diff_generation.saturating_add(1);
        self.schedule_diff_if_needed(true);
        self.ensure_active_cursor_visible();
        let msg = format!("Transformed {}: {}", target.label(), spec.display_name());
        self.set_status(msg.clone(), false);
        self.show_toast(msg, ToastKind::Success);
        self.needs_redraw = true;
    }

    fn init_lua_plugins(&mut self) {
        let snap = self.plugin_snapshot();
        match self.plugin_host.load_init_lua(&snap) {
            Ok((true, effects)) => {
                self.apply_plugin_effects(effects);
                self.trigger_lua_hook("on_start", &[]);
                self.refresh_lua_statusline();
            }
            Ok((false, _)) => {}
            Err(err) => {
                self.show_toast(format!("init.lua: {err}"), ToastKind::Warning);
            }
        }
    }

    fn plugin_snapshot(&self) -> PluginContextSnapshot {
        PluginContextSnapshot {
            active_pane: self.active_pane.as_str().to_string(),
            mode: self.mode_badge().to_ascii_lowercase(),
            layout: self.layout_kind.label().to_string(),
            theme: self.theme.name.clone(),
            left_title: self.left_pane.title(),
            right_title: self.right_pane.title(),
            base_title: self.base_pane.title(),
            left_text: self.left_pane.editor.text(),
            right_text: self.right_pane.editor.text(),
            base_text: self.base_pane.editor.text(),
            hunks: self.diff_stats.hunks,
            added: self.diff_stats.added,
            removed: self.diff_stats.removed,
            modified: self.diff_stats.modified,
            merge_mode: self.layout_kind == LayoutKind::ThreeWay,
            conflicts: self.merge_conflicts.len(),
        }
    }

    fn apply_plugin_effects(&mut self, effects: Vec<PluginEffect>) {
        let allow_eol = self.allow_cursor_past_eol();
        for effect in effects {
            match effect {
                PluginEffect::Notify { message, kind } => {
                    self.set_status(message.clone(), kind == ToastKind::Error);
                    self.show_toast(message, kind);
                }
                PluginEffect::DispatchAction(action) => {
                    self.queued_actions.push_back(action);
                }
                PluginEffect::SetOption { key, value } => {
                    let v_bool = matches!(
                        value.trim().to_ascii_lowercase().as_str(),
                        "true" | "1" | "on" | "yes"
                    );
                    match key.trim().to_ascii_lowercase().as_str() {
                        "theme" => self.apply_named_theme(&value),
                        "soft_wrap" | "wrap" => {
                            self.soft_wrap = v_bool;
                            self.needs_redraw = true;
                        }
                        "syntax_highlight" | "syntax" => {
                            self.syntax_highlight = v_bool;
                            self.needs_redraw = true;
                        }
                        "ignore_whitespace" => {
                            self.diff_options.ignore_whitespace = v_bool;
                            self.diff_generation = self.diff_generation.saturating_add(1);
                            self.schedule_diff_if_needed(true);
                        }
                        "compare_mode" => {
                            let target = match value.trim().to_ascii_lowercase().as_str() {
                                "literal" | "lit" | "exact" => CompareMode::Literal,
                                _ => CompareMode::GitDiff,
                            };
                            self.diff_options.compare_mode = target;
                            self.diff_generation = self.diff_generation.saturating_add(1);
                            self.recompute_diff_now();
                        }
                        "ignore_case" => {
                            self.diff_options.ignore_case = v_bool;
                            self.diff_generation = self.diff_generation.saturating_add(1);
                            self.schedule_diff_if_needed(true);
                        }
                        "sync_scroll" => self.set_sync_scroll(v_bool),
                        "show_minimap" | "minimap" => {
                            self.show_minimap = v_bool;
                            self.needs_redraw = true;
                        }
                        "fold_unchanged" | "fold" => {
                            self.fold_unchanged = v_bool;
                            self.expanded_folds.clear();
                            self.rebuild_display_map();
                        }
                        "mode" => match value.trim().to_ascii_lowercase().as_str() {
                            "vim" => self.set_editor_mode(EditorModeKind::Vim),
                            "standard" | "std" => self.set_editor_mode(EditorModeKind::Standard),
                            _ => {}
                        },
                        "layout" => match value.trim().to_ascii_lowercase().as_str() {
                            "side" | "side_by_side" => self.layout_kind = LayoutKind::SideBySide,
                            "vertical" | "top_bottom" => self.layout_kind = LayoutKind::TopBottom,
                            "unified" => self.layout_kind = LayoutKind::Unified,
                            "merge" | "three_way" | "3way" => {
                                self.layout_kind = LayoutKind::ThreeWay;
                                self.rescan_merge_conflicts();
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                }
                PluginEffect::SetPaneText { pane, text } => {
                    let target = match pane.as_str() {
                        "left" | "a" | "local" => PaneId::Left,
                        "right" | "b" | "remote" => PaneId::Right,
                        "base" | "merged" | "center" => PaneId::Base,
                        _ => self.active_pane,
                    };
                    let ed = &mut self.pane_mut(target).editor;
                    ed.replace_all(&text);
                    ed.clamp_cursor(allow_eol);
                    self.diff_generation = self.diff_generation.saturating_add(1);
                    self.schedule_diff_if_needed(true);
                    self.needs_redraw = true;
                }
            }
        }
    }

    fn trigger_lua_hook(&mut self, event: &str, ctx: &[(&str, LuaVal)]) {
        if !self.plugin_host.is_loaded() {
            return;
        }
        let snap = self.plugin_snapshot();
        let (effects, errors) = self.plugin_host.trigger_hook(event, ctx, &snap);
        self.apply_plugin_effects(effects);
        if let Some(err) = errors.first() {
            self.show_toast(err.clone(), ToastKind::Warning);
        }
    }

    fn refresh_lua_statusline(&mut self) {
        if !self.plugin_host.has_statusline_widgets() {
            return;
        }
        let snap = self.plugin_snapshot();
        self.plugin_host.refresh_statusline(&snap);
    }

    fn rescan_merge_conflicts(&mut self) {
        self.merge_conflicts = merge3::scan_conflicts(self.base_pane.rope());
    }

    fn jump_to_conflict(&mut self, forward: bool) {
        self.rescan_merge_conflicts();
        if self.merge_conflicts.is_empty() {
            self.show_toast("✓ No unresolved conflicts remaining", ToastKind::Success);
            return;
        }
        self.active_pane = PaneId::Base;
        let cur_line = self.base_pane.editor.cursor().line;
        if let Some(block) = merge3::step_conflict(&self.merge_conflicts, cur_line, forward).cloned()
        {
            let allow_eol = self.allow_cursor_past_eol();
            self.base_pane
                .editor
                .set_cursor(Position::new(block.start_line, 0), allow_eol);
            let vp_h = self.layout_rects.text_area_for(PaneId::Base).height as usize;
            let vp_w = self.layout_rects.text_area_for(PaneId::Base).width as usize;
            if vp_h > 0 && vp_w > 0 {
                self.base_pane.editor.ensure_cursor_visible(vp_h, vp_w);
            }
            self.set_status(
                format!(
                    "Conflict {}/{} (lines {}–{})",
                    block.index + 1,
                    self.merge_conflicts.len(),
                    block.start_line + 1,
                    block.end_line + 1
                ),
                false,
            );
            self.needs_redraw = true;
        }
    }

    fn resolve_merge_conflict(&mut self, choice: MergeChoice) {
        self.rescan_merge_conflicts();
        if self.merge_conflicts.is_empty() {
            self.show_toast("No conflict blocks to resolve", ToastKind::Info);
            return;
        }
        self.active_pane = PaneId::Base;
        let cur_line = self.base_pane.editor.cursor().line;
        let target_block = merge3::find_conflict_at_line(&self.merge_conflicts, cur_line)
            .cloned()
            .or_else(|| self.merge_conflicts.first().cloned());

        let Some(block) = target_block else {
            return;
        };

        if merge3::resolve_conflict_in_editor(&mut self.base_pane.editor, &block, choice) {
            let allow_eol = self.allow_cursor_past_eol();
            self.base_pane.editor.clamp_cursor(allow_eol);
            self.rescan_merge_conflicts();
            self.refresh_lua_statusline();
            let remaining = self.merge_conflicts.len();
            let msg = if remaining == 0 {
                format!("Resolved with {} — ✓ All conflicts resolved!", choice.label())
            } else {
                format!(
                    "Resolved with {} ({remaining} conflict(s) remaining)",
                    choice.label()
                )
            };
            self.set_status(msg.clone(), false);
            self.show_toast(msg, ToastKind::Success);
            self.needs_redraw = true;
        }
    }

    fn copy_text_to_clipboard(&mut self, text: &str, label: &str) {
        match Clipboard::copy_with_fallback(text, self.osc52_fallback) {
            Ok(CopyBackend::System) => {
                self.show_toast(format!("⧉ Copied {label}"), ToastKind::Success);
            }
            Ok(CopyBackend::Osc52) => {
                self.show_toast(format!("⧉ Copied {label} (OSC 52)"), ToastKind::Success);
            }
            Err(err) => {
                self.show_toast(format!("Copy failed: {err}"), ToastKind::Error);
            }
        }
    }

    fn set_vim_register(&mut self, text: String, linewise: bool) {
        if let Some(vim) = self.editor_mode.vim_state_mut() {
            vim.register = text;
            vim.register_linewise = linewise;
        }
    }

    fn enter_vim_insert(&mut self, entry: InsertEntry) {
        let ed = &mut self.active_pane_mut().editor;
        ed.clear_selection();
        ed.break_undo_coalescing();
        match entry {
            InsertEntry::AtCursor => {}
            InsertEntry::AfterCursor => {
                let line_len = ed.line_grapheme_len(ed.cursor().line);
                if line_len > 0 {
                    let next_col = (ed.cursor().col + 1).min(line_len);
                    ed.set_cursor(Position::new(ed.cursor().line, next_col), true);
                }
            }
            InsertEntry::LineStart => ed.move_first_non_whitespace(false),
            InsertEntry::LineEnd => ed.move_line_end(false, true),
            InsertEntry::OpenBelow => ed.open_line_below(),
            InsertEntry::OpenAbove => ed.open_line_above(),
        }
        if let Some(vim) = self.editor_mode.vim_state_mut() {
            vim.sub_mode = VimSubMode::Insert;
            vim.reset_pending();
        }
        self.ensure_active_cursor_visible();
        self.needs_redraw = true;
    }

    fn exit_vim_to_normal(&mut self) {
        let prev_sub = self.editor_mode.vim_state().map(|v| v.sub_mode);
        if let Some(vim) = self.editor_mode.vim_state_mut() {
            vim.sub_mode = VimSubMode::Normal;
            vim.reset_pending();
            vim.clear_command();
        }
        let ed = &mut self.active_pane_mut().editor;
        ed.clear_selection();
        ed.break_undo_coalescing();
        if prev_sub == Some(VimSubMode::Insert) && ed.cursor().col > 0 {
            let pos = Position::new(ed.cursor().line, ed.cursor().col - 1);
            ed.set_cursor(pos, false);
        } else {
            ed.clamp_cursor(false);
        }
        self.ensure_active_cursor_visible();
        self.needs_redraw = true;
    }

    fn enter_vim_visual(&mut self, linewise: bool) {
        let current = self.editor_mode.vim_state().map(|v| v.sub_mode);
        let target = VimSubMode::Visual { linewise };
        if current == Some(target) {
            self.exit_vim_to_normal();
            return;
        }
        let kind = if linewise {
            SelectionKind::Line
        } else {
            SelectionKind::Inclusive
        };
        if matches!(current, Some(VimSubMode::Visual { .. })) {
            self.active_pane_mut().editor.set_selection_kind(kind);
        } else {
            self.active_pane_mut().editor.start_selection(kind);
        }
        if let Some(vim) = self.editor_mode.vim_state_mut() {
            vim.sub_mode = target;
            vim.reset_pending();
        }
        self.needs_redraw = true;
    }

    fn apply_motion(&mut self, motion: Motion, count: usize, extend_selection: bool) {
        let allow_eol = self.allow_cursor_past_eol();
        let wrap_lines = allow_eol;
        let page = self.page_step();
        let half_page = (page / 2).max(1);
        let ed = &mut self.active_pane_mut().editor;

        match motion {
            Motion::Left => {
                for _ in 0..count {
                    ed.move_left(extend_selection, wrap_lines);
                }
            }
            Motion::Right => {
                for _ in 0..count {
                    ed.move_right(extend_selection, allow_eol, wrap_lines);
                }
            }
            Motion::Up => ed.move_up(count, extend_selection, allow_eol),
            Motion::Down => ed.move_down(count, extend_selection, allow_eol),
            Motion::LineStart => ed.move_line_start(extend_selection),
            Motion::FirstNonWhitespace => ed.move_first_non_whitespace(extend_selection),
            Motion::LineEnd => ed.move_line_end(extend_selection, allow_eol),
            Motion::DocStart => ed.move_doc_start(extend_selection),
            Motion::DocEnd => ed.move_doc_end(extend_selection, allow_eol),
            Motion::GoToLine(line) => ed.move_to_line(line, extend_selection, allow_eol),
            Motion::WordForward => {
                for _ in 0..count {
                    ed.move_word_forward(extend_selection, allow_eol);
                }
            }
            Motion::WordBackward => {
                for _ in 0..count {
                    ed.move_word_backward(extend_selection);
                }
            }
            Motion::WordEnd => {
                for _ in 0..count {
                    ed.move_word_end(extend_selection, allow_eol);
                }
            }
            Motion::PageUp => ed.move_up(page.saturating_mul(count), extend_selection, allow_eol),
            Motion::PageDown => {
                ed.move_down(page.saturating_mul(count), extend_selection, allow_eol)
            }
            Motion::HalfPageUp => {
                ed.move_up(half_page.saturating_mul(count), extend_selection, allow_eol)
            }
            Motion::HalfPageDown => {
                ed.move_down(half_page.saturating_mul(count), extend_selection, allow_eol)
            }
            Motion::FindChar {
                target,
                forward,
                till,
            } => {
                for _ in 0..count {
                    if !ed.find_char_on_line(target, forward, till, extend_selection) {
                        break;
                    }
                }
            }
        }
    }

    fn apply_vim_operator_lines(&mut self, op: VimOperator, count: usize) {
        let start_line = self.active_pane_buf().editor.cursor().line;
        let end_line = start_line
            .saturating_add(count.saturating_sub(1))
            .min(self.active_pane_buf().line_count().saturating_sub(1));

        match op {
            VimOperator::Yank => {
                let yanked = self
                    .active_pane_buf()
                    .editor
                    .yank_lines(start_line, end_line);
                self.set_vim_register(yanked, true);
                let n = end_line - start_line + 1;
                self.set_status(format!("Yanked {n} line(s)"), false);
            }
            VimOperator::Delete => {
                let deleted = self
                    .active_pane_mut()
                    .editor
                    .delete_lines(start_line, end_line);
                self.active_pane_mut().editor.clamp_cursor(false);
                self.set_vim_register(deleted, true);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            VimOperator::Change => {
                let ed = &mut self.active_pane_mut().editor;
                let yanked = ed.yank_lines(start_line, end_line);
                let start_char = ed.rope().line_to_char(start_line);
                let end_len = ed.line_grapheme_len(end_line);
                let end_char = ed.position_to_char_idx(Position::new(end_line, end_len));
                ed.delete_char_range(start_char, end_char);
                ed.set_cursor(Position::new(start_line, 0), true);
                self.set_vim_register(yanked, true);
                self.enter_vim_insert(InsertEntry::AtCursor);
            }
        }
    }

    fn apply_vim_operator_motion(&mut self, op: VimOperator, motion: Motion, count: usize) {
        let start_pos = self.active_pane_buf().editor.cursor();

        // Linewise motions operate on whole lines.
        let is_linewise = matches!(
            motion,
            Motion::Up | Motion::Down | Motion::DocStart | Motion::DocEnd | Motion::GoToLine(_)
        );

        // `cw` acts like `ce` in Vim so it doesn't swallow trailing whitespace.
        let effective_motion = match (op, motion) {
            (VimOperator::Change, Motion::WordForward) => Motion::WordEnd,
            _ => motion,
        };

        // Compute target position by running the motion on a cheap clone (Rope clones in O(1)).
        let mut probe = self.active_pane_buf().editor.clone();
        match effective_motion {
            Motion::Left => {
                for _ in 0..count {
                    probe.move_left(false, false);
                }
            }
            Motion::Right => {
                for _ in 0..count {
                    probe.move_right(false, true, false);
                }
            }
            Motion::Up => probe.move_up(count, false, false),
            Motion::Down => probe.move_down(count, false, false),
            Motion::LineStart => probe.move_line_start(false),
            Motion::FirstNonWhitespace => probe.move_first_non_whitespace(false),
            Motion::LineEnd => probe.move_line_end(false, false),
            Motion::DocStart => probe.move_doc_start(false),
            Motion::DocEnd => probe.move_doc_end(false, false),
            Motion::GoToLine(line) => probe.move_to_line(line, false, false),
            Motion::WordForward => {
                for _ in 0..count {
                    probe.move_word_forward(false, true);
                }
            }
            Motion::WordBackward => {
                for _ in 0..count {
                    probe.move_word_backward(false);
                }
            }
            Motion::WordEnd => {
                for _ in 0..count {
                    probe.move_word_end(false, false);
                }
            }
            Motion::FindChar {
                target,
                forward,
                till,
            } => {
                let mut matched = false;
                for _ in 0..count {
                    if probe.find_char_on_line(target, forward, till, false) {
                        matched = true;
                    } else {
                        matched = false;
                        break;
                    }
                }
                if !matched {
                    return;
                }
            }
            _ => return,
        }
        let end_pos = probe.cursor();

        if is_linewise {
            let s_line = start_pos.line.min(end_pos.line);
            let e_line = start_pos.line.max(end_pos.line);
            self.active_pane_mut()
                .editor
                .set_cursor(Position::new(s_line, 0), false);
            self.apply_vim_operator_lines(op, e_line - s_line + 1);
            return;
        }

        let inclusive = matches!(
            effective_motion,
            Motion::LineEnd
                | Motion::WordEnd
                | Motion::FindChar { forward: true, .. }
        );

        let ed = &mut self.active_pane_mut().editor;
        let (mut lo, mut hi) = if start_pos <= end_pos {
            (start_pos, end_pos)
        } else {
            (end_pos, start_pos)
        };

        // Keep `dw` on the current line when reaching past its final word.
        if effective_motion == Motion::WordForward && hi.line > lo.line {
            let cur_len = ed.line_grapheme_len(lo.line);
            if lo.col < cur_len {
                hi = Position::new(lo.line, cur_len);
            }
        }

        let start_char = ed.position_to_char_idx(lo);
        let end_char = if inclusive {
            let hi_len = ed.line_grapheme_len(hi.line);
            if hi.col < hi_len {
                ed.position_to_char_idx(Position::new(hi.line, hi.col + 1))
            } else {
                ed.position_to_char_idx(hi)
            }
        } else {
            ed.position_to_char_idx(hi)
        };

        if start_char >= end_char {
            if op == VimOperator::Change {
                self.enter_vim_insert(InsertEntry::AtCursor);
            }
            return;
        }

        match op {
            VimOperator::Yank => {
                let yanked = ed.rope().slice(start_char..end_char).to_string();
                lo = ed.char_idx_to_position(start_char);
                ed.set_cursor(lo, false);
                self.set_vim_register(yanked, false);
                self.needs_redraw = true;
            }
            VimOperator::Delete => {
                let deleted = ed.delete_char_range(start_char, end_char);
                ed.clamp_cursor(false);
                self.set_vim_register(deleted, false);
                self.ensure_active_cursor_visible();
                self.needs_redraw = true;
            }
            VimOperator::Change => {
                let deleted = ed.delete_char_range(start_char, end_char);
                self.set_vim_register(deleted, false);
                self.enter_vim_insert(InsertEntry::AtCursor);
            }
        }
    }

    fn apply_vim_visual_operator(&mut self, op: VimOperator) {
        let linewise = matches!(
            self.editor_mode.vim_state().map(|v| v.sub_mode),
            Some(VimSubMode::Visual { linewise: true })
        );

        match op {
            VimOperator::Yank => {
                if let Some(yanked) = self.active_pane_buf().editor.selected_text() {
                    if let Some((start_char, _)) =
                        self.active_pane_buf().editor.selection_char_range()
                    {
                        let pos = self
                            .active_pane_buf()
                            .editor
                            .char_idx_to_position(start_char);
                        self.active_pane_mut().editor.set_cursor(pos, false);
                    }
                    self.set_vim_register(yanked, linewise);
                }
                self.exit_vim_to_normal();
            }
            VimOperator::Delete => {
                if let Some(deleted) = self.active_pane_mut().editor.delete_selection() {
                    self.set_vim_register(deleted, linewise);
                }
                self.exit_vim_to_normal();
            }
            VimOperator::Change => {
                if let Some(deleted) = self.active_pane_mut().editor.delete_selection() {
                    self.set_vim_register(deleted, linewise);
                }
                self.enter_vim_insert(InsertEntry::AtCursor);
            }
        }
    }

    fn apply_vim_paste_register(&mut self, after: bool) {
        let Some((reg, linewise, in_visual)) = self.editor_mode.vim_state().map(|v| {
            (
                v.register.clone(),
                v.register_linewise,
                matches!(v.sub_mode, VimSubMode::Visual { .. }),
            )
        }) else {
            return;
        };
        if reg.is_empty() {
            return;
        }

        if in_visual {
            let ed = &mut self.active_pane_mut().editor;
            ed.insert_paste(&reg);
            ed.clamp_cursor(false);
            self.exit_vim_to_normal();
            return;
        }

        let ed = &mut self.active_pane_mut().editor;
        if linewise {
            ed.paste_lines(&reg, after);
        } else {
            if after {
                let line_len = ed.line_grapheme_len(ed.cursor().line);
                if line_len > 0 {
                    let next_col = (ed.cursor().col + 1).min(line_len);
                    ed.set_cursor(Position::new(ed.cursor().line, next_col), true);
                }
            }
            ed.insert_paste(&reg);
            if ed.cursor().col > 0 {
                let pos = Position::new(ed.cursor().line, ed.cursor().col - 1);
                ed.set_cursor(pos, false);
            } else {
                ed.clamp_cursor(false);
            }
        }
        self.ensure_active_cursor_visible();
        self.needs_redraw = true;
    }
}

fn load_initial_buffer(
    path: Option<PathBuf>,
    stdin_content: Option<&str>,
    status_message: &mut Option<StatusMessage>,
) -> PaneBuffer {
    match path {
        None => PaneBuffer::new_scratch(),
        Some(p) if p.as_os_str() == "-" => PaneBuffer::from_stream(stdin_content.unwrap_or("")),
        Some(p) => match PaneBuffer::from_file(p.clone()) {
            Ok(buf) => buf,
            Err(err) => {
                *status_message = Some(StatusMessage {
                    text: format!("Failed to open {}: {err}", p.display()),
                    is_error: true,
                });
                PaneBuffer::new_scratch()
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn send_keys(app: &mut AppState, keys: &[(KeyCode, KeyModifiers)]) {
        for &(code, mods) in keys {
            let act = app.map_key_event(key(code, mods));
            app.handle_action(act);
        }
    }

    fn left_click(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn ctrl_w_chords_and_ctrl_tab_switch_pane_focus() {
        let mut app = AppState::new(AppConfig::default());
        assert_eq!(app.active_pane, PaneId::Left);

        let a1 = app.map_key_event(key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(a1, Action::Noop);
        assert_eq!(app.pending_prefix, PendingKeyPrefix::CtrlW);

        let a2 = app.map_key_event(key(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(a2, Action::FocusPane(PaneId::Right));
        app.handle_action(a2);
        assert_eq!(app.active_pane, PaneId::Right);
        assert_eq!(app.pending_prefix, PendingKeyPrefix::None);

        app.map_key_event(key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        let a3 = app.map_key_event(key(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_action(a3);
        assert_eq!(app.active_pane, PaneId::Left);

        let a4 = app.map_key_event(key(KeyCode::Tab, KeyModifiers::CONTROL));
        assert_eq!(a4, Action::ToggleFocusPane);
        app.handle_action(a4);
        assert_eq!(app.active_pane, PaneId::Right);
    }

    #[test]
    fn vim_modal_editing_and_command_bar_transitions() {
        let mut app = AppState::new(AppConfig::default());
        assert_eq!(app.mode_badge(), "NORMAL");

        // Enter Insert mode, type "hello world", return to Normal.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('i'), KeyModifiers::NONE),
                (KeyCode::Char('h'), KeyModifiers::NONE),
                (KeyCode::Char('e'), KeyModifiers::NONE),
                (KeyCode::Char('l'), KeyModifiers::NONE),
                (KeyCode::Char('l'), KeyModifiers::NONE),
                (KeyCode::Char('o'), KeyModifiers::NONE),
                (KeyCode::Char(' '), KeyModifiers::NONE),
                (KeyCode::Char('w'), KeyModifiers::NONE),
                (KeyCode::Char('o'), KeyModifiers::NONE),
                (KeyCode::Char('r'), KeyModifiers::NONE),
                (KeyCode::Char('l'), KeyModifiers::NONE),
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Esc, KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.mode_badge(), "NORMAL");
        assert_eq!(app.left_pane.editor.text(), "hello world");
        assert!(app.left_pane.is_dirty());

        // Jump to start, `dw` deletes "hello ", `p` pastes it after 'w' or `u` undoes it.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('0'), KeyModifiers::NONE),
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('w'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.text(), "world");

        // Undo restores "hello world".
        send_keys(&mut app, &[(KeyCode::Char('u'), KeyModifiers::NONE)]);
        assert_eq!(app.left_pane.editor.text(), "hello world");

        // Visual select first 5 chars ("hello") and delete.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('0'), KeyModifiers::NONE),
                (KeyCode::Char('v'), KeyModifiers::NONE),
                (KeyCode::Char('e'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.mode_badge(), "VISUAL");
        assert_eq!(
            app.left_pane.editor.selected_text().as_deref(),
            Some("hello")
        );
        send_keys(&mut app, &[(KeyCode::Char('d'), KeyModifiers::NONE)]);
        assert_eq!(app.mode_badge(), "NORMAL");
        assert_eq!(app.left_pane.editor.text(), " world");

        // `:q` refuses while dirty; `:q!` quits.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char(':'), KeyModifiers::NONE),
                (KeyCode::Char('q'), KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert!(!app.should_quit);
        assert!(app.status_message.as_ref().is_some_and(|m| m.is_error));

        send_keys(
            &mut app,
            &[
                (KeyCode::Char(':'), KeyModifiers::NONE),
                (KeyCode::Char('q'), KeyModifiers::NONE),
                (KeyCode::Char('!'), KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert!(app.should_quit);
    }

    #[test]
    fn standard_mode_direct_typing_selection_undo_and_runtime_toggle() {
        let mut app = AppState::new(AppConfig {
            editor_mode: EditorModeKind::Standard,
            ..AppConfig::default()
        });
        assert_eq!(app.mode_badge(), "STANDARD");

        send_keys(
            &mut app,
            &[
                (KeyCode::Char('a'), KeyModifiers::NONE),
                (KeyCode::Char('b'), KeyModifiers::NONE),
                (KeyCode::Char('c'), KeyModifiers::NONE),
                (KeyCode::Left, KeyModifiers::SHIFT),
                (KeyCode::Left, KeyModifiers::SHIFT),
            ],
        );
        assert_eq!(app.left_pane.editor.selected_text().as_deref(), Some("bc"));

        // Typing 'Z' replaces selection "bc".
        send_keys(&mut app, &[(KeyCode::Char('Z'), KeyModifiers::SHIFT)]);
        assert_eq!(app.left_pane.editor.text(), "aZ");

        // Ctrl+Z undoes, Ctrl+Y redoes.
        send_keys(&mut app, &[(KeyCode::Char('z'), KeyModifiers::CONTROL)]);
        assert_eq!(app.left_pane.editor.text(), "abc");
        send_keys(&mut app, &[(KeyCode::Char('y'), KeyModifiers::CONTROL)]);
        assert_eq!(app.left_pane.editor.text(), "aZ");

        // Live toggle to Vim mode preserves buffer & undo history.
        app.toggle_editor_mode();
        assert_eq!(app.editor_mode_kind(), EditorModeKind::Vim);
        assert_eq!(app.mode_badge(), "NORMAL");
        assert_eq!(app.left_pane.editor.text(), "aZ");
        send_keys(&mut app, &[(KeyCode::Char('u'), KeyModifiers::NONE)]);
        assert_eq!(app.left_pane.editor.text(), "abc");

        // Ctrl+Q while dirty opens confirmation modal; pressing Ctrl+Q again force-quits.
        let quit = app.map_key_event(key(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert_eq!(quit, Action::RequestQuit);
        app.handle_action(quit);
        assert!(!app.should_quit);
        assert!(matches!(
            app.active_modal,
            ActiveModal::Confirm(ConfirmState {
                kind: ConfirmKind::QuitDirty,
                ..
            })
        ));
        let force_quit = app.map_key_event(key(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert_eq!(force_quit, Action::ForceQuit);
        app.handle_action(force_quit);
        assert!(app.should_quit);
    }

    #[test]
    fn bracketed_paste_and_stdin_stream_load_cleanly() {
        let mut app = AppState::new(AppConfig {
            left_path: Some(PathBuf::from("-")),
            stdin_content: Some("piped line 1\npiped line 2\n".to_string()),
            ..AppConfig::default()
        });
        assert_eq!(app.left_pane.title(), "[Stdin]");
        assert_eq!(app.left_pane.line_count(), 2);
        assert_eq!(app.left_pane.editor.text(), "piped line 1\npiped line 2");

        // Switch to right scratch pane and paste multi-line text atomically.
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste("foo\r\nbar\nbaz".to_string()));
        assert_eq!(app.last_paste_bytes, Some(12));
        assert_eq!(app.right_pane.editor.text(), "foo\nbar\nbaz");
        assert_eq!(app.right_pane.line_count(), 3);

        // Single undo reverts entire paste.
        app.handle_action(Action::Undo);
        assert_eq!(app.right_pane.editor.text(), "");
    }

    #[test]
    fn mouse_clicks_hit_hamburger_and_place_cursor_in_panes() {
        let mut app = AppState::new(AppConfig {
            stdin_content: Some("hello world\nsecond line".to_string()),
            left_path: Some(PathBuf::from("-")),
            ..AppConfig::default()
        });
        app.layout_rects.hamburger = Rect::new(3, 0, 3, 1);
        app.layout_rects.left_pane = Rect::new(0, 1, 40, 20);
        app.layout_rects.left_text_area = Rect::new(6, 2, 33, 18);
        app.layout_rects.right_pane = Rect::new(43, 1, 40, 20);
        app.layout_rects.right_text_area = Rect::new(49, 2, 33, 18);

        let hit_menu = app.map_mouse_event(left_click(4, 0));
        assert_eq!(hit_menu, Action::ToggleMenu);
        app.handle_action(hit_menu);
        assert!(app.menu_open);

        let hit_right = app.map_mouse_event(left_click(50, 5));
        app.handle_action(hit_right);
        assert_eq!(app.active_pane, PaneId::Right);
        assert!(!app.menu_open);

        // Click on line 1, visual col 3 of left pane -> 'o' in "second line".
        let hit_left_text = app.map_mouse_event(left_click(9, 3));
        assert_eq!(
            hit_left_text,
            Action::ClickPane {
                pane: PaneId::Left,
                line: 1,
                visual_col: 3
            }
        );
        app.handle_action(hit_left_text);
        assert_eq!(app.active_pane, PaneId::Left);
        assert_eq!(app.left_pane.editor.cursor(), Position::new(1, 3));
    }

    #[test]
    fn vim_line_operations_registers_and_ex_write_edit() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_app_ex_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let saved_path = dir.join("notes.txt");

        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("one\ntwo\nthree".to_string()));
        // Jump to top (`gg`), delete line 1 (`dd`), paste below (`p`).
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('g'), KeyModifiers::NONE),
                (KeyCode::Char('g'), KeyModifiers::NONE),
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('p'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.text(), "two\none\nthree");

        // Join lines 2 & 3 (`J`), then save via `:w <path>`.
        send_keys(&mut app, &[(KeyCode::Char('J'), KeyModifiers::SHIFT)]);
        assert_eq!(app.left_pane.editor.text(), "two\none three");

        app.handle_action(Action::SavePaneAs(saved_path.clone()));
        assert!(!app.left_pane.is_dirty());
        assert_eq!(app.left_pane.title(), "notes.txt");

        // Switch to right pane and load the saved file via `:e <path>`.
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::OpenFile(saved_path.clone()));
        assert_eq!(app.right_pane.editor.text(), "two\none three");
        assert_eq!(app.right_pane.title(), "notes.txt");

        // Large 500-line paste into right pane is smoothly undoable in one step.
        let big_paste = (0..500)
            .map(|i| format!("row {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.handle_action(Action::Paste(big_paste));
        assert_eq!(app.right_pane.line_count(), 501);
        app.handle_action(Action::Undo);
        assert_eq!(app.right_pane.editor.text(), "two\none three");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_async_diff_updates_stats_and_sync_scroll_toggles_cleanly() {
        use std::time::{Duration, Instant};

        let mut app = AppState::new(AppConfig::default());
        app.diff_options.debounce_ms = 5;

        // Paste into Left and Right buffers; background worker should update diff live.
        app.handle_action(Action::Paste("line1\nold\nline3\nline4\nline5".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(
            "line1\nnew_a\nnew_b\nline3\nline4\nline5".to_string(),
        ));

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if app.poll_diff_results()
                && app.diff_result.left_revision == app.left_pane.editor.revision()
                && app.diff_result.right_revision == app.right_pane.editor.revision()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(app.diff_stats.hunks, 1);
        assert_eq!(app.diff_stats.removed, 1);
        assert_eq!(app.diff_stats.added, 2);
        assert_eq!(app.diff_result.aligned_rows.len(), 6);
        // Line 2 ("line3") on Left aligns with line 3 ("line3") on Right at visual row 3.
        assert_eq!(app.diff_result.doc_line_to_visual_row(PaneId::Left, 2), 3);
        assert_eq!(app.diff_result.doc_line_to_visual_row(PaneId::Right, 3), 3);

        // Synchronized scroll moves `shared_scroll_y` regardless of which pane receives the wheel.
        assert!(app.sync_scroll);
        app.handle_action(Action::ScrollPane {
            pane: PaneId::Left,
            delta_y: 2,
        });
        assert_eq!(app.shared_scroll_y, 2);

        // Unlocking sync scroll copies aligned visual offset to each pane's doc scroll
        // and lets panes scroll independently.
        app.handle_action(Action::ToggleSyncScroll);
        assert!(!app.sync_scroll);
        let right_before = app.right_pane.editor.scroll_y();
        app.handle_action(Action::ScrollPane {
            pane: PaneId::Left,
            delta_y: 2,
        });
        assert_eq!(app.right_pane.editor.scroll_y(), right_before);

        // Re-locking sync scroll via Ex command restores sync scroll cleanly.
        app.handle_action(Action::SetSyncScroll(true));
        assert!(app.sync_scroll);

        // Switching algorithm via Ex action recomputes cleanly.
        app.handle_action(Action::SetDiffAlgorithm(DiffAlgorithm::Myers));
        assert_eq!(app.diff_options.algorithm, DiffAlgorithm::Myers);
        app.handle_action(Action::RefreshDiff);
        assert_eq!(app.diff_stats.hunks, 1);
    }

    #[test]
    fn hamburger_menu_opens_via_f2_and_leader_m_and_toggles_live_settings() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("keep me".to_string()));
        assert_eq!(app.editor_mode_kind(), EditorModeKind::Vim);

        // Open via Vim `<Space> m` chord.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char(' '), KeyModifiers::NONE),
                (KeyCode::Char('m'), KeyModifiers::NONE),
            ],
        );
        assert!(app.menu_open);
        assert!(app.active_modal.is_menu());

        // First menu item is Editor Mode: pressing Enter toggles Vim -> Standard live without closing menu.
        send_keys(&mut app, &[(KeyCode::Enter, KeyModifiers::NONE)]);
        assert_eq!(app.editor_mode_kind(), EditorModeKind::Standard);
        assert_eq!(app.left_pane.editor.text(), "keep me");
        assert!(app.active_modal.is_menu());

        // Move down to Compare Mode, Diff View, Diff Style, Ignore Space, Sync Scroll, Soft Wrap, Fold Unchanged and toggle each.
        for _ in 0..7 {
            send_keys(
                &mut app,
                &[
                    (KeyCode::Down, KeyModifiers::NONE),
                    (KeyCode::Enter, KeyModifiers::NONE),
                ],
            );
        }
        assert_eq!(app.diff_options.compare_mode, CompareMode::Literal);
        assert_eq!(app.layout_kind, LayoutKind::TopBottom);
        assert!(!app.diff_options.paired_modified);
        assert!(app.diff_options.ignore_whitespace);
        assert!(!app.sync_scroll);
        assert!(app.soft_wrap);
        assert!(app.fold_unchanged);

        // Close with F2, reopen with F2, close with Esc.
        send_keys(&mut app, &[(KeyCode::F(2), KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());
        assert!(!app.menu_open);

        send_keys(&mut app, &[(KeyCode::F(2), KeyModifiers::NONE)]);
        assert!(app.active_modal.is_menu());
        send_keys(&mut app, &[(KeyCode::Esc, KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());
    }

    #[test]
    fn ctrl_s_prompts_save_as_for_scratch_detects_overwrite_and_external_disk_changes() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step4_save_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let existing_file = dir.join("existing.txt");
        let new_file = dir.join("promoted.txt");
        std::fs::write(&existing_file, "original disk\n").expect("write existing");

        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("scratch text".to_string()));
        assert!(app.left_pane.is_dirty());

        // Ctrl+S on Scratch opens Save As modal.
        send_keys(&mut app, &[(KeyCode::Char('s'), KeyModifiers::CONTROL)]);
        assert!(matches!(app.active_modal, ActiveModal::SaveAs(_)));

        // Point Save As at existing file -> opens Overwrite confirmation modal.
        if let ActiveModal::SaveAs(ref mut state) = app.active_modal {
            state.base_dir = dir.clone();
            state.input = "existing.txt".to_string();
            state.cursor = state.input.len();
        }
        send_keys(&mut app, &[(KeyCode::Enter, KeyModifiers::NONE)]);
        assert!(matches!(
            app.active_modal,
            ActiveModal::Confirm(ConfirmState {
                kind: ConfirmKind::OverwriteFile { .. },
                ..
            })
        ));
        // Cancel preserves existing file.
        send_keys(&mut app, &[(KeyCode::Char('c'), KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());
        assert_eq!(
            std::fs::read_to_string(&existing_file).expect("read existing"),
            "original disk\n"
        );

        // Save As to new path promotes Scratch -> File atomically and emits toast.
        app.handle_action(Action::OpenSaveAs);
        if let ActiveModal::SaveAs(ref mut state) = app.active_modal {
            state.base_dir = dir.clone();
            state.input = "promoted.txt".to_string();
            state.cursor = state.input.len();
        }
        send_keys(&mut app, &[(KeyCode::Enter, KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());
        assert!(!app.left_pane.is_dirty());
        assert_eq!(app.left_pane.path(), Some(new_file.as_path()));
        assert_eq!(
            std::fs::read_to_string(&new_file).expect("read promoted"),
            "scratch text\n"
        );
        assert!(app.toast.as_ref().is_some_and(|t| t.message.contains("promoted.txt")));

        // Modify file externally on disk, then edit buffer and press Ctrl+S -> ExternalChange modal!
        std::fs::write(&new_file, "changed outside reflex\n").expect("external edit");
        app.handle_action(Action::Paste(" + local".to_string()));
        send_keys(&mut app, &[(KeyCode::Char('s'), KeyModifiers::CONTROL)]);
        assert!(matches!(
            app.active_modal,
            ActiveModal::Confirm(ConfirmState {
                kind: ConfirmKind::ExternalChange { .. },
                ..
            })
        ));

        // Choosing Reload ('r') loads the external disk version cleanly.
        send_keys(&mut app, &[(KeyCode::Char('r'), KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());
        assert_eq!(app.left_pane.editor.text(), "changed outside reflex");
        assert!(!app.left_pane.is_dirty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dirty_quit_confirmation_supports_cancel_save_and_discard_flows() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step4_quit_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let file_a = dir.join("a.txt");
        std::fs::write(&file_a, "v1\n").expect("write a");

        // Clean app quits immediately on Ctrl+Q.
        let mut clean_app = AppState::new(AppConfig::default());
        send_keys(&mut clean_app, &[(KeyCode::Char('q'), KeyModifiers::CONTROL)]);
        assert!(clean_app.should_quit);

        // Dirty file-backed pane: Ctrl+Q -> ConfirmQuit -> Cancel keeps open -> Ctrl+Q -> Save quits & writes!
        let mut app = AppState::new(AppConfig {
            left_path: Some(file_a.clone()),
            ..AppConfig::default()
        });
        app.handle_action(Action::Paste("edited ".to_string()));
        send_keys(&mut app, &[(KeyCode::Char('q'), KeyModifiers::CONTROL)]);
        assert!(matches!(
            app.active_modal,
            ActiveModal::Confirm(ConfirmState {
                kind: ConfirmKind::QuitDirty,
                ..
            })
        ));
        send_keys(&mut app, &[(KeyCode::Esc, KeyModifiers::NONE)]);
        assert!(!app.should_quit);
        assert!(!app.active_modal.is_open());

        send_keys(&mut app, &[(KeyCode::Char('q'), KeyModifiers::CONTROL)]);
        send_keys(&mut app, &[(KeyCode::Char('s'), KeyModifiers::NONE)]);
        assert!(app.should_quit);
        assert_eq!(std::fs::read_to_string(&file_a).expect("read saved"), "edited v1\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_picker_navigates_filters_and_loads_selected_file_and_swap_panes_works() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step4_picker_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).expect("mkdir sub");
        let target = dir.join("sub").join("target_file.txt");
        std::fs::write(&target, "loaded from picker\nline 2\n").expect("write target");
        std::fs::write(dir.join("other.txt"), "other\n").expect("write other");

        let mut app = AppState::new(AppConfig::default());
        app.set_modal(ActiveModal::FilePicker(FilePickerState::open(
            PaneId::Left,
            dir.clone(),
        )));

        // Filter to `sub`, press Enter to descend into `sub/`, then press Enter to open `target_file.txt`.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('s'), KeyModifiers::NONE),
                (KeyCode::Char('u'), KeyModifiers::NONE),
                (KeyCode::Char('b'), KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert!(matches!(app.active_modal, ActiveModal::FilePicker(_)));

        // Inside `sub/`, filter `targ` and press Enter to load into Pane A.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('t'), KeyModifiers::NONE),
                (KeyCode::Char('a'), KeyModifiers::NONE),
                (KeyCode::Char('r'), KeyModifiers::NONE),
                (KeyCode::Char('g'), KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert!(!app.active_modal.is_open());
        assert_eq!(app.left_pane.title(), "target_file.txt");
        assert_eq!(app.left_pane.editor.text(), "loaded from picker\nline 2");

        // Swap Panes moves target_file.txt to Pane B and [Scratch] to Pane A.
        app.handle_action(Action::SwapPanes);
        assert_eq!(app.left_pane.title(), "[Scratch]");
        assert_eq!(app.right_pane.title(), "target_file.txt");
        assert_eq!(app.right_pane.editor.text(), "loaded from picker\nline 2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hunk_navigation_and_undoable_push_pull_merges_work_in_vim_and_standard_modes() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("top\nold_1\nmid\nold_2\nend".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste("top\nnew_1\nmid\nnew_2\nend".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.recompute_diff_now();
        assert_eq!(app.diff_stats.hunks, 2);

        // Move to top (`gg`), jump to hunk 0 (`]c`), then hunk 1 (`]c`), then back (`[c`).
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('g'), KeyModifiers::NONE),
                (KeyCode::Char('g'), KeyModifiers::NONE),
                (KeyCode::Char(']'), KeyModifiers::NONE),
                (KeyCode::Char('c'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.cursor().line, 1);

        send_keys(
            &mut app,
            &[
                (KeyCode::Char(']'), KeyModifiers::NONE),
                (KeyCode::Char('c'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.cursor().line, 3);

        send_keys(
            &mut app,
            &[
                (KeyCode::Char('['), KeyModifiers::NONE),
                (KeyCode::Char('c'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.cursor().line, 1);

        // Vim `dp` pushes hunk 0 from active (Left) -> Right, reducing hunks to 1.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('p'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.right_pane.editor.text(), "top\nold_1\nmid\nnew_2\nend");
        assert_eq!(app.diff_stats.hunks, 1);

        // Undo on Right restores `new_1` cleanly!
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Undo);
        app.recompute_diff_now();
        assert_eq!(app.right_pane.editor.text(), "top\nnew_1\nmid\nnew_2\nend");
        assert_eq!(app.diff_stats.hunks, 2);

        // Vim `do` on Left pulls hunk 0 from Right -> Left!
        app.handle_action(Action::FocusPane(PaneId::Left));
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('o'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.text(), "top\nnew_1\nmid\nold_2\nend");
        assert_eq!(app.diff_stats.hunks, 1);

        // Standard mode `Alt+Down` jumps to remaining hunk, `Alt+Right` pushes Left -> Right!
        app.toggle_editor_mode();
        send_keys(
            &mut app,
            &[
                (KeyCode::Down, KeyModifiers::ALT),
                (KeyCode::Right, KeyModifiers::ALT),
            ],
        );
        assert_eq!(app.right_pane.editor.text(), "top\nnew_1\nmid\nold_2\nend");
        assert_eq!(app.diff_stats.hunks, 0);
    }

    #[test]
    fn search_cross_pane_navigation_folding_auto_expand_and_patch_export() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step5_patch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let patch_path = dir.join("out.patch");

        let mut left_lines: Vec<String> = (1..=16).map(|i| format!("ctx line {i}")).collect();
        let mut right_lines = left_lines.clone();
        left_lines[1] = "needle_left".to_string();
        left_lines[12] = "old_val = 1".to_string();
        right_lines[12] = "new_val = 2".to_string();
        right_lines[14] = "needle_right".to_string();

        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste(left_lines.join("\n")));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(right_lines.join("\n")));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.recompute_diff_now();

        // Enable folding (-U3).
        app.handle_action(Action::CollapseAllFolds);
        assert!(app.fold_unchanged);
        assert!(app.display_map().len() < app.diff_result.aligned_rows.len());

        // Search via `/` for "needle" across both panes.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('/'), KeyModifiers::NONE),
                (KeyCode::Char('n'), KeyModifiers::NONE),
                (KeyCode::Char('e'), KeyModifiers::NONE),
                (KeyCode::Char('e'), KeyModifiers::NONE),
                (KeyCode::Char('d'), KeyModifiers::NONE),
                (KeyCode::Char('l'), KeyModifiers::NONE),
                (KeyCode::Char('e'), KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert!(!app.search.input_active);
        assert_eq!(app.search.matches.len(), 2);
        assert_eq!(app.active_pane, PaneId::Left);
        assert_eq!(app.left_pane.editor.cursor().line, 1);

        // Press `n` -> jumps to Right pane line 14!
        send_keys(&mut app, &[(KeyCode::Char('n'), KeyModifiers::NONE)]);
        assert_eq!(app.active_pane, PaneId::Right);
        assert_eq!(app.right_pane.editor.cursor().line, 14);

        // Press `N` -> jumps back to Left pane line 1!
        send_keys(&mut app, &[(KeyCode::Char('N'), KeyModifiers::SHIFT)]);
        assert_eq!(app.active_pane, PaneId::Left);
        assert_eq!(app.left_pane.editor.cursor().line, 1);

        // Export patch via Ex command `:exportpatch <path>`.
        app.handle_action(Action::ExportPatchTo(patch_path.clone()));
        let written = std::fs::read_to_string(&patch_path).expect("read exported patch");
        assert!(written.contains("--- a/left"));
        assert!(written.contains("+++ b/right"));
        assert!(written.contains("-old_val = 1"));
        assert!(written.contains("+new_val = 2"));

        // Command palette (`Ctrl+P`) switches to Unified view cleanly.
        let mut keys = vec![(KeyCode::Char('p'), KeyModifiers::CONTROL)];
        for ch in "layout unified".chars() {
            keys.push((KeyCode::Char(ch), KeyModifiers::NONE));
        }
        keys.push((KeyCode::Enter, KeyModifiers::NONE));
        send_keys(&mut app, &keys);
        assert_eq!(app.layout_kind, LayoutKind::Unified);

        // Help modal opens via `?` and closes via `Esc`.
        send_keys(&mut app, &[(KeyCode::Char('?'), KeyModifiers::NONE)]);
        assert!(matches!(app.active_modal, ActiveModal::Help(_)));
        send_keys(&mut app, &[(KeyCode::Esc, KeyModifiers::NONE)]);
        assert!(!app.active_modal.is_open());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mouse_divider_drag_and_minimap_scrub_update_split_ratio_and_scroll() {
        let mut app = AppState::new(AppConfig::default());
        let big = (1..=60)
            .map(|i| format!("row number {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.handle_action(Action::Paste(big.clone()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(big));
        app.recompute_diff_now();

        app.layout_rects.panes_area = Rect::new(0, 1, 100, 20);
        app.layout_rects.diff_gutter = Rect::new(48, 1, 3, 20);
        app.layout_rects.minimap = Rect::new(100, 1, 3, 20);
        app.layout_rects.left_text_area = Rect::new(6, 2, 41, 18);
        app.layout_rects.right_text_area = Rect::new(57, 2, 41, 18);

        // Drag divider from center to column 30 -> split_ratio updates to 30%.
        let down = app.map_mouse_event(left_click(49, 5));
        assert_eq!(down, Action::StartDividerDrag);
        app.handle_action(down);
        assert!(app.dragging_divider);

        let drag = app.map_mouse_event(MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: 30,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(drag, Action::DragDivider(30));
        app.handle_action(drag);
        assert_eq!(app.split_ratio, 30);

        let up = app.map_mouse_event(MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: 30,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(up, Action::EndMouseDrag);
        app.handle_action(up);
        assert!(!app.dragging_divider);

        // Click near bottom of minimap -> scrolls shared_scroll_y downward!
        let map_click = app.map_mouse_event(left_click(101, 18));
        assert_eq!(map_click, Action::MinimapScrollTo(18));
        app.handle_action(map_click);
        assert!(app.shared_scroll_y > 20);
    }

    #[test]
    fn custom_config_themes_keymap_chords_and_menu_save_roundtrip() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_step6_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp config dir");

        std::fs::write(
            dir.join("reflex.toml"),
            r#"
            [editor]
            mode = "vim"
            tab_width = 2
            show_whitespace = true

            [ui]
            theme = "tokyonight"
            border_style = "double"
            "#,
        )
        .expect("write reflex.toml");

        std::fs::write(
            dir.join("keymap.toml"),
            r#"
            [normal]
            "<space> t" = "ui.theme_next"

            [insert]
            "j k" = "vim.exit_to_normal"
            "#,
        )
        .expect("write keymap.toml");

        let loaded = config::load(Some(&dir), None);
        assert!(loaded.warnings.is_empty(), "warnings: {:?}", loaded.warnings);
        let mut app = AppState::from_loaded(AppConfig::default(), loaded, None);
        assert_eq!(app.theme.name, "tokyonight");
        assert_eq!(app.tab_width, 2);
        assert_eq!(app.left_pane.editor.tab_width(), 2);
        assert!(app.show_whitespace);
        assert_eq!(app.border_style, BorderStyle::Double);

        // Custom Normal chord `<Space> t` cycles theme live: tokyonight -> gruvbox-dark.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char(' '), KeyModifiers::NONE),
                (KeyCode::Char('t'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.theme.name, "gruvbox-dark");

        // Custom Insert chord `j k` exits insert mode, while `j a` replays both characters cleanly!
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('i'), KeyModifiers::NONE),
                (KeyCode::Char('j'), KeyModifiers::NONE),
                (KeyCode::Char('a'), KeyModifiers::NONE),
                (KeyCode::Char('j'), KeyModifiers::NONE),
                (KeyCode::Char('k'), KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.mode_badge(), "NORMAL");
        assert_eq!(app.left_pane.editor.text(), "ja");

        // Open `[☰]` Menu, toggle Editor Mode -> Standard, move to Theme item (idx 7) and cycle to nord,
        // then press `s` inside the menu to persist all toggles into `reflex.toml`!
        send_keys(&mut app, &[(KeyCode::F(2), KeyModifiers::NONE)]);
        assert!(app.active_modal.is_menu());
        // Toggle Editor Mode (idx 0) -> Standard
        send_keys(&mut app, &[(KeyCode::Enter, KeyModifiers::NONE)]);
        assert_eq!(app.editor_mode_kind(), EditorModeKind::Standard);
        // Move down to Theme item and press Enter -> gruvbox-dark -> nord
        let theme_idx = MenuItem::ALL
            .iter()
            .position(|&m| m == MenuItem::Theme)
            .expect("Theme menu item");
        for _ in 0..theme_idx {
            send_keys(&mut app, &[(KeyCode::Down, KeyModifiers::NONE)]);
        }
        send_keys(&mut app, &[(KeyCode::Enter, KeyModifiers::NONE)]);
        assert_eq!(app.theme.name, "nord");

        // Pressing `s` inside the menu writes `reflex.toml` atomically and emits a success toast.
        send_keys(&mut app, &[(KeyCode::Char('s'), KeyModifiers::NONE)]);
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.kind == ToastKind::Success && t.message.contains("Saved settings"))
        );

        // Reloading from `dir` restores Standard mode and `nord` theme!
        let reloaded = config::load(Some(&dir), None);
        assert!(reloaded.warnings.is_empty());
        assert_eq!(reloaded.settings.editor.mode, EditorModeKind::Standard);
        assert_eq!(reloaded.settings.ui.theme, "nord");
        assert_eq!(reloaded.theme.name, "nord");

        // Command Palette switches directly to `catppuccin-mocha`.
        app.close_modal();
        let mut pal_keys = vec![(KeyCode::Char('p'), KeyModifiers::CONTROL)];
        for ch in "catppuccin".chars() {
            pal_keys.push((KeyCode::Char(ch), KeyModifiers::NONE));
        }
        pal_keys.push((KeyCode::Enter, KeyModifiers::NONE));
        send_keys(&mut app, &pal_keys);
        assert_eq!(app.theme.name, "catppuccin-mocha");

        // Broken TOML triggers a non-fatal Warning toast on startup without panicking.
        std::fs::write(dir.join("reflex.toml"), "[ui\nbroken ===").unwrap();
        let bad_loaded = config::load(Some(&dir), None);
        assert!(!bad_loaded.warnings.is_empty());
        let fallback_app = AppState::from_loaded(AppConfig::default(), bad_loaded, None);
        assert_eq!(fallback_app.theme.name, "btop-midnight");
        assert!(
            fallback_app
                .toast
                .as_ref()
                .is_some_and(|t| t.kind == ToastKind::Warning && t.message.contains("Config"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn section9_syntax_highlighting_and_transform_pipelines_with_undo() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste(r#"{"b":2,"a":1}"#.to_string()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(r#"{"a":1,"b":3}"#.to_string()));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.refresh_syntax_caches();

        // Auto-detects JSON even on scratch buffers!
        assert_eq!(app.syntax_lang_for(PaneId::Left), SyntaxLang::Json);
        assert_eq!(app.syntax_lang_for(PaneId::Right), SyntaxLang::Json);

        // Open Transform Pipeline modal (`Ctrl+T`), toggle target -> Both Panes, select sorted JSON (idx 1), Enter.
        send_keys(
            &mut app,
            &[
                (KeyCode::Char('t'), KeyModifiers::CONTROL),
                (KeyCode::Tab, KeyModifiers::NONE),
                (KeyCode::Down, KeyModifiers::NONE),
                (KeyCode::Enter, KeyModifiers::NONE),
            ],
        );
        assert_eq!(app.left_pane.editor.text(), "{\n  \"a\": 1,\n  \"b\": 2\n}");
        assert_eq!(app.right_pane.editor.text(), "{\n  \"a\": 1,\n  \"b\": 3\n}");

        // Single undo restores Left back to minified JSON!
        app.handle_action(Action::Undo);
        assert_eq!(app.left_pane.editor.text(), r#"{"b":2,"a":1}"#);

        // External shell filter via Ex `:! tr 'a-z' 'A-Z'`
        app.handle_action(Action::VimEnterCommand);
        for ch in "! tr 'a-z' 'A-Z'".chars() {
            app.handle_action(Action::VimCommandChar(ch));
        }
        app.handle_action(Action::VimExecuteCommand);
        assert_eq!(app.left_pane.editor.text(), r#"{"B":2,"A":1}"#);

        // Syntax Ex overrides
        app.handle_action(Action::SetSyntaxLanguage(Some(SyntaxLang::Rust)));
        app.refresh_syntax_caches();
        assert_eq!(app.syntax_lang_for(PaneId::Left), SyntaxLang::Rust);
        app.handle_action(Action::ToggleSyntaxHighlight);
        assert!(!app.syntax_highlight);
    }

    #[test]
    fn section9_lua_init_hooks_commands_statusline_and_reload() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_lua_app_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(
            dir.join("init.lua"),
            r#"
            reflex.command("addtag", "Prepend tag line", function(arg)
                local cur = reflex.get_text("active")
                reflex.set_text("active", "[" .. arg .. "]\n" .. cur)
                reflex.notify("Tagged " .. arg, "success")
            end)

            reflex.on("on_save", function(ctx)
                reflex.notify("HookSaved:" .. tostring(ctx.lines), "info")
            end)

            reflex.on("on_mode", function(ctx)
                reflex.notify("HookMode:" .. ctx.mode, "info")
            end)

            reflex.statusline(function(info)
                return "LUA:" .. tostring(info.hunks) .. "h"
            end)
            "#,
        )
        .unwrap();

        let loaded = config::load(Some(&dir), None);
        let mut app = AppState::from_loaded(AppConfig::default(), loaded, None);
        assert!(app.plugin_host.is_loaded());
        assert_eq!(app.plugin_host.cached_statusline, vec!["LUA:0h".to_string()]);

        // Custom Ex command `:addtag RELEASE` runs via init.lua!
        app.handle_action(Action::Paste("body".to_string()));
        app.handle_action(Action::VimEnterCommand);
        for ch in "addtag RELEASE".chars() {
            app.handle_action(Action::VimCommandChar(ch));
        }
        app.handle_action(Action::VimExecuteCommand);
        assert_eq!(app.left_pane.editor.text(), "[RELEASE]\nbody");

        // Command Palette includes `:addtag` dynamically!
        app.handle_action(Action::OpenPalette);
        if let ActiveModal::Palette(ref p) = app.active_modal {
            assert!(p.commands.iter().any(|c| c.title.contains(":addtag")));
        } else {
            panic!("expected palette modal");
        }
        app.close_modal();

        // Inline `:lua` mutates live settings.
        app.handle_action(Action::EvalLua("reflex.set('soft_wrap', true)".to_string()));
        assert!(app.soft_wrap);

        // Mode switch fires `on_mode` hook!
        app.handle_action(Action::ToggleEditorMode);
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.message.contains("HookMode:standard"))
        );

        // Saving fires `on_save` hook!
        let out_file = dir.join("saved.txt");
        app.handle_action(Action::SavePaneAs(out_file));
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.message.contains("HookSaved:2"))
        );

        // Hot reload via `:reloadlua` picks up updated init.lua!
        std::fs::write(
            dir.join("init.lua"),
            r#"reflex.statusline(function() return "RELOADED" end)"#,
        )
        .unwrap();
        app.handle_action(Action::ReloadLua);
        assert_eq!(
            app.plugin_host.cached_statusline,
            vec!["RELOADED".to_string()]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn section9_three_way_merge_conflicts_resolution_and_mergetool_abort() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_merge3_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let local_p = dir.join("local.txt");
        let base_p = dir.join("base.txt");
        let remote_p = dir.join("remote.txt");
        let merged_p = dir.join("merged.txt");

        std::fs::write(&base_p, "top\nshared\nmid\nkeep\nbottom\n").unwrap();
        std::fs::write(&local_p, "top_local\nshared\nmid_local\nkeep\nbottom\n").unwrap();
        std::fs::write(&remote_p, "top\nshared\nmid_remote\nkeep\nbottom_remote\n").unwrap();

        let mut app = AppState::new(AppConfig {
            left_path: Some(local_p),
            base_path: Some(base_p),
            right_path: Some(remote_p),
            merge_output_path: Some(merged_p.clone()),
            merge_mode: true,
            ..AppConfig::default()
        });

        assert_eq!(app.layout_kind, LayoutKind::ThreeWay);
        assert_eq!(app.active_pane, PaneId::Base);
        assert_eq!(app.merge_conflicts.len(), 1);
        assert!(app.base_pane.editor.text().contains("top_local"));
        assert!(app.base_pane.editor.text().contains("bottom_remote"));
        assert!(app.base_pane.editor.text().contains("<<<<<<< LOCAL"));

        // Jump to conflict (`]x`) and resolve with REMOTE (`Alt+3`).
        send_keys(
            &mut app,
            &[
                (KeyCode::Char(']'), KeyModifiers::NONE),
                (KeyCode::Char('x'), KeyModifiers::NONE),
                (KeyCode::Char('3'), KeyModifiers::ALT),
            ],
        );
        assert_eq!(app.merge_conflicts.len(), 0);
        assert_eq!(
            app.base_pane.editor.text(),
            "top_local\nshared\nmid_remote\nkeep\nbottom_remote"
        );

        // Single undo restores the conflict block!
        app.handle_action(Action::Undo);
        assert_eq!(app.merge_conflicts.len(), 1);

        // Take BOTH (`Alt+4`) and save to `$MERGED`!
        send_keys(&mut app, &[(KeyCode::Char('4'), KeyModifiers::ALT)]);
        assert_eq!(app.merge_conflicts.len(), 0);
        app.handle_action(Action::SavePane);
        let saved = std::fs::read_to_string(&merged_p).expect("read merged output");
        assert_eq!(
            saved,
            "top_local\nshared\nmid_local\nmid_remote\nkeep\nbottom_remote\n"
        );

        // `:cq` aborts with non-zero exit code for `git mergetool`!
        app.handle_action(Action::AbortMergeQuit);
        assert!(app.should_quit);
        assert_eq!(app.exit_code, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
