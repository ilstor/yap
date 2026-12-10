//! End-to-end tests: they run the built binary the way a person would, with a
//! scratch YAP_HOME, so argument parsing, storage and reporting are covered
//! together. Anything that needs a server gets a throwaway one on loopback
//! rather than the internet.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> Scratch {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("yap-e2e-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch { dir }
    }

    fn command(&self) -> Command {
        let mut cmd = Command::cargo_bin("yap").unwrap();
        cmd.current_dir(&self.dir)
            .env("YAP_HOME", &self.dir)
            .env_remove("YAP_ENV")
            .env_remove("YAP_WORKSPACE")
            .env("NO_COLOR", "1");
        cmd.arg("--no-color");
        cmd
    }

    fn run(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let mut cmd = self.command();
        cmd.args(args);
        cmd.assert()
    }

    fn run_stdin(&self, args: &[&str], input: &str) -> assert_cmd::assert::Assert {
        let mut cmd = self.command();
        cmd.args(args).write_stdin(input);
        cmd.assert()
    }

    /// Fails the test with the command's own stderr if it did not exit 0.
    fn ok(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let assert = self.run(args);
        let output = assert.get_output();
        assert!(
            output.status.success(),
            "`yap {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        assert
    }

    fn fail(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let assert = self.run(args);
        assert!(
            !assert.get_output().status.success(),
            "`yap {}` should have failed: {}",
            args.join(" "),
            out(&assert)
        );
        assert
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn out(a: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&a.get_output().stdout).to_string()
}

fn err(a: &assert_cmd::assert::Assert) -> String {
    String::from_utf8_lossy(&a.get_output().stderr).to_string()
}

/// A throwaway HTTP server that answers a few requests, then goes away.
fn canned_server(response: Vec<u8>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut socket, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf);
            let _ = socket.write_all(&response);
            let _ = socket.flush();
            let _ = socket.shutdown(Shutdown::Both);
        }
    });
    base
}

const OK_JSON: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 13\r\nX-Trace: t-1\r\n\r\n{\"ok\": true}\n";
const NOT_FOUND: &[u8] = b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\nnope";
const NO_CONTENT: &[u8] = b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n";

#[test]
fn create_list_show_edit_and_remove_a_request() {
    let scratch = Scratch::new();

    let created = scratch.ok(&[
        "new",
        "list users",
        "https://api.test/users",
        "-m",
        "get",
        "-H",
        "Accept: application/json",
        "-q",
        "page=1",
        "--bearer",
        "{{token}}",
    ]);
    assert!(out(&created).contains("added `list users` to `default`"));

    let duplicate = scratch.fail(&["new", "list users", "https://api.test/users"]);
    assert!(err(&duplicate).contains("already has a request named"));

    assert!(out(&scratch.ok(&["list"])).contains("default  1 request"));

    let inside = scratch.ok(&["list", "-c", "default"]);
    let text = out(&inside);
    assert!(
        text.contains("GET") && text.contains("list users"),
        "{text}"
    );
    assert!(text.contains("[bearer]"), "auth should be visible: {text}");

    let shown = out(&scratch.ok(&["show", "list users"]));
    assert!(shown.contains("\"method\": \"GET\""), "{shown}");
    assert!(shown.contains("\"url\": \"https://api.test/users\""));
    assert!(
        shown.contains("\"token\": \"{{token}}\""),
        "variables must stay unresolved on disk: {shown}"
    );

    let edited = out(&scratch.ok(&["edit", "list users", "-q", "page=2", "--timeout", "1000"]));
    assert!(edited.contains("timeout 30000 → 1000"), "{edited}");
    assert!(edited.contains("+ query page=2"));

    let noop = scratch.fail(&["edit", "list users"]);
    assert!(err(&noop).contains("nothing to change"));

    let removed = scratch.ok(&["rm", "list users"]);
    assert!(out(&removed).contains("deleted `list users`"));
    assert!(out(&scratch.ok(&["list", "-c", "default"])).contains("(empty)"));

    assert!(out(&scratch.ok(&["rm", "-c", "default"])).contains("deleted collection `default`"));
    assert!(out(&scratch.ok(&["list"])).contains("no collections yet"));
}

#[test]
fn environments_are_resolved_only_at_send_time() {
    let scratch = Scratch::new();
    scratch.ok(&[
        "new",
        "users",
        "{{base_url}}/users",
        "--bearer",
        "{{token}}",
    ]);

    // without an environment the request cannot be sent, and it says exactly why
    let missing = scratch.fail(&["run", "users"]);
    assert!(
        err(&missing).contains("unresolved template variable(s): base_url, token"),
        "{}",
        err(&missing)
    );

    scratch.ok(&["env", "new", "dev"]);
    scratch.ok(&["env", "set", "dev", "base_url", "https://staging.test"]);
    scratch.ok(&["env", "set", "dev", "token", "abc123"]);

    let text = out(&scratch.ok(&["run", "users", "-e", "dev", "--dry-run"]));
    assert!(text.contains("GET https://staging.test/users"), "{text}");
    assert!(text.contains("Authorization: Bearer abc123"), "{text}");

    assert!(out(&scratch.ok(&["env", "list"])).contains("dev  2 variables"));
    let shown = out(&scratch.ok(&["env", "show", "dev"]));
    assert!(
        shown.contains("[\n      \"token\",\n      \"abc123\"\n    ]"),
        "{shown}"
    );

    scratch.ok(&["env", "unset", "dev", "token"]);
    let hole = scratch.fail(&["run", "users", "-e", "dev", "--dry-run"]);
    assert!(err(&hole).contains("unresolved template variable(s): token"));

    scratch.ok(&["env", "rm", "dev"]);
    assert!(err(&scratch.fail(&["env", "show", "dev"])).contains("no environment `dev`"));
}

#[test]
fn lookups_help_you_find_the_right_name() {
    let scratch = Scratch::new();
    scratch.ok(&["new", "list users", "https://a.test/users"]);
    scratch.ok(&["new", "list pets", "https://b.test/pets", "-c", "other"]);

    let typo = scratch.fail(&["run", "list user"]);
    assert!(out(&typo).is_empty());
    let message = err(&typo);
    assert!(message.contains("no request `list user`"), "{message}");
    assert!(message.contains("default/list users") && message.contains("other/list pets"));

    let scoped = out(&scratch.ok(&["show", "list pets", "-c", "other"]));
    assert!(scoped.contains("https://b.test/pets"));

    let bad_collection = scratch.fail(&["list", "-c", "nope"]);
    assert!(err(&bad_collection).contains("no collection `nope`. Existing: default, other"));

    let wrong_scope = scratch.fail(&["rm", "list users", "-c", "other"]);
    assert!(err(&wrong_scope).contains("no request `list users` in `other`"));
}

#[test]
fn sending_reports_records_history_and_keeps_the_exit_code_contract() {
    let scratch = Scratch::new();
    let ok_server = canned_server(OK_JSON.to_vec());
    let url = format!("{ok_server}/ping");

    let text = out(&scratch.ok(&["run", &url, "-i"]));
    assert!(text.contains("(ad-hoc)"), "{text}");
    assert!(text.contains("200 OK"), "{text}");
    assert!(text.contains("x-trace: t-1"), "{text}");
    assert!(
        text.contains("\"ok\": true"),
        "body should be pretty-printed: {text}"
    );
    assert!(text.contains(" ms"), "{text}");

    assert!(out(&scratch.ok(&["history"])).contains("/ping"));

    // a 4xx is still a successful command unless you ask it to care
    let bad_server = canned_server(NOT_FOUND.to_vec());
    let bad = format!("{bad_server}/missing");
    scratch.ok(&["run", &bad, "-Q"]);
    scratch.run(&["run", &bad, "-Q", "--check-status"]).code(1);

    let json = out(&scratch.ok(&["run", &bad, "--json", "--no-history"]));
    assert!(json.contains("\"status\": 404"), "{json}");
    assert!(json.contains("\"body\": \"nope\""));

    let lines = out(&scratch.ok(&["history", "-n", "10"]))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    assert_eq!(lines, 3, "the --no-history run must not have been logged");

    assert!(out(&scratch.ok(&["clear-history"])).contains("cleared history (3 entries)"));
    assert!(out(&scratch.ok(&["history"])).contains("no history yet"));
}

#[test]
fn a_stored_request_can_be_overridden_without_being_saved() {
    let scratch = Scratch::new();
    let server = canned_server(NO_CONTENT.to_vec());
    let url = format!("{server}/thing");

    scratch.ok(&["new", "thing", &url]);
    scratch.ok(&["run", "thing", "-m", "delete", "-H", "X-Once: yes", "-Q"]);

    let stored = out(&scratch.ok(&["show", "thing"]));
    assert!(
        stored.contains("\"method\": \"GET\""),
        "override must not persist"
    );
    assert!(!stored.contains("X-Once"));

    let history = out(&scratch.ok(&["history"]));
    assert!(
        history.contains("DELETE") && history.contains("204"),
        "{history}"
    );
}

#[test]
fn binary_bodies_are_not_dumped_but_can_be_saved() {
    let scratch = Scratch::new();
    let mut response =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 4\r\n\r\n"
            .to_vec();
    response.extend_from_slice(&[0x00, 0x01, 0xff, 0xfe]);
    let server = canned_server(response);

    let out_path = scratch.dir.join("body.bin");
    let text = out(&scratch.ok(&[
        "run",
        &format!("{server}/blob"),
        "--out",
        out_path.to_str().unwrap(),
    ]));
    assert!(text.contains("binary body: 4 bytes"), "{text}");
    assert_eq!(std::fs::read(&out_path).unwrap(), vec![0u8, 1, 0xff, 0xfe]);
}

#[test]
fn a_connection_failure_is_reported_cleanly() {
    let scratch = Scratch::new();
    // nothing listens on port 1
    let failed = scratch
        .run(&["run", "http://127.0.0.1:1/nope", "-Q"])
        .code(1);
    let message = err(&failed);
    assert!(message.starts_with("error: request failed"), "{message}");
    assert!(!message.contains("backtrace"), "{message}");
}

#[test]
fn empty_state_explains_how_to_start() {
    let scratch = Scratch::new();
    assert!(out(&scratch.ok(&["list"])).contains("no collections yet"));
    assert!(out(&scratch.ok(&["history"])).contains("no history yet"));
    assert!(out(&scratch.ok(&["env", "list"])).contains("no environments"));
}

#[test]
fn help_lists_the_commands_with_examples() {
    let text = out(&Scratch::new().ok(&["--help"]));
    for command in ["new", "run", "list", "show", "edit", "rm", "env", "history"] {
        assert!(text.contains(command), "`{command}` missing from --help");
    }
    assert!(text.contains("yap new \"list users\""), "examples missing");
}

#[test]
fn a_body_that_does_not_parse_is_rejected_before_sending() {
    let scratch = Scratch::new();
    let bad = scratch
        .run(&[
            "run",
            "https://example.com",
            "-m",
            "post",
            "--body",
            "{\"broken\":",
            "--body-lang",
            "json",
        ])
        .code(1);
    assert!(err(&bad).contains("marked as JSON but does not parse"));
}

const POSTMAN_COLLECTION: &str = r#"{
  "info": { "name": "Imported API", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json" },
  "variable": [ { "key": "base_url", "value": "http://127.0.0.1:1" } ],
  "item": [
    {
      "name": "health",
      "request": { "method": "GET", "url": "{{base_url}}/health", "header": [ { "key": "Accept", "value": "application/json" } ] }
    },
    {
      "name": "admin",
      "item": [
        { "name": "ping", "request": { "method": "POST", "url": "{{base_url}}/admin/ping", "body": { "mode": "raw", "raw": "{}", "options": { "raw": { "language": "json" } } } } }
      ]
    }
  ]
}"#;

#[test]
fn importing_a_postman_collection_leaves_working_requests_behind() {
    let scratch = Scratch::new();
    let file = scratch.dir.join("collection.json");
    std::fs::write(&file, POSTMAN_COLLECTION).unwrap();

    let text = out(&scratch.ok(&["import", file.to_str().unwrap()]));
    assert!(
        text.contains("imported 2 requests into `Imported API`"),
        "{text}"
    );
    assert!(
        text.contains("created environment `Imported API (imported)` with 1 variable"),
        "{text}"
    );
    assert!(
        text.contains("note: 1 request came from a folder"),
        "{text}"
    );

    let listed = out(&scratch.ok(&["list", "-c", "Imported API"]));
    assert!(listed.contains("admin / ping"), "{listed}");

    // the imported request is usable straight away: variables resolve, body and
    // headers survive the round trip through yap's own format
    let dry = out(&scratch.ok(&[
        "run",
        "admin / ping",
        "-c",
        "Imported API",
        "-e",
        "Imported API (imported)",
        "--dry-run",
    ]));
    assert!(dry.contains("POST http://127.0.0.1:1/admin/ping"), "{dry}");
    assert!(dry.contains("Content-Type: application/json"), "{dry}");
    assert!(dry.contains("-- body --"), "{dry}");

    let shown = out(&scratch.ok(&["show", "health", "-c", "Imported API"]));
    assert!(shown.contains("\"url\": \"{{base_url}}/health\""));
    assert!(shown.contains("\"value\": \"application/json\""));

    let again = scratch.fail(&["import", file.to_str().unwrap()]);
    assert!(err(&again).contains("already exists"), "{}", err(&again));
}

#[test]
fn a_collection_can_be_piped_in() {
    let scratch = Scratch::new();
    let text = out(&scratch.run_stdin(
        &["import", "-", "-c", "from-stdin", "--env", "stdin-env"],
        POSTMAN_COLLECTION,
    ));
    assert!(
        text.contains("imported 2 requests into `from-stdin`"),
        "{text}"
    );
    assert!(text.contains("created environment `stdin-env`"), "{text}");
    assert!(out(&scratch.ok(&["list"])).contains("from-stdin  2 requests"));
}

#[test]
fn a_file_that_is_not_a_collection_says_so() {
    let scratch = Scratch::new();
    let file = scratch.dir.join("bad.json");
    std::fs::write(&file, "{ not json").unwrap();
    let bad = scratch.run(&["import", file.to_str().unwrap()]).code(1);
    assert!(err(&bad).contains("not valid JSON"), "{}", err(&bad));

    std::fs::write(&file, r#"{"info": {"name": "empty"}}"#).unwrap();
    let empty = scratch.run(&["import", file.to_str().unwrap()]).code(1);
    assert!(
        err(&empty).contains("no requests in that file"),
        "{}",
        err(&empty)
    );
}

#[test]
fn jetbrains_http_workspace_lists_resolves_and_runs_requests() {
    let scratch = Scratch::new();
    let base_url = canned_server(OK_JSON.to_vec());

    // Create a multi-folder JetBrains .http workspace inside scratch.dir
    let users_dir = scratch.dir.join("users");
    let billing_dir = scratch.dir.join("api/billing");
    std::fs::create_dir_all(&users_dir).unwrap();
    std::fs::create_dir_all(&billing_dir).unwrap();

    std::fs::write(
        scratch.dir.join("http-client.env.json"),
        format!(
            r#"{{
  "dev": {{
    "host": "{base_url}",
    "token": "placeholder"
  }},
  "prod": {{
    "host": "https://prod.example.com"
  }}
}}"#
        ),
    )
    .unwrap();
    std::fs::write(
        scratch.dir.join("http-client.private.env.json"),
        r#"{"dev": {"token": "real-secret"}}"#,
    )
    .unwrap();
    std::fs::write(
        users_dir.join("users.http"),
        "\
@version = v1

### List users
GET {{host}}/{{version}}/users
  ?page=2
Authorization: Bearer {{token}}
Accept: application/json

> {%
  client.test(\"status 200\", function() {
    client.assert(response.status === 200);
  });
%}
",
    )
    .unwrap();
    std::fs::write(
        billing_dir.join("invoices.http"),
        "### List invoices\nGET {{host}}/invoices\n",
    )
    .unwrap();

    // Auto-detected because scratch.dir (cwd) contains .http files.
    let collections = out(&scratch.ok(&["list"]));
    assert!(
        collections.contains("api/billing  1 request, 1 file"),
        "{collections}"
    );
    assert!(
        collections.contains("users  1 request, 1 file"),
        "{collections}"
    );

    let users_list = out(&scratch.ok(&["list", "-c", "users"]));
    assert!(users_list.contains("List users"), "{users_list}");
    assert!(users_list.contains("[scripts]"), "{users_list}");

    let envs = out(&scratch.ok(&["env", "list"]));
    assert!(envs.contains("dev  2 variables, 1 private"), "{envs}");
    assert!(envs.contains("prod  1 variable"), "{envs}");

    let env_show = out(&scratch.ok(&["env", "show", "dev"]));
    assert!(env_show.contains("real-secret"), "{env_show}");

    let shown = out(&scratch.ok(&["show", "api/billing/List invoices"]));
    assert!(shown.contains("\"url\": \"{{host}}/invoices\""), "{shown}");

    // Dry-run resolves public + private env + @version + query continuation.
    let dry_assert = scratch.ok(&["run", "users/List users", "-e", "dev", "--dry-run"]);
    let dry = out(&dry_assert);
    assert!(
        dry.contains(&format!("GET {base_url}/v1/users?page=2")),
        "{dry}"
    );
    assert!(dry.contains("Authorization: Bearer real-secret"), "{dry}");
    assert!(
        err(&dry_assert).contains("note: skipped 1 script"),
        "{}",
        err(&dry_assert)
    );

    // Live send against the loopback server succeeds and logs to YAP_HOME history.
    let sent = out(&scratch.ok(&["run", "List users", "-e", "dev"]));
    assert!(sent.contains("200 OK"), "{sent}");
    assert!(sent.contains("\"ok\": true"), "{sent}");

    let hist = out(&scratch.ok(&["history"]));
    assert!(hist.contains("/v1/users?page=2"), "{hist}");

    // Write commands are explicitly rejected in .http workspaces for now.
    let write_err = scratch.fail(&["new", "tmp", "https://example.com"]);
    assert!(
        err(&write_err).contains("cannot create requests in `.http` workspace"),
        "{}",
        err(&write_err)
    );
}

#[test]
fn explicit_workspace_flag_works_from_outside_the_http_directory() {
    let scratch = Scratch::new();
    let ws_dir = std::env::temp_dir().join(format!("yap-ext-ws-{}", uuid::Uuid::new_v4()));
    let folder = ws_dir.join("smoke");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("ping.http"),
        "@host = https://smoke.test\n\n### Ping\nGET {{host}}/ping\n",
    )
    .unwrap();

    let listed = out(&scratch.ok(&["-w", ws_dir.to_str().unwrap(), "list"]));
    assert!(listed.contains("smoke  1 request, 1 file"), "{listed}");

    let dry = out(&scratch.ok(&[
        "-w",
        ws_dir.to_str().unwrap(),
        "run",
        "smoke/Ping",
        "--dry-run",
    ]));
    assert!(dry.contains("GET https://smoke.test/ping"), "{dry}");

    std::fs::remove_dir_all(&ws_dir).ok();
}

#[test]
fn large_json_streams_full_on_pipe_and_out_writes_exact_bytes() {
    let items = (0..3_000)
        .map(|i| format!(r#"{{"id":{i},"pad":"xxxxxxxxxx"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let body = format!(r#"{{"meta":{{"z":1,"a":2}},"items":[{items}],"next_cursor":"end"}}"#);
    assert!(body.len() >= 64 * 1024);

    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    )
    .into_bytes();

    let base = canned_server(response);
    let scratch = Scratch::new();
    let out_file = scratch.dir.join("full.json");

    let run = scratch.ok(&[
        "run",
        &format!("{base}/items"),
        "--out",
        out_file.to_str().unwrap(),
        "--no-history",
    ]);
    let stdout = out(&run);
    assert!(stdout.contains("200 OK"));
    let z_pos = stdout.find("\"z\": 1").expect("z key missing");
    let a_pos = stdout.find("\"a\": 2").expect("a key missing");
    assert!(z_pos < a_pos, "object keys must preserve wire order");
    assert!(stdout.contains("\"id\": 0"));
    assert!(stdout.contains("\"id\": 2999"));
    assert!(stdout.contains("\"next_cursor\": \"end\""));
    assert!(!stdout.contains("more items"));
    assert!(stdout.contains("\nwrote "), "streamed body must end with newline before wrote note");

    let written = std::fs::read_to_string(&out_file).unwrap();
    assert_eq!(written, body);
}

#[test]
fn no_args_starts_tui_by_default() {
    let scratch = Scratch::new();
    let res = scratch.run(&[]).code(1);
    assert!(
        err(&res).contains("`yap ui` needs a terminal on stdin and stdout"),
        "{}",
        err(&res)
    );
}

#[test]
fn opening_ui_does_not_save_settings_and_saved_dir_settings_stay_isolated() {
    let scratch = Scratch::new();
    let project_first = scratch.dir.join("projects").join("first");
    let http_dir = project_first.join("src").join("http");
    let other_dir = scratch.dir.join("some-other-dir");
    std::fs::create_dir_all(http_dir.join("users")).unwrap();
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::write(
        http_dir.join("users").join("crud.http"),
        "### List users\nGET https://api.test/users\n",
    )
    .unwrap();

    // Launching TUI on a non-TTY fails before running and must NOT save settings on open.
    let mut cmd = scratch.command();
    cmd.current_dir(&project_first)
        .args(["ui", "./src/http", "-e", "demo", "--theme", "norton"])
        .assert()
        .code(1);

    let store = yap::store::Store::at(&scratch.dir);
    assert_eq!(store.load_dir_settings(&project_first).unwrap(), None);

    // Once settings are saved for `projects/first` (as happens on TUI exit),
    // subsequent runs from `projects/first` without `-w` load `./src/http` directly
    // (so collection is `users`, not `src/http/users`).
    store
        .save_dir_settings(
            &project_first,
            &yap::store::DirSettings {
                workspace: Some(yap::store::normalize_dir_path(&http_dir)),
                folder: Some("users".into()),
                env: Some("demo".into()),
                theme: Some("norton".into()),
            },
        )
        .unwrap();

    let mut list_first = scratch.command();
    let out_first = out(&list_first
        .current_dir(&project_first)
        .args(["list"])
        .assert()
        .success());
    assert!(out_first.contains("users"), "{out_first}");
    assert!(!out_first.contains("src/http/users"), "{out_first}");

    // Running from `some-other-dir` without `-w` does NOT load `projects/first`'s collection.
    let mut list_other = scratch.command();
    let out_other = out(&list_other
        .current_dir(&other_dir)
        .args(["list"])
        .assert()
        .success());
    assert!(out_other.contains("no collections yet"), "{out_other}");
}

#[test]
fn environment_specific_proxy_variables_appear_in_dry_run_only_for_that_env() {
    let scratch = Scratch::new();
    scratch.ok(&["new", "ping", "{{base_url}}/ping"]);
    scratch.ok(&["env", "new", "direct"]);
    scratch.ok(&["env", "set", "direct", "base_url", "https://api.test"]);
    scratch.ok(&["env", "new", "corp"]);
    scratch.ok(&["env", "set", "corp", "base_url", "https://api.test"]);
    scratch.ok(&["env", "set", "corp", "http_proxy_host", "proxy.corp.local"]);
    scratch.ok(&["env", "set", "corp", "http_proxy_port", "8080"]);

    let corp_dry = out(&scratch.ok(&["run", "ping", "-e", "corp", "--dry-run"]));
    assert!(
        corp_dry.contains("proxy: http://proxy.corp.local:8080"),
        "{corp_dry}"
    );

    let direct_dry = out(&scratch.ok(&["run", "ping", "-e", "direct", "--dry-run"]));
    assert!(!direct_dry.contains("proxy:"), "{direct_dry}");
}

#[test]
fn debug_flag_dumps_request_response_and_proxy_to_cwd_log() {
    let scratch = Scratch::new();
    let server = canned_server(OK_JSON.to_vec());
    let url = format!("{server}/items?page=2");

    let run = scratch.ok(&[
        "--debug",
        "run",
        &url,
        "-m",
        "POST",
        "-H",
        "X-Debug-Test: yes",
        "-d",
        r#"{"name":"ada"}"#,
        "--body-lang",
        "json",
    ]);
    assert!(
        err(&run).contains("yap-debug.log"),
        "expected stderr to mention log path, got: {}",
        err(&run)
    );

    let log_path = scratch.dir.join("yap-debug.log");
    assert!(log_path.is_file(), "expected yap-debug.log in cwd");
    let log = std::fs::read_to_string(&log_path).unwrap();

    assert!(log.contains("yap debug session started at"), "{log}");
    assert!(log.contains("[#1] >>> REQUEST"), "{log}");
    assert!(log.contains("Method:           POST"), "{log}");
    assert!(log.contains(&format!("URL:              {url}")), "{log}");
    assert!(log.contains("Proxy:"), "{log}");
    assert!(log.contains("Proxy-Source:"), "{log}");
    assert!(log.contains("x-debug-test: yes"), "{log}");
    assert!(log.contains("content-type: application/json"), "{log}");
    assert!(log.contains(r#"{"name":"ada"}"#), "{log}");
    assert!(log.contains("[#1] <<< RESPONSE"), "{log}");
    assert!(log.contains("Status:           200 OK"), "{log}");
    assert!(log.contains("x-trace: t-1"), "{log}");
    assert!(log.contains(r#"{"ok": true}"#), "{log}");
}

#[test]
fn debug_flag_dumps_configured_proxy_and_connection_error() {
    let scratch = Scratch::new();

    // Reserve and close a local port so the proxy connection fails immediately.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = listener.local_addr().unwrap().port().to_string();
    drop(listener);

    scratch.ok(&["new", "blocked", "http://unreachable.example/check"]);
    scratch.ok(&["env", "new", "corp"]);
    scratch.ok(&["env", "set", "corp", "http_proxy_host", "127.0.0.1"]);
    scratch.ok(&["env", "set", "corp", "http_proxy_port", &dead_port]);

    let failed = scratch.fail(&["run", "blocked", "-e", "corp", "--timeout", "2000", "--debug"]);
    assert!(err(&failed).contains("yap-debug.log"), "{}", err(&failed));

    let log_path = scratch.dir.join("yap-debug.log");
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("[#1] >>> REQUEST"), "{log}");
    assert!(
        log.contains("URL:              http://unreachable.example/check"),
        "{log}"
    );
    assert!(
        log.contains(&format!("Proxy:            http://127.0.0.1:{dead_port}")),
        "{log}"
    );
    assert!(log.contains("yap environment"), "{log}");
    assert!(log.contains("[#1] !!! ERROR"), "{log}");
    assert!(log.contains("Stage:            send"), "{log}");
    assert!(log.contains("Cause-Chain:"), "{log}");
}

#[test]
fn dry_run_and_debug_log_bypass_proxy_for_localhost_even_with_env_proxy() {
    let scratch = Scratch::new();
    std::fs::write(
        scratch.dir.join("http-client.env.json"),
        r#"{
  "corp": {
    "http_proxy_host": "proxy.corp.local",
    "http_proxy_port": 8080
  }
}"#,
    )
    .unwrap();
    std::fs::write(
        scratch.dir.join("demo.http"),
        "### local\nGET http://api.localhost:3000/ping\n\n### remote\nGET https://localhost.example.com/ping\n",
    )
    .unwrap();

    let local_dry = scratch
        .command()
        .env("HTTP_PROXY", "http://env-proxy:9999")
        .env("HTTPS_PROXY", "http://env-proxy:9999")
        .env("ALL_PROXY", "http://env-proxy:9999")
        .args(["run", "local", "--env", "corp", "--dry-run", "--debug"])
        .assert()
        .success();
    let local_stdout = String::from_utf8_lossy(&local_dry.get_output().stdout);
    assert!(!local_stdout.contains("proxy:"), "{local_stdout}");

    let remote_dry = scratch
        .command()
        .env("HTTP_PROXY", "http://env-proxy:9999")
        .env("HTTPS_PROXY", "http://env-proxy:9999")
        .args(["run", "remote", "--env", "corp", "--dry-run", "--debug"])
        .assert()
        .success();
    let remote_stdout = String::from_utf8_lossy(&remote_dry.get_output().stdout);
    assert!(
        remote_stdout.contains("proxy: http://proxy.corp.local:8080"),
        "{remote_stdout}"
    );

    let log_text = std::fs::read_to_string(scratch.dir.join("yap-debug.log")).unwrap();
    assert!(
        log_text.contains("none (direct; localhost/loopback always bypasses proxy)"),
        "{log_text}"
    );
    assert!(
        log_text.contains("Proxy:            http://proxy.corp.local:8080"),
        "{log_text}"
    );
}
