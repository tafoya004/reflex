pub mod confirm;
pub mod file_picker;
pub mod help;
pub mod menu;
pub mod palette;
pub mod save_as;
pub mod transform;

use std::time::{Duration, Instant};

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::AppState;

pub use confirm::{ConfirmChoice, ConfirmKind, ConfirmState};
pub use file_picker::FilePickerState;
pub use help::HelpState;
pub use menu::{MenuItem, MenuState};
pub use palette::PaletteState;
pub use save_as::{SaveAsState, SaveAsTarget};
pub use transform::TransformModalState;

/// Currently active floating overlay modal (if any).
#[derive(Debug, Clone, Default)]
pub enum ActiveModal {
    #[default]
    None,
    Menu(MenuState),
    FilePicker(FilePickerState),
    SaveAs(SaveAsState),
    Confirm(ConfirmState),
    Palette(PaletteState),
    Help(HelpState),
    Transform(TransformModalState),
}

impl ActiveModal {
    pub fn is_open(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn is_menu(&self) -> bool {
        matches!(self, Self::Menu(_))
    }
}

/// Visual severity for non-intrusive bottom-right toast notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ToastKind {
    Success,
    Info,
    Warning,
    Error,
}

/// Auto-expiring floating status notification rendered above the bottom-right footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
    pub created_at: Instant,
    pub duration: Duration,
}

impl Toast {
    pub fn new(message: impl Into<String>, kind: ToastKind) -> Self {
        let duration = match kind {
            ToastKind::Error | ToastKind::Warning => Duration::from_secs(4),
            ToastKind::Success | ToastKind::Info => Duration::from_secs(3),
        };
        Self {
            message: message.into(),
            kind,
            created_at: Instant::now(),
            duration,
        }
    }

    pub fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= self.duration
    }
}

/// Recorded mouse hitboxes for whichever modal is currently rendered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModalHitboxes {
    pub modal_rect: Rect,
    pub item_rects: Vec<(Rect, usize)>,
}

impl ModalHitboxes {
    pub fn clear(&mut self) {
        self.modal_rect = Rect::default();
        self.item_rects.clear();
    }

    pub fn hit_item(&self, col: u16, row: u16) -> Option<usize> {
        self.item_rects.iter().find_map(|&(rect, idx)| {
            crate::app::LayoutRects::contains(rect, col, row).then_some(idx)
        })
    }
}

/// Renders the active floating modal (if any) and bottom-right toast overlay.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState) {
    app.layout_rects.modal.clear();

    match app.active_modal.clone() {
        ActiveModal::None => {}
        ActiveModal::Menu(state) => menu::render(frame, area, app, &state),
        ActiveModal::SaveAs(state) => save_as::render(frame, area, app, &state),
        ActiveModal::FilePicker(mut state) => {
            file_picker::render(frame, area, app, &mut state);
            if let ActiveModal::FilePicker(ref mut live) = app.active_modal {
                live.scroll = state.scroll;
            }
        }
        ActiveModal::Confirm(state) => confirm::render(frame, area, app, &state),
        ActiveModal::Palette(mut state) => {
            palette::render(frame, area, app, &mut state);
            if let ActiveModal::Palette(ref mut live) = app.active_modal {
                live.scroll = state.scroll;
            }
        }
        ActiveModal::Help(mut state) => {
            help::render(frame, area, app, &mut state);
            if let ActiveModal::Help(ref mut live) = app.active_modal {
                live.scroll = state.scroll;
            }
        }
        ActiveModal::Transform(mut state) => {
            transform::render(frame, area, app, &mut state);
            if let ActiveModal::Transform(ref mut live) = app.active_modal {
                live.scroll = state.scroll;
            }
        }
    }

    render_toast(frame, area, app);
}

/// Renders a sleek `yazi`-style toast badge in the bottom-right corner above the footer.
pub fn render_toast(frame: &mut Frame, area: Rect, app: &AppState) {
    let Some(toast) = app.toast.as_ref() else {
        return;
    };
    if toast.is_expired() || area.width < 12 || area.height < 5 {
        return;
    }

    let theme = &app.theme;
    let (icon, accent) = match toast.kind {
        ToastKind::Success => ("✓", theme.diff.gutter_added.to_color()),
        ToastKind::Info => ("ℹ", theme.borders.active.to_color()),
        ToastKind::Warning => ("⚠", theme.accents.dirty.to_color()),
        ToastKind::Error => ("✗", theme.diff.gutter_removed.to_color()),
    };

    let max_width = area.width.saturating_sub(4).min(64);
    let inner_max = max_width.saturating_sub(4) as usize;
    let text = truncate_to_width(&format!("{icon} {}", toast.message), inner_max);
    let box_w = (text.width() as u16).saturating_add(4).min(max_width).max(8);
    let box_h = 3u16;

    let x = area.x.saturating_add(area.width).saturating_sub(box_w + 1);
    let y = area
        .y
        .saturating_add(area.height)
        .saturating_sub(box_h + 1);
    let rect = Rect::new(x, y, box_w, box_h);

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .style(
            Style::default()
                .bg(theme.accents.menu_bg.to_color())
                .fg(theme.surface.foreground.to_color()),
        );
    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            text,
            Style::default()
                .fg(accent)
                .bg(theme.accents.menu_bg.to_color())
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(line), inner);
}

/// Computes a centered rectangle clamped safely within `area`.
pub fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let w = width.min(area.width.saturating_sub(2)).max(1);
    let h = height.min(area.height.saturating_sub(2)).max(1);
    let x = area.x.saturating_add(area.width.saturating_sub(w) / 2);
    let y = area.y.saturating_add(area.height.saturating_sub(h) / 2);
    Rect::new(x, y, w, h)
}

/// Truncates a string cleanly on char boundaries to fit within `max_width` display cells.
pub fn truncate_to_width(s: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if s.width() <= max_width {
        return s.to_string();
    }
    let ellipsis = "…";
    let budget = max_width.saturating_sub(ellipsis.width());
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let cw = ch.encode_utf8(&mut buf).width();
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push_str(ellipsis);
    out
}
