use std::borrow::Cow;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::buffer::history::{EditKind, Position, UndoHistory};

/// How an active selection interprets its endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Standard half-open range `[start, end)` between anchor and cursor.
    Exclusive,
    /// Vim characterwise visual mode: inclusive of both anchor and cursor graphemes.
    Inclusive,
    /// Vim linewise visual mode (`V`): full lines between anchor line and cursor line.
    Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Punct,
}

fn classify_grapheme(g: &str) -> CharClass {
    let mut chars = g.chars();
    let Some(first) = chars.next() else {
        return CharClass::Whitespace;
    };
    if first.is_whitespace() {
        CharClass::Whitespace
    } else if first.is_alphanumeric() || first == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

/// Computes the display width of a single grapheme at a given visual column,
/// expanding tabs to the next `tab_width` tab stop.
pub fn grapheme_display_width(grapheme: &str, visual_col: usize, tab_width: usize) -> usize {
    if grapheme == "\t" {
        let tw = tab_width.max(1);
        tw - (visual_col % tw)
    } else {
        grapheme.width()
    }
}

/// Normalize `\r\n` and standalone `\r` line endings into `\n`.
pub fn normalize_line_endings(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

/// Unicode-safe, grapheme-aware plain-text editor backed by `ropey::Rope`.
#[derive(Debug, Clone)]
pub struct RopeEditor {
    rope: Rope,
    cursor: Position,
    selection_anchor: Option<Position>,
    selection_kind: SelectionKind,
    desired_visual_col: Option<usize>,
    scroll_y: usize,
    scroll_x: usize,
    tab_width: usize,
    history: UndoHistory,
}

impl Default for RopeEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl RopeEditor {
    pub fn new() -> Self {
        Self::from_str("")
    }

    pub fn from_str(text: &str) -> Self {
        let normalized = normalize_line_endings(text);
        Self {
            rope: Rope::from_str(&normalized),
            cursor: Position::default(),
            selection_anchor: None,
            selection_kind: SelectionKind::Exclusive,
            desired_visual_col: None,
            scroll_y: 0,
            scroll_x: 0,
            tab_width: 4,
            history: UndoHistory::new(),
        }
    }

    /// Cheap read access to the underlying `Rope` (`Rope::clone()` is `O(1)` via Arc nodes).
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_chars() == 0
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines().max(1)
    }

    pub fn cursor(&self) -> Position {
        self.cursor
    }

    #[allow(dead_code)]
    pub fn selection_anchor(&self) -> Option<Position> {
        self.selection_anchor
    }

    #[allow(dead_code)]
    pub fn selection_kind(&self) -> SelectionKind {
        self.selection_kind
    }

    pub fn has_selection(&self) -> bool {
        self.selection_anchor.is_some()
    }

    pub fn scroll_y(&self) -> usize {
        self.scroll_y
    }

    pub fn scroll_x(&self) -> usize {
        self.scroll_x
    }

    pub fn tab_width(&self) -> usize {
        self.tab_width
    }

    pub fn set_tab_width(&mut self, width: usize) {
        self.tab_width = width.clamp(1, 16);
    }

    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
    }

    #[allow(dead_code)]
    pub fn revision(&self) -> u64 {
        self.history.current_revision()
    }

    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
    }

    pub fn break_undo_coalescing(&mut self) {
        self.history.break_coalescing();
    }

    /// Returns line text without its trailing `\n` / `\r\n`.
    pub fn line_text(&self, line_idx: usize) -> Cow<'_, str> {
        if line_idx >= self.line_count() {
            return Cow::Borrowed("");
        }
        let slice = self.rope.line(line_idx);
        match slice.as_str() {
            Some(s) => Cow::Borrowed(s.trim_end_matches(['\n', '\r'])),
            None => {
                let mut owned = slice.to_string();
                while owned.ends_with('\n') || owned.ends_with('\r') {
                    owned.pop();
                }
                Cow::Owned(owned)
            }
        }
    }

    /// Number of Unicode grapheme clusters on `line_idx` (excluding trailing newline).
    pub fn line_grapheme_len(&self, line_idx: usize) -> usize {
        self.line_text(line_idx).graphemes(true).count()
    }

    /// Display column (0-indexed terminal cells) of `pos`.
    pub fn visual_col_at(&self, pos: Position) -> usize {
        let line = self.line_text(pos.line);
        let mut width = 0usize;
        for g in line.graphemes(true).take(pos.col) {
            width += grapheme_display_width(g, width, self.tab_width);
        }
        width
    }

    /// Display column (0-indexed terminal cells) of the current cursor.
    pub fn cursor_visual_col(&self) -> usize {
        self.visual_col_at(self.cursor)
    }

    /// Display width of the grapheme directly under the cursor (at least 1).
    pub fn cursor_grapheme_width(&self) -> usize {
        let line = self.line_text(self.cursor.line);
        let visual_col = self.cursor_visual_col();
        line.graphemes(true)
            .nth(self.cursor.col)
            .map(|g| grapheme_display_width(g, visual_col, self.tab_width).max(1))
            .unwrap_or(1)
    }

    /// Converts a display column on `line_idx` into the nearest grapheme index.
    pub fn grapheme_col_for_visual_col(
        &self,
        line_idx: usize,
        target_visual_col: usize,
        allow_past_eol: bool,
    ) -> usize {
        let line = self.line_text(line_idx);
        let mut visual = 0usize;
        let mut col = 0usize;
        for g in line.graphemes(true) {
            let gw = grapheme_display_width(g, visual, self.tab_width);
            if visual + gw > target_visual_col {
                return col;
            }
            visual += gw;
            col += 1;
        }
        if allow_past_eol {
            col
        } else {
            col.saturating_sub(1)
        }
    }

    /// Converts a `(line, grapheme_col)` position to an absolute `Rope` char index.
    pub fn position_to_char_idx(&self, pos: Position) -> usize {
        let line_idx = pos.line.min(self.line_count().saturating_sub(1));
        let line_start = self.rope.line_to_char(line_idx);
        let line = self.line_text(line_idx);
        let char_offset: usize = line
            .graphemes(true)
            .take(pos.col)
            .map(|g| g.chars().count())
            .sum();
        line_start + char_offset
    }

    /// Converts an absolute `Rope` char index back into a `(line, grapheme_col)` position.
    pub fn char_idx_to_position(&self, char_idx: usize) -> Position {
        let clamped = char_idx.min(self.rope.len_chars());
        let line_idx = self.rope.char_to_line(clamped);
        let line_start = self.rope.line_to_char(line_idx);
        let offset_chars = clamped.saturating_sub(line_start);
        let line = self.line_text(line_idx);

        let mut chars_seen = 0usize;
        let mut grapheme_col = 0usize;
        for g in line.graphemes(true) {
            if chars_seen >= offset_chars {
                break;
            }
            chars_seen += g.chars().count();
            grapheme_col += 1;
        }
        Position::new(line_idx, grapheme_col)
    }

    pub fn clamp_cursor(&mut self, allow_past_eol: bool) {
        let max_line = self.line_count().saturating_sub(1);
        self.cursor.line = self.cursor.line.min(max_line);
        let max_col = self.max_col_for_line(self.cursor.line, allow_past_eol);
        self.cursor.col = self.cursor.col.min(max_col);
    }

    fn max_col_for_line(&self, line_idx: usize, allow_past_eol: bool) -> usize {
        let len = self.line_grapheme_len(line_idx);
        if allow_past_eol {
            len
        } else {
            len.saturating_sub(1)
        }
    }

    pub fn set_cursor(&mut self, pos: Position, allow_past_eol: bool) {
        self.cursor = pos;
        self.clamp_cursor(allow_past_eol);
        self.desired_visual_col = Some(self.cursor_visual_col());
        self.history.break_coalescing();
    }

    pub fn set_cursor_visual(&mut self, line: usize, visual_col: usize, allow_past_eol: bool) {
        let clamped_line = line.min(self.line_count().saturating_sub(1));
        let col = self.grapheme_col_for_visual_col(clamped_line, visual_col, allow_past_eol);
        self.cursor = Position::new(clamped_line, col);
        self.desired_visual_col = Some(self.cursor_visual_col());
        self.history.break_coalescing();
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn start_selection(&mut self, kind: SelectionKind) {
        self.selection_anchor = Some(self.cursor);
        self.selection_kind = kind;
    }

    pub fn set_selection_kind(&mut self, kind: SelectionKind) {
        self.selection_kind = kind;
    }

    pub fn select_all(&mut self) {
        let last_line = self.line_count().saturating_sub(1);
        let last_col = self.line_grapheme_len(last_line);
        self.selection_anchor = Some(Position::new(0, 0));
        self.selection_kind = SelectionKind::Exclusive;
        self.cursor = Position::new(last_line, last_col);
        self.desired_visual_col = Some(self.cursor_visual_col());
        self.history.break_coalescing();
    }

    /// Returns the selected char range `[start_char, end_char)` in the rope, if any.
    pub fn selection_char_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let (start, end) = if anchor <= self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };

        match self.selection_kind {
            SelectionKind::Exclusive => {
                if start == end {
                    return None;
                }
                let s = self.position_to_char_idx(start);
                let e = self.position_to_char_idx(end);
                (s < e).then_some((s, e))
            }
            SelectionKind::Inclusive => {
                let s = self.position_to_char_idx(start);
                let end_line_len = self.line_grapheme_len(end.line);
                let e = if end.col < end_line_len {
                    self.position_to_char_idx(Position::new(end.line, end.col + 1))
                } else {
                    // Empty line or past EOL: include trailing newline if one exists.
                    let line_end = self.position_to_char_idx(Position::new(end.line, end_line_len));
                    (line_end + 1).min(self.rope.len_chars())
                };
                Some((s, e.max(s)))
            }
            SelectionKind::Line => {
                let start_line = start.line.min(self.line_count().saturating_sub(1));
                let end_line = end.line.min(self.line_count().saturating_sub(1));
                let s = self.rope.line_to_char(start_line);
                let e = if end_line + 1 < self.line_count() {
                    self.rope.line_to_char(end_line + 1)
                } else {
                    self.rope.len_chars()
                };
                Some((s, e))
            }
        }
    }

    /// Returns the grapheme selection span `[start_col, end_col)` on `line_idx` for rendering.
    /// `end_col` may equal `line_grapheme_len(line_idx) + 1` to indicate newline/EOL highlight.
    pub fn line_selection_cols(&self, line_idx: usize) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        let (start, end) = if anchor <= self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };

        if line_idx < start.line || line_idx > end.line {
            return None;
        }

        let line_len = self.line_grapheme_len(line_idx);
        match self.selection_kind {
            SelectionKind::Line => Some((0, line_len.max(1))),
            SelectionKind::Exclusive => {
                if start == end {
                    return None;
                }
                let s = if line_idx == start.line { start.col } else { 0 };
                let e = if line_idx == end.line {
                    end.col
                } else {
                    line_len + 1
                };
                (s < e).then_some((s, e))
            }
            SelectionKind::Inclusive => {
                let s = if line_idx == start.line { start.col } else { 0 };
                let e = if line_idx == end.line {
                    (end.col + 1).min(line_len.max(1))
                } else {
                    line_len + 1
                };
                Some((s, e.max(s + 1)))
            }
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection_char_range()?;
        Some(self.rope.slice(s..e).to_string())
    }

    fn prepare_move(&mut self, extend_selection: bool) {
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
                self.selection_kind = SelectionKind::Exclusive;
            }
        } else {
            self.selection_anchor = None;
        }
        self.history.break_coalescing();
    }

    pub fn move_left(&mut self, extend_selection: bool, wrap_lines: bool) {
        self.prepare_move(extend_selection);
        if self.cursor.col > 0 {
            self.cursor.col -= 1;
        } else if wrap_lines && self.cursor.line > 0 {
            self.cursor.line -= 1;
            self.cursor.col = self.line_grapheme_len(self.cursor.line);
        }
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    pub fn move_right(&mut self, extend_selection: bool, allow_past_eol: bool, wrap_lines: bool) {
        self.prepare_move(extend_selection);
        let max_col = self.max_col_for_line(self.cursor.line, allow_past_eol);
        if self.cursor.col < max_col {
            self.cursor.col += 1;
        } else if wrap_lines && self.cursor.line + 1 < self.line_count() {
            self.cursor.line += 1;
            self.cursor.col = 0;
        }
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    pub fn move_up(&mut self, count: usize, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let target_vcol = self
            .desired_visual_col
            .unwrap_or_else(|| self.cursor_visual_col());
        self.desired_visual_col = Some(target_vcol);
        self.cursor.line = self.cursor.line.saturating_sub(count);
        self.cursor.col =
            self.grapheme_col_for_visual_col(self.cursor.line, target_vcol, allow_past_eol);
    }

    pub fn move_down(&mut self, count: usize, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let target_vcol = self
            .desired_visual_col
            .unwrap_or_else(|| self.cursor_visual_col());
        self.desired_visual_col = Some(target_vcol);
        let max_line = self.line_count().saturating_sub(1);
        self.cursor.line = self.cursor.line.saturating_add(count).min(max_line);
        self.cursor.col =
            self.grapheme_col_for_visual_col(self.cursor.line, target_vcol, allow_past_eol);
    }

    pub fn move_line_start(&mut self, extend_selection: bool) {
        self.prepare_move(extend_selection);
        self.cursor.col = 0;
        self.desired_visual_col = Some(0);
    }

    pub fn move_first_non_whitespace(&mut self, extend_selection: bool) {
        self.prepare_move(extend_selection);
        let line = self.line_text(self.cursor.line);
        let col = line
            .graphemes(true)
            .position(|g| classify_grapheme(g) != CharClass::Whitespace)
            .unwrap_or(0);
        self.cursor.col = col;
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    pub fn move_line_end(&mut self, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        self.cursor.col = self.max_col_for_line(self.cursor.line, allow_past_eol);
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    pub fn move_doc_start(&mut self, extend_selection: bool) {
        self.prepare_move(extend_selection);
        self.cursor = Position::new(0, 0);
        self.desired_visual_col = Some(0);
    }

    pub fn move_doc_end(&mut self, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let last_line = self.line_count().saturating_sub(1);
        let col = if allow_past_eol {
            self.line_grapheme_len(last_line)
        } else {
            0
        };
        self.cursor = Position::new(last_line, col);
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    pub fn move_to_line(&mut self, line_idx: usize, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let max_line = self.line_count().saturating_sub(1);
        self.cursor.line = line_idx.min(max_line);
        self.cursor.col = self
            .cursor
            .col
            .min(self.max_col_for_line(self.cursor.line, allow_past_eol));
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    /// Vim `w` / Standard `Ctrl+Right`: move to the start of the next word.
    pub fn move_word_forward(&mut self, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let mut line_idx = self.cursor.line;
        let mut col = self.cursor.col;

        let line = self.line_text(line_idx);
        let graphemes: Vec<&str> = line.graphemes(true).collect();
        if col < graphemes.len() {
            let start_class = classify_grapheme(graphemes[col]);
            if start_class != CharClass::Whitespace {
                while col < graphemes.len() && classify_grapheme(graphemes[col]) == start_class {
                    col += 1;
                }
            }
            while col < graphemes.len() && classify_grapheme(graphemes[col]) == CharClass::Whitespace
            {
                col += 1;
            }
            if col < graphemes.len() {
                self.cursor = Position::new(line_idx, col);
                self.desired_visual_col = Some(self.cursor_visual_col());
                return;
            }
        }

        // Advance to next lines to find first non-whitespace grapheme.
        while line_idx + 1 < self.line_count() {
            line_idx += 1;
            let next_line = self.line_text(line_idx);
            let next_g: Vec<&str> = next_line.graphemes(true).collect();
            if next_g.is_empty() {
                self.cursor = Position::new(line_idx, 0);
                self.desired_visual_col = Some(0);
                return;
            }
            if let Some(pos) = next_g
                .iter()
                .position(|g| classify_grapheme(g) != CharClass::Whitespace)
            {
                self.cursor = Position::new(line_idx, pos);
                self.desired_visual_col = Some(self.cursor_visual_col());
                return;
            }
        }

        // Reached end of buffer.
        let last_line = self.line_count().saturating_sub(1);
        self.cursor = Position::new(last_line, self.max_col_for_line(last_line, allow_past_eol));
        self.desired_visual_col = Some(self.cursor_visual_col());
    }

    /// Vim `e`: move to the end of the current or next word.
    pub fn move_word_end(&mut self, extend_selection: bool, allow_past_eol: bool) {
        self.prepare_move(extend_selection);
        let mut line_idx = self.cursor.line;
        let mut col = self.cursor.col.saturating_add(1);

        loop {
            let line = self.line_text(line_idx);
            let graphemes: Vec<&str> = line.graphemes(true).collect();
            while col < graphemes.len() && classify_grapheme(graphemes[col]) == CharClass::Whitespace
            {
                col += 1;
            }
            if col < graphemes.len() {
                let cls = classify_grapheme(graphemes[col]);
                while col + 1 < graphemes.len() && classify_grapheme(graphemes[col + 1]) == cls {
                    col += 1;
                }
                self.cursor = Position::new(line_idx, col);
                self.desired_visual_col = Some(self.cursor_visual_col());
                return;
            }
            if line_idx + 1 >= self.line_count() {
                let last_line = self.line_count().saturating_sub(1);
                self.cursor =
                    Position::new(last_line, self.max_col_for_line(last_line, allow_past_eol));
                self.desired_visual_col = Some(self.cursor_visual_col());
                return;
            }
            line_idx += 1;
            col = 0;
        }
    }

    /// Vim `b` / Standard `Ctrl+Left`: move to the start of the previous word.
    pub fn move_word_backward(&mut self, extend_selection: bool) {
        self.prepare_move(extend_selection);
        let mut line_idx = self.cursor.line;
        let mut col = self.cursor.col;

        loop {
            let line = self.line_text(line_idx);
            let graphemes: Vec<&str> = line.graphemes(true).collect();
            let mut idx = col.min(graphemes.len());
            while idx > 0 && classify_grapheme(graphemes[idx - 1]) == CharClass::Whitespace {
                idx -= 1;
            }
            if idx > 0 {
                let cls = classify_grapheme(graphemes[idx - 1]);
                while idx > 1 && classify_grapheme(graphemes[idx - 2]) == cls {
                    idx -= 1;
                }
                self.cursor = Position::new(line_idx, idx - 1);
                self.desired_visual_col = Some(self.cursor_visual_col());
                return;
            }
            if line_idx == 0 {
                self.cursor = Position::new(0, 0);
                self.desired_visual_col = Some(0);
                return;
            }
            line_idx -= 1;
            col = self.line_grapheme_len(line_idx);
        }
    }

    /// Vim `f`/`F`/`t`/`T`: find target character on the current line.
    pub fn find_char_on_line(
        &mut self,
        target: char,
        forward: bool,
        till: bool,
        extend_selection: bool,
    ) -> bool {
        self.prepare_move(extend_selection);
        let line = self.line_text(self.cursor.line);
        let graphemes: Vec<&str> = line.graphemes(true).collect();
        let target_str = target.to_string();

        let found = if forward {
            let start = (self.cursor.col + 1).min(graphemes.len());
            graphemes[start..]
                .iter()
                .position(|g| *g == target_str)
                .map(|rel| start + rel)
                .map(|idx| if till { idx.saturating_sub(1) } else { idx })
        } else if self.cursor.col > 0 {
            graphemes[..self.cursor.col]
                .iter()
                .rposition(|g| *g == target_str)
                .map(|idx| if till { (idx + 1).min(graphemes.len().saturating_sub(1)) } else { idx })
        } else {
            None
        };

        if let Some(new_col) = found {
            self.cursor.col = new_col;
            self.desired_visual_col = Some(self.cursor_visual_col());
            true
        } else {
            false
        }
    }

    /// Adjusts `scroll_x` so the cursor stays horizontally visible inside the viewport.
    pub fn ensure_horizontal_visible(&mut self, viewport_width: usize) {
        if viewport_width > 0 {
            let vcol = self.cursor_visual_col();
            let gw = self.cursor_grapheme_width().min(viewport_width);
            if vcol < self.scroll_x {
                self.scroll_x = vcol;
            } else if vcol + gw > self.scroll_x + viewport_width {
                self.scroll_x = (vcol + gw).saturating_sub(viewport_width);
            }
        }
    }

    /// Adjusts `scroll_y` and `scroll_x` so the cursor stays inside the visible viewport.
    pub fn ensure_cursor_visible(&mut self, viewport_height: usize, viewport_width: usize) {
        if viewport_height > 0 {
            if self.cursor.line < self.scroll_y {
                self.scroll_y = self.cursor.line;
            } else if self.cursor.line >= self.scroll_y + viewport_height {
                self.scroll_y = self.cursor.line + 1 - viewport_height;
            }
            let max_scroll_y = self.line_count().saturating_sub(viewport_height);
            self.scroll_y = self.scroll_y.min(max_scroll_y);
        }

        self.ensure_horizontal_visible(viewport_width);
    }

    pub fn set_scroll_y(&mut self, scroll_y: usize) {
        let max_scroll = self.line_count().saturating_sub(1);
        self.scroll_y = scroll_y.min(max_scroll);
    }

    pub fn scroll_vertical(&mut self, delta: isize) {
        let max_scroll = self.line_count().saturating_sub(1);
        if delta < 0 {
            self.scroll_y = self.scroll_y.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll_y = self.scroll_y.saturating_add(delta as usize).min(max_scroll);
        }
    }

    /// Core mutation primitive: replaces `[start_char, end_char)` with `inserted`, records undo,
    /// clears selection, and positions the cursor at the end of `inserted`.
    fn apply_edit(&mut self, start_char: usize, end_char: usize, inserted: &str, kind: EditKind) {
        let cursor_before = self.cursor;
        let anchor_before = self.selection_anchor;

        let deleted = if start_char < end_char {
            let s = self.rope.slice(start_char..end_char).to_string();
            self.rope.remove(start_char..end_char);
            s
        } else {
            String::new()
        };

        if !inserted.is_empty() {
            self.rope.insert(start_char, inserted);
        }

        let new_char_idx = start_char + inserted.chars().count();
        self.cursor = self.char_idx_to_position(new_char_idx);
        self.selection_anchor = None;
        self.desired_visual_col = Some(self.cursor_visual_col());

        self.history.record(
            start_char,
            deleted,
            inserted.to_string(),
            cursor_before,
            self.cursor,
            anchor_before,
            None,
            kind,
        );
    }

    /// Insert a single character (replaces selection if active).
    pub fn insert_char(&mut self, ch: char) {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        if let Some((start, end)) = self.selection_char_range() {
            self.apply_edit(start, end, s, EditKind::Atomic);
        } else {
            let idx = self.position_to_char_idx(self.cursor);
            let kind = if ch == '\n' {
                EditKind::Atomic
            } else {
                EditKind::InsertChar
            };
            self.apply_edit(idx, idx, s, kind);
        }
    }

    pub fn insert_newline(&mut self) {
        self.insert_char('\n');
    }

    pub fn insert_tab(&mut self, expand_tabs: bool) {
        if expand_tabs {
            let spaces = " ".repeat(self.tab_width);
            let (start, end) = self.selection_char_range().unwrap_or_else(|| {
                let idx = self.position_to_char_idx(self.cursor);
                (idx, idx)
            });
            self.apply_edit(start, end, &spaces, EditKind::Atomic);
        } else {
            self.insert_char('\t');
        }
    }

    /// Insert an arbitrary multi-line block (such as terminal Bracketed Paste) as a single
    /// atomic, undoable edit, normalizing `\r\n` / `\r` to `\n`.
    pub fn insert_paste(&mut self, text: &str) -> bool {
        let normalized = normalize_line_endings(text);
        if normalized.is_empty() && !self.has_selection() {
            return false;
        }
        let (start, end) = self.selection_char_range().unwrap_or_else(|| {
            let idx = self.position_to_char_idx(self.cursor);
            (idx, idx)
        });
        self.apply_edit(start, end, &normalized, EditKind::Atomic);
        true
    }

    /// Replace the entire buffer contents with `text` as a single atomic, undoable edit
    /// (used by "Paste & Replace Pane"), normalizing line endings and resetting cursor to top.
    pub fn replace_all(&mut self, text: &str) -> bool {
        let normalized = normalize_line_endings(text);
        let stripped = normalized.strip_suffix('\n').unwrap_or(&normalized);
        let total_chars = self.rope.len_chars();
        if total_chars == 0 && stripped.is_empty() {
            return false;
        }
        self.apply_edit(0, total_chars, stripped, EditKind::Atomic);
        self.cursor = Position::default();
        self.scroll_y = 0;
        self.scroll_x = 0;
        self.desired_visual_col = Some(0);
        true
    }

    /// Number of logical lines matching `diff::engine::extract_lines` (`0` when completely empty).
    pub fn diff_line_count(&self) -> usize {
        if self.rope.len_chars() == 0 {
            0
        } else {
            self.rope.len_lines()
        }
    }

    /// Extracts lines in `range` (without trailing `\n`/`\r`) for hunk merging.
    pub fn extract_line_range(&self, range: std::ops::Range<usize>) -> Vec<String> {
        let total = self.diff_line_count();
        let start = range.start.min(total);
        let end = range.end.min(total);
        let mut out = Vec::with_capacity(end.saturating_sub(start));
        for idx in start..end {
            out.push(self.line_text(idx).into_owned());
        }
        out
    }

    /// Replaces the 0-indexed line range `range` with `new_lines` as a single atomic,
    /// undoable edit (used for Git hunk push/pull merging).
    /// Returns `true` if the buffer was modified.
    pub fn replace_line_range(
        &mut self,
        range: std::ops::Range<usize>,
        new_lines: &[String],
    ) -> bool {
        let n = self.diff_line_count();
        let start = range.start.min(n);
        let end = range.end.min(n).max(start);

        let (start_char, end_char, inserted) = if n == 0 {
            if new_lines.is_empty() {
                return false;
            }
            (0usize, 0usize, new_lines.join("\n"))
        } else if new_lines.is_empty() {
            if start >= end {
                return false;
            }
            if start == 0 && end == n {
                (0, self.rope.len_chars(), String::new())
            } else if end < n {
                (
                    self.rope.line_to_char(start),
                    self.rope.line_to_char(end),
                    String::new(),
                )
            } else {
                // Deleting down to EOF: also remove the `\n` preceding `start`.
                let prev_nl = self.rope.line_to_char(start).saturating_sub(1);
                (prev_nl, self.rope.len_chars(), String::new())
            }
        } else if start == end {
            let joined = new_lines.join("\n");
            if start < n {
                let pos = self.rope.line_to_char(start);
                (pos, pos, format!("{joined}\n"))
            } else {
                let pos = self.rope.len_chars();
                (pos, pos, format!("\n{joined}"))
            }
        } else {
            let joined = new_lines.join("\n");
            let s_char = self.rope.line_to_char(start);
            if end < n {
                let e_char = self.rope.line_to_char(end);
                (s_char, e_char, format!("{joined}\n"))
            } else {
                (s_char, self.rope.len_chars(), joined)
            }
        };

        // Check if this is actually a no-op (exact same content).
        if start_char <= end_char && self.rope.slice(start_char..end_char) == inserted.as_str() {
            return false;
        }

        let cursor_before = self.cursor;
        let anchor_before = self.selection_anchor;

        let deleted = if start_char < end_char {
            let s = self.rope.slice(start_char..end_char).to_string();
            self.rope.remove(start_char..end_char);
            s
        } else {
            String::new()
        };

        if !inserted.is_empty() {
            self.rope.insert(start_char, &inserted);
        }

        let target_line = start.min(self.line_count().saturating_sub(1));
        self.cursor = Position::new(target_line, 0);
        self.selection_anchor = None;
        self.desired_visual_col = Some(0);

        self.history.record(
            start_char,
            deleted,
            inserted,
            cursor_before,
            self.cursor,
            anchor_before,
            None,
            EditKind::Atomic,
        );
        true
    }

    /// Delete active selection (if any) and return the deleted text.
    pub fn delete_selection(&mut self) -> Option<String> {
        let (start, end) = self.selection_char_range()?;
        if start >= end {
            self.selection_anchor = None;
            return None;
        }
        let deleted = self.rope.slice(start..end).to_string();
        self.apply_edit(start, end, "", EditKind::Atomic);
        Some(deleted)
    }

    /// Delete one grapheme before the cursor (or the active selection).
    pub fn delete_backward(&mut self) -> bool {
        if self.selection_char_range().is_some() {
            self.delete_selection();
            return true;
        }
        if self.cursor.col > 0 {
            let start = self.position_to_char_idx(Position::new(self.cursor.line, self.cursor.col - 1));
            let end = self.position_to_char_idx(self.cursor);
            self.apply_edit(start, end, "", EditKind::DeleteBackward);
            true
        } else if self.cursor.line > 0 {
            let end = self.rope.line_to_char(self.cursor.line);
            let start = end.saturating_sub(1); // the `\n` at end of previous line
            self.apply_edit(start, end, "", EditKind::Atomic);
            true
        } else {
            false
        }
    }

    /// Delete one grapheme at/after the cursor (or the active selection).
    pub fn delete_forward(&mut self) -> Option<String> {
        if self.selection_char_range().is_some() {
            return self.delete_selection();
        }
        let line_len = self.line_grapheme_len(self.cursor.line);
        if self.cursor.col < line_len {
            let start = self.position_to_char_idx(self.cursor);
            let end = self.position_to_char_idx(Position::new(self.cursor.line, self.cursor.col + 1));
            let deleted = self.rope.slice(start..end).to_string();
            self.apply_edit(start, end, "", EditKind::DeleteForward);
            Some(deleted)
        } else if self.cursor.line + 1 < self.line_count() {
            let start = self.position_to_char_idx(self.cursor);
            let end = (start + 1).min(self.rope.len_chars()); // the `\n`
            let deleted = self.rope.slice(start..end).to_string();
            self.apply_edit(start, end, "", EditKind::Atomic);
            Some(deleted)
        } else {
            None
        }
    }

    /// Replace the single grapheme under the cursor (Vim `r<ch>`).
    pub fn replace_char_under_cursor(&mut self, ch: char) -> bool {
        let line_len = self.line_grapheme_len(self.cursor.line);
        if self.cursor.col >= line_len {
            return false;
        }
        let start = self.position_to_char_idx(self.cursor);
        let end = self.position_to_char_idx(Position::new(self.cursor.line, self.cursor.col + 1));
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        let saved_pos = self.cursor;
        self.apply_edit(start, end, s, EditKind::Atomic);
        self.cursor = saved_pos;
        true
    }

    /// Delete `[start_line, end_line]` inclusive (Vim `dd`, `2dd`), returning deleted lines with trailing `\n`.
    pub fn delete_lines(&mut self, start_line: usize, end_line: usize) -> String {
        let total = self.line_count();
        let s_line = start_line.min(total.saturating_sub(1));
        let e_line = end_line.min(total.saturating_sub(1));

        let start_char = self.rope.line_to_char(s_line);
        let (remove_start, remove_end, yanked) = if e_line + 1 < total {
            let end_char = self.rope.line_to_char(e_line + 1);
            let yanked = self.rope.slice(start_char..end_char).to_string();
            (start_char, end_char, yanked)
        } else if s_line > 0 {
            // Deleting down to the last line: also consume the preceding newline.
            let prev_nl = start_char.saturating_sub(1);
            let end_char = self.rope.len_chars();
            let mut yanked = self.rope.slice(start_char..end_char).to_string();
            if !yanked.ends_with('\n') {
                yanked.push('\n');
            }
            (prev_nl, end_char, yanked)
        } else {
            // Deleting the only line(s) in the entire buffer.
            let end_char = self.rope.len_chars();
            let mut yanked = self.rope.slice(0..end_char).to_string();
            if !yanked.ends_with('\n') {
                yanked.push('\n');
            }
            (0, end_char, yanked)
        };

        if remove_start < remove_end {
            self.apply_edit(remove_start, remove_end, "", EditKind::Atomic);
        }
        let target_line = s_line.min(self.line_count().saturating_sub(1));
        self.cursor = Position::new(target_line, 0);
        self.desired_visual_col = Some(0);
        yanked
    }

    /// Yank lines `[start_line, end_line]` inclusive with trailing `\n` (Vim `yy`).
    pub fn yank_lines(&self, start_line: usize, end_line: usize) -> String {
        let total = self.line_count();
        let s_line = start_line.min(total.saturating_sub(1));
        let e_line = end_line.min(total.saturating_sub(1));
        let start_char = self.rope.line_to_char(s_line);
        let end_char = if e_line + 1 < total {
            self.rope.line_to_char(e_line + 1)
        } else {
            self.rope.len_chars()
        };
        let mut text = self.rope.slice(start_char..end_char).to_string();
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text
    }

    /// Delete char range `[start_char, end_char)` atomically, returning the deleted text.
    pub fn delete_char_range(&mut self, start_char: usize, end_char: usize) -> String {
        let (s, e) = if start_char <= end_char {
            (start_char, end_char)
        } else {
            (end_char, start_char)
        };
        let e = e.min(self.rope.len_chars());
        if s >= e {
            return String::new();
        }
        let deleted = self.rope.slice(s..e).to_string();
        self.apply_edit(s, e, "", EditKind::Atomic);
        deleted
    }

    /// Open a new empty line below `cursor.line` and move cursor to it (Vim `o`).
    pub fn open_line_below(&mut self) {
        let line_len = self.line_grapheme_len(self.cursor.line);
        let eol_char = self.position_to_char_idx(Position::new(self.cursor.line, line_len));
        self.apply_edit(eol_char, eol_char, "\n", EditKind::Atomic);
    }

    /// Open a new empty line above `cursor.line` and move cursor to it (Vim `O`).
    pub fn open_line_above(&mut self) {
        let line_start = self.rope.line_to_char(self.cursor.line);
        let target_line = self.cursor.line;
        self.apply_edit(line_start, line_start, "\n", EditKind::Atomic);
        self.cursor = Position::new(target_line, 0);
        self.desired_visual_col = Some(0);
    }

    /// Join current line with next line separated by a single space (Vim `J`).
    pub fn join_next_line(&mut self) -> bool {
        if self.cursor.line + 1 >= self.line_count() {
            return false;
        }
        let cur_len = self.line_grapheme_len(self.cursor.line);
        let cur_end = self.position_to_char_idx(Position::new(self.cursor.line, cur_len));
        let next_start = self.rope.line_to_char(self.cursor.line + 1);
        let next_text = self.line_text(self.cursor.line + 1).into_owned();
        let leading_ws_chars = next_text
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .count();
        let remove_end = next_start + leading_ws_chars;
        let replacement = if cur_len > 0 && leading_ws_chars < next_text.chars().count() {
            " "
        } else {
            ""
        };
        self.apply_edit(cur_end, remove_end, replacement, EditKind::Atomic);
        true
    }

    /// Paste a linewise register either below (`after = true`, Vim `p`) or above (`after = false`, Vim `P`).
    pub fn paste_lines(&mut self, text: &str, after: bool) {
        let normalized = normalize_line_endings(text);
        let content = normalized.trim_end_matches('\n');
        if after {
            let line_len = self.line_grapheme_len(self.cursor.line);
            let eol_char = self.position_to_char_idx(Position::new(self.cursor.line, line_len));
            let insert_str = format!("\n{content}");
            let target_line = self.cursor.line + 1;
            self.apply_edit(eol_char, eol_char, &insert_str, EditKind::Atomic);
            self.cursor = Position::new(target_line, 0);
        } else {
            let line_start = self.rope.line_to_char(self.cursor.line);
            let insert_str = format!("{content}\n");
            let target_line = self.cursor.line;
            self.apply_edit(line_start, line_start, &insert_str, EditKind::Atomic);
            self.cursor = Position::new(target_line, 0);
        }
        self.desired_visual_col = Some(0);
    }

    pub fn undo(&mut self) -> bool {
        let Some(rec) = self.history.pop_undo() else {
            return false;
        };
        let inserted_len = rec.inserted.chars().count();
        if inserted_len > 0 {
            self.rope.remove(rec.char_idx..rec.char_idx + inserted_len);
        }
        if !rec.deleted.is_empty() {
            self.rope.insert(rec.char_idx, &rec.deleted);
        }
        self.cursor = rec.cursor_before;
        self.selection_anchor = rec.anchor_before;
        self.desired_visual_col = Some(self.cursor_visual_col());
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(rec) = self.history.pop_redo() else {
            return false;
        };
        let deleted_len = rec.deleted.chars().count();
        if deleted_len > 0 {
            self.rope.remove(rec.char_idx..rec.char_idx + deleted_len);
        }
        if !rec.inserted.is_empty() {
            self.rope.insert(rec.char_idx, &rec.inserted);
        }
        self.cursor = rec.cursor_after;
        self.selection_anchor = rec.anchor_after;
        self.desired_visual_col = Some(self.cursor_visual_col());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_delete_undo_redo_cycle() {
        let mut ed = RopeEditor::new();
        assert!(!ed.is_dirty());

        for ch in "hello".chars() {
            ed.insert_char(ch);
        }
        assert_eq!(ed.text(), "hello");
        assert_eq!(ed.cursor(), Position::new(0, 5));
        assert!(ed.is_dirty());

        ed.insert_newline();
        for ch in "world".chars() {
            ed.insert_char(ch);
        }
        assert_eq!(ed.text(), "hello\nworld");
        assert_eq!(ed.line_count(), 2);
        assert_eq!(ed.cursor(), Position::new(1, 5));

        // Undo coalesced "world"
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello\n");
        // Undo newline
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello");
        // Undo coalesced "hello"
        assert!(ed.undo());
        assert_eq!(ed.text(), "");
        assert!(!ed.is_dirty());
        assert!(!ed.undo());

        // Redo all three steps
        assert!(ed.redo());
        assert_eq!(ed.text(), "hello");
        assert!(ed.redo());
        assert_eq!(ed.text(), "hello\n");
        assert!(ed.redo());
        assert_eq!(ed.text(), "hello\nworld");
        assert!(!ed.redo());
    }

    #[test]
    fn bracketed_paste_is_single_atomic_undo_step_and_normalizes_crlf() {
        let mut ed = RopeEditor::from_str("start ");
        ed.move_line_end(false, true);

        assert!(ed.insert_paste("line1\r\nline2\rline3"));
        assert_eq!(ed.text(), "start line1\nline2\nline3");
        assert_eq!(ed.line_count(), 3);
        assert_eq!(ed.cursor(), Position::new(2, 5));

        assert!(ed.undo());
        assert_eq!(ed.text(), "start ");
        assert_eq!(ed.cursor(), Position::new(0, 6));
        assert!(!ed.is_dirty());
    }

    #[test]
    fn utf8_combining_cjk_and_zwj_emoji_cursor_and_deletion() {
        // "a" (1 col) + "👨‍👩‍👧‍👦" (1 grapheme, 7 chars, 2 cols) + "日" (1 grapheme, 2 cols) + "e\u{0301}" (1 grapheme, 2 chars, 1 col)
        let text = "a👨‍👩‍👧‍👦日e\u{0301}";
        let mut ed = RopeEditor::from_str(text);
        assert_eq!(ed.line_grapheme_len(0), 4);
        assert_eq!(ed.cursor(), Position::new(0, 0));
        assert_eq!(ed.cursor_visual_col(), 0);

        ed.move_right(false, true, false);
        assert_eq!(ed.cursor(), Position::new(0, 1));
        assert_eq!(ed.cursor_visual_col(), 1);
        assert_eq!(ed.cursor_grapheme_width(), 2);

        ed.move_right(false, true, false);
        assert_eq!(ed.cursor(), Position::new(0, 2));
        assert_eq!(ed.cursor_visual_col(), 3); // 1 + 2

        ed.move_right(false, true, false);
        assert_eq!(ed.cursor(), Position::new(0, 3));
        assert_eq!(ed.cursor_visual_col(), 5); // 1 + 2 + 2

        ed.move_right(false, true, false);
        assert_eq!(ed.cursor(), Position::new(0, 4));
        assert_eq!(ed.cursor_visual_col(), 6); // 1 + 2 + 2 + 1

        // Backspace deletes full combining grapheme "e\u{0301}" in one stroke.
        assert!(ed.delete_backward());
        assert_eq!(ed.text(), "a👨‍👩‍👧‍👦日");
        assert_eq!(ed.cursor(), Position::new(0, 3));

        // Move left over "日" and delete_forward removes full ZWJ emoji in one stroke.
        ed.move_left(false, false);
        ed.move_left(false, false);
        assert_eq!(ed.cursor(), Position::new(0, 1));
        let deleted = ed.delete_forward().expect("deleted emoji");
        assert_eq!(deleted, "👨‍👩‍👧‍👦");
        assert_eq!(ed.text(), "a日");
    }

    #[test]
    fn sticky_visual_column_handles_wide_chars_and_tabs() {
        let mut ed = RopeEditor::from_str("abcdef\n日b\n\tx");
        ed.set_cursor(Position::new(0, 4), true); // visual col 4 ('e')
        assert_eq!(ed.cursor_visual_col(), 4);

        // Move down to "日b" (width 3): clamps to end, preserves desired visual col 4.
        ed.move_down(1, false, true);
        assert_eq!(ed.cursor(), Position::new(1, 2));

        // Move down to "\tx": tab expands to 4 cols, so 'x' is at visual col 4 -> grapheme col 1!
        ed.move_down(1, false, true);
        assert_eq!(ed.cursor(), Position::new(2, 1));
        assert_eq!(ed.cursor_visual_col(), 4);
    }

    #[test]
    fn selection_and_word_motions() {
        let mut ed = RopeEditor::from_str("alpha beta_1 + gamma");
        ed.move_word_forward(false, false);
        assert_eq!(ed.cursor(), Position::new(0, 6)); // 'b'
        ed.move_word_end(false, false);
        assert_eq!(ed.cursor(), Position::new(0, 11)); // '1'
        ed.move_word_forward(false, false);
        assert_eq!(ed.cursor(), Position::new(0, 13)); // '+'
        ed.move_word_backward(false);
        assert_eq!(ed.cursor(), Position::new(0, 6)); // 'b'

        ed.select_all();
        assert_eq!(ed.selected_text().as_deref(), Some("alpha beta_1 + gamma"));
        ed.insert_paste("replaced");
        assert_eq!(ed.text(), "replaced");
        assert!(ed.undo());
        assert_eq!(ed.text(), "alpha beta_1 + gamma");
    }

    #[test]
    fn viewport_scroll_follows_cursor() {
        let mut ed = RopeEditor::from_str(&(0..50).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"));
        ed.move_down(25, false, false);
        ed.ensure_cursor_visible(10, 40);
        assert_eq!(ed.scroll_y(), 16); // lines 16..=25 visible
        ed.move_up(20, false, false);
        ed.ensure_cursor_visible(10, 40);
        assert_eq!(ed.scroll_y(), 5);
    }
}
