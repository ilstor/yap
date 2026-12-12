use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::super::super::app::{EditMode, Pane, RequestTab, ResponseTab};
use super::{app, mouse_click, mouse_scroll, render_with_hit};
use crate::model::{BodyKind, ResponseRecord};

#[test]
fn mouse_interactions_focus_panes_select_items_switch_tabs_and_trigger_actions() {
    let (mut app, dir) = app();
    let (_, hit) = render_with_hit(&app, 110, 28);

    // 1. Clicking panes changes pane focus directly.
    assert_eq!(app.focus(), Pane::List);
    app.handle_mouse(
        mouse_click(hit.request_inner.x + 1, hit.request_inner.y + 1),
        &hit,
    );
    assert_eq!(app.focus(), Pane::Request);

    app.handle_mouse(
        mouse_click(hit.response_area.x + 2, hit.response_area.y + 2),
        &hit,
    );
    assert_eq!(app.focus(), Pane::Response);

    // 2. Clicking the second request in the sidebar focuses List and selects `create user`.
    // Row 0 = `demo/` folder header, Row 1 = `list users`, Row 2 = `create user`.
    app.handle_mouse(
        mouse_click(hit.list_inner.x + 2, hit.list_inner.y + 2),
        &hit,
    );
    assert_eq!(app.focus(), Pane::List);
    assert_eq!(app.selected_entry().unwrap().request.name, "create user");

    // Clicking the folder header collapses it; clicking again expands it.
    app.handle_mouse(mouse_click(hit.list_inner.x + 2, hit.list_inner.y), &hit);
    assert!(app.selected_entry().is_none());
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(mouse_click(hit.list_inner.x + 2, hit.list_inner.y), &hit);
    assert_eq!(app.selected_entry().unwrap().request.name, "list users");

    // Select `create user` again (which has 1 header: Accept: application/json).
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit.list_inner.x + 2, hit.list_inner.y + 2),
        &hit,
    );
    assert_eq!(app.selected_entry().unwrap().request.name, "create user");

    // 3. Clicking Request tabs switches tabs and focuses Request pane.
    let (_, hit) = render_with_hit(&app, 110, 28);
    let body_tab = hit
        .request_tabs
        .iter()
        .find(|(_, tab)| *tab == RequestTab::Body)
        .unwrap()
        .0;
    app.handle_mouse(mouse_click(body_tab.x + 1, body_tab.y), &hit);
    assert_eq!(app.focus(), Pane::Request);
    assert_eq!(app.request_tab(), RequestTab::Body);

    // Switch back to Headers tab via click, then click the first header row to edit it.
    let (_, hit) = render_with_hit(&app, 110, 28);
    let headers_tab = hit
        .request_tabs
        .iter()
        .find(|(_, tab)| *tab == RequestTab::Headers)
        .unwrap()
        .0;
    app.handle_mouse(mouse_click(headers_tab.x + 1, headers_tab.y), &hit);
    assert_eq!(app.request_tab(), RequestTab::Headers);

    let (_, hit) = render_with_hit(&app, 110, 28);
    // Request pane is already focused and header_cursor is 0 -> click row 0 starts KV edit.
    app.handle_mouse(
        mouse_click(hit.request_inner.x + 2, hit.request_inner.y),
        &hit,
    );
    assert!(matches!(app.edit_mode(), EditMode::Kv { .. }));

    // Clicking outside cancels KV edit and switches focus to Response pane.
    app.handle_mouse(
        mouse_click(hit.response_area.x + 2, hit.response_area.y + 2),
        &hit,
    );
    assert!(!app.is_editing());
    assert_eq!(app.focus(), Pane::Response);

    // 4. Clicking Method badge opens the method picker; clicking URL opens URL editor.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit.method_badge.x + 1, hit.method_badge.y),
        &hit,
    );
    assert!(app.method_picker_open());
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.method_picker_open());
    assert_eq!(app.selected_entry().unwrap().request.method, "PUT");

    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(
            hit.method_badge.x + hit.method_badge.width + 3,
            hit.method_badge.y,
        ),
        &hit,
    );
    assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // 5. Clicking top-bar Env badge opens picker; clicking `dev` highlights, second click applies.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(mouse_click(hit.env_badge.x + 1, hit.env_badge.y), &hit);
    assert!(app.env_picker_open());

    let (_, hit) = render_with_hit(&app, 110, 28);
    let modal = hit.env_modal.as_ref().unwrap();
    // Row 0 = (none), Row 1 = dev
    app.handle_mouse(
        mouse_click(modal.envs_inner.x + 1, modal.envs_inner.y + 1),
        &hit,
    );
    assert!(app.env_picker_open());
    assert_eq!(app.env_picker_cursor(), 1);
    app.handle_mouse(
        mouse_click(modal.envs_inner.x + 1, modal.envs_inner.y + 1),
        &hit,
    );
    assert!(!app.env_picker_open());
    assert_eq!(app.env_name(), Some("dev"));

    // 6. Clicking `[ Send ▸ ]` button queues a run request.
    let (_, hit) = render_with_hit(&app, 110, 28);
    assert!(hit.send_button.width > 0);
    app.handle_mouse(mouse_click(hit.send_button.x + 1, hit.send_button.y), &hit);
    assert!(app.take_run_request().is_some());

    // 7. Clicking Response Headers tab switches response tab.
    app.finish_request(ResponseRecord {
        timestamp: "2024-01-01T00:00:00Z".into(),
        request_ref: "demo/create user".into(),
        method: "PUT".into(),
        url: "https://dev.test/users".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 10,
        size_bytes: 2,
        headers: vec![("x-test".into(), "1".into())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: (1..=30)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n"),
        final_url: "https://dev.test/users".into(),
    });
    let (_, hit) = render_with_hit(&app, 110, 28);
    let resp_hdr_tab = hit
        .response_tabs
        .iter()
        .find(|(_, tab)| *tab == ResponseTab::Headers)
        .unwrap()
        .0;
    let resp_body_tab = hit
        .response_tabs
        .iter()
        .find(|(_, tab)| *tab == ResponseTab::Body)
        .unwrap()
        .0;
    app.handle_mouse(mouse_click(resp_hdr_tab.x + 1, resp_hdr_tab.y), &hit);
    assert_eq!(app.response_tab(), ResponseTab::Headers);
    app.handle_mouse(mouse_click(resp_body_tab.x + 1, resp_body_tab.y), &hit);
    assert_eq!(app.response_tab(), ResponseTab::Body);
    let (_, hit) = render_with_hit(&app, 110, 28);

    // 8. Scroll wheel scrolls Response pane and navigates List under cursor.
    app.handle_mouse(
        mouse_scroll(hit.response_area.x + 2, hit.response_area.y + 2, true),
        &hit,
    );
    assert_eq!(app.scroll(), 3);
    app.handle_mouse(
        mouse_scroll(hit.list_area.x + 2, hit.list_area.y + 2, false),
        &hit,
    );
    assert_eq!(app.selected_entry().unwrap().request.name, "list users");

    // 9. `M` toggles mouse capture flag.
    assert!(app.mouse_capture());
    app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
    assert!(!app.mouse_capture());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn wrapped_json_gutter_clicks_fold_containers_and_border_clicks_are_ignored() {
    let (mut app, dir) = app();
    let body = r#"{"note":"alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega one two three four","items":{"id":7,"tags":["a","b"]}}"#;
    app.start_request();
    app.finish_request(ResponseRecord {
        timestamp: "2024-01-01T00:00:00Z".into(),
        request_ref: "demo/list users".into(),
        method: "GET".into(),
        url: "https://api.test/users".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 4,
        size_bytes: body.len() as u64,
        headers: vec![("content-type".into(), "application/json".into())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: body.into(),
        final_url: "https://api.test/v2/users".into(),
    });

    // The redirect banner plus the word-wrapped `note` string push the
    // `items` container gutter well below the first content rows, so the
    // recorded hit `start` reflects real wrapped line heights.
    let (text, hit) = render_with_hit(&app, 110, 28);
    assert!(text.contains("redirected to"), "{text}");
    let items = hit
        .response_collapsible
        .iter()
        .find(|entry| entry.path == vec![1])
        .expect("`items` container should have a gutter hit");
    assert!(
        items.start > 3,
        "wrapped rows should push the gutter down: {}",
        items.start
    );

    // Click the ▾ gutter on the wrapped `items` header: it folds to a summary.
    app.handle_mouse(
        mouse_click(hit.response_area.x + 1, hit.response_area.y + 1 + items.start as u16),
        &hit,
    );
    let (folded_text, _) = render_with_hit(&app, 110, 28);
    assert!(folded_text.contains("\"items\": { 2 keys }"), "{folded_text}");
    assert!(folded_text.contains("▸"), "{folded_text}");
    assert!(!folded_text.contains("\"tags\""), "{folded_text}");

    // Clicking the gutter again unfolds it.
    let (_, hit) = render_with_hit(&app, 110, 28);
    let items = hit
        .response_collapsible
        .iter()
        .find(|entry| entry.path == vec![1])
        .expect("`items` container should have a gutter hit");
    app.handle_mouse(
        mouse_click(hit.response_area.x + 1, hit.response_area.y + 1 + items.start as u16),
        &hit,
    );
    assert!(app.collapsed_json().is_empty());

    // A click on the bottom border row of the response area is ignored even
    // though its content row overlaps a collapsible hit — this height puts
    // that row exactly on the `items` header.
    let (_, hit) = render_with_hit(&app, 110, 21);
    let bottom_content_row = hit.response_area.height as usize - 2;
    assert!(
        hit.response_collapsible.iter().any(|entry| {
            entry.start <= bottom_content_row
                && bottom_content_row < entry.start + entry.height
        }),
        "bottom border row {bottom_content_row} should overlap a collapsible hit to prove the guard"
    );
    app.handle_mouse(
        mouse_click(
            hit.response_area.x + 1,
            hit.response_area.y + hit.response_area.height - 1,
        ),
        &hit,
    );
    assert!(app.collapsed_json().is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mouse_polish_save_button_editor_cursors_empty_states_and_modal_buttons() {
    let (mut app, dir) = app();

    // 1. Dirty request shows clickable `[ Save ]` button; clicking saves and clears dirty state.
    let (_, hit_clean) = render_with_hit(&app, 110, 28);
    assert_eq!(hit_clean.save_button.width, 0);

    app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
    assert!(app.selected_is_dirty());
    let (dirty_text, hit_dirty) = render_with_hit(&app, 110, 28);
    assert!(dirty_text.contains(" Save "), "{dirty_text}");
    assert!(hit_dirty.save_button.width > 0);

    app.handle_mouse(
        mouse_click(hit_dirty.save_button.x + 1, hit_dirty.save_button.y),
        &hit_dirty,
    );
    assert!(!app.selected_is_dirty());
    let (_, hit_saved) = render_with_hit(&app, 110, 28);
    assert_eq!(hit_saved.save_button.width, 0);

    // 2. Clicking URL bar opens URL editor and positions cursor at clicked column;
    //    clicking again inside URL editor repositions the cursor.
    app.handle_mouse(
        mouse_click(hit_saved.url_edit_text.x + 5, hit_saved.url_edit_text.y),
        &hit_saved,
    );
    assert!(matches!(app.edit_mode(), EditMode::Url { cursor: 5, .. }));
    let (_, hit_url_edit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(
            hit_url_edit.url_edit_text.x + 2,
            hit_url_edit.url_edit_text.y,
        ),
        &hit_url_edit,
    );
    assert!(matches!(app.edit_mode(), EditMode::Url { cursor: 2, .. }));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // 3. Clicking empty-state prompts in Headers and Body opens inline add/edit.
    // `list users` has no headers and no body.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit.request_inner.x + 2, hit.request_inner.y),
        &hit,
    );
    assert!(matches!(app.edit_mode(), EditMode::Kv { row: None, .. }));
    // Type into KV prompt, then click inside KV text to reposition cursor.
    for ch in "X-Test: 1".chars() {
        app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let (_, hit_kv) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit_kv.kv_edit_text.x + 3, hit_kv.kv_edit_text.y),
        &hit_kv,
    );
    assert!(matches!(app.edit_mode(), EditMode::Kv { cursor: 3, .. }));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // Switch to `create user` (has JSON body), switch to Body tab, click once while
    // focused on Request pane to open inline body editor, then click to position cursor.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit.list_inner.x + 2, hit.list_inner.y + 2),
        &hit,
    );
    assert_eq!(app.selected_entry().unwrap().request.name, "create user");
    let (_, hit) = render_with_hit(&app, 110, 28);
    let body_tab = hit
        .request_tabs
        .iter()
        .find(|(_, tab)| *tab == RequestTab::Body)
        .unwrap()
        .0;
    app.handle_mouse(mouse_click(body_tab.x + 1, body_tab.y), &hit);
    assert_eq!(app.focus(), Pane::Request);
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(hit.request_inner.x + 2, hit.request_inner.y),
        &hit,
    );
    assert!(matches!(app.edit_mode(), EditMode::Body { .. }));

    // Insert a second line, then click line 1 column 2 (accounting for 6-col gutter).
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    for ch in "hello".chars() {
        app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let (_, hit_body) = render_with_hit(&app, 110, 28);
    app.handle_mouse(
        mouse_click(
            hit_body.body_editor_inner.x + 6 + 2,
            hit_body.body_editor_inner.y + 1,
        ),
        &hit_body,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == 1 && editor.col() == 2
    ));
    // Scroll wheel inside body editor moves cursor up to row 0.
    app.handle_mouse(
        mouse_scroll(
            hit_body.body_editor_inner.x + 2,
            hit_body.body_editor_inner.y,
            false,
        ),
        &hit_body,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == 0
    ));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // 4. Environment Switcher modal footer buttons: secrets toggle, Apply, and Close.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(mouse_click(hit.env_badge.x + 1, hit.env_badge.y), &hit);
    assert!(app.env_picker_open());

    let (_, hit) = render_with_hit(&app, 110, 28);
    let modal = hit.env_modal.as_ref().unwrap();
    assert!(!app.env_picker_reveal_secrets());
    app.handle_mouse(
        mouse_click(modal.secrets_button.x + 1, modal.secrets_button.y),
        &hit,
    );
    assert!(app.env_picker_reveal_secrets());
    assert!(app.env_picker_open());

    // Highlight `dev` (row 1), then click `Enter apply` footer button.
    app.handle_mouse(
        mouse_click(modal.envs_inner.x + 1, modal.envs_inner.y + 1),
        &hit,
    );
    let (_, hit) = render_with_hit(&app, 110, 28);
    let modal = hit.env_modal.as_ref().unwrap();
    app.handle_mouse(
        mouse_click(modal.apply_button.x + 1, modal.apply_button.y),
        &hit,
    );
    assert!(!app.env_picker_open());
    assert_eq!(app.env_name(), Some("dev"));

    // Reopen modal and click `Esc close` footer button.
    let (_, hit) = render_with_hit(&app, 110, 28);
    app.handle_mouse(mouse_click(hit.env_badge.x + 1, hit.env_badge.y), &hit);
    assert!(app.env_picker_open());
    let (_, hit) = render_with_hit(&app, 110, 28);
    let modal = hit.env_modal.as_ref().unwrap();
    app.handle_mouse(
        mouse_click(modal.close_button.x + 1, modal.close_button.y),
        &hit,
    );
    assert!(!app.env_picker_open());

    std::fs::remove_dir_all(&dir).ok();
}
