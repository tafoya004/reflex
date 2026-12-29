use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};
use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

use crate::diff::{
    AlignedCell, AlignedRow, CompareMode, DiffHunk, DiffOptions, DiffResult, DiffStats,
    GutterMarker, HunkKind, InlineSpan, IntraLineMode, LineDiffKind, alignment::build_alignment,
};

/// Internal contiguous diff or ignored-blank region emitted by the line-level pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawRegion {
    pub left_range: Range<usize>,
    pub right_range: Range<usize>,
    pub is_diff: bool,
}

/// Extract lines from a `Rope` without trailing `\n` / `\r`.
/// Returns an empty `Vec` for a completely empty buffer (`len_chars() == 0`) so
/// scratch-vs-text comparisons produce exact Git `+N -0` diffstats.
pub(crate) fn extract_lines(rope: &Rope) -> Vec<String> {
    if rope.len_chars() == 0 {
        return Vec::new();
    }
    let count = rope.len_lines();
    let mut lines = Vec::with_capacity(count);
    for idx in 0..count {
        let slice = rope.line(idx);
        let mut s = slice.to_string();
        while s.ends_with('\n') || s.ends_with('\r') {
            s.pop();
        }
        lines.push(s);
    }
    lines
}

/// Normalize a single line according to Git-style diff options (`-w`, `-b`, `-i`).
pub(crate) fn normalize_line(line: &str, options: &DiffOptions) -> String {
    let ws_adjusted: String = if options.ignore_whitespace {
        line.chars().filter(|c| !c.is_whitespace()).collect()
    } else if options.ignore_space_change {
        collapse_whitespace(line)
    } else {
        line.to_string()
    };

    if options.ignore_case {
        ws_adjusted.to_lowercase()
    } else {
        ws_adjusted
    }
}

fn collapse_whitespace(line: &str) -> String {
    let trimmed = line.trim_end_matches(char::is_whitespace);
    let mut out = String::with_capacity(trimmed.len());
    let mut in_ws = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn is_blank_line(line: &str) -> bool {
    line.chars().all(char::is_whitespace)
}

/// Compute a full Git-style two-stage diff (line-level hunks + intra-line token spans +
/// aligned visual rows) between two `Rope` snapshots.
pub fn compute_diff(
    left: &Rope,
    right: &Rope,
    options: &DiffOptions,
    left_revision: u64,
    right_revision: u64,
    options_generation: u64,
) -> DiffResult {
    let left_lines = extract_lines(left);
    let right_lines = extract_lines(right);

    let mut result = match options.compare_mode {
        CompareMode::GitDiff => {
            let regions = compute_line_regions(&left_lines, &right_lines, options);
            build_alignment(&left_lines, &right_lines, &regions, options)
        }
        CompareMode::Literal => compute_literal_diff(&left_lines, &right_lines, options),
    };
    result.left_revision = left_revision;
    result.right_revision = right_revision;
    result.options_generation = options_generation;
    result
}

/// Strict 1-to-1 line-by-line & character-by-character literal comparison.
///
/// Never shifts or re-aligns lines across different line numbers and never ignores
/// whitespace, tabs, blank lines, or casing: line `i` of Left is compared directly
/// against line `i` of Right (`left[i] == right[i]`).
fn compute_literal_diff(
    left_lines: &[String],
    right_lines: &[String],
    options: &DiffOptions,
) -> DiffResult {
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

    let max_len = left_lines.len().max(right_lines.len());
    let mut aligned_rows = Vec::with_capacity(max_len);
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut stats = DiffStats::default();

    let mut left_doc_to_visual = vec![0usize; left_lines.len().max(1)];
    let mut right_doc_to_visual = vec![0usize; right_lines.len().max(1)];

    // Track an in-progress contiguous run of differing rows so hunk nav (`]c`/`[c`) & merging work.
    struct OpenHunk {
        index: usize,
        left_start: usize,
        left_end: usize,
        right_start: usize,
        right_end: usize,
        visual_start: usize,
    }
    let mut open: Option<OpenHunk> = None;

    let flush_open = |open: &mut Option<OpenHunk>, hunks: &mut Vec<DiffHunk>, stats: &mut DiffStats, visual_end: usize| {
        if let Some(h) = open.take() {
            let l_len = h.left_end.saturating_sub(h.left_start);
            let r_len = h.right_end.saturating_sub(h.right_start);
            let kind = match (l_len > 0, r_len > 0) {
                (false, true) => HunkKind::Added,
                (true, false) => HunkKind::Removed,
                _ => HunkKind::Modified,
            };
            hunks.push(DiffHunk {
                index: h.index,
                kind,
                left_range: h.left_start..h.left_end,
                right_range: h.right_start..h.right_end,
                visual_range: h.visual_start..visual_end,
            });
            stats.hunks += 1;
        }
    };

    for i in 0..max_len {
        let l_opt = left_lines.get(i);
        let r_opt = right_lines.get(i);

        match (l_opt, r_opt) {
            (Some(l), Some(r)) if l == r => {
                flush_open(&mut open, &mut hunks, &mut stats, aligned_rows.len());
                left_doc_to_visual[i] = i;
                right_doc_to_visual[i] = i;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::unchanged(i),
                    right: AlignedCell::unchanged(i),
                    gutter: GutterMarker::None,
                    hunk_index: None,
                });
            }
            (Some(l), Some(r)) => {
                let hunk_idx = match open.as_mut() {
                    Some(h) => {
                        h.left_end = i + 1;
                        h.right_end = i + 1;
                        h.index
                    }
                    None => {
                        let idx = hunks.len();
                        open = Some(OpenHunk {
                            index: idx,
                            left_start: i,
                            left_end: i + 1,
                            right_start: i,
                            right_end: i + 1,
                            visual_start: i,
                        });
                        idx
                    }
                };
                let (l_spans, r_spans) =
                    compute_literal_char_diff(l, r, options.max_intra_line_chars);
                left_doc_to_visual[i] = i;
                right_doc_to_visual[i] = i;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::modified(i, l_spans),
                    right: AlignedCell::modified(i, r_spans),
                    gutter: GutterMarker::Modified,
                    hunk_index: Some(hunk_idx),
                });
                stats.removed += 1;
                stats.added += 1;
                stats.modified += 1;
            }
            (Some(_), None) => {
                let hunk_idx = match open.as_mut() {
                    Some(h) => {
                        h.left_end = i + 1;
                        h.index
                    }
                    None => {
                        let idx = hunks.len();
                        open = Some(OpenHunk {
                            index: idx,
                            left_start: i,
                            left_end: i + 1,
                            right_start: right_lines.len(),
                            right_end: right_lines.len(),
                            visual_start: i,
                        });
                        idx
                    }
                };
                left_doc_to_visual[i] = i;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::removed(i),
                    right: AlignedCell::filler(LineDiffKind::Removed),
                    gutter: GutterMarker::Removed,
                    hunk_index: Some(hunk_idx),
                });
                stats.removed += 1;
            }
            (None, Some(_)) => {
                let hunk_idx = match open.as_mut() {
                    Some(h) => {
                        h.right_end = i + 1;
                        h.index
                    }
                    None => {
                        let idx = hunks.len();
                        open = Some(OpenHunk {
                            index: idx,
                            left_start: left_lines.len(),
                            left_end: left_lines.len(),
                            right_start: i,
                            right_end: i + 1,
                            visual_start: i,
                        });
                        idx
                    }
                };
                right_doc_to_visual[i] = i;
                aligned_rows.push(AlignedRow {
                    left: AlignedCell::filler(LineDiffKind::Added),
                    right: AlignedCell::added(i),
                    gutter: GutterMarker::Added,
                    hunk_index: Some(hunk_idx),
                });
                stats.added += 1;
            }
            (None, None) => unreachable!(),
        }
    }

    flush_open(&mut open, &mut hunks, &mut stats, aligned_rows.len());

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

/// Strict positional grapheme-by-grapheme comparison (`left[j] == right[j]`) for Literal mode.
fn compute_literal_char_diff(
    left_line: &str,
    right_line: &str,
    max_chars: usize,
) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    if (left_line.len() > max_chars && left_line.chars().count() > max_chars)
        || (right_line.len() > max_chars && right_line.chars().count() > max_chars)
    {
        return (Vec::new(), Vec::new());
    }
    let lg: Vec<&str> = left_line.graphemes(true).collect();
    let rg: Vec<&str> = right_line.graphemes(true).collect();
    let max_g = lg.len().max(rg.len());

    let mut left_spans = Vec::new();
    let mut right_spans = Vec::new();
    for j in 0..max_g {
        if lg.get(j) != rg.get(j) {
            if j < lg.len() {
                push_merged_span(&mut left_spans, InlineSpan::new(j, j + 1));
            }
            if j < rg.len() {
                push_merged_span(&mut right_spans, InlineSpan::new(j, j + 1));
            }
        }
    }
    (left_spans, right_spans)
}

/// Convenience helper computing a `DiffResult` directly from string slices.
#[allow(dead_code)]
pub fn compute_diff_str(left: &str, right: &str, options: &DiffOptions) -> DiffResult {
    let left_rope = Rope::from_str(left);
    let right_rope = Rope::from_str(right);
    compute_diff(&left_rope, &right_rope, options, 0, 0, 0)
}

fn compute_line_regions(
    left_lines: &[String],
    right_lines: &[String],
    options: &DiffOptions,
) -> Vec<RawRegion> {
    if left_lines.is_empty() && right_lines.is_empty() {
        return Vec::new();
    }

    let needs_norm =
        options.ignore_whitespace || options.ignore_space_change || options.ignore_case;

    let mut input: InternedInput<String> = InternedInput::default();
    input.reserve(left_lines.len() as u32, right_lines.len() as u32);
    if needs_norm {
        input.update_before(left_lines.iter().map(|l| normalize_line(l, options)));
        input.update_after(right_lines.iter().map(|l| normalize_line(l, options)));
    } else {
        input.update_before(left_lines.iter().cloned());
        input.update_after(right_lines.iter().cloned());
    }

    let mut diff = Diff::compute(options.algorithm.to_imara(), &input);
    if options.ignore_whitespace {
        diff.postprocess_no_heuristic(&input);
    } else {
        diff.postprocess_lines(&input);
    }

    let mut regions = Vec::new();
    for hunk in diff.hunks() {
        let left_range = (hunk.before.start as usize)..(hunk.before.end as usize);
        let right_range = (hunk.after.start as usize)..(hunk.after.end as usize);

        let ignored_blank = options.ignore_blank_lines
            && left_lines[left_range.clone()]
                .iter()
                .all(|l| is_blank_line(l))
            && right_lines[right_range.clone()]
                .iter()
                .all(|l| is_blank_line(l));

        regions.push(RawRegion {
            left_range,
            right_range,
            is_diff: !ignored_blank,
        });
    }

    regions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Word,
    Whitespace,
    Punct,
}

fn classify_grapheme(g: &str) -> TokenKind {
    match g.chars().next() {
        None => TokenKind::Whitespace,
        Some(c) if c.is_whitespace() => TokenKind::Whitespace,
        Some(c) if c.is_alphanumeric() || c == '_' => TokenKind::Word,
        Some(_) => TokenKind::Punct,
    }
}

struct InlineToken {
    key: String,
    span: InlineSpan,
}

fn tokenize_line(line: &str, options: &DiffOptions) -> Vec<InlineToken> {
    let graphemes: Vec<&str> = line.graphemes(true).collect();
    if graphemes.is_empty() {
        return Vec::new();
    }

    let mut tokens = Vec::new();
    match options.intra_line {
        IntraLineMode::None => return tokens,
        IntraLineMode::Char => {
            for (idx, &g) in graphemes.iter().enumerate() {
                if options.ignore_whitespace && classify_grapheme(g) == TokenKind::Whitespace {
                    continue;
                }
                let mut key = if options.ignore_space_change
                    && classify_grapheme(g) == TokenKind::Whitespace
                {
                    " ".to_string()
                } else {
                    g.to_string()
                };
                if options.ignore_case {
                    key = key.to_lowercase();
                }
                tokens.push(InlineToken {
                    key,
                    span: InlineSpan::new(idx, idx + 1),
                });
            }
        }
        IntraLineMode::Word => {
            let mut idx = 0usize;
            while idx < graphemes.len() {
                let kind = classify_grapheme(graphemes[idx]);
                let start = idx;
                match kind {
                    TokenKind::Punct => {
                        idx += 1;
                    }
                    TokenKind::Word | TokenKind::Whitespace => {
                        idx += 1;
                        while idx < graphemes.len() && classify_grapheme(graphemes[idx]) == kind {
                            idx += 1;
                        }
                    }
                }

                if kind == TokenKind::Whitespace && options.ignore_whitespace {
                    continue;
                }

                let mut raw = if kind == TokenKind::Whitespace && options.ignore_space_change {
                    " ".to_string()
                } else {
                    graphemes[start..idx].concat()
                };
                if options.ignore_case {
                    raw = raw.to_lowercase();
                }

                tokens.push(InlineToken {
                    key: raw,
                    span: InlineSpan::new(start, idx),
                });
            }
        }
    }

    tokens
}

/// Computes sorted, merged intra-line grapheme highlight spans for a modified line pair.
/// Respects `options.max_intra_line_chars` so minified/huge lines never stall frame rendering.
pub fn compute_intra_line_diff(
    left_line: &str,
    right_line: &str,
    options: &DiffOptions,
) -> (Vec<InlineSpan>, Vec<InlineSpan>) {
    if options.intra_line == IntraLineMode::None {
        return (Vec::new(), Vec::new());
    }
    if left_line.is_empty() && right_line.is_empty() {
        return (Vec::new(), Vec::new());
    }
    // Fast byte-length check before counting chars (a line with <= cap bytes has <= cap chars).
    if (left_line.len() > options.max_intra_line_chars
        && left_line.chars().count() > options.max_intra_line_chars)
        || (right_line.len() > options.max_intra_line_chars
            && right_line.chars().count() > options.max_intra_line_chars)
    {
        return (Vec::new(), Vec::new());
    }

    let left_tokens = tokenize_line(left_line, options);
    let right_tokens = tokenize_line(right_line, options);

    if left_tokens.is_empty() && right_tokens.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut input: InternedInput<&str> = InternedInput::default();
    input.reserve(left_tokens.len() as u32, right_tokens.len() as u32);
    input.update_before(left_tokens.iter().map(|t| t.key.as_str()));
    input.update_after(right_tokens.iter().map(|t| t.key.as_str()));

    // Myers produces minimal, sharp edits for small word/character token streams.
    let mut diff = Diff::compute(Algorithm::Myers, &input);
    diff.postprocess_no_heuristic(&input);

    let mut left_spans = Vec::new();
    for (i, tok) in left_tokens.iter().enumerate() {
        if diff.is_removed(i as u32) {
            push_merged_span(&mut left_spans, tok.span);
        }
    }

    let mut right_spans = Vec::new();
    for (i, tok) in right_tokens.iter().enumerate() {
        if diff.is_added(i as u32) {
            push_merged_span(&mut right_spans, tok.span);
        }
    }

    (left_spans, right_spans)
}

fn push_merged_span(spans: &mut Vec<InlineSpan>, next: InlineSpan) {
    if next.start >= next.end {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.end >= next.start
    {
        last.end = last.end.max(next.end);
        return;
    }
    spans.push(next);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PaneId;
    use crate::diff::{DiffAlgorithm, GutterMarker, HunkKind, LineDiffKind};

    #[test]
    fn computes_git_histogram_and_myers_hunks_and_headers() {
        let left = "a\nb\nc\nd\ne";
        let right = "a\nB\nc\nd1\nd2\ne";

        for algo in [DiffAlgorithm::Histogram, DiffAlgorithm::Myers] {
            let opts = DiffOptions {
                algorithm: algo,
                ..DiffOptions::default()
            };
            let res = compute_diff_str(left, right, &opts);
            assert_eq!(res.hunks.len(), 2);
            assert_eq!(res.stats.hunks, 2);
            assert_eq!(res.stats.removed, 2);
            assert_eq!(res.stats.added, 3);

            assert_eq!(res.hunks[0].kind, HunkKind::Modified);
            assert_eq!(res.hunks[0].left_range, 1..2);
            assert_eq!(res.hunks[0].right_range, 1..2);
            assert_eq!(res.hunks[0].git_header(), "@@ -2,1 +2,1 @@");

            assert_eq!(res.hunks[1].kind, HunkKind::Modified);
            assert_eq!(res.hunks[1].left_range, 3..4);
            assert_eq!(res.hunks[1].right_range, 3..5);
            assert_eq!(res.hunks[1].git_header(), "@@ -4,1 +4,2 @@");
        }
    }

    #[test]
    fn pure_insertion_and_removal_git_headers_and_stats() {
        let left = "one\nthree";
        let right = "one\ntwo\nthree";
        let res = compute_diff_str(left, right, &DiffOptions::default());
        assert_eq!(res.hunks.len(), 1);
        assert_eq!(res.hunks[0].kind, HunkKind::Added);
        assert_eq!(res.hunks[0].git_header(), "@@ -1,0 +2,1 @@");
        assert_eq!(res.stats.added, 1);
        assert_eq!(res.stats.removed, 0);

        let rev = compute_diff_str(right, left, &DiffOptions::default());
        assert_eq!(rev.hunks.len(), 1);
        assert_eq!(rev.hunks[0].kind, HunkKind::Removed);
        assert_eq!(rev.hunks[0].git_header(), "@@ -2,1 +1,0 @@");
        assert_eq!(rev.stats.added, 0);
        assert_eq!(rev.stats.removed, 1);
    }

    #[test]
    fn empty_scratch_vs_pasted_text_produces_pure_additions() {
        let res = compute_diff_str("", "alpha\nbeta\ngamma", &DiffOptions::default());
        assert_eq!(res.hunks.len(), 1);
        assert_eq!(res.hunks[0].kind, HunkKind::Added);
        assert_eq!(res.stats.added, 3);
        assert_eq!(res.stats.removed, 0);
        assert_eq!(res.aligned_rows.len(), 3);
        assert_eq!(res.aligned_rows[0].gutter, GutterMarker::Added);
        assert_eq!(res.aligned_rows[0].left.doc_line, None);
        assert_eq!(res.aligned_rows[0].right.doc_line, Some(0));
        // Empty left buffer still maps logical cursor line 0 -> visual row 0.
        assert_eq!(res.doc_line_to_visual_row(PaneId::Left, 0), 0);
    }

    #[test]
    fn intra_line_word_and_char_diff_highlights_exact_tokens() {
        let left = r#"host = "127.0.0.1""#;
        let right = r#"host = "0.0.0.0""#;

        let (ls, rs) = compute_intra_line_diff(left, right, &DiffOptions::default());
        // "127" (8..11) and "1" (16..17) changed; dots and quotes stay unchanged!
        let left_g: Vec<&str> = left.graphemes(true).collect();
        let right_g: Vec<&str> = right.graphemes(true).collect();
        let left_changed: Vec<String> = ls.iter().map(|s| left_g[s.start..s.end].concat()).collect();
        let right_changed: Vec<String> =
            rs.iter().map(|s| right_g[s.start..s.end].concat()).collect();
        assert_eq!(left_changed, vec!["127", "1"]);
        assert_eq!(right_changed, vec!["0", "0"]);

        // Char mode handles multibyte Unicode graphemes accurately.
        let char_opts = DiffOptions {
            intra_line: IntraLineMode::Char,
            ..DiffOptions::default()
        };
        let (lc, rc) = compute_intra_line_diff("hello 日本語!", "hello 日中語!", &char_opts);
        assert_eq!(lc, vec![InlineSpan::new(7, 8)]);
        assert_eq!(rc, vec![InlineSpan::new(7, 8)]);
    }

    #[test]
    fn intra_line_respects_long_line_safety_cap() {
        let left = "a".repeat(2500);
        let right = format!("{}b", "a".repeat(2499));
        let opts = DiffOptions {
            max_intra_line_chars: 2000,
            ..DiffOptions::default()
        };
        let (ls, rs) = compute_intra_line_diff(&left, &right, &opts);
        assert!(ls.is_empty());
        assert!(rs.is_empty());
    }

    #[test]
    fn git_ignore_options_whitespace_case_and_blank_lines() {
        let left = "  hello   world\n\nFoo";
        let right = "hello world\nfoo";

        // Default: all differences reported.
        let default_res = compute_diff_str(left, right, &DiffOptions::default());
        assert!(default_res.stats.hunks >= 1);

        // Ignore whitespace + case + blank lines -> 0 diff hunks!
        let relaxed = DiffOptions {
            ignore_whitespace: true,
            ignore_case: true,
            ignore_blank_lines: true,
            ..DiffOptions::default()
        };
        let res = compute_diff_str(left, right, &relaxed);
        assert_eq!(res.stats.hunks, 0);
        assert_eq!(res.stats.added, 0);
        assert_eq!(res.stats.removed, 0);
        // Every document line is still mapped cleanly in aligned_rows!
        for l in 0..3 {
            let vrow = res.doc_line_to_visual_row(PaneId::Left, l);
            assert_eq!(res.visual_row_to_doc_line(PaneId::Left, vrow), Some(l));
        }
        for r in 0..2 {
            let vrow = res.doc_line_to_visual_row(PaneId::Right, r);
            assert_eq!(res.visual_row_to_doc_line(PaneId::Right, vrow), Some(r));
        }
        assert!(
            res.aligned_rows
                .iter()
                .all(|row| row.gutter == GutterMarker::None
                    && row.left.kind == LineDiffKind::Unchanged
                    && row.right.kind == LineDiffKind::Unchanged)
        );
    }

    #[test]
    fn literal_compare_mode_checks_strict_line_by_line_and_char_by_char_without_shifting() {
        // Exact scenario: extra blank line in File 1 shifts line 3 down, so Literal mode
        // compares Line 1==1 (match), Line 2 vs Line 2 (diff), Line 3 vs missing (diff)!
        let file1 = "hello abs\n\n\t hello abs";
        let file2 = "hello abs\n\t hello abs";

        // Confirm Git diff only sees 1 deleted blank line (re-aligning line 3 with line 2).
        let git_res = compute_diff_str(file1, file2, &DiffOptions::default());
        assert_eq!(git_res.stats.removed, 1);
        assert_eq!(git_res.stats.added, 0);

        // Literal mode compares strictly index-by-index even if ignore_whitespace/case are set!
        let lit_opts = DiffOptions {
            compare_mode: CompareMode::Literal,
            ignore_whitespace: true,
            ignore_case: true,
            ..DiffOptions::default()
        };
        let lit_res = compute_diff_str(file1, file2, &lit_opts);
        assert_eq!(lit_res.aligned_rows.len(), 3);
        // Line 1 (`hello abs` == `hello abs`): exact match
        assert_eq!(lit_res.aligned_rows[0].gutter, GutterMarker::None);
        assert_eq!(lit_res.aligned_rows[0].left.kind, LineDiffKind::Unchanged);
        assert_eq!(lit_res.aligned_rows[0].right.kind, LineDiffKind::Unchanged);
        // Line 2 (`""` != `"\t hello abs"`): Modified with full right inline highlight
        assert_eq!(lit_res.aligned_rows[1].gutter, GutterMarker::Modified);
        assert_eq!(lit_res.aligned_rows[1].left.doc_line, Some(1));
        assert_eq!(lit_res.aligned_rows[1].right.doc_line, Some(1));
        assert!(lit_res.aligned_rows[1].left.inline_spans.is_empty());
        assert_eq!(
            lit_res.aligned_rows[1].right.inline_spans,
            vec![InlineSpan::new(0, 11)]
        );
        // Line 3 (`"\t hello abs"` vs missing): Removed on Left, filler on Right
        assert_eq!(lit_res.aligned_rows[2].gutter, GutterMarker::Removed);
        assert_eq!(lit_res.aligned_rows[2].left.doc_line, Some(2));
        assert!(lit_res.aligned_rows[2].right.is_filler());
        assert_eq!(lit_res.stats.hunks, 1);
        assert_eq!(lit_res.stats.removed, 2);
        assert_eq!(lit_res.stats.added, 1);

        // Strict positional char-by-char check on single differing char & case sensitivity.
        let char_res = compute_diff_str("Hello world", "hello worlD", &lit_opts);
        assert_eq!(char_res.aligned_rows[0].gutter, GutterMarker::Modified);
        assert_eq!(
            char_res.aligned_rows[0].left.inline_spans,
            vec![InlineSpan::new(0, 1), InlineSpan::new(10, 11)]
        );
        assert_eq!(
            char_res.aligned_rows[0].right.inline_spans,
            vec![InlineSpan::new(0, 1), InlineSpan::new(10, 11)]
        );
    }
}
