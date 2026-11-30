//! Application state and key handling for the Postman-style TUI — no drawing here.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use crate::engine::{self, PreparedRequest};
use crate::fmt;
use crate::http_file::{BodyFile, EnvEntry};
use crate::model::{Environment, RequestDef, ResponseRecord};
use crate::store::Store;
use crate::workspace::{TargetIndex, Workspace};

/// The response body is shown from a window, not in full: a multi-megabyte
/// response should not be re-wrapped every frame.
pub const BODY_VIEW_CAP: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    List,
    Request,
    Response,
}

/// Tabs in the Postman-style request panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestTab {
    Headers,
    Params,
    Body,
    Resolved,
}

impl RequestTab {
    pub const ALL: [RequestTab; 4] = [
        RequestTab::Headers,
        RequestTab::Params,
        RequestTab::Body,
        RequestTab::Resolved,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::Headers => Self::Params,
            Self::Params => Self::Body,
            Self::Body => Self::Resolved,
            Self::Resolved => Self::Headers,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Headers => Self::Resolved,
            Self::Params => Self::Headers,
            Self::Body => Self::Params,
            Self::Resolved => Self::Body,
        }
    }
}

/// Tabs in the response panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseTab {
    Body,
    Headers,
}

impl ResponseTab {
    pub fn toggle(self) -> Self {
        match self {
            Self::Body => Self::Headers,
            Self::Headers => Self::Body,
        }
    }
}

/// Whether the request pane is showing stored details or the resolved wire view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestView {
    Stored,
    Prepared,
}

/// One request loaded from either a JetBrains `.http` workspace or legacy store.
#[derive(Debug, Clone)]
pub struct Entry {
    pub collection: String,
    /// Filename (e.g. `users.http`) when loaded from a `.http` workspace.
    pub file: Option<String>,
    /// Full path to the source `.http` file, if any.
    pub file_path: Option<PathBuf>,
    pub request: RequestDef,
    pub workspace_target: Option<TargetIndex>,
    pub body_file: Option<BodyFile>,
    pub script_count: usize,
}

impl Entry {
    /// All query parameters visible in the Params tab: inline URL query pairs
    /// followed by structured `request.query` pairs.
    pub fn all_query_params(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some((_, query_str)) = self.request.url.split_once('?') {
            let query_str = query_str.split('#').next().unwrap_or(query_str);
            for part in query_str.split('&') {
                if part.is_empty() {
                    continue;
                }
                match part.split_once('=') {
                    Some((k, v)) => out.push((k.to_string(), v.to_string())),
                    None => out.push((part.to_string(), String::new())),
                }
            }
        }
        out.extend(self.request.query.iter().cloned());
        out
    }

    /// Preview text for an external `< ./file` or `<@ ./file` body.
    pub fn read_body_file_preview(&self) -> Option<Result<String, String>> {
        let bf = self.body_file.as_ref()?;
        let path = if bf.path.is_absolute() {
            bf.path.clone()
        } else if let Some(src) = &self.file_path {
            src.parent().unwrap_or(src).join(&bf.path)
        } else {
            bf.path.clone()
        };
        Some(
            fs::read_to_string(&path)
                .map_err(|e| format!("could not read {}: {e}", path.display())),
        )
    }
}

/// Kind of visual row in the left sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// Folder / collection header (`▾ users/` or `▸ users/ (3)`).
    Collection { collapsed: bool, count: usize },
    /// Secondary `.http` filename divider when a folder contains multiple files.
    File,
    /// Individual request entry.
    Request,
}

/// A line in the left collection sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    pub header: bool,
    pub label: String,
    pub method: String,
    pub selected: bool,
    pub has_scripts: bool,
}

/// Selectable item in the left sidebar: either a request entry or a collapsed
/// collection folder (so the user can expand it back with Enter/Space/Right).
#[derive(Debug, Clone, PartialEq, Eq)]
enum NavItem {
    Request(usize),
    CollapsedCollection(String),
}

enum Source {
    Store(Store),
    Workspace(Workspace),
}

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub struct App {
    source: Source,
    entries: Vec<Entry>,
    /// Collections that have >1 `.http` file (used to decide when to show file dividers).
    multi_file_collections: HashSet<String>,

    env_names: Vec<String>,
    env_index: Option<usize>,
    env: Environment,
    env_entries: Vec<EnvEntry>,

    env_picker_open: bool,
    /// 0 = `(none)`, 1..=N = `env_names[i - 1]`.
    env_picker_cursor: usize,
    env_picker_reveal_secrets: bool,

    collapsed: HashSet<String>,
    filter: String,
    filtering: bool,
    nav_items: Vec<NavItem>,
    selected: usize,

    focus: Pane,
    request_tab: RequestTab,
    last_stored_tab: RequestTab,
    request_scroll: u16,
    prepared: Option<Result<PreparedRequest, String>>,

    response: Option<ResponseRecord>,
    response_tab: ResponseTab,
    pending: bool,
    spinner: usize,
    response_scroll: u16,

    message: Option<String>,
    run_requested: bool,
    show_help: bool,

    pub quit: bool,
}

impl App {
    /// Load from the legacy JSON [`Store`].
    pub fn load(store: &Store, env: Option<&str>) -> anyhow::Result<App> {
        let mut entries = Vec::new();
        for collection in store.list_collections()? {
            for request in collection.requests {
                entries.push(Entry {
                    collection: collection.name.clone(),
                    file: None,
                    file_path: None,
                    request,
                    workspace_target: None,
                    body_file: None,
                    script_count: 0,
                });
            }
        }

        let mut env_names: Vec<String> =
            store.list_envs()?.into_iter().map(|env| env.name).collect();
        env_names.sort();

        Self::from_loaded(
            Source::Store(store.clone()),
            entries,
            HashSet::new(),
            env_names,
            env,
        )
    }

    /// Load from a JetBrains `.http` [`Workspace`], representing folders as
    /// collections and `http-client*.env.json` as switchable environments.
    pub fn load_workspace(workspace: Workspace, env: Option<&str>) -> anyhow::Result<App> {
        let (entries, multi_file_collections, env_names) = Self::extract_workspace(&workspace)?;
        Self::from_loaded(
            Source::Workspace(workspace),
            entries,
            multi_file_collections,
            env_names,
            env,
        )
    }

    fn extract_workspace(
        workspace: &Workspace,
    ) -> anyhow::Result<(Vec<Entry>, HashSet<String>, Vec<String>)> {
        let mut entries = Vec::new();
        let mut multi_file = HashSet::new();

        for (ci, col) in workspace.collections.iter().enumerate() {
            if col.files.len() > 1 {
                multi_file.insert(col.name.clone());
            }
            for (fi, file) in col.files.iter().enumerate() {
                for (ri, http_req) in file.parsed.requests.iter().enumerate() {
                    entries.push(Entry {
                        collection: col.name.clone(),
                        file: Some(file.name.clone()),
                        file_path: Some(file.path.clone()),
                        request: http_req.request.clone(),
                        workspace_target: Some(TargetIndex {
                            collection: ci,
                            file: fi,
                            request: ri,
                        }),
                        body_file: http_req.body_file.clone(),
                        script_count: http_req.pre_scripts.len() + http_req.post_scripts.len(),
                    });
                }
            }
        }

        let env_names: Vec<String> = workspace
            .all_envs()?
            .environments
            .into_iter()
            .map(|e| e.name)
            .collect();

        Ok((entries, multi_file, env_names))
    }

    fn from_loaded(
        source: Source,
        entries: Vec<Entry>,
        multi_file_collections: HashSet<String>,
        env_names: Vec<String>,
        env: Option<&str>,
    ) -> anyhow::Result<App> {
        let requested = env
            .map(str::to_string)
            .or_else(|| std::env::var("YAP_ENV").ok())
            .filter(|name| !name.is_empty());

        let env_index = requested
            .as_ref()
            .and_then(|name| env_names.iter().position(|n| n == name));

        let mut app = App {
            source,
            entries,
            multi_file_collections,
            env_names,
            env_index,
            env: Environment::default(),
            env_entries: Vec::new(),
            env_picker_open: false,
            env_picker_cursor: env_index.map_or(0, |i| i + 1),
            env_picker_reveal_secrets: false,
            collapsed: HashSet::new(),
            filter: String::new(),
            filtering: false,
            nav_items: Vec::new(),
            selected: 0,
            focus: Pane::List,
            request_tab: RequestTab::Headers,
            last_stored_tab: RequestTab::Headers,
            request_scroll: 0,
            prepared: None,
            response: None,
            response_tab: ResponseTab::Body,
            pending: false,
            spinner: 0,
            response_scroll: 0,
            message: None,
            run_requested: false,
            show_help: false,
            quit: false,
        };
        app.load_environment();
        app.rebuild_nav();
        Ok(app)
    }

    /// Re-read `.http` files or JSON collections from disk while preserving
    /// the current environment selection and filter.
    pub fn reload(&mut self) {
        let current_env = self.env_name().map(str::to_string);
        let result: anyhow::Result<()> = match &self.source {
            Source::Workspace(ws) => Workspace::load(&ws.root).and_then(|fresh| {
                let (entries, multi_file, env_names) = Self::extract_workspace(&fresh)?;
                self.source = Source::Workspace(fresh);
                self.entries = entries;
                self.multi_file_collections = multi_file;
                self.env_names = env_names;
                Ok(())
            }),
            Source::Store(store) => (|| {
                let mut entries = Vec::new();
                for collection in store.list_collections()? {
                    for request in collection.requests {
                        entries.push(Entry {
                            collection: collection.name.clone(),
                            file: None,
                            file_path: None,
                            request,
                            workspace_target: None,
                            body_file: None,
                            script_count: 0,
                        });
                    }
                }
                let mut env_names: Vec<String> =
                    store.list_envs()?.into_iter().map(|e| e.name).collect();
                env_names.sort();
                self.entries = entries;
                self.env_names = env_names;
                Ok(())
            })(),
        };

        match result {
            Ok(()) => {
                self.env_index = current_env
                    .as_ref()
                    .and_then(|name| self.env_names.iter().position(|n| n == name));
                self.load_environment();
                self.rebuild_nav();
                self.note("reloaded from disk");
            }
            Err(err) => self.note(&format!("reload failed: {err}")),
        }
    }

    // ---- workspace metadata ------------------------------------------------

    pub fn is_workspace(&self) -> bool {
        matches!(self.source, Source::Workspace(_))
    }

    pub fn source_label(&self) -> String {
        match &self.source {
            Source::Workspace(ws) => ws
                .root
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| ws.root.display().to_string()),
            Source::Store(store) => store.root().display().to_string(),
        }
    }

    // ---- environment & switcher --------------------------------------------

    pub fn env_names(&self) -> &[String] {
        &self.env_names
    }

    pub fn env_name(&self) -> Option<&str> {
        self.env_index.map(|index| self.env_names[index].as_str())
    }

    pub fn env_entries(&self) -> &[EnvEntry] {
        &self.env_entries
    }

    pub fn variable_count(&self) -> usize {
        self.env_entries.len()
    }

    pub fn env_picker_open(&self) -> bool {
        self.env_picker_open
    }

    pub fn env_picker_cursor(&self) -> usize {
        self.env_picker_cursor
    }

    pub fn env_picker_reveal_secrets(&self) -> bool {
        self.env_picker_reveal_secrets
    }

    /// Variables previewed for whichever environment is currently highlighted
    /// inside the Environment Switcher modal.
    pub fn env_picker_preview(&self) -> Vec<EnvEntry> {
        if self.env_picker_cursor == 0 {
            return Vec::new();
        }
        let Some(name) = self.env_names.get(self.env_picker_cursor - 1) else {
            return Vec::new();
        };
        self.entries_for_env_name(name)
    }

    pub fn open_env_picker(&mut self) {
        self.env_picker_cursor = self.env_index.map_or(0, |i| i + 1);
        self.env_picker_open = true;
        self.message = None;
    }

    pub fn select_environment(&mut self, index: Option<usize>) {
        self.env_index = index.filter(|i| *i < self.env_names.len());
        self.load_environment();
        self.recompute_prepared();
        match self.env_name() {
            Some(name) => self.note(&format!("environment: {name}")),
            None => self.note("environment: none (variables unresolved)"),
        }
    }

    pub fn cycle_environment(&mut self) {
        if self.env_names.is_empty() {
            let hint = if self.is_workspace() {
                "no environments; add an `http-client.env.json` file"
            } else {
                "no environments; create one with `yap env new dev`"
            };
            self.note(hint);
            return;
        }
        let next = match self.env_index {
            None => Some(0),
            Some(index) if index + 1 < self.env_names.len() => Some(index + 1),
            Some(_) => None, // past the last one comes "no variables"
        };
        self.select_environment(next);
    }

    fn entries_for_env_name(&self, name: &str) -> Vec<EnvEntry> {
        match &self.source {
            Source::Store(store) => store
                .load_env(&crate::store::slugify(name))
                .map(|env| {
                    env.variables
                        .into_iter()
                        .map(|(key, value)| EnvEntry {
                            key,
                            value,
                            secret: false,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            Source::Workspace(ws) => {
                let set = match self.selected_entry().and_then(|e| e.file_path.as_deref()) {
                    Some(file_path) => ws.envs_for_file(file_path).or_else(|_| ws.all_envs()),
                    None => ws.all_envs(),
                };
                set.ok()
                    .and_then(|s| s.get(name).map(|e| e.entries.clone()))
                    .unwrap_or_default()
            }
        }
    }

    fn load_environment(&mut self) {
        match self.env_index {
            Some(index) => {
                let name = self.env_names[index].clone();
                let entries = self.entries_for_env_name(&name);
                let mut env = Environment::new(&name);
                for entry in &entries {
                    env.set(&entry.key, &entry.value);
                }
                self.env = env;
                self.env_entries = entries;
            }
            None => {
                self.env = Environment::default();
                self.env_entries.clear();
            }
        }
    }

    // ---- collection tree & request list ------------------------------------

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn is_filtering(&self) -> bool {
        self.filtering
    }

    pub fn selected_count(&self) -> usize {
        self.nav_items.len()
    }

    pub fn selected_position(&self) -> usize {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        match self.nav_items.get(self.selected) {
            Some(NavItem::Request(index)) => self.entries.get(*index),
            _ => None,
        }
    }

    /// The selected request addressed the way the CLI takes it.
    pub fn selected_ref(&self) -> Option<String> {
        self.selected_entry()
            .map(|entry| format!("{}/{}", entry.collection, entry.request.name))
    }

    fn matching_entry_indices(&self) -> Vec<usize> {
        let needle = self.filter.trim().to_lowercase();
        (0..self.entries.len())
            .filter(|index| {
                if needle.is_empty() {
                    return true;
                }
                let entry = &self.entries[*index];
                entry.request.name.to_lowercase().contains(&needle)
                    || entry.collection.to_lowercase().contains(&needle)
                    || entry
                        .file
                        .as_deref()
                        .is_some_and(|f| f.to_lowercase().contains(&needle))
                    || entry.request.url.to_lowercase().contains(&needle)
                    || entry.request.method.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn rebuild_nav(&mut self) {
        let prev_item = self.nav_items.get(self.selected).cloned();
        let filtering = !self.filter.trim().is_empty();
        let matching = self.matching_entry_indices();

        let mut nav = Vec::new();
        let mut seen_collapsed: HashSet<String> = HashSet::new();

        for idx in matching {
            let col = &self.entries[idx].collection;
            if !filtering && self.collapsed.contains(col) {
                if seen_collapsed.insert(col.clone()) {
                    nav.push(NavItem::CollapsedCollection(col.clone()));
                }
            } else {
                nav.push(NavItem::Request(idx));
            }
        }

        self.nav_items = nav;
        if let Some(prev) = prev_item
            && let Some(pos) = self.nav_items.iter().position(|item| item == &prev)
        {
            self.selected = pos;
        } else if self.selected >= self.nav_items.len() {
            self.selected = self.nav_items.len().saturating_sub(1);
        }
        self.load_environment();
        self.recompute_prepared();
    }

    /// Rows in visual order, grouped by folder/collection (and `.http` file
    /// when a folder contains multiple files), with the current selection marked.
    pub fn rows(&self) -> Vec<Row> {
        let filtering = !self.filter.trim().is_empty();
        let matching = self.matching_entry_indices();

        // Precompute counts per collection for collapsed folder badges.
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for &idx in &matching {
            *counts
                .entry(self.entries[idx].collection.as_str())
                .or_insert(0) += 1;
        }

        let mut rows = Vec::new();
        let mut last_collection: Option<&str> = None;
        let mut last_file: Option<&str> = None;
        let mut nav_pos = 0usize;

        for idx in matching {
            let entry = &self.entries[idx];
            let col = entry.collection.as_str();
            let is_collapsed = !filtering && self.collapsed.contains(col);

            if Some(col) != last_collection {
                let selected = is_collapsed && nav_pos == self.selected;
                rows.push(Row {
                    kind: RowKind::Collection {
                        collapsed: is_collapsed,
                        count: counts.get(col).copied().unwrap_or(0),
                    },
                    header: true,
                    label: entry.collection.clone(),
                    method: String::new(),
                    selected,
                    has_scripts: false,
                });
                last_collection = Some(col);
                last_file = None;
                if is_collapsed {
                    nav_pos += 1;
                }
            }

            if is_collapsed {
                continue;
            }

            if self.multi_file_collections.contains(col)
                && let Some(file_name) = entry.file.as_deref()
                && Some(file_name) != last_file
            {
                rows.push(Row {
                    kind: RowKind::File,
                    header: true,
                    label: file_name.to_string(),
                    method: String::new(),
                    selected: false,
                    has_scripts: false,
                });
                last_file = Some(file_name);
            }

            rows.push(Row {
                kind: RowKind::Request,
                header: false,
                label: entry.request.name.clone(),
                method: entry.request.method.clone(),
                selected: nav_pos == self.selected,
                has_scripts: entry.script_count > 0,
            });
            nav_pos += 1;
        }
        rows
    }

    fn move_selection(&mut self, delta: isize) {
        if self.nav_items.is_empty() {
            return;
        }
        let count = self.nav_items.len() as isize;
        let next = (self.selected as isize + delta).clamp(0, count - 1);
        if next as usize != self.selected {
            self.selected = next as usize;
            self.request_scroll = 0;
            self.response_scroll = 0;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    fn collapse_current_collection(&mut self) {
        if !self.filter.trim().is_empty() {
            return;
        }
        let col = match self.nav_items.get(self.selected) {
            Some(NavItem::Request(idx)) => self.entries[*idx].collection.clone(),
            Some(NavItem::CollapsedCollection(_)) | None => return,
        };
        self.collapsed.insert(col.clone());
        self.rebuild_nav();
        if let Some(pos) = self
            .nav_items
            .iter()
            .position(|item| matches!(item, NavItem::CollapsedCollection(name) if name == &col))
        {
            self.selected = pos;
            self.recompute_prepared();
        }
    }

    fn expand_current_collection(&mut self) {
        let col = match self.nav_items.get(self.selected) {
            Some(NavItem::CollapsedCollection(name)) => name.clone(),
            _ => return,
        };
        self.collapsed.remove(&col);
        self.rebuild_nav();
        if let Some(pos) = self.nav_items.iter().position(
            |item| matches!(item, NavItem::Request(idx) if self.entries[*idx].collection == col),
        ) {
            self.selected = pos;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    fn toggle_current_collection(&mut self) {
        match self.nav_items.get(self.selected) {
            Some(NavItem::CollapsedCollection(_)) => self.expand_current_collection(),
            Some(NavItem::Request(_)) => self.collapse_current_collection(),
            None => {}
        }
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

    fn prepare_entry(&self, entry: &Entry) -> Result<PreparedRequest, String> {
        match (&self.source, entry.workspace_target) {
            (Source::Workspace(ws), Some(idx)) => ws
                .prepare_request(idx, self.env_name(), |_| Ok(()))
                .map_err(|err| err.to_string()),
            _ => engine::prepare(&entry.request, &self.env).map_err(|err| err.to_string()),
        }
    }

    fn recompute_prepared(&mut self) {
        self.prepared = self.selected_entry().map(|entry| self.prepare_entry(entry));
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    fn next_focus(&mut self) {
        self.focus = match self.focus {
            Pane::List => Pane::Request,
            Pane::Request => Pane::Response,
            Pane::Response => Pane::List,
        };
    }

    fn prev_focus(&mut self) {
        self.focus = match self.focus {
            Pane::List => Pane::Response,
            Pane::Request => Pane::List,
            Pane::Response => Pane::Request,
        };
    }

    pub fn request_scroll(&self) -> u16 {
        self.request_scroll
    }

    pub fn scroll(&self) -> u16 {
        self.response_scroll
    }

    fn scroll_focused(&mut self, delta: isize) {
        let delta = delta.clamp(i16::MIN as isize, i16::MAX as isize) as i16;
        match self.focus {
            Pane::Request => self.request_scroll = self.request_scroll.saturating_add_signed(delta),
            Pane::Response | Pane::List => {
                self.response_scroll = self.response_scroll.saturating_add_signed(delta)
            }
        }
    }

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

    pub fn start_request(&mut self) {
        self.pending = true;
    }

    pub fn finish_request(&mut self, mut record: ResponseRecord) {
        self.pending = false;
        if record.body.len() > BODY_VIEW_CAP {
            let full = record.body.len();
            let mut cut = BODY_VIEW_CAP;
            while cut > 0 && !record.body.is_char_boundary(cut) {
                cut -= 1;
            }
            record.body.truncate(cut);
            self.note(&format!(
                "showing {} of {} bytes of the body — use `yap run … --out` for the whole thing",
                fmt::human_size(cut as u64),
                fmt::human_size(full as u64)
            ));
        }
        self.response = Some(record);
        self.response_scroll = 0;
        self.focus = Pane::Response;
    }

    pub fn fail_request(&mut self, error: &str) {
        self.pending = false;
        self.note(error);
    }

    pub fn response(&self) -> Option<&ResponseRecord> {
        self.response.as_ref()
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn note(&mut self, text: &str) {
        self.message = Some(text.to_string());
    }

    pub fn clear_response(&mut self) {
        self.response = None;
        self.response_scroll = 0;
        self.message = None;
    }

    pub fn show_help(&self) -> bool {
        self.show_help
    }

    // ---- keys --------------------------------------------------------------

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.env_picker_open {
            self.handle_env_picker_key(code);
            return;
        }
        if self.filtering {
            self.handle_filter_key(code);
            return;
        }
        self.message = None;

        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Tab => self.next_focus(),
            KeyCode::BackTab => self.prev_focus(),

            // Navigation / scrolling depend on focused pane.
            KeyCode::Char('j') | KeyCode::Down if self.focus == Pane::List => {
                self.move_selection(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.focus == Pane::List => self.move_selection(-1),
            KeyCode::Char('j') | KeyCode::Down => self.scroll_focused(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_focused(-1),
            KeyCode::PageDown => self.scroll_focused(10),
            KeyCode::PageUp => self.scroll_focused(-10),

            // Collapse/expand folder collections in List; switch tabs in Request/Response.
            KeyCode::Char('h') | KeyCode::Left => match self.focus {
                Pane::List => self.collapse_current_collection(),
                Pane::Request => self.set_request_tab(self.request_tab.prev()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Char('l') | KeyCode::Right => match self.focus {
                Pane::List => self.expand_current_collection(),
                Pane::Request => self.set_request_tab(self.request_tab.next()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Char(' ') | KeyCode::Char('z') if self.focus == Pane::List => {
                self.toggle_current_collection()
            }

            // Direct Postman request tabs (1–4) and [ / ] tab cycling.
            KeyCode::Char('1') => self.set_request_tab(RequestTab::Headers),
            KeyCode::Char('2') => self.set_request_tab(RequestTab::Params),
            KeyCode::Char('3') => self.set_request_tab(RequestTab::Body),
            KeyCode::Char('4') => self.set_request_tab(RequestTab::Resolved),
            KeyCode::Char('[') => self.set_request_tab(self.request_tab.prev()),
            KeyCode::Char(']') => self.set_request_tab(self.request_tab.next()),
            KeyCode::Char('p') => self.toggle_view(),
            KeyCode::Char('H') => self.toggle_response_tab(),

            // Execute selected request (or expand collapsed collection on Enter).
            KeyCode::Enter => {
                if self.focus == Pane::List
                    && matches!(
                        self.nav_items.get(self.selected),
                        Some(NavItem::CollapsedCollection(_))
                    )
                {
                    self.expand_current_collection();
                } else {
                    self.run_requested = true;
                }
            }
            KeyCode::Char('r') => self.run_requested = true,
            KeyCode::Char('R') => self.reload(),

            // Environments: `e` cycles quickly, `E` opens switcher & variable inspector.
            KeyCode::Char('e') => self.cycle_environment(),
            KeyCode::Char('E') => self.open_env_picker(),

            KeyCode::Char('c') => self.clear_response(),
            KeyCode::Char('?') => self.show_help = !self.show_help,
            KeyCode::Char('/') => {
                self.filtering = true;
                self.message = None;
            }
            _ => {}
        }
    }

    fn handle_env_picker_key(&mut self, code: KeyCode) {
        let total = self.env_names.len() + 1; // index 0 = (none)
        match code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('E') => {
                self.env_picker_open = false;
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Char('e') => {
                self.env_picker_cursor = (self.env_picker_cursor + 1) % total;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.env_picker_cursor = (self.env_picker_cursor + total - 1) % total;
            }
            KeyCode::Char('s') => {
                self.env_picker_reveal_secrets = !self.env_picker_reveal_secrets;
            }
            KeyCode::Enter => {
                let target = if self.env_picker_cursor == 0 {
                    None
                } else {
                    Some(self.env_picker_cursor - 1)
                };
                self.env_picker_open = false;
                self.select_environment(target);
            }
            _ => {}
        }
    }

    fn handle_filter_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                // first Esc clears the text, second leaves filter mode
                if self.filter.is_empty() {
                    self.filtering = false;
                } else {
                    self.filter.clear();
                    self.rebuild_nav();
                }
            }
            KeyCode::Enter => self.filtering = false,
            KeyCode::Backspace => {
                self.filter.pop();
                self.rebuild_nav();
            }
            KeyCode::Char(c) => {
                self.filter.push(c);
                self.rebuild_nav();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
    use crate::model::Collection;
    use ratatui::crossterm::event::KeyCode;

    fn temp_store() -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("yap-ui-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        (store, dir)
    }

    fn app_with(
        collections: Vec<Collection>,
        envs: Vec<(&str, &[(&str, &str)])>,
    ) -> (App, std::path::PathBuf) {
        let (store, dir) = temp_store();
        for collection in collections {
            store.save_collection(&collection).unwrap();
        }
        for (name, variables) in envs {
            let mut env = Environment::new(name);
            for (key, value) in variables {
                env.set(key, value);
            }
            store.save_env(&env).unwrap();
        }
        (App::load(&store, None).unwrap(), dir)
    }

    fn collections() -> Vec<Collection> {
        let mut demo = Collection::new("demo");
        demo.requests
            .push(RequestDef::new("list users", "GET", "{{base_url}}/users"));
        demo.requests.push(RequestDef::new(
            "create user",
            "POST",
            "https://api.test/users",
        ));
        let mut other = Collection::new("other");
        other
            .requests
            .push(RequestDef::new("health", "GET", "https://api.test/health"));
        vec![demo, other]
    }

    fn app_handle(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }

    #[test]
    fn loads_every_request_from_every_collection() {
        let (app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.entry_count(), 3);
        assert_eq!(app.selected_count(), 3);
        assert_eq!(app.selected_position(), 0);
        assert!(app.selected_ref().unwrap().contains("list users"));
    }

    #[test]
    fn an_empty_store_is_a_valid_state() {
        let (app, _dir) = app_with(vec![], vec![]);
        assert_eq!(app.entry_count(), 0);
        assert!(app.selected_entry().is_none());
        assert!(app.rows().is_empty());
        // and it does not panic when asked to move or run
        app_handle(&mut { app }, KeyCode::Char('j'));
    }

    #[test]
    fn arrows_walk_the_list_and_stop_at_the_ends() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('j'));
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_position(), 2);
        for _ in 0..5 {
            app_handle(&mut app, KeyCode::Down);
        }
        assert_eq!(app.selected_position(), 2);
        for _ in 0..10 {
            app_handle(&mut app, KeyCode::Up);
        }
        assert_eq!(app.selected_position(), 0);
    }

    #[test]
    fn filtering_narrows_the_list_and_renumbers_the_selection() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('/'));
        for c in "health".chars() {
            app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert!(app.is_filtering());
        assert_eq!(app.filter(), "health");
        assert_eq!(app.selected_count(), 1);
        assert!(app.selected_ref().unwrap().contains("health"));

        // typing something impossible cannot leave a stale selection behind
        app_handle(&mut app, KeyCode::Backspace);
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(app.selected_count(), 0);
        assert!(app.selected_entry().is_none());

        app_handle(&mut app, KeyCode::Esc); // clear
        assert_eq!(app.filter(), "");
        app_handle(&mut app, KeyCode::Esc); // leave filter mode
        assert!(!app.is_filtering());
        assert_eq!(app.selected_count(), 3);
    }

    #[test]
    fn rows_group_by_collection_and_mark_the_selection() {
        let (app, _dir) = app_with(collections(), vec![]);
        let rows = app.rows();
        let headers: Vec<&Row> = rows.iter().filter(|r| r.header).collect();
        assert_eq!(headers.len(), 2, "one per collection");
        assert_eq!(rows.iter().filter(|r| !r.header).count(), 3);
        assert_eq!(rows.iter().filter(|r| r.selected).count(), 1);
    }

    #[test]
    fn collections_can_collapse_and_expand_in_the_sidebar() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.selected_count(), 3);
        // Collapse `demo` (which has 2 requests).
        app_handle(&mut app, KeyCode::Char('h'));
        assert_eq!(app.selected_count(), 2); // collapsed `demo` + `other/health`
        assert!(app.selected_entry().is_none());
        assert!(app.rows()[0].selected);
        assert_eq!(
            app.rows()[0].kind,
            RowKind::Collection {
                collapsed: true,
                count: 2
            }
        );

        // Expand back with Enter or l.
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_count(), 3);
        assert_eq!(app.selected_entry().unwrap().request.name, "list users");
    }

    #[test]
    fn j_and_k_move_the_list_or_scroll_the_body_depending_on_focus() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1);
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Request);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1, "must not move the list");
        assert_eq!(app.request_scroll(), 1);

        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Response);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.scroll(), 1);
        app_handle(&mut app, KeyCode::Char('k'));
        assert_eq!(app.scroll(), 0, "never scrolls above the top");
    }

    #[test]
    fn request_and_response_tabs_switch_cleanly() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.request_tab(), RequestTab::Headers);
        app_handle(&mut app, KeyCode::Char('2'));
        assert_eq!(app.request_tab(), RequestTab::Params);
        app_handle(&mut app, KeyCode::Char('3'));
        assert_eq!(app.request_tab(), RequestTab::Body);
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.request_tab(), RequestTab::Resolved);
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.request_tab(), RequestTab::Body);

        assert_eq!(app.response_tab(), ResponseTab::Body);
        app_handle(&mut app, KeyCode::Char('H'));
        assert_eq!(app.response_tab(), ResponseTab::Headers);
    }

    #[test]
    fn environment_cycles_including_no_variables() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![
                ("dev", &[("base_url", "https://dev.test")]),
                ("prod", &[("base_url", "https://prod.test")]),
            ],
        );
        assert_eq!(app.env_name(), None);
        assert_eq!(app.variable_count(), 0);

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), Some("dev"));
        assert_eq!(app.variable_count(), 1);

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), Some("prod"));

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), None, "cycles back to no variables");
    }

    #[test]
    fn environment_picker_modal_selects_and_toggles_secrets() {
        let root = std::env::temp_dir().join(format!("yap-ui-ws-env-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}, "prod": {"host": "https://prod.test"}}"#,
        )
        .unwrap();
        fs::write(
            root.join(PRIVATE_ENV_FILE),
            r#"{"dev": {"token": "s3cret"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("users/users.http"),
            "### List users\nGET {{host}}/users\nAuthorization: Bearer {{token}}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        assert_eq!(app.env_name(), None);

        app_handle(&mut app, KeyCode::Char('E'));
        assert!(app.env_picker_open());
        // Cursor starts at 0 = (none); move down once to "dev".
        app_handle(&mut app, KeyCode::Down);
        assert!(!app.env_picker_reveal_secrets());
        app_handle(&mut app, KeyCode::Char('s'));
        assert!(app.env_picker_reveal_secrets());
        let preview = app.env_picker_preview();
        assert!(preview.iter().any(|e| e.key == "token" && e.secret));

        app_handle(&mut app, KeyCode::Enter);
        assert!(!app.env_picker_open());
        assert_eq!(app.env_name(), Some("dev"));
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://dev.test/users");
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer s3cret")
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_prepared_view_shows_the_resolved_request_or_why_it_cannot_be_sent() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.view(), RequestView::Prepared);
        // {{base_url}} has no value yet, so the prepared view reports the hole
        let error = app.prepared().unwrap().as_ref().unwrap_err();
        assert!(error.contains("base_url"), "{error}");

        // ... and picking an environment makes it resolvable
        app_handle(&mut app, KeyCode::Char('e'));
        // no environments stored: cycling says so instead of switching
        assert!(app.message().unwrap().contains("no environments"));

        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app_handle(&mut app, KeyCode::Char('e'));
        app_handle(&mut app, KeyCode::Char('p'));
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://dev.test/users");
    }

    #[test]
    fn running_prepares_the_selected_request_and_clears_the_flag() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app_handle(&mut app, KeyCode::Char('e'));
        app_handle(&mut app, KeyCode::Char('r'));
        let (prepared, source) = app.take_run_request().expect("a request to send");
        assert_eq!(prepared.url, "https://dev.test/users");
        assert!(source.contains("demo/list users"));
        assert!(app.take_run_request().is_none(), "one run per keypress");

        // a request that cannot be resolved reports the reason instead of running
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('r'));
        assert!(app.take_run_request().is_none());
        assert!(app.message().unwrap().contains("base_url"));
    }

    #[test]
    fn responses_are_kept_and_big_bodies_are_windowed() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 12,
            size_bytes: (BODY_VIEW_CAP * 3) as u64,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: "x".repeat(BODY_VIEW_CAP * 3),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        assert!(app.pending());
        app.advance_spinner();
        app.finish_request(record);
        assert!(!app.pending());
        let stored = app.response().unwrap();
        assert!(stored.body.len() <= BODY_VIEW_CAP);
        assert!(app.message().unwrap().contains("use `yap run"));

        app_handle(&mut app, KeyCode::Char('c'));
        assert!(app.response().is_none());
    }

    #[test]
    fn a_failed_request_leaves_a_message_not_a_panic() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.start_request();
        app.fail_request("request failed: connection refused");
        assert!(!app.pending());
        assert_eq!(app.message(), Some("request failed: connection refused"));
    }

    #[test]
    fn q_quits_and_help_is_a_toggle() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert!(!app.show_help());
        app_handle(&mut app, KeyCode::Char('?'));
        assert!(app.show_help());
        app_handle(&mut app, KeyCode::Char('q'));
        assert!(app.quit);
    }
}
