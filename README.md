# yap

Yet Another Postman: a small HTTP client in the terminal. Save requests into
collections, keep secrets in environments, send them, look at what came back.

No GUI, no account, no sync: your data is a handful of JSON files.

```
$ yap new "list users" "{{base_url}}/users" -H "Accept: application/json" -q page=2 --bearer "{{token}}"
added `list users` to `default` (~/.config/yap/collections/default.json)
run it with: yap run "default/list users"

$ yap env new dev && yap env set dev base_url https://staging.example.com && yap env set dev token abc123

$ yap run "list users" -e dev
GET https://staging.example.com/users?page=2 (default/list users)
GET · https://staging.example.com/users?page=2 · 200 OK · 341 ms · 1.2 KB · application/json
-- response body --
{
  "users": []
}
```

## Build

```sh
cargo build --release      # target/release/yap
cargo test                 # 58 unit + 10 end-to-end, no network needed
```

Rust 1.85 or newer. TLS uses the operating system's stack by default; a
self-contained rustls build is available with
`cargo build --no-default-features --features tls-rustls` (needs a working C
compiler for aws-lc-sys).

## Commands

| | |
|---|---|
| `yap new <name> <url>` | add a request to a collection (`-c` picks one, created if missing) |
| `yap list` | collections, or `list -c <name>` for the requests inside one |
| `yap show <request>` | print the stored request as JSON |
| `yap edit <request>` | change method, URL, headers, query, body, auth, timeout |
| `yap rm <request>` | delete a request; `rm -c <name>` deletes a collection |
| `yap run <request>` | send it |
| `yap run <url>` | send an ad-hoc URL without storing it |
| `yap import <file>` | bring in a Postman v2.x collection and its variables (`-` reads stdin) |
| `yap env new/set/unset/rm/list/show` | manage variables |
| `yap history` / `yap clear-history` | recent responses |

Referring to a request: `list users`, `my-api/list users`, or its slug
(`list-users`) all work. If a name is unique across collections the
collection can be left out; if it is not, yap says which collections match.

### Flags that matter for `run`

| | |
|---|---|
| `-e, --env <name>` | resolve variables from an environment (or set `YAP_ENV`) |
| `--dry-run` | print the resolved request and stop — variables, merged query, auth as headers |
| `-i, --include-headers` | show response headers |
| `-Q, --quiet` | status line only |
| `--json` | machine-readable response record |
| `--out <file>` | write the raw response body (binary bodies are not printed) |
| `--no-history` | do not record this response |
| `--check-status` | exit non-zero on 4xx/5xx (off by default, like curl) |
| `--no-color` | never colour the output |

The same flags that create a request (`-m`, `-H`, `-q`, `-d`, `--bearer`,
`--basic`, `--api-key`, `--timeout`, `--no-redirect`) can be passed to `run`
to override a stored request for one send without saving the change.

## Importing from Postman

```sh
yap import postman_collection.json                 # or: cat x.json | yap import -
```

Requests, headers, bodies (raw/JSON/urlencoded), bearer/basic/api-key auth and
collection variables all come across, and collection-level auth is inherited by
requests that do not set their own. Two things are flattened rather than
dropped: folders become part of the request name (`admin / ping`), and
collection variables become an environment named `<collection> (imported)`.

Anything yap cannot represent is stated rather than silently lost — scripts,
saved responses, disabled headers and query parameters, aws-sigv4/OAuth auth,
`file`/`graphql` bodies:

```
note: 3 requests came from folders and were flattened into one collection
note: 1 pre-request/test script dropped, yap has no script runner
note: unsupported auth dropped (add it back with --bearer/--basic/--api-key): awsv4 (in signed)
```

## Variables

`{{name}}` is resolved from the environment at send time, never when the
request is saved — the collection file keeps the placeholder. Values that look
like templates are inserted literally, so a variable cannot feed itself.
Missing names are reported together:

```
error: unresolved template variable(s): base_url, token
```

`$`-prefixed names are generated when sending: `{{$uuid}}`,
`{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`.

Auth is folded into the request before sending: bearer and basic become an
`Authorization` header, `--api-key` becomes a header or (with
`--api-key-query`) a query parameter. If you set `Authorization` yourself,
yap leaves it alone. A body marked `json` is validated before the request goes
out, and gets an implied `Content-Type` unless you set one.

## Where the data lives

`$YAP_HOME`, or the platform config directory (`~/.config/yap`,
`%APPDATA%\yap`):

```
collections/<slug>.json   one file per collection, requests inline
envs/<slug>.json          one file per environment
history.jsonl             last 200 responses, bodies truncated to 4 KiB
```

Collections are ordinary JSON and safe to keep in a repo or a dotfiles tree.
Every write is temp-file-then-rename, so a crash cannot leave a half-written
collection behind.

## Layout

```
src/
  model.rs     what is stored: collections, requests, environments, responses
  store.rs     paths, loading, atomic writes
  template.rs  {{variable}} substitution
  engine.rs    prepare() resolves a request, send() puts it on the wire
  history.rs   the response log
  output.rs    status lines, headers, bodies, colour decisions
  cli.rs       commands
```

The one line worth keeping: `engine::prepare` is pure — given a request and an
environment it produces the exact URL, headers and body that will go out — and
`engine::send` is the only code that touches a socket. Everything interesting
is testable without a network, and the test suite holds to that: servers are
one-shot listeners on loopback.

## Not here yet

Folders inside collections, importing Postman v2.1 exports, a collection
runner with assertions, OAuth2 authorization-code flow, cookies shared across
requests, WebSockets, and a TUI. They are additive: each one hangs off the
same model and engine.
