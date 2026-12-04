//! JavaScript execution for JetBrains `.http` global setup, pre-request, and
//! post-response scripts using `boa_engine`.
//!
//! Scripts run inside a fresh sandboxed `boa_engine::Context` with loop and
//! recursion limits so a buggy script cannot hang the TUI or access the host
//! filesystem/network.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{Environment, RequestDef, ResponseRecord};

/// Result of a single `client.test(name, fn)` invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

/// Aggregated output from running global setup, pre-request, and/or
/// post-response scripts for one request execution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptOutcome {
    /// Updated session-wide `client.global` key-value map.
    pub globals: BTreeMap<String, String>,
    /// Per-request variables set via `request.variables.set(k, v)`.
    pub request_vars: BTreeMap<String, String>,
    /// Results of `client.test(...)` blocks.
    pub tests: Vec<TestResult>,
    /// Lines emitted via `client.log(...)` / `console.log(...)`.
    pub logs: Vec<String>,
    /// Any JS syntax, runtime, or script-file-read errors.
    pub errors: Vec<String>,
}

impl ScriptOutcome {
    pub fn has_activity(&self) -> bool {
        !self.tests.is_empty() || !self.logs.is_empty() || !self.errors.is_empty()
    }

    pub fn passed_count(&self) -> usize {
        self.tests.iter().filter(|t| t.passed).count()
    }

    pub fn failed_count(&self) -> usize {
        self.tests.iter().filter(|t| !t.passed).count()
    }

    /// Merge a post-script outcome onto a pre-script outcome.
    pub fn merge_post(&mut self, post: ScriptOutcome) {
        self.globals = post.globals;
        self.tests.extend(post.tests);
        self.logs.extend(post.logs);
        self.errors.extend(post.errors);
    }
}

/// Extract raw JS code from a JetBrains `.http` script block (`< {% ... %}`,
/// `> {% ... %}`, `< ./file.js`, or `> ./file.js`).
pub fn extract_script_source(raw: &str, base_dir: Option<&Path>) -> Result<String, String> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("< {%")
        .or_else(|| trimmed.strip_prefix("> {%"))
    {
        let body = rest.strip_suffix("%}").unwrap_or(rest);
        return Ok(body.trim().to_string());
    }
    if let Some(path_str) = trimmed
        .strip_prefix("< ")
        .or_else(|| trimmed.strip_prefix("> "))
    {
        let rel = path_str.trim();
        let path = match base_dir {
            Some(dir) => dir.join(rel),
            None => Path::new(rel).to_path_buf(),
        };
        return fs::read_to_string(&path)
            .map_err(|e| format!("could not read script `{}`: {e}", path.display()));
    }
    Ok(trimmed.to_string())
}

/// Wrap raw JS body text into an inline `< {% ... %}` (pre/global) or
/// `> {% ... %}` (post) block for storing in an `.http` file.
pub fn wrap_inline_script(prefix: char, code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let indented = trimmed
        .lines()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                format!("    {l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{prefix} {{%\n{indented}\n%}}")
}

/// Execute file-level global JS setup blocks followed by request-level
/// pre-request scripts (`< {% ... %}` / `< ./script.js`).
pub fn run_pre_scripts(
    global_scripts: &[String],
    pre_scripts: &[String],
    base_dir: Option<&Path>,
    env: &Environment,
    globals: &BTreeMap<String, String>,
    request: &RequestDef,
) -> ScriptOutcome {
    let all_scripts: Vec<&String> = global_scripts.iter().chain(pre_scripts.iter()).collect();
    if all_scripts.is_empty() {
        return ScriptOutcome {
            globals: globals.clone(),
            ..Default::default()
        };
    }
    run_js_batch(&all_scripts, base_dir, env, globals, Some(request), None)
}

/// Execute request-level post-response scripts (`> {% ... %}` / `> ./script.js`).
pub fn run_post_scripts(
    post_scripts: &[String],
    base_dir: Option<&Path>,
    env: &Environment,
    globals: &BTreeMap<String, String>,
    response: &ResponseRecord,
) -> ScriptOutcome {
    if post_scripts.is_empty() {
        return ScriptOutcome {
            globals: globals.clone(),
            ..Default::default()
        };
    }
    let refs: Vec<&String> = post_scripts.iter().collect();
    run_js_batch(&refs, base_dir, env, globals, None, Some(response))
}

#[derive(Serialize)]
struct JsInit<'a> {
    globals: &'a BTreeMap<String, String>,
    env: &'a BTreeMap<String, String>,
    request: Option<JsRequest<'a>>,
    response: Option<JsResponse<'a>>,
}

#[derive(Serialize)]
struct JsRequest<'a> {
    method: &'a str,
    url: &'a str,
    body: Option<&'a str>,
    headers: Vec<(&'a str, &'a str)>,
}

#[derive(Serialize)]
struct JsResponse<'a> {
    status: u16,
    body_text: &'a str,
    content_type: &'a str,
    headers: &'a [(String, String)],
}

#[derive(Deserialize)]
struct JsExport {
    globals: BTreeMap<String, String>,
    request_vars: BTreeMap<String, String>,
    tests: Vec<TestResult>,
    logs: Vec<String>,
}

const JS_PRELUDE: &str = r#"
const __yap = {
    globals: Object.assign({}, __yap_init.globals || {}),
    env: Object.assign({}, __yap_init.env || {}),
    request_vars: {},
    tests: [],
    logs: [],
};

function __yap_str(v) {
    if (v === undefined) return "undefined";
    if (v === null) return "null";
    if (typeof v === "object") {
        try { return JSON.stringify(v); } catch (_) { return String(v); }
    }
    return String(v);
}

const client = {
    global: {
        get(key) { return __yap.globals[String(key)]; },
        set(key, val) {
            if (val === undefined || val === null) {
                delete __yap.globals[String(key)];
            } else {
                __yap.globals[String(key)] = String(val);
            }
        },
        isEmpty() { return Object.keys(__yap.globals).length === 0; },
        clear(key) { delete __yap.globals[String(key)]; },
        clearAll() { __yap.globals = {}; },
    },
    log(...args) {
        __yap.logs.push(args.map(__yap_str).join(" "));
    },
    assert(cond, message) {
        if (!cond) {
            throw new Error(message ? String(message) : "Assertion failed");
        }
    },
    test(name, fn) {
        try {
            fn();
            __yap.tests.push({ name: String(name), passed: true, message: null });
        } catch (err) {
            __yap.tests.push({
                name: String(name),
                passed: false,
                message: err && err.message ? String(err.message) : String(err),
            });
        }
    },
};

const console = {
    log: (...args) => client.log(...args),
    info: (...args) => client.log(...args),
    warn: (...args) => client.log(...args),
    error: (...args) => client.log(...args),
};

const request = {
    method: __yap_init.request ? __yap_init.request.method : "",
    url: __yap_init.request ? __yap_init.request.url : "",
    body: __yap_init.request ? __yap_init.request.body : null,
    variables: {
        get(key) { return __yap.request_vars[String(key)]; },
        set(key, val) {
            if (val === undefined || val === null) {
                delete __yap.request_vars[String(key)];
            } else {
                __yap.request_vars[String(key)] = String(val);
            }
        },
    },
    environment: {
        get(key) { return __yap.env[String(key)]; },
    },
};

const response = (() => {
    if (!__yap_init.response) return null;
    const r = __yap_init.response;
    const ct = r.content_type || "";
    const mimeType = ct.split(";")[0].trim();
    let parsedBody = r.body_text;
    if (mimeType.toLowerCase().includes("json") || (r.body_text && (r.body_text.trim().startsWith("{") || r.body_text.trim().startsWith("[")))) {
        try { parsedBody = JSON.parse(r.body_text); } catch (_) {}
    }
    return {
        status: r.status,
        body: parsedBody,
        contentType: { mimeType, raw: ct },
        headers: {
            valueOf(name) {
                const target = String(name).toLowerCase();
                for (const [k, v] of r.headers) {
                    if (k.toLowerCase() === target) return v;
                }
                return null;
            },
            valuesOf(name) {
                const target = String(name).toLowerCase();
                const out = [];
                for (const [k, v] of r.headers) {
                    if (k.toLowerCase() === target) out.push(v);
                }
                return out;
            },
        },
    };
})();
"#;

#[cfg(feature = "js")]
fn run_js_batch(
    scripts: &[&String],
    base_dir: Option<&Path>,
    env: &Environment,
    globals: &BTreeMap<String, String>,
    request: Option<&RequestDef>,
    response: Option<&ResponseRecord>,
) -> ScriptOutcome {
    use boa_engine::{Context, Source};

    let mut outcome = ScriptOutcome {
        globals: globals.clone(),
        ..Default::default()
    };

    let env_map: BTreeMap<String, String> = env
        .variables
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let init = JsInit {
        globals,
        env: &env_map,
        request: request.map(|r| JsRequest {
            method: r.method.as_str(),
            url: r.url.as_str(),
            body: r.body.as_ref().map(|b| b.content.as_str()),
            headers: r
                .headers
                .iter()
                .map(|h| (h.name.as_str(), h.value.as_str()))
                .collect(),
        }),
        response: response.map(|r| JsResponse {
            status: r.status,
            body_text: r.body.as_str(),
            content_type: r.content_type.as_deref().unwrap_or(""),
            headers: &r.headers,
        }),
    };

    let init_json = match serde_json::to_string(&init) {
        Ok(json) => json,
        Err(err) => {
            outcome
                .errors
                .push(format!("failed to serialize script context: {err}"));
            return outcome;
        }
    };

    let mut ctx = Context::default();
    ctx.runtime_limits_mut().set_loop_iteration_limit(100_000);
    ctx.runtime_limits_mut().set_recursion_limit(64);

    let bootstrap = format!("const __yap_init = {init_json};\n{JS_PRELUDE}");
    if let Err(err) = ctx.eval(Source::from_bytes(bootstrap.as_bytes())) {
        outcome
            .errors
            .push(format!("script runtime init error: {err}"));
        return outcome;
    }

    for raw in scripts {
        let code = match extract_script_source(raw, base_dir) {
            Ok(code) => code,
            Err(err) => {
                outcome.errors.push(err);
                continue;
            }
        };
        if code.trim().is_empty() {
            continue;
        }
        if let Err(err) = ctx.eval(Source::from_bytes(code.as_bytes())) {
            outcome.errors.push(format!("script error: {err}"));
        }
    }

    match ctx.eval(Source::from_bytes(
        b"JSON.stringify({ globals: __yap.globals, request_vars: __yap.request_vars, tests: __yap.tests, logs: __yap.logs })",
    )) {
        Ok(val) => {
            if let Some(json_str) = val.as_string().map(|s| s.to_std_string_escaped()) {
                match serde_json::from_str::<JsExport>(&json_str) {
                    Ok(exported) => {
                        outcome.globals = exported.globals;
                        outcome.request_vars = exported.request_vars;
                        outcome.tests = exported.tests;
                        outcome.logs = exported.logs;
                    }
                    Err(err) => outcome
                        .errors
                        .push(format!("failed to read script results: {err}")),
                }
            }
        }
        Err(err) => outcome
            .errors
            .push(format!("failed to export script state: {err}")),
    }

    outcome
}

#[cfg(not(feature = "js"))]
fn run_js_batch(
    _scripts: &[&String],
    _base_dir: Option<&Path>,
    _env: &Environment,
    globals: &BTreeMap<String, String>,
    _request: Option<&RequestDef>,
    _response: Option<&ResponseRecord>,
) -> ScriptOutcome {
    ScriptOutcome {
        globals: globals.clone(),
        errors: vec!["JS execution is disabled (rebuild with `--features js`)".to_string()],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyKind;

    #[test]
    fn pre_script_sets_global_and_request_variables_and_logs() {
        let env = Environment::new("dev");
        let globals = BTreeMap::new();
        let req = RequestDef::new("login", "POST", "https://api.test/login");
        let global_js = vec!["< {%\n client.global.set('shared', 'from-global'); \n%}".to_string()];
        let pre_js = vec![
            "< {%\n request.variables.set('nonce', 'abc123'); client.log('hi', client.global.get('shared')); \n%}"
                .to_string(),
        ];

        let out = run_pre_scripts(&global_js, &pre_js, None, &env, &globals, &req);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.globals.get("shared").map(String::as_str), Some("from-global"));
        assert_eq!(
            out.request_vars.get("nonce").map(String::as_str),
            Some("abc123")
        );
        assert_eq!(out.logs, vec!["hi from-global"]);
    }

    #[test]
    fn post_script_parses_json_body_runs_tests_and_updates_globals() {
        let env = Environment::new("dev");
        let globals = BTreeMap::new();
        let record = ResponseRecord {
            timestamp: chrono::Utc::now().to_rfc3339(),
            request_ref: "auth/login".into(),
            method: "POST".into(),
            url: "https://api.test/login".into(),
            final_url: "https://api.test/login".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 42,
            size_bytes: 24,
            content_type: Some("application/json".into()),
            headers: vec![("X-Request-Id".into(), "req-99".into())],
            body_kind: BodyKind::Text,
            body: r#"{"token":"tok_xyz"}"#.into(),
        };
        let post_js = vec![
            r#"> {%
                client.test("Login succeeded", function () {
                    client.assert(response.status === 200, "Expected 200 OK");
                    client.assert(response.headers.valueOf("x-request-id") === "req-99", "Header mismatch");
                });
                client.test("Intentional fail", () => {
                    client.assert(false, "boom");
                });
                client.global.set("auth_token", response.body.token);
            %}"#
            .to_string(),
        ];

        let out = run_post_scripts(&post_js, None, &env, &globals, &record);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(
            out.globals.get("auth_token").map(String::as_str),
            Some("tok_xyz")
        );
        assert_eq!(out.tests.len(), 2);
        assert!(out.tests[0].passed);
        assert!(!out.tests[1].passed);
        assert_eq!(out.tests[1].message.as_deref(), Some("boom"));
    }

    #[test]
    fn infinite_loop_is_stopped_by_runtime_limit() {
        let env = Environment::new("dev");
        let globals = BTreeMap::new();
        let req = RequestDef::new("loop", "GET", "https://api.test");
        let pre_js = vec!["< {% while (true) {} %}".to_string()];

        let out = run_pre_scripts(&[], &pre_js, None, &env, &globals, &req);
        assert!(!out.errors.is_empty());
    }
}
