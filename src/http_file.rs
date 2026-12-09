//! Read-only parser for JetBrains HTTP Client files (`.http` / `.rest`) and
//! environment files (`http-client.env.json` / `http-client.private.env.json`).
//!
//! Supported `.http` constructs:
//! - `###` request separators (with optional inline title)
//! - `# @name`, `# @no-redirect`, `# @timeout` directives (with `#` or `//`)
//! - File- and block-level `@var = value` variable declarations
//! - Request lines (`METHOD URL [HTTP/x.y]`, or bare URL defaulting to `GET`)
//! - Multi-line query continuations (`?key=val`, `&key=val`)
//! - Headers (skipping `#` / `//` commented-out headers)
//! - Inline bodies (with `BodyLang` derived from `Content-Type`) and external
//!   body references (`< ./file` and `<@ ./file`)
//! - Pre-request scripts (`< {% ... %}`, `< ./script.js`), response handlers
//!   (`> {% ... %}`, `> ./script.js`), and response redirects (`>> file`) are
//!   parsed and preserved as raw metadata without being executed.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{Body, BodyLang, Environment, Header, RequestDef};

pub const PUBLIC_ENV_FILE: &str = "http-client.env.json";
pub const PRIVATE_ENV_FILE: &str = "http-client.private.env.json";

#[derive(Debug, thiserror::Error)]
pub enum HttpFileError {
    #[error("could not read `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("`{path}` is not valid environment JSON: {source}")]
    InvalidEnvJson {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("`{path}` must be a JSON object mapping environment names to variable objects")]
    InvalidEnvShape { path: String },
}

pub type Result<T> = std::result::Result<T, HttpFileError>;

/// An external file body referenced via `< ./path` or `<@ ./path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyFile {
    pub path: PathBuf,
    /// `true` for `<@ ./path` (resolve `{{variables}}` inside the file),
    /// `false` for `< ./path` (send raw bytes/text).
    pub resolve_variables: bool,
}

/// One parsed request block inside an `.http` file.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpRequest {
    pub request: RequestDef,
    /// Whether this request block started with a `###` separator line.
    pub has_separator: bool,
    /// 1-indexed inclusive line span in the source `.http` file.
    pub line_start: usize,
    pub line_end: usize,
    /// `@var = value` declarations appearing in this request's preamble.
    pub variables: Vec<(String, String)>,
    /// Present when the request body is loaded from an external file (`< path`).
    pub body_file: Option<BodyFile>,
    /// Raw pre-request scripts (`< {% ... %}` or `< ./script.js`), not executed.
    pub pre_scripts: Vec<String>,
    /// Raw post-response scripts (`> {% ... %}` or `> ./script.js`), not executed.
    pub post_scripts: Vec<String>,
    /// Raw response redirect lines (`>> file` / `>>! file`), not executed.
    pub response_redirects: Vec<String>,
}

impl HttpRequest {
    pub fn has_scripts(&self) -> bool {
        !self.pre_scripts.is_empty() || !self.post_scripts.is_empty()
    }
}

/// A parsed `.http` or `.rest` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HttpFile {
    pub path: Option<PathBuf>,
    /// Top-level `@var = value` declarations appearing before the first request.
    pub variables: Vec<(String, String)>,
    /// Top-level global setup JS scripts (`< {% ... %}` / `< ./script.js`) appearing
    /// before the first `###` request block.
    pub global_scripts: Vec<String>,
    /// 1-indexed last line of the top-level preamble (0 if none).
    pub preamble_line_end: usize,
    pub requests: Vec<HttpRequest>,
    pub warnings: Vec<String>,
}

impl HttpFile {
    /// Variables visible to request `index`: top-level file variables followed
    /// by any `@var = value` declarations up through request `index`.
    pub fn variables_for(&self, index: usize) -> Vec<(String, String)> {
        let mut vars = self.variables.clone();
        for req in self.requests.iter().take(index + 1) {
            vars.extend(req.variables.iter().cloned());
        }
        vars
    }
}

/// Load and parse an `.http` / `.rest` file from disk.
pub fn load_http_file(path: &Path) -> Result<HttpFile> {
    let text = fs::read_to_string(path).map_err(|source| HttpFileError::Io {
        path: path.display().to_string(),
        source,
    })?;
    let mut file = parse_http_file(&text);
    file.path = Some(path.to_path_buf());
    Ok(file)
}

/// Parse the contents of a JetBrains `.http` / `.rest` file.
pub fn parse_http_file(input: &str) -> HttpFile {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let raw_lines: Vec<&str> = input.lines().collect();

    let mut file = HttpFile::default();
    let chunks = split_chunks(&raw_lines);

    for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
        parse_chunk(chunk, chunk_idx == 0, &mut file);
    }

    file
}

struct Chunk<'a> {
    has_separator: bool,
    title: Option<String>,
    /// 1-indexed line number where the chunk starts (either the `###` line or
    /// the first line of the file for chunk 0).
    line_start: usize,
    line_end: usize,
    /// `(1-indexed line number, line text)` pairs inside the chunk (excluding the `###` line).
    lines: Vec<(usize, &'a str)>,
}

/// Split lines on `###` separators, ignoring `###` inside `< {% ... %}` or
/// `> {% ... %}` inline script blocks.
fn split_chunks<'a>(lines: &[&'a str]) -> Vec<Chunk<'a>> {
    let mut chunks: Vec<Chunk<'a>> = Vec::new();
    let mut current: Option<Chunk<'a>> = None;
    let mut in_script = false;

    for (idx, &line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_start();

        if in_script {
            if let Some(chunk) = current.as_mut() {
                chunk.lines.push((line_no, line));
                chunk.line_end = line_no;
            }
            if line.contains("%}") {
                in_script = false;
            }
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("###") {
            if let Some(prev) = current.take() {
                chunks.push(prev);
            }
            let title = rest.trim();
            current = Some(Chunk {
                has_separator: true,
                title: (!title.is_empty()).then(|| title.to_string()),
                line_start: line_no,
                line_end: line_no,
                lines: Vec::new(),
            });
            continue;
        }

        let chunk = current.get_or_insert_with(|| Chunk {
            has_separator: false,
            title: None,
            line_start: line_no,
            line_end: line_no,
            lines: Vec::new(),
        });
        chunk.lines.push((line_no, line));
        chunk.line_end = line_no;

        if starts_inline_script(trimmed) && !script_closes_on_same_line(trimmed) {
            in_script = true;
        }
    }

    if let Some(last) = current {
        chunks.push(last);
    }
    chunks
}

fn starts_inline_script(trimmed: &str) -> bool {
    trimmed.starts_with("< {%") || trimmed.starts_with("> {%")
}

fn script_closes_on_same_line(trimmed: &str) -> bool {
    if let Some(open) = trimmed.find("{%") {
        trimmed[open + 2..].contains("%}")
    } else {
        false
    }
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with('#') || trimmed.starts_with("//")
}

fn strip_comment_prefix(trimmed: &str) -> Option<&str> {
    if let Some(rest) = trimmed.strip_prefix("//") {
        Some(rest.trim())
    } else {
        trimmed.strip_prefix('#').map(str::trim)
    }
}

fn parse_variable_decl(trimmed: &str) -> Option<(String, String)> {
    let rest = trimmed.strip_prefix('@')?;
    let (name, value) = rest.split_once('=')?;
    let name = name.trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return None;
    }
    Some((name.to_string(), value.trim().to_string()))
}

fn parse_timeout_ms(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Split numeric prefix from optional unit suffix (e.g. "5000", "5 s", "5s", "2m").
    let num_end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if num_end == 0 {
        return None;
    }
    let number: u64 = s[..num_end].parse().ok()?;
    let unit = s[num_end..].trim().to_ascii_lowercase();
    match unit.as_str() {
        "" | "ms" => Some(number),
        "s" => number.checked_mul(1_000),
        "m" => number.checked_mul(60_000),
        _ => None,
    }
}

fn parse_chunk(chunk: Chunk<'_>, is_first_chunk: bool, file: &mut HttpFile) {
    let mut i = 0;
    let lines = &chunk.lines;

    let mut variables: Vec<(String, String)> = Vec::new();
    let mut last_var_line: Option<usize> = None;
    let mut pre_scripts: Vec<String> = Vec::new();
    let mut explicit_name: Option<String> = None;
    let mut follow_redirects = true;
    let mut timeout_ms: Option<u64> = None;

    // 1. Preamble: blank lines, comments/directives, @var = val, pre-request scripts.
    while i < lines.len() {
        let (line_no, raw) = lines[i];
        let trimmed = raw.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if let Some(comment) = strip_comment_prefix(trimmed) {
            if let Some(rest) = comment.strip_prefix("@name")
                && (rest.is_empty()
                    || rest.starts_with(char::is_whitespace)
                    || rest.starts_with('='))
            {
                let name = rest.trim_start_matches([' ', '\t', '=']).trim();
                if !name.is_empty() {
                    explicit_name = Some(name.to_string());
                }
            } else if comment == "@no-redirect" || comment.starts_with("@no-redirect ") {
                follow_redirects = false;
            } else if let Some(rest) = comment.strip_prefix("@timeout")
                && (rest.is_empty()
                    || rest.starts_with(char::is_whitespace)
                    || rest.starts_with('='))
            {
                let raw_val = rest.trim_start_matches([' ', '\t', '=']).trim();
                match parse_timeout_ms(raw_val) {
                    Some(ms) => timeout_ms = Some(ms),
                    None => file.warnings.push(format!(
                        "line {line_no}: could not parse `@timeout {raw_val}`"
                    )),
                }
            }
            i += 1;
            continue;
        }

        if let Some((k, v)) = parse_variable_decl(trimmed) {
            variables.push((k, v));
            last_var_line = Some(line_no);
            i += 1;
            continue;
        }

        if trimmed.starts_with("< {%") {
            let (script, next_i) = collect_inline_script(lines, i);
            pre_scripts.push(script);
            i = next_i;
            continue;
        }

        if trimmed.starts_with("< ") {
            pre_scripts.push(trimmed.to_string());
            i += 1;
            continue;
        }

        // First non-preamble line must be the request line.
        break;
    }

    // No request line in this chunk: keep any top-level @vars / global scripts and move on.
    if i >= lines.len() {
        if is_first_chunk || file.requests.is_empty() {
            if !variables.is_empty() {
                file.variables.extend(variables);
            }
            if !pre_scripts.is_empty() {
                file.global_scripts.extend(pre_scripts);
            }
            file.preamble_line_end = chunk.line_end;
        } else if !variables.is_empty()
            && let Some(last) = file.requests.last_mut()
        {
            // Keep trailing variable declarations reachable for consistency.
            last.variables.extend(variables);
        }
        return;
    }

    // 2. Request line.
    let (req_line_no, req_line_raw) = lines[i];
    let (method, url) = parse_request_line(req_line_raw.trim());
    i += 1;

    if url.is_empty() {
        file.warnings.push(format!(
            "line {req_line_no}: skipped request line with no URL: `{}`",
            req_line_raw.trim()
        ));
        return;
    }

    let name = explicit_name
        .or(chunk.title)
        .unwrap_or_else(|| fallback_request_name(&method, &url));

    let mut req = RequestDef::new(name, method, url);
    req.follow_redirects = follow_redirects;
    if let Some(ms) = timeout_ms {
        req.timeout_ms = ms;
    }

    // 3. Multi-line query continuations (`?a=1`, `&b=2`), skipping comments between them.
    while i < lines.len() {
        let trimmed = lines[i].1.trim();
        if trimmed.is_empty() {
            break;
        }
        if is_comment_line(trimmed) {
            // Only consume comments here if a query continuation follows; otherwise
            // leave them for the header section (which skips them too).
            i += 1;
            continue;
        }
        if trimmed.starts_with('?') || trimmed.starts_with('&') {
            let without_version = strip_http_version(trimmed);
            let params_str = without_version.trim_start_matches(['?', '&']);
            for part in params_str.split('&') {
                if part.is_empty() {
                    continue;
                }
                match part.split_once('=') {
                    Some((k, v)) => req.query.push((k.to_string(), v.to_string())),
                    None => req.query.push((part.to_string(), String::new())),
                }
            }
            i += 1;
            continue;
        }
        break;
    }

    // 4. Headers (until blank line, response handler/redirect, or EOF).
    while i < lines.len() {
        let (line_no, raw) = lines[i];
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            i += 1;
            break;
        }
        if is_comment_line(trimmed) {
            i += 1;
            continue;
        }
        if is_post_section_start(trimmed) {
            break;
        }
        if let Some((hname, hval)) = raw.split_once(':') {
            let hname = hname.trim();
            if hname.is_empty() {
                file.warnings.push(format!(
                    "line {line_no}: ignored header with empty name: `{trimmed}`"
                ));
            } else {
                req.headers.push(Header {
                    name: hname.to_string(),
                    value: hval.trim().to_string(),
                });
            }
        } else {
            file.warnings.push(format!(
                "line {line_no}: ignored malformed header line: `{trimmed}`"
            ));
        }
        i += 1;
    }

    // 5. Body and trailing response handlers / redirects.
    let mut body_lines: Vec<&str> = Vec::new();
    let mut post_scripts: Vec<String> = Vec::new();
    let mut response_redirects: Vec<String> = Vec::new();
    let mut in_post_section = false;

    while i < lines.len() {
        let raw = lines[i].1;
        let trimmed = raw.trim();

        if trimmed.starts_with("> {%") {
            in_post_section = true;
            let (script, next_i) = collect_inline_script(lines, i);
            post_scripts.push(script);
            i = next_i;
            continue;
        }

        if trimmed.starts_with(">> ") || trimmed.starts_with(">>! ") {
            in_post_section = true;
            response_redirects.push(trimmed.to_string());
            i += 1;
            continue;
        }

        if trimmed.starts_with("> ") {
            in_post_section = true;
            post_scripts.push(trimmed.to_string());
            i += 1;
            continue;
        }

        if in_post_section {
            // Trailing blank lines or comments after response handlers are ignored.
            i += 1;
            continue;
        }

        body_lines.push(raw);
        i += 1;
    }

    // Trim trailing blank lines from the body (visual spacing before ### or > {%).
    while body_lines.last().is_some_and(|l| l.trim().is_empty()) {
        body_lines.pop();
    }
    // Trim leading blank lines that sit between the header separator and body.
    let first_non_empty = body_lines.iter().position(|l| !l.trim().is_empty());
    let mut body_file: Option<BodyFile> = None;

    if let Some(start) = first_non_empty {
        let trimmed_body = &body_lines[start..];
        if trimmed_body.len() == 1
            && let Some(bf) = parse_body_file_ref(trimmed_body[0].trim())
        {
            body_file = Some(bf);
        } else {
            let content = trimmed_body.join("\n");
            let lang = body_lang_from_headers(&req);
            req.body = Some(Body { lang, content });
        }
    }

    // If top-level variables existed in chunk 0 *before* the first request (no
    // `###` between them), store them in `file.variables` so subsequent requests
    // in the same file also inherit them, and start the request's span after
    // those declarations so saving the request preserves them verbatim.
    let (req_variables, line_start) =
        if is_first_chunk && !chunk.has_separator && file.requests.is_empty() {
            file.variables.extend(variables);
            let adjusted = match last_var_line {
                Some(vl) => lines
                    .iter()
                    .find(|(ln, raw)| *ln > vl && !raw.trim().is_empty())
                    .map(|(ln, _)| *ln)
                    .unwrap_or(req_line_no),
                None => chunk.line_start,
            };
            (Vec::new(), adjusted)
        } else {
            (variables, chunk.line_start)
        };

    file.requests.push(HttpRequest {
        request: req,
        has_separator: chunk.has_separator,
        line_start,
        line_end: chunk.line_end,
        variables: req_variables,
        body_file,
        pre_scripts,
        post_scripts,
        response_redirects,
    });
}

fn is_post_section_start(trimmed: &str) -> bool {
    trimmed.starts_with("> {%")
        || trimmed.starts_with("> ")
        || trimmed.starts_with(">> ")
        || trimmed.starts_with(">>! ")
}

fn collect_inline_script(lines: &[(usize, &str)], start: usize) -> (String, usize) {
    let mut collected = vec![lines[start].1];
    let trimmed = lines[start].1.trim_start();
    if script_closes_on_same_line(trimmed) {
        return (collected.join("\n"), start + 1);
    }
    let mut idx = start + 1;
    while idx < lines.len() {
        let line = lines[idx].1;
        collected.push(line);
        idx += 1;
        if line.contains("%}") {
            break;
        }
    }
    (collected.join("\n"), idx)
}

fn parse_body_file_ref(trimmed: &str) -> Option<BodyFile> {
    if let Some(rest) = trimmed.strip_prefix("<@ ") {
        let path = rest.trim();
        if !path.is_empty() {
            return Some(BodyFile {
                path: PathBuf::from(path),
                resolve_variables: true,
            });
        }
    } else if let Some(rest) = trimmed.strip_prefix("< ") {
        let path = rest.trim();
        if !path.is_empty() && !path.starts_with("{%") {
            return Some(BodyFile {
                path: PathBuf::from(path),
                resolve_variables: false,
            });
        }
    }
    None
}

fn body_lang_from_headers(req: &RequestDef) -> BodyLang {
    let Some(ct) = req.explicit_content_type() else {
        return BodyLang::Text;
    };
    let lower = ct.to_ascii_lowercase();
    if lower.contains("json") {
        BodyLang::Json
    } else if lower.contains("x-www-form-urlencoded") {
        BodyLang::Form
    } else {
        BodyLang::Text
    }
}

fn strip_http_version(line: &str) -> &str {
    let trimmed = line.trim_end();
    if let Some((prefix, last)) = trimmed.rsplit_once(char::is_whitespace)
        && is_http_version(last)
    {
        return prefix.trim_end();
    }
    trimmed
}

fn is_http_version(token: &str) -> bool {
    let upper = token.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "HTTP/1.0" | "HTTP/1.1" | "HTTP/2" | "HTTP/2.0" | "HTTP/3"
    )
}

fn parse_request_line(line: &str) -> (String, String) {
    let line = strip_http_version(line);
    if let Some((first, rest)) = line.split_once(char::is_whitespace) {
        let rest = rest.trim();
        if !rest.is_empty() && looks_like_method(first) {
            return (first.to_ascii_uppercase(), rest.to_string());
        }
    }
    ("GET".to_string(), line.trim().to_string())
}

fn looks_like_method(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphabetic() || c == '-' || c == '_')
}

fn fallback_request_name(method: &str, url: &str) -> String {
    // Prefer a compact path suffix when the URL has a scheme/host, otherwise
    // keep the raw URL template (e.g. "{{host}}/users").
    let display = if let Some((_, after_scheme)) = url.split_once("://") {
        match after_scheme.find('/') {
            Some(slash) => &after_scheme[slash..],
            None => url,
        }
    } else {
        url
    };
    format!("{method} {display}")
}

// ---- JetBrains environment files -------------------------------------------

/// A single environment variable with provenance (`secret` = came from
/// `http-client.private.env.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvEntry {
    pub key: String,
    pub value: String,
    pub secret: bool,
}

/// One named environment loaded from `http-client.env.json` /
/// `http-client.private.env.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpEnv {
    pub name: String,
    pub entries: Vec<EnvEntry>,
}

impl HttpEnv {
    pub fn get(&self, key: &str) -> Option<&EnvEntry> {
        self.entries.iter().rev().find(|e| e.key == key)
    }

    pub fn set(&mut self, key: String, value: String, secret: bool) {
        match self.entries.iter_mut().find(|e| e.key == key) {
            Some(slot) => {
                slot.value = value;
                slot.secret = secret;
            }
            None => self.entries.push(EnvEntry { key, value, secret }),
        }
    }

    /// Convert into yap's core [`Environment`] for [`crate::engine::prepare`].
    pub fn to_environment(&self) -> Environment {
        let mut env = Environment::new(&self.name);
        for entry in &self.entries {
            env.set(&entry.key, &entry.value);
        }
        env
    }

    /// Merge file-level `@var` defaults underneath this environment (so the
    /// active environment overrides file-level defaults, or vice versa if
    /// needed). Matches JetBrains resolution where environment variables fill
    /// `{{var}}` and `@var` values can themselves reference environment vars.
    pub fn to_environment_with_file_vars(&self, file_vars: &[(String, String)]) -> Environment {
        // First build the base env from http-client*.env.json.
        let base = self.to_environment();
        let mut combined = base.clone();

        // In JetBrains HTTP Client, in-file `@var = value` declarations can
        // reference environment variables (e.g. `@baseUrl = https://{{host}}`)
        // and are visible in the file alongside environment variables.
        for (k, raw_v) in file_vars {
            let resolved =
                crate::template::render(raw_v, &combined).unwrap_or_else(|_| raw_v.clone());
            // Environment variables take precedence over file-level defaults
            // when the same name exists in the active environment; otherwise
            // the in-file variable is added.
            if base.get(k).is_none() {
                combined.set(k, &resolved);
            }
        }
        combined
    }
}

/// Result of loading one or more JetBrains environment JSON files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvSet {
    pub environments: Vec<HttpEnv>,
    pub warnings: Vec<String>,
    shared: Vec<EnvEntry>,
}

impl EnvSet {
    pub fn get(&self, name: &str) -> Option<&HttpEnv> {
        self.environments.iter().find(|e| e.name == name)
    }

    pub fn names(&self) -> Vec<&str> {
        self.environments.iter().map(|e| e.name.as_str()).collect()
    }

    fn merge_layer(&mut self, layer: ParsedEnvFile) {
        self.warnings.extend(layer.warnings);

        // Accumulate $shared entries across layers (public -> private, parent ->
        // child) so environments introduced in later layers still inherit them.
        for entry in &layer.shared {
            match self.shared.iter_mut().find(|e| e.key == entry.key) {
                Some(slot) => {
                    slot.value = entry.value.clone();
                    slot.secret = entry.secret;
                }
                None => self.shared.push(entry.clone()),
            }
        }

        // Apply newly introduced $shared entries to environments already known.
        for env in &mut self.environments {
            for entry in &layer.shared {
                env.set(entry.key.clone(), entry.value.clone(), entry.secret);
            }
        }

        for incoming in layer.environments {
            match self
                .environments
                .iter_mut()
                .find(|e| e.name == incoming.name)
            {
                Some(existing) => {
                    for entry in incoming.entries {
                        existing.set(entry.key, entry.value, entry.secret);
                    }
                }
                None => {
                    let mut created = HttpEnv {
                        name: incoming.name,
                        entries: Vec::new(),
                    };
                    for entry in &self.shared {
                        created.set(entry.key.clone(), entry.value.clone(), entry.secret);
                    }
                    for entry in incoming.entries {
                        created.set(entry.key, entry.value, entry.secret);
                    }
                    self.environments.push(created);
                }
            }
        }
    }
}

struct ParsedEnvFile {
    shared: Vec<EnvEntry>,
    environments: Vec<HttpEnv>,
    warnings: Vec<String>,
}

/// Parse public and/or private JetBrains environment JSON text, merging private
/// over public.
pub fn parse_env_pair(public_json: Option<&str>, private_json: Option<&str>) -> Result<EnvSet> {
    let mut set = EnvSet::default();
    if let Some(text) = public_json {
        let layer = parse_env_file_str(text, PUBLIC_ENV_FILE, false)?;
        set.merge_layer(layer);
    }
    if let Some(text) = private_json {
        let layer = parse_env_file_str(text, PRIVATE_ENV_FILE, true)?;
        set.merge_layer(layer);
    }
    Ok(set)
}

/// Load `http-client.env.json` and `http-client.private.env.json` from a single
/// directory (missing files are simply skipped).
pub fn load_envs_from_dir(dir: &Path) -> Result<EnvSet> {
    let public = read_optional(&dir.join(PUBLIC_ENV_FILE))?;
    let private = read_optional(&dir.join(PRIVATE_ENV_FILE))?;
    let mut set = EnvSet::default();
    if let Some((path, text)) = public {
        set.merge_layer(parse_env_file_str(&text, &path, false)?);
    }
    if let Some((path, text)) = private {
        set.merge_layer(parse_env_file_str(&text, &path, true)?);
    }
    Ok(set)
}

/// Load environments for an `.http` file by walking from `workspace_root` down
/// to `file_dir`, so closer directories override parent directories and private
/// files override public files at each level.
pub fn load_envs_for_dir(file_dir: &Path, workspace_root: &Path) -> Result<EnvSet> {
    let mut chain: Vec<PathBuf> = Vec::new();
    let mut cursor = Some(file_dir);
    while let Some(dir) = cursor {
        chain.push(dir.to_path_buf());
        if dir == workspace_root {
            break;
        }
        cursor = dir.parent();
    }
    // Apply outermost (workspace_root) first, innermost (file_dir) last.
    chain.reverse();

    let mut set = EnvSet::default();
    for dir in chain {
        if let Some((path, text)) = read_optional(&dir.join(PUBLIC_ENV_FILE))? {
            set.merge_layer(parse_env_file_str(&text, &path, false)?);
        }
        if let Some((path, text)) = read_optional(&dir.join(PRIVATE_ENV_FILE))? {
            set.merge_layer(parse_env_file_str(&text, &path, true)?);
        }
    }
    Ok(set)
}

fn read_optional(path: &Path) -> Result<Option<(String, String)>> {
    if !path.is_file() {
        return Ok(None);
    }
    let display = path.display().to_string();
    let text = fs::read_to_string(path).map_err(|source| HttpFileError::Io {
        path: display.clone(),
        source,
    })?;
    Ok(Some((display, text)))
}

fn parse_env_file_str(text: &str, path_label: &str, secret: bool) -> Result<ParsedEnvFile> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root: Value =
        serde_json::from_str(text).map_err(|source| HttpFileError::InvalidEnvJson {
            path: path_label.to_string(),
            source,
        })?;
    let Some(map) = root.as_object() else {
        return Err(HttpFileError::InvalidEnvShape {
            path: path_label.to_string(),
        });
    };

    let mut shared: Vec<EnvEntry> = Vec::new();
    let mut environments: Vec<HttpEnv> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for (env_name, env_val) in map {
        let Some(vars_obj) = env_val.as_object() else {
            warnings.push(format!(
                "`{path_label}`: skipped `{env_name}` (expected a JSON object of variables)"
            ));
            continue;
        };

        let mut entries: Vec<EnvEntry> = Vec::new();
        for (key, val) in vars_obj {
            match scalar_to_string(val) {
                Some(s) => entries.push(EnvEntry {
                    key: key.clone(),
                    value: s,
                    secret,
                }),
                None => warnings.push(format!(
                    "`{path_label}`: skipped non-scalar variable `{env_name}.{key}`"
                )),
            }
        }

        if env_name == "$shared" {
            shared.extend(entries);
        } else {
            environments.push(HttpEnv {
                name: env_name.clone(),
                entries,
            });
        }
    }

    Ok(ParsedEnvFile {
        shared,
        environments,
        warnings,
    })
}

fn scalar_to_string(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => Some(String::new()),
        Value::Array(_) | Value::Object(_) => None,
    }
}

// ---- span-preserving serialization -----------------------------------------

/// Format a single [`HttpRequest`] back into JetBrains `.http` syntax,
/// preserving directives, block `@var` declarations, pre/post scripts,
/// response redirects, and external `< ./file` bodies.
pub fn format_request_block(http_req: &HttpRequest) -> String {
    let req = &http_req.request;
    let mut lines: Vec<String> = Vec::new();

    if http_req.has_separator {
        if req.name.trim().is_empty() {
            lines.push("###".to_string());
        } else {
            lines.push(format!("### {}", req.name.trim()));
        }
    }

    if !req.follow_redirects {
        lines.push("# @no-redirect".to_string());
    }
    if req.timeout_ms != 30_000 {
        lines.push(format!("# @timeout {}", req.timeout_ms));
    }

    for (k, v) in &http_req.variables {
        lines.push(format!("@{k} = {v}"));
    }
    for script in &http_req.pre_scripts {
        lines.push(script.clone());
    }

    lines.push(format!("{} {}", req.method.trim(), req.url.trim()));

    let mut has_query = req.url.contains('?');
    for (k, v) in &req.query {
        let prefix = if has_query { '&' } else { '?' };
        has_query = true;
        if v.is_empty() {
            lines.push(format!("  {prefix}{k}"));
        } else {
            lines.push(format!("  {prefix}{k}={v}"));
        }
    }

    for header in &req.headers {
        lines.push(format!("{}: {}", header.name, header.value));
    }

    let mut wrote_body = false;
    if let Some(body) = &req.body {
        if !body.content.is_empty() {
            lines.push(String::new());
            lines.push(body.content.clone());
            wrote_body = true;
        }
    } else if let Some(bf) = &http_req.body_file {
        lines.push(String::new());
        let prefix = if bf.resolve_variables { "<@" } else { "<" };
        lines.push(format!("{prefix} {}", bf.path.display()));
        wrote_body = true;
    }

    if !http_req.post_scripts.is_empty() || !http_req.response_redirects.is_empty() {
        if wrote_body {
            lines.push(String::new());
        }
        for script in &http_req.post_scripts {
            lines.push(script.clone());
        }
        for redir in &http_req.response_redirects {
            lines.push(redir.clone());
        }
    }

    lines.join("\n")
}

/// Replace only the line span `http_req.line_start..=http_req.line_end` inside
/// `original`, leaving all other requests, comments, and top-level variables
/// untouched and preserving `\r\n` vs `\n` line endings.
pub fn replace_request_in_str(original: &str, http_req: &HttpRequest) -> String {
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let has_bom = original.starts_with('\u{feff}');
    let body = original.strip_prefix('\u{feff}').unwrap_or(original);
    let raw_lines: Vec<&str> = body.lines().collect();

    let start_idx = http_req.line_start.saturating_sub(1).min(raw_lines.len());
    let end_idx = http_req.line_end.min(raw_lines.len());

    let replacement = format_request_block(http_req);
    let mut out_lines: Vec<String> = Vec::new();

    for line in &raw_lines[..start_idx] {
        out_lines.push((*line).to_string());
    }
    for line in replacement.lines() {
        out_lines.push(line.to_string());
    }

    // Preserve a single blank line before the next `###` section if one follows.
    if end_idx < raw_lines.len()
        && !out_lines.last().is_some_and(|l| l.trim().is_empty())
        && !raw_lines[end_idx].trim().is_empty()
    {
        out_lines.push(String::new());
    }
    for line in &raw_lines[end_idx..] {
        out_lines.push((*line).to_string());
    }

    let mut result = String::new();
    if has_bom {
        result.push('\u{feff}');
    }
    result.push_str(&out_lines.join(eol));
    if original.ends_with('\n') || !result.is_empty() {
        result.push_str(eol);
    }
    result
}

/// Remove a single [`HttpRequest`] block from its `.http` file text while
/// leaving file-level variables, comments, and sibling requests untouched.
pub fn remove_request_in_str(original: &str, http_req: &HttpRequest) -> String {
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let has_bom = original.starts_with('\u{feff}');
    let body = original.strip_prefix('\u{feff}').unwrap_or(original);
    let raw_lines: Vec<&str> = body.lines().collect();

    let start_idx = http_req.line_start.saturating_sub(1).min(raw_lines.len());
    let mut end_idx = http_req.line_end.min(raw_lines.len());

    // Skip trailing blank lines immediately following the removed block.
    while end_idx < raw_lines.len() && raw_lines[end_idx].trim().is_empty() {
        end_idx += 1;
    }

    let mut out_lines: Vec<String> = Vec::new();
    for line in &raw_lines[..start_idx] {
        out_lines.push((*line).to_string());
    }
    // Trim extra blank lines at the seam if nothing follows.
    if end_idx >= raw_lines.len() {
        while out_lines.last().is_some_and(|l| l.trim().is_empty()) {
            out_lines.pop();
        }
    }
    for line in &raw_lines[end_idx..] {
        out_lines.push((*line).to_string());
    }

    let mut result = String::new();
    if has_bom {
        result.push('\u{feff}');
    }
    if !out_lines.is_empty() {
        result.push_str(&out_lines.join(eol));
        result.push_str(eol);
    }
    result
}

/// Replace or insert the top-level preamble (`@var = value` and global `< {% ... %}`
/// setup scripts) before the first request block in an `.http` file.
pub fn replace_preamble_in_str(
    original: &str,
    variables: &[(String, String)],
    global_scripts: &[String],
    prev_preamble_end: usize,
) -> String {
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let has_bom = original.starts_with('\u{feff}');
    let body = original.strip_prefix('\u{feff}').unwrap_or(original);
    let raw_lines: Vec<&str> = body.lines().collect();

    let mut cut = prev_preamble_end.min(raw_lines.len());
    while cut < raw_lines.len() && raw_lines[cut].trim().is_empty() {
        cut += 1;
    }

    let mut out_lines: Vec<String> = Vec::new();
    for (k, v) in variables {
        out_lines.push(format!("@{k} = {v}"));
    }
    for script in global_scripts {
        let trimmed = script.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out_lines.is_empty() {
            out_lines.push(String::new());
        }
        for line in trimmed.lines() {
            out_lines.push(line.to_string());
        }
    }

    if !out_lines.is_empty() && cut < raw_lines.len() {
        out_lines.push(String::new());
    }
    for line in &raw_lines[cut..] {
        out_lines.push((*line).to_string());
    }

    let mut result = String::new();
    if has_bom {
        result.push('\u{feff}');
    }
    if !out_lines.is_empty() {
        result.push_str(&out_lines.join(eol));
        result.push_str(eol);
    }
    result
}

/// Atomically save an updated top-level preamble (`@var`s + global JS setup) into an `.http` file.
pub fn save_http_preamble(
    path: &Path,
    variables: &[(String, String)],
    global_scripts: &[String],
    prev_preamble_end: usize,
) -> Result<()> {
    let display = path.display().to_string();
    let original = fs::read_to_string(path).map_err(|source| HttpFileError::Io {
        path: display.clone(),
        source,
    })?;
    let updated = replace_preamble_in_str(&original, variables, global_scripts, prev_preamble_end);
    crate::store::write_atomic(path, updated.as_bytes()).map_err(|err| match err {
        crate::store::StoreError::Io(source) => HttpFileError::Io {
            path: display,
            source,
        },
        other => HttpFileError::Io {
            path: display,
            source: std::io::Error::other(other.to_string()),
        },
    })
}

/// Atomically save an updated [`HttpRequest`] back into its `.http` file on disk.
pub fn save_http_request(path: &Path, http_req: &HttpRequest) -> Result<()> {
    let display = path.display().to_string();
    let original = fs::read_to_string(path).map_err(|source| HttpFileError::Io {
        path: display.clone(),
        source,
    })?;
    let updated = replace_request_in_str(&original, http_req);
    crate::store::write_atomic(path, updated.as_bytes()).map_err(|err| match err {
        crate::store::StoreError::Io(source) => HttpFileError::Io {
            path: display,
            source,
        },
        other => HttpFileError::Io {
            path: display,
            source: std::io::Error::other(other.to_string()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;

    #[test]
    fn parses_single_request_without_separator() {
        let input = "\
GET https://api.example.com/users HTTP/1.1
Accept: application/json
";
        let file = parse_http_file(input);
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
        assert_eq!(file.requests.len(), 1);
        let r = &file.requests[0].request;
        assert_eq!(r.method, "GET");
        assert_eq!(r.url, "https://api.example.com/users");
        assert_eq!(r.name, "GET /users");
        assert_eq!(r.headers.len(), 1);
        assert_eq!(r.headers[0].name, "Accept");
        assert_eq!(r.headers[0].value, "application/json");
        assert!(r.body.is_none());
    }

    #[test]
    fn bare_url_defaults_to_get() {
        let file = parse_http_file("https://example.com/health\n");
        assert_eq!(file.requests.len(), 1);
        assert_eq!(file.requests[0].request.method, "GET");
        assert_eq!(file.requests[0].request.url, "https://example.com/health");
    }

    #[test]
    fn parses_multiple_requests_with_titles_directives_and_vars() {
        let input = "\
@host = https://api.test
@version = v1

### List users
# @no-redirect
# @timeout 5 s
GET {{host}}/{{version}}/users
  ?page=2
  # commented query line
  &limit=25
Accept: application/json
// X-Disabled: ignored

### Create user
# @name createUser
POST {{host}}/{{version}}/users HTTP/2
Content-Type: application/json
Authorization: Bearer {{token}}

{
  \"name\": \"Ada\",
  \"note\": \"# not a comment\"
}
";
        let file = parse_http_file(input);
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
        assert_eq!(
            file.variables,
            vec![
                ("host".into(), "https://api.test".into()),
                ("version".into(), "v1".into()),
            ]
        );
        assert_eq!(file.requests.len(), 2);

        let r0 = &file.requests[0];
        assert_eq!(r0.request.name, "List users");
        assert_eq!(r0.request.method, "GET");
        assert_eq!(r0.request.url, "{{host}}/{{version}}/users");
        assert!(!r0.request.follow_redirects);
        assert_eq!(r0.request.timeout_ms, 5_000);
        assert_eq!(
            r0.request.query,
            vec![("page".into(), "2".into()), ("limit".into(), "25".into())]
        );
        assert_eq!(r0.request.headers.len(), 1);
        assert_eq!(r0.request.headers[0].name, "Accept");

        let r1 = &file.requests[1];
        // # @name takes precedence over ### title
        assert_eq!(r1.request.name, "createUser");
        assert_eq!(r1.request.method, "POST");
        assert_eq!(r1.request.url, "{{host}}/{{version}}/users");
        assert!(r1.request.follow_redirects);
        let body = r1.request.body.as_ref().unwrap();
        assert_eq!(body.lang, BodyLang::Json);
        assert!(body.content.contains("\"# not a comment\""));
    }

    #[test]
    fn preserves_scripts_and_does_not_split_on_separator_inside_script() {
        let input = "\
### Login
< {%
  // ### this is inside a pre-request script, not a separator
  request.variables.set(\"ts\", \"123\");
%}
POST https://api.test/login
Content-Type: application/json

{\"user\": \"ada\"}

> {%
  client.test(\"ok\", function() {
    // ### also inside a script
    client.assert(response.status === 200);
  });
  client.global.set(\"token\", response.body.token);
%}
>> ./last-login.json

### Profile
< ./pre-auth.js
GET https://api.test/me
> ./check-profile.js
";
        let file = parse_http_file(input);
        assert!(file.warnings.is_empty(), "{:?}", file.warnings);
        assert_eq!(file.requests.len(), 2);

        let login = &file.requests[0];
        assert_eq!(login.request.name, "Login");
        assert!(login.has_scripts());
        assert_eq!(login.pre_scripts.len(), 1);
        assert!(login.pre_scripts[0].contains("request.variables.set"));
        assert_eq!(login.post_scripts.len(), 1);
        assert!(login.post_scripts[0].contains("client.global.set"));
        assert_eq!(login.response_redirects, vec![">> ./last-login.json"]);
        assert_eq!(
            login.request.body.as_ref().unwrap().content,
            "{\"user\": \"ada\"}"
        );

        let profile = &file.requests[1];
        assert_eq!(profile.request.name, "Profile");
        assert!(profile.has_scripts());
        assert_eq!(profile.pre_scripts, vec!["< ./pre-auth.js"]);
        assert_eq!(profile.post_scripts, vec!["> ./check-profile.js"]);
        assert!(profile.request.body.is_none());
    }

    #[test]
    fn parses_external_body_file_references() {
        let input = "\
### Raw file
POST https://api.test/upload
Content-Type: application/json

< ./payload.json

### Templated file
POST https://api.test/templated
Content-Type: application/json

<@ ./template.json
";
        let file = parse_http_file(input);
        assert_eq!(file.requests.len(), 2);
        assert!(file.requests[0].request.body.is_none());
        assert_eq!(
            file.requests[0].body_file,
            Some(BodyFile {
                path: PathBuf::from("./payload.json"),
                resolve_variables: false,
            })
        );
        assert_eq!(
            file.requests[1].body_file,
            Some(BodyFile {
                path: PathBuf::from("./template.json"),
                resolve_variables: true,
            })
        );
    }

    #[test]
    fn handles_crlf_and_bom_cleanly() {
        let input = "\u{feff}### Ping\r\nGET https://api.test/ping\r\nX-One: 1\r\n\r\nhello\r\n";
        let file = parse_http_file(input);
        assert_eq!(file.requests.len(), 1);
        assert_eq!(file.requests[0].request.name, "Ping");
        assert_eq!(file.requests[0].request.headers[0].value, "1");
        assert_eq!(
            file.requests[0].request.body.as_ref().unwrap().content,
            "hello"
        );
    }

    #[test]
    fn handles_single_line_inline_scripts() {
        let input = "\
### Quick
< {% request.variables.set('a', '1'); %}
GET https://api.test/quick
> {% client.assert(response.status === 200); %}
";
        let file = parse_http_file(input);
        assert_eq!(file.requests.len(), 1);
        assert_eq!(file.requests[0].pre_scripts.len(), 1);
        assert_eq!(file.requests[0].post_scripts.len(), 1);
    }

    #[test]
    fn merges_public_private_and_shared_env_json() {
        let public = r#"{
            "$shared": {
                "api_version": "v2",
                "timeout": 30
            },
            "dev": {
                "host": "https://dev.example.com",
                "token": "placeholder",
                "Security": { "verifyHostCertificate": false }
            },
            "prod": {
                "host": "https://api.example.com"
            }
        }"#;
        let private = r#"{
            "dev": {
                "token": "real-dev-secret"
            },
            "local": {
                "host": "http://localhost:8080",
                "token": "local-secret"
            }
        }"#;

        let set = parse_env_pair(Some(public), Some(private)).unwrap();
        // Non-scalar Security object produces a warning instead of failing.
        assert_eq!(set.warnings.len(), 1);
        assert!(set.warnings[0].contains("dev.Security"));

        let dev = set.get("dev").unwrap();
        assert_eq!(dev.get("api_version").unwrap().value, "v2");
        assert!(!dev.get("api_version").unwrap().secret);
        assert_eq!(dev.get("timeout").unwrap().value, "30");
        assert_eq!(dev.get("host").unwrap().value, "https://dev.example.com");
        assert_eq!(dev.get("token").unwrap().value, "real-dev-secret");
        assert!(dev.get("token").unwrap().secret);

        // Private-only environment also exists and inherits $shared from public.
        let local = set.get("local").unwrap();
        assert_eq!(local.get("api_version").unwrap().value, "v2");
        assert_eq!(local.get("timeout").unwrap().value, "30");
        assert_eq!(local.get("host").unwrap().value, "http://localhost:8080");
        assert!(local.get("token").unwrap().secret);
    }

    #[test]
    fn walks_directory_hierarchy_for_env_files() {
        let root = std::env::temp_dir().join(format!("yap-http-env-{}", uuid::Uuid::new_v4()));
        let sub = root.join("users");
        fs::create_dir_all(&sub).unwrap();

        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://root.test", "token": "root-pub"}}"#,
        )
        .unwrap();
        fs::write(
            root.join(PRIVATE_ENV_FILE),
            r#"{"dev": {"token": "root-priv"}}"#,
        )
        .unwrap();
        fs::write(
            sub.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://sub.test"}}"#,
        )
        .unwrap();

        let set = load_envs_for_dir(&sub, &root).unwrap();
        let dev = set.get("dev").unwrap();
        assert_eq!(dev.get("host").unwrap().value, "https://sub.test");
        assert_eq!(dev.get("token").unwrap().value, "root-priv");
        assert!(dev.get("token").unwrap().secret);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn parsed_http_request_and_env_prepare_cleanly_through_engine() {
        let http = "\
@base = {{host}}/api/{{ver}}

### Get item
GET {{base}}/items
  ?expand=true
Authorization: Bearer {{token}}
Accept: application/json
";
        let public = r#"{"dev": {"host": "https://staging.test", "ver": "v1"}}"#;
        let private = r#"{"dev": {"token": "s3cret"}}"#;

        let file = parse_http_file(http);
        let envs = parse_env_pair(Some(public), Some(private)).unwrap();
        let dev = envs.get("dev").unwrap();
        let env = dev.to_environment_with_file_vars(&file.variables_for(0));

        let prepared = engine::prepare(&file.requests[0].request, &env).unwrap();
        assert_eq!(prepared.method, reqwest::Method::GET);
        assert_eq!(
            prepared.url,
            "https://staging.test/api/v1/items?expand=true"
        );
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer s3cret")
        );
    }

    #[test]
    fn file_variables_are_scoped_cumulatively_across_blocks() {
        let input = "\
@a = 1

### First
GET https://api.test/{{a}}

### Second
@b = 2
GET https://api.test/{{a}}/{{b}}
";
        let file = parse_http_file(input);
        assert_eq!(file.variables_for(0), vec![("a".into(), "1".into())]);
        assert_eq!(
            file.variables_for(1),
            vec![("a".into(), "1".into()), ("b".into(), "2".into())]
        );
    }

    #[test]
    fn span_preserving_save_keeps_vars_scripts_and_sibling_requests_intact() {
        let original = "\
@host = https://api.test

### First
# @no-redirect
GET {{host}}/first
Accept: application/json

> {%
  client.assert(response.status === 200);
%}

### Second
POST {{host}}/second
Content-Type: application/json

{\"unchanged\": true}
";
        let file = parse_http_file(original);
        let mut edited = file.requests[0].clone();
        edited.request.method = "POST".into();
        edited.request.url = "{{host}}/updated".into();
        edited.request.headers.push(Header {
            name: "X-Custom".into(),
            value: "42".into(),
        });
        edited.request.body = Some(Body {
            lang: BodyLang::Json,
            content: "{\n  \"hello\": \"world\"\n}".into(),
        });

        let rewritten = replace_request_in_str(original, &edited);
        assert!(
            rewritten.contains("@host = https://api.test"),
            "{rewritten}"
        );
        assert!(rewritten.contains("# @no-redirect"), "{rewritten}");
        assert!(
            rewritten.contains("client.assert(response.status === 200);"),
            "{rewritten}"
        );
        assert!(rewritten.contains("{\"unchanged\": true}"), "{rewritten}");

        let reparsed = parse_http_file(&rewritten);
        assert_eq!(reparsed.requests.len(), 2);
        assert_eq!(
            reparsed.variables,
            vec![("host".into(), "https://api.test".into())]
        );
        assert_eq!(reparsed.requests[0].request.method, "POST");
        assert_eq!(reparsed.requests[0].request.url, "{{host}}/updated");
        assert_eq!(reparsed.requests[0].request.headers.len(), 2);
        assert!(reparsed.requests[0].has_scripts());
        assert_eq!(reparsed.requests[1].request.name, "Second");
        assert_eq!(
            reparsed.requests[1].request.body.as_ref().unwrap().content,
            "{\"unchanged\": true}"
        );
    }

    #[test]
    fn saving_first_request_without_separator_preserves_top_level_vars() {
        let original = "@host = https://api.test\r\n\r\nGET {{host}}/ping\r\nAccept: */*\r\n";
        let file = parse_http_file(original);
        let mut edited = file.requests[0].clone();
        edited.request.url = "{{host}}/health".into();

        let rewritten = replace_request_in_str(original, &edited);
        assert!(rewritten.contains("\r\n"), "preserves CRLF");
        assert!(rewritten.starts_with("@host = https://api.test\r\n"));
        let reparsed = parse_http_file(&rewritten);
        assert_eq!(
            reparsed.variables,
            vec![("host".into(), "https://api.test".into())]
        );
        assert_eq!(reparsed.requests[0].request.url, "{{host}}/health");
    }
}
