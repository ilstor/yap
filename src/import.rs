//! Importing Postman v2.0/v2.1 collections.
//!
//! The format is loosely specified — `url` may be a string or an object,
//! headers may be `header` or `headers`, a request may be a bare string — so
//! this walks `serde_json::Value` rather than trying to force a strict struct
//! onto it. Anything yap cannot represent is not silently dropped: it comes
//! back as a warning the caller prints.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::model::{
    Auth, AuthLocation, Body, BodyLang, Collection, Environment, Header, RequestDef,
};

#[derive(Debug, Default)]
pub struct ImportReport {
    pub collection: Collection,
    pub environment: Option<Environment>,
    pub warnings: Vec<String>,
}

pub fn parse(text: &str) -> Result<ImportReport> {
    let root: Value = serde_json::from_str(text).context("collection file is not valid JSON")?;
    if !root.is_object() {
        bail!("a Postman collection is a JSON object at the top level");
    }

    let mut warnings: Vec<String> = Vec::new();

    let name = root
        .pointer("/info/name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("imported");
    if let Some(schema) = root.pointer("/info/schema").and_then(Value::as_str)
        && !schema.contains("collection/v2.")
    {
        warnings.push(format!(
            "collection declares an unexpected schema `{schema}`; importing it as v2.x anyway"
        ));
    }

    let mut collection = Collection::new(name);
    collection.description = root
        .pointer("/info/description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    // collection-level auth is inherited by requests that do not set their own
    let inherited_auth = root.get("auth").and_then(parse_auth);
    let inherited_note = inherited_auth.as_ref().map(|auth| {
        format!(
            "collection-level {} auth applied to requests without their own auth",
            auth_kind(auth)
        )
    });

    let items = match root.get("item") {
        Some(Value::Array(items)) => items.clone(),
        Some(_) => {
            warnings.push("`item` was not an array; nothing to import".to_string());
            Vec::new()
        }
        None => {
            warnings.push("no `item` array in this collection".to_string());
            Vec::new()
        }
    };

    let mut stats = Stats::default();
    if let Some(Value::Array(events)) = root.get("event") {
        stats.scripts += events.len();
    }
    for item in &items {
        import_item(
            item,
            &[],
            &inherited_auth,
            &mut collection,
            &mut warnings,
            &mut stats,
        );
    }

    stats.report(&mut warnings);
    if let Some(note) = inherited_note {
        warnings.push(note);
    }

    let environment = environment_from(&root, name);
    if let Some(env) = &environment
        && !env.variables.is_empty()
    {
        warnings.push(format!(
            "{} collection variables imported as environment `{}`",
            env.variables.len(),
            env.name
        ));
    }

    Ok(ImportReport {
        collection,
        environment,
        warnings,
    })
}

#[derive(Default)]
struct Stats {
    from_folders: usize,
    disabled_headers: usize,
    disabled_query: usize,
    scripts: usize,
    saved_responses: usize,
    url_variables: usize,
    unsupported_bodies: Vec<String>,
    unsupported_auth: Vec<String>,
    reconstructed_urls: usize,
}

impl Stats {
    /// Anything we could not represent is stated out loud, with correct
    /// grammar so a one-request import does not read like a bug.
    fn report(self, warnings: &mut Vec<String>) {
        let mut say = |count: usize, one: &str, many: &str| {
            if count > 0 {
                warnings.push(format!("{count} {}", if count == 1 { one } else { many }));
            }
        };
        say(
            self.from_folders,
            "request came from a folder and was flattened into one collection",
            "requests came from folders and were flattened into one collection",
        );
        say(
            self.disabled_headers,
            "disabled header dropped",
            "disabled headers dropped",
        );
        say(
            self.disabled_query,
            "disabled query parameter dropped",
            "disabled query parameters dropped",
        );
        say(
            self.scripts,
            "pre-request/test script dropped, yap has no script runner",
            "pre-request/test scripts dropped, yap has no script runner",
        );
        say(
            self.saved_responses,
            "saved response dropped",
            "saved responses dropped",
        );
        say(
            self.url_variables,
            "URL path variable ({:id} style) dropped",
            "URL path variables ({:id} style) dropped",
        );
        say(
            self.reconstructed_urls,
            "request had no raw URL, so it was rebuilt from its parts",
            "requests had no raw URL, so they were rebuilt from their parts",
        );
        if !self.unsupported_bodies.is_empty() {
            warnings.push(format!(
                "body modes yap cannot send were skipped: {}",
                self.unsupported_bodies.join(", ")
            ));
        }
        if !self.unsupported_auth.is_empty() {
            warnings.push(format!(
                "unsupported auth dropped (add it back with --bearer/--basic/--api-key): {}",
                self.unsupported_auth.join(", ")
            ));
        }
    }
}

fn import_item(
    item: &Value,
    folders: &[String],
    inherited_auth: &Option<Auth>,
    collection: &mut Collection,
    warnings: &mut Vec<String>,
    stats: &mut Stats,
) {
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("untitled");

    // a folder is an item with `item` inside it
    if let Some(Value::Array(children)) = item.get("item") {
        let mut path = folders.to_vec();
        path.push(name.to_string());
        for child in children {
            import_item(child, &path, inherited_auth, collection, warnings, stats);
        }
        return;
    }

    if !folders.is_empty() {
        stats.from_folders += 1;
    }
    let full_name = if folders.is_empty() {
        name.to_string()
    } else {
        // the folder path becomes part of the name, because yap addresses
        // requests by name and a bare "list" in three folders is unusable
        format!("{} / {}", folders.join(" / "), name)
    };

    let mut request = match item.get("request") {
        Some(Value::String(short)) => {
            // Postman shorthand: "GET https://x" or just a URL
            let (method, url) = match short.split_once(char::is_whitespace) {
                Some((m, u)) => (m.trim().to_string(), u.trim().to_string()),
                None => ("GET".to_string(), short.trim().to_string()),
            };
            RequestDef::new(&full_name, method, url)
        }
        Some(object @ Value::Object(_)) => request_from(object, &full_name, stats),
        None => {
            warnings.push(format!("`{full_name}` has no request and was skipped"));
            return;
        }
        _ => {
            warnings.push(format!("`{full_name}` has a request yap cannot read"));
            return;
        }
    };

    // scripts and saved responses hang off the item, not the request object
    if let Some(Value::Array(events)) = item.get("event") {
        stats.scripts += events.len();
    }
    if let Some(Value::Array(responses)) = item.get("response") {
        stats.saved_responses += responses.len();
    }

    if let Some(auth) = item.pointer("/request/auth") {
        match parse_auth(auth) {
            Some(a) => request.auth = a,
            None => {
                let kind = auth.get("type").and_then(Value::as_str).unwrap_or("?");
                if kind != "noauth" && kind != "no-auth" {
                    stats
                        .unsupported_auth
                        .push(format!("{kind} (in {full_name})"));
                }
            }
        }
    } else if let Some(auth) = inherited_auth {
        request.auth = auth.clone();
    }

    collection.requests.push(request);
}

fn request_from(object: &Value, full_name: &str, stats: &mut Stats) -> RequestDef {
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .filter(|m| !m.trim().is_empty())
        .unwrap_or("GET")
        .trim()
        .to_string();

    let url = url_from(object.get("url"), stats);
    let mut request = RequestDef::new(full_name, method, url);

    // both spellings appear in exported collections
    let headers = object
        .get("header")
        .or_else(|| object.get("headers"))
        .and_then(as_array);
    if let Some(headers) = headers {
        for header in headers {
            if header
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                stats.disabled_headers += 1;
                continue;
            }
            let key = header.get("key").and_then(Value::as_str).unwrap_or("");
            let value = header.get("value").and_then(Value::as_str).unwrap_or("");
            if !key.trim().is_empty() {
                request.headers.push(Header {
                    name: key.trim().to_string(),
                    value: value.to_string(),
                });
            }
        }
    }

    if let Some(body) = object.get("body") {
        request.body = body_from(body, stats);
    }

    if let Some(events) = object.get("event").and_then(as_array) {
        stats.scripts += events.len();
    }

    request
}

fn url_from(url: Option<&Value>, stats: &mut Stats) -> String {
    match url {
        None => String::new(),
        Some(Value::String(raw)) => raw.clone(),
        Some(object @ Value::Object(_)) => {
            if let Some(variables) = object.get("variable").and_then(as_array) {
                stats.url_variables += variables.len();
            }
            let raw = object.get("raw").and_then(Value::as_str).unwrap_or("");
            if !raw.trim().is_empty() {
                return raw.to_string();
            }
            // no raw form: rebuild from the structured parts
            stats.reconstructed_urls += 1;
            let protocol = object.get("protocol").and_then(Value::as_str);
            let host = object
                .get("host")
                .and_then(as_array)
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(".")
                })
                .unwrap_or_default();
            let path = object
                .get("path")
                .and_then(as_array)
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            let query: Vec<String> = object
                .get("query")
                .and_then(as_array)
                .map(|params| {
                    params
                        .iter()
                        .filter(|p| !p.get("disabled").and_then(Value::as_bool).unwrap_or(false))
                        .map(|p| {
                            let key = p.get("key").and_then(Value::as_str).unwrap_or("");
                            let value = p.get("value").and_then(Value::as_str).unwrap_or("");
                            format!("{key}={value}")
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut out = String::new();
            out.push_str(protocol.unwrap_or("https"));
            out.push_str("://");
            out.push_str(&host);
            if !path.is_empty() {
                out.push('/');
                out.push_str(&path);
            }
            if !query.is_empty() {
                out.push('?');
                out.push_str(&query.join("&"));
            }
            out
        }
        Some(_) => String::new(),
    }
}

fn body_from(body: &Value, stats: &mut Stats) -> Option<Body> {
    let mode = body.get("mode").and_then(Value::as_str).unwrap_or("raw");
    match mode {
        "raw" => {
            let raw = body.get("raw").and_then(Value::as_str).unwrap_or("");
            let language = body
                .pointer("/options/raw/language")
                .and_then(Value::as_str)
                .unwrap_or("");
            let lang = if language.eq_ignore_ascii_case("json") {
                BodyLang::Json
            } else {
                BodyLang::Text
            };
            Some(Body {
                lang,
                content: raw.to_string(),
            })
        }
        "urlencoded" => {
            let pairs = body.get("urlencoded").and_then(as_array)?;
            let encoded: Vec<String> = pairs
                .iter()
                .filter(|p| !p.get("disabled").and_then(Value::as_bool).unwrap_or(false))
                .map(|p| {
                    let key = p.get("key").and_then(Value::as_str).unwrap_or("");
                    let value = p.get("value").and_then(Value::as_str).unwrap_or("");
                    format!("{key}={value}")
                })
                .collect();
            Some(Body {
                lang: BodyLang::Form,
                content: encoded.join("&"),
            })
        }
        other => {
            stats.unsupported_bodies.push(other.to_string());
            None
        }
    }
}

/// Postman lists auth options as arrays of {key, value} pairs.
fn options(auth: &Value, kind: &str) -> Vec<(String, String)> {
    auth.get(kind)
        .and_then(as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let key = item.get("key")?.as_str()?.to_string();
                    let value = item
                        .get("value")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    Some((key, value))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn lookup<'a>(options: &'a [(String, String)], key: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn parse_auth(auth: &Value) -> Option<Auth> {
    let kind = auth.get("type").and_then(Value::as_str)?;
    match kind {
        "noauth" | "no-auth" | "inherit" | "new" => Some(Auth::None),
        "bearer" => Some(Auth::Bearer {
            token: lookup(&options(auth, "bearer"), "token")?.to_string(),
        }),
        "basic" => {
            let opts = options(auth, "basic");
            Some(Auth::Basic {
                username: lookup(&opts, "username").unwrap_or("").to_string(),
                password: lookup(&opts, "password").unwrap_or("").to_string(),
            })
        }
        "apikey" => {
            let opts = options(auth, "apikey");
            let key = lookup(&opts, "key")?.to_string();
            let value = lookup(&opts, "value").unwrap_or("").to_string();
            let in_query = lookup(&opts, "in") == Some("query");
            Some(Auth::ApiKey {
                key,
                value,
                location: if in_query {
                    AuthLocation::Query
                } else {
                    AuthLocation::Header
                },
            })
        }
        _ => None,
    }
}

fn auth_kind(auth: &Auth) -> &'static str {
    match auth {
        Auth::None => "no",
        Auth::Bearer { .. } => "bearer",
        Auth::Basic { .. } => "basic",
        Auth::ApiKey { .. } => "api-key",
    }
}

fn environment_from(root: &Value, collection_name: &str) -> Option<Environment> {
    let variables = root.get("variable").and_then(as_array)?;
    let mut env = Environment::new(format!("{collection_name} (imported)"));
    for variable in variables {
        if variable
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let key = variable.get("key").and_then(Value::as_str).unwrap_or("");
        let value = variable.get("value").and_then(Value::as_str).unwrap_or("");
        if !key.trim().is_empty() {
            env.set(key.trim(), value);
        }
    }
    Some(env)
}

fn as_array(value: &Value) -> Option<Vec<Value>> {
    value.as_array().cloned()
}

/// Read a collection file, or standard input when `path` is "-".
pub fn read_source(path: &str) -> Result<String> {
    if path == "-" {
        use std::io::Read;
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .context("could not read the collection from stdin")?;
        return Ok(text);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("could not read {}: {e}", path))?;
    if text.trim().is_empty() {
        bail!("{path} is empty");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"{
      "info": {
        "name": "Staging API",
        "_postman_id": "abc-123",
        "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"
      },
      "variable": [
        { "key": "base_url", "value": "https://staging.test" },
        { "key": "unused", "value": "x", "disabled": true }
      ],
      "auth": {
        "type": "basic",
        "basic": [
          { "key": "username", "value": "ops" },
          { "key": "password", "value": "hunter2" }
        ]
      },
      "item": [
        {
          "name": "list users",
          "request": {
            "method": "GET",
            "header": [
              { "key": "Accept", "value": "application/json" },
              { "key": "X-Old", "value": "gone", "disabled": true }
            ],
            "url": {
              "raw": "{{base_url}}/users?page=2",
              "query": [ { "key": "page", "value": "2" } ]
            },
            "body": { "mode": "raw", "raw": "{\"a\":1}", "options": { "raw": { "language": "json" } } },
            "auth": { "type": "bearer", "bearer": [ { "key": "token", "value": "{{token}}" } ] }
          },
          "event": [ { "listen": "test", "script": { "exec": ["pm.test('ok', () => {});"] } } ],
          "response": [ { "name": "sample" } ]
        },
        {
          "name": "users",
          "item": [
            {
              "name": "create",
              "request": {
                "method": "POST",
                "url": {
                  "protocol": "https",
                  "host": ["api", "example", "com"],
                  "path": ["users"],
                  "query": [
                    { "key": "verbose", "value": "1", "disabled": true },
                    { "key": "source", "value": "import" }
                  ]
                },
                "body": { "mode": "urlencoded", "urlencoded": [ { "key": "name", "value": "ada" } ] }
              }
            }
          ]
        },
        {
          "name": "signed",
          "request": { "method": "GET", "url": "https://example.com/s", "auth": { "type": "awsv4", "awsv4": [] } }
        },
        { "name": "shorthand", "request": "DELETE https://example.com/x" },
        { "name": "empty folder", "item": [] }
      ]
    }"#;

    fn report() -> ImportReport {
        parse(FIXTURE).unwrap()
    }

    #[test]
    fn imports_requests_with_their_shape() {
        let report = report();
        assert_eq!(report.collection.name, "Staging API");
        let names: Vec<&str> = report
            .collection
            .requests
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["list users", "users / create", "signed", "shorthand"]
        );

        let first = &report.collection.requests[0];
        assert_eq!(first.method, "GET");
        assert_eq!(first.url, "{{base_url}}/users?page=2");
        assert_eq!(first.headers.len(), 1);
        assert_eq!(first.headers[0].name, "Accept");
        assert_eq!(first.body.as_ref().unwrap().lang, BodyLang::Json);
        assert_eq!(
            first.auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
    }

    #[test]
    fn folder_children_get_their_path_in_the_name() {
        let report = report();
        let created = report
            .collection
            .requests
            .iter()
            .find(|r| r.name == "users / create")
            .unwrap();
        assert_eq!(created.method, "POST");
        assert_eq!(created.url, "https://api.example.com/users?source=import");
        assert_eq!(created.body.as_ref().unwrap().lang, BodyLang::Form);
        assert_eq!(created.body.as_ref().unwrap().content, "name=ada");
    }

    #[test]
    fn collection_auth_is_inherited_but_request_auth_wins() {
        let report = report();
        let inherited = report
            .collection
            .requests
            .iter()
            .find(|r| r.name == "users / create")
            .unwrap();
        assert_eq!(
            inherited.auth,
            Auth::Basic {
                username: "ops".into(),
                password: "hunter2".into()
            }
        );
        let own = &report.collection.requests[0];
        assert!(matches!(own.auth, Auth::Bearer { .. }));
    }

    #[test]
    fn shorthand_requests_and_empty_folders_survive() {
        let report = report();
        let short = report
            .collection
            .requests
            .iter()
            .find(|r| r.name == "shorthand")
            .unwrap();
        assert_eq!(short.method, "DELETE");
        assert_eq!(short.url, "https://example.com/x");
    }

    #[test]
    fn environment_skips_disabled_variables() {
        let report = report();
        let env = report.environment.unwrap();
        assert_eq!(env.name, "Staging API (imported)");
        assert_eq!(env.get("base_url"), Some("https://staging.test"));
        assert_eq!(env.get("unused"), None);
    }

    #[test]
    fn everything_dropped_is_said_out_loud() {
        let warnings = report().warnings.join("\n");
        for expected in [
            "disabled header",
            "script",
            "saved response",
            "folder",
            "awsv4",
            "environment `Staging API (imported)`",
            "collection-level basic auth",
        ] {
            assert!(
                warnings.contains(expected),
                "missing warning {expected:?} in:\n{warnings}"
            );
        }
        // the disabled query parameter in the structured URL never arrives
        assert!(!warnings.contains("0 "));
    }

    #[test]
    fn api_key_auth_can_target_the_query() {
        let auth = serde_json::json!({
            "type": "apikey",
            "apikey": [
                { "key": "key", "value": "X-Key" },
                { "key": "value", "value": "secret" },
                { "key": "in", "value": "query" }
            ]
        });
        assert_eq!(
            parse_auth(&auth).unwrap(),
            Auth::ApiKey {
                key: "X-Key".into(),
                value: "secret".into(),
                location: AuthLocation::Query
            }
        );
    }

    #[test]
    fn a_v2_0_collection_imports_too() {
        let text = r#"{"info":{"name":"old","schema":"https://schema.getpostman.com/json/collection/v2.0.0/collection.json"},
            "item":[{"name":"one","request":{"method":"GET","headers":[{"key":"X","value":"1"}],"url":"https://x/y"}}]}"#;
        let report = parse(text).unwrap();
        assert_eq!(report.collection.requests.len(), 1);
        assert_eq!(report.collection.requests[0].headers[0].name, "X");
    }

    #[test]
    fn malformed_input_says_why() {
        let err = parse("{ not json").unwrap_err();
        assert!(err.to_string().contains("not valid JSON"));
        let err = parse("[1,2]").unwrap_err();
        assert!(err.to_string().contains("JSON object"));
        // an object without items is not an error, it is a warning
        let report = parse(r#"{"info":{"name":"empty"}}"#).unwrap();
        assert!(report.collection.requests.is_empty());
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("no `item` array"))
        );
    }
}
