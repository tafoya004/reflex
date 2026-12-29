use std::path::PathBuf;

use crate::app::{EditorModeKind, LayoutKind, PaneId};
use crate::diff::{CompareMode, DiffAlgorithm, merge3::MergeChoice};
use crate::io::transform::{TransformSpec, TransformTarget};
use crate::syntax::SyntaxLang;
use crate::ui::modals::ConfirmChoice;

/// Cursor motion primitives shared by Vim motions, Visual mode, and Standard navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    FirstNonWhitespace,
    LineEnd,
    DocStart,
    DocEnd,
    GoToLine(usize),
    WordForward,
    WordBackward,
    WordEnd,
    PageUp,
    PageDown,
    HalfPageUp,
    HalfPageDown,
    FindChar {
        target: char,
        forward: bool,
        till: bool,
    },
}

/// How Vim transitions from Normal mode into Insert mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertEntry {
    AtCursor,
    AfterCursor,
    LineStart,
    LineEnd,
    OpenBelow,
    OpenAbove,
}

/// Vim operators composable with motions, line counts, or visual selections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimOperator {
    Delete,
    Change,
    Yank,
}

/// Central command enum dispatched through `AppState::handle_action`.
///
/// Later steps extend this enum with diff navigation, hunk merging,
/// file picker, and modal actions without changing the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Exit the application cleanly (warns if dirty buffers exist in Ex `:q`).
    Quit,
    /// Interactive quit (`Ctrl+Q` / Menu Quit): opens dirty-buffer confirmation modal when needed.
    RequestQuit,
    /// Exit immediately without dirty-buffer warnings (`:q!`).
    ForceQuit,
    /// Move cursor/input focus to a specific split pane.
    FocusPane(PaneId),
    /// Toggle focus between Pane A (Left) and Pane B (Right).
    ToggleFocusPane,
    /// Swap Left `[A]` and Right `[B]` pane buffers.
    SwapPanes,
    /// Open or close the `[☰]` hamburger quick menu.
    ToggleMenu,
    /// Close any active modal or transient UI state (pending chord, selection, menu).
    Dismiss,
    /// Toggle between Vim modal editing and Standard editing mode.
    ToggleEditorMode,
    /// Explicitly switch to Vim or Standard editing mode.
    SetEditorMode(EditorModeKind),
    /// Cycle between Side-by-Side, Top-Bottom, and Unified Git Diff layouts.
    ToggleLayout,
    /// Explicitly switch to a specific layout mode.
    SetLayout(LayoutKind),
    /// Toggle paired modified (`~`) vs strict Git (`-`/`+`) row layout.
    ToggleDiffPairing,
    /// Toggle between Git Diff and strict line-by-line / char-by-char Literal comparison.
    ToggleCompareMode,
    /// Explicitly set the comparison mode (`GitDiff` or `Literal`).
    SetCompareMode(CompareMode),
    /// Toggle whitespace-ignoring diff option (`-w`).
    ToggleIgnoreWhitespace,
    /// Toggle case-insensitive diff option (`-i`).
    ToggleIgnoreCase,
    /// Toggle synchronized vertical scrolling between both panes.
    ToggleSyncScroll,
    /// Explicitly enable or disable synchronized vertical scrolling.
    SetSyncScroll(bool),
    /// Toggle soft line wrapping preference.
    ToggleSoftWrap,
    /// Toggle folding of unchanged context regions (`-U3`).
    ToggleFoldUnchanged,
    /// Expand a specific collapsed unchanged-context fold by `fold_id`.
    ExpandFold(usize),
    /// Toggle/expand the fold at or adjacent to the active cursor.
    ToggleFoldAtCursor,
    /// Expand all collapsed unchanged-context folds (`zR`).
    ExpandAllFolds,
    /// Collapse all unchanged-context folds (`zM`).
    CollapseAllFolds,
    /// Switch the Git line-level diff algorithm (`Histogram`, `Myers`, `Patience`).
    SetDiffAlgorithm(DiffAlgorithm),
    /// Force an immediate diff recomputation (`:diffupdate`).
    RefreshDiff,

    // --- Configuration, Display & Theme Switching ---
    /// Cycle forward through bundled and custom user themes.
    ThemeNext,
    /// Cycle backward through bundled and custom user themes.
    ThemePrev,
    /// Switch directly to a named theme (bundled or `<config_dir>/themes/<name>.toml`).
    SetTheme(String),
    /// Toggle visible whitespace glyphs (`·` for spaces, `→` for tabs).
    ToggleShowWhitespace,
    /// Cycle line number gutter style (`absolute` → `relative` → `none`).
    CycleLineNumbers,
    /// Cycle border drawing style (`rounded` → `plain` → `double` → `thick` → `none`).
    CycleBorderStyle,
    /// Toggle the right-edge `btop`-style diff minimap rail.
    ToggleMinimap,
    /// Toggle syntax highlighting blended beneath Git diff backgrounds.
    ToggleSyntaxHighlight,
    /// Explicitly set syntax language (`None` restores auto-detection).
    SetSyntaxLanguage(Option<SyntaxLang>),
    /// Persist current editor/diff/UI toggles into `reflex.toml`.
    SaveConfig,

    // --- Pane Transform Pipelines ---
    /// Open the floating Pane Transform Pipeline modal (`Ctrl+T` / `<Space> x`).
    OpenTransformModal,
    TransformChar(char),
    TransformBackspace,
    TransformMove(isize),
    TransformToggleTarget,
    TransformActivate,
    TransformClickItem(usize),
    /// Run a built-in or external shell transform on the target pane(s).
    RunTransform {
        spec: TransformSpec,
        target: TransformTarget,
    },

    // --- Lua Plugin & Hook API (`init.lua`) ---
    /// Evaluate a Lua snippet interactively (`:lua <code>`).
    EvalLua(String),
    /// Hot-reload `<config_dir>/init.lua` (`:reloadlua`).
    ReloadLua,
    /// Invoke a custom Ex command registered via `reflex.command(...)`.
    RunLuaCommand { name: String, arg: String },

    // --- 3-Way Merge Mode (`LOCAL | MERGED | REMOTE`) ---
    /// Jump to the next conflict marker block (`]x`).
    MergeNextConflict,
    /// Jump to the previous conflict marker block (`[x`).
    MergePrevConflict,
    /// Resolve the conflict block under the cursor (`Alt+1/2/3/4` / `:take ...`).
    MergeResolveConflict(MergeChoice),
    /// Abort merge and exit with non-zero exit code (`:cq` for `git mergetool`).
    AbortMergeQuit,

    // --- Git Hunk Navigation, Merging & Patch Export ---
    /// Jump to the next diff hunk (`]c` / `Alt+Down`).
    DiffNextHunk,
    /// Jump to the previous diff hunk (`[c` / `Alt+Up`).
    DiffPrevHunk,
    /// Push the hunk at cursor from the active pane into the opposite pane (Vim `dp`).
    DiffPutHunk,
    /// Pull the hunk at cursor from the opposite pane into the active pane (Vim `do`).
    DiffObtainHunk,
    /// Push the hunk at cursor from Left `[A]` into Right `[B]` (`Alt+Right`).
    DiffPushLeftToRight,
    /// Push the hunk at cursor from Right `[B]` into Left `[A]` (`Alt+Left`).
    DiffPushRightToLeft,
    /// Copy standard unified Git `.patch` to the clipboard.
    CopyPatch,
    /// Open the Save As modal to export a unified Git `.patch` file.
    OpenExportPatch,
    /// Export a unified Git `.patch` file directly to `path`.
    ExportPatchTo(PathBuf),

    // --- Search ---
    /// Open the live `/` / `Ctrl+F` search bar.
    OpenSearch,
    SearchChar(char),
    SearchBackspace,
    SearchMoveLeft,
    SearchMoveRight,
    SearchHome,
    SearchEnd,
    SearchToggleCase,
    SearchToggleScope,
    SearchConfirm,
    SearchNext,
    SearchPrev,
    SearchClear,

    // --- Command Palette & Help ---
    /// Open the floating Command Palette (`Ctrl+P`).
    OpenPalette,
    PaletteChar(char),
    PaletteBackspace,
    PaletteMove(isize),
    PaletteActivate,
    PaletteClickItem(usize),
    /// Toggle the floating Keybind Help cheatsheet (`?` / `F1`).
    ToggleHelp,
    HelpScroll(isize),

    // --- Divider Drag & Minimap Scrubbing ---
    StartDividerDrag,
    DragDivider(u16),
    ResetSplitRatio,
    MinimapScrollTo(u16),
    EndMouseDrag,
    /// Handle an atomic bracketed-paste block.
    Paste(String),
    /// Terminal resized to `(width, height)`.
    Resize(u16, u16),

    // --- File / Buffer I/O & Modals ---
    /// Open the floating `yazi`-style File Picker (`Ctrl+O`) for the active pane.
    OpenFilePicker,
    /// Open the floating Save As modal (`Ctrl+Shift+S`, or `Ctrl+S` on scratch/stream buffers).
    OpenSaveAs,
    /// Save the active pane in place (for file-backed buffers) or prompt Save As for scratch buffers.
    SavePane,
    /// Save the active pane to a new path, promoting Scratch/Stream buffers to File.
    SavePaneAs(PathBuf),
    /// Save the active pane and quit.
    SaveAndQuit { force: bool },
    /// Save all file-backed panes.
    SaveAll,
    /// Load a file into the active pane (`:e <path>`).
    OpenFile(PathBuf),

    // --- Clipboard ---
    /// Copy active selection to the OS clipboard (+ OSC 52 fallback).
    CopySelection,
    /// Cut active selection to the OS clipboard (+ OSC 52 fallback).
    CutSelection,
    /// Copy entire active pane buffer to the OS clipboard (+ OSC 52 fallback).
    CopyPaneAll,
    /// Paste plain text from the OS clipboard at cursor.
    PasteClipboard,
    /// Replace entire active pane buffer with text from the OS clipboard.
    PasteReplacePane,

    // --- Modal Interactions ---
    MenuMove(isize),
    MenuActivate,
    MenuActivateBack,
    MenuClickItem(usize),
    SaveAsChar(char),
    SaveAsBackspace,
    SaveAsDelete,
    SaveAsMoveLeft,
    SaveAsMoveRight,
    SaveAsHome,
    SaveAsEnd,
    SaveAsComplete,
    SaveAsSubmit,
    FilePickerMove(isize),
    FilePickerChar(char),
    FilePickerBackspace,
    FilePickerParent,
    FilePickerToggleHidden,
    FilePickerActivate,
    FilePickerClickItem(usize),
    ConfirmMove(isize),
    ConfirmChoose(ConfirmChoice),
    ConfirmActivate,
    ConfirmClickButton(usize),

    // --- Navigation & Viewport ---
    /// Move the cursor within the active pane.
    Move {
        motion: Motion,
        count: usize,
        extend_selection: bool,
    },
    /// Scroll a specific pane vertically (e.g., mouse wheel).
    ScrollPane { pane: PaneId, delta_y: isize },
    /// Click inside a pane's text area to focus and place cursor.
    ClickPane {
        pane: PaneId,
        line: usize,
        visual_col: usize,
    },

    // --- Text Editing ---
    InsertChar(char),
    InsertNewline,
    InsertTab,
    DeleteBackward,
    DeleteForward,
    SelectAll,
    Undo,
    Redo,

    // --- Vim Modal Operations ---
    VimEnterInsert(InsertEntry),
    VimExitToNormal,
    VimEnterVisual { linewise: bool },
    VimEnterCommand,
    VimCommandChar(char),
    VimCommandBackspace,
    VimCommandMoveLeft,
    VimCommandMoveRight,
    VimCommandHome,
    VimCommandEnd,
    VimExecuteCommand,
    VimDeleteCharUnderCursor { count: usize },
    VimDeleteCharBeforeCursor { count: usize },
    VimSubstituteChar { count: usize },
    VimReplaceChar(char),
    VimOperatorMotion {
        op: VimOperator,
        motion: Motion,
        count: usize,
    },
    VimOperatorLines {
        op: VimOperator,
        count: usize,
    },
    VimDeleteToEol { enter_insert: bool },
    VimVisualOperator(VimOperator),
    VimPasteRegister { after: bool },
    VimJoinLines { count: usize },

    /// Event was recognized or ignored with no state change required.
    Noop,
}
