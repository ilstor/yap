//! Application state and key handling for the Postman-style TUI — no drawing here.

mod add_dialog;
mod edit_keys;
mod editing;
mod execution;
mod hit_map;
mod keys;
mod modals;
mod mouse;
mod mouse_cursor;
mod panes;
mod persistence;
mod tree_nav;
mod types;
mod workspace_ops;

#[cfg(test)]
mod tests;

pub(crate) use hit_map::compute_scrollbar_hit;
#[allow(unused_imports)]
pub use hit_map::{
    AddModalHitMap, CollapsibleHit, DEFAULT_REQUEST_SPLIT_RATIO, EnvModalHitMap, HitMap,
    MIN_PANE_HEIGHT, MethodModalHitMap, MouseCursor, ScrollbarHit, ScrollbarTarget,
    ThemeModalHitMap, compute_split_heights,
};
pub(crate) use types::{
    CachedResponseBody, clamp_editor_scroll, format_response_body, line_number_gutter_width,
};
pub(super) use types::METHODS;
#[allow(unused_imports)]
pub use types::{
    AddKind, AddStep, BODY_VIEW_CAP, EditMode, Entry, Pane, RequestTab, RequestView, ResponseTab,
    Row, RowKind, RunJob, TextTarget,
};

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use super::clipboard::{Clipboard, SystemClipboard};
use super::theme::Theme;
use crate::engine::PreparedRequest;
use crate::http_file::EnvEntry;
use crate::model::{Environment, ResponseRecord};
use crate::script::ScriptOutcome;
use crate::store::Store;
use crate::workspace::{TargetIndex, Workspace};

use hit_map::ScrollbarDrag;
use types::{NavItem, Source};
use workspace_ops::collect_workspace_dirs;

pub struct App {
    source: Source,
    entries: Vec<Entry>,
    /// Collections that have >1 `.http` file (used to decide when to show file dividers).
    multi_file_collections: HashSet<String>,

    env_names: Vec<String>,
    env_index: Option<usize>,
    env: Environment,
    env_entries: Vec<EnvEntry>,
    /// Effective environment for the currently selected request (env + shared `@var`s + current file `@var`s + session globals).
    resolved_env: Environment,
    /// TUI session-only runtime globals shared across all `.http` files (`client.global`).
    session_globals: BTreeMap<String, String>,

    env_picker_open: bool,
    /// 0 = `(none)`, 1..=N = `env_names[i - 1]`.
    env_picker_cursor: usize,
    env_picker_reveal_secrets: bool,

    theme_picker_open: bool,
    theme_picker_cursor: usize,
    theme_picker_previous: Theme,

    method_picker_open: bool,
    method_picker_cursor: usize,

    add_dialog: Option<AddStep>,
    /// All known directory / collection paths (including newly created empty folders).
    known_dirs: Vec<String>,

    current_dir: String,
    sidebar_collapsed: bool,
    filter: String,
    filtering: bool,
    nav_items: Vec<NavItem>,
    selected: usize,

    focus: Pane,
    request_tab: RequestTab,
    last_stored_tab: RequestTab,
    request_scroll: u16,
    request_max_scroll: Option<u16>,
    request_follow_cursor: bool,
    header_cursor: usize,
    prepared: Option<Result<PreparedRequest, String>>,

    dirty: HashSet<usize>,
    last_edit_at: Option<Instant>,
    edit: EditMode,
    body_editor_height: usize,
    body_editor_text_width: usize,
    body_editor_follow_cursor: bool,
    clipboard: Box<dyn Clipboard>,
    scrollbar_drag: Option<ScrollbarDrag>,
    dragging_body_selection: bool,
    editor_requested: bool,
    mouse_capture: bool,
    last_mouse_pos: Option<(u16, u16)>,

    response: Option<ResponseRecord>,
    cached_response_body: Option<CachedResponseBody>,
    collapsed_json: HashSet<Vec<usize>>,
    script_outcome: Option<ScriptOutcome>,
    response_tab: ResponseTab,
    pending: bool,
    spinner: usize,
    response_scroll: u16,
    response_max_scroll: Option<u16>,

    message: Option<String>,
    run_requested: bool,
    show_help: bool,
    theme: Theme,
    request_split_ratio: f32,
    dragging_separator: bool,

    pub quit: bool,
}

impl App {
    /// Load from the legacy JSON [`Store`].
    pub fn load(store: &Store, env: Option<&str>) -> anyhow::Result<App> {
        let mut entries = Vec::new();
        let mut known_dirs = Vec::new();
        for collection in store.list_collections()? {
            known_dirs.push(collection.name.clone());
            for mut request in collection.requests {
                Entry::inline_query_into_url(&mut request);
                entries.push(Entry {
                    collection: collection.name.clone(),
                    file: None,
                    file_path: None,
                    request,
                    workspace_target: None,
                    body_file: None,
                    pre_scripts: Vec::new(),
                    post_scripts: Vec::new(),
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
            known_dirs,
            env_names,
            env,
        )
    }

    /// Load from a JetBrains `.http` [`Workspace`], representing folders as
    /// collections and `http-client*.env.json` as switchable environments.
    pub fn load_workspace(workspace: Workspace, env: Option<&str>) -> anyhow::Result<App> {
        let (entries, multi_file_collections, known_dirs, env_names) =
            Self::extract_workspace(&workspace)?;
        Self::from_loaded(
            Source::Workspace(workspace),
            entries,
            multi_file_collections,
            known_dirs,
            env_names,
            env,
        )
    }

    fn extract_workspace(
        workspace: &Workspace,
    ) -> anyhow::Result<(Vec<Entry>, HashSet<String>, Vec<String>, Vec<String>)> {
        let mut entries = Vec::new();
        let mut multi_file = HashSet::new();

        for (ci, col) in workspace.collections.iter().enumerate() {
            if col.files.len() > 1 {
                multi_file.insert(col.name.clone());
            }
            for (fi, file) in col.files.iter().enumerate() {
                for (ri, http_req) in file.parsed.requests.iter().enumerate() {
                    let mut request = http_req.request.clone();
                    Entry::inline_query_into_url(&mut request);
                    entries.push(Entry {
                        collection: col.name.clone(),
                        file: Some(file.name.clone()),
                        file_path: Some(file.path.clone()),
                        request,
                        workspace_target: Some(TargetIndex {
                            collection: ci,
                            file: fi,
                            request: ri,
                        }),
                        body_file: http_req.body_file.clone(),
                        pre_scripts: http_req.pre_scripts.clone(),
                        post_scripts: http_req.post_scripts.clone(),
                        script_count: http_req.pre_scripts.len() + http_req.post_scripts.len(),
                    });
                }
            }
        }

        let mut known_dirs = Vec::new();
        collect_workspace_dirs(&workspace.root, &workspace.root, &mut known_dirs);

        let env_names: Vec<String> = workspace
            .all_envs()?
            .environments
            .into_iter()
            .map(|e| e.name)
            .collect();

        Ok((entries, multi_file, known_dirs, env_names))
    }

    fn from_loaded(
        source: Source,
        entries: Vec<Entry>,
        multi_file_collections: HashSet<String>,
        known_dirs: Vec<String>,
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
            resolved_env: Environment::default(),
            session_globals: BTreeMap::new(),
            env_picker_open: false,
            env_picker_cursor: env_index.map_or(0, |i| i + 1),
            env_picker_reveal_secrets: false,
            theme_picker_open: false,
            theme_picker_cursor: 0,
            theme_picker_previous: Theme::Default,
            method_picker_open: false,
            method_picker_cursor: 0,
            add_dialog: None,
            known_dirs,
            current_dir: String::new(),
            sidebar_collapsed: false,
            filter: String::new(),
            filtering: false,
            nav_items: Vec::new(),
            selected: 0,
            focus: Pane::List,
            request_tab: RequestTab::Headers,
            last_stored_tab: RequestTab::Headers,
            request_scroll: 0,
            request_max_scroll: None,
            request_follow_cursor: true,
            header_cursor: 0,
            prepared: None,
            dirty: HashSet::new(),
            last_edit_at: None,
            edit: EditMode::None,
            body_editor_height: 0,
            body_editor_text_width: 0,
            body_editor_follow_cursor: true,
            clipboard: Box::new(SystemClipboard::new()),
            scrollbar_drag: None,
            dragging_body_selection: false,
            editor_requested: false,
            mouse_capture: true,
            last_mouse_pos: None,
            response: None,
            cached_response_body: None,
            collapsed_json: HashSet::new(),
            script_outcome: None,
            response_tab: ResponseTab::Body,
            pending: false,
            spinner: 0,
            response_scroll: 0,
            response_max_scroll: None,
            message: None,
            run_requested: false,
            show_help: false,
            theme: Theme::Default,
            request_split_ratio: DEFAULT_REQUEST_SPLIT_RATIO,
            dragging_separator: false,
            quit: false,
        };
        app.load_environment();
        app.rebuild_nav();
        Ok(app)
    }

    #[cfg(test)]
    pub fn set_clipboard(&mut self, cb: Box<dyn Clipboard>) {
        self.clipboard = cb;
    }

    /// Re-read `.http` files or JSON collections from disk while preserving
    /// the current environment selection and filter.
    pub fn reload(&mut self) {
        let current_env = self.env_name().map(str::to_string);
        let result: anyhow::Result<()> = match &self.source {
            Source::Workspace(ws) => Workspace::load(&ws.root).and_then(|fresh| {
                let (entries, multi_file, known_dirs, env_names) =
                    Self::extract_workspace(&fresh)?;
                self.source = Source::Workspace(fresh);
                self.entries = entries;
                self.multi_file_collections = multi_file;
                self.known_dirs = known_dirs;
                self.env_names = env_names;
                Ok(())
            }),
            Source::Store(store) => (|| {
                let mut entries = Vec::new();
                let mut known_dirs = Vec::new();
                for collection in store.list_collections()? {
                    known_dirs.push(collection.name.clone());
                    for request in collection.requests {
                        entries.push(Entry {
                            collection: collection.name.clone(),
                            file: None,
                            file_path: None,
                            request,
                            workspace_target: None,
                            body_file: None,
                            pre_scripts: Vec::new(),
                            post_scripts: Vec::new(),
                            script_count: 0,
                        });
                    }
                }
                let mut env_names: Vec<String> =
                    store.list_envs()?.into_iter().map(|e| e.name).collect();
                env_names.sort();
                self.entries = entries;
                self.known_dirs = known_dirs;
                self.env_names = env_names;
                Ok(())
            })(),
        };

        match result {
            Ok(()) => {
                self.dirty.clear();
                self.edit = EditMode::None;
                self.dragging_body_selection = false;
                self.header_cursor = 0;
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

}
