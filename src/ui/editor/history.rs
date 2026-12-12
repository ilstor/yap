//! Coalesced line-range diff undo/redo history for `BodyEditor`.

use std::collections::VecDeque;

use super::selection::Selection;

pub(crate) const MAX_HISTORY_ENTRIES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditCoalesceKind {
    InsertChar,
    Backspace,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LineDiffEntry {
    pub start_row: usize,
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
    pub before_selections: Vec<Selection>,
    pub before_primary: usize,
    pub after_selections: Vec<Selection>,
    pub after_primary: usize,
    pub kind: EditCoalesceKind,
}

impl LineDiffEntry {
    pub fn trimmed(
        mut start_row: usize,
        old_slice: Vec<String>,
        new_slice: Vec<String>,
        before: (Vec<Selection>, usize),
        after: (Vec<Selection>, usize),
        kind: EditCoalesceKind,
    ) -> Self {
        let mut prefix = 0usize;
        let min_len = old_slice.len().min(new_slice.len());
        while prefix < min_len && old_slice[prefix] == new_slice[prefix] {
            prefix += 1;
        }

        let mut suffix = 0usize;
        while prefix + suffix < min_len
            && old_slice[old_slice.len() - 1 - suffix] == new_slice[new_slice.len() - 1 - suffix]
        {
            suffix += 1;
        }

        start_row += prefix;
        let old_lines = old_slice[prefix..old_slice.len() - suffix].to_vec();
        let new_lines = new_slice[prefix..new_slice.len() - suffix].to_vec();

        Self {
            start_row,
            old_lines,
            new_lines,
            before_selections: before.0,
            before_primary: before.1,
            after_selections: after.0,
            after_primary: after.1,
            kind,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EditHistory {
    undo_stack: VecDeque<LineDiffEntry>,
    redo_stack: Vec<LineDiffEntry>,
    coalesce_open: bool,
}

impl Default for EditHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl EditHistory {
    pub fn new() -> Self {
        Self {
            undo_stack: VecDeque::with_capacity(MAX_HISTORY_ENTRIES),
            redo_stack: Vec::new(),
            coalesce_open: false,
        }
    }

    pub fn break_coalescing(&mut self) {
        self.coalesce_open = false;
    }

    pub fn record(&mut self, entry: LineDiffEntry) {
        if entry.old_lines == entry.new_lines
            && entry.before_selections == entry.after_selections
            && entry.before_primary == entry.after_primary
        {
            return;
        }

        self.redo_stack.clear();

        if self.coalesce_open
            && entry.kind != EditCoalesceKind::Other
            && let Some(last) = self.undo_stack.back_mut()
            && last.kind == entry.kind
            && try_coalesce(last, &entry)
        {
            return;
        }

        self.push_undo_raw(entry);
        self.coalesce_open = self
            .undo_stack
            .back()
            .is_some_and(|e| e.kind != EditCoalesceKind::Other);
    }

    pub fn pop_undo(&mut self) -> Option<LineDiffEntry> {
        self.coalesce_open = false;
        self.undo_stack.pop_back()
    }

    pub fn push_redo(&mut self, entry: LineDiffEntry) {
        self.redo_stack.push(entry);
    }

    pub fn pop_redo(&mut self) -> Option<LineDiffEntry> {
        self.coalesce_open = false;
        self.redo_stack.pop()
    }

    pub fn push_undo_raw(&mut self, entry: LineDiffEntry) {
        if self.undo_stack.len() >= MAX_HISTORY_ENTRIES {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(entry);
    }
}

fn try_coalesce(last: &mut LineDiffEntry, next: &LineDiffEntry) -> bool {
    let last_new_end = last.start_row + last.new_lines.len();
    let next_old_end = next.start_row + next.old_lines.len();

    if next.start_row >= last.start_row && next_old_end <= last_new_end {
        let rel_start = next.start_row - last.start_row;
        let rel_end = rel_start + next.old_lines.len();
        last.new_lines
            .splice(rel_start..rel_end, next.new_lines.iter().cloned());
        last.after_selections = next.after_selections.clone();
        last.after_primary = next.after_primary;
        return true;
    }

    // Handle consecutive backspaces that cross upward onto a previous line.
    if next.kind == EditCoalesceKind::Backspace
        && next.start_row < last.start_row
        && next_old_end >= last.start_row
        && next_old_end <= last_new_end
    {
        let prefix_len = last.start_row - next.start_row;
        let mut combined_old = next.old_lines[..prefix_len].to_vec();
        combined_old.append(&mut last.old_lines);
        last.old_lines = combined_old;

        let overlap_end = next_old_end - last.start_row;
        last.new_lines
            .splice(0..overlap_end, next.new_lines.iter().cloned());
        last.start_row = next.start_row;
        last.after_selections = next.after_selections.clone();
        last.after_primary = next.after_primary;
        return true;
    }

    false
}
