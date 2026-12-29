use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, LayoutKind};
use crate::diff::CompareMode;
use crate::input::modes::{EditorMode, VimSubMode};

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Renders the `btop`-style single-row top frame header and records the exact
/// clickable `[☰]` hitbox into `app.layout_rects.hamburger`.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState) {
    app.layout_rects.header = area;
    app.layout_rects.hamburger = Rect::default();

    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = &app.theme;
    let chrome_style = Style::default()
        .fg(theme.borders.chrome.to_color())
        .bg(theme.surface.background.to_color());
    let bg_style = Style::default()
        .fg(theme.surface.foreground.to_color())
        .bg(theme.surface.background.to_color());

    let menu_badge_text = "[☰]";
    let menu_style = if app.menu_open {
        Style::default()
            .fg(theme.accents.mode_fg.to_color())
            .bg(theme.accents.menu_active_bg.to_color())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.accents.menu_fg.to_color())
            .bg(theme.accents.menu_bg.to_color())
            .add_modifier(Modifier::BOLD)
    };

    let mode_bg = match &app.editor_mode {
        EditorMode::Standard => theme.accents.mode_standard_bg,
        EditorMode::Vim(state) => match state.sub_mode {
            VimSubMode::Normal => theme.accents.mode_normal_bg,
            VimSubMode::Insert => theme.accents.mode_insert_bg,
            VimSubMode::Visual { .. } => theme.accents.mode_visual_bg,
            VimSubMode::Command => theme.accents.mode_command_bg,
        },
    };
    let mode_text = format!("[{}]", app.mode_badge());
    let mode_style = Style::default()
        .fg(theme.accents.mode_fg.to_color())
        .bg(mode_bg.to_color())
        .add_modifier(Modifier::BOLD);

    let left_prefix = "╭─ ";
    let brand_text = format!(" Reflex v{APP_VERSION} ");
    let right_lead = " ";
    let right_suffix = " ─╮";

    // Record exact `[☰]` hitbox right after `"╭─ "`.
    let menu_x = area.x.saturating_add(left_prefix.width() as u16);
    let menu_w = menu_badge_text.width() as u16;
    if menu_x < area.x.saturating_add(area.width) {
        let clamped_w = menu_w.min(area.x.saturating_add(area.width).saturating_sub(menu_x));
        app.layout_rects.hamburger = Rect::new(menu_x, area.y, clamped_w, 1);
    }

    let mut flags = String::new();
    if app.diff_options.compare_mode == CompareMode::GitDiff {
        if app.diff_options.ignore_whitespace {
            flags.push_str(" │ -w");
        } else if app.diff_options.ignore_space_change {
            flags.push_str(" │ -b");
        }
        if app.diff_options.ignore_case {
            flags.push_str(" │ -i");
        }
    }
    if !app.sync_scroll {
        flags.push_str(" │ unlinked");
    }
    if app.soft_wrap {
        flags.push_str(" │ wrap");
    }
    if app.fold_unchanged {
        flags.push_str(" │ fold");
    }
    if !app.plugin_host.cached_statusline.is_empty() {
        for widget in &app.plugin_host.cached_statusline {
            flags.push_str(" │ ");
            flags.push_str(widget);
        }
    }

    let compare_label = match app.diff_options.compare_mode {
        CompareMode::GitDiff => app.diff_options.algorithm.label(),
        CompareMode::Literal => app.diff_options.compare_mode.label(),
    };
    let hunk_word = if app.diff_stats.hunks == 1 {
        "hunk"
    } else {
        "hunks"
    };
    let merge_conflicts = app.merge_conflicts.len();
    let center_summary = if app.layout_kind == LayoutKind::ThreeWay {
        let conf_str = if merge_conflicts == 0 {
            "✓ resolved".to_string()
        } else if merge_conflicts == 1 {
            "1 conflict".to_string()
        } else {
            format!("{merge_conflicts} conflicts")
        };
        format!(
            " {} │ {} │ {}{} ",
            app.layout_kind.label(),
            compare_label,
            conf_str,
            flags,
        )
    } else {
        format!(
            " {} │ {} │ {} {} (+{} -{}){} ",
            app.layout_kind.label(),
            compare_label,
            app.diff_stats.hunks,
            hunk_word,
            app.diff_stats.added,
            app.diff_stats.removed,
            flags,
        )
    };

    let total_w = area.width as usize;
    let left_w = left_prefix.width() + menu_badge_text.width() + brand_text.width();
    let right_w = right_lead.width() + mode_text.width() + right_suffix.width();
    let center_w = center_summary.width();

    let mut spans: Vec<Span<'static>> = Vec::with_capacity(14);
    spans.push(Span::styled(left_prefix, chrome_style));
    spans.push(Span::styled(menu_badge_text, menu_style));
    spans.push(Span::styled(
        brand_text,
        Style::default()
            .fg(theme.accents.brand.to_color())
            .bg(theme.surface.background.to_color())
            .add_modifier(Modifier::BOLD),
    ));

    if total_w >= left_w + center_w + right_w + 4 {
        let remaining = total_w - left_w - center_w - right_w;
        let left_fill = remaining / 2;
        let right_fill = remaining - left_fill;

        spans.push(Span::styled("─".repeat(left_fill), chrome_style));
        spans.push(Span::styled(
            format!(" {} ", app.layout_kind.label()),
            bg_style,
        ));
        spans.push(Span::styled("│", chrome_style));
        spans.push(Span::styled(
            format!(" {compare_label} "),
            Style::default()
                .fg(theme.surface.muted.to_color())
                .bg(theme.surface.background.to_color()),
        ));
        spans.push(Span::styled("│", chrome_style));
        if app.layout_kind == LayoutKind::ThreeWay {
            let (conf_label, conf_color) = if merge_conflicts == 0 {
                (
                    " ✓ resolved".to_string(),
                    theme.diff.gutter_added.to_color(),
                )
            } else if merge_conflicts == 1 {
                (
                    " 1 conflict".to_string(),
                    theme.diff.gutter_removed.to_color(),
                )
            } else {
                (
                    format!(" {merge_conflicts} conflicts"),
                    theme.diff.gutter_removed.to_color(),
                )
            };
            spans.push(Span::styled(
                conf_label,
                Style::default()
                    .fg(conf_color)
                    .bg(theme.surface.background.to_color())
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(format!("{flags} "), bg_style));
        } else {
            spans.push(Span::styled(
                format!(" {} {} (", app.diff_stats.hunks, hunk_word),
                bg_style,
            ));
            spans.push(Span::styled(
                format!("+{}", app.diff_stats.added),
                Style::default()
                    .fg(theme.diff.gutter_added.to_color())
                    .bg(theme.surface.background.to_color()),
            ));
            spans.push(Span::styled(" ", bg_style));
            spans.push(Span::styled(
                format!("-{}", app.diff_stats.removed),
                Style::default()
                    .fg(theme.diff.gutter_removed.to_color())
                    .bg(theme.surface.background.to_color()),
            ));
            spans.push(Span::styled(format!("){flags} "), bg_style));
        }
        spans.push(Span::styled("─".repeat(right_fill), chrome_style));
        spans.push(Span::styled(right_lead, bg_style));
        spans.push(Span::styled(mode_text, mode_style));
        spans.push(Span::styled(right_suffix, chrome_style));
    } else if total_w > left_w + right_w {
        let fill = total_w - left_w - right_w;
        spans.push(Span::styled("─".repeat(fill), chrome_style));
        spans.push(Span::styled(right_lead, bg_style));
        spans.push(Span::styled(mode_text, mode_style));
        spans.push(Span::styled(right_suffix, chrome_style));
    } else if total_w > left_w {
        spans.push(Span::styled("─".repeat(total_w - left_w), chrome_style));
    }

    let header = Paragraph::new(Line::from(spans)).style(bg_style);
    frame.render_widget(header, area);
}
