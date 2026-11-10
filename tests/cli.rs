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

    fn run(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        let mut cmd = Command::cargo_bin("yap").unwrap();
        cmd.current_dir(&self.dir)
            .env("YAP_HOME", &self.dir)
            .env_remove("YAP_ENV")
            .env("NO_COLOR", "1")
            .args(std::iter::once("--no-color").chain(args.iter().copied()));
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
