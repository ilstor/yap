use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use super::App;
use super::hit_map::{HitMap, rect_contains};
use super::types::{
    EditMode, METHODS, Pane, RequestTab, ResponseTab, TextTarget, line_number_gutter_width,
};
use crate::model::Auth;
use crate::ui::theme::Theme;

impl App {
    /// Handle terminal mouse clicks and scroll wheel events using the layout
    /// regions captured by the most recent frame draw.
    pub fn handle_mouse(&mut self, event: MouseEvent, hit: &HitMap) {
        let col = event.column;
        let row = event.row;
        if matches!(
            event.kind,
            MouseEventKind::Moved
                | MouseEventKind::Down(_)
                | MouseEventKind::Drag(_)
                | MouseEventKind::Up(_)
        ) {
            self.last_mouse_pos = Some((col, row));
        }

        // Environment Switcher modal captures mouse input while open.
        if self.env_picker_open {
            let total = self.env_names.len() + 1;
            match event.kind {
                MouseEventKind::ScrollDown => {
                    self.env_picker_cursor = (self.env_picker_cursor + 1) % total;
                }
                MouseEventKind::ScrollUp => {
                    self.env_picker_cursor = (self.env_picker_cursor + total - 1) % total;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(modal) = &hit.env_modal {
                        if rect_contains(modal.envs_inner, col, row) {
                            let idx = (row - modal.envs_inner.y) as usize;
                            if idx < total {
                                if idx == self.env_picker_cursor {
                                    let target = if idx == 0 { None } else { Some(idx - 1) };
                                    self.env_picker_open = false;
                                    self.select_environment(target);
                                } else {
                                    self.env_picker_cursor = idx;
                                }
                            }
                        } else if rect_contains(modal.apply_button, col, row) {
                            let target = if self.env_picker_cursor == 0 {
                                None
                            } else {
                                Some(self.env_picker_cursor - 1)
                            };
                            self.env_picker_open = false;
                            self.select_environment(target);
                        } else if rect_contains(modal.secrets_button, col, row) {
                            self.env_picker_reveal_secrets = !self.env_picker_reveal_secrets;
                        } else if rect_contains(modal.close_button, col, row)
                            || !rect_contains(modal.popup, col, row)
                        {
                            self.env_picker_open = false;
                        }
                    } else {
                        self.env_picker_open = false;
                    }
                }
                _ => {}
            }
            return;
        }

        // Theme Switcher modal captures mouse input while open.
        if self.theme_picker_open {
            let total = Theme::ALL.len();
            match event.kind {
                MouseEventKind::ScrollDown => {
                    self.preview_theme_at((self.theme_picker_cursor + 1) % total);
                }
                MouseEventKind::ScrollUp => {
                    self.preview_theme_at((self.theme_picker_cursor + total - 1) % total);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(modal) = &hit.theme_modal {
                        if rect_contains(modal.themes_inner, col, row) {
                            let idx = (row - modal.themes_inner.y) as usize;
                            if idx < total {
                                if idx == self.theme_picker_cursor {
                                    self.confirm_theme_picker();
                                } else {
                                    self.preview_theme_at(idx);
                                }
                            }
                        } else if rect_contains(modal.apply_button, col, row) {
                            self.confirm_theme_picker();
                        } else if rect_contains(modal.close_button, col, row)
                            || !rect_contains(modal.popup, col, row)
                        {
                            self.cancel_theme_picker();
                        }
                    } else {
                        self.cancel_theme_picker();
                    }
                }
                _ => {}
            }
            return;
        }

        // Scroll wheel and active scrollbar drags operate before focus/click dispatch.
        match event.kind {
            MouseEventKind::ScrollUp => {
                self.handle_mouse_scroll(col, row, -1, hit);
                return;
            }
            MouseEventKind::ScrollDown => {
                self.handle_mouse_scroll(col, row, 1, hit);
                return;
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self.scrollbar_drag.is_some() {
                    self.update_scrollbar_drag(row);
                } else if self.dragging_separator {
                    self.update_split_from_row(row, hit.split_container);
                } else if self.dragging_body_selection {
                    self.update_body_selection_drag(col, row, hit);
                }
                return;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.scrollbar_drag = None;
                self.dragging_separator = false;
                self.dragging_body_selection = false;
                return;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.scrollbar_drag = None;
                self.dragging_separator = false;
                self.dragging_body_selection = false;
            }
            _ => return,
        }

        // Top-bar sidebar toggle works even while editing, without cancelling the edit.
        if rect_contains(hit.sidebar_toggle, col, row) {
            self.toggle_sidebar();
            return;
        }

        // Add dialog captures mouse input while open.
        if self.add_dialog.is_some() {
            self.handle_add_dialog_mouse(event, hit);
            return;
        }
        // Method Switcher modal captures mouse input while open (even over an active URL editor).
        if self.method_picker_open {
            let total = METHODS.len();
            match event.kind {
                MouseEventKind::ScrollDown => {
                    self.method_picker_cursor = (self.method_picker_cursor + 1) % total;
                }
                MouseEventKind::ScrollUp => {
                    self.method_picker_cursor = (self.method_picker_cursor + total - 1) % total;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(modal) = &hit.method_modal {
                        if rect_contains(modal.methods_inner, col, row) {
                            let idx = (row - modal.methods_inner.y) as usize;
                            if idx < total {
                                if idx == self.method_picker_cursor {
                                    self.method_picker_open = false;
                                    self.set_method(METHODS[idx]);
                                } else {
                                    self.method_picker_cursor = idx;
                                }
                            }
                        } else if rect_contains(modal.apply_button, col, row) {
                            let idx = self.method_picker_cursor;
                            self.method_picker_open = false;
                            if let Some(&method) = METHODS.get(idx) {
                                self.set_method(method);
                            }
                        } else if rect_contains(modal.close_button, col, row)
                            || !rect_contains(modal.popup, col, row)
                        {
                            self.method_picker_open = false;
                        }
                    } else {
                        self.method_picker_open = false;
                    }
                }
                _ => {}
            }
            return;
        }

        // Scrollbar and separator drags take priority over underlying editor or pane content clicks.
        if self.handle_scrollbar_mouse_down(col, row, hit) {
            return;
        }
        // Separator drag works even while an inline edit mode is active, without cancelling it.
        if rect_contains(hit.pane_separator, col, row) {
            self.dragging_separator = true;
            return;
        }

        // Clicking inside an active editor repositions the cursor; clicking outside exits cleanly.
        if !matches!(self.edit, EditMode::None) {
            let inside_active_editor = match &mut self.edit {
                EditMode::Url { value, cursor } => {
                    if rect_contains(hit.method_badge, col, row) {
                        self.open_method_picker();
                        true
                    } else if rect_contains(hit.url_area, col, row) {
                        if hit.url_edit_text.height > 0 && row == hit.url_edit_text.y {
                            let target = col.saturating_sub(hit.url_edit_text.x) as usize;
                            *cursor = target.min(value.chars().count());
                        }
                        true
                    } else {
                        false
                    }
                }
                EditMode::Kv { value, cursor, .. } => {
                    if rect_contains(hit.request_area, col, row) {
                        if hit.kv_edit_text.height > 0 && row == hit.kv_edit_text.y {
                            let target = col.saturating_sub(hit.kv_edit_text.x) as usize;
                            *cursor = target.min(value.chars().count());
                        }
                        true
                    } else {
                        false
                    }
                }
                EditMode::Body { editor, .. } => {
                    if rect_contains(hit.request_area, col, row) {
                        if rect_contains(hit.body_editor_inner, col, row)
                            && !editor.lines().is_empty()
                        {
                            let line_count = editor.lines().len();
                            let target_row = (hit.body_editor_scroll
                                + (row - hit.body_editor_inner.y) as usize)
                                .min(line_count - 1);
                            let gutter = line_number_gutter_width(line_count) as u16;
                            let text_x = hit.body_editor_inner.x.saturating_add(gutter);
                            let target_col =
                                editor.scroll_x() + (col.saturating_sub(text_x) as usize);
                            if event.modifiers.contains(KeyModifiers::SHIFT) {
                                editor.extend_selection_to(target_row, target_col);
                            } else {
                                editor.set_cursor(target_row, target_col);
                            }
                            editor.set_scroll_y(hit.body_editor_scroll);
                            self.body_editor_follow_cursor = true;
                            self.dragging_body_selection = true;
                            if hit.body_editor_inner.height > 0 {
                                self.body_editor_height = hit.body_editor_inner.height as usize;
                                self.body_editor_text_width =
                                    (hit.body_editor_inner.width as usize)
                                        .saturating_sub(gutter as usize);
                                editor.sync_viewport(
                                    self.body_editor_height,
                                    self.body_editor_text_width,
                                );
                            }
                        }
                        true
                    } else {
                        false
                    }
                }
                EditMode::None => false,
            };
            if inside_active_editor {
                return;
            }
            let mode = std::mem::replace(&mut self.edit, EditMode::None);
            if let EditMode::Body { target, editor } = mode {
                self.request_scroll = editor.scroll_y().min(u16::MAX as usize) as u16;
                self.commit_text_edit(target, editor.text(), "body updated");
            }
        }

        if self.filtering {
            self.filtering = false;
        }
        self.message = None;

        // 1. Top bar badges: theme switcher modal and environment switcher modal.
        if rect_contains(hit.theme_badge, col, row) {
            self.open_theme_picker();
            return;
        }
        if rect_contains(hit.env_badge, col, row) {
            self.open_env_picker();
            return;
        }

        // 2. Method / URL bar: focus Url, Send button, Save button, Method cycle, or inline URL editor.
        if rect_contains(hit.url_area, col, row) {
            if self.focus != Pane::Url {
                self.flush_dirty_quietly();
            }
            self.focus = Pane::Url;
            if rect_contains(hit.send_button, col, row) {
                if self.selected_entry_index().is_some() {
                    self.run_requested = true;
                }
            } else if rect_contains(hit.save_button, col, row) {
                self.save_selected();
            } else if rect_contains(hit.method_badge, col, row) {
                self.open_method_picker();
            } else {
                self.start_url_edit();
                if self.request_tab != RequestTab::Resolved
                    && hit.url_edit_text.height > 0
                    && row == hit.url_edit_text.y
                    && let EditMode::Url { value, cursor } = &mut self.edit
                {
                    let target = col.saturating_sub(hit.url_edit_text.x) as usize;
                    *cursor = target.min(value.chars().count());
                }
            }
            return;
        }

        // 3. Collections sidebar: focus List, toggle folder or select request row.
        if rect_contains(hit.list_area, col, row) {
            if self.focus != Pane::List {
                self.flush_dirty_quietly();
            }
            self.focus = Pane::List;
            if rect_contains(hit.list_inner, col, row) {
                let visual_row = hit.list_scroll_offset + (row - hit.list_inner.y) as usize;
                self.click_list_row(visual_row);
            }
            return;
        }

        // 4. Request pane: focus Request, switch tabs, or select/edit rows & empty states.
        if rect_contains(hit.request_area, col, row) {
            let was_focused = self.focus == Pane::Request;
            if !was_focused {
                self.flush_dirty_quietly();
            }
            self.focus = Pane::Request;
            for &(tab_rect, tab) in &hit.request_tabs {
                if rect_contains(tab_rect, col, row) {
                    self.set_request_tab(tab);
                    return;
                }
            }
            if rect_contains(hit.request_inner, col, row) {
                let clicked_row = hit.request_scroll_offset + (row - hit.request_inner.y) as usize;
                match self.request_tab {
                    RequestTab::Headers => {
                        let (len, has_auth) = self.selected_entry().map_or((0, false), |e| {
                            (
                                e.request.headers.len(),
                                !matches!(e.request.auth, Auth::None),
                            )
                        });
                        if len == 0 && !has_auth && clicked_row == 0 {
                            self.start_add_for_current_tab();
                        } else if clicked_row < len {
                            self.request_follow_cursor = true;
                            if was_focused && self.header_cursor == clicked_row {
                                self.start_edit_for_current_tab();
                            } else {
                                self.header_cursor = clicked_row;
                            }
                        }
                    }
                    RequestTab::Body => {
                        let is_empty_body = self
                            .selected_entry()
                            .is_some_and(|e| e.request.body.is_none() && e.body_file.is_none());
                        if was_focused || (is_empty_body && clicked_row == 0) {
                            let clicked_col = col.saturating_sub(hit.request_inner.x) as usize;
                            let editor_h =
                                hit.request_inner.height.saturating_sub(1).max(1) as usize;
                            self.start_text_edit_at(
                                TextTarget::Body,
                                Some((
                                    clicked_row,
                                    clicked_col,
                                    hit.request_scroll_offset,
                                    editor_h,
                                )),
                            );
                        }
                    }
                    RequestTab::Pre => {
                        let is_empty = self
                            .selected_entry()
                            .is_some_and(|e| e.pre_scripts.is_empty());
                        if was_focused || (is_empty && clicked_row == 0) {
                            let clicked_col = col.saturating_sub(hit.request_inner.x) as usize;
                            let editor_h =
                                hit.request_inner.height.saturating_sub(1).max(1) as usize;
                            self.start_text_edit_at(
                                TextTarget::Pre,
                                Some((
                                    clicked_row,
                                    clicked_col,
                                    hit.request_scroll_offset,
                                    editor_h,
                                )),
                            );
                        }
                    }
                    RequestTab::Post => {
                        let is_empty = self
                            .selected_entry()
                            .is_some_and(|e| e.post_scripts.is_empty());
                        if was_focused || (is_empty && clicked_row == 0) {
                            let clicked_col = col.saturating_sub(hit.request_inner.x) as usize;
                            let editor_h =
                                hit.request_inner.height.saturating_sub(1).max(1) as usize;
                            self.start_text_edit_at(
                                TextTarget::Post,
                                Some((
                                    clicked_row,
                                    clicked_col,
                                    hit.request_scroll_offset,
                                    editor_h,
                                )),
                            );
                        }
                    }
                    RequestTab::Global => {
                        if was_focused || clicked_row == 0 {
                            let clicked_col = col.saturating_sub(hit.request_inner.x) as usize;
                            let editor_h =
                                hit.request_inner.height.saturating_sub(1).max(1) as usize;
                            self.start_text_edit_at(
                                TextTarget::Global,
                                Some((
                                    clicked_row,
                                    clicked_col,
                                    hit.request_scroll_offset,
                                    editor_h,
                                )),
                            );
                        }
                    }
                    RequestTab::Resolved => {}
                }
            }
            return;
        }

        // 5. Response pane: focus Response or switch Body/Headers tab.
        if rect_contains(hit.response_area, col, row) {
            if self.focus != Pane::Response {
                self.flush_dirty_quietly();
            }
            self.focus = Pane::Response;
            for &(tab_rect, tab) in &hit.response_tabs {
                if rect_contains(tab_rect, col, row) {
                    self.response_tab = tab;
                    self.response_scroll = 0;
                    return;
                }
            }
            // Clicking the ▾/▸ gutter of a collapsible response row folds it.
            if self.response_tab == ResponseTab::Body {
                let gutter_x = hit.response_area.x + 1;
                if col >= gutter_x
                    && col < gutter_x + 2
                    && row > hit.response_area.y
                    && row + 1 < hit.response_area.y + hit.response_area.height
                {
                    let scroll = usize::from(self.response_scroll.min(hit.response_max_scroll));
                    let content_row = scroll + (row - hit.response_area.y - 1) as usize;
                    if let Some(entry) = hit.response_collapsible.iter().find(|entry| {
                        content_row >= entry.start && content_row < entry.start + entry.height.max(1)
                    }) {
                        self.toggle_json_collapse(&entry.path);
                    }
                }
            }
        }
    }

    fn update_body_selection_drag(&mut self, col: u16, row: u16, hit: &HitMap) {
        let EditMode::Body { editor, .. } = &mut self.edit else {
            self.dragging_body_selection = false;
            return;
        };
        if editor.lines().is_empty() || hit.body_editor_inner.height == 0 {
            return;
        }
        let line_count = editor.lines().len();
        let inner = hit.body_editor_inner;
        let cur_scroll = editor.scroll_y();
        let target_row = if row < inner.y {
            cur_scroll.saturating_sub(1)
        } else if row >= inner.y.saturating_add(inner.height) {
            (cur_scroll + inner.height as usize).min(line_count - 1)
        } else {
            (cur_scroll + (row - inner.y) as usize).min(line_count - 1)
        };
        let gutter = line_number_gutter_width(line_count) as u16;
        let text_x = inner.x.saturating_add(gutter);
        let target_col = if col < text_x {
            editor.scroll_x().saturating_sub((text_x - col) as usize)
        } else {
            editor.scroll_x() + (col - text_x) as usize
        };
        editor.extend_selection_to(target_row, target_col);
        self.body_editor_follow_cursor = true;
        self.body_editor_height = inner.height as usize;
        self.body_editor_text_width = (inner.width as usize).saturating_sub(gutter as usize);
        editor.sync_viewport(self.body_editor_height, self.body_editor_text_width);
    }
}
