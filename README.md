# yap

Yet Another Postman: a fast HTTP client and Postman-style terminal UI built in Rust.
Point it directly at a folder of JetBrains `.http` / `.rest` files and
`http-client*.env.json` environments — or manage requests in its built-in JSON store.

No Electron, no account, no cloud sync: just plain files in your repo or terminal.

```sh
# Try the included sample .http workspace in the TUI
cargo run -- ui examples/http-sample -e demo

# Or run a request from the CLI
yap -w examples/http-sample list
yap -w examples/http-sample run "users/List users" -e demo
yap -w examples/http-sample run "users/Create user" -e demo --dry-run
```

## Build

```sh
cargo build --release      # target/release/yap
cargo test                 # offline unit + end-to-end tests (loopback only)
```

- **MSRV**: Rust **1.88+** (edition 2024).
- **Platforms**: macOS, Linux, and Windows.
- **TLS**: uses the OS native TLS stack by default (`tls-native`: Security.framework on
  macOS, OpenSSL on Linux, Schannel on Windows). A self-contained `rustls` build is
  available via `cargo build --no-default-features --features tls-rustls`.

## JetBrains `.http` Workspaces

`yap` works natively with JetBrains HTTP Client repositories:

- **Folders are collections**: every directory containing `.http` or `.rest` files becomes
  a collection (for example `users/`, `auth/`, `orders/`).
- **Environments**: loads `http-client.env.json` and `http-client.private.env.json` from
  the workspace root down to each request's folder (merging `shared` and folder overrides,
  and masking private values by default in the UI).
- **`.http` syntax**: supports `###` request separators and titles, `# @name` / `# @no-redirect`
  directives, file-level `@var = value` declarations, inline bodies, and external `< ./file`
  / `<@ ./file` body references.
- **Safe span-preserving edits**: saving edits from the TUI writes atomically and updates
  only the edited request block, leaving comments, `@var` declarations, sibling requests,
  and any `> {% ... %}` script blocks untouched (JS response/pre-request scripts are
  preserved verbatim and not executed).
- **Workspace discovery**: pass `-w <dir>`, pass a path to `yap ui <dir>`, set
  `YAP_WORKSPACE`, or simply run `yap` inside a directory containing `.http` files (otherwise
  `yap` falls back to its built-in JSON store).

A ready-to-explore sample collection lives in `examples/http-sample/` (17 requests across
4 folders with `demo`, `staging`, and `local` environments).

## Terminal UI (`yap ui`)

```sh
yap ui [workspace-dir] [-e <env>]
```

The TUI uses a Postman-style layout with both **keyboard** and **mouse** support:

- **Top bar**: clickable `[◂]` / `[▸ collections]` sidebar toggle, workspace indicator,
  and clickable `[ Env: … ]` badge opening the Environment Switcher & variable inspector
  modal (with masked `[private]` secrets).
- **Collections sidebar** (collapsible): folders as collapsible collections, multi-file
  dividers, dirty `*` indicators, and incremental `/` filtering.
- **Method & URL bar**: color-coded method badge, live `{{var}}` highlighting (**yellow**
  for valid/resolved variables, **red highlight** for unresolved or malformed variables),
  clickable `Save` button when dirty, and `Send ▸` button.
- **Request tabs**: `1 Headers`, `2 Params`, `3 Body`, and `4 Resolved` (live preview of
  the exact request that will be sent).
- **Response pane**: status, latency, size, pretty-printed JSON `Body` (large arrays are collapsed by element budget — up to 500 items per array, 5,000 total — with key order preserved), and `Headers` tab.

### Keyboard shortcuts

On macOS, shortcuts use `Cmd` (`⌘`) in terminals that support the Kitty keyboard protocol (Ghostty, Kitty, WezTerm, Alacritty, iTerm2 3.5+, etc.), with `Ctrl` still accepted as a fallback (`Ctrl+C` always quits).

| Key | Action |
|---|---|
| `Cmd+B` / `Ctrl+B` or `\` | Collapse / expand the collections sidebar (works globally, even while editing) |
| `Tab` / `Shift+Tab` | Cycle pane focus (`Collections` → `Request` → `Response`) |
| `j` / `k` or `↑` / `↓` | Move selection in sidebar/rows, or scroll Body/Response |
| `h` / `l`, `Space`, `z` | Collapse/expand folder in sidebar; switch tabs in Request/Response |
| `1` `2` `3` `4` or `[` `]` | Switch Request tabs (`Headers`, `Params`, `Body`, `Resolved`) |
| `H` | Toggle Response `Body` / `Headers` tab |
| `Cmd+Enter` / `Ctrl+Enter` | Send the selected request from any pane |
| `m` | Cycle HTTP method (`GET` → `POST` → `PUT` → `PATCH` → `DELETE` → …) |
| `u` | Edit URL inline (live variable validation) |
| `a` / `i` / `d` | Add / edit / delete a Header or Query Param inline |
| `b` / `t` | Edit request body inline / cycle body type (`JSON`, `Form`, `Text`) |
| `Cmd+E` / `Ctrl+E` | Edit request body in `$VISUAL` / `$EDITOR` |
| `Cmd+S` / `Ctrl+S` | Save edits back to the `.http` file (or JSON collection) |
| `Cmd+D` / `Ctrl+D` | Duplicate the selected request |
| `e` / `E` | Cycle environment / open Environment Switcher modal (`s` toggles secrets) |
| `/` | Filter requests (auto-expands sidebar if collapsed) |
| `R` | Reload workspace files from disk |
| `M` | Toggle mouse capture on/off (turn off for native terminal text selection) |
| `?` | Toggle full keybinding bar |
| `q` / `Esc` / `Ctrl+C` | Quit (or cancel active modal/editor) |

### Mouse support

- Click any pane to focus it; scroll wheel scrolls whichever pane is under the cursor.
- Click `[◂]` / `[▸ collections]` to collapse or expand the sidebar (even while editing).
- Click folder headers to collapse/expand, or click any request to select it.
- Click the method badge to cycle HTTP methods, click the URL to edit with cursor placement,
  click **`Save`** (when dirty) to save, or click **`Send ▸`** to send.
- Click Request/Response tabs, click Header/Param rows to select and click again to edit,
  click empty-state prompts to add/edit, and click inside inline editors (`Url`, `Kv`, `Body`)
  to position the cursor directly.
- Click `[ Env: … ]` to open the Environment Switcher modal; click an environment to preview,
  click again (or click `Enter apply`) to apply, or click `s show/hide secrets` / `Esc close`.

## CLI Commands

| Command | Description |
|---|---|
| `yap ui [path] [-e <env>]` | open the terminal UI |
| `yap list [-c <col>]` | list collections, or the requests inside one |
| `yap show <request>` | print a stored request |
| `yap run <request>` | send a stored request (supports `-e`, `--dry-run`, overrides) |
| `yap run <url>` | send an ad-hoc URL without storing it |
| `yap new <name> <url>` | add a request to a JSON store collection (`-c` picks one) |
| `yap edit <request>` | modify method, URL, headers, query, body, auth, timeout |
| `yap rm <request>` | delete a request (`rm -c <name>` deletes a collection) |
| `yap import <file>` | import a Postman v2.x collection and its variables (`-` reads stdin) |
| `yap env new/set/unset/rm/list/show` | manage environments in the JSON store |
| `yap history` / `yap clear-history` | view or clear recent responses |

Global flags: `-w, --workspace <dir>` (or `YAP_WORKSPACE`) selects a `.http` workspace;
`--no-color` disables ANSI colours.

Referring to a request: `list users`, `users/list users`, `users/crud/list users`, or its
slug (`list-users`) all work. If a name is unique across collections the collection can be
omitted; if ambiguous, `yap` lists the matching candidates.

### Flags that matter for `run`

| Flag | Description |
|---|---|
| `-e, --env <name>` | resolve variables from an environment (or set `YAP_ENV`) |
| `--dry-run` | print the resolved request and stop — variables, merged query, auth as headers |
| `-i, --include-headers` | show response headers |
| `-Q, --quiet` | status line only |
| `--json` | machine-readable response record |
| `--out <file>` | write the full raw response body (binary bodies are not printed; escape hatch for TTY-collapsed JSON arrays) |
| `--no-history` | do not record this response |
| `--check-status` | exit non-zero on 4xx/5xx (off by default, like curl) |

Request-shaping flags (`-m`, `-H`, `-q`, `-d`, `--body-file`, `--bearer`, `--basic`,
`--api-key`, `--timeout`, `--no-redirect`) can also be passed to `run` to override a stored
request for a single send without saving.

## Importing from Postman

```sh
yap import postman_collection.json                 # or: cat x.json | yap import -
```

Requests, headers, bodies (raw/JSON/urlencoded), bearer/basic/api-key auth, and collection
variables are imported, with collection-level auth inherited by requests that do not set
their own. Nested folders become part of the request name (`admin / ping`), and collection
variables become an environment named `<collection> (imported)`. Anything unsupported
(scripts, saved responses, disabled items, aws-sigv4/OAuth, `file`/`graphql` bodies) is
reported explicitly rather than silently dropped.

## Variables

`{{name}}` placeholders are resolved at send time and never baked into stored requests.
Resolution is deliberately single-pass so values containing `{{...}}` cannot recurse.
Missing names are reported together:

```text
error: unresolved template variable(s): base_url, token
```

Built-in dynamic variables generated at send time: `{{$uuid}}`, `{{$timestamp}}`,
`{{$isoTimestamp}}`, `{{$randomInt}}`.

In the TUI, valid variables (present in the active environment, file-level `@var`, or
built-in dynamic variables) are highlighted in **yellow**, while unresolved or malformed
variables are highlighted in **red**.

## Built-in JSON Store

When not working inside a `.http` workspace, `yap` stores data in `$YAP_HOME` or the
platform config directory (`~/.config/yap`, `~/Library/Application Support/yap`,
`%APPDATA%\yap`):

```text
collections/<slug>.json   one file per collection, requests inline
envs/<slug>.json          one file per environment
history.jsonl             last 200 responses, bodies truncated to 4 KiB
```

Every write is temp-file-then-rename (atomic), so a crash cannot leave a half-written file.

## Layout

```text
src/
  model.rs          collections, requests, environments, responses
  store.rs          built-in JSON store paths, loading, atomic writes
  http_file/        JetBrains .http parser, span-preserving serializer, env.json loader
  workspace.rs      folder-as-collection workspace discovery, targeting, saving
  template.rs       {{variable}} substitution and live validation
  engine.rs         pure prepare() + blocking send()
  import.rs         Postman v2.0 / v2.1 importer
  history.rs        response log
  fmt.rs            shared formatting (status, sizes, pretty JSON)
  output.rs         CLI rendering and colour policy
  ui/               ratatui TUI (app state, mouse/key handling, rendering)
  cli.rs            command-line interface
examples/
  http-sample/      sample .http workspace for testing the CLI and TUI
```

`engine::prepare` is pure — given a request and an environment it produces the exact URL,
headers, and body that will go out — and `engine::send` is the only code that touches a
socket. The entire test suite runs offline using one-shot loopback listeners.

## Not here yet

JS pre-request/test script execution, collection runner with assertions, OAuth2
authorization-code flow, cookies persisted across runs, and WebSockets.
