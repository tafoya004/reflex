use ratatui::{
    Frame,
    layout::{Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, PendingKeyPrefix};
use crate::input::modes::{EditorMode, VimSubMode};

/// Renders the bottom bar: live `/` search bar, Vim `:` command bar, transient status
/// messages, pending chords, or mode-adapted keyhints.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState) {
    app.layout_rects.footer = area;

    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = &app.theme;
    let bg = theme.surface.background.to_color();
    let bg_style = Style::default().bg(bg);
    let key_style = Style::default()
        .fg(theme.accents.keyhint_key.to_color())
        .bg(bg)
        .add_modifier(Modifier::BOLD);
    let label_style = Style::default()
        .fg(theme.accents.keyhint_label.to_color())
        .bg(bg);

    // 1. Live `/` / `Ctrl+F` Search bar takes priority when search input is active.
    if !app.active_modal.is_open() && app.search.input_active {
        let prompt_style = Style::default()
            .fg(theme.accents.brand.to_color())
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let text_style = Style::default()
            .fg(theme.surface.foreground.to_color())
            .bg(bg);
        let badge_style = Style::default()
            .fg(theme.surface.muted.to_color())
            .bg(bg);

        let count_str = if !app.search.has_query() {
            String::new()
        } else if app.search.matches.is_empty() {
            "  [No matches]".to_string()
        } else {
            let cur = app.search.current.map(|i| i + 1).unwrap_or(1);
            format!("  [{cur}/{}]", app.search.matches.len())
        };
        let count_color = if app.search.has_query() && app.search.matches.is_empty() {
            theme.diff.gutter_removed.to_color()
        } else {
            theme.diff.gutter_added.to_color()
        };
        let case_badge = if app.search.case_sensitive {
            "[Aa]"
        } else {
            "[aa]"
        };
        let scope_badge = format!("[{}]", app.search.scope.label());

        let spans = vec![
            Span::styled("/", prompt_style),
            Span::styled(app.search.query.clone(), text_style),
            Span::styled(
                count_str,
                Style::default()
                    .fg(count_color)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {scope_badge} {case_badge}  [Tab] Scope  [Alt+C] Case  [Enter] Jump  [Esc] Clear"),
                badge_style,
            ),
        ];
        frame.render_widget(Paragraph::new(Line::from(spans)).style(bg_style), area);

        let prefix: String = app.search.query.chars().take(app.search.cursor).collect();
        let cursor_offset = (1 + prefix.width()).min(area.width.saturating_sub(1) as usize);
        frame.set_cursor_position(TermPosition::new(
            area.x.saturating_add(cursor_offset as u16),
            area.y,
        ));
        return;
    }

    // 2. Vim `:` Ex command bar takes priority when active.
    if !app.active_modal.is_open()
        && let EditorMode::Vim(vim) = &app.editor_mode
        && vim.sub_mode == VimSubMode::Command
    {
        let prompt_style = Style::default()
            .fg(theme.accents.mode_command_bg.to_color())
            .bg(bg)
            .add_modifier(Modifier::BOLD);
        let cmd_style = Style::default()
            .fg(theme.surface.foreground.to_color())
            .bg(bg);
        let spans = vec![
            Span::styled(":", prompt_style),
            Span::styled(vim.command_line.clone(), cmd_style),
        ];
        frame.render_widget(Paragraph::new(Line::from(spans)).style(bg_style), area);

        let prefix: String = vim.command_line.chars().take(vim.command_cursor).collect();
        let cursor_offset = (1 + prefix.width()).min(area.width.saturating_sub(1) as usize);
        frame.set_cursor_position(TermPosition::new(
            area.x.saturating_add(cursor_offset as u16),
            area.y,
        ));
        return;
    }

    let mut spans: Vec<Span<'static>> = vec![Span::styled(" ", bg_style)];

    if app.pending_prefix == PendingKeyPrefix::CtrlW {
        spans.push(Span::styled(
            " Ctrl+w ",
            Style::default()
                .fg(theme.accents.mode_fg.to_color())
                .bg(theme.accents.mode_command_bg.to_color())
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            " h/← Left  l/→ Right  w Toggle  Esc Cancel",
            label_style,
        ));
    } else if let Some(msg) = &app.status_message {
        let msg_color = if msg.is_error {
            theme.diff.gutter_removed.to_color()
        } else {
            theme.diff.gutter_added.to_color()
        };
        spans.push(Span::styled(
            msg.text.clone(),
            Style::default()
                .fg(msg_color)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        let pending_chord = app.keymap_resolver.pending_label();
        if !pending_chord.is_empty() {
            spans.push(Span::styled(
                format!(" {pending_chord} "),
                Style::default()
                    .fg(theme.accents.mode_fg.to_color())
                    .bg(theme.accents.mode_command_bg.to_color())
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled("  ", bg_style));
        } else if let EditorMode::Vim(vim) = &app.editor_mode {
            let pending = vim.pending_label();
            if !pending.is_empty() {
                spans.push(Span::styled(
                    format!(" {pending} "),
                    Style::default()
                        .fg(theme.accents.mode_fg.to_color())
                        .bg(theme.accents.mode_command_bg.to_color())
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled("  ", bg_style));
            }
        }

        if app.search.has_query() && !app.search.matches.is_empty() {
            let cur = app.search.current.map(|i| i + 1).unwrap_or(1);
            spans.push(Span::styled(
                format!("/{}: [{cur}/{}] ", app.search.query, app.search.matches.len()),
                Style::default()
                    .fg(theme.accents.brand.to_color())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(" ", bg_style));
        }

        if app.show_keyhints {
            let hints: &[(&str, &str)] = match &app.editor_mode {
                EditorMode::Vim(v) => match v.sub_mode {
                    VimSubMode::Normal => &[
                        ("[F2/☰]", "Menu"),
                        ("[]c/[c]", "Hunks"),
                        ("[dp/do]", "Merge"),
                        ("[/]", "Find"),
                        ("[Ctrl+P]", "Palette"),
                        ("[:w/Ctrl+S]", "Save"),
                        ("[?]", "Help"),
                    ],
                    VimSubMode::Insert => &[
                        ("[Esc]", "Normal"),
                        ("[F2/☰]", "Menu"),
                        ("[Ctrl+S]", "Save"),
                        ("[Ctrl+P]", "Palette"),
                        ("[Ctrl+Tab]", "Pane"),
                        ("[Ctrl+Q]", "Quit"),
                    ],
                    VimSubMode::Visual { .. } => &[
                        ("[d/y/c]", "Op Selection"),
                        ("[p]", "Replace"),
                        ("[Esc]", "Normal"),
                        ("[Ctrl+Q]", "Quit"),
                    ],
                    VimSubMode::Command => &[],
                },
                EditorMode::Standard => &[
                    ("[F2/☰]", "Menu"),
                    ("[Alt+↑↓]", "Hunks"),
                    ("[Alt+←→]", "Merge"),
                    ("[Ctrl+F]", "Find"),
                    ("[Ctrl+P]", "Palette"),
                    ("[Ctrl+S]", "Save"),
                    ("[F1]", "Help"),
                ],
            };

            for (idx, (key, label)) in hints.iter().enumerate() {
                if idx > 0 {
                    spans.push(Span::styled("  ", bg_style));
                }
                spans.push(Span::styled(*key, key_style));
                spans.push(Span::styled(format!(" {label}"), label_style));
            }
        }
    }

    let footer = Paragraph::new(Line::from(spans)).style(bg_style);
    frame.render_widget(footer, area);
}
