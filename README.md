# Reflex

**Reflex** is a fast, keyboard-first, live side-by-side diff and text editor TUI built in **Rust + Ratatui**. It combines VS Code's editable split diff view with `btop`'s framed TrueColor polish, `yazi`'s floating modals & split TOML configuration, and `neovim`'s modal ergonomics.

> Looking for the full manual, complete shortcut/Ex-command reference, and hands-on walkthroughs? See **[`GUIDE.md`](GUIDE.md)**.

---

## Features

- **Instant Scratch Compare (Paste & Diff):** Launch `reflex` with no arguments, paste text into Pane `[A]` and Pane `[B]`, and watch Git-style line and intra-line diffs update live.
- **Direct File Editing & Atomic Save:** Open files from the CLI or the floating File Picker (`Ctrl+O`), edit directly in either split, and save atomically in place (`Ctrl+S` / `:w`). Saving a scratch buffer opens the **Save As** modal with path tab-completion and promotes it to a file-backed buffer.
- **Git-Style & Literal Comparison Modes:** Powered by `imara-diff` (Git Histogram & Myers algorithms) with aligned virtual filler rows (`╱╱╱╱`), intra-line word/character emphasis, hunk navigation (`]c`/`[c`, `Alt+↓`/`Alt+↑`), undoable hunk push/pull merging (`dp`/`do`, `Alt+→`/`Alt+←`), Unified Git Diff view (`@@ -a,b +c,d @@`), unchanged context folding (`-U3`), `.patch` export, and a live-toggleable **Literal Comparison** mode (`--literal` / `[☰]` Menu → `Compare Mode`) for strict line-by-line, character-by-character matching without shifting lines.
- **Vim-First + Live `[☰]` Hamburger Menu Toggle:** Starts in Vim modal mode (`NORMAL`/`INSERT`/`VISUAL`/`COMMAND`) with a 1-click / `F2` / `<Space> m` Hamburger Quick Menu to live-toggle **Vim ↔ Standard** mode, layouts, diff options, and themes—press `s` inside the menu to persist your toggles back to `reflex.toml`.
- **Deep Configurability & TrueColor Themes:** XDG TOML configuration (`reflex.toml`, `keymap.toml`, `theme.toml`) with partial overrides, a context-scoped multi-key chord engine, and 5 curated bundled themes (`btop-midnight`, `catppuccin-mocha`, `tokyonight`, `gruvbox-dark`, `nord`).
- **Syntax Highlighting Over Git Diffs:** Instant native syntax highlighting across 17+ languages (Rust, Python, JS/TS, JSON, TOML, YAML, Go, C/C++, Shell, SQL, HTML, CSS, Markdown, Lua, Diff) with file + scratch-content auto-detection blended harmoniously over Git diff washes.
- **Pane Transform Pipelines (`Ctrl+T` / `:! <cmd>`):** Pipe one or both panes through built-in instant transforms (Pretty/Sorted/Minified JSON, Strip ANSI, `sort -u`, Trim Whitespace) or external shell commands (`jq .`, `awk`, `sed`) as single atomic undoable edits.
- **Embedded Lua Plugins & Hooks (`init.lua`):** Register custom Ex & Command Palette commands (`reflex.command`), lifecycle hooks (`on_start`, `on_save`, `on_diff`, `on_open`, `on_mode`), and live header statusline widgets (`reflex.statusline`) in `~/.config/reflex/init.lua`, with `:lua` and `:reloadlua`.
- **3-Way Merge Mode & `git mergetool`:** Launch `reflex --merge LOCAL BASE REMOTE -o MERGED` (or `reflex LOCAL BASE REMOTE`) for a 3-column `LOCAL | MERGED | REMOTE` diff3 merge workspace with conflict jumping (`]x`/`[x`), 1-keystroke undoable resolution (`Alt+1/2/3/4`), and `:cq` abort exit code.

---

## Installation

### Quick Install (`curl | sh` — Linux & macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh
```

Install options:
```bash
# Pin a specific version or custom directory
curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --version v0.1.0 --dir /usr/local/bin

# Build from source via Cargo
curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --from-source

# Uninstall
curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh -s -- --uninstall
```

### Homebrew (macOS & Linux)

```bash
# Prebuilt release binary (once a v* tag release is published)
brew tap tafoya004/reflex https://github.com/tafoya004/reflex
brew install tafoya004/reflex/reflex

# Or build latest main right away with --HEAD
brew install --HEAD tafoya004/reflex/reflex
```

### Cargo (From Git or Local Source)

```bash
# Install directly from GitHub
cargo install --git https://github.com/tafoya004/reflex.git --locked

# Or build locally
cargo build --release
cargo install --path .
```

### Publishing a Release (Maintainers)

Pushing a semver tag triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to build cross-platform binaries (Linux x86_64/ARM64, macOS Apple Silicon/Intel, Windows x86_64), generate `checksums.txt`, create the GitHub Release, and automatically update [`Formula/reflex.rb`](Formula/reflex.rb):

```bash
git tag v0.1.0
git push origin v0.1.0
```

---

## Usage

```bash
# Open two empty scratch buffers (paste & compare)
reflex

# Compare and edit two files side-by-side
reflex old.toml new.toml

# Compare a file against a scratch buffer (paste into Pane B)
reflex config.toml

# Compare piped stdout against a file
cat response_a.json | reflex - response_b.json

# Compare two process substitutions
reflex <(curl -s https://example.com/v1) <(curl -s https://example.com/v2)

# Override layout, diff mode, theme, or config directory via CLI flags
reflex a.txt b.txt --vertical --ignore-whitespace --mode standard --theme tokyonight
reflex a.txt b.txt --config /path/to/custom/config-dir
```

### CLI Flags

| Flag | Description |
| :--- | :--- |
| `[LEFT] [RIGHT] [REMOTE]` | Optional file paths for panes (passing 3 files opens 3-Way Merge `LOCAL BASE REMOTE`; use `-` for stdin). |
| `--merge` | Open in 3-Way Merge mode (`LOCAL \| MERGED \| REMOTE`). |
| `-o, --output <MERGED>` | Output file path for 3-Way Merge (`git mergetool` `$MERGED`). |
| `--mode <vim\|standard>` | Override initial editor mode (defaults to `reflex.toml`). |
| `--vertical` | Start in Top/Bottom split layout instead of Side-by-Side. |
| `-w, --ignore-whitespace` | Ignore all whitespace when computing diffs. |
| `--literal` | Compare strictly line-by-line & character-by-character (no Git diff line alignment). |
| `--theme <THEME>` | Override TrueColor theme (`btop-midnight`, `catppuccin-mocha`, `tokyonight`, `gruvbox-dark`, `nord`, or a custom name from `themes/`). |
| `-c, --config <PATH>` | Override the configuration directory (or pass a specific `reflex.toml` path). |

---

## Configuration (`~/.config/reflex/`)

Reflex discovers configuration files in the following order:
1. `--config <PATH>` CLI flag
2. `$REFLEX_CONFIG_HOME`
3. `$XDG_CONFIG_HOME/reflex`
4. `~/.config/reflex` (or `%APPDATA%\reflex` on Windows)

```text
~/.config/reflex/
├── reflex.toml      # Editor, diff engine, UI layout & clipboard settings
├── keymap.toml      # Context-scoped custom keybindings & multi-key chords
├── theme.toml       # Optional partial TrueColor overrides on top of active theme
├── themes/          # Drop-in custom themes (<name>.toml)
└── init.lua         # Optional Lua custom commands, hooks & statusline widgets
```

All files and fields are **optional**—Reflex merges your partial overrides onto embedded defaults and shows a friendly warning toast (without crashing) if any TOML file contains a syntax error or typo.

> **Tip:** Press `F2` (or click `[☰]`) to adjust editor mode, layout, diff options, or theme live, then press **`s`** inside the menu (or run `:saveconfig`) to write your current settings straight to `reflex.toml`.

### `reflex.toml`

Full default reference (see [`config/default_reflex.toml`](config/default_reflex.toml)):

```toml
[editor]
mode = "vim"                  # "vim" | "standard"
tab_width = 4
expand_tabs = true
line_numbers = "absolute"     # "absolute" | "relative" | "none"
soft_wrap = false
show_whitespace = false
syntax_highlight = true
confirm_quit_dirty = true
sync_scroll = true

[diff]
compare_mode = "git_diff"     # "git_diff" | "literal"
algorithm = "histogram"       # "histogram" | "myers" | "patience"
intra_line = "word"           # "word" | "char" | "none"
debounce_ms = 25
ignore_whitespace = false
ignore_space_change = false
ignore_case = false
ignore_blank_lines = false
paired_modified = true
fold_unchanged = false
fold_context_lines = 3

[ui]
layout = "side_by_side"       # "side_by_side" | "top_bottom" | "unified"
border_style = "rounded"      # "rounded" | "plain" | "double" | "thick" | "none"
show_minimap = true
show_keyhints = true
mouse_enabled = true
theme = "btop-midnight"       # btop-midnight | catppuccin-mocha | tokyonight | gruvbox-dark | nord

[clipboard]
osc52_fallback = true
```

### `keymap.toml`

Keybindings map single keys or whitespace-separated multi-key chords to named actions, scoped by context (`[global]`, `[normal]`, `[insert]`, `[visual]`, `[standard]`, `[picker]`). See [`config/default_keymap.toml`](config/default_keymap.toml) for all defaults.

```toml
[global]
"f2"           = "menu.toggle"
"ctrl+s"       = "pane.save"
"ctrl+shift+s" = "pane.save_as"
"ctrl+o"       = "picker.open"
"ctrl+p"       = "palette.open"
"ctrl+q"       = "app.quit"
"f1"           = "help.toggle"

[normal]
"] c"          = "diff.next_hunk"
"[ c"          = "diff.prev_hunk"
"d o"          = "diff.obtain_hunk"
"d p"          = "diff.put_hunk"
"<space> m"    = "menu.toggle"
"<space> w"    = "ui.toggle_wrap"
"<space> t"    = "ui.theme_next"

[insert]
"j k"          = "vim.exit_to_normal"

[standard]
"alt+down"     = "diff.next_hunk"
"alt+up"       = "diff.prev_hunk"
"alt+right"    = "diff.push_to_right"
"alt+left"     = "diff.push_to_left"

[picker]
"ctrl+j"       = "picker.down"
"ctrl+k"       = "picker.up"
```

- Set any chord to `"noop"` (or `""`) to unbind a default shortcut.
- Press `?` or `F1` inside Reflex to view your active keybindings dynamically.

### `theme.toml` & Bundled Themes

Reflex ships with 5 curated TrueColor themes in [`config/themes/`](config/themes/):
- `btop-midnight` (default)
- `catppuccin-mocha`
- `tokyonight`
- `gruvbox-dark`
- `nord`

Switch themes live via the **`[☰]` Menu** (`Theme:` row), the **Command Palette** (`Ctrl+P` → `Switch Theme: ...`), or Vim Ex command `:theme tokyonight`.

To tweak individual colors without rewriting an entire palette, place a partial `~/.config/reflex/theme.toml`:

```toml
[borders]
active = "#89b4fa"
modal  = "#cba6f7"

[surface]
filler_char = "╱"

[diff]
added_line_bg     = "#1e3a2f"
added_inline_bg   = "#2d6a4f"
removed_line_bg   = "#3d1e2a"
removed_inline_bg = "#7f2b3e"
```

To add a brand-new named theme selectable in the menu and Command Palette, drop a `.toml` file into `~/.config/reflex/themes/<name>.toml`.

---

## Git Difftool & Mergetool Integration

Register Reflex as your interactive `git difftool` and `git mergetool` in `~/.gitconfig`:

```ini
[diff]
    tool = reflex
[difftool]
    prompt = false
[difftool "reflex"]
    cmd = reflex "$LOCAL" "$REMOTE"

[merge]
    tool = reflex
[mergetool]
    prompt = false
[mergetool "reflex"]
    cmd = reflex --merge "$LOCAL" "$BASE" "$REMOTE" -o "$MERGED"
    trustExitCode = true
```

Then inspect, edit, or resolve merge conflicts directly in your terminal:

```bash
git difftool
git difftool HEAD~1 -- src/main.rs
git mergetool
```

---

## Lua Plugins & Hooks (`~/.config/reflex/init.lua`)

Drop an optional `init.lua` inside your config directory to define custom commands, statusline widgets, and lifecycle hooks (hot-reload anytime with `:reloadlua` or run inline snippets with `:lua <code>`):

```lua
-- Custom Ex command (:upperpane) — also appears in Ctrl+P Command Palette
reflex.command("upperpane", "Convert active pane to UPPERCASE", function()
    local txt = reflex.get_text("active")
    reflex.set_text("active", string.upper(txt))
    reflex.notify("Uppercased active pane", "success")
end)

-- Lifecycle hooks: on_start, on_save, on_diff, on_open, on_mode
reflex.on("on_save", function(ctx)
    reflex.notify("Saved " .. ctx.path .. " (" .. tostring(ctx.lines) .. " lines)", "success")
end)

-- Dynamic header statusline widget
reflex.statusline(function(info)
    if info.merge_mode then
        return info.conflicts == 0 and "✓ Clean Merge" or ("!" .. tostring(info.conflicts) .. "c")
    end
    return info.hunks == 0 and "✓ Identical" or nil
end)
```
