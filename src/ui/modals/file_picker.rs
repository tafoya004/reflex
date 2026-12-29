use std::path::PathBuf;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, PaneId};
use crate::io::fs::{self as io_fs, DirEntryItem, PreviewContent};
use crate::ui::modals::{centered_rect, truncate_to_width};

const PREVIEW_MAX_LINES: usize = 60;
const PREVIEW_MAX_BYTES: usize = 16 * 1024;

/// A selectable row inside the floating File Picker list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerRow {
    ParentDir(PathBuf),
    Entry(DirEntryItem),
}

impl PickerRow {
    pub fn path(&self) -> &PathBuf {
        match self {
            Self::ParentDir(p) => p,
            Self::Entry(item) => &item.path,
        }
    }

    pub fn is_dir(&self) -> bool {
        match self {
            Self::ParentDir(_) => true,
            Self::Entry(item) => item.is_dir,
        }
    }
}

/// Interactive state for the `yazi`-style floating File Picker (`Ctrl+O`).
#[derive(Debug, Clone)]
pub struct FilePickerState {
    pub target_pane: PaneId,
    pub current_dir: PathBuf,
    pub show_hidden: bool,
    pub query: String,
    pub all_entries: Vec<DirEntryItem>,
    pub rows: Vec<PickerRow>,
    pub selected: usize,
    pub scroll: usize,
    pub preview_path: Option<PathBuf>,
    pub preview: PreviewContent,
    pub error: Option<String>,
}

impl FilePickerState {
    pub fn open(target_pane: PaneId, start_dir: PathBuf) -> Self {
        let mut state = Self {
            target_pane,
            current_dir: start_dir,
            show_hidden: false,
            query: String::new(),
            all_entries: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: 0,
            preview_path: None,
            preview: PreviewContent::Empty,
            error: None,
        };
        state.reload_directory();
        state
    }

    pub fn reload_directory(&mut self) {
        match io_fs::list_directory(&self.current_dir, self.show_hidden) {
            Ok(entries) => {
                self.all_entries = entries;
                self.error = None;
            }
            Err(err) => {
                self.all_entries.clear();
                self.error = Some(err.to_string());
            }
        }
        self.rebuild_rows();
    }

    pub fn rebuild_rows(&mut self) {
        self.rows.clear();
        if self.query.trim().is_empty() {
            if let Some(parent) = self.current_dir.parent() {
                self.rows.push(PickerRow::ParentDir(parent.to_path_buf()));
            }
            for item in &self.all_entries {
                self.rows.push(PickerRow::Entry(item.clone()));
            }
        } else {
            let mut scored: Vec<(i32, &DirEntryItem)> = self
                .all_entries
                .iter()
                .filter_map(|item| {
                    io_fs::fuzzy_match(&self.query, &item.name).map(|score| (score, item))
                })
                .collect();
            scored.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then_with(|| b.1.is_dir.cmp(&a.1.is_dir))
                    .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
            });
            for (_, item) in scored {
                self.rows.push(PickerRow::Entry(item.clone()));
            }
        }

        if self.rows.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(self.rows.len() - 1);
        }
        self.refresh_preview();
    }

    pub fn refresh_preview(&mut self) {
        let next_path = self.rows.get(self.selected).map(|r| r.path().clone());
        if next_path == self.preview_path {
            return;
        }
        self.preview_path = next_path.clone();
        self.preview = match next_path {
            Some(path) => io_fs::read_preview(&path, PREVIEW_MAX_LINES, PREVIEW_MAX_BYTES),
            None => PreviewContent::Empty,
        };
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let max_idx = self.rows.len() - 1;
        let next = if delta < 0 {
            self.selected.saturating_sub(delta.unsigned_abs())
        } else {
            self.selected.saturating_add(delta as usize).min(max_idx)
        };
        if next != self.selected {
            self.selected = next;
            self.refresh_preview();
        }
    }

    pub fn select_index(&mut self, idx: usize) {
        if idx < self.rows.len() {
            self.selected = idx;
            self.refresh_preview();
        }
    }

    pub fn push_query_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.scroll = 0;
        self.rebuild_rows();
    }

    pub fn pop_query_or_go_parent(&mut self) {
        if self.query.pop().is_some() {
            self.selected = 0;
            self.scroll = 0;
            self.rebuild_rows();
        } else {
            self.go_parent();
        }
    }

    pub fn go_parent(&mut self) {
        if let Some(parent) = self.current_dir.parent().map(|p| p.to_path_buf()) {
            let prev_dir = self.current_dir.clone();
            self.current_dir = parent;
            self.query.clear();
            self.selected = 0;
            self.scroll = 0;
            self.reload_directory();
            // Highlight the directory we just came up from for smooth navigation.
            if let Some(idx) = self.rows.iter().position(|r| r.path() == &prev_dir) {
                self.selected = idx;
                self.refresh_preview();
            }
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.selected = 0;
        self.scroll = 0;
        self.reload_directory();
    }

    /// Activates the currently selected row: navigates into a directory or returns
    /// `Some(file_path)` when a file is chosen.
    pub fn activate_selected(&mut self) -> Option<PathBuf> {
        let row = self.rows.get(self.selected)?.clone();
        if row.is_dir() {
            self.current_dir = row.path().clone();
            self.query.clear();
            self.selected = 0;
            self.scroll = 0;
            self.reload_directory();
            None
        } else {
            Some(row.path().clone())
        }
    }
}

/// Renders the two-column floating `yazi`-style File Picker with fuzzy search & live preview.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &mut FilePickerState) {
    if area.width < 32 || area.height < 10 {
        return;
    }

    let modal_w = ((area.width as u32 * 82) / 100)
        .clamp(48, 108)
        .min(area.width.saturating_sub(4) as u32) as u16;
    let modal_h = ((area.height as u32 * 78) / 100)
        .clamp(12, 32)
        .min(area.height.saturating_sub(2) as u32) as u16;
    let rect = centered_rect(modal_w, modal_h, area);

    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let bg = theme.accents.menu_bg.to_color();
    let surface_bg = theme.surface.background.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let accent = theme.borders.modal.to_color();
    let active_bg = theme.borders.active.to_color();
    let active_fg = theme.accents.mode_fg.to_color();

    frame.render_widget(Clear, rect);
    let title = format!(" Open File → Pane {} ", state.target_pane.tag());
    let hidden_badge = if state.show_hidden { "Hidden: On" } else { "Hidden: Off" };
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
            format!(" [Enter] Open  [↑↓] Nav  [Alt+H] {hidden_badge}  [Esc] Close "),
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width < 12 || inner.height < 5 {
        return;
    }

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .split(inner);

    // Row 0: current directory breadcrumb + match count.
    let count_str = format!(" {} items ", state.rows.len());
    let dir_budget = sections[0]
        .width
        .saturating_sub(count_str.width() as u16 + 2) as usize;
    let dir_text = truncate_to_width(&state.current_dir.display().to_string(), dir_budget);
    let dir_pad = sections[0]
        .width
        .saturating_sub(dir_text.width() as u16 + count_str.width() as u16 + 1) as usize;
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                dir_text,
                Style::default()
                    .fg(theme.accents.brand.to_color())
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" ".repeat(dir_pad), Style::default().bg(bg)),
            Span::styled(count_str, Style::default().fg(muted).bg(bg)),
        ])),
        sections[0],
    );

    // Row 1: fuzzy filter input bar.
    let filter_prefix = " / ";
    let query_w = sections[1]
        .width
        .saturating_sub(filter_prefix.width() as u16 + 1) as usize;
    let shown_query = if state.query.is_empty() {
        truncate_to_width("Type to fuzzy filter...", query_w)
    } else {
        truncate_to_width(&state.query, query_w)
    };
    let query_style = if state.query.is_empty() {
        Style::default().fg(muted).bg(surface_bg)
    } else {
        Style::default().fg(fg).bg(surface_bg)
    };
    let q_pad = query_w.saturating_sub(shown_query.width());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                filter_prefix,
                Style::default()
                    .fg(accent)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{shown_query}{}", " ".repeat(q_pad)), query_style),
        ])),
        sections[1],
    );

    // Row 2: separator line.
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(sections[2].width as usize),
            Style::default().fg(theme.borders.inactive.to_color()).bg(bg),
        ))),
        sections[2],
    );

    // Body: left file list + divider + right live preview.
    let show_preview = sections[3].width >= 44;
    let (list_area, preview_area) = if show_preview {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(46),
                Constraint::Length(1),
                Constraint::Percentage(54),
            ])
            .split(sections[3]);
        // Vertical divider.
        let div_lines: Vec<Line<'static>> = (0..cols[1].height)
            .map(|_| {
                Line::from(Span::styled(
                    "│",
                    Style::default().fg(theme.borders.inactive.to_color()).bg(bg),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(div_lines), cols[1]);
        (cols[0], Some(cols[2]))
    } else {
        (sections[3], None)
    };

    // Keep selected entry scrolled into view.
    let visible_rows = list_area.height as usize;
    if visible_rows > 0 {
        if state.selected < state.scroll {
            state.scroll = state.selected;
        } else if state.selected >= state.scroll + visible_rows {
            state.scroll = state.selected + 1 - visible_rows;
        }
    }

    // Render left file list and record row hitboxes.
    let mut list_lines: Vec<Line<'static>> = Vec::with_capacity(visible_rows);
    if let Some(err) = &state.error {
        list_lines.push(Line::from(Span::styled(
            truncate_to_width(&format!(" ⚠ {err}"), list_area.width as usize),
            Style::default()
                .fg(theme.diff.gutter_removed.to_color())
                .bg(bg),
        )));
    } else if state.rows.is_empty() {
        list_lines.push(Line::from(Span::styled(
            " No matching files",
            Style::default().fg(muted).bg(bg),
        )));
    } else {
        for rel in 0..visible_rows {
            let idx = state.scroll + rel;
            let Some(row) = state.rows.get(idx) else {
                break;
            };
            let is_sel = idx == state.selected;
            let row_bg = if is_sel { active_bg } else { bg };
            let (icon, name, size_text, default_fg) = match row {
                PickerRow::ParentDir(_) => (
                    "↰ ",
                    "..".to_string(),
                    "dir".to_string(),
                    theme.borders.active.to_color(),
                ),
                PickerRow::Entry(item) if item.is_dir => (
                    "▸ ",
                    format!("{}/", item.name),
                    "dir".to_string(),
                    theme.borders.active.to_color(),
                ),
                PickerRow::Entry(item) => (
                    "  ",
                    item.name.clone(),
                    io_fs::format_size(item.size),
                    fg,
                ),
            };

            let row_fg = if is_sel { active_fg } else { default_fg };
            let size_fg = if is_sel { active_fg } else { muted };
            let name_budget = list_area
                .width
                .saturating_sub(icon.width() as u16 + size_text.width() as u16 + 3)
                as usize;
            let clipped_name = truncate_to_width(&name, name_budget);
            let pad = list_area.width.saturating_sub(
                icon.width() as u16 + clipped_name.width() as u16 + size_text.width() as u16 + 2,
            ) as usize;

            let mut name_style = Style::default().fg(row_fg).bg(row_bg);
            if is_sel || row.is_dir() {
                name_style = name_style.add_modifier(Modifier::BOLD);
            }
            let size_style = Style::default().fg(size_fg).bg(row_bg);

            list_lines.push(Line::from(vec![
                Span::styled(format!(" {icon}{clipped_name}"), name_style),
                Span::styled(" ".repeat(pad), name_style),
                Span::styled(format!("{size_text} "), size_style),
            ]));

            app.layout_rects.modal.item_rects.push((
                Rect::new(list_area.x, list_area.y.saturating_add(rel as u16), list_area.width, 1),
                idx,
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(list_lines).style(Style::default().bg(bg)),
        list_area,
    );

    // Render right live preview pane.
    if let Some(p_area) = preview_area {
        let p_w = p_area.width.saturating_sub(2) as usize;
        let p_h = p_area.height as usize;
        let mut p_lines: Vec<Line<'static>> = Vec::with_capacity(p_h);

        match &state.preview {
            PreviewContent::Text { lines, truncated } => {
                for (i, line) in lines.iter().take(p_h.saturating_sub(if *truncated { 1 } else { 0 })).enumerate() {
                    let num = format!("{:>3} ", i + 1);
                    let content = truncate_to_width(line, p_w.saturating_sub(num.len()));
                    p_lines.push(Line::from(vec![
                        Span::raw(" "),
                        Span::styled(num, Style::default().fg(theme.surface.gutter_fg.to_color()).bg(surface_bg)),
                        Span::styled(content, Style::default().fg(fg).bg(surface_bg)),
                    ]));
                }
                if *truncated && p_lines.len() < p_h {
                    p_lines.push(Line::from(Span::styled(
                        "  … preview truncated …",
                        Style::default().fg(muted).bg(surface_bg),
                    )));
                }
            }
            PreviewContent::Directory { entries, truncated } => {
                p_lines.push(Line::from(Span::styled(
                    " Directory contents:",
                    Style::default()
                        .fg(theme.accents.brand.to_color())
                        .bg(surface_bg)
                        .add_modifier(Modifier::BOLD),
                )));
                for entry in entries.iter().take(p_h.saturating_sub(2)) {
                    let is_dir = entry.ends_with('/');
                    let style = if is_dir {
                        Style::default().fg(theme.borders.active.to_color()).bg(surface_bg)
                    } else {
                        Style::default().fg(fg).bg(surface_bg)
                    };
                    p_lines.push(Line::from(Span::styled(
                        format!("  {}", truncate_to_width(entry, p_w.saturating_sub(2))),
                        style,
                    )));
                }
                if *truncated && p_lines.len() < p_h {
                    p_lines.push(Line::from(Span::styled(
                        "  … more entries …",
                        Style::default().fg(muted).bg(surface_bg),
                    )));
                }
            }
            PreviewContent::Binary { size } => {
                p_lines.push(Line::from(Span::styled(
                    format!(" Binary file ({})", io_fs::format_size(*size)),
                    Style::default().fg(theme.accents.dirty.to_color()).bg(surface_bg),
                )));
            }
            PreviewContent::Empty => {
                p_lines.push(Line::from(Span::styled(
                    " (empty)",
                    Style::default().fg(muted).bg(surface_bg),
                )));
            }
            PreviewContent::Error(err) => {
                p_lines.push(Line::from(Span::styled(
                    format!(" {}", truncate_to_width(err, p_w)),
                    Style::default().fg(theme.diff.gutter_removed.to_color()).bg(surface_bg),
                )));
            }
        }

        frame.render_widget(
            Paragraph::new(p_lines).style(Style::default().bg(surface_bg)),
            p_area,
        );
    }

    // Place terminal cursor at the end of the fuzzy filter input.
    let cx = sections[1]
        .x
        .saturating_add(filter_prefix.width() as u16)
        .saturating_add(state.query.width().min(query_w.saturating_sub(1)) as u16);
    frame.set_cursor_position(TermPosition::new(cx, sections[1].y));
}
