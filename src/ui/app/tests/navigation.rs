use std::fs;

use super::*;
use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
use crate::workspace::Workspace;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn loads_every_request_from_every_collection() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.entry_count(), 3);
        assert_eq!(app.selected_count(), 2); // `demo` and `other` at root
        assert_eq!(app.selected_position(), 0);
        app.enter_dir("demo");
        assert!(app.selected_ref().unwrap().contains("list users"));
    }

    #[test]
    fn an_empty_store_is_a_valid_state() {
        let (app, _dir) = app_with(vec![], vec![]);
        assert_eq!(app.entry_count(), 0);
        assert!(app.selected_entry().is_none());
        assert!(app.rows().is_empty());
        // and it does not panic when asked to move or run
        app_handle(&mut { app }, KeyCode::Char('j'));
    }

    #[test]
    fn arrows_walk_the_list_and_stop_at_the_ends() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        // Index 0 is `..`, index 1 is `list users`, index 2 is `create user`.
        assert_eq!(app.selected_position(), 1);
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_position(), 2);
        for _ in 0..5 {
            app_handle(&mut app, KeyCode::Down);
        }
        assert_eq!(app.selected_position(), 2);
        for _ in 0..10 {
            app_handle(&mut app, KeyCode::Up);
        }
        assert_eq!(app.selected_position(), 0);
    }

    #[test]
    fn filtering_narrows_the_list_and_renumbers_the_selection() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('/'));
        for c in "health".chars() {
            app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
        }
        assert!(app.is_filtering());
        assert_eq!(app.filter(), "health");
        assert_eq!(app.selected_count(), 1);
        assert!(app.selected_ref().unwrap().contains("health"));

        // typing something impossible cannot leave a stale selection behind
        app_handle(&mut app, KeyCode::Backspace);
        app.handle_key(KeyCode::Char('z'), KeyModifiers::NONE);
        assert_eq!(app.selected_count(), 0);
        assert!(app.selected_entry().is_none());

        app_handle(&mut app, KeyCode::Esc); // clear
        assert_eq!(app.filter(), "");
        app_handle(&mut app, KeyCode::Esc); // leave filter mode
        assert!(!app.is_filtering());
        assert_eq!(app.selected_count(), 2); // root dirs: demo, other
    }

    #[test]
    fn rows_list_directories_at_root_and_parent_plus_requests_inside_dir() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        let rows = app.rows();
        assert_eq!(rows.len(), 2, "two directories at root");
        assert!(rows.iter().all(|r| r.kind == RowKind::Dir));
        assert_eq!(rows.iter().filter(|r| r.selected).count(), 1);

        // Enter `demo` directory -> `..` at top + 2 expanded selectable requests.
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.current_dir(), "demo");
        let rows = app.rows();
        assert_eq!(rows[0].kind, RowKind::ParentDir);
        assert_eq!(rows[0].label, "..");
        assert_eq!(rows.iter().filter(|r| r.kind == RowKind::Request).count(), 2);
        assert_eq!(app.selected_entry().unwrap().request.name, "list users");

        // Go back up via `..` or `Backspace`/`h`.
        app_handle(&mut app, KeyCode::Backspace);
        assert_eq!(app.current_dir(), "");
        assert!(app.selected_entry().is_none());
        assert_eq!(app.rows()[0].label, "demo");
        assert!(app.rows()[0].selected);
    }

    #[test]
    fn j_and_k_move_the_list_or_scroll_the_body_depending_on_focus() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1);
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Url);
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Request);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.selected_position(), 1, "must not move the list");
        assert_eq!(app.request_scroll(), 1);

        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Response);
        app_handle(&mut app, KeyCode::Char('j'));
        assert_eq!(app.scroll(), 1);
        app_handle(&mut app, KeyCode::Char('k'));
        assert_eq!(app.scroll(), 0, "never scrolls above the top");
    }

    #[test]
    fn request_and_response_tabs_switch_cleanly() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        assert_eq!(app.request_tab(), RequestTab::Headers);
        app_handle(&mut app, KeyCode::Char('2'));
        assert_eq!(app.request_tab(), RequestTab::Body);
        app_handle(&mut app, KeyCode::Char('3'));
        assert_eq!(app.request_tab(), RequestTab::Pre);
        app_handle(&mut app, KeyCode::Char('2'));
        assert_eq!(app.request_tab(), RequestTab::Body);
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.request_tab(), RequestTab::Resolved);
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.request_tab(), RequestTab::Body);

        assert_eq!(app.response_tab(), ResponseTab::Body);
        app_handle(&mut app, KeyCode::Char('H'));
        assert_eq!(app.response_tab(), ResponseTab::Headers);
    }

    #[test]
    fn environment_cycles_including_no_variables() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![
                ("dev", &[("base_url", "https://dev.test")]),
                ("prod", &[("base_url", "https://prod.test")]),
            ],
        );
        assert_eq!(app.env_name(), None);
        assert_eq!(app.variable_count(), 0);

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), Some("dev"));
        assert_eq!(app.variable_count(), 1);

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), Some("prod"));

        app_handle(&mut app, KeyCode::Char('e'));
        assert_eq!(app.env_name(), None, "cycles back to no variables");
    }

    #[test]
    fn environment_picker_modal_selects_and_toggles_secrets() {
        let root = std::env::temp_dir().join(format!("yap-ui-ws-env-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}, "prod": {"host": "https://prod.test"}}"#,
        )
        .unwrap();
        fs::write(
            root.join(PRIVATE_ENV_FILE),
            r#"{"dev": {"token": "s3cret"}}"#,
        )
        .unwrap();
        fs::write(
            root.join("users/users.http"),
            "### List users\nGET {{host}}/users\nAuthorization: Bearer {{token}}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("users");
        assert_eq!(app.env_name(), None);

        app_handle(&mut app, KeyCode::Char('E'));
        assert!(app.env_picker_open());
        // Cursor starts at 0 = (none); move down once to "dev".
        app_handle(&mut app, KeyCode::Down);
        assert!(!app.env_picker_reveal_secrets());
        app_handle(&mut app, KeyCode::Char('s'));
        assert!(app.env_picker_reveal_secrets());
        let preview = app.env_picker_preview();
        assert!(preview.iter().any(|e| e.key == "token" && e.secret));

        app_handle(&mut app, KeyCode::Enter);
        assert!(!app.env_picker_open());
        assert_eq!(app.env_name(), Some("dev"));
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://dev.test/users");
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "Authorization" && h.value == "Bearer s3cret")
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_prepared_view_shows_the_resolved_request_or_why_it_cannot_be_sent() {
        let (mut app, _dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('p'));
        assert_eq!(app.view(), RequestView::Prepared);
        // {{base_url}} has no value yet, so the prepared view reports the hole
        let error = app.prepared().unwrap().as_ref().unwrap_err();
        assert!(error.contains("base_url"), "{error}");

        // ... and picking an environment makes it resolvable
        app_handle(&mut app, KeyCode::Char('e'));
        // no environments stored: cycling says so instead of switching
        assert!(app.message().unwrap().contains("no environments"));

        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('e'));
        app_handle(&mut app, KeyCode::Char('p'));
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.url, "https://dev.test/users");
    }

