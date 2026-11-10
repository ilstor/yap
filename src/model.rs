//! The persisted shape of everything yap knows about: collections, requests,
//! environments, and recorded responses.
//!
//! Invariants worth preserving:
//! - headers/query/variables are ordered `Vec`s, never maps. Order matters when
//!   comparing against what actually goes on the wire, and duplicate keys are
//!   legal HTTP.
//! - every request carries an opaque `id` so a rename never breaks a reference,
//!   while the human-facing lookup key is always the slug of its name.

use serde::{Deserialize, Serialize};

pub type Id = String;

/// Bump when the on-disk layout changes incompatibly.
pub const SCHEMA_VERSION: u32 = 1;

fn default_timeout_ms() -> u64 {
    30_000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyLang {
    #[default]
    Text,
    Json,
    Form,
}

/// A body is always kept as source text. `lang` decides the Content-Type we
/// imply when the user did not set one explicitly, and whether we validate the
/// body as JSON before sending it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Body {
    #[serde(default)]
    pub lang: BodyLang,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthLocation {
    #[default]
    Header,
    Query,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    #[default]
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        #[serde(default)]
        #[serde(rename = "in")]
        location: AuthLocation,
    },
}

impl Auth {
    pub fn is_none(&self) -> bool {
        matches!(self, Auth::None)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestDef {
    pub id: Id,
    pub name: String,
    pub method: String,
    pub url: String,
    pub headers: Vec<Header>,
    pub query: Vec<(String, String)>,
    pub body: Option<Body>,
    pub auth: Auth,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
}

impl Default for RequestDef {
    fn default() -> Self {
        RequestDef {
            id: String::new(),
            name: String::new(),
            method: "GET".to_string(),
            url: String::new(),
            headers: Vec::new(),
            query: Vec::new(),
            body: None,
            auth: Auth::None,
            timeout_ms: default_timeout_ms(),
            follow_redirects: true,
        }
    }
}

impl RequestDef {
    pub fn new(name: impl Into<String>, method: impl Into<String>, url: impl Into<String>) -> Self {
        RequestDef {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: name.into(),
            method: method.into(),
            url: url.into(),
            ..Default::default()
        }
    }

    /// Content-Type the user set by hand, if any (case-insensitive lookup).
    pub fn explicit_content_type(&self) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub schema: u32,
    pub name: String,
    pub description: String,
    pub requests: Vec<RequestDef>,
}

impl Default for Collection {
    fn default() -> Self {
        Collection {
            schema: SCHEMA_VERSION,
            name: String::new(),
            description: String::new(),
            requests: Vec::new(),
        }
    }
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Collection {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn find_mut(&mut self, needle: &str) -> Option<&mut RequestDef> {
        self.requests
            .iter_mut()
            .find(|r| Self::lookup_match(r, needle) || r.id == needle)
    }

    /// Returns the index of the request matching `needle`, or `None`.
    pub fn find_index(&self, needle: &str) -> Option<usize> {
        self.requests
            .iter()
            .position(|r| Self::lookup_match(r, needle) || r.id == needle)
    }

    fn lookup_match(r: &RequestDef, needle: &str) -> bool {
        r.name == needle || crate::store::slugify(&r.name) == needle
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub name: String,
    pub variables: Vec<(String, String)>,
}

impl Default for Environment {
    fn default() -> Self {
        Environment {
            name: String::new(),
            variables: Vec::new(),
        }
    }
}

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Environment {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.variables
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Set wins over existing entries rather than appending a shadow.
    pub fn set(&mut self, key: &str, value: &str) {
        match self.variables.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.variables.push((key.to_string(), value.to_string())),
        }
    }
}

/// What the response body looks like after we sniff it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    Empty,
    Text,
    Binary,
}

/// A single executed request. Written to history and printed by `yap run`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResponseRecord {
    pub timestamp: String,
    pub request_ref: String,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub elapsed_ms: u128,
    pub size_bytes: u64,
    pub headers: Vec<(String, String)>,
    pub content_type: Option<String>,
    pub body_kind: BodyKind,
    pub body: String,
    /// Where the response settled. Only differs from `url` when a redirect was followed.
    pub final_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_defaults_are_sane() {
        let r = RequestDef::new("get users", "GET", "https://example.com/users");
        assert_eq!(r.method, "GET");
        assert!(r.follow_redirects);
        assert_eq!(r.timeout_ms, 30_000);
        assert!(!r.id.is_empty());
        assert!(r.auth.is_none());
    }

    #[test]
    fn json_round_trips_through_collection() {
        let mut c = Collection::new("demo");
        let mut r = RequestDef::new("get users", "GET", "https://example.com/users");
        r.headers.push(Header {
            name: "Accept".into(),
            value: "application/json".into(),
        });
        r.query.push(("q".into(), "a b".into()));
        r.query.push(("q".into(), "dup".into()));
        r.auth = Auth::Bearer {
            token: "{{token}}".into(),
        };
        c.requests.push(r);

        let text = serde_json::to_string(&c).unwrap();
        let back: Collection = serde_json::from_str(&text).unwrap();
        assert_eq!(c, back);
        // duplicate query keys survive the trip
        assert_eq!(back.requests[0].query.len(), 2);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let c: Collection = serde_json::from_str(r#"{"name":"partial"}"#).unwrap();
        assert_eq!(c.schema, SCHEMA_VERSION);
        assert!(c.requests.is_empty());
    }

    #[test]
    fn collection_lookup_matches_name_or_slug() {
        let mut c = Collection::new("demo");
        c.requests
            .push(RequestDef::new("Get Users!!", "GET", "https://example.com"));
        for needle in ["Get Users!!", "get-users", &c.requests[0].id.clone()] {
            assert!(c.find_index(needle).is_some(), "should match {needle}");
        }
        assert!(c.find_index("nope").is_none());
    }

    #[test]
    fn explicit_content_type_is_case_insensitive() {
        let mut r = RequestDef::new("x", "POST", "http://x");
        r.headers.push(Header {
            name: "Content-Type".into(),
            value: "application/xml".into(),
        });
        assert_eq!(r.explicit_content_type(), Some("application/xml"));
    }

    #[test]
    fn environment_set_overwrites_in_place() {
        let mut e = Environment::new("dev");
        e.set("token", "a");
        e.set("other", "b");
        e.set("token", "c");
        assert_eq!(e.get("token"), Some("c"));
        assert_eq!(e.variables.len(), 2);
    }
}
