use std::collections::{BTreeMap, HashMap};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::Deserialize;

use crate::action::{Action, InsertEntry, Motion};
use crate::app::{EditorModeKind, LayoutKind, PaneId};
use crate::diff::merge3::MergeChoice;

/// Embedded default `keymap.toml` shipped with Reflex.
pub const DEFAULT_KEYMAP_TOML: &str = include_str!("../../config/default_keymap.toml");

/// Input context scoping keybindings in `keymap.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyContext {
    Global,
    Normal,
    Insert,
    Visual,
    Standard,
    Picker,
}

impl KeyContext {
    pub const fn index(self) -> usize {
        match self {
            Self::Global => 0,
            Self::Normal => 1,
            Self::Insert => 2,
            Self::Visual => 3,
            Self::Standard => 4,
            Self::Picker => 5,
        }
    }

    pub const fn section_name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Normal => "normal",
            Self::Insert => "insert",
            Self::Visual => "visual",
            Self::Standard => "standard",
            Self::Picker => "picker",
        }
    }
}

/// Canonicalized single keystroke used as trie edge keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyStroke {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyStroke {
    /// Normalizes a terminal `KeyEvent` into a canonical `KeyStroke`.
    ///
    /// - For modified `Char(c)` (`Ctrl` or `Alt`), lowercases `c` and preserves `CONTROL | ALT | SHIFT`.
    /// - For unmodified `Char(c)`, preserves exact character case (e.g. `'R'` vs `'r'`, `'?'`)
    ///   and strips redundant `SHIFT` so synthetic and real terminal events match identically.
    /// - For non-character keys (`Up`, `F(3)`, `Tab`, ...), preserves `CONTROL | ALT | SHIFT`.
    pub fn from_key_event(event: KeyEvent) -> Self {
        let mut mods =
            event.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        match event.code {
            KeyCode::Char(c) => {
                if mods.contains(KeyModifiers::CONTROL) || mods.contains(KeyModifiers::ALT) {
                    if c.is_ascii_uppercase() {
                        mods |= KeyModifiers::SHIFT;
                    }
                    Self {
                        code: KeyCode::Char(c.to_ascii_lowercase()),
                        modifiers: mods,
                    }
                } else {
                    Self {
                        code: KeyCode::Char(c),
                        modifiers: KeyModifiers::NONE,
                    }
                }
            }
            KeyCode::BackTab => Self {
                code: KeyCode::BackTab,
                modifiers: mods - KeyModifiers::SHIFT,
            },
            other => Self {
                code: other,
                modifiers: mods,
            },
        }
    }

    /// Parses a single key token such as `"ctrl+s"`, `"ctrl+shift+s"`, `"<space>"`, `"f2"`,
    /// `"alt+down"`, `"R"`, `"]"`, `"<c-w>"`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("empty key token".to_string());
        }

        // Single literal character (including `<`, `>`, `+`, `-`, `:`, `?`, `]`, `[`, `R`, `r`).
        if trimmed.chars().count() == 1 {
            let ch = trimmed.chars().next().unwrap();
            return Ok(Self {
                code: KeyCode::Char(ch),
                modifiers: KeyModifiers::NONE,
            });
        }

        // Strip optional angle brackets (`<space>`, `<c-s>`, `<a-down>`, `<cr>`).
        let inner = if trimmed.starts_with('<') && trimmed.ends_with('>') && trimmed.len() >= 3 {
            &trimmed[1..trimmed.len() - 1]
        } else {
            trimmed
        };

        // Split modifier prefixes on `+` or `-` (taking care to keep trailing `+`/`-` key literal).
        let mut modifiers = KeyModifiers::NONE;
        let parts = split_key_parts(inner);
        if parts.is_empty() {
            return Err(format!("invalid key specification: \"{raw}\""));
        }

        let key_part = parts[parts.len() - 1];
        for &m in &parts[..parts.len() - 1] {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "c" => modifiers |= KeyModifiers::CONTROL,
                "alt" | "meta" | "a" | "m" => modifiers |= KeyModifiers::ALT,
                "shift" | "s" => modifiers |= KeyModifiers::SHIFT,
                other => {
                    return Err(format!("unknown key modifier \"{other}\" in \"{raw}\""));
                }
            }
        }

        let code = parse_key_code(key_part, &mut modifiers)?;
        Ok(Self::from_key_event(KeyEvent::new(code, modifiers)))
    }

    /// Formats a keystroke nicely for footer chord indicators and help text.
    pub fn display_label(self) -> String {
        let mut out = String::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            out.push_str("Ctrl+");
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            out.push_str("Alt+");
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            out.push_str("Shift+");
        }
        match self.code {
            KeyCode::Char(' ') => out.push_str("<Space>"),
            KeyCode::Char(c) => out.push(c),
            KeyCode::Enter => out.push_str("Enter"),
            KeyCode::Esc => out.push_str("Esc"),
            KeyCode::Tab => out.push_str("Tab"),
            KeyCode::BackTab => out.push_str("Shift+Tab"),
            KeyCode::Backspace => out.push_str("Backspace"),
            KeyCode::Delete => out.push_str("Del"),
            KeyCode::Left => out.push('←'),
            KeyCode::Right => out.push('→'),
            KeyCode::Up => out.push('↑'),
            KeyCode::Down => out.push('↓'),
            KeyCode::Home => out.push_str("Home"),
            KeyCode::End => out.push_str("End"),
            KeyCode::PageUp => out.push_str("PgUp"),
            KeyCode::PageDown => out.push_str("PgDn"),
            KeyCode::F(n) => out.push_str(&format!("F{n}")),
            other => out.push_str(&format!("{other:?}")),
        }
        out
    }
}

fn split_key_parts(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let sep = if s.contains('+') {
        '+'
    } else if s.contains('-') {
        '-'
    } else {
        return vec![s];
    };

    // Handle literal trailing separator like `ctrl++` or `ctrl+-`.
    if let Some(prefix) = s.strip_suffix(sep) {
        let mut parts: Vec<&str> = prefix.split(sep).filter(|p| !p.is_empty()).collect();
        parts.push(if sep == '+' { "+" } else { "-" });
        return parts;
    }

    s.split(sep).filter(|p| !p.is_empty()).collect()
}

fn parse_key_code(token: &str, modifiers: &mut KeyModifiers) -> Result<KeyCode, String> {
    if token.chars().count() == 1 {
        let ch = token.chars().next().unwrap();
        if modifiers.contains(KeyModifiers::SHIFT)
            && !modifiers.contains(KeyModifiers::CONTROL)
            && !modifiers.contains(KeyModifiers::ALT)
            && ch.is_ascii_alphabetic()
        {
            *modifiers -= KeyModifiers::SHIFT;
            return Ok(KeyCode::Char(ch.to_ascii_uppercase()));
        }
        return Ok(KeyCode::Char(ch));
    }

    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "space" | "spc" => Ok(KeyCode::Char(' ')),
        "enter" | "cr" | "return" => Ok(KeyCode::Enter),
        "esc" | "escape" => Ok(KeyCode::Esc),
        "tab" => Ok(KeyCode::Tab),
        "backtab" => Ok(KeyCode::BackTab),
        "backspace" | "bs" => Ok(KeyCode::Backspace),
        "delete" | "del" => Ok(KeyCode::Delete),
        "insert" | "ins" => Ok(KeyCode::Insert),
        "home" => Ok(KeyCode::Home),
        "end" => Ok(KeyCode::End),
        "pageup" | "pgup" => Ok(KeyCode::PageUp),
        "pagedown" | "pgdn" | "pgdown" => Ok(KeyCode::PageDown),
        "up" => Ok(KeyCode::Up),
        "down" => Ok(KeyCode::Down),
        "left" => Ok(KeyCode::Left),
        "right" => Ok(KeyCode::Right),
        "plus" => Ok(KeyCode::Char('+')),
        "minus" => Ok(KeyCode::Char('-')),
        _ => {
            if let Some(num) = lower.strip_prefix('f')
                && let Ok(n) = num.parse::<u8>()
                && (1..=24).contains(&n)
            {
                return Ok(KeyCode::F(n));
            }
            Err(format!("unknown key name \"{token}\""))
        }
    }
}

/// Parses a whitespace-separated multi-key chord such as `"] c"`, `"d o"`, `"<space> m"`.
pub fn parse_chord(raw: &str) -> Result<Vec<KeyStroke>, String> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    if tokens.is_empty() {
        return Err("empty key chord".to_string());
    }
    let mut chord = Vec::with_capacity(tokens.len());
    for tok in tokens {
        chord.push(KeyStroke::parse(tok)?);
    }
    Ok(chord)
}

/// Maps a named action string from `keymap.toml` to a typed `Action`.
pub fn action_from_name(name: &str) -> Option<Action> {
    let normalized = name.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "" | "noop" | "none" | "unbind" => Some(Action::Noop),

        // App & Modals
        "app.quit" | "quit" => Some(Action::RequestQuit),
        "app.force_quit" | "force_quit" => Some(Action::ForceQuit),
        "menu.toggle" => Some(Action::ToggleMenu),
        "menu.save_config" | "config.save" => Some(Action::SaveConfig),
        "palette.open" => Some(Action::OpenPalette),
        "help.toggle" => Some(Action::ToggleHelp),
        "dismiss" => Some(Action::Dismiss),

        // Pane & File
        "pane.save" => Some(Action::SavePane),
        "pane.save_as" => Some(Action::OpenSaveAs),
        "pane.save_all" => Some(Action::SaveAll),
        "pane.toggle_focus" => Some(Action::ToggleFocusPane),
        "pane.focus_left" => Some(Action::FocusPane(PaneId::Left)),
        "pane.focus_base" => Some(Action::FocusPane(PaneId::Base)),
        "pane.focus_right" => Some(Action::FocusPane(PaneId::Right)),
        "pane.swap" => Some(Action::SwapPanes),
        "pane.copy_all" => Some(Action::CopyPaneAll),
        "pane.paste_replace" => Some(Action::PasteReplacePane),
        "pane.copy_selection" => Some(Action::CopySelection),
        "pane.cut_selection" => Some(Action::CutSelection),
        "pane.paste" => Some(Action::PasteClipboard),

        // File Picker
        "picker.open" => Some(Action::OpenFilePicker),
        "picker.close" => Some(Action::Dismiss),
        "picker.up" => Some(Action::FilePickerMove(-1)),
        "picker.down" => Some(Action::FilePickerMove(1)),
        "picker.page_up" => Some(Action::FilePickerMove(-10)),
        "picker.page_down" => Some(Action::FilePickerMove(10)),
        "picker.activate" => Some(Action::FilePickerActivate),
        "picker.parent" => Some(Action::FilePickerParent),
        "picker.toggle_hidden" => Some(Action::FilePickerToggleHidden),

        // Mode
        "mode.toggle" => Some(Action::ToggleEditorMode),
        "mode.vim" => Some(Action::SetEditorMode(EditorModeKind::Vim)),
        "mode.standard" => Some(Action::SetEditorMode(EditorModeKind::Standard)),

        // UI & Themes
        "ui.toggle_wrap" => Some(Action::ToggleSoftWrap),
        "ui.toggle_layout" => Some(Action::ToggleLayout),
        "ui.layout_side_by_side" => Some(Action::SetLayout(LayoutKind::SideBySide)),
        "ui.layout_top_bottom" => Some(Action::SetLayout(LayoutKind::TopBottom)),
        "ui.layout_unified" => Some(Action::SetLayout(LayoutKind::Unified)),
        "ui.layout_three_way" | "ui.layout_merge" => Some(Action::SetLayout(LayoutKind::ThreeWay)),
        "ui.toggle_sync_scroll" => Some(Action::ToggleSyncScroll),
        "ui.toggle_fold" => Some(Action::ToggleFoldUnchanged),
        "ui.toggle_fold_at_cursor" => Some(Action::ToggleFoldAtCursor),
        "ui.expand_all_folds" => Some(Action::ExpandAllFolds),
        "ui.collapse_all_folds" => Some(Action::CollapseAllFolds),
        "ui.toggle_whitespace" => Some(Action::ToggleShowWhitespace),
        "ui.toggle_syntax" => Some(Action::ToggleSyntaxHighlight),
        "ui.cycle_line_numbers" => Some(Action::CycleLineNumbers),
        "ui.cycle_border_style" => Some(Action::CycleBorderStyle),
        "ui.toggle_minimap" => Some(Action::ToggleMinimap),
        "ui.theme_next" => Some(Action::ThemeNext),
        "ui.theme_prev" => Some(Action::ThemePrev),
        "ui.reset_split" => Some(Action::ResetSplitRatio),

        // Transform Pipelines & Lua Plugins
        "transform.open" => Some(Action::OpenTransformModal),
        "lua.reload" => Some(Action::ReloadLua),

        // 3-Way Merge Conflict Navigation & Resolution
        "merge.next_conflict" => Some(Action::MergeNextConflict),
        "merge.prev_conflict" => Some(Action::MergePrevConflict),
        "merge.take_local" => Some(Action::MergeResolveConflict(MergeChoice::Local)),
        "merge.take_base" => Some(Action::MergeResolveConflict(MergeChoice::Base)),
        "merge.take_remote" => Some(Action::MergeResolveConflict(MergeChoice::Remote)),
        "merge.take_both" => Some(Action::MergeResolveConflict(MergeChoice::Both)),
        "merge.abort" => Some(Action::AbortMergeQuit),

        // Diff
        "diff.next_hunk" => Some(Action::DiffNextHunk),
        "diff.prev_hunk" => Some(Action::DiffPrevHunk),
        "diff.put_hunk" => Some(Action::DiffPutHunk),
        "diff.obtain_hunk" => Some(Action::DiffObtainHunk),
        "diff.push_to_right" => Some(Action::DiffPushLeftToRight),
        "diff.push_to_left" => Some(Action::DiffPushRightToLeft),
        "diff.toggle_ignore_whitespace" => Some(Action::ToggleIgnoreWhitespace),
        "diff.toggle_ignore_case" => Some(Action::ToggleIgnoreCase),
        "diff.toggle_pairing" => Some(Action::ToggleDiffPairing),
        "diff.toggle_compare_mode" => Some(Action::ToggleCompareMode),
        "diff.refresh" => Some(Action::RefreshDiff),
        "diff.copy_patch" => Some(Action::CopyPatch),
        "diff.export_patch" => Some(Action::OpenExportPatch),

        // Search
        "search.open" => Some(Action::OpenSearch),
        "search.next" => Some(Action::SearchNext),
        "search.prev" => Some(Action::SearchPrev),
        "search.clear" => Some(Action::SearchClear),

        // Cursor & Editing
        "cursor.left" => Some(Action::Move {
            motion: Motion::Left,
            count: 1,
            extend_selection: false,
        }),
        "cursor.right" => Some(Action::Move {
            motion: Motion::Right,
            count: 1,
            extend_selection: false,
        }),
        "cursor.up" => Some(Action::Move {
            motion: Motion::Up,
            count: 1,
            extend_selection: false,
        }),
        "cursor.down" => Some(Action::Move {
            motion: Motion::Down,
            count: 1,
            extend_selection: false,
        }),
        "cursor.line_start" => Some(Action::Move {
            motion: Motion::LineStart,
            count: 1,
            extend_selection: false,
        }),
        "cursor.first_non_ws" => Some(Action::Move {
            motion: Motion::FirstNonWhitespace,
            count: 1,
            extend_selection: false,
        }),
        "cursor.line_end" => Some(Action::Move {
            motion: Motion::LineEnd,
            count: 1,
            extend_selection: false,
        }),
        "cursor.doc_start" => Some(Action::Move {
            motion: Motion::DocStart,
            count: 1,
            extend_selection: false,
        }),
        "cursor.doc_end" => Some(Action::Move {
            motion: Motion::DocEnd,
            count: 1,
            extend_selection: false,
        }),
        "cursor.word_forward" => Some(Action::Move {
            motion: Motion::WordForward,
            count: 1,
            extend_selection: false,
        }),
        "cursor.word_backward" => Some(Action::Move {
            motion: Motion::WordBackward,
            count: 1,
            extend_selection: false,
        }),
        "cursor.word_end" => Some(Action::Move {
            motion: Motion::WordEnd,
            count: 1,
            extend_selection: false,
        }),
        "cursor.page_up" => Some(Action::Move {
            motion: Motion::PageUp,
            count: 1,
            extend_selection: false,
        }),
        "cursor.page_down" => Some(Action::Move {
            motion: Motion::PageDown,
            count: 1,
            extend_selection: false,
        }),
        "cursor.half_page_up" => Some(Action::Move {
            motion: Motion::HalfPageUp,
            count: 1,
            extend_selection: false,
        }),
        "cursor.half_page_down" => Some(Action::Move {
            motion: Motion::HalfPageDown,
            count: 1,
            extend_selection: false,
        }),

        "edit.undo" => Some(Action::Undo),
        "edit.redo" => Some(Action::Redo),
        "edit.select_all" => Some(Action::SelectAll),

        // Vim transitions
        "vim.enter_insert" => Some(Action::VimEnterInsert(InsertEntry::AtCursor)),
        "vim.enter_insert_after" => Some(Action::VimEnterInsert(InsertEntry::AfterCursor)),
        "vim.enter_insert_line_start" => Some(Action::VimEnterInsert(InsertEntry::LineStart)),
        "vim.enter_insert_line_end" => Some(Action::VimEnterInsert(InsertEntry::LineEnd)),
        "vim.open_below" => Some(Action::VimEnterInsert(InsertEntry::OpenBelow)),
        "vim.open_above" => Some(Action::VimEnterInsert(InsertEntry::OpenAbove)),
        "vim.enter_visual" => Some(Action::VimEnterVisual { linewise: false }),
        "vim.enter_visual_line" => Some(Action::VimEnterVisual { linewise: true }),
        "vim.enter_command" => Some(Action::VimEnterCommand),
        "vim.exit_to_normal" => Some(Action::VimExitToNormal),

        _ => None,
    }
}

/// Recursive prefix trie node for multi-key chord lookup.
#[derive(Debug, Clone, Default)]
struct TrieNode {
    action: Option<Action>,
    children: HashMap<KeyStroke, TrieNode>,
}

impl TrieNode {
    fn insert(&mut self, chord: &[KeyStroke], action: Action) {
        if let Some((&first, rest)) = chord.split_first() {
            self.children.entry(first).or_default().insert(rest, action);
        } else {
            self.action = Some(action);
        }
    }

    fn remove(&mut self, chord: &[KeyStroke]) -> bool {
        if let Some((&first, rest)) = chord.split_first() {
            if let Some(child) = self.children.get_mut(&first) {
                let empty = child.remove(rest);
                if empty {
                    self.children.remove(&first);
                }
            }
        } else {
            self.action = None;
        }
        self.action.is_none() && self.children.is_empty()
    }

    fn lookup(&self, chord: &[KeyStroke]) -> Option<&TrieNode> {
        let mut node = self;
        for &stroke in chord {
            node = node.children.get(&stroke)?;
        }
        Some(node)
    }
}

/// Context-scoped chord trie parsed from `default_keymap.toml` + user `keymap.toml`.
#[derive(Debug, Clone)]
pub struct Keymap {
    tries: [TrieNode; 6],
    /// Raw binding table per context (`chord_str -> action_name`) for help rendering & inspection.
    bindings: [BTreeMap<String, String>; 6],
}

impl Default for Keymap {
    fn default() -> Self {
        Self::embedded_default()
    }
}

#[derive(Debug, Default, Deserialize)]
struct KeymapTomlFile {
    #[serde(default)]
    global: BTreeMap<String, String>,
    #[serde(default)]
    normal: BTreeMap<String, String>,
    #[serde(default)]
    insert: BTreeMap<String, String>,
    #[serde(default)]
    visual: BTreeMap<String, String>,
    #[serde(default)]
    standard: BTreeMap<String, String>,
    #[serde(default)]
    picker: BTreeMap<String, String>,
}

impl Keymap {
    pub fn empty() -> Self {
        Self {
            tries: Default::default(),
            bindings: Default::default(),
        }
    }

    pub fn embedded_default() -> Self {
        let mut km = Self::empty();
        let _ = km.apply_toml_str(DEFAULT_KEYMAP_TOML);
        km
    }

    /// Binds a key chord in `ctx`. Binding to `"noop"` or `""` explicitly unbinds that chord
    /// (preventing a previously loaded default binding from firing).
    pub fn bind_str(&mut self, ctx: KeyContext, chord_str: &str, action_name: &str) -> Result<(), String> {
        let chord = parse_chord(chord_str)?;
        let action = action_from_name(action_name)
            .ok_or_else(|| format!("unknown action \"{action_name}\""))?;

        let idx = ctx.index();
        let norm_name = action_name.trim().to_ascii_lowercase();
        if matches!(norm_name.as_str(), "" | "noop" | "none" | "unbind") {
            self.tries[idx].remove(&chord);
            self.bindings[idx].remove(chord_str);
            // Also remove any previous spelling that parses to the same chord.
            self.bindings[idx].retain(|k, _| parse_chord(k).ok().as_deref() != Some(&chord));
        } else {
            self.tries[idx].insert(&chord, action);
            self.bindings[idx].retain(|k, _| parse_chord(k).ok().as_deref() != Some(&chord));
            self.bindings[idx].insert(chord_str.to_string(), action_name.trim().to_string());
        }
        Ok(())
    }

    /// Merges a TOML keymap overlay on top of `self`.
    /// Returns any non-fatal warnings (unknown key syntax or unknown action names)
    /// while applying every valid entry cleanly.
    pub fn apply_toml_str(&mut self, toml_str: &str) -> Result<Vec<String>, toml::de::Error> {
        let parsed: KeymapTomlFile = toml::from_str(toml_str)?;
        let mut warnings = Vec::new();
        let sections = [
            (KeyContext::Global, parsed.global),
            (KeyContext::Normal, parsed.normal),
            (KeyContext::Insert, parsed.insert),
            (KeyContext::Visual, parsed.visual),
            (KeyContext::Standard, parsed.standard),
            (KeyContext::Picker, parsed.picker),
        ];
        for (ctx, map) in sections {
            for (chord_str, action_name) in map {
                if let Err(err) = self.bind_str(ctx, &chord_str, &action_name) {
                    warnings.push(format!(
                        "keymap [{}] \"{chord_str}\" = \"{action_name}\": {err}",
                        ctx.section_name()
                    ));
                }
            }
        }
        Ok(warnings)
    }

    /// Returns the active keybindings map for `ctx` (used to dynamically populate Help).
    pub fn bindings_for(&self, ctx: KeyContext) -> &BTreeMap<String, String> {
        &self.bindings[ctx.index()]
    }

    fn lookup(&self, ctx: KeyContext, strokes: &[KeyStroke]) -> Option<&TrieNode> {
        self.tries[ctx.index()].lookup(strokes)
    }
}

/// Result of feeding a single `KeyEvent` into `KeymapResolver`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChordResolution {
    /// Complete keybinding matched an `Action`.
    Matched(Action),
    /// Key is a prefix of one or more multi-key chords; waiting for the next key.
    Pending(String),
    /// No binding matched; returns all buffered `KeyEvent`s in order for fallback handling.
    Unmatched(Vec<KeyEvent>),
}

/// Stateful chord resolver wrapping an active `Keymap` and pending multi-key buffer.
#[derive(Debug, Clone, Default)]
pub struct KeymapResolver {
    pub keymap: Keymap,
    pending_events: Vec<KeyEvent>,
    pending_strokes: Vec<KeyStroke>,
    pending_ctx: Option<KeyContext>,
}

impl KeymapResolver {
    pub fn new(keymap: Keymap) -> Self {
        Self {
            keymap,
            pending_events: Vec::new(),
            pending_strokes: Vec::new(),
            pending_ctx: None,
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.pending_strokes.is_empty()
    }

    pub fn clear_pending(&mut self) {
        self.pending_events.clear();
        self.pending_strokes.clear();
        self.pending_ctx = None;
    }

    pub fn pending_label(&self) -> String {
        self.pending_strokes
            .iter()
            .map(|s| s.display_label())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Resolves `event` against `ctx` (and optionally `KeyContext::Global`).
    pub fn resolve(
        &mut self,
        ctx: KeyContext,
        event: KeyEvent,
        include_global: bool,
    ) -> ChordResolution {
        // If context changed while a chord was pending (e.g. via mouse), discard stale prefix.
        if let Some(prev_ctx) = self.pending_ctx
            && prev_ctx != ctx
        {
            self.clear_pending();
        }

        let stroke = KeyStroke::from_key_event(event);

        // Esc cancels an in-progress multi-key chord cleanly.
        if !self.pending_strokes.is_empty()
            && stroke.code == KeyCode::Esc
            && stroke.modifiers.is_empty()
        {
            self.clear_pending();
            let act = match ctx {
                KeyContext::Insert | KeyContext::Visual => Action::VimExitToNormal,
                _ => Action::Dismiss,
            };
            return ChordResolution::Matched(act);
        }

        let mut candidate = self.pending_strokes.clone();
        candidate.push(stroke);

        let ctx_node = self.keymap.lookup(ctx, &candidate);
        let global_node = if include_global && ctx != KeyContext::Global {
            self.keymap.lookup(KeyContext::Global, &candidate)
        } else {
            None
        };

        // Prefer context-specific matches over global matches.
        if let Some(res) = evaluate_node(ctx_node) {
            return self.commit_match(res, ctx, event, stroke);
        }
        if let Some(res) = evaluate_node(global_node) {
            return self.commit_match(res, ctx, event, stroke);
        }

        // Neither context nor global matched the extended sequence: replay buffered events.
        let mut replay = std::mem::take(&mut self.pending_events);
        self.pending_strokes.clear();
        self.pending_ctx = None;
        replay.push(event);
        ChordResolution::Unmatched(replay)
    }

    fn commit_match(
        &mut self,
        outcome: NodeOutcome,
        ctx: KeyContext,
        event: KeyEvent,
        stroke: KeyStroke,
    ) -> ChordResolution {
        match outcome {
            NodeOutcome::Matched(action) => {
                self.clear_pending();
                ChordResolution::Matched(action)
            }
            NodeOutcome::Pending => {
                self.pending_events.push(event);
                self.pending_strokes.push(stroke);
                self.pending_ctx = Some(ctx);
                ChordResolution::Pending(self.pending_label())
            }
        }
    }
}

enum NodeOutcome {
    Matched(Action),
    Pending,
}

fn evaluate_node(node: Option<&TrieNode>) -> Option<NodeOutcome> {
    let node = node?;
    if !node.children.is_empty() {
        Some(NodeOutcome::Pending)
    } else {
        node.action.clone().map(NodeOutcome::Matched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn parses_modifiers_special_keys_and_multi_key_chords() {
        let chord = parse_chord("<space> m").expect("parse space m");
        assert_eq!(chord.len(), 2);
        assert_eq!(chord[0].code, KeyCode::Char(' '));
        assert_eq!(chord[1].code, KeyCode::Char('m'));

        let ctrl_shift_s = KeyStroke::parse("ctrl+shift+s").expect("parse ctrl+shift+s");
        assert_eq!(
            ctrl_shift_s,
            KeyStroke::from_key_event(key(
                KeyCode::Char('S'),
                KeyModifiers::CONTROL | KeyModifiers::SHIFT
            ))
        );

        let z_upper_r = parse_chord("z R").expect("parse z R");
        assert_eq!(z_upper_r[0].code, KeyCode::Char('z'));
        assert_eq!(z_upper_r[1].code, KeyCode::Char('R'));
        assert_eq!(
            z_upper_r[1],
            KeyStroke::from_key_event(key(KeyCode::Char('R'), KeyModifiers::SHIFT))
        );
    }

    #[test]
    fn resolves_default_chords_and_replays_non_matching_prefixes() {
        let mut resolver = KeymapResolver::new(Keymap::embedded_default());

        // `] c` -> DiffNextHunk
        assert!(matches!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char(']'), KeyModifiers::NONE), true),
            ChordResolution::Pending(_)
        ));
        assert_eq!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('c'), KeyModifiers::NONE), true),
            ChordResolution::Matched(Action::DiffNextHunk)
        );

        // `d o` -> DiffObtainHunk
        assert!(matches!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('d'), KeyModifiers::NONE), true),
            ChordResolution::Pending(_)
        ));
        assert_eq!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('o'), KeyModifiers::NONE), true),
            ChordResolution::Matched(Action::DiffObtainHunk)
        );

        // `d w` -> not in chord trie -> replays `[d, w]` for Vim operator handling!
        assert!(matches!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('d'), KeyModifiers::NONE), true),
            ChordResolution::Pending(_)
        ));
        let replay =
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('w'), KeyModifiers::NONE), true);
        assert_eq!(
            replay,
            ChordResolution::Unmatched(vec![
                key(KeyCode::Char('d'), KeyModifiers::NONE),
                key(KeyCode::Char('w'), KeyModifiers::NONE),
            ])
        );
        assert!(!resolver.has_pending());
    }

    #[test]
    fn user_keymap_overrides_remaps_and_unbinds_cleanly_with_warnings_for_typos() {
        let mut km = Keymap::embedded_default();
        let warnings = km
            .apply_toml_str(
                r#"
                [global]
                "f2" = "noop"
                "ctrl+t" = "ui.theme_next"

                [normal]
                "<space> t" = "ui.theme_next"
                "badkey+xyz" = "menu.toggle"
                "g x" = "does.not.exist"

                [picker]
                "ctrl+d" = "picker.down"
                "#,
            )
            .expect("valid TOML");

        assert_eq!(warnings.len(), 2, "expected 2 warnings: {warnings:?}");

        let mut resolver = KeymapResolver::new(km);
        // `f2` was unbound via "noop"
        assert!(matches!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::F(2), KeyModifiers::NONE), true),
            ChordResolution::Unmatched(_)
        ));
        // `ctrl+t` now triggers ThemeNext globally
        assert_eq!(
            resolver.resolve(
                KeyContext::Standard,
                key(KeyCode::Char('t'), KeyModifiers::CONTROL),
                true
            ),
            ChordResolution::Matched(Action::ThemeNext)
        );
        // `<space> t` triggers ThemeNext in Normal mode
        assert!(matches!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char(' '), KeyModifiers::NONE), true),
            ChordResolution::Pending(_)
        ));
        assert_eq!(
            resolver.resolve(KeyContext::Normal, key(KeyCode::Char('t'), KeyModifiers::NONE), true),
            ChordResolution::Matched(Action::ThemeNext)
        );
        // `ctrl+d` works in Picker context
        assert_eq!(
            resolver.resolve(
                KeyContext::Picker,
                key(KeyCode::Char('d'), KeyModifiers::CONTROL),
                false
            ),
            ChordResolution::Matched(Action::FilePickerMove(1))
        );
    }
}
