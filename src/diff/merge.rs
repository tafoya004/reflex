use std::ops::Range;

use crate::app::PaneId;
use crate::buffer::rope_editor::RopeEditor;
use crate::diff::{DiffHunk, DiffResult};

/// Direction of a hunk transfer between Pane `[A]` (Left) and Pane `[B]` (Right).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeDirection {
    /// Push content from Left `[A]` into Right `[B]`.
    LeftToRight,
    /// Push content from Right `[B]` into Left `[A]`.
    RightToLeft,
}

impl MergeDirection {
    pub const fn source_pane(self) -> PaneId {
        match self {
            Self::LeftToRight => PaneId::Left,
            Self::RightToLeft => PaneId::Right,
        }
    }

    pub const fn target_pane(self) -> PaneId {
        match self {
            Self::LeftToRight => PaneId::Right,
            Self::RightToLeft => PaneId::Left,
        }
    }

    /// Vim `dp` (diff put): push from the currently active pane to the opposite pane.
    pub const fn put_from(active_pane: PaneId) -> Self {
        match active_pane {
            PaneId::Left | PaneId::Base => Self::LeftToRight,
            PaneId::Right => Self::RightToLeft,
        }
    }

    /// Vim `do` (diff obtain): pull from the opposite pane into the currently active pane.
    pub const fn obtain_into(active_pane: PaneId) -> Self {
        match active_pane {
            PaneId::Left | PaneId::Base => Self::RightToLeft,
            PaneId::Right => Self::LeftToRight,
        }
    }
}

/// Returns the document line range in `pane` for a hunk.
pub fn hunk_range_for(hunk: &DiffHunk, pane: PaneId) -> Range<usize> {
    match pane {
        PaneId::Left | PaneId::Base => hunk.left_range.clone(),
        PaneId::Right => hunk.right_range.clone(),
    }
}

/// Finds the hunk index currently under or immediately adjacent to `doc_line` in `pane`.
///
/// Priority:
/// 1. Exact containment (`range.start <= doc_line < range.end`)
/// 2. Hunk associated with `doc_line`'s aligned visual row
/// 3. Zero-length boundary hunk (pure insertion on the opposite pane) directly at
///    `doc_line` or immediately after `doc_line` (`range.start == doc_line` or `doc_line + 1`)
pub fn find_hunk_at_line(diff: &DiffResult, pane: PaneId, doc_line: usize) -> Option<usize> {
    if diff.hunks.is_empty() {
        return None;
    }

    // 1. Exact containment in this pane's range.
    for hunk in &diff.hunks {
        let range = hunk_range_for(hunk, pane);
        if !range.is_empty() && doc_line >= range.start && doc_line < range.end {
            return Some(hunk.index);
        }
    }

    // 2. Visual row lookup (catches empty-buffer / single-line aligned cases).
    let vrow = diff.doc_line_to_visual_row(pane, doc_line);
    if let Some(idx) = diff.row(vrow).and_then(|r| r.hunk_index) {
        return Some(idx);
    }

    // 3. Pure insertion on the opposite pane adjacent to the cursor line.
    for hunk in &diff.hunks {
        let range = hunk_range_for(hunk, pane);
        if range.is_empty() && (range.start == doc_line || range.start == doc_line + 1) {
            return Some(hunk.index);
        }
    }

    // 4. Visual row directly below or above cursor is a filler row belonging to a hunk.
    if let Some(idx) = diff
        .row(vrow.saturating_add(1))
        .filter(|r| r.cell(pane).is_filler())
        .and_then(|r| r.hunk_index)
    {
        return Some(idx);
    }
    if vrow > 0
        && let Some(idx) = diff
            .row(vrow - 1)
            .filter(|r| r.cell(pane).is_filler())
            .and_then(|r| r.hunk_index)
    {
        return Some(idx);
    }

    None
}

/// Finds the next hunk strictly after the cursor's current visual position (wrapping around if `wrap`).
pub fn next_hunk(
    diff: &DiffResult,
    pane: PaneId,
    current_doc_line: usize,
    wrap: bool,
) -> Option<&DiffHunk> {
    if diff.hunks.is_empty() {
        return None;
    }
    let current_vrow = diff.doc_line_to_visual_row(pane, current_doc_line);
    let current_hunk = find_hunk_at_line(diff, pane, current_doc_line);

    if let Some(cur_idx) = current_hunk {
        if cur_idx + 1 < diff.hunks.len() {
            return diff.hunks.get(cur_idx + 1);
        }
        return if wrap { diff.hunks.first() } else { None };
    }

    if let Some(hunk) = diff
        .hunks
        .iter()
        .find(|h| h.visual_range.start > current_vrow)
    {
        return Some(hunk);
    }

    if wrap { diff.hunks.first() } else { None }
}

/// Finds the previous hunk strictly before the cursor's current visual position (wrapping around if `wrap`).
pub fn prev_hunk(
    diff: &DiffResult,
    pane: PaneId,
    current_doc_line: usize,
    wrap: bool,
) -> Option<&DiffHunk> {
    if diff.hunks.is_empty() {
        return None;
    }
    let current_vrow = diff.doc_line_to_visual_row(pane, current_doc_line);
    let current_hunk = find_hunk_at_line(diff, pane, current_doc_line);

    if let Some(cur_idx) = current_hunk {
        if cur_idx > 0 {
            return diff.hunks.get(cur_idx - 1);
        }
        return if wrap { diff.hunks.last() } else { None };
    }

    if let Some(hunk) = diff
        .hunks
        .iter()
        .rev()
        .find(|h| h.visual_range.start < current_vrow)
    {
        return Some(hunk);
    }

    if wrap { diff.hunks.last() } else { None }
}

/// Target cursor line in `pane` when jumping to `hunk`.
pub fn hunk_jump_line(hunk: &DiffHunk, pane: PaneId, pane_line_count: usize) -> usize {
    let range = hunk_range_for(hunk, pane);
    let raw = if range.is_empty() {
        range.start.saturating_sub(0)
    } else {
        range.start
    };
    raw.min(pane_line_count.saturating_sub(1))
}

/// Applies a single hunk merge atomically (recording a single undo step in the target editor).
/// Returns `true` if the target buffer changed.
pub fn apply_hunk_merge(
    left: &mut RopeEditor,
    right: &mut RopeEditor,
    hunk: &DiffHunk,
    direction: MergeDirection,
) -> bool {
    match direction {
        MergeDirection::LeftToRight => {
            let source_lines = left.extract_line_range(hunk.left_range.clone());
            right.replace_line_range(hunk.right_range.clone(), &source_lines)
        }
        MergeDirection::RightToLeft => {
            let source_lines = right.extract_line_range(hunk.right_range.clone());
            left.replace_line_range(hunk.left_range.clone(), &source_lines)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffOptions, engine};

    #[test]
    fn hunk_push_and_pull_roundtrip_with_single_undo() {
        let mut left = RopeEditor::from_str("header\nold_line\nmid\nonly_left\nfooter");
        let mut right = RopeEditor::from_str("header\nnew_a\nnew_b\nmid\nfooter\nonly_right");

        let diff = engine::compute_diff(
            left.rope(),
            right.rope(),
            &DiffOptions::default(),
            0,
            0,
            0,
        );
        assert_eq!(diff.hunks.len(), 3);

        // 1. Push modified hunk 0 (Left -> Right): right's `new_a\nnew_b` becomes `old_line`.
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[0],
            MergeDirection::LeftToRight
        ));
        assert_eq!(right.text(), "header\nold_line\nmid\nfooter\nonly_right");

        // Single undo restores right completely.
        assert!(right.undo());
        assert_eq!(
            right.text(),
            "header\nnew_a\nnew_b\nmid\nfooter\nonly_right"
        );

        // 2. Pull hunk 0 (Right -> Left): left's `old_line` becomes `new_a\nnew_b`.
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[0],
            MergeDirection::RightToLeft
        ));
        assert_eq!(left.text(), "header\nnew_a\nnew_b\nmid\nonly_left\nfooter");
        assert!(left.undo());
        assert_eq!(left.text(), "header\nold_line\nmid\nonly_left\nfooter");

        // 3. Push pure-removal hunk 1 (Left -> Right): inserts `only_left` into Right.
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[1],
            MergeDirection::LeftToRight
        ));
        assert_eq!(
            right.text(),
            "header\nnew_a\nnew_b\nmid\nonly_left\nfooter\nonly_right"
        );
        assert!(right.undo());

        // 4. Push pure-addition hunk 2 (Left -> Right): deletes `only_right` from Right!
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[2],
            MergeDirection::LeftToRight
        ));
        assert_eq!(right.text(), "header\nnew_a\nnew_b\nmid\nfooter");
        assert!(right.undo());

        // 5. Pull pure-addition hunk 2 (Right -> Left): appends `only_right` to Left!
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[2],
            MergeDirection::RightToLeft
        ));
        assert_eq!(
            left.text(),
            "header\nold_line\nmid\nonly_left\nfooter\nonly_right"
        );
    }

    #[test]
    fn hunk_merge_handles_empty_scratch_to_populated_and_back() {
        let mut left = RopeEditor::from_str("");
        let mut right = RopeEditor::from_str("alpha\nbeta");

        let diff = engine::compute_diff(
            left.rope(),
            right.rope(),
            &DiffOptions::default(),
            0,
            0,
            0,
        );
        assert_eq!(diff.hunks.len(), 1);

        // Pull right into empty left -> left matches right.
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[0],
            MergeDirection::RightToLeft
        ));
        assert_eq!(left.text(), "alpha\nbeta");
        assert!(left.undo());
        assert_eq!(left.text(), "");

        // Push empty left into right -> right becomes empty.
        assert!(apply_hunk_merge(
            &mut left,
            &mut right,
            &diff.hunks[0],
            MergeDirection::LeftToRight
        ));
        assert_eq!(right.text(), "");
        assert!(right.undo());
        assert_eq!(right.text(), "alpha\nbeta");
    }

    #[test]
    fn next_and_prev_hunk_navigation_wraps_cleanly() {
        let left = RopeEditor::from_str("a\nb1\nc\nd\ne1\nf");
        let right = RopeEditor::from_str("a\nb2\nc\nd\ne2\nf");
        let diff = engine::compute_diff(
            left.rope(),
            right.rope(),
            &DiffOptions::default(),
            0,
            0,
            0,
        );
        assert_eq!(diff.hunks.len(), 2);

        // From line 0 -> hunk 0 (line 1).
        assert_eq!(next_hunk(&diff, PaneId::Left, 0, true).unwrap().index, 0);
        // From hunk 0 (line 1) -> hunk 1 (line 4).
        assert_eq!(next_hunk(&diff, PaneId::Left, 1, true).unwrap().index, 1);
        // From hunk 1 (line 4) wraps -> hunk 0.
        assert_eq!(next_hunk(&diff, PaneId::Left, 4, true).unwrap().index, 0);
        // Prev from line 0 wraps -> hunk 1.
        assert_eq!(prev_hunk(&diff, PaneId::Left, 0, true).unwrap().index, 1);
        // Prev from hunk 1 (line 4) -> hunk 0.
        assert_eq!(prev_hunk(&diff, PaneId::Left, 4, true).unwrap().index, 0);
    }
}
