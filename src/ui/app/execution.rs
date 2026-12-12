use std::collections::HashSet;
use std::path::PathBuf;

use super::App;
use super::types::{
    BODY_VIEW_CAP, CachedResponseBody, Pane, RunJob, SPINNER, format_response_body,
};
use crate::engine::PreparedRequest;
use crate::fmt;
use crate::model::{Body, BodyLang, ResponseRecord};
use crate::script::ScriptOutcome;

impl App {
    // ---- running things ----------------------------------------------------

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn spinner_char(&self) -> char {
        SPINNER[self.spinner % SPINNER.len()]
    }

    pub fn advance_spinner(&mut self) {
        self.spinner = self.spinner.wrapping_add(1);
    }

    /// Set when the user asked to send the selected request. The caller runs it
    /// on a worker thread; this module never touches a socket.
    pub fn take_run_request(&mut self) -> Option<(PreparedRequest, String)> {
        if !self.run_requested {
            return None;
        }
        self.run_requested = false;
        self.flush_dirty_quietly();
        let source = self.selected_ref()?;
        let entry = self.selected_entry()?.clone();
        match self.prepare_entry(&entry) {
            Ok(prepared) => {
                if entry.script_count > 0 {
                    self.note(&format!(
                        "sending (skipped {} script{})",
                        entry.script_count,
                        if entry.script_count == 1 { "" } else { "s" }
                    ));
                }
                Some((prepared, source))
            }
            Err(error) => {
                self.note(&error);
                None
            }
        }
    }

    /// Take a complete [`RunJob`] (global setup scripts, pre-request scripts,
    /// request, environment, session globals, and post-response scripts) to
    /// execute on the background worker thread.
    pub fn take_run_job(&mut self) -> Option<RunJob> {
        if !self.run_requested {
            return None;
        }
        self.run_requested = false;
        self.flush_dirty_quietly();
        let source_ref = self.selected_ref()?;
        let entry = self.selected_entry()?.clone();
        let env = self.resolve_env_for_entry(&entry);
        let (_, global_scripts) = self.current_file_global_setup();
        let base_dir = entry
            .file_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(PathBuf::from);

        let mut request = entry.request.clone();
        let mut render_body = true;
        if request.body.is_none()
            && let Some(body_file) = &entry.body_file
        {
            match entry.read_body_file_preview() {
                Some(Ok(content)) => {
                    request.body = Some(Body {
                        lang: BodyLang::Json,
                        content,
                    });
                    render_body = body_file.resolve_variables;
                }
                Some(Err(err)) => {
                    self.note(&err);
                    return None;
                }
                None => {}
            }
        }

        Some(RunJob {
            source_ref,
            request,
            render_body,
            env,
            globals: self.session_globals.clone(),
            base_dir,
            global_scripts,
            pre_scripts: entry.pre_scripts,
            post_scripts: entry.post_scripts,
        })
    }

    pub fn start_request(&mut self) {
        self.pending = true;
    }

    pub fn finish_request(&mut self, record: ResponseRecord) {
        let cached = format_response_body(&record);
        self.finish_request_with_cached(record, cached);
    }

    pub(crate) fn finish_request_with_cached(
        &mut self,
        mut record: ResponseRecord,
        cached: Option<CachedResponseBody>,
    ) {
        self.pending = false;
        let full = record.body.len();
        if full > BODY_VIEW_CAP {
            let mut cut = BODY_VIEW_CAP;
            while cut > 0 && !record.body.is_char_boundary(cut) {
                cut -= 1;
            }
            record.body.truncate(cut);
            if cached.is_none() {
                self.note(&format!(
                    "showing {} of {} bytes of the body — use `yap run … --out` for the whole thing",
                    fmt::human_size(cut as u64),
                    fmt::human_size(full as u64)
                ));
            }
        }
        if let Some(ref c) = cached
            && c.omitted > 0
        {
            let unit = if c.omitted == 1 { "item" } else { "items" };
            self.note(&format!(
                "collapsed {} JSON {unit} — use `yap run … --out` for the full body",
                fmt::format_count(c.omitted)
            ));
        }
        self.cached_response_body = cached;
        self.collapsed_json.clear();
        self.response = Some(record);
        self.response_scroll = 0;
        self.focus = Pane::Response;
    }

    /// Finish a request that also ran pre/post JS scripts: merge updated
    /// session globals, record test/log output, and refresh variable highlights.
    pub fn finish_request_with_script(&mut self, record: ResponseRecord, outcome: ScriptOutcome) {
        let cached = format_response_body(&record);
        self.finish_request_with_script_and_cache(record, outcome, cached);
    }

    pub(crate) fn finish_request_with_script_and_cache(
        &mut self,
        record: ResponseRecord,
        outcome: ScriptOutcome,
        cached: Option<CachedResponseBody>,
    ) {
        self.session_globals = outcome.globals.clone();
        let summary = if !outcome.errors.is_empty() {
            Some(format!("script error: {}", outcome.errors[0]))
        } else if !outcome.tests.is_empty() {
            Some(format!(
                "tests: {}/{} passed",
                outcome.passed_count(),
                outcome.tests.len()
            ))
        } else {
            None
        };
        self.script_outcome = Some(outcome);
        self.message = None;
        self.finish_request_with_cached(record, cached);
        self.recompute_prepared();
        if let Some(msg) = summary {
            match self.message.take() {
                Some(prev) => self.note(&format!("{prev} · {msg}")),
                None => self.note(&msg),
            }
        }
    }

    pub fn fail_request(&mut self, error: &str) {
        self.pending = false;
        self.note(error);
    }

    pub fn response(&self) -> Option<&ResponseRecord> {
        self.response.as_ref()
    }

    pub fn response_tree(&self) -> Option<&fmt::JsonTree> {
        self.cached_response_body.as_ref().map(|c| &c.tree)
    }

    pub fn response_rows(&self) -> Option<&[fmt::FlatRow]> {
        self.cached_response_body.as_ref().map(|c| c.rows.as_slice())
    }

    /// Paths of JSON containers currently folded in the response Body pane.
    pub fn collapsed_json(&self) -> &HashSet<Vec<usize>> {
        &self.collapsed_json
    }

    /// Flip the folded state of the JSON container at `path` (child indices
    /// from the response root); called when its gutter marker is clicked.
    pub fn toggle_json_collapse(&mut self, path: &[usize]) {
        let key = path.to_vec();
        if self.collapsed_json.contains(&key) {
            self.collapsed_json.remove(&key);
        } else {
            self.collapsed_json.insert(key);
        }
        // Re-flatten once here so the 16 fps draw loop never re-walks the tree.
        if let Some(cached) = &mut self.cached_response_body {
            cached.rows = fmt::flatten_json(&cached.tree, &self.collapsed_json);
        }
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn note(&mut self, text: &str) {
        self.message = Some(text.to_string());
    }

    pub fn clear_response(&mut self) {
        self.response = None;
        self.cached_response_body = None;
        self.collapsed_json.clear();
        self.response_scroll = 0;
        self.message = None;
    }

    pub fn show_help(&self) -> bool {
        self.show_help
    }

}
