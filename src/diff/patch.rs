use ropey::Rope;

use crate::app::PaneId;
use crate::diff::{DiffResult, InlineSpan, engine::extract_lines, format_git_range};

/// Classification of a single row in a Unified Git Diff (`@@ -a,b +c,d @@`) stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnifiedLineKind {
    Context,
    Removed,
    Added,
}

impl UnifiedLineKind {
    pub const fn prefix(self) -> char {
        match self {
            Self::Context => ' ',
            Self::Removed => '-',
            Self::Added => '+',
        }
    }
}

/// One line inside a `UnifiedChunk`, preserving original 0-indexed line numbers on both sides
/// plus any intra-line diff token spans computed for paired modified lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedLine {
    pub kind: UnifiedLineKind,
    pub left_line: Option<usize>,
    pub right_line: Option<usize>,
    pub text: String,
    pub inline_spans: Vec<InlineSpan>,
    pub hunk_index: Option<usize>,
}

/// A Git-standard unified diff chunk (`@@ -a,b +c,d @@`) grouping one or more nearby hunks
/// with surrounding context lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedChunk {
    pub header: String,
    pub left_start: usize,
    pub left_count: usize,
    pub right_start: usize,
    pub right_count: usize,
    pub lines: Vec<UnifiedLine>,
    pub hunk_indices: Vec<usize>,
}

/// Builds standard Git unified chunks (`-U<context_lines>`), automatically merging adjacent
/// hunks whose context windows touch or overlap (identical to `git diff -U<N>`).
pub fn build_unified_chunks(
    left: &Rope,
    right: &Rope,
    diff: &DiffResult,
    context_lines: usize,
) -> Vec<UnifiedChunk> {
    if diff.hunks.is_empty() {
        return Vec::new();
    }

    let left_lines = extract_lines(left);
    let right_lines = extract_lines(right);
    let left_total = left_lines.len();
    let right_total = right_lines.len();

    // Group hunks whose context ranges touch or overlap.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (idx, hunk) in diff.hunks.iter().enumerate() {
        if let Some(last_group) = groups.last_mut() {
            let prev = &diff.hunks[*last_group.last().unwrap()];
            let prev_end_with_ctx = prev.left_range.end.saturating_add(context_lines);
            let cur_start_with_ctx = hunk.left_range.start.saturating_sub(context_lines);
            if cur_start_with_ctx <= prev_end_with_ctx {
                last_group.push(idx);
                continue;
            }
        }
        groups.push(vec![idx]);
    }

    let mut chunks = Vec::with_capacity(groups.len());

    for group in groups {
        let first = &diff.hunks[group[0]];
        let last = &diff.hunks[*group.last().unwrap()];

        let chunk_left_start = first.left_range.start.saturating_sub(context_lines);
        let chunk_right_start = first.right_range.start.saturating_sub(context_lines);
        let chunk_left_end = (last.left_range.end + context_lines).min(left_total);
        let chunk_right_end = (last.right_range.end + context_lines).min(right_total);

        let left_count = chunk_left_end.saturating_sub(chunk_left_start);
        let right_count = chunk_right_end.saturating_sub(chunk_right_start);

        let header = format!(
            "@@ -{} +{} @@",
            format_git_range(chunk_left_start, left_count),
            format_git_range(chunk_right_start, right_count),
        );

        let mut lines = Vec::new();
        let mut l_cur = chunk_left_start;
        let mut r_cur = chunk_right_start;

        for &h_idx in &group {
            let hunk = &diff.hunks[h_idx];

            // Leading / intervening context lines before this hunk.
            let ctx_len = hunk.left_range.start.saturating_sub(l_cur);
            for offset in 0..ctx_len {
                let l = l_cur + offset;
                let r = r_cur + offset;
                if l < left_total && r < right_total {
                    lines.push(UnifiedLine {
                        kind: UnifiedLineKind::Context,
                        left_line: Some(l),
                        right_line: Some(r),
                        text: left_lines[l].clone(),
                        inline_spans: Vec::new(),
                        hunk_index: None,
                    });
                }
            }

            // Removed lines from Left (`-`).
            for l in hunk.left_range.clone() {
                if l < left_total {
                    let inline_spans = diff
                        .cell_for_doc_line(PaneId::Left, l)
                        .map(|c| c.inline_spans.clone())
                        .unwrap_or_default();
                    lines.push(UnifiedLine {
                        kind: UnifiedLineKind::Removed,
                        left_line: Some(l),
                        right_line: None,
                        text: left_lines[l].clone(),
                        inline_spans,
                        hunk_index: Some(h_idx),
                    });
                }
            }

            // Added lines from Right (`+`).
            for r in hunk.right_range.clone() {
                if r < right_total {
                    let inline_spans = diff
                        .cell_for_doc_line(PaneId::Right, r)
                        .map(|c| c.inline_spans.clone())
                        .unwrap_or_default();
                    lines.push(UnifiedLine {
                        kind: UnifiedLineKind::Added,
                        left_line: None,
                        right_line: Some(r),
                        text: right_lines[r].clone(),
                        inline_spans,
                        hunk_index: Some(h_idx),
                    });
                }
            }

            l_cur = hunk.left_range.end;
            r_cur = hunk.right_range.end;
        }

        // Trailing context lines after the last hunk in this group.
        let tail_len = chunk_left_end.saturating_sub(l_cur);
        for offset in 0..tail_len {
            let l = l_cur + offset;
            let r = r_cur + offset;
            if l < left_total && r < right_total {
                lines.push(UnifiedLine {
                    kind: UnifiedLineKind::Context,
                    left_line: Some(l),
                    right_line: Some(r),
                    text: left_lines[l].clone(),
                    inline_spans: Vec::new(),
                    hunk_index: None,
                });
            }
        }

        chunks.push(UnifiedChunk {
            header,
            left_start: chunk_left_start,
            left_count,
            right_start: chunk_right_start,
            right_count,
            lines,
            hunk_indices: group,
        });
    }

    chunks
}

/// Formats a complete standard unified Git `.patch` / `.diff` document.
/// Returns an empty string if there are no differences between the two buffers.
pub fn format_unified_patch(
    left_label: &str,
    right_label: &str,
    left: &Rope,
    right: &Rope,
    diff: &DiffResult,
    context_lines: usize,
) -> String {
    let chunks = build_unified_chunks(left, right, diff, context_lines);
    if chunks.is_empty() {
        return String::new();
    }

    let clean_left = sanitize_patch_label(left_label, "left");
    let clean_right = sanitize_patch_label(right_label, "right");

    let mut out = String::new();
    out.push_str(&format!("--- a/{clean_left}\n"));
    out.push_str(&format!("+++ b/{clean_right}\n"));

    for chunk in chunks {
        out.push_str(&chunk.header);
        out.push('\n');
        for line in chunk.lines {
            out.push(line.kind.prefix());
            out.push_str(&line.text);
            out.push('\n');
        }
    }

    out
}

fn sanitize_patch_label(label: &str, fallback: &str) -> String {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed == "[Scratch]" || trimmed == "[Stdin]" {
        fallback.to_string()
    } else {
        trimmed.trim_start_matches("./").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffOptions, engine};

    #[test]
    fn generates_valid_unified_git_patch_with_context_and_merged_nearby_hunks() {
        let left = Rope::from_str(
            "line1\nline2\nold3\nline4\nline5\nold6\nline7\nline8\nline9\nline10\nline11\nline12\nline13\nold14\nline15",
        );
        let right = Rope::from_str(
            "line1\nline2\nnew3\nline4\nline5\nnew6a\nnew6b\nline7\nline8\nline9\nline10\nline11\nline12\nline13\nnew14\nline15",
        );
        let diff = engine::compute_diff(&left, &right, &DiffOptions::default(), 0, 0, 0);
        assert_eq!(diff.hunks.len(), 3);

        // With -U3 context, hunks 0 (line 3) and 1 (line 6) are only 2 lines apart -> merged into chunk 0!
        // Hunk 2 (line 14) is 7 lines away -> separate chunk 1!
        let chunks = build_unified_chunks(&left, &right, &diff, 3);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].hunk_indices, vec![0, 1]);
        assert_eq!(chunks[0].header, "@@ -1,9 +1,10 @@");
        assert_eq!(chunks[1].hunk_indices, vec![2]);
        assert_eq!(chunks[1].header, "@@ -11,5 +12,5 @@");

        let patch = format_unified_patch("old.toml", "new.toml", &left, &right, &diff, 3);
        assert!(patch.starts_with("--- a/old.toml\n+++ b/new.toml\n@@ -1,9 +1,10 @@\n"));
        assert!(patch.contains(" line1\n line2\n-old3\n+new3\n line4\n line5\n-old6\n+new6a\n+new6b\n"));
        assert!(patch.contains("@@ -11,5 +12,5 @@\n line11\n line12\n line13\n-old14\n+new14\n line15\n"));
    }

    #[test]
    fn identical_buffers_produce_empty_patch() {
        let left = Rope::from_str("same\nlines");
        let right = Rope::from_str("same\nlines");
        let diff = engine::compute_diff(&left, &right, &DiffOptions::default(), 0, 0, 0);
        let patch = format_unified_patch("[Scratch]", "[Scratch]", &left, &right, &diff, 3);
        assert!(patch.is_empty());
    }

    #[test]
    fn scratch_labels_sanitize_to_left_and_right_in_patch() {
        let left = Rope::from_str("a\nb");
        let right = Rope::from_str("a\nc");
        let diff = engine::compute_diff(&left, &right, &DiffOptions::default(), 0, 0, 0);
        let patch = format_unified_patch("[Scratch]", "[Scratch]", &left, &right, &diff, 3);
        assert!(patch.contains("--- a/left\n+++ b/right\n"));
        assert!(patch.contains("-b\n+c\n"));
    }
}
