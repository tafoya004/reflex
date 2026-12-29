use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::{Action, InsertEntry, Motion, VimOperator};
use crate::app::{EditorModeKind, LayoutKind};
use crate::diff::{CompareMode, DiffAlgorithm, merge3::MergeChoice};
use crate::io::transform::{BuiltinTransform, TransformSpec, TransformTarget};
use crate::syntax::SyntaxLang;

const MAX_VIM_COUNT: usize = 10_000;

/// Active Vim sub-mode when `EditorMode::Vim` is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimSubMode {
    #[default]
    Normal,
    Insert,
    Visual {
        linewise: bool,
    },
    Command,
}

/// Multi-key pending operator or motion prefix in Vim Normal/Visual mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimPendingOp {
    #[default]
    None,
    Operator(VimOperator),
    Go {
        op: Option<VimOperator>,
    },
    Find {
        op: Option<VimOperator>,
        forward: bool,
        till: bool,
    },
    ReplaceChar,
    Leader,
    Bracket {
        forward: bool,
    },
    Fold,
}

/// Internal state for the Vim modal state machine.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VimState {
    pub sub_mode: VimSubMode,
    pub pending_op: VimPendingOp,
    pub count: Option<usize>,
    pub command_line: String,
    pub command_cursor: usize,
    pub register: String,
    pub register_linewise: bool,
}

impl VimState {
    pub fn reset_pending(&mut self) {
        self.pending_op = VimPendingOp::None;
        self.count = None;
    }

    pub fn has_pending(&self) -> bool {
        self.count.is_some() || self.pending_op != VimPendingOp::None
    }

    pub fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1).clamp(1, MAX_VIM_COUNT)
    }

    pub fn push_count_digit(&mut self, digit: usize) {
        let next = self
            .count
            .unwrap_or(0)
            .saturating_mul(10)
            .saturating_add(digit)
            .min(MAX_VIM_COUNT);
        self.count = Some(next);
    }

    /// Compact string showing active count/operator prefix (e.g. `"2d"`, `"g"`, `"f"`).
    pub fn pending_label(&self) -> String {
        let mut out = String::new();
        if let Some(c) = self.count {
            out.push_str(&c.to_string());
        }
        match self.pending_op {
            VimPendingOp::None => {}
            VimPendingOp::Operator(VimOperator::Delete) => out.push('d'),
            VimPendingOp::Operator(VimOperator::Change) => out.push('c'),
            VimPendingOp::Operator(VimOperator::Yank) => out.push('y'),
            VimPendingOp::Go { op } => {
                if let Some(o) = op {
                    out.push(operator_char(o));
                }
                out.push('g');
            }
            VimPendingOp::Find { op, forward, till } => {
                if let Some(o) = op {
                    out.push(operator_char(o));
                }
                out.push(match (forward, till) {
                    (true, false) => 'f',
                    (false, false) => 'F',
                    (true, true) => 't',
                    (false, true) => 'T',
                });
            }
            VimPendingOp::ReplaceChar => out.push('r'),
            VimPendingOp::Leader => out.push_str("<Space>"),
            VimPendingOp::Bracket { forward: true } => out.push(']'),
            VimPendingOp::Bracket { forward: false } => out.push('['),
            VimPendingOp::Fold => out.push('z'),
        }
        out
    }

    pub fn clear_command(&mut self) {
        self.command_line.clear();
        self.command_cursor = 0;
    }

    pub fn command_insert_char(&mut self, ch: char) {
        let byte_idx = char_to_byte_idx(&self.command_line, self.command_cursor);
        self.command_line.insert(byte_idx, ch);
        self.command_cursor += 1;
    }

    pub fn command_insert_str(&mut self, text: &str) {
        let sanitized: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if sanitized.is_empty() {
            return;
        }
        let byte_idx = char_to_byte_idx(&self.command_line, self.command_cursor);
        self.command_line.insert_str(byte_idx, &sanitized);
        self.command_cursor += sanitized.chars().count();
    }

    pub fn command_backspace(&mut self) -> bool {
        if self.command_cursor == 0 {
            return false;
        }
        let end = char_to_byte_idx(&self.command_line, self.command_cursor);
        let start = char_to_byte_idx(&self.command_line, self.command_cursor - 1);
        self.command_line.replace_range(start..end, "");
        self.command_cursor -= 1;
        true
    }
}

fn operator_char(op: VimOperator) -> char {
    match op {
        VimOperator::Delete => 'd',
        VimOperator::Change => 'c',
        VimOperator::Yank => 'y',
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

/// Top-level editor input mode contract: Vim-first by default, runtime-toggleable to Standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorMode {
    Vim(VimState),
    Standard,
}

impl Default for EditorMode {
    fn default() -> Self {
        Self::Vim(VimState::default())
    }
}

impl EditorMode {
    pub fn from_kind(kind: EditorModeKind) -> Self {
        match kind {
            EditorModeKind::Vim => Self::Vim(VimState::default()),
            EditorModeKind::Standard => Self::Standard,
        }
    }

    pub fn kind(&self) -> EditorModeKind {
        match self {
            Self::Vim(_) => EditorModeKind::Vim,
            Self::Standard => EditorModeKind::Standard,
        }
    }

    pub fn vim_state(&self) -> Option<&VimState> {
        match self {
            Self::Vim(state) => Some(state),
            Self::Standard => None,
        }
    }

    pub fn vim_state_mut(&mut self) -> Option<&mut VimState> {
        match self {
            Self::Vim(state) => Some(state),
            Self::Standard => None,
        }
    }

    pub fn is_command_mode(&self) -> bool {
        matches!(
            self,
            Self::Vim(VimState {
                sub_mode: VimSubMode::Command,
                ..
            })
        )
    }

    pub fn is_insert_like(&self) -> bool {
        match self {
            Self::Standard => true,
            Self::Vim(v) => matches!(v.sub_mode, VimSubMode::Insert),
        }
    }

    pub fn badge(&self) -> &'static str {
        match self {
            Self::Standard => "STANDARD",
            Self::Vim(state) => match state.sub_mode {
                VimSubMode::Normal => "NORMAL",
                VimSubMode::Insert => "INSERT",
                VimSubMode::Visual { linewise: false } => "VISUAL",
                VimSubMode::Visual { linewise: true } => "V-LINE",
                VimSubMode::Command => "COMMAND",
            },
        }
    }

    /// Translate a non-global terminal `KeyEvent` into a typed `Action` for the current mode.
    pub fn map_key(&mut self, key: KeyEvent) -> Action {
        match self {
            Self::Standard => map_standard_key(key),
            Self::Vim(state) => match state.sub_mode {
                VimSubMode::Normal => map_vim_normal_key(state, key),
                VimSubMode::Insert => map_vim_insert_key(key),
                VimSubMode::Visual { .. } => map_vim_visual_key(state, key),
                VimSubMode::Command => map_vim_command_key(key),
            },
        }
    }
}

fn map_standard_key(key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    if ctrl && !alt {
        return match key.code {
            KeyCode::Char('z') | KeyCode::Char('Z') if shift => Action::Redo,
            KeyCode::Char('z') => Action::Undo,
            KeyCode::Char('y') | KeyCode::Char('Y') => Action::Redo,
            KeyCode::Char('a') | KeyCode::Char('A') => Action::SelectAll,
            KeyCode::Char('f') | KeyCode::Char('F') => Action::OpenSearch,
            KeyCode::Char('c') if !shift => Action::CopySelection,
            KeyCode::Char('x') if !shift => Action::CutSelection,
            KeyCode::Char('v') if !shift => Action::PasteClipboard,
            KeyCode::Left => Action::Move {
                motion: Motion::WordBackward,
                count: 1,
                extend_selection: shift,
            },
            KeyCode::Right => Action::Move {
                motion: Motion::WordForward,
                count: 1,
                extend_selection: shift,
            },
            KeyCode::Home => Action::Move {
                motion: Motion::DocStart,
                count: 1,
                extend_selection: shift,
            },
            KeyCode::End => Action::Move {
                motion: Motion::DocEnd,
                count: 1,
                extend_selection: shift,
            },
            _ => Action::Noop,
        };
    }

    if alt {
        return match key.code {
            KeyCode::Down => Action::DiffNextHunk,
            KeyCode::Up => Action::DiffPrevHunk,
            KeyCode::Right => Action::DiffPushLeftToRight,
            KeyCode::Left => Action::DiffPushRightToLeft,
            _ => Action::Noop,
        };
    }

    match key.code {
        KeyCode::Left => Action::Move {
            motion: Motion::Left,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::Right => Action::Move {
            motion: Motion::Right,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::Up => Action::Move {
            motion: Motion::Up,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::Down => Action::Move {
            motion: Motion::Down,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::Home => Action::Move {
            motion: Motion::LineStart,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::End => Action::Move {
            motion: Motion::LineEnd,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::PageUp => Action::Move {
            motion: Motion::PageUp,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::PageDown => Action::Move {
            motion: Motion::PageDown,
            count: 1,
            extend_selection: shift,
        },
        KeyCode::Enter => Action::InsertNewline,
        KeyCode::Tab => Action::InsertTab,
        KeyCode::Backspace => Action::DeleteBackward,
        KeyCode::Delete => Action::DeleteForward,
        KeyCode::Esc => Action::Dismiss,
        KeyCode::Char(c) => Action::InsertChar(c),
        _ => Action::Noop,
    }
}

fn map_vim_insert_key(key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if key.code == KeyCode::Esc {
        return Action::VimExitToNormal;
    }
    if ctrl && !alt {
        return match key.code {
            KeyCode::Char('[') => Action::VimExitToNormal,
            KeyCode::Left => Action::Move {
                motion: Motion::WordBackward,
                count: 1,
                extend_selection: false,
            },
            KeyCode::Right => Action::Move {
                motion: Motion::WordForward,
                count: 1,
                extend_selection: false,
            },
            _ => Action::Noop,
        };
    }
    if alt {
        return Action::Noop;
    }

    match key.code {
        KeyCode::Enter => Action::InsertNewline,
        KeyCode::Tab => Action::InsertTab,
        KeyCode::Backspace => Action::DeleteBackward,
        KeyCode::Delete => Action::DeleteForward,
        KeyCode::Left => Action::Move {
            motion: Motion::Left,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Right => Action::Move {
            motion: Motion::Right,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Up => Action::Move {
            motion: Motion::Up,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Down => Action::Move {
            motion: Motion::Down,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Home => Action::Move {
            motion: Motion::LineStart,
            count: 1,
            extend_selection: false,
        },
        KeyCode::End => Action::Move {
            motion: Motion::LineEnd,
            count: 1,
            extend_selection: false,
        },
        KeyCode::PageUp => Action::Move {
            motion: Motion::PageUp,
            count: 1,
            extend_selection: false,
        },
        KeyCode::PageDown => Action::Move {
            motion: Motion::PageDown,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Char(c) => Action::InsertChar(c),
        _ => Action::Noop,
    }
}

fn map_vim_command_key(key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    if ctrl {
        return match key.code {
            KeyCode::Char('c') | KeyCode::Char('[') => Action::VimExitToNormal,
            _ => Action::Noop,
        };
    }

    match key.code {
        KeyCode::Esc => Action::VimExitToNormal,
        KeyCode::Enter => Action::VimExecuteCommand,
        KeyCode::Backspace => Action::VimCommandBackspace,
        KeyCode::Left => Action::VimCommandMoveLeft,
        KeyCode::Right => Action::VimCommandMoveRight,
        KeyCode::Home => Action::VimCommandHome,
        KeyCode::End => Action::VimCommandEnd,
        KeyCode::Char(c) => Action::VimCommandChar(c),
        _ => Action::Noop,
    }
}

fn map_vim_normal_key(state: &mut VimState, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if key.code == KeyCode::Esc {
        state.reset_pending();
        return Action::Dismiss;
    }

    // Complete pending single-char prefixes (`r<ch>`, `f<ch>`, `gg`, etc.).
    match state.pending_op {
        VimPendingOp::ReplaceChar => {
            state.pending_op = VimPendingOp::None;
            state.count = None;
            return match key.code {
                KeyCode::Char(c) if !ctrl && !alt => Action::VimReplaceChar(c),
                _ => Action::Noop,
            };
        }
        VimPendingOp::Leader => {
            state.pending_op = VimPendingOp::None;
            state.count = None;
            if ctrl || alt {
                return Action::Noop;
            }
            return match key.code {
                KeyCode::Char('m') => Action::ToggleMenu,
                KeyCode::Char('f') => Action::OpenFilePicker,
                KeyCode::Char('y') => Action::CopyPaneAll,
                KeyCode::Char('p') => Action::PasteReplacePane,
                KeyCode::Char('w') => Action::ToggleSoftWrap,
                KeyCode::Char('s') => Action::SwapPanes,
                KeyCode::Char(':') => Action::OpenPalette,
                _ => Action::Noop,
            };
        }
        VimPendingOp::Bracket { forward } => {
            state.pending_op = VimPendingOp::None;
            state.count = None;
            if ctrl || alt {
                return Action::Noop;
            }
            return match key.code {
                KeyCode::Char('c') => {
                    if forward {
                        Action::DiffNextHunk
                    } else {
                        Action::DiffPrevHunk
                    }
                }
                _ => Action::Noop,
            };
        }
        VimPendingOp::Fold => {
            state.pending_op = VimPendingOp::None;
            state.count = None;
            if ctrl || alt {
                return Action::Noop;
            }
            return match key.code {
                KeyCode::Char('a') | KeyCode::Char('o') => Action::ToggleFoldAtCursor,
                KeyCode::Char('R') => Action::ExpandAllFolds,
                KeyCode::Char('M') => Action::CollapseAllFolds,
                _ => Action::Noop,
            };
        }
        VimPendingOp::Find { op, forward, till } => {
            state.pending_op = VimPendingOp::None;
            let count = state.take_count();
            return match key.code {
                KeyCode::Char(target) if !ctrl && !alt => {
                    let motion = Motion::FindChar {
                        target,
                        forward,
                        till,
                    };
                    match op {
                        Some(op) => Action::VimOperatorMotion { op, motion, count },
                        None => Action::Move {
                            motion,
                            count,
                            extend_selection: false,
                        },
                    }
                }
                _ => Action::Noop,
            };
        }
        VimPendingOp::Go { op } => {
            state.pending_op = VimPendingOp::None;
            let explicit_count = state.count.take();
            return match key.code {
                KeyCode::Char('g') if !ctrl && !alt => {
                    let motion = match explicit_count {
                        Some(n) => Motion::GoToLine(n.saturating_sub(1)),
                        None => Motion::DocStart,
                    };
                    match op {
                        Some(op) => Action::VimOperatorMotion {
                            op,
                            motion,
                            count: 1,
                        },
                        None => Action::Move {
                            motion,
                            count: 1,
                            extend_selection: false,
                        },
                    }
                }
                _ => Action::Noop,
            };
        }
        VimPendingOp::Operator(op) => {
            return resolve_vim_operator_key(state, op, key);
        }
        VimPendingOp::None => {}
    }

    if ctrl && !alt {
        let count = state.take_count();
        return match key.code {
            KeyCode::Char('r') => Action::Redo,
            KeyCode::Char('d') => Action::Move {
                motion: Motion::HalfPageDown,
                count,
                extend_selection: false,
            },
            KeyCode::Char('u') => Action::Move {
                motion: Motion::HalfPageUp,
                count,
                extend_selection: false,
            },
            KeyCode::Char('f') => Action::Move {
                motion: Motion::PageDown,
                count,
                extend_selection: false,
            },
            KeyCode::Char('b') => Action::Move {
                motion: Motion::PageUp,
                count,
                extend_selection: false,
            },
            _ => Action::Noop,
        };
    }

    if alt {
        state.count = None;
        return match key.code {
            KeyCode::Down => Action::DiffNextHunk,
            KeyCode::Up => Action::DiffPrevHunk,
            KeyCode::Right => Action::DiffPushLeftToRight,
            KeyCode::Left => Action::DiffPushRightToLeft,
            _ => Action::Noop,
        };
    }

    // Numeric count prefix (`1`..`9`, or `0` once count has started).
    if let KeyCode::Char(c @ '0'..='9') = key.code {
        let digit = (c as u8 - b'0') as usize;
        if digit != 0 || state.count.is_some() {
            state.push_count_digit(digit);
            return Action::Noop;
        }
    }

    // Special prefix keys before consuming count.
    match key.code {
        KeyCode::Char('d') => {
            state.pending_op = VimPendingOp::Operator(VimOperator::Delete);
            return Action::Noop;
        }
        KeyCode::Char('c') => {
            state.pending_op = VimPendingOp::Operator(VimOperator::Change);
            return Action::Noop;
        }
        KeyCode::Char('y') => {
            state.pending_op = VimPendingOp::Operator(VimOperator::Yank);
            return Action::Noop;
        }
        KeyCode::Char('g') => {
            state.pending_op = VimPendingOp::Go { op: None };
            return Action::Noop;
        }
        KeyCode::Char('f') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: true,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('F') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: false,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('t') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: true,
                till: true,
            };
            return Action::Noop;
        }
        KeyCode::Char('T') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: false,
                till: true,
            };
            return Action::Noop;
        }
        KeyCode::Char('r') => {
            state.pending_op = VimPendingOp::ReplaceChar;
            return Action::Noop;
        }
        KeyCode::Char(' ') => {
            state.pending_op = VimPendingOp::Leader;
            return Action::Noop;
        }
        KeyCode::Char(']') => {
            state.pending_op = VimPendingOp::Bracket { forward: true };
            return Action::Noop;
        }
        KeyCode::Char('[') => {
            state.pending_op = VimPendingOp::Bracket { forward: false };
            return Action::Noop;
        }
        KeyCode::Char('z') => {
            state.pending_op = VimPendingOp::Fold;
            return Action::Noop;
        }
        _ => {}
    }

    let explicit_count = state.count.take();
    let count = explicit_count.unwrap_or(1).clamp(1, MAX_VIM_COUNT);

    match key.code {
        // Basic & word motions
        KeyCode::Char('h') | KeyCode::Left => Action::Move {
            motion: Motion::Left,
            count,
            extend_selection: false,
        },
        KeyCode::Char('l') | KeyCode::Right => Action::Move {
            motion: Motion::Right,
            count,
            extend_selection: false,
        },
        KeyCode::Char('j') | KeyCode::Down => Action::Move {
            motion: Motion::Down,
            count,
            extend_selection: false,
        },
        KeyCode::Char('k') | KeyCode::Up => Action::Move {
            motion: Motion::Up,
            count,
            extend_selection: false,
        },
        KeyCode::Char('0') | KeyCode::Home => Action::Move {
            motion: Motion::LineStart,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Char('^') => Action::Move {
            motion: Motion::FirstNonWhitespace,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Char('$') | KeyCode::End => Action::Move {
            motion: Motion::LineEnd,
            count: 1,
            extend_selection: false,
        },
        KeyCode::Char('w') => Action::Move {
            motion: Motion::WordForward,
            count,
            extend_selection: false,
        },
        KeyCode::Char('b') => Action::Move {
            motion: Motion::WordBackward,
            count,
            extend_selection: false,
        },
        KeyCode::Char('e') => Action::Move {
            motion: Motion::WordEnd,
            count,
            extend_selection: false,
        },
        KeyCode::Char('G') => {
            let motion = match explicit_count {
                Some(n) => Motion::GoToLine(n.saturating_sub(1)),
                None => Motion::DocEnd,
            };
            Action::Move {
                motion,
                count: 1,
                extend_selection: false,
            }
        }
        KeyCode::PageUp => Action::Move {
            motion: Motion::PageUp,
            count,
            extend_selection: false,
        },
        KeyCode::PageDown => Action::Move {
            motion: Motion::PageDown,
            count,
            extend_selection: false,
        },

        // Mode entries
        KeyCode::Char('i') => Action::VimEnterInsert(InsertEntry::AtCursor),
        KeyCode::Char('a') => Action::VimEnterInsert(InsertEntry::AfterCursor),
        KeyCode::Char('I') => Action::VimEnterInsert(InsertEntry::LineStart),
        KeyCode::Char('A') => Action::VimEnterInsert(InsertEntry::LineEnd),
        KeyCode::Char('o') => Action::VimEnterInsert(InsertEntry::OpenBelow),
        KeyCode::Char('O') => Action::VimEnterInsert(InsertEntry::OpenAbove),
        KeyCode::Char('v') => Action::VimEnterVisual { linewise: false },
        KeyCode::Char('V') => Action::VimEnterVisual { linewise: true },
        KeyCode::Char(':') => Action::VimEnterCommand,

        // Single-key edits & undo/paste
        KeyCode::Char('x') | KeyCode::Delete => Action::VimDeleteCharUnderCursor { count },
        KeyCode::Char('X') => Action::VimDeleteCharBeforeCursor { count },
        KeyCode::Char('s') => Action::VimSubstituteChar { count },
        KeyCode::Char('S') => Action::VimOperatorLines {
            op: VimOperator::Change,
            count,
        },
        KeyCode::Char('D') => Action::VimDeleteToEol {
            enter_insert: false,
        },
        KeyCode::Char('C') => Action::VimDeleteToEol { enter_insert: true },
        KeyCode::Char('Y') => Action::VimOperatorLines {
            op: VimOperator::Yank,
            count,
        },
        KeyCode::Char('p') => Action::VimPasteRegister { after: true },
        KeyCode::Char('P') => Action::VimPasteRegister { after: false },
        KeyCode::Char('J') => Action::VimJoinLines { count },
        KeyCode::Char('u') => Action::Undo,
        KeyCode::Char('/') => Action::OpenSearch,
        KeyCode::Char('n') => Action::SearchNext,
        KeyCode::Char('N') => Action::SearchPrev,
        KeyCode::Char('?') => Action::ToggleHelp,
        KeyCode::Enter => Action::ToggleFoldAtCursor,

        _ => Action::Noop,
    }
}

fn resolve_vim_operator_key(state: &mut VimState, op: VimOperator, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if ctrl || alt {
        state.reset_pending();
        return Action::Noop;
    }

    // Allow digits after operator (e.g. `d2w`).
    if let KeyCode::Char(c @ '1'..='9') = key.code {
        state.push_count_digit((c as u8 - b'0') as usize);
        return Action::Noop;
    }
    if key.code == KeyCode::Char('0') && state.count.is_some() {
        state.push_count_digit(0);
        return Action::Noop;
    }

    // Doubled operator (`dd`, `cc`, `yy`) operates on whole lines.
    if key.code == KeyCode::Char(operator_char(op)) {
        state.pending_op = VimPendingOp::None;
        let count = state.take_count();
        return Action::VimOperatorLines { op, count };
    }

    // Vimdiff hunk merge chords: `dp` (diff put) and `do` (diff obtain).
    if op == VimOperator::Delete {
        match key.code {
            KeyCode::Char('p') => {
                state.pending_op = VimPendingOp::None;
                state.count = None;
                return Action::DiffPutHunk;
            }
            KeyCode::Char('o') => {
                state.pending_op = VimPendingOp::None;
                state.count = None;
                return Action::DiffObtainHunk;
            }
            _ => {}
        }
    }

    match key.code {
        KeyCode::Char('g') => {
            state.pending_op = VimPendingOp::Go { op: Some(op) };
            return Action::Noop;
        }
        KeyCode::Char('f') => {
            state.pending_op = VimPendingOp::Find {
                op: Some(op),
                forward: true,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('F') => {
            state.pending_op = VimPendingOp::Find {
                op: Some(op),
                forward: false,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('t') => {
            state.pending_op = VimPendingOp::Find {
                op: Some(op),
                forward: true,
                till: true,
            };
            return Action::Noop;
        }
        KeyCode::Char('T') => {
            state.pending_op = VimPendingOp::Find {
                op: Some(op),
                forward: false,
                till: true,
            };
            return Action::Noop;
        }
        _ => {}
    }

    state.pending_op = VimPendingOp::None;
    let count = state.take_count();
    let motion = match key.code {
        KeyCode::Char('h') | KeyCode::Left => Motion::Left,
        KeyCode::Char('l') | KeyCode::Right => Motion::Right,
        KeyCode::Char('j') | KeyCode::Down => Motion::Down,
        KeyCode::Char('k') | KeyCode::Up => Motion::Up,
        KeyCode::Char('w') => Motion::WordForward,
        KeyCode::Char('b') => Motion::WordBackward,
        KeyCode::Char('e') => Motion::WordEnd,
        KeyCode::Char('0') | KeyCode::Home => Motion::LineStart,
        KeyCode::Char('^') => Motion::FirstNonWhitespace,
        KeyCode::Char('$') | KeyCode::End => Motion::LineEnd,
        KeyCode::Char('G') => Motion::DocEnd,
        _ => return Action::Noop,
    };

    Action::VimOperatorMotion { op, motion, count }
}

fn map_vim_visual_key(state: &mut VimState, key: KeyEvent) -> Action {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);

    if key.code == KeyCode::Esc {
        state.reset_pending();
        return Action::VimExitToNormal;
    }

    match state.pending_op {
        VimPendingOp::Go { .. } => {
            state.pending_op = VimPendingOp::None;
            let explicit_count = state.count.take();
            return match key.code {
                KeyCode::Char('g') if !ctrl && !alt => Action::Move {
                    motion: match explicit_count {
                        Some(n) => Motion::GoToLine(n.saturating_sub(1)),
                        None => Motion::DocStart,
                    },
                    count: 1,
                    extend_selection: true,
                },
                _ => Action::Noop,
            };
        }
        VimPendingOp::Find { forward, till, .. } => {
            state.pending_op = VimPendingOp::None;
            let count = state.take_count();
            return match key.code {
                KeyCode::Char(target) if !ctrl && !alt => Action::Move {
                    motion: Motion::FindChar {
                        target,
                        forward,
                        till,
                    },
                    count,
                    extend_selection: true,
                },
                _ => Action::Noop,
            };
        }
        _ => {}
    }

    if ctrl || alt {
        return Action::Noop;
    }

    if let KeyCode::Char(c @ '0'..='9') = key.code {
        let digit = (c as u8 - b'0') as usize;
        if digit != 0 || state.count.is_some() {
            state.push_count_digit(digit);
            return Action::Noop;
        }
    }

    match key.code {
        KeyCode::Char('g') => {
            state.pending_op = VimPendingOp::Go { op: None };
            return Action::Noop;
        }
        KeyCode::Char('f') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: true,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('F') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: false,
                till: false,
            };
            return Action::Noop;
        }
        KeyCode::Char('t') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: true,
                till: true,
            };
            return Action::Noop;
        }
        KeyCode::Char('T') => {
            state.pending_op = VimPendingOp::Find {
                op: None,
                forward: false,
                till: true,
            };
            return Action::Noop;
        }
        _ => {}
    }

    let explicit_count = state.count.take();
    let count = explicit_count.unwrap_or(1).clamp(1, MAX_VIM_COUNT);

    match key.code {
        KeyCode::Char('v') => Action::VimEnterVisual { linewise: false },
        KeyCode::Char('V') => Action::VimEnterVisual { linewise: true },
        KeyCode::Char('d') | KeyCode::Char('x') | KeyCode::Backspace | KeyCode::Delete => {
            Action::VimVisualOperator(VimOperator::Delete)
        }
        KeyCode::Char('c') | KeyCode::Char('s') => Action::VimVisualOperator(VimOperator::Change),
        KeyCode::Char('y') => Action::VimVisualOperator(VimOperator::Yank),
        KeyCode::Char('p') => Action::VimPasteRegister { after: true },

        // Selection-extending motions
        KeyCode::Char('h') | KeyCode::Left => Action::Move {
            motion: Motion::Left,
            count,
            extend_selection: true,
        },
        KeyCode::Char('l') | KeyCode::Right => Action::Move {
            motion: Motion::Right,
            count,
            extend_selection: true,
        },
        KeyCode::Char('j') | KeyCode::Down => Action::Move {
            motion: Motion::Down,
            count,
            extend_selection: true,
        },
        KeyCode::Char('k') | KeyCode::Up => Action::Move {
            motion: Motion::Up,
            count,
            extend_selection: true,
        },
        KeyCode::Char('w') => Action::Move {
            motion: Motion::WordForward,
            count,
            extend_selection: true,
        },
        KeyCode::Char('b') => Action::Move {
            motion: Motion::WordBackward,
            count,
            extend_selection: true,
        },
        KeyCode::Char('e') => Action::Move {
            motion: Motion::WordEnd,
            count,
            extend_selection: true,
        },
        KeyCode::Char('0') | KeyCode::Home => Action::Move {
            motion: Motion::LineStart,
            count: 1,
            extend_selection: true,
        },
        KeyCode::Char('^') => Action::Move {
            motion: Motion::FirstNonWhitespace,
            count: 1,
            extend_selection: true,
        },
        KeyCode::Char('$') | KeyCode::End => Action::Move {
            motion: Motion::LineEnd,
            count: 1,
            extend_selection: true,
        },
        KeyCode::Char('G') => Action::Move {
            motion: match explicit_count {
                Some(n) => Motion::GoToLine(n.saturating_sub(1)),
                None => Motion::DocEnd,
            },
            count: 1,
            extend_selection: true,
        },
        KeyCode::PageUp => Action::Move {
            motion: Motion::PageUp,
            count,
            extend_selection: true,
        },
        KeyCode::PageDown => Action::Move {
            motion: Motion::PageDown,
            count,
            extend_selection: true,
        },
        _ => Action::Noop,
    }
}

/// Parses Vim Ex commands entered in the `:` command bar (`:w`, `:w path`, `:q`, `:q!`, `:wq`, `:e path`, etc.).
pub fn parse_ex_command(raw: &str) -> Result<Action, String> {
    let trimmed = raw.trim().trim_start_matches(':').trim();
    if trimmed.is_empty() {
        return Ok(Action::Noop);
    }

    // `:42` -> jump to 1-indexed line number.
    if let Ok(line_num) = trimmed.parse::<usize>() {
        return Ok(Action::Move {
            motion: Motion::GoToLine(line_num.saturating_sub(1)),
            count: 1,
            extend_selection: false,
        });
    }

    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let arg = parts.next().map(str::trim).filter(|s| !s.is_empty());

    match cmd {
        "q" | "quit" | "qa" | "qall" => Ok(Action::Quit),
        "q!" | "quit!" | "qa!" | "qall!" => Ok(Action::ForceQuit),
        "cq" | "cquit" => Ok(Action::AbortMergeQuit),
        "conf" | "confirm" => match arg {
            Some("q") | Some("quit") | Some("qa") | Some("qall") => Ok(Action::RequestQuit),
            _ => Err("Usage: :confirm q".to_string()),
        },
        "w" | "write" => match arg {
            Some(path) => Ok(Action::SavePaneAs(PathBuf::from(path))),
            None => Ok(Action::SavePane),
        },
        "wq" | "x" | "xit" => Ok(Action::SaveAndQuit { force: false }),
        "wq!" | "x!" => Ok(Action::SaveAndQuit { force: true }),
        "wa" | "wall" => Ok(Action::SaveAll),
        "e" | "edit" => match arg {
            Some(path) => Ok(Action::OpenFile(PathBuf::from(path))),
            None => Ok(Action::OpenFilePicker),
        },
        "swap" => Ok(Action::SwapPanes),
        "mode" => match arg {
            Some("vim") => Ok(Action::SetEditorMode(EditorModeKind::Vim)),
            Some("standard") | Some("std") => Ok(Action::SetEditorMode(EditorModeKind::Standard)),
            _ => Err("Usage: :mode vim | standard".to_string()),
        },
        "diffupdate" | "diffu" => Ok(Action::RefreshDiff),
        "diffput" | "dp" => Ok(Action::DiffPutHunk),
        "diffget" | "dg" | "diffobtain" | "do" => Ok(Action::DiffObtainHunk),
        "patch" | "diffpatch" => match arg {
            Some(path) => Ok(Action::ExportPatchTo(PathBuf::from(path))),
            None => Ok(Action::CopyPatch),
        },
        "exportpatch" => match arg {
            Some(path) => Ok(Action::ExportPatchTo(PathBuf::from(path))),
            None => Ok(Action::OpenExportPatch),
        },
        "layout" => match arg {
            Some("side") | Some("side_by_side") | Some("split") => {
                Ok(Action::SetLayout(LayoutKind::SideBySide))
            }
            Some("vertical") | Some("top_bottom") | Some("horizontal") => {
                Ok(Action::SetLayout(LayoutKind::TopBottom))
            }
            Some("unified") | Some("inline") => Ok(Action::SetLayout(LayoutKind::Unified)),
            Some("merge") | Some("three_way") | Some("3way") | Some("3-way") => {
                Ok(Action::SetLayout(LayoutKind::ThreeWay))
            }
            _ => Err("Usage: :layout side | vertical | unified | merge".to_string()),
        },
        "merge" | "3way" => Ok(Action::SetLayout(LayoutKind::ThreeWay)),
        "take" | "resolve" => match arg {
            Some("local") | Some("left") | Some("1") => {
                Ok(Action::MergeResolveConflict(MergeChoice::Local))
            }
            Some("base") | Some("center") | Some("2") => {
                Ok(Action::MergeResolveConflict(MergeChoice::Base))
            }
            Some("remote") | Some("right") | Some("3") => {
                Ok(Action::MergeResolveConflict(MergeChoice::Remote))
            }
            Some("both") | Some("all") | Some("4") => {
                Ok(Action::MergeResolveConflict(MergeChoice::Both))
            }
            _ => Err("Usage: :take local | base | remote | both".to_string()),
        },
        "syntax" | "syn" => match arg {
            None => Ok(Action::ToggleSyntaxHighlight),
            Some("on") | Some("auto") => Ok(Action::SetSyntaxLanguage(None)),
            Some("off") | Some("none") | Some("plain") => {
                Ok(Action::SetSyntaxLanguage(Some(SyntaxLang::Plain)))
            }
            Some(lang) => SyntaxLang::from_name(lang)
                .map(|l| Action::SetSyntaxLanguage(Some(l)))
                .ok_or_else(|| format!("Unknown syntax language: {lang}")),
        },
        "pipe" | "!" => match arg {
            Some(shell_cmd) => Ok(Action::RunTransform {
                spec: TransformSpec::Shell(shell_cmd.to_string()),
                target: TransformTarget::ActivePane,
            }),
            None => Ok(Action::OpenTransformModal),
        },
        "pipeboth" | "!both" => match arg {
            Some(shell_cmd) => Ok(Action::RunTransform {
                spec: TransformSpec::Shell(shell_cmd.to_string()),
                target: TransformTarget::BothPanes,
            }),
            None => Err("Usage: :pipeboth <shell command>".to_string()),
        },
        "transform" | "fmt" => match arg {
            None => Ok(Action::OpenTransformModal),
            Some(name) => {
                let mut parts = name.split_whitespace();
                let first = parts.next().unwrap_or("");
                let target = if parts.next() == Some("both") {
                    TransformTarget::BothPanes
                } else {
                    TransformTarget::ActivePane
                };
                BuiltinTransform::from_name(first)
                    .map(|b| Action::RunTransform {
                        spec: TransformSpec::Builtin(b),
                        target,
                    })
                    .ok_or_else(|| {
                        format!(
                            "Unknown transform `{first}` (try: json, jsonsort, minify, ansi, sort, uniq, trim, noblank, upper, lower, reverse)"
                        )
                    })
            }
        },
        "lua" => match arg {
            Some(code) => Ok(Action::EvalLua(code.to_string())),
            None => Err("Usage: :lua <lua code>".to_string()),
        },
        "reloadlua" | "luareload" => Ok(Action::ReloadLua),
        "noh" | "nohlsearch" => Ok(Action::SearchClear),
        "help" | "h" => Ok(Action::ToggleHelp),
        "theme" | "colorscheme" | "colo" => match arg {
            Some("next") => Ok(Action::ThemeNext),
            Some("prev") | Some("previous") => Ok(Action::ThemePrev),
            Some(name) => Ok(Action::SetTheme(name.to_string())),
            None => Ok(Action::ThemeNext),
        },
        "saveconfig" | "savecfg" => Ok(Action::SaveConfig),
        "sync" | "scrollbind" => Ok(Action::SetSyncScroll(true)),
        "nosync" | "noscrollbind" => Ok(Action::SetSyncScroll(false)),
        "algo" | "diffalgo" => match arg {
            Some("histogram") => Ok(Action::SetDiffAlgorithm(DiffAlgorithm::Histogram)),
            Some("myers") => Ok(Action::SetDiffAlgorithm(DiffAlgorithm::Myers)),
            Some("patience") => Ok(Action::SetDiffAlgorithm(DiffAlgorithm::Patience)),
            _ => Err("Usage: :algo histogram | myers | patience".to_string()),
        },
        "compare" | "cmpmode" => match arg {
            Some("git") | Some("diff") | Some("git_diff") => {
                Ok(Action::SetCompareMode(CompareMode::GitDiff))
            }
            Some("literal") | Some("lit") | Some("exact") => {
                Ok(Action::SetCompareMode(CompareMode::Literal))
            }
            None => Ok(Action::ToggleCompareMode),
            _ => Err("Usage: :compare git | literal".to_string()),
        },
        "set" => match arg {
            Some("scrollbind") | Some("scb") | Some("sync") => Ok(Action::SetSyncScroll(true)),
            Some("noscrollbind") | Some("noscb") | Some("nosync") => {
                Ok(Action::SetSyncScroll(false))
            }
            Some("literal") => Ok(Action::SetCompareMode(CompareMode::Literal)),
            Some("noliteral") => Ok(Action::SetCompareMode(CompareMode::GitDiff)),
            Some("iwhite") | Some("ws") => Ok(Action::ToggleIgnoreWhitespace),
            Some("icase") | Some("ignorecase") => Ok(Action::ToggleIgnoreCase),
            Some("wrap") | Some("nowrap") => Ok(Action::ToggleSoftWrap),
            Some("fold") | Some("nofold") => Ok(Action::ToggleFoldUnchanged),
            Some("list") | Some("nolist") => Ok(Action::ToggleShowWhitespace),
            Some("syntax") | Some("nosyntax") => Ok(Action::ToggleSyntaxHighlight),
            Some("rnu") | Some("nu") | Some("number") | Some("nonumber") => {
                Ok(Action::CycleLineNumbers)
            }
            _ => Err(format!("Unsupported :set option: {}", arg.unwrap_or(""))),
        },
        _ => {
            if let Some(shell_cmd) = trimmed.strip_prefix('!')
                && !shell_cmd.trim().is_empty()
            {
                return Ok(Action::RunTransform {
                    spec: TransformSpec::Shell(shell_cmd.trim().to_string()),
                    target: TransformTarget::ActivePane,
                });
            }
            Err(format!("E492: Not an editor command: :{trimmed}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn vim_normal_chords_and_counts_resolve_accurately() {
        let mut mode = EditorMode::default();
        assert_eq!(mode.badge(), "NORMAL");

        // 2dd -> VimOperatorLines { Delete, 2 }
        assert_eq!(mode.map_key(key(KeyCode::Char('2'), KeyModifiers::NONE)), Action::Noop);
        assert_eq!(mode.map_key(key(KeyCode::Char('d'), KeyModifiers::NONE)), Action::Noop);
        assert_eq!(mode.vim_state().unwrap().pending_label(), "2d");
        assert_eq!(
            mode.map_key(key(KeyCode::Char('d'), KeyModifiers::NONE)),
            Action::VimOperatorLines {
                op: VimOperator::Delete,
                count: 2
            }
        );

        // gg -> DocStart
        assert_eq!(mode.map_key(key(KeyCode::Char('g'), KeyModifiers::NONE)), Action::Noop);
        assert_eq!(
            mode.map_key(key(KeyCode::Char('g'), KeyModifiers::NONE)),
            Action::Move {
                motion: Motion::DocStart,
                count: 1,
                extend_selection: false
            }
        );

        // dw -> VimOperatorMotion
        assert_eq!(mode.map_key(key(KeyCode::Char('d'), KeyModifiers::NONE)), Action::Noop);
        assert_eq!(
            mode.map_key(key(KeyCode::Char('w'), KeyModifiers::NONE)),
            Action::VimOperatorMotion {
                op: VimOperator::Delete,
                motion: Motion::WordForward,
                count: 1
            }
        );
    }

    #[test]
    fn standard_mode_handles_typing_selection_and_undo_redo() {
        let mut mode = EditorMode::Standard;
        assert_eq!(mode.badge(), "STANDARD");
        assert_eq!(
            mode.map_key(key(KeyCode::Char('a'), KeyModifiers::NONE)),
            Action::InsertChar('a')
        );
        assert_eq!(
            mode.map_key(key(KeyCode::Right, KeyModifiers::SHIFT)),
            Action::Move {
                motion: Motion::Right,
                count: 1,
                extend_selection: true
            }
        );
        assert_eq!(
            mode.map_key(key(KeyCode::Char('z'), KeyModifiers::CONTROL)),
            Action::Undo
        );
        assert_eq!(
            mode.map_key(key(KeyCode::Char('y'), KeyModifiers::CONTROL)),
            Action::Redo
        );
        assert_eq!(
            mode.map_key(key(KeyCode::Char('a'), KeyModifiers::CONTROL)),
            Action::SelectAll
        );
    }

    #[test]
    fn ex_command_parser_handles_core_commands() {
        assert_eq!(parse_ex_command("w"), Ok(Action::SavePane));
        assert_eq!(
            parse_ex_command("w foo/bar.rs"),
            Ok(Action::SavePaneAs(PathBuf::from("foo/bar.rs")))
        );
        assert_eq!(parse_ex_command("q"), Ok(Action::Quit));
        assert_eq!(parse_ex_command("q!"), Ok(Action::ForceQuit));
        assert_eq!(
            parse_ex_command("wq"),
            Ok(Action::SaveAndQuit { force: false })
        );
        assert_eq!(
            parse_ex_command("e Cargo.toml"),
            Ok(Action::OpenFile(PathBuf::from("Cargo.toml")))
        );
        assert_eq!(
            parse_ex_command("mode standard"),
            Ok(Action::SetEditorMode(EditorModeKind::Standard))
        );
        assert_eq!(
            parse_ex_command("15"),
            Ok(Action::Move {
                motion: Motion::GoToLine(14),
                count: 1,
                extend_selection: false
            })
        );
        assert_eq!(parse_ex_command("diffupdate"), Ok(Action::RefreshDiff));
        assert_eq!(parse_ex_command("nosync"), Ok(Action::SetSyncScroll(false)));
        assert_eq!(parse_ex_command("set scrollbind"), Ok(Action::SetSyncScroll(true)));
        assert_eq!(
            parse_ex_command("algo myers"),
            Ok(Action::SetDiffAlgorithm(DiffAlgorithm::Myers))
        );
        assert_eq!(parse_ex_command("set iwhite"), Ok(Action::ToggleIgnoreWhitespace));
        assert!(parse_ex_command("unknowncmd").is_err());
    }
}
