use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::app::AppState;
use crate::diff::{DisplayRow, GutterMarker};
use crate::ui::editor_pane::{aligned_row_visual_height, estimate_text_width};

/// Renders the 3-column center diff gutter rail (`+` / `-` / `~` / `⋯`) aligned row-for-row
/// with the interior rows of Pane `[A]` and Pane `[B]` (including folded and soft-wrapped rows).
pub fn render(frame: &mut Frame, area: Rect, app: &AppState) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = &app.theme;
    let bg = if app.dragging_divider {
        theme.surface.cursor_line.to_color()
    } else {
        theme.surface.background.to_color()
    };
    let bg_style = Style::default().bg(bg);

    if area.height <= 2 {
        frame.render_widget(Paragraph::new("").style(bg_style), area);
        return;
    }

    let inner_height = (area.height - 2) as usize;
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);

    // Row 0 aligns with the panes' top rounded border.
    let top_sym = if app.dragging_divider { " ┃ " } else { "   " };
    let drag_style = Style::default()
        .fg(theme.borders.active.to_color())
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    lines.push(Line::from(Span::styled(
        top_sym,
        if app.dragging_divider { drag_style } else { bg_style },
    )));

    if !app.sync_scroll {
        let unlinked_style = Style::default()
            .fg(theme.surface.filler_fg.to_color())
            .bg(bg);
        for _ in 0..inner_height {
            lines.push(Line::from(Span::styled(" ┆ ", unlinked_style)));
        }
    } else {
        let added_style = Style::default()
            .fg(theme.diff.gutter_added.to_color())
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let removed_style = Style::default()
            .fg(theme.diff.gutter_removed.to_color())
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let changed_style = Style::default()
            .fg(theme.diff.gutter_changed.to_color())
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let fold_style = Style::default()
            .fg(theme.borders.modal.to_color())
            .bg(theme.surface.cursor_line.to_color());

        let display_map = app.display_map();
        let left_text_w = estimate_text_width(app.layout_rects.left_pane, app.left_pane.line_count());
        let right_text_w =
            estimate_text_width(app.layout_rects.right_pane, app.right_pane.line_count());

        let mut step = 0usize;
        let mut emitted = 0usize;
        while emitted < inner_height {
            let d_idx = app.shared_scroll_y + step;
            step += 1;

            let Some(drow) = display_map.get(d_idx) else {
                lines.push(Line::from(Span::styled("   ", bg_style)));
                emitted += 1;
                continue;
            };

            match drow {
                DisplayRow::Folded { .. } => {
                    lines.push(Line::from(Span::styled(" ⋯ ", fold_style)));
                    emitted += 1;
                }
                DisplayRow::Aligned(vrow) => {
                    let row_h = aligned_row_visual_height(app, drow, left_text_w, right_text_w);
                    let marker = app
                        .diff_result
                        .row(vrow)
                        .map(|r| r.gutter)
                        .unwrap_or(GutterMarker::None);
                    let style = match marker {
                        GutterMarker::None => bg_style,
                        GutterMarker::Added => added_style,
                        GutterMarker::Removed => removed_style,
                        GutterMarker::Modified => changed_style,
                    };
                    lines.push(Line::from(Span::styled(marker.symbol(), style)));
                    emitted += 1;

                    for _ in 1..row_h {
                        if emitted >= inner_height {
                            break;
                        }
                        lines.push(Line::from(Span::styled("   ", bg_style)));
                        emitted += 1;
                    }
                }
            }
        }
    }

    // Bottom row aligns with the panes' bottom rounded border.
    lines.push(Line::from(Span::styled(
        top_sym,
        if app.dragging_divider { drag_style } else { bg_style },
    )));

    frame.render_widget(Paragraph::new(lines).style(bg_style), area);
}
