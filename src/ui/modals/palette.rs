use ratatui::{
    Frame,
    layout::{Position as TermPosition, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::action::Action;
use crate::app::{AppState, EditorModeKind, LayoutKind};
use crate::config::theme::BUNDLED_THEME_NAMES;
use crate::diff::{DiffAlgorithm, merge3::MergeChoice};
use crate::io::fs::fuzzy_match;
use crate::io::transform::{BuiltinTransform, TransformSpec, TransformTarget};
use crate::ui::modals::{centered_rect, truncate_to_width};

/// A single executable command exposed in the floating Command Palette (`Ctrl+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteCommand {
    pub category: &'static str,
    pub title: String,
    pub shortcut_vim: &'static str,
    pub shortcut_std: &'static str,
    pub action: Action,
}

impl PaletteCommand {
    pub fn shortcut_for(&self, mode: EditorModeKind) -> &'static str {
        match mode {
            EditorModeKind::Vim => self.shortcut_vim,
            EditorModeKind::Standard => self.shortcut_std,
        }
    }
}

/// Interactive state for the floating `yazi`-style Command Palette (`Ctrl+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteState {
    pub query: String,
    pub cursor: usize,
    pub selected: usize,
    pub scroll: usize,
    pub commands: Vec<PaletteCommand>,
    pub filtered: Vec<usize>,
}

impl Default for PaletteState {
    fn default() -> Self {
        Self::new()
    }
}

impl PaletteState {
    pub fn new() -> Self {
        let bundled: Vec<String> = BUNDLED_THEME_NAMES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        Self::new_with_themes(&bundled)
    }

    pub fn new_with_themes(theme_names: &[String]) -> Self {
        Self::new_with_themes_and_lua(theme_names, &[])
    }

    pub fn new_with_themes_and_lua(
        theme_names: &[String],
        lua_commands: &[(String, String)],
    ) -> Self {
        let commands = build_palette_commands(theme_names, lua_commands);
        let filtered = (0..commands.len()).collect();
        Self {
            query: String::new(),
            cursor: 0,
            selected: 0,
            scroll: 0,
            commands,
            filtered,
        }
    }

    pub fn push_char(&mut self, ch: char) {
        let idx = char_to_byte_idx(&self.query, self.cursor);
        self.query.insert(idx, ch);
        self.cursor += 1;
        self.apply_filter();
    }

    pub fn insert_str(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if clean.is_empty() {
            return;
        }
        let idx = char_to_byte_idx(&self.query, self.cursor);
        self.query.insert_str(idx, &clean);
        self.cursor += clean.chars().count();
        self.apply_filter();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let end = char_to_byte_idx(&self.query, self.cursor);
        let start = char_to_byte_idx(&self.query, self.cursor - 1);
        self.query.replace_range(start..end, "");
        self.cursor -= 1;
        self.apply_filter();
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len as isize) as usize;
        self.selected = next;
    }

    pub fn select_index(&mut self, idx: usize) {
        if idx < self.filtered.len() {
            self.selected = idx;
        }
    }

    pub fn selected_action(&self) -> Option<Action> {
        let &cmd_idx = self.filtered.get(self.selected)?;
        self.commands.get(cmd_idx).map(|c| c.action.clone())
    }

    fn apply_filter(&mut self) {
        if self.query.trim().is_empty() {
            self.filtered = (0..self.commands.len()).collect();
            self.selected = 0;
            self.scroll = 0;
            return;
        }

        let q = self.query.trim();
        let mut scored: Vec<(i32, usize)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(idx, cmd)| {
                let haystack = format!("{} {}", cmd.category, cmd.title);
                fuzzy_match(q, &haystack).map(|score| (score, idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        self.selected = 0;
        self.scroll = 0;
    }
}

pub fn build_palette_commands(
    theme_names: &[String],
    lua_commands: &[(String, String)],
) -> Vec<PaletteCommand> {
    let mut cmds = vec![
        PaletteCommand {
            category: "Diff",
            title: "Next Hunk".to_string(),
            shortcut_vim: "]c",
            shortcut_std: "Alt+↓",
            action: Action::DiffNextHunk,
        },
        PaletteCommand {
            category: "Diff",
            title: "Previous Hunk".to_string(),
            shortcut_vim: "[c",
            shortcut_std: "Alt+↑",
            action: Action::DiffPrevHunk,
        },
        PaletteCommand {
            category: "Diff",
            title: "Put Hunk (Push Active → Other)".to_string(),
            shortcut_vim: "dp",
            shortcut_std: "Alt+→",
            action: Action::DiffPutHunk,
        },
        PaletteCommand {
            category: "Diff",
            title: "Obtain Hunk (Pull Other → Active)".to_string(),
            shortcut_vim: "do",
            shortcut_std: "Alt+←",
            action: Action::DiffObtainHunk,
        },
        PaletteCommand {
            category: "Diff",
            title: "Push Hunk Left [A] → Right [B]".to_string(),
            shortcut_vim: "Alt+→",
            shortcut_std: "Alt+→",
            action: Action::DiffPushLeftToRight,
        },
        PaletteCommand {
            category: "Diff",
            title: "Push Hunk Right [B] → Left [A]".to_string(),
            shortcut_vim: "Alt+←",
            shortcut_std: "Alt+←",
            action: Action::DiffPushRightToLeft,
        },
        PaletteCommand {
            category: "Patch",
            title: "Copy Unified Git Patch (.diff)".to_string(),
            shortcut_vim: ":patch",
            shortcut_std: "",
            action: Action::CopyPatch,
        },
        PaletteCommand {
            category: "Patch",
            title: "Export Unified Git Patch to File...".to_string(),
            shortcut_vim: ":exportpatch",
            shortcut_std: "",
            action: Action::OpenExportPatch,
        },
        PaletteCommand {
            category: "View",
            title: "Layout: Side-by-Side Split".to_string(),
            shortcut_vim: ":layout side",
            shortcut_std: "",
            action: Action::SetLayout(LayoutKind::SideBySide),
        },
        PaletteCommand {
            category: "View",
            title: "Layout: Top / Bottom Split".to_string(),
            shortcut_vim: ":layout vertical",
            shortcut_std: "",
            action: Action::SetLayout(LayoutKind::TopBottom),
        },
        PaletteCommand {
            category: "View",
            title: "Layout: Unified Git Diff (@@)".to_string(),
            shortcut_vim: ":layout unified",
            shortcut_std: "",
            action: Action::SetLayout(LayoutKind::Unified),
        },
        PaletteCommand {
            category: "Merge",
            title: "Layout: 3-Way Merge (LOCAL | MERGED | REMOTE)".to_string(),
            shortcut_vim: ":layout merge",
            shortcut_std: "",
            action: Action::SetLayout(LayoutKind::ThreeWay),
        },
        PaletteCommand {
            category: "Merge",
            title: "Next Conflict Block".to_string(),
            shortcut_vim: "]x",
            shortcut_std: "",
            action: Action::MergeNextConflict,
        },
        PaletteCommand {
            category: "Merge",
            title: "Previous Conflict Block".to_string(),
            shortcut_vim: "[x",
            shortcut_std: "",
            action: Action::MergePrevConflict,
        },
        PaletteCommand {
            category: "Merge",
            title: "Resolve Conflict: Take LOCAL".to_string(),
            shortcut_vim: "Alt+1",
            shortcut_std: "Alt+1",
            action: Action::MergeResolveConflict(MergeChoice::Local),
        },
        PaletteCommand {
            category: "Merge",
            title: "Resolve Conflict: Take BASE".to_string(),
            shortcut_vim: "Alt+2",
            shortcut_std: "Alt+2",
            action: Action::MergeResolveConflict(MergeChoice::Base),
        },
        PaletteCommand {
            category: "Merge",
            title: "Resolve Conflict: Take REMOTE".to_string(),
            shortcut_vim: "Alt+3",
            shortcut_std: "Alt+3",
            action: Action::MergeResolveConflict(MergeChoice::Remote),
        },
        PaletteCommand {
            category: "Merge",
            title: "Resolve Conflict: Take BOTH (LOCAL + REMOTE)".to_string(),
            shortcut_vim: "Alt+4",
            shortcut_std: "Alt+4",
            action: Action::MergeResolveConflict(MergeChoice::Both),
        },
        PaletteCommand {
            category: "Pipe",
            title: "Transform Pane Pipeline... (Shell / JSON / Sort / ANSI)".to_string(),
            shortcut_vim: "Ctrl+T",
            shortcut_std: "Ctrl+T",
            action: Action::OpenTransformModal,
        },
        PaletteCommand {
            category: "Pipe",
            title: "Format JSON (Sorted Keys) — Both Panes".to_string(),
            shortcut_vim: ":transform jsonsort both",
            shortcut_std: "",
            action: Action::RunTransform {
                spec: TransformSpec::Builtin(BuiltinTransform::FormatJsonSorted),
                target: TransformTarget::BothPanes,
            },
        },
        PaletteCommand {
            category: "Pipe",
            title: "Strip ANSI Escape Codes — Both Panes".to_string(),
            shortcut_vim: ":transform ansi both",
            shortcut_std: "",
            action: Action::RunTransform {
                spec: TransformSpec::Builtin(BuiltinTransform::StripAnsi),
                target: TransformTarget::BothPanes,
            },
        },
        PaletteCommand {
            category: "Pipe",
            title: "Sort & Deduplicate Lines — Both Panes".to_string(),
            shortcut_vim: ":transform uniq both",
            shortcut_std: "",
            action: Action::RunTransform {
                spec: TransformSpec::Builtin(BuiltinTransform::SortUnique),
                target: TransformTarget::BothPanes,
            },
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Syntax Highlighting".to_string(),
            shortcut_vim: ":set syntax",
            shortcut_std: "",
            action: Action::ToggleSyntaxHighlight,
        },
        PaletteCommand {
            category: "Lua",
            title: "Reload init.lua Plugins & Hooks".to_string(),
            shortcut_vim: ":reloadlua",
            shortcut_std: "",
            action: Action::ReloadLua,
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Soft Wrap".to_string(),
            shortcut_vim: "<Space> w",
            shortcut_std: "",
            action: Action::ToggleSoftWrap,
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Visible Whitespace (· / →)".to_string(),
            shortcut_vim: ":set list",
            shortcut_std: "",
            action: Action::ToggleShowWhitespace,
        },
        PaletteCommand {
            category: "View",
            title: "Cycle Line Numbers (Absolute / Relative / None)".to_string(),
            shortcut_vim: ":set rnu",
            shortcut_std: "",
            action: Action::CycleLineNumbers,
        },
        PaletteCommand {
            category: "View",
            title: "Cycle Border Style (Rounded / Plain / Double / Thick)".to_string(),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::CycleBorderStyle,
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Diff Minimap Rail".to_string(),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::ToggleMinimap,
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Unchanged Context Folding (-U3)".to_string(),
            shortcut_vim: "zM / zR",
            shortcut_std: "",
            action: Action::ToggleFoldUnchanged,
        },
        PaletteCommand {
            category: "View",
            title: "Expand All Folded Regions".to_string(),
            shortcut_vim: "zR",
            shortcut_std: "",
            action: Action::ExpandAllFolds,
        },
        PaletteCommand {
            category: "View",
            title: "Collapse All Folded Regions".to_string(),
            shortcut_vim: "zM",
            shortcut_std: "",
            action: Action::CollapseAllFolds,
        },
        PaletteCommand {
            category: "View",
            title: "Toggle Synchronized Scrolling".to_string(),
            shortcut_vim: ":sync",
            shortcut_std: "",
            action: Action::ToggleSyncScroll,
        },
        PaletteCommand {
            category: "Diff",
            title: "Toggle Compare Mode (Git Diff ↔ Literal)".to_string(),
            shortcut_vim: ":compare",
            shortcut_std: "",
            action: Action::ToggleCompareMode,
        },
        PaletteCommand {
            category: "Diff",
            title: "Toggle Paired (~) vs Strict (-/+) Rows".to_string(),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::ToggleDiffPairing,
        },
        PaletteCommand {
            category: "Diff",
            title: "Toggle Ignore Whitespace (-w)".to_string(),
            shortcut_vim: ":set iwhite",
            shortcut_std: "",
            action: Action::ToggleIgnoreWhitespace,
        },
        PaletteCommand {
            category: "Diff",
            title: "Toggle Ignore Case (-i)".to_string(),
            shortcut_vim: ":set icase",
            shortcut_std: "",
            action: Action::ToggleIgnoreCase,
        },
        PaletteCommand {
            category: "Diff",
            title: "Algorithm: Git Histogram".to_string(),
            shortcut_vim: ":algo histogram",
            shortcut_std: "",
            action: Action::SetDiffAlgorithm(DiffAlgorithm::Histogram),
        },
        PaletteCommand {
            category: "Diff",
            title: "Algorithm: Git Myers".to_string(),
            shortcut_vim: ":algo myers",
            shortcut_std: "",
            action: Action::SetDiffAlgorithm(DiffAlgorithm::Myers),
        },
        PaletteCommand {
            category: "Diff",
            title: "Recompute Diff Now".to_string(),
            shortcut_vim: ":diffupdate",
            shortcut_std: "",
            action: Action::RefreshDiff,
        },
        PaletteCommand {
            category: "Theme",
            title: "Next Theme".to_string(),
            shortcut_vim: ":theme next",
            shortcut_std: "",
            action: Action::ThemeNext,
        },
        PaletteCommand {
            category: "Theme",
            title: "Previous Theme".to_string(),
            shortcut_vim: ":theme prev",
            shortcut_std: "",
            action: Action::ThemePrev,
        },
        PaletteCommand {
            category: "Config",
            title: "Save Current Settings to reflex.toml".to_string(),
            shortcut_vim: ":saveconfig",
            shortcut_std: "F2 then s",
            action: Action::SaveConfig,
        },
        PaletteCommand {
            category: "Search",
            title: "Find in Buffers".to_string(),
            shortcut_vim: "/",
            shortcut_std: "Ctrl+F",
            action: Action::OpenSearch,
        },
        PaletteCommand {
            category: "Search",
            title: "Clear Search Highlights".to_string(),
            shortcut_vim: ":noh",
            shortcut_std: "Esc",
            action: Action::SearchClear,
        },
        PaletteCommand {
            category: "Pane",
            title: "Swap Panes [A ↔ B]".to_string(),
            shortcut_vim: "<Space> s",
            shortcut_std: "Ctrl+Sh+X",
            action: Action::SwapPanes,
        },
        PaletteCommand {
            category: "Pane",
            title: "Switch Focus Between Panes".to_string(),
            shortcut_vim: "Ctrl+w w",
            shortcut_std: "Ctrl+Tab",
            action: Action::ToggleFocusPane,
        },
        PaletteCommand {
            category: "Pane",
            title: "Reset Split Divider (50/50)".to_string(),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::ResetSplitRatio,
        },
        PaletteCommand {
            category: "File",
            title: "Open File into Active Pane...".to_string(),
            shortcut_vim: "Ctrl+O",
            shortcut_std: "Ctrl+O",
            action: Action::OpenFilePicker,
        },
        PaletteCommand {
            category: "File",
            title: "Save Active Pane".to_string(),
            shortcut_vim: "Ctrl+S",
            shortcut_std: "Ctrl+S",
            action: Action::SavePane,
        },
        PaletteCommand {
            category: "File",
            title: "Save Active Pane As...".to_string(),
            shortcut_vim: "Ctrl+Sh+S",
            shortcut_std: "Ctrl+Sh+S",
            action: Action::OpenSaveAs,
        },
        PaletteCommand {
            category: "Edit",
            title: "Toggle Editor Mode (Vim ↔ Standard)".to_string(),
            shortcut_vim: "Alt+M",
            shortcut_std: "Alt+M",
            action: Action::ToggleEditorMode,
        },
        PaletteCommand {
            category: "Edit",
            title: "Copy Entire Active Pane".to_string(),
            shortcut_vim: "<Space> y",
            shortcut_std: "Ctrl+Sh+C",
            action: Action::CopyPaneAll,
        },
        PaletteCommand {
            category: "Edit",
            title: "Paste & Replace Active Pane".to_string(),
            shortcut_vim: "<Space> p",
            shortcut_std: "Ctrl+Sh+V",
            action: Action::PasteReplacePane,
        },
        PaletteCommand {
            category: "Help",
            title: "Open Keybinds & Cheatsheet".to_string(),
            shortcut_vim: "? / F1",
            shortcut_std: "F1",
            action: Action::ToggleHelp,
        },
        PaletteCommand {
            category: "App",
            title: "Open [☰] Quick Menu".to_string(),
            shortcut_vim: "F2",
            shortcut_std: "F2",
            action: Action::ToggleMenu,
        },
        PaletteCommand {
            category: "App",
            title: "Quit Reflex".to_string(),
            shortcut_vim: "Ctrl+Q",
            shortcut_std: "Ctrl+Q",
            action: Action::RequestQuit,
        },
    ];

    for name in theme_names {
        cmds.push(PaletteCommand {
            category: "Theme",
            title: format!("Switch Theme: {name}"),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::SetTheme(name.clone()),
        });
    }

    for (cmd_name, desc) in lua_commands {
        cmds.push(PaletteCommand {
            category: "Lua",
            title: format!(":{cmd_name} — {desc}"),
            shortcut_vim: "",
            shortcut_std: "",
            action: Action::RunLuaCommand {
                name: cmd_name.clone(),
                arg: String::new(),
            },
        });
    }

    cmds
}

/// Renders the centered floating Command Palette (`Ctrl+P`).
pub fn render(frame: &mut Frame, area: Rect, app: &mut AppState, state: &mut PaletteState) {
    if area.width < 28 || area.height < 8 {
        return;
    }

    let modal_w = 72u16.min(area.width.saturating_sub(4));
    let modal_h = 18u16.min(area.height.saturating_sub(2));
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

    frame.render_widget(Clear, rect);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .style(Style::default().bg(bg).fg(fg))
        .title_top(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                "Command Palette",
                Style::default()
                    .fg(accent)
                    .bg(bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" ({}/{}) ", state.filtered.len(), state.commands.len()),
                Style::default().fg(muted).bg(bg),
            ),
        ]))
        .title_bottom(Line::from(Span::styled(
            " [↑↓] Select  [Enter] Run  [Esc] Close ",
            Style::default().fg(muted).bg(bg),
        )));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    if inner.width < 8 || inner.height < 3 {
        return;
    }

    let inner_w = inner.width as usize;
    let prefix = " > ";
    let field_w = inner_w.saturating_sub(prefix.width() + 1);
    let visible_q = truncate_to_width(&state.query, field_w);
    let q_pad = field_w.saturating_sub(visible_q.width());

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
            format!("{visible_q}{}", " ".repeat(q_pad)),
            Style::default().fg(fg).bg(input_bg),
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

    let mode_kind = app.editor_mode.kind();

    if state.filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No matching commands",
            Style::default().fg(muted).bg(bg),
        )));
    } else {
        for (vis_idx, &cmd_idx) in state
            .filtered
            .iter()
            .skip(state.scroll)
            .take(list_rows)
            .enumerate()
        {
            let filtered_idx = state.scroll + vis_idx;
            let cmd = &state.commands[cmd_idx];
            let is_sel = filtered_idx == state.selected;

            let row_bg = if is_sel { active_bg } else { bg };
            let row_fg = if is_sel { active_fg } else { fg };
            let cat_fg = if is_sel { active_fg } else { brand };
            let key_fg = if is_sel { active_fg } else { muted };

            let pointer = if is_sel { "▸ " } else { "  " };
            let cat_badge = format!("[{:^6}] ", cmd.category);
            let shortcut = cmd.shortcut_for(mode_kind);
            let right_part = if shortcut.is_empty() {
                String::new()
            } else {
                format!(" {shortcut} ")
            };

            let title_budget = inner_w
                .saturating_sub(pointer.width() + cat_badge.width() + right_part.width() + 1);
            let title = truncate_to_width(&cmd.title, title_budget);
            let pad = inner_w.saturating_sub(
                pointer.width() + cat_badge.width() + title.width() + right_part.width(),
            );

            let mut title_style = Style::default().fg(row_fg).bg(row_bg);
            if is_sel {
                title_style = title_style.add_modifier(Modifier::BOLD);
            }

            lines.push(Line::from(vec![
                Span::styled(pointer, title_style),
                Span::styled(
                    cat_badge,
                    Style::default()
                        .fg(cat_fg)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(title, title_style),
                Span::styled(" ".repeat(pad), Style::default().bg(row_bg)),
                Span::styled(right_part, Style::default().fg(key_fg).bg(row_bg)),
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

    // Position terminal cursor in the filter box.
    let prefix_w = prefix.width();
    let before_cursor: String = state.query.chars().take(state.cursor).collect();
    let cx = inner
        .x
        .saturating_add((prefix_w + before_cursor.width()).min(inner_w.saturating_sub(1)) as u16);
    frame.set_cursor_position(TermPosition::new(cx, inner.y));
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(idx, _)| idx)
        .unwrap_or(s.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_fuzzy_filters_and_selects_commands() {
        let mut p = PaletteState::new();
        assert!(!p.commands.is_empty());
        p.insert_str("patch");
        assert!(p.filtered.len() >= 2);
        let act = p.selected_action();
        assert!(matches!(
            act,
            Some(Action::CopyPatch) | Some(Action::OpenExportPatch)
        ));

        p.backspace();
        p.backspace();
        p.backspace();
        p.backspace();
        p.backspace();
        assert_eq!(p.filtered.len(), p.commands.len());
    }
}
