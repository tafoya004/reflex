use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};

use crate::app::{AppState, LayoutKind};
use crate::diff::{DisplayRow, GutterMarker};
use crate::ui::unified_view::{UnifiedDisplayRow, build_unified_rows};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BucketKind {
    Empty,
    Added,
    Removed,
    Modified,
}

impl BucketKind {
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Modified, _) | (_, Self::Modified) => Self::Modified,
            (Self::Added, Self::Removed) | (Self::Removed, Self::Added) => Self::Modified,
            (Self::Added, _) | (_, Self::Added) => Self::Added,
            (Self::Removed, _) | (_, Self::Removed) => Self::Removed,
            (Self::Empty, Self::Empty) => Self::Empty,
        }
    }
}

/// Renders the right-edge `btop`-style Diff Minimap / Overview Rail showing every
/// addition, deletion, and modification across the entire document plus the live
/// viewport scrollbar thumb.
pub fn render(frame: &mut Frame, area: Rect, app: &AppState) {
    if area.width < 3 || area.height < 3 {
        return;
    }

    let theme = &app.theme;
    let bg = theme.surface.background.to_color();
    let (borders, border_type) = app.border_style.to_ratatui();
    let block = Block::default()
        .borders(borders)
        .border_type(border_type)
        .border_style(Style::default().fg(theme.borders.inactive.to_color()))
        .style(Style::default().bg(bg));

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rail_h = inner.height as usize;
    if rail_h == 0 || inner.width == 0 {
        return;
    }

    let (buckets, view_start, view_end, total_rows) = match app.layout_kind {
        LayoutKind::Unified => {
            let rows = build_unified_rows(app);
            let total = rows.len().max(1);
            let vp_h = app.layout_rects.left_text_area.height.max(1) as usize;
            let vs = app.unified_scroll_y.min(total.saturating_sub(1));
            let ve = (vs + vp_h).min(total);
            let mut b = vec![BucketKind::Empty; rail_h];
            for (y, slot) in b.iter_mut().enumerate() {
                let (r_start, r_end) = bucket_row_range(y, rail_h, total);
                let mut kind = BucketKind::Empty;
                for row in rows.iter().take(r_end).skip(r_start) {
                    let k = match row {
                        UnifiedDisplayRow::DiffLine { kind, .. } => match kind {
                            crate::diff::patch::UnifiedLineKind::Added => BucketKind::Added,
                            crate::diff::patch::UnifiedLineKind::Removed => BucketKind::Removed,
                            crate::diff::patch::UnifiedLineKind::Context => BucketKind::Empty,
                        },
                        _ => BucketKind::Empty,
                    };
                    kind = kind.merge(k);
                }
                *slot = kind;
            }
            (b, vs, ve, total)
        }
        LayoutKind::ThreeWay => {
            let total = app.base_pane.line_count().max(1);
            let vp_h = app
                .layout_rects
                .text_area_for(crate::app::PaneId::Base)
                .height
                .max(1) as usize;
            let vs = app.base_pane.editor.scroll_y().min(total.saturating_sub(1));
            let ve = (vs + vp_h).min(total);
            let mut b = vec![BucketKind::Empty; rail_h];
            for (y, slot) in b.iter_mut().enumerate() {
                let (r_start, r_end) = bucket_row_range(y, rail_h, total);
                let mut kind = BucketKind::Empty;
                for c in &app.merge_conflicts {
                    if c.start_line < r_end && c.end_line >= r_start {
                        kind = BucketKind::Removed;
                        break;
                    }
                }
                *slot = kind;
            }
            (b, vs, ve, total)
        }
        LayoutKind::SideBySide | LayoutKind::TopBottom => {
            let display = app.display_map();
            let total = display.len().max(1);
            let vp_h = app
                .layout_rects
                .text_area_for(app.active_pane)
                .height
                .max(1) as usize;
            let vs = if app.sync_scroll {
                app.shared_scroll_y.min(total.saturating_sub(1))
            } else {
                let doc_scroll = app.active_pane_buf().editor.scroll_y();
                let vrow = app
                    .diff_result
                    .doc_line_to_visual_row(app.active_pane, doc_scroll);
                display.vrow_to_display(vrow).min(total.saturating_sub(1))
            };
            let ve = (vs + vp_h).min(total);

            let mut b = vec![BucketKind::Empty; rail_h];
            for (y, slot) in b.iter_mut().enumerate() {
                let (r_start, r_end) = bucket_row_range(y, rail_h, total);
                let mut kind = BucketKind::Empty;
                for d_idx in r_start..r_end {
                    if let Some(DisplayRow::Aligned(vrow)) = display.get(d_idx)
                        && let Some(aligned) = app.diff_result.row(vrow)
                    {
                        let k = match aligned.gutter {
                            GutterMarker::None => BucketKind::Empty,
                            GutterMarker::Added => BucketKind::Added,
                            GutterMarker::Removed => BucketKind::Removed,
                            GutterMarker::Modified => BucketKind::Modified,
                        };
                        kind = kind.merge(k);
                    }
                }
                *slot = kind;
            }
            (b, vs, ve, total)
        }
    };

    let thumb_bg = theme.surface.cursor_line.to_color();
    let filler_fg = theme.surface.filler_fg.to_color();
    let active_fg = theme.borders.active.to_color();
    let added_fg = theme.diff.gutter_added.to_color();
    let removed_fg = theme.diff.gutter_removed.to_color();
    let changed_fg = theme.diff.gutter_changed.to_color();

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(rail_h);
    for (y, &bucket) in buckets.iter().enumerate() {
        let (r_start, r_end) = bucket_row_range(y, rail_h, total_rows);
        let in_viewport = r_start < view_end && r_end > view_start;

        let (sym, fg_color, cell_bg): (&str, Color, Color) = match (bucket, in_viewport) {
            (BucketKind::Added, true) => ("█", added_fg, thumb_bg),
            (BucketKind::Removed, true) => ("█", removed_fg, thumb_bg),
            (BucketKind::Modified, true) => ("█", changed_fg, thumb_bg),
            (BucketKind::Empty, true) => ("▓", active_fg, thumb_bg),
            (BucketKind::Added, false) => ("▓", added_fg, bg),
            (BucketKind::Removed, false) => ("▓", removed_fg, bg),
            (BucketKind::Modified, false) => ("▓", changed_fg, bg),
            (BucketKind::Empty, false) => ("░", filler_fg, bg),
        };

        lines.push(Line::from(Span::styled(
            sym,
            Style::default().fg(fg_color).bg(cell_bg),
        )));
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), inner);
}

fn bucket_row_range(y: usize, rail_h: usize, total_rows: usize) -> (usize, usize) {
    let start = (y * total_rows) / rail_h;
    let end = (((y + 1) * total_rows) / rail_h).max(start + 1).min(total_rows);
    (start, end)
}

/// Converts a mouse click/drag Y coordinate on the minimap into a proportional top scroll row.
pub fn minimap_row_to_scroll(
    minimap_rect: Rect,
    mouse_row: u16,
    total_rows: usize,
    viewport_height: usize,
) -> usize {
    let inner_y = minimap_rect.y.saturating_add(1);
    let inner_h = minimap_rect.height.saturating_sub(2) as usize;
    if inner_h == 0 || total_rows <= viewport_height {
        return 0;
    }
    let rel = mouse_row
        .saturating_sub(inner_y)
        .min(inner_h.saturating_sub(1) as u16) as usize;
    let target_center = (rel * total_rows) / inner_h;
    let max_scroll = total_rows.saturating_sub(viewport_height);
    target_center
        .saturating_sub(viewport_height / 2)
        .min(max_scroll)
}
