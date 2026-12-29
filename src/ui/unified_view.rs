use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::{AppState, PaneId};
use crate::buffer::rope_editor::grapheme_display_width;
use crate::config::theme::SyntaxPalette;
use crate::diff::{
    InlineSpan,
    patch::{UnifiedLineKind, build_unified_chunks},
};
use crate::syntax::{SyntaxSpan, highlight_single_line};

/// A single logical row inside the Unified Git Diff view.
#[derive(Debug, Clone)]
pub enum UnifiedDisplayRow {
    FileHeader {
        prefix: &'static str,
        label: String,
        is_new: bool,
    },
    HunkHeader {
        text: String,
    },
    DiffLine {
        kind: UnifiedLineKind,
        left_line: Option<usize>,
        right_line: Option<usize>,
        text: String,
        inline_spans: Vec<InlineSpan>,
    },
    Notice(String),
}

/// Builds the flat row sequence for the Unified Git Diff view.
pub fn build_unified_rows(app: &AppState) -> Vec<UnifiedDisplayRow> {
    let chunks = build_unified_chunks(
        app.left_pane.rope(),
        app.right_pane.rope(),
        &app.diff_result,
        app.fold_context_lines,
    );

    let mut rows = Vec::new();
    let left_title = app.left_pane.title();
    let right_title = app.right_pane.title();

    if chunks.is_empty() {
        rows.push(UnifiedDisplayRow::Notice(format!(
            "✓ No differences between {} and {} (buffers are identical)",
            left_title, right_title
        )));
        let total = app.left_pane.line_count();
        for idx in 0..total {
            rows.push(UnifiedDisplayRow::DiffLine {
                kind: UnifiedLineKind::Context,
                left_line: Some(idx),
                right_line: Some(idx),
                text: app.left_pane.editor.line_text(idx).into_owned(),
                inline_spans: Vec::new(),
            });
        }
        return rows;
    }

    rows.push(UnifiedDisplayRow::FileHeader {
        prefix: "--- a/",
        label: left_title,
        is_new: false,
    });
    rows.push(UnifiedDisplayRow::FileHeader {
        prefix: "+++ b/",
        label: right_title,
        is_new: true,
    });

    for chunk in chunks {
        rows.push(UnifiedDisplayRow::HunkHeader {
            text: chunk.header,
        });
        for line in chunk.lines {
            rows.push(UnifiedDisplayRow::DiffLine {
                kind: line.kind,
                left_line: line.left_line,
                right_line: line.right_line,
                text: line.text,
                inline_spans: line.inline_spans,
            });
        }
    }

    rows
}

/// Returns the row index of the next or previous `@@` hunk header in Unified View.
pub fn find_unified_hunk_row(app: &AppState, forward: bool) -> Option<usize> {
    let rows = build_unified_rows(app);
    let headers: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter_map(|(idx, row)| matches!(row, UnifiedDisplayRow::HunkHeader { .. }).then_some(idx))
        .collect();
    if headers.is_empty() {
        return None;
    }
    let cur = app.unified_scroll_y;
    if forward {
        headers
            .iter()
            .copied()
            .find(|&idx| idx > cur)
            .or_else(|| headers.first().copied())
    } else {
        headers
            .iter()
            .rev()
            .copied()
            .find(|&idx| idx < cur)
            .or_else(|| headers.last().copied())
    }
}

/// Renders the full-width Unified Git Diff (`@@ -a,b +c,d @@`) stream with dual line
/// numbers, red/green washes, inline token emphasis, and optional search highlights.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState) {
    let theme = &app.theme;
    let bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let gutter_fg = theme.surface.gutter_fg.to_color();
    let border_fg = theme.borders.active.to_color();

    let rows = build_unified_rows(app);
    let total_rows = rows.len().max(1);

    let max_line_num = app
        .left_pane
        .line_count()
        .max(app.right_pane.line_count())
        .max(1);
    let num_digits = max_line_num.to_string().len().max(3);

    let top_left = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            "[Unified]",
            Style::default()
                .fg(border_fg)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!("{} ↔ {}", app.left_pane.title(), app.right_pane.title()),
            Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
    ]);

    let top_right = Line::from(vec![
        Span::styled(
            format!(" +{} ", app.diff_stats.added),
            Style::default()
                .fg(theme.diff.gutter_added.to_color())
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("-{} ", app.diff_stats.removed),
            Style::default()
                .fg(theme.diff.gutter_removed.to_color())
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
    ])
    .alignment(Alignment::Right);

    let inner_h = area.height.saturating_sub(2) as usize;
    let max_scroll = total_rows.saturating_sub(inner_h.max(1));
    app.unified_scroll_y = app.unified_scroll_y.min(max_scroll);

    let bottom_left = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            format!(
                "Git Unified (-U{}) │ Row {}/{} │ [j/k] Scroll  []c/[c] Hunks  [Ctrl+P] Export Patch",
                app.fold_context_lines,
                app.unified_scroll_y.saturating_add(1).min(total_rows),
                total_rows,
            ),
            Style::default().fg(muted).bg(bg),
        ),
        Span::raw(" "),
    ]);

    let (borders, border_type) = app.border_style.to_ratatui();
    let block = Block::default()
        .borders(borders)
        .border_type(border_type)
        .border_style(Style::default().fg(border_fg))
        .style(Style::default().bg(bg).fg(fg))
        .title_top(top_left)
        .title_top(top_right)
        .title_bottom(bottom_left);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    app.layout_rects.left_pane = area;
    app.layout_rects.left_text_area = inner;
    app.layout_rects.right_pane = Rect::default();
    app.layout_rects.right_text_area = Rect::default();
    app.layout_rects.diff_gutter = Rect::default();

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let inner_w = inner.width as usize;
    // Dual gutter: " {:>d$} {:>d$} │ " -> 2*d + 5 columns, plus 1 char prefix (' ', '-', '+').
    let gutter_w = (num_digits * 2 + 5).min(inner_w);
    let content_w = inner_w.saturating_sub(gutter_w + 1);
    let tab_width = app.left_pane.editor.tab_width();

    let mut rendered: Vec<Line<'static>> = Vec::with_capacity(inner.height as usize);

    for row in rows.iter().skip(app.unified_scroll_y) {
        if rendered.len() >= inner.height as usize {
            break;
        }
        match row {
            UnifiedDisplayRow::Notice(msg) => {
                let pad = inner_w.saturating_sub(msg.chars().count() + 1);
                rendered.push(Line::from(vec![
                    Span::styled(" ", Style::default().bg(bg)),
                    Span::styled(
                        msg.clone(),
                        Style::default()
                            .fg(theme.diff.gutter_added.to_color())
                            .bg(bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" ".repeat(pad), Style::default().bg(bg)),
                ]));
            }
            UnifiedDisplayRow::FileHeader {
                prefix,
                label,
                is_new,
            } => {
                let hdr_fg = if *is_new {
                    theme.diff.gutter_added.to_color()
                } else {
                    theme.diff.gutter_removed.to_color()
                };
                let full = format!(" {prefix}{label}");
                let clipped: String = full.chars().take(inner_w).collect();
                let pad = inner_w.saturating_sub(clipped.chars().count());
                rendered.push(Line::from(vec![
                    Span::styled(
                        clipped,
                        Style::default()
                            .fg(hdr_fg)
                            .bg(theme.surface.cursor_line.to_color())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        " ".repeat(pad),
                        Style::default().bg(theme.surface.cursor_line.to_color()),
                    ),
                ]));
            }
            UnifiedDisplayRow::HunkHeader { text, .. } => {
                let hdr_bg = theme.surface.cursor_line.to_color();
                let hdr_fg = theme.borders.modal.to_color();
                let full = format!(" {text}");
                let clipped: String = full.chars().take(inner_w).collect();
                let pad = inner_w.saturating_sub(clipped.chars().count());
                rendered.push(Line::from(vec![
                    Span::styled(
                        clipped,
                        Style::default()
                            .fg(hdr_fg)
                            .bg(hdr_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" ".repeat(pad), Style::default().bg(hdr_bg)),
                ]));
            }
            UnifiedDisplayRow::DiffLine {
                kind,
                left_line,
                right_line,
                text,
                inline_spans,
            } => {
                let (line_bg, inline_bg, sign_fg) = match kind {
                    UnifiedLineKind::Context => (bg, None, gutter_fg),
                    UnifiedLineKind::Removed => (
                        theme.diff.removed_line_bg.to_color(),
                        Some(theme.diff.removed_inline_bg.to_color()),
                        theme.diff.gutter_removed.to_color(),
                    ),
                    UnifiedLineKind::Added => (
                        theme.diff.added_line_bg.to_color(),
                        Some(theme.diff.added_inline_bg.to_color()),
                        theme.diff.gutter_added.to_color(),
                    ),
                };

                let l_str = left_line
                    .map(|n| format!("{:>width$}", n + 1, width = num_digits))
                    .unwrap_or_else(|| " ".repeat(num_digits));
                let r_str = right_line
                    .map(|n| format!("{:>width$}", n + 1, width = num_digits))
                    .unwrap_or_else(|| " ".repeat(num_digits));

                let search_matches = match (*left_line, *right_line) {
                    (Some(l), _) if *kind == UnifiedLineKind::Removed => {
                        app.search.matches_on_line(PaneId::Left, l)
                    }
                    (_, Some(r)) if *kind == UnifiedLineKind::Added => {
                        app.search.matches_on_line(PaneId::Right, r)
                    }
                    (Some(l), _) => app.search.matches_on_line(PaneId::Left, l),
                    _ => Vec::new(),
                };

                let mut spans = vec![
                    Span::styled(
                        format!(" {l_str} {r_str} "),
                        Style::default().fg(gutter_fg).bg(line_bg),
                    ),
                    Span::styled("│ ", Style::default().fg(gutter_fg).bg(line_bg)),
                    Span::styled(
                        kind.prefix().to_string(),
                        Style::default()
                            .fg(sign_fg)
                            .bg(line_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                ];

                let syn_lang = match kind {
                    UnifiedLineKind::Added => app.syntax_lang_for(PaneId::Right),
                    _ => app.syntax_lang_for(PaneId::Left),
                };
                let syn_spans: Vec<SyntaxSpan> = if app.syntax_highlight {
                    highlight_single_line(text, syn_lang)
                } else {
                    Vec::new()
                };

                let text_spans = render_unified_text_spans(
                    text,
                    content_w,
                    tab_width,
                    inline_spans,
                    &syn_spans,
                    &search_matches,
                    fg,
                    line_bg,
                    inline_bg,
                    theme.accents.mode_command_bg.to_color(),
                    theme.accents.mode_fg.to_color(),
                    theme.surface.selection_bg.to_color(),
                    &theme.syntax,
                );
                spans.extend(text_spans);
                rendered.push(Line::from(spans).style(Style::default().bg(line_bg)));
            }
        }
    }

    frame.render_widget(Paragraph::new(rendered).style(Style::default().bg(bg)), inner);
}

#[allow(clippy::too_many_arguments)]
fn render_unified_text_spans(
    text: &str,
    max_width: usize,
    tab_width: usize,
    inline_spans: &[InlineSpan],
    syntax_spans: &[SyntaxSpan],
    search_matches: &[(usize, usize, bool)],
    fg: Color,
    line_bg: Color,
    inline_bg: Option<Color>,
    search_cur_bg: Color,
    search_cur_fg: Color,
    search_bg: Color,
    syntax: &SyntaxPalette,
) -> Vec<Span<'static>> {
    if max_width == 0 {
        return Vec::new();
    }

    let base_style = Style::default().fg(fg).bg(line_bg);
    let search_cur_style = Style::default()
        .fg(search_cur_fg)
        .bg(search_cur_bg)
        .add_modifier(Modifier::BOLD);

    let mut spans = Vec::new();
    let mut vcol = 0usize;
    let mut inline_idx = 0usize;
    let mut syntax_idx = 0usize;

    for (g_idx, g) in text.graphemes(true).enumerate() {
        let gw = grapheme_display_width(g, vcol, tab_width);
        if vcol + gw > max_width {
            break;
        }
        while inline_idx < inline_spans.len() && inline_spans[inline_idx].end <= g_idx {
            inline_idx += 1;
        }
        let is_inline = inline_bg.is_some()
            && inline_spans
                .get(inline_idx)
                .is_some_and(|sp| g_idx >= sp.start && g_idx < sp.end);

        while syntax_idx < syntax_spans.len() && syntax_spans[syntax_idx].end <= g_idx {
            syntax_idx += 1;
        }
        let (syn_fg, syn_mod) = syntax_spans
            .get(syntax_idx)
            .filter(|sp| g_idx >= sp.start && g_idx < sp.end)
            .map(|sp| sp.kind.color_and_modifier(syntax))
            .unwrap_or((fg, Modifier::empty()));

        let search_hit = search_matches
            .iter()
            .find(|&&(s, e, _)| g_idx >= s && g_idx < e)
            .map(|&(_, _, is_cur)| is_cur);

        let style = match search_hit {
            Some(true) => search_cur_style,
            Some(false) => Style::default().fg(syn_fg).bg(search_bg).add_modifier(syn_mod),
            None if is_inline => inline_bg
                .map(|ibg| Style::default().fg(syn_fg).bg(ibg).add_modifier(syn_mod))
                .unwrap_or_else(|| Style::default().fg(syn_fg).bg(line_bg).add_modifier(syn_mod)),
            None => Style::default().fg(syn_fg).bg(line_bg).add_modifier(syn_mod),
        };

        if g == "\t" {
            spans.push(Span::styled(" ".repeat(gw), style));
        } else {
            spans.push(Span::styled(g.to_string(), style));
        }
        vcol += gw;
    }

    if vcol < max_width {
        spans.push(Span::styled(" ".repeat(max_width - vcol), base_style));
    }

    spans
}
