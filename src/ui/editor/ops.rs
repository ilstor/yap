//! Editing, indentation, and copy/cut/paste operations for `BodyEditor`.

use std::collections::BTreeSet;

use super::BodyEditor;
use super::history::{EditCoalesceKind, LineDiffEntry};
use super::selection::{
    Position, Selection, adjust_pos_after_replace, char_to_byte, line_char_len, slice_chars,
};

impl BodyEditor {
    pub fn insert_char(&mut self, ch: char) {
        if ch == '\n' || ch == '\r' {
            self.insert_newline();
            return;
        }
        let sels = self.selections.selections();
        let kind = if sels.len() == 1 {
            if !sels[0].is_empty() {
                self.history.break_coalescing();
            }
            EditCoalesceKind::InsertChar
        } else {
            EditCoalesceKind::Other
        };
        let text = ch.to_string();
        let specs = sels
            .iter()
            .map(|s| (s.start(), s.end(), text.clone()))
            .collect();
        self.apply_replacements(specs, kind);
    }

    pub fn insert_newline(&mut self) {
        let indent_width = self.indent_width;
        let specs = self
            .selections
            .selections()
            .iter()
            .map(|s| {
                let start = s.start();
                let before = slice_chars(&self.lines[start.row], 0, start.col);
                let base_indent: String = before
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let trimmed = before.trim_end();
                let extra = if trimmed.ends_with('{') || trimmed.ends_with('[') {
                    " ".repeat(indent_width)
                } else {
                    String::new()
                };
                (start, s.end(), format!("\n{base_indent}{extra}"))
            })
            .collect();
        self.apply_replacements(specs, EditCoalesceKind::Other);
    }

    pub fn backspace(&mut self) {
        let sels = self.selections.selections();
        let kind = if sels.len() == 1 {
            if !sels[0].is_empty() {
                self.history.break_coalescing();
            }
            EditCoalesceKind::Backspace
        } else {
            EditCoalesceKind::Other
        };

        let specs = sels
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    (s.start(), s.end(), String::new())
                } else {
                    let pos = s.head;
                    if pos.col > 0 {
                        (Position::new(pos.row, pos.col - 1), pos, String::new())
                    } else if pos.row > 0 {
                        let prev_len = line_char_len(&self.lines[pos.row - 1]);
                        (Position::new(pos.row - 1, prev_len), pos, String::new())
                    } else {
                        (pos, pos, String::new())
                    }
                }
            })
            .collect();
        self.apply_replacements(specs, kind);
    }

    pub fn delete(&mut self) {
        let specs = self
            .selections
            .selections()
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    (s.start(), s.end(), String::new())
                } else {
                    let pos = s.head;
                    let len = line_char_len(&self.lines[pos.row]);
                    if pos.col < len {
                        (pos, Position::new(pos.row, pos.col + 1), String::new())
                    } else if pos.row + 1 < self.lines.len() {
                        (pos, Position::new(pos.row + 1, 0), String::new())
                    } else {
                        (pos, pos, String::new())
                    }
                }
            })
            .collect();
        self.apply_replacements(specs, EditCoalesceKind::Other);
    }

    pub fn indent(&mut self) {
        let spaces = " ".repeat(self.indent_width);
        let sels = self.selections.selections();
        if sels.iter().all(|s| s.is_empty()) {
            let specs = sels
                .iter()
                .map(|s| (s.start(), s.end(), spaces.clone()))
                .collect();
            self.apply_replacements(specs, EditCoalesceKind::Other);
            return;
        }

        let mut line_rows = BTreeSet::new();
        for sel in sels {
            if !sel.is_empty() {
                for row in touched_row_range(*sel) {
                    line_rows.insert(row);
                }
            }
        }

        let mut min_row = *line_rows.first().unwrap_or(&0);
        let mut max_row = *line_rows.last().unwrap_or(&0);
        for sel in sels {
            if sel.is_empty() {
                min_row = min_row.min(sel.head.row);
                max_row = max_row.max(sel.head.row);
            }
        }

        let before_slice = self.lines[min_row..=max_row].to_vec();
        let before_sels = sels.to_vec();
        let before_primary = self.selections.primary_index();

        for &row in &line_rows {
            self.lines[row].insert_str(0, &spaces);
        }

        let mut empty_carets_on_other_rows = Vec::new();
        for (idx, sel) in self.selections.selections_mut().iter_mut().enumerate() {
            if sel.is_empty() {
                if line_rows.contains(&sel.head.row) {
                    let pos = Position::new(sel.head.row, sel.head.col + self.indent_width);
                    *sel = Selection::caret(pos);
                } else {
                    empty_carets_on_other_rows.push((idx, sel.head));
                }
            } else {
                let (start, end) = sel.range();
                let skip_last_col0 = end.row > start.row && end.col == 0;
                if line_rows.contains(&sel.anchor.row) && !(skip_last_col0 && sel.anchor == end) {
                    sel.anchor.col += self.indent_width;
                }
                if line_rows.contains(&sel.head.row) && !(skip_last_col0 && sel.head == end) {
                    sel.head.col += self.indent_width;
                }
            }
        }

        for (idx, pos) in empty_carets_on_other_rows.into_iter().rev() {
            let byte = char_to_byte(&self.lines[pos.row], pos.col);
            self.lines[pos.row].insert_str(byte, &spaces);
            let shifted = Position::new(pos.row, pos.col + self.indent_width);
            self.selections.selections_mut()[idx] = Selection::caret(shifted);
            for j in (idx + 1)..self.selections.len() {
                let other = &mut self.selections.selections_mut()[j];
                other.anchor = adjust_pos_after_replace(other.anchor, pos, shifted);
                other.head = adjust_pos_after_replace(other.head, pos, shifted);
            }
        }

        self.selections.normalize();
        let after_slice = self.lines[min_row..=max_row].to_vec();
        self.history.record(LineDiffEntry::trimmed(
            min_row,
            before_slice,
            after_slice,
            (before_sels, before_primary),
            (
                self.selections.selections().to_vec(),
                self.selections.primary_index(),
            ),
            EditCoalesceKind::Other,
        ));
    }

    pub fn dedent(&mut self) {
        let sels = self.selections.selections();
        let mut rows = BTreeSet::new();
        for sel in sels {
            for row in touched_row_range(*sel) {
                rows.insert(row);
            }
        }
        let Some(&min_row) = rows.first() else {
            return;
        };
        let max_row = *rows.last().unwrap_or(&min_row);

        let mut removals: Vec<(usize, usize)> = Vec::new();
        for &row in &rows {
            let removed = leading_dedent_chars(&self.lines[row], self.indent_width);
            if removed > 0 {
                removals.push((row, removed));
            }
        }
        if removals.is_empty() {
            return;
        }

        let before_slice = self.lines[min_row..=max_row].to_vec();
        let before_sels = sels.to_vec();
        let before_primary = self.selections.primary_index();

        for &(row, removed) in &removals {
            let byte_end = char_to_byte(&self.lines[row], removed);
            self.lines[row].drain(..byte_end);
        }

        for sel in self.selections.selections_mut() {
            for &(row, removed) in &removals {
                if sel.anchor.row == row {
                    sel.anchor.col = sel.anchor.col.saturating_sub(removed);
                }
                if sel.head.row == row {
                    sel.head.col = sel.head.col.saturating_sub(removed);
                }
            }
        }
        self.selections.normalize();

        let after_slice = self.lines[min_row..=max_row].to_vec();
        self.history.record(LineDiffEntry::trimmed(
            min_row,
            before_slice,
            after_slice,
            (before_sels, before_primary),
            (
                self.selections.selections().to_vec(),
                self.selections.primary_index(),
            ),
            EditCoalesceKind::Other,
        ));
    }

    pub fn copy_text(&self) -> Option<String> {
        let non_empty: Vec<String> = self
            .selections
            .selections()
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| self.extract_selection_text(*s))
            .collect();
        if !non_empty.is_empty() {
            return Some(non_empty.join("\n"));
        }

        let current_line = &self.lines[self.row()];
        if current_line.is_empty() {
            None
        } else {
            Some(current_line.clone())
        }
    }

    pub fn cut_text(&mut self) -> Option<String> {
        let non_empty: Vec<String> = self
            .selections
            .selections()
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| self.extract_selection_text(*s))
            .collect();
        if !non_empty.is_empty() {
            let copied = non_empty.join("\n");
            let specs = self
                .selections
                .selections()
                .iter()
                .map(|s| (s.start(), s.end(), String::new()))
                .collect();
            self.apply_replacements(specs, EditCoalesceKind::Other);
            return Some(copied);
        }

        if self.lines.len() == 1 && self.lines[0].is_empty() {
            return None;
        }

        let mut rows: BTreeSet<usize> = BTreeSet::new();
        for sel in self.selections.selections() {
            rows.insert(sel.head.row);
        }
        let min_row = *rows.first().unwrap_or(&0);
        let max_row = *rows.last().unwrap_or(&min_row);

        let old_len = self.lines.len();
        let before_slice = self.lines[min_row..=max_row].to_vec();
        let before_sels = self.selections.selections().to_vec();
        let before_primary = self.selections.primary_index();

        let copied = rows
            .iter()
            .map(|&r| self.lines[r].as_str())
            .collect::<Vec<_>>()
            .join("\n");

        for &row in rows.iter().rev() {
            self.lines.remove(row);
        }
        let kept_count = self.lines.len();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }

        let target_row = min_row.min(self.lines.len().saturating_sub(1));
        self.selections
            .reset_single(Selection::caret(Position::new(target_row, 0)));

        let after_slice = if kept_count == 0 {
            vec![String::new()]
        } else {
            let untouched_after = old_len - (max_row + 1);
            let new_end_row = self.lines.len() - untouched_after;
            self.lines[min_row..new_end_row].to_vec()
        };

        self.history.record(LineDiffEntry::trimmed(
            min_row,
            before_slice,
            after_slice,
            (before_sels, before_primary),
            (
                self.selections.selections().to_vec(),
                self.selections.primary_index(),
            ),
            EditCoalesceKind::Other,
        ));
        Some(copied)
    }

    pub fn paste(&mut self, text: &str) {
        let normalized = normalize_newlines(text);
        let count = self.selections.len();
        let specs = if count > 1 {
            let pasted_lines: Vec<&str> = normalized.split('\n').collect();
            if pasted_lines.len() == count {
                self.selections
                    .selections()
                    .iter()
                    .zip(pasted_lines)
                    .map(|(s, line)| (s.start(), s.end(), (*line).to_string()))
                    .collect()
            } else {
                self.selections
                    .selections()
                    .iter()
                    .map(|s| (s.start(), s.end(), normalized.clone()))
                    .collect()
            }
        } else {
            self.selections
                .selections()
                .iter()
                .map(|s| (s.start(), s.end(), normalized.clone()))
                .collect()
        };
        self.apply_replacements(specs, EditCoalesceKind::Other);
    }

    fn apply_replacements(
        &mut self,
        specs: Vec<(Position, Position, String)>,
        kind: EditCoalesceKind,
    ) {
        if specs.iter().all(|(s, e, text)| s == e && text.is_empty()) {
            return;
        }

        let min_row = specs.iter().map(|(s, _, _)| s.row).min().unwrap_or(0);
        let old_end_row = specs
            .iter()
            .map(|(_, e, _)| e.row + 1)
            .max()
            .unwrap_or(1)
            .min(self.lines.len());

        let before_slice = self.lines[min_row..old_end_row].to_vec();
        let before_sels = self.selections.selections().to_vec();
        let before_primary = self.selections.primary_index();

        let mut total_line_delta = 0isize;
        for i in (0..specs.len()).rev() {
            let (start, end, ref text) = specs[i];
            if start == end && text.is_empty() {
                self.selections.selections_mut()[i] = Selection::caret(start);
                continue;
            }

            let (new_end, line_delta) = replace_range_in_lines(&mut self.lines, start, end, text);
            total_line_delta += line_delta;
            self.selections.selections_mut()[i] = Selection::caret(new_end);

            for j in (i + 1)..specs.len() {
                let other = &mut self.selections.selections_mut()[j];
                other.anchor = adjust_pos_after_replace(other.anchor, end, new_end);
                other.head = adjust_pos_after_replace(other.head, end, new_end);
            }
        }

        self.selections.normalize();

        let new_end_row = (old_end_row as isize + total_line_delta).max(min_row as isize) as usize;
        let after_slice = self.lines[min_row..new_end_row].to_vec();
        self.history.record(LineDiffEntry::trimmed(
            min_row,
            before_slice,
            after_slice,
            (before_sels, before_primary),
            (
                self.selections.selections().to_vec(),
                self.selections.primary_index(),
            ),
            kind,
        ));
    }
}

pub(super) fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn touched_row_range(sel: Selection) -> std::ops::RangeInclusive<usize> {
    if sel.is_empty() {
        return sel.head.row..=sel.head.row;
    }
    let (start, end) = sel.range();
    let last_row = if end.row > start.row && end.col == 0 {
        end.row - 1
    } else {
        end.row
    };
    start.row..=last_row
}

fn leading_dedent_chars(line: &str, indent_width: usize) -> usize {
    if line.starts_with('\t') {
        1
    } else {
        line.chars()
            .take(indent_width)
            .take_while(|c| *c == ' ')
            .count()
    }
}

fn replace_range_in_lines(
    lines: &mut Vec<String>,
    start: Position,
    end: Position,
    text: &str,
) -> (Position, isize) {
    let start_byte = char_to_byte(&lines[start.row], start.col);
    let end_byte = char_to_byte(&lines[end.row], end.col);
    let prefix = lines[start.row][..start_byte].to_string();
    let suffix = lines[end.row][end_byte..].to_string();
    let combined = format!("{prefix}{text}{suffix}");
    let inserted_lines: Vec<String> = combined.split('\n').map(str::to_string).collect();

    let text_lines: Vec<&str> = text.split('\n').collect();
    let new_end = if text_lines.len() == 1 {
        Position::new(start.row, start.col + text_lines[0].chars().count())
    } else {
        Position::new(
            start.row + text_lines.len() - 1,
            text_lines.last().unwrap().chars().count(),
        )
    };

    let old_count = (end.row - start.row + 1) as isize;
    let new_count = inserted_lines.len() as isize;
    lines.splice(start.row..=end.row, inserted_lines);
    (new_end, new_count - old_count)
}
