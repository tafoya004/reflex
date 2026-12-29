use ratatui::{
    Frame,
    layout::{Alignment, Position as TermPosition, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, PaneId, ScreenRowTarget};
use crate::buffer::rope_editor::grapheme_display_width;
use crate::config::settings::{BorderStyle, LineNumberStyle};
use crate::config::theme::{SyntaxPalette, Theme};
use crate::diff::{DisplayRow, InlineSpan, LineDiffKind};
use crate::input::modes::{EditorMode, VimSubMode};
use crate::syntax::{SyntaxLang, SyntaxSpan, TokenKind};

/// Computes the gutter column width for a pane based on line count and `LineNumberStyle`.
pub fn gutter_width_for(line_count: usize, style: LineNumberStyle, max_width: usize) -> usize {
    match style {
        LineNumberStyle::None => 0,
        LineNumberStyle::Absolute | LineNumberStyle::Relative => {
            let num_digits = line_count.to_string().len().max(3);
            (num_digits + 4).min(max_width)
        }
    }
}

/// Computes how many screen rows `line_text` occupies when soft-wrapped at `viewport_width`.
pub fn wrapped_row_count(line_text: &str, viewport_width: usize, tab_width: usize) -> usize {
    if viewport_width == 0 || line_text.is_empty() {
        return 1;
    }
    let mut rows = 1usize;
    let mut col = 0usize;
    for g in line_text.graphemes(true) {
        let gw = grapheme_display_width(g, col, tab_width).max(1);
        if col > 0 && col + gw > viewport_width {
            rows += 1;
            col = grapheme_display_width(g, 0, tab_width).max(1);
        } else {
            col += gw;
        }
    }
    rows
}

/// Computes the synchronized visual height (in screen rows) of a single `DisplayRow`
/// across both split panes when `soft_wrap` is active.
pub fn aligned_row_visual_height(
    app: &AppState,
    drow: DisplayRow,
    left_text_w: usize,
    right_text_w: usize,
) -> usize {
    if !app.soft_wrap {
        return 1;
    }
    let DisplayRow::Aligned(vrow) = drow else {
        return 1;
    };
    let Some(aligned) = app.diff_result.row(vrow) else {
        return 1;
    };
    let lh = aligned
        .left
        .doc_line
        .filter(|&l| l < app.left_pane.line_count())
        .map(|l| {
            let txt = app.left_pane.editor.line_text(l);
            wrapped_row_count(&txt, left_text_w, app.left_pane.editor.tab_width())
        })
        .unwrap_or(1);
    let rh = aligned
        .right
        .doc_line
        .filter(|&r| r < app.right_pane.line_count())
        .map(|r| {
            let txt = app.right_pane.editor.line_text(r);
            wrapped_row_count(&txt, right_text_w, app.right_pane.editor.tab_width())
        })
        .unwrap_or(1);
    lh.max(rh).max(1)
}

/// Computes the inner text width of a split pane rect before rendering (used to keep
/// soft-wrapped row heights identical across Pane `[A]`, Center Gutter, and Pane `[B]`).
pub fn estimate_text_width(pane_rect: Rect, line_count: usize) -> usize {
    let inner_w = pane_rect.width.saturating_sub(2) as usize;
    let num_digits = line_count.to_string().len().max(3);
    let gutter_w = (num_digits + 4).min(inner_w);
    inner_w.saturating_sub(gutter_w)
}

fn estimate_text_width_styled(
    pane_rect: Rect,
    line_count: usize,
    line_numbers: LineNumberStyle,
    border_style: BorderStyle,
) -> usize {
    let inset = if border_style == BorderStyle::None { 0 } else { 2 };
    let inner_w = pane_rect.width.saturating_sub(inset) as usize;
    let gutter_w = gutter_width_for(line_count, line_numbers, inner_w);
    inner_w.saturating_sub(gutter_w)
}

/// Renders a single editable split pane (`[A]` or `[B]`) with `btop`-styled borders,
/// dynamic line numbers, aligned virtual filler rows (`╱╱╱╱`), expandable fold rows,
/// optional soft-wrapping, two-layer Git diff highlights (line wash + intra-line spans),
/// search match highlights, selection & cursor highlights, and footer metadata.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, pane_id: PaneId) {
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
    } else {
        theme.borders.inactive.to_color()
    };

    let tag_style = if is_active {
        Style::default()
            .fg(theme.borders.active.to_color())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.surface.muted.to_color())
    };

    let title_style = if is_active {
        Style::default()
            .fg(theme.surface.foreground.to_color())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.surface.muted.to_color())
    };

    let pane = app.pane(pane_id);
    let line_count = pane.line_count();
    let cursor = pane.editor.cursor();
    let cursor_vcol = pane.editor.cursor_visual_col();

    let mut top_left_spans = vec![
        Span::raw(" "),
        Span::styled(pane_id.tag(), tag_style),
        Span::raw(" "),
        Span::styled(pane.title(), title_style),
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

    let line_label = if line_count == 1 {
        " 1 line ".to_string()
    } else {
        format!(" {line_count} lines ")
    };
    let top_right = Line::from(Span::styled(
        line_label,
        Style::default().fg(theme.surface.muted.to_color()),
    ))
    .alignment(Alignment::Right);

    let lang_suffix = if app.syntax_highlight {
        let lang = app.syntax_lang_for(pane_id);
        if lang != SyntaxLang::Plain {
            format!(" │ {}", lang.label())
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let bottom_left = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            format!(
                "{} │ {} │ Ln {}, Col {}{}",
                pane.encoding,
                pane.line_ending.label(),
                cursor.line + 1,
                cursor_vcol + 1,
                lang_suffix
            ),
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
        .title_top(top_right)
        .title_bottom(bottom_left);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        set_text_area(app, pane_id, Rect::default());
        set_row_map(app, pane_id, Vec::new());
        return;
    }

    let line_numbers = app.line_numbers;
    let show_whitespace = app.show_whitespace;
    let num_digits = line_count.to_string().len().max(3);
    let gutter_width = gutter_width_for(line_count, line_numbers, inner.width as usize) as u16;
    let text_width = inner.width.saturating_sub(gutter_width);
    let text_area = Rect::new(
        inner.x.saturating_add(gutter_width),
        inner.y,
        text_width,
        inner.height,
    );
    set_text_area(app, pane_id, text_area);

    let left_text_w = estimate_text_width_styled(
        app.layout_rects.left_pane,
        app.left_pane.line_count(),
        line_numbers,
        app.border_style,
    );
    let right_text_w = estimate_text_width_styled(
        app.layout_rects.right_pane,
        app.right_pane.line_count(),
        line_numbers,
        app.border_style,
    );

    let cursor_bg_color = match &app.editor_mode {
        EditorMode::Standard => theme.accents.mode_standard_bg.to_color(),
        EditorMode::Vim(v) => match v.sub_mode {
            VimSubMode::Normal => theme.accents.mode_normal_bg.to_color(),
            VimSubMode::Insert => theme.accents.mode_insert_bg.to_color(),
            VimSubMode::Visual { .. } => theme.accents.mode_visual_bg.to_color(),
            VimSubMode::Command => theme.accents.mode_command_bg.to_color(),
        },
    };

    let sync_scroll = app.sync_scroll;
    let soft_wrap = app.soft_wrap;
    let shared_scroll_y = app.shared_scroll_y;
    let display_map = app.display_map();
    let total_display = display_map.len();
    let mapped_count = app.diff_result.mapped_line_count(pane_id);
    let total_aligned = app.diff_result.visual_row_count();

    let pane = app.pane(pane_id);
    let editor = &pane.editor;
    let scroll_y = editor.scroll_y();
    let scroll_x = if soft_wrap { 0 } else { editor.scroll_x() };
    let tab_width = editor.tab_width();
    let cursor = editor.cursor();

    let bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let gutter_fg = theme.surface.gutter_fg.to_color();
    let cursor_line_bg = theme.surface.cursor_line.to_color();
    let selection_bg = theme.surface.selection_bg.to_color();
    let filler_fg = theme.surface.filler_fg.to_color();
    let mode_fg = theme.accents.mode_fg.to_color();
    let search_bg = theme.diff.changed_inline_bg.to_color();
    let search_cur_bg = theme.accents.mode_command_bg.to_color();
    let search_cur_fg = theme.accents.mode_fg.to_color();

    let inner_h = inner.height as usize;
    let mut rendered_lines: Vec<Line<'static>> = Vec::with_capacity(inner_h);
    let mut row_map: Vec<ScreenRowTarget> = Vec::with_capacity(inner_h);
    let show_empty_hint = editor.is_empty() && !is_active;
    let mut cursor_screen_pos: Option<(usize, usize)> = None;

    let mut logical_step = 0usize;
    while rendered_lines.len() < inner_h {
        let (resolved, row_height) = if sync_scroll {
            let d_idx = shared_scroll_y + logical_step;
            if let Some(drow) = display_map.get(d_idx) {
                let h = aligned_row_visual_height(app, drow, left_text_w, right_text_w);
                match drow {
                    DisplayRow::Folded {
                        fold_id,
                        count,
                        ..
                    } => (RowRenderKind::Folded { fold_id, count }, 1),
                    DisplayRow::Aligned(vrow) => {
                        if let Some(aligned_row) = app.diff_result.row(vrow) {
                            let cell = aligned_row.cell(pane_id);
                            match cell.doc_line {
                                Some(doc_line) if doc_line < line_count => (
                                    RowRenderKind::DocLine {
                                        doc_line,
                                        diff_kind: cell.kind,
                                        inline_spans: &cell.inline_spans,
                                    },
                                    h,
                                ),
                                Some(_) => (
                                    RowRenderKind::Filler {
                                        nearest_line: app
                                            .diff_result
                                            .nearest_doc_line_for_visual_row(pane_id, vrow),
                                    },
                                    h,
                                ),
                                None if editor.is_empty() && vrow == 0 => (
                                    RowRenderKind::DocLine {
                                        doc_line: 0,
                                        diff_kind: LineDiffKind::Unchanged,
                                        inline_spans: &[],
                                    },
                                    h,
                                ),
                                None => (
                                    RowRenderKind::Filler {
                                        nearest_line: app
                                            .diff_result
                                            .nearest_doc_line_for_visual_row(pane_id, vrow),
                                    },
                                    h,
                                ),
                            }
                        } else {
                            (RowRenderKind::PastEof, 1)
                        }
                    }
                }
            } else {
                // Handle lines transiently added at EOF during async diff debounce (~25ms).
                let extra = d_idx.saturating_sub(total_display);
                let candidate = mapped_count.saturating_add(extra);
                if candidate < line_count && total_aligned <= candidate + total_aligned {
                    let h = if soft_wrap {
                        wrapped_row_count(&editor.line_text(candidate), text_width as usize, tab_width)
                    } else {
                        1
                    };
                    (
                        RowRenderKind::DocLine {
                            doc_line: candidate,
                            diff_kind: LineDiffKind::Unchanged,
                            inline_spans: &[],
                        },
                        h,
                    )
                } else {
                    (RowRenderKind::PastEof, 1)
                }
            }
        } else {
            let doc_line = scroll_y + logical_step;
            if doc_line >= line_count {
                (RowRenderKind::PastEof, 1)
            } else {
                let h = if soft_wrap {
                    wrapped_row_count(&editor.line_text(doc_line), text_width as usize, tab_width)
                } else {
                    1
                };
                if let Some(cell) = app.diff_result.cell_for_doc_line(pane_id, doc_line) {
                    (
                        RowRenderKind::DocLine {
                            doc_line,
                            diff_kind: cell.kind,
                            inline_spans: &cell.inline_spans,
                        },
                        h,
                    )
                } else {
                    (
                        RowRenderKind::DocLine {
                            doc_line,
                            diff_kind: LineDiffKind::Unchanged,
                            inline_spans: &[],
                        },
                        h,
                    )
                }
            }
        };

        logical_step += 1;

        match resolved {
            RowRenderKind::PastEof => {
                let mut spans = Vec::new();
                if gutter_width > 0 {
                    let tilde = format!(" {:>width$} │", "~", width = num_digits);
                    spans.push(Span::styled(
                        tilde,
                        Style::default().fg(filler_fg).bg(bg),
                    ));
                }
                rendered_lines.push(Line::from(spans));
                row_map.push(ScreenRowTarget::PastEof);
            }
            RowRenderKind::Folded { fold_id, count } => {
                let fold_bg = theme.surface.cursor_line.to_color();
                let fold_fg = theme.borders.modal.to_color();
                let mut spans = Vec::new();
                if gutter_width > 0 {
                    spans.push(Span::styled(
                        format!(" {:>width$} ", "⋯", width = num_digits),
                        Style::default().fg(fold_fg).bg(fold_bg),
                    ));
                    spans.push(Span::styled("│ ", Style::default().fg(gutter_fg).bg(fold_bg)));
                }
                if text_width > 0 {
                    let label = format!("─── {count} unchanged lines (Enter/Click to expand) ");
                    let tw = text_width as usize;
                    let mut text = if label.width() >= tw {
                        label.chars().take(tw).collect::<String>()
                    } else {
                        let rem = tw.saturating_sub(label.width());
                        format!("{label}{}", "─".repeat(rem))
                    };
                    if text.width() > tw {
                        text = text.chars().take(tw).collect();
                    }
                    spans.push(Span::styled(
                        text,
                        Style::default()
                            .fg(fold_fg)
                            .bg(fold_bg)
                            .add_modifier(Modifier::ITALIC),
                    ));
                }
                rendered_lines.push(Line::from(spans).style(Style::default().bg(fold_bg)));
                row_map.push(ScreenRowTarget::Fold(fold_id));
            }
            RowRenderKind::Filler { nearest_line } => {
                for _ in 0..row_height {
                    if rendered_lines.len() >= inner_h {
                        break;
                    }
                    let mut spans = Vec::new();
                    if gutter_width > 0 {
                        spans.push(Span::styled(
                            format!(" {:>width$} ", "·", width = num_digits),
                            Style::default().fg(filler_fg).bg(bg),
                        ));
                        spans.push(Span::styled("│ ", Style::default().fg(gutter_fg).bg(bg)));
                    }
                    if text_width > 0 {
                        let ch = if theme.surface.filler_char.is_empty() {
                            "╱"
                        } else {
                            theme.surface.filler_char.as_str()
                        };
                        spans.push(Span::styled(
                            ch.repeat(text_width as usize),
                            Style::default().fg(filler_fg).bg(bg),
                        ));
                    }
                    rendered_lines.push(Line::from(spans).style(Style::default().bg(bg)));
                    row_map.push(ScreenRowTarget::Filler { nearest_line });
                }
            }
            RowRenderKind::DocLine {
                doc_line,
                diff_kind,
                inline_spans,
            } => {
                let is_cursor_line = is_active && doc_line == cursor.line;
                let (line_bg, inline_bg) = diff_line_colors(
                    &theme,
                    pane_id,
                    diff_kind,
                    is_cursor_line,
                    bg,
                    cursor_line_bg,
                );

                let line_num_style = if is_cursor_line {
                    Style::default()
                        .fg(fg)
                        .bg(line_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    let num_fg = match (pane_id, diff_kind) {
                        (PaneId::Left, LineDiffKind::Removed) => {
                            theme.diff.gutter_removed.to_color()
                        }
                        (PaneId::Right, LineDiffKind::Added) => theme.diff.gutter_added.to_color(),
                        (_, LineDiffKind::Modified) => theme.diff.gutter_changed.to_color(),
                        _ => gutter_fg,
                    };
                    Style::default().fg(num_fg).bg(line_bg)
                };
                let sep_style = Style::default().fg(gutter_fg).bg(line_bg);

                let line_text = editor.line_text(doc_line);
                let sel_cols = if is_active {
                    editor.line_selection_cols(doc_line)
                } else {
                    None
                };
                let search_matches = app.search.matches_on_line(pane_id, doc_line);
                let syntax_spans: &[SyntaxSpan] = if app.syntax_highlight {
                    app.syntax_spans_for(pane_id, doc_line)
                } else {
                    &[]
                };

                let colors = LineColors {
                    fg,
                    line_bg,
                    inline_bg,
                    selection_bg,
                    cursor_bg: cursor_bg_color,
                    cursor_fg: mode_fg,
                    search_bg,
                    search_cur_bg,
                    search_cur_fg,
                    whitespace_fg: filler_fg,
                    show_whitespace,
                    syntax: &theme.syntax,
                };

                let displayed_line_num = match line_numbers {
                    LineNumberStyle::Relative if !is_cursor_line => {
                        doc_line.abs_diff(cursor.line)
                    }
                    _ => doc_line + 1,
                };

                if soft_wrap && text_width > 0 {
                    let (wrapped_rows, cur_offset) = build_wrapped_line_rows(
                        &line_text,
                        text_width as usize,
                        tab_width,
                        is_cursor_line && !is_command_mode && !is_search_input,
                        cursor.col,
                        is_block_cursor,
                        sel_cols,
                        inline_spans,
                        syntax_spans,
                        &search_matches,
                        colors,
                    );
                    let total_emit = row_height.max(wrapped_rows.len());
                    for sub_idx in 0..total_emit {
                        if rendered_lines.len() >= inner_h {
                            break;
                        }
                        let screen_row = rendered_lines.len();
                        if is_cursor_line
                            && let Some((c_sub, c_col)) = cur_offset
                            && c_sub == sub_idx
                        {
                            cursor_screen_pos = Some((screen_row, c_col));
                        }

                        let mut spans: Vec<Span<'static>> = Vec::new();
                        if gutter_width > 0 {
                            if sub_idx == 0 {
                                spans.push(Span::styled(
                                    format!(" {:>width$} ", displayed_line_num, width = num_digits),
                                    line_num_style,
                                ));
                            } else if sub_idx < wrapped_rows.len() {
                                spans.push(Span::styled(
                                    format!(" {:>width$} ", "↪", width = num_digits),
                                    Style::default().fg(gutter_fg).bg(line_bg),
                                ));
                            } else {
                                spans.push(Span::styled(
                                    format!(" {:>width$} ", "", width = num_digits),
                                    Style::default().fg(gutter_fg).bg(line_bg),
                                ));
                            }
                            spans.push(Span::styled("│ ", sep_style));
                        }

                        if sub_idx == 0 && show_empty_hint && doc_line == 0 {
                            let hint = "Empty buffer — paste or open a file";
                            let clipped: String = hint.chars().take(text_width as usize).collect();
                            spans.push(Span::styled(
                                clipped,
                                Style::default()
                                    .fg(theme.surface.muted.to_color())
                                    .bg(line_bg),
                            ));
                        } else if let Some((row_spans, vcol_off)) = wrapped_rows.get(sub_idx) {
                            spans.extend(row_spans.clone());
                            row_map.push(ScreenRowTarget::DocLine {
                                line: doc_line,
                                visual_col_offset: *vcol_off,
                            });
                            rendered_lines
                                .push(Line::from(spans).style(Style::default().bg(line_bg)));
                            continue;
                        } else {
                            spans.push(Span::styled(
                                " ".repeat(text_width as usize),
                                Style::default().bg(line_bg),
                            ));
                        }

                        row_map.push(ScreenRowTarget::DocLine {
                            line: doc_line,
                            visual_col_offset: sub_idx * text_width as usize,
                        });
                        rendered_lines.push(Line::from(spans).style(Style::default().bg(line_bg)));
                    }
                } else {
                    let screen_row = rendered_lines.len();
                    if is_cursor_line {
                        let vcol = editor.cursor_visual_col();
                        if vcol >= scroll_x && vcol < scroll_x + text_width as usize {
                            cursor_screen_pos = Some((screen_row, vcol - scroll_x));
                        }
                    }

                    let mut spans: Vec<Span<'static>> = Vec::new();
                    if gutter_width > 0 {
                        spans.push(Span::styled(
                            format!(" {:>width$} ", displayed_line_num, width = num_digits),
                            line_num_style,
                        ));
                        spans.push(Span::styled("│ ", sep_style));
                    }

                    if text_width > 0 {
                        if show_empty_hint && doc_line == 0 {
                            let hint = "Empty buffer — paste or open a file";
                            let clipped: String = hint.chars().take(text_width as usize).collect();
                            spans.push(Span::styled(
                                clipped,
                                Style::default()
                                    .fg(theme.surface.muted.to_color())
                                    .bg(line_bg),
                            ));
                        } else {
                            let text_spans = build_visible_line_spans(
                                &line_text,
                                scroll_x,
                                text_width as usize,
                                tab_width,
                                is_cursor_line && !is_command_mode && !is_search_input,
                                cursor.col,
                                is_block_cursor,
                                sel_cols,
                                inline_spans,
                                syntax_spans,
                                &search_matches,
                                colors,
                            );
                            spans.extend(text_spans);
                        }
                    }

                    rendered_lines.push(Line::from(spans).style(Style::default().bg(line_bg)));
                    row_map.push(ScreenRowTarget::DocLine {
                        line: doc_line,
                        visual_col_offset: scroll_x,
                    });
                }
            }
        }
    }

    set_row_map(app, pane_id, row_map);

    let paragraph = Paragraph::new(rendered_lines).style(Style::default().bg(bg).fg(fg));
    frame.render_widget(paragraph, inner);

    if is_active
        && !is_command_mode
        && !is_search_input
        && !app.active_modal.is_open()
        && text_width > 0
        && let Some((screen_row, screen_col)) = cursor_screen_pos
    {
        let cx = text_area.x.saturating_add(screen_col as u16);
        let cy = text_area.y.saturating_add(screen_row as u16);
        if cx < text_area.x.saturating_add(text_area.width)
            && cy < text_area.y.saturating_add(text_area.height)
        {
            frame.set_cursor_position(TermPosition::new(cx, cy));
        }
    }
}

enum RowRenderKind<'a> {
    DocLine {
        doc_line: usize,
        diff_kind: LineDiffKind,
        inline_spans: &'a [InlineSpan],
    },
    Folded {
        fold_id: usize,
        count: usize,
    },
    Filler {
        nearest_line: usize,
    },
    PastEof,
}

fn diff_line_colors(
    theme: &Theme,
    pane_id: PaneId,
    diff_kind: LineDiffKind,
    is_cursor_line: bool,
    bg: Color,
    cursor_line_bg: Color,
) -> (Color, Option<Color>) {
    match (pane_id, diff_kind) {
        (_, LineDiffKind::Unchanged) => {
            let line_bg = if is_cursor_line { cursor_line_bg } else { bg };
            (line_bg, None)
        }
        (PaneId::Left | PaneId::Base, LineDiffKind::Removed) => {
            (theme.diff.removed_line_bg.to_color(), None)
        }
        (PaneId::Left | PaneId::Base, LineDiffKind::Modified) => (
            theme.diff.removed_line_bg.to_color(),
            Some(theme.diff.removed_inline_bg.to_color()),
        ),
        (PaneId::Left | PaneId::Base, LineDiffKind::Added) => {
            (theme.diff.added_line_bg.to_color(), None)
        }
        (PaneId::Right, LineDiffKind::Added) => (theme.diff.added_line_bg.to_color(), None),
        (PaneId::Right, LineDiffKind::Modified) => (
            theme.diff.added_line_bg.to_color(),
            Some(theme.diff.added_inline_bg.to_color()),
        ),
        (PaneId::Right, LineDiffKind::Removed) => (theme.diff.removed_line_bg.to_color(), None),
    }
}

fn set_text_area(app: &mut AppState, pane_id: PaneId, rect: Rect) {
    app.layout_rects.set_text_area(pane_id, rect);
}

fn set_row_map(app: &mut AppState, pane_id: PaneId, map: Vec<ScreenRowTarget>) {
    app.layout_rects.set_row_map(pane_id, map);
}

#[derive(Clone, Copy)]
struct LineColors<'a> {
    fg: Color,
    line_bg: Color,
    inline_bg: Option<Color>,
    selection_bg: Color,
    cursor_bg: Color,
    cursor_fg: Color,
    search_bg: Color,
    search_cur_bg: Color,
    search_cur_fg: Color,
    whitespace_fg: Color,
    show_whitespace: bool,
    syntax: &'a SyntaxPalette,
}

fn resolve_cell_style(
    is_cursor_cell: bool,
    is_selected: bool,
    search_hit: Option<bool>,
    is_inline_diff: bool,
    syntax_token: Option<TokenKind>,
    is_block_cursor: bool,
    colors: LineColors<'_>,
) -> Style {
    let (syn_fg, syn_mod) = syntax_token
        .map(|k| k.color_and_modifier(colors.syntax))
        .unwrap_or((colors.fg, Modifier::empty()));
    let base_style = Style::default()
        .fg(syn_fg)
        .bg(colors.line_bg)
        .add_modifier(syn_mod);
    if is_cursor_cell {
        if is_block_cursor {
            Style::default()
                .fg(colors.cursor_fg)
                .bg(colors.cursor_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(syn_fg)
                .bg(colors.line_bg)
                .add_modifier(syn_mod | Modifier::UNDERLINED)
        }
    } else if is_selected {
        Style::default()
            .fg(syn_fg)
            .bg(colors.selection_bg)
            .add_modifier(syn_mod)
    } else if search_hit == Some(true) {
        Style::default()
            .fg(colors.search_cur_fg)
            .bg(colors.search_cur_bg)
            .add_modifier(Modifier::BOLD)
    } else if search_hit == Some(false) {
        Style::default()
            .fg(syn_fg)
            .bg(colors.search_bg)
            .add_modifier(syn_mod)
    } else if is_inline_diff {
        colors
            .inline_bg
            .map(|ibg| {
                Style::default()
                    .fg(syn_fg)
                    .bg(ibg)
                    .add_modifier(syn_mod)
            })
            .unwrap_or(base_style)
    } else {
        base_style
    }
}

#[allow(clippy::too_many_arguments)]
fn build_visible_line_spans(
    line_text: &str,
    scroll_x: usize,
    viewport_width: usize,
    tab_width: usize,
    draw_cursor: bool,
    cursor_col: usize,
    is_block_cursor: bool,
    selection_cols: Option<(usize, usize)>,
    inline_spans: &[InlineSpan],
    syntax_spans: &[SyntaxSpan],
    search_matches: &[(usize, usize, bool)],
    colors: LineColors<'_>,
) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run_text = String::new();
    let mut run_style: Option<Style> = None;

    let push_styled = |spans: &mut Vec<Span<'static>>,
                       run_text: &mut String,
                       run_style: &mut Option<Style>,
                       piece: &str,
                       style: Style| {
        if piece.is_empty() {
            return;
        }
        if *run_style == Some(style) {
            run_text.push_str(piece);
        } else {
            if let Some(prev) = run_style.take() {
                spans.push(Span::styled(std::mem::take(run_text), prev));
            }
            run_text.push_str(piece);
            *run_style = Some(style);
        }
    };

    let base_style = Style::default().fg(colors.fg).bg(colors.line_bg);
    let sel_style = Style::default().fg(colors.fg).bg(colors.selection_bg);
    let cursor_style = if is_block_cursor {
        Style::default()
            .fg(colors.cursor_fg)
            .bg(colors.cursor_bg)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(colors.cursor_fg)
            .bg(colors.cursor_bg)
    };

    let view_end = scroll_x + viewport_width;
    let mut vcol = 0usize;
    let mut rendered_cols = 0usize;
    let mut grapheme_idx = 0usize;
    let mut inline_cursor = 0usize;
    let mut syntax_cursor = 0usize;

    for g in line_text.graphemes(true) {
        let gw = grapheme_display_width(g, vcol, tab_width);
        let g_start = vcol;
        let g_end = vcol + gw;
        vcol = g_end;

        while inline_cursor < inline_spans.len()
            && inline_spans[inline_cursor].end <= grapheme_idx
        {
            inline_cursor += 1;
        }
        let is_inline_diff = colors.inline_bg.is_some()
            && inline_spans
                .get(inline_cursor)
                .is_some_and(|sp| grapheme_idx >= sp.start && grapheme_idx < sp.end);

        while syntax_cursor < syntax_spans.len()
            && syntax_spans[syntax_cursor].end <= grapheme_idx
        {
            syntax_cursor += 1;
        }
        let syntax_token = syntax_spans
            .get(syntax_cursor)
            .filter(|sp| grapheme_idx >= sp.start && grapheme_idx < sp.end)
            .map(|sp| sp.kind);

        let search_hit = search_matches
            .iter()
            .find(|&&(s, e, _)| grapheme_idx >= s && grapheme_idx < e)
            .map(|&(_, _, is_cur)| is_cur);

        let is_cursor_cell = draw_cursor && grapheme_idx == cursor_col;
        let is_selected = selection_cols.is_some_and(|(s, e)| grapheme_idx >= s && grapheme_idx < e);
        grapheme_idx += 1;

        if g_end <= scroll_x {
            continue;
        }
        if g_start >= view_end {
            break;
        }

        let style = resolve_cell_style(
            is_cursor_cell,
            is_selected,
            search_hit,
            is_inline_diff,
            syntax_token,
            is_block_cursor,
            colors,
        );

        if g == "\t" {
            let visible_start = g_start.max(scroll_x);
            let visible_end = g_end.min(view_end);
            let spaces = visible_end.saturating_sub(visible_start);
            if spaces > 0 {
                let ws_style = if colors.show_whitespace && !is_cursor_cell {
                    style.fg(colors.whitespace_fg)
                } else {
                    style
                };
                let text = if colors.show_whitespace && visible_start == g_start {
                    format!("→{}", " ".repeat(spaces.saturating_sub(1)))
                } else {
                    " ".repeat(spaces)
                };
                push_styled(&mut spans, &mut run_text, &mut run_style, &text, ws_style);
                rendered_cols += spaces;
            }
        } else if g_start < scroll_x {
            let visible = g_end.min(view_end).saturating_sub(scroll_x);
            if visible > 0 {
                push_styled(
                    &mut spans,
                    &mut run_text,
                    &mut run_style,
                    &" ".repeat(visible),
                    style,
                );
                rendered_cols += visible;
            }
        } else if g_end > view_end {
            let rem = view_end.saturating_sub(g_start);
            if rem > 0 {
                push_styled(
                    &mut spans,
                    &mut run_text,
                    &mut run_style,
                    &" ".repeat(rem),
                    style,
                );
                rendered_cols += rem;
            }
            break;
        } else if g == " " && colors.show_whitespace {
            let ws_style = if is_cursor_cell {
                style
            } else {
                style.fg(colors.whitespace_fg)
            };
            push_styled(&mut spans, &mut run_text, &mut run_style, "·", ws_style);
            rendered_cols += gw;
        } else {
            push_styled(&mut spans, &mut run_text, &mut run_style, g, style);
            rendered_cols += gw;
        }
    }

    if draw_cursor && cursor_col >= grapheme_idx && vcol >= scroll_x && vcol < view_end {
        push_styled(&mut spans, &mut run_text, &mut run_style, " ", cursor_style);
        rendered_cols += 1;
    } else if selection_cols.is_some_and(|(_, e)| e > grapheme_idx)
        && vcol >= scroll_x
        && vcol < view_end
    {
        push_styled(&mut spans, &mut run_text, &mut run_style, " ", sel_style);
        rendered_cols += 1;
    }

    if rendered_cols < viewport_width {
        let pad = viewport_width - rendered_cols;
        push_styled(
            &mut spans,
            &mut run_text,
            &mut run_style,
            &" ".repeat(pad),
            base_style,
        );
    }

    if let Some(style) = run_style {
        spans.push(Span::styled(run_text, style));
    }

    spans
}

/// Splits a single document line into soft-wrapped display rows, returning each row's
/// styled spans + starting visual column offset, along with the cursor's `(sub_row, col)`.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn build_wrapped_line_rows(
    line_text: &str,
    viewport_width: usize,
    tab_width: usize,
    draw_cursor: bool,
    cursor_col: usize,
    is_block_cursor: bool,
    selection_cols: Option<(usize, usize)>,
    inline_spans: &[InlineSpan],
    syntax_spans: &[SyntaxSpan],
    search_matches: &[(usize, usize, bool)],
    colors: LineColors<'_>,
) -> (Vec<(Vec<Span<'static>>, usize)>, Option<(usize, usize)>) {
    let base_style = Style::default().fg(colors.fg).bg(colors.line_bg);
    let cursor_eol_style = Style::default()
        .fg(colors.cursor_fg)
        .bg(colors.cursor_bg)
        .add_modifier(if is_block_cursor {
            Modifier::BOLD
        } else {
            Modifier::empty()
        });

    let mut rows: Vec<(Vec<Span<'static>>, usize)> = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_col = 0usize;
    let mut total_vcol = 0usize;
    let mut row_start_vcol = 0usize;
    let mut cursor_pos: Option<(usize, usize)> = None;
    let mut inline_cursor = 0usize;
    let mut syntax_cursor = 0usize;
    let mut grapheme_idx = 0usize;

    let flush_row = |rows: &mut Vec<(Vec<Span<'static>>, usize)>,
                     cur_spans: &mut Vec<Span<'static>>,
                     cur_col: &mut usize,
                     row_start: usize| {
        if *cur_col < viewport_width {
            cur_spans.push(Span::styled(
                " ".repeat(viewport_width - *cur_col),
                base_style,
            ));
        }
        rows.push((std::mem::take(cur_spans), row_start));
        *cur_col = 0;
    };

    for g in line_text.graphemes(true) {
        let mut gw = grapheme_display_width(g, cur_col, tab_width).max(1);
        if cur_col > 0 && cur_col + gw > viewport_width {
            flush_row(&mut rows, &mut cur_spans, &mut cur_col, row_start_vcol);
            row_start_vcol = total_vcol;
            gw = grapheme_display_width(g, 0, tab_width).max(1);
        }

        while inline_cursor < inline_spans.len()
            && inline_spans[inline_cursor].end <= grapheme_idx
        {
            inline_cursor += 1;
        }
        let is_inline_diff = colors.inline_bg.is_some()
            && inline_spans
                .get(inline_cursor)
                .is_some_and(|sp| grapheme_idx >= sp.start && grapheme_idx < sp.end);

        while syntax_cursor < syntax_spans.len()
            && syntax_spans[syntax_cursor].end <= grapheme_idx
        {
            syntax_cursor += 1;
        }
        let syntax_token = syntax_spans
            .get(syntax_cursor)
            .filter(|sp| grapheme_idx >= sp.start && grapheme_idx < sp.end)
            .map(|sp| sp.kind);

        let search_hit = search_matches
            .iter()
            .find(|&&(s, e, _)| grapheme_idx >= s && grapheme_idx < e)
            .map(|&(_, _, is_cur)| is_cur);

        let is_cursor_cell = draw_cursor && grapheme_idx == cursor_col;
        let is_selected = selection_cols.is_some_and(|(s, e)| grapheme_idx >= s && grapheme_idx < e);
        if is_cursor_cell {
            cursor_pos = Some((rows.len(), cur_col));
        }

        let style = resolve_cell_style(
            is_cursor_cell,
            is_selected,
            search_hit,
            is_inline_diff,
            syntax_token,
            is_block_cursor,
            colors,
        );

        let (rendered_piece, piece_style) = if g == "\t" {
            let w = gw.min(viewport_width.saturating_sub(cur_col));
            if colors.show_whitespace && w > 0 {
                let s = if is_cursor_cell {
                    style
                } else {
                    style.fg(colors.whitespace_fg)
                };
                (format!("→{}", " ".repeat(w.saturating_sub(1))), s)
            } else {
                (" ".repeat(w), style)
            }
        } else if cur_col + gw > viewport_width {
            (" ".repeat(viewport_width.saturating_sub(cur_col)), style)
        } else if g == " " && colors.show_whitespace {
            let s = if is_cursor_cell {
                style
            } else {
                style.fg(colors.whitespace_fg)
            };
            ("·".to_string(), s)
        } else {
            (g.to_string(), style)
        };
        let piece_w = rendered_piece.width().max(1);
        cur_spans.push(Span::styled(rendered_piece, piece_style));
        cur_col = (cur_col + piece_w).min(viewport_width);
        total_vcol += gw;
        grapheme_idx += 1;
    }

    if draw_cursor && cursor_col >= grapheme_idx {
        if cur_col < viewport_width {
            cursor_pos = Some((rows.len(), cur_col));
            cur_spans.push(Span::styled(" ", cursor_eol_style));
            cur_col += 1;
        } else {
            flush_row(&mut rows, &mut cur_spans, &mut cur_col, row_start_vcol);
            row_start_vcol = total_vcol;
            cursor_pos = Some((rows.len(), 0));
            cur_spans.push(Span::styled(" ", cursor_eol_style));
            cur_col = 1;
        }
    }

    flush_row(&mut rows, &mut cur_spans, &mut cur_col, row_start_vcol);
    (rows, cursor_pos)
}
