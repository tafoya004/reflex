use std::ops::Range;

use imara_diff::{Diff, InternedInput};
use ropey::Rope;

use crate::buffer::rope_editor::RopeEditor;
use crate::diff::{DiffOptions, LineDiffKind};

/// Resolution strategy for a single 3-way merge conflict block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeChoice {
    Local,
    Base,
    Remote,
    Both,
}

impl MergeChoice {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Base => "BASE",
            Self::Remote => "REMOTE",
            Self::Both => "LOCAL + REMOTE",
        }
    }
}

/// Classification of a synchronized region produced by the diff3 3-way merge engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merge3Region {
    Unchanged {
        base: Range<usize>,
        local: Range<usize>,
        remote: Range<usize>,
    },
    LocalOnly {
        base: Range<usize>,
        local: Range<usize>,
        remote: Range<usize>,
    },
    RemoteOnly {
        base: Range<usize>,
        local: Range<usize>,
        remote: Range<usize>,
    },
    BothSame {
        base: Range<usize>,
        local: Range<usize>,
        remote: Range<usize>,
    },
    Conflict {
        base: Range<usize>,
        local: Range<usize>,
        remote: Range<usize>,
    },
}

/// Summary of an initial 3-way auto-merge pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Merge3Summary {
    pub total_conflicts: usize,
    pub auto_merged_local: usize,
    pub auto_merged_remote: usize,
    pub both_same: usize,
}

/// A live conflict marker block parsed directly from the editable `[MERGED]` buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictBlock {
    pub index: usize,
    /// Line index of `<<<<<<< ...`
    pub start_line: usize,
    /// Optional line index of `||||||| ...` (diff3 BASE section)
    pub base_sep_line: Option<usize>,
    /// Line index of `=======`
    pub mid_sep_line: usize,
    /// Line index of `>>>>>>> ...` (inclusive)
    pub end_line: usize,
}

impl ConflictBlock {
    pub fn local_range(&self) -> Range<usize> {
        let start = self.start_line + 1;
        let end = self.base_sep_line.unwrap_or(self.mid_sep_line);
        start..end
    }

    pub fn base_range(&self) -> Option<Range<usize>> {
        self.base_sep_line
            .map(|sep| (sep + 1)..self.mid_sep_line)
    }

    pub fn remote_range(&self) -> Range<usize> {
        (self.mid_sep_line + 1)..self.end_line
    }

    pub fn contains_line(&self, line: usize) -> bool {
        line >= self.start_line && line <= self.end_line
    }
}

/// Visual role of a single line inside the `[MERGED]` buffer when rendering 3-way merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictLineRole {
    None,
    MarkerHeader,
    LocalSection,
    BaseSection,
    RemoteSection,
}

/// Computes diff3 regions for `(local, base, remote)` using Git Histogram/Myers via `imara-diff`.
pub fn compute_merge3_regions(
    local_lines: &[String],
    base_lines: &[String],
    remote_lines: &[String],
    options: &DiffOptions,
) -> Vec<Merge3Region> {
    let local_hunks = compute_side_hunks(base_lines, local_lines, options);
    let remote_hunks = compute_side_hunks(base_lines, remote_lines, options);

    let mut regions = Vec::new();
    let mut base_pos = 0usize;
    let mut local_pos = 0usize;
    let mut remote_pos = 0usize;
    let mut li = 0usize;
    let mut ri = 0usize;

    while li < local_hunks.len() || ri < remote_hunks.len() {
        let next_l = local_hunks.get(li).map(|(b, _)| b.start).unwrap_or(usize::MAX);
        let next_r = remote_hunks.get(ri).map(|(b, _)| b.start).unwrap_or(usize::MAX);
        let next_start = next_l.min(next_r);

        // Emit unchanged region before next change
        if next_start > base_pos {
            let delta = next_start - base_pos;
            regions.push(Merge3Region::Unchanged {
                base: base_pos..next_start,
                local: local_pos..(local_pos + delta),
                remote: remote_pos..(remote_pos + delta),
            });
            base_pos = next_start;
            local_pos += delta;
            remote_pos += delta;
        }

        // Gather all overlapping/touching hunks from both sides starting at `base_pos`.
        let mut group_base_end = base_pos;
        let l_group_start = li;
        let r_group_start = ri;

        // Seed with whichever side(s) start at `base_pos`.
        if li < local_hunks.len() && local_hunks[li].0.start == base_pos {
            group_base_end = group_base_end.max(local_hunks[li].0.end);
            li += 1;
        }
        if ri < remote_hunks.len() && remote_hunks[ri].0.start == base_pos {
            group_base_end = group_base_end.max(remote_hunks[ri].0.end);
            ri += 1;
        }

        // Expand transitively for any overlapping hunks across the two sides.
        loop {
            let mut grew = false;
            while li < local_hunks.len()
                && (local_hunks[li].0.start < group_base_end
                    || (local_hunks[li].0.start == group_base_end && local_hunks[li].0.is_empty()))
            {
                group_base_end = group_base_end.max(local_hunks[li].0.end);
                li += 1;
                grew = true;
            }
            while ri < remote_hunks.len()
                && (remote_hunks[ri].0.start < group_base_end
                    || (remote_hunks[ri].0.start == group_base_end && remote_hunks[ri].0.is_empty()))
            {
                group_base_end = group_base_end.max(remote_hunks[ri].0.end);
                ri += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }

        let has_local = li > l_group_start;
        let has_remote = ri > r_group_start;

        let local_end = if has_local {
            let last_l = &local_hunks[li - 1];
            last_l.1.end + group_base_end.saturating_sub(last_l.0.end)
        } else {
            local_pos + (group_base_end - base_pos)
        };
        let remote_end = if has_remote {
            let last_r = &remote_hunks[ri - 1];
            last_r.1.end + group_base_end.saturating_sub(last_r.0.end)
        } else {
            remote_pos + (group_base_end - base_pos)
        };

        let base_rng = base_pos..group_base_end;
        let local_rng = local_pos..local_end;
        let remote_rng = remote_pos..remote_end;

        let region = match (has_local, has_remote) {
            (true, false) => Merge3Region::LocalOnly {
                base: base_rng,
                local: local_rng,
                remote: remote_rng,
            },
            (false, true) => Merge3Region::RemoteOnly {
                base: base_rng,
                local: local_rng,
                remote: remote_rng,
            },
            (true, true) => {
                let l_slice = &local_lines[local_rng.start.min(local_lines.len())
                    ..local_rng.end.min(local_lines.len())];
                let r_slice = &remote_lines[remote_rng.start.min(remote_lines.len())
                    ..remote_rng.end.min(remote_lines.len())];
                if l_slice == r_slice {
                    Merge3Region::BothSame {
                        base: base_rng,
                        local: local_rng,
                        remote: remote_rng,
                    }
                } else {
                    Merge3Region::Conflict {
                        base: base_rng,
                        local: local_rng,
                        remote: remote_rng,
                    }
                }
            }
            (false, false) => unreachable!(),
        };

        regions.push(region);
        base_pos = group_base_end;
        local_pos = local_end;
        remote_pos = remote_end;
    }

    if base_pos < base_lines.len() {
        let delta = base_lines.len() - base_pos;
        regions.push(Merge3Region::Unchanged {
            base: base_pos..base_lines.len(),
            local: local_pos..(local_pos + delta).min(local_lines.len()),
            remote: remote_pos..(remote_pos + delta).min(remote_lines.len()),
        });
    }

    regions
}

/// Builds the auto-merged initial text (with diff3 conflict markers where LOCAL and REMOTE
/// diverge) along with a `Merge3Summary`.
pub fn auto_merge_text(
    local_text: &str,
    base_text: &str,
    remote_text: &str,
    options: &DiffOptions,
) -> (String, Merge3Summary) {
    let local_lines = split_lines_nonempty(local_text);
    let base_lines = split_lines_nonempty(base_text);
    let remote_lines = split_lines_nonempty(remote_text);

    let regions = compute_merge3_regions(&local_lines, &base_lines, &remote_lines, options);
    let mut out_lines: Vec<String> = Vec::new();
    let mut summary = Merge3Summary::default();

    for region in regions {
        match region {
            Merge3Region::Unchanged { base, .. } => {
                out_lines.extend(slice_lines(&base_lines, base));
            }
            Merge3Region::LocalOnly { local, .. } => {
                summary.auto_merged_local += 1;
                out_lines.extend(slice_lines(&local_lines, local));
            }
            Merge3Region::RemoteOnly { remote, .. } => {
                summary.auto_merged_remote += 1;
                out_lines.extend(slice_lines(&remote_lines, remote));
            }
            Merge3Region::BothSame { local, .. } => {
                summary.both_same += 1;
                out_lines.extend(slice_lines(&local_lines, local));
            }
            Merge3Region::Conflict {
                base,
                local,
                remote,
            } => {
                summary.total_conflicts += 1;
                out_lines.push("<<<<<<< LOCAL".to_string());
                out_lines.extend(slice_lines(&local_lines, local));
                out_lines.push("||||||| BASE".to_string());
                out_lines.extend(slice_lines(&base_lines, base));
                out_lines.push("=======".to_string());
                out_lines.extend(slice_lines(&remote_lines, remote));
                out_lines.push(">>>>>>> REMOTE".to_string());
            }
        }
    }

    (out_lines.join("\n"), summary)
}

/// Scans an editable buffer `Rope` for live Git/diff3 conflict marker blocks.
pub fn scan_conflicts(rope: &Rope) -> Vec<ConflictBlock> {
    let total = rope.len_lines();
    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < total {
        let line = rope.line(i).to_string();
        let trimmed = line.trim_end_matches(&['\n', '\r'][..]);
        if trimmed.starts_with("<<<<<<<") {
            let start = i;
            let mut base_sep = None;
            let mut mid_sep = None;
            let mut end = None;
            let mut j = i + 1;
            while j < total {
                let l = rope.line(j).to_string();
                let t = l.trim_end_matches(&['\n', '\r'][..]);
                if t.starts_with("|||||||") && mid_sep.is_none() {
                    base_sep = Some(j);
                } else if t.starts_with("=======") && mid_sep.is_none() {
                    mid_sep = Some(j);
                } else if t.starts_with(">>>>>>>") && mid_sep.is_some() {
                    end = Some(j);
                    break;
                } else if t.starts_with("<<<<<<<") {
                    break;
                }
                j += 1;
            }
            if let (Some(mid), Some(end_line)) = (mid_sep, end) {
                let index = blocks.len();
                blocks.push(ConflictBlock {
                    index,
                    start_line: start,
                    base_sep_line: base_sep,
                    mid_sep_line: mid,
                    end_line,
                });
                i = end_line + 1;
                continue;
            }
        }
        i += 1;
    }

    blocks
}

/// Classifies a single line inside `[MERGED]` relative to the active `ConflictBlock` list.
pub fn classify_merged_line(conflicts: &[ConflictBlock], line: usize) -> ConflictLineRole {
    for c in conflicts {
        if line < c.start_line {
            break;
        }
        if line <= c.end_line {
            if line == c.start_line
                || line == c.mid_sep_line
                || line == c.end_line
                || c.base_sep_line == Some(line)
            {
                return ConflictLineRole::MarkerHeader;
            }
            if let Some(base_sep) = c.base_sep_line {
                if line < base_sep {
                    return ConflictLineRole::LocalSection;
                } else if line < c.mid_sep_line {
                    return ConflictLineRole::BaseSection;
                } else {
                    return ConflictLineRole::RemoteSection;
                }
            } else if line < c.mid_sep_line {
                return ConflictLineRole::LocalSection;
            } else {
                return ConflictLineRole::RemoteSection;
            }
        }
    }
    ConflictLineRole::None
}

/// Finds the conflict block containing `line` (if any).
pub fn find_conflict_at_line(conflicts: &[ConflictBlock], line: usize) -> Option<&ConflictBlock> {
    conflicts.iter().find(|c| c.contains_line(line))
}

/// Finds the next/previous conflict block relative to `line` (wrapping around cleanly).
pub fn step_conflict(
    conflicts: &[ConflictBlock],
    line: usize,
    forward: bool,
) -> Option<&ConflictBlock> {
    if conflicts.is_empty() {
        return None;
    }
    if forward {
        conflicts
            .iter()
            .find(|c| c.start_line > line)
            .or_else(|| conflicts.first())
    } else {
        conflicts
            .iter()
            .rev()
            .find(|c| c.end_line < line)
            .or_else(|| conflicts.last())
    }
}

/// Resolves `block` inside `editor` using `choice` in a single atomic undoable edit.
pub fn resolve_conflict_in_editor(
    editor: &mut RopeEditor,
    block: &ConflictBlock,
    choice: MergeChoice,
) -> bool {
    let replacement: Vec<String> = match choice {
        MergeChoice::Local => editor.extract_line_range(block.local_range()),
        MergeChoice::Base => block
            .base_range()
            .map(|r| editor.extract_line_range(r))
            .unwrap_or_default(),
        MergeChoice::Remote => editor.extract_line_range(block.remote_range()),
        MergeChoice::Both => {
            let mut both = editor.extract_line_range(block.local_range());
            both.extend(editor.extract_line_range(block.remote_range()));
            both
        }
    };
    editor.replace_line_range(block.start_line..(block.end_line + 1), &replacement)
}

/// Computes per-line diff classification of a side pane (`LOCAL` or `REMOTE`) against `BASE`
/// so both side panes show clear added/modified indicators in 3-way merge layout.
pub fn compute_side_vs_base_kinds(
    base_lines: &[String],
    side_lines: &[String],
    options: &DiffOptions,
) -> Vec<LineDiffKind> {
    let mut kinds = vec![LineDiffKind::Unchanged; side_lines.len().max(1)];
    if side_lines.is_empty() {
        return kinds;
    }
    let hunks = compute_side_hunks(base_lines, side_lines, options);
    for (b_rng, s_rng) in hunks {
        let kind = if b_rng.is_empty() {
            LineDiffKind::Added
        } else {
            LineDiffKind::Modified
        };
        for idx in s_rng {
            if let Some(slot) = kinds.get_mut(idx) {
                *slot = kind;
            }
        }
    }
    kinds
}

fn compute_side_hunks(
    base_lines: &[String],
    side_lines: &[String],
    options: &DiffOptions,
) -> Vec<(Range<usize>, Range<usize>)> {
    let before = base_lines.join("\n");
    let after = side_lines.join("\n");
    let before_text = if base_lines.is_empty() {
        String::new()
    } else {
        format!("{before}\n")
    };
    let after_text = if side_lines.is_empty() {
        String::new()
    } else {
        format!("{after}\n")
    };

    let input = InternedInput::new(before_text.as_str(), after_text.as_str());
    let mut diff = Diff::compute(options.algorithm.to_imara(), &input);
    diff.postprocess_lines(&input);

    diff.hunks()
        .map(|h| {
            (
                (h.before.start as usize)..(h.before.end as usize),
                (h.after.start as usize)..(h.after.end as usize),
            )
        })
        .collect()
}

pub fn split_lines_nonempty(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').map(str::to_string).collect()
}

fn slice_lines(lines: &[String], range: Range<usize>) -> Vec<String> {
    let start = range.start.min(lines.len());
    let end = range.end.min(lines.len());
    if start >= end {
        Vec::new()
    } else {
        lines[start..end].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_merges_non_overlapping_changes_and_marks_real_conflicts() {
        let base = "line1\nline2\nline3\nline4\nline5";
        let local = "line1_local\nline2\nline3_local\nline4\nline5";
        let remote = "line1\nline2\nline3_remote\nline4\nline5_remote";

        let (merged, summary) = auto_merge_text(local, base, remote, &DiffOptions::default());
        assert_eq!(summary.auto_merged_local, 1);
        assert_eq!(summary.auto_merged_remote, 1);
        assert_eq!(summary.total_conflicts, 1);
        assert!(merged.starts_with("line1_local\nline2\n<<<<<<< LOCAL\nline3_local\n||||||| BASE\nline3\n=======\nline3_remote\n>>>>>>> REMOTE\nline4\nline5_remote"));

        let mut editor = RopeEditor::from_str(&merged);
        let conflicts = scan_conflicts(editor.rope());
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].start_line, 2);
        assert_eq!(conflicts[0].end_line, 8);

        // Take Remote resolves cleanly in 1 atomic undo step.
        assert!(resolve_conflict_in_editor(
            &mut editor,
            &conflicts[0],
            MergeChoice::Remote
        ));
        assert_eq!(scan_conflicts(editor.rope()).len(), 0);
        assert_eq!(
            editor.text(),
            "line1_local\nline2\nline3_remote\nline4\nline5_remote"
        );

        // Single undo restores conflict markers completely!
        assert!(editor.undo());
        assert_eq!(scan_conflicts(editor.rope()).len(), 1);

        // Take Both combines local + remote.
        let conflicts2 = scan_conflicts(editor.rope());
        assert!(resolve_conflict_in_editor(
            &mut editor,
            &conflicts2[0],
            MergeChoice::Both
        ));
        assert_eq!(
            editor.text(),
            "line1_local\nline2\nline3_local\nline3_remote\nline4\nline5_remote"
        );
    }

    #[test]
    fn identical_edits_on_both_sides_auto_resolve_without_conflict() {
        let base = "a\nb\nc";
        let local = "a\nB\nc";
        let remote = "a\nB\nc";
        let (merged, summary) = auto_merge_text(local, base, remote, &DiffOptions::default());
        assert_eq!(summary.total_conflicts, 0);
        assert_eq!(summary.both_same, 1);
        assert_eq!(merged, "a\nB\nc");
    }
}
