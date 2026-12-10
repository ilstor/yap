//! Turning a stored request into a wire request, and back again.
//!
//! `prepare` is pure: it resolves templates, merges query parameters, folds
//! auth into headers/query and implies a Content-Type. `send` is the only place
//! that touches the network. Keeping that line clean means the interesting
//! behaviour (auth, variables, query merging) is testable without internet.

use std::time::{Duration, Instant};

use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};

use crate::debug_log::{self, DebugLog};
use crate::model::{
    Auth, AuthLocation, BodyKind, BodyLang, Environment, Header, RequestDef, ResponseRecord,
};
use crate::template;

#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    #[error(transparent)]
    Template(#[from] template::Unresolved),
    #[error("`{url}` is not a valid URL: {source}")]
    Url {
        url: String,
        #[source]
        source: url::ParseError,
    },
    #[error("`{0}` is not a valid header name")]
    InvalidHeaderName(String),
    #[error("`{0}` is not a valid HTTP method")]
    InvalidMethod(String),
    #[error("`{name}` has a value that is not valid in a header")]
    InvalidHeaderValue { name: String },
    #[error("request body is marked as JSON but does not parse: {source}")]
    InvalidJsonBody {
        #[source]
        source: serde_json::Error,
    },
    #[error("invalid proxy configuration: {0}")]
    InvalidProxy(String),
}

pub type Result<T> = std::result::Result<T, PrepareError>;

/// A request with every variable resolved, ready to put on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<Header>,
    pub body: Option<String>,
    pub timeout_ms: u64,
    pub follow_redirects: bool,
    pub proxy: Option<String>,
}

pub fn prepare(req: &RequestDef, env: &Environment) -> Result<PreparedRequest> {
    prepare_inner(req, env, true)
}

/// Like [`prepare`], but leaves `req.body` verbatim without `{{var}}`
/// substitution (used for JetBrains `< ./file` raw body references).
pub fn prepare_raw_body(req: &RequestDef, env: &Environment) -> Result<PreparedRequest> {
    prepare_inner(req, env, false)
}

fn prepare_inner(
    req: &RequestDef,
    env: &Environment,
    render_body: bool,
) -> Result<PreparedRequest> {
    // Every field is rendered before the result is looked at, so one run names
    // every variable that still needs a value instead of one per retry.
    let mut holes = template::Holes::default();

    let url_text = holes.render(&req.url, env);
    let header_pairs: Vec<(String, String)> = req
        .headers
        .iter()
        .map(|h| (h.name.clone(), h.value.clone()))
        .collect();
    let mut headers: Vec<Header> = holes
        .pairs(&header_pairs, env)
        .into_iter()
        .map(|(name, value)| Header { name, value })
        .collect();
    let query_pairs = holes.pairs(&req.query, env);
    let body_text = req.body.as_ref().map(|b| {
        if render_body {
            holes.render(&b.content, env)
        } else {
            b.content.clone()
        }
    });
    // Auth is resolved into plain headers/query so what --dry-run prints is
    // exactly what goes out.
    let auth = render_auth(&req.auth, &mut holes, env);
    let auth_query = apply_auth(&auth, &mut headers)?;

    let proxy_host_raw = lookup_env_ci(env, "http_proxy_host").map(|v| holes.render(v, env));
    let proxy_port_raw = lookup_env_ci(env, "http_proxy_port").map(|v| holes.render(v, env));

    holes.finish()?;

    normalize_basic_auth_headers(&mut headers);

    let mut url = Url::parse(&url_text).map_err(|source| PrepareError::Url {
        url: url_text,
        source,
    })?;
    for (k, v) in query_pairs {
        url.query_pairs_mut().append_pair(&k, &v);
    }
    if let Some((k, v)) = auth_query {
        url.query_pairs_mut().append_pair(&k, &v);
    }

    let body = match (req.body.as_ref(), body_text) {
        (Some(definition), Some(text)) => {
            if definition.lang == BodyLang::Json && !text.trim().is_empty() {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|source| PrepareError::InvalidJsonBody { source })?;
            }
            Some(text)
        }
        _ => None,
    };

    if body.as_ref().is_some_and(|b| !b.is_empty())
        && req.explicit_content_type().is_none()
        && let Some(ct) = implied_content_type(req.body.as_ref().map(|b| b.lang))
    {
        headers.push(Header {
            name: "Content-Type".into(),
            value: ct.into(),
        });
    }

    // Validate header names here rather than at send time: --dry-run should
    // fail exactly the way a real send would.
    to_header_map(&headers)?;

    let method = Method::from_bytes(req.method.trim().as_bytes())
        .map_err(|_| PrepareError::InvalidMethod(req.method.clone()))?;
    let proxy = if is_localhost_url(url.as_str()) {
        None
    } else {
        resolve_proxy(proxy_host_raw.as_deref(), proxy_port_raw.as_deref())?
    };

    Ok(PreparedRequest {
        method,
        url: url.to_string(),
        headers,
        body,
        timeout_ms: req.timeout_ms,
        follow_redirects: req.follow_redirects,
        proxy,
    })
}

/// Look up an environment variable by exact name first, falling back to an
/// ASCII case-insensitive match.
fn lookup_env_ci<'a>(env: &'a Environment, key: &str) -> Option<&'a str> {
    env.get(key).or_else(|| {
        env.variables
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    })
}

/// Normalize JetBrains-style Basic auth headers (`Authorization: Basic user pass`
/// or `Authorization: Basic user:pass`) into standard Base64 (`Basic <b64>`).
/// Values that are already Base64-encoded (no `:` and no whitespace) are kept
/// verbatim.
fn normalize_basic_auth_headers(headers: &mut [Header]) {
    for header in headers {
        if !header.name.eq_ignore_ascii_case("authorization")
            && !header.name.eq_ignore_ascii_case("proxy-authorization")
        {
            continue;
        }
        if let Some(encoded) = normalize_basic_auth_value(&header.value) {
            header.value = encoded;
        }
    }
}

fn normalize_basic_auth_value(value: &str) -> Option<String> {
    let trimmed_start = value.trim_start();
    let scheme = trimmed_start.get(..5)?;
    let after_scheme = trimmed_start.get(5..)?;
    if !scheme.eq_ignore_ascii_case("basic")
        || !after_scheme.starts_with(|c: char| c.is_ascii_whitespace())
    {
        return None;
    }
    let rest = after_scheme.trim_start();
    if rest.is_empty() {
        return None;
    }

    let colon_idx = rest.find(':');
    let ws_idx = rest.find(char::is_whitespace);

    // Base64 never contains `:` or whitespace, so either unambiguously marks
    // plaintext credentials rather than an already-encoded token.
    let raw_credentials = match (colon_idx, ws_idx) {
        (Some(c), Some(w)) if c < w => rest.to_string(),
        (Some(_), None) => rest.to_string(),
        (_, Some(w)) => {
            let username = &rest[..w];
            let password = rest[w..].trim_start();
            format!("{username}:{password}")
        }
        (None, None) => return None,
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(raw_credentials);
    Some(format!("Basic {encoded}"))
}

/// Return `true` if `host` refers to localhost, a `*.localhost` subdomain
/// (RFC 6761), an IPv4/IPv6 loopback address (`127.0.0.0/8`, `::1`,
/// `::ffff:127.0.0.0/104`), or a local unspecified address (`0.0.0.0`, `::`,
/// `::ffff:0.0.0.0`).
pub fn is_localhost_host(raw_host: &str) -> bool {
    let host = raw_host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.is_empty() {
        return false;
    }

    let name = host.trim_end_matches('.').to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }

    if let Ok(v4) = host.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback() || v4.is_unspecified();
    }

    if let Ok(v6) = host.parse::<std::net::Ipv6Addr>() {
        if v6.is_loopback() || v6.is_unspecified() {
            return true;
        }
        if let Some(v4) = v6.to_ipv4_mapped() {
            return v4.is_loopback() || v4.is_unspecified();
        }
    }

    false
}

/// Return `true` if `url` targets a localhost or loopback host that must never
/// be routed through a proxy.
pub fn is_localhost_url(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(is_localhost_host))
        .unwrap_or(false)
}

/// Build an environment-specific proxy URL from `http_proxy_host` and
/// `http_proxy_port` when present in `env`.
fn resolve_proxy(host_raw: Option<&str>, port_raw: Option<&str>) -> Result<Option<String>> {
    let host = host_raw.map(str::trim).filter(|s| !s.is_empty());
    let port_raw = port_raw.map(str::trim).filter(|s| !s.is_empty());

    let Some(host) = host else {
        return Ok(None);
    };

    let port = match port_raw {
        Some(raw) => {
            let parsed: u16 = raw
                .parse()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| PrepareError::InvalidProxy(format!("invalid port `{raw}`")))?;
            Some(parsed)
        }
        None => None,
    };

    let candidate = if host.contains("://") {
        let mut parsed = Url::parse(host).map_err(|e| {
            PrepareError::InvalidProxy(format!("`{host}` is not a valid proxy URL: {e}"))
        })?;
        if let Some(p) = port {
            parsed.set_port(Some(p)).map_err(|_| {
                PrepareError::InvalidProxy(format!("cannot set port {p} on proxy `{host}`"))
            })?;
        }
        parsed.to_string()
    } else {
        let formatted_host = if host.parse::<std::net::Ipv6Addr>().is_ok() {
            format!("[{host}]")
        } else {
            host.to_string()
        };
        let raw_url = match port {
            Some(p) => format!("http://{formatted_host}:{p}"),
            None => format!("http://{formatted_host}"),
        };
        Url::parse(&raw_url)
            .map_err(|e| {
                PrepareError::InvalidProxy(format!("`{raw_url}` is not a valid proxy URL: {e}"))
            })?
            .to_string()
    };

    let proxy_url = candidate.trim_end_matches('/').to_string();
    reqwest::Proxy::all(&proxy_url)
        .map_err(|e| PrepareError::InvalidProxy(format!("`{proxy_url}`: {e}")))?;
    Ok(Some(proxy_url))
}

fn implied_content_type(lang: Option<BodyLang>) -> Option<&'static str> {
    match lang? {
        BodyLang::Json => Some("application/json"),
        BodyLang::Form => Some("application/x-www-form-urlencoded"),
        // Raw text: send nothing. Adding text/plain would surprise people
        // hitting servers that sniff the body.
        BodyLang::Text => None,
    }
}

/// Variables inside auth values are resolved like anywhere else, so a token
/// can live in the environment and never appear in the collection file.
fn render_auth(auth: &Auth, holes: &mut template::Holes, env: &Environment) -> Auth {
    match auth {
        Auth::None => Auth::None,
        Auth::Bearer { token } => Auth::Bearer {
            token: holes.render(token, env),
        },
        Auth::Basic { username, password } => Auth::Basic {
            username: holes.render(username, env),
            password: holes.render(password, env),
        },
        Auth::ApiKey {
            key,
            value,
            location,
        } => Auth::ApiKey {
            key: holes.render(key, env),
            value: holes.render(value, env),
            location: *location,
        },
    }
}

/// Returns a query parameter when the auth scheme puts one there.
fn apply_auth(auth: &Auth, headers: &mut Vec<Header>) -> Result<Option<(String, String)>> {
    match auth {
        Auth::None => Ok(None),
        Auth::Bearer { token } => {
            if !headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
            {
                headers.push(Header {
                    name: "Authorization".into(),
                    value: format!("Bearer {token}"),
                });
            }
            Ok(None)
        }
        Auth::Basic { username, password } => {
            if !headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
            {
                let credentials = base64::engine::general_purpose::STANDARD
                    .encode(format!("{username}:{password}"));
                headers.push(Header {
                    name: "Authorization".into(),
                    value: format!("Basic {credentials}"),
                });
            }
            Ok(None)
        }
        Auth::ApiKey {
            key,
            value,
            location,
        } => match location {
            AuthLocation::Header => {
                if !headers.iter().any(|h| h.name.eq_ignore_ascii_case(key)) {
                    headers.push(Header {
                        name: key.clone(),
                        value: value.clone(),
                    });
                }
                Ok(None)
            }
            AuthLocation::Query => Ok(Some((key.clone(), value.clone()))),
        },
    }
}

/// Sent bytes as the server will see them. Header names are lower-cased here
/// because HTTP/2 requires it and hyper normalizes on the way out anyway;
/// yap shows them that way rather than pretending otherwise.
pub fn to_header_map(headers: &[Header]) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    for h in headers {
        let name = HeaderName::from_bytes(h.name.as_bytes())
            .map_err(|_| PrepareError::InvalidHeaderName(h.name.clone()))?;
        let value =
            HeaderValue::from_str(&h.value).map_err(|_| PrepareError::InvalidHeaderValue {
                name: h.name.clone(),
            })?;
        map.append(name, value);
    }
    Ok(map)
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error(transparent)]
    Prepare(#[from] PrepareError),
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("could not build the HTTP client: {0}")]
    Client(reqwest::Error),
}

/// An executed request: the record for display/history, plus the raw bytes so
/// `--out` can write exactly what came back.
pub struct Executed {
    pub record: ResponseRecord,
    pub bytes: Vec<u8>,
}

pub fn send(
    prepared: &PreparedRequest,
    request_ref: &str,
) -> std::result::Result<Executed, SendError> {
    send_with_debug(prepared, request_ref, None)
}

pub fn send_with_debug(
    prepared: &PreparedRequest,
    request_ref: &str,
    debug_log: Option<&DebugLog>,
) -> std::result::Result<Executed, SendError> {
    let req_id = debug_log.map(DebugLog::next_id).unwrap_or(0);
    let default_ua = concat!("yap/", env!("CARGO_PKG_VERSION"));

    let mut headers = match to_header_map(&prepared.headers) {
        Ok(map) => map,
        Err(err) => {
            if let Some(log) = debug_log {
                log.log_error(req_id, "headers", &err.to_string());
            }
            return Err(SendError::Prepare(err));
        }
    };

    let has_explicit_ua = headers.contains_key(reqwest::header::USER_AGENT);
    let mut proxy_auth_for_log: Option<String> = None;

    let redirect_policy = if prepared.follow_redirects {
        if let Some(log) = debug_log.cloned() {
            reqwest::redirect::Policy::custom(move |attempt| {
                let status = attempt.status();
                let from = attempt
                    .previous()
                    .last()
                    .map(Url::as_str)
                    .unwrap_or("<unknown>");
                let to = attempt.url().as_str();
                if attempt.previous().len() > 10 {
                    log.log_redirect(req_id, status, from, to, true);
                    attempt.error("too many redirects")
                } else {
                    log.log_redirect(req_id, status, from, to, false);
                    attempt.follow()
                }
            })
        } else {
            reqwest::redirect::Policy::limited(10)
        }
    } else {
        reqwest::redirect::Policy::none()
    };

    let mut builder = reqwest::blocking::Client::builder()
        .user_agent(default_ua)
        .cookie_store(true)
        .gzip(true)
        .brotli(true)
        .redirect(redirect_policy);
    if prepared.timeout_ms > 0 {
        builder = builder.timeout(Duration::from_millis(prepared.timeout_ms));
    }

    if is_localhost_url(&prepared.url) {
        builder = builder.no_proxy();
    } else if let Some(proxy_url) = prepared.proxy.as_deref() {
        let mut proxy = match reqwest::Proxy::all(proxy_url) {
            Ok(p) => p,
            Err(err) => {
                if let Some(log) = debug_log {
                    let proxy_report = debug_log::resolve_proxy_report(
                        prepared,
                        None,
                        &debug_log::current_process_env(),
                    );
                    let sent_headers = header_map_pairs(&headers);
                    log.log_request(
                        req_id,
                        prepared,
                        request_ref,
                        &proxy_report,
                        &sent_headers,
                        (!has_explicit_ua).then_some(default_ua),
                    );
                    log.log_reqwest_error(req_id, "proxy_setup", 0, &err);
                }
                return Err(SendError::Client(err));
            }
        };
        if let Some(proxy_auth) = headers.remove(reqwest::header::PROXY_AUTHORIZATION) {
            proxy_auth_for_log = Some(proxy_auth.to_str().unwrap_or("<non-utf8>").to_string());
            proxy = proxy.custom_http_auth(proxy_auth);
        }
        builder = builder.no_proxy().proxy(proxy);
    }

    if let Some(log) = debug_log {
        let proxy_report = debug_log::resolve_proxy_report(
            prepared,
            proxy_auth_for_log.as_deref(),
            &debug_log::current_process_env(),
        );
        let sent_headers = header_map_pairs(&headers);
        log.log_request(
            req_id,
            prepared,
            request_ref,
            &proxy_report,
            &sent_headers,
            (!has_explicit_ua).then_some(default_ua),
        );
    }

    let client = match builder.build() {
        Ok(c) => c,
        Err(err) => {
            if let Some(log) = debug_log {
                log.log_reqwest_error(req_id, "client_build", 0, &err);
            }
            return Err(SendError::Client(err));
        }
    };

    let mut request = client
        .request(prepared.method.clone(), &prepared.url)
        .headers(headers);
    if let Some(body) = prepared.body.as_ref() {
        request = request.body(body.clone());
    }

    let started = Instant::now();
    let response = match request.send() {
        Ok(resp) => resp,
        Err(err) => {
            if let Some(log) = debug_log {
                log.log_reqwest_error(req_id, "send", started.elapsed().as_millis(), &err);
            }
            return Err(SendError::Request(err));
        }
    };
    let status = response.status();
    let version = response.version();
    let remote_addr = response.remote_addr();
    let final_url = response.url().to_string();
    let response_headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("<non-utf8>").to_string(),
            )
        })
        .collect();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let bytes = match response.bytes() {
        Ok(b) => b,
        Err(err) => {
            if let Some(log) = debug_log {
                log.log_reqwest_error(req_id, "read_body", started.elapsed().as_millis(), &err);
            }
            return Err(SendError::Request(err));
        }
    };
    let elapsed_ms = started.elapsed().as_millis();

    let bytes: Vec<u8> = bytes.to_vec();
    let body_kind = if bytes.is_empty() {
        BodyKind::Empty
    } else if std::str::from_utf8(&bytes).is_ok() {
        BodyKind::Text
    } else {
        BodyKind::Binary
    };
    let body = match body_kind {
        BodyKind::Binary => String::new(),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    };

    let record = ResponseRecord {
        timestamp: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        request_ref: request_ref.to_string(),
        method: prepared.method.as_str().to_string(),
        url: prepared.url.clone(),
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or("").to_string(),
        elapsed_ms,
        size_bytes: bytes.len() as u64,
        headers: response_headers,
        content_type,
        body_kind,
        body,
        final_url,
    };

    if let Some(log) = debug_log {
        log.log_response(req_id, &record, &bytes, version, remote_addr);
    }

    Ok(Executed { record, bytes })
}

fn header_map_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("<non-utf8>").to_string(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, Header};

    fn req() -> RequestDef {
        RequestDef::new("r", "GET", "https://example.com/users")
    }

    fn env(pairs: &[(&str, &str)]) -> Environment {
        let mut e = Environment::new("test");
        for (k, v) in pairs {
            e.set(k, v);
        }
        e
    }

    #[test]
    fn resolves_variables_and_merges_query() {
        let mut r = req();
        r.url = "{{base_url}}/users?page=1".into();
        r.query.push(("q".into(), "a b".into()));
        let p = prepare(&r, &env(&[("base_url", "https://api.test")])).unwrap();
        assert_eq!(p.url, "https://api.test/users?page=1&q=a+b");
        assert_eq!(p.method, Method::GET);
    }

    #[test]
    fn missing_variable_names_every_hole() {
        let mut r = req();
        r.url = "{{base}}/{{id}}".into();
        let err = prepare(&r, &env(&[("base", "https://api.test")])).unwrap_err();
        assert!(matches!(err, PrepareError::Template(_)));
        assert_eq!(err.to_string(), "unresolved template variable(s): id");
    }

    #[test]
    fn reports_every_missing_variable_in_one_go() {
        let mut r = RequestDef::new("r", "POST", "{{base}}/{{id}}");
        r.query.push(("ref".into(), "{{ref}}".into()));
        r.headers.push(Header {
            name: "X-Key".into(),
            value: "{{key}}".into(),
        });
        r.auth = Auth::Bearer {
            token: "{{token}}".into(),
        };
        r.body = Some(Body {
            lang: BodyLang::Text,
            content: "{{inbody}}".into(),
        });
        let err = prepare(&r, &env(&[("base", "https://api.test")])).unwrap_err();
        let message = err.to_string();
        for name in ["id", "ref", "key", "token", "inbody"] {
            assert!(message.contains(name), "{name} missing from {message}");
        }
    }

    #[test]
    fn bad_url_is_reported_with_the_resolved_text() {
        let mut r = req();
        r.url = "not a url".into();
        let err = prepare(&r, &env(&[])).unwrap_err();
        assert!(err.to_string().contains("not a url"));
    }

    #[test]
    fn bearer_and_basic_auth_become_headers() {
        let mut r = req();
        r.auth = Auth::Bearer {
            token: "{{token}}".into(),
        };
        let p = prepare(&r, &env(&[("token", "abc")])).unwrap();
        assert!(
            p.headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer abc")
        );

        let mut r = req();
        r.auth = Auth::Basic {
            username: "user".into(),
            password: "pass".into(),
        };
        let p = prepare(&r, &env(&[])).unwrap();
        let header = p
            .headers
            .iter()
            .find(|h| h.name == "Authorization")
            .unwrap();
        // "user:pass" in standard base64
        assert_eq!(header.value, "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn explicit_authorization_wins_over_configured_auth() {
        let mut r = req();
        r.headers.push(Header {
            name: "authorization".into(),
            value: "Bearer manual".into(),
        });
        r.auth = Auth::Bearer {
            token: "ignored".into(),
        };
        let p = prepare(&r, &env(&[])).unwrap();
        let auth: Vec<_> = p
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("authorization"))
            .collect();
        assert_eq!(auth.len(), 1);
        assert_eq!(auth[0].value, "Bearer manual");
    }

    #[test]
    fn api_key_auth_can_go_in_the_query() {
        let mut r = req();
        r.auth = Auth::ApiKey {
            key: "api_key".into(),
            value: "{{secret}}".into(),
            location: AuthLocation::Query,
        };
        let p = prepare(&r, &env(&[("secret", "s e")])).unwrap();
        assert!(p.url.contains("api_key=s+e"));
        assert!(!p.headers.iter().any(|h| h.name == "api_key"));
    }

    #[test]
    fn content_type_is_implied_unless_set_by_hand() {
        let mut r = req();
        r.method = "POST".into();
        r.body = Some(Body {
            lang: BodyLang::Json,
            content: r#"{"a":1}"#.into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        assert!(
            p.headers
                .iter()
                .any(|h| h.name == "Content-Type" && h.value == "application/json")
        );

        let mut r = req();
        r.method = "POST".into();
        r.body = Some(Body {
            lang: BodyLang::Json,
            content: "{}".into(),
        });
        r.headers.push(Header {
            name: "content-type".into(),
            value: "application/ld+json".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        let cts: Vec<_> = p
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("content-type"))
            .collect();
        assert_eq!(cts.len(), 1);
        assert_eq!(cts[0].value, "application/ld+json");
    }

    #[test]
    fn json_bodies_are_validated_before_sending() {
        let mut r = req();
        r.method = "POST".into();
        r.body = Some(Body {
            lang: BodyLang::Json,
            content: "{\"a\": }}".into(),
        });
        let err = prepare(&r, &env(&[])).unwrap_err();
        assert!(err.to_string().contains("does not parse"));
    }

    #[test]
    fn variables_inside_a_body_are_resolved() {
        let mut r = req();
        r.method = "POST".into();
        r.body = Some(Body {
            lang: BodyLang::Text,
            content: "hello {{who}}".into(),
        });
        let p = prepare(&r, &env(&[("who", "world")])).unwrap();
        assert_eq!(p.body.as_deref(), Some("hello world"));
        assert!(!p.headers.iter().any(|h| h.name == "Content-Type"));
    }

    #[test]
    fn invalid_header_names_are_rejected_not_dropped() {
        let mut r = req();
        r.headers.push(Header {
            name: "bad header".into(),
            value: "x".into(),
        });
        let err = prepare(&r, &env(&[])).unwrap_err();
        assert!(err.to_string().contains("bad header"));
    }

    #[test]
    fn duplicate_headers_survive_into_a_headermap() {
        let headers = vec![
            Header {
                name: "Set-Retry".into(),
                value: "1".into(),
            },
            Header {
                name: "Set-Retry".into(),
                value: "2".into(),
            },
        ];
        let map = to_header_map(&headers).unwrap();
        assert_eq!(
            map.get_all(HeaderName::from_static("set-retry"))
                .iter()
                .count(),
            2
        );
    }

    /// A tiny loopback HTTP server so `send` can be tested without internet.
    /// `respond` maps a request path to the exact bytes to write back.
    struct TestServer {
        base: String,
        seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl TestServer {
        fn start(respond: impl Fn(&str) -> Vec<u8> + Send + 'static) -> TestServer {
            use std::io::{BufRead, BufReader, Write};
            use std::net::TcpListener;

            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let shared = std::sync::Arc::clone(&seen);

            std::thread::spawn(move || {
                // a handful of connections is plenty for these tests; the
                // thread is detached so an unused accept just ends with the run
                for _ in 0..4 {
                    let Ok((sock, _)) = listener.accept() else {
                        return;
                    };
                    let mut reader = BufReader::new(sock.try_clone().unwrap());
                    let mut writer = sock;
                    loop {
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                            break;
                        }
                        let path = request_line
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("")
                            .to_string();
                        shared.lock().unwrap().push(path.clone());
                        loop {
                            let mut header = String::new();
                            let read = reader.read_line(&mut header).unwrap_or(0);
                            if read == 0 || header == "\r\n" || header == "\n" {
                                break;
                            }
                        }
                        if writer.write_all(&respond(&path)).is_err() {
                            break;
                        }
                        let _ = writer.flush();
                    }
                }
            });

            TestServer { base, seen }
        }

        /// Request paths the server has seen, waiting briefly for `want`.
        fn seen(&self, want: usize) -> Vec<String> {
            for _ in 0..100 {
                let got = self.seen.lock().unwrap().clone();
                if got.len() >= want {
                    return got;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            self.seen.lock().unwrap().clone()
        }
    }

    const OK_JSON: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 13\r\nX-Trace: abc\r\n\r\n{\"ok\":true}\n\n";

    #[test]
    fn send_records_status_headers_size_and_body() {
        let server = TestServer::start(|_| OK_JSON.as_bytes().to_vec());
        let mut r = RequestDef::new("local", "GET", format!("{}/first", server.base));
        r.timeout_ms = 5_000;
        let out = send(&prepare(&r, &env(&[])).unwrap(), "demo/local").unwrap();

        assert_eq!(out.record.status, 200);
        assert_eq!(out.record.status_text, "OK");
        assert_eq!(out.record.body_kind, BodyKind::Text);
        assert_eq!(out.record.body, "{\"ok\":true}\n\n");
        assert_eq!(out.record.size_bytes, 13);
        assert_eq!(out.record.content_type.as_deref(), Some("application/json"));
        assert!(
            out.record
                .headers
                .iter()
                .any(|(k, v)| k == "x-trace" && v == "abc")
        );
        assert!(out.record.elapsed_ms < 5_000);
        assert_eq!(out.record.timestamp.len(), 20, "expected an RFC3339 stamp");
        assert_eq!(server.seen(1), vec!["/first"]);
    }

    #[test]
    fn redirect_policy_is_per_request() {
        let server = TestServer::start(|path| {
            if path == "/first" {
                "HTTP/1.1 302 Found\r\nLocation: /second\r\nContent-Length: 0\r\n\r\n"
                    .as_bytes()
                    .to_vec()
            } else {
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"
                    .as_bytes()
                    .to_vec()
            }
        });
        let url = format!("{}/first", server.base);

        let mut off = RequestDef::new("no-follow", "GET", &url);
        off.follow_redirects = false;
        off.timeout_ms = 5_000;
        let out = send(&prepare(&off, &env(&[])).unwrap(), "demo/no-follow").unwrap();
        assert_eq!(out.record.status, 302);
        assert_eq!(server.seen(1).len(), 1, "must not follow when disabled");

        let mut on = RequestDef::new("follow", "GET", &url);
        on.timeout_ms = 5_000;
        let out = send(&prepare(&on, &env(&[])).unwrap(), "demo/follow").unwrap();
        assert_eq!(out.record.status, 200);
        assert_eq!(out.record.final_url, format!("{}/second", server.base));
        let seen = server.seen(3);
        assert_eq!(seen.iter().filter(|p| p.as_str() == "/first").count(), 2);
        assert_eq!(seen.iter().filter(|p| p.as_str() == "/second").count(), 1);
    }

    #[test]
    fn binary_bodies_are_flagged_not_printed() {
        let server = TestServer::start(|_| {
            let mut out = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\n\r\n"
                .as_bytes()
                .to_vec();
            out.extend_from_slice(&[0x00, 0x01, 0xff, 0xfe]);
            out
        });
        let mut r = RequestDef::new("bin", "GET", format!("{}/first", server.base));
        r.timeout_ms = 5_000;
        let out = send(&prepare(&r, &env(&[])).unwrap(), "demo/bin").unwrap();
        assert_eq!(out.record.body_kind, BodyKind::Binary);
        assert!(out.record.body.is_empty());
        assert_eq!(out.bytes, vec![0x00, 0x01, 0xff, 0xfe]);
        assert_eq!(out.record.size_bytes, 4);
    }

    #[test]
    fn proxy_is_resolved_from_environment_variables() {
        let r = req();

        // No proxy variables -> None.
        let p = prepare(&r, &env(&[])).unwrap();
        assert_eq!(p.proxy, None);

        // Host + port -> http://host:port.
        let p = prepare(
            &r,
            &env(&[
                ("http_proxy_host", "proxy.corp.local"),
                ("http_proxy_port", "8080"),
            ]),
        )
        .unwrap();
        assert_eq!(p.proxy.as_deref(), Some("http://proxy.corp.local:8080"));

        // Host only -> http://host.
        let p = prepare(&r, &env(&[("http_proxy_host", "proxy.corp.local")])).unwrap();
        assert_eq!(p.proxy.as_deref(), Some("http://proxy.corp.local"));

        // Explicit scheme in host + port override.
        let p = prepare(
            &r,
            &env(&[
                ("http_proxy_host", "https://proxy.corp.local"),
                ("http_proxy_port", "8443"),
            ]),
        )
        .unwrap();
        assert_eq!(p.proxy.as_deref(), Some("https://proxy.corp.local:8443"));

        // IPv6 literal host + port.
        let p = prepare(
            &r,
            &env(&[("http_proxy_host", "::1"), ("http_proxy_port", "3128")]),
        )
        .unwrap();
        assert_eq!(p.proxy.as_deref(), Some("http://[::1]:3128"));

        // Empty host with port set -> disabled (allows overriding $shared).
        let p = prepare(
            &r,
            &env(&[("http_proxy_host", ""), ("http_proxy_port", "8080")]),
        )
        .unwrap();
        assert_eq!(p.proxy, None);

        // Invalid port is rejected at prepare time.
        let err = prepare(
            &r,
            &env(&[
                ("http_proxy_host", "proxy.corp.local"),
                ("http_proxy_port", "not-a-port"),
            ]),
        )
        .unwrap_err();
        assert!(matches!(err, PrepareError::InvalidProxy(_)));
        assert!(err.to_string().contains("not-a-port"));
    }

    #[test]
    fn basic_auth_headers_are_base64_encoded_like_jetbrains() {
        // Space-separated JetBrains syntax: `Authorization: Basic {{user}} {{pass}}`
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic {{user}} {{pass}}".into(),
        });
        let p = prepare(&r, &env(&[("user", "user"), ("pass", "pass")])).unwrap();
        assert_eq!(p.headers[0].value, "Basic dXNlcjpwYXNz");

        // Colon-separated plaintext syntax: `Authorization: Basic user:pass`
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic user:pass".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        assert_eq!(p.headers[0].value, "Basic dXNlcjpwYXNz");

        // Space-separated where password contains a colon.
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "basic alice p@ss:123".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode("alice:p@ss:123");
        assert_eq!(p.headers[0].value, format!("Basic {expected}"));

        // Colon-separated where password contains spaces.
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic alice:my secret pass".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode("alice:my secret pass");
        assert_eq!(p.headers[0].value, format!("Basic {expected}"));

        // Space-separated with empty password variable.
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic {{user}} {{pass}}".into(),
        });
        let p = prepare(&r, &env(&[("user", "alice"), ("pass", "")])).unwrap();
        let expected = base64::engine::general_purpose::STANDARD.encode("alice:");
        assert_eq!(p.headers[0].value, format!("Basic {expected}"));

        // Already Base64-encoded token is preserved untouched.
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic dXNlcjpwYXNz".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        assert_eq!(p.headers[0].value, "Basic dXNlcjpwYXNz");

        // Bearer tokens (which may contain spaces or colons? never touched).
        let mut r = req();
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Bearer tok:123".into(),
        });
        let p = prepare(&r, &env(&[])).unwrap();
        assert_eq!(p.headers[0].value, "Bearer tok:123");

        // Non-ASCII scheme prefixes must not panic on UTF-8 boundary slicing.
        assert_eq!(normalize_basic_auth_value("αβγδεζ"), None);
    }

    #[test]
    fn send_routes_requests_through_configured_proxy() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured_bg = std::sync::Arc::clone(&captured);

        std::thread::spawn(move || {
            let Ok((sock, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut writer = sock;
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                let read = reader.read_line(&mut line).unwrap_or(0);
                if read == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                lines.push(line.trim_end().to_string());
            }
            *captured_bg.lock().unwrap() = lines;
            let _ = writer.write_all(OK_JSON.as_bytes());
            let _ = writer.flush();
        });

        let host = addr.ip().to_string();
        let port = addr.port().to_string();

        let mut r = RequestDef::new("via-proxy", "GET", "http://proxied.example/hello");
        r.timeout_ms = 5_000;
        r.headers.push(Header {
            name: "Authorization".into(),
            value: "Basic {{u}} {{p}}".into(),
        });
        let prepared = prepare(
            &r,
            &env(&[
                ("http_proxy_host", &host),
                ("http_proxy_port", &port),
                ("u", "user"),
                ("p", "pass"),
            ]),
        )
        .unwrap();
        let out = send(&prepared, "demo/via-proxy").unwrap();

        assert_eq!(out.record.status, 200);
        let lines = captured.lock().unwrap().clone();
        assert_eq!(
            lines.first().map(String::as_str),
            Some("GET http://proxied.example/hello HTTP/1.1")
        );
        assert!(
            lines
                .iter()
                .any(|l| l.eq_ignore_ascii_case("authorization: Basic dXNlcjpwYXNz")),
            "expected base64 Basic header on wire, got: {lines:?}"
        );
    }

    #[test]
    fn send_tunnels_https_requests_through_configured_proxy() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured_bg = std::sync::Arc::clone(&captured);

        std::thread::spawn(move || {
            let Ok((sock, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(sock.try_clone().unwrap());
            let mut writer = sock;
            let mut lines = Vec::new();
            loop {
                let mut line = String::new();
                let read = reader.read_line(&mut line).unwrap_or(0);
                if read == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                lines.push(line.trim_end().to_string());
            }
            *captured_bg.lock().unwrap() = lines;
            let _ = writer.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            let _ = writer.flush();
        });

        let host = addr.ip().to_string();
        let port = addr.port().to_string();

        let mut r = RequestDef::new("via-https-proxy", "GET", "https://proxied.example/hello");
        r.timeout_ms = 5_000;
        r.headers.push(Header {
            name: "Proxy-Authorization".into(),
            value: "Basic user pass".into(),
        });
        let prepared = prepare(
            &r,
            &env(&[("http_proxy_host", &host), ("http_proxy_port", &port)]),
        )
        .unwrap();
        let _ = send(&prepared, "demo/via-https-proxy");

        let lines = captured.lock().unwrap().clone();
        assert_eq!(
            lines.first().map(String::as_str),
            Some("CONNECT proxied.example:443 HTTP/1.1"),
            "expected HTTPS CONNECT tunnel via proxy, got: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.eq_ignore_ascii_case("proxy-authorization: Basic dXNlcjpwYXNz")),
            "expected Proxy-Authorization header on CONNECT, got: {lines:?}"
        );
    }

    #[test]
    fn send_with_debug_logs_request_redirect_response_and_proxy() {
        let server = TestServer::start(|path| {
            if path == "/start" {
                "HTTP/1.1 302 Found\r\nLocation: /done\r\nContent-Length: 0\r\n\r\n"
                    .as_bytes()
                    .to_vec()
            } else {
                OK_JSON.as_bytes().to_vec()
            }
        });

        let dir = std::env::temp_dir().join(format!("yap-eng-dbg-{}", uuid::Uuid::new_v4()));
        let log_path = dir.join(debug_log::DEFAULT_LOG_FILENAME);
        let log = DebugLog::open(
            &log_path,
            &debug_log::SessionInfo {
                cwd: Some(dir.clone()),
                workspace: None,
                mode: "test".into(),
            },
        )
        .unwrap();

        let mut r = RequestDef::new("dbg", "POST", format!("{}/start", server.base));
        r.timeout_ms = 5_000;
        r.headers.push(Header {
            name: "X-Custom".into(),
            value: "hello".into(),
        });
        r.body = Some(Body {
            lang: BodyLang::Json,
            content: r#"{"ping":true}"#.into(),
        });
        let prepared = prepare(&r, &env(&[])).unwrap();
        let out = send_with_debug(&prepared, "demo/dbg", Some(&log)).unwrap();
        assert_eq!(out.record.status, 200);

        let text = std::fs::read_to_string(&log_path).unwrap();
        assert!(text.contains("[#1] >>> REQUEST"), "{text}");
        assert!(text.contains("Method:           POST"), "{text}");
        assert!(text.contains(&format!("{}/start", server.base)), "{text}");
        assert!(text.contains("x-custom: hello"), "{text}");
        assert!(text.contains(r#"{"ping":true}"#), "{text}");
        assert!(text.contains("Proxy:"), "{text}");
        assert!(text.contains("[#1] ~~~ REDIRECT"), "{text}");
        assert!(text.contains("302 Found"), "{text}");
        assert!(text.contains("[#1] <<< RESPONSE"), "{text}");
        assert!(text.contains("Status:           200 OK"), "{text}");
        assert!(text.contains("x-trace: abc"), "{text}");
        assert!(text.contains(r#"{"ok":true}"#), "{text}");
        assert!(text.contains("Remote-Addr:      127.0.0.1:"), "{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn send_with_debug_logs_request_and_error_when_connection_fails() {
        // Bind and immediately drop a loopback port so connecting to it fails deterministically.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = listener.local_addr().unwrap();
        drop(listener);

        let dir = std::env::temp_dir().join(format!("yap-eng-dbg-err-{}", uuid::Uuid::new_v4()));
        let log_path = dir.join(debug_log::DEFAULT_LOG_FILENAME);
        let log = DebugLog::open(&log_path, &debug_log::SessionInfo::default()).unwrap();

        let mut r = RequestDef::new("dead", "GET", "http://unreachable.example/test");
        r.timeout_ms = 2_000;
        r.headers.push(Header {
            name: "Proxy-Authorization".into(),
            value: "Basic user pass".into(),
        });
        let host = dead_addr.ip().to_string();
        let port = dead_addr.port().to_string();
        let prepared = prepare(
            &r,
            &env(&[("http_proxy_host", &host), ("http_proxy_port", &port)]),
        )
        .unwrap();

        let err = send_with_debug(&prepared, "demo/dead", Some(&log));
        assert!(err.is_err());

        let text = std::fs::read_to_string(&log_path).unwrap();
        assert!(text.contains("[#1] >>> REQUEST"), "{text}");
        assert!(
            text.contains(&format!("Proxy:            http://{host}:{port}")),
            "{text}"
        );
        assert!(
            text.contains("Proxy-Auth:       Basic dXNlcjpwYXNz"),
            "{text}"
        );
        assert!(text.contains("[#1] !!! ERROR"), "{text}");
        assert!(text.contains("Stage:            send"), "{text}");
        assert!(text.contains("Cause-Chain:"), "{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn localhost_and_loopback_urls_bypass_configured_proxy() {
        let proxy_env = env(&[
            ("http_proxy_host", "proxy.corp.local"),
            ("http_proxy_port", "8080"),
        ]);

        let local_urls = [
            "http://localhost:8080/api",
            "http://LOCALHOST./api",
            "http://api.localhost:3000/v1",
            "http://sub.api.localhost./v1",
            "http://127.0.0.1:8080/",
            "http://127.0.0.2:8080/",
            "http://127.12.34.56/health",
            "http://127.255.255.254/",
            "http://[::1]:8080/",
            "http://[::ffff:127.0.0.1]:8080/",
            "http://0.0.0.0:8080/",
            "http://[::]:8080/",
            "http://[::ffff:0.0.0.0]:8080/",
        ];
        for url in local_urls {
            let r = RequestDef::new("local", "GET", url);
            let p = prepare(&r, &proxy_env).unwrap();
            assert_eq!(p.proxy, None, "expected proxy bypass for {url}");
        }

        let remote_urls = [
            "https://example.com/api",
            "https://localhost.example.com/api",
            "https://notlocalhost.test/api",
        ];
        for url in remote_urls {
            let r = RequestDef::new("remote", "GET", url);
            let p = prepare(&r, &proxy_env).unwrap();
            assert_eq!(
                p.proxy.as_deref(),
                Some("http://proxy.corp.local:8080"),
                "expected proxy for non-localhost {url}"
            );
        }
    }

    #[test]
    fn send_to_localhost_bypasses_configured_proxy_and_hits_direct_server() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        // Direct target server on 127.0.0.1.
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_addr = target.local_addr().unwrap();
        let target_handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = target.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\ndirect-ok",
                );
            }
        });

        // Dummy proxy that must never be contacted.
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        proxy.set_nonblocking(true).unwrap();
        let proxy_hit = Arc::new(AtomicBool::new(false));
        let proxy_hit_clone = Arc::clone(&proxy_hit);

        let r = RequestDef::new("direct", "GET", format!("http://{target_addr}/hello"));
        let mut prepared = prepare(
            &r,
            &env(&[
                ("http_proxy_host", &proxy_addr.ip().to_string()),
                ("http_proxy_port", &proxy_addr.port().to_string()),
            ]),
        )
        .unwrap();
        assert_eq!(prepared.proxy, None);
        // Even if someone forces prepared.proxy, send() must still bypass it for localhost.
        prepared.proxy = Some(format!("http://{proxy_addr}"));

        let out = send(&prepared, "demo/direct").unwrap();
        if proxy.accept().is_ok() {
            proxy_hit_clone.store(true, Ordering::SeqCst);
        }
        assert_eq!(out.record.status, 200);
        assert_eq!(out.record.body, "direct-ok");
        assert!(!proxy_hit.load(Ordering::SeqCst), "proxy must not be hit");
        let _ = target_handle.join();
    }
}
