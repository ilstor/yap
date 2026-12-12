use std::collections::BTreeMap;

use ratatui::layout::Rect;

use super::App;
use super::hit_map::{MIN_PANE_HEIGHT, ScrollbarTarget};
use super::types::{
    EditMode, Entry, Pane, RequestTab, RequestView, ResponseTab, Source, line_number_gutter_width,
};
use crate::engine::{self, PreparedRequest};
use crate::http_file::HttpEnv;
use crate::model::{Body, BodyLang, Environment};
use crate::script::ScriptOutcome;

impl App {
    pub fn is_dirty(&self, entry_idx: usize) -> bool {
        self.dirty.contains(&entry_idx)
    }

    pub fn selected_is_dirty(&self) -> bool {
        self.selected_entry_index()
            .is_some_and(|idx| self.dirty.contains(&idx))
    }

    pub fn edit_mode(&self) -> &EditMode {
        &self.edit
    }

    pub fn is_editing(&self) -> bool {
        !matches!(self.edit, EditMode::None)
    }

    pub fn mouse_capture(&self) -> bool {
        self.mouse_capture
    }

    pub fn last_mouse_pos(&self) -> Option<(u16, u16)> {
        self.last_mouse_pos
    }

    pub fn clear_mouse_pos(&mut self) {
        self.last_mouse_pos = None;
    }

    pub fn header_cursor(&self) -> usize {
        self.header_cursor
    }

    pub fn request_split_ratio(&self) -> f32 {
        self.request_split_ratio
    }

    pub fn is_dragging_separator(&self) -> bool {
        self.dragging_separator
    }

    pub(super) fn update_split_from_row(&mut self, row: u16, split_container: Rect) {
        if split_container.height < 3 {
            return;
        }
        let avail = split_container.height - 1;
        let min_each = if avail >= MIN_PANE_HEIGHT * 2 {
            MIN_PANE_HEIGHT
        } else {
            (avail / 2).max(1)
        };
        let max_req = avail - min_each;
        let rel = row.saturating_sub(split_container.y);
        let req_h = rel.clamp(min_each, max_req);
        self.request_split_ratio = req_h as f32 / avail as f32;
    }

    // ---- request & response panes ------------------------------------------

    pub fn request_tab(&self) -> RequestTab {
        self.request_tab
    }

    pub fn set_request_tab(&mut self, tab: RequestTab) {
        if tab != RequestTab::Resolved {
            self.last_stored_tab = tab;
        }
        self.request_tab = tab;
        self.request_scroll = 0;
        self.request_follow_cursor = true;
        self.recompute_prepared();
    }

    pub fn view(&self) -> RequestView {
        match self.request_tab {
            RequestTab::Resolved => RequestView::Prepared,
            _ => RequestView::Stored,
        }
    }

    pub fn toggle_view(&mut self) {
        if self.request_tab == RequestTab::Resolved {
            self.set_request_tab(self.last_stored_tab);
        } else {
            self.set_request_tab(RequestTab::Resolved);
        }
    }

    pub fn response_tab(&self) -> ResponseTab {
        self.response_tab
    }

    pub fn toggle_response_tab(&mut self) {
        self.response_tab = self.response_tab.toggle();
        self.response_scroll = 0;
    }

    pub fn prepared(&self) -> Option<&Result<PreparedRequest, String>> {
        self.prepared.as_ref()
    }

    /// Effective variable map for the currently selected request (selected
    /// environment merged with any file-level `@var` declarations).
    pub fn effective_env(&self) -> &Environment {
        &self.resolved_env
    }

    pub fn session_globals(&self) -> &BTreeMap<String, String> {
        &self.session_globals
    }

    pub fn script_outcome(&self) -> Option<&ScriptOutcome> {
        self.script_outcome.as_ref()
    }

    pub fn clear_session_globals(&mut self) {
        self.session_globals.clear();
        self.recompute_prepared();
        self.note("session globals cleared");
    }

    /// Top-level `@var = value` declarations and `< {% ... %}` global JS setup
    /// blocks for the currently selected `.http` file.
    pub fn current_file_global_setup(&self) -> (Vec<(String, String)>, Vec<String>) {
        let Some(entry) = self.selected_entry() else {
            return (Vec::new(), Vec::new());
        };
        match (&self.source, entry.workspace_target) {
            (Source::Workspace(ws), Some(ti)) => {
                let parsed = &ws.file(ti).parsed;
                (parsed.variables.clone(), parsed.global_scripts.clone())
            }
            _ => (Vec::new(), Vec::new()),
        }
    }

    pub(super) fn resolve_env_for_entry(&self, entry: &Entry) -> Environment {
        let mut env = match (&self.source, entry.workspace_target) {
            (Source::Workspace(ws), Some(idx)) => {
                let current_path = &ws.file(idx).path;
                let base = match self.env_name() {
                    Some(name) => ws
                        .envs_for_file(current_path)
                        .ok()
                        .and_then(|set| set.get(name).cloned())
                        .unwrap_or_default(),
                    None => HttpEnv::default(),
                };
                let base_env = base.to_environment();
                let mut merged = base_env.clone();
                // 1. Share top-level `@var`s from all other `.http` files in the workspace
                //    as defaults without clobbering active environment values.
                for col in &ws.collections {
                    for file in &col.files {
                        if &file.path == current_path {
                            continue;
                        }
                        for (k, v) in &file.parsed.variables {
                            if base_env.get(k).is_none() {
                                let resolved = crate::template::render(v, &merged)
                                    .unwrap_or_else(|_| v.clone());
                                merged.set(k, &resolved);
                            }
                        }
                    }
                }
                // 2. Current file's `@var`s win over other files' `@var`s while
                //    active environment values keep precedence (matching CLI
                //    `HttpEnv::to_environment_with_file_vars`), and `@var` values
                //    can reference `{{env_var}}` placeholders.
                for (k, v) in ws.file_variables(idx) {
                    if base_env.get(&k).is_none() {
                        let resolved = crate::template::render(&v, &merged)
                            .unwrap_or_else(|_| v.clone());
                        merged.set(&k, &resolved);
                    }
                }
                merged
            }
            _ => self.env.clone(),
        };
        // 3. TUI session runtime globals (`client.global.set(...)`) override static defaults.
        for (k, v) in &self.session_globals {
            env.set(k, v);
        }
        env
    }

    pub(super) fn prepare_entry(&self, entry: &Entry) -> Result<PreparedRequest, String> {
        let env = self.resolve_env_for_entry(entry);
        let mut req = entry.request.clone();
        let mut render_body = true;
        if req.body.is_none()
            && let Some(body_file) = &entry.body_file
        {
            match entry.read_body_file_preview() {
                Some(Ok(content)) => {
                    req.body = Some(Body {
                        lang: BodyLang::Json,
                        content,
                    });
                    render_body = body_file.resolve_variables;
                }
                Some(Err(err)) => return Err(err),
                None => {}
            }
        }
        if render_body {
            engine::prepare(&req, &env).map_err(|err| err.to_string())
        } else {
            engine::prepare_raw_body(&req, &env).map_err(|err| err.to_string())
        }
    }

    pub(super) fn recompute_prepared(&mut self) {
        let (resolved_env, prepared) = match self.selected_entry() {
            Some(entry) => (
                self.resolve_env_for_entry(entry),
                Some(self.prepare_entry(entry)),
            ),
            None => (self.env.clone(), None),
        };
        self.resolved_env = resolved_env;
        self.prepared = prepared;
    }

    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_collapsed
    }

    pub fn toggle_sidebar(&mut self) {
        let prev_focus = self.focus;
        self.sidebar_collapsed = !self.sidebar_collapsed;
        if self.sidebar_collapsed {
            if self.focus == Pane::List {
                self.focus = Pane::Request;
            }
        } else if !self.is_editing() {
            self.focus = Pane::List;
        }
        if self.focus != prev_focus {
            self.flush_dirty_quietly();
        }
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    pub(super) fn next_focus(&mut self) {
        let prev = self.focus;
        self.focus = match self.focus {
            Pane::List => Pane::Url,
            Pane::Url => Pane::Request,
            Pane::Request => Pane::Response,
            Pane::Response => {
                if self.sidebar_collapsed {
                    Pane::Url
                } else {
                    Pane::List
                }
            }
        };
        if self.focus != prev {
            self.flush_dirty_quietly();
            if self.focus == Pane::Url {
                self.start_url_edit();
            }
        }
    }

    pub(super) fn prev_focus(&mut self) {
        let prev = self.focus;
        self.focus = match self.focus {
            Pane::List => Pane::Response,
            Pane::Url => {
                if self.sidebar_collapsed {
                    Pane::Response
                } else {
                    Pane::List
                }
            }
            Pane::Request => Pane::Url,
            Pane::Response => Pane::Request,
        };
        if self.focus != prev {
            self.flush_dirty_quietly();
            if self.focus == Pane::Url {
                self.start_url_edit();
            }
        }
    }

    pub fn request_scroll(&self) -> u16 {
        self.request_scroll
    }

    pub fn scroll(&self) -> u16 {
        self.response_scroll
    }

    pub fn request_follow_cursor(&self) -> bool {
        self.request_follow_cursor
    }

    pub fn body_editor_follow_cursor(&self) -> bool {
        self.body_editor_follow_cursor
    }

    pub fn active_scrollbar_drag(&self) -> Option<ScrollbarTarget> {
        self.scrollbar_drag.map(|d| d.target)
    }

    /// Keep scroll offsets clamped to the last rendered pane bounds so
    /// scrolling past the bottom never accumulates invisible overshoot.
    pub fn sync_scroll_bounds(&mut self, request_max: u16, response_max: u16) {
        self.request_max_scroll = Some(request_max);
        self.response_max_scroll = Some(response_max);
        self.request_scroll = self.request_scroll.min(request_max);
        self.response_scroll = self.response_scroll.min(response_max);
    }

    /// Gutter width in columns for the active body editor, or `0` when not editing a body.
    pub fn body_editor_gutter_width(&self) -> usize {
        match &self.edit {
            EditMode::Body { editor, .. } => line_number_gutter_width(editor.lines().len()),
            _ => 0,
        }
    }

    /// Record the last rendered body-editor viewport scroll and dimensions so
    /// keyboard navigation keeps the viewport stable until the cursor hits the
    /// top or bottom edge, and horizontal scroll stays accurate.
    pub fn sync_body_editor_viewport(&mut self, scroll: usize, height: usize, text_width: usize) {
        if height > 0 {
            self.body_editor_height = height;
            self.body_editor_text_width = text_width;
            if let EditMode::Body { editor, .. } = &mut self.edit {
                editor.set_scroll_y(scroll);
                if self.body_editor_follow_cursor {
                    editor.sync_viewport(height, text_width);
                }
            }
        }
    }

    pub(super) fn scroll_focused(&mut self, delta: isize) {
        let delta = delta.clamp(i16::MIN as isize, i16::MAX as isize) as i16;
        match self.focus {
            Pane::Request => {
                let next = self.request_scroll.saturating_add_signed(delta);
                self.request_scroll = match self.request_max_scroll {
                    Some(max) => next.min(max),
                    None => next,
                };
            }
            Pane::Response | Pane::List | Pane::Url => {
                let next = self.response_scroll.saturating_add_signed(delta);
                self.response_scroll = match self.response_max_scroll {
                    Some(max) => next.min(max),
                    None => next,
                };
            }
        }
    }

    pub(super) fn navigate_request_pane(&mut self, delta: isize) {
        match self.request_tab {
            RequestTab::Headers => {
                let len = self.selected_entry().map_or(0, |e| e.request.headers.len());
                if len == 0 {
                    self.scroll_focused(delta);
                } else {
                    self.header_cursor =
                        (self.header_cursor as isize + delta).clamp(0, (len - 1) as isize) as usize;
                    self.request_follow_cursor = true;
                }
            }
            RequestTab::Body
            | RequestTab::Pre
            | RequestTab::Post
            | RequestTab::Global
            | RequestTab::Resolved => self.scroll_focused(delta),
        }
    }
}
