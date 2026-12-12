use ratatui::crossterm::event::KeyCode;

use super::App;
use super::types::{METHODS, Source};
use crate::http_file::EnvEntry;
use crate::model::Environment;
use crate::ui::theme::Theme;

impl App {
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

    pub(super) fn preview_theme_at(&mut self, index: usize) {
        self.theme_picker_cursor = index;
        if let Some(&theme) = Theme::ALL.get(index) {
            self.theme = theme;
        }
    }

    pub(super) fn confirm_theme_picker(&mut self) {
        self.theme_picker_open = false;
        self.apply_theme_at(self.theme_picker_cursor);
    }

    pub(super) fn cancel_theme_picker(&mut self) {
        self.theme_picker_open = false;
        self.theme = self.theme_picker_previous;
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

    pub(super) fn set_method(&mut self, method: &str) {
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

    pub(super) fn apply_theme_at(&mut self, index: usize) {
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

    pub(super) fn entries_for_env_name(&self, name: &str) -> Vec<EnvEntry> {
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

    pub(super) fn load_environment(&mut self) {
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

    pub(super) fn handle_env_picker_key(&mut self, code: KeyCode) {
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

    pub(super) fn handle_theme_picker_key(&mut self, code: KeyCode) {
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

    pub(super) fn handle_method_picker_key(&mut self, code: KeyCode) {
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
}
