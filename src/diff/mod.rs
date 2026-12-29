pub mod alignment;
pub mod engine;
pub mod merge;
pub mod merge3;
pub mod patch;
pub mod worker;

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::app::PaneId;
pub use alignment::{DisplayMap, DisplayRow};

/// Comparison strategy: Git structural diff vs strict line-by-line / char-by-char literal match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareMode {
    /// Standard Git Histogram/Myers diff aligning shifted lines across hunks.
    #[default]
    GitDiff,
    /// Strict 1-to-1 line-by-line & character-by-character literal comparison (no line shifting).
    Literal,
}

impl CompareMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::GitDiff => "Git Diff",
            Self::Literal => "Literal",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::GitDiff => Self::Literal,
            Self::Literal => Self::GitDiff,
        }
    }
}

/// Line-level Git diff algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffAlgorithm {
    #[default]
    Histogram,
    Myers,
    #[allow(dead_code)]
    Patience,
}

impl DiffAlgorithm {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Histogram => "Git Histogram",
            Self::Myers => "Git Myers",
            Self::Patience => "Git Patience",
        }
    }

    pub(crate) const fn to_imara(self) -> imara_diff::Algorithm {
        match self {
            Self::Histogram | Self::Patience => imara_diff::Algorithm::Histogram,
            Self::Myers => imara_diff::Algorithm::Myers,
        }
    }
}

/// Granularity of intra-line diff highlighting on modified line pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntraLineMode {
    #[default]
    Word,
    #[allow(dead_code)]
    Char,
    None,
}

/// Configuration controlling Git-style line and intra-line diff computation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    pub compare_mode: CompareMode,
    pub algorithm: DiffAlgorithm,
    pub intra_line: IntraLineMode,
    /// Ignore all whitespace (`git diff -w`).
    pub ignore_whitespace: bool,
    /// Ignore changes in amount of whitespace (`git diff -b`).
    pub ignore_space_change: bool,
    /// Case-insensitive comparison (`git diff -i`).
    pub ignore_case: bool,
    /// Ignore hunks whose lines are all blank (`git diff --ignore-blank-lines`).
    pub ignore_blank_lines: bool,
    /// Pair modified lines horizontally (`~`) instead of strict Git `-`/`+` rows.
    pub paired_modified: bool,
    /// Safety cap on line length (in chars) for intra-line diffing to keep frame times < 16ms.
    pub max_intra_line_chars: usize,
    /// Background worker debounce window in milliseconds.
    pub debounce_ms: u64,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            compare_mode: CompareMode::GitDiff,
            algorithm: DiffAlgorithm::Histogram,
            intra_line: IntraLineMode::Word,
            ignore_whitespace: false,
            ignore_space_change: false,
            ignore_case: false,
            ignore_blank_lines: false,
            paired_modified: true,
            max_intra_line_chars: 2_000,
            debounce_ms: 25,
        }
    }
}

/// Classification of a Git diff hunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Removed,
    Modified,
}

/// A single Git-style diff hunk with 0-indexed document ranges and aligned visual range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub index: usize,
    pub kind: HunkKind,
    /// 0-indexed half-open line range in the Left (`[A]`) buffer.
    pub left_range: Range<usize>,
    /// 0-indexed half-open line range in the Right (`[B]`) buffer.
    pub right_range: Range<usize>,
    /// 0-indexed half-open row range in `DiffResult::aligned_rows`.
    pub visual_range: Range<usize>,
}

impl DiffHunk {
    /// Formats this hunk's range header in standard Git unified syntax (`@@ -a,b +c,d @@`).
    #[allow(dead_code)]
    pub fn git_header(&self) -> String {
        format!(
            "@@ -{} +{} @@",
            format_git_range(self.left_range.start, self.left_range.len()),
            format_git_range(self.right_range.start, self.right_range.len()),
        )
    }

    /// Formats a Git unified hunk header expanded by `context` surrounding lines.
    #[allow(dead_code)]
    pub fn git_header_with_context(
        &self,
        context: usize,
        left_total: usize,
        right_total: usize,
    ) -> String {
        let l_start = self.left_range.start.saturating_sub(context);
        let l_end = (self.left_range.end + context).min(left_total);
        let r_start = self.right_range.start.saturating_sub(context);
        let r_end = (self.right_range.end + context).min(right_total);
        format!(
            "@@ -{} +{} @@",
            format_git_range(l_start, l_end.saturating_sub(l_start)),
            format_git_range(r_start, r_end.saturating_sub(r_start)),
        )
    }
}

/// Formats a single side of a Git hunk header (`start,count`), following standard Git
/// zero-length range conventions (e.g. `0,0` for insertion at top, `a+1,count` otherwise).
pub fn format_git_range(start: usize, count: usize) -> String {
    if count == 0 {
        format!("{start},0")
    } else {
        format!("{},{count}", start + 1)
    }
}

/// Half-open Unicode grapheme range `[start, end)` highlighted within a modified line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineSpan {
    pub start: usize,
    pub end: usize,
}

impl InlineSpan {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// Visual diff classification for a single cell (pane side) on an aligned row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineDiffKind {
    Unchanged,
    Added,
    Removed,
    Modified,
}

/// Center gutter diff indicator for an aligned row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterMarker {
    None,
    Added,
    Removed,
    Modified,
}

impl GutterMarker {
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::None => "   ",
            Self::Added => " + ",
            Self::Removed => " - ",
            Self::Modified => " ~ ",
        }
    }
}

/// One side (Left or Right) of a single aligned visual row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignedCell {
    /// 0-indexed document line in this pane, or `None` for a virtual alignment filler (`╱╱╱╱`).
    pub doc_line: Option<usize>,
    pub kind: LineDiffKind,
    /// Sorted, non-overlapping intra-line changed grapheme spans.
    pub inline_spans: Vec<InlineSpan>,
}

impl AlignedCell {
    pub fn unchanged(doc_line: usize) -> Self {
        Self {
            doc_line: Some(doc_line),
            kind: LineDiffKind::Unchanged,
            inline_spans: Vec::new(),
        }
    }

    pub fn added(doc_line: usize) -> Self {
        Self {
            doc_line: Some(doc_line),
            kind: LineDiffKind::Added,
            inline_spans: Vec::new(),
        }
    }

    pub fn removed(doc_line: usize) -> Self {
        Self {
            doc_line: Some(doc_line),
            kind: LineDiffKind::Removed,
            inline_spans: Vec::new(),
        }
    }

    pub fn modified(doc_line: usize, inline_spans: Vec<InlineSpan>) -> Self {
        Self {
            doc_line: Some(doc_line),
            kind: LineDiffKind::Modified,
            inline_spans,
        }
    }

    pub fn filler(kind: LineDiffKind) -> Self {
        Self {
            doc_line: None,
            kind,
            inline_spans: Vec::new(),
        }
    }

    #[allow(dead_code)]
    pub fn is_filler(&self) -> bool {
        self.doc_line.is_none()
    }
}

/// A single horizontally aligned row across Pane `[A]`, the center diff gutter, and Pane `[B]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignedRow {
    pub left: AlignedCell,
    pub right: AlignedCell,
    pub gutter: GutterMarker,
    pub hunk_index: Option<usize>,
}

impl AlignedRow {
    pub fn cell(&self, pane: PaneId) -> &AlignedCell {
        match pane {
            PaneId::Left | PaneId::Base => &self.left,
            PaneId::Right => &self.right,
        }
    }
}

/// Git-style diffstat summary counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub hunks: usize,
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
}

/// Complete output of a diff pass, including hunks, aligned rows, stats, and
/// bidirectional `doc_line ↔ visual_row` coordinate maps.
#[derive(Debug, Clone, Default)]
pub struct DiffResult {
    #[allow(dead_code)]
    pub hunks: Vec<DiffHunk>,
    pub aligned_rows: Vec<AlignedRow>,
    pub stats: DiffStats,
    pub left_doc_to_visual: Vec<usize>,
    pub right_doc_to_visual: Vec<usize>,
    pub left_revision: u64,
    pub right_revision: u64,
    pub options_generation: u64,
}

impl DiffResult {
    pub fn visual_row_count(&self) -> usize {
        self.aligned_rows.len()
    }

    pub fn row(&self, visual_row: usize) -> Option<&AlignedRow> {
        self.aligned_rows.get(visual_row)
    }

    pub fn mapped_line_count(&self, pane: PaneId) -> usize {
        match pane {
            PaneId::Left | PaneId::Base => self.left_doc_to_visual.len(),
            PaneId::Right => self.right_doc_to_visual.len(),
        }
    }

    /// Maps a 0-indexed document line in `pane` to its aligned visual row index.
    /// Gracefully extrapolates if `doc_line` temporarily exceeds the last computed diff
    /// (e.g. during the ~25ms debounce window after pressing Enter at EOF).
    pub fn doc_line_to_visual_row(&self, pane: PaneId, doc_line: usize) -> usize {
        let map = match pane {
            PaneId::Left | PaneId::Base => &self.left_doc_to_visual,
            PaneId::Right => &self.right_doc_to_visual,
        };
        if map.is_empty() {
            return doc_line;
        }
        if let Some(&vrow) = map.get(doc_line) {
            vrow
        } else {
            let last_vrow = self.aligned_rows.len().saturating_sub(1);
            last_vrow.saturating_add(doc_line.saturating_sub(map.len()).saturating_add(1))
        }
    }

    /// Maps an aligned visual row index back to the exact document line in `pane`,
    /// returning `None` if that visual row is a filler spacer or out of bounds.
    #[allow(dead_code)]
    pub fn visual_row_to_doc_line(&self, pane: PaneId, visual_row: usize) -> Option<usize> {
        self.aligned_rows.get(visual_row)?.cell(pane).doc_line
    }

    /// Maps an aligned visual row index to the nearest real document line in `pane`
    /// (falling back upward, then downward, when clicking a filler spacer row).
    pub fn nearest_doc_line_for_visual_row(&self, pane: PaneId, visual_row: usize) -> usize {
        if self.aligned_rows.is_empty() {
            return 0;
        }
        let clamped = visual_row.min(self.aligned_rows.len() - 1);
        if let Some(line) = self.aligned_rows[clamped].cell(pane).doc_line {
            return line;
        }
        for row in (0..clamped).rev() {
            if let Some(line) = self.aligned_rows[row].cell(pane).doc_line {
                return line;
            }
        }
        for row in (clamped + 1)..self.aligned_rows.len() {
            if let Some(line) = self.aligned_rows[row].cell(pane).doc_line {
                return line;
            }
        }
        0
    }

    /// Returns the `AlignedCell` for a specific document line in `pane` (used when
    /// `sync_scroll` is disabled and panes scroll independently by document line).
    pub fn cell_for_doc_line(&self, pane: PaneId, doc_line: usize) -> Option<&AlignedCell> {
        let map = match pane {
            PaneId::Left | PaneId::Base => &self.left_doc_to_visual,
            PaneId::Right => &self.right_doc_to_visual,
        };
        let &vrow = map.get(doc_line)?;
        let cell = self.aligned_rows.get(vrow)?.cell(pane);
        (cell.doc_line == Some(doc_line)).then_some(cell)
    }
}
