use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{AppState, PaneId, ScreenRowTarget};
use crate::buffer::rope_editor::grapheme_display_width;
use crate::config::settings::LineNumberStyle;
use crate::diff::{
    LineDiffKind,
    merge3::{ConflictLineRole, classify_merged_line, compute_side_vs_base_kinds, split_lines_nonempty},
};
use crate::input::modes::{EditorMode, VimSubMode};
use crate::syntax::SyntaxSpan;
use crate::ui::editor_pane::gutter_width_for;

/// Renders the 3-way merge workspace (`[LOCAL] | [MERGED] | [REMOTE]`) with live
/// conflict marker highlighting, side-vs-base diff washes, syntax highlighting, and
/// full editing & cursor support across all three panes.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState) {
    if area.width < 18 || area.height < 4 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Ratio(31, 100),
            Constraint::Length(1),
            Constraint::Ratio(38, 100),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(area);

    app.layout_rects.left_pane = chunks[0];
    app.layout_rects.diff_gutter = chunks[1];
    app.layout_rects.base_pane = chunks[2];
    app.layout_rects.right_pane = chunks[4];

    // Ensure syntax caches are fresh before rendering.
    app.refresh_syntax_caches();

    // Compute per-line side diff highlights against original BASE lines.
    let local_lines = split_lines_nonempty(&app.left_pane.editor.text());
    let remote_lines = split_lines_nonempty(&app.right_pane.editor.text());
    let local_kinds =
        compute_side_vs_base_kinds(&app.merge_base_lines, &local_lines, &app.diff_options);
    let remote_kinds =
        compute_side_vs_base_kinds(&app.merge_base_lines, &remote_lines, &app.diff_options);

    // Sync active pane scroll before drawing.
    let active_rect = match app.active_pane {
        PaneId::Left => chunks[0],
        PaneId::Base => chunks[2],
        PaneId::Right => chunks[4],
    };
    let inset = if app.border_style == crate::config::settings::BorderStyle::None {
        0
    } else {
        2
    };
    let inner_h = active_rect.height.saturating_sub(inset) as usize;
    let inner_w = active_rect.width.saturating_sub(inset) as usize;
    let gw = gutter_width_for(
        app.active_pane_buf().line_count(),
        app.line_numbers,
        inner_w,
    );
    let tw = inner_w.saturating_sub(gw);
    if inner_h > 0 && tw > 0 {
        app.active_pane_mut()
            .editor
            .ensure_cursor_visible(inner_h, tw);
    }

    render_merge_pane(frame, chunks[0], app, PaneId::Left, Some(&local_kinds));
    render_divider_rail(frame, chunks[1], app, "┃");
    render_merge_pane(frame, chunks[2], app, PaneId::Base, None);
    render_divider_rail(frame, chunks[3], app, "┃");
    render_merge_pane(frame, chunks[4], app, PaneId::Right, Some(&remote_kinds));
}

fn render_divider_rail(frame: &mut Frame, area: Rect, app: &AppState, glyph: &'static str) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let bg = app.theme.surface.background.to_color();
    let fg = app.theme.borders.chrome.to_color();
    let lines: Vec<Line<'static>> = (0..area.height)
        .map(|y| {
            let sym = if y == 0 || y + 1 == area.height { " " } else { glyph };
            Line::from(Span::styled(sym, Style::default().fg(fg).bg(bg)))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), area);
}

fn render_merge_pane(
    frame: &mut Frame,
    area: Rect,
    app: &mut AppState,
    pane_id: PaneId,
    side_kinds: Option<&[LineDiffKind]>,
) {
    let is_active = app.active_pane == pane_id;
    let is_command_mode = app.editor_mode.is_command_mode();
    let is_search_input = app.search.input_active;
    let is_block_cursor = matches!(
        &app.editor_mode,
        EditorMode::Vim(v) if matches!(v.sub_mode, VimSubMode::Normal | VimSubMode::Visual { .. })
    );

    let theme = app.theme.clone();
    let border_color = if is_active {
        theme.borders.active.to_color()
    } else if pane_id == PaneId::Base && !app.merge_conflicts.is_empty() {
        theme.borders.modal.to_color()
    } else {
        theme.borders.inactive.to_color()
    };

    let pane = app.pane(pane_id);
    let line_count = pane.line_count();
    let cursor = pane.editor.cursor();
    let cursor_vcol = pane.editor.cursor_visual_col();

    let tag = match pane_id {
        PaneId::Left => "[LOCAL]",
        PaneId::Base => "[MERGED]",
        PaneId::Right => "[REMOTE]",
    };
    let tag_color = match pane_id {
        PaneId::Left => theme.accents.brand.to_color(),
        PaneId::Base => theme.borders.modal.to_color(),
        PaneId::Right => theme.diff.gutter_added.to_color(),
    };

    let mut top_left_spans = vec![
        Span::raw(" "),
        Span::styled(
            tag,
            Style::default()
                .fg(if is_active { tag_color } else { theme.surface.muted.to_color() })
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            pane.title(),
            if is_active {
                Style::default()
                    .fg(theme.surface.foreground.to_color())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.surface.muted.to_color())
            },
        ),
    ];
    if pane.is_dirty() {
        top_left_spans.push(Span::styled(
            " ●",
            Style::default()
                .fg(theme.accents.dirty.to_color())
                .add_modifier(Modifier::BOLD),
        ));
    }
    top_left_spans.push(Span::raw(" "));

    let right_badge = if pane_id == PaneId::Base {
        if app.merge_conflicts.is_empty() {
            " ✓ 0 conflicts ".to_string()
        } else {
            format!(" ! {} conflict(s) ", app.merge_conflicts.len())
        }
    } else {
        format!(" {line_count}L ")
    };
    let right_color = if pane_id == PaneId::Base {
        if app.merge_conflicts.is_empty() {
            theme.diff.gutter_added.to_color()
        } else {
            theme.diff.gutter_removed.to_color()
        }
    } else {
        theme.surface.muted.to_color()
    };

    let bottom_left = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            if pane_id == PaneId::Base {
                format!(
                    "Ln {}, Col {} │ Alt+1/2/3/4 Take",
                    cursor.line + 1,
                    cursor_vcol + 1
                )
            } else {
                format!("Ln {}, Col {}", cursor.line + 1, cursor_vcol + 1)
            },
            Style::default().fg(theme.surface.muted.to_color()),
        ),
        Span::raw(" "),
    ]);

    let (borders, border_type) = app.border_style.to_ratatui();
    let block = Block::default()
        .borders(borders)
        .border_type(border_type)
        .border_style(Style::default().fg(border_color))
        .style(
            Style::default()
                .bg(theme.surface.background.to_color())
                .fg(theme.surface.foreground.to_color()),
        )
        .title_top(Line::from(top_left_spans))
        .title_top(
            Line::from(Span::styled(
                right_badge,
                Style::default().fg(right_color).add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
        )
        .title_bottom(bottom_left);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        app.layout_rects.set_text_area(pane_id, Rect::default());
        app.layout_rects.set_row_map(pane_id, Vec::new());
        return;
    }

    let num_digits = line_count.to_string().len().max(3);
    let gutter_width = gutter_width_for(line_count, app.line_numbers, inner.width as usize) as u16;
    let text_width = inner.width.saturating_sub(gutter_width);
    let text_area = Rect::new(
        inner.x.saturating_add(gutter_width),
        inner.y,
        text_width,
        inner.height,
    );
    app.layout_rects.set_text_area(pane_id, text_area);

    let bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let gutter_fg = theme.surface.gutter_fg.to_color();
    let cursor_line_bg = theme.surface.cursor_line.to_color();
    let selection_bg = theme.surface.selection_bg.to_color();
    let mode_fg = theme.accents.mode_fg.to_color();
    let cursor_bg = match &app.editor_mode {
        EditorMode::Standard => theme.accents.mode_standard_bg.to_color(),
        EditorMode::Vim(v) => match v.sub_mode {
            VimSubMode::Normal => theme.accents.mode_normal_bg.to_color(),
            VimSubMode::Insert => theme.accents.mode_insert_bg.to_color(),
            VimSubMode::Visual { .. } => theme.accents.mode_visual_bg.to_color(),
            VimSubMode::Command => theme.accents.mode_command_bg.to_color(),
        },
    };

    let syntax_enabled = app.syntax_highlight;
    let line_numbers = app.line_numbers;
    let show_ws = app.show_whitespace;
    let filler_fg = theme.surface.filler_fg.to_color();

    let pane = app.pane(pane_id);
    let editor = &pane.editor;
    let scroll_y = if app.sync_scroll {
        app.active_pane_buf()
            .editor
            .scroll_y()
            .min(line_count.saturating_sub(1))
    } else {
        editor.scroll_y()
    };
    let scroll_x = editor.scroll_x();
    let tab_width = editor.tab_width();
    let cursor = editor.cursor();

    let inner_h = inner.height as usize;
    let mut rendered = Vec::with_capacity(inner_h);
    let mut row_map = Vec::with_capacity(inner_h);
    let mut cursor_screen_pos: Option<(usize, usize)> = None;

    for screen_row in 0..inner_h {
        let doc_line = scroll_y + screen_row;
        if doc_line >= line_count {
            let mut spans = Vec::new();
            if gutter_width > 0 {
                spans.push(Span::styled(
                    format!(" {:>width$} │", "~", width = num_digits),
                    Style::default().fg(filler_fg).bg(bg),
                ));
            }
            rendered.push(Line::from(spans));
            row_map.push(ScreenRowTarget::PastEof);
            continue;
        }

        let is_cursor_line = is_active && doc_line == cursor.line;
        let line_bg = if pane_id == PaneId::Base {
            match classify_merged_line(&app.merge_conflicts, doc_line) {
                ConflictLineRole::MarkerHeader => theme.diff.changed_inline_bg.to_color(),
                ConflictLineRole::LocalSection => theme.diff.removed_line_bg.to_color(),
                ConflictLineRole::BaseSection => theme.diff.changed_line_bg.to_color(),
                ConflictLineRole::RemoteSection => theme.diff.added_line_bg.to_color(),
                ConflictLineRole::None => {
                    if is_cursor_line {
                        cursor_line_bg
                    } else {
                        bg
                    }
                }
            }
        } else {
            let dk = side_kinds
                .and_then(|ks| ks.get(doc_line).copied())
                .unwrap_or(LineDiffKind::Unchanged);
            match dk {
                LineDiffKind::Unchanged => {
                    if is_cursor_line {
                        cursor_line_bg
                    } else {
                        bg
                    }
                }
                LineDiffKind::Added => theme.diff.added_line_bg.to_color(),
                LineDiffKind::Modified => theme.diff.changed_line_bg.to_color(),
                LineDiffKind::Removed => theme.diff.removed_line_bg.to_color(),
            }
        };

        let displayed_num = match line_numbers {
            LineNumberStyle::Relative if !is_cursor_line => doc_line.abs_diff(cursor.line),
            _ => doc_line + 1,
        };

        let mut spans = Vec::new();
        if gutter_width > 0 {
            let num_style = if is_cursor_line {
                Style::default()
                    .fg(fg)
                    .bg(line_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(gutter_fg).bg(line_bg)
            };
            spans.push(Span::styled(
                format!(" {:>width$} ", displayed_num, width = num_digits),
                num_style,
            ));
            spans.push(Span::styled(
                "│ ",
                Style::default().fg(gutter_fg).bg(line_bg),
            ));
        }

        if is_cursor_line {
            let vcol = editor.cursor_visual_col();
            if vcol >= scroll_x && vcol < scroll_x + text_width as usize {
                cursor_screen_pos = Some((screen_row, vcol - scroll_x));
            }
        }

        let line_text = editor.line_text(doc_line);
        let sel_cols = if is_active {
            editor.line_selection_cols(doc_line)
        } else {
            None
        };
        let syn_spans: &[SyntaxSpan] = if syntax_enabled {
            app.syntax_spans_for(pane_id, doc_line)
        } else {
            &[]
        };
        let draw_cursor = is_cursor_line && !is_command_mode && !is_search_input;

        if text_width > 0 {
            let mut vcol = 0usize;
            let mut rendered_cols = 0usize;
            let view_end = scroll_x + text_width as usize;
            let mut g_idx = 0usize;
            let mut syn_idx = 0usize;

            for g in line_text.graphemes(true) {
                let gw = grapheme_display_width(g, vcol, tab_width);
                let g_start = vcol;
                let g_end = vcol + gw;
                vcol = g_end;

                while syn_idx < syn_spans.len() && syn_spans[syn_idx].end <= g_idx {
                    syn_idx += 1;
                }
                let syn_token = syn_spans
                    .get(syn_idx)
                    .filter(|s| g_idx >= s.start && g_idx < s.end)
                    .map(|s| s.kind);

                let is_cursor_cell = draw_cursor && g_idx == cursor.col;
                let is_sel = sel_cols.is_some_and(|(s, e)| g_idx >= s && g_idx < e);
                g_idx += 1;

                if g_end <= scroll_x {
                    continue;
                }
                if g_start >= view_end {
                    break;
                }

                let style = if is_cursor_cell {
                    if is_block_cursor {
                        Style::default()
                            .fg(mode_fg)
                            .bg(cursor_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(fg)
                            .bg(line_bg)
                            .add_modifier(Modifier::UNDERLINED)
                    }
                } else if is_sel {
                    Style::default().fg(fg).bg(selection_bg)
                } else if let Some(tok) = syn_token {
                    let (tfg, tmod) = tok.color_and_modifier(&theme.syntax);
                    Style::default().fg(tfg).bg(line_bg).add_modifier(tmod)
                } else {
                    Style::default().fg(fg).bg(line_bg)
                };

                let text = if g == "\t" {
                    let vis_s = g_start.max(scroll_x);
                    let vis_e = g_end.min(view_end);
                    let spaces = vis_e.saturating_sub(vis_s);
                    rendered_cols += spaces;
                    if show_ws && vis_s == g_start && spaces > 0 {
                        format!("→{}", " ".repeat(spaces - 1))
                    } else {
                        " ".repeat(spaces)
                    }
                } else if g_start < scroll_x || g_end > view_end {
                    let vis = g_end.min(view_end).saturating_sub(g_start.max(scroll_x));
                    rendered_cols += vis;
                    " ".repeat(vis)
                } else if g == " " && show_ws {
                    rendered_cols += gw;
                    "·".to_string()
                } else {
                    rendered_cols += gw;
                    g.to_string()
                };

                spans.push(Span::styled(text, style));
            }

            if draw_cursor && cursor.col >= g_idx && vcol >= scroll_x && vcol < view_end {
                spans.push(Span::styled(
                    " ",
                    Style::default().fg(mode_fg).bg(cursor_bg),
                ));
                rendered_cols += 1;
            }
            if rendered_cols < text_width as usize {
                spans.push(Span::styled(
                    " ".repeat(text_width as usize - rendered_cols),
                    Style::default().bg(line_bg),
                ));
            }
        }

        rendered.push(Line::from(spans).style(Style::default().bg(line_bg)));
        row_map.push(ScreenRowTarget::DocLine {
            line: doc_line,
            visual_col_offset: scroll_x,
        });
    }

    app.layout_rects.set_row_map(pane_id, row_map);
    frame.render_widget(Paragraph::new(rendered).style(Style::default().bg(bg)), inner);

    if is_active
        && !is_command_mode
        && !is_search_input
        && !app.active_modal.is_open()
        && text_width > 0
        && let Some((sr, sc)) = cursor_screen_pos
    {
        let cx = text_area.x.saturating_add(sc as u16);
        let cy = text_area.y.saturating_add(sr as u16);
        if cx < text_area.x.saturating_add(text_area.width)
            && cy < text_area.y.saturating_add(text_area.height)
        {
            frame.set_cursor_position(TermPosition::new(cx, cy));
        }
    }
}
