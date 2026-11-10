//! Application state and key handling for the TUI — no drawing here.

use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use crate::engine::{self, PreparedRequest};
use crate::fmt;
use crate::model::{Environment, RequestDef, ResponseRecord};
use crate::store::Store;

/// The response body is shown from a window, not in full: a multi-megabyte
/// response should not be re-wrapped every frame.
pub const BODY_VIEW_CAP: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    List,
    Response,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestView {
    /// exactly what is stored, variables and all
    Stored,
    /// what would actually go out, after variables and auth are applied
    Prepared,
}

/// One selectable thing in the left pane: a request, plus where it came from.
#[derive(Debug, Clone)]
pub struct Entry {
    pub collection: String,
    pub request: RequestDef,
}

/// A line of the left pane. Headers group collections; entries are selectable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub header: bool,
    pub label: String,
    pub method: String,
    pub selected: bool,
}

const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

pub struct App {
    store: Store,
    entries: Vec<Entry>,

    env_names: Vec<String>,
    env_index: Option<usize>,
    env: Environment,

    filter: String,
    filtering: bool,
    filtered: Vec<usize>,
    selected: usize,

    focus: Pane,
    view: RequestView,
    prepared: Option<Result<PreparedRequest, String>>,

    response: Option<ResponseRecord>,
    pending: bool,
    spinner: usize,
    scroll: u16,
    message: Option<String>,
    run_requested: bool,
    show_help: bool,

    pub quit: bool,
}

impl App {
    pub fn load(store: &Store, env: Option<&str>) -> anyhow::Result<App> {
        let mut entries = Vec::new();
        for collection in store.list_collections()? {
            for request in collection.requests {
                entries.push(Entry {
                    collection: collection.name.clone(),
                    request,
                });
            }
        }

        let mut env_names: Vec<String> =
            store.list_envs()?.into_iter().map(|env| env.name).collect();
        env_names.sort();

        let requested = env
            .map(str::to_string)
            .or_else(|| std::env::var("YAP_ENV").ok())
            .filter(|name| !name.is_empty());

        let env_index = requested
            .as_ref()
            .and_then(|name| env_names.iter().position(|n| n == name));

        let mut app = App {
            store: store.clone(),
            entries,
            env_names,
            env_index,
            env: Environment::default(),
            filter: String::new(),
            filtering: false,
            filtered: Vec::new(),
            selected: 0,
            focus: Pane::List,
            view: RequestView::Stored,
            prepared: None,
            response: None,
            pending: false,
            spinner: 0,
            scroll: 0,
            message: None,
            run_requested: false,
            show_help: false,
            quit: false,
        };
        app.load_environment();
        app.apply_filter();
        Ok(app)
    }

    // ---- environment -------------------------------------------------------

    pub fn env_name(&self) -> Option<&str> {
        self.env_index.map(|index| self.env_names[index].as_str())
    }

    pub fn cycle_environment(&mut self) {
        if self.env_names.is_empty() {
            self.note("no environments; create one with `yap env new dev`");
            return;
        }
        let next = match self.env_index {
            None => 0,
            Some(index) if index + 1 < self.env_names.len() => index + 1,
            Some(_) => 0, // past the last one comes "no variables"
        };
        self.env_index = if self.env_index == Some(self.env_names.len() - 1) {
            None
        } else {
            Some(next)
        };
        self.load_environment();
        self.recompute_prepared();
        match self.env_name() {
            Some(name) => self.note(&format!("environment: {name}")),
            None => self.note("environment: none (variables unresolved)"),
        }
    }

    fn load_environment(&mut self) {
        self.env = match self.env_index {
            Some(index) => self
                .store
                .load_env(&crate::store::slugify(&self.env_names[index]))
                .unwrap_or_default(),
            None => Environment::default(),
        };
    }

    pub fn variable_count(&self) -> usize {
        self.env.variables.len()
    }

    // ---- the request list --------------------------------------------------

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    fn apply_filter(&mut self) {
        let needle = self.filter.trim().to_lowercase();
        self.filtered = (0..self.entries.len())
            .filter(|index| {
                if needle.is_empty() {
                    return true;
                }
                let entry = &self.entries[*index];
                entry.request.name.to_lowercase().contains(&needle)
                    || entry.collection.to_lowercase().contains(&needle)
                    || entry.request.url.to_lowercase().contains(&needle)
                    || entry.request.method.to_lowercase().contains(&needle)
            })
            .collect();
        if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len().saturating_sub(1);
        }
        self.recompute_prepared();
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn is_filtering(&self) -> bool {
        self.filtering
    }

    pub fn selected_count(&self) -> usize {
        self.filtered.len()
    }

    pub fn selected_position(&self) -> usize {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.filtered
            .get(self.selected)
            .map(|index| &self.entries[*index])
    }

    /// The selected request addressed the way the CLI takes it.
    pub fn selected_ref(&self) -> Option<String> {
        self.selected_entry()
            .map(|entry| format!("{}/{}", entry.collection, entry.request.name))
    }

    /// Rows in visual order, with the current selection marked.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut last_collection: Option<&str> = None;
        for (position, index) in self.filtered.iter().enumerate() {
            let entry = &self.entries[*index];
            if Some(entry.collection.as_str()) != last_collection {
                rows.push(Row {
                    header: true,
                    label: entry.collection.clone(),
                    method: String::new(),
                    selected: false,
                });
                last_collection = Some(entry.collection.as_str());
            }
            rows.push(Row {
                header: false,
                label: entry.request.name.clone(),
                method: entry.request.method.clone(),
                selected: position == self.selected,
            });
        }
        rows
    }

    fn move_selection(&mut self, delta: isize) {
        if self.filtered.is_empty() {
            return;
        }
        let count = self.filtered.len() as isize;
        let next = (self.selected as isize + delta).clamp(0, count - 1);
        if next as usize != self.selected {
            self.selected = next as usize;
            self.scroll = 0;
            self.recompute_prepared();
        }
    }

    // ---- request panes -----------------------------------------------------

    pub fn view(&self) -> RequestView {
        self.view
    }

    pub fn toggle_view(&mut self) {
        self.view = match self.view {
            RequestView::Stored => RequestView::Prepared,
            RequestView::Prepared => RequestView::Stored,
        };
        self.recompute_prepared();
    }

    pub fn prepared(&self) -> Option<&Result<PreparedRequest, String>> {
        self.prepared.as_ref()
    }

    fn recompute_prepared(&mut self) {
        self.prepared = self.selected_entry().map(|entry| {
            engine::prepare(&entry.request, &self.env).map_err(|error| error.to_string())
        });
    }

    pub fn focus(&self) -> Pane {
        self.focus
    }

    fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            Pane::List => Pane::Response,
            Pane::Response => Pane::List,
        };
    }

    fn scroll_body(&mut self, delta: isize) {
        let delta = delta.clamp(i16::MIN as isize, i16::MAX as isize) as i16;
        self.scroll = self.scroll.saturating_add_signed(delta);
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
    /// on a worker thread; this crate never touches a socket.
    pub fn take_run_request(&mut self) -> Option<(PreparedRequest, String)> {
        if !self.run_requested {
            return None;
        }
        self.run_requested = false;
        let source = self.selected_ref()?;
        let entry = self.selected_entry()?;
        match engine::prepare(&entry.request, &self.env) {
            Ok(prepared) => Some((prepared, source)),
            Err(error) => {
                self.note(&error.to_string());
                None
            }
        }
    }

    pub fn start_request(&mut self) {
        self.pending = true;
        self.message = None;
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
        self.scroll = 0;
        self.focus = Pane::Response;
    }

    pub fn fail_request(&mut self, error: &str) {
        self.pending = false;
        self.note(error);
    }

    pub fn response(&self) -> Option<&ResponseRecord> {
        self.response.as_ref()
    }

    pub fn scroll(&self) -> u16 {
        self.scroll
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn note(&mut self, text: &str) {
        self.message = Some(text.to_string());
    }

    pub fn clear_response(&mut self) {
        self.response = None;
        self.scroll = 0;
        self.message = None;
    }

    pub fn show_help(&self) -> bool {
        self.show_help
    }

    // ---- keys --------------------------------------------------------------

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if self.filtering {
            self.handle_filter_key(code);
            return;
        }
        self.message = None;

        // j/k mean different things depending on which pane has the focus
        let scrolling_response = self.focus == Pane::Response;
        match code {
            // Ctrl+C quits even though plain c clears the response pane
            KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('j') | KeyCode::Down if !scrolling_response => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up if !scrolling_response => self.move_selection(-1),
            KeyCode::Char('j') | KeyCode::Down | KeyCode::PageDown => self.scroll_body(1),
            KeyCode::Char('k') | KeyCode::Up | KeyCode::PageUp => self.scroll_body(-1),
            KeyCode::Tab => self.toggle_focus(),
            KeyCode::Char('r') | KeyCode::Enter => self.run_requested = true,
            KeyCode::Char('p') => self.toggle_view(),
            KeyCode::Char('e') => self.cycle_environment(),
            KeyCode::Char('c') => self.clear_response(),
            KeyCode::Char('?') => self.show_help = !self.show_help,
            KeyCode::Char('/') => {
                self.filtering = true;
                self.message = None;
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
                    self.apply_filter();
                }
            }
            KeyCode::Enter => self.filtering = false,
            KeyCode::Backspace => {
                self.filter.pop();
                self.apply_filter();
            }
            KeyCode::Char(c) => {
                self.filter.push(c);
                self.apply_filter();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn app_handle(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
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
    fn j_and_k_move_the_list_or_scroll_the_body_depending_on_focus() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1);
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Response);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1, "must not move the list");
        assert_eq!(app.scroll(), 1);
        app_handle(&mut app, KeyCode::Char('k'));
        assert_eq!(app.scroll(), 0, "never scrolls above the top");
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
