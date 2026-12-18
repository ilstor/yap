use super::App;
use super::types::{EditMode, Entry, METHODS, Pane, RequestTab, Source, TextTarget, clamp_editor_scroll};
use crate::model::{Body, BodyLang, Header};
use crate::script;
use crate::ui::editor::BodyEditor;

impl App {
    // ---- editing & saving --------------------------------------------------

    pub(super) fn cycle_method(&mut self) {
        let Some(idx) = self.selected_entry_index() else {
            return;
        };
        let current = self.entries[idx].request.method.to_ascii_uppercase();
        let next = match METHODS.iter().position(|m| *m == current) {
            Some(pos) => METHODS[(pos + 1) % METHODS.len()],
            None => METHODS[0],
        };
        self.entries[idx].request.method = next.to_string();
        self.mark_dirty(idx);
        self.recompute_prepared();
        self.note(&format!("method: {next}"));
    }

    pub(super) fn start_url_edit(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let value = entry.request.url.clone();
        let cursor = value.chars().count();
        self.edit = EditMode::Url { value, cursor };
        self.message = None;
    }

    pub(super) fn start_add_for_current_tab(&mut self) {
        if self.selected_entry_index().is_none() {
            return;
        }
        match self.request_tab {
            RequestTab::Headers => {
                self.focus = Pane::Request;
                self.edit = EditMode::Kv {
                    row: None,
                    value: String::new(),
                    cursor: 0,
                };
            }
            RequestTab::Body => self.start_body_edit(),
            RequestTab::Pre => self.start_text_edit(TextTarget::Pre),
            RequestTab::Post => self.start_text_edit(TextTarget::Post),
            RequestTab::Global => self.start_text_edit(TextTarget::Global),
            RequestTab::Resolved => {
                self.note("switch to Headers (1), Body (2), Pre (3), Post (4), or Global (5) to edit");
            }
        }
    }

    pub(super) fn start_edit_for_current_tab(&mut self) {
        let Some(idx) = self.selected_entry_index() else {
            return;
        };
        match self.request_tab {
            RequestTab::Headers => {
                self.focus = Pane::Request;
                let headers = &self.entries[idx].request.headers;
                if headers.is_empty() {
                    self.start_add_for_current_tab();
                    return;
                }
                let row = self.header_cursor.min(headers.len() - 1);
                self.header_cursor = row;
                let value = format!("{}: {}", headers[row].name, headers[row].value);
                let cursor = value.chars().count();
                self.edit = EditMode::Kv {
                    row: Some(row),
                    value,
                    cursor,
                };
            }
            RequestTab::Body => self.start_body_edit(),
            RequestTab::Pre => self.start_text_edit(TextTarget::Pre),
            RequestTab::Post => self.start_text_edit(TextTarget::Post),
            RequestTab::Global => self.start_text_edit(TextTarget::Global),
            RequestTab::Resolved => {
                self.note("switch to Headers (1), Body (2), Pre (3), Post (4), or Global (5) to edit — or u for URL");
            }
        }
    }

    pub(super) fn delete_selected_kv(&mut self) {
        let Some(idx) = self.selected_entry_index() else {
            return;
        };
        match self.request_tab {
            RequestTab::Headers => {
                let headers = &mut self.entries[idx].request.headers;
                if headers.is_empty() {
                    return;
                }
                let row = self.header_cursor.min(headers.len() - 1);
                headers.remove(row);
                self.header_cursor = row.min(headers.len().saturating_sub(1));
                self.mark_dirty(idx);
                self.recompute_prepared();
                self.note("header removed");
            }
            RequestTab::Body
            | RequestTab::Pre
            | RequestTab::Post
            | RequestTab::Global
            | RequestTab::Resolved => {}
        }
    }

    pub(super) fn initial_body_text(entry: &Entry) -> String {
        if let Some(body) = &entry.request.body {
            body.content.clone()
        } else if entry.body_file.is_some() {
            entry
                .read_body_file_preview()
                .and_then(|res| res.ok())
                .unwrap_or_default()
        } else {
            String::new()
        }
    }

    pub(super) fn start_body_edit(&mut self) {
        self.start_text_edit(TextTarget::Body);
    }

    pub(super) fn start_text_edit(&mut self, target: TextTarget) {
        self.start_text_edit_at(target, None);
    }

    pub(super) fn start_text_edit_at(
        &mut self,
        target: TextTarget,
        click: Option<(usize, usize, usize, usize)>,
    ) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let is_external_body_file =
            target == TextTarget::Body && entry.request.body.is_none() && entry.body_file.is_some();
        let initial = match target {
            TextTarget::Body => Self::initial_body_text(entry),
            TextTarget::Pre => {
                let base_dir = entry.file_path.as_deref().and_then(|p| p.parent());
                entry
                    .pre_scripts
                    .iter()
                    .filter_map(|s| script::extract_script_source(s, base_dir).ok())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
            TextTarget::Post => {
                let base_dir = entry.file_path.as_deref().and_then(|p| p.parent());
                entry
                    .post_scripts
                    .iter()
                    .filter_map(|s| script::extract_script_source(s, base_dir).ok())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            }
            TextTarget::Global => {
                let (vars, scripts) = self.current_file_global_setup();
                let base_dir = entry.file_path.as_deref().and_then(|p| p.parent());
                let mut parts: Vec<String> = vars
                    .iter()
                    .map(|(k, v)| format!("@{k} = {v}"))
                    .collect();
                for s in &scripts {
                    if let Ok(code) = script::extract_script_source(s, base_dir)
                        && !code.trim().is_empty()
                    {
                        if !parts.is_empty() {
                            parts.push(String::new());
                        }
                        parts.push(code);
                    }
                }
                parts.join("\n")
            }
        };
        let lines: Vec<String> = if initial.is_empty() {
            vec![String::new()]
        } else {
            initial
                .replace("\r\n", "\n")
                .split('\n')
                .map(str::to_string)
                .collect()
        };
        let (row, col, scroll) = match click {
            Some((clicked_row, clicked_col, initial_scroll, viewport_height)) => {
                // External `< ./file` preview renders a 2-line header above the file contents.
                let header_offset = if is_external_body_file { 2 } else { 0 };
                let target_row = clicked_row
                    .saturating_sub(header_offset)
                    .min(lines.len().saturating_sub(1));
                let target_col = clicked_col.min(lines[target_row].chars().count());
                let height = viewport_height.max(self.body_editor_height);
                if viewport_height > 0 {
                    self.body_editor_height = viewport_height;
                }
                let scroll = if height > 0 {
                    clamp_editor_scroll(
                        initial_scroll.saturating_sub(header_offset),
                        target_row,
                        lines.len(),
                        height,
                    )
                } else {
                    initial_scroll.saturating_sub(header_offset)
                };
                (target_row, target_col, scroll)
            }
            None => {
                let row = lines.len().saturating_sub(1);
                let col = lines[row].chars().count();
                let scroll = if self.body_editor_height > 0 {
                    clamp_editor_scroll(0, row, lines.len(), self.body_editor_height)
                } else {
                    0
                };
                (row, col, scroll)
            }
        };
        let tab = match target {
            TextTarget::Body => RequestTab::Body,
            TextTarget::Pre => RequestTab::Pre,
            TextTarget::Post => RequestTab::Post,
            TextTarget::Global => RequestTab::Global,
        };
        self.request_tab = tab;
        self.last_stored_tab = tab;
        self.focus = Pane::Request;
        self.body_editor_follow_cursor = true;
        let mut editor = BodyEditor::from_lines(lines, row, col, scroll);
        if self.body_editor_height > 0 || self.body_editor_text_width > 0 {
            editor.sync_viewport(self.body_editor_height, self.body_editor_text_width);
        }
        self.edit = EditMode::Body { target, editor };
        self.message = None;
    }

    pub(super) fn commit_text_edit(&mut self, target: TextTarget, content: String, note: &str) {
        match target {
            TextTarget::Body => self.commit_body_text(content, note),
            TextTarget::Pre => {
                let Some(idx) = self.selected_entry_index() else {
                    return;
                };
                let wrapped = script::wrap_inline_script('<', &content);
                self.entries[idx].pre_scripts = if wrapped.is_empty() {
                    Vec::new()
                } else {
                    vec![wrapped]
                };
                self.entries[idx].script_count =
                    self.entries[idx].pre_scripts.len() + self.entries[idx].post_scripts.len();
                self.mark_dirty(idx);
                self.note("pre-request script updated");
            }
            TextTarget::Post => {
                let Some(idx) = self.selected_entry_index() else {
                    return;
                };
                let wrapped = script::wrap_inline_script('>', &content);
                self.entries[idx].post_scripts = if wrapped.is_empty() {
                    Vec::new()
                } else {
                    vec![wrapped]
                };
                self.entries[idx].script_count =
                    self.entries[idx].pre_scripts.len() + self.entries[idx].post_scripts.len();
                self.mark_dirty(idx);
                self.note("post-response script updated");
            }
            TextTarget::Global => {
                let Some(idx) = self.selected_entry_index() else {
                    return;
                };
                let Some(target_idx) = self.entries[idx].workspace_target else {
                    self.note("global file setup is only supported in .http workspaces");
                    return;
                };
                let mut vars: Vec<(String, String)> = Vec::new();
                let mut js_lines: Vec<String> = Vec::new();
                for line in content.lines() {
                    let trimmed = line.trim();
                    if js_lines.is_empty()
                        && let Some(rest) = trimmed.strip_prefix('@')
                        && let Some((k, v)) = rest.split_once('=')
                        && !k.trim().is_empty()
                    {
                        vars.push((k.trim().to_string(), v.trim().to_string()));
                        continue;
                    }
                    if js_lines.is_empty() && trimmed.is_empty() {
                        continue;
                    }
                    js_lines.push(line.to_string());
                }
                let js_code = js_lines.join("\n");
                let wrapped = script::wrap_inline_script('<', &js_code);
                let scripts = if wrapped.is_empty() {
                    Vec::new()
                } else {
                    vec![wrapped]
                };
                if let Source::Workspace(ws) = &mut self.source {
                    match ws.save_file_preamble(target_idx, &vars, &scripts) {
                        Ok(_) => {
                            self.recompute_prepared();
                            self.note("global setup saved");
                        }
                        Err(err) => self.note(&format!("save failed: {err}")),
                    }
                }
            }
        }
    }

    pub(super) fn commit_body_text(&mut self, content: String, note: &str) {
        let Some(idx) = self.selected_entry_index() else {
            return;
        };
        let entry = &mut self.entries[idx];
        if content.is_empty() {
            entry.request.body = None;
            entry.body_file = None;
        } else {
            entry.request.body = Some(Body {
                lang: BodyLang::Json,
                content,
            });
            entry.body_file = None;
        }
        self.mark_dirty(idx);
        self.recompute_prepared();
        self.note(note);
    }

    pub(super) fn commit_active_edit_for_run(&mut self) -> bool {
        let mode = std::mem::replace(&mut self.edit, EditMode::None);
        match mode {
            EditMode::None => true,
            EditMode::Url { value, .. } => {
                let trimmed = value.trim().to_string();
                if trimmed.is_empty() {
                    self.note("URL cannot be empty");
                    self.edit = EditMode::Url { value, cursor: 0 };
                    return false;
                }
                if let Some(idx) = self.selected_entry_index()
                    && self.entries[idx].request.url != trimmed
                {
                    self.entries[idx].request.url = trimmed;
                    self.mark_dirty(idx);
                    self.recompute_prepared();
                }
                true
            }
            EditMode::Kv { row, value, .. } => {
                if !self.commit_kv_edit(row, &value) {
                    let cursor = value.chars().count();
                    self.edit = EditMode::Kv { row, value, cursor };
                    return false;
                }
                true
            }
            EditMode::Body { target, editor } => {
                self.dragging_body_selection = false;
                self.request_scroll = editor.scroll_y().min(u16::MAX as usize) as u16;
                self.commit_text_edit(target, editor.text(), "body updated");
                true
            }
        }
    }

    pub(super) fn commit_kv_edit(&mut self, row: Option<usize>, raw: &str) -> bool {
        let Some(idx) = self.selected_entry_index() else {
            return true;
        };
        let Some((name, val)) = raw.split_once(':') else {
            self.note("header format: Name: Value");
            return false;
        };
        let name = name.trim().to_string();
        let value = val.trim().to_string();
        if name.is_empty() {
            self.note("header name cannot be empty");
            return false;
        }
        let headers = &mut self.entries[idx].request.headers;
        if let Some(i) = row
            && i < headers.len()
        {
            headers[i] = Header { name, value };
            self.header_cursor = i;
        } else {
            headers.push(Header { name, value });
            self.header_cursor = headers.len() - 1;
        }
        self.mark_dirty(idx);
        self.recompute_prepared();
        self.note("header updated");
        true
    }
}
