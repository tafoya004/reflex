use std::path::PathBuf;

use ratatui::{
    Frame,
    layout::{Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, PaneId};
use crate::io::fs as io_fs;
use crate::ui::modals::{centered_rect, truncate_to_width};

/// What the floating Save As modal is saving: a split pane buffer or a unified `.patch` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveAsTarget {
    Pane(PaneId),
    Patch,
}

/// State for the floating Save As path prompt with tab-completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveAsState {
    pub pane: PaneId,
    pub target: SaveAsTarget,
    pub base_dir: PathBuf,
    pub input: String,
    pub cursor: usize,
    pub candidates: Vec<String>,
    pub then_quit: bool,
    pub error: Option<String>,
}

impl SaveAsState {
    pub fn new(pane: PaneId, base_dir: PathBuf, initial_input: String, then_quit: bool) -> Self {
        let cursor = initial_input.chars().count();
        Self {
            pane,
            target: SaveAsTarget::Pane(pane),
            base_dir,
            input: initial_input,
            cursor,
            candidates: Vec::new(),
            then_quit,
            error: None,
        }
    }

    pub fn new_patch(base_dir: PathBuf, initial_input: String) -> Self {
        let cursor = initial_input.chars().count();
        Self {
            pane: PaneId::Left,
            target: SaveAsTarget::Patch,
            base_dir,
            input: initial_input,
            cursor,
            candidates: Vec::new(),
            then_quit: false,
            error: None,
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        let idx = char_to_byte_idx(&self.input, self.cursor);
        self.input.insert(idx, ch);
        self.cursor += 1;
        self.error = None;
        self.candidates.clear();
    }

    pub fn insert_str(&mut self, text: &str) {
        let sanitized: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if sanitized.is_empty() {
            return;
        }
        let idx = char_to_byte_idx(&self.input, self.cursor);
        self.input.insert_str(idx, &sanitized);
        self.cursor += sanitized.chars().count();
        self.error = None;
        self.candidates.clear();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = char_to_byte_idx(&self.input, self.cursor);
        let start = char_to_byte_idx(&self.input, self.cursor - 1);
        self.input.replace_range(start..end, "");
        self.cursor -= 1;
        self.error = None;
        self.candidates.clear();
    }

    pub fn delete(&mut self) {
        let len = self.input.chars().count();
        if self.cursor >= len {
            return;
        }
        let start = char_to_byte_idx(&self.input, self.cursor);
        let end = char_to_byte_idx(&self.input, self.cursor + 1);
        self.input.replace_range(start..end, "");
        self.error = None;
        self.candidates.clear();
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let max_pos = self.input.chars().count();
        self.cursor = (self.cursor + 1).min(max_pos);
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.input.chars().count();
    }

    /// Runs path tab-completion relative to `base_dir`, updating `input` and `candidates`.
    pub fn tab_complete(&mut self) {
        let completion = io_fs::complete_path(&self.input, &self.base_dir);
        self.input = completion.completed;
        self.cursor = self.input.chars().count();
        self.candidates = completion.candidates;
        self.error = None;
    }

    /// Resolves the typed path against `base_dir`. Returns `None` if input is empty or a directory.
    pub fn validate_and_resolve(&mut self) -> Option<PathBuf> {
        let trimmed = self.input.trim();
        if trimmed.is_empty() {
            self.error = Some("Please enter a file path".to_string());
            return None;
        }
        if trimmed.ends_with('/') {
            self.error = Some("Path points to a directory; include a filename".to_string());
            return None;
        }
        let resolved = io_fs::resolve_path(trimmed, &self.base_dir);
        if resolved.is_dir() {
            self.error = Some("Target path is an existing directory".to_string());
            return None;
        }
        self.error = None;
        Some(resolved)
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

/// Renders the centered floating Save As modal with path input and completion list.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &SaveAsState) {
    if area.width < 24 || area.height < 7 {
        return;
    }

    let extra_rows = if !state.candidates.is_empty() {
        state.candidates.len().min(5) as u16 + 1
    } else if state.error.is_some() {
        1
    } else {
        0
    };
    let modal_w = 66u16.min(area.width.saturating_sub(4));
    let modal_h = (7u16 + extra_rows).min(area.height.saturating_sub(2));
    let rect = centered_rect(modal_w, modal_h, area);

    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let bg = theme.accents.menu_bg.to_color();
    let input_bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let accent = theme.borders.modal.to_color();

    frame.render_widget(Clear, rect);
    let title = match state.target {
        SaveAsTarget::Pane(pane) => format!(" Save Pane {} As... ", pane.tag()),
        SaveAsTarget::Patch => " Export Unified Git Patch (.patch)... ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(bg).fg(fg))
        .title_top(Line::from(Span::styled(
            title,
            Style::default()
                .fg(accent)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        )))
        .title_bottom(Line::from(Span::styled(
            " [Enter] Save  [Tab] Complete  [Esc] Cancel ",
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width < 6 || inner.height < 3 {
        return;
    }

    let max_w = inner.width.saturating_sub(2) as usize;
    let dir_label = truncate_to_width(
        &format!("Dir: {}", state.base_dir.display()),
        max_w,
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(Line::from(vec![
        Span::raw(" "),
        Span::styled(dir_label, Style::default().fg(muted).bg(bg)),
    ]));
    lines.push(Line::from(""));

    // Input field row (at inner.y + 2).
    let prefix = " Path: ";
    let field_w = inner
        .width
        .saturating_sub(prefix.width() as u16 + 1) as usize;
    let before_cursor: String = state.input.chars().take(state.cursor).collect();
    let cursor_vcol = before_cursor.width();
    let scroll_x = if field_w > 1 && cursor_vcol >= field_w {
        cursor_vcol + 1 - field_w
    } else {
        0
    };
    let visible_input = slice_visible(&state.input, scroll_x, field_w);
    let pad = field_w.saturating_sub(visible_input.width());

    lines.push(Line::from(vec![
        Span::styled(
            prefix,
            Style::default()
                .fg(theme.accents.brand.to_color())
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("{visible_input}{}", " ".repeat(pad)),
            Style::default().fg(fg).bg(input_bg),
        ),
    ]));

    if let Some(err) = &state.error {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate_to_width(&format!("⚠ {err}"), max_w),
                Style::default()
                    .fg(theme.diff.gutter_removed.to_color())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    } else if !state.candidates.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!("Matches ({}):", state.candidates.len()),
                Style::default().fg(muted).bg(bg),
            ),
        ]));
        for cand in state.candidates.iter().take(5) {
            lines.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(
                    truncate_to_width(cand, max_w.saturating_sub(3)),
                    Style::default().fg(theme.borders.active.to_color()).bg(bg),
                ),
            ]));
        }
    }

    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), inner);

    // Place terminal cursor inside the path input field.
    let cx = inner
        .x
        .saturating_add(prefix.width() as u16)
        .saturating_add(cursor_vcol.saturating_sub(scroll_x) as u16)
        .min(inner.x.saturating_add(inner.width.saturating_sub(1)));
    let cy = inner.y.saturating_add(2);
    if cy < inner.y.saturating_add(inner.height) {
        frame.set_cursor_position(TermPosition::new(cx, cy));
    }
}

fn slice_visible(s: &str, scroll_x: usize, width: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut taken = 0usize;
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let cw = ch.encode_utf8(&mut buf).width().max(1);
        if col + cw <= scroll_x {
            col += cw;
            continue;
        }
        if taken + cw > width {
            break;
        }
        out.push(ch);
        col += cw;
        taken += cw;
    }
    out
}
