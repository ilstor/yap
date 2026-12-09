//! Command line surface. Every command is a thin wrapper over store + engine:
//! find the thing, change it, write it back, or send it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, bail, ensure};
use clap::{Args, Parser, Subcommand};

use yap::debug_log::{self, DebugLog, SessionInfo};
use yap::engine;
use yap::fmt;
use yap::fmt::truncate;
use yap::history;
use yap::import;
use yap::model::{Auth, Body, BodyLang, Collection, Environment, Header, RequestDef};
use yap::output::{self, Palette};
use yap::store::{DirSettings, Store, StoreError, normalize_dir_path, slugify};
use yap::ui::{self, Theme};
use yap::workspace::Workspace;

const DEFAULT_COLLECTION: &str = "default";

const AFTER_HELP: &str = "examples:
  yap                                         # open the terminal UI (default)
  yap new \"list users\" https://api.example.com/users -H \"Accept: application/json\"
  yap env new dev && yap env set dev base_url https://staging.example.com
  yap edit \"list users\" -u \"{{base_url}}/users\" -q page=2
  yap run \"list users\" -e dev                 # send it
  yap run \"list users\" -e dev --dry-run       # show what would be sent
  yap run https://example.com -X POST -d '{\"hi\":true}'   # send without saving
  yap -w ./http-requests list                 # browse a JetBrains .http folder
  yap history";

#[derive(Parser)]
#[command(
    name = "yap",
    version = yap::VERSION_LABEL,
    about = "Yet Another Postman: a small HTTP client - save requests, resolve environments, send them.",
    after_help = AFTER_HELP
)]
pub(crate) struct Cli {
    #[arg(long = "no-color", global = true, help = "never colour the output")]
    pub no_color: bool,
    #[arg(
        short = 'w',
        long,
        global = true,
        help = "directory of JetBrains .http/.rest files (auto-detected in cwd, or set YAP_WORKSPACE)"
    )]
    pub workspace: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "dump all requests, responses, proxy info, and errors to yap-debug.log in the current directory"
    )]
    pub debug: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Add a request to a collection.
    New(NewArgs),
    /// Send a stored request, or an ad-hoc URL.
    Run(RunArgs),
    /// List collections, or the requests inside one.
    List(ListArgs),
    /// Print a stored request.
    Show(ShowArgs),
    /// Change a stored request.
    Edit(EditArgs),
    /// Delete a request, or a whole collection.
    Rm(RmArgs),
    /// Open the collections, requests and responses in the terminal UI.
    Ui(UiArgs),
    /// Import a Postman v2.x collection (and its variables).
    Import(ImportArgs),
    /// Manage environments (variables resolved at send time).
    Env {
        #[command(subcommand)]
        command: EnvCommand,
    },
    /// Show recent responses.
    History(HistoryArgs),
    /// Delete the response log.
    #[command(name = "clear-history")]
    ClearHistory,
}

// ---- argument groups -------------------------------------------------------

#[derive(Args)]
pub(crate) struct ScopeArgs {
    /// collection to look in
    #[arg(short = 'c', long)]
    collection: Option<String>,
}

#[derive(clap::ValueEnum, Clone, Copy, PartialEq)]
enum BodyLangArg {
    Text,
    Json,
    Form,
}

impl From<BodyLangArg> for BodyLang {
    fn from(value: BodyLangArg) -> BodyLang {
        match value {
            BodyLangArg::Text => BodyLang::Text,
            BodyLangArg::Json => BodyLang::Json,
            BodyLangArg::Form => BodyLang::Form,
        }
    }
}

/// The editable shape of a request. Shared by `new` and `edit`, and applied as
/// an in-memory override by `run`.
#[derive(Args, Default, PartialEq)]
pub(crate) struct RequestSpec {
    #[arg(short = 'm', long, help = "HTTP method (defaults to GET)")]
    method: Option<String>,
    #[arg(
        short = 'H',
        long = "header",
        help = "add a header, e.g. -H \"Accept: application/json\""
    )]
    headers: Vec<String>,
    #[arg(
        short = 'q',
        long = "query",
        help = "add a query parameter, e.g. -q page=2"
    )]
    query: Vec<String>,
    #[arg(long = "remove-header")]
    remove_headers: Vec<String>,
    #[arg(long = "remove-query")]
    remove_query: Vec<String>,
    #[arg(short = 'd', long, help = "request body")]
    body: Option<String>,
    #[arg(long = "body-file", help = "read the body from a file")]
    body_file: Option<PathBuf>,
    #[arg(long = "body-lang")]
    body_lang: Option<BodyLangArg>,
    #[arg(long = "clear-body")]
    clear_body: bool,
    #[arg(long)]
    bearer: Option<String>,
    #[arg(long, help = "basic auth as user:password")]
    basic: Option<String>,
    #[arg(long = "api-key", help = "api key as name=value")]
    api_key: Option<String>,
    #[arg(long = "api-key-query", help = "put --api-key in the query string")]
    api_key_query: bool,
    #[arg(long = "no-auth")]
    no_auth: bool,
    #[arg(long, help = "request timeout in ms; 0 disables it")]
    timeout: Option<u64>,
    #[arg(long = "no-redirect")]
    no_redirect: bool,
    #[arg(long)]
    rename: Option<String>,
}

impl RequestSpec {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    fn auth_count(&self) -> usize {
        [
            self.bearer.is_some(),
            self.basic.is_some(),
            self.api_key.is_some(),
            self.no_auth,
        ]
        .iter()
        .filter(|set| **set)
        .count()
    }

    fn apply(&self, req: &mut RequestDef) -> Result<()> {
        ensure!(
            self.auth_count() <= 1,
            "choose at most one of --bearer, --basic, --api-key, --no-auth"
        );

        if let Some(name) = &self.rename {
            req.name = name.clone();
        }
        if let Some(method) = &self.method {
            req.method = normalize_method(method);
        }

        for raw in &self.headers {
            req.headers.push(parse_header(raw)?);
        }
        for name in &self.remove_headers {
            let before = req.headers.len();
            req.headers.retain(|h| !h.name.eq_ignore_ascii_case(name));
            ensure!(
                req.headers.len() < before,
                "no header named `{name}` on `{}`",
                req.name
            );
        }

        for raw in &self.query {
            req.query.push(parse_query_param(raw)?);
        }
        for name in &self.remove_query {
            req.query.retain(|(k, _)| k != name);
        }

        if self.clear_body {
            req.body = None;
        } else if let Some(body) = &self.body {
            req.body = Some(Body {
                lang: self
                    .body_lang
                    .map(Into::into)
                    .unwrap_or(req.body.as_ref().map(|b| b.lang).unwrap_or(BodyLang::Text)),
                content: body.clone(),
            });
        } else if let Some(path) = &self.body_file {
            let content = std::fs::read_to_string(path)
                .map_err(|e| anyhow::anyhow!("could not read body file {}: {e}", path.display()))?;
            req.body = Some(Body {
                lang: self.body_lang.map(Into::into).unwrap_or_else(|| {
                    default_lang_for(path)
                        .unwrap_or(req.body.as_ref().map(|b| b.lang).unwrap_or(BodyLang::Text))
                }),
                content,
            });
        } else if let Some(lang) = self.body_lang
            && let Some(body) = req.body.as_mut()
        {
            body.lang = lang.into();
        }

        if self.no_auth {
            req.auth = Auth::None;
        } else if let Some(token) = &self.bearer {
            req.auth = Auth::Bearer {
                token: token.clone(),
            };
        } else if let Some(pair) = &self.basic {
            let (username, password) = split_pair(pair, ':')
                .ok_or_else(|| anyhow::anyhow!("--basic expects `user:password`, got `{pair}`"))?;
            req.auth = Auth::Basic {
                username: username.to_string(),
                password: password.to_string(),
            };
        } else if let Some(pair) = &self.api_key {
            let (key, value) = split_pair(pair, '=')
                .ok_or_else(|| anyhow::anyhow!("--api-key expects `name=value`, got `{pair}`"))?;
            req.auth = Auth::ApiKey {
                key: key.to_string(),
                value: value.to_string(),
                location: if self.api_key_query {
                    yap::model::AuthLocation::Query
                } else {
                    yap::model::AuthLocation::Header
                },
            };
        }

        if let Some(timeout) = self.timeout {
            req.timeout_ms = timeout;
        }
        if self.no_redirect {
            req.follow_redirects = false;
        }
        Ok(())
    }
}

fn default_lang_for(path: &Path) -> Option<BodyLang> {
    match path.extension().and_then(|e| e.to_str())? {
        "json" => Some(BodyLang::Json),
        "form" | "urlencoded" => Some(BodyLang::Form),
        _ => None,
    }
}

fn normalize_method(input: &str) -> String {
    const KNOWN: [&str; 9] = [
        "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT",
    ];
    let trimmed = input.trim();
    match KNOWN.iter().find(|m| m.eq_ignore_ascii_case(trimmed)) {
        Some(known) => (*known).to_string(),
        None => trimmed.to_string(),
    }
}

fn parse_header(raw: &str) -> Result<Header> {
    let Some((name, value)) = raw.split_once(':') else {
        bail!("expected a header as `Name: value`, got `{raw}`");
    };
    let name = name.trim();
    ensure!(!name.is_empty(), "header name is empty in `{raw}`");
    ensure!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "`{name}` is not a valid header name"
    );
    Ok(Header {
        name: name.to_string(),
        value: value.trim().to_string(),
    })
}

fn parse_query_param(raw: &str) -> Result<(String, String)> {
    let (key, value) = split_pair(raw, '=')
        .ok_or_else(|| anyhow::anyhow!("expected a query parameter as `key=value`, got `{raw}`"))?;
    Ok((key.to_string(), value.to_string()))
}

/// Split on the first separator only: values routinely contain `:` and `=`.
fn split_pair(raw: &str, sep: char) -> Option<(&str, &str)> {
    let (a, b) = raw.split_once(sep)?;
    if a.trim().is_empty() {
        return None;
    }
    Some((a.trim(), b))
}

// ---- commands --------------------------------------------------------------

#[derive(Args)]
pub(crate) struct NewArgs {
    /// name for the request, e.g. "list users"
    name: String,
    /// URL, may contain {{variables}}
    url: String,
    #[command(flatten)]
    scope: ScopeArgs,
    #[command(flatten)]
    spec: RequestSpec,
}

#[derive(Args)]
pub(crate) struct RunArgs {
    /// request name, `collection/request`, or a URL to send without saving
    target: String,
    #[command(flatten)]
    scope: ScopeArgs,
    /// environment to resolve variables from (or set YAP_ENV)
    #[arg(short = 'e', long)]
    env: Option<String>,
    #[arg(long, help = "print the resolved request and stop")]
    dry_run: bool,
    #[arg(short = 'i', long = "include-headers", help = "show response headers")]
    include_headers: bool,
    #[arg(long, help = "print the response record as JSON")]
    json: bool,
    #[arg(short = 'Q', long, help = "status line only, no body")]
    quiet: bool,
    #[arg(long, help = "write the raw response body to a file")]
    out: Option<PathBuf>,
    #[arg(long = "no-history")]
    no_history: bool,
    #[arg(long = "check-status", help = "exit non-zero for 4xx/5xx responses")]
    check_status: bool,
    #[command(flatten)]
    spec: RequestSpec,
}

#[derive(Args)]
pub(crate) struct ListArgs {
    #[command(flatten)]
    scope: ScopeArgs,
}

#[derive(Args)]
pub(crate) struct ShowArgs {
    target: String,
    #[command(flatten)]
    scope: ScopeArgs,
}

#[derive(Args)]
pub(crate) struct EditArgs {
    target: String,
    #[command(flatten)]
    scope: ScopeArgs,
    #[command(flatten)]
    spec: RequestSpec,
}

#[derive(Args)]
pub(crate) struct RmArgs {
    /// request to delete
    target: Option<String>,
    /// delete this collection (with no target: the whole collection)
    #[arg(short = 'c', long)]
    collection: Option<String>,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeArg {
    Default,
    Norton,
    #[value(alias = "turbo")]
    Borland,
    #[value(alias = "amber-crt")]
    Amber,
    Dracula,
}

impl From<ThemeArg> for Theme {
    fn from(value: ThemeArg) -> Theme {
        match value {
            ThemeArg::Default => Theme::Default,
            ThemeArg::Norton => Theme::Norton,
            ThemeArg::Borland => Theme::Borland,
            ThemeArg::Amber => Theme::Amber,
            ThemeArg::Dracula => Theme::Dracula,
        }
    }
}

#[derive(Args, Default)]
pub(crate) struct UiArgs {
    /// directory of JetBrains .http/.rest files to open (overrides auto-detection)
    path: Option<PathBuf>,
    /// environment to resolve variables with (or set YAP_ENV)
    #[arg(short = 'e', long)]
    env: Option<String>,
    /// color theme for the terminal UI (or set YAP_THEME)
    #[arg(long, value_enum)]
    theme: Option<ThemeArg>,
}

#[derive(Args)]
pub(crate) struct ImportArgs {
    /// path to a Postman collection JSON, or - to read standard input
    file: String,
    /// name for the imported collection (defaults to the one in the file)
    #[arg(short = 'c', long)]
    collection: Option<String>,
    /// name for the environment its variables become
    #[arg(long)]
    env: Option<String>,
}

#[derive(Args)]
pub(crate) struct HistoryArgs {
    #[arg(short = 'n', long, default_value = "20")]
    limit: usize,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
pub(crate) enum EnvCommand {
    /// Create an empty environment.
    New { name: String },
    /// Set a variable.
    Set {
        name: String,
        key: String,
        value: String,
    },
    /// Remove a variable.
    Unset { name: String, key: String },
    /// Delete an environment.
    #[command(name = "rm")]
    Rm { name: String },
    /// List environments.
    List,
    /// Show one environment.
    Show { name: String },
}

// ---- execution -------------------------------------------------------------

pub struct Ctx {
    store: Store,
    workspace: Option<Workspace>,
    cwd: Option<PathBuf>,
    palette: Palette,
    debug_log: Option<DebugLog>,
}

fn resolve_against_cwd(path: &Path, cwd: Option<&Path>) -> PathBuf {
    if path.is_relative()
        && let Some(dir) = cwd
    {
        dir.join(path)
    } else {
        path.to_path_buf()
    }
}

impl Ctx {
    pub fn new(
        no_color: bool,
        workspace_arg: Option<PathBuf>,
        debug: bool,
        mode: &str,
    ) -> Result<Ctx> {
        let store = Store::resolve()?;
        store.ensure_layout()?;
        Self::new_in_dir_with_debug(
            store,
            no_color,
            workspace_arg,
            std::env::current_dir().ok(),
            debug,
            mode,
        )
    }

    #[cfg(test)]
    fn new_in_dir(
        store: Store,
        no_color: bool,
        workspace_arg: Option<PathBuf>,
        cwd: Option<PathBuf>,
    ) -> Result<Ctx> {
        Self::new_in_dir_with_debug(store, no_color, workspace_arg, cwd, false, "cli")
    }

    fn new_in_dir_with_debug(
        store: Store,
        no_color: bool,
        workspace_arg: Option<PathBuf>,
        cwd: Option<PathBuf>,
        debug: bool,
        mode: &str,
    ) -> Result<Ctx> {
        let remembered = cwd
            .as_deref()
            .and_then(|dir| store.load_dir_settings(dir).ok().flatten());
        let explicit = workspace_arg.or_else(|| {
            std::env::var_os("YAP_WORKSPACE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
        let workspace = match explicit {
            Some(dir) => {
                let resolved = resolve_against_cwd(&dir, cwd.as_deref());
                Some(Workspace::load(&resolved)?)
            }
            None => match remembered.as_ref().and_then(|s| s.workspace.as_deref()) {
                Some(dir) if dir.is_dir() => Some(Workspace::load(dir)?),
                _ => match cwd.as_deref() {
                    Some(dir) if Workspace::contains_http_files(dir) => Some(Workspace::load(dir)?),
                    _ => None,
                },
            },
        };

        let debug_log = if debug {
            let log_path = cwd
                .as_deref()
                .map(|dir| dir.join(debug_log::DEFAULT_LOG_FILENAME))
                .unwrap_or_else(|| PathBuf::from(debug_log::DEFAULT_LOG_FILENAME));
            let session = SessionInfo {
                cwd: cwd.clone(),
                workspace: workspace.as_ref().map(|w| w.root.clone()),
                mode: mode.to_string(),
            };
            let log = DebugLog::open(&log_path, &session).map_err(|e| {
                anyhow::anyhow!("could not open debug log {}: {e}", log_path.display())
            })?;
            Some(log)
        } else {
            None
        };

        Ok(Ctx {
            store,
            workspace,
            cwd,
            palette: Palette::new(if no_color { Some(false) } else { None }),
            debug_log,
        })
    }

    fn reject_workspace_write(&self, action: &str) -> Result<()> {
        if let Some(ws) = &self.workspace {
            bail!(
                "cannot {action} in `.http` workspace `{}` via CLI yet; edit the `.http` / `http-client.env.json` files directly",
                ws.root.display()
            );
        }
        Ok(())
    }

    // -- lookups --

    fn load_collection(&self, name: &str) -> Result<Collection> {
        let slug = slugify(name);
        match self.store.load_collection(&slug) {
            Ok(collection) => Ok(collection),
            Err(StoreError::CollectionNotFound { .. }) => {
                let known: Vec<String> = self
                    .store
                    .list_collections()?
                    .into_iter()
                    .map(|c| c.name)
                    .collect();
                if known.is_empty() {
                    bail!("no collections yet. Create one with `yap new \"name\" <url> -c {name}`");
                }
                bail!("no collection `{name}`. Existing: {}", known.join(", "));
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Resolve a user-supplied target to (collection, request index).
    /// Every collection the given request name resolves to, in scope if one
    /// was supplied.
    fn candidates(
        &self,
        name: &str,
        scope: Option<&str>,
    ) -> Result<Vec<(Collection, String, usize)>> {
        let collections: Vec<Collection> = match scope {
            Some(scope) => vec![self.load_collection(scope)?],
            None => self.store.list_collections()?,
        };
        Ok(collections
            .into_iter()
            .filter_map(|collection| {
                let index = collection.find_index(name)?;
                let slug = slugify(&collection.name);
                Some((collection, slug, index))
            })
            .collect())
    }

    /// Resolve whatever the user typed to (collection, request index).
    ///
    /// A request name may itself contain a slash — imported folder paths come
    /// out as "admin / ping" — so the literal name is tried first and only
    /// then is `collection/request` considered.
    fn find_target(
        &self,
        target: &str,
        scope: Option<&str>,
    ) -> Result<(Collection, String, usize)> {
        let matches = self.candidates(target, scope)?;
        if matches.len() == 1 {
            let (collection, slug, index) = matches.into_iter().next().unwrap();
            return Ok((collection, slug, index));
        }
        if matches.len() > 1 {
            let names: Vec<String> = matches
                .iter()
                .map(|(c, _, i)| format!("{}/{}", c.name, c.requests[*i].name))
                .collect();
            bail!(
                "`{target}` matches {} collections, be specific: {}",
                matches.len(),
                names.join(", ")
            );
        }

        if let Some((collection_name, request_name)) = target.split_once('/') {
            let scoped = self.candidates(request_name, Some(collection_name))?;
            if scoped.len() == 1 {
                let (collection, slug, index) = scoped.into_iter().next().unwrap();
                return Ok((collection, slug, index));
            }
        }

        match scope {
            Some(scope) => {
                let collection = self.load_collection(scope)?;
                bail!("{}", not_found(&collection, target));
            }
            None => {
                let mut known = Vec::new();
                for c in self.store.list_collections()? {
                    for r in &c.requests {
                        known.push(format!("{}/{}", c.name, r.name));
                    }
                }
                if known.is_empty() {
                    bail!("no stored requests. Add one with `yap new \"name\" <url>`");
                }
                bail!(
                    "no request `{target}`. Known requests: {}",
                    known.join(", ")
                );
            }
        }
    }

    fn load_env(&self, name: Option<&str>) -> Result<Environment> {
        let from_env = std::env::var("YAP_ENV").ok().filter(|s| !s.is_empty());
        let name = name.filter(|s| !s.is_empty()).or(from_env.as_deref());
        let Some(name) = name else {
            return Ok(Environment::default());
        };
        let slug = slugify(name);
        match self.store.load_env(&slug) {
            Ok(env) => Ok(env),
            Err(StoreError::EnvironmentNotFound { .. }) => {
                let known: Vec<String> = self
                    .store
                    .list_envs()?
                    .into_iter()
                    .map(|e| e.name)
                    .collect();
                if known.is_empty() {
                    bail!("no environment `{name}`. Create one with `yap env new {name}`");
                }
                bail!("no environment `{name}`. Existing: {}", known.join(", "));
            }
            Err(e) => Err(e.into()),
        }
    }

    // -- commands --

    fn cmd_new(&self, args: NewArgs) -> Result<()> {
        self.reject_workspace_write("create requests")?;
        let collection_name = args
            .scope
            .collection
            .as_deref()
            .unwrap_or(DEFAULT_COLLECTION);
        let slug = slugify(collection_name);
        let mut collection = match self.store.load_collection(&slug) {
            Ok(c) => c,
            Err(StoreError::CollectionNotFound { .. }) => Collection::new(collection_name),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            collection.find_index(&args.name).is_none(),
            "`{}` already has a request named `{}`. Use `yap edit` or pick another name.",
            collection.name,
            args.name
        );

        let mut request = RequestDef::new(&args.name, "GET", &args.url);
        args.spec.apply(&mut request)?;
        collection.requests.push(request);

        let path = self.store.save_collection(&collection)?;
        let request_name = args.name.clone();
        println!(
            "added `{request_name}` to `{}` ({})",
            collection.name,
            path.display()
        );
        println!(
            "{}",
            self.palette.dim(&format!(
                "run it with: yap run \"{collection_name}/{request_name}\""
            ))
        );
        Ok(())
    }

    fn cmd_list(&self, args: ListArgs) -> Result<()> {
        if let Some(ws) = &self.workspace {
            return self.cmd_list_workspace(ws, args);
        }
        match args.scope.collection {
            None => {
                let collections = self.store.list_collections()?;
                if collections.is_empty() {
                    println!(
                        "no collections yet. Create one with `yap new \"name\" <url>`, data lives in {}",
                        self.store.root().display()
                    );
                    return Ok(());
                }
                for collection in collections {
                    let count = collection.requests.len();
                    println!(
                        "{}  {}",
                        collection.name,
                        self.palette.dim(&format!(
                            "{count} request{}",
                            if count == 1 { "" } else { "s" }
                        ))
                    );
                }
                Ok(())
            }
            Some(name) => {
                let collection = self.load_collection(&name)?;
                println!("{}", collection.name);
                if collection.requests.is_empty() {
                    println!("{}", self.palette.dim("(empty)"));
                    return Ok(());
                }
                for request in &collection.requests {
                    println!(
                        "{:<7} {:<32} {}",
                        request.method,
                        truncate(&request.name, 32),
                        self.palette
                            .dim(&format!("{}{}", request.url, auth_note(&request.auth)))
                    );
                }
                Ok(())
            }
        }
    }

    fn cmd_list_workspace(&self, ws: &Workspace, args: ListArgs) -> Result<()> {
        match args.scope.collection {
            None => {
                if ws.is_empty() {
                    println!(
                        "no `.http` or `.rest` files found under {}",
                        ws.root.display()
                    );
                    return Ok(());
                }
                for col in &ws.collections {
                    let reqs = col.request_count();
                    let files = col.files.len();
                    println!(
                        "{}  {}",
                        col.name,
                        self.palette.dim(&format!(
                            "{reqs} request{}, {files} file{}",
                            if reqs == 1 { "" } else { "s" },
                            if files == 1 { "" } else { "s" },
                        ))
                    );
                }
                Ok(())
            }
            Some(name) => {
                let (_, col) = ws
                    .find_collection(&name)
                    .ok_or_else(|| ws.missing_collection_error(&name))?;
                println!("{}", col.name);
                if col.request_count() == 0 {
                    println!("{}", self.palette.dim("(empty)"));
                    return Ok(());
                }
                let show_file_headers = col.files.len() > 1;
                for file in &col.files {
                    if show_file_headers {
                        println!("  {}", self.palette.dim(&file.name));
                    }
                    for http_req in &file.parsed.requests {
                        let req = &http_req.request;
                        let script_note = if http_req.has_scripts() {
                            "   [scripts]"
                        } else {
                            ""
                        };
                        println!(
                            "{:<7} {:<32} {}",
                            req.method,
                            truncate(&req.name, 32),
                            self.palette.dim(&format!(
                                "{}{}{}",
                                req.url,
                                auth_note(&req.auth),
                                script_note
                            ))
                        );
                    }
                }
                Ok(())
            }
        }
    }

    fn cmd_show(&self, args: ShowArgs) -> Result<()> {
        if let Some(ws) = &self.workspace {
            let idx = ws.find_target(&args.target, args.scope.collection.as_deref())?;
            let text = serde_json::to_string_pretty(&ws.http_request(idx).request)?;
            println!("{text}");
            return Ok(());
        }
        let (collection, _slug, index) =
            self.find_target(&args.target, args.scope.collection.as_deref())?;
        let text = serde_json::to_string_pretty(&collection.requests[index])?;
        println!("{text}");
        Ok(())
    }

    fn cmd_edit(&self, args: EditArgs) -> Result<()> {
        self.reject_workspace_write("edit requests")?;
        ensure!(
            !args.spec.is_empty(),
            "nothing to change. Pass a flag like `-u <url>` or `-H \"Name: value\"`."
        );
        let (mut collection, _slug, index) =
            self.find_target(&args.target, args.scope.collection.as_deref())?;
        let before = collection.requests[index].clone();
        args.spec.apply(&mut collection.requests[index])?;
        self.store.save_collection(&collection)?;
        print_diff(&self.palette, &before, &collection.requests[index]);
        Ok(())
    }

    fn cmd_rm(&self, args: RmArgs) -> Result<()> {
        self.reject_workspace_write("delete requests")?;
        match (&args.target, &args.collection) {
            (None, Some(collection_name)) => {
                let deleted = self.store.delete_collection(&slugify(collection_name))?;
                ensure!(deleted, "no collection `{collection_name}`");
                println!("deleted collection `{collection_name}`");
            }
            (Some(target), _) => {
                let (mut collection, _slug, index) =
                    self.find_target(target, args.collection.as_deref())?;
                let removed = collection.requests.remove(index);
                self.store.save_collection(&collection)?;
                println!("deleted `{}` from `{}`", removed.name, collection.name);
            }
            (None, None) => {
                bail!("give a request to delete, or `--collection <name>` to drop a whole one")
            }
        }
        Ok(())
    }

    fn cmd_import(&self, args: ImportArgs) -> Result<()> {
        let text = import::read_source(&args.file)?;
        let mut report = import::parse(&text)?;
        ensure!(
            !report.collection.requests.is_empty(),
            "no requests in that file. {}",
            report.warnings.join("; ")
        );

        let name = args
            .collection
            .unwrap_or_else(|| std::mem::take(&mut report.collection.name));
        let slug = slugify(&name);
        ensure!(
            !self.store.collection_path(&slug).is_file(),
            "collection `{name}` already exists. Import into a different one with `-c <name>`."
        );
        report.collection.name = name.clone();
        self.store.save_collection(&report.collection)?;
        println!(
            "imported {} requests into `{name}`",
            report.collection.requests.len()
        );

        if let Some(mut env) = report.environment.filter(|e| !e.variables.is_empty()) {
            let env_name = args.env.unwrap_or_else(|| std::mem::take(&mut env.name));
            let existed = self.store.env_path(&slugify(&env_name)).is_file();
            env.name = env_name.clone();
            self.store.save_env(&env)?;
            let count = env.variables.len();
            println!(
                "{} environment `{env_name}` with {} variable{} ({count} usable in requests as {{{{name}}}})",
                if existed { "replaced" } else { "created" },
                count,
                if count == 1 { "" } else { "s" },
            );
        }

        for warning in report.warnings {
            println!("{}", self.palette.dim(&format!("note: {warning}")));
        }
        println!(
            "{}",
            self.palette
                .dim(&format!("see them with: yap list -c {name}"))
        );
        Ok(())
    }

    fn resolve_ui_options(&self, args: UiArgs) -> Result<ui::UiOptions> {
        let saved = self
            .cwd
            .as_deref()
            .and_then(|dir| self.store.load_dir_settings(dir).ok().flatten())
            .unwrap_or_default();

        let workspace = match args.path {
            Some(dir) => {
                let resolved = resolve_against_cwd(&dir, self.cwd.as_deref());
                Some(Workspace::load(&resolved)?)
            }
            None => self.workspace.clone(),
        };

        let same_workspace = match (&workspace, &saved.workspace) {
            (Some(ws), Some(saved_ws)) => {
                normalize_dir_path(&ws.root) == normalize_dir_path(saved_ws)
            }
            (None, None) => true,
            _ => false,
        };
        let folder = if same_workspace {
            saved.folder.clone()
        } else {
            None
        };

        let env = args
            .env
            .clone()
            .or_else(|| std::env::var("YAP_ENV").ok().filter(|v| !v.is_empty()))
            .or_else(|| saved.env.clone());

        let theme = match args.theme {
            Some(t) => t.into(),
            None => match std::env::var("YAP_THEME") {
                Ok(val) if !val.trim().is_empty() => Theme::parse(&val).map_err(anyhow::Error::msg)?,
                _ => saved
                    .theme
                    .as_deref()
                    .and_then(|name| Theme::parse(name).ok())
                    .unwrap_or(Theme::Default),
            },
        };

        Ok(ui::UiOptions {
            env,
            workspace,
            folder,
            theme,
            debug_log: self.debug_log.clone(),
        })
    }

    fn save_ui_settings(&self, settings: &DirSettings) -> Result<()> {
        if let Some(cwd) = self.cwd.as_deref() {
            self.store.save_dir_settings(cwd, settings)?;
        }
        Ok(())
    }

    fn cmd_ui(&self, args: UiArgs) -> Result<()> {
        let options = self.resolve_ui_options(args)?;
        let settings = ui::run(&self.store, options)?;
        self.save_ui_settings(&settings)?;
        Ok(())
    }

    fn cmd_env(&self, command: EnvCommand) -> Result<()> {
        if let Some(ws) = &self.workspace {
            return self.cmd_env_workspace(ws, command);
        }
        match command {
            EnvCommand::New { name } => {
                let slug = slugify(&name);
                ensure!(
                    !self.store.env_path(&slug).is_file(),
                    "environment `{name}` already exists"
                );
                self.store.save_env(&Environment::new(&name))?;
                println!("created environment `{name}`");
            }
            EnvCommand::Set { name, key, value } => {
                let mut env = self.load_existing_env(&name)?;
                env.set(&key, &value);
                self.store.save_env(&env)?;
                println!("{name}.{key} = {value}");
            }
            EnvCommand::Unset { name, key } => {
                let mut env = self.load_existing_env(&name)?;
                let before = env.variables.len();
                env.variables.retain(|(k, _)| k != &key);
                ensure!(
                    env.variables.len() < before,
                    "no variable `{key}` in `{name}`"
                );
                self.store.save_env(&env)?;
                println!("removed {name}.{key}");
            }
            EnvCommand::Rm { name } => {
                let deleted = self.store.delete_env(&slugify(&name))?;
                ensure!(deleted, "no environment `{name}`");
                println!("deleted environment `{name}`");
            }
            EnvCommand::List => {
                let envs = self.store.list_envs()?;
                if envs.is_empty() {
                    println!("no environments. Create one with `yap env new dev`");
                    return Ok(());
                }
                for env in envs {
                    println!(
                        "{}  {}",
                        env.name,
                        self.palette
                            .dim(&format!("{} variables", env.variables.len()))
                    );
                }
            }
            EnvCommand::Show { name } => {
                let env = self.load_existing_env(&name)?;
                println!("{}", serde_json::to_string_pretty(&env)?);
            }
        }
        Ok(())
    }

    fn cmd_env_workspace(&self, ws: &Workspace, command: EnvCommand) -> Result<()> {
        match command {
            EnvCommand::List => {
                let set = ws.all_envs()?;
                if set.environments.is_empty() {
                    println!(
                        "no environments found in `http-client.env.json` under {}",
                        ws.root.display()
                    );
                    return Ok(());
                }
                for env in &set.environments {
                    let count = env.entries.len();
                    let secrets = env.entries.iter().filter(|e| e.secret).count();
                    let secret_note = if secrets > 0 {
                        format!(", {secrets} private")
                    } else {
                        String::new()
                    };
                    println!(
                        "{}  {}",
                        env.name,
                        self.palette.dim(&format!(
                            "{count} variable{}{secret_note}",
                            if count == 1 { "" } else { "s" }
                        ))
                    );
                }
                Ok(())
            }
            EnvCommand::Show { name } => {
                let set = ws.all_envs()?;
                let Some(env) = set.get(&name) else {
                    let known = set.names();
                    if known.is_empty() {
                        bail!("no environment `{name}` found under {}", ws.root.display());
                    }
                    bail!("no environment `{name}`. Existing: {}", known.join(", "));
                };
                println!("{}", serde_json::to_string_pretty(&env.to_environment())?);
                Ok(())
            }
            EnvCommand::New { .. }
            | EnvCommand::Set { .. }
            | EnvCommand::Unset { .. }
            | EnvCommand::Rm { .. } => self.reject_workspace_write("modify environments"),
        }
    }

    fn load_existing_env(&self, name: &str) -> Result<Environment> {
        let slug = slugify(name);
        match self.store.load_env(&slug) {
            Ok(env) => Ok(env),
            Err(StoreError::EnvironmentNotFound { .. }) => {
                bail!("no environment `{name}`. Create it with `yap env new {name}`")
            }
            Err(e) => Err(e.into()),
        }
    }

    fn cmd_history(&self, args: HistoryArgs) -> Result<()> {
        let entries = history::read(&self.store, args.limit)?;
        if entries.is_empty() {
            println!("no history yet. Send something with `yap run <request>`.");
            return Ok(());
        }
        if args.json {
            println!("{}", serde_json::to_string_pretty(&entries)?);
            return Ok(());
        }
        for record in entries {
            println!(
                "{}  {:>3} {:<6} {:>7} {:>8}  {}",
                record.timestamp,
                record.status,
                record.method,
                format!("{} ms", record.elapsed_ms),
                fmt::human_size(record.size_bytes),
                record.url,
            );
        }
        Ok(())
    }

    fn cmd_run(&self, args: RunArgs) -> Result<ExitCode> {
        if let Some(log) = &self.debug_log {
            eprintln!(
                "{}",
                self.palette
                    .dim(&format!("debug log: {}", log.path().display()))
            );
        }

        let ad_hoc = looks_like_url(&args.target);
        let prepared_result: Result<(engine::PreparedRequest, String, usize)> = (|| {
            if let (false, Some(ws)) = (ad_hoc, &self.workspace) {
                let idx = ws.find_target(&args.target, args.scope.collection.as_deref())?;
                let http_req = ws.http_request(idx);
                let script_count = http_req.pre_scripts.len() + http_req.post_scripts.len();
                let prepared =
                    ws.prepare_request(idx, args.env.as_deref(), |req| args.spec.apply(req))?;
                Ok((prepared, ws.display_ref(idx), script_count))
            } else {
                let (request, source) = if ad_hoc {
                    let mut request = RequestDef::new("ad-hoc", "GET", &args.target);
                    args.spec.apply(&mut request)?;
                    (request, "ad-hoc".to_string())
                } else {
                    let (collection, _slug, index) =
                        self.find_target(&args.target, args.scope.collection.as_deref())?;
                    let mut request = collection.requests[index].clone();
                    // flags on `run` override the stored request without saving it
                    args.spec.apply(&mut request)?;
                    let source = format!("{}/{}", collection.name, request.name);
                    (request, source)
                };

                let env = if let Some(ws) = &self.workspace {
                    self.load_workspace_ad_hoc_env(ws, args.env.as_deref())?
                } else {
                    self.load_env(args.env.as_deref())?
                };
                let prepared = engine::prepare(&request, &env)?;
                Ok((prepared, source, 0))
            }
        })();

        let (prepared, source, skipped_scripts) = match prepared_result {
            Ok(ok) => ok,
            Err(err) => {
                if let Some(log) = &self.debug_log {
                    log.log_prepare_error(&args.target, &err.to_string());
                }
                return Err(err);
            }
        };

        if skipped_scripts > 0 && !args.json && !args.quiet {
            eprintln!(
                "{}",
                self.palette.dim(&format!(
                    "note: skipped {skipped_scripts} script{} (yap does not execute scripts)",
                    if skipped_scripts == 1 { "" } else { "s" }
                ))
            );
        }

        if args.dry_run {
            if let Some(log) = &self.debug_log {
                let proxy_auth = prepared
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("proxy-authorization"))
                    .map(|h| h.value.as_str());
                let proxy_report = debug_log::resolve_proxy_report(
                    &prepared,
                    proxy_auth,
                    &debug_log::current_process_env(),
                );
                log.log_dry_run(&prepared, &source, &proxy_report);
            }
            output::print_prepared(&self.palette, &prepared);
            return Ok(ExitCode::SUCCESS);
        }

        let executed =
            engine::send_with_debug(&prepared, &source, self.debug_log.as_ref())
                .map_err(send_failure)?;
        let record = &executed.record;

        if args.json {
            println!("{}", serde_json::to_string_pretty(record)?);
        } else {
            if !args.quiet {
                output::print_sent_note(&self.palette, &prepared, &source);
            }
            println!("{}", output::summary_line(&self.palette, record));
            output::print_redirect_note(&self.palette, record);
            if args.include_headers {
                println!("{}", self.palette.dim("-- response headers --"));
                output::print_headers(&self.palette, record);
            }
            if !args.quiet {
                println!("{}", self.palette.dim("-- response body --"));
                output::print_body(&self.palette, record);
            }
        }

        if let Some(path) = &args.out {
            std::fs::write(path, &executed.bytes)
                .map_err(|e| anyhow::anyhow!("could not write {}: {e}", path.display()))?;
            println!(
                "{}",
                self.palette.dim(&format!(
                    "wrote {} bytes to {}",
                    executed.bytes.len(),
                    path.display()
                ))
            );
        }

        if !args.no_history {
            history::append(&self.store, record)?;
        }

        let failed = !is_success(record.status);
        if args.check_status && failed {
            return Ok(ExitCode::from(1));
        }
        Ok(ExitCode::SUCCESS)
    }

    fn load_workspace_ad_hoc_env(&self, ws: &Workspace, name: Option<&str>) -> Result<Environment> {
        let from_env = std::env::var("YAP_ENV").ok().filter(|s| !s.is_empty());
        let selected = name.filter(|s| !s.is_empty()).or(from_env.as_deref());
        let Some(name) = selected else {
            return Ok(Environment::default());
        };
        let set = ws.all_envs()?;
        match set.get(name) {
            Some(env) => Ok(env.to_environment()),
            None => {
                let known = set.names();
                if known.is_empty() {
                    bail!("no environment `{name}` found under {}", ws.root.display());
                }
                bail!("no environment `{name}`. Existing: {}", known.join(", "));
            }
        }
    }
}

fn is_success(status: u16) -> bool {
    (200..=299).contains(&status)
}

/// A transport failure should say what went wrong in order, not dump a client
/// backtrace.
fn send_failure(err: engine::SendError) -> anyhow::Error {
    match err {
        engine::SendError::Request(e) => {
            let mut chain = vec![e.to_string()];
            let mut source: Option<&(dyn std::error::Error + 'static)> =
                std::error::Error::source(&e);
            while let Some(s) = source {
                chain.push(s.to_string());
                source = s.source();
            }
            anyhow::anyhow!("request failed: {}", chain.join(": "))
        }
        other => other.into(),
    }
}

fn looks_like_url(target: &str) -> bool {
    target.starts_with("http://") || target.starts_with("https://")
}

fn not_found(collection: &Collection, needle: &str) -> String {
    let known: Vec<String> = collection
        .requests
        .iter()
        .map(|r| format!("\"{}/{}\"", collection.name, r.name))
        .collect();
    if known.is_empty() {
        format!("`{}` is empty. Add one with `yap new`.", collection.name)
    } else {
        format!(
            "no request `{needle}` in `{}`. Known: {}",
            collection.name,
            known.join(", ")
        )
    }
}

fn auth_note(auth: &Auth) -> String {
    match auth {
        Auth::None => String::new(),
        Auth::Bearer { .. } => "   [bearer]".to_string(),
        Auth::Basic { username, .. } => format!("   [basic:{username}]"),
        Auth::ApiKey { key, .. } => format!("   [apikey:{key}]"),
    }
}

/// `edit` prints only what changed, which is what you want to check.
fn print_diff(palette: &Palette, before: &RequestDef, after: &RequestDef) {
    let mut changes: Vec<String> = Vec::new();
    let mut diff = |label: &str, a: &str, b: &str| {
        if a != b {
            changes.push(format!("{} {} → {}", label, a, b));
        }
    };
    diff("name", &before.name, &after.name);
    diff("method", &before.method, &after.method);
    diff("url", &before.url, &after.url);
    diff(
        "timeout",
        &before.timeout_ms.to_string(),
        &after.timeout_ms.to_string(),
    );
    if before.follow_redirects != after.follow_redirects {
        changes.push(format!(
            "redirects {}",
            if after.follow_redirects { "on" } else { "off" }
        ));
    }
    if before.body != after.body {
        match &after.body {
            None => changes.push("body removed".to_string()),
            Some(b) => {
                changes.push(format!("body ({:?}): {}", b.lang, truncate(&b.content, 80)));
            }
        }
    }
    if before.auth != after.auth {
        changes.push(format!("auth {}", auth_note(&after.auth).trim()));
    }
    let added: Vec<&Header> = after
        .headers
        .iter()
        .filter(|h| {
            !before
                .headers
                .iter()
                .any(|b| b.name == h.name && b.value == h.value)
        })
        .collect();
    let removed: Vec<&Header> = before
        .headers
        .iter()
        .filter(|h| {
            !after
                .headers
                .iter()
                .any(|a| a.name == h.name && a.value == h.value)
        })
        .collect();
    for h in removed {
        changes.push(format!("- {}:", h.name));
    }
    for h in added {
        changes.push(format!("+ {}: {}", h.name, h.value));
    }
    let before_q: Vec<&(String, String)> = before
        .query
        .iter()
        .filter(|p| !after.query.contains(p))
        .collect();
    let after_q: Vec<&(String, String)> = after
        .query
        .iter()
        .filter(|p| !before.query.contains(p))
        .collect();
    for p in before_q {
        changes.push(format!("- query {}={}", p.0, p.1));
    }
    for p in after_q {
        changes.push(format!("+ query {}={}", p.0, p.1));
    }

    if changes.is_empty() {
        println!("{}", palette.dim("no changes"));
    } else {
        println!("updated `{}`", after.name);
        for change in changes {
            println!("  {change}");
        }
    }
}

impl Cli {
    pub fn run(self) -> Result<ExitCode> {
        let mode = match &self.command {
            None | Some(Command::Ui(_)) => "tui",
            _ => "cli",
        };
        let ctx = Ctx::new(self.no_color, self.workspace, self.debug, mode)?;
        match self.command {
            None => ctx.cmd_ui(UiArgs::default()).map(|_| ExitCode::SUCCESS),
            Some(Command::New(args)) => ctx.cmd_new(args).map(|_| ExitCode::SUCCESS),
            Some(Command::List(args)) => ctx.cmd_list(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Show(args)) => ctx.cmd_show(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Edit(args)) => ctx.cmd_edit(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Rm(args)) => ctx.cmd_rm(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Ui(args)) => ctx.cmd_ui(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Import(args)) => ctx.cmd_import(args).map(|_| ExitCode::SUCCESS),
            Some(Command::Env { command }) => ctx.cmd_env(command).map(|_| ExitCode::SUCCESS),
            Some(Command::History(args)) => ctx.cmd_history(args).map(|_| ExitCode::SUCCESS),
            Some(Command::ClearHistory) => {
                let count = history::len(&ctx.store)?;
                history::clear(&ctx.store)?;
                println!("cleared history ({count} entries)");
                Ok(ExitCode::SUCCESS)
            }
            Some(Command::Run(args)) => ctx.cmd_run(args),
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)] // building a spec field by field reads better than a struct literal
mod tests {
    use super::*;
    use yap::store::Store;

    fn temp_store() -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!("yap-cli-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        (store, dir)
    }

    fn ctx() -> (Ctx, PathBuf) {
        let (store, dir) = temp_store();
        (
            Ctx {
                store,
                workspace: None,
                cwd: None,
                palette: Palette { enabled: false },
                debug_log: None,
            },
            dir,
        )
    }

    #[test]
    fn flags_reach_the_request_spec_through_the_real_parser() {
        let cli = Cli::try_parse_from([
            "yap",
            "run",
            "some-request",
            "-m",
            "post",
            "-H",
            "Accept: application/json",
            "-q",
            "page=2",
            "--bearer",
            "{{token}}",
            "--body",
            "{}",
            "--body-lang",
            "json",
            "--timeout",
            "1500",
            "--no-redirect",
        ])
        .unwrap();
        let Some(Command::Run(args)) = cli.command else {
            panic!("expected a run command")
        };
        assert_eq!(args.target, "some-request");

        let mut req = RequestDef::new("r", "GET", "https://x");
        args.spec.apply(&mut req).unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.query, vec![("page".into(), "2".into())]);
        assert_eq!(req.body.as_ref().unwrap().lang, BodyLang::Json);
        assert_eq!(req.timeout_ms, 1500);
        assert!(!req.follow_redirects);
    }

    #[test]
    fn global_no_color_is_visible_before_dispatch() {
        let cli = Cli::try_parse_from(["yap", "--no-color", "list"]).unwrap();
        assert!(cli.no_color);
        assert!(matches!(cli.command, Some(Command::List(_))));
    }

    #[test]
    fn global_debug_flag_works_with_tui_and_subcommands() {
        let cli = Cli::try_parse_from(["yap", "--debug"]).unwrap();
        assert!(cli.debug);
        assert!(cli.command.is_none());

        let cli = Cli::try_parse_from(["yap", "--debug", "run", "https://example.com"]).unwrap();
        assert!(cli.debug);
        assert!(matches!(cli.command, Some(Command::Run(_))));

        let cli = Cli::try_parse_from(["yap", "run", "https://example.com", "--debug"]).unwrap();
        assert!(cli.debug);
        assert!(matches!(cli.command, Some(Command::Run(_))));

        let cli = Cli::try_parse_from(["yap", "ui", "--debug"]).unwrap();
        assert!(cli.debug);
        assert!(matches!(cli.command, Some(Command::Ui(_))));
    }

    #[test]
    fn debug_ctx_creates_log_in_cwd_and_passes_to_ui_options() {
        let root = std::env::temp_dir().join(format!("yap-cli-dbg-{}", uuid::Uuid::new_v4()));
        let store = Store::at(root.join("yap-home"));
        store.ensure_layout().unwrap();
        let cwd = root.join("work");
        std::fs::create_dir_all(&cwd).unwrap();

        let ctx = Ctx::new_in_dir_with_debug(store, true, None, Some(cwd.clone()), true, "tui")
            .unwrap();
        let expected_path = cwd.join(debug_log::DEFAULT_LOG_FILENAME);
        assert!(expected_path.is_file());
        let opts = ctx.resolve_ui_options(UiArgs::default()).unwrap();
        assert_eq!(
            opts.debug_log.as_ref().map(|l| l.path()),
            Some(expected_path.as_path())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_subcommand_parses_as_default_tui_launch() {
        let cli = Cli::try_parse_from(["yap"]).unwrap();
        assert!(cli.command.is_none());
        assert!(cli.workspace.is_none());

        let cli = Cli::try_parse_from(["yap", "-w", "examples/http-sample"]).unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.workspace, Some(PathBuf::from("examples/http-sample")));
    }

    #[test]
    fn parses_headers_leniently() {
        let h = parse_header("Accept:application/json").unwrap();
        assert_eq!(
            (h.name.as_str(), h.value.as_str()),
            ("Accept", "application/json")
        );
        let h = parse_header("X-Url: https://a/b?c=d").unwrap();
        assert_eq!(h.value, "https://a/b?c=d");
        assert!(parse_header("no colon here").is_err());
        assert!(parse_header("bad header: x").is_err());
    }

    #[test]
    fn parses_query_parameters() {
        assert_eq!(parse_query_param("a=b").unwrap(), ("a".into(), "b".into()));
        assert_eq!(
            parse_query_param("a=b=c").unwrap(),
            ("a".into(), "b=c".into())
        );
        assert!(parse_query_param("novalue").is_err());
    }

    #[test]
    fn known_methods_are_upper_cased_custom_ones_are_not() {
        assert_eq!(normalize_method("post"), "POST");
        assert_eq!(normalize_method("  Patch "), "PATCH");
        assert_eq!(normalize_method("PROPFIND"), "PROPFIND");
        assert_eq!(normalize_method("mymethod"), "mymethod");
    }

    #[test]
    fn auth_flags_are_mutually_exclusive() {
        let mut spec = RequestSpec::default();
        spec.bearer = Some("t".into());
        spec.basic = Some("u:p".into());
        let mut req = RequestDef::new("r", "GET", "http://x");
        let err = spec.apply(&mut req).unwrap_err();
        assert!(err.to_string().contains("at most one"));
    }

    #[test]
    fn spec_builds_a_request() {
        let mut spec = RequestSpec::default();
        spec.method = Some("post".into());
        spec.headers = vec!["Accept: application/json".into()];
        spec.query = vec!["page=2".into()];
        spec.body = Some("{\"a\":1}".into());
        spec.body_lang = Some(BodyLangArg::Json);
        spec.bearer = Some("{{token}}".into());
        let mut req = RequestDef::new("create", "GET", "https://api/x");
        spec.apply(&mut req).unwrap();

        assert_eq!(req.method, "POST");
        assert_eq!(req.headers.len(), 1);
        assert_eq!(req.query, vec![("page".into(), "2".into())]);
        assert_eq!(req.body.as_ref().unwrap().lang, BodyLang::Json);
        assert_eq!(
            req.auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
    }

    #[test]
    fn spec_edits_in_place() {
        let mut req = RequestDef::new("r", "GET", "https://api/x");
        req.headers.push(Header {
            name: "X-Old".into(),
            value: "1".into(),
        });
        let mut spec = RequestSpec::default();
        spec.remove_headers = vec!["x-old".into()];
        spec.headers = vec!["X-New: 2".into()];
        spec.rename = Some("renamed".into());
        spec.no_redirect = true;
        spec.apply(&mut req).unwrap();
        assert_eq!(req.name, "renamed");
        assert_eq!(req.headers.len(), 1);
        assert_eq!(req.headers[0].name, "X-New");
        assert!(!req.follow_redirects);
    }

    #[test]
    fn target_lookup_spans_collections() {
        let (ctx, _dir) = ctx();
        let mut a = Collection::new("alpha");
        a.requests
            .push(RequestDef::new("get users", "GET", "https://a/users"));
        let mut b = Collection::new("beta");
        b.requests
            .push(RequestDef::new("get users", "GET", "https://b/users"));
        b.requests
            .push(RequestDef::new("only here", "GET", "https://b/x"));
        ctx.store.save_collection(&a).unwrap();
        ctx.store.save_collection(&b).unwrap();

        let (c, _, i) = ctx.find_target("only here", None).unwrap();
        assert_eq!(c.name, "beta");
        assert_eq!(c.requests[i].name, "only here");

        let (c, _, _) = ctx.find_target("beta/get users", None).unwrap();
        assert_eq!(c.name, "beta");
        let (c, _, _) = ctx.find_target("get users", Some("alpha")).unwrap();
        assert_eq!(c.name, "alpha");

        let err = ctx.find_target("get users", None).unwrap_err();
        assert!(err.to_string().contains("matches 2 collections"));

        let err = ctx.find_target("missing", None).unwrap_err();
        assert!(err.to_string().contains("Known requests"));
    }

    #[test]
    fn a_literal_name_wins_over_the_collection_form() {
        let (ctx, _dir) = ctx();
        let mut imported = Collection::new("Imported API");
        imported
            .requests
            .push(RequestDef::new("admin / ping", "POST", "https://x/ping"));
        ctx.store.save_collection(&imported).unwrap();

        // names may contain '/', which is also the collection separator:
        // the literal name is tried first
        let (collection, _, index) = ctx.find_target("admin / ping", None).unwrap();
        assert_eq!(collection.requests[index].name, "admin / ping");

        let (collection, _, _) = ctx.find_target("imported-api/admin / ping", None).unwrap();
        assert_eq!(collection.name, "Imported API");

        let (collection, _, _) = ctx
            .find_target("admin / ping", Some("Imported API"))
            .unwrap();
        assert_eq!(collection.name, "Imported API");
    }

    #[test]
    fn missing_environment_says_what_exists() {
        let (ctx, _dir) = ctx();
        ctx.store.save_env(&Environment::new("dev")).unwrap();
        let err = ctx.load_env(Some("prod")).unwrap_err();
        assert!(err.to_string().contains("no environment `prod`"));
        assert!(err.to_string().contains("dev"));
    }

    #[test]
    fn no_environment_means_no_variables() {
        let (ctx, _dir) = ctx();
        let env = ctx.load_env(None).unwrap();
        assert!(env.variables.is_empty());
    }

    #[test]
    fn ad_hoc_targets_are_detected() {
        assert!(looks_like_url("https://example.com/x"));
        assert!(looks_like_url("http://localhost:8080"));
        assert!(!looks_like_url("my-api/get-users"));
    }

    #[test]
    fn not_found_lists_what_was_available() {
        let mut c = Collection::new("demo");
        c.requests.push(RequestDef::new("one", "GET", "http://x"));
        let msg = not_found(&c, "two");
        assert!(msg.contains("no request `two`"));
        assert!(msg.contains("demo/one"));
    }

    #[test]
    fn ui_theme_flag_parses_default_and_norton() {
        let cli = Cli::try_parse_from(["yap", "ui", "--theme", "norton"]).unwrap();
        match cli.command {
            Some(Command::Ui(args)) => assert_eq!(args.theme, Some(ThemeArg::Norton)),
            _ => panic!("expected Ui command"),
        }

        let cli = Cli::try_parse_from(["yap", "ui", "--theme", "default"]).unwrap();
        match cli.command {
            Some(Command::Ui(args)) => assert_eq!(args.theme, Some(ThemeArg::Default)),
            _ => panic!("expected Ui command"),
        }
    }

    #[test]
    fn ui_saves_settings_on_exit_not_on_open_and_restores_folder_and_theme() {
        let root = std::env::temp_dir().join(format!("yap-cli-mem-{}", uuid::Uuid::new_v4()));
        let store = Store::at(root.join("yap-home"));
        store.ensure_layout().unwrap();

        let project_first = root.join("projects").join("first");
        let http_dir = project_first.join("src").join("http");
        let alt_http_dir = root.join("alt-http");
        let other_dir = root.join("some-other-dir");
        std::fs::create_dir_all(http_dir.join("users")).unwrap();
        std::fs::create_dir_all(alt_http_dir.join("users")).unwrap();
        std::fs::create_dir_all(&other_dir).unwrap();
        std::fs::write(
            http_dir.join("http-client.env.json"),
            r#"{"dev":{"host":"https://dev.test"},"staging":{"host":"https://staging.test"}}"#,
        )
        .unwrap();
        std::fs::write(
            http_dir.join("users").join("crud.http"),
            "### List users\nGET {{host}}/users\n",
        )
        .unwrap();
        std::fs::write(
            alt_http_dir.join("users").join("alt.http"),
            "### Alt users\nGET https://alt.test/users\n",
        )
        .unwrap();

        // Opening with explicit args must NOT save settings before exit.
        let ctx1 =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts1 = ctx1
            .resolve_ui_options(UiArgs {
                path: Some(PathBuf::from("./src/http")),
                env: Some("dev".into()),
                theme: Some(ThemeArg::Norton),
            })
            .unwrap();
        assert_eq!(store.load_dir_settings(&project_first).unwrap(), None);
        assert_eq!(
            opts1.workspace.as_ref().map(|w| normalize_dir_path(&w.root)),
            Some(normalize_dir_path(&http_dir))
        );
        assert_eq!(opts1.folder, None);
        assert_eq!(opts1.env.as_deref(), Some("dev"));
        assert_eq!(opts1.theme, Theme::Norton);

        // Inside the TUI: enter `users`, switch theme to Dracula, switch env to staging, then exit.
        let mut app1 = ui::build_app(&store, opts1).unwrap();
        app1.enter_dir("users");
        app1.set_theme(Theme::Dracula);
        app1.select_environment(Some(1)); // staging (sorted: dev, staging)
        ctx1.save_ui_settings(&app1.dir_settings()).unwrap();

        // Next run in `projects/first` with NO args restores workspace, opened folder, env, and theme.
        let ctx2 =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts2 = ctx2.resolve_ui_options(UiArgs::default()).unwrap();
        assert_eq!(
            opts2.workspace.as_ref().map(|w| normalize_dir_path(&w.root)),
            Some(normalize_dir_path(&http_dir))
        );
        assert_eq!(opts2.folder.as_deref(), Some("users"));
        assert_eq!(opts2.env.as_deref(), Some("staging"));
        assert_eq!(opts2.theme, Theme::Dracula);
        let mut app2 = ui::build_app(&store, opts2).unwrap();
        assert_eq!(app2.current_dir(), "users");
        assert_eq!(app2.theme(), Theme::Dracula);
        assert_eq!(app2.env_name(), Some("staging"));

        // Navigating back to root, resetting theme to default, and clearing env updates saved settings on exit.
        app2.go_up_dir();
        app2.set_theme(Theme::Default);
        app2.select_environment(None);
        ctx2.save_ui_settings(&app2.dir_settings()).unwrap();

        let ctx3 =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts3 = ctx3.resolve_ui_options(UiArgs::default()).unwrap();
        assert_eq!(opts3.folder, None);
        assert_eq!(opts3.env, None);
        assert_eq!(opts3.theme, Theme::Default);

        // Save `users` again, then open a different workspace explicitly: old folder must not carry over.
        let mut app3 = ui::build_app(&store, opts3).unwrap();
        app3.enter_dir("users");
        ctx3.save_ui_settings(&app3.dir_settings()).unwrap();

        let ctx_alt =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts_alt = ctx_alt
            .resolve_ui_options(UiArgs {
                path: Some(alt_http_dir.clone()),
                env: None,
                theme: None,
            })
            .unwrap();
        assert_eq!(
            opts_alt.workspace.as_ref().map(|w| normalize_dir_path(&w.root)),
            Some(normalize_dir_path(&alt_http_dir))
        );
        assert_eq!(opts_alt.folder, None);

        // Running from `some-other-dir` with NO args uses nothing (isolated from `projects/first`).
        let ctx_other =
            Ctx::new_in_dir(store.clone(), true, None, Some(other_dir.clone())).unwrap();
        let opts_other = ctx_other.resolve_ui_options(UiArgs::default()).unwrap();
        assert!(opts_other.workspace.is_none());
        assert!(opts_other.folder.is_none());
        assert!(opts_other.env.is_none());
        assert_eq!(opts_other.theme, Theme::Default);

        // Store mode also saves and restores opened folder (collection) and theme on exit.
        let mut col = Collection::new("billing");
        col.requests
            .push(RequestDef::new("list", "GET", "https://billing.test/items"));
        store.save_collection(&col).unwrap();
        let mut app_other = ui::build_app(&store, opts_other).unwrap();
        app_other.enter_dir("billing");
        app_other.set_theme(Theme::Amber);
        ctx_other.save_ui_settings(&app_other.dir_settings()).unwrap();

        let ctx_other2 =
            Ctx::new_in_dir(store.clone(), true, None, Some(other_dir.clone())).unwrap();
        let opts_other2 = ctx_other2.resolve_ui_options(UiArgs::default()).unwrap();
        let app_other2 = ui::build_app(&store, opts_other2).unwrap();
        assert_eq!(app_other2.current_dir(), "billing");
        assert_eq!(app_other2.theme(), Theme::Amber);

        // If the saved folder is deleted on disk, startup falls back to root gracefully.
        std::fs::remove_dir_all(http_dir.join("users")).unwrap();
        let ctx_missing_folder =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts_missing_folder = ctx_missing_folder
            .resolve_ui_options(UiArgs::default())
            .unwrap();
        let app_missing_folder = ui::build_app(&store, opts_missing_folder).unwrap();
        assert_eq!(app_missing_folder.current_dir(), "");

        // If the saved workspace directory is later removed, startup falls back gracefully.
        std::fs::remove_dir_all(&http_dir).unwrap();
        let ctx_deleted =
            Ctx::new_in_dir(store.clone(), true, None, Some(project_first.clone())).unwrap();
        let opts_deleted = ctx_deleted.resolve_ui_options(UiArgs::default()).unwrap();
        assert!(opts_deleted.workspace.is_none());
        assert!(opts_deleted.folder.is_none());

        std::fs::remove_dir_all(&root).ok();
    }
}
