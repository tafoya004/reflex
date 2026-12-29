use std::collections::HashSet;

use crate::diff::{
    AlignedCell, AlignedRow, DiffHunk, DiffOptions, DiffResult, DiffStats, GutterMarker, HunkKind,
    LineDiffKind,
    engine::{RawRegion, compute_intra_line_diff},
};

/// A single display row after optional Unchanged Context Folding (`-U3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayRow {
    /// Renders `DiffResult::aligned_rows[vrow]`.
    Aligned(usize),
    /// Collapsed stretch of identical unchanged lines (`─── N unchanged lines ───`).
    Folded {
        /// Stable fold identifier (equal to `start_vrow`) used to track expanded folds.
        fold_id: usize,
        start_vrow: usize,
        end_vrow: usize,
        count: usize,
    },
}

/// Projection of `DiffResult::aligned_rows` into visible display rows when
/// unchanged-context folding (`-U3`) is enabled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisplayMap {
    pub rows: Vec<DisplayRow>,
    vrow_to_display: Vec<usize>,
}

impl DisplayMap {
    /// Builds a `DisplayMap` over `diff` using `context_lines` (`-U3` default).
    /// Folds whose `fold_id` (`start_vrow`) is in `expanded_folds` stay expanded.
    pub fn build(
        diff: &DiffResult,
        fold_enabled: bool,
        context_lines: usize,
        expanded_folds: &HashSet<usize>,
    ) -> Self {
        let total = diff.aligned_rows.len();
        if total == 0 {
            return Self::default();
        }

        if !fold_enabled {
            let rows = (0..total).map(DisplayRow::Aligned).collect();
            let vrow_to_display = (0..total).collect();
            return Self {
                rows,
                vrow_to_display,
            };
        }

        // Determine which aligned rows must remain visible (hunk rows + surrounding context).
        let mut visible = vec![false; total];
        if diff.hunks.is_empty() {
            // Identical documents: keep leading `context_lines` visible and fold the rest if large.
            for flag in visible.iter_mut().take(context_lines.min(total)) {
                *flag = true;
            }
        } else {
            for hunk in &diff.hunks {
                let start = hunk.visual_range.start.saturating_sub(context_lines);
                let end = hunk.visual_range.end.saturating_add(context_lines).min(total);
                for flag in &mut visible[start..end] {
                    *flag = true;
                }
            }
        }

        let mut rows = Vec::with_capacity(total);
        let mut vrow_to_display = vec![0usize; total];

        let mut idx = 0usize;
        while idx < total {
            if visible[idx] {
                let d_idx = rows.len();
                rows.push(DisplayRow::Aligned(idx));
                vrow_to_display[idx] = d_idx;
                idx += 1;
                continue;
            }

            let run_start = idx;
            while idx < total && !visible[idx] {
                idx += 1;
            }
            let run_end = idx;
            let count = run_end - run_start;

            // Don't collapse a single unchanged line (saving 0 rows) or an explicitly expanded fold.
            if count <= 1 || expanded_folds.contains(&run_start) {
                for (v, slot) in vrow_to_display
                    .iter_mut()
                    .enumerate()
                    .take(run_end)
                    .skip(run_start)
                {
                    let d_idx = rows.len();
                    rows.push(DisplayRow::Aligned(v));
                    *slot = d_idx;
                }
            } else {
                let d_idx = rows.len();
                rows.push(DisplayRow::Folded {
                    fold_id: run_start,
                    start_vrow: run_start,
                    end_vrow: run_end,
                    count,
                });
                for slot in &mut vrow_to_display[run_start..run_end] {
                    *slot = d_idx;
                }
            }
        }

        Self {
            rows,
            vrow_to_display,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn get(&self, display_idx: usize) -> Option<DisplayRow> {
        self.rows.get(display_idx).copied()
    }

    /// Maps an aligned visual row `vrow` to its display row index (or the fold containing it).
    pub fn vrow_to_display(&self, vrow: usize) -> usize {
        if self.vrow_to_display.is_empty() {
            return vrow;
        }
        if let Some(&d) = self.vrow_to_display.get(vrow) {
            d
        } else {
            let last_d = self.rows.len().saturating_sub(1);
            last_d.saturating_add(vrow.saturating_sub(self.vrow_to_display.len()).saturating_add(1))
        }
    }

    /// Maps a display row index back to its starting aligned visual row.
    pub fn display_to_vrow(&self, display_idx: usize) -> usize {
        match self.rows.get(display_idx) {
            Some(DisplayRow::Aligned(v)) => *v,
            Some(DisplayRow::Folded { start_vrow, .. }) => *start_vrow,
            None => self
                .vrow_to_display
                .len()
                .saturating_add(display_idx.saturating_sub(self.rows.len())),
        }
    }

    /// If `vrow` is inside or directly adjacent to a collapsed fold, returns that fold's `fold_id`.
    pub fn fold_near_vrow(&self, vrow: usize) -> Option<usize> {
        let d_idx = self.vrow_to_display(vrow);
        if let Some(DisplayRow::Folded { fold_id, .. }) = self.get(d_idx) {
            return Some(fold_id);
        }
        if let Some(DisplayRow::Folded { fold_id, .. }) = self.get(d_idx.saturating_add(1)) {
            return Some(fold_id);
        }
        if d_idx > 0
            && let Some(DisplayRow::Folded { fold_id, .. }) = self.get(d_idx - 1)
        {
            return Some(fold_id);
        }
        None
    }
}

/// Converts line-level diff regions into horizontally aligned rows with virtual filler
/// spacers (`╱╱╱╱`), inline token spans, hunk metadata, and bidirectional
/// `doc_line ↔ visual_row` maps.
pub(crate) fn build_alignment(
    left_lines: &[String],
    right_lines: &[String],
    regions: &[RawRegion],
    options: &DiffOptions,
) -> DiffResult {
    // Both buffers empty: emit a single unchanged row so both empty editors show line 1.
    if left_lines.is_empty() && right_lines.is_empty() {
        return DiffResult {
            hunks: Vec::new(),
            aligned_rows: vec![AlignedRow {
                left: AlignedCell::unchanged(0),
                right: AlignedCell::unchanged(0),
                gutter: GutterMarker::None,
                hunk_index: None,
            }],
            stats: DiffStats::default(),
            left_doc_to_visual: vec![0],
            right_doc_to_visual: vec![0],
            left_revision: 0,
            right_revision: 0,
            options_generation: 0,
        };
    }

    let est_rows = left_lines.len().max(right_lines.len()) + 16;
    let mut aligned_rows: Vec<AlignedRow> = Vec::with_capacity(est_rows);
    let mut hunks: Vec<DiffHunk> = Vec::with_capacity(regions.len());
    let mut stats = DiffStats::default();

    let mut left_doc_to_visual = vec![0usize; left_lines.len().max(1)];
    let mut right_doc_to_visual = vec![0usize; right_lines.len().max(1)];

    let mut left_cursor = 0usize;
    let mut right_cursor = 0usize;

    for region in regions {
        // Emit identical anchor lines preceding this region.
        let unchanged_len = region.left_range.start.saturating_sub(left_cursor);
        for offset in 0..unchanged_len {
            let l = left_cursor + offset;
            let r = right_cursor + offset;
            let vrow = aligned_rows.len();
            left_doc_to_visual[l] = vrow;
            right_doc_to_visual[r] = vrow;
            aligned_rows.push(AlignedRow {
                left: AlignedCell::unchanged(l),
                right: AlignedCell::unchanged(r),
                gutter: GutterMarker::None,
                hunk_index: None,
            });
        }

        let l_len = region.left_range.len();
        let r_len = region.right_range.len();

        if !region.is_diff {
            // Ignored blank-line region: keep lines aligned neutrally without counting as diff.
            let paired = l_len.min(r_len);
            for i in 0..paired {
                let l = region.left_range.start + i;
                let r = region.right_range.start + i;
                let vrow = aligned_rows.len();
                left_doc_to_visual[l] = vrow;
                right_doc_to_visual[r] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::unchanged(l),
                    right: AlignedCell::unchanged(r),
                    gutter: GutterMarker::None,
                    hunk_index: None,
                });
            }
            for i in paired..l_len {
                let l = region.left_range.start + i;
                let vrow = aligned_rows.len();
                left_doc_to_visual[l] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::unchanged(l),
                    right: AlignedCell::filler(LineDiffKind::Unchanged),
                    gutter: GutterMarker::None,
                    hunk_index: None,
                });
            }
            for i in paired..r_len {
                let r = region.right_range.start + i;
                let vrow = aligned_rows.len();
                right_doc_to_visual[r] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::filler(LineDiffKind::Unchanged),
                    right: AlignedCell::unchanged(r),
                    gutter: GutterMarker::None,
                    hunk_index: None,
                });
            }

            left_cursor = region.left_range.end;
            right_cursor = region.right_range.end;
            continue;
        }

        let hunk_idx = hunks.len();
        let visual_start = aligned_rows.len();
        let kind = match (l_len > 0, r_len > 0) {
            (false, true) => HunkKind::Added,
            (true, false) => HunkKind::Removed,
            _ => HunkKind::Modified,
        };

        if options.paired_modified && l_len > 0 && r_len > 0 {
            let paired = l_len.min(r_len);
            for i in 0..paired {
                let l = region.left_range.start + i;
                let r = region.right_range.start + i;
                let (left_spans, right_spans) =
                    compute_intra_line_diff(&left_lines[l], &right_lines[r], options);
                let vrow = aligned_rows.len();
                left_doc_to_visual[l] = vrow;
                right_doc_to_visual[r] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::modified(l, left_spans),
                    right: AlignedCell::modified(r, right_spans),
                    gutter: GutterMarker::Modified,
                    hunk_index: Some(hunk_idx),
                });
            }
            for i in paired..l_len {
                let l = region.left_range.start + i;
                let vrow = aligned_rows.len();
                left_doc_to_visual[l] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::removed(l),
                    right: AlignedCell::filler(LineDiffKind::Removed),
                    gutter: GutterMarker::Removed,
                    hunk_index: Some(hunk_idx),
                });
            }
            for i in paired..r_len {
                let r = region.right_range.start + i;
                let vrow = aligned_rows.len();
                right_doc_to_visual[r] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::filler(LineDiffKind::Added),
                    right: AlignedCell::added(r),
                    gutter: GutterMarker::Added,
                    hunk_index: Some(hunk_idx),
                });
            }
            stats.modified += paired;
        } else {
            for l in region.left_range.clone() {
                let vrow = aligned_rows.len();
                left_doc_to_visual[l] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::removed(l),
                    right: AlignedCell::filler(LineDiffKind::Removed),
                    gutter: GutterMarker::Removed,
                    hunk_index: Some(hunk_idx),
                });
            }
            for r in region.right_range.clone() {
                let vrow = aligned_rows.len();
                right_doc_to_visual[r] = vrow;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::filler(LineDiffKind::Added),
                    right: AlignedCell::added(r),
                    gutter: GutterMarker::Added,
                    hunk_index: Some(hunk_idx),
                });
            }
        }

        let visual_end = aligned_rows.len();
        hunks.push(DiffHunk {
            index: hunk_idx,
            kind,
            left_range: region.left_range.clone(),
            right_range: region.right_range.clone(),
            visual_range: visual_start..visual_end,
        });

        stats.hunks += 1;
        stats.removed += l_len;
        stats.added += r_len;

        left_cursor = region.left_range.end;
        right_cursor = region.right_range.end;
    }

    // Emit trailing identical lines after the last region.
    let trailing = left_lines.len().saturating_sub(left_cursor);
    for offset in 0..trailing {
        let l = left_cursor + offset;
        let r = right_cursor + offset;
        if r >= right_lines.len() {
            break;
        }
        let vrow = aligned_rows.len();
        left_doc_to_visual[l] = vrow;
        right_doc_to_visual[r] = vrow;
        aligned_rows.push(AlignedRow {
            left: AlignedCell::unchanged(l),
            right: AlignedCell::unchanged(r),
            gutter: GutterMarker::None,
            hunk_index: None,
        });
    }

    DiffResult {
        hunks,
        aligned_rows,
        stats,
        left_doc_to_visual,
        right_doc_to_visual,
        left_revision: 0,
        right_revision: 0,
        options_generation: 0,
    }
}

#[cfg(test)]
mod tests {
    use crate::app::PaneId;
    use crate::diff::{DiffOptions, GutterMarker, LineDiffKind, engine::compute_diff_str};

    #[test]
    fn alignment_inserts_filler_rows_and_preserves_bidirectional_coordinate_mapping() {
        let left = "header\nold_1\nanchor\nremoved_a\nremoved_b\nfooter";
        let right = "header\nnew_1\nnew_2\nanchor\nfooter";

        let res = compute_diff_str(left, right, &DiffOptions::default());

        // Check alignment of matching anchor & footer lines on identical visual rows.
        let left_anchor_vrow = res.doc_line_to_visual_row(PaneId::Left, 2);
        let right_anchor_vrow = res.doc_line_to_visual_row(PaneId::Right, 3);
        assert_eq!(left_anchor_vrow, right_anchor_vrow);

        let left_footer_vrow = res.doc_line_to_visual_row(PaneId::Left, 5);
        let right_footer_vrow = res.doc_line_to_visual_row(PaneId::Right, 4);
        assert_eq!(left_footer_vrow, right_footer_vrow);

        // Verify exact bidirectional roundtrip for every line in both documents.
        for l in 0..6 {
            let vrow = res.doc_line_to_visual_row(PaneId::Left, l);
            assert_eq!(res.visual_row_to_doc_line(PaneId::Left, vrow), Some(l));
        }
        for r in 0..5 {
            let vrow = res.doc_line_to_visual_row(PaneId::Right, r);
            assert_eq!(res.visual_row_to_doc_line(PaneId::Right, vrow), Some(r));
        }

        // Row 2 should be Left filler for right's extra added line `new_2`.
        assert!(res.aligned_rows[2].left.is_filler());
        assert_eq!(res.aligned_rows[2].right.doc_line, Some(2));
        assert_eq!(res.aligned_rows[2].gutter, GutterMarker::Added);
        // Clicking the filler on Left resolves cleanly to the nearest real line above (1).
        assert_eq!(res.nearest_doc_line_for_visual_row(PaneId::Left, 2), 1);

        // Rows 4 and 5 are pure removals on Left with fillers on Right.
        assert_eq!(res.aligned_rows[4].left.kind, LineDiffKind::Removed);
        assert!(res.aligned_rows[4].right.is_filler());
        assert_eq!(res.aligned_rows[5].left.kind, LineDiffKind::Removed);
        assert!(res.aligned_rows[5].right.is_filler());
    }

    #[test]
    fn strict_git_mode_emits_unpaired_removed_then_added_rows() {
        let left = "same\nold\nend";
        let right = "same\nnew\nend";
        let opts = DiffOptions {
            paired_modified: false,
            ..DiffOptions::default()
        };
        let res = compute_diff_str(left, right, &opts);
        assert_eq!(res.aligned_rows.len(), 4);
        assert_eq!(res.aligned_rows[1].gutter, GutterMarker::Removed);
        assert_eq!(res.aligned_rows[1].left.doc_line, Some(1));
        assert!(res.aligned_rows[1].right.is_filler());
        assert_eq!(res.aligned_rows[2].gutter, GutterMarker::Added);
        assert!(res.aligned_rows[2].left.is_filler());
        assert_eq!(res.aligned_rows[2].right.doc_line, Some(1));
        assert_eq!(res.doc_line_to_visual_row(PaneId::Left, 2), 3);
        assert_eq!(res.doc_line_to_visual_row(PaneId::Right, 2), 3);
    }

    #[test]
    fn unchanged_context_folding_collapses_and_expands_with_u3_context() {
        use std::collections::HashSet;
        use crate::diff::{DisplayMap, DisplayRow};

        // 20 identical lines with a single change at line 10.
        let mut left_lines: Vec<String> = (1..=20).map(|i| format!("line {i}")).collect();
        let mut right_lines = left_lines.clone();
        left_lines[10] = "old line 11".to_string();
        right_lines[10] = "new line 11".to_string();

        let res = compute_diff_str(
            &left_lines.join("\n"),
            &right_lines.join("\n"),
            &DiffOptions::default(),
        );
        assert_eq!(res.hunks.len(), 1);
        assert_eq!(res.hunks[0].visual_range, 10..11);

        let mut expanded = HashSet::new();
        let folded = DisplayMap::build(&res, true, 3, &expanded);
        // Visible around line 10 with -U3: lines 7..=13 (7 rows).
        // Before: lines 0..7 -> 1 fold (count 7, fold_id 0).
        // After: lines 14..20 -> 1 fold (count 6, fold_id 14).
        assert_eq!(folded.len(), 9);
        assert_eq!(
            folded.get(0),
            Some(DisplayRow::Folded {
                fold_id: 0,
                start_vrow: 0,
                end_vrow: 7,
                count: 7,
            })
        );
        assert_eq!(folded.get(1), Some(DisplayRow::Aligned(7)));
        assert_eq!(folded.get(4), Some(DisplayRow::Aligned(10)));
        assert_eq!(
            folded.get(8),
            Some(DisplayRow::Folded {
                fold_id: 14,
                start_vrow: 14,
                end_vrow: 20,
                count: 6,
            })
        );
        assert_eq!(folded.vrow_to_display(10), 4);
        assert_eq!(folded.vrow_to_display(2), 0);
        assert_eq!(folded.display_to_vrow(0), 0);
        assert_eq!(folded.fold_near_vrow(7), Some(0));

        // Expanding fold 0 reveals lines 0..7 while keeping fold 14 collapsed.
        expanded.insert(0);
        let half = DisplayMap::build(&res, true, 3, &expanded);
        assert_eq!(half.len(), 15);
        assert_eq!(half.get(0), Some(DisplayRow::Aligned(0)));
        assert!(matches!(half.get(14), Some(DisplayRow::Folded { fold_id: 14, .. })));
    }
}
