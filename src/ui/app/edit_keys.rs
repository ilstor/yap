use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::types::{EditMode, TextTarget, clamp_editor_scroll};

impl App {
    pub(super) fn handle_edit_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let mut mode = std::mem::replace(&mut self.edit, EditMode::None);
        match &mut mode {
            EditMode::None => {}
            EditMode::Url { value, cursor } => {
                if has_non_text_modifier(modifiers) {
                    self.edit = mode;
                    return;
                }
                match code {
                    KeyCode::Esc => {
                        self.note("URL edit cancelled");
                    }
                    KeyCode::Up | KeyCode::Down => {
                        self.edit = mode;
                        self.open_method_picker();
                    }
                    KeyCode::Tab | KeyCode::BackTab => {
                        let trimmed = value.trim().to_string();
                        if !trimmed.is_empty()
                            && let Some(idx) = self.selected_entry_index()
                            && self.entries[idx].request.url != trimmed
                        {
                            self.entries[idx].request.url = trimmed;
                            self.mark_dirty(idx);
                            self.recompute_prepared();
                        }
                        if code == KeyCode::Tab {
                            self.next_focus();
                        } else {
                            self.prev_focus();
                        }
                    }
                    KeyCode::Enter => {
                        let trimmed = value.trim().to_string();
                        if trimmed.is_empty() {
                            self.note("URL cannot be empty");
                            self.edit = mode;
                            return;
                        }
                        if let Some(idx) = self.selected_entry_index() {
                            self.entries[idx].request.url = trimmed;
                            self.mark_dirty(idx);
                            self.recompute_prepared();
                            self.note("URL updated");
                        }
                    }
                    _ => {
                        apply_single_line_key(value, cursor, code, modifiers);
                        self.edit = mode;
                    }
                }
            }
            EditMode::Kv { row, value, cursor } => {
                if has_non_text_modifier(modifiers) {
                    self.edit = mode;
                    return;
                }
                match code {
                    KeyCode::Esc => {
                        self.note("edit cancelled");
                    }
                    KeyCode::Enter => {
                        let row = *row;
                        let raw = value.clone();
                        if !self.commit_kv_edit(row, &raw) {
                            self.edit = mode;
                        }
                    }
                    _ => {
                        apply_single_line_key(value, cursor, code, modifiers);
                        self.edit = mode;
                    }
                }
            }
            EditMode::Body {
                target,
                lines,
                row,
                col,
                scroll,
            } => {
                let target = *target;
                if matches!(code, KeyCode::Char('s' | 'S'))
                    && modifiers.contains(KeyModifiers::CONTROL)
                {
                    let content = lines.join("\n");
                    self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                    self.commit_text_edit(target, content, "body updated");
                    if target != TextTarget::Global {
                        self.save_selected();
                    }
                    return;
                }
                if has_non_text_modifier(modifiers)
                    && !matches!(code, KeyCode::PageUp | KeyCode::PageDown)
                {
                    self.edit = mode;
                    return;
                }
                match code {
                    KeyCode::Esc => {
                        let content = lines.join("\n");
                        self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                        self.commit_text_edit(target, content, "body updated");
                        return;
                    }
                    KeyCode::Enter => {
                        let (left, right) = split_at_char(&lines[*row], *col);
                        let tail = right.to_string();
                        lines[*row] = left.to_string();
                        *row += 1;
                        lines.insert(*row, tail);
                        *col = 0;
                    }
                    KeyCode::Backspace => {
                        if *col > 0 {
                            *col -= 1;
                            remove_char_at(&mut lines[*row], *col);
                        } else if *row > 0 {
                            let current = lines.remove(*row);
                            *row -= 1;
                            *col = lines[*row].chars().count();
                            lines[*row].push_str(&current);
                        }
                    }
                    KeyCode::Delete => {
                        let len = lines[*row].chars().count();
                        if *col < len {
                            remove_char_at(&mut lines[*row], *col);
                        } else if *row + 1 < lines.len() {
                            let next = lines.remove(*row + 1);
                            lines[*row].push_str(&next);
                        }
                    }
                    KeyCode::Left => {
                        if *col > 0 {
                            *col -= 1;
                        } else if *row > 0 {
                            *row -= 1;
                            *col = lines[*row].chars().count();
                        }
                    }
                    KeyCode::Right => {
                        let len = lines[*row].chars().count();
                        if *col < len {
                            *col += 1;
                        } else if *row + 1 < lines.len() {
                            *row += 1;
                            *col = 0;
                        }
                    }
                    KeyCode::Up => {
                        if *row > 0 {
                            *row -= 1;
                            *col = (*col).min(lines[*row].chars().count());
                        }
                    }
                    KeyCode::Down => {
                        if *row + 1 < lines.len() {
                            *row += 1;
                            *col = (*col).min(lines[*row].chars().count());
                        }
                    }
                    KeyCode::PageUp => {
                        let step = if self.body_editor_height > 0 {
                            self.body_editor_height.saturating_sub(1).max(1)
                        } else {
                            10
                        };
                        *row = row.saturating_sub(step);
                        *col = (*col).min(lines[*row].chars().count());
                        *scroll = scroll.saturating_sub(step);
                    }
                    KeyCode::PageDown => {
                        let step = if self.body_editor_height > 0 {
                            self.body_editor_height.saturating_sub(1).max(1)
                        } else {
                            10
                        };
                        *row = (*row + step).min(lines.len().saturating_sub(1));
                        *col = (*col).min(lines[*row].chars().count());
                        *scroll = scroll.saturating_add(step);
                    }
                    KeyCode::Home => *col = 0,
                    KeyCode::End => *col = lines[*row].chars().count(),
                    KeyCode::Tab | KeyCode::BackTab => {
                        let content = lines.join("\n");
                        self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                        self.commit_text_edit(target, content, "body updated");
                        if code == KeyCode::Tab {
                            self.next_focus();
                        } else {
                            self.prev_focus();
                        }
                        return;
                    }
                    KeyCode::Char(ch) if !has_non_text_modifier(modifiers) => {
                        insert_char_at(&mut lines[*row], *col, ch);
                        *col += 1;
                    }
                    _ => {}
                }
                if self.body_editor_height > 0 {
                    *scroll =
                        clamp_editor_scroll(*scroll, *row, lines.len(), self.body_editor_height);
                }
                self.body_editor_follow_cursor = true;
                self.edit = mode;
            }
        }
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

fn insert_char_at(s: &mut String, char_idx: usize, ch: char) {
    let byte_idx = char_to_byte_idx(s, char_idx);
    s.insert(byte_idx, ch);
}

fn remove_char_at(s: &mut String, char_idx: usize) -> Option<char> {
    let byte_idx = char_to_byte_idx(s, char_idx);
    if byte_idx < s.len() {
        Some(s.remove(byte_idx))
    } else {
        None
    }
}

fn split_at_char(s: &str, char_idx: usize) -> (&str, &str) {
    let byte_idx = char_to_byte_idx(s, char_idx);
    s.split_at(byte_idx)
}

/// Modifiers that should never be treated as plain text input or bare-key
/// actions (`Ctrl`, `Super`/`Cmd`, `Meta`). `Alt` is intentionally excluded so
/// macOS/European keyboard layouts can still type symbols via `Option`.
pub(super) fn has_non_text_modifier(modifiers: KeyModifiers) -> bool {
    modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::META)
}

pub(super) fn apply_single_line_key(
    value: &mut String,
    cursor: &mut usize,
    code: KeyCode,
    modifiers: KeyModifiers,
) {
    match code {
        KeyCode::Left => *cursor = cursor.saturating_sub(1),
        KeyCode::Right => *cursor = (*cursor + 1).min(value.chars().count()),
        KeyCode::Home => *cursor = 0,
        KeyCode::End => *cursor = value.chars().count(),
        KeyCode::Backspace => {
            if *cursor > 0 {
                *cursor -= 1;
                remove_char_at(value, *cursor);
            }
        }
        KeyCode::Delete => {
            if *cursor < value.chars().count() {
                remove_char_at(value, *cursor);
            }
        }
        KeyCode::Char(ch) if !has_non_text_modifier(modifiers) => {
            insert_char_at(value, *cursor, ch);
            *cursor += 1;
        }
        _ => {}
    }
}
