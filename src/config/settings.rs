use ratatui::widgets::{BorderType, Borders};
use serde::{Deserialize, Serialize};

use crate::app::{EditorModeKind, LayoutKind};
use crate::diff::{CompareMode, DiffAlgorithm, DiffOptions, IntraLineMode};

/// Embedded default `reflex.toml` configuration shipped with Reflex.
pub const DEFAULT_REFLEX_TOML: &str = include_str!("../../config/default_reflex.toml");

/// Line number gutter rendering mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineNumberStyle {
    #[default]
    Absolute,
    Relative,
    None,
}

impl LineNumberStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Absolute => "absolute",
            Self::Relative => "relative",
            Self::None => "none",
        }
    }
}

/// Box border drawing style for panes, minimap, and modals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    #[default]
    Rounded,
    Plain,
    Double,
    Thick,
    None,
}

impl BorderStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rounded => "rounded",
            Self::Plain => "plain",
            Self::Double => "double",
            Self::Thick => "thick",
            Self::None => "none",
        }
    }

    pub const fn to_ratatui(self) -> (Borders, BorderType) {
        match self {
            Self::Rounded => (Borders::ALL, BorderType::Rounded),
            Self::Plain => (Borders::ALL, BorderType::Plain),
            Self::Double => (Borders::ALL, BorderType::Double),
            Self::Thick => (Borders::ALL, BorderType::Thick),
            Self::None => (Borders::NONE, BorderType::Plain),
        }
    }

    pub const fn modal_border_type(self) -> BorderType {
        match self {
            Self::Rounded => BorderType::Rounded,
            Self::Plain | Self::None => BorderType::Plain,
            Self::Double => BorderType::Double,
            Self::Thick => BorderType::Thick,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub mode: EditorModeKind,
    pub tab_width: usize,
    pub expand_tabs: bool,
    pub line_numbers: LineNumberStyle,
    pub soft_wrap: bool,
    pub show_whitespace: bool,
    pub syntax_highlight: bool,
    pub confirm_quit_dirty: bool,
    pub sync_scroll: bool,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            mode: EditorModeKind::Vim,
            tab_width: 4,
            expand_tabs: true,
            line_numbers: LineNumberStyle::Absolute,
            soft_wrap: false,
            show_whitespace: false,
            syntax_highlight: true,
            confirm_quit_dirty: true,
            sync_scroll: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffSettings {
    pub compare_mode: CompareMode,
    pub algorithm: DiffAlgorithm,
    pub intra_line: IntraLineMode,
    pub debounce_ms: u64,
    pub ignore_whitespace: bool,
    pub ignore_space_change: bool,
    pub ignore_case: bool,
    pub ignore_blank_lines: bool,
    pub paired_modified: bool,
    pub fold_unchanged: bool,
    pub fold_context_lines: usize,
}

impl Default for DiffSettings {
    fn default() -> Self {
        Self {
            compare_mode: CompareMode::GitDiff,
            algorithm: DiffAlgorithm::Histogram,
            intra_line: IntraLineMode::Word,
            debounce_ms: 25,
            ignore_whitespace: false,
            ignore_space_change: false,
            ignore_case: false,
            ignore_blank_lines: false,
            paired_modified: true,
            fold_unchanged: false,
            fold_context_lines: 3,
        }
    }
}

impl DiffSettings {
    pub fn to_diff_options(&self) -> DiffOptions {
        DiffOptions {
            compare_mode: self.compare_mode,
            algorithm: self.algorithm,
            intra_line: self.intra_line,
            ignore_whitespace: self.ignore_whitespace,
            ignore_space_change: self.ignore_space_change,
            ignore_case: self.ignore_case,
            ignore_blank_lines: self.ignore_blank_lines,
            paired_modified: self.paired_modified,
            debounce_ms: self.debounce_ms,
            ..DiffOptions::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub layout: LayoutKind,
    pub border_style: BorderStyle,
    pub show_minimap: bool,
    pub show_keyhints: bool,
    pub mouse_enabled: bool,
    pub theme: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            layout: LayoutKind::SideBySide,
            border_style: BorderStyle::Rounded,
            show_minimap: true,
            show_keyhints: true,
            mouse_enabled: true,
            theme: "btop-midnight".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardSettings {
    pub osc52_fallback: bool,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            osc52_fallback: true,
        }
    }
}

/// Complete strongly-typed configuration corresponding to `reflex.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub editor: EditorSettings,
    pub diff: DiffSettings,
    pub ui: UiSettings,
    pub clipboard: ClipboardSettings,
}

impl Settings {
    /// Parses the embedded `config/default_reflex.toml`, falling back to `Settings::default()`.
    pub fn embedded_default() -> Self {
        let mut s = toml::from_str::<Settings>(DEFAULT_REFLEX_TOML).unwrap_or_default();
        s.sanitize();
        s
    }

    /// Clamps numeric fields to safe runtime ranges.
    pub fn sanitize(&mut self) {
        self.editor.tab_width = self.editor.tab_width.clamp(1, 16);
        self.diff.debounce_ms = self.diff.debounce_ms.min(2_000);
        self.diff.fold_context_lines = self.diff.fold_context_lines.min(50);
        if self.ui.theme.trim().is_empty() {
            self.ui.theme = "btop-midnight".to_string();
        }
    }

    /// Merges a partial TOML overlay into `self`, leaving omitted fields intact.
    pub fn merge_partial(&mut self, partial: PartialSettings) {
        if let Some(ed) = partial.editor {
            if let Some(v) = ed.mode {
                self.editor.mode = v;
            }
            if let Some(v) = ed.tab_width {
                self.editor.tab_width = v;
            }
            if let Some(v) = ed.expand_tabs {
                self.editor.expand_tabs = v;
            }
            if let Some(v) = ed.line_numbers {
                self.editor.line_numbers = v;
            }
            if let Some(v) = ed.soft_wrap {
                self.editor.soft_wrap = v;
            }
            if let Some(v) = ed.show_whitespace {
                self.editor.show_whitespace = v;
            }
            if let Some(v) = ed.syntax_highlight {
                self.editor.syntax_highlight = v;
            }
            if let Some(v) = ed.confirm_quit_dirty {
                self.editor.confirm_quit_dirty = v;
            }
            if let Some(v) = ed.sync_scroll {
                self.editor.sync_scroll = v;
            }
        }
        if let Some(diff) = partial.diff {
            if let Some(v) = diff.compare_mode {
                self.diff.compare_mode = v;
            }
            if let Some(v) = diff.algorithm {
                self.diff.algorithm = v;
            }
            if let Some(v) = diff.intra_line {
                self.diff.intra_line = v;
            }
            if let Some(v) = diff.debounce_ms {
                self.diff.debounce_ms = v;
            }
            if let Some(v) = diff.ignore_whitespace {
                self.diff.ignore_whitespace = v;
            }
            if let Some(v) = diff.ignore_space_change {
                self.diff.ignore_space_change = v;
            }
            if let Some(v) = diff.ignore_case {
                self.diff.ignore_case = v;
            }
            if let Some(v) = diff.ignore_blank_lines {
                self.diff.ignore_blank_lines = v;
            }
            if let Some(v) = diff.paired_modified {
                self.diff.paired_modified = v;
            }
            if let Some(v) = diff.fold_unchanged {
                self.diff.fold_unchanged = v;
            }
            if let Some(v) = diff.fold_context_lines {
                self.diff.fold_context_lines = v;
            }
        }
        if let Some(ui) = partial.ui {
            if let Some(v) = ui.layout {
                self.ui.layout = v;
            }
            if let Some(v) = ui.border_style {
                self.ui.border_style = v;
            }
            if let Some(v) = ui.show_minimap {
                self.ui.show_minimap = v;
            }
            if let Some(v) = ui.show_keyhints {
                self.ui.show_keyhints = v;
            }
            if let Some(v) = ui.mouse_enabled {
                self.ui.mouse_enabled = v;
            }
            if let Some(v) = ui.theme {
                self.ui.theme = v;
            }
        }
        if let Some(cb) = partial.clipboard
            && let Some(v) = cb.osc52_fallback
        {
            self.clipboard.osc52_fallback = v;
        }
        self.sanitize();
    }

    /// Parses a user's `reflex.toml` string and merges it into `self`.
    pub fn apply_toml_str(&mut self, toml_str: &str) -> Result<(), toml::de::Error> {
        let partial: PartialSettings = toml::from_str(toml_str)?;
        self.merge_partial(partial);
        Ok(())
    }

    /// Serializes `self` into a clean, human-readable `reflex.toml` document.
    pub fn to_toml_string(&self) -> Result<String, toml::ser::Error> {
        let body = toml::to_string_pretty(self)?;
        Ok(format!(
            "# Reflex configuration (saved from Reflex)\n\n{body}"
        ))
    }
}

/// Partial TOML overlay for `reflex.toml` allowing users to override any subset of fields.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialSettings {
    pub editor: Option<PartialEditorSettings>,
    pub diff: Option<PartialDiffSettings>,
    pub ui: Option<PartialUiSettings>,
    pub clipboard: Option<PartialClipboardSettings>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialEditorSettings {
    pub mode: Option<EditorModeKind>,
    pub tab_width: Option<usize>,
    pub expand_tabs: Option<bool>,
    pub line_numbers: Option<LineNumberStyle>,
    pub soft_wrap: Option<bool>,
    pub show_whitespace: Option<bool>,
    pub syntax_highlight: Option<bool>,
    pub confirm_quit_dirty: Option<bool>,
    pub sync_scroll: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialDiffSettings {
    pub compare_mode: Option<CompareMode>,
    pub algorithm: Option<DiffAlgorithm>,
    pub intra_line: Option<IntraLineMode>,
    pub debounce_ms: Option<u64>,
    pub ignore_whitespace: Option<bool>,
    pub ignore_space_change: Option<bool>,
    pub ignore_case: Option<bool>,
    pub ignore_blank_lines: Option<bool>,
    pub paired_modified: Option<bool>,
    pub fold_unchanged: Option<bool>,
    pub fold_context_lines: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialUiSettings {
    pub layout: Option<LayoutKind>,
    pub border_style: Option<BorderStyle>,
    pub show_minimap: Option<bool>,
    pub show_keyhints: Option<bool>,
    pub mouse_enabled: Option<bool>,
    pub theme: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialClipboardSettings {
    pub osc52_fallback: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_default_toml_parses_cleanly() {
        let s = Settings::embedded_default();
        assert_eq!(s.editor.mode, EditorModeKind::Vim);
        assert_eq!(s.editor.tab_width, 4);
        assert_eq!(s.editor.line_numbers, LineNumberStyle::Absolute);
        assert_eq!(s.diff.algorithm, DiffAlgorithm::Histogram);
        assert_eq!(s.diff.intra_line, IntraLineMode::Word);
        assert_eq!(s.diff.debounce_ms, 25);
        assert_eq!(s.ui.layout, LayoutKind::SideBySide);
        assert_eq!(s.ui.border_style, BorderStyle::Rounded);
        assert_eq!(s.ui.theme, "btop-midnight");
        assert!(s.clipboard.osc52_fallback);
    }

    #[test]
    fn partial_override_merges_without_clobbering_unspecified_fields() {
        let mut s = Settings::embedded_default();
        s.apply_toml_str(
            r#"
            [editor]
            mode = "standard"
            tab_width = 2
            show_whitespace = true

            [diff]
            algorithm = "myers"
            ignore_whitespace = true

            [ui]
            theme = "tokyonight"
            border_style = "double"
            show_minimap = false
            "#,
        )
        .expect("parse partial settings");

        assert_eq!(s.editor.mode, EditorModeKind::Standard);
        assert_eq!(s.editor.tab_width, 2);
        assert!(s.editor.show_whitespace);
        assert!(s.editor.expand_tabs); // untouched default
        assert!(s.editor.sync_scroll); // untouched default
        assert_eq!(s.diff.algorithm, DiffAlgorithm::Myers);
        assert!(s.diff.ignore_whitespace);
        assert_eq!(s.diff.fold_context_lines, 3); // untouched default
        assert_eq!(s.ui.theme, "tokyonight");
        assert_eq!(s.ui.border_style, BorderStyle::Double);
        assert!(!s.ui.show_minimap);
        assert!(s.ui.show_keyhints); // untouched default
    }

    #[test]
    fn settings_roundtrip_toml_serialization() {
        let mut s = Settings::embedded_default();
        s.editor.mode = EditorModeKind::Standard;
        s.editor.soft_wrap = true;
        s.diff.ignore_whitespace = true;
        s.ui.layout = LayoutKind::Unified;
        s.ui.theme = "nord".to_string();

        let serialized = s.to_toml_string().expect("serialize settings");
        let mut reloaded = Settings::embedded_default();
        reloaded
            .apply_toml_str(&serialized)
            .expect("re-parse serialized settings");
        assert_eq!(reloaded, s);
    }
}
