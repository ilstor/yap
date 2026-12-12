use std::collections::HashSet;
use std::fs;

use super::*;
use crate::fmt;
use crate::model::ResponseRecord;
use crate::script::ScriptOutcome;
use crate::store::{DirSettings, normalize_dir_path};
use crate::workspace::Workspace;
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

    #[test]
    fn running_prepares_the_selected_request_and_clears_the_flag() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('e'));
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        let (prepared, source) = app.take_run_request().expect("a request to send");
        assert_eq!(prepared.url, "https://dev.test/users");
        assert!(source.contains("demo/list users"));
        assert!(app.take_run_request().is_none(), "one run per keypress");

        // a request that cannot be resolved reports the reason instead of running
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_none());
        assert!(app.message().unwrap().contains("base_url"));
    }

    #[test]
    fn responses_are_kept_and_big_bodies_are_windowed() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 12,
            size_bytes: (BODY_VIEW_CAP * 3) as u64,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: "x".repeat(BODY_VIEW_CAP * 3),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        assert!(app.pending());
        app.advance_spinner();
        app.finish_request(record);
        assert!(!app.pending());
        let stored = app.response().unwrap();
        assert!(stored.body.len() <= BODY_VIEW_CAP);
        assert!(app.message().unwrap().contains("use `yap run"));

        app_handle(&mut app, KeyCode::Char('c'));
        assert!(app.response().is_none());
        assert!(app.response_tree().is_none());
    }

    #[test]
    fn large_json_response_over_body_view_cap_is_cached_and_collapse_note_survives_scripts() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let item = r#"{"id":1,"name":"alice","payload":"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"},"#;
        let count = (BODY_VIEW_CAP / item.len()) + 600;
        let mut body = String::from("{\"items\":[");
        for _ in 0..count {
            body.push_str(item);
        }
        body.push_str("{\"id\":999}],\"next\":\"tail\"}");
        assert!(body.len() > BODY_VIEW_CAP);

        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 12,
            size_bytes: body.len() as u64,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body,
            final_url: "https://api.test/users".into(),
        };

        let mut outcome = ScriptOutcome::default();
        outcome.tests.push(crate::script::TestResult {
            name: "ok".into(),
            passed: true,
            message: None,
        });

        app.start_request();
        app.finish_request_with_script(record, outcome);

        let tree = app
            .response_tree()
            .expect("JSON body should produce a collapsible tree");
        let rows = fmt::flatten_json(tree, &HashSet::new());
        let joined: String = rows
            .iter()
            .map(|r| {
                r.segs
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("more items"));
        assert!(joined.contains("\"next\": \"tail\""));

        let msg = app.message().expect("note should be set");
        assert!(msg.contains("collapsed"), "{msg}");
        assert!(msg.contains("tests: 1/1 passed"), "{msg}");
    }
    #[test]
    fn clicking_the_gutter_folds_and_unfolds_a_json_section() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 3,
            size_bytes: 30,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: r#"{"meta":{"page":1},"items":[1,2,3]}"#.into(),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        app.finish_request(record);

        let tree = app.response_tree().expect("JSON body should be cached");
        // Content rows: 0 "{", 1 "meta": {, 2 "page": 1, 3 "},", 4 "items": [ …
        let rows = fmt::flatten_json(tree, &HashSet::new());
        assert_eq!(rows.len(), 10);

        // Simulate the frame's hit map: the "items" header sits at content row 4.
        let area = Rect { x: 0, y: 0, width: 40, height: 12 };
        let mut hit = HitMap {
            response_area: area,
            ..Default::default()
        };
        hit.response_collapsible.push(CollapsibleHit {
            start: 4,
            height: 1,
            path: vec![1],
        });

        let click = |row: u16| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 1, // the gutter column (area.x + 1)
            row,
            modifiers: KeyModifiers::NONE,
        };
        // Content row = scroll(0) + (5 - border 1) = 4 → the "items" header.
        app.handle_mouse(click(5), &hit);
        assert!(app.collapsed_json().contains(&vec![1usize]));
        let folded = fmt::flatten_json(app.response_tree().unwrap(), app.collapsed_json());
        assert_eq!(folded.len(), 6);

        // Clicking the gutter again unfolds it.
        app.handle_mouse(click(5), &hit);
        assert!(app.collapsed_json().is_empty());
    }

    #[test]
    fn gutter_clicks_outside_the_marker_column_do_not_fold() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let record = ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 3,
            size_bytes: 30,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: r#"{"items":[1,2,3]}"#.into(),
            final_url: "https://api.test/users".into(),
        };
        app.start_request();
        app.finish_request(record);

        let area = Rect { x: 0, y: 0, width: 40, height: 12 };
        let mut hit = HitMap {
            response_area: area,
            ..Default::default()
        };
        hit.response_collapsible.push(CollapsibleHit {
            start: 1,
            height: 1,
            path: vec![0],
        });
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10, // past the 2-column gutter
            row: 2,
            modifiers: KeyModifiers::NONE,
        };
        app.handle_mouse(click, &hit);
        assert!(app.collapsed_json().is_empty());
    }

    #[test]
    fn a_failed_request_leaves_a_message_not_a_panic() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.start_request();
        app.fail_request("request failed: connection refused");
        assert!(!app.pending());
        assert_eq!(app.message(), Some("request failed: connection refused"));
    }

    #[test]
    fn q_quits_and_help_is_a_toggle() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert!(!app.show_help());
        app_handle(&mut app, KeyCode::Char('?'));
        assert!(app.show_help());
        app_handle(&mut app, KeyCode::Char('q'));
        assert!(app.quit);
    }


    #[test]
    fn dir_settings_captures_workspace_folder_env_and_confirmed_theme() {
        let root = std::env::temp_dir().join(format!("yap-app-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("api/v1")).unwrap();
        fs::write(
            root.join("http-client.env.json"),
            r#"{"dev":{"host":"https://dev.test"},"prod":{"host":"https://prod.test"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("api/v1/users.http"),
            "### List users\nGET {{host}}/users\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("dev")).unwrap();
        assert!(app.has_dir(""));
        assert!(app.has_dir("api"));
        assert!(app.has_dir("api/v1"));
        assert!(!app.has_dir("missing"));

        app.enter_dir("api/v1");
        app.set_theme(Theme::Dracula);
        assert_eq!(
            app.dir_settings(),
            DirSettings {
                workspace: Some(normalize_dir_path(&root)),
                folder: Some("api/v1".into()),
                env: Some("dev".into()),
                theme: Some("dracula".into()),
            }
        );

        // Previewing another theme in the picker without confirming does not overwrite the saved theme on `q` quit,
        // and Ctrl+C never quits.
        app.open_theme_picker();
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!app.quit);
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.quit);
        assert_eq!(app.dir_settings().theme.as_deref(), Some("dracula"));

        // Navigating back to root clears `folder`.
        app.go_up_dir();
        assert_eq!(app.dir_settings().folder.as_deref(), Some("api"));
        app.go_up_dir();
        assert_eq!(app.dir_settings().folder, None);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn workspace_env_keeps_proxy_and_encodes_jetbrains_basic_auth() {
        let root = std::env::temp_dir().join(format!("yap-app-proxy-auth-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("api")).unwrap();
        fs::write(
            root.join("http-client.env.json"),
            r#"{
  "$shared": {
    "http_proxy_host": "proxy.corp.local",
    "http_proxy_port": 8080
  }
}"#,
        )
        .unwrap();
        fs::write(
            root.join("http-client.private.env.json"),
            r#"{
  "prod": {
    "host": "https://api.prod.test",
    "username": "user",
    "password": "pass"
  }
}"#,
        )
        .unwrap();
        // Sibling file with empty @http_proxy_host should not clobber active env proxy.
        fs::write(
            root.join("api/other.http"),
            "@http_proxy_host = \n### Other\nGET {{host}}/other\n",
        )
        .unwrap();
        fs::write(
            root.join("api/secure.http"),
            "@base = {{host}}/v1\n### Secure\nGET {{base}}/secret\nAuthorization: Basic {{username}} {{password}}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("prod")).unwrap();
        app.enter_dir("api");
        // Move to `Secure` request (after `Other`).
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_entry().unwrap().request.name, "Secure");

        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://api.prod.test/v1/secret");
        assert_eq!(
            prepared.proxy.as_deref(),
            Some("http://proxy.corp.local:8080")
        );
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Basic dXNlcjpwYXNz"),
            "expected encoded Basic header, got: {:?}",
            prepared.headers
        );

        fs::remove_dir_all(&root).ok();
    }

