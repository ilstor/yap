use ratatui::Terminal;
use ratatui::crossterm::event::{
    KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::prelude::Color;

use super::super::super::MouseCursor;
use super::super::super::app::{App, HitMap, RequestTab, ScrollbarTarget};
use super::super::super::theme::Theme;
use super::super::draw;
use super::{app, mouse_click, mouse_drag, mouse_up, render_with_hit};
use crate::model::{Body, BodyKind, BodyLang, Collection, Header, RequestDef, ResponseRecord};
use crate::store::Store;

#[test]
fn pane_separator_renders_in_default_and_norton_themes_with_drag_highlight() {
    let (mut app, dir) = app();

    let assert_theme_separator = |app: &mut App, theme: Theme| {
        let palette = theme.palette();
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(110, 26)).unwrap();
        let mut hit = HitMap::default();
        terminal
            .draw(|frame| {
                hit = draw(frame, app);
            })
            .unwrap();

        assert_eq!(hit.pane_separator.height, 1);
        assert_eq!(
            hit.pane_separator.y,
            hit.request_area.y + hit.request_area.height
        );
        assert_eq!(hit.response_area.y, hit.pane_separator.y + 1);

        let buf = terminal.backend().buffer();
        let sep_row: String = (hit.pane_separator.x..hit.pane_separator.x + hit.pane_separator.width)
            .map(|x| buf[(x, hit.pane_separator.y)].symbol())
            .collect();
        assert!(sep_row.contains("═══"), "expected grab handle in: {sep_row}");
        let idle_cell = &buf[(hit.pane_separator.x, hit.pane_separator.y)];
        assert_eq!(idle_cell.fg, palette.pane_separator.fg.unwrap_or(Color::Reset));

        // Start drag on separator and verify highlight style.
        app.handle_mouse(
            mouse_click(hit.pane_separator.x + 2, hit.pane_separator.y),
            &hit,
        );
        assert!(app.is_dragging_separator());

        terminal
            .draw(|frame| {
                hit = draw(frame, app);
            })
            .unwrap();
        let drag_cell = &terminal.backend().buffer()[(hit.pane_separator.x, hit.pane_separator.y)];
        assert_eq!(
            drag_cell.fg,
            palette.pane_separator_dragging.fg.unwrap_or(Color::Reset)
        );
        if let Some(bg) = palette.pane_separator_dragging.bg {
            assert_eq!(drag_cell.bg, bg);
        }

        // Release drag.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: hit.pane_separator.x + 2,
                row: hit.pane_separator.y,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(!app.is_dragging_separator());
    };

    assert_theme_separator(&mut app, Theme::Default);

    // Switch to Norton theme.
    app.set_theme(Theme::Norton);
    assert_eq!(app.theme(), Theme::Norton);
    assert_theme_separator(&mut app, Theme::Norton);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pane_separator_drag_preserves_proportion_across_resize_and_tiny_terminals() {
    let (mut app, dir) = app();
    let initial_focus = app.focus();
    let initial_req_tab = app.request_tab();
    let initial_resp_tab = app.response_tab();

    let (_, hit) = render_with_hit(&app, 110, 26);
    // Default split is ~42% for Request.
    assert!(hit.request_area.height < hit.response_area.height);

    // Drag separator down to ~70% of split_container.
    let target_row = hit.split_container.y + (hit.split_container.height * 7) / 10;
    app.handle_mouse(
        mouse_click(hit.pane_separator.x + 1, hit.pane_separator.y),
        &hit,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: hit.pane_separator.x + 1,
            row: target_row,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: hit.pane_separator.x + 1,
            row: target_row,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );

    // No click leakage to adjacent panes.
    assert_eq!(app.focus(), initial_focus);
    assert_eq!(app.request_tab(), initial_req_tab);
    assert_eq!(app.response_tab(), initial_resp_tab);

    let (_, hit_26) = render_with_hit(&app, 110, 26);
    assert!(
        hit_26.request_area.height > hit_26.response_area.height,
        "expected larger request pane after dragging down: req={}, resp={}",
        hit_26.request_area.height,
        hit_26.response_area.height
    );

    // Resize terminal taller: proportion (~70%) is preserved.
    let (_, hit_40) = render_with_hit(&app, 110, 40);
    assert!(
        hit_40.request_area.height > hit_40.response_area.height,
        "expected proportion preserved on resize: req={}, resp={}",
        hit_40.request_area.height,
        hit_40.response_area.height
    );
    let ratio_40 = hit_40.request_area.height as f32
        / (hit_40.request_area.height + hit_40.response_area.height) as f32;
    assert!((ratio_40 - app.request_split_ratio()).abs() < 0.05);

    // Tiny terminals render cleanly without panicking or collapsing either pane to 0.
    for h in [10u16, 8, 7] {
        let (_, tiny_hit) = render_with_hit(&app, 60, h);
        assert!(
            tiny_hit.request_area.height >= 1 && tiny_hit.response_area.height >= 1,
            "height {h}: req={}, resp={}",
            tiny_hit.request_area.height,
            tiny_hit.response_area.height
        );
    }
    // Even at height 6 (only 1 row left in split_container), rendering never panics.
    let _ = render_with_hit(&app, 60, 6);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn separator_drag_updates_scrollbar_visibility_and_both_drags_remain_mutually_exclusive() {
    let dir = std::env::temp_dir().join(format!(
        "yap-ui-sep-and-sb-{}",
        uuid::Uuid::new_v4()
    ));
    let store = Store::at(&dir);
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("medium", "POST", "https://example.com");
    // 8 lines: fits in the initial ~42% Request pane at height 32, but overflows
    // once the separator is dragged upward to shrink the Request pane!
    req.body = Some(Body {
        lang: BodyLang::Text,
        content: (0..8)
            .map(|i| format!("line-{i:02}"))
            .collect::<Vec<_>>()
            .join("\n"),
    });
    col.requests.push(req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    app.set_request_tab(RequestTab::Body);

    let sync_draw = |app: &mut App| -> HitMap {
        let (_, hit) = render_with_hit(app, 110, 32);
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

    // Initially at ~42% split, 10 lines fit -> no Request scrollbar.
    let hit_initial = sync_draw(&mut app);
    assert_eq!(hit_initial.request_scrollbar, None);

    // Drag separator upward to shrink Request pane to minimum height.
    app.handle_mouse(
        mouse_click(hit_initial.pane_separator.x + 2, hit_initial.pane_separator.y),
        &hit_initial,
    );
    assert!(app.is_dragging_separator());
    assert_eq!(app.active_scrollbar_drag(), None);
    app.handle_mouse(
        mouse_drag(hit_initial.pane_separator.x + 2, hit_initial.split_container.y + 4),
        &hit_initial,
    );
    app.handle_mouse(
        mouse_up(hit_initial.pane_separator.x + 2, hit_initial.split_container.y + 4),
        &hit_initial,
    );
    assert!(!app.is_dragging_separator());

    // Now Request pane is smaller -> scrollbar appears!
    let hit_shrunk = sync_draw(&mut app);
    let sb = hit_shrunk
        .request_scrollbar
        .expect("shrunk Request pane should now show a vertical scrollbar");
    assert!(sb.max_scroll > 0);

    // Drag the newly appeared scrollbar down (never triggering separator drag).
    app.handle_mouse(mouse_click(sb.track.x, sb.track.y), &hit_shrunk);
    assert_eq!(app.active_scrollbar_drag(), Some(ScrollbarTarget::RequestView));
    assert!(!app.is_dragging_separator());
    app.handle_mouse(mouse_drag(sb.track.x, sb.track.y + sb.track.height - 1), &hit_shrunk);
    app.handle_mouse(mouse_up(sb.track.x, sb.track.y + sb.track.height - 1), &hit_shrunk);
    assert_eq!(app.active_scrollbar_drag(), None);
    assert!(app.request_scroll() > 0);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mouse_cursor_reacts_to_hover_targets_and_keyboard_edit_mode_transitions() {
    let dir = std::env::temp_dir().join(format!("yap-mouse-cursor-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("users", "GET", "https://example.com/users");
    req.headers.push(Header {
        name: "Accept".into(),
        value: "application/json".into(),
    });
    req.body = Some(Body {
        lang: BodyLang::Json,
        content: (0..30)
            .map(|i| format!("\"k{i}\": {i}"))
            .collect::<Vec<_>>()
            .join(",\n"),
    });
    col.requests.push(req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    let resp_body = r#"{"items": [1, 2, 3], "ok": true}"#;
    app.finish_request(ResponseRecord {
        timestamp: "2024-01-01T00:00:00Z".into(),
        request_ref: "demo/users".into(),
        method: "GET".into(),
        url: "https://example.com/users".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 12,
        size_bytes: resp_body.len() as u64,
        headers: vec![("content-type".to_string(), "application/json".to_string())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: resp_body.to_string(),
        final_url: "https://example.com/users".into(),
    });

    let sync_draw = |app: &mut App| -> HitMap {
        let (_, hit) = render_with_hit(app, 110, 32);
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

    let move_to = |app: &mut App, col: u16, row: u16, hit: &HitMap| -> MouseCursor {
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            },
            hit,
        );
        app.mouse_cursor(hit)
    };

    let hit = sync_draw(&mut app);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

    // Top bar buttons -> Pointer.
    assert_eq!(
        move_to(&mut app, hit.sidebar_toggle.x + 1, hit.sidebar_toggle.y, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(&mut app, hit.theme_badge.x + 1, hit.theme_badge.y, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(&mut app, hit.env_badge.x + 1, hit.env_badge.y, &hit),
        MouseCursor::Pointer
    );

    // List pane is unfocused after finish_request -> Pointer anywhere, then focus it:
    // `..` and request rows -> Pointer, empty whitespace below -> Default.
    assert_eq!(
        move_to(
            &mut app,
            hit.list_inner.x + 1,
            hit.list_inner.y + hit.list_inner.height - 1,
            &hit
        ),
        MouseCursor::Pointer
    );
    app.handle_mouse(mouse_click(hit.list_inner.x + 1, hit.list_inner.y + 1), &hit);
    let hit = sync_draw(&mut app);
    assert_eq!(
        move_to(&mut app, hit.list_inner.x + 1, hit.list_inner.y, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(&mut app, hit.list_inner.x + 1, hit.list_inner.y + 1, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(
            &mut app,
            hit.list_inner.x + 1,
            hit.list_inner.y + hit.list_inner.height - 1,
            &hit
        ),
        MouseCursor::Default
    );

    // URL bar controls -> Pointer.
    assert_eq!(
        move_to(&mut app, hit.method_badge.x + 1, hit.method_badge.y, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(&mut app, hit.send_button.x + 1, hit.send_button.y, &hit),
        MouseCursor::Pointer
    );
    assert_eq!(
        move_to(&mut app, hit.url_edit_text.x + 1, hit.url_edit_text.y, &hit),
        MouseCursor::Pointer
    );

    // Pane separator -> NsResize.
    assert_eq!(
        move_to(&mut app, hit.pane_separator.x + 2, hit.pane_separator.y, &hit),
        MouseCursor::NsResize
    );

    // Status bar (bottom row) -> Default.
    assert_eq!(move_to(&mut app, 5, 31, &hit), MouseCursor::Default);

    // Unfocused Response pane -> Pointer, then focus Response and check fold gutter vs plain text.
    assert_eq!(
        move_to(&mut app, hit.response_area.x + 10, hit.response_area.y + 2, &hit),
        MouseCursor::Pointer
    );
    app.handle_mouse(
        mouse_click(hit.response_area.x + 10, hit.response_area.y + 2),
        &hit,
    );
    let hit = sync_draw(&mut app);
    // Plain text inside focused Response pane -> Default.
    assert_eq!(
        move_to(&mut app, hit.response_area.x + 10, hit.response_area.y + 2, &hit),
        MouseCursor::Default
    );
    // Border of focused Response pane -> Default.
    assert_eq!(
        move_to(&mut app, hit.response_area.x, hit.response_area.y + 2, &hit),
        MouseCursor::Default
    );
    // Collapsible JSON fold gutter -> Pointer.
    let fold = hit
        .response_collapsible
        .first()
        .expect("expected collapsible JSON entry");
    assert_eq!(
        move_to(
            &mut app,
            hit.response_area.x + 1,
            hit.response_area.y + 1 + fold.start as u16,
            &hit
        ),
        MouseCursor::Pointer
    );

    // Switch to Request pane, Headers tab: header row -> Pointer, keyboard `i` -> Text, `Esc` -> Pointer.
    app.handle_mouse(
        mouse_click(hit.request_tabs[0].0.x + 1, hit.request_tabs[0].0.y),
        &hit,
    );
    let hit = sync_draw(&mut app);
    assert_eq!(
        move_to(&mut app, hit.request_inner.x + 2, hit.request_inner.y, &hit),
        MouseCursor::Pointer
    );
    app.handle_key(KeyCode::Char('i'), KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(
        move_to(&mut app, hit.kv_edit_text.x + 1, hit.kv_edit_text.y, &hit),
        MouseCursor::Text
    );
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_ne!(app.mouse_cursor(&hit), MouseCursor::Text);

    // Body tab + scrollbar -> Pointer; keyboard `b` while mouse stays inside editor -> Text; `Esc` -> non-Text.
    app.set_request_tab(RequestTab::Body);
    let hit = sync_draw(&mut app);
    let sb = hit
        .request_scrollbar
        .expect("long request body should have a scrollbar");
    assert_eq!(move_to(&mut app, sb.track.x, sb.track.y, &hit), MouseCursor::Pointer);

    // Park mouse inside body area, then enter EditMode::Body via keyboard `b` without moving mouse.
    let body_x = hit.request_inner.x + 2;
    let body_y = hit.request_inner.y + 1;
    move_to(&mut app, body_x, body_y, &hit);
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);
    // Hovering Request tab while in EditMode::Body -> Pointer.
    assert_eq!(
        move_to(&mut app, hit.request_tabs[0].0.x + 1, hit.request_tabs[0].0.y, &hit),
        MouseCursor::Pointer
    );
    // Return mouse inside editor, then press Esc -> immediately exits Text cursor.
    move_to(&mut app, body_x, body_y, &hit);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

    // Park mouse on URL text, press `u` via keyboard -> immediately Text, `Esc` -> immediately Pointer.
    move_to(&mut app, hit.url_edit_text.x + 1, hit.url_edit_text.y, &hit);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);
    app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    let hit = sync_draw(&mut app);
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

    std::fs::remove_dir_all(&dir).ok();
}
