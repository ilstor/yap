use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use super::App;
use super::types::{NavItem, Source};
use crate::model::{Body, BodyLang, Header, RequestDef};

impl App {
    pub(super) fn current_workspace_disk_dir(&self) -> Option<PathBuf> {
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

    pub(super) fn create_new_request(&mut self, name: &str) -> bool {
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

    pub(super) fn create_new_http_file(&mut self, name: &str) -> bool {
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

    pub(super) fn create_new_folder(&mut self, name: &str) -> bool {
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

pub(super) fn collect_workspace_dirs(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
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
