use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::super::super::app::{App, EditMode, HitMap, Pane, RequestTab, format_response_body};
use super::super::super::theme::Theme;
use super::{mouse_click, mouse_drag, mouse_up, render_with_hit};
use crate::model::{Body, BodyKind, BodyLang, Collection, Header, RequestDef, ResponseRecord};
use crate::script::ScriptOutcome;
use crate::store::Store;

#[test]
fn scrolling_body_past_bottom_clamps_so_scrolling_up_works_immediately() {
    let dir = std::env::temp_dir().join(format!("yap-ui-scroll-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let mut collection = Collection::new("demo");
    let mut req = RequestDef::new("long body", "POST", "https://api.test/long");
    let body_text = (1..=30)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    req.body = Some(Body {
        lang: BodyLang::Text,
        content: body_text,
    });
    collection.requests.push(req);
    store.save_collection(&collection).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // Url
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // Request

    let (_, hit) = render_with_hit(&app, 100, 24);
    app.sync_scroll_bounds(hit.request_max_scroll, hit.response_max_scroll);
    assert!(hit.request_max_scroll > 0);

    // Scroll way past the bottom (100 times).
    for _ in 0..100 {
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(app.request_scroll(), hit.request_max_scroll);

    // A single Up press immediately scrolls up by 1!
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(app.request_scroll(), hit.request_max_scroll - 1);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_cursor_moves_across_viewport_before_scrolling_and_clicks_stay_put() {
    let dir = std::env::temp_dir().join(format!("yap-ui-body-scroll-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    let mut col = Collection::new("demo");
    let mut r = RequestDef::new("long", "POST", "https://api.test/items");
    let body_text = (0..80)
        .map(|i| format!("line-{i:02} value"))
        .collect::<Vec<_>>()
        .join("\n");
    r.body = Some(Body {
        lang: BodyLang::Text,
        content: body_text,
    });
    col.requests.push(r);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");

    // Helper matching the real event loop: draw and sync viewport bounds.
    let sync_draw = |app: &mut App| -> HitMap {
        let (_, hit) = render_with_hit(app, 110, 24);
        app.sync_scroll_bounds(hit.request_max_scroll, hit.response_max_scroll);
        let text_width =
            (hit.body_editor_inner.width as usize).saturating_sub(app.body_editor_gutter_width());
        app.sync_body_editor_viewport(
            hit.body_editor_scroll,
            hit.body_editor_inner.height as usize,
            text_width,
        );
        hit
    };

    // Open body editor (`b`): cursor starts at the last line (79), scrolled to bottom.
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    let height = hit.body_editor_inner.height as usize;
    assert!(height >= 4, "expected multi-line editor viewport, got {height}");
    let bottom_scroll = 80 - height;
    assert_eq!(hit.body_editor_scroll, bottom_scroll);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == 79
    ));

    // Moving Up moves the cursor from bottom to top of the visible page
    // WITHOUT scrolling the viewport until it reaches the top line.
    for step in 1..height {
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        let hit = sync_draw(&mut app);
        let expected_row = 79 - step;
        assert!(
            matches!(app.edit_mode(), EditMode::Body { editor, .. } if editor.row() == expected_row),
            "step {step}: expected row {expected_row}"
        );
        assert_eq!(
            hit.body_editor_scroll, bottom_scroll,
            "step {step}: viewport should not scroll while cursor is still inside it"
        );
    }

    // Cursor is now at the top visible line (`bottom_scroll`).
    // One more Up press scrolls the viewport up by 1 line.
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(hit.body_editor_scroll, bottom_scroll - 1);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == bottom_scroll - 1
    ));

    // Moving Down moves cursor down across the page without scrolling until the bottom edge.
    let scroll_after_up = hit.body_editor_scroll;
    for step in 1..height {
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        let hit = sync_draw(&mut app);
        assert_eq!(
            hit.body_editor_scroll, scroll_after_up,
            "down step {step}: viewport should stay put until bottom edge"
        );
    }
    // One more Down press at bottom edge scrolls down by 1.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(hit.body_editor_scroll, scroll_after_up + 1);

    // Clicking a line near the top of a scrolled viewport places the cursor
    // there WITHOUT scrolling the viewport!
    // First scroll up a couple pages using PageUp.
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    let scrolled_top = hit.body_editor_scroll;
    assert!(scrolled_top > 5, "expected to still be scrolled down: {scrolled_top}");

    // Click on visual row 2, column 4 inside the editor.
    app.handle_mouse(
        mouse_click(
            hit.body_editor_inner.x + 6 + 4,
            hit.body_editor_inner.y + 2,
        ),
        &hit,
    );
    let hit_after_click = sync_draw(&mut app);
    assert_eq!(
        hit_after_click.body_editor_scroll, scrolled_top,
        "clicking inside scrolled body editor must not scroll the page"
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == scrolled_top + 2 && editor.col() == 4
    ));

    // PageDown moves forward by a full viewport page.
    let before_pd = hit_after_click.body_editor_scroll;
    app.handle_key(KeyCode::PageDown, KeyModifiers::NONE);
    let hit_after_pd = sync_draw(&mut app);
    assert_eq!(
        hit_after_pd.body_editor_scroll,
        before_pd + height - 1,
        "PageDown should advance viewport by a page"
    );
    // PageUp brings it back to the previous page.
    app.handle_key(KeyCode::PageUp, KeyModifiers::NONE);
    let hit_after_pu = sync_draw(&mut app);
    assert_eq!(hit_after_pu.body_editor_scroll, scrolled_top);

    // Top bar displays the version label (including git commit hash when present).
    let screen = super::render(&app, 120, 24);
    assert!(
        screen.contains(&format!("yap {}", crate::VERSION_LABEL)),
        "expected version label `{}` in top bar:\n{screen}",
        crate::VERSION_LABEL
    );

    // Exit edit mode, verify read-only view stays at the same scroll position,
    // and clicking a line in the scrolled read-only Body tab opens the editor
    // at that clicked line without jumping to the bottom of the file.
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    let hit_ro = sync_draw(&mut app);
    assert_eq!(hit_ro.request_scroll_offset, scrolled_top);

    app.handle_mouse(
        mouse_click(hit_ro.request_inner.x + 3, hit_ro.request_inner.y + 1),
        &hit_ro,
    );
    let hit_reopened = sync_draw(&mut app);
    assert_eq!(
        hit_reopened.body_editor_scroll, scrolled_top,
        "entering edit mode via click must keep current scroll position"
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == scrolled_top + 1 && editor.col() == 3
    ));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn scrollbars_hide_when_fitting_and_render_and_drag_in_request_edit_and_response_panes() {
    let dir = std::env::temp_dir().join(format!("yap-ui-scrollbars-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    let mut col = Collection::new("demo");

    // Request 1: short content that fits without scrollbars.
    let mut short_req = RequestDef::new("short", "GET", "https://example.com/short");
    short_req.headers = vec![Header {
        name: "Accept".into(),
        value: "application/json".into(),
    }];
    short_req.body = Some(Body {
        lang: BodyLang::Text,
        content: "short body".into(),
    });
    col.requests.push(short_req);

    // Request 2: long headers and long body that overflow in view and edit modes.
    let mut long_req = RequestDef::new("long", "POST", "https://example.com/long");
    long_req.headers = (0..40)
        .map(|i| Header {
            name: format!("X-Header-{i:02}"),
            value: format!("value-{i:02}"),
        })
        .collect();
    long_req.body = Some(Body {
        lang: BodyLang::Text,
        content: (0..80)
            .map(|i| format!("body-line-{i:02} content"))
            .collect::<Vec<_>>()
            .join("\n"),
    });
    col.requests.push(long_req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");

    let sync_draw = |app: &mut App| -> (String, HitMap) {
        let (screen, hit) = render_with_hit(app, 110, 26);
        app.sync_scroll_bounds(hit.request_max_scroll, hit.response_max_scroll);
        let text_width =
            (hit.body_editor_inner.width as usize).saturating_sub(app.body_editor_gutter_width());
        app.sync_body_editor_viewport(
            hit.body_editor_scroll,
            hit.body_editor_inner.height as usize,
            text_width,
        );
        (screen, hit)
    };

    // 1. Short request: no scrollbars in Request view, Edit mode, or empty Response.
    let (_, hit_short) = sync_draw(&mut app);
    assert_eq!(hit_short.request_scrollbar, None);
    assert_eq!(hit_short.response_scrollbar, None);
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let (_, hit_short_edit) = sync_draw(&mut app);
    assert_eq!(hit_short_edit.body_editor_scrollbar, None);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // 2. Long request: focus List, switch to `long`, and check Request view mode (Headers & Body).
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::List);
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    if app.selected_entry().map(|e| e.request.name.as_str()) != Some("long") {
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(app.selected_entry().unwrap().request.name, "long");
    app.set_request_tab(RequestTab::Headers);
    while app.focus() != Pane::Request {
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    }
    let (_, hit_hdrs) = sync_draw(&mut app);
    let hdr_sb = hit_hdrs
        .request_scrollbar
        .expect("long headers should show scrollbar");
    assert_eq!(
        hit_hdrs.request_inner.width + 1,
        hit_hdrs.request_area.width.saturating_sub(2)
    );
    // Track-click on Headers scrollbar must scroll without changing header_cursor or opening KV edit.
    let initial_cursor = app.header_cursor();
    app.handle_mouse(
        mouse_click(hdr_sb.track.x, hdr_sb.track.y + hdr_sb.track.height - 1),
        &hit_hdrs,
    );
    app.handle_mouse(
        mouse_up(hdr_sb.track.x, hdr_sb.track.y + hdr_sb.track.height - 1),
        &hit_hdrs,
    );
    let (_, hit_hdrs_scrolled) = sync_draw(&mut app);
    assert!(hit_hdrs_scrolled.request_scroll_offset > 0);
    assert_eq!(app.header_cursor(), initial_cursor);
    assert!(matches!(app.edit_mode(), EditMode::None));

    // Switch to Body tab in view mode and test thumb-drag + horizontal drift + mouse-up.
    app.set_request_tab(RequestTab::Body);
    let (screen_body, hit_body) = sync_draw(&mut app);
    let body_sb = hit_body
        .request_scrollbar
        .expect("long body should show scrollbar");
    assert!(
        screen_body.contains('█') && screen_body.contains('│'),
        "expected scrollbar thumb and track glyphs in Body view"
    );
    // Clicking scrollbar must NOT enter EditMode::Body.
    app.handle_mouse(mouse_click(body_sb.track.x, body_sb.track.y), &hit_body);
    assert!(matches!(app.edit_mode(), EditMode::None));
    // Drag thumb down with horizontal drift outside the track column.
    app.handle_mouse(
        mouse_drag(body_sb.track.x.saturating_sub(20), body_sb.track.y + 3),
        &hit_body,
    );
    let dragged_view_scroll = app.request_scroll();
    assert!(dragged_view_scroll > 0);
    app.handle_mouse(
        mouse_up(body_sb.track.x.saturating_sub(20), body_sb.track.y + 3),
        &hit_body,
    );
    // Further drag after mouse-up does nothing.
    app.handle_mouse(
        mouse_drag(body_sb.track.x, body_sb.track.y + body_sb.track.height - 1),
        &hit_body,
    );
    assert_eq!(app.request_scroll(), dragged_view_scroll);

    // 3. Request edit mode (`EditMode::Body`): cursor starts at bottom (row 79).
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let (_, hit_ed) = sync_draw(&mut app);
    let ed_sb = hit_ed
        .body_editor_scrollbar
        .expect("long body editor should show scrollbar");
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.row() == 79
    ));
    assert!(hit_ed.body_editor_scroll > 0);

    // Click track at the top to jump to top of file; cursor remains at row 79,
    // and subsequent draws MUST NOT snap back to row 79!
    app.handle_mouse(mouse_click(ed_sb.track.x, ed_sb.track.y), &hit_ed);
    app.handle_mouse(mouse_up(ed_sb.track.x, ed_sb.track.y), &hit_ed);
    let (_, hit_ed_top) = sync_draw(&mut app);
    assert_eq!(hit_ed_top.body_editor_scroll, 0);
    assert!(
        matches!(app.edit_mode(), EditMode::Body { editor, .. } if editor.row() == 79),
        "clicking scrollbar must not move editor cursor or exit edit mode"
    );
    // Draw a second time to verify viewport stays detached and does not snap back.
    let (_, hit_ed_top_2) = sync_draw(&mut app);
    assert_eq!(hit_ed_top_2.body_editor_scroll, 0);

    // Drag thumb partway down with horizontal drift and verify it stays there across draws.
    let ed_sb_top = hit_ed_top_2.body_editor_scrollbar.unwrap();
    app.handle_mouse(mouse_click(ed_sb_top.track.x, ed_sb_top.track.y), &hit_ed_top_2);
    app.handle_mouse(
        mouse_drag(ed_sb_top.track.x.saturating_sub(15), ed_sb_top.track.y + 2),
        &hit_ed_top_2,
    );
    app.handle_mouse(
        mouse_up(ed_sb_top.track.x.saturating_sub(15), ed_sb_top.track.y + 2),
        &hit_ed_top_2,
    );
    let (_, hit_ed_mid) = sync_draw(&mut app);
    assert!(hit_ed_mid.body_editor_scroll > 0);
    assert!(hit_ed_mid.body_editor_scroll < ed_sb_top.max_scroll);
    let (_, hit_ed_mid_2) = sync_draw(&mut app);
    assert_eq!(hit_ed_mid_2.body_editor_scroll, hit_ed_mid.body_editor_scroll);

    // Keyboard navigation re-engages cursor following and snaps back to cursor.
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    let (_, hit_ed_key) = sync_draw(&mut app);
    assert!(hit_ed_key.body_editor_scroll > hit_ed_mid.body_editor_scroll);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // 4. Response view mode: collapsible JSON response with overflowing lines.
    let items: Vec<serde_json::Value> = (0..50)
        .map(|i| serde_json::json!({ "id": i, "label": format!("item-{i}") }))
        .collect();
    let json_body = serde_json::to_string(&serde_json::json!({ "items": items })).unwrap();
    let resp_record = ResponseRecord {
        timestamp: "2024-01-01T00:00:00Z".into(),
        request_ref: "demo/long".into(),
        method: "POST".into(),
        url: "https://example.com/long".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 12,
        size_bytes: json_body.len() as u64,
        headers: vec![("content-type".into(), "application/json".into())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: json_body,
        final_url: "https://example.com/long".into(),
    };
    let cached = format_response_body(&resp_record);
    app.finish_request_with_script_and_cache(resp_record, ScriptOutcome::default(), cached);
    app.set_theme(Theme::Norton);

    let (resp_screen, hit_resp) = sync_draw(&mut app);
    let resp_sb = hit_resp
        .response_scrollbar
        .expect("long JSON response should show scrollbar");
    assert!(resp_screen.contains('█'));

    // Grab thumb, drag down with horizontal drift, release, and verify no JSON fold toggled.
    app.handle_mouse(
        mouse_click(resp_sb.track.x, resp_sb.track.y + resp_sb.thumb_start),
        &hit_resp,
    );
    app.handle_mouse(
        mouse_drag(resp_sb.track.x.saturating_sub(10), resp_sb.track.y + 4),
        &hit_resp,
    );
    app.handle_mouse(
        mouse_up(resp_sb.track.x.saturating_sub(10), resp_sb.track.y + 4),
        &hit_resp,
    );
    let (_, hit_resp_scrolled) = sync_draw(&mut app);
    assert!(app.scroll() > 0);
    assert_eq!(
        hit_resp_scrolled.response_collapsible.len(),
        hit_resp.response_collapsible.len()
    );

    std::fs::remove_dir_all(&dir).ok();
}
