//! Folder-as-collection workspace over JetBrains `.http` / `.rest` files.
//!
//! A workspace points at a directory tree:
//! - Each folder containing `.http` or `.rest` files becomes a collection
//!   (named by its relative POSIX path, or the root folder name for files
//!   directly inside the workspace root).
//! - Each `.http` / `.rest` file inside a folder preserves its file boundary
//!   and parsed [`HttpFile`] requests.
//! - Environments come from `http-client.env.json` and
//!   `http-client.private.env.json`, resolved hierarchically from workspace
//!   root down to the active `.http` file's folder.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::engine::{self, PreparedRequest};
use crate::http_file::{
    self, EnvSet, HttpEnv, HttpFile, HttpRequest, PRIVATE_ENV_FILE, PUBLIC_ENV_FILE,
};
use crate::model::{Body, BodyLang, Environment, RequestDef};
use crate::store::slugify;

/// Directories skipped while scanning a workspace tree.
const SKIP_DIRS: [&str; 2] = ["target", "node_modules"];

/// One `.http` or `.rest` file inside a workspace collection folder.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceFile {
    /// Filename (e.g. `users.http`).
    pub name: String,
    /// Filename without extension (e.g. `users`).
    pub stem: String,
    /// Full path on disk.
    pub path: PathBuf,
    pub parsed: HttpFile,
}

/// A folder containing one or more `.http` / `.rest` files.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceCollection {
    /// Relative POSIX folder path (e.g. `users`, `api/v1/auth`), or the root
    /// folder's name for root-level `.http` files.
    pub name: String,
    /// Full directory path on disk.
    pub dir: PathBuf,
    /// `.http` / `.rest` files inside this folder, sorted by filename.
    pub files: Vec<WorkspaceFile>,
}

impl WorkspaceCollection {
    pub fn request_count(&self) -> usize {
        self.files.iter().map(|f| f.parsed.requests.len()).sum()
    }

    pub fn matches_name(&self, needle: &str) -> bool {
        let normalized = normalize_slashes(needle);
        self.name == normalized || slugify(&self.name) == slugify(&normalized)
    }
}

/// Coordinates pointing to one request inside a [`Workspace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetIndex {
    pub collection: usize,
    pub file: usize,
    pub request: usize,
}

/// A loaded directory tree of JetBrains `.http` / `.rest` collections.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub root: PathBuf,
    pub collections: Vec<WorkspaceCollection>,
}

impl Workspace {
    /// Fast check for auto-detection: returns `true` if `root` contains at
    /// least one `.http` or `.rest` file (ignoring hidden dirs, `target`, and
    /// `node_modules`).
    pub fn contains_http_files(root: &Path) -> bool {
        if !root.is_dir() {
            return false;
        }
        has_http_files_recursive(root)
    }

    /// Recursively scan `root` and parse every `.http` / `.rest` file into
    /// folder-grouped collections.
    pub fn load(root: &Path) -> Result<Workspace> {
        if !root.is_dir() {
            bail!("workspace directory `{}` does not exist", root.display());
        }
        let root = root.to_path_buf();
        let mut collections = Vec::new();
        scan_dir(&root, &root, &mut collections)?;
        // Keep root collection first (if present), then subfolders sorted by name.
        collections.sort_by(|a, b| {
            let a_is_root = a.dir == root;
            let b_is_root = b.dir == root;
            b_is_root.cmp(&a_is_root).then_with(|| a.name.cmp(&b.name))
        });
        Ok(Workspace { root, collections })
    }

    pub fn is_empty(&self) -> bool {
        self.collections.is_empty()
    }

    pub fn request_count(&self) -> usize {
        self.collections.iter().map(|c| c.request_count()).sum()
    }

    pub fn collection(&self, index: TargetIndex) -> &WorkspaceCollection {
        &self.collections[index.collection]
    }

    pub fn file(&self, index: TargetIndex) -> &WorkspaceFile {
        &self.collections[index.collection].files[index.file]
    }

    pub fn http_request(&self, index: TargetIndex) -> &HttpRequest {
        &self.file(index).parsed.requests[index.request]
    }

    pub fn file_variables(&self, index: TargetIndex) -> Vec<(String, String)> {
        self.file(index).parsed.variables_for(index.request)
    }

    /// Human-readable reference for a request (used in history and output).
    pub fn display_ref(&self, index: TargetIndex) -> String {
        let col = self.collection(index);
        let req = self.http_request(index);
        format!("{}/{}", col.name, req.request.name)
    }

    pub fn find_collection(&self, name: &str) -> Option<(usize, &WorkspaceCollection)> {
        self.collections
            .iter()
            .enumerate()
            .find(|(_, c)| c.matches_name(name))
    }

    /// Resolve a user-supplied target (`request`, `collection/request`, or
    /// `collection/file/request`) within an optional collection scope.
    pub fn find_target(&self, target: &str, scope: Option<&str>) -> Result<TargetIndex> {
        let matches = self.candidates(target, scope, None)?;
        if matches.len() == 1 {
            return Ok(matches[0]);
        }
        if matches.len() > 1 {
            return Err(ambiguous_error(self, target, &matches));
        }

        // Try splitting from the right so nested folder paths like
        // `api/v1/List users` work cleanly.
        let normalized = normalize_slashes(target);
        if let Some((prefix, req_name)) = normalized.rsplit_once('/') {
            // 1. `<collection>/<request>`
            if let Some((col_idx, _)) = self.find_collection(prefix) {
                let scoped = self.candidates_in_collection(col_idx, req_name, None);
                if scoped.len() == 1 {
                    return Ok(scoped[0]);
                }
                if scoped.len() > 1 {
                    return Err(ambiguous_error(self, target, &scoped));
                }
            }

            // 2. `<collection>/<file>/<request>`
            if let Some((col_prefix, file_name)) = prefix.rsplit_once('/')
                && let Some((col_idx, _)) = self.find_collection(col_prefix)
            {
                let scoped = self.candidates_in_collection(col_idx, req_name, Some(file_name));
                if scoped.len() == 1 {
                    return Ok(scoped[0]);
                }
                if scoped.len() > 1 {
                    return Err(ambiguous_error(self, target, &scoped));
                }
            }

            // 3. When scoped with `-c <collection>`, allow `<file>/<request>`.
            if let Some(scope_name) = scope
                && let Some((col_idx, _)) = self.find_collection(scope_name)
            {
                let scoped = self.candidates_in_collection(col_idx, req_name, Some(prefix));
                if scoped.len() == 1 {
                    return Ok(scoped[0]);
                }
                if scoped.len() > 1 {
                    return Err(ambiguous_error(self, target, &scoped));
                }
            }
        }

        match scope {
            Some(scope_name) => {
                let (_, col) = self
                    .find_collection(scope_name)
                    .ok_or_else(|| self.missing_collection_error(scope_name))?;
                let known: Vec<String> = col
                    .files
                    .iter()
                    .flat_map(|f| f.parsed.requests.iter())
                    .map(|r| format!("\"{}/{}\"", col.name, r.request.name))
                    .collect();
                if known.is_empty() {
                    bail!("`{}` has no requests", col.name);
                }
                bail!(
                    "no request `{target}` in `{}`. Known: {}",
                    col.name,
                    known.join(", ")
                );
            }
            None => {
                let mut known = Vec::new();
                for (ci, col) in self.collections.iter().enumerate() {
                    for (fi, file) in col.files.iter().enumerate() {
                        for (ri, _) in file.parsed.requests.iter().enumerate() {
                            known.push(self.display_ref(TargetIndex {
                                collection: ci,
                                file: fi,
                                request: ri,
                            }));
                        }
                    }
                }
                if known.is_empty() {
                    bail!(
                        "no requests found in `.http` files under `{}`",
                        self.root.display()
                    );
                }
                bail!(
                    "no request `{target}`. Known requests: {}",
                    known.join(", ")
                );
            }
        }
    }

    pub fn missing_collection_error(&self, name: &str) -> anyhow::Error {
        let known: Vec<&str> = self.collections.iter().map(|c| c.name.as_str()).collect();
        if known.is_empty() {
            anyhow::anyhow!(
                "no `.http` collections found under `{}`",
                self.root.display()
            )
        } else {
            anyhow::anyhow!("no collection `{name}`. Existing: {}", known.join(", "))
        }
    }

    fn candidates(
        &self,
        needle: &str,
        scope: Option<&str>,
        file_filter: Option<&str>,
    ) -> Result<Vec<TargetIndex>> {
        match scope {
            Some(scope_name) => {
                let (col_idx, _) = self
                    .find_collection(scope_name)
                    .ok_or_else(|| self.missing_collection_error(scope_name))?;
                Ok(self.candidates_in_collection(col_idx, needle, file_filter))
            }
            None => {
                let mut out = Vec::new();
                for col_idx in 0..self.collections.len() {
                    out.extend(self.candidates_in_collection(col_idx, needle, file_filter));
                }
                Ok(out)
            }
        }
    }

    fn candidates_in_collection(
        &self,
        col_idx: usize,
        needle: &str,
        file_filter: Option<&str>,
    ) -> Vec<TargetIndex> {
        let col = &self.collections[col_idx];
        let mut out = Vec::new();
        for (fi, file) in col.files.iter().enumerate() {
            if let Some(want_file) = file_filter
                && !(file.name == want_file
                    || file.stem == want_file
                    || slugify(&file.stem) == slugify(want_file))
            {
                continue;
            }
            for (ri, req) in file.parsed.requests.iter().enumerate() {
                if request_matches(&req.request, needle) {
                    out.push(TargetIndex {
                        collection: col_idx,
                        file: fi,
                        request: ri,
                    });
                }
            }
        }
        out
    }

    // ---- environments ------------------------------------------------------

    /// Load the merged [`EnvSet`] applicable to a specific `.http` file by
    /// walking from `self.root` down to the file's directory.
    pub fn envs_for_file(&self, file_path: &Path) -> Result<EnvSet> {
        let dir = file_path.parent().unwrap_or(&self.root);
        Ok(http_file::load_envs_for_dir(dir, &self.root)?)
    }

    /// Load environments at the workspace root plus discover any environments
    /// defined in collection subfolders.
    pub fn all_envs(&self) -> Result<EnvSet> {
        let mut merged = http_file::load_envs_from_dir(&self.root)?;
        let mut seen_dirs: BTreeSet<PathBuf> = BTreeSet::new();
        seen_dirs.insert(self.root.clone());

        for col in &self.collections {
            if seen_dirs.insert(col.dir.clone()) {
                let sub = http_file::load_envs_from_dir(&col.dir)?;
                merged.warnings.extend(sub.warnings);
                for env in sub.environments {
                    if let Some(existing) =
                        merged.environments.iter_mut().find(|e| e.name == env.name)
                    {
                        for entry in env.entries {
                            if existing.get(&entry.key).is_none() {
                                existing.set(entry.key, entry.value, entry.secret);
                            }
                        }
                    } else {
                        merged.environments.push(env);
                    }
                }
            }
        }
        merged.environments.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(merged)
    }

    /// Build the [`Environment`] to use when preparing `index` with optional
    /// environment name `env_name` (falling back to `YAP_ENV`). File-level
    /// `@var = value` declarations are always included even when no named
    /// environment is selected.
    pub fn resolve_environment(
        &self,
        index: TargetIndex,
        env_name: Option<&str>,
    ) -> Result<Environment> {
        let file = self.file(index);
        let file_vars = self.file_variables(index);
        let from_env = std::env::var("YAP_ENV").ok().filter(|s| !s.is_empty());
        let selected = env_name.filter(|s| !s.is_empty()).or(from_env.as_deref());

        let Some(name) = selected else {
            let empty = HttpEnv::default();
            return Ok(empty.to_environment_with_file_vars(&file_vars));
        };

        let env_set = self.envs_for_file(&file.path)?;
        match env_set.get(name) {
            Some(http_env) => Ok(http_env.to_environment_with_file_vars(&file_vars)),
            None => {
                let known = env_set.names();
                if known.is_empty() {
                    bail!(
                        "no environment `{name}` found in `{PUBLIC_ENV_FILE}` or `{PRIVATE_ENV_FILE}` under `{}`",
                        self.root.display()
                    );
                }
                bail!("no environment `{name}`. Existing: {}", known.join(", "));
            }
        }
    }

    /// Prepare a workspace request for sending, resolving external `< ./file`
    /// or `<@ ./file` body references relative to the `.http` file's directory
    /// and applying any caller-provided request override (such as CLI `-H`/`-d`).
    pub fn prepare_request(
        &self,
        index: TargetIndex,
        env_name: Option<&str>,
        override_request: impl FnOnce(&mut RequestDef) -> Result<()>,
    ) -> Result<PreparedRequest> {
        let mut request = self.http_request(index).request.clone();
        override_request(&mut request)?;
        self.prepare_with_request(index, request, env_name)
    }

    /// Prepare a workspace request using an in-memory edited [`RequestDef`]
    /// (for example unsaved edits in the TUI) while keeping the file's
    /// `@var` declarations, environment hierarchy, and fallback `< ./file`
    /// external body reference intact.
    pub fn prepare_edited_request(
        &self,
        index: TargetIndex,
        request: &RequestDef,
        env_name: Option<&str>,
    ) -> Result<PreparedRequest> {
        self.prepare_with_request(index, request.clone(), env_name)
    }

    fn prepare_with_request(
        &self,
        index: TargetIndex,
        mut request: RequestDef,
        env_name: Option<&str>,
    ) -> Result<PreparedRequest> {
        let file = self.file(index);
        let http_req = self.http_request(index);

        // Load external `< ./file` / `<@ ./file` body if no inline body was provided.
        let mut render_body = true;
        if request.body.is_none()
            && let Some(body_file) = &http_req.body_file
        {
            let resolved_path = if body_file.path.is_absolute() {
                body_file.path.clone()
            } else {
                file.path
                    .parent()
                    .unwrap_or(&self.root)
                    .join(&body_file.path)
            };
            let content = fs::read_to_string(&resolved_path).with_context(|| {
                format!(
                    "could not read body file `{}` referenced by `{}`",
                    resolved_path.display(),
                    file.path.display()
                )
            })?;
            let lang = body_lang_for_file(&request, &resolved_path);
            request.body = Some(Body { lang, content });
            render_body = body_file.resolve_variables;
        }

        let env = self.resolve_environment(index, env_name)?;
        let prepared = if render_body {
            engine::prepare(&request, &env)?
        } else {
            engine::prepare_raw_body(&request, &env)?
        };
        Ok(prepared)
    }

    /// Persist an edited [`RequestDef`] back into its originating `.http` file
    /// using span-preserving serialization, then re-parse that file so line
    /// spans stay accurate for subsequent saves.
    pub fn save_request(&mut self, index: TargetIndex, updated: &RequestDef) -> Result<PathBuf> {
        let path = self.file(index).path.clone();
        let mut http_req = self.http_request(index).clone();
        http_req.request = updated.clone();
        if updated.body.is_some() {
            // An explicit inline body replaces any previous `< ./file` directive.
            http_req.body_file = None;
        }
        http_file::save_http_request(&path, &http_req)?;
        let reparsed = http_file::load_http_file(&path)?;
        self.collections[index.collection].files[index.file].parsed = reparsed;
        Ok(path)
    }

    /// Persist an edited [`RequestDef`] along with its `pre_scripts` and `post_scripts`.
    pub fn save_request_full(
        &mut self,
        index: TargetIndex,
        updated: &RequestDef,
        pre_scripts: &[String],
        post_scripts: &[String],
    ) -> Result<PathBuf> {
        let path = self.file(index).path.clone();
        let mut http_req = self.http_request(index).clone();
        http_req.request = updated.clone();
        http_req.pre_scripts = pre_scripts.to_vec();
        http_req.post_scripts = post_scripts.to_vec();
        if updated.body.is_some() {
            http_req.body_file = None;
        }
        http_file::save_http_request(&path, &http_req)?;
        let reparsed = http_file::load_http_file(&path)?;
        self.collections[index.collection].files[index.file].parsed = reparsed;
        Ok(path)
    }

    /// Persist an `.http` file's top-level `@var` declarations and global setup JS scripts.
    pub fn save_file_preamble(
        &mut self,
        index: TargetIndex,
        variables: &[(String, String)],
        global_scripts: &[String],
    ) -> Result<PathBuf> {
        let file = self.file(index);
        let path = file.path.clone();
        let prev_end = file.parsed.preamble_line_end;
        http_file::save_http_preamble(&path, variables, global_scripts, prev_end)?;
        let reparsed = http_file::load_http_file(&path)?;
        self.collections[index.collection].files[index.file].parsed = reparsed;
        Ok(path)
    }
}

fn body_lang_for_file(req: &RequestDef, path: &Path) -> BodyLang {
    if let Some(ct) = req.explicit_content_type() {
        let lower = ct.to_ascii_lowercase();
        if lower.contains("json") {
            return BodyLang::Json;
        }
        if lower.contains("x-www-form-urlencoded") {
            return BodyLang::Form;
        }
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("json") => BodyLang::Json,
        Some("form" | "urlencoded") => BodyLang::Form,
        _ => BodyLang::Text,
    }
}

fn request_matches(req: &RequestDef, needle: &str) -> bool {
    req.name == needle || slugify(&req.name) == needle || req.id == needle
}

fn normalize_slashes(input: &str) -> String {
    input.replace('\\', "/")
}

fn ambiguous_error(workspace: &Workspace, target: &str, matches: &[TargetIndex]) -> anyhow::Error {
    let names: Vec<String> = matches
        .iter()
        .map(|idx| {
            let col = workspace.collection(*idx);
            let file = workspace.file(*idx);
            let req = workspace.http_request(*idx);
            if col.files.len() > 1 {
                format!("{}/{}/{}", col.name, file.stem, req.request.name)
            } else {
                format!("{}/{}", col.name, req.request.name)
            }
        })
        .collect();
    anyhow::anyhow!(
        "`{target}` matches {} requests, be specific: {}",
        matches.len(),
        names.join(", ")
    )
}

fn is_http_extension(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("http" | "rest")
    )
}

fn should_skip_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with('.') || SKIP_DIRS.contains(&name)
}

fn has_http_files_recursive(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !should_skip_dir(&path) && has_http_files_recursive(&path) {
                return true;
            }
        } else if path.is_file() && is_http_extension(&path) {
            return true;
        }
    }
    false
}

fn scan_dir(root: &Path, dir: &Path, out: &mut Vec<WorkspaceCollection>) -> Result<()> {
    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut http_paths: Vec<PathBuf> = Vec::new();

    for entry in fs::read_dir(dir).with_context(|| format!("could not read `{}`", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            if !should_skip_dir(&path) {
                subdirs.push(path);
            }
        } else if path.is_file() && is_http_extension(&path) {
            http_paths.push(path);
        }
    }

    http_paths.sort();
    subdirs.sort();

    if !http_paths.is_empty() {
        let mut files = Vec::with_capacity(http_paths.len());
        for path in http_paths {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("requests.http")
                .to_string();
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("requests")
                .to_string();
            let parsed = http_file::load_http_file(&path)?;
            files.push(WorkspaceFile {
                name,
                stem,
                path,
                parsed,
            });
        }

        let collection_name = collection_name_for_dir(root, dir);
        out.push(WorkspaceCollection {
            name: collection_name,
            dir: dir.to_path_buf(),
            files,
        });
    }

    for subdir in subdirs {
        scan_dir(root, &subdir, out)?;
    }

    Ok(())
}

fn collection_name_for_dir(root: &Path, dir: &Path) -> String {
    if dir == root {
        return root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("default")
            .to_string();
    }
    let rel = dir.strip_prefix(root).unwrap_or(dir);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yap-ws-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scans_folders_as_collections_and_skips_hidden_or_build_dirs() {
        let root = temp_workspace();
        fs::create_dir_all(root.join("users")).unwrap();
        fs::create_dir_all(root.join("api/v1/billing")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();

        fs::write(
            root.join("health.http"),
            "### Health\nGET https://api.test/health\n",
        )
        .unwrap();
        fs::write(
            root.join("users/crud.http"),
            "### List users\nGET https://api.test/users\n\n### Create user\nPOST https://api.test/users\n",
        )
        .unwrap();
        fs::write(
            root.join("api/v1/billing/invoices.rest"),
            "### List invoices\nGET https://api.test/invoices\n",
        )
        .unwrap();
        // Should be ignored:
        fs::write(root.join(".git/ignored.http"), "GET https://ignored.test\n").unwrap();
        fs::write(
            root.join("node_modules/pkg/ignored.http"),
            "GET https://ignored.test\n",
        )
        .unwrap();

        assert!(Workspace::contains_http_files(&root));
        let ws = Workspace::load(&root).unwrap();
        assert_eq!(ws.collections.len(), 3);
        // Root collection comes first, then subfolders alphabetically.
        assert_eq!(ws.collections[0].dir, root);
        assert_eq!(ws.collections[1].name, "api/v1/billing");
        assert_eq!(ws.collections[2].name, "users");
        assert_eq!(ws.request_count(), 4);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolves_nested_folder_targets_and_disambiguates_duplicates() {
        let root = temp_workspace();
        fs::create_dir_all(root.join("api/v1")).unwrap();
        fs::create_dir_all(root.join("api/v2")).unwrap();
        fs::write(
            root.join("api/v1/users.http"),
            "### List\nGET https://api.test/v1/users\n",
        )
        .unwrap();
        fs::write(
            root.join("api/v2/users.http"),
            "### List\nGET https://api.test/v2/users\n",
        )
        .unwrap();
        fs::write(
            root.join("api/v2/admin.http"),
            "### List\nGET https://api.test/v2/admin\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();

        // Bare "List" is ambiguous across 3 requests.
        let err = ws.find_target("List", None).unwrap_err().to_string();
        assert!(err.contains("matches 3 requests"), "{err}");

        // Nested folder qualification works.
        let idx = ws.find_target("api/v1/List", None).unwrap();
        assert_eq!(
            ws.http_request(idx).request.url,
            "https://api.test/v1/users"
        );

        // Collection/file/request disambiguates duplicate names in the same folder.
        let idx = ws.find_target("api/v2/admin/List", None).unwrap();
        assert_eq!(
            ws.http_request(idx).request.url,
            "https://api.test/v2/admin"
        );

        // Scope + file/request also works.
        let idx = ws.find_target("users/List", Some("api/v2")).unwrap();
        assert_eq!(
            ws.http_request(idx).request.url,
            "https://api.test/v2/users"
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn prepares_request_with_env_files_file_vars_and_external_body() {
        let root = temp_workspace();
        let sub = root.join("orders");
        fs::create_dir_all(&sub).unwrap();

        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test", "buyer": "Ada"}}"#,
        )
        .unwrap();
        fs::write(
            root.join(PRIVATE_ENV_FILE),
            r#"{"dev": {"token": "top-secret"}}"#,
        )
        .unwrap();
        fs::write(sub.join("raw.json"), r#"{"literal":"{{not_expanded}}"}"#).unwrap();
        fs::write(sub.join("templated.json"), r#"{"buyer":"{{buyer}}"}"#).unwrap();
        fs::write(
            sub.join("orders.http"),
            "\
@prefix = api/v1

### Create raw
POST {{host}}/{{prefix}}/orders
Authorization: Bearer {{token}}
Content-Type: application/json

< ./raw.json

### Create templated
POST {{host}}/{{prefix}}/orders
Authorization: Bearer {{token}}
Content-Type: application/json

<@ ./templated.json
",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();

        let raw_idx = ws.find_target("Create raw", None).unwrap();
        let raw_prepared = ws
            .prepare_request(raw_idx, Some("dev"), |_| Ok(()))
            .unwrap();
        assert_eq!(raw_prepared.url, "https://dev.test/api/v1/orders");
        assert_eq!(
            raw_prepared.body.as_deref(),
            Some(r#"{"literal":"{{not_expanded}}"}"#)
        );
        assert!(
            raw_prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer top-secret")
        );

        let tpl_idx = ws.find_target("Create templated", None).unwrap();
        let tpl_prepared = ws
            .prepare_request(tpl_idx, Some("dev"), |_| Ok(()))
            .unwrap();
        assert_eq!(tpl_prepared.body.as_deref(), Some(r#"{"buyer":"Ada"}"#));

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn file_level_variables_resolve_even_without_an_environment() {
        let root = temp_workspace();
        fs::write(
            root.join("local.http"),
            "@host = http://127.0.0.1:8080\n\n### Ping\nGET {{host}}/ping\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let idx = ws.find_target("Ping", None).unwrap();
        let prepared = ws.prepare_request(idx, None, |_| Ok(())).unwrap();
        assert_eq!(prepared.url, "http://127.0.0.1:8080/ping");

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn prepare_edited_request_and_save_request_round_trip_with_aligned_spans() {
        let root = temp_workspace();
        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}}"#,
        )
        .unwrap();
        let file_path = root.join("users.http");
        fs::write(
            &file_path,
            "\
@version = v1

### First
GET {{host}}/{{version}}/users
Accept: application/json

### Second
POST {{host}}/{{version}}/users
Content-Type: application/json

{\"name\": \"Ada\"}
",
        )
        .unwrap();

        let mut ws = Workspace::load(&root).unwrap();
        let first_idx = ws.find_target("First", None).unwrap();
        let second_idx = ws.find_target("Second", None).unwrap();

        // Unsaved in-memory edits resolve immediately via prepare_edited_request.
        let mut edited_first = ws.http_request(first_idx).request.clone();
        edited_first.url = "{{host}}/{{version}}/members".into();
        edited_first.headers.push(crate::model::Header {
            name: "X-Custom".into(),
            value: "1".into(),
        });
        let preview = ws
            .prepare_edited_request(first_idx, &edited_first, Some("dev"))
            .unwrap();
        assert_eq!(preview.url, "https://dev.test/v1/members");
        assert!(
            preview
                .headers
                .iter()
                .any(|h| h.name == "X-Custom" && h.value == "1")
        );

        // Save first request (grows by 1 line), then save second request using updated spans.
        ws.save_request(first_idx, &edited_first).unwrap();

        let mut edited_second = ws.http_request(second_idx).request.clone();
        edited_second.method = "PUT".into();
        edited_second.body = Some(Body {
            lang: BodyLang::Json,
            content: "{\n  \"name\": \"Grace\"\n}".into(),
        });
        ws.save_request(second_idx, &edited_second).unwrap();

        let disk = fs::read_to_string(&file_path).unwrap();
        assert!(disk.contains("@version = v1"), "{disk}");
        assert!(disk.contains("GET {{host}}/{{version}}/members"), "{disk}");
        assert!(disk.contains("X-Custom: 1"), "{disk}");
        assert!(disk.contains("PUT {{host}}/{{version}}/users"), "{disk}");
        assert!(disk.contains("\"name\": \"Grace\""), "{disk}");

        // Reloading from disk matches both edits cleanly.
        let reloaded = Workspace::load(&root).unwrap();
        assert_eq!(reloaded.request_count(), 2);
        assert_eq!(
            reloaded.http_request(first_idx).request.url,
            "{{host}}/{{version}}/members"
        );
        assert_eq!(reloaded.http_request(second_idx).request.method, "PUT");

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn sample_http_workspace_loads_and_resolves_every_request() {
        let sample_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/http-sample");
        let ws = Workspace::load(&sample_root).expect("sample workspace loads");
        let col_names: Vec<&str> = ws.collections.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(col_names, vec!["auth", "httpbin", "orders", "users"]);

        let envs = ws.all_envs().unwrap();
        assert_eq!(envs.names(), vec!["demo", "local", "staging"]);
        assert!(envs.warnings.is_empty(), "{:?}", envs.warnings);

        let mut total = 0;
        for (ci, col) in ws.collections.iter().enumerate() {
            for (fi, file) in col.files.iter().enumerate() {
                assert!(
                    file.parsed.warnings.is_empty(),
                    "unexpected warnings in {}: {:?}",
                    file.name,
                    file.parsed.warnings
                );
                for ri in 0..file.parsed.requests.len() {
                    let idx = TargetIndex {
                        collection: ci,
                        file: fi,
                        request: ri,
                    };
                    let prepared = ws
                        .prepare_request(idx, Some("demo"), |_| Ok(()))
                        .unwrap_or_else(|e| {
                            panic!(
                                "failed to prepare {}/{}/{}: {e}",
                                col.name, file.name, file.parsed.requests[ri].request.name
                            )
                        });
                    assert!(
                        !prepared.url.contains("{{"),
                        "unresolved var in {}",
                        prepared.url
                    );
                    total += 1;
                }
            }
        }
        assert!(total >= 15, "expected rich sample suite, got {total}");
    }
}
