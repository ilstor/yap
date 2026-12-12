use std::fs;
use std::time::{Duration, Instant};

use super::*;
use super::super::types::AUTOSAVE_DELAY;
use crate::http_file::PUBLIC_ENV_FILE;
use crate::model::{BodyLang, Collection, RequestDef};
use crate::workspace::Workspace;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn method_url_headers_params_and_body_can_be_edited_and_saved_to_http_file() {
        let root = std::env::temp_dir().join(format!("yap-ui-edit-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}}"#,
        )
        .unwrap();
        let file_path = root.join("users/crud.http");
        fs::write(
            &file_path,
            "\
@api = v1

### Get user
GET {{host}}/{{api}}/users?role=admin
Accept: application/json

### Keep intact
DELETE {{host}}/{{api}}/users/9
",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("dev")).unwrap();
        app.enter_dir("users");
        assert!(!app.selected_is_dirty());

        // 1. Cycle method GET -> POST
        app_handle(&mut app, KeyCode::Char('m'));
        assert_eq!(app.selected_entry().unwrap().request.method, "POST");
        assert!(app.selected_is_dirty());

        // 2. Edit URL inline (`u`), append `/active`, confirm with Enter
        app_handle(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        // Replace existing URL by clearing or just appending — let's press Home & edit
        // Actually cursor is at end; let's test Esc cancel first, then real edit.
        app_handle(&mut app, KeyCode::Char('X'));
        app_handle(&mut app, KeyCode::Esc);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=admin"
        );

        app_handle(&mut app, KeyCode::Char('u'));
        type_text(&mut app, "&active=1");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=admin&active=1"
        );

        // 3. Headers tab: add a header (`a`), move cursor, edit (`i`), delete (`d`)
        app_handle(&mut app, KeyCode::Char('1'));
        app_handle(&mut app, KeyCode::Char('a'));
        type_text(&mut app, "X-Trace: abc");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 2);
        assert_eq!(app.header_cursor(), 1);

        // Edit selected header (`X-Trace: abc` -> `X-Trace: xyz`)
        app_handle(&mut app, KeyCode::Char('i'));
        for _ in 0..3 {
            app_handle(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "xyz");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.headers[1].value,
            "xyz"
        );

        // Add then delete a temporary header
        app_handle(&mut app, KeyCode::Char('a'));
        type_text(&mut app, "X-Temp: drop");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 3);
        app_handle(&mut app, KeyCode::Char('d'));
        assert_eq!(app.selected_entry().unwrap().request.headers.len(), 2);

        // 4. Query params live directly in the URL: edit `?role=admin&active=1` -> `?role=owner&active=1`
        app_handle(&mut app, KeyCode::Char('u'));
        for _ in 0..14 {
            app_handle(&mut app, KeyCode::Backspace);
        }
        type_text(&mut app, "owner&active=1");
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(
            app.selected_entry().unwrap().request.url,
            "{{host}}/{{api}}/users?role=owner&active=1"
        );
        assert!(app.selected_entry().unwrap().request.query.is_empty());

        // 5. Inline multi-line Body edit (`b`), Enter auto-indents after `{`, BackTab dedents, Esc commits
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        type_text(&mut app, "{");
        app_handle(&mut app, KeyCode::Enter);
        type_text(&mut app, "\"name\": \"Ada\"");
        app_handle(&mut app, KeyCode::Enter);
        app_handle(&mut app, KeyCode::BackTab);
        type_text(&mut app, "}");
        app_handle(&mut app, KeyCode::Esc);
        let body = app.selected_entry().unwrap().request.body.as_ref().unwrap();
        assert_eq!(body.lang, BodyLang::Json);
        assert_eq!(body.content, "{\n  \"name\": \"Ada\"\n}");

        // 6. Unsaved edits are immediately reflected in Resolved preview & run
        let prepared = app.prepared().unwrap().as_ref().unwrap();
        assert_eq!(prepared.method, reqwest::Method::POST);
        assert_eq!(
            prepared.url,
            "https://dev.test/v1/users?role=owner&active=1"
        );
        assert!(
            prepared
                .headers
                .iter()
                .any(|h| h.name == "X-Trace" && h.value == "xyz")
        );

        // 7. Save via Ctrl+S persists cleanly to .http file and clears dirty flag
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(!app.selected_is_dirty());
        assert!(app.message().unwrap().contains("saved to crud.http"));

        let on_disk = fs::read_to_string(&file_path).unwrap();
        assert!(on_disk.contains("@api = v1"), "{on_disk}");
        assert!(
            on_disk.contains("POST {{host}}/{{api}}/users?role=owner&active=1"),
            "{on_disk}"
        );
        assert!(on_disk.contains("X-Trace: xyz"), "{on_disk}");
        assert!(on_disk.contains("\"name\": \"Ada\""), "{on_disk}");
        assert!(on_disk.contains("### Keep intact"), "{on_disk}");
        assert!(
            on_disk.contains("DELETE {{host}}/{{api}}/users/9"),
            "{on_disk}"
        );

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn multiline_http_query_continuations_are_inlined_into_the_url() {
        let root = std::env::temp_dir().join(format!("yap-ui-qinline-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/list.http"),
            "### List\nGET https://api.test/users\n  ?limit=10\n  &sort=name\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("users");
        let req = &app.selected_entry().unwrap().request;
        assert_eq!(req.url, "https://api.test/users?limit=10&sort=name");
        assert!(req.query.is_empty());

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn external_editor_handoff_and_legacy_store_save_work() {
        let (mut app, dir) = app_with(collections(), vec![]);
        app.enter_dir("demo");
        // Select `create user`
        app_handle(&mut app, KeyCode::Char('j'));
        assert!(app.take_editor_request().is_none());

        app.handle_key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        let (content, ext) = app.take_editor_request().expect("editor request queued");
        assert_eq!(content, "");
        assert_eq!(ext, "json");
        assert!(app.take_editor_request().is_none());

        app.apply_edited_body("{\"hello\":\"world\"}\n".into());
        assert!(app.selected_is_dirty());
        let body = app.selected_entry().unwrap().request.body.as_ref().unwrap();
        assert_eq!(body.lang, BodyLang::Json);
        assert_eq!(body.content, "{\"hello\":\"world\"}");

        // Pressing `t` is a no-op: TUI inline bodies stay JSON-only.
        app_handle(&mut app, KeyCode::Char('t'));
        assert_eq!(
            app.selected_entry()
                .unwrap()
                .request
                .body
                .as_ref()
                .unwrap()
                .lang,
            BodyLang::Json
        );

        // Ctrl+S persists to the legacy Store as well
        app.handle_key(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert!(!app.selected_is_dirty());
        let reloaded = Store::at(&dir).load_collection("demo").unwrap();
        let saved = reloaded
            .requests
            .iter()
            .find(|r| r.name == "create user")
            .unwrap();
        assert_eq!(
            saved.body.as_ref().unwrap().content,
            "{\"hello\":\"world\"}"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn autosave_flushes_on_pane_switch_selection_change_and_idle_delay() {
        let dir = std::env::temp_dir().join(format!("yap-ui-autosave-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut collection = Collection::new("demo");
        collection
            .requests
            .push(RequestDef::new("first", "GET", "https://api.test/one"));
        collection
            .requests
            .push(RequestDef::new("second", "GET", "https://api.test/two"));
        store.save_collection(&collection).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");

        // 1. Cycle method on `first`, then switch panes (`Tab` -> Url -> Request) -> auto-saved!
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Url);
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].method, "POST");

        // 2. Typing in URL while focused via Tab edits it, and Tabbing out auto-saves!
        app_handle(&mut app, KeyCode::Char('1'));
        app_handle(&mut app, KeyCode::Tab);
        assert_eq!(app.focus(), Pane::Request);
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].url, "https://api.test/one1");

        // 3. Cycle method on `first` again, BackTab through Url to List and move to `second` -> auto-saved!
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app_handle(&mut app, KeyCode::BackTab);
        assert_eq!(app.focus(), Pane::Url);
        assert!(!app.selected_is_dirty());
        app_handle(&mut app, KeyCode::BackTab);
        assert_eq!(app.focus(), Pane::List);
        app_handle(&mut app, KeyCode::Char('j'));
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[0].method, "PUT");

        // 3. Edit `second` and simulate idle delay -> `maybe_autosave()` persists it.
        app_handle(&mut app, KeyCode::Char('m'));
        assert!(app.selected_is_dirty());
        app.last_edit_at = Some(Instant::now() - AUTOSAVE_DELAY - Duration::from_millis(10));
        app.maybe_autosave();
        assert!(!app.selected_is_dirty());
        let reloaded = store.load_collection("demo").unwrap();
        assert_eq!(reloaded.requests[1].method, "POST");

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_opens_body_editor_and_ctrl_enter_sends_from_any_pane() {
        let (mut app, _dir) = app_with(
            collections(),
            vec![("dev", &[("base_url", "https://dev.test")])],
        );
        app.enter_dir("demo");
        app_handle(&mut app, KeyCode::Char('e'));

        // Enter on a request in List jumps to URL pane and starts editing (does not send).
        app_handle(&mut app, KeyCode::Enter);
        assert_eq!(app.focus(), Pane::Url);
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        assert!(app.take_run_request().is_none());

        // Ctrl+Enter commits and sends even while editing URL.
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(app.take_run_request().is_some());

        // Ctrl+Enter works from Response pane too.
        app_handle(&mut app, KeyCode::Tab); // Request
        app_handle(&mut app, KeyCode::Tab); // Response
        assert_eq!(app.focus(), Pane::Response);
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_some());

        // Tab in Body edit mode indents (does NOT exit edit mode or switch panes); Esc applies & exits.
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        app_handle(&mut app, KeyCode::Tab);
        assert!(matches!(
            app.edit_mode(),
            EditMode::Body { editor, .. } if editor.text().starts_with("  ")
        ));
        assert_eq!(app.focus(), Pane::Request);
        app_handle(&mut app, KeyCode::Esc);
        assert!(matches!(app.edit_mode(), EditMode::None));
    }

    #[test]
    fn ctrl_d_duplicates_selected_script_and_ignores_dirs_and_parent() {
        let root = std::env::temp_dir().join(format!("yap-ui-dup-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/crud.http"),
            "### List users\nGET https://api.test/users\nAccept: application/json\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();

        // At root (folder `users/` selected): Ctrl+D does nothing.
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 1);

        // Inside `users/` on `..` (row 0): Ctrl+D does nothing.
        app.enter_dir("users");
        app_handle(&mut app, KeyCode::Up);
        assert!(app.selected_entry().is_none());
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 1);

        // On `List users` request: Ctrl+D duplicates it and selects the copy!
        app_handle(&mut app, KeyCode::Down);
        assert_eq!(app.selected_entry().unwrap().request.name, "List users");
        app.handle_key(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(app.entry_count(), 2);
        assert_eq!(
            app.selected_entry().unwrap().request.name,
            "List users (copy)"
        );
        let content = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(content.contains("### List users (copy)"), "{content}");

        // Del on `List users (copy)` removes only that script, leaving `List users` intact.
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);
        assert_eq!(app.selected_entry().unwrap().request.name, "List users");
        let content = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(!content.contains("List users (copy)"), "{content}");
        assert!(content.contains("### List users"), "{content}");

        // Del on `..` or on a folder at root does nothing.
        app_handle(&mut app, KeyCode::Up); // `..`
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);
        app_handle(&mut app, KeyCode::Enter); // back to root (`users/` selected)
        app_handle(&mut app, KeyCode::Delete);
        assert_eq!(app.entry_count(), 1);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn ctrl_r_sends_from_any_pane_and_stray_super_keys_do_not_leak() {
        let root = std::env::temp_dir().join(format!("yap-ui-ctrl-r-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("users")).unwrap();
        fs::write(
            root.join("users/crud.http"),
            "### List users\nGET https://api.test/users\n\n{\"ok\":true}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("users");

        // Ctrl+R sends from List pane.
        app.handle_key(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_some());

        // Ctrl+R commits and sends while editing URL, and stray SUPER keys do not type text.
        app_handle(&mut app, KeyCode::Char('u'));
        assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
        app.handle_key(KeyCode::Char('z'), KeyModifiers::SUPER);
        assert!(
            matches!(app.edit_mode(), EditMode::Url { value, .. } if value == "https://api.test/users")
        );
        app.handle_key(KeyCode::Char('R'), KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(app.take_run_request().is_some());

        // Ctrl+S (uppercase or lowercase) in Body edit mode commits and saves.
        app_handle(&mut app, KeyCode::Char('b'));
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        app.handle_key(KeyCode::Char('x'), KeyModifiers::SUPER);
        app.handle_key(KeyCode::Char('!'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('S'), KeyModifiers::CONTROL);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(!app.selected_is_dirty());
        let saved = fs::read_to_string(root.join("users/crud.http")).unwrap();
        assert!(saved.contains("{\"ok\":true}!"), "{saved}");
        assert!(!saved.contains('x'), "{saved}");

        // Ctrl+R does not send while a modal picker is open.
        app_handle(&mut app, KeyCode::Char('E'));
        app.handle_key(KeyCode::Char('r'), KeyModifiers::CONTROL);
        assert!(app.take_run_request().is_none());
        app_handle(&mut app, KeyCode::Esc);

        // Stray SUPER keys do not trigger bare-key actions or filter text.
        app.finish_request(ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "users/List users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            final_url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 5,
            size_bytes: 2,
            content_type: Some("text/plain".into()),
            headers: vec![],
            body_kind: crate::model::BodyKind::Text,
            body: "ok".into(),
        });
        app.handle_key(KeyCode::Char('c'), KeyModifiers::SUPER);
        assert!(!app.quit);
        assert!(app.response().is_some());

        app_handle(&mut app, KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('a'), KeyModifiers::SUPER);
        assert_eq!(app.filter(), "");
        app_handle(&mut app, KeyCode::Esc);

        fs::remove_dir_all(&root).ok();
    }

