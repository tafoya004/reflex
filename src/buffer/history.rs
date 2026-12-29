use std::time::{Duration, Instant};

/// 0-indexed `(line, grapheme_col)` coordinate within a `RopeEditor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Position {
    pub line: usize,
    pub col: usize,
}

impl Position {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// Classification used to coalesce rapid contiguous edits into logical undo steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    InsertChar,
    DeleteBackward,
    DeleteForward,
    Atomic,
}

/// A single reversible text mutation recorded in character offsets of the rope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRecord {
    pub char_idx: usize,
    pub deleted: String,
    pub inserted: String,
    pub cursor_before: Position,
    pub cursor_after: Position,
    pub anchor_before: Option<Position>,
    pub anchor_after: Option<Position>,
    pub kind: EditKind,
    pub rev_before: u64,
    pub rev_after: u64,
    pub timestamp: Instant,
}

const MAX_UNDO_ENTRIES: usize = 1000;
const COALESCE_WINDOW: Duration = Duration::from_millis(500);

/// Per-pane undo/redo stack with edit coalescing and save-revision tracking.
#[derive(Debug, Clone)]
pub struct UndoHistory {
    undo_stack: Vec<EditRecord>,
    redo_stack: Vec<EditRecord>,
    current_revision: u64,
    saved_revision: u64,
    next_revision: u64,
    coalesce_open: bool,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoHistory {
    pub fn new() -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            current_revision: 0,
            saved_revision: 0,
            next_revision: 1,
            coalesce_open: true,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.current_revision != self.saved_revision
    }

    #[allow(dead_code)]
    pub fn current_revision(&self) -> u64 {
        self.current_revision
    }

    pub fn mark_saved(&mut self) {
        self.saved_revision = self.current_revision;
        self.coalesce_open = false;
    }

    pub fn break_coalescing(&mut self) {
        self.coalesce_open = false;
    }

    #[allow(dead_code)]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    #[allow(dead_code)]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    #[cfg(test)]
    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        char_idx: usize,
        deleted: String,
        inserted: String,
        cursor_before: Position,
        cursor_after: Position,
        anchor_before: Option<Position>,
        anchor_after: Option<Position>,
        kind: EditKind,
    ) {
        self.record_at(
            char_idx,
            deleted,
            inserted,
            cursor_before,
            cursor_after,
            anchor_before,
            anchor_after,
            kind,
            Instant::now(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_at(
        &mut self,
        char_idx: usize,
        deleted: String,
        inserted: String,
        cursor_before: Position,
        cursor_after: Position,
        anchor_before: Option<Position>,
        anchor_after: Option<Position>,
        kind: EditKind,
        now: Instant,
    ) {
        let rev_before = self.current_revision;
        let rev_after = self.next_revision;
        self.next_revision = self.next_revision.saturating_add(1);
        self.current_revision = rev_after;
        self.redo_stack.clear();

        if self.coalesce_open
            && anchor_before.is_none()
            && anchor_after.is_none()
            && let Some(last) = self.undo_stack.last_mut()
        {
            let within_window = now.saturating_duration_since(last.timestamp) <= COALESCE_WINDOW;
            let crosses_save = last.rev_after == self.saved_revision;
            if within_window && !crosses_save && last.kind == kind {
                match kind {
                    EditKind::InsertChar
                        if last.deleted.is_empty()
                            && deleted.is_empty()
                            && !inserted.contains('\n')
                            && !last.inserted.contains('\n')
                            && char_idx == last.char_idx + last.inserted.chars().count() =>
                    {
                        last.inserted.push_str(&inserted);
                        last.cursor_after = cursor_after;
                        last.rev_after = rev_after;
                        last.timestamp = now;
                        return;
                    }
                    EditKind::DeleteBackward
                        if last.inserted.is_empty()
                            && inserted.is_empty()
                            && !deleted.contains('\n')
                            && !last.deleted.contains('\n')
                            && char_idx + deleted.chars().count() == last.char_idx =>
                    {
                        let mut combined = deleted;
                        combined.push_str(&last.deleted);
                        last.deleted = combined;
                        last.char_idx = char_idx;
                        last.cursor_after = cursor_after;
                        last.rev_after = rev_after;
                        last.timestamp = now;
                        return;
                    }
                    EditKind::DeleteForward
                        if last.inserted.is_empty()
                            && inserted.is_empty()
                            && !deleted.contains('\n')
                            && !last.deleted.contains('\n')
                            && char_idx == last.char_idx =>
                    {
                        last.deleted.push_str(&deleted);
                        last.cursor_after = cursor_after;
                        last.rev_after = rev_after;
                        last.timestamp = now;
                        return;
                    }
                    _ => {}
                }
            }
        }

        if self.undo_stack.len() >= MAX_UNDO_ENTRIES {
            self.undo_stack.remove(0);
        }

        self.undo_stack.push(EditRecord {
            char_idx,
            deleted,
            inserted,
            cursor_before,
            cursor_after,
            anchor_before,
            anchor_after,
            kind,
            rev_before,
            rev_after,
            timestamp: now,
        });
        self.coalesce_open = kind != EditKind::Atomic;
    }

    pub fn pop_undo(&mut self) -> Option<EditRecord> {
        let rec = self.undo_stack.pop()?;
        self.current_revision = rec.rev_before;
        self.coalesce_open = false;
        self.redo_stack.push(rec.clone());
        Some(rec)
    }

    pub fn pop_redo(&mut self) -> Option<EditRecord> {
        let rec = self.redo_stack.pop()?;
        self.current_revision = rec.rev_after;
        self.coalesce_open = false;
        self.undo_stack.push(rec.clone());
        Some(rec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_contiguous_typing_and_tracks_save_point() {
        let mut h = UndoHistory::new();
        let t0 = Instant::now();
        assert!(!h.is_dirty());

        h.record_at(
            0,
            String::new(),
            "a".into(),
            Position::new(0, 0),
            Position::new(0, 1),
            None,
            None,
            EditKind::InsertChar,
            t0,
        );
        h.record_at(
            1,
            String::new(),
            "b".into(),
            Position::new(0, 1),
            Position::new(0, 2),
            None,
            None,
            EditKind::InsertChar,
            t0 + Duration::from_millis(50),
        );
        assert_eq!(h.undo_len(), 1);
        assert!(h.is_dirty());

        // Marking saved breaks coalescing so further typing starts a new undo entry.
        h.mark_saved();
        assert!(!h.is_dirty());

        h.record_at(
            2,
            String::new(),
            "c".into(),
            Position::new(0, 2),
            Position::new(0, 3),
            None,
            None,
            EditKind::InsertChar,
            t0 + Duration::from_millis(80),
        );
        assert_eq!(h.undo_len(), 2);
        assert!(h.is_dirty());

        // Undoing back to save point clears dirty flag.
        let undone = h.pop_undo().expect("undo c");
        assert_eq!(undone.inserted, "c");
        assert!(!h.is_dirty());

        // Undoing past save point makes buffer dirty again.
        let undone_ab = h.pop_undo().expect("undo ab");
        assert_eq!(undone_ab.inserted, "ab");
        assert!(h.is_dirty());
    }

    #[test]
    fn atomic_edits_never_coalesce() {
        let mut h = UndoHistory::new();
        let t0 = Instant::now();
        h.record_at(
            0,
            String::new(),
            "hello".into(),
            Position::new(0, 0),
            Position::new(0, 5),
            None,
            None,
            EditKind::Atomic,
            t0,
        );
        h.record_at(
            5,
            String::new(),
            " world".into(),
            Position::new(0, 5),
            Position::new(0, 11),
            None,
            None,
            EditKind::Atomic,
            t0 + Duration::from_millis(10),
        );
        assert_eq!(h.undo_len(), 2);
    }
}
