use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::prelude::Color;

use super::super::super::app::{App, RequestTab, ResponseTab};
use super::{app, find_token_style, render};
use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
use crate::model::{BodyKind, ResponseRecord};
use crate::store::Store;
use crate::workspace::Workspace;

#[test]
fn empty_store_renders_guidance_instead_of_blanks() {
    let dir = std::env::temp_dir().join(format!("yap-ui-empty-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let app = App::load(&store, None).unwrap();
    let text = render(&app, 100, 24);
    assert!(text.contains("no request selected"), "{text}");
    assert!(text.contains("yap new"), "{text}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn lists_collection_headers_and_requests() {
    let (app, _dir) = app();
    let text = render(&app, 110, 26);
    assert!(text.contains("demo/"), "{text}");
    assert!(text.contains("list users"), "{text}");
    assert!(text.contains("GET"), "{text}");
    assert!(text.contains("https://api.test/users"), "{text}");
    assert!(text.contains("press Ctrl+Enter or Ctrl+R"), "{text}");
}

#[test]
fn postman_tabs_separate_url_headers_and_body() {
    let (mut app, _dir) = app();
    // Select `create user`
    app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);

    // Default tab (1 Headers): URL bar + headers table
    let headers_view = render(&app, 110, 28);
    assert!(headers_view.contains("POST"), "{headers_view}");
    assert!(
        headers_view.contains("{{base_url}}/users"),
        "{headers_view}"
    );
    assert!(headers_view.contains("Accept"), "{headers_view}");
    assert!(headers_view.contains("application/json"), "{headers_view}");

    // Tab 2 (Body): pretty-printed JSON body, separate from headers
    app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
    let body_view = render(&app, 110, 28);
    assert!(body_view.contains("\"name\": \"Ada\""), "{body_view}");
    assert!(body_view.contains("{{base_url}}/users"), "{body_view}");
}

#[test]
fn the_prepared_view_shows_resolved_urls_once_an_environment_is_chosen() {
    let (mut app, _dir) = app();
    for key in ['e', 'j', 'p'] {
        app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
    }
    let text = render(&app, 110, 30);
    assert!(text.contains("Env: dev"), "{text}");
    assert!(text.contains("https://dev.test/users"), "{text}");
    assert!(text.contains("Accept: application/json"), "{text}");
}

#[test]
fn workspace_tui_renders_folder_collections_and_env_picker_modal() {
    let root = std::env::temp_dir().join(format!("yap-ui-ws-render-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("users")).unwrap();
    std::fs::create_dir_all(root.join("billing")).unwrap();
    std::fs::write(
        root.join(PUBLIC_ENV_FILE),
        r#"{"dev": {"host": "https://dev.test"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join(PRIVATE_ENV_FILE),
        r#"{"dev": {"token": "super-secret"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("users/crud.http"),
        "### List users\nGET {{host}}/users?page=1\nAuthorization: Bearer {{token}}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("billing/invoices.http"),
        "### Invoices\nGET {{host}}/invoices\n",
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, Some("dev")).unwrap();

    let main_screen = render(&app, 110, 28);
    assert!(main_screen.contains("billing/"), "{main_screen}");
    assert!(main_screen.contains("users/"), "{main_screen}");
    assert!(main_screen.contains("Env: dev"), "{main_screen}");

    // Open Environment Switcher modal: private secret is masked by default.
    app.handle_key(KeyCode::Char('E'), KeyModifiers::NONE);
    let modal = render(&app, 110, 28);
    assert!(modal.contains("switch environment"), "{modal}");
    assert!(modal.contains("••••••••"), "{modal}");
    assert!(!modal.contains("super-secret"), "{modal}");

    // Press `s` to reveal private secrets.
    app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
    let revealed = render(&app, 110, 28);
    assert!(revealed.contains("super-secret"), "{revealed}");

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn a_response_is_rendered_with_its_status_and_body() {
    let (mut app, _dir) = app();
    app.start_request();
    app.finish_request(ResponseRecord {
        timestamp: "2024-01-01T00:00:00Z".into(),
        request_ref: "demo/list users".into(),
        method: "GET".into(),
        url: "https://api.test/users".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 42,
        size_bytes: 9,
        headers: vec![("x-trace".into(), "abc-123".into())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: "{\"ok\":1}".into(),
        final_url: "https://api.test/users".into(),
    });
    let text = render(&app, 110, 30);
    assert!(text.contains("200 OK"), "{text}");
    assert!(text.contains("42 ms"), "{text}");
    assert!(text.contains("\"ok\": 1"), "{text}"); // pretty-printed

    // Toggle response headers tab
    app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
    let hdrs = render(&app, 110, 30);
    assert!(hdrs.contains("x-trace"), "{hdrs}");
    assert!(hdrs.contains("abc-123"), "{hdrs}");
}

#[test]
fn a_pending_request_shows_a_spinner() {
    let (mut app, _dir) = app();
    app.start_request();
    let text = render(&app, 100, 24);
    assert!(text.contains("sending"), "{text}");
}

#[test]
fn editing_modes_and_dirty_markers_render_clearly() {
    let (mut app, dir) = app();
    // Cycle method -> marks dirty (`*` appears in list & URL bar)
    app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
    let dirty_view = render(&app, 110, 28);
    assert!(dirty_view.contains("list users *"), "{dirty_view}");
    assert!(dirty_view.contains("POST"), "{dirty_view}");

    // URL edit mode
    app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
    let url_edit = render(&app, 110, 28);
    assert!(url_edit.contains("[editing URL]"), "{url_edit}");
    assert!(url_edit.contains("EDIT"), "{url_edit}");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // Header add prompt
    app.handle_key(KeyCode::Char('1'), KeyModifiers::NONE);
    app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
    let kv_edit = render(&app, 110, 28);
    assert!(kv_edit.contains("add header (Name: Value):"), "{kv_edit}");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // Inline body editor
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let body_edit = render(&app, 110, 28);
    assert!(body_edit.contains("EDIT BODY"), "{body_edit}");
    assert!(body_edit.contains("1 │"), "{body_edit}");
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn invalid_and_unresolved_variables_are_highlighted_in_red() {
    let root = std::env::temp_dir().join(format!("yap-ui-var-hl-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::write(
        root.join(PUBLIC_ENV_FILE),
        r#"{"dev": {"host": "https://dev.test"}}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("api/check.http"),
        concat!(
            "@file_var = ok\n\n",
            "### Check vars\n",
            "POST {{host}}/{{missing_path}}?a={{file_var}}&b={{bad_param}}\n",
            "X-Valid: {{$uuid}}\n",
            "X-Invalid: {{$bogus}}\n",
            "X-Malformed: {{bad name}}\n\n",
            "{\"ok\": \"{{host}}\", \"err\": \"{{missing_body}}\"}\n",
        ),
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, None).unwrap();
    app.enter_dir("api");

    // With no environment selected: `{{host}}` and `{{missing_path}}` are red-highlighted.
    assert_eq!(
        find_token_style(&app, 140, 28, "{{host}}"),
        Some((Color::White, Color::Red))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{missing_path}}"),
        Some((Color::White, Color::Red))
    );
    // Valid dynamic `{{$uuid}}` is yellow; unknown `{{$bogus}}` and malformed `{{bad name}}` are red.
    assert_eq!(
        find_token_style(&app, 140, 28, "{{$uuid}}"),
        Some((Color::Yellow, Color::Reset))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{$bogus}}"),
        Some((Color::White, Color::Red))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{bad name}}"),
        Some((Color::White, Color::Red))
    );

    // Select `dev` env: `{{host}}` turns yellow while `{{missing_path}}` stays red.
    app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
    assert_eq!(app.env_name(), Some("dev"));
    assert_eq!(
        find_token_style(&app, 140, 28, "{{host}}"),
        Some((Color::Yellow, Color::Reset))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{missing_path}}"),
        Some((Color::White, Color::Red))
    );

    // Query params in URL bar: file-level `@file_var` is yellow, missing `{{bad_param}}` is red.
    assert_eq!(
        find_token_style(&app, 140, 28, "{{file_var}}"),
        Some((Color::Yellow, Color::Reset))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{bad_param}}"),
        Some((Color::White, Color::Red))
    );

    // Body tab (2): `{{host}}` is yellow, `{{missing_body}}` is red.
    app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
    assert_eq!(
        find_token_style(&app, 140, 28, "{{missing_body}}"),
        Some((Color::White, Color::Red))
    );

    // Inline URL editing also highlights unresolved variables live.
    app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(
        find_token_style(&app, 140, 28, "{{missing_path}}"),
        Some((Color::White, Color::Red))
    );
    assert_eq!(
        find_token_style(&app, 140, 28, "{{host}}"),
        Some((Color::Yellow, Color::Reset))
    );
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn shared_file_vars_current_file_wins_and_pre_post_global_tests_tabs_render() {
    let root = std::env::temp_dir().join(format!("yap-ui-js-tabs-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::write(
        root.join("a/one.http"),
        "@shared = from-a\n@collide = from-a\n\n### One\nGET https://api.test/one\n",
    )
    .unwrap();
    std::fs::write(
        root.join("b/two.http"),
        "@collide = from-b\n\n< {%\n    client.global.set('boot', 'yes');\n%}\n\n### Two\nGET https://api.test/{{shared}}/{{collide}}\n\n> {%\n    client.test('ok', () => client.assert(response.status === 200));\n%}\n",
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, None).unwrap();
    app.enter_dir("b");

    // Shared @var from a/one.http is visible, and b/two.http's @collide wins!
    let env = app.effective_env();
    assert_eq!(env.get("shared"), Some("from-a"));
    assert_eq!(env.get("collide"), Some("from-b"));

    // 3 Pre, 4 Post, 5 Global tabs render their content cleanly on a 140+ col terminal.
    app.handle_key(KeyCode::Char('4'), KeyModifiers::NONE);
    assert_eq!(app.request_tab(), RequestTab::Post);
    let post_text = render(&app, 150, 28);
    assert!(post_text.contains("3 Pre"), "{post_text}");
    assert!(post_text.contains("4 Post •"), "{post_text}");
    assert!(post_text.contains("5 Global •"), "{post_text}");
    assert!(post_text.contains("6 Resolved"), "{post_text}");
    assert!(post_text.contains("client.test('ok'"), "{post_text}");

    app.handle_key(KeyCode::Char('5'), KeyModifiers::NONE);
    assert_eq!(app.request_tab(), RequestTab::Global);
    let global_text = render(&app, 150, 28);
    assert!(global_text.contains("@collide"), "{global_text}");
    assert!(
        global_text.contains("client.global.set('boot', 'yes')"),
        "{global_text}"
    );

    // Simulate script execution outcome and inspect Response `Tests` tab.
    let mut outcome = crate::script::ScriptOutcome::default();
    outcome.globals.insert("auth_token".into(), "tok_123".into());
    outcome.tests.push(crate::script::TestResult {
        name: "ok".into(),
        passed: true,
        message: None,
    });
    outcome.logs.push("hello from js".into());
    app.finish_request_with_script(
        ResponseRecord {
            timestamp: "2026-01-01T00:00:00Z".into(),
            request_ref: "b/Two".into(),
            method: "GET".into(),
            url: "https://api.test/from-a/from-b".into(),
            final_url: "https://api.test/from-a/from-b".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 10,
            size_bytes: 2,
            content_type: Some("application/json".into()),
            headers: vec![],
            body_kind: BodyKind::Text,
            body: "{}".into(),
        },
        outcome,
    );
    assert_eq!(app.effective_env().get("auth_token"), Some("tok_123"));

    // Switch Response tab to Tests (H twice: Body -> Headers -> Tests).
    app.handle_key(KeyCode::Char('H'), KeyModifiers::SHIFT);
    app.handle_key(KeyCode::Char('H'), KeyModifiers::SHIFT);
    assert_eq!(app.response_tab(), ResponseTab::Tests);
    let resp_text = render(&app, 150, 28);
    assert!(resp_text.contains("Tests (1/1)"), "{resp_text}");
    assert!(resp_text.contains("✓ ok"), "{resp_text}");
    assert!(resp_text.contains("hello from js"), "{resp_text}");

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn resolved_tab_displays_environment_specific_proxy() {
    let root = std::env::temp_dir().join(format!("yap-ui-proxy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::write(
        root.join("http-client.env.json"),
        r#"{
  "direct": {
    "base_url": "https://api.test"
  },
  "corp": {
    "base_url": "https://api.test",
    "http_proxy_host": "proxy.corp.local",
    "http_proxy_port": 8080
  }
}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("api/health.http"),
        "### Health\nGET {{base_url}}/health\n\n### Local\nGET http://127.0.0.1:8080/health\n",
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, Some("corp")).unwrap();
    app.enter_dir("api");
    app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);

    let corp_text = render(&app, 120, 24);
    assert!(
        corp_text.contains("proxy: http://proxy.corp.local:8080"),
        "{corp_text}"
    );

    // Localhost/loopback requests in the same `corp` environment bypass the proxy.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    let local_corp_text = render(&app, 120, 24);
    assert!(!local_corp_text.contains("proxy.corp.local"), "{local_corp_text}");
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);

    // Switch to `direct` environment: proxy disappears.
    app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
    let direct_text = render(&app, 120, 24);
    assert!(!direct_text.contains("proxy.corp.local"), "{direct_text}");

    std::fs::remove_dir_all(&root).ok();
}
