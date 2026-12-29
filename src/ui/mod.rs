pub mod diff_gutter;
pub mod editor_pane;
pub mod footer;
pub mod header;
pub mod merge3_view;
pub mod minimap;
pub mod modals;
pub mod unified_view;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    widgets::Block,
};

use crate::app::{AppState, LayoutKind, PaneId};

const DIFF_GUTTER_WIDTH: u16 = 3;
const MINIMAP_WIDTH: u16 = 3;
const MIN_WIDTH_FOR_MINIMAP: u16 = 44;

/// Root UI composer rendering the `btop`-styled split-screen frame.
pub fn render(frame: &mut Frame, app: &mut AppState) {
    let area = frame.area();
    app.viewport = (area.width, area.height);

    // Fill the entire terminal surface with the theme background for consistent TrueColor rendering.
    let backdrop = Block::default().style(
        Style::default()
            .bg(app.theme.surface.background.to_color())
            .fg(app.theme.surface.foreground.to_color()),
    );
    frame.render_widget(backdrop, area);

    if area.height < 3 || area.width < 10 {
        return;
    }

    let root_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);

    header::render(frame, root_chunks[0], app);
    render_body(frame, root_chunks[1], app);
    footer::render(frame, root_chunks[2], app);
    modals::render(frame, area, app);
}

fn render_body(frame: &mut Frame, area: Rect, app: &mut AppState) {
    let show_minimap = app.show_minimap && area.width >= MIN_WIDTH_FOR_MINIMAP;
    let (panes_area, minimap_area) = if show_minimap {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(1), Constraint::Length(MINIMAP_WIDTH)])
            .split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    app.layout_rects.panes_area = panes_area;
    app.layout_rects.minimap = minimap_area.unwrap_or_default();
    app.layout_rects.left_row_map.clear();
    app.layout_rects.base_row_map.clear();
    app.layout_rects.right_row_map.clear();
    app.layout_rects.base_pane = Rect::default();
    app.layout_rects.base_text_area = Rect::default();

    // Ensure per-pane syntax highlighting caches are fresh before drawing.
    app.refresh_syntax_caches();

    match app.layout_kind {
        LayoutKind::SideBySide => {
            let ratio = app.split_ratio.clamp(15, 85);
            let avail_w = panes_area.width.saturating_sub(DIFF_GUTTER_WIDTH);
            let min_pane = 8u16.min(avail_w / 2);
            let left_w = (((avail_w as u32) * (ratio as u32)) / 100) as u16;
            let left_w = left_w.clamp(min_pane, avail_w.saturating_sub(min_pane));
            let right_w = avail_w.saturating_sub(left_w);

            let split = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(left_w),
                    Constraint::Length(DIFF_GUTTER_WIDTH),
                    Constraint::Length(right_w),
                ])
                .split(panes_area);

            app.layout_rects.left_pane = split[0];
            app.layout_rects.diff_gutter = split[1];
            app.layout_rects.right_pane = split[2];

            sync_active_pane_viewport(app, split[0], split[2]);

            editor_pane::render(frame, split[0], app, PaneId::Left);
            diff_gutter::render(frame, split[1], app);
            editor_pane::render(frame, split[2], app, PaneId::Right);
        }
        LayoutKind::TopBottom => {
            let ratio = app.split_ratio.clamp(15, 85);
            let avail_h = panes_area.height;
            let min_pane = 4u16.min(avail_h / 2);
            let top_h = (((avail_h as u32) * (ratio as u32)) / 100) as u16;
            let top_h = top_h.clamp(min_pane, avail_h.saturating_sub(min_pane));
            let bottom_h = avail_h.saturating_sub(top_h);

            let split = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(top_h), Constraint::Length(bottom_h)])
                .split(panes_area);

            app.layout_rects.left_pane = split[0];
            app.layout_rects.diff_gutter = Rect::new(
                panes_area.x,
                split[0].y.saturating_add(split[0].height).saturating_sub(1),
                panes_area.width,
                2.min(panes_area.height),
            );
            app.layout_rects.right_pane = split[1];

            sync_active_pane_viewport(app, split[0], split[1]);

            editor_pane::render(frame, split[0], app, PaneId::Left);
            editor_pane::render(frame, split[1], app, PaneId::Right);
        }
        LayoutKind::Unified => {
            unified_view::render(frame, panes_area, app);
        }
        LayoutKind::ThreeWay => {
            merge3_view::render(frame, panes_area, app);
        }
    }

    if let Some(rail_area) = minimap_area {
        minimap::render(frame, rail_area, app);
    }
}

/// Ensures the active pane's viewport scroll (shared or independent) is clamped to the
/// exact rendered dimensions BEFORE either split pane or the center gutter draws,
/// preventing 1-frame scroll skew between Pane `[A]`, gutter, and Pane `[B]`.
fn sync_active_pane_viewport(app: &mut AppState, left_rect: Rect, right_rect: Rect) {
    let active_rect = match app.active_pane {
        PaneId::Left | PaneId::Base => left_rect,
        PaneId::Right => right_rect,
    };
    let border_inset = if app.border_style == crate::config::settings::BorderStyle::None {
        0
    } else {
        2
    };
    let inner_h = active_rect.height.saturating_sub(border_inset) as usize;
    let inner_w = active_rect.width.saturating_sub(border_inset) as usize;
    let gutter_w = editor_pane::gutter_width_for(
        app.active_pane_buf().line_count(),
        app.line_numbers,
        inner_w,
    );
    let text_w = inner_w.saturating_sub(gutter_w);
    if inner_h > 0 && text_w > 0 {
        app.ensure_active_cursor_visible_with(inner_h, text_w);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};
    use unicode_width::UnicodeWidthStr;

    use super::*;
    use crate::action::{Action, InsertEntry};
    use crate::app::{AppConfig, EditorModeKind};

    fn render_to_buffer(app: &mut AppState, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal init");
        terminal
            .draw(|frame| render(frame, app))
            .expect("draw succeeds");
        terminal.backend().buffer().clone()
    }

    fn buffer_to_text(buf: &ratatui::buffer::Buffer) -> String {
        let area = buf.area;
        let mut out = String::new();
        for y in 0..area.height {
            let mut x = 0u16;
            while x < area.width {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                let step = sym.width().max(1) as u16;
                x = x.saturating_add(step);
            }
            out.push('\n');
        }
        out
    }

    fn render_to_text(app: &mut AppState, width: u16, height: u16) -> String {
        buffer_to_text(&render_to_buffer(app, width, height))
    }

    #[test]
    fn renders_btop_split_layout_and_records_hitboxes() {
        let mut app = AppState::new(AppConfig {
            left_path: Some("old.toml".into()),
            right_path: Some("new.toml".into()),
            editor_mode: EditorModeKind::Vim,
            vertical: false,
            ignore_whitespace: false,
            stdin_content: None,
            ..AppConfig::default()
        });

        let screen = render_to_text(&mut app, 110, 20);
        assert!(screen.contains("[☰]"), "rendered screen:\n{screen}");
        assert!(screen.contains("Reflex v"));
        assert!(screen.contains("Side-by-Side"));
        assert!(screen.contains("Git Histogram"));
        assert!(screen.contains("[NORMAL]"));
        assert!(screen.contains("[A] old.toml"));
        assert!(screen.contains("[B] new.toml"));
        assert!(screen.contains("UTF-8 │ LF │ Ln 1, Col 1"));

        // Verify hitboxes were computed and non-empty.
        assert_eq!(
            app.layout_rects.hamburger,
            Rect::new(3, 0, "[☰]".width() as u16, 1)
        );
        assert!(app.layout_rects.left_pane.width > 10);
        assert!(app.layout_rects.left_text_area.width > 5);
        assert!(app.layout_rects.right_pane.width > 10);
        assert!(app.layout_rects.right_text_area.width > 5);
        assert!(app.layout_rects.left_pane.x < app.layout_rects.right_pane.x);
        assert_eq!(app.layout_rects.diff_gutter.width, DIFF_GUTTER_WIDTH);
        assert_eq!(app.layout_rects.minimap.width, MINIMAP_WIDTH);
    }

    #[test]
    fn active_pane_border_highlight_switches_with_focus() {
        let mut app = AppState::new(AppConfig::default());
        let active_fg = app.theme.borders.active.to_color();
        let inactive_fg = app.theme.borders.inactive.to_color();

        let buf_left = render_to_buffer(&mut app, 100, 16);
        let left_corner = (app.layout_rects.left_pane.x, app.layout_rects.left_pane.y);
        let right_corner = (app.layout_rects.right_pane.x, app.layout_rects.right_pane.y);
        assert_eq!(buf_left[left_corner].fg, active_fg);
        assert_eq!(buf_left[right_corner].fg, inactive_fg);

        app.handle_action(Action::ToggleFocusPane);
        let buf_right = render_to_buffer(&mut app, 100, 16);
        assert_eq!(buf_right[left_corner].fg, inactive_fg);
        assert_eq!(buf_right[right_corner].fg, active_fg);
    }

    #[test]
    fn renders_editor_text_dirty_indicator_selection_and_command_bar() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::VimEnterInsert(InsertEntry::AtCursor));
        app.handle_action(Action::Paste("hello 日本\nsecond line".to_string()));
        app.handle_action(Action::VimExitToNormal);

        let screen = render_to_text(&mut app, 110, 18);
        assert!(screen.contains("hello 日本"), "screen:\n{screen}");
        assert!(screen.contains("second line"), "screen:\n{screen}");
        assert!(screen.contains("●"), "dirty dot missing:\n{screen}");
        assert!(screen.contains("2 lines"), "line count missing:\n{screen}");
        assert!(screen.contains("Ln 2, Col 11"), "cursor stats missing:\n{screen}");

        // Enter Vim Command mode and type `:wq`
        app.handle_action(Action::VimEnterCommand);
        app.handle_action(Action::VimCommandChar('w'));
        app.handle_action(Action::VimCommandChar('q'));
        let cmd_screen = render_to_text(&mut app, 110, 18);
        assert!(cmd_screen.contains("[COMMAND]"), "screen:\n{cmd_screen}");
        assert!(cmd_screen.contains(":wq"), "command bar missing:\n{cmd_screen}");
    }

    #[test]
    fn vertical_flag_renders_top_bottom_layout() {
        let mut app = AppState::new(AppConfig {
            vertical: true,
            editor_mode: EditorModeKind::Standard,
            ignore_whitespace: true,
            ..AppConfig::default()
        });

        let screen = render_to_text(&mut app, 100, 20);
        assert!(screen.contains("Top-Bottom"));
        assert!(screen.contains("[STANDARD]"));
        assert!(screen.contains("-w"));
        assert!(app.layout_rects.left_pane.y < app.layout_rects.right_pane.y);
        assert_eq!(app.layout_rects.left_pane.x, app.layout_rects.right_pane.x);
    }

    #[test]
    fn handles_tiny_terminal_sizes_without_panicking() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("wide 日本語 and 👨‍👩‍👧‍👦 emoji line".to_string()));
        for (w, h) in [(1, 1), (8, 2), (20, 5), (38, 10)] {
            let _ = render_to_text(&mut app, w, h);
        }
    }

    #[test]
    fn renders_git_diff_highlights_inline_spans_filler_rows_and_center_gutter() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste(
            "[server]\nhost = \"127.0.0.1\"\nport = 8080\nold_only".to_string(),
        ));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(
            "[server]\nhost = \"0.0.0.0\"\nextra_right\nport = 8080".to_string(),
        ));
        app.recompute_diff_now();

        // Keep cursor on unchanged line 0 so cursor highlight doesn't overlap the modified line.
        app.handle_action(Action::Move {
            motion: crate::action::Motion::DocStart,
            count: 1,
            extend_selection: false,
        });

        let buf = render_to_buffer(&mut app, 110, 16);
        let screen = buffer_to_text(&buf);

        // Header shows live hunk count and Git +N -M diffstat.
        assert!(
            screen.contains("2 hunks (+2 -2)"),
            "header diffstat missing:\n{screen}"
        );

        // Filler rows appear on Left (row 2 for `extra_right`) and Right (row 4 for `old_only`).
        assert!(screen.contains("╱╱╱"), "filler hatches missing:\n{screen}");

        // Center gutter renders '~', '+', '-' markers aligned with the interior rows.
        let gx = app.layout_rects.diff_gutter.x + 1;
        let inner_y = app.layout_rects.left_text_area.y;
        assert_eq!(buf[(gx, inner_y)].symbol(), " "); // row 0: [server] unchanged
        assert_eq!(buf[(gx, inner_y + 1)].symbol(), "~"); // row 1: host modified
        assert_eq!(
            buf[(gx, inner_y + 1)].fg,
            app.theme.diff.gutter_changed.to_color()
        );
        assert_eq!(buf[(gx, inner_y + 2)].symbol(), "+"); // row 2: extra_right added
        assert_eq!(
            buf[(gx, inner_y + 2)].fg,
            app.theme.diff.gutter_added.to_color()
        );
        assert_eq!(buf[(gx, inner_y + 3)].symbol(), " "); // row 3: port = 8080 aligned!
        assert_eq!(buf[(gx, inner_y + 4)].symbol(), "-"); // row 4: old_only removed
        assert_eq!(
            buf[(gx, inner_y + 4)].fg,
            app.theme.diff.gutter_removed.to_color()
        );

        // Verify two-layer Git diff backgrounds on modified row 1 (`host = "127.0.0.1"` vs `"0.0.0.0"`).
        let lx = app.layout_rects.left_text_area.x;
        let rx = app.layout_rects.right_text_area.x;
        let mod_y = inner_y + 1;
        // 'h' at col 0 is unchanged token -> subtle line wash bg.
        assert_eq!(buf[(lx, mod_y)].bg, app.theme.diff.removed_line_bg.to_color());
        assert_eq!(buf[(rx, mod_y)].bg, app.theme.diff.added_line_bg.to_color());
        // '1' in "127" at col 8 on Left and '0' at col 8 on Right -> vivid inline bg.
        assert_eq!(
            buf[(lx + 8, mod_y)].bg,
            app.theme.diff.removed_inline_bg.to_color()
        );
        assert_eq!(
            buf[(rx + 8, mod_y)].bg,
            app.theme.diff.added_inline_bg.to_color()
        );

        // Unlocking sync scroll displays `unlinked` in header and `┆` in center rail.
        app.handle_action(Action::ToggleSyncScroll);
        let unlocked_buf = render_to_buffer(&mut app, 115, 16);
        let unlocked_screen = buffer_to_text(&unlocked_buf);
        assert!(
            unlocked_screen.contains("unlinked"),
            "unlinked indicator missing:\n{unlocked_screen}"
        );
        let unlocked_gx = app.layout_rects.diff_gutter.x + 1;
        assert_eq!(unlocked_buf[(unlocked_gx, inner_y)].symbol(), "┆");
    }

    #[test]
    fn renders_hamburger_menu_save_as_file_picker_confirm_and_toast_overlays() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let mut dir = std::env::temp_dir();
        dir.push(format!("reflex_ui_modals_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(dir.join("hello.rs"), "fn main() {\n    println!(\"hi\");\n}\n")
            .expect("write preview file");

        let mut app = AppState::new(AppConfig::default());

        // 1. Hamburger Menu renders live toggles and mouse click toggles Vim -> Standard.
        app.handle_action(Action::ToggleMenu);
        let menu_screen = render_to_text(&mut app, 100, 24);
        assert!(menu_screen.contains("☰ Menu"), "menu missing:\n{menu_screen}");
        assert!(menu_screen.contains("Editor Mode:"), "editor mode missing:\n{menu_screen}");
        assert!(menu_screen.contains("[Vim] / Std"), "vim badge missing:\n{menu_screen}");
        assert!(!app.layout_rects.modal.item_rects.is_empty());

        let (first_row_rect, first_idx) = app.layout_rects.modal.item_rects[0];
        assert_eq!(first_idx, 0);
        let click_act = app.map_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: first_row_rect.x + 2,
            row: first_row_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(click_act, Action::MenuClickItem(0));
        app.handle_action(click_act);
        let menu_after = render_to_text(&mut app, 100, 24);
        assert!(menu_after.contains("Vim / [Std]"), "mode toggle did not update:\n{menu_after}");
        assert!(menu_after.contains("[STANDARD]"), "header badge did not update:\n{menu_after}");
        assert!(menu_after.contains("Editor mode: Standard"), "toast missing:\n{menu_after}");

        // 2. Save As modal renders path input and matches.
        app.handle_action(Action::Dismiss);
        app.handle_action(Action::OpenSaveAs);
        let save_screen = render_to_text(&mut app, 100, 24);
        assert!(save_screen.contains("Save Pane [A] As..."), "save modal:\n{save_screen}");
        assert!(save_screen.contains("[Tab] Complete"), "save hints:\n{save_screen}");

        // 3. File Picker renders directory list and live preview.
        app.set_modal(modals::ActiveModal::FilePicker(
            modals::FilePickerState::open(PaneId::Left, dir.clone()),
        ));
        let picker_screen = render_to_text(&mut app, 100, 24);
        assert!(picker_screen.contains("Open File → Pane [A]"), "picker title:\n{picker_screen}");
        assert!(picker_screen.contains("hello.rs"), "picker file list:\n{picker_screen}");
        // Move to `hello.rs` (skipping `..`) and verify live preview appears.
        app.handle_action(Action::FilePickerMove(1));
        let preview_screen = render_to_text(&mut app, 100, 24);
        assert!(preview_screen.contains("fn main()"), "live preview:\n{preview_screen}");

        // 4. Confirm Quit modal renders buttons and hitboxes.
        app.set_modal(modals::ActiveModal::Confirm(
            modals::ConfirmState::quit_dirty(&["[A] [Scratch]".to_string()]),
        ));
        let confirm_screen = render_to_text(&mut app, 100, 24);
        assert!(confirm_screen.contains("Unsaved Changes"), "confirm title:\n{confirm_screen}");
        assert!(confirm_screen.contains("[S] Save"), "save button:\n{confirm_screen}");
        assert!(confirm_screen.contains("[D] Discard"), "discard button:\n{confirm_screen}");
        assert_eq!(app.layout_rects.modal.item_rects.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_unified_view_minimap_folding_soft_wrap_search_palette_and_help() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

        let mut left_lines: Vec<String> = (1..=18).map(|i| format!("unchanged line {i}")).collect();
        let mut right_lines = left_lines.clone();
        left_lines[9] = "host = \"127.0.0.1\" with a very long configuration comment that wraps cleanly across narrow split panes".to_string();
        right_lines[9] = "host = \"0.0.0.0\" with a very long configuration comment that wraps cleanly across narrow split panes".to_string();

        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste(left_lines.join("\n")));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste(right_lines.join("\n")));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.recompute_diff_now();

        // 1. Fold unchanged (-U3) renders expandable fold banner & clicking expands it.
        app.handle_action(Action::CollapseAllFolds);
        let folded_buf = render_to_buffer(&mut app, 100, 18);
        let folded_screen = buffer_to_text(&folded_buf);
        assert!(
            folded_screen.contains("unchanged lines"),
            "fold banner missing:\n{folded_screen}"
        );
        // Minimap renders diff highlight blocks inside the right rail.
        let mx = app.layout_rects.minimap.x + 1;
        let minimap_has_block = (app.layout_rects.minimap.y + 1
            ..app.layout_rects.minimap.y + app.layout_rects.minimap.height - 1)
            .any(|y| matches!(folded_buf[(mx, y)].symbol(), "█" | "▓"));
        assert!(minimap_has_block, "minimap viewport/diff markers missing");

        // Clicking row 0 (the first fold banner) expands fold 0!
        let fold_y = app.layout_rects.left_text_area.y;
        let fold_click = app.map_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: app.layout_rects.left_text_area.x + 4,
            row: fold_y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(fold_click, Action::ExpandFold(0));
        app.handle_action(fold_click);
        assert!(app.expanded_folds.contains(&0));

        // 2. Soft wrap renders `↪` continuation gutters cleanly.
        app.handle_action(Action::ToggleFoldUnchanged);
        app.handle_action(Action::ToggleSoftWrap);
        app.handle_action(Action::DiffNextHunk);
        let wrap_screen = render_to_text(&mut app, 90, 16);
        assert!(wrap_screen.contains("↪"), "soft wrap continuation missing:\n{wrap_screen}");

        // 3. Search bar renders live query and match counter.
        app.handle_action(Action::OpenSearch);
        for ch in "host".chars() {
            app.handle_action(Action::SearchChar(ch));
        }
        let search_screen = render_to_text(&mut app, 100, 16);
        assert!(search_screen.contains("/host"), "search prompt missing:\n{search_screen}");
        assert!(search_screen.contains("[1/2]"), "search counter missing:\n{search_screen}");
        app.handle_action(Action::SearchClear);

        // 4. Unified Git Diff view renders `--- a/`, `+++ b/`, and `@@` header.
        app.handle_action(Action::SetLayout(LayoutKind::Unified));
        let unified_screen = render_to_text(&mut app, 100, 18);
        assert!(unified_screen.contains("[Unified]"), "unified badge missing:\n{unified_screen}");
        assert!(unified_screen.contains("--- a/"), "unified old header missing:\n{unified_screen}");
        assert!(unified_screen.contains("+++ b/"), "unified new header missing:\n{unified_screen}");
        assert!(unified_screen.contains("@@ -"), "unified @@ header missing:\n{unified_screen}");

        // 5. Command Palette (`Ctrl+P`) & Keybind Help (`?`) modals render cleanly.
        app.handle_action(Action::OpenPalette);
        let pal_screen = render_to_text(&mut app, 100, 22);
        assert!(pal_screen.contains("Command Palette"), "palette missing:\n{pal_screen}");
        assert!(pal_screen.contains("Next Hunk"), "palette command missing:\n{pal_screen}");

        app.handle_action(Action::Dismiss);
        app.handle_action(Action::ToggleHelp);
        let help_screen = render_to_text(&mut app, 100, 24);
        assert!(help_screen.contains("Keybinds & Help"), "help modal missing:\n{help_screen}");
        assert!(help_screen.contains("Git Diff Navigation"), "help section missing:\n{help_screen}");
    }

    #[test]
    fn renders_custom_theme_border_style_whitespace_line_numbers_and_minimap_toggle() {
        use crate::config::settings::{BorderStyle, LineNumberStyle};

        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("\thello world\nsecond line\nthird line".to_string()));
        app.handle_action(Action::SetTheme("tokyonight".to_string()));
        app.show_whitespace = true;
        app.border_style = BorderStyle::Double;
        app.line_numbers = LineNumberStyle::Relative;
        app.show_minimap = false;

        let buf = render_to_buffer(&mut app, 100, 16);
        let screen = buffer_to_text(&buf);

        // Double border glyph `╔` rendered and tokyonight background applied.
        assert!(screen.contains("╔"), "double border missing:\n{screen}");
        assert_eq!(
            buf[(0, 0)].bg,
            crate::config::theme::Theme::bundled("tokyonight")
                .unwrap()
                .surface
                .background
                .to_color()
        );
        // Visible whitespace glyphs rendered for tab (`→`) and space (`·`).
        assert!(screen.contains("→"), "tab marker missing:\n{screen}");
        assert!(screen.contains("·"), "space marker missing:\n{screen}");
        // Minimap disabled -> minimap hitbox empty.
        assert_eq!(app.layout_rects.minimap, Rect::default());

        // Hamburger Menu renders live Theme row and Save Settings hint.
        app.handle_action(Action::ToggleMenu);
        let menu_screen = render_to_text(&mut app, 100, 26);
        assert!(menu_screen.contains("Theme:"), "theme menu row missing:\n{menu_screen}");
        assert!(menu_screen.contains("tokyonight"), "theme name missing:\n{menu_screen}");
        assert!(menu_screen.contains("Save Settings"), "save settings item missing:\n{menu_screen}");
    }

    #[test]
    fn renders_syntax_highlighting_over_git_diff_and_transform_modal_and_three_way_merge() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("pub fn old_val() -> u32 {\n    42\n}".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste("pub fn new_val() -> u32 {\n    99\n}".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.recompute_diff_now();

        // Inject a Lua statusline widget live and verify it renders in the header!
        app.handle_action(Action::EvalLua(
            "reflex.statusline(function() return '★PLUG' end)".to_string(),
        ));

        // Move cursor to line 1 so line 0 shows clean syntax foreground over Git diff wash.
        app.handle_action(Action::Move {
            motion: crate::action::Motion::Down,
            count: 1,
            extend_selection: false,
        });

        let buf = render_to_buffer(&mut app, 118, 18);
        let screen = buffer_to_text(&buf);
        assert!(screen.contains("│ Rust"), "syntax lang footer badge missing:\n{screen}");
        assert!(screen.contains("★PLUG"), "Lua statusline widget missing:\n{screen}");

        // Line 0 col 0 is `p` in `pub` -> syntax keyword foreground blended over removed_line_bg!
        let lx = app.layout_rects.left_text_area.x;
        let ly = app.layout_rects.left_text_area.y;
        assert_eq!(buf[(lx, ly)].fg, app.theme.syntax.keyword.to_color());
        assert_eq!(buf[(lx, ly)].bg, app.theme.diff.removed_line_bg.to_color());

        // Transform modal renders presets and target badge cleanly.
        app.handle_action(Action::OpenTransformModal);
        let tr_screen = render_to_text(&mut app, 110, 22);
        assert!(tr_screen.contains("Transform Pipeline"), "transform modal:\n{tr_screen}");
        assert!(tr_screen.contains("Format JSON"), "transform preset:\n{tr_screen}");
        app.close_modal();

        // 3-Way Merge layout renders [LOCAL], [MERGED], [REMOTE] & conflict badge cleanly.
        app.base_pane.editor.replace_all(
            "<<<<<<< LOCAL\nold\n||||||| BASE\nbase\n=======\nnew\n>>>>>>> REMOTE",
        );
        app.handle_action(Action::SetLayout(LayoutKind::ThreeWay));
        let merge_screen = render_to_text(&mut app, 116, 20);
        assert!(merge_screen.contains("3-Way Merge"), "3-way header:\n{merge_screen}");
        assert!(merge_screen.contains("1 conflict"), "conflict header:\n{merge_screen}");
        assert!(merge_screen.contains("[LOCAL]"), "LOCAL pane:\n{merge_screen}");
        assert!(merge_screen.contains("[MERGED]"), "MERGED pane:\n{merge_screen}");
        assert!(merge_screen.contains("[REMOTE]"), "REMOTE pane:\n{merge_screen}");
    }

    #[test]
    fn renders_hamburger_compare_mode_literal_toggle_and_strict_diff() {
        let mut app = AppState::new(AppConfig::default());
        app.handle_action(Action::Paste("hello abs\n\n\t hello abs".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Right));
        app.handle_action(Action::Paste("hello abs\n\t hello abs".to_string()));
        app.handle_action(Action::FocusPane(PaneId::Left));
        app.recompute_diff_now();

        // Open `[☰]` Menu -> Compare Mode row shows `[Git Diff] / Literal`.
        app.handle_action(Action::ToggleMenu);
        let menu_before = render_to_text(&mut app, 110, 26);
        assert!(menu_before.contains("Compare Mode:"), "menu:\n{menu_before}");
        assert!(menu_before.contains("[Git Diff] / Literal"), "menu:\n{menu_before}");

        // Activate Compare Mode (item index 1) -> switches live to Literal!
        app.handle_action(Action::MenuClickItem(1));
        let menu_after = render_to_text(&mut app, 110, 26);
        assert!(menu_after.contains("Git Diff / [Literal]"), "menu:\n{menu_after}");
        assert!(menu_after.contains("│ Literal │"), "header:\n{menu_after}");

        // Close menu and verify gutter shows ` ` on row 0, `~` on row 1, `-` on row 2.
        app.close_modal();
        let buf = render_to_buffer(&mut app, 110, 16);
        let gx = app.layout_rects.diff_gutter.x + 1;
        let inner_y = app.layout_rects.left_text_area.y;
        assert_eq!(buf[(gx, inner_y)].symbol(), " ");
        assert_eq!(buf[(gx, inner_y + 1)].symbol(), "~");
        assert_eq!(buf[(gx, inner_y + 2)].symbol(), "-");
    }
}
