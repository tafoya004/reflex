use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, EditorModeKind};
use crate::input::keymap::{KeyContext, Keymap};
use crate::ui::modals::centered_rect;

/// Scroll state for the floating dynamic Keybind Help (`?` / `F1`) modal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpState {
    pub scroll: usize,
}

impl HelpState {
    pub fn scroll_by(&mut self, delta: isize, max_scroll: usize) {
        if delta < 0 {
            self.scroll = self.scroll.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll = self.scroll.saturating_add(delta as usize).min(max_scroll);
        }
    }
}

struct HelpSection {
    title: String,
    entries: Vec<(String, String)>,
}

fn build_sections(mode: EditorModeKind, keymap: &Keymap) -> Vec<HelpSection> {
    let mut sections = vec![
        HelpSection {
            title: "Global Shortcuts".to_string(),
            entries: vec![
                ("F2 / Click [☰]".into(), "Open / close Quick Menu (press s inside to save reflex.toml)".into()),
                ("Ctrl+P".into(), "Open Command Palette (actions & live themes)".into()),
                ("? / F1".into(), "Open / close Keybind Help".into()),
                ("Alt+M".into(), "Toggle Vim ↔ Standard mode live".into()),
                ("Ctrl+O".into(), "Open File Picker into active pane".into()),
                ("Ctrl+S".into(), "Save active pane (Save As if scratch)".into()),
                ("Ctrl+Shift+S".into(), "Save active pane As...".into()),
                ("Ctrl+Shift+C".into(), "Copy entire active pane to clipboard".into()),
                ("Ctrl+Shift+V".into(), "Paste clipboard & replace active pane".into()),
                ("Ctrl+Shift+X".into(), "Swap Panes [A ↔ B]".into()),
                ("Ctrl+Tab / Ctrl+w w".into(), "Switch focus between Pane [A] and [B]".into()),
                ("Ctrl+Q".into(), "Quit (confirms on unsaved changes)".into()),
            ],
        },
        HelpSection {
            title: "Git Diff Navigation, Merging & Patches".to_string(),
            entries: vec![
                ("]c  /  Alt+↓".into(), "Jump to next diff hunk".into()),
                ("[c  /  Alt+↑".into(), "Jump to previous diff hunk".into()),
                ("dp".into(), "Diff Put: push active pane hunk → other pane".into()),
                ("do".into(), "Diff Obtain: pull other pane hunk → active pane".into()),
                ("Alt+→".into(), "Push hunk from Left [A] → Right [B]".into()),
                ("Alt+←".into(), "Push hunk from Right [B] → Left [A]".into()),
                (":patch / Ctrl+P".into(), "Copy or export standard unified .patch".into()),
                ("Drag Center Rail".into(), "Resize Left / Right split divider".into()),
                ("Click / Drag Minimap".into(), "Jump or scrub anywhere in the diff".into()),
            ],
        },
        HelpSection {
            title: "Search, Folding & Themes".to_string(),
            entries: vec![
                ("/  /  Ctrl+F".into(), "Open live search bar (in-pane / both panes)".into()),
                ("n / N  (F3 / Sh+F3)".into(), "Jump to next / previous search match".into()),
                ("Tab (in Search)".into(), "Toggle search scope (Both Panes ↔ Active Pane)".into()),
                ("Alt+C (in Search)".into(), "Toggle case-sensitive search".into()),
                ("Enter / Click Fold".into(), "Expand a collapsed unchanged region".into()),
                ("zR  /  zM".into(), "Expand all folds / Collapse all unchanged (-U3)".into()),
                (":theme <name>".into(), "Switch theme live (or via [☰] Menu / Ctrl+P)".into()),
                (":saveconfig".into(), "Persist current toggles to reflex.toml".into()),
            ],
        },
        HelpSection {
            title: "Syntax, Transform Pipelines, Lua & 3-Way Merge".to_string(),
            entries: vec![
                ("Ctrl+T  /  <Space> x".into(), "Open Pane Transform Pipeline (JSON / ANSI / sort / shell)".into()),
                (":! <cmd>  /  :pipeboth".into(), "Pipe active or both panes through CLI filter (e.g. jq .)".into()),
                (":set syntax / :syntax".into(), "Toggle syntax highlighting or override language".into()),
                (":lua <code> / :reloadlua".into(), "Run inline Lua or hot-reload ~/.config/reflex/init.lua".into()),
                (":layout merge / --merge".into(), "3-Way Merge view (LOCAL | MERGED | REMOTE)".into()),
                ("]x  /  [x".into(), "Jump to next / previous 3-way conflict block".into()),
                ("Alt+1 / 2 / 3 / 4".into(), "Resolve conflict: Take LOCAL / BASE / REMOTE / BOTH".into()),
                (":cq".into(), "Abort 3-way merge with non-zero exit code (git mergetool)".into()),
            ],
        },
    ];

    match mode {
        EditorModeKind::Vim => {
            sections.push(HelpSection {
                title: "Vim Modal Editing (Active Mode)".to_string(),
                entries: vec![
                    ("h j k l / w b e".into(), "Character and word motions".into()),
                    ("0 ^ $ / gg G".into(), "Line start/end and document top/bottom".into()),
                    ("i a I A o O".into(), "Enter INSERT mode".into()),
                    ("v / V".into(), "Enter VISUAL / VISUAL-LINE selection".into()),
                    ("d c y + motion".into(), "Delete / Change / Yank (dd, yy, cc, dw, cw)".into()),
                    ("p / P / u / Ctrl+R".into(), "Paste register, Undo, Redo".into()),
                    ("<Space> m / f / w / s".into(), "Menu / File Picker / Soft Wrap / Swap Panes".into()),
                    ("<Space> y / p".into(), "Copy entire pane / Paste & replace pane".into()),
                    (":w :q :wq :e :diffupdate".into(), "Ex commands (:layout unified, :theme nord)".into()),
                ],
            });
        }
        EditorModeKind::Standard => {
            sections.push(HelpSection {
                title: "Standard Mode Editing (Active Mode)".to_string(),
                entries: vec![
                    ("Arrows / Ctrl+Arrows".into(), "Move cursor by char or word (+ Shift to select)".into()),
                    ("Ctrl+Z / Ctrl+Y".into(), "Undo / Redo".into()),
                    ("Ctrl+C / Ctrl+X / Ctrl+V".into(), "Copy / Cut / Paste selection".into()),
                    ("Ctrl+A".into(), "Select all in active pane".into()),
                    ("Ctrl+F / F3 / Shift+F3".into(), "Find and jump between matches".into()),
                ],
            });
        }
    }

    // Dynamically append active keymap.toml bindings for the current context + global.
    let active_ctx = match mode {
        EditorModeKind::Vim => KeyContext::Normal,
        EditorModeKind::Standard => KeyContext::Standard,
    };
    let mut dynamic_entries = Vec::new();
    for (chord, action_name) in keymap.bindings_for(KeyContext::Global) {
        dynamic_entries.push((format!("[global] {chord}"), action_name.clone()));
    }
    for (chord, action_name) in keymap.bindings_for(active_ctx) {
        dynamic_entries.push((
            format!("[{}] {chord}", active_ctx.section_name()),
            action_name.clone(),
        ));
    }
    if !dynamic_entries.is_empty() {
        sections.push(HelpSection {
            title: "Active keymap.toml Bindings".to_string(),
            entries: dynamic_entries,
        });
    }

    sections
}

/// Total rendered line count for the help sheet (used for scroll clamping).
pub fn help_line_count(mode: EditorModeKind, keymap: &Keymap) -> usize {
    build_sections(mode, keymap)
        .iter()
        .map(|s| 2 + s.entries.len())
        .sum()
}

/// Renders the scrollable floating Keybind Help cheatsheet (`?` / `F1`).
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &mut HelpState) {
    if area.width < 32 || area.height < 8 {
        return;
    }

    let modal_w = 76u16.min(area.width.saturating_sub(4));
    let modal_h = 24u16.min(area.height.saturating_sub(2));
    let rect = centered_rect(modal_w, modal_h, area);
    app.layout_rects.modal.modal_rect = rect;

    let theme = &app.theme;
    let bg = theme.accents.menu_bg.to_color();
    let fg = theme.surface.foreground.to_color();
    let muted = theme.surface.muted.to_color();
    let accent = theme.borders.modal.to_color();
    let key_fg = theme.accents.keyhint_key.to_color();
    let brand = theme.accents.brand.to_color();

    let mode_kind = app.editor_mode.kind();
    let mode_label = match mode_kind {
        EditorModeKind::Vim => "Vim Mode",
        EditorModeKind::Standard => "Standard Mode",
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
                "Keybinds & Help",
                Style::default()
                    .fg(accent)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" ({mode_label}) "),
                Style::default().fg(muted).bg(bg),
            ),
        ]))
        .title_bottom(Line::from(Span::styled(
            " [↑↓/jk/Wheel] Scroll  [Esc/q/?/F1] Close ",
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 10 || inner.height < 2 {
        return;
    }

    let sections = build_sections(mode_kind, &app.keymap_resolver.keymap);
    let key_col_w = 26usize.min((inner.width as usize) / 2);
    let mut all_lines: Vec<Line<'static>> = Vec::new();

    for (s_idx, section) in sections.iter().enumerate() {
        if s_idx > 0 {
            all_lines.push(Line::from(""));
        }
        all_lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                section.title.clone(),
                Style::default()
                    .fg(brand)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        for (keys, desc) in &section.entries {
            let pad = key_col_w.saturating_sub(keys.width());
            all_lines.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(
                    keys.clone(),
                    Style::default()
                        .fg(key_fg)
                        .bg(bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ".repeat(pad.max(1)), Style::default().bg(bg)),
                Span::styled(desc.clone(), Style::default().fg(fg).bg(bg)),
            ]));
        }
    }

    let visible_h = inner.height as usize;
    let max_scroll = all_lines.len().saturating_sub(visible_h);
    state.scroll = state.scroll.min(max_scroll);

    let slice: Vec<Line<'static>> = all_lines
        .into_iter()
        .skip(state.scroll)
        .take(visible_h)
        .collect();
    frame.render_widget(
        Paragraph::new(slice).style(Style::default().bg(bg)),
        inner,
    );
}
