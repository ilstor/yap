use std::collections::HashSet;

use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::App;
use super::edit_keys::has_non_text_modifier;
use super::types::{Entry, NavItem, Row, RowKind, Source};
use crate::store::{DirSettings, normalize_dir_path};

impl App {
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

    pub(super) fn matching_entry_indices(&self) -> Vec<usize> {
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

    pub(super) fn rebuild_nav(&mut self) {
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

    pub(super) fn selected_entry_index(&self) -> Option<usize> {
        match self.nav_items.get(self.selected) {
            Some(NavItem::Request(index)) if *index < self.entries.len() => Some(*index),
            _ => None,
        }
    }

    pub(super) fn select_nav_index(&mut self, next: usize) {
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

    pub(super) fn click_list_row(&mut self, visual_row: usize) {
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

    pub(super) fn move_selection(&mut self, delta: isize) {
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

    pub(super) fn activate_selected_list_item(&mut self) -> bool {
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

    pub(super) fn handle_filter_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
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
