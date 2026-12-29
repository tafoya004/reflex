use unicode_segmentation::UnicodeSegmentation;

use crate::app::PaneId;
use crate::buffer::PaneBuffer;

/// Whether search inspects only the active pane or both panes simultaneously.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchScope {
    ActivePane,
    #[default]
    BothPanes,
}

impl SearchScope {
    pub const fn toggle(self) -> Self {
        match self {
            Self::ActivePane => Self::BothPanes,
            Self::BothPanes => Self::ActivePane,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::ActivePane => "Pane",
            Self::BothPanes => "Both",
        }
    }
}

/// A single search match located at grapheme range `[start_col, end_col)` on `line` of `pane`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    pub pane: PaneId,
    pub line: usize,
    pub start_col: usize,
    pub end_col: usize,
}

/// Live search bar and match-navigation state shared across both panes.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    /// True while the user is actively typing in the footer `/` / `Ctrl+F` search bar.
    pub input_active: bool,
    pub query: String,
    pub cursor: usize,
    pub case_sensitive: bool,
    pub scope: SearchScope,
    pub matches: Vec<SearchMatch>,
    pub current: Option<usize>,
}

impl SearchState {
    pub fn open(&mut self, scope: SearchScope) {
        self.input_active = true;
        self.scope = scope;
        self.cursor = self.query.chars().count();
    }

    pub fn close_input(&mut self) {
        self.input_active = false;
    }

    pub fn clear(&mut self) {
        self.input_active = false;
        self.query.clear();
        self.cursor = 0;
        self.matches.clear();
        self.current = None;
    }

    pub fn has_query(&self) -> bool {
        !self.query.is_empty()
    }

    pub fn insert_char(&mut self, ch: char) {
        let idx = char_to_byte_idx(&self.query, self.cursor);
        self.query.insert(idx, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        if clean.is_empty() {
            return;
        }
        let idx = char_to_byte_idx(&self.query, self.cursor);
        self.query.insert_str(idx, &clean);
        self.cursor += clean.chars().count();
    }

    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        let end = char_to_byte_idx(&self.query, self.cursor);
        let start = char_to_byte_idx(&self.query, self.cursor - 1);
        self.query.replace_range(start..end, "");
        self.cursor -= 1;
        true
    }

    pub fn move_left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn move_right(&mut self) {
        let len = self.query.chars().count();
        self.cursor = (self.cursor + 1).min(len);
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub fn move_end(&mut self) {
        self.cursor = self.query.chars().count();
    }

    /// Recomputes all matches across the scoped pane(s) and selects the nearest match
    /// at or after `(active_pane, cursor_line, cursor_col)`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn recompute(
        &mut self,
        left: &PaneBuffer,
        right: &PaneBuffer,
        active_pane: PaneId,
        cursor_line: usize,
        cursor_col: usize,
    ) {
        self.recompute_with_base(left, None, right, active_pane, cursor_line, cursor_col);
    }

    pub fn recompute_with_base(
        &mut self,
        left: &PaneBuffer,
        base: Option<&PaneBuffer>,
        right: &PaneBuffer,
        active_pane: PaneId,
        cursor_line: usize,
        cursor_col: usize,
    ) {
        self.matches.clear();
        if self.query.is_empty() {
            self.current = None;
            return;
        }

        match self.scope {
            SearchScope::ActivePane => {
                let buf = match active_pane {
                    PaneId::Left => left,
                    PaneId::Base => base.unwrap_or(left),
                    PaneId::Right => right,
                };
                collect_pane_matches(buf, active_pane, &self.query, self.case_sensitive, &mut self.matches);
            }
            SearchScope::BothPanes => {
                collect_pane_matches(left, PaneId::Left, &self.query, self.case_sensitive, &mut self.matches);
                if let Some(base_buf) = base {
                    collect_pane_matches(base_buf, PaneId::Base, &self.query, self.case_sensitive, &mut self.matches);
                }
                collect_pane_matches(right, PaneId::Right, &self.query, self.case_sensitive, &mut self.matches);
            }
        }

        if self.matches.is_empty() {
            self.current = None;
            return;
        }

        // Prefer the first match in `active_pane` at/after the cursor, else first match overall.
        let best = self
            .matches
            .iter()
            .position(|m| {
                m.pane == active_pane
                    && (m.line > cursor_line || (m.line == cursor_line && m.start_col >= cursor_col))
            })
            .or_else(|| self.matches.iter().position(|m| m.pane == active_pane))
            .unwrap_or(0);
        self.current = Some(best);
    }

    pub fn current_match(&self) -> Option<SearchMatch> {
        self.current.and_then(|idx| self.matches.get(idx).copied())
    }

    pub fn step_next(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let next = match self.current {
            Some(i) => (i + 1) % self.matches.len(),
            None => 0,
        };
        self.current = Some(next);
        self.matches.get(next).copied()
    }

    pub fn step_prev(&mut self) -> Option<SearchMatch> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let len = self.matches.len();
        let prev = match self.current {
            Some(i) => (i + len - 1) % len,
            None => len - 1,
        };
        self.current = Some(prev);
        self.matches.get(prev).copied()
    }

    /// Returns `(start_col, end_col, is_current)` grapheme ranges on `(pane, line)` for rendering.
    pub fn matches_on_line(&self, pane: PaneId, line: usize) -> Vec<(usize, usize, bool)> {
        if self.matches.is_empty() {
            return Vec::new();
        }
        let cur = self.current;
        self.matches
            .iter()
            .enumerate()
            .filter(|(_, m)| m.pane == pane && m.line == line)
            .map(|(idx, m)| (m.start_col, m.end_col, cur == Some(idx)))
            .collect()
    }
}

fn collect_pane_matches(
    buf: &PaneBuffer,
    pane: PaneId,
    query: &str,
    case_sensitive: bool,
    out: &mut Vec<SearchMatch>,
) {
    let needle_graphemes: Vec<String> = query
        .graphemes(true)
        .map(|g| if case_sensitive { g.to_string() } else { g.to_lowercase() })
        .collect();
    let needle_len = needle_graphemes.len();
    if needle_len == 0 {
        return;
    }

    for line_idx in 0..buf.line_count() {
        let line_text = buf.editor.line_text(line_idx);
        if line_text.is_empty() {
            continue;
        }
        let hay: Vec<String> = line_text
            .graphemes(true)
            .map(|g| if case_sensitive { g.to_string() } else { g.to_lowercase() })
            .collect();
        if hay.len() < needle_len {
            continue;
        }

        let mut col = 0usize;
        while col + needle_len <= hay.len() {
            if hay[col..col + needle_len] == needle_graphemes[..] {
                out.push(SearchMatch {
                    pane,
                    line: line_idx,
                    start_col: col,
                    end_col: col + needle_len,
                });
                col += needle_len;
            } else {
                col += 1;
            }
        }
    }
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
    fn search_finds_in_pane_and_cross_pane_matches_and_steps() {
        let left = PaneBuffer::from_stream("Host = 127.0.0.1\nport = 8080\nhost_backup = true");
        let right = PaneBuffer::from_stream("host = 0.0.0.0\nport = 8080");

        let mut search = SearchState::default();
        search.open(SearchScope::BothPanes);
        search.insert_str("host");
        search.recompute(&left, &right, PaneId::Left, 0, 0);

        // Case-insensitive by default: 2 in Left ("Host", "host") + 1 in Right ("host") = 3.
        assert_eq!(search.matches.len(), 3);
        assert_eq!(
            search.current_match(),
            Some(SearchMatch {
                pane: PaneId::Left,
                line: 0,
                start_col: 0,
                end_col: 4
            })
        );

        let m2 = search.step_next().unwrap();
        assert_eq!(m2.pane, PaneId::Left);
        assert_eq!(m2.line, 2);

        let m3 = search.step_next().unwrap();
        assert_eq!(m3.pane, PaneId::Right);
        assert_eq!(m3.line, 0);

        // Wraps back to first match.
        let m_wrap = search.step_next().unwrap();
        assert_eq!(m_wrap.pane, PaneId::Left);
        assert_eq!(m_wrap.line, 0);

        // Case-sensitive mode drops "Host" on Left line 0.
        search.case_sensitive = true;
        search.recompute(&left, &right, PaneId::Left, 0, 0);
        assert_eq!(search.matches.len(), 2);

        // Active-pane scope restricts to Left only.
        search.scope = SearchScope::ActivePane;
        search.recompute(&left, &right, PaneId::Left, 0, 0);
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].pane, PaneId::Left);
        assert_eq!(search.matches[0].line, 2);
    }
}
