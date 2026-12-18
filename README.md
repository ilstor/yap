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
- **TLS & JS**: uses the OS native TLS stack by default (`tls-native`: Security.framework on
  macOS, OpenSSL on Linux, Schannel on Windows) and embeds `boa_engine` (`js`) for `.http`
  pre-request/post-response scripts. A self-contained `rustls` build is available via
  `cargo build --no-default-features --features tls-rustls,js` (omit `js` to build without
  script execution).

## JetBrains `.http` Workspaces

`yap` works natively with JetBrains HTTP Client repositories:

- **Folders are collections**: every directory containing `.http` or `.rest` files becomes
  a collection (for example `users/`, `auth/`, `orders/`).
- **Environments**: loads `http-client.env.json` and `http-client.private.env.json` from
  the workspace root down to each request's folder (merging `shared` and folder overrides,
  and masking private values by default in the UI).
- **`.http` syntax**: supports `###` request separators and titles, `# @name` / `# @no-redirect`
  directives, file-level `@var = value` declarations, inline bodies, external `< ./file`
  / `<@ ./file` body references, and JetBrains JS global setup, pre-request (`< {% ... %}` /
  `< ./file.js`), and post-response (`> {% ... %}` / `> ./file.js`) scripts.
- **JS scripting (TUI)**: executes global setup, pre-request, and post-response scripts in a
  sandboxed `boa_engine` runtime (`client.global`, `request.variables`, `client.test(...)`,
  `client.log(...)` / `console.log(...)`) with loop and recursion limits.
- **Safe span-preserving edits**: saving edits from the TUI writes atomically (and auto-saves
  when switching panes/requests or after an idle delay), updating only the edited request block
  while leaving comments, `@var` declarations, and sibling requests untouched.
- **Workspace discovery**: pass `-w <dir>`, pass a path to `yap ui <dir>`, set
  `YAP_WORKSPACE`, or simply run `yap` inside a directory containing `.http` files (otherwise
  `yap` falls back to its built-in JSON store). UI settings (`workspace`, opened folder, active
  environment, and `theme`) are saved per launch directory in `settings.json` on exit, so running
  `yap` again from the same directory automatically restores where you left off without affecting
  other directories.

A ready-to-explore sample collection lives in `examples/http-sample/` (18 requests across
4 folders with `demo`, `staging`, and `local` environments).

## Terminal UI (`yap` / `yap ui`)

```sh
yap                                         # starts the terminal UI by default
yap ui [workspace-dir] [-e <env>] [--theme <default|norton|borland|amber|dracula>]
```

The TUI uses a Postman-style layout with both **keyboard** and **mouse** support:

- **Top bar**: clickable `[◂]` / `[▸ collections]` sidebar toggle, workspace indicator,
  clickable `[ Theme: … ]` badge opening the Theme Switcher modal (`default`, `norton`,
  `borland`, `amber`, `dracula`; or set `YAP_THEME`), and clickable `[ Env: … ]` badge opening
  the Environment Switcher & variable inspector modal (with masked `[private]` secrets).
- **Collections sidebar** (collapsible): Norton-Commander-style directory navigation (`..` to
  go up, enter folders, `Space` to add a new folder / `.http` file / request), multi-file
  dividers, `[js]` script markers, dirty `*` indicators, and incremental `/` filtering.
- **Method & URL bar**: color-coded method badge (with method picker modal), live `{{var}}`
  highlighting (**yellow** for valid/resolved variables, **red highlight** for unresolved or
  malformed variables), clickable `Save` button when dirty, and `Send ▸` button.
- **Request tabs**: `1 Headers`, `2 Body` (JSON), `3 Pre`, `4 Post`, `5 Global`, and
  `6 Resolved` (live preview of the exact request that will be sent). Query parameters live
  directly in the URL bar.
- **Response pane**: status, latency, size, pretty-printed JSON `Body` with click-to-fold
  sections (`▾`/`▸` gutter markers; large arrays are collapsed by element budget — up to
  500 items per array, 5,000 total — with key order preserved), `Headers` tab, and
  `Tests` tab (showing `client.test(...)` results, logs, and script errors).

### Keyboard shortcuts

| Key | Action |
|---|---|
| `Ctrl+B` or `\` | Collapse / expand the collections sidebar (works globally, even while editing) |
| `Tab` / `Shift+Tab` | Cycle pane focus (`Collections` → `URL` → `Request` → `Response`) |
| `j` / `k` or `↑` / `↓` | Move selection in sidebar/rows, open method picker in URL pane, or scroll Body/Response |
| `h` / `l` or `←` / `→` | Go up (`..`) / enter folder in Collections; switch tabs in Request/Response |
| `Backspace` | Go up to parent directory (`..`) in Collections |
| `Space` | Open contextual Add dialog in Collections (new folder, `.http` file, or request) |
| `Enter` | Enter folder or jump to URL edit from Collections; edit focused row/tab in URL/Request |
| `1`–`6` or `[` `]` | Switch Request tabs (`Headers`, `Body`, `Pre`, `Post`, `Global`, `Resolved`) |
| `H` | Cycle Response tabs (`Body` / `Headers` / `Tests`) |
| `Ctrl+Enter` or `Ctrl+R` | Send the selected request from any pane |
| `m` | Cycle HTTP method (`GET` → `POST` → `PUT` → `PATCH` → `DELETE` → …) |
| `u` | Edit URL (including query parameters) inline with live variable validation |
| `a` / `i` / `d` | Add / edit / delete a Header inline |
| `Delete` | Delete selected request in Collections, or selected Header row |
| `b` | Edit request body / scripts inline (syntax highlighting, indent guides, multi-cursor: `Shift+Arrows`/`Home`/`End`/`PgUp`/`PgDn` select, `Ctrl`/`Alt+←`/`→` word move, `Ctrl+A` select all, `Ctrl+C`/`X`/`V` clipboard, `Ctrl+G`/`Ctrl+U` next/prev match, `Ctrl+Z`/`Ctrl+Y`/`Ctrl+Shift+Z` undo/redo, `Tab`/`Shift+Tab` indent/dedent, `Esc` collapse cursors / apply) |
| `Ctrl+E` | Edit request body in `$VISUAL` / `$EDITOR` |
| `Ctrl+S` | Save edits back to the `.http` file (or JSON collection) |
| `Ctrl+D` | Duplicate the selected request |
| `e` / `E` | Cycle environment / open Environment Switcher modal (`s` toggles secrets) |
| `T` | Cycle color theme (`default`, `norton`, `borland`, `amber`, `dracula`) |
| `c` | Clear current response |
| `/` | Filter requests (auto-expands sidebar if collapsed) |
| `R` | Reload workspace files from disk |
| `M` | Toggle mouse capture on/off (turn off for native terminal text selection) |
| `?` | Toggle full keybinding bar |
| `q` / `Esc` | Quit (or cancel active modal/editor) |

### Mouse support

- Click any pane to focus it; scroll wheel scrolls whichever pane is under the cursor.
  In the response **Body** tab, click the `▾` / `▸` gutter marker of a JSON object or
  array to fold or unfold that section (folded sections show their item count).
- Drag the vertical scrollbar thumb (or click the track) on overflowing Request, inline
  editor (`Body`/`Pre`/`Post`/`Global`), and Response panes to scroll smoothly.
- Drag the horizontal `═══` separator between the Request and Response panes to resize
  them proportionally.
- Click `[◂]` / `[▸ collections]` to collapse or expand the sidebar (even while editing).
- Click folders (or `..`) to navigate directories, or click any request to select it.
- Click the method badge to open the HTTP method picker, click the URL to edit with cursor
  placement, click **`Save`** (when dirty) to save, or click **`Send ▸`** to send.
- Click Request/Response tabs, click Header rows to select and click again to edit,
  click empty-state prompts to add/edit, and click inside inline editors (`Url`, `Kv`, `Body`)
  to position the cursor directly (click-and-drag or `Shift+click` inside the inline `Body`
  editor to select text).
- Click `[ Theme: … ]` to open the Theme Switcher modal with live preview, or click
  `[ Env: … ]` to open the Environment Switcher modal (click to preview, click again or
  `Enter apply` to apply, `s show/hide secrets`, `Esc close`).
- **Context-sensitive pointer cursor (OSC 22)**: on supporting terminals (e.g., Kitty,
  Ghostty, XTerm, Foot, Rio, Konsole, iTerm2), the OS mouse cursor automatically switches
  to an I-beam (`text`) inside inline/dialog text editors, a hand/selection cursor
  (`pointer`) over selectable items, tabs, buttons, scrollbars, JSON fold markers, and
  unfocused panes, and a vertical resize cursor (`ns-resize`) over the Request/Response
  pane separator (always resetting to default on exit, `M` toggle, `$EDITOR`, or panic).

## CLI Commands

| Command | Description |
|---|---|
| `yap` / `yap ui [path] [-e <env>] [--theme <name>]` | open the terminal UI (default when run with no arguments) |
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
`--no-color` disables ANSI colours; `--debug` appends full request/response dumps
(method, URL, headers, body, resolved proxy, redirects, and full connection error chains)
to `yap-debug.log` in the current working directory (works for both CLI and TUI).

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

Per-environment HTTP proxy support: set `http_proxy_host` and `http_proxy_port` in an
environment (`http-client.env.json`, `http-client.private.env.json`, or `yap env set`) to
route requests for that environment through `http://<http_proxy_host>:<http_proxy_port>`
(overrides the OS system proxy; leave `http_proxy_host` empty in another environment to
disable it). Localhost and loopback addresses (`localhost`, `*.localhost`, `127.0.0.0/8`,
`::1`, `0.0.0.0`) always bypass proxies.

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
settings.json             remembered per-directory UI settings (saved on exit)
```

Every write is temp-file-then-rename (atomic), so a crash cannot leave a half-written file.

## Layout

```text
src/
  model.rs          collections, requests, environments, responses
  store.rs          built-in JSON store paths, settings, loading, atomic writes
  http_file.rs      JetBrains .http parser, span-preserving serializer, env.json loader
  workspace.rs      folder-as-collection workspace discovery, targeting, saving
  script.rs         sandboxed boa_engine JS pre-request, post-response, and global scripts
  template.rs       {{variable}} substitution and live validation
  debug_log.rs      --debug request/response/proxy/error logger
  engine.rs         pure prepare() + blocking send()
  import.rs         Postman v2.0 / v2.1 importer
  history.rs        response log
  fmt.rs            shared formatting (status, sizes, pretty JSON)
  output.rs         CLI rendering and colour policy
  ui/               ratatui TUI (app state, mouse/key handling, rendering, themes)
  cli.rs            command-line interface
examples/
  http-sample/      sample .http workspace for testing the CLI and TUI
```

`engine::prepare` is pure — given a request and an environment it produces the exact URL,
headers, and body that will go out — and `engine::send` is the only code that touches a
socket. The entire test suite runs offline using one-shot loopback listeners.

## Not here yet

JS script execution in CLI `yap run`, collection runner with assertions, OAuth2
authorization-code flow, cookies persisted across runs, and WebSockets.
