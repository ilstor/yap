use super::App;
use super::hit_map::{HitMap, MouseCursor, ScrollbarDrag, ScrollbarHit, ScrollbarTarget, rect_contains};
use super::types::{
    AddStep, EditMode, METHODS, Pane, RequestTab, ResponseTab, clamp_editor_scroll,
    line_number_gutter_width,
};
use crate::model::Auth;
use crate::ui::theme::Theme;

impl App {
    /// Compute the OS mouse pointer shape for the last hovered position using the
    /// most recent frame's [`HitMap`] and current UI state.
    pub fn mouse_cursor(&self, hit: &HitMap) -> MouseCursor {
        if !self.mouse_capture {
            return MouseCursor::Default;
        }
        let Some((col, row)) = self.last_mouse_pos else {
            return MouseCursor::Default;
        };

        if self.dragging_separator {
            return MouseCursor::NsResize;
        }
        if self.scrollbar_drag.is_some() {
            return MouseCursor::Pointer;
        }
        if self.dragging_body_selection {
            return MouseCursor::Text;
        }

        if self.env_picker_open {
            return self.modal_env_cursor(col, row, hit);
        }
        if self.theme_picker_open {
            return self.modal_theme_cursor(col, row, hit);
        }
        if rect_contains(hit.sidebar_toggle, col, row) {
            return MouseCursor::Pointer;
        }
        if let Some(step) = &self.add_dialog {
            return self.modal_add_cursor(step, col, row, hit);
        }
        if self.method_picker_open {
            return self.modal_method_cursor(col, row, hit);
        }

        if rect_contains(hit.pane_separator, col, row) {
            return MouseCursor::NsResize;
        }
        if [
            hit.body_editor_scrollbar,
            hit.request_scrollbar,
            hit.response_scrollbar,
        ]
        .into_iter()
        .flatten()
        .any(|sb| rect_contains(sb.track, col, row))
        {
            return MouseCursor::Pointer;
        }

        if rect_contains(hit.theme_badge, col, row) || rect_contains(hit.env_badge, col, row) {
            return MouseCursor::Pointer;
        }

        match &self.edit {
            EditMode::Body { .. } if rect_contains(hit.body_editor_inner, col, row) => {
                return MouseCursor::Text;
            }
            EditMode::Url { .. } if rect_contains(hit.url_edit_text, col, row) => {
                return MouseCursor::Text;
            }
            EditMode::Kv { .. } if rect_contains(hit.kv_edit_text, col, row) => {
                return MouseCursor::Text;
            }
            _ => {}
        }

        if rect_contains(hit.url_area, col, row) {
            if rect_contains(hit.send_button, col, row)
                || rect_contains(hit.save_button, col, row)
                || rect_contains(hit.method_badge, col, row)
            {
                return MouseCursor::Pointer;
            }
            if self.focus != Pane::Url || rect_contains(hit.url_edit_text, col, row) {
                return MouseCursor::Pointer;
            }
            return MouseCursor::Default;
        }

        if rect_contains(hit.list_area, col, row) {
            if self.focus != Pane::List {
                return MouseCursor::Pointer;
            }
            if rect_contains(hit.list_inner, col, row) {
                let visual_row = hit.list_scroll_offset + (row - hit.list_inner.y) as usize;
                if self
                    .rows()
                    .get(visual_row)
                    .is_some_and(|r| r.nav_index.is_some())
                {
                    return MouseCursor::Pointer;
                }
            }
            return MouseCursor::Default;
        }

        if rect_contains(hit.request_area, col, row) {
            if hit
                .request_tabs
                .iter()
                .any(|&(r, _)| rect_contains(r, col, row))
            {
                return MouseCursor::Pointer;
            }
            if self.focus != Pane::Request {
                return MouseCursor::Pointer;
            }
            if matches!(self.edit, EditMode::None) && rect_contains(hit.request_inner, col, row) {
                let hovered_row = hit.request_scroll_offset + (row - hit.request_inner.y) as usize;
                if self.request_row_clickable(hovered_row) {
                    return MouseCursor::Pointer;
                }
            }
            return MouseCursor::Default;
        }

        if rect_contains(hit.response_area, col, row) {
            if hit
                .response_tabs
                .iter()
                .any(|&(r, _)| rect_contains(r, col, row))
            {
                return MouseCursor::Pointer;
            }
            if self.focus != Pane::Response {
                return MouseCursor::Pointer;
            }
            if self.response_tab == ResponseTab::Body {
                let gutter_x = hit.response_area.x + 1;
                if col >= gutter_x
                    && col < gutter_x + 2
                    && row > hit.response_area.y
                    && row + 1 < hit.response_area.y + hit.response_area.height
                {
                    let scroll = usize::from(self.response_scroll.min(hit.response_max_scroll));
                    let content_row = scroll + (row - hit.response_area.y - 1) as usize;
                    if hit.response_collapsible.iter().any(|entry| {
                        content_row >= entry.start && content_row < entry.start + entry.height.max(1)
                    }) {
                        return MouseCursor::Pointer;
                    }
                }
            }
            return MouseCursor::Default;
        }

        MouseCursor::Default
    }

    pub(super) fn request_row_clickable(&self, hovered_row: usize) -> bool {
        match self.request_tab {
            RequestTab::Headers => {
                let (len, has_auth) = self.selected_entry().map_or((0, false), |e| {
                    (
                        e.request.headers.len(),
                        !matches!(e.request.auth, Auth::None),
                    )
                });
                (len == 0 && !has_auth && hovered_row == 0) || hovered_row < len
            }
            RequestTab::Body => {
                let is_empty = self
                    .selected_entry()
                    .is_some_and(|e| e.request.body.is_none() && e.body_file.is_none());
                is_empty && hovered_row == 0
            }
            RequestTab::Pre => {
                let is_empty = self
                    .selected_entry()
                    .is_some_and(|e| e.pre_scripts.is_empty());
                is_empty && hovered_row == 0
            }
            RequestTab::Post => {
                let is_empty = self
                    .selected_entry()
                    .is_some_and(|e| e.post_scripts.is_empty());
                is_empty && hovered_row == 0
            }
            RequestTab::Global => self.session_globals.is_empty() && hovered_row == 0,
            RequestTab::Resolved => false,
        }
    }

    pub(super) fn modal_env_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
        let Some(modal) = &hit.env_modal else {
            return MouseCursor::Default;
        };
        let total = self.env_names.len() + 1;
        let in_row = rect_contains(modal.envs_inner, col, row)
            && ((row - modal.envs_inner.y) as usize) < total;
        if in_row
            || rect_contains(modal.apply_button, col, row)
            || rect_contains(modal.secrets_button, col, row)
            || rect_contains(modal.close_button, col, row)
        {
            MouseCursor::Pointer
        } else {
            MouseCursor::Default
        }
    }

    pub(super) fn modal_theme_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
        let Some(modal) = &hit.theme_modal else {
            return MouseCursor::Default;
        };
        let in_row = rect_contains(modal.themes_inner, col, row)
            && ((row - modal.themes_inner.y) as usize) < Theme::ALL.len();
        if in_row
            || rect_contains(modal.apply_button, col, row)
            || rect_contains(modal.close_button, col, row)
        {
            MouseCursor::Pointer
        } else {
            MouseCursor::Default
        }
    }

    pub(super) fn modal_method_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
        let Some(modal) = &hit.method_modal else {
            return MouseCursor::Default;
        };
        let in_row = rect_contains(modal.methods_inner, col, row)
            && ((row - modal.methods_inner.y) as usize) < METHODS.len();
        if in_row
            || rect_contains(modal.apply_button, col, row)
            || rect_contains(modal.close_button, col, row)
        {
            MouseCursor::Pointer
        } else {
            MouseCursor::Default
        }
    }

    pub(super) fn modal_add_cursor(&self, step: &AddStep, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
        let Some(modal) = &hit.add_modal else {
            return MouseCursor::Default;
        };
        match step {
            AddStep::Choose { options, .. } => {
                let in_row = rect_contains(modal.options_inner, col, row)
                    && ((row - modal.options_inner.y) as usize) < options.len();
                if in_row
                    || rect_contains(modal.confirm_button, col, row)
                    || rect_contains(modal.cancel_button, col, row)
                {
                    MouseCursor::Pointer
                } else {
                    MouseCursor::Default
                }
            }
            AddStep::Input { .. } => {
                if rect_contains(modal.options_inner, col, row) {
                    MouseCursor::Text
                } else if rect_contains(modal.confirm_button, col, row)
                    || rect_contains(modal.cancel_button, col, row)
                {
                    MouseCursor::Pointer
                } else {
                    MouseCursor::Default
                }
            }
        }
    }

    pub(super) fn handle_scrollbar_mouse_down(&mut self, col: u16, row: u16, hit: &HitMap) -> bool {
        if let Some(sb) = hit.body_editor_scrollbar
            && rect_contains(sb.track, col, row)
        {
            self.start_scrollbar_drag(ScrollbarTarget::RequestEdit, sb, row);
            return true;
        }
        if let Some(sb) = hit.request_scrollbar
            && rect_contains(sb.track, col, row)
        {
            self.start_scrollbar_drag(ScrollbarTarget::RequestView, sb, row);
            return true;
        }
        if let Some(sb) = hit.response_scrollbar
            && rect_contains(sb.track, col, row)
        {
            self.start_scrollbar_drag(ScrollbarTarget::ResponseView, sb, row);
            return true;
        }
        false
    }

    pub(super) fn start_scrollbar_drag(&mut self, target: ScrollbarTarget, sb: ScrollbarHit, row: u16) {
        let rel_row = row.saturating_sub(sb.track.y);
        let thumb_end = sb.thumb_start.saturating_add(sb.thumb_len);
        let grab_offset = if rel_row >= sb.thumb_start && rel_row < thumb_end {
            // Grabbed inside thumb: preserve offset so dragging does not jump.
            rel_row - sb.thumb_start
        } else {
            // Clicked on track above/below thumb: jump proportionally and allow dragging.
            let track_h = sb.track.height as usize;
            let thumb_len = sb.thumb_len as usize;
            let travel = track_h.saturating_sub(thumb_len);
            let desired_start = (rel_row as usize).saturating_sub(thumb_len / 2).min(travel);
            let next_scroll = (desired_start * sb.max_scroll + travel / 2)
                .checked_div(travel)
                .unwrap_or(0)
                .min(sb.max_scroll);
            self.apply_scrollbar_scroll(target, next_scroll);
            (rel_row as usize).saturating_sub(desired_start) as u16
        };
        self.scrollbar_drag = Some(ScrollbarDrag {
            target,
            track: sb.track,
            thumb_len: sb.thumb_len,
            max_scroll: sb.max_scroll,
            grab_offset,
        });
    }

    pub(super) fn update_scrollbar_drag(&mut self, row: u16) {
        let Some(drag) = self.scrollbar_drag else {
            return;
        };
        let track_h = drag.track.height as usize;
        let travel = track_h.saturating_sub(drag.thumb_len as usize);
        let next_scroll = if travel == 0 {
            0
        } else {
            let rel_row = row as isize - drag.track.y as isize;
            let desired_start = (rel_row - drag.grab_offset as isize).clamp(0, travel as isize) as usize;
            (desired_start * drag.max_scroll + travel / 2) / travel
        }
        .min(drag.max_scroll);
        self.apply_scrollbar_scroll(drag.target, next_scroll);
    }

    pub(super) fn apply_scrollbar_scroll(&mut self, target: ScrollbarTarget, scroll: usize) {
        match target {
            ScrollbarTarget::RequestView => {
                self.request_scroll = scroll.min(u16::MAX as usize) as u16;
                self.request_follow_cursor = false;
            }
            ScrollbarTarget::RequestEdit => {
                if let EditMode::Body { editor, .. } = &mut self.edit {
                    editor.set_scroll_y(scroll);
                }
                self.body_editor_follow_cursor = false;
            }
            ScrollbarTarget::ResponseView => {
                self.response_scroll = scroll.min(u16::MAX as usize) as u16;
            }
        }
    }

    pub(super) fn handle_mouse_scroll(&mut self, col: u16, row: u16, dir: isize, hit: &HitMap) {
        if rect_contains(hit.request_area, col, row)
            && let EditMode::Body { editor, .. } = &mut self.edit
        {
            let line_count = editor.lines().len();
            if line_count > 0 {
                let height = (hit.body_editor_inner.height as usize)
                    .max(self.body_editor_height)
                    .max(1);
                if hit.body_editor_inner.height > 0 {
                    self.body_editor_height = hit.body_editor_inner.height as usize;
                    let gutter = line_number_gutter_width(line_count);
                    self.body_editor_text_width =
                        (hit.body_editor_inner.width as usize).saturating_sub(gutter);
                }
                let max_scroll = line_count.saturating_sub(height);
                let cur_scroll = hit.body_editor_scroll.min(max_scroll);
                let next_scroll =
                    (cur_scroll as isize + dir * 3).clamp(0, max_scroll as isize) as usize;
                let scroll_delta = next_scroll as isize - cur_scroll as isize;
                let row_delta = if scroll_delta != 0 { scroll_delta } else { dir };
                let next_row = (editor.row() as isize + row_delta)
                    .clamp(0, (line_count - 1) as isize) as usize;
                let next_col = editor.col();
                editor.set_cursor(next_row, next_col);
                let clamped_scroll = clamp_editor_scroll(next_scroll, next_row, line_count, height);
                editor.set_scroll_y(clamped_scroll);
                self.body_editor_follow_cursor = true;
            }
            return;
        }
        if rect_contains(hit.list_area, col, row) {
            self.move_selection(dir);
        } else if rect_contains(hit.request_area, col, row) {
            match self.request_tab {
                RequestTab::Headers => self.navigate_request_pane(dir),
                RequestTab::Body
                | RequestTab::Pre
                | RequestTab::Post
                | RequestTab::Global
                | RequestTab::Resolved => {
                    let delta = (dir * 3).clamp(i16::MIN as isize, i16::MAX as isize) as i16;
                    let cur = self.request_scroll.min(hit.request_max_scroll);
                    self.request_scroll = cur
                        .saturating_add_signed(delta)
                        .min(hit.request_max_scroll);
                }
            }
        } else if rect_contains(hit.response_area, col, row) {
            let delta = (dir * 3).clamp(i16::MIN as isize, i16::MAX as isize) as i16;
            let cur = self.response_scroll.min(hit.response_max_scroll);
            self.response_scroll = cur
                .saturating_add_signed(delta)
                .min(hit.response_max_scroll);
        }
    }
}
