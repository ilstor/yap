//! Multi-line, multi-cursor editor engine used by `EditMode::Body`.

#![allow(dead_code)]

mod history;
mod navigation;
mod ops;
mod selection;
#[cfg(test)]
mod tests;

pub use selection::{Position, Selection};

use history::EditHistory;
use ops::normalize_newlines;
use selection::{SelectionSet, line_char_len};

pub const DEFAULT_INDENT_WIDTH: usize = 2;

/// Multi-line, multi-selection editor buffer with coalesced undo/redo and viewport sync.
#[derive(Debug, Clone)]
pub struct BodyEditor {
    pub(super) lines: Vec<String>,
    pub(super) selections: SelectionSet,
    pub(super) history: EditHistory,
    pub(super) indent_width: usize,
    pub(super) scroll_y: usize,
    pub(super) scroll_x: usize,
}

impl BodyEditor {
    /// Create an editor from raw text and an indentation width (typically `2`).
    pub fn from_text(text: &str, indent_width: usize) -> Self {
        let normalized = normalize_newlines(text);
        let lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
        Self {
            lines,
            selections: SelectionSet::single_caret(Position::new(0, 0)),
            history: EditHistory::new(),
            indent_width,
            scroll_y: 0,
            scroll_x: 0,
        }
    }

    /// Create an editor from pre-split lines, a clamped cursor `(row, col)`, and `scroll_y`.
    pub fn from_lines(lines: Vec<String>, row: usize, col: usize, scroll_y: usize) -> Self {
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        let clamped_row = row.min(lines.len().saturating_sub(1));
        let clamped_col = col.min(line_char_len(&lines[clamped_row]));
        let clamped_scroll = scroll_y.min(lines.len().saturating_sub(1));
        Self {
            lines,
            selections: SelectionSet::single_caret(Position::new(clamped_row, clamped_col)),
            history: EditHistory::new(),
            indent_width: DEFAULT_INDENT_WIDTH,
            scroll_y: clamped_scroll,
            scroll_x: 0,
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn selections(&self) -> &[Selection] {
        self.selections.selections()
    }

    pub fn primary_index(&self) -> usize {
        self.selections.primary_index()
    }

    pub fn primary_selection(&self) -> Selection {
        self.selections.primary()
    }

    pub fn row(&self) -> usize {
        self.primary_selection().head.row
    }

    pub fn col(&self) -> usize {
        self.primary_selection().head.col
    }

    pub fn has_multi_cursors(&self) -> bool {
        self.selections.len() > 1
    }

    pub fn has_selection(&self) -> bool {
        self.selections.selections().iter().any(|s| !s.is_empty())
    }

    pub fn selection_count(&self) -> usize {
        self.selections.len()
    }

    pub fn scroll_y(&self) -> usize {
        self.scroll_y
    }

    pub fn scroll_x(&self) -> usize {
        self.scroll_x
    }

    pub fn set_scroll_y(&mut self, scroll_y: usize) {
        self.scroll_y = scroll_y.min(self.lines.len().saturating_sub(1));
    }

    pub fn indent_width(&self) -> usize {
        self.indent_width
    }

    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.history.pop_undo() else {
            return false;
        };
        let end_row = entry.start_row + entry.new_lines.len();
        self.lines
            .splice(entry.start_row..end_row, entry.old_lines.iter().cloned());
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.selections =
            SelectionSet::restore(entry.before_selections.clone(), entry.before_primary);
        self.history.push_redo(entry);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.history.pop_redo() else {
            return false;
        };
        let end_row = entry.start_row + entry.old_lines.len();
        self.lines
            .splice(entry.start_row..end_row, entry.new_lines.iter().cloned());
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.selections =
            SelectionSet::restore(entry.after_selections.clone(), entry.after_primary);
        self.history.push_undo_raw(entry);
        true
    }
}
