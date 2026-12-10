//! Debug logging for HTTP requests, responses, proxy resolution, and errors.
//!
//! Enabled via the global `--debug` CLI flag. Appends structured, human-readable
//! entries to `yap-debug.log` in the current working directory and flushes after
//! every event so connection hangs or abrupt exits still preserve full context.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use reqwest::{StatusCode, Url, Version};

use crate::engine::PreparedRequest;
use crate::model::{BodyKind, ResponseRecord};

/// Default debug log filename written inside the current working directory.
pub const DEFAULT_LOG_FILENAME: &str = "yap-debug.log";

const BINARY_HEX_PREVIEW_LIMIT: usize = 256;

/// Metadata recorded once when a debug logging session opens.
#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub cwd: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub mode: String,
}

/// Resolved proxy configuration for a single outgoing request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyReport {
    /// Human-readable effective proxy target (or why none is configured).
    pub effective: String,
    /// Where that decision came from (yap env, process env, NO_PROXY, or system-proxy).
    pub source: String,
    /// Value attached via `Proxy::custom_http_auth`, if `Proxy-Authorization` was moved there.
    pub proxy_auth: Option<String>,
    /// Any non-empty proxy-related process environment variables observed.
    pub env_vars: Vec<(String, String)>,
}

struct Inner {
    path: PathBuf,
    file: Mutex<File>,
    seq: AtomicU64,
}

/// Thread-safe handle to the append-only debug log file.
#[derive(Clone)]
pub struct DebugLog {
    inner: Arc<Inner>,
}

impl fmt::Debug for DebugLog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DebugLog")
            .field("path", &self.inner.path)
            .finish()
    }
}

impl DebugLog {
    /// Open (or create) the debug log file in append mode and write a session banner.
    pub fn open(path: impl Into<PathBuf>, session: &SessionInfo) -> std::io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let log = DebugLog {
            inner: Arc::new(Inner {
                path,
                file: Mutex::new(file),
                seq: AtomicU64::new(0),
            }),
        };
        let env_vars = collect_process_proxy_env(&current_process_env());
        log.write_session_banner(session, &env_vars);
        Ok(log)
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    pub fn next_id(&self) -> u64 {
        self.inner.seq.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn write_block(&self, text: &str) {
        if let Ok(mut file) = self.inner.file.lock() {
            let _ = file.write_all(text.as_bytes());
            let _ = file.flush();
        }
    }

    fn write_session_banner(&self, session: &SessionInfo, env_vars: &[(String, String)]) {
        let mut out = String::new();
        out.push_str(
            "================================================================================\n",
        );
        out.push_str(&format!(
            "yap debug session started at {}\n",
            now_rfc3339_millis()
        ));
        out.push_str(&format!("  version:      yap {}\n", crate::VERSION_LABEL));
        out.push_str(&format!("  tls_backend:  {}\n", tls_backend_name()));
        if !session.mode.is_empty() {
            out.push_str(&format!("  mode:         {}\n", session.mode));
        }
        if let Some(cwd) = &session.cwd {
            out.push_str(&format!("  cwd:          {}\n", cwd.display()));
        }
        if let Some(ws) = &session.workspace {
            out.push_str(&format!("  workspace:    {}\n", ws.display()));
        }
        if env_vars.is_empty() {
            out.push_str("  env_proxies:  (none)\n");
        } else {
            let formatted = env_vars
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("  env_proxies:  {formatted}\n"));
        }
        out.push_str(
            "================================================================================\n",
        );
        self.write_block(&out);
    }

    /// Log an outgoing HTTP request right before it is placed on the wire.
    pub fn log_request(
        &self,
        id: u64,
        prepared: &PreparedRequest,
        request_ref: &str,
        proxy: &ProxyReport,
        sent_headers: &[(String, String)],
        default_user_agent: Option<&str>,
    ) {
        let mut out = String::new();
        out.push_str(
            "--------------------------------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "[#{id}] >>> REQUEST {}\n",
            now_rfc3339_millis()
        ));
        write_prepared_fields(
            &mut out,
            prepared,
            request_ref,
            proxy,
            sent_headers,
            default_user_agent,
        );
        self.write_block(&out);
    }

    /// Log a `--dry-run` request (prepared, not sent).
    pub fn log_dry_run(
        &self,
        prepared: &PreparedRequest,
        request_ref: &str,
        proxy: &ProxyReport,
    ) {
        let id = self.next_id();
        let headers: Vec<(String, String)> = prepared
            .headers
            .iter()
            .map(|h| (h.name.clone(), h.value.clone()))
            .collect();
        let mut out = String::new();
        out.push_str(
            "--------------------------------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "[#{id}] >>> DRY-RUN (not sent) {}\n",
            now_rfc3339_millis()
        ));
        write_prepared_fields(&mut out, prepared, request_ref, proxy, &headers, None);
        self.write_block(&out);
    }

    /// Log an intermediate redirect hop observed while following redirects.
    pub fn log_redirect(
        &self,
        id: u64,
        status: StatusCode,
        from: &str,
        to: &str,
        limit_exceeded: bool,
    ) {
        let mut out = String::new();
        let note = if limit_exceeded {
            " (limit exceeded)"
        } else {
            ""
        };
        out.push_str(&format!(
            "[#{id}] ~~~ REDIRECT{note} {}\n",
            now_rfc3339_millis()
        ));
        let reason = status.canonical_reason().unwrap_or("");
        if reason.is_empty() {
            out.push_str(&format!("  Status:           {}\n", status.as_u16()));
        } else {
            out.push_str(&format!(
                "  Status:           {} {reason}\n",
                status.as_u16()
            ));
        }
        out.push_str(&format!("  From:             {from}\n"));
        out.push_str(&format!("  To:               {to}\n"));
        self.write_block(&out);
    }

    /// Log a completed HTTP response, including all headers and body.
    pub fn log_response(
        &self,
        id: u64,
        record: &ResponseRecord,
        raw_bytes: &[u8],
        version: Version,
        remote_addr: Option<SocketAddr>,
    ) {
        let mut out = String::new();
        out.push_str(&format!(
            "[#{id}] <<< RESPONSE {}\n",
            now_rfc3339_millis()
        ));
        if record.status_text.is_empty() {
            out.push_str(&format!("  Status:           {}\n", record.status));
        } else {
            out.push_str(&format!(
                "  Status:           {} {}\n",
                record.status, record.status_text
            ));
        }
        out.push_str(&format!("  HTTP-Version:     {version:?}\n"));
        out.push_str(&format!("  URL:              {}\n", record.url));
        if record.final_url != record.url {
            out.push_str(&format!("  Final-URL:        {}\n", record.final_url));
        }
        if let Some(addr) = remote_addr {
            out.push_str(&format!("  Remote-Addr:      {addr}\n"));
        }
        out.push_str(&format!("  Elapsed:          {} ms\n", record.elapsed_ms));
        let kind_label = match record.body_kind {
            BodyKind::Empty => "empty",
            BodyKind::Text => "text",
            BodyKind::Binary => "binary",
        };
        out.push_str(&format!(
            "  Size:             {} bytes ({kind_label})\n",
            record.size_bytes
        ));
        write_headers(&mut out, &record.headers);

        match record.body_kind {
            BodyKind::Empty => {
                out.push_str("  Body:             (empty)\n");
            }
            BodyKind::Text => {
                write_text_body(&mut out, &record.body);
            }
            BodyKind::Binary => {
                let preview_len = raw_bytes.len().min(BINARY_HEX_PREVIEW_LIMIT);
                let hex = raw_bytes[..preview_len]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let suffix = if raw_bytes.len() > preview_len {
                    format!(" ... ({} more bytes)", raw_bytes.len() - preview_len)
                } else {
                    String::new()
                };
                out.push_str(&format!(
                    "  Body ({} bytes, binary hex preview):\n    {hex}{suffix}\n",
                    raw_bytes.len()
                ));
            }
        }
        self.write_block(&out);
    }

    /// Log a `reqwest::Error` with its flags, URL, full cause chain, and debug dump.
    pub fn log_reqwest_error(
        &self,
        id: u64,
        stage: &str,
        elapsed_ms: u128,
        err: &reqwest::Error,
    ) {
        let mut out = String::new();
        out.push_str(&format!("[#{id}] !!! ERROR {}\n", now_rfc3339_millis()));
        out.push_str(&format!("  Stage:            {stage}\n"));
        out.push_str(&format!("  Elapsed:          {elapsed_ms} ms\n"));
        out.push_str(&format!("  Error:            {err}\n"));
        out.push_str(&format!(
            "  Kind:             connect={}, timeout={}, redirect={}, request={}, body={}, decode={}, builder={}, status={}\n",
            err.is_connect(),
            err.is_timeout(),
            err.is_redirect(),
            err.is_request(),
            err.is_body(),
            err.is_decode(),
            err.is_builder(),
            err.is_status(),
        ));
        if let Some(url) = err.url() {
            out.push_str(&format!("  Error-URL:        {url}\n"));
        }
        if let Some(status) = err.status() {
            out.push_str(&format!("  Error-Status:     {status}\n"));
        }
        out.push_str("  Cause-Chain:\n");
        out.push_str(&format!("    0: {err}\n"));
        let mut idx = 1usize;
        let mut source: Option<&(dyn std::error::Error + 'static)> =
            std::error::Error::source(err);
        while let Some(s) = source {
            out.push_str(&format!("    {idx}: {s}\n"));
            source = s.source();
            idx += 1;
        }
        out.push_str("  Debug:\n");
        for line in format!("{err:#?}").lines() {
            out.push_str(&format!("    {line}\n"));
        }
        self.write_block(&out);
    }

    /// Log a non-reqwest failure during sending (e.g. header conversion).
    pub fn log_error(&self, id: u64, stage: &str, message: &str) {
        let mut out = String::new();
        out.push_str(&format!("[#{id}] !!! ERROR {}\n", now_rfc3339_millis()));
        out.push_str(&format!("  Stage:            {stage}\n"));
        out.push_str(&format!("  Error:            {message}\n"));
        self.write_block(&out);
    }

    /// Log a request preparation failure (unresolved variable, bad URL/proxy, etc.).
    pub fn log_prepare_error(&self, request_ref: &str, message: &str) {
        let id = self.next_id();
        let mut out = String::new();
        out.push_str(
            "--------------------------------------------------------------------------------\n",
        );
        out.push_str(&format!(
            "[#{id}] !!! PREPARE ERROR {}\n",
            now_rfc3339_millis()
        ));
        out.push_str(&format!("  Ref:              {request_ref}\n"));
        out.push_str(&format!("  Error:            {message}\n"));
        self.write_block(&out);
    }
}

fn write_prepared_fields(
    out: &mut String,
    prepared: &PreparedRequest,
    request_ref: &str,
    proxy: &ProxyReport,
    sent_headers: &[(String, String)],
    default_user_agent: Option<&str>,
) {
    out.push_str(&format!("  Ref:              {request_ref}\n"));
    out.push_str(&format!("  Method:           {}\n", prepared.method));
    out.push_str(&format!("  URL:              {}\n", prepared.url));
    let timeout = if prepared.timeout_ms == 0 {
        "none".to_string()
    } else {
        format!("{} ms", prepared.timeout_ms)
    };
    let redirects = if prepared.follow_redirects {
        "follow (max 10)"
    } else {
        "off"
    };
    out.push_str(&format!("  Timeout:          {timeout}\n"));
    out.push_str(&format!("  Redirects:        {redirects}\n"));
    out.push_str(&format!("  Proxy:            {}\n", proxy.effective));
    out.push_str(&format!("  Proxy-Source:     {}\n", proxy.source));
    if let Some(auth) = &proxy.proxy_auth {
        out.push_str(&format!(
            "  Proxy-Auth:       {auth} (moved from Proxy-Authorization to proxy custom_http_auth)\n"
        ));
    }
    if !proxy.env_vars.is_empty() {
        let formatted = proxy
            .env_vars
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("  Env-Proxies:      {formatted}\n"));
    }
    if let Some(ua) = default_user_agent {
        out.push_str(&format!(
            "  Client-Defaults:  user-agent={ua}, gzip=true, brotli=true, cookie_store=true\n"
        ));
    } else {
        out.push_str("  Client-Defaults:  gzip=true, brotli=true, cookie_store=true\n");
    }

    write_headers(out, sent_headers);
    match &prepared.body {
        Some(body) => write_text_body(out, body),
        None => out.push_str("  Body:             (none)\n"),
    }
}

fn write_headers(out: &mut String, headers: &[(String, String)]) {
    if headers.is_empty() {
        out.push_str("  Headers (0):      (none)\n");
        return;
    }
    out.push_str(&format!("  Headers ({}):\n", headers.len()));
    for (name, value) in headers {
        out.push_str(&format!("    {name}: {value}\n"));
    }
}

fn write_text_body(out: &mut String, body: &str) {
    if body.is_empty() {
        out.push_str("  Body (0 bytes):   (empty)\n");
        return;
    }
    out.push_str(&format!("  Body ({} bytes):\n", body.len()));
    for line in body.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(&format!("    {line}\n"));
    }
}

fn now_rfc3339_millis() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Compile-time TLS backend name for diagnostic output.
pub fn tls_backend_name() -> &'static str {
    #[cfg(all(feature = "tls-native", feature = "tls-rustls"))]
    {
        "tls-native+tls-rustls"
    }
    #[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
    {
        "tls-native"
    }
    #[cfg(all(not(feature = "tls-native"), feature = "tls-rustls"))]
    {
        "tls-rustls"
    }
    #[cfg(all(not(feature = "tls-native"), not(feature = "tls-rustls")))]
    {
        "none"
    }
}

/// Snapshot of the current process environment.
pub fn current_process_env() -> Vec<(String, String)> {
    std::env::vars().collect()
}

/// Filter a process environment snapshot down to non-empty proxy variables.
pub fn collect_process_proxy_env(env: &[(String, String)]) -> Vec<(String, String)> {
    const KEYS: [&str; 4] = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];
    let mut found: Vec<(String, String)> = env
        .iter()
        .filter(|(k, v)| !v.trim().is_empty() && KEYS.iter().any(|key| k.eq_ignore_ascii_case(key)))
        .cloned()
        .collect();
    found.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()).then_with(|| a.0.cmp(&b.0)));
    found
}

/// Compute which proxy (if any) will be used for `prepared` given the process environment.
pub fn resolve_proxy_report(
    prepared: &PreparedRequest,
    proxy_auth: Option<&str>,
    process_env: &[(String, String)],
) -> ProxyReport {
    let env_vars = collect_process_proxy_env(process_env);

    if crate::engine::is_localhost_url(&prepared.url) {
        return ProxyReport {
            effective: "none (direct; localhost/loopback always bypasses proxy)".to_string(),
            source: "localhost bypass (system/env/yap proxies bypassed)".to_string(),
            proxy_auth: None,
            env_vars,
        };
    }

    if let Some(proxy_url) = &prepared.proxy {
        return ProxyReport {
            effective: proxy_url.clone(),
            source: "yap environment (http_proxy_host/http_proxy_port; system/env proxies bypassed)"
                .to_string(),
            proxy_auth: proxy_auth.map(str::to_owned),
            env_vars,
        };
    }

    let parsed = Url::parse(&prepared.url).ok();
    let scheme = parsed.as_ref().map(Url::scheme).unwrap_or("");
    let host = parsed.as_ref().and_then(Url::host_str);
    let port = parsed.as_ref().and_then(Url::port_or_known_default);

    if let Some((no_proxy_key, no_proxy_val)) = lookup_env_var(&env_vars, "no_proxy")
        && let Some(host) = host
        && no_proxy_matches(no_proxy_val, host, port)
    {
        return ProxyReport {
            effective: "none (direct; bypassed by NO_PROXY)".to_string(),
            source: format!("process environment ({no_proxy_key})"),
            proxy_auth: None,
            env_vars,
        };
    }

    let scheme_match = match scheme {
        "http" => lookup_env_var(&env_vars, "http_proxy"),
        "https" => lookup_env_var(&env_vars, "https_proxy"),
        _ => None,
    };
    if let Some((key, val)) = scheme_match.or_else(|| lookup_env_var(&env_vars, "all_proxy")) {
        return ProxyReport {
            effective: val.to_string(),
            source: format!("process environment ({key})"),
            proxy_auth: None,
            env_vars,
        };
    }

    ProxyReport {
        effective: "none configured (direct, unless OS system proxy applies)".to_string(),
        source: "reqwest system-proxy (default)".to_string(),
        proxy_auth: None,
        env_vars,
    }
}

/// Prefer lowercase variant when both exist (matching curl/reqwest on Unix), else uppercase.
fn lookup_env_var<'a>(vars: &'a [(String, String)], lower_key: &str) -> Option<(&'a str, &'a str)> {
    vars.iter()
        .find(|(k, _)| k == lower_key)
        .or_else(|| vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(lower_key)))
        .map(|(k, v)| (k.as_str(), v.trim()))
        .filter(|(_, v)| !v.is_empty())
}

/// Standard `NO_PROXY` host/suffix/port matcher.
fn no_proxy_matches(no_proxy: &str, target_host: &str, target_port: Option<u16>) -> bool {
    let target_host = strip_ipv6_brackets(target_host).to_ascii_lowercase();
    for raw_rule in no_proxy.split(',') {
        let rule = raw_rule.trim();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        let (rule_host_raw, rule_port) = split_host_port(rule);
        if let Some(rp) = rule_port
            && target_port != Some(rp)
        {
            continue;
        }
        let rule_host = strip_ipv6_brackets(rule_host_raw).to_ascii_lowercase();
        let bare = rule_host.trim_start_matches('.');
        if bare.is_empty() {
            continue;
        }
        if target_host == bare || target_host.ends_with(&format!(".{bare}")) {
            return true;
        }
    }
    false
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

fn split_host_port(rule: &str) -> (&str, Option<u16>) {
    if let Some(rest) = rule.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            if let Some(port_str) = after.strip_prefix(':')
                && let Ok(port) = port_str.parse::<u16>()
            {
                return (host, Some(port));
            }
            return (host, None);
        }
        return (rule, None);
    }
    if let Some((host, port_str)) = rule.rsplit_once(':')
        && !host.contains(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return (host, Some(port));
    }
    (rule, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Header, ResponseRecord};
    use reqwest::Method;

    fn sample_prepared(url: &str, proxy: Option<&str>) -> PreparedRequest {
        PreparedRequest {
            method: Method::POST,
            url: url.to_string(),
            headers: vec![
                Header {
                    name: "Accept".into(),
                    value: "application/json".into(),
                },
                Header {
                    name: "Content-Type".into(),
                    value: "application/json".into(),
                },
            ],
            body: Some(r#"{"hello":"world"}"#.into()),
            timeout_ms: 15_000,
            follow_redirects: true,
            proxy: proxy.map(str::to_owned),
        }
    }

    #[test]
    fn proxy_report_prefers_yap_env_proxy_and_notes_bypass() {
        let prepared = sample_prepared("https://api.example.com/v1", Some("http://corp.proxy:8080"));
        let env = vec![("HTTPS_PROXY".into(), "http://shell.proxy:3128".into())];
        let report = resolve_proxy_report(&prepared, Some("Basic abc"), &env);

        assert_eq!(report.effective, "http://corp.proxy:8080");
        assert!(report.source.contains("yap environment"));
        assert!(report.source.contains("bypassed"));
        assert_eq!(report.proxy_auth.as_deref(), Some("Basic abc"));
        assert_eq!(report.env_vars.len(), 1);
    }

    #[test]
    fn proxy_report_detects_process_env_and_no_proxy_rules() {
        let env = vec![
            ("HTTP_PROXY".into(), "http://proxy.local:8080".into()),
            ("HTTPS_PROXY".into(), "http://tls-proxy.local:8443".into()),
            ("NO_PROXY".into(), "localhost, .internal.corp, 10.0.0.1:9000".into()),
        ];

        let https = sample_prepared("https://api.example.com/items", None);
        let r = resolve_proxy_report(&https, None, &env);
        assert_eq!(r.effective, "http://tls-proxy.local:8443");
        assert!(r.source.contains("HTTPS_PROXY"));

        let http = sample_prepared("http://api.example.com/items", None);
        let r = resolve_proxy_report(&http, None, &env);
        assert_eq!(r.effective, "http://proxy.local:8080");
        assert!(r.source.contains("HTTP_PROXY"));

        let bypassed = sample_prepared("https://svc.internal.corp/items", None);
        let r = resolve_proxy_report(&bypassed, None, &env);
        assert!(r.effective.contains("bypassed by NO_PROXY"));

        let port_match = sample_prepared("http://10.0.0.1:9000/ping", None);
        assert!(
            resolve_proxy_report(&port_match, None, &env)
                .effective
                .contains("NO_PROXY")
        );

        let port_mismatch = sample_prepared("http://10.0.0.1:9001/ping", None);
        assert_eq!(
            resolve_proxy_report(&port_mismatch, None, &env).effective,
            "http://proxy.local:8080"
        );
    }

    #[test]
    fn proxy_report_falls_back_to_all_proxy_and_system_proxy() {
        let prepared = sample_prepared("https://api.example.com/items", None);

        let all_env = vec![("ALL_PROXY".into(), "socks5://127.0.0.1:1080".into())];
        let r = resolve_proxy_report(&prepared, None, &all_env);
        assert_eq!(r.effective, "socks5://127.0.0.1:1080");
        assert!(r.source.contains("ALL_PROXY"));

        let empty: Vec<(String, String)> = Vec::new();
        let r = resolve_proxy_report(&prepared, None, &empty);
        assert!(r.effective.contains("none configured"));
        assert!(r.source.contains("system-proxy"));
    }

    #[test]
    fn debug_log_writes_session_request_redirect_response_and_errors() {
        let dir = std::env::temp_dir().join(format!("yap-dbg-{}", uuid::Uuid::new_v4()));
        let path = dir.join(DEFAULT_LOG_FILENAME);
        let session = SessionInfo {
            cwd: Some(dir.clone()),
            workspace: None,
            mode: "cli".into(),
        };
        let log = DebugLog::open(&path, &session).unwrap();

        let prepared = sample_prepared("https://api.example.com/items", Some("http://proxy:8080"));
        let report = resolve_proxy_report(&prepared, Some("Basic dXNlcjpwYXNz"), &[]);
        let id = log.next_id();
        log.log_request(
            id,
            &prepared,
            "demo/create",
            &report,
            &[
                ("accept".into(), "application/json".into()),
                ("content-type".into(), "application/json".into()),
            ],
            Some("yap/0.1.0"),
        );
        log.log_redirect(
            id,
            StatusCode::FOUND,
            "https://api.example.com/items",
            "https://api.example.com/v2/items",
            false,
        );
        let record = ResponseRecord {
            timestamp: "2026-12-08T00:00:00Z".into(),
            request_ref: "demo/create".into(),
            method: "POST".into(),
            url: "https://api.example.com/items".into(),
            status: 201,
            status_text: "Created".into(),
            elapsed_ms: 42,
            size_bytes: 12,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: BodyKind::Text,
            body: r#"{"id":12345}"#.into(),
            final_url: "https://api.example.com/v2/items".into(),
        };
        log.log_response(
            id,
            &record,
            record.body.as_bytes(),
            Version::HTTP_11,
            Some("127.0.0.1:8080".parse().unwrap()),
        );
        log.log_prepare_error("demo/broken", "unresolved template variable(s): host");

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("yap debug session started at"), "{text}");
        assert!(text.contains("[#1] >>> REQUEST"), "{text}");
        assert!(text.contains("Method:           POST"), "{text}");
        assert!(
            text.contains("URL:              https://api.example.com/items"),
            "{text}"
        );
        assert!(
            text.contains("Proxy:            http://proxy:8080"),
            "{text}"
        );
        assert!(text.contains("Proxy-Auth:       Basic dXNlcjpwYXNz"), "{text}");
        assert!(text.contains("accept: application/json"), "{text}");
        assert!(text.contains(r#"{"hello":"world"}"#), "{text}");
        assert!(text.contains("[#1] ~~~ REDIRECT"), "{text}");
        assert!(text.contains("Status:           302 Found"), "{text}");
        assert!(text.contains("[#1] <<< RESPONSE"), "{text}");
        assert!(text.contains("Status:           201 Created"), "{text}");
        assert!(
            text.contains("Final-URL:        https://api.example.com/v2/items"),
            "{text}"
        );
        assert!(text.contains("Remote-Addr:      127.0.0.1:8080"), "{text}");
        assert!(text.contains(r#"{"id":12345}"#), "{text}");
        assert!(text.contains("[#2] !!! PREPARE ERROR"), "{text}");
        assert!(text.contains("unresolved template variable(s): host"), "{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn binary_response_body_is_logged_as_hex_preview() {
        let dir = std::env::temp_dir().join(format!("yap-dbg-bin-{}", uuid::Uuid::new_v4()));
        let path = dir.join(DEFAULT_LOG_FILENAME);
        let log = DebugLog::open(&path, &SessionInfo::default()).unwrap();
        let raw = vec![0x00, 0x01, 0xff, 0xfe];
        let record = ResponseRecord {
            timestamp: "2026-12-08T00:00:00Z".into(),
            request_ref: "demo/bin".into(),
            method: "GET".into(),
            url: "http://example.com/bin".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 5,
            size_bytes: 4,
            headers: vec![],
            content_type: Some("application/octet-stream".into()),
            body_kind: BodyKind::Binary,
            body: String::new(),
            final_url: "http://example.com/bin".into(),
        };
        log.log_response(1, &record, &raw, Version::HTTP_11, None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("00 01 ff fe"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn localhost_bypasses_process_env_and_yap_proxy_in_report() {
        let env = vec![
            ("HTTP_PROXY".into(), "http://env-proxy:8080".into()),
            ("HTTPS_PROXY".into(), "http://env-proxy:8443".into()),
            ("ALL_PROXY".into(), "socks5://env-proxy:1080".into()),
        ];

        let local_urls = [
            "http://localhost:8080/api",
            "http://LOCALHOST./api",
            "http://api.localhost/v1",
            "http://127.0.0.1:8080/",
            "http://127.12.34.56/",
            "http://[::1]:8080/",
            "http://[::ffff:127.0.0.1]:8080/",
            "http://0.0.0.0:8080/",
            "http://[::]:8080/",
        ];
        for url in local_urls {
            let p = sample_prepared(url, Some("http://yap-proxy:3128"));
            let r = resolve_proxy_report(&p, Some("Basic abc"), &env);
            assert!(
                r.effective.contains("localhost/loopback always bypasses proxy"),
                "expected localhost bypass for {url}, got: {}",
                r.effective
            );
            assert!(r.source.contains("localhost bypass"), "{}", r.source);
            assert_eq!(r.proxy_auth, None);
        }

        for url in [
            "https://example.com/a",
            "https://localhost.example.com/a",
            "https://notlocalhost.test/a",
        ] {
            let p = sample_prepared(url, None);
            let r = resolve_proxy_report(&p, None, &env);
            assert_eq!(r.effective, "http://env-proxy:8443", "url: {url}");
        }
    }
}
