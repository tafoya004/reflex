use ratatui::{
    Frame,
    layout::{Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::AppState;
use crate::io::fs::fuzzy_match;
use crate::io::transform::{BuiltinTransform, TransformSpec, TransformTarget};
use crate::ui::modals::{centered_rect, truncate_to_width};

/// A single preset item in the floating Transform Pipeline modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformPreset {
    pub badge: &'static str,
    pub title: &'static str,
    pub spec: TransformSpec,
}

/// Interactive state for the floating Pane Transform Pipeline modal (`Ctrl+T` / `<Space> x`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformModalState {
    pub command_input: String,
    pub cursor: usize,
    pub target: TransformTarget,
    pub selected: usize,
    pub scroll: usize,
    pub presets: Vec<TransformPreset>,
    pub filtered: Vec<usize>,
    pub error: Option<String>,
}

impl Default for TransformModalState {
    fn default() -> Self {
        Self::new()
    }
}

impl TransformModalState {
    pub fn new() -> Self {
        let presets = default_presets();
        let filtered = (0..presets.len()).collect();
        Self {
            command_input: String::new(),
            cursor: 0,
            target: TransformTarget::ActivePane,
            selected: 0,
            scroll: 0,
            presets,
            filtered,
            error: None,
        }
    }

    pub fn push_char(&mut self, ch: char) {
        let idx = char_to_byte_idx(&self.command_input, self.cursor);
        self.command_input.insert(idx, ch);
        self.cursor += 1;
        self.error = None;
        self.apply_filter();
    }

    pub fn insert_str(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if clean.is_empty() {
            return;
        }
        let idx = char_to_byte_idx(&self.command_input, self.cursor);
        self.command_input.insert_str(idx, &clean);
        self.cursor += clean.chars().count();
        self.error = None;
        self.apply_filter();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = char_to_byte_idx(&self.command_input, self.cursor);
        let start = char_to_byte_idx(&self.command_input, self.cursor - 1);
        self.command_input.replace_range(start..end, "");
        self.cursor -= 1;
        self.error = None;
        self.apply_filter();
    }

    pub fn toggle_target(&mut self) {
        self.target = self.target.toggle();
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
    }

    pub fn select_index(&mut self, idx: usize) {
        if idx < self.filtered.len() {
            self.selected = idx;
        }
    }

    /// Resolves what transform should execute on `Enter`:
    /// - If a preset matches and input is empty (or user explicitly clicked a preset), runs the preset.
    /// - If the user typed a custom shell filter command (or `!cmd`), runs it as a shell pipeline.
    pub fn resolve_selected_spec(&self, prefer_preset: bool) -> Option<TransformSpec> {
        let trimmed = self.command_input.trim();
        if !prefer_preset && !trimmed.is_empty() {
            if let Some(shell) = trimmed.strip_prefix('!') {
                let c = shell.trim();
                if !c.is_empty() {
                    return Some(TransformSpec::Shell(c.to_string()));
                }
            }
            if self.filtered.is_empty() {
                return Some(TransformSpec::Shell(trimmed.to_string()));
            }
            // If input looks like a shell command (contains pipes/flags/dots like `jq .` or `sort -u`),
            // and doesn't exactly match a preset title, run it as a shell command!
            if trimmed.contains('|')
                || trimmed.contains(" -")
                || trimmed.contains(" .")
                || trimmed.contains('\'')
                || trimmed.contains('"')
            {
                return Some(TransformSpec::Shell(trimmed.to_string()));
            }
        }
        if let Some(&preset_idx) = self.filtered.get(self.selected)
            && let Some(preset) = self.presets.get(preset_idx)
        {
            return Some(preset.spec.clone());
        }
        if !trimmed.is_empty() {
            return Some(TransformSpec::Shell(trimmed.to_string()));
        }
        None
    }

    fn apply_filter(&mut self) {
        let q = self.command_input.trim();
        if q.is_empty() {
            self.filtered = (0..self.presets.len()).collect();
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let mut scored: Vec<(i32, usize)> = self
            .presets
            .iter()
            .enumerate()
            .filter_map(|(idx, p)| {
                let hay = format!("{} {} {}", p.badge, p.title, p.spec.display_name());
                fuzzy_match(q, &hay).map(|score| (score, idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        self.selected = 0;
        self.scroll = 0;
    }
}

fn default_presets() -> Vec<TransformPreset> {
    vec![
        TransformPreset {
            badge: "BuiltIn",
            title: "Format JSON (pretty, 2 spaces)",
            spec: TransformSpec::Builtin(BuiltinTransform::FormatJson),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Format JSON (sorted keys for clean diffs)",
            spec: TransformSpec::Builtin(BuiltinTransform::FormatJsonSorted),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Minify JSON",
            spec: TransformSpec::Builtin(BuiltinTransform::MinifyJson),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Strip ANSI Escape Codes",
            spec: TransformSpec::Builtin(BuiltinTransform::StripAnsi),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Sort Lines (A → Z)",
            spec: TransformSpec::Builtin(BuiltinTransform::SortLines),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Sort & Deduplicate Lines (sort -u)",
            spec: TransformSpec::Builtin(BuiltinTransform::SortUnique),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Trim Trailing Whitespace",
            spec: TransformSpec::Builtin(BuiltinTransform::TrimTrailingWhitespace),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Remove Blank Lines",
            spec: TransformSpec::Builtin(BuiltinTransform::RemoveBlankLines),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Reverse Line Order",
            spec: TransformSpec::Builtin(BuiltinTransform::ReverseLines),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Convert to UPPERCASE",
            spec: TransformSpec::Builtin(BuiltinTransform::Uppercase),
        },
        TransformPreset {
            badge: "BuiltIn",
            title: "Convert to lowercase",
            spec: TransformSpec::Builtin(BuiltinTransform::Lowercase),
        },
        TransformPreset {
            badge: "Shell",
            title: "jq -S .   (external jq sorted JSON)",
            spec: TransformSpec::Shell("jq -S .".to_string()),
        },
        TransformPreset {
            badge: "Shell",
            title: "jq .      (external jq format)",
            spec: TransformSpec::Shell("jq .".to_string()),
        },
        TransformPreset {
            badge: "Shell",
            title: "sort -u   (external Unix sort -u)",
            spec: TransformSpec::Shell("sort -u".to_string()),
        },
        TransformPreset {
            badge: "Shell",
            title: "column -t (align whitespace columns)",
            spec: TransformSpec::Shell("column -t".to_string()),
        },
    ]
}

/// Renders the floating Pane Transform Pipeline modal (`Ctrl+T` / `<Space> x`).
pub fn render(
    frame: &mut Frame,
    area: Rect,
    app: &mut AppState,
    state: &mut TransformModalState,
) {
    if area.width < 32 || area.height < 9 {
        return;
    }

    let modal_w = 74u16.min(area.width.saturating_sub(4));
    let modal_h = 19u16.min(area.height.saturating_sub(2));
    let rect = centered_rect(modal_w, modal_h, area);
    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let bg = theme.accents.menu_bg.to_color();
    let input_bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let accent = theme.borders.modal.to_color();
    let active_bg = theme.borders.active.to_color();
    let active_fg = theme.accents.mode_fg.to_color();
    let brand = theme.accents.brand.to_color();

    let target_desc = match state.target {
        TransformTarget::ActivePane => format!("Target: Active {}", app.active_pane.tag()),
        TransformTarget::BothPanes => "Target: Both Panes [A & B]".to_string(),
    };

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(app.border_style.modal_border_type())
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(bg).fg(fg))
        .title_top(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "Transform Pipeline",
                Style::default()
                    .fg(accent)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" │ {target_desc} "),
                Style::default()
                    .fg(brand)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .title_bottom(Line::from(Span::styled(
            " [Enter] Run  [Tab] Toggle Target  [↑↓] Preset  [Esc] Close ",
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 10 || inner.height < 4 {
        return;
    }

    let inner_w = inner.width as usize;
    let prefix = " | ";
    let field_w = inner_w.saturating_sub(prefix.width() + 1);
    let placeholder = if state.command_input.is_empty() {
        "Type filter or shell command (e.g. jq ., sort -u, sed ...) "
    } else {
        ""
    };
    let shown = if state.command_input.is_empty() {
        truncate_to_width(placeholder, field_w)
    } else {
        truncate_to_width(&state.command_input, field_w)
    };
    let q_pad = field_w.saturating_sub(shown.width());

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(inner.height as usize);
    lines.push(Line::from(vec![
        Span::styled(
            prefix,
            Style::default()
                .fg(brand)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{shown}{}", " ".repeat(q_pad)),
            Style::default()
                .fg(if state.command_input.is_empty() {
                    muted
                } else {
                    fg
                })
                .bg(input_bg),
        ),
    ]));
    lines.push(Line::from(Span::styled(
        "─".repeat(inner_w),
        Style::default().fg(theme.borders.inactive.to_color()).bg(bg),
    )));

    let list_rows = inner.height.saturating_sub(2) as usize;
    if state.selected < state.scroll {
        state.scroll = state.selected;
    } else if list_rows > 0 && state.selected >= state.scroll + list_rows {
        state.scroll = state.selected + 1 - list_rows;
    }

    if state.filtered.is_empty() {
        let run_hint = format!(
            "  Press Enter to pipe {} through shell: `{}`",
            state.target.label(),
            state.command_input.trim()
        );
        lines.push(Line::from(Span::styled(
            truncate_to_width(&run_hint, inner_w),
            Style::default()
                .fg(theme.diff.gutter_added.to_color())
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        )));
    } else {
        for (vis_idx, &preset_idx) in state
            .filtered
            .iter()
            .skip(state.scroll)
            .take(list_rows)
            .enumerate()
        {
            let filtered_idx = state.scroll + vis_idx;
            let preset = &state.presets[preset_idx];
            let is_sel = filtered_idx == state.selected;

            let row_bg = if is_sel { active_bg } else { bg };
            let row_fg = if is_sel { active_fg } else { fg };
            let badge_fg = if is_sel {
                active_fg
            } else if preset.badge == "Shell" {
                theme.accents.dirty.to_color()
            } else {
                brand
            };

            let pointer = if is_sel { "▸ " } else { "  " };
            let badge = format!("[{:^7}] ", preset.badge);
            let budget = inner_w.saturating_sub(pointer.width() + badge.width() + 1);
            let title = truncate_to_width(preset.title, budget);
            let pad = inner_w.saturating_sub(pointer.width() + badge.width() + title.width());

            let mut title_style = Style::default().fg(row_fg).bg(row_bg);
            if is_sel {
                title_style = title_style.add_modifier(Modifier::BOLD);
            }

            lines.push(Line::from(vec![
                Span::styled(pointer, title_style),
                Span::styled(
                    badge,
                    Style::default()
                        .fg(badge_fg)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(title, title_style),
                Span::styled(" ".repeat(pad), Style::default().bg(row_bg)),
            ]));

            let row_y = inner.y.saturating_add(2 + vis_idx as u16);
            if row_y < inner.y.saturating_add(inner.height) {
                app.layout_rects
                    .modal
                    .item_rects
                    .push((Rect::new(inner.x, row_y, inner.width, 1), filtered_idx));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), inner);

    let prefix_w = prefix.width();
    let before: String = state.command_input.chars().take(state.cursor).collect();
    let cx = inner
        .x
        .saturating_add((prefix_w + before.width()).min(inner_w.saturating_sub(1)) as u16);
    frame.set_cursor_position(TermPosition::new(cx, inner.y));
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}
