//! Where yap keeps its data and how it gets there safely.
//!
//! Layout, rooted at `$YAP_HOME` or `~/.config/yap`:
//!
//! ```text
//! collections/<slug>.json   one file per collection, requests inline
//! envs/<slug>.json          one file per environment
//! history.jsonl             append-only log of executed requests
//! ```
//!
//! Every write goes through `write_atomic`: temp file in the same directory,
//! then rename. A crash mid-write leaves the previous file intact instead of a
//! half-written one we cannot parse.

use std::fs;
use std::path::{Path, PathBuf};

use crate::model::{Collection, Environment};

pub const HISTORY_FILE: &str = "history.jsonl";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("no collection named `{name}`")]
    CollectionNotFound { name: String },
    #[error("no environment named `{name}`")]
    EnvironmentNotFound { name: String },
    #[error("`{path}` is not valid yap data: {source}")]
    Corrupt {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not locate a config directory; set YAP_HOME to choose one")]
    NoConfigDir,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// `YAP_HOME` wins so tests (and people who want their collections in a
    /// repo) can point yap anywhere without touching the home directory.
    pub fn resolve() -> Result<Store> {
        match std::env::var_os("YAP_HOME") {
            Some(home) if !home.as_os_str().is_empty() => Ok(Store {
                root: PathBuf::from(home),
            }),
            _ => {
                let base = dirs::config_dir().ok_or(StoreError::NoConfigDir)?;
                Ok(Store {
                    root: base.join("yap"),
                })
            }
        }
    }

    /// Used by tests to point a `Store` at a scratch directory.
    #[cfg(test)]
    pub fn at(root: impl AsRef<Path>) -> Store {
        Store {
            root: root.as_ref().to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn collections_dir(&self) -> PathBuf {
        self.root.join("collections")
    }

    pub fn envs_dir(&self) -> PathBuf {
        self.root.join("envs")
    }

    pub fn history_path(&self) -> PathBuf {
        self.root.join(HISTORY_FILE)
    }

    pub fn ensure_layout(&self) -> Result<()> {
        fs::create_dir_all(self.collections_dir())?;
        fs::create_dir_all(self.envs_dir())?;
        Ok(())
    }

    // ---- collections -------------------------------------------------------

    pub fn collection_path(&self, slug: &str) -> PathBuf {
        self.collections_dir().join(format!("{slug}.json"))
    }

    pub fn list_collections(&self) -> Result<Vec<Collection>> {
        let dir = self.collections_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut entries = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_string());
                }
            }
        }
        names.sort();
        for slug in names {
            entries.push(self.load_collection(&slug)?);
        }
        Ok(entries)
    }

    pub fn load_collection(&self, slug: &str) -> Result<Collection> {
        let path = self.collection_path(slug);
        if !path.is_file() {
            return Err(StoreError::CollectionNotFound {
                name: slug.to_string(),
            });
        }
        read_json(&path)
    }

    pub fn save_collection(&self, collection: &Collection) -> Result<PathBuf> {
        let slug = slugify(&collection.name);
        let path = self.collection_path(&slug);
        write_json(&path, collection)?;
        Ok(path)
    }

    pub fn delete_collection(&self, slug: &str) -> Result<bool> {
        let path = self.collection_path(slug);
        if path.is_file() {
            fs::remove_file(path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    // ---- environments ------------------------------------------------------

    pub fn env_path(&self, slug: &str) -> PathBuf {
        self.envs_dir().join(format!("{slug}.json"))
    }

    pub fn list_envs(&self) -> Result<Vec<Environment>> {
        let dir = self.envs_dir();
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut names: Vec<String> = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_string());
                }
            }
        }
        names.sort();
        let mut entries = Vec::new();
        for slug in names {
            entries.push(self.load_env(&slug)?);
        }
        Ok(entries)
    }

    pub fn load_env(&self, slug: &str) -> Result<Environment> {
        let path = self.env_path(slug);
        if !path.is_file() {
            return Err(StoreError::EnvironmentNotFound {
                name: slug.to_string(),
            });
        }
        read_json(&path)
    }

    pub fn save_env(&self, env: &Environment) -> Result<PathBuf> {
        let slug = slugify(&env.name);
        let path = self.env_path(&slug);
        write_json(&path, env)?;
        Ok(path)
    }

    pub fn delete_env(&self, slug: &str) -> Result<bool> {
        let path = self.env_path(slug);
        if path.is_file() {
            fs::remove_file(path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|source| StoreError::Corrupt {
        path: path.display().to_string(),
        source,
    })
}

fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| StoreError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    write_atomic(path, text.as_bytes())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("data")
        .to_string();
    let tmp = path.with_extension(format!("{file_name}.tmp"));
    {
        let mut f = fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Turn a human name into a filesystem- and CLI-safe key. Unicode letters are
/// kept (they are valid in names), separators collapse to a single `-`.
pub fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut pending_sep = false;
    for ch in input.trim().chars() {
        if ch.is_alphanumeric() {
            if !out.is_empty() && pending_sep {
                out.push('-');
            }
            out.extend(ch.to_lowercase());
            pending_sep = false;
        } else if ch.is_whitespace() || matches!(ch, '-' | '_' | '/' | '.' | ':') {
            pending_sep = !out.is_empty();
        }
    }
    if out.is_empty() {
        return "untitled".to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RequestDef;

    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new() -> TmpDir {
            let path = std::env::temp_dir().join(format!("yap-test-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            TmpDir(path)
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn slugify_normalizes_names() {
        assert_eq!(slugify("Get Users!!"), "get-users");
        assert_eq!(slugify("  spaced   out  "), "spaced-out");
        assert_eq!(slugify("API/v2 Search"), "api-v2-search");
        assert_eq!(slugify("Ünïcödé Req"), "ünïcödé-req");
        assert_eq!(slugify("///"), "untitled");
    }

    #[test]
    fn collection_round_trips_and_deletes() {
        let tmp = TmpDir::new();
        let store = Store::at(&tmp.0);
        store.ensure_layout().unwrap();

        let mut c = Collection::new("My API");
        c.requests.push(RequestDef::new(
            "list users",
            "GET",
            "https://example.com/users",
        ));
        let path = store.save_collection(&c).unwrap();
        assert!(path.ends_with("my-api.json"));

        let loaded = store.load_collection("my-api").unwrap();
        assert_eq!(loaded, c);
        assert_eq!(store.list_collections().unwrap().len(), 1);

        assert!(store.delete_collection("my-api").unwrap());
        assert!(!store.delete_collection("my-api").unwrap());
        assert!(store.list_collections().unwrap().is_empty());
    }

    #[test]
    fn missing_collection_is_a_typed_error() {
        let tmp = TmpDir::new();
        let store = Store::at(&tmp.0);
        store.ensure_layout().unwrap();
        let err = store.load_collection("nope").unwrap_err();
        assert!(matches!(err, StoreError::CollectionNotFound { .. }));
        assert!(err.to_string().contains("nope"));
    }

    #[test]
    fn corrupt_file_reports_its_path() {
        let tmp = TmpDir::new();
        let store = Store::at(&tmp.0);
        store.ensure_layout().unwrap();
        fs::write(store.collection_path("bad"), "{ not json").unwrap();
        let err = store.load_collection("bad").unwrap_err();
        match err {
            StoreError::Corrupt { path, .. } => assert!(path.contains("bad.json")),
            other => panic!("expected Corrupt, got {other:?}"),
        }
    }

    #[test]
    fn atomic_write_leaves_no_temp_file() {
        let tmp = TmpDir::new();
        let store = Store::at(&tmp.0);
        store.ensure_layout().unwrap();
        let mut e = Environment::new("dev");
        e.set("token", "abc");
        store.save_env(&e).unwrap();
        store.save_env(&e).unwrap();
        let leftovers: Vec<_> = fs::read_dir(store.envs_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );
        assert_eq!(store.load_env("dev").unwrap().get("token"), Some("abc"));
    }
}
