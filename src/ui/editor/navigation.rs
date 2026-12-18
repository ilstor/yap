//! Navigation, multi-occurrence selection (`Ctrl+G`/`Ctrl+U`), and viewport sync.

use super::BodyEditor;
use super::selection::{Position, Selection, char_to_byte, line_char_len, slice_chars};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Space,
    Punct,
}

fn classify_char(ch: char) -> CharClass {
    if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Punct
    }
}

fn is_word_char(ch: char) -> bool {
    classify_char(ch) == CharClass::Word
}

impl BodyEditor {
    pub fn move_left(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            if !extend && !sel.is_empty() {
                let pos = sel.start();
                *sel = Selection::caret(pos);
            } else {
                let next = step_left(&self.lines, sel.head);
                *sel = moved_selection(*sel, next, extend);
            }
        }
        self.selections.normalize();
    }

    pub fn move_right(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            if !extend && !sel.is_empty() {
                let pos = sel.end();
                *sel = Selection::caret(pos);
            } else {
                let next = step_right(&self.lines, sel.head);
                *sel = moved_selection(*sel, next, extend);
            }
        }
        self.selections.normalize();
    }

    pub fn move_up(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            let next = if sel.head.row > 0 {
                let row = sel.head.row - 1;
                Position::new(row, sel.head.col.min(line_char_len(&self.lines[row])))
            } else {
                Position::new(0, 0)
            };
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_down(&mut self, extend: bool) {
        self.history.break_coalescing();
        let last_row = self.lines.len().saturating_sub(1);
        for sel in self.selections.selections_mut() {
            let next = if sel.head.row < last_row {
                let row = sel.head.row + 1;
                Position::new(row, sel.head.col.min(line_char_len(&self.lines[row])))
            } else {
                Position::new(last_row, line_char_len(&self.lines[last_row]))
            };
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            let next = step_word_left(&self.lines, sel.head);
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            let next = step_word_right(&self.lines, sel.head);
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_home(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            let next = Position::new(sel.head.row, 0);
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_end(&mut self, extend: bool) {
        self.history.break_coalescing();
        for sel in self.selections.selections_mut() {
            let next = Position::new(sel.head.row, line_char_len(&self.lines[sel.head.row]));
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.history.break_coalescing();
        let next = Position::new(0, 0);
        for sel in self.selections.selections_mut() {
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.history.break_coalescing();
        let last_row = self.lines.len().saturating_sub(1);
        let next = Position::new(last_row, line_char_len(&self.lines[last_row]));
        for sel in self.selections.selections_mut() {
            *sel = moved_selection(*sel, next, extend);
        }
        self.selections.normalize();
    }

    pub fn page_up(&mut self, step: usize, extend: bool) {
        self.history.break_coalescing();
        let step = step.max(1);
        for sel in self.selections.selections_mut() {
            let row = sel.head.row.saturating_sub(step);
            let next = Position::new(row, sel.head.col.min(line_char_len(&self.lines[row])));
            *sel = moved_selection(*sel, next, extend);
        }
        if !extend {
            self.scroll_y = self.scroll_y.saturating_sub(step);
        }
        self.selections.normalize();
    }

    pub fn page_down(&mut self, step: usize, extend: bool) {
        self.history.break_coalescing();
        let step = step.max(1);
        let last_row = self.lines.len().saturating_sub(1);
        for sel in self.selections.selections_mut() {
            let row = (sel.head.row + step).min(last_row);
            let next = Position::new(row, sel.head.col.min(line_char_len(&self.lines[row])));
            *sel = moved_selection(*sel, next, extend);
        }
        if !extend {
            self.scroll_y = self.scroll_y.saturating_add(step).min(last_row);
        }
        self.selections.normalize();
    }

    pub fn select_all(&mut self) {
        self.history.break_coalescing();
        let last_row = self.lines.len().saturating_sub(1);
        let last_col = line_char_len(&self.lines[last_row]);
        self.selections.reset_single(Selection::new(
            Position::new(0, 0),
            Position::new(last_row, last_col),
        ));
    }

    pub fn set_cursor(&mut self, row: usize, col: usize) {
        self.history.break_coalescing();
        let clamped_row = row.min(self.lines.len().saturating_sub(1));
        let clamped_col = col.min(line_char_len(&self.lines[clamped_row]));
        self.selections
            .reset_single(Selection::caret(Position::new(clamped_row, clamped_col)));
    }

    /// Extend the primary selection from its anchor to `(row, col)` (used by mouse drag and `Shift+Click`).
    pub fn extend_selection_to(&mut self, row: usize, col: usize) {
        self.history.break_coalescing();
        let clamped_row = row.min(self.lines.len().saturating_sub(1));
        let clamped_col = col.min(line_char_len(&self.lines[clamped_row]));
        let anchor = self.selections.primary().anchor;
        self.selections
            .reset_single(Selection::new(anchor, Position::new(clamped_row, clamped_col)));
    }

    pub fn select_next_occurrence(&mut self) -> Option<usize> {
        self.history.break_coalescing();
        let sels = self.selections.selections();
        if sels.len() == 1 && sels[0].is_empty() {
            let pos = sels[0].head;
            let (start_col, end_col) = initial_selection_bounds_at(&self.lines[pos.row], pos.col)?;
            let initial_sel = Selection::new(
                Position::new(pos.row, start_col),
                Position::new(pos.row, end_col),
            );
            self.selections.reset_single(initial_sel);
            return Some(1);
        }

        let latest = self.selections.latest_added();
        let needle = self.extract_selection_text(latest);
        if needle.is_empty() {
            return None;
        }

        let next_sel = self.find_next_non_overlapping(&needle, latest.end())?;
        self.selections.add_occurrence(next_sel);
        Some(self.selections.len())
    }

    pub fn unselect_last_occurrence(&mut self) -> bool {
        self.history.break_coalescing();
        self.selections.pop_last_occurrence()
    }

    pub fn collapse_to_primary(&mut self) -> bool {
        self.history.break_coalescing();
        self.selections.collapse_to_primary()
    }

    pub fn sync_viewport(&mut self, height: usize, width: usize) {
        let row = self.row();
        let col = self.col();

        if height > 0 {
            let max_y = self.lines.len().saturating_sub(height);
            if row < self.scroll_y {
                self.scroll_y = row;
            } else if row >= self.scroll_y + height {
                self.scroll_y = row + 1 - height;
            }
            self.scroll_y = self.scroll_y.min(max_y);
        }

        if width > 0 {
            if col < self.scroll_x {
                self.scroll_x = col;
            } else if col >= self.scroll_x + width {
                self.scroll_x = col + 1 - width;
            }
        }
    }

    pub(super) fn extract_selection_text(&self, sel: Selection) -> String {
        let (start, end) = sel.range();
        if start.row == end.row {
            return slice_chars(&self.lines[start.row], start.col, end.col).to_string();
        }
        let mut out = String::new();
        out.push_str(&self.lines[start.row][char_to_byte(&self.lines[start.row], start.col)..]);
        for row in (start.row + 1)..end.row {
            out.push('\n');
            out.push_str(&self.lines[row]);
        }
        out.push('\n');
        out.push_str(&self.lines[end.row][..char_to_byte(&self.lines[end.row], end.col)]);
        out
    }

    fn find_next_non_overlapping(&self, needle: &str, after: Position) -> Option<Selection> {
        if !needle.contains('\n') {
            return self.find_next_single_line(needle, after);
        }
        self.find_next_multi_line(needle, after)
    }

    fn find_next_single_line(&self, needle: &str, after: Position) -> Option<Selection> {
        let line_count = self.lines.len();
        for offset in 0..=line_count {
            let row = (after.row + offset) % line_count;
            let line = &self.lines[row];
            let min_col = if offset == 0 { after.col } else { 0 };
            let start_byte = char_to_byte(line, min_col);
            for (rel_byte, matched) in line[start_byte..].match_indices(needle) {
                let abs_byte = start_byte + rel_byte;
                let cand_start_col = line[..abs_byte].chars().count();
                let cand_end_col = cand_start_col + matched.chars().count();
                let cand_start = Position::new(row, cand_start_col);
                let cand_end = Position::new(row, cand_end_col);
                if !self.overlaps_any(cand_start, cand_end) {
                    return Some(Selection::new(cand_start, cand_end));
                }
            }
        }
        None
    }

    fn find_next_multi_line(&self, needle: &str, after: Position) -> Option<Selection> {
        let full = self.lines.join("\n");
        let after_byte = pos_to_full_byte(&self.lines, after);
        for search_range in [&full[after_byte..], &full[..]] {
            let base = if std::ptr::eq(search_range.as_ptr(), full[after_byte..].as_ptr()) {
                after_byte
            } else {
                0
            };
            for (rel_byte, matched) in search_range.match_indices(needle) {
                let abs_start = base + rel_byte;
                let abs_end = abs_start + matched.len();
                let cand_start = full_byte_to_pos(&self.lines, abs_start);
                let cand_end = full_byte_to_pos(&self.lines, abs_end);
                if !self.overlaps_any(cand_start, cand_end) {
                    return Some(Selection::new(cand_start, cand_end));
                }
            }
        }
        None
    }

    fn overlaps_any(&self, start: Position, end: Position) -> bool {
        self.selections.selections().iter().any(|sel| {
            let (s_start, s_end) = sel.range();
            start < s_end && s_start < end
        })
    }
}

fn moved_selection(sel: Selection, next: Position, extend: bool) -> Selection {
    if extend {
        Selection::new(sel.anchor, next)
    } else {
        Selection::caret(next)
    }
}

fn step_left(lines: &[String], pos: Position) -> Position {
    if pos.col > 0 {
        Position::new(pos.row, pos.col - 1)
    } else if pos.row > 0 {
        Position::new(pos.row - 1, line_char_len(&lines[pos.row - 1]))
    } else {
        Position::new(0, 0)
    }
}

fn step_right(lines: &[String], pos: Position) -> Position {
    let len = line_char_len(&lines[pos.row]);
    if pos.col < len {
        Position::new(pos.row, pos.col + 1)
    } else if pos.row + 1 < lines.len() {
        Position::new(pos.row + 1, 0)
    } else {
        Position::new(pos.row, len)
    }
}

fn step_word_left(lines: &[String], pos: Position) -> Position {
    if pos.col == 0 {
        if pos.row > 0 {
            return Position::new(pos.row - 1, line_char_len(&lines[pos.row - 1]));
        }
        return Position::new(0, 0);
    }

    let chars: Vec<char> = lines[pos.row].chars().collect();
    let mut col = pos.col.min(chars.len());
    while col > 0 && classify_char(chars[col - 1]) == CharClass::Space {
        col -= 1;
    }
    if col > 0 {
        let kind = classify_char(chars[col - 1]);
        while col > 0 && classify_char(chars[col - 1]) == kind {
            col -= 1;
        }
    }
    Position::new(pos.row, col)
}

fn step_word_right(lines: &[String], pos: Position) -> Position {
    let chars: Vec<char> = lines[pos.row].chars().collect();
    if pos.col >= chars.len() {
        if pos.row + 1 < lines.len() {
            return Position::new(pos.row + 1, 0);
        }
        return Position::new(pos.row, chars.len());
    }

    let mut col = pos.col;
    while col < chars.len() && classify_char(chars[col]) == CharClass::Space {
        col += 1;
    }
    if col < chars.len() {
        let kind = classify_char(chars[col]);
        while col < chars.len() && classify_char(chars[col]) == kind {
            col += 1;
        }
    }
    Position::new(pos.row, col)
}

fn initial_selection_bounds_at(line: &str, col: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    if let Some(word_idx) = if col < chars.len() && is_word_char(chars[col]) {
        Some(col)
    } else if col > 0 && col <= chars.len() && is_word_char(chars[col - 1]) {
        Some(col - 1)
    } else {
        None
    } {
        let mut start = word_idx;
        while start > 0 && is_word_char(chars[start - 1]) {
            start -= 1;
        }
        let mut end = word_idx + 1;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        return Some((start, end));
    }

    // Allow starting selection on non-word punctuation tokens such as `{`, `[`, `"`, `:`, etc.
    if col < chars.len() && classify_char(chars[col]) == CharClass::Punct {
        return Some((col, col + 1));
    }
    if col > 0 && col <= chars.len() && classify_char(chars[col - 1]) == CharClass::Punct {
        return Some((col - 1, col));
    }
    None
}

fn pos_to_full_byte(lines: &[String], pos: Position) -> usize {
    let mut byte = 0usize;
    for line in &lines[..pos.row] {
        byte += line.len() + 1;
    }
    byte + char_to_byte(&lines[pos.row], pos.col)
}

fn full_byte_to_pos(lines: &[String], mut byte: usize) -> Position {
    for (row, line) in lines.iter().enumerate() {
        if byte <= line.len() {
            return Position::new(row, line[..byte].chars().count());
        }
        byte = byte.saturating_sub(line.len() + 1);
    }
    let last_row = lines.len().saturating_sub(1);
    Position::new(last_row, line_char_len(&lines[last_row]))
}
