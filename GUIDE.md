# Reflex — Complete Feature Guide, Manual & Testing Walkthrough

> A complete reference covering every feature, shortcut, Ex command, configuration option, plugin API, and hands-on test scenario in **Reflex**.

---

## Table of Contents

1. [Installation & Launching Reflex (CLI Reference)](#1-installation--launching-reflex-cli-reference)
2. [Understanding the TUI Layout & Mouse Controls](#2-understanding-the-tui-layout--mouse-controls)
3. [Editing Modes (Vim-First & Standard Mode)](#3-editing-modes-vim-first--standard-mode)
4. [Live Git-Style Diff Engine, Hunk Merging & Layouts](#4-live-git-style-diff-engine-hunk-merging--layouts)
5. [Files, Atomic Saving, Clipboard & Floating Modals](#5-files-atomic-saving-clipboard--floating-modals)
6. [Search & Unchanged Context Folding](#6-search--unchanged-context-folding)
7. [Syntax Highlighting](#7-syntax-highlighting)
8. [Pane Transform Pipelines](#8-pane-transform-pipelines)
9. [Lua Plugin & Hook API (`init.lua`)](#9-lua-plugin--hook-api-initlua)
10. [3-Way Merge Mode & Git Integration (`difftool` / `mergetool`)](#10-3-way-merge-mode--git-integration-difftool--mergetool)
11. [Configuration & Themes (`reflex.toml`, `keymap.toml`, `theme.toml`)](#11-configuration--themes-reflextoml-keymaptoml-themetoml)
12. [Complete Vim Ex (`:`) Command Reference](#12-complete-vim-ex--command-reference)
13. [Hands-On Testing Lab (Try Every Feature Step by Step)](#13-hands-on-testing-lab-try-every-feature-step-by-step)

---

## 1. Installation & Launching Reflex (CLI Reference)

### Install & Run

```bash
# Quick install (Linux / macOS — downloads prebuilt release binary with SHA256 check)
curl -fsSL https://raw.githubusercontent.com/tafoya004/reflex/main/install.sh | sh

# Homebrew (macOS / Linux)
brew tap tafoya004/reflex https://github.com/tafoya004/reflex
brew install tafoya004/reflex/reflex

# Cargo (from GitHub or local source)
cargo install --git https://github.com/tafoya004/reflex.git --locked

# Local development run / release build
cargo run -- [ARGS...]
cargo build --release
```

### Everyday Launch Patterns

```bash
# 1. Instant Scratch Compare (two empty editable buffers — paste & diff live)
reflex

# 2. Compare and edit two files side-by-side
reflex old.toml new.toml

# 3. Compare a file on disk against a pasted scratch buffer
reflex config.toml

# 4. Compare piped command output against a file (use `-` for stdin)
cat response_a.json | reflex - response_b.json

# 5. Compare two command outputs using process substitution
reflex <(curl -s https://api.example.com/v1) <(curl -s https://api.example.com/v2)

# 6. 3-Way Merge (3 positional files automatically open 3-Way Merge mode)
reflex local.rs base.rs remote.rs

# 7. 3-Way Merge with explicit output target (git mergetool style)
reflex --merge local.rs base.rs remote.rs -o merged.rs

# 8. Override layout, mode, diff options, theme, or config directory
reflex a.rs b.rs --mode standard --vertical --ignore-whitespace --theme tokyonight
reflex a.rs b.rs --config /tmp/my-reflex-config
```

### All CLI Flags

| Flag / Argument | Description |
| :--- | :--- |
| `[LEFT]` | Optional file path for Pane `[A]` (or `LOCAL` in 3-way merge). Use `-` to read from stdin; omit for an empty scratch buffer. |
| `[RIGHT]` | Optional file path for Pane `[B]` (or `BASE` when 3 files / `--merge` are passed). |
| `[REMOTE]` | Optional 3rd file path (`REMOTE`). Supplying 3 paths automatically activates 3-Way Merge mode (`LOCAL \| MERGED \| REMOTE`). |
| `--merge` | Explicitly start in 3-Way Merge mode. |
| `-o, --output <MERGED>` | Output file bound to the center `[MERGED]` pane in 3-Way Merge mode (ideal for `git mergetool`). |
| `--mode <vim\|standard>` | Override startup editing mode (overrides `reflex.toml`). |
| `--vertical` | Start in Top/Bottom split layout instead of Side-by-Side. |
| `-w, --ignore-whitespace` | Ignore all whitespace differences when diffing (`git diff -w`). |
| `--literal` | Start in **Literal** comparison mode (strict line-by-line & character-by-character, no line shifting). |
| `--theme <THEME>` | Override TrueColor theme (`btop-midnight`, `catppuccin-mocha`, `tokyonight`, `gruvbox-dark`, `nord`, or a custom theme in `themes/`). |
| `-c, --config <PATH>` | Override configuration directory (or pass a specific `reflex.toml` file path). |
| `-h, --help` / `-V, --version` | Show CLI usage or version. |

---

## 2. Understanding the TUI Layout & Mouse Controls

```text
╭─ [☰] Reflex v0.1.0 ──── Side-by-Side │ Git Histogram │ 3 hunks (+4 -2) ──── [NORMAL] ─╮
╭─ [A] old.toml ● ──────────── 48 lines ─╮   ╭─ [B] new.toml ────────────── 50 lines ─╮╭─╮
│  1 │ [server]                          │   │  1 │ [server]                          ││░│
│  2 │ host = "127.0.0.1"                │ ~ │  2 │ host = "0.0.0.0"                  ││▓│
│  · │ ╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱╱ │ + │  3 │ workers = 8                       ││█│
╰─ UTF-8 │ LF │ Ln 2, Col 15 │ TOML ─────╯   ╰─ UTF-8 │ LF │ Ln 2, Col 15 │ TOML ─────╯╰─╯
 [F2/☰] Menu  []c/[c] Hunks  [dp/do] Merge  [/] Find  [Ctrl+P] Palette  [:w/Ctrl+S] Save
```

### Visual Elements

- **Top Header Bar:**
  - **`[☰]`** clickable menu trigger (also `F2` or `<Space> m`).
  - **Center status:** Active layout (`Side-by-Side`, `Top-Bottom`, `Unified`, `3-Way Merge`), diff algorithm (`Git Histogram` / `Git Myers`), live hunk count + `+N -M` diffstat (or conflict count in 3-Way Merge), active flags (`-w`, `-i`, `unlinked`, `wrap`, `fold`), and any dynamic **Lua `reflex.statusline`** widgets.
  - **Mode Badge (top-right):** `[NORMAL]`, `[INSERT]`, `[VISUAL]`, `[V-LINE]`, `[COMMAND]`, or `[STANDARD]`.
- **Pane Borders & Metadata:**
  - Bright accent border highlights the focused pane; dimmed border marks inactive pane(s).
  - Top-left: Pane tag (`[A]`/`[B]`, or `[LOCAL]`/`[MERGED]`/`[REMOTE]`), filename or `[Scratch]` / `[Stdin]`, and dirty indicator (`●`).
  - Top-right: Live line count (or conflict count in `[MERGED]`).
  - Bottom-left: Encoding (`UTF-8`), line ending (`LF`/`CRLF`), cursor (`Ln X, Col Y`), and detected syntax language (`Rust`, `JSON`, `TOML`, etc.).
- **Two-Layer Git Diff + Syntax Highlighting:**
  - Subtle red/green background wash for removed/added/modified lines.
  - Brighter red/green background emphasis on exact changed inline words/tokens.
  - Syntax token foreground colors blended cleanly over diff backgrounds.
  - Diagonal-hatched filler rows (`╱╱╱╱`) keep unchanged anchor lines aligned horizontally across splits.
- **Center Diff Gutter (`+` / `-` / `~` / `⋯` / `┆`):** Per-row diff symbol (`┆` when synchronized scrolling is unlocked).
- **Right-Edge Diff Minimap Rail:** `btop`-style overview rail showing added/removed/modified/conflict density across the entire file plus the live viewport thumb.
- **Bottom Footer Bar:** Switches automatically between mode-aware keyhints, pending chord/operator indicators, live `/` search bar, Vim `:` Ex command bar, and status messages.
- **Bottom-Right Toasts:** Non-intrusive auto-expiring notifications for saves, copies, transforms, theme switches, config warnings, and Lua plugin messages.

### Mouse Controls (Enabled by Default)

| Mouse Action | Effect |
| :--- | :--- |
| Click **`[☰]`** in top-left header | Open or close the Hamburger Quick Menu. |
| Click inside any pane | Focus that pane and move cursor to the exact clicked line & column (Unicode/wide-char/tab/soft-wrap aware). |
| Click a folded row (`─── N unchanged lines ───`) | Expand that folded region immediately. |
| Drag the **Center Diff Gutter** | Resize the Left/Right (or Top/Bottom) split ratio (15%–85%). |
| Click or drag the **Right Minimap Rail** | Jump or smoothly scrub to any position in the document. |
| Mouse Scroll Wheel | Scroll panes, Unified View, or active modals (Menu, File Picker, Command Palette, Transform Modal, Help). |
| Click items / buttons in modals | Select or activate Menu items, Confirm buttons, or double-click File Picker / Palette / Transform entries. |

---

## 3. Editing Modes (Vim-First & Standard Mode)

Reflex starts in **Vim Modal Mode** by default and lets you toggle live between **Vim** and **Standard** mode at any time without losing edits, cursor position, or undo history:
- Press **`Alt+M`**
- Or open **`[☰]` Menu** (`F2` / click `[☰]`) → select **`Editor Mode`** → press `Enter` or click
- Or run **`:mode standard`** / **`:mode vim`**

### Global Shortcuts (Work in Both Modes)

| Shortcut | Action |
| :--- | :--- |
| `F2` / Click `[☰]` | Toggle Hamburger Quick Menu |
| `Ctrl+P` | Open floating Command Palette |
| `F1` (or `?` in Vim Normal) | Open / close dynamic Keybind Help |
| `Alt+M` | Toggle Vim ↔ Standard mode live |
| `Ctrl+O` | Open floating File Picker into active pane |
| `Ctrl+S` | Save active pane (opens Save As for Scratch/Stdin buffers) |
| `Ctrl+Shift+S` | Save active pane As... |
| `Ctrl+T` | Open floating Pane Transform Pipeline modal |
| `Ctrl+Tab` | Switch focus to next pane (`[A] ↔ [B]`, or cycles `LOCAL → MERGED → REMOTE`) |
| `Ctrl+w h/l/w` (or arrows) | Focus Left / Right / Toggle pane |
| `Ctrl+Shift+C` | Copy entire active pane to system clipboard (+ OSC 52 fallback) |
| `Ctrl+Shift+V` | Paste system clipboard & replace entire active pane (single undo step) |
| `Ctrl+Shift+X` | Swap Panes `[A ↔ B]` |
| `F3` / `Shift+F3` | Next / Previous search match |
| `Ctrl+Q` | Quit (opens Save/Discard/Cancel modal if any pane has unsaved changes) |

### Vim Modal Mode Reference

#### Normal Mode Motions & Edits
| Keys | Action |
| :--- | :--- |
| `h` `j` `k` `l` / Arrows | Move left / down / up / right (supports numeric counts, e.g. `5j`, `3w`) |
| `w` `b` `e` | Word forward / backward / word end |
| `0` `^` `$` | Line start / first non-whitespace / line end |
| `gg` / `G` / `{N}G` / `{N}gg` | Document start / end / jump to line `N` |
| `f{c}` `F{c}` `t{c}` `T{c}` | Find / till character forward or backward on current line |
| `Ctrl+d` / `Ctrl+u` | Half-page down / up |
| `Ctrl+f` / `Ctrl+b` / `PgDn` / `PgUp` | Full page down / up |
| `i` `a` `I` `A` `o` `O` | Enter Insert mode (before/after cursor, line start/end, open line below/above) |
| `v` / `V` | Enter characterwise Visual / linewise Visual-Line mode |
| `:` | Enter Ex Command bar |
| `x` / `X` / `s` / `S` | Delete char under/before cursor / substitute char / substitute line |
| `r{c}` | Replace character under cursor with `{c}` |
| `d{motion}` `c{motion}` `y{motion}` | Delete / Change / Yank with any motion (`dw`, `cw`, `y$`, `df)`, etc.) |
| `dd` `cc` `yy` (with counts, e.g. `2dd`) | Delete / Change / Yank whole line(s) |
| `D` / `C` / `Y` | Delete to EOL / Change to EOL / Yank line |
| `p` / `P` | Paste internal Vim register after / before cursor |
| `J` | Join current line with next line |
| `u` / `Ctrl+r` | Undo / Redo (per pane, with typing coalescing & atomic paste/merge/transform undo) |
| `/` / `n` / `N` | Open live search / Next match / Previous match |
| `<Space> m` | Toggle `[☰]` Quick Menu |
| `<Space> f` | Open File Picker |
| `<Space> x` | Open Transform Pipeline modal |
| `<Space> w` | Toggle soft line wrapping |
| `<Space> s` | Swap Panes `[A ↔ B]` |
| `<Space> y` / `<Space> p` | Copy entire active pane / Paste & replace active pane |
| `<Space> :` | Open Command Palette |

#### Insert Mode
- Type directly; `Esc` or `Ctrl+[` returns to Normal mode.
- `Ctrl+Left` / `Ctrl+Right` jump words.
- Terminal **Bracketed Paste** inserts large multi-line snippets in a single atomic undoable operation without triggering keymaps.

#### Visual Mode (`v` / `V`)
- Extend selection with any Vim motion (`h/j/k/l`, `w/b/e`, `0/^/$`, `gg/G`, `f/F/t/T`).
- `d`/`x` delete, `c`/`s` change, `y` yank, `p` replace selection with register, `Esc` exit to Normal.

### Standard Mode Reference

| Shortcut | Action |
| :--- | :--- |
| Type directly | Insert text immediately |
| Arrows / `Ctrl+Left`/`Right` / `Home`/`End` / `Ctrl+Home`/`End` | Move by char, word, line, or document (`+ Shift` extends selection) |
| `Ctrl+A` | Select all in active pane |
| `Ctrl+Z` / `Ctrl+Y` (or `Ctrl+Shift+Z`) | Undo / Redo |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / Cut / Paste selection (OS clipboard + OSC 52 fallback) |
| `Ctrl+F` | Open live search bar |
| `Alt+↓` / `Alt+↑` | Next / Previous diff hunk |
| `Alt+→` / `Alt+←` | Push hunk Left `[A]` → Right `[B]` / Right `[B]` → Left `[A]` |
| `Alt+1` / `2` / `3` / `4` | Resolve 3-way merge conflict (Local / Base / Remote / Both) |

---

## 4. Live Git-Style Diff Engine, Hunk Merging & Layouts

### Real-Time Non-Blocking Diff Engine
- Powered by **`imara-diff`** (Git's exact Histogram & Myers algorithms) running on a background worker thread with ~25ms debouncing and `O(1)` `ropey::Rope` cloning so typing stays smooth on large files.
- Computes accurate Git hunk headers (`@@ -a,b +c,d @@`), `+N -M` diffstats, and intra-line word/character diffs (with a 2,000-char per-line safety cap for minified files).

### Layouts (Switch via `[☰]` Menu, `Ctrl+P`, or `:layout <name>`)
1. **Side-by-Side (`:layout side`):** Classic two-column aligned split with center diff gutter and filler rows (`╱╱╱╱`).
2. **Top-Bottom (`:layout vertical` or `--vertical`):** Stacked horizontal splits — great for narrow terminals or long lines.
3. **Unified Git Diff (`:layout unified`):** Full-width classic Git patch stream with `--- a/`, `+++ b/`, `@@ -a,b +c,d @@` headers, dual line numbers, red/green washes, inline token highlights, and syntax highlighting.
4. **3-Way Merge (`:layout merge` or `--merge`):** Three-column `LOCAL | MERGED | REMOTE` workspace (details in Section 10).

### Diff Navigation, Merging & Patches

| Vim Mode | Standard Mode | Action |
| :--- | :--- | :--- |
| `]c` / `Alt+↓` | `Alt+↓` | Jump to next diff hunk (wraps around) |
| `[c` / `Alt+↑` | `Alt+↑` | Jump to previous diff hunk (wraps around) |
| `dp` | `Alt+→` / `Alt+←` | **Diff Put:** push hunk from active pane → opposite pane |
| `do` | `Alt+←` / `Alt+→` | **Diff Obtain:** pull hunk from opposite pane → active pane |
| `Alt+→` | `Alt+→` | Push hunk Left `[A]` → Right `[B]` |
| `Alt+←` | `Alt+←` | Push hunk Right `[B]` → Left `[A]` |
| `:patch` | `Ctrl+P` → Copy Patch | Copy standard unified Git `.patch` to clipboard |
| `:exportpatch [path]` | `[☰]` Menu → Export `.patch` | Save standard unified Git `.patch` to a file |

All hunk merges are **single atomic undoable edits** (`u` / `Ctrl+Z` reverts a merge in one step).

### Live Diff & View Options
- **Compare Mode (`[Git Diff] / Literal`):** Toggle in `[☰]` Menu (`Compare Mode`), `Ctrl+P`, `--literal`, or `:compare literal|git` / `:set literal`.
  - **Git Diff (default):** Aligns shifted lines across hunks using Histogram/Myers.
  - **Literal:** Strictly compares Line `N` vs Line `N` character-for-character (exact whitespace, tabs, and case, with no shifting or re-alignment).
- **Diff Style:** Toggle **Git Paired (`~`)** (modified lines paired horizontally with inline highlights) vs **Strict (`-/+`)** (removed rows then added rows).
- **Ignore Whitespace (`-w`):** Toggle via `[☰]` Menu, `Ctrl+P`, or `:set iwhite`.
- **Ignore Case (`-i`):** Toggle via `Ctrl+P` or `:set icase`.
- **Algorithm:** Switch live between Git **Histogram**, **Myers**, and **Patience** (`:algo histogram|myers|patience` or `Ctrl+P`).
- **Sync Scroll:** Toggle synchronized vertical scrolling (`[☰]` Menu, `:sync` / `:nosync`).
- **Soft Wrap:** Wrap long lines with `↪` continuation gutters while keeping Left/Right row heights aligned (`<Space> w`, `[☰]` Menu, `:set wrap`).
- **Display Toggles:** Visible whitespace (`·` spaces, `→` tabs via `:set list`), Line numbers (`absolute` → `relative` → `none` via `:set rnu`), Border styles (`rounded` / `plain` / `double` / `thick` / `none`), and Diff Minimap rail toggle (`Ctrl+P`).

---

## 5. Files, Atomic Saving, Clipboard & Floating Modals

### `[☰]` Hamburger Quick Menu (`F2`, `<Space> m`, or Click `[☰]`)
Contains live toggles (stay open when toggled) and quick actions:
- **Live Toggles:** Editor Mode (`[Vim] / Std`), Compare Mode (`[Git Diff] / Literal`), Diff View, Diff Style, Ignore Space, Sync Scroll, Soft Wrap, Fold Unchanged, Syntax Color, Theme (`←`/`→` or `Enter` cycles themes).
- **Quick Actions:** Open File, Save Pane, Save Pane As, Export `.patch`, Transform Pipe, Copy Pane, Paste Replace, Swap Panes, Save Settings (`s`), Command Palette, Keybinds & Help, Quit.
- **Persist Preferences:** Press **`s`** anywhere inside the menu (or run `:saveconfig`) to atomically write your current live toggles to `reflex.toml`.

### Floating File Picker (`Ctrl+O`, `<Space> f`, or `:e`)
- Directory browser with live **fuzzy filename filtering** (just start typing!), directory navigation (`Enter` / `Right` opens, `Left` / `Backspace` on empty query goes to parent `..`), hidden dotfiles toggle (`Ctrl+H` / `Alt+H`), and a **live file preview pane** (gracefully detects binary files).
- Loads the chosen file directly into whichever pane currently has focus.

### Atomic Saving & Safety Guards
- **File-backed buffers:** `Ctrl+S` / `:w` writes to a sibling temporary file and atomically `rename()`s over the target path so a crash never corrupts your file.
- **Scratch / Stdin buffers:** `Ctrl+S` / `:w` opens the centered **Save As** modal with **Tab path completion** and directory resolution; saving promotes the buffer to a file-backed buffer.
- **Overwrite Protection:** Prompts `Overwrite` / `Cancel` if Save As targets a different existing file.
- **External Disk-Change Detection:** Tracks file `mtime`/size; if the file changed on disk outside Reflex, saving prompts `Reload` / `Overwrite` / `Cancel`.
- **Dirty Quit Confirmation:** Pressing `Ctrl+Q` with unsaved buffers prompts `[S] Save` / `[D] Discard` / `[C] Cancel`. (In Vim Ex mode, `:q` warns on dirty buffers; `:q!` discards immediately.)

### Clipboard (`arboard` + OSC 52 Fallback)
- Automatically uses native OS clipboard (X11, Wayland, macOS, Windows) and transparently falls back to **OSC 52** terminal escape sequences (including `tmux` passthrough) so copying works over SSH and inside tmux!

### Command Palette (`Ctrl+P`) & Dynamic Help (`?` / `F1`)
- **Command Palette:** Fuzzy-search every built-in action, theme switcher, transform preset, merge command, AND every custom Lua command registered via `reflex.command(...)`.
- **Keybind Help:** Scrollable cheatsheet tailored to your active mode (Vim vs Standard) plus a live dump of your resolved `keymap.toml` bindings.

---

## 6. Search & Unchanged Context Folding

### In-Pane & Cross-Pane Search
- Open with **`/`** (Vim Normal) or **`Ctrl+F`** (Standard).
- Live incremental match highlighting across the active pane or **both panes** (and `[MERGED]` in 3-Way mode), with match counter (`[2/7]`).
- Inside the search bar:
  - **`Tab`** or **`Alt+S`**: Toggle scope (`Both Panes` ↔ `Active Pane`).
  - **`Alt+C`**: Toggle case sensitivity (`[aa]` ↔ `[Aa]`).
  - **`Enter`**: Confirm & jump to match (`Shift+Enter` jumps backward).
  - **`Esc`**: Clear search query and highlights.
- After closing search input: **`n` / `N`** (Vim) or **`F3` / `Shift+F3`** (Global) step through matches; **`:noh`** clears highlights. Jumping to a match inside a folded region automatically expands that fold!

### Unchanged Context Folding (`-U3`)
- Collapse long stretches of identical lines down to 3 lines of context around each diff hunk (`─── 42 unchanged lines (Enter/Click to expand) ───`).
- Controls:
  - **`zM`**: Enable folding and collapse all unchanged regions.
  - **`zR`**: Expand all folded regions.
  - **`za` / `zo` / `Enter` / Mouse Click**: Expand (or re-collapse) the fold at cursor.
  - **`[☰]` Menu** → `Fold Unchanged` or **`:set fold`**.

---

## 7. Syntax Highlighting

Reflex includes a built-in zero-latency syntax highlighter (`src/syntax/mod.rs`) that blends semantic token foreground colors harmoniously over Git diff backgrounds without obscuring diff washes or inline change highlights.

### Supported Languages (17+)
`Rust`, `Python`, `JavaScript`, `TypeScript`, `JSON`, `TOML`, `YAML`, `Go`, `C`, `C++`, `Shell` (`sh`/`bash`/`zsh`), `SQL`, `HTML`/`XML`, `CSS`, `Markdown`, `Lua`, `Diff`/`Patch`, plus `Plain`.

### Automatic Detection (Even on Scratch Buffers!)
- Detects from file extension and well-known filenames (`Cargo.toml`, `Makefile`, `Dockerfile`, `.zshrc`).
- For **Scratch** and **Stdin** buffers without a filename, automatically inspects shebangs (`#!/usr/bin/env python3`) and content signatures (JSON objects, TOML tables, Rust `fn`/`use`, Python `def`/`import`, Lua `local`/`reflex.`, Go `package`, TypeScript, Markdown, Unified Diffs).

### Controls
- Toggle live: `[☰]` Menu → **`Syntax Color`**, Command Palette → `Toggle Syntax Highlighting`, or **`:set syntax`** / **`:set nosyntax`**.
- Override language manually: **`:syntax rust`**, **`:syntax json`**, **`:syntax auto`** (restore auto-detection), or **`:syntax off`**.
- Persist default in `reflex.toml`: `[editor] syntax_highlight = true`.
- Customize token colors in `theme.toml` under `[syntax]` (`keyword`, `string`, `comment`, `number`, `type_name`, `function`, `operator`, `constant`, `attribute`, `punctuation`).

---

## 8. Pane Transform Pipelines

Normalize, format, sort, clean, or filter one or both panes before comparing — **every transform is a single atomic undoable step** (`u` / `Ctrl+Z` restores the original buffer instantly!).

### Opening the Floating Transform Modal
- Press **`Ctrl+T`** (Global), **`<Space> x`** (Vim Normal), **`[☰]` Menu → `Transform Pipe...`**, or **`Ctrl+P` → `Transform Pane Pipeline...`**.
- Press **`Tab`** inside the modal to switch target between **`Active Pane`** and **`Both Panes [A & B]`**.
- Select a preset with `↑`/`↓` + `Enter`, **OR** type any custom shell command (e.g. `jq -S .`, `awk '{print $1}'`, `sed 's/foo/bar/g'`, `sort -u`) and press `Enter`!

### Built-In Instant Transforms (Zero External Dependencies)

| Preset Name (`:transform <name>`) | What It Does |
| :--- | :--- |
| `json` | Pretty-print valid JSON (2-space indent) |
| `jsonsort` | Pretty-print JSON **and recursively sort all object keys** (amazing for diffing API responses!) |
| `minify` | Compact valid JSON to a single line |
| `ansi` | Strip ANSI CSI/OSC color & terminal escape sequences (great for diffing CLI logs!) |
| `sort` | Sort lines lexicographically (A → Z) |
| `uniq` | Sort & deduplicate lines (`sort -u`) |
| `reverse` | Reverse line order (`tac`) |
| `trim` | Strip trailing spaces and tabs from every line |
| `noblank` | Remove empty / whitespace-only lines |
| `upper` | Convert entire buffer to UPPERCASE |
| `lower` | Convert entire buffer to lowercase |

### Ex Commands for Pipelines

```vim
:! jq -S .                  " Pipe active pane through external `jq -S .`
:pipe sort -u               " Pipe active pane through external `sort -u`
:pipeboth jq -S .           " Pipe BOTH panes through `jq -S .`
:!both tr 'a-z' 'A-Z'       " Pipe BOTH panes through `tr`
:transform jsonsort         " Run built-in sorted JSON formatter on active pane
:transform jsonsort both    " Run built-in sorted JSON formatter on BOTH panes
:transform ansi both        " Strip ANSI escape codes from BOTH panes
```

External shell pipelines stream stdin/stdout asynchronously on dedicated threads with a **5-second safety timeout** so a hanging filter never freezes Reflex.

---

## 9. Lua Plugin & Hook API (`init.lua`)

Reflex embeds a fast, sandboxed Lua 5.4-subset runtime with an instruction step limit (preventing infinite loops from hanging the editor). On startup, Reflex automatically loads **`<config_dir>/init.lua`** (default `~/.config/reflex/init.lua`).

### Interactive Lua Ex Commands
- **`:lua <code>`**: Execute any Lua snippet live inside the running session (e.g. `:lua reflex.set("theme", "tokyonight")`).
- **`:reloadlua`**: Hot-reload `init.lua` without restarting Reflex.

### Complete `reflex.*` Lua API

| Function | Description |
| :--- | :--- |
| `reflex.command(name, [desc,] fn)` | Registers a custom Ex command `:<name> [arg]` **and** adds it to the `Ctrl+P` Command Palette. Callback signature: `function(arg, info)`. |
| `reflex.on(event, fn)` | Registers a lifecycle hook. Events: `"on_start"`, `"on_save"` (`{pane, path, lines}`), `"on_diff"` (`{hunks, added, removed, modified}`), `"on_open"` (`{pane, path, lines}`), `"on_mode"` (`{mode}`). |
| `reflex.statusline(fn)` | Registers a dynamic header statusline widget. `function(info)` returns a string to render in the top header (or `nil`/`false` to hide). |
| `reflex.notify(msg, [level])` | Shows a toast notification (`"info"`, `"success"`, `"warning"`, `"error"`). |
| `reflex.get_text([pane])` | Returns full text of `"active"` (default), `"left"`, `"right"`, or `"base"`. |
| `reflex.set_text([pane,] text)` | Atomically replaces text of `"active"`, `"left"`, `"right"`, or `"base"` (undoable!). |
| `reflex.get_info()` | Returns live table: `{ active_pane, mode, layout, theme, left_title, right_title, base_title, hunks, added, removed, modified, merge_mode, conflicts }`. |
| `reflex.set(key, value)` | Mutates live settings: `"theme"`, `"compare_mode"`, `"soft_wrap"`, `"syntax_highlight"`, `"ignore_whitespace"`, `"ignore_case"`, `"sync_scroll"`, `"show_minimap"`, `"fold_unchanged"`, `"mode"`, `"layout"`. |
| `reflex.action(action_name)` | Dispatches any named Reflex action from `keymap.toml` (e.g. `"diff.next_hunk"`, `"pane.swap"`). |

### Supported Lua Standard Library
`type`, `tostring`, `tonumber`, `pairs`, `ipairs`, `pcall`, `assert`, `error`, `print` (shows toast), `string.{len, sub, lower, upper, find, gsub, rep, reverse, trim, startswith, endswith, split, format}`, `table.{insert, remove, concat, sort}`, `math.{abs, floor, ceil, min, max, sqrt, pi, huge}`.

### Example `~/.config/reflex/init.lua`

```lua
-- 1. Custom command `:sortlines` (also appears in Ctrl+P Command Palette)
reflex.command("sortlines", "Sort lines in active pane via Lua", function()
    local txt = reflex.get_text("active")
    local lines = string.split(txt, "\n")
    table.sort(lines)
    reflex.set_text("active", table.concat(lines, "\n"))
    reflex.notify("Sorted " .. tostring(#lines) .. " lines!", "success")
end)

-- 2. Custom command `:wrapbanner <title>`
reflex.command("wrapbanner", "Prepend a banner comment", function(arg)
    local title = arg ~= "" and arg or "HEADER"
    local cur = reflex.get_text("active")
    reflex.set_text("active", "-- === " .. title .. " ===\n" .. cur)
    reflex.notify("Added banner: " .. title, "info")
end)

-- 3. Lifecycle hooks
reflex.on("on_save", function(ctx)
    reflex.notify("Saved " .. ctx.path .. " (" .. tostring(ctx.lines) .. "L)", "success")
end)

reflex.on("on_diff", function(stats)
    if stats.hunks == 0 then
        -- buffers match!
    end
end)

-- 4. Dynamic header statusline badge
reflex.statusline(function(info)
    if info.merge_mode then
        if info.conflicts == 0 then
            return "✓ Merge Clean"
        end
        return "⚡ " .. tostring(info.conflicts) .. " conflicts"
    end
    if info.hunks == 0 then
        return "✓ Identical"
    end
    return nil
end)
```

---

## 10. 3-Way Merge Mode & Git Integration (`difftool` / `mergetool`)

### How 3-Way Merge Works
Launch with 3 files (`reflex LOCAL BASE REMOTE`) or explicit `--merge` (`reflex --merge LOCAL BASE REMOTE -o MERGED`), or switch interactively via `:layout merge` / `[☰]` Menu:
1. Reflex runs its built-in **diff3 3-way merge engine**:
   - Non-overlapping changes from `LOCAL` and `REMOTE` are **auto-merged cleanly**.
   - Identical changes on both sides auto-resolve cleanly.
   - True diverging edits emit clear diff3 conflict blocks in the editable center `[MERGED]` pane:
     ```text
     <<<<<<< LOCAL
     ... local version ...
     ||||||| BASE
     ... common ancestor ...
     =======
     ... remote version ...
     >>>>>>> REMOTE
     ```
2. `[LOCAL]` (left) and `[REMOTE]` (right) highlight their changes against `BASE`, while `[MERGED]` (center) color-codes conflict headers and LOCAL/BASE/REMOTE sections and displays a live conflict counter in both the header and minimap.

### 3-Way Merge Shortcuts & Commands

| Shortcut | Ex Command | Action |
| :--- | :--- | :--- |
| `]x` / `]c` | — | Jump to next conflict block in `[MERGED]` |
| `[x` / `[c` | — | Jump to previous conflict block in `[MERGED]` |
| `Alt+1` | `:take local` | Resolve conflict under cursor using **LOCAL** |
| `Alt+2` | `:take base` | Resolve conflict under cursor using **BASE** |
| `Alt+3` | `:take remote` | Resolve conflict under cursor using **REMOTE** |
| `Alt+4` | `:take both` | Resolve conflict keeping **LOCAL + REMOTE** |
| `u` / `Ctrl+Z` | — | Undo any conflict resolution in 1 step (restores conflict markers!) |
| `Ctrl+Tab` / `Ctrl+w h/l` | — | Move focus across `[LOCAL]`, `[MERGED]`, `[REMOTE]` |
| `Ctrl+S` / `:wq` | `:w` / `:wq` | Save `[MERGED]` to `-o <MERGED>` and exit with code `0` |
| — | `:cq` / `:cquit` | Abort merge and exit with code **`1`** (tells `git mergetool` merge was aborted) |

### Configuring `~/.gitconfig` for `git difftool` & `git mergetool`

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

---

## 11. Configuration & Themes (`reflex.toml`, `keymap.toml`, `theme.toml`)

### Config Directory Discovery Order
1. `--config <PATH>` CLI flag
2. `$REFLEX_CONFIG_HOME`
3. `$XDG_CONFIG_HOME/reflex`
4. `~/.config/reflex` (or `%APPDATA%\reflex` on Windows)

```text
~/.config/reflex/
├── reflex.toml      # Editor, diff, UI & clipboard preferences
├── keymap.toml      # Context-scoped custom keybindings & multi-key chords
├── theme.toml       # Optional partial TrueColor overrides on top of active theme
├── themes/          # Drop-in custom named themes (<name>.toml)
└── init.lua         # Optional Lua commands, lifecycle hooks & statusline widgets
```

All files and keys are optional — invalid TOML never crashes Reflex and shows a friendly warning toast while falling back to defaults.

### Bundled TrueColor Themes
- `btop-midnight` (default)
- `catppuccin-mocha`
- `tokyonight`
- `gruvbox-dark`
- `nord`

Switch live via `[☰]` Menu (`Theme:` row), `Ctrl+P` (`Switch Theme: ...`), or `:theme <name>` / `:theme next` / `:theme prev`.

### Customizing `keymap.toml`
Contexts: `[global]`, `[normal]`, `[insert]`, `[visual]`, `[standard]`, `[picker]`.
- Bind multi-key chords with spaces: `"<space> t" = "ui.theme_next"`, `"j k" = "vim.exit_to_normal"`.
- Unbind any default shortcut by mapping it to `"noop"` or `""`.
- All bindable action names include:
  - **App/Modals:** `app.quit`, `app.force_quit`, `menu.toggle`, `menu.save_config`, `palette.open`, `help.toggle`, `dismiss`, `transform.open`, `lua.reload`
  - **Panes/Files:** `pane.save`, `pane.save_as`, `pane.save_all`, `pane.toggle_focus`, `pane.focus_left`, `pane.focus_base`, `pane.focus_right`, `pane.swap`, `pane.copy_all`, `pane.paste_replace`, `pane.copy_selection`, `pane.cut_selection`, `pane.paste`, `picker.open`, `picker.close`, `picker.up`, `picker.down`, `picker.page_up`, `picker.page_down`, `picker.activate`, `picker.parent`, `picker.toggle_hidden`
  - **Mode & UI:** `mode.toggle`, `mode.vim`, `mode.standard`, `ui.toggle_wrap`, `ui.toggle_layout`, `ui.layout_side_by_side`, `ui.layout_top_bottom`, `ui.layout_unified`, `ui.layout_three_way`, `ui.toggle_sync_scroll`, `ui.toggle_fold`, `ui.toggle_fold_at_cursor`, `ui.expand_all_folds`, `ui.collapse_all_folds`, `ui.toggle_whitespace`, `ui.toggle_syntax`, `ui.cycle_line_numbers`, `ui.cycle_border_style`, `ui.toggle_minimap`, `ui.theme_next`, `ui.theme_prev`, `ui.reset_split`
  - **Diff & 3-Way Merge:** `diff.next_hunk`, `diff.prev_hunk`, `diff.put_hunk`, `diff.obtain_hunk`, `diff.push_to_right`, `diff.push_to_left`, `diff.toggle_compare_mode`, `diff.toggle_ignore_whitespace`, `diff.toggle_ignore_case`, `diff.toggle_pairing`, `diff.refresh`, `diff.copy_patch`, `diff.export_patch`, `merge.next_conflict`, `merge.prev_conflict`, `merge.take_local`, `merge.take_base`, `merge.take_remote`, `merge.take_both`, `merge.abort`
  - **Search/Cursor/Editing:** `search.open`, `search.next`, `search.prev`, `search.clear`, `cursor.{left,right,up,down,line_start,first_non_ws,line_end,doc_start,doc_end,word_forward,word_backward,word_end,page_up,page_down,half_page_up,half_page_down}`, `edit.{undo,redo,select_all}`, `vim.{enter_insert,enter_insert_after,enter_insert_line_start,enter_insert_line_end,open_below,open_above,enter_visual,enter_visual_line,enter_command,exit_to_normal}`

---

## 12. Complete Vim Ex (`:`) Command Reference

| Command | Action |
| :--- | :--- |
| `:<N>` (e.g. `:42`) | Jump to line `N` |
| `:w` / `:w <path>` | Save active pane / Save As `<path>` |
| `:wa` | Save all file-backed panes |
| `:q` / `:q!` / `:confirm q` | Quit / Force quit / Quit with confirmation modal |
| `:wq` / `:wq!` | Save active pane and quit |
| `:cq` / `:cquit` | Abort 3-way merge with non-zero exit code (`1`) |
| `:e` / `:e <path>` | Open File Picker / Load `<path>` into active pane |
| `:swap` | Swap Left `[A]` and Right `[B]` panes |
| `:mode vim` / `:mode standard` | Switch editing mode live |
| `:layout side\|vertical\|unified\|merge` | Switch split layout (or `:merge` / `:3way`) |
| `:diffupdate` | Force immediate diff recomputation |
| `:dp` / `:diffput` | Push hunk from active pane → opposite pane |
| `:do` / `:diffget` | Pull hunk from opposite pane → active pane |
| `:patch [path]` / `:exportpatch [path]` | Copy or export unified Git `.patch` |
| `:algo histogram\|myers\|patience` | Switch Git diff algorithm |
| `:compare git\|literal` / `:set literal` | Switch between Git Diff and strict line-by-line / char-by-char Literal comparison |
| `:sync` / `:nosync` | Enable / disable synchronized scrolling |
| `:set iwhite` / `:set icase` | Toggle ignore whitespace (`-w`) / ignore case (`-i`) |
| `:set wrap` / `:set fold` | Toggle soft wrap / unchanged context folding (`-U3`) |
| `:set list` / `:set rnu` | Toggle visible whitespace / cycle line numbers |
| `:set syntax` / `:syntax <lang\|auto\|off>` | Toggle syntax highlighting or set language |
| `:! <cmd>` / `:pipe <cmd>` | Pipe active pane through external shell command |
| `:pipeboth <cmd>` / `:!both <cmd>` | Pipe BOTH panes through external shell command |
| `:transform <preset> [both]` | Run built-in transform (`json`, `jsonsort`, `minify`, `ansi`, `sort`, `uniq`, `reverse`, `trim`, `noblank`, `upper`, `lower`) |
| `:take local\|base\|remote\|both` | Resolve 3-way merge conflict under cursor |
| `:theme <name\|next\|prev>` | Switch TrueColor theme live |
| `:saveconfig` | Persist current live settings to `reflex.toml` |
| `:noh` | Clear search highlights |
| `:lua <code>` / `:reloadlua` | Run inline Lua snippet / hot-reload `init.lua` |
| `:<custom_lua_cmd> [arg]` | Execute a user command registered via `reflex.command(...)` |
| `:help` | Toggle Keybind Help modal |

---

## 13. Hands-On Testing Lab (Try Every Feature Step by Step)

### Part A — Automated Test Suite (Rust)

Run the full built-in suite (91 unit + UI + end-to-end integration tests):

```bash
# Run all 91 tests
cargo test

# Run tests with stdout output visible
cargo test -- --nocapture

# Run strict linter check
cargo clippy --all-targets -- -D warnings

# Run targeted test groups by feature
cargo test syntax::              # Syntax highlighting & auto-detection
cargo test diff::                # Git Histogram/Myers diff, alignment, folding, merge, patch, diff3
cargo test io::transform::       # Built-in JSON/ANSI/sort transforms & external shell pipes
cargo test plugin::              # Embedded Lua VM, step-limit guard, init.lua hooks & commands
cargo test section9_             # Full AppState integration tests for all Section 9 features
cargo test ui::tests::           # Ratatui TestBackend visual rendering & mouse hitbox checks
```

### Part B — Interactive Sandbox Walkthrough (Try Everything Live!)

Run this setup script to create a self-contained `/tmp/reflex-lab` playground with sample files, custom config, and an `init.lua` plugin:

```bash
mkdir -p /tmp/reflex-lab/cfg/themes

# 1. Sample Rust files for syntax + diff + hunk merging
cat <<'EOF' > /tmp/reflex-lab/old.rs
// Server config v1
pub struct Config {
    pub host: &'static str,
    pub port: u16,
    pub timeout: u64,
}

pub fn default_config() -> Config {
    Config {
        host: "127.0.0.1",
        port: 8080,
        timeout: 30,
    }
}
EOF

cat <<'EOF' > /tmp/reflex-lab/new.rs
// Server config v2
pub struct Config {
    pub host: &'static str,
    pub port: u16,
    pub read_timeout: u64,
    pub write_timeout: u64,
}

pub fn default_config() -> Config {
    Config {
        host: "0.0.0.0",
        port: 8080,
        read_timeout: 15,
        write_timeout: 15,
    }
}
EOF

# 2. Minified unsorted JSON files for Transform Pipeline testing
echo '{"version":1,"server":{"port":8080,"host":"127.0.0.1"},"debug":false}' > /tmp/reflex-lab/api_a.json
echo '{"debug":true,"server":{"host":"0.0.0.0","port":8080},"version":2}' > /tmp/reflex-lab/api_b.json

# 3. 3-Way Merge sample files (LOCAL / BASE / REMOTE)
printf "header\nshared_line\nport = 8080\nkeep_me\nlog_level = info\n" > /tmp/reflex-lab/base.toml
printf "header_local\nshared_line\nport = 9000\nkeep_me\nlog_level = info\n" > /tmp/reflex-lab/local.toml
printf "header\nshared_line\nport = 7070\nkeep_me\nlog_level = debug\n" > /tmp/reflex-lab/remote.toml

# 4. Sample init.lua plugin
cat <<'EOF' > /tmp/reflex-lab/cfg/init.lua
reflex.command("banner", "Insert a top banner line", function(arg)
    local title = arg ~= "" and arg or "REVIEWED"
    local text = reflex.get_text("active")
    reflex.set_text("active", "// === " .. title .. " ===\n" .. text)
    reflex.notify("Added banner: " .. title, "success")
end)

reflex.on("on_save", function(ctx)
    reflex.notify("Lua on_save: " .. ctx.path .. " (" .. tostring(ctx.lines) .. "L)", "success")
end)

reflex.statusline(function(info)
    if info.merge_mode then
        return info.conflicts == 0 and "★ MERGE READY" or ("★ " .. tostring(info.conflicts) .. "C")
    end
    return "★ " .. tostring(info.hunks) .. "h"
end)
EOF
```

Now walk through these **7 interactive tests** (if running from a local git clone instead of an installed `reflex` binary, replace `reflex` with `cargo run --`):

#### Test 1 — Live Side-by-Side Diff, Syntax Highlighting, Hunk Merging & Folding
```bash
reflex /tmp/reflex-lab/old.rs /tmp/reflex-lab/new.rs --config /tmp/reflex-lab/cfg
```
1. Notice Rust syntax colors (`pub`, `struct`, `"127.0.0.1"`, `8080`, comments) blended cleanly over the Git diff washes, plus `★ 4h` from `init.lua` in the top header!
2. Press **`]c`** to jump to hunk 1, then press **`dp`** to push hunk 1 from Left → Right, then press **`Ctrl+w l`** and **`u`** to undo it cleanly.
3. Press **`zM`** to collapse unchanged context lines, then click the fold banner (or press **`zR`**) to expand.
4. Press **`F2`** (or click **`[☰]`**): toggle **Editor Mode** (`Vim ↔ Standard`), cycle **Theme** (`tokyonight`, `gruvbox-dark`, `nord`), cycle **Diff View** (`Side-by-Side` → `Top-Bottom` → `Unified` → `3-Way Merge`), and press **`s`** to save your settings to `/tmp/reflex-lab/cfg/reflex.toml`.
5. Drag the **center gutter** with your mouse to resize the split, and click/drag the **right minimap** to scrub.

#### Test 2 — Instant Scratch Paste & Save As
```bash
reflex
```
1. Press **`i`** (enter Insert mode) and paste any JSON or code snippet into `[A]`.
2. Press **`Esc`**, **`Ctrl+Tab`** to focus `[B]`, press **`i`**, and paste a slightly modified version — watch live diffs and automatic language detection kick in immediately!
3. Press **`Ctrl+S`** → the **Save As** modal appears with Tab path completion. Save to `/tmp/reflex-lab/scratch_out.txt` and notice `[Scratch]` promotes to `scratch_out.txt`.

#### Test 3 — Pane Transform Pipelines (JSON Sorting + External Shell Filter)
```bash
reflex /tmp/reflex-lab/api_a.json /tmp/reflex-lab/api_b.json
```
1. Both files are 1-line minified JSON with keys in different orders (hard to diff!).
2. Press **`Ctrl+T`** to open the Transform Pipeline modal.
3. Press **`Tab`** so the header says **`Target: Both Panes [A & B]`**.
4. Press **`↓`** to select **`Format JSON (sorted keys for clean diffs)`** and press **`Enter`**.
5. Both panes instantly reformat & sort keys — only the 3 real value changes (`debug`, `host`, `version`) light up!
6. Try an external CLI filter: press **`:! tr 'a-z' 'A-Z'`** + `Enter`, then press **`u`** to undo it in one keystroke.

#### Test 4 — Lua Plugins (`init.lua`), Inline `:lua` & Hot Reload
```bash
reflex /tmp/reflex-lab/old.rs /tmp/reflex-lab/new.rs --config /tmp/reflex-lab/cfg
```
1. Press **`:banner LGTM`** + `Enter` → inserts `// === LGTM ===` at the top of `[A]` and shows a toast!
2. Press **`Ctrl+P`** and type `banner` → notice your custom Lua command appears inside the Command Palette!
3. Press **`:lua reflex.set("theme", "gruvbox-dark")`** + `Enter` → switches theme live from Lua!
4. Press **`Ctrl+S`** to save and watch your `on_save` Lua hook toast fire.
5. Edit `/tmp/reflex-lab/cfg/init.lua` in another terminal and run **`:reloadlua`** to reload without restarting.

#### Test 5 — 3-Way Merge Mode & `git mergetool` Exit Code
```bash
reflex --merge /tmp/reflex-lab/local.toml /tmp/reflex-lab/base.toml /tmp/reflex-lab/remote.toml -o /tmp/reflex-lab/merged.toml --config /tmp/reflex-lab/cfg
```
1. Notice `header_local` (from LOCAL) and `log_level = debug` (from REMOTE) **auto-merged cleanly**, while `port = 9000` vs `port = 7070` is highlighted as `1 conflict` in `[MERGED]`.
2. Press **`]x`** to jump to the conflict block.
3. Try **`Alt+1`** (Take LOCAL), press **`u`** (Undo!), try **`Alt+3`** (Take REMOTE), press **`u`**, then press **`Alt+4`** (Take BOTH).
4. Watch the header switch to **`✓ resolved`** and **`★ MERGE READY`**!
5. Press **`Ctrl+S`** to save `/tmp/reflex-lab/merged.toml`, or test aborting by typing **`:cq`** + `Enter` and running `echo $?` (prints `1`).

#### Test 6 — Piped Stdin Diff
```bash
printf "alpha\nbeta\ngamma\n" | reflex - /tmp/reflex-lab/base.toml
```
Verifies `[Stdin]` loads cleanly into Pane `[A]` and diffs live against `base.toml` in Pane `[B]`.

#### Test 7 — Literal Comparison Mode (Line-by-Line & Char-by-Char)
```bash
printf "hello abs\n\n\t hello abs" > /tmp/reflex-lab/lit_a.txt
printf "hello abs\n\t hello abs"   > /tmp/reflex-lab/lit_b.txt
reflex /tmp/reflex-lab/lit_a.txt /tmp/reflex-lab/lit_b.txt
```
1. In default **Git Diff** mode, Reflex aligns line 3 with line 2 and shows only **1 deleted blank line**.
2. Press **`F2`** (or click **`[☰]`**), move down to **`Compare Mode`**, and press **`Enter`** to switch to **`Git Diff / [Literal]`** (or launch directly with `--literal` / run `:compare literal`).
3. Watch the header switch to **`Literal`**: Line 1 matches, Line 2 (`""` vs `"\t hello abs"`) highlights every character as differing, and Line 3 (`"\t hello abs"` vs missing) marks as removed—no line shifting.

#### Cleanup Lab Files
```bash
rm -rf /tmp/reflex-lab
```
