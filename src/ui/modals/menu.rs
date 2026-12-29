use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use crate::app::{AppState, EditorModeKind};
use crate::diff::CompareMode;

/// Selectable entries inside the `[☰]` Hamburger Quick Menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    EditorMode,
    CompareMode,
    DiffView,
    DiffStyle,
    IgnoreWhitespace,
    SyncScroll,
    SoftWrap,
    FoldUnchanged,
    SyntaxHighlight,
    Theme,
    OpenFile,
    SavePane,
    SavePaneAs,
    ExportPatch,
    TransformPane,
    CopyPane,
    PasteReplacePane,
    SwapPanes,
    SaveConfig,
    CommandPalette,
    Help,
    Quit,
}

impl MenuItem {
    pub const ALL: &'static [MenuItem] = &[
        MenuItem::EditorMode,
        MenuItem::CompareMode,
        MenuItem::DiffView,
        MenuItem::DiffStyle,
        MenuItem::IgnoreWhitespace,
        MenuItem::SyncScroll,
        MenuItem::SoftWrap,
        MenuItem::FoldUnchanged,
        MenuItem::SyntaxHighlight,
        MenuItem::Theme,
        MenuItem::OpenFile,
        MenuItem::SavePane,
        MenuItem::SavePaneAs,
        MenuItem::ExportPatch,
        MenuItem::TransformPane,
        MenuItem::CopyPane,
        MenuItem::PasteReplacePane,
        MenuItem::SwapPanes,
        MenuItem::SaveConfig,
        MenuItem::CommandPalette,
        MenuItem::Help,
        MenuItem::Quit,
    ];

    /// Number of live toggle items before the visual separator line.
    pub const SEPARATOR_AFTER_IDX: usize = 9;

    /// Returns `true` if activating this item toggles a live setting (keeping the menu open).
    pub const fn is_toggle(self) -> bool {
        matches!(
            self,
            Self::EditorMode
                | Self::CompareMode
                | Self::DiffView
                | Self::DiffStyle
                | Self::IgnoreWhitespace
                | Self::SyncScroll
                | Self::SoftWrap
                | Self::FoldUnchanged
                | Self::SyntaxHighlight
                | Self::Theme
        )
    }
}

/// Interactive selection state for the `[☰]` Hamburger Quick Menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MenuState {
    pub selected: usize,
}

impl MenuState {
    pub fn move_selection(&mut self, delta: isize) {
        let len = MenuItem::ALL.len();
        if len == 0 {
            return;
        }
        let cur = self.selected as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
    }

    pub fn selected_item(&self) -> MenuItem {
        MenuItem::ALL
            .get(self.selected)
            .copied()
            .unwrap_or(MenuItem::EditorMode)
    }
}

/// Renders the `yazi`-style dropdown Hamburger Quick Menu anchored beneath `[☰]`.
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &MenuState) {
    if area.width < 20 || area.height < 6 {
        return;
    }

    let menu_w = 42u16.min(area.width.saturating_sub(2));
    // Rows: all items + 1 separator + 2 borders.
    let desired_h = (MenuItem::ALL.len() + 1 + 2) as u16;
    let menu_h = desired_h.min(area.height.saturating_sub(2));
    let x = area.x.saturating_add(1);
    let y = area.y.saturating_add(1);
    let rect = Rect::new(x, y, menu_w, menu_h);

    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let menu_bg = theme.accents.menu_bg.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let active_bg = theme.borders.active.to_color();
    let active_fg = theme.accents.mode_fg.to_color();
    let accent = theme.borders.modal.to_color();

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(app.border_style.modal_border_type())
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(menu_bg).fg(fg))
        .title_top(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "☰ Menu",
                Style::default()
                    .fg(accent)
                    .bg(menu_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
        .title_bottom(Line::from(Span::styled(
            " [↑↓] Nav [Enter] Act [s] Save ",
            Style::default().fg(muted).bg(menu_bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let inner_w = inner.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(MenuItem::ALL.len() + 1);
    let mut row_y = inner.y;

    for (idx, &item) in MenuItem::ALL.iter().enumerate() {
        if row_y >= inner.y.saturating_add(inner.height) {
            break;
        }

        let is_selected = idx == state.selected;
        let (label, value) = format_menu_item(app, item);
        let pointer = if is_selected { "▸ " } else { "  " };

        let row_bg = if is_selected { active_bg } else { menu_bg };
        let label_fg = if is_selected { active_fg } else { fg };
        let value_fg = if is_selected {
            active_fg
        } else if item.is_toggle() {
            theme.accents.brand.to_color()
        } else {
            muted
        };

        let left_text = format!("{pointer}{label}");
        let pad = inner_w.saturating_sub(left_text.chars().count() + value.chars().count() + 1);

        let mut row_style = Style::default().fg(label_fg).bg(row_bg);
        if is_selected {
            row_style = row_style.add_modifier(Modifier::BOLD);
        }
        let mut val_style = Style::default().fg(value_fg).bg(row_bg);
        if is_selected
            || matches!(
                item,
                MenuItem::EditorMode | MenuItem::CompareMode | MenuItem::Theme
            )
        {
            val_style = val_style.add_modifier(Modifier::BOLD);
        }

        lines.push(Line::from(vec![
            Span::styled(left_text, row_style),
            Span::styled(" ".repeat(pad), row_style),
            Span::styled(value, val_style),
            Span::styled(" ", row_style),
        ]));

        app.layout_rects
            .modal
            .item_rects
            .push((Rect::new(inner.x, row_y, inner.width, 1), idx));
        row_y = row_y.saturating_add(1);

        if idx == MenuItem::SEPARATOR_AFTER_IDX && row_y < inner.y.saturating_add(inner.height) {
            lines.push(Line::from(Span::styled(
                "─".repeat(inner_w),
                Style::default()
                    .fg(theme.borders.inactive.to_color())
                    .bg(menu_bg),
            )));
            row_y = row_y.saturating_add(1);
        }
    }

    frame.render_widget(
        Paragraph::new(lines).style(Style::default().bg(menu_bg)),
        inner,
    );
}

fn format_menu_item(app: &AppState, item: MenuItem) -> (&'static str, String) {
    match item {
        MenuItem::EditorMode => {
            let val = match app.editor_mode.kind() {
                EditorModeKind::Vim => "[Vim] / Std",
                EditorModeKind::Standard => "Vim / [Std]",
            };
            ("Editor Mode:", val.to_string())
        }
        MenuItem::CompareMode => {
            let val = match app.diff_options.compare_mode {
                CompareMode::GitDiff => "[Git Diff] / Literal",
                CompareMode::Literal => "Git Diff / [Literal]",
            };
            ("Compare Mode:", val.to_string())
        }
        MenuItem::DiffView => ("Diff View:", app.layout_kind.label().to_string()),
        MenuItem::DiffStyle => {
            let val = if app.diff_options.paired_modified {
                "Git Paired (~)"
            } else {
                "Strict (-/+)"
            };
            ("Diff Style:", val.to_string())
        }
        MenuItem::IgnoreWhitespace => (
            "Ignore Space:",
            checkbox(app.diff_options.ignore_whitespace),
        ),
        MenuItem::SyncScroll => ("Sync Scroll:", checkbox(app.sync_scroll)),
        MenuItem::SoftWrap => ("Soft Wrap:", checkbox(app.soft_wrap)),
        MenuItem::FoldUnchanged => ("Fold Unchanged:", checkbox(app.fold_unchanged)),
        MenuItem::SyntaxHighlight => ("Syntax Color:", checkbox(app.syntax_highlight)),
        MenuItem::Theme => ("Theme:", app.theme.name.clone()),
        MenuItem::OpenFile => ("Open File...", "Ctrl+O".to_string()),
        MenuItem::SavePane => ("Save Pane", "Ctrl+S".to_string()),
        MenuItem::SavePaneAs => ("Save Pane As...", "Ctrl+Sh+S".to_string()),
        MenuItem::ExportPatch => ("Export .patch...", ":patch".to_string()),
        MenuItem::TransformPane => ("Transform Pipe...", "Ctrl+T".to_string()),
        MenuItem::CopyPane => ("Copy Pane", "Ctrl+Sh+C".to_string()),
        MenuItem::PasteReplacePane => ("Paste Replace", "Ctrl+Sh+V".to_string()),
        MenuItem::SwapPanes => ("Swap Panes [A ↔ B]", "Ctrl+Sh+X".to_string()),
        MenuItem::SaveConfig => ("Save Settings", "s".to_string()),
        MenuItem::CommandPalette => ("Command Palette...", "Ctrl+P".to_string()),
        MenuItem::Help => ("Keybinds & Help", "? / F1".to_string()),
        MenuItem::Quit => ("Quit", "Ctrl+Q".to_string()),
    }
}

fn checkbox(on: bool) -> String {
    if on {
        "[x] On".to_string()
    } else {
        "[ ] Off".to_string()
    }
}
