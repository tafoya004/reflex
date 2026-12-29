use std::path::PathBuf;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, PaneId};
use crate::ui::modals::{centered_rect, truncate_to_width};

/// Identifies which confirmation workflow is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmKind {
    QuitDirty,
    OverwriteFile {
        pane: PaneId,
        path: PathBuf,
        then_quit: bool,
    },
    OverwritePatch {
        path: PathBuf,
    },
    ExternalChange {
        pane: PaneId,
        path: PathBuf,
        then_quit: bool,
    },
}

/// Concrete outcome chosen by the user in a confirmation modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmChoice {
    SaveAndQuit,
    DiscardAndQuit,
    Overwrite,
    Reload,
    Cancel,
}

/// Single interactive button rendered inside `ConfirmState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmButton {
    pub label: String,
    pub shortcut: char,
    pub choice: ConfirmChoice,
}

/// Floating confirmation dialog supporting keyboard selection, single-key mnemonics,
/// and mouse clicks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmState {
    pub kind: ConfirmKind,
    pub title: String,
    pub message: Vec<String>,
    pub buttons: Vec<ConfirmButton>,
    pub selected: usize,
}

impl ConfirmState {
    pub fn quit_dirty(dirty_panes: &[String]) -> Self {
        let names = if dirty_panes.is_empty() {
            "One or more buffers have unsaved changes.".to_string()
        } else {
            format!("Unsaved changes in: {}", dirty_panes.join(", "))
        };
        Self {
            kind: ConfirmKind::QuitDirty,
            title: " Unsaved Changes ".to_string(),
            message: vec![
                names,
                "Save changes before quitting?".to_string(),
            ],
            buttons: vec![
                ConfirmButton {
                    label: "Save".to_string(),
                    shortcut: 's',
                    choice: ConfirmChoice::SaveAndQuit,
                },
                ConfirmButton {
                    label: "Discard".to_string(),
                    shortcut: 'd',
                    choice: ConfirmChoice::DiscardAndQuit,
                },
                ConfirmButton {
                    label: "Cancel".to_string(),
                    shortcut: 'c',
                    choice: ConfirmChoice::Cancel,
                },
            ],
            selected: 0,
        }
    }

    pub fn overwrite_file(pane: PaneId, path: PathBuf, then_quit: bool) -> Self {
        let display = path.display().to_string();
        Self {
            kind: ConfirmKind::OverwriteFile {
                pane,
                path,
                then_quit,
            },
            title: " Overwrite Existing File? ".to_string(),
            message: vec![
                "Target file already exists:".to_string(),
                display,
            ],
            buttons: vec![
                ConfirmButton {
                    label: "Overwrite".to_string(),
                    shortcut: 'o',
                    choice: ConfirmChoice::Overwrite,
                },
                ConfirmButton {
                    label: "Cancel".to_string(),
                    shortcut: 'c',
                    choice: ConfirmChoice::Cancel,
                },
            ],
            selected: 1, // Default to Cancel for safety.
        }
    }

    pub fn overwrite_patch(path: PathBuf) -> Self {
        let display = path.display().to_string();
        Self {
            kind: ConfirmKind::OverwritePatch { path },
            title: " Overwrite Existing Patch? ".to_string(),
            message: vec!["Target patch file already exists:".to_string(), display],
            buttons: vec![
                ConfirmButton {
                    label: "Overwrite".to_string(),
                    shortcut: 'o',
                    choice: ConfirmChoice::Overwrite,
                },
                ConfirmButton {
                    label: "Cancel".to_string(),
                    shortcut: 'c',
                    choice: ConfirmChoice::Cancel,
                },
            ],
            selected: 1,
        }
    }

    pub fn external_change(pane: PaneId, path: PathBuf, then_quit: bool) -> Self {
        let display = path.display().to_string();
        Self {
            kind: ConfirmKind::ExternalChange {
                pane,
                path,
                then_quit,
            },
            title: " File Changed on Disk ".to_string(),
            message: vec![
                format!("{} was modified externally:", display),
                "Overwrite disk copy or reload from disk?".to_string(),
            ],
            buttons: vec![
                ConfirmButton {
                    label: "Overwrite".to_string(),
                    shortcut: 'o',
                    choice: ConfirmChoice::Overwrite,
                },
                ConfirmButton {
                    label: "Reload".to_string(),
                    shortcut: 'r',
                    choice: ConfirmChoice::Reload,
                },
                ConfirmButton {
                    label: "Cancel".to_string(),
                    shortcut: 'c',
                    choice: ConfirmChoice::Cancel,
                },
            ],
            selected: 2, // Default to Cancel for safety.
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.buttons.len();
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
    }

    pub fn selected_choice(&self) -> ConfirmChoice {
        self.buttons
            .get(self.selected)
            .map(|b| b.choice)
            .unwrap_or(ConfirmChoice::Cancel)
    }

    pub fn choice_for_shortcut(&self, ch: char) -> Option<ConfirmChoice> {
        let lower = ch.to_ascii_lowercase();
        self.buttons
            .iter()
            .find(|b| b.shortcut == lower)
            .map(|b| b.choice)
    }
}

/// Renders the centered confirmation dialog with clickable action buttons.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &ConfirmState) {
    if area.width < 24 || area.height < 7 {
        return;
    }

    let modal_w = 58u16.min(area.width.saturating_sub(4));
    let modal_h = (state.message.len() as u16 + 6).min(area.height.saturating_sub(2));
    let rect = centered_rect(modal_w, modal_h, area);

    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let bg = theme.accents.menu_bg.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let warn = theme.accents.dirty.to_color();
    let active_bg = theme.borders.active.to_color();
    let active_fg = theme.accents.mode_fg.to_color();

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(warn))
        .style(Style::default().bg(bg).fg(fg))
        .title_top(Line::from(Span::styled(
            state.title.clone(),
            Style::default()
                .fg(warn)
                .bg(bg)
                .add_modifier(Modifier::BOLD),
        )))
        .title_bottom(Line::from(Span::styled(
            " [←/→/Tab] Select  [Enter] Confirm  [Esc] Cancel ",
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width < 8 || inner.height < 3 {
        return;
    }

    let max_w = inner.width.saturating_sub(2) as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    for msg in &state.message {
        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(truncate_to_width(msg, max_w), Style::default().fg(fg).bg(bg)),
        ]));
    }
    lines.push(Line::from(""));

    // Build centered button bar and record exact hitboxes.
    let btn_y = inner.y.saturating_add(lines.len() as u16);
    let rendered_labels: Vec<String> = state
        .buttons
        .iter()
        .map(|b| format!(" [{}] {} ", b.shortcut.to_ascii_uppercase(), b.label))
        .collect();
    let gap = 2usize;
    let total_btn_w: usize = rendered_labels.iter().map(|s| s.width()).sum::<usize>()
        + gap * state.buttons.len().saturating_sub(1);
    let start_pad = (inner.width as usize).saturating_sub(total_btn_w) / 2;

    let mut btn_spans: Vec<Span<'static>> = Vec::new();
    if start_pad > 0 {
        btn_spans.push(Span::styled(" ".repeat(start_pad), Style::default().bg(bg)));
    }

    let mut cursor_x = inner.x.saturating_add(start_pad as u16);
    for (idx, (btn, label)) in state.buttons.iter().zip(rendered_labels.iter()).enumerate() {
        if idx > 0 {
            btn_spans.push(Span::styled(" ".repeat(gap), Style::default().bg(bg)));
            cursor_x = cursor_x.saturating_add(gap as u16);
        }
        let is_sel = idx == state.selected;
        let style = if is_sel {
            let sel_bg = match btn.choice {
                ConfirmChoice::DiscardAndQuit | ConfirmChoice::Overwrite => {
                    theme.diff.gutter_removed.to_color()
                }
                ConfirmChoice::SaveAndQuit | ConfirmChoice::Reload => {
                    theme.diff.gutter_added.to_color()
                }
                ConfirmChoice::Cancel => active_bg,
            };
            Style::default()
                .fg(active_fg)
                .bg(sel_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(fg)
                .bg(theme.surface.background.to_color())
        };

        let w = label.width() as u16;
        btn_spans.push(Span::styled(label.clone(), style));
        if btn_y < inner.y.saturating_add(inner.height) {
            app.layout_rects
                .modal
                .item_rects
                .push((Rect::new(cursor_x, btn_y, w, 1), idx));
        }
        cursor_x = cursor_x.saturating_add(w);
    }

    lines.push(Line::from(btn_spans));
    frame.render_widget(Paragraph::new(lines).style(Style::default().bg(bg)), inner);
}
