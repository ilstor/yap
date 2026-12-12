use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::App;
use super::edit_keys::{apply_single_line_key, has_non_text_modifier};
use super::hit_map::{HitMap, rect_contains};
use super::types::{AddKind, AddStep, NavItem};

impl App {
    pub fn add_dialog(&self) -> Option<&AddStep> {
        self.add_dialog.as_ref()
    }

    pub fn add_dialog_open(&self) -> bool {
        self.add_dialog.is_some()
    }

    /// Context label shown next to `AddKind::Request` in the Add dialog.
    pub fn add_request_target_label(&self) -> Option<String> {
        let entry = self.selected_entry()?;
        Some(match &entry.file {
            Some(file) => file.clone(),
            None => entry.collection.clone(),
        })
    }

    pub fn open_add_dialog(&mut self) {
        let mut options = Vec::new();
        // Contextual: only allow adding a request/script when a request (inside a file/collection)
        // is selected — not when a folder or `..` is selected.
        if matches!(self.nav_items.get(self.selected), Some(NavItem::Request(_))) {
            options.push(AddKind::Request);
        }
        if self.is_workspace() {
            options.push(AddKind::HttpFile);
        }
        options.push(AddKind::Folder);

        self.add_dialog = Some(AddStep::Choose { options, cursor: 0 });
        self.message = None;
    }

    pub(super) fn execute_add(&mut self, kind: AddKind, raw_name: &str) -> bool {
        let name = raw_name.trim();
        if name.is_empty() {
            self.note("name cannot be empty");
            return false;
        }
        if matches!(kind, AddKind::HttpFile | AddKind::Folder)
            && (name.contains('/')
                || name.contains('\\')
                || name == "."
                || name == ".."
                || name.contains(".."))
        {
            self.note("name must not contain path separators or `..`");
            return false;
        }

        self.flush_dirty_quietly();

        match kind {
            AddKind::Request => self.create_new_request(name),
            AddKind::HttpFile => self.create_new_http_file(name),
            AddKind::Folder => self.create_new_folder(name),
        }
    }

    pub(super) fn handle_add_dialog_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let Some(mut step) = self.add_dialog.take() else {
            return;
        };
        if has_non_text_modifier(modifiers) {
            self.add_dialog = Some(step);
            return;
        }
        match &mut step {
            AddStep::Choose { options, cursor } => {
                let total = options.len();
                match code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        return;
                    }
                    KeyCode::Char('j') | KeyCode::Down if total > 0 => {
                        *cursor = (*cursor + 1) % total;
                    }
                    KeyCode::Char('k') | KeyCode::Up if total > 0 => {
                        *cursor = (*cursor + total - 1) % total;
                    }
                    KeyCode::Enter if total > 0 => {
                        let kind = options[*cursor];
                        self.add_dialog = Some(AddStep::Input {
                            kind,
                            options: options.clone(),
                            value: String::new(),
                            cursor: 0,
                        });
                        return;
                    }
                    _ => {}
                }
                self.add_dialog = Some(step);
            }
            AddStep::Input {
                kind,
                options,
                value,
                cursor,
            } => match code {
                KeyCode::Esc => {
                    let prev_cursor = options.iter().position(|k| k == kind).unwrap_or(0);
                    self.add_dialog = Some(AddStep::Choose {
                        options: options.clone(),
                        cursor: prev_cursor,
                    });
                }
                KeyCode::Enter => {
                    let kind = *kind;
                    let raw = value.clone();
                    if !self.execute_add(kind, &raw) {
                        self.add_dialog = Some(step);
                    }
                }
                _ => {
                    apply_single_line_key(value, cursor, code, modifiers);
                    self.add_dialog = Some(step);
                }
            },
        }
    }

    pub(super) fn handle_add_dialog_mouse(&mut self, event: MouseEvent, hit: &HitMap) {
        let col = event.column;
        let row = event.row;
        let Some(mut step) = self.add_dialog.take() else {
            return;
        };
        match &mut step {
            AddStep::Choose { options, cursor } => {
                let total = options.len();
                match event.kind {
                    MouseEventKind::ScrollDown if total > 0 => {
                        *cursor = (*cursor + 1) % total;
                    }
                    MouseEventKind::ScrollUp if total > 0 => {
                        *cursor = (*cursor + total - 1) % total;
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(modal) = &hit.add_modal {
                            if rect_contains(modal.options_inner, col, row) {
                                let idx = (row - modal.options_inner.y) as usize;
                                if idx < total {
                                    if idx == *cursor {
                                        let kind = options[idx];
                                        self.add_dialog = Some(AddStep::Input {
                                            kind,
                                            options: options.clone(),
                                            value: String::new(),
                                            cursor: 0,
                                        });
                                        return;
                                    }
                                    *cursor = idx;
                                }
                            } else if rect_contains(modal.confirm_button, col, row) && total > 0 {
                                let kind = options[*cursor];
                                self.add_dialog = Some(AddStep::Input {
                                    kind,
                                    options: options.clone(),
                                    value: String::new(),
                                    cursor: 0,
                                });
                                return;
                            } else if rect_contains(modal.cancel_button, col, row)
                                || !rect_contains(modal.popup, col, row)
                            {
                                return;
                            }
                        } else {
                            return;
                        }
                    }
                    _ => {}
                }
                self.add_dialog = Some(step);
            }
            AddStep::Input {
                kind,
                options,
                value,
                ..
            } => {
                if let MouseEventKind::Down(MouseButton::Left) = event.kind {
                    if let Some(modal) = &hit.add_modal {
                        if rect_contains(modal.confirm_button, col, row) {
                            let kind = *kind;
                            let raw = value.clone();
                            if !self.execute_add(kind, &raw) {
                                self.add_dialog = Some(step);
                            }
                            return;
                        } else if rect_contains(modal.cancel_button, col, row) {
                            let prev_cursor =
                                options.iter().position(|k| k == kind).unwrap_or(0);
                            self.add_dialog = Some(AddStep::Choose {
                                options: options.clone(),
                                cursor: prev_cursor,
                            });
                            return;
                        } else if !rect_contains(modal.popup, col, row) {
                            return;
                        }
                    } else {
                        return;
                    }
                }
                self.add_dialog = Some(step);
            }
        }
    }
}
