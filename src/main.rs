mod action;
mod app;
mod buffer;
mod config;
mod diff;
mod input;
mod io;
mod plugin;
mod syntax;
mod ui;

use std::io::{self as stdio, Read, Stdout};
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::action::Action;
use crate::app::{AppConfig, AppState, EditorModeKind};

/// Reflex — Interactive split-screen diff & text editor TUI.
#[derive(Debug, Parser)]
#[command(name = "reflex", version, about)]
struct Cli {
    /// Optional left pane file path (or `LOCAL` in 3-way merge; use `-` for stdin).
    #[arg(value_name = "LEFT")]
    left: Option<PathBuf>,

    /// Optional right pane file path (or `BASE` in 3-way merge when 3 files are provided).
    #[arg(value_name = "RIGHT")]
    right: Option<PathBuf>,

    /// Optional 3rd file path (`REMOTE`) — providing 3 files opens 3-Way Merge (`LOCAL | BASE | REMOTE`).
    #[arg(value_name = "REMOTE")]
    remote: Option<PathBuf>,

    /// Open in 3-Way Merge mode (`LOCAL | MERGED | REMOTE`, compatible with `git mergetool`).
    #[arg(long)]
    merge: bool,

    /// Output path for 3-Way Merge result (e.g. `-o "$MERGED"` in `git mergetool`).
    #[arg(short = 'o', long, value_name = "MERGED")]
    output: Option<PathBuf>,

    /// Override initial editing mode (`vim` or `standard`; defaults to reflex.toml).
    #[arg(long, value_enum)]
    mode: Option<CliEditorMode>,

    /// Arrange splits vertically (Top/Bottom) instead of Side-by-Side.
    #[arg(long)]
    vertical: bool,

    /// Ignore all whitespace when computing diffs.
    #[arg(short = 'w', long)]
    ignore_whitespace: bool,

    /// Compare strictly line-by-line & character-by-character (no Git diff line alignment).
    #[arg(long)]
    literal: bool,

    /// Override TrueColor theme (e.g. `btop-midnight`, `catppuccin-mocha`, `tokyonight`, `gruvbox-dark`, `nord`).
    #[arg(long, value_name = "THEME")]
    theme: Option<String>,

    /// Override configuration directory (or path to a specific `reflex.toml` file).
    #[arg(short = 'c', long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum CliEditorMode {
    Vim,
    Standard,
}

impl From<CliEditorMode> for EditorModeKind {
    fn from(value: CliEditorMode) -> Self {
        match value {
            CliEditorMode::Vim => EditorModeKind::Vim,
            CliEditorMode::Standard => EditorModeKind::Standard,
        }
    }
}

/// Restores terminal state cleanly. Safe to invoke multiple times (e.g., panic hook + `Drop`).
pub fn restore_terminal() {
    let mut stdout = stdio::stdout();
    let _ = execute!(
        stdout,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
    let _ = disable_raw_mode();
}

/// RAII wrapper managing raw mode, alternate screen, mouse capture, bracketed paste,
/// and a panic hook so crashes never leave the user's terminal corrupted.
pub struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    pub fn enter(mouse_enabled: bool) -> stdio::Result<Self> {
        install_panic_hook();

        enable_raw_mode()?;
        let mut stdout = stdio::stdout();
        let setup = if mouse_enabled {
            execute!(
                stdout,
                EnterAlternateScreen,
                EnableMouseCapture,
                EnableBracketedPaste
            )
        } else {
            execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)
        };
        if let Err(err) = setup {
            restore_terminal();
            return Err(err);
        }

        let backend = CrosstermBackend::new(stdout);
        let mut terminal = match Terminal::new(backend) {
            Ok(term) => term,
            Err(err) => {
                restore_terminal();
                return Err(err);
            }
        };

        if let Err(err) = terminal.clear() {
            restore_terminal();
            return Err(err);
        }

        Ok(Self { terminal })
    }

    pub fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.terminal.show_cursor();
        restore_terminal();
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        restore_terminal();
        previous(panic_info);
    }));
}

fn read_stdin_if_requested(
    left: &Option<PathBuf>,
    right: &Option<PathBuf>,
) -> stdio::Result<Option<String>> {
    let wants_stdin = left.as_ref().is_some_and(|p| p.as_os_str() == "-")
        || right.as_ref().is_some_and(|p| p.as_os_str() == "-");
    if !wants_stdin {
        return Ok(None);
    }
    let mut buf = String::new();
    stdio::stdin().read_to_string(&mut buf)?;
    Ok(Some(buf))
}

fn run_event_loop(guard: &mut TerminalGuard, app: &mut AppState) -> stdio::Result<()> {
    let poll_interval = Duration::from_millis(16);

    while !app.should_quit {
        app.poll_diff_results();
        app.tick();

        if app.needs_redraw {
            guard.terminal_mut().draw(|frame| ui::render(frame, app))?;
            app.needs_redraw = false;
        }

        if !event::poll(poll_interval)? {
            continue;
        }

        let action = match event::read()? {
            Event::Key(key) => app.map_key_event(key),
            Event::Mouse(mouse) => app.map_mouse_event(mouse),
            Event::Paste(text) => Action::Paste(text),
            Event::Resize(w, h) => Action::Resize(w, h),
            Event::FocusGained | Event::FocusLost => Action::Noop,
        };

        app.handle_action(action);
        app.poll_diff_results();
    }

    Ok(())
}

fn main() -> stdio::Result<()> {
    let cli = Cli::parse();
    let loaded = config::load(cli.config.as_deref(), cli.theme.as_deref());
    for warning in &loaded.warnings {
        eprintln!("reflex: warning: {warning}");
    }

    let merge_mode = cli.merge || cli.remote.is_some() || cli.output.is_some();
    let (left_path, base_path, right_path) = if merge_mode {
        // In 3-way merge mode: positional order is `LOCAL BASE REMOTE`.
        (cli.left, cli.right, cli.remote)
    } else {
        (cli.left, None, cli.right)
    };

    let stdin_content = read_stdin_if_requested(&left_path, &right_path)?;
    let cli_mode = cli.mode.map(EditorModeKind::from);
    let mouse_enabled = loaded.settings.ui.mouse_enabled;
    let app_cfg = AppConfig {
        left_path,
        base_path,
        right_path,
        merge_output_path: cli.output,
        merge_mode,
        stdin_content,
        editor_mode: cli_mode.unwrap_or(loaded.settings.editor.mode),
        vertical: cli.vertical,
        ignore_whitespace: cli.ignore_whitespace,
        literal: cli.literal,
    };

    let mut app = AppState::from_loaded(app_cfg, loaded, cli_mode);
    let mut guard = TerminalGuard::enter(mouse_enabled)?;
    let result = run_event_loop(&mut guard, &mut app);
    drop(guard);
    result?;
    if app.exit_code != 0 {
        std::process::exit(app.exit_code);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_defaults_and_flags() {
        let default_cli = Cli::try_parse_from(["reflex"]).expect("parse default args");
        assert!(default_cli.left.is_none());
        assert!(default_cli.right.is_none());
        assert_eq!(default_cli.mode, None);
        assert!(!default_cli.vertical);
        assert!(!default_cli.ignore_whitespace);
        assert!(default_cli.theme.is_none());
        assert!(default_cli.config.is_none());

        let full_cli = Cli::try_parse_from([
            "reflex",
            "a.txt",
            "b.txt",
            "--mode",
            "standard",
            "--vertical",
            "--ignore-whitespace",
            "--theme",
            "tokyonight",
            "--config",
            "/tmp/custom-reflex",
        ])
        .expect("parse full args");
        assert_eq!(full_cli.left, Some(PathBuf::from("a.txt")));
        assert_eq!(full_cli.right, Some(PathBuf::from("b.txt")));
        assert_eq!(full_cli.mode, Some(CliEditorMode::Standard));
        assert!(full_cli.vertical);
        assert!(full_cli.ignore_whitespace);
        assert_eq!(full_cli.theme.as_deref(), Some("tokyonight"));
        assert_eq!(full_cli.config, Some(PathBuf::from("/tmp/custom-reflex")));

        let merge_cli = Cli::try_parse_from([
            "reflex",
            "--merge",
            "local.rs",
            "base.rs",
            "remote.rs",
            "-o",
            "merged.rs",
        ])
        .expect("parse 3-way merge args");
        assert!(merge_cli.merge);
        assert_eq!(merge_cli.left, Some(PathBuf::from("local.rs")));
        assert_eq!(merge_cli.right, Some(PathBuf::from("base.rs")));
        assert_eq!(merge_cli.remote, Some(PathBuf::from("remote.rs")));
        assert_eq!(merge_cli.output, Some(PathBuf::from("merged.rs")));
    }
}
