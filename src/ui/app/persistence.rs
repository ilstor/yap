use std::time::Instant;

use super::App;
use super::types::{AUTOSAVE_DELAY, RequestTab, Source};

impl App {
    pub(super) fn mark_dirty(&mut self, idx: usize) {
        self.dirty.insert(idx);
        self.last_edit_at = Some(Instant::now());
    }

    /// Persist unsaved edits on all dirty requests without overwriting the
    /// current status note unless an error occurs.
    pub fn flush_dirty_quietly(&mut self) {
        if self.dirty.is_empty() {
            return;
        }
        let indices: Vec<usize> = self.dirty.iter().copied().collect();
        for idx in indices {
            self.save_entry(idx, true);
        }
    }

    /// Automatically persist dirty edits after a short idle period once the
    /// user is no longer inside an inline editor.
    pub fn maybe_autosave(&mut self) {
        if self.dirty.is_empty() || self.is_editing() {
            return;
        }
        if self
            .last_edit_at
            .is_some_and(|edited_at| edited_at.elapsed() >= AUTOSAVE_DELAY)
        {
            self.flush_dirty_quietly();
        }
    }

    /// Persist unsaved edits on the selected request back to its `.http` file
    /// or JSON collection store.
    pub fn save_selected(&mut self) {
        let Some(idx) = self.selected_entry_index() else {
            self.note("no request selected");
            return;
        };
        self.save_entry(idx, false);
    }

    pub(super) fn save_entry(&mut self, idx: usize, quiet: bool) -> bool {
        let Some(entry) = self.entries.get(idx) else {
            self.dirty.remove(&idx);
            return false;
        };
        let updated = entry.request.clone();
        let pre_scripts = entry.pre_scripts.clone();
        let post_scripts = entry.post_scripts.clone();
        let collection_name = entry.collection.clone();
        let target = entry.workspace_target;

        match (&mut self.source, target) {
            (Source::Workspace(ws), Some(target_idx)) => {
                match ws.save_request_full(target_idx, &updated, &pre_scripts, &post_scripts) {
                    Ok(path) => {
                        if updated.body.is_some() {
                            self.entries[idx].body_file = None;
                        }
                        self.dirty.remove(&idx);
                        if self.dirty.is_empty() {
                            self.last_edit_at = None;
                        }
                        self.recompute_prepared();
                        if !quiet {
                            let label = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| path.display().to_string());
                            self.note(&format!("saved to {label}"));
                        }
                        true
                    }
                    Err(err) => {
                        self.note(&format!("save failed: {err}"));
                        false
                    }
                }
            }
            (Source::Store(store), _) => {
                let save_result = (|| -> anyhow::Result<()> {
                    let mut collections = store.list_collections()?;
                    let col = collections
                        .iter_mut()
                        .find(|c| c.name == collection_name)
                        .ok_or_else(|| {
                            anyhow::anyhow!("collection `{collection_name}` not found")
                        })?;
                    if let Some(slot) = col
                        .requests
                        .iter_mut()
                        .find(|r| r.id == updated.id || r.name == updated.name)
                    {
                        *slot = updated.clone();
                    } else {
                        col.requests.push(updated.clone());
                    }
                    store.save_collection(col)?;
                    Ok(())
                })();
                match save_result {
                    Ok(()) => {
                        self.dirty.remove(&idx);
                        if self.dirty.is_empty() {
                            self.last_edit_at = None;
                        }
                        self.recompute_prepared();
                        if !quiet {
                            self.note(&format!("saved {collection_name}/{}", updated.name));
                        }
                        true
                    }
                    Err(err) => {
                        self.note(&format!("save failed: {err}"));
                        false
                    }
                }
            }
            _ => {
                if !quiet {
                    self.note("cannot save: request has no backing file");
                }
                false
            }
        }
    }

    /// Ask the event loop to hand off the selected request's body to `$EDITOR`.
    pub fn take_editor_request(&mut self) -> Option<(String, String)> {
        if !self.editor_requested {
            return None;
        }
        self.editor_requested = false;
        let entry = self.selected_entry()?;
        let content = Self::initial_body_text(entry);
        Some((content, "json".to_string()))
    }

    /// Apply a body string returned from an external `$EDITOR` session.
    pub fn apply_edited_body(&mut self, raw: String) {
        let normalized = raw.replace("\r\n", "\n");
        let cleaned = normalized
            .strip_suffix('\n')
            .unwrap_or(&normalized)
            .to_string();
        self.request_tab = RequestTab::Body;
        self.last_stored_tab = RequestTab::Body;
        self.commit_body_text(cleaned, "body updated from editor");
    }

}
