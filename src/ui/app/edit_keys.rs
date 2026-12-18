use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::types::{AddStep, EditMode, TextTarget};
use crate::ui::editor::BodyEditor;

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
            EditMode::Body { target, editor } => {
                let target = *target;
                self.message = None;
                let ctrl_only = modifiers.contains(KeyModifiers::CONTROL)
                    && !modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SUPER | KeyModifiers::META);

                if ctrl_only && matches!(code, KeyCode::Char('s' | 'S')) {
                    let content = editor.text();
                    self.dragging_body_selection = false;
                    self.request_scroll = editor.scroll_y().min(u16::MAX as usize) as u16;
                    self.commit_text_edit(target, content, "body updated");
                    if target != TextTarget::Global {
                        self.save_selected();
                    }
                    return;
                }
                if modifiers.intersects(KeyModifiers::SUPER | KeyModifiers::META) {
                    self.edit = mode;
                    return;
                }

                let page_step = if self.body_editor_height > 0 {
                    self.body_editor_height.saturating_sub(1).max(1)
                } else {
                    10
                };
                let extend = modifiers.contains(KeyModifiers::SHIFT);
                let word_nav = modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);

                if ctrl_only {
                    handle_body_ctrl_key(self, editor, code, extend, page_step);
                } else {
                    match code {
                        KeyCode::Esc => {
                            if !editor.collapse_to_primary() {
                                let content = editor.text();
                                self.dragging_body_selection = false;
                                self.request_scroll =
                                    editor.scroll_y().min(u16::MAX as usize) as u16;
                                self.commit_text_edit(target, content, "body updated");
                                return;
                            }
                        }
                        KeyCode::Enter => editor.insert_newline(),
                        KeyCode::Backspace => editor.backspace(),
                        KeyCode::Delete => editor.delete(),
                        KeyCode::Left if word_nav => editor.move_word_left(extend),
                        KeyCode::Right if word_nav => editor.move_word_right(extend),
                        KeyCode::Left => editor.move_left(extend),
                        KeyCode::Right => editor.move_right(extend),
                        KeyCode::Up => editor.move_up(extend),
                        KeyCode::Down => editor.move_down(extend),
                        KeyCode::PageUp => editor.page_up(page_step, extend),
                        KeyCode::PageDown => editor.page_down(page_step, extend),
                        KeyCode::Home => editor.move_home(extend),
                        KeyCode::End => editor.move_end(extend),
                        KeyCode::Tab if extend => editor.dedent(),
                        KeyCode::Tab => editor.indent(),
                        KeyCode::BackTab => editor.dedent(),
                        KeyCode::Char(ch) if !has_non_text_modifier(modifiers) => {
                            editor.insert_char(ch);
                        }
                        _ => {}
                    }
                }

                if self.body_editor_height > 0 || self.body_editor_text_width > 0 {
                    editor.sync_viewport(self.body_editor_height, self.body_editor_text_width);
                }
                self.body_editor_follow_cursor = true;
                self.edit = mode;
            }
        }
    }

    /// Handle terminal bracketed paste across the body editor and single-line inputs.
    pub fn handle_paste(&mut self, text: &str) {
        if self.method_picker_open || self.env_picker_open || self.theme_picker_open {
            return;
        }
        if let Some(AddStep::Input { value, cursor, .. }) = &mut self.add_dialog {
            let clean = sanitize_single_line_paste(text);
            insert_str_at(value, *cursor, &clean);
            *cursor += clean.chars().count();
            return;
        }
        if self.add_dialog.is_some() {
            return;
        }
        match &mut self.edit {
            EditMode::Body { editor, .. } => {
                self.message = None;
                editor.paste(text);
                if self.body_editor_height > 0 || self.body_editor_text_width > 0 {
                    editor.sync_viewport(self.body_editor_height, self.body_editor_text_width);
                }
                self.body_editor_follow_cursor = true;
                return;
            }
            EditMode::Url { value, cursor } | EditMode::Kv { value, cursor, .. } => {
                let clean = sanitize_single_line_paste(text);
                insert_str_at(value, *cursor, &clean);
                *cursor += clean.chars().count();
                return;
            }
            EditMode::None => {}
        }
        if self.filtering {
            let clean = sanitize_single_line_paste(text);
            self.filter.push_str(&clean);
            self.rebuild_nav();
        }
    }
}

fn handle_body_ctrl_key(
    app: &mut App,
    editor: &mut BodyEditor,
    code: KeyCode,
    extend: bool,
    page_step: usize,
) {
    match code {
        KeyCode::Char('a' | 'A') => editor.select_all(),
        KeyCode::Char('c' | 'C') => {
            let multi = editor.selection_count() > 1 && editor.has_selection();
            let count = editor.selections().iter().filter(|s| !s.is_empty()).count();
            if let Some(text) = editor.copy_text() {
                match app.clipboard.set_text(&text) {
                    Ok(()) if multi => app.note(&format!("copied {count} selections")),
                    Ok(()) => app.note("copied"),
                    Err(err) => app.note(&format!("copy failed: {err}")),
                }
            } else {
                app.note("nothing to copy");
            }
        }
        KeyCode::Char('x' | 'X') => {
            let multi = editor.selection_count() > 1 && editor.has_selection();
            let count = editor.selections().iter().filter(|s| !s.is_empty()).count();
            if let Some(text) = editor.cut_text() {
                match app.clipboard.set_text(&text) {
                    Ok(()) if multi => app.note(&format!("cut {count} selections")),
                    Ok(()) => app.note("cut"),
                    Err(err) => app.note(&format!("cut failed: {err}")),
                }
            } else {
                app.note("nothing to cut");
            }
        }
        KeyCode::Char('v' | 'V') => match app.clipboard.get_text() {
            Ok(text) => editor.paste(&text),
            Err(err) => app.note(&format!("paste failed: {err}")),
        },
        KeyCode::Char('g' | 'G') => match editor.select_next_occurrence() {
            Some(count) => app.note(&format!("{count} selected")),
            None => app.note("no more matches"),
        },
        KeyCode::Char('u' | 'U') => {
            editor.unselect_last_occurrence();
        }
        KeyCode::Char('z' | 'Z') => {
            if extend {
                editor.redo();
            } else {
                editor.undo();
            }
        }
        KeyCode::Char('y' | 'Y') => {
            editor.redo();
        }
        KeyCode::Left => editor.move_word_left(extend),
        KeyCode::Right => editor.move_word_right(extend),
        KeyCode::Up => editor.move_up(extend),
        KeyCode::Down => editor.move_down(extend),
        KeyCode::Home => editor.move_doc_start(extend),
        KeyCode::End => editor.move_doc_end(extend),
        KeyCode::PageUp => editor.page_up(page_step, extend),
        KeyCode::PageDown => editor.page_down(page_step, extend),
        _ => {}
    }
}

fn sanitize_single_line_paste(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
}

fn insert_str_at(s: &mut String, char_idx: usize, text: &str) {
    let byte_idx = char_to_byte_idx(s, char_idx);
    s.insert_str(byte_idx, text);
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
