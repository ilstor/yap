use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use crate::fmt;
use crate::http_file::BodyFile;
use crate::model::{Environment, RequestDef, ResponseRecord};
use crate::store::Store;
use crate::workspace::{TargetIndex, Workspace};

/// The response body is shown from a window, not in full: a multi-megabyte
/// response should not be re-wrapped every frame.
pub const BODY_VIEW_CAP: usize = 256 * 1024;

/// Idle time after an edit before changes are automatically persisted to disk.
pub(super) const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

pub(in crate::ui) const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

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
    pub(super) fn inline_query_into_url(req: &mut RequestDef) {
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

/// Selectable item in the left sidebar: `..`, a directory, or a request entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NavItem {
    ParentDir,
    Dir(String),
    Request(usize),
}

pub(super) enum Source {
    Store(Store),
    Workspace(Workspace),
}

pub(super) const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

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
