//! Application state and key handling for the Postman-style TUI — no drawing here.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::theme::Theme;
use crate::engine::{self, PreparedRequest};
use crate::fmt;
use crate::http_file::{BodyFile, EnvEntry, HttpEnv};
use crate::model::{Auth, Body, BodyLang, Environment, Header, RequestDef, ResponseRecord};
use crate::script::{self, ScriptOutcome};
use crate::store::{DirSettings, Store, normalize_dir_path};
use crate::workspace::{TargetIndex, Workspace};

/// The response body is shown from a window, not in full: a multi-megabyte
/// response should not be re-wrapped every frame.
pub const BODY_VIEW_CAP: usize = 256 * 1024;

/// Idle time after an edit before changes are automatically persisted to disk.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

pub(super) const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    List,
    Url,
    Request,
    Response,
}

/// Tabs in the Postman-style request panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestTab {
    Headers,
    Body,
    Pre,
    Post,
    Global,
    Resolved,
}

impl RequestTab {
    pub const ALL: [RequestTab; 6] = [
        RequestTab::Headers,
        RequestTab::Body,
        RequestTab::Pre,
        RequestTab::Post,
        RequestTab::Global,
        RequestTab::Resolved,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::Headers => Self::Body,
            Self::Body => Self::Pre,
            Self::Pre => Self::Post,
            Self::Post => Self::Global,
            Self::Global => Self::Resolved,
            Self::Resolved => Self::Headers,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Headers => Self::Resolved,
            Self::Body => Self::Headers,
            Self::Pre => Self::Body,
            Self::Post => Self::Pre,
            Self::Global => Self::Post,
            Self::Resolved => Self::Global,
        }
    }
}

/// Tabs in the response panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseTab {
    Body,
    Headers,
    Tests,
}

impl ResponseTab {
    pub fn toggle(self) -> Self {
        match self {
            Self::Body => Self::Headers,
            Self::Headers => Self::Tests,
            Self::Tests => Self::Body,
        }
    }
}

/// Whether the request pane is showing stored details or the resolved wire view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestView {
    Stored,
    Prepared,
}

/// Which multi-line text buffer is being edited in `EditMode::Body`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTarget {
    Body,
    Pre,
    Post,
    Global,
}

/// Active inline editing mode inside the TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditMode {
    None,
    Url {
        value: String,
        cursor: usize,
    },
    Kv {
        row: Option<usize>,
        value: String,
        cursor: usize,
    },
    Body {
        target: TextTarget,
        lines: Vec<String>,
        row: usize,
        col: usize,
        scroll: usize,
    },
}

/// Compute the vertical scroll offset for the multi-line editor so `row` stays
/// visible with minimal movement: only scrolling up when the cursor moves above
/// the top of the viewport, or down when it moves past the bottom.
pub(crate) fn clamp_editor_scroll(
    scroll: usize,
    row: usize,
    total_lines: usize,
    viewport_height: usize,
) -> usize {
    let h = viewport_height.max(1);
    let max_scroll = total_lines.saturating_sub(h);
    let mut s = scroll.min(max_scroll);
    if row < s {
        s = row;
    } else if row >= s + h {
        s = row + 1 - h;
    }
    s.min(max_scroll)
}

/// Width in terminal columns of the line-number gutter (`"123 │ "`), staying
/// 6 columns for up to 999 lines and growing smoothly for larger files.
pub(crate) fn line_number_gutter_width(line_count: usize) -> usize {
    let digits = line_count.max(1).ilog10() as usize + 1;
    digits.max(3) + 3
}

/// Everything the background worker needs to run global/pre scripts, prepare,
/// send the HTTP request, and run post-response scripts.
#[derive(Debug, Clone)]
pub struct RunJob {
    pub source_ref: String,
    pub request: RequestDef,
    pub render_body: bool,
    pub env: Environment,
    pub globals: BTreeMap<String, String>,
    pub base_dir: Option<PathBuf>,
    pub global_scripts: Vec<String>,
    pub pre_scripts: Vec<String>,
    pub post_scripts: Vec<String>,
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
    pub pre_scripts: Vec<String>,
    pub post_scripts: Vec<String>,
    pub script_count: usize,
}

impl Entry {
    /// Fold any structured `request.query` pairs (e.g. from multi-line `.http`
    /// continuations or legacy JSON store entries) directly into `request.url`
    /// so every query parameter is visible and editable in the URL bar.
    fn inline_query_into_url(req: &mut RequestDef) {
        if req.query.is_empty() {
            return;
        }
        let (base, frag) = match req.url.split_once('#') {
            Some((b, f)) => (b.to_string(), Some(f.to_string())),
            None => (req.url.clone(), None),
        };
        let mut url = base;
        let mut has_query = url.contains('?');
        for (k, v) in std::mem::take(&mut req.query) {
            let sep = if has_query { '&' } else { '?' };
            has_query = true;
            url.push(sep);
            url.push_str(&k);
            if !v.is_empty() {
                url.push('=');
                url.push_str(&v);
            }
        }
        if let Some(f) = frag {
            url.push('#');
            url.push_str(&f);
        }
        req.url = url;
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
    /// Parent directory entry (`..`) to navigate up one level.
    ParentDir,
    /// Subdirectory / collection entry (`users/`).
    Dir,
    /// `.http` filename header inside a directory.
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
    pub dirty: bool,
    /// Position in `nav_items` when this row is directly selectable.
    pub nav_index: Option<usize>,
}

/// What the contextual Add dialog (`Space` in Collections) can create.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKind {
    /// Append a new request/script to the currently selected `.http` file (or store collection).
    Request,
    /// Create a new `.http` file with a sample POST request in the current folder.
    HttpFile,
    /// Create a new folder in the current directory (or a new collection in the JSON store).
    Folder,
}

/// Active step inside the contextual Add dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddStep {
    Choose {
        options: Vec<AddKind>,
        cursor: usize,
    },
    Input {
        kind: AddKind,
        options: Vec<AddKind>,
        value: String,
        cursor: usize,
    },
}

/// Which pane's vertical scrollbar is being interacted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarTarget {
    RequestView,
    RequestEdit,
    ResponseView,
}

/// Geometry and scroll bounds of a rendered vertical scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollbarHit {
    pub track: Rect,
    pub thumb_start: u16,
    pub thumb_len: u16,
    pub max_scroll: usize,
}

/// Active mouse drag state for a vertical scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScrollbarDrag {
    target: ScrollbarTarget,
    track: Rect,
    thumb_len: u16,
    max_scroll: usize,
    grab_offset: u16,
}

/// Compute scrollbar geometry for `track`, returning `None` when content fits
/// within `viewport_height` (`max_scroll == 0`) or `track` is empty.
pub(crate) fn compute_scrollbar_hit(
    track: Rect,
    scroll: usize,
    total_lines: usize,
    viewport_height: usize,
) -> Option<ScrollbarHit> {
    let h = viewport_height.max(1);
    let max_scroll = total_lines.saturating_sub(h);
    if max_scroll == 0 || track.height == 0 || track.width == 0 {
        return None;
    }
    let track_h = track.height as usize;
    let max_thumb = track_h.saturating_sub(usize::from(track_h >= 2));
    let thumb_len = ((h * track_h) / total_lines).max(1).min(max_thumb.max(1));
    let travel = track_h.saturating_sub(thumb_len);
    let clamped_scroll = scroll.min(max_scroll);
    let thumb_start = if travel == 0 {
        0
    } else {
        (clamped_scroll * travel + max_scroll / 2) / max_scroll
    };
    Some(ScrollbarHit {
        track,
        thumb_start: thumb_start as u16,
        thumb_len: thumb_len as u16,
        max_scroll,
    })
}

pub const DEFAULT_REQUEST_SPLIT_RATIO: f32 = 0.42;
pub const MIN_PANE_HEIGHT: u16 = 4;

/// Compute `(request_height, separator_height, response_height)` for a vertical
/// split container of `total_height` rows given `ratio` in `[0.0, 1.0]`.
pub fn compute_split_heights(total_height: u16, ratio: f32) -> (u16, u16, u16) {
    if total_height == 0 {
        return (0, 0, 0);
    }
    if total_height == 1 {
        return (1, 0, 0);
    }
    if total_height == 2 {
        return (1, 0, 1);
    }

    let avail = total_height - 1;
    let min_each = if avail >= MIN_PANE_HEIGHT * 2 {
        MIN_PANE_HEIGHT
    } else {
        (avail / 2).max(1)
    };
    let max_req = avail - min_each;
    let clamped_ratio = ratio.clamp(0.0, 1.0);
    let desired = (avail as f32 * clamped_ratio).round() as u16;
    let req_h = desired.clamp(min_each, max_req);
    let resp_h = avail - req_h;
    (req_h, 1, resp_h)
}

/// Clickable screen regions recorded during the most recent frame draw so
/// [`App::handle_mouse`] can hit-test without knowing layout geometry.
#[derive(Debug, Clone, Default)]
pub struct HitMap {
    pub sidebar_toggle: Rect,
    pub theme_badge: Rect,
    pub env_badge: Rect,
    pub list_area: Rect,
    pub list_inner: Rect,
    pub list_scroll_offset: usize,
    pub url_area: Rect,
    pub url_edit_text: Rect,
    pub method_badge: Rect,
    pub save_button: Rect,
    pub send_button: Rect,
    pub request_area: Rect,
    pub request_inner: Rect,
    pub request_scroll_offset: usize,
    pub request_max_scroll: u16,
    pub request_scrollbar: Option<ScrollbarHit>,
    pub kv_edit_text: Rect,
    pub body_editor_inner: Rect,
    pub body_editor_scroll: usize,
    pub body_editor_scrollbar: Option<ScrollbarHit>,
    pub request_tabs: Vec<(Rect, RequestTab)>,
    pub split_container: Rect,
    pub pane_separator: Rect,
    pub response_area: Rect,
    pub response_max_scroll: u16,
    pub response_scrollbar: Option<ScrollbarHit>,
    pub response_tabs: Vec<(Rect, ResponseTab)>,
    pub response_collapsible: Vec<CollapsibleHit>,
    pub env_modal: Option<EnvModalHitMap>,
    pub theme_modal: Option<ThemeModalHitMap>,
    pub method_modal: Option<MethodModalHitMap>,
    pub add_modal: Option<AddModalHitMap>,
}

/// A clickable collapse gutter in the response Body pane: `start`/`height`
/// are wrapped-row offsets into the response content, before scrolling.
#[derive(Debug, Clone)]
pub struct CollapsibleHit {
    pub start: usize,
    pub height: usize,
    pub path: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct AddModalHitMap {
    pub popup: Rect,
    pub options_inner: Rect,
    pub confirm_button: Rect,
    pub cancel_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct MethodModalHitMap {
    pub popup: Rect,
    pub methods_inner: Rect,
    pub apply_button: Rect,
    pub close_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct ThemeModalHitMap {
    pub popup: Rect,
    pub themes_inner: Rect,
    pub apply_button: Rect,
    pub close_button: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct EnvModalHitMap {
    pub popup: Rect,
    pub envs_inner: Rect,
    pub apply_button: Rect,
    pub secrets_button: Rect,
    pub close_button: Rect,
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

/// OS mouse pointer shape emitted via OSC 22 based on what is under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseCursor {
    #[default]
    Default,
    Text,
    Pointer,
    NsResize,
}

impl MouseCursor {
    /// Standard OSC 22 escape sequence using W3C CSS cursor names and ST (`ESC \`).
    pub fn osc22_sequence(self) -> &'static str {
        match self {
            Self::Default => "\x1b]22;\x1b\\",
            Self::Text => "\x1b]22;text\x1b\\",
            Self::Pointer => "\x1b]22;pointer\x1b\\",
            Self::NsResize => "\x1b]22;ns-resize\x1b\\",
        }
    }
}

/// Selectable item in the left sidebar: `..`, a directory, or a request entry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NavItem {
    ParentDir,
    Dir(String),
    Request(usize),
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
    body_editor_follow_cursor: bool,
    scrollbar_drag: Option<ScrollbarDrag>,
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

/// Collapsible response body computed on the worker thread so the UI draw
/// loop never parses or re-wraps large JSON payloads at 16 fps.
#[derive(Debug, Clone)]
pub(crate) struct CachedResponseBody {
    pub tree: fmt::JsonTree,
    pub rows: Vec<fmt::FlatRow>,
    pub omitted: usize,
}

/// Format a JSON response body off the UI thread into a collapsible tree.
pub(crate) fn format_response_body(record: &ResponseRecord) -> Option<CachedResponseBody> {
    if record.body_kind != crate::model::BodyKind::Text
        || record.body.trim().is_empty()
        || !fmt::looks_like_json(record)
    {
        return None;
    }

    match fmt::json_tree(record.body.as_bytes(), fmt::BudgetCfg::default()) {
        Ok(tree) => {
            let omitted = tree.omitted;
            let rows = fmt::flatten_json(&tree, &HashSet::new());
            Some(CachedResponseBody { tree, rows, omitted })
        }
        // Invalid or truncated JSON: render falls back to the raw body.
        Err(_) => None,
    }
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
            body_editor_follow_cursor: true,
            scrollbar_drag: None,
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

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub fn cycle_theme(&mut self) {
        self.theme = self.theme.next();
        self.note(&format!("theme: {}", self.theme.name()));
    }

    pub fn theme_picker_open(&self) -> bool {
        self.theme_picker_open
    }

    pub fn theme_picker_cursor(&self) -> usize {
        self.theme_picker_cursor
    }

    pub fn open_theme_picker(&mut self) {
        self.theme_picker_previous = self.theme;
        self.theme_picker_cursor = Theme::ALL
            .iter()
            .position(|&t| t == self.theme)
            .unwrap_or(0);
        self.theme_picker_open = true;
        self.message = None;
    }

    fn preview_theme_at(&mut self, index: usize) {
        self.theme_picker_cursor = index;
        if let Some(&theme) = Theme::ALL.get(index) {
            self.theme = theme;
        }
    }

    fn confirm_theme_picker(&mut self) {
        self.theme_picker_open = false;
        self.apply_theme_at(self.theme_picker_cursor);
    }

    fn cancel_theme_picker(&mut self) {
        self.theme_picker_open = false;
        self.theme = self.theme_picker_previous;
    }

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

    fn execute_add(&mut self, kind: AddKind, raw_name: &str) -> bool {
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

    fn current_workspace_disk_dir(&self) -> Option<PathBuf> {
        let Source::Workspace(ws) = &self.source else {
            return None;
        };
        if self.current_dir.is_empty() {
            return Some(ws.root.clone());
        }
        if let Some(col) = ws.collections.iter().find(|c| c.name == self.current_dir) {
            return Some(col.dir.clone());
        }
        Some(ws.root.join(&self.current_dir))
    }

    fn create_new_request(&mut self, name: &str) -> bool {
        let Some(entry) = self.selected_entry().cloned() else {
            self.note("select a request inside a file to add a new script");
            return false;
        };
        match &self.source {
            Source::Workspace(_) => {
                let Some(file_path) = entry.file_path else {
                    self.note("cannot add script: no backing .http file");
                    return false;
                };
                let existing = match fs::read_to_string(&file_path) {
                    Ok(text) => text,
                    Err(err) => {
                        self.note(&format!("could not read file: {err}"));
                        return false;
                    }
                };
                let sep = if existing.ends_with("\n\n") || existing.is_empty() {
                    ""
                } else if existing.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                let block = format!(
                    "{existing}{sep}### {name}\nPOST https://example.com\nContent-Type: application/json\n\n{{\n  \"key\": \"value\"\n}}\n"
                );
                if let Err(err) = fs::write(&file_path, block) {
                    self.note(&format!("could not write file: {err}"));
                    return false;
                }
                self.reload();
                if let Some(pos) = self.nav_items.iter().position(|item| {
                    matches!(item, NavItem::Request(i) if self.entries[*i].request.name == name
                        && self.entries[*i].file_path.as_ref() == Some(&file_path))
                }) {
                    self.selected = pos;
                    self.load_environment();
                    self.recompute_prepared();
                }
                self.note(&format!("added request `{name}`"));
                true
            }
            Source::Store(store) => {
                let col_name = entry.collection;
                let res = (|| -> anyhow::Result<()> {
                    let mut collections = store.list_collections()?;
                    let col = collections
                        .iter_mut()
                        .find(|c| c.name == col_name)
                        .ok_or_else(|| anyhow::anyhow!("collection `{col_name}` not found"))?;
                    let mut req = RequestDef::new(name, "POST", "https://example.com");
                    req.headers.push(Header {
                        name: "Content-Type".into(),
                        value: "application/json".into(),
                    });
                    req.body = Some(Body {
                        lang: BodyLang::Json,
                        content: "{\n  \"key\": \"value\"\n}".into(),
                    });
                    col.requests.push(req);
                    store.save_collection(col)?;
                    Ok(())
                })();
                match res {
                    Ok(()) => {
                        self.reload();
                        if let Some(pos) = self.nav_items.iter().position(|item| {
                            matches!(item, NavItem::Request(i) if self.entries[*i].request.name == name)
                        }) {
                            self.selected = pos;
                            self.load_environment();
                            self.recompute_prepared();
                        }
                        self.note(&format!("added request `{name}`"));
                        true
                    }
                    Err(err) => {
                        self.note(&format!("could not add request: {err}"));
                        false
                    }
                }
            }
        }
    }

    fn create_new_http_file(&mut self, name: &str) -> bool {
        let Some(dir) = self.current_workspace_disk_dir() else {
            self.note(".http files are only supported in workspace mode");
            return false;
        };
        let filename = if name.ends_with(".http") || name.ends_with(".rest") {
            name.to_string()
        } else {
            format!("{name}.http")
        };
        let path = dir.join(&filename);
        if path.exists() {
            self.note(&format!("file `{filename}` already exists"));
            return false;
        }
        let sample = "### Sample POST request\nPOST https://example.com\nContent-Type: application/json\n\n{\n  \"key\": \"value\"\n}\n";
        if let Err(err) = fs::write(&path, sample) {
            self.note(&format!("could not create `{filename}`: {err}"));
            return false;
        }
        self.reload();
        if let Some(entry_idx) = self
            .entries
            .iter()
            .position(|e| e.file_path.as_ref() == Some(&path))
        {
            let target_col = self.entries[entry_idx].collection.clone();
            if self.current_dir != target_col {
                self.current_dir = target_col;
                self.rebuild_nav();
            }
            if let Some(pos) = self
                .nav_items
                .iter()
                .position(|item| matches!(item, NavItem::Request(i) if *i == entry_idx))
            {
                self.selected = pos;
                self.load_environment();
                self.recompute_prepared();
            }
        }
        self.note(&format!("created `{filename}`"));
        true
    }

    fn create_new_folder(&mut self, name: &str) -> bool {
        match &self.source {
            Source::Workspace(_) => {
                let Some(dir) = self.current_workspace_disk_dir() else {
                    return false;
                };
                let target = dir.join(name);
                if target.exists() {
                    self.note(&format!("folder `{name}` already exists"));
                    return false;
                }
                if let Err(err) = fs::create_dir_all(&target) {
                    self.note(&format!("could not create folder `{name}`: {err}"));
                    return false;
                }
                let expected_rel = if self.current_dir.is_empty() {
                    name.to_string()
                } else {
                    format!("{}/{name}", self.current_dir)
                };
                self.reload();
                if let Some(pos) = self
                    .nav_items
                    .iter()
                    .position(|item| matches!(item, NavItem::Dir(d) if d == &expected_rel))
                {
                    self.selected = pos;
                    self.load_environment();
                    self.recompute_prepared();
                }
                self.note(&format!("created folder `{name}/`"));
                true
            }
            Source::Store(store) => {
                let col = crate::model::Collection::new(name);
                if let Err(err) = store.save_collection(&col) {
                    self.note(&format!("could not create collection `{name}`: {err}"));
                    return false;
                }
                self.reload();
                if let Some(pos) = self
                    .nav_items
                    .iter()
                    .position(|item| matches!(item, NavItem::Dir(d) if d == name))
                {
                    self.selected = pos;
                    self.load_environment();
                    self.recompute_prepared();
                }
                self.note(&format!("created collection `{name}/`"));
                true
            }
        }
    }

    pub fn duplicate_selected_request(&mut self) {
        // Only works when a request/script is selected — never on directories or `..`.
        let Some(&NavItem::Request(idx)) = self.nav_items.get(self.selected) else {
            return;
        };
        self.flush_dirty_quietly();
        let Some(entry) = self.entries.get(idx).cloned() else {
            return;
        };

        let existing_names: HashSet<String> = self
            .entries
            .iter()
            .filter(|e| e.collection == entry.collection && e.file_path == entry.file_path)
            .map(|e| e.request.name.clone())
            .collect();
        let new_name = unique_copy_name(&entry.request.name, &existing_names);

        match (&self.source, entry.workspace_target) {
            (Source::Workspace(ws), Some(ti)) => {
                let Some(file) = ws
                    .collections
                    .get(ti.collection)
                    .and_then(|c| c.files.get(ti.file))
                else {
                    return;
                };
                let Some(orig) = file.parsed.requests.get(ti.request) else {
                    return;
                };
                let file_path = file.path.clone();
                let mut copy = orig.clone();
                copy.has_separator = true;
                copy.request.id = uuid::Uuid::new_v4().to_string();
                copy.request.name = new_name.clone();
                let formatted = crate::http_file::format_request_block(&copy);

                let existing = match fs::read_to_string(&file_path) {
                    Ok(text) => text,
                    Err(err) => {
                        self.note(&format!("could not read file: {err}"));
                        return;
                    }
                };
                let sep = if existing.ends_with("\n\n") || existing.is_empty() {
                    ""
                } else if existing.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                let updated = format!("{existing}{sep}{formatted}\n");
                if let Err(err) = fs::write(&file_path, updated) {
                    self.note(&format!("could not write file: {err}"));
                    return;
                }
                self.reload();
                if let Some(pos) = self.nav_items.iter().position(|item| {
                    matches!(item, NavItem::Request(i) if self.entries[*i].request.name == new_name
                        && self.entries[*i].file_path.as_ref() == Some(&file_path))
                }) {
                    self.selected = pos;
                    self.load_environment();
                    self.recompute_prepared();
                }
                self.note(&format!("duplicated as `{new_name}`"));
            }
            (Source::Store(store), _) => {
                let col_name = entry.collection.clone();
                let orig_id = entry.request.id.clone();
                let mut dup = entry.request.clone();
                dup.id = uuid::Uuid::new_v4().to_string();
                dup.name = new_name.clone();
                let res = (|| -> anyhow::Result<()> {
                    let mut collections = store.list_collections()?;
                    let col = collections
                        .iter_mut()
                        .find(|c| c.name == col_name)
                        .ok_or_else(|| anyhow::anyhow!("collection `{col_name}` not found"))?;
                    if let Some(pos) = col.requests.iter().position(|r| r.id == orig_id) {
                        col.requests.insert(pos + 1, dup);
                    } else {
                        col.requests.push(dup);
                    }
                    store.save_collection(col)?;
                    Ok(())
                })();
                match res {
                    Ok(()) => {
                        self.reload();
                        if let Some(pos) = self.nav_items.iter().position(|item| {
                            matches!(item, NavItem::Request(i) if self.entries[*i].request.name == new_name)
                        }) {
                            self.selected = pos;
                            self.load_environment();
                            self.recompute_prepared();
                        }
                        self.note(&format!("duplicated as `{new_name}`"));
                    }
                    Err(err) => self.note(&format!("could not duplicate: {err}")),
                }
            }
            _ => {}
        }
    }

    pub fn delete_selected_request(&mut self) {
        // Only works when a request/script is selected — never on directories or `..`.
        let Some(&NavItem::Request(idx)) = self.nav_items.get(self.selected) else {
            return;
        };
        self.dirty.remove(&idx);
        self.flush_dirty_quietly();
        let Some(entry) = self.entries.get(idx).cloned() else {
            return;
        };
        let req_name = entry.request.name.clone();

        match (&self.source, entry.workspace_target) {
            (Source::Workspace(ws), Some(ti)) => {
                let Some(file) = ws
                    .collections
                    .get(ti.collection)
                    .and_then(|c| c.files.get(ti.file))
                else {
                    return;
                };
                let Some(orig) = file.parsed.requests.get(ti.request) else {
                    return;
                };
                let file_path = file.path.clone();
                let orig = orig.clone();
                let existing = match fs::read_to_string(&file_path) {
                    Ok(text) => text,
                    Err(err) => {
                        self.note(&format!("could not read file: {err}"));
                        return;
                    }
                };
                let updated = crate::http_file::remove_request_in_str(&existing, &orig);
                if let Err(err) = fs::write(&file_path, updated) {
                    self.note(&format!("could not write file: {err}"));
                    return;
                }
                self.reload();
                self.note(&format!("deleted `{req_name}`"));
            }
            (Source::Store(store), _) => {
                let col_name = entry.collection.clone();
                let req_id = entry.request.id.clone();
                let res = (|| -> anyhow::Result<()> {
                    let mut collections = store.list_collections()?;
                    let col = collections
                        .iter_mut()
                        .find(|c| c.name == col_name)
                        .ok_or_else(|| anyhow::anyhow!("collection `{col_name}` not found"))?;
                    if let Some(pos) = col
                        .requests
                        .iter()
                        .position(|r| r.id == req_id || r.name == req_name)
                    {
                        col.requests.remove(pos);
                        store.save_collection(col)?;
                    }
                    Ok(())
                })();
                match res {
                    Ok(()) => {
                        self.reload();
                        self.note(&format!("deleted `{req_name}`"));
                    }
                    Err(err) => self.note(&format!("could not delete: {err}")),
                }
            }
            _ => {}
        }
    }

    pub fn method_picker_open(&self) -> bool {
        self.method_picker_open
    }

    pub fn method_picker_cursor(&self) -> usize {
        self.method_picker_cursor
    }

    pub fn open_method_picker(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        self.method_picker_cursor = METHODS
            .iter()
            .position(|m| m.eq_ignore_ascii_case(&entry.request.method))
            .unwrap_or(0);
        self.method_picker_open = true;
        self.message = None;
    }

    fn set_method(&mut self, method: &str) {
        let Some(idx) = self.selected_entry_index() else {
            return;
        };
        if self.entries[idx].request.method != method {
            self.entries[idx].request.method = method.to_string();
            self.mark_dirty(idx);
            self.recompute_prepared();
            self.note(&format!("method: {method}"));
        }
    }

    fn apply_theme_at(&mut self, index: usize) {
        if let Some(&theme) = Theme::ALL.get(index) {
            self.theme = theme;
            self.note(&format!("theme: {}", self.theme.name()));
        }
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

    pub fn current_dir(&self) -> &str {
        &self.current_dir
    }

    pub fn has_dir(&self, dir: &str) -> bool {
        if dir.is_empty() {
            return true;
        }
        let prefix = format!("{dir}/");
        self.entries
            .iter()
            .map(|e| e.collection.as_str())
            .chain(self.known_dirs.iter().map(String::as_str))
            .any(|col| col == dir || col.starts_with(&prefix))
    }

    /// Snapshot the current UI settings to persist for the launch directory on exit.
    pub fn dir_settings(&self) -> DirSettings {
        let workspace = match &self.source {
            Source::Workspace(ws) => Some(normalize_dir_path(&ws.root)),
            Source::Store(_) => None,
        };
        let folder = if self.current_dir.is_empty() {
            None
        } else {
            Some(self.current_dir.clone())
        };
        let env = self.env_name().map(str::to_string);
        let active_theme = if self.theme_picker_open {
            self.theme_picker_previous
        } else {
            self.theme
        };
        DirSettings {
            workspace,
            folder,
            env,
            theme: Some(active_theme.name().to_string()),
        }
    }

    pub fn enter_dir(&mut self, dir: &str) {
        self.flush_dirty_quietly();
        self.current_dir = dir.to_string();
        self.rebuild_nav();
        // Land on the first directory or request below `..` when available.
        if !self.current_dir.is_empty() && self.nav_items.len() > 1 {
            self.selected = 1;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    pub fn go_up_dir(&mut self) {
        if self.current_dir.is_empty() {
            return;
        }
        self.flush_dirty_quietly();
        let prev = self.current_dir.clone();
        self.current_dir = match self.current_dir.rsplit_once('/') {
            Some((parent, _)) => parent.to_string(),
            None => String::new(),
        };
        self.rebuild_nav();
        if let Some(pos) = self
            .nav_items
            .iter()
            .position(|item| matches!(item, NavItem::Dir(d) if d == &prev))
        {
            self.selected = pos;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    fn rebuild_nav(&mut self) {
        let prev_item = self.nav_items.get(self.selected).cloned();
        let filtering = !self.filter.trim().is_empty();

        let mut nav = Vec::new();
        if filtering {
            for idx in self.matching_entry_indices() {
                nav.push(NavItem::Request(idx));
            }
        } else {
            if !self.current_dir.is_empty() {
                nav.push(NavItem::ParentDir);
            }
            let prefix = if self.current_dir.is_empty() {
                String::new()
            } else {
                format!("{}/", self.current_dir)
            };
            let mut seen_dirs: HashSet<String> = HashSet::new();
            for col in self
                .entries
                .iter()
                .map(|e| e.collection.as_str())
                .chain(self.known_dirs.iter().map(String::as_str))
            {
                if let Some(rest) = col.strip_prefix(&prefix)
                    && !rest.is_empty()
                {
                    let child = rest.split('/').next().unwrap_or(rest);
                    let full_path = if prefix.is_empty() {
                        child.to_string()
                    } else {
                        format!("{prefix}{child}")
                    };
                    if seen_dirs.insert(full_path.clone()) {
                        nav.push(NavItem::Dir(full_path));
                    }
                }
            }
            for (idx, entry) in self.entries.iter().enumerate() {
                if entry.collection == self.current_dir {
                    nav.push(NavItem::Request(idx));
                }
            }
        }

        self.nav_items = nav;
        if let Some(prev) = prev_item
            && let Some(pos) = self.nav_items.iter().position(|item| item == &prev)
        {
            self.selected = pos;
        } else if self.selected >= self.nav_items.len() {
            self.selected = self.nav_items.len().saturating_sub(1);
        } else if !self.current_dir.is_empty()
            && self.selected == 0
            && self.nav_items.len() > 1
        {
            self.selected = 1;
        }
        self.load_environment();
        self.recompute_prepared();
    }

    /// Rows in visual order: when filtering, matching requests grouped by
    /// collection; otherwise Norton-Commander-style `..`, subdirectories, and
    /// `.http` files with their expanded selectable requests.
    pub fn rows(&self) -> Vec<Row> {
        let filtering = !self.filter.trim().is_empty();
        let mut rows = Vec::new();
        let mut nav_pos = 0usize;

        if filtering {
            let matching = self.matching_entry_indices();
            let mut last_collection: Option<&str> = None;
            let mut last_file: Option<&str> = None;

            for idx in matching {
                let entry = &self.entries[idx];
                let col = entry.collection.as_str();
                if Some(col) != last_collection {
                    rows.push(Row {
                        kind: RowKind::Dir,
                        header: true,
                        label: entry.collection.clone(),
                        method: String::new(),
                        selected: false,
                        has_scripts: false,
                        dirty: false,
                        nav_index: None,
                    });
                    last_collection = Some(col);
                    last_file = None;
                }
                if let Some(file_name) = entry.file.as_deref()
                    && Some(file_name) != last_file
                {
                    rows.push(Row {
                        kind: RowKind::File,
                        header: true,
                        label: file_name.to_string(),
                        method: String::new(),
                        selected: false,
                        has_scripts: false,
                        dirty: false,
                        nav_index: None,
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
                    dirty: self.dirty.contains(&idx),
                    nav_index: Some(nav_pos),
                });
                nav_pos += 1;
            }
            return rows;
        }

        if !self.current_dir.is_empty() {
            rows.push(Row {
                kind: RowKind::ParentDir,
                header: true,
                label: "..".to_string(),
                method: String::new(),
                selected: nav_pos == self.selected,
                has_scripts: false,
                dirty: false,
                nav_index: Some(nav_pos),
            });
            nav_pos += 1;
        }

        let prefix = if self.current_dir.is_empty() {
            String::new()
        } else {
            format!("{}/", self.current_dir)
        };
        let mut seen_dirs: HashSet<String> = HashSet::new();
        for col in self
            .entries
            .iter()
            .map(|e| e.collection.as_str())
            .chain(self.known_dirs.iter().map(String::as_str))
        {
            if let Some(rest) = col.strip_prefix(&prefix)
                && !rest.is_empty()
            {
                let child = rest.split('/').next().unwrap_or(rest);
                let full_path = if prefix.is_empty() {
                    child.to_string()
                } else {
                    format!("{prefix}{child}")
                };
                if seen_dirs.insert(full_path) {
                    rows.push(Row {
                        kind: RowKind::Dir,
                        header: true,
                        label: child.to_string(),
                        method: String::new(),
                        selected: nav_pos == self.selected,
                        has_scripts: false,
                        dirty: false,
                        nav_index: Some(nav_pos),
                    });
                    nav_pos += 1;
                }
            }
        }

        let mut last_file: Option<&str> = None;
        for (idx, entry) in self.entries.iter().enumerate() {
            if entry.collection != self.current_dir {
                continue;
            }
            if let Some(file_name) = entry.file.as_deref()
                && Some(file_name) != last_file
            {
                rows.push(Row {
                    kind: RowKind::File,
                    header: true,
                    label: file_name.to_string(),
                    method: String::new(),
                    selected: false,
                    has_scripts: false,
                    dirty: false,
                    nav_index: None,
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
                dirty: self.dirty.contains(&idx),
                nav_index: Some(nav_pos),
            });
            nav_pos += 1;
        }

        rows
    }

    fn selected_entry_index(&self) -> Option<usize> {
        match self.nav_items.get(self.selected) {
            Some(NavItem::Request(index)) if *index < self.entries.len() => Some(*index),
            _ => None,
        }
    }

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

    fn update_split_from_row(&mut self, row: u16, split_container: Rect) {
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

    fn select_nav_index(&mut self, next: usize) {
        if next < self.nav_items.len() && next != self.selected {
            self.flush_dirty_quietly();
            self.selected = next;
            self.request_scroll = 0;
            self.response_scroll = 0;
            self.header_cursor = 0;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    fn click_list_row(&mut self, visual_row: usize) {
        let rows = self.rows();
        let Some(row) = rows.get(visual_row) else {
            return;
        };
        let Some(nav_idx) = row.nav_index else {
            return;
        };
        match self.nav_items.get(nav_idx).cloned() {
            Some(NavItem::ParentDir) => self.go_up_dir(),
            Some(NavItem::Dir(path)) => self.enter_dir(&path),
            Some(NavItem::Request(_)) => self.select_nav_index(nav_idx),
            None => {}
        }
    }

    fn move_selection(&mut self, delta: isize) {
        if self.nav_items.is_empty() {
            return;
        }
        let count = self.nav_items.len() as isize;
        let next = (self.selected as isize + delta).clamp(0, count - 1);
        if next as usize != self.selected {
            self.flush_dirty_quietly();
            self.selected = next as usize;
            self.request_scroll = 0;
            self.response_scroll = 0;
            self.header_cursor = 0;
            self.load_environment();
            self.recompute_prepared();
        }
    }

    fn activate_selected_list_item(&mut self) -> bool {
        match self.nav_items.get(self.selected).cloned() {
            Some(NavItem::ParentDir) => {
                self.go_up_dir();
                true
            }
            Some(NavItem::Dir(path)) => {
                self.enter_dir(&path);
                true
            }
            _ => false,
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

    fn resolve_env_for_entry(&self, entry: &Entry) -> Environment {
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

    fn prepare_entry(&self, entry: &Entry) -> Result<PreparedRequest, String> {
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

    fn recompute_prepared(&mut self) {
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

    fn next_focus(&mut self) {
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

    fn prev_focus(&mut self) {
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

    /// Record the last rendered body-editor viewport scroll and height so
    /// keyboard navigation keeps the viewport stable until the cursor hits the
    /// top or bottom edge.
    pub fn sync_body_editor_viewport(&mut self, scroll: usize, height: usize) {
        if height > 0 {
            self.body_editor_height = height;
            if let EditMode::Body {
                scroll: ed_scroll, ..
            } = &mut self.edit
            {
                *ed_scroll = scroll;
            }
        }
    }

    fn scroll_focused(&mut self, delta: isize) {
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

    fn navigate_request_pane(&mut self, delta: isize) {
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

    // ---- editing & saving --------------------------------------------------

    fn cycle_method(&mut self) {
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

    fn start_url_edit(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let value = entry.request.url.clone();
        let cursor = value.chars().count();
        self.edit = EditMode::Url { value, cursor };
        self.message = None;
    }

    fn start_add_for_current_tab(&mut self) {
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

    fn start_edit_for_current_tab(&mut self) {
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

    fn delete_selected_kv(&mut self) {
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

    fn initial_body_text(entry: &Entry) -> String {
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

    fn start_body_edit(&mut self) {
        self.start_text_edit(TextTarget::Body);
    }

    fn start_text_edit(&mut self, target: TextTarget) {
        self.start_text_edit_at(target, None);
    }

    fn start_text_edit_at(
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
        self.edit = EditMode::Body {
            target,
            lines,
            row,
            col,
            scroll,
        };
        self.message = None;
    }

    fn commit_text_edit(&mut self, target: TextTarget, content: String, note: &str) {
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

    fn commit_body_text(&mut self, content: String, note: &str) {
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

    fn mark_dirty(&mut self, idx: usize) {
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

    fn save_entry(&mut self, idx: usize, quiet: bool) -> bool {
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

    // ---- keys --------------------------------------------------------------

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('c' | 'C') => {
                    self.flush_dirty_quietly();
                    self.quit = true;
                    return;
                }
                KeyCode::Char('b' | 'B') => {
                    self.toggle_sidebar();
                    return;
                }
                KeyCode::Enter | KeyCode::Char('r' | 'R')
                    if !self.method_picker_open
                        && !self.env_picker_open
                        && !self.theme_picker_open
                        && self.add_dialog.is_none() =>
                {
                    if self.commit_active_edit_for_run() {
                        self.run_requested = true;
                    }
                    return;
                }
                _ => {}
            }
        }
        if self.add_dialog.is_some() {
            self.handle_add_dialog_key(code, modifiers);
            return;
        }
        if self.method_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_method_picker_key(code);
            }
            return;
        }
        if !matches!(self.edit, EditMode::None) {
            self.handle_edit_key(code, modifiers);
            return;
        }
        if self.env_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_env_picker_key(code);
            }
            return;
        }
        if self.theme_picker_open {
            if !has_non_text_modifier(modifiers) {
                self.handle_theme_picker_key(code);
            }
            return;
        }
        if self.filtering {
            self.handle_filter_key(code, modifiers);
            return;
        }
        self.message = None;

        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('s' | 'S') => self.save_selected(),
                KeyCode::Char('d' | 'D') => self.duplicate_selected_request(),
                KeyCode::Char('e' | 'E') if self.selected_entry_index().is_some() => {
                    self.editor_requested = true;
                }
                _ => {}
            }
            return;
        }
        if has_non_text_modifier(modifiers) {
            return;
        }

        match code {
            KeyCode::Char('q') | KeyCode::Esc => {
                self.flush_dirty_quietly();
                self.quit = true;
            }
            KeyCode::Tab => self.next_focus(),
            KeyCode::BackTab => self.prev_focus(),
            KeyCode::Char('\\') => self.toggle_sidebar(),

            // Navigation / scrolling depend on focused pane.
            KeyCode::Char('j') | KeyCode::Down if self.focus == Pane::List => {
                self.move_selection(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.focus == Pane::List => self.move_selection(-1),
            KeyCode::Char('j') | KeyCode::Down if self.focus == Pane::Request => {
                self.navigate_request_pane(1)
            }
            KeyCode::Char('k') | KeyCode::Up if self.focus == Pane::Request => {
                self.navigate_request_pane(-1)
            }
            KeyCode::Up | KeyCode::Down if self.focus == Pane::Url => self.open_method_picker(),
            KeyCode::Char('j') | KeyCode::Down => self.scroll_focused(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_focused(-1),
            KeyCode::PageDown => self.scroll_focused(10),
            KeyCode::PageUp => self.scroll_focused(-10),

            // Navigate directories in List; switch tabs in Request/Response.
            KeyCode::Char('h') | KeyCode::Left => match self.focus {
                Pane::List => self.go_up_dir(),
                Pane::Url => {}
                Pane::Request => self.set_request_tab(self.request_tab.prev()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Backspace if self.focus == Pane::List => self.go_up_dir(),
            KeyCode::Char('l') | KeyCode::Right => match self.focus {
                Pane::List => {
                    self.activate_selected_list_item();
                }
                Pane::Url => {}
                Pane::Request => self.set_request_tab(self.request_tab.next()),
                Pane::Response => self.toggle_response_tab(),
            },
            KeyCode::Char(' ') if self.focus == Pane::List => {
                self.open_add_dialog();
            }

            // Direct Postman request tabs (1–6) and [ / ] tab cycling.
            KeyCode::Char('1') => self.set_request_tab(RequestTab::Headers),
            KeyCode::Char('2') => self.set_request_tab(RequestTab::Body),
            KeyCode::Char('3') => self.set_request_tab(RequestTab::Pre),
            KeyCode::Char('4') => self.set_request_tab(RequestTab::Post),
            KeyCode::Char('5') => self.set_request_tab(RequestTab::Global),
            KeyCode::Char('6') => self.set_request_tab(RequestTab::Resolved),
            KeyCode::Char('[') => self.set_request_tab(self.request_tab.prev()),
            KeyCode::Char(']') => self.set_request_tab(self.request_tab.next()),
            KeyCode::Char('p') => self.toggle_view(),
            KeyCode::Char('H') => self.toggle_response_tab(),

            // Interactive editing keys.
            KeyCode::Char('m') => self.cycle_method(),
            KeyCode::Char('u') => self.start_url_edit(),
            KeyCode::Char('a') => self.start_add_for_current_tab(),
            KeyCode::Char('i') => self.start_edit_for_current_tab(),
            KeyCode::Char('d') => self.delete_selected_kv(),
            KeyCode::Delete => {
                if self.focus == Pane::List {
                    self.delete_selected_request();
                } else {
                    self.delete_selected_kv();
                }
            }
            KeyCode::Char('b') => self.start_body_edit(),

            // Enter opens directory in List, or jumps to URL pane for editing on a request;
            // Ctrl+Enter sends from any pane.
            KeyCode::Enter => {
                if self.focus == Pane::List {
                    if !self.activate_selected_list_item() && self.selected_entry_index().is_some()
                    {
                        self.focus = Pane::Url;
                        self.start_url_edit();
                    }
                } else if self.focus == Pane::Url {
                    self.start_url_edit();
                } else if self.focus == Pane::Request && self.request_tab != RequestTab::Resolved {
                    self.start_edit_for_current_tab();
                } else if self.selected_entry_index().is_some() {
                    self.set_request_tab(RequestTab::Body);
                    self.start_body_edit();
                }
            }
            KeyCode::Char('R') => self.reload(),

            // Environments: `e` cycles quickly, `E` opens switcher & variable inspector.
            KeyCode::Char('e') => self.cycle_environment(),
            KeyCode::Char('E') => self.open_env_picker(),
            KeyCode::Char('T') => self.cycle_theme(),

            KeyCode::Char('c') => self.clear_response(),
            KeyCode::Char('M') => {
                self.mouse_capture = !self.mouse_capture;
                if self.mouse_capture {
                    self.note("mouse capture: on");
                } else {
                    self.last_mouse_pos = None;
                    self.note("mouse capture: off (terminal text selection enabled)");
                }
            }
            KeyCode::Char('?') => self.show_help = !self.show_help,
            KeyCode::Char('/') => {
                self.sidebar_collapsed = false;
                self.filtering = true;
                self.message = None;
            }
            _ => {}
        }
    }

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
                }
                return;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.scrollbar_drag = None;
                self.dragging_separator = false;
                return;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.scrollbar_drag = None;
                self.dragging_separator = false;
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
                EditMode::Body {
                    lines,
                    row: ed_row,
                    col: ed_col,
                    scroll: ed_scroll,
                    ..
                } => {
                    if rect_contains(hit.request_area, col, row) {
                        if rect_contains(hit.body_editor_inner, col, row) && !lines.is_empty() {
                            let target_row = (hit.body_editor_scroll
                                + (row - hit.body_editor_inner.y) as usize)
                                .min(lines.len() - 1);
                            let gutter = line_number_gutter_width(lines.len()) as u16;
                            let text_x = hit.body_editor_inner.x.saturating_add(gutter);
                            let target_col = col.saturating_sub(text_x) as usize;
                            *ed_row = target_row;
                            *ed_col = target_col.min(lines[target_row].chars().count());
                            *ed_scroll = hit.body_editor_scroll;
                            self.body_editor_follow_cursor = true;
                            if hit.body_editor_inner.height > 0 {
                                self.body_editor_height = hit.body_editor_inner.height as usize;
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
            if let EditMode::Body {
                target,
                lines,
                scroll,
                ..
            } = mode
            {
                self.request_scroll = scroll.min(u16::MAX as usize) as u16;
                self.commit_text_edit(target, lines.join("\n"), "body updated");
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

    fn request_row_clickable(&self, hovered_row: usize) -> bool {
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

    fn modal_env_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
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

    fn modal_theme_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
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

    fn modal_method_cursor(&self, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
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

    fn modal_add_cursor(&self, step: &AddStep, col: u16, row: u16, hit: &HitMap) -> MouseCursor {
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

    fn handle_scrollbar_mouse_down(&mut self, col: u16, row: u16, hit: &HitMap) -> bool {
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

    fn start_scrollbar_drag(&mut self, target: ScrollbarTarget, sb: ScrollbarHit, row: u16) {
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

    fn update_scrollbar_drag(&mut self, row: u16) {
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

    fn apply_scrollbar_scroll(&mut self, target: ScrollbarTarget, scroll: usize) {
        match target {
            ScrollbarTarget::RequestView => {
                self.request_scroll = scroll.min(u16::MAX as usize) as u16;
                self.request_follow_cursor = false;
            }
            ScrollbarTarget::RequestEdit => {
                if let EditMode::Body {
                    scroll: ed_scroll, ..
                } = &mut self.edit
                {
                    *ed_scroll = scroll;
                }
                self.body_editor_follow_cursor = false;
            }
            ScrollbarTarget::ResponseView => {
                self.response_scroll = scroll.min(u16::MAX as usize) as u16;
            }
        }
    }

    fn handle_mouse_scroll(&mut self, col: u16, row: u16, dir: isize, hit: &HitMap) {
        if rect_contains(hit.request_area, col, row)
            && let EditMode::Body {
                lines,
                row: ed_row,
                col: ed_col,
                scroll: ed_scroll,
                ..
            } = &mut self.edit
        {
            if !lines.is_empty() {
                let height = (hit.body_editor_inner.height as usize)
                    .max(self.body_editor_height)
                    .max(1);
                if hit.body_editor_inner.height > 0 {
                    self.body_editor_height = hit.body_editor_inner.height as usize;
                }
                let max_scroll = lines.len().saturating_sub(height);
                let cur_scroll = hit.body_editor_scroll.min(max_scroll);
                let next_scroll =
                    (cur_scroll as isize + dir * 3).clamp(0, max_scroll as isize) as usize;
                let scroll_delta = next_scroll as isize - cur_scroll as isize;
                let row_delta = if scroll_delta != 0 { scroll_delta } else { dir };
                *ed_row = (*ed_row as isize + row_delta).clamp(0, (lines.len() - 1) as isize)
                    as usize;
                *ed_col = (*ed_col).min(lines[*ed_row].chars().count());
                *ed_scroll = clamp_editor_scroll(next_scroll, *ed_row, lines.len(), height);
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

    fn commit_active_edit_for_run(&mut self) -> bool {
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
            EditMode::Body {
                target,
                lines,
                scroll,
                ..
            } => {
                self.request_scroll = scroll.min(u16::MAX as usize) as u16;
                self.commit_text_edit(target, lines.join("\n"), "body updated");
                true
            }
        }
    }

    fn handle_edit_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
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
            EditMode::Body {
                target,
                lines,
                row,
                col,
                scroll,
            } => {
                let target = *target;
                if matches!(code, KeyCode::Char('s' | 'S'))
                    && modifiers.contains(KeyModifiers::CONTROL)
                {
                    let content = lines.join("\n");
                    self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                    self.commit_text_edit(target, content, "body updated");
                    if target != TextTarget::Global {
                        self.save_selected();
                    }
                    return;
                }
                if has_non_text_modifier(modifiers)
                    && !matches!(code, KeyCode::PageUp | KeyCode::PageDown)
                {
                    self.edit = mode;
                    return;
                }
                match code {
                    KeyCode::Esc => {
                        let content = lines.join("\n");
                        self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                        self.commit_text_edit(target, content, "body updated");
                        return;
                    }
                    KeyCode::Enter => {
                        let (left, right) = split_at_char(&lines[*row], *col);
                        let tail = right.to_string();
                        lines[*row] = left.to_string();
                        *row += 1;
                        lines.insert(*row, tail);
                        *col = 0;
                    }
                    KeyCode::Backspace => {
                        if *col > 0 {
                            *col -= 1;
                            remove_char_at(&mut lines[*row], *col);
                        } else if *row > 0 {
                            let current = lines.remove(*row);
                            *row -= 1;
                            *col = lines[*row].chars().count();
                            lines[*row].push_str(&current);
                        }
                    }
                    KeyCode::Delete => {
                        let len = lines[*row].chars().count();
                        if *col < len {
                            remove_char_at(&mut lines[*row], *col);
                        } else if *row + 1 < lines.len() {
                            let next = lines.remove(*row + 1);
                            lines[*row].push_str(&next);
                        }
                    }
                    KeyCode::Left => {
                        if *col > 0 {
                            *col -= 1;
                        } else if *row > 0 {
                            *row -= 1;
                            *col = lines[*row].chars().count();
                        }
                    }
                    KeyCode::Right => {
                        let len = lines[*row].chars().count();
                        if *col < len {
                            *col += 1;
                        } else if *row + 1 < lines.len() {
                            *row += 1;
                            *col = 0;
                        }
                    }
                    KeyCode::Up => {
                        if *row > 0 {
                            *row -= 1;
                            *col = (*col).min(lines[*row].chars().count());
                        }
                    }
                    KeyCode::Down => {
                        if *row + 1 < lines.len() {
                            *row += 1;
                            *col = (*col).min(lines[*row].chars().count());
                        }
                    }
                    KeyCode::PageUp => {
                        let step = if self.body_editor_height > 0 {
                            self.body_editor_height.saturating_sub(1).max(1)
                        } else {
                            10
                        };
                        *row = row.saturating_sub(step);
                        *col = (*col).min(lines[*row].chars().count());
                        *scroll = scroll.saturating_sub(step);
                    }
                    KeyCode::PageDown => {
                        let step = if self.body_editor_height > 0 {
                            self.body_editor_height.saturating_sub(1).max(1)
                        } else {
                            10
                        };
                        *row = (*row + step).min(lines.len().saturating_sub(1));
                        *col = (*col).min(lines[*row].chars().count());
                        *scroll = scroll.saturating_add(step);
                    }
                    KeyCode::Home => *col = 0,
                    KeyCode::End => *col = lines[*row].chars().count(),
                    KeyCode::Tab | KeyCode::BackTab => {
                        let content = lines.join("\n");
                        self.request_scroll = (*scroll).min(u16::MAX as usize) as u16;
                        self.commit_text_edit(target, content, "body updated");
                        if code == KeyCode::Tab {
                            self.next_focus();
                        } else {
                            self.prev_focus();
                        }
                        return;
                    }
                    KeyCode::Char(ch) if !has_non_text_modifier(modifiers) => {
                        insert_char_at(&mut lines[*row], *col, ch);
                        *col += 1;
                    }
                    _ => {}
                }
                if self.body_editor_height > 0 {
                    *scroll =
                        clamp_editor_scroll(*scroll, *row, lines.len(), self.body_editor_height);
                }
                self.body_editor_follow_cursor = true;
                self.edit = mode;
            }
        }
    }

    fn commit_kv_edit(&mut self, row: Option<usize>, raw: &str) -> bool {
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

    fn handle_theme_picker_key(&mut self, code: KeyCode) {
        let total = Theme::ALL.len();
        match code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('T') => {
                self.cancel_theme_picker();
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.preview_theme_at((self.theme_picker_cursor + 1) % total);
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.preview_theme_at((self.theme_picker_cursor + total - 1) % total);
            }
            KeyCode::Enter => {
                self.confirm_theme_picker();
            }
            _ => {}
        }
    }

    fn handle_add_dialog_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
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

    fn handle_add_dialog_mouse(&mut self, event: MouseEvent, hit: &HitMap) {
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

    fn handle_method_picker_key(&mut self, code: KeyCode) {
        let total = METHODS.len();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.method_picker_open = false;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.method_picker_cursor = (self.method_picker_cursor + 1) % total;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.method_picker_cursor = (self.method_picker_cursor + total - 1) % total;
            }
            KeyCode::Enter => {
                let idx = self.method_picker_cursor;
                self.method_picker_open = false;
                if let Some(&method) = METHODS.get(idx) {
                    self.set_method(method);
                }
            }
            _ => {}
        }
    }

    fn handle_filter_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if has_non_text_modifier(modifiers) {
            return;
        }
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

fn unique_copy_name(base: &str, existing: &HashSet<String>) -> String {
    let candidate = format!("{base} (copy)");
    if !existing.contains(&candidate) {
        return candidate;
    }
    let mut n = 2usize;
    loop {
        let next = format!("{base} (copy {n})");
        if !existing.contains(&next) {
            return next;
        }
        n += 1;
    }
}

fn collect_workspace_dirs(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
    const SKIP: &[&str] = &[
        ".git",
        ".hg",
        ".svn",
        ".idea",
        ".vscode",
        "node_modules",
        "target",
        "dist",
        "build",
    ];
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| !name.starts_with('.') && !SKIP.contains(&name))
        })
        .collect();
    subdirs.sort();
    for subdir in subdirs {
        if let Ok(rel) = subdir.strip_prefix(root) {
            let rel_posix = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if !rel_posix.is_empty() {
                out.push(rel_posix);
            }
        }
        collect_workspace_dirs(root, &subdir, out);
    }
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

fn split_at_char(s: &str, char_idx: usize) -> (&str, &str) {
    let byte_idx = char_to_byte_idx(s, char_idx);
    s.split_at(byte_idx)
}

/// Modifiers that should never be treated as plain text input or bare-key
/// actions (`Ctrl`, `Super`/`Cmd`, `Meta`). `Alt` is intentionally excluded so
/// macOS/European keyboard layouts can still type symbols via `Option`.
fn has_non_text_modifier(modifiers: KeyModifiers) -> bool {
    modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER | KeyModifiers::META)
}

fn apply_single_line_key(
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
    use crate::model::Collection;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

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
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.entry_count(), 3);
        assert_eq!(app.selected_count(), 2); // `demo` and `other` at root
        assert_eq!(app.selected_position(), 0);
        app.enter_dir("demo");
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
        app.enter_dir("demo");
        // Index 0 is `..`, index 1 is `list users`, index 2 is `create user`.
        assert_eq!(app.selected_position(), 1);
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
        assert_eq!(app.selected_count(), 2); // root dirs: demo, other
    }

    #[test]
    fn rows_list_directories_at_root_and_parent_plus_requests_inside_dir() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let rows = app.rows();
        assert_eq!(rows.len(), 2, "two directories at root");
        assert!(rows.iter().all(|r| r.kind == RowKind::Dir));
        assert_eq!(rows.iter().filter(|r| r.selected).count(), 1);

        // Enter `demo` directory -> `..` at top + 2 expanded selectable requests.
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.current_dir(), "demo");
        let rows = app.rows();
        assert_eq!(rows[0].kind, RowKind::ParentDir);
        assert_eq!(rows[0].label, "..");
        assert_eq!(rows.iter().filter(|r| r.kind == RowKind::Request).count(), 2);
        assert_eq!(app.selected_entry().unwrap().request.name, "list users");

        // Go back up via `..` or `Backspace`/`h`.
        app_handle(&mut app, KeyCode::Backspace);
        assert_eq!(app.current_dir(), "");
        assert!(app.selected_entry().is_none());
        assert_eq!(app.rows()[0].label, "demo");
        assert!(app.rows()[0].selected);
    }

    #[test]
    fn j_and_k_move_the_list_or_scroll_the_body_depending_on_focus() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1);
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Url);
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
        assert_eq!(app.request_tab(), RequestTab::Body);
        app_handle(&mut app, KeyCode::Char('3'));
        assert_eq!(app.request_tab(), RequestTab::Pre);
        app_handle(&mut app, KeyCode::Char('2'));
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
        app.enter_dir("users");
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
        app.enter_dir("demo");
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
        app.enter_dir("demo");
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
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('e'));
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        let (prepared, source) = app.take_run_request().expect("a request to send");
        assert_eq!(prepared.url, "https://dev.test/users");
        assert!(source.contains("demo/list users"));
        assert!(app.take_run_request().is_none(), "one run per keypress");

        // a request that cannot be resolved reports the reason instead of running
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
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
        assert!(app.response_tree().is_none());
    }

    #[test]
    fn large_json_response_over_body_view_cap_is_cached_and_collapse_note_survives_scripts() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let item = r#"{"id":1,"name":"alice","payload":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"},"#;
        let count = (BODY_VIEW_CAP / item.len()) + 600;
        let mut body = String::from("{\"items\":[");
        for _ in 0..count {
            body.push_str(item);
        }
        body.push_str("{\"id\":999}],\"next\":\"tail\"}");
        assert!(body.len() > BODY_VIEW_CAP);

        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 12,
            size_bytes: body.len() as u64,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body,
            final_url: "https://api.test/users".into(),
        };

        let mut outcome = ScriptOutcome::default();
        outcome.tests.push(crate::script::TestResult {
            name: "ok".into(),
            passed: true,
            message: None,
        });

        app.start_request();
        app.finish_request_with_script(record, outcome);

        let tree = app
            .response_tree()
            .expect("JSON body should produce a collapsible tree");
        let rows = fmt::flatten_json(tree, &HashSet::new());
        let joined: String = rows
            .iter()
            .map(|r| {
                r.segs
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("more items"));
        assert!(joined.contains("\"next\": \"tail\""));

        let msg = app.message().expect("note should be set");
        assert!(msg.contains("collapsed"), "{msg}");
        assert!(msg.contains("tests: 1/1 passed"), "{msg}");
    }
    #[test]
    fn clicking_the_gutter_folds_and_unfolds_a_json_section() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 3,
            size_bytes: 30,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: r#"{"meta":{"page":1},"items":[1,2,3]}"#.into(),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        app.finish_request(record);

        let tree = app.response_tree().expect("JSON body should be cached");
        // Content rows: 0 "{", 1 "meta": {, 2 "page": 1, 3 "},", 4 "items": [ …
        let rows = fmt::flatten_json(tree, &HashSet::new());
        assert_eq!(rows.len(), 10);

        // Simulate the frame's hit map: the "items" header sits at content row 4.
        let area = Rect { x: 0, y: 0, width: 40, height: 12 };
        let mut hit = HitMap {
            response_area: area,
            ..Default::default()
        };
        hit.response_collapsible.push(CollapsibleHit {
            start: 4,
            height: 1,
            path: vec![1],
        });

        let click = |row: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1, // the gutter column (area.x + 1)
            row,
            modifiers: KeyModifiers::NONE,
        };
        // Content row = scroll(0) + (5 - border 1) = 4 → the "items" header.
        app.handle_mouse(click(5), &hit);
        assert!(app.collapsed_json().contains(&vec![1usize]));
        let folded = fmt::flatten_json(app.response_tree().unwrap(), app.collapsed_json());
        assert_eq!(folded.len(), 6);

        // Clicking the gutter again unfolds it.
        app.handle_mouse(click(5), &hit);
        assert!(app.collapsed_json().is_empty());
    }

    #[test]
    fn gutter_clicks_outside_the_marker_column_do_not_fold() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 3,
            size_bytes: 30,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: r#"{"items":[1,2,3]}"#.into(),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        app.finish_request(record);

        let area = Rect { x: 0, y: 0, width: 40, height: 12 };
        let mut hit = HitMap {
            response_area: area,
            ..Default::default()
        };
        hit.response_collapsible.push(CollapsibleHit {
            start: 1,
            height: 1,
            path: vec![0],
        });
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10, // past the 2-column gutter
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(click, &hit);
        assert!(app.collapsed_json().is_empty());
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

    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
    }

    #[test]
    fn method_url_headers_params_and_body_can_be_edited_and_saved_to_http_file() {
        let root = std::env::temp_dir().join(format!("yap-ui-edit-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}}"#,
        )
        .unwrap();
        let file_path = root.join("users/crud.http");
        fs::write(
            &file_path,
            "\
@api = v1

### Get user
GET {{host}}/{{api}}/users?role=admin
Accept: application/json

### Keep intact
DELETE {{host}}/{{api}}/users/9
",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("dev")).unwrap();
        app.enter_dir("users");
        assert!(!app.selected_is_dirty());

        // 1. Cycle method GET -> POST
        app_handle(&mut app, KeyCode::Char('m'));
        assert_eq!(app.selected_entry().unwrap().request.method, "POST");
        assert!(app.selected_is_dirty());

        // 2. Edit URL inline (`u`), append `/active`, confirm with Enter
        app_handle(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        // Replace existing URL by clearing or just appending — let's press Home & edit
        // Actually cursor is at end; let's test Esc cancel first, then real edit.
        app_handle(&mut app, KeyCode::Char('X'));
        app_handle(&mut app, KeyCode::Esc);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=admin"
        );

        app_handle(&mut app, KeyCode::Char('u'));
        type_text(&mut app, "&active=1");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=admin&active=1"
        );

        // 3. Headers tab: add a header (`a`), move cursor, edit (`i`), delete (`d`)
        app_handle(&mut app, KeyCode::Char('1'));
        app_handle(&mut app, KeyCode::Char('a'));
        type_text(&mut app, "X-Trace: abc");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 2);
        assert_eq!(app.header_cursor(), 1);

        // Edit selected header (`X-Trace: abc` -> `X-Trace: xyz`)
        app_handle(&mut app, KeyCode::Char('i'));
        for _ in 0..3 {
            app_handle(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "xyz");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.headers[1].value,
            "xyz"
        );

        // Add then delete a temporary header
        app_handle(&mut app, KeyCode::Char('a'));
        type_text(&mut app, "X-Temp: drop");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 3);
        app_handle(&mut app, KeyCode::Char('d'));
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 2);

        // 4. Query params live directly in the URL: edit `?role=admin&active=1` -> `?role=owner&active=1`
        app_handle(&mut app, KeyCode::Char('u'));
        for _ in 0..14 {
            app_handle(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "owner&active=1");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=owner&active=1"
        );
        assert!(app.selected_entry().unwrap().request.query.is_empty());

        // 5. Inline multi-line Body edit (`b`), Enter creates new line, Esc commits
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        type_text(&mut app, "{");
        app_handle(&mut app, KeyCode::Enter);
        type_text(&mut app, "  \"name\": \"Ada\"");
        app_handle(&mut app, KeyCode::Enter);
        type_text(&mut app, "}");
        app_handle(&mut app, KeyCode::Esc);
        let body = app.selected_entry().unwrap().request.body.as_ref().unwrap();
        assert_eq!(body.lang, BodyLang::Json);
        assert_eq!(body.content, "{\n  \"name\": \"Ada\"\n}");

        // 6. Unsaved edits are immediately reflected in Resolved preview & run
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.method, reqwest::Method::POST);
        assert_eq!(
            prepared.url,
            "https://dev.test/v1/users?role=owner&active=1"
        );
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "X-Trace" && h.value == "xyz")
        );

        // 7. Save via Ctrl+S persists cleanly to .http file and clears dirty flag
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(!app.selected_is_dirty());
        assert!(app.message().unwrap().contains("saved to crud.http"));

        let on_disk = fs::read_to_string(&file_path).unwrap();
        assert!(on_disk.contains("@api = v1"), "{on_disk}");
        assert!(
            on_disk.contains("POST {{host}}/{{api}}/users?role=owner&active=1"),
            "{on_disk}"
        );
        assert!(on_disk.contains("X-Trace: xyz"), "{on_disk}");
        assert!(on_disk.contains("\"name\": \"Ada\""), "{on_disk}");
        assert!(on_disk.contains("### Keep intact"), "{on_disk}");
        assert!(
            on_disk.contains("DELETE {{host}}/{{api}}/users/9"),
            "{on_disk}"
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn multiline_http_query_continuations_are_inlined_into_the_url() {
        let root = std::env::temp_dir().join(format!("yap-ui-qinline-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/list.http"),
            "### List\nGET https://api.test/users\n  ?limit=10\n  &sort=name\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("users");
        let req = &app.selected_entry().unwrap().request;
        assert_eq!(req.url, "https://api.test/users?limit=10&sort=name");
        assert!(req.query.is_empty());

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn external_editor_handoff_and_legacy_store_save_work() {
        let (mut app, dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        // Select `create user`
        app_handle(&mut app, KeyCode::Char('j'));
        assert!(app.take_editor_request().is_none());

        app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        let (content, ext) = app.take_editor_request().expect("editor request queued");
        assert_eq!(content, "");
        assert_eq!(ext, "json");
        assert!(app.take_editor_request().is_none());

        app.apply_edited_body("{\"hello\":\"world\"}\n".into());
        assert!(app.selected_is_dirty());
        let body = app.selected_entry().unwrap().request.body.as_ref().unwrap();
        assert_eq!(body.lang, BodyLang::Json);
        assert_eq!(body.content, "{\"hello\":\"world\"}");

        // Pressing `t` is a no-op: TUI inline bodies stay JSON-only.
        app_handle(&mut app, KeyCode::Char('t'));
        assert_eq!(
            app.selected_entry()
                .unwrap()
                .request
                .body
                .as_ref()
                .unwrap()
                .lang,
            BodyLang::Json
        );

        // Ctrl+S persists to the legacy Store as well
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(!app.selected_is_dirty());
        let reloaded = Store::at(&dir).load_collection("demo").unwrap();
        let saved = reloaded
            .requests
            .iter()
            .find(|r| r.name == "create user")
            .unwrap();
        assert_eq!(
            saved.body.as_ref().unwrap().content,
            "{\"hello\":\"world\"}"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn autosave_flushes_on_pane_switch_selection_change_and_idle_delay() {
        let dir = std::env::temp_dir().join(format!("yap-ui-autosave-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut collection = Collection::new("demo");
        collection
            .requests
            .push(RequestDef::new("first", "GET", "https://api.test/one"));
        collection
            .requests
            .push(RequestDef::new("second", "GET", "https://api.test/two"));
        store.save_collection(&collection).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");

        // 1. Cycle method on `first`, then switch panes (`Tab` -> Url -> Request) -> auto-saved!
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Url);
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].method, "POST");

        // 2. Typing in URL while focused via Tab edits it, and Tabbing out auto-saves!
        app_handle(&mut app, KeyCode::Char('1'));
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Request);
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].url, "https://api.test/one1");

        // 3. Cycle method on `first` again, BackTab through Url to List and move to `second` -> auto-saved!
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app_handle(&mut app, KeyCode::BackTab);
        assert_eq!(app.focus(), Pane::Url);
        assert!(!app.selected_is_dirty());
        app_handle(&mut app, KeyCode::BackTab);
        assert_eq!(app.focus(), Pane::List);
        app_handle(&mut app, KeyCode::Char('j'));
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].method, "PUT");

        // 3. Edit `second` and simulate idle delay -> `maybe_autosave()` persists it.
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app.last_edit_at = Some(Instant::now() - AUTOSAVE_DELAY - Duration::from_millis(10));
        app.maybe_autosave();
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[1].method, "POST");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_opens_body_editor_and_ctrl_enter_sends_from_any_pane() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('e'));

        // Enter on a request in List jumps to URL pane and starts editing (does not send).
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.focus(), Pane::Url);
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        assert!(app.take_run_request().is_none());

        // Ctrl+Enter commits and sends even while editing URL.
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(app.take_run_request().is_some());

        // Ctrl+Enter works from Response pane too.
        app_handle(&mut app, KeyCode::Tab); // Request
        app_handle(&mut app, KeyCode::Tab); // Response
        assert_eq!(app.focus(), Pane::Response);
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_some());

        // Tab in Body edit mode commits body and switches panes.
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        app_handle(&mut app, KeyCode::Tab);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert_eq!(app.focus(), Pane::Response);
    }

    #[test]
    fn ctrl_d_duplicates_selected_script_and_ignores_dirs_and_parent() {
        let root = std::env::temp_dir().join(format!("yap-ui-dup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/crud.http"),
            "### List users\nGET https://api.test/users\nAccept: application/json\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();

        // At root (folder `users/` selected): Ctrl+D does nothing.
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 1);

        // Inside `users/` on `..` (row 0): Ctrl+D does nothing.
        app.enter_dir("users");
        app_handle(&mut app, KeyCode::Up);
        assert!(app.selected_entry().is_none());
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 1);

        // On `List users` request: Ctrl+D duplicates it and selects the copy!
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_entry().unwrap().request.name, "List users");
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 2);
        assert_eq!(
            app.selected_entry().unwrap().request.name,
            "List users (copy)"
        );
        let content = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(content.contains("### List users (copy)"), "{content}");

        // Del on `List users (copy)` removes only that script, leaving `List users` intact.
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);
        assert_eq!(app.selected_entry().unwrap().request.name, "List users");
        let content = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(!content.contains("List users (copy)"), "{content}");
        assert!(content.contains("### List users"), "{content}");

        // Del on `..` or on a folder at root does nothing.
        app_handle(&mut app, KeyCode::Up); // `..`
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);
        app_handle(&mut app, KeyCode::Enter); // back to root (`users/` selected)
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn ctrl_r_sends_from_any_pane_and_stray_super_keys_do_not_leak() {
        let root = std::env::temp_dir().join(format!("yap-ui-ctrl-r-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/crud.http"),
            "### List users\nGET https://api.test/users\n\n{\"ok\":true}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("users");

        // Ctrl+R sends from List pane.
        app.handle_key(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_some());

        // Ctrl+R commits and sends while editing URL, and stray SUPER keys do not type text.
        app_handle(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        app.handle_key(KeyCode::Char('z'), KeyModifiers::SUPER);
        assert!(
            matches!(app.edit_mode(), EditMode::Url { value, .. } if value == "https://api.test/users")
        );
        app.handle_key(KeyCode::Char('R'), KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(app.take_run_request().is_some());

        // Ctrl+S (uppercase or lowercase) in Body edit mode commits and saves.
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        app.handle_key(KeyCode::Char('x'), KeyModifiers::SUPER);
        app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('S'), KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(!app.selected_is_dirty());
        let saved = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(saved.contains("{\"ok\":true}!"), "{saved}");
        assert!(!saved.contains('x'), "{saved}");

        // Ctrl+R does not send while a modal picker is open.
        app_handle(&mut app, KeyCode::Char('E'));
        app.handle_key(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_none());
        app_handle(&mut app, KeyCode::Esc);

        // Stray SUPER keys do not trigger bare-key actions or filter text.
        app.finish_request(ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "users/List users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            final_url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 5,
            size_bytes: 2,
            content_type: Some("text/plain".into()),
            headers: vec![],
            body_kind: crate::model::BodyKind::Text,
            body: "ok".into(),
        });
        app.handle_key(KeyCode::Char('c'), KeyModifiers::SUPER);
        assert!(!app.quit);
        assert!(app.response().is_some());

        app_handle(&mut app, KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.filter(), "");
        app_handle(&mut app, KeyCode::Esc);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn dir_settings_captures_workspace_folder_env_and_confirmed_theme() {
        let root = std::env::temp_dir().join(format!("yap-app-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("api/v1")).unwrap();
        fs::write(
            root.join("http-client.env.json"),
            r#"{"dev":{"host":"https://dev.test"},"prod":{"host":"https://prod.test"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("api/v1/users.http"),
            "### List users\nGET {{host}}/users\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("dev")).unwrap();
        assert!(app.has_dir(""));
        assert!(app.has_dir("api"));
        assert!(app.has_dir("api/v1"));
        assert!(!app.has_dir("missing"));

        app.enter_dir("api/v1");
        app.set_theme(Theme::Dracula);
        assert_eq!(
            app.dir_settings(),
            DirSettings {
                workspace: Some(normalize_dir_path(&root)),
                folder: Some("api/v1".into()),
                env: Some("dev".into()),
                theme: Some("dracula".into()),
            }
        );

        // Previewing another theme in the picker without confirming does not overwrite the saved theme on Ctrl+C.
        app.open_theme_picker();
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.quit);
        assert_eq!(app.dir_settings().theme.as_deref(), Some("dracula"));

        // Navigating back to root clears `folder`.
        app.go_up_dir();
        assert_eq!(app.dir_settings().folder.as_deref(), Some("api"));
        app.go_up_dir();
        assert_eq!(app.dir_settings().folder, None);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn workspace_env_keeps_proxy_and_encodes_jetbrains_basic_auth() {
        let root = std::env::temp_dir().join(format!("yap-app-proxy-auth-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("api")).unwrap();
        fs::write(
            root.join("http-client.env.json"),
            r#"{
  "$shared": {
    "http_proxy_host": "proxy.corp.local",
    "http_proxy_port": 8080
  }
}"#,
        )
        .unwrap();
        fs::write(
            root.join("http-client.private.env.json"),
            r#"{
  "prod": {
    "host": "https://api.prod.test",
    "username": "user",
    "password": "pass"
  }
}"#,
        )
        .unwrap();
        // Sibling file with empty @http_proxy_host should not clobber active env proxy.
        fs::write(
            root.join("api/other.http"),
            "@http_proxy_host = \n### Other\nGET {{host}}/other\n",
        )
        .unwrap();
        fs::write(
            root.join("api/secure.http"),
            "@base = {{host}}/v1\n### Secure\nGET {{base}}/secret\nAuthorization: Basic {{username}} {{password}}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("prod")).unwrap();
        app.enter_dir("api");
        // Move to `Secure` request (after `Other`).
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_entry().unwrap().request.name, "Secure");

        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://api.prod.test/v1/secret");
        assert_eq!(
            prepared.proxy.as_deref(),
            Some("http://proxy.corp.local:8080")
        );
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Basic dXNlcjpwYXNz"),
            "expected encoded Basic header, got: {:?}",
            prepared.headers
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn compute_scrollbar_hit_hides_when_fitting_and_scales_when_overflowing() {
        let track = Rect::new(50, 2, 1, 10);
        assert_eq!(compute_scrollbar_hit(track, 0, 10, 10), None);
        assert_eq!(compute_scrollbar_hit(track, 0, 5, 10), None);

        let top = compute_scrollbar_hit(track, 0, 50, 10).unwrap();
        assert_eq!(top.track, track);
        assert_eq!(top.max_scroll, 40);
        assert_eq!(top.thumb_start, 0);
        assert_eq!(top.thumb_len, 2);

        let bottom = compute_scrollbar_hit(track, 40, 50, 10).unwrap();
        assert_eq!(bottom.thumb_start + bottom.thumb_len, track.height);

        // Even with minimal overflow (11 lines in 10-row viewport), thumb leaves 1 row of travel.
        let minimal = compute_scrollbar_hit(track, 0, 11, 10).unwrap();
        assert!(minimal.thumb_len < track.height);
    }

    #[test]
    fn scrollbar_drag_preserves_grab_offset_supports_horizontal_drift_and_ends_on_mouse_up() {
        let dir = std::env::temp_dir().join(format!("yap-app-sb-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        let mut col = Collection::new("demo");
        let mut req = RequestDef::new("long", "GET", "https://example.com");
        req.body = Some(crate::model::Body {
            lang: BodyLang::Text,
            content: (0..60).map(|i| format!("line-{i}")).collect::<Vec<_>>().join("\n"),
        });
        col.requests.push(req);
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        app.set_request_tab(RequestTab::Body);

        let sb = ScrollbarHit {
            track: Rect::new(80, 5, 1, 10),
            thumb_start: 0,
            thumb_len: 2,
            max_scroll: 40,
        };
        let hit = HitMap {
            request_scrollbar: Some(sb),
            request_area: Rect::new(30, 4, 52, 12),
            request_inner: Rect::new(31, 5, 49, 10),
            ..HitMap::default()
        };

        // 1. Grab thumb at offset 1 (row = 6); scroll must not jump on mouse-down.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 80,
                row: 6,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 0);
        assert_eq!(app.active_scrollbar_drag(), Some(ScrollbarTarget::RequestView));

        // 2. Drag down by 4 rows while drifting horizontally outside track column (col = 10).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 10,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 20);

        // 3. Mouse up ends drag; subsequent drag does nothing.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 10,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.active_scrollbar_drag(), None);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 10,
                row: 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 20);

        // 4. Clicking on track below thumb jumps proportionally and allows continuing drag.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 80,
                row: 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 40);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn split_heights_enforce_minimums_and_handle_tiny_terminals() {
        assert_eq!(compute_split_heights(0, 0.42), (0, 0, 0));
        assert_eq!(compute_split_heights(1, 0.42), (1, 0, 0));
        assert_eq!(compute_split_heights(2, 0.42), (1, 0, 1));
        assert_eq!(compute_split_heights(3, 0.42), (1, 1, 1));

        // Tiny terminal below 2 * MIN_PANE_HEIGHT + 1: neither pane collapses to 0.
        for h in 3..=8 {
            let (req, sep, resp) = compute_split_heights(h, 0.0);
            assert_eq!(sep, 1, "height {h}");
            assert!(req >= 1 && resp >= 1, "height {h}: req={req}, resp={resp}");
            assert_eq!(req + sep + resp, h);

            let (req_hi, sep_hi, resp_hi) = compute_split_heights(h, 1.0);
            assert_eq!(sep_hi, 1, "height {h}");
            assert!(
                req_hi >= 1 && resp_hi >= 1,
                "height {h}: req={req_hi}, resp={resp_hi}"
            );
            assert_eq!(req_hi + sep_hi + resp_hi, h);
        }

        // Normal terminal: clamped to MIN_PANE_HEIGHT on both extremes.
        let (req_min, sep, resp_max) = compute_split_heights(21, 0.0);
        assert_eq!((req_min, sep, resp_max), (MIN_PANE_HEIGHT, 1, 16));
        let (req_max, sep, resp_min) = compute_split_heights(21, 1.0);
        assert_eq!((req_max, sep, resp_min), (16, 1, MIN_PANE_HEIGHT));
    }

    #[test]
    fn separator_drag_updates_ratio_clamps_preserves_edit_and_does_not_leak_clicks() {
        let dir = std::env::temp_dir().join(format!("yap-app-split-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests.push(RequestDef {
            name: "ping".into(),
            method: "GET".into(),
            url: "https://example.com".into(),
            ..RequestDef::default()
        });
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        assert!((app.request_split_ratio() - DEFAULT_REQUEST_SPLIT_RATIO).abs() < 1e-6);
        assert!(!app.is_dragging_separator());

        // Enter Body edit mode and focus Request pane so we can verify drag
        // neither cancels edit mode nor leaks focus to Response.
        app.set_request_tab(RequestTab::Body);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // List -> Url
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // Url -> Request
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE); // Request Body -> EditMode::Body
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        let initial_focus = app.focus();

        let split_container = Rect::new(30, 4, 70, 21); // avail = 20
        let (req_h, _, _) = compute_split_heights(split_container.height, app.request_split_ratio());
        let sep_rect = Rect::new(30, split_container.y + req_h, 70, 1);
        let hit = HitMap {
            split_container,
            pane_separator: sep_rect,
            request_area: Rect::new(30, 4, 70, req_h),
            response_area: Rect::new(30, sep_rect.y + 1, 70, 21 - req_h - 1),
            ..HitMap::default()
        };

        // Mouse down on separator starts drag without cancelling edit mode.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: sep_rect.x + 5,
                row: sep_rect.y,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(app.is_dragging_separator());
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        assert_eq!(app.focus(), initial_focus);

        // Drag down to row 18 (rel = 14 out of 20 -> 0.70).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: split_container.y + 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.70).abs() < 1e-4);
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));

        // Drag above top clamps to MIN_PANE_HEIGHT (4 / 20 = 0.20).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.20).abs() < 1e-4);

        // Drag below bottom clamps to avail - MIN_PANE_HEIGHT (16 / 20 = 0.80).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 40,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.80).abs() < 1e-4);

        // Mouse up ends drag cleanly.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 40,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(!app.is_dragging_separator());
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        assert_eq!(app.focus(), initial_focus);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mouse_moved_updates_last_mouse_pos_without_triggering_clicks_or_focus() {
        let dir = std::env::temp_dir().join(format!("yap-mouse-move-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests
            .push(RequestDef::new("one", "GET", "https://example.com"));
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        let initial_focus = app.focus();
        assert_eq!(app.last_mouse_pos(), None);

        let hit = HitMap {
            url_area: Rect::new(20, 1, 60, 3),
            url_edit_text: Rect::new(27, 2, 50, 1),
            pane_separator: Rect::new(20, 15, 60, 1),
            ..Default::default()
        };

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 30,
                row: 2,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.last_mouse_pos(), Some((30, 2)));
        assert_eq!(app.focus(), initial_focus);
        assert_eq!(app.edit_mode(), &EditMode::None);
        assert!(!app.is_dragging_separator());
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        // Moving onto separator does not start dragging, only updates cursor to NsResize.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 30,
                row: 15,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(!app.is_dragging_separator());
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::NsResize);

        // Toggling mouse capture off with `M` clears position and resets cursor to Default.
        app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
        assert!(!app.mouse_capture());
        assert_eq!(app.last_mouse_pos(), None);
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mouse_cursor_handles_add_dialog_input_and_active_drags() {
        let dir = std::env::temp_dir().join(format!("yap-mouse-modals-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests
            .push(RequestDef::new("one", "GET", "https://example.com"));
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");

        let hit = HitMap {
            pane_separator: Rect::new(20, 15, 60, 1),
            split_container: Rect::new(20, 4, 60, 20),
            add_modal: Some(AddModalHitMap {
                popup: Rect::new(10, 5, 50, 6),
                options_inner: Rect::new(11, 6, 48, 1),
                confirm_button: Rect::new(11, 9, 12, 1),
                cancel_button: Rect::new(25, 9, 10, 1),
            }),
            ..Default::default()
        };

        // Active separator drag keeps NsResize even when mouse drifts outside separator.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 25,
                row: 15,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 25,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::NsResize);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 25,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );

        // Open AddDialog -> Choose step -> confirm into Input step.
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 15,
                row: 6,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 15,
                row: 9,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

        fs::remove_dir_all(&dir).ok();
    }
}
