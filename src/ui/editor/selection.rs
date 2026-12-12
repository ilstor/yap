//! Cursor positions, selections, and normalized multi-selection invariants.

/// A 0-based character position `(row, col)` inside the editor buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Position {
    pub row: usize,
    pub col: usize,
}

impl Position {
    pub fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

/// An oriented text selection between `anchor` and `head` (the active caret).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    pub fn caret(pos: Position) -> Self {
        Self {
            anchor: pos,
            head: pos,
        }
    }

    pub fn new(anchor: Position, head: Position) -> Self {
        Self { anchor, head }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn start(&self) -> Position {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> Position {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> (Position, Position) {
        (self.start(), self.end())
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }
}

/// Maintains the multi-selection invariant:
/// - Always non-empty
/// - Sorted by `start()`
/// - Non-overlapping (colliding selections/carets are merged)
/// - Tracks `primary` index and `addition_stack` for `Ctrl+G`/`Ctrl+U`
#[derive(Debug, Clone)]
pub(crate) struct SelectionSet {
    selections: Vec<Selection>,
    ids: Vec<u64>,
    addition_stack: Vec<u64>,
    primary: usize,
    next_id: u64,
}

impl SelectionSet {
    pub fn single_caret(pos: Position) -> Self {
        Self::single(Selection::caret(pos))
    }

    pub fn single(sel: Selection) -> Self {
        Self {
            selections: vec![sel],
            ids: vec![1],
            addition_stack: vec![1],
            primary: 0,
            next_id: 2,
        }
    }

    pub fn restore(selections: Vec<Selection>, primary: usize) -> Self {
        if selections.is_empty() {
            return Self::single_caret(Position::default());
        }
        let mut ids = Vec::with_capacity(selections.len());
        let mut next_id = 1u64;
        for _ in &selections {
            ids.push(next_id);
            next_id += 1;
        }
        let clamped_primary = primary.min(selections.len() - 1);
        let mut set = Self {
            selections,
            addition_stack: ids.clone(),
            ids,
            primary: clamped_primary,
            next_id,
        };
        set.normalize();
        set
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    pub fn selections_mut(&mut self) -> &mut [Selection] {
        &mut self.selections
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn primary(&self) -> Selection {
        self.selections[self.primary]
    }

    pub fn len(&self) -> usize {
        self.selections.len()
    }

    pub fn latest_added(&self) -> Selection {
        if let Some(&id) = self.addition_stack.last()
            && let Some(idx) = self.ids.iter().position(|&x| x == id)
        {
            return self.selections[idx];
        }
        self.primary()
    }

    pub fn add_occurrence(&mut self, sel: Selection) {
        let id = self.next_id;
        self.next_id += 1;
        self.selections.push(sel);
        self.ids.push(id);
        self.addition_stack.push(id);
        self.primary = self.selections.len() - 1;
        self.normalize();
    }

    pub fn pop_last_occurrence(&mut self) -> bool {
        if self.selections.len() <= 1 {
            return false;
        }
        let removed_idx = loop {
            match self.addition_stack.pop() {
                Some(id) => {
                    if let Some(idx) = self.ids.iter().position(|&x| x == id) {
                        break idx;
                    }
                }
                None => break self.primary,
            }
        };

        self.selections.remove(removed_idx);
        self.ids.remove(removed_idx);

        if let Some(&top_id) = self.addition_stack.last()
            && let Some(idx) = self.ids.iter().position(|&x| x == top_id)
        {
            self.primary = idx;
        } else {
            self.primary = self.primary.min(self.selections.len() - 1);
        }
        true
    }

    pub fn collapse_to_primary(&mut self) -> bool {
        if self.selections.len() <= 1 {
            return false;
        }
        let pos = self.primary().head;
        *self = Self::single_caret(pos);
        true
    }

    pub fn reset_single(&mut self, sel: Selection) {
        let id = self.next_id;
        self.next_id += 1;
        self.selections.clear();
        self.selections.push(sel);
        self.ids.clear();
        self.ids.push(id);
        self.addition_stack.clear();
        self.addition_stack.push(id);
        self.primary = 0;
    }

    pub fn normalize(&mut self) {
        if self.selections.is_empty() {
            *self = Self::single_caret(Position::default());
            return;
        }

        let mut primary_id = self.ids[self.primary];
        let mut items: Vec<(Selection, u64)> = self
            .selections
            .iter()
            .copied()
            .zip(self.ids.iter().copied())
            .collect();

        items.sort_by_key(|(sel, _)| (sel.start(), sel.end()));

        let mut merged: Vec<(Selection, u64)> = Vec::with_capacity(items.len());
        for (sel, id) in items {
            if let Some((prev_sel, prev_id)) = merged.last_mut()
                && should_merge(*prev_sel, sel)
            {
                let (new_sel, kept_id) = merge_pair(*prev_sel, *prev_id, sel, id, primary_id);
                if *prev_id == primary_id || id == primary_id {
                    primary_id = kept_id;
                }
                *prev_sel = new_sel;
                *prev_id = kept_id;
                continue;
            }
            merged.push((sel, id));
        }

        self.selections = merged.iter().map(|(s, _)| *s).collect();
        self.ids = merged.iter().map(|(_, id)| *id).collect();
        self.addition_stack.retain(|id| self.ids.contains(id));
        if self.addition_stack.is_empty() {
            self.addition_stack.push(self.ids[0]);
        }
        self.primary = self
            .ids
            .iter()
            .position(|&id| id == primary_id)
            .unwrap_or(0);
    }
}

fn should_merge(a: Selection, b: Selection) -> bool {
    let (a_start, a_end) = a.range();
    let (b_start, b_end) = b.range();
    if a.is_empty() && b.is_empty() {
        a_start == b_start
    } else if a.is_empty() {
        b_start <= a_start && a_start <= b_end
    } else if b.is_empty() {
        a_start <= b_start && b_start <= a_end
    } else {
        // Strict overlap only: adjacent selections like "aa" + "aa" in "aaaa" stay distinct.
        b_start < a_end
    }
}

fn merge_pair(
    a: Selection,
    id_a: u64,
    b: Selection,
    id_b: u64,
    primary_id: u64,
) -> (Selection, u64) {
    let start = a.start().min(b.start());
    let end = a.end().max(b.end());
    let (kept_id, reversed) = if id_b == primary_id {
        (id_b, b.is_reversed())
    } else {
        (id_a, a.is_reversed())
    };
    let merged = if reversed {
        Selection::new(end, start)
    } else {
        Selection::new(start, end)
    };
    (merged, kept_id)
}

pub(crate) fn line_char_len(line: &str) -> usize {
    line.chars().count()
}

pub(crate) fn char_to_byte(line: &str, char_idx: usize) -> usize {
    line.char_indices()
        .nth(char_idx)
        .map_or(line.len(), |(byte_idx, _)| byte_idx)
}

pub(crate) fn slice_chars(line: &str, start_col: usize, end_col: usize) -> &str {
    let start = char_to_byte(line, start_col);
    let end = char_to_byte(line, end_col);
    &line[start..end]
}

pub(crate) fn adjust_pos_after_replace(
    pos: Position,
    old_end: Position,
    new_end: Position,
) -> Position {
    if pos < old_end {
        return pos;
    }
    if pos.row == old_end.row {
        let col = (pos.col as isize + new_end.col as isize - old_end.col as isize).max(0) as usize;
        Position::new(new_end.row, col)
    } else {
        let row = (pos.row as isize + new_end.row as isize - old_end.row as isize).max(0) as usize;
        Position::new(row, pos.col)
    }
}
