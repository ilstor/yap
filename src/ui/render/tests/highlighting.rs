use ratatui::Terminal;
use ratatui::crossterm::event::{
    KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::prelude::Color;
use ratatui::style::Style;

use super::super::super::app::{App, EditMode, MouseCursor, RequestTab};
use super::super::super::theme::Theme;
use super::draw;
use super::{app, find_token_style, mouse_click, render_with_hit};
use crate::model::{Body, BodyKind, BodyLang, Collection, RequestDef, ResponseRecord};
use crate::store::Store;
use crate::workspace::Workspace;

fn find_token_full_style(app: &App, width: u16, height: u16, token: &str) -> Option<Style> {
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            draw(frame, app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let w = buffer.area().width as usize;
    let h = buffer.area().height as usize;
    for y in 0..h {
        let row: String = (0..w)
            .map(|x| buffer[(x as u16, y as u16)].symbol())
            .collect();
        if let Some(byte_idx) = row.find(token) {
            let col = row[..byte_idx].chars().count() as u16;
            return Some(buffer[(col, y as u16)].style());
        }
    }
    None
}

fn find_char_cell_in_rect(
    app: &App,
    width: u16,
    height: u16,
    rect: ratatui::layout::Rect,
    ch: &str,
) -> Option<(u16, u16, Style)> {
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            draw(frame, app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let cell = &buffer[(x, y)];
            if cell.symbol() == ch {
                return Some((x, y, cell.style()));
            }
        }
    }
    None
}

#[test]
fn response_json_segments_use_theme_syntax_colors_and_muted_fold_summaries() {
    let (mut app, dir) = app();
    app.set_theme(Theme::Dracula);
    let palette = Theme::Dracula.palette();
    let body = r#"{"title":"hello","count":42,"ok":true,"extra":null,"nested":{"a":1}}"#;
    app.start_request();
    app.finish_request(ResponseRecord {
        timestamp: "2026-01-01T00:00:00Z".into(),
        request_ref: "demo/list users".into(),
        method: "GET".into(),
        url: "https://api.test/users".into(),
        status: 200,
        status_text: "OK".into(),
        elapsed_ms: 5,
        size_bytes: body.len() as u64,
        headers: vec![("content-type".into(), "application/json".into())],
        content_type: Some("application/json".into()),
        body_kind: BodyKind::Text,
        body: body.into(),
        final_url: "https://api.test/users".into(),
    });

    assert_eq!(
        find_token_style(&app, 120, 30, "\"title\""),
        Some((
            palette.syn_key.fg.unwrap_or(Color::Reset),
            palette.syn_key.bg.unwrap_or(palette.base.bg.unwrap_or(Color::Reset))
        ))
    );
    assert_eq!(
        find_token_full_style(&app, 120, 30, "\"hello\"").and_then(|s| s.fg),
        palette.syn_string.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 30, "42").and_then(|s| s.fg),
        palette.syn_number.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 30, "true").and_then(|s| s.fg),
        palette.syn_bool_null.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 30, "null").and_then(|s| s.fg),
        palette.syn_bool_null.fg
    );

    // Collapse `nested` and confirm summary segment uses muted style.
    let (_, hit) = render_with_hit(&app, 120, 30);
    let nested = hit
        .response_collapsible
        .iter()
        .find(|c| c.path == vec![4])
        .expect("nested object should be collapsible");
    app.handle_mouse(
        mouse_click(hit.response_area.x + 1, hit.response_area.y + 1 + nested.start as u16),
        &hit,
    );
    assert_eq!(
        find_token_full_style(&app, 120, 30, " 1 key ").and_then(|s| s.fg),
        palette.muted.fg
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_renders_syntax_indent_guides_brackets_selection_and_multicursor() {
    let dir = std::env::temp_dir().join(format!("yap-ui-hl-edit-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("post", "POST", "https://api.test/users");
    req.body = Some(Body {
        lang: BodyLang::Json,
        content: "{\n  \"name\": \"Ada\",\n  \"name\": \"Bob\",\n  \"age\": 30\n}".into(),
    });
    col.requests.push(req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    app.set_theme(Theme::Dracula);
    let palette = Theme::Dracula.palette();

    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
    let (screen, hit) = render_with_hit(&app, 120, 28);
    assert!(screen.contains("^C copy"));
    assert!(screen.contains("^G match"));
    assert!(!screen.contains("Tab next pane"));

    // Syntax colors for JSON tokens inside BodyEditor.
    assert_eq!(
        find_token_full_style(&app, 120, 28, "\"age\"").and_then(|s| s.fg),
        palette.syn_key.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 28, "\"Ada\"").and_then(|s| s.fg),
        palette.syn_string.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 28, "30").and_then(|s| s.fg),
        palette.syn_number.fg
    );

    // Cursor starts at row 4 (`}`), col 1 (immediately after `}`): matching `{` on row 0 gets bracket_match.
    let text_area = ratatui::layout::Rect {
        x: hit.body_editor_inner.x + 6,
        y: hit.body_editor_inner.y,
        width: hit.body_editor_inner.width.saturating_sub(6),
        height: 1,
    };
    let (_, _, brace_style) =
        find_char_cell_in_rect(&app, 120, 28, text_area, "{").expect("opening brace visible");
    assert_eq!(brace_style.bg, palette.bracket_match.bg);

    // Move cursor to row 1 (`  "name": "Ada",`) -> active indent guide `│` appears inside leading spaces.
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    let row1_rect = ratatui::layout::Rect {
        x: hit.body_editor_inner.x + 6,
        y: hit.body_editor_inner.y + 1,
        width: 2,
        height: 1,
    };
    let (_, _, guide_style) =
        find_char_cell_in_rect(&app, 120, 28, row1_rect, "│").expect("indent guide drawn");
    assert_eq!(guide_style.fg, palette.indent_guide_active.fg);

    // Select `"name"` on row 1 & row 2 with Ctrl+G twice -> selection & secondary caret styles appear.
    app.handle_key(KeyCode::Home, KeyModifiers::NONE);
    app.handle_key(KeyCode::Right, KeyModifiers::NONE);
    app.handle_key(KeyCode::Right, KeyModifiers::NONE);
    app.handle_key(KeyCode::Right, KeyModifiers::NONE);
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    let sel_style = find_token_full_style(&app, 120, 28, "name").expect("selected token visible");
    assert_eq!(sel_style.bg, palette.selection.bg);

    // Collapse selection to carets (Right) so primary + secondary cursors are visible on rows 1 & 2.
    app.handle_key(KeyCode::Right, KeyModifiers::NONE);
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(120, 28)).unwrap();
    terminal.draw(|frame| { draw(frame, &app); }).unwrap();
    let buf = terminal.backend().buffer();
    let row1_styles: Vec<Color> = (hit.body_editor_inner.x + 6..hit.body_editor_inner.x + 20)
        .map(|x| buf[(x, hit.body_editor_inner.y + 1)].bg)
        .collect();
    let row2_styles: Vec<Color> = (hit.body_editor_inner.x + 6..hit.body_editor_inner.x + 20)
        .map(|x| buf[(x, hit.body_editor_inner.y + 2)].bg)
        .collect();
    let sec_bg = palette.cursor_secondary.bg.unwrap_or(Color::Reset);
    let pri_bg = palette.cursor.bg.unwrap_or(Color::Reset);
    assert!(
        row1_styles.contains(&sec_bg) || row2_styles.contains(&sec_bg),
        "expected secondary cursor bg"
    );
    assert!(
        row1_styles.contains(&pri_bg) || row2_styles.contains(&pri_bg),
        "expected primary cursor bg"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_horizontal_scroll_and_mouse_click_with_scroll_x() {
    let dir = std::env::temp_dir().join(format!("yap-ui-scrollx-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("wide", "POST", "https://api.test/wide");
    let long_line = (0..120).map(|i| (b'a' + (i % 26) as u8) as char).collect::<String>();
    req.body = Some(Body {
        lang: BodyLang::Text,
        content: long_line,
    });
    col.requests.push(req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);

    // Draw on a narrow terminal (80 cols) and sync width so scroll_x kicks in at col 120.
    let (_, hit) = render_with_hit(&app, 80, 24);
    let text_width =
        (hit.body_editor_inner.width as usize).saturating_sub(app.body_editor_gutter_width());
    assert!(text_width > 0 && text_width < 80);
    app.sync_body_editor_viewport(
        hit.body_editor_scroll,
        hit.body_editor_inner.height as usize,
        text_width,
    );

    let scroll_x = match app.edit_mode() {
        EditMode::Body { editor, .. } => editor.scroll_x(),
        _ => panic!("expected body edit mode"),
    };
    assert!(scroll_x > 0, "expected horizontal scroll > 0, got {scroll_x}");

    // Clicking text col 5 in viewport places cursor at scroll_x + 5.
    app.handle_mouse(
        mouse_click(hit.body_editor_inner.x + 6 + 5, hit.body_editor_inner.y),
        &hit,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.col() == scroll_x + 5
    ));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn read_only_request_tabs_highlight_json_js_and_global_vars() {
    let root = std::env::temp_dir().join(format!("yap-ui-ro-hl-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::write(
        root.join("api/test.http"),
        "@base = https://api.test\n\n### Req\nPOST {{base}}/items\n\n{\"ok\":true,\"n\":7}\n\n> {%\n  // check status\n  const x = 1;\n%}\n",
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, None).unwrap();
    app.enter_dir("api");
    app.set_theme(Theme::Dracula);
    let palette = Theme::Dracula.palette();

    app.set_request_tab(RequestTab::Body);
    assert_eq!(
        find_token_full_style(&app, 120, 28, "\"ok\"").and_then(|s| s.fg),
        palette.syn_key.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 28, "true").and_then(|s| s.fg),
        palette.syn_bool_null.fg
    );

    app.set_request_tab(RequestTab::Post);
    assert_eq!(
        find_token_full_style(&app, 120, 28, "// check status").and_then(|s| s.fg),
        palette.syn_comment.fg
    );
    assert_eq!(
        find_token_full_style(&app, 120, 28, "const").and_then(|s| s.fg),
        palette.syn_keyword.fg
    );

    app.set_request_tab(RequestTab::Global);
    assert_eq!(
        find_token_full_style(&app, 120, 28, "@base").and_then(|s| s.fg),
        palette.syn_key.fg
    );

    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn body_editor_mouse_drag_and_shift_click_select_json_from_opening_brace() {
    let dir = std::env::temp_dir().join(format!("yap-ui-mousedrag-{}", uuid::Uuid::new_v4()));
    let store = Store::at(&dir);
    store.ensure_layout().unwrap();
    let json = "{\n  \"name\": \"Ada\",\n  \"age\": 30\n}";
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("post", "POST", "https://api.test/users");
    req.body = Some(Body {
        lang: BodyLang::Json,
        content: json.into(),
    });
    col.requests.push(req);
    store.save_collection(&col).unwrap();

    let mut app = App::load(&store, None).unwrap();
    app.enter_dir("demo");
    app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);

    let (_, hit) = render_with_hit(&app, 120, 28);
    let gutter = app.body_editor_gutter_width() as u16;
    let text_x = hit.body_editor_inner.x + gutter;
    let y0 = hit.body_editor_inner.y;

    // Mouse down on `{` at (0, 0), drag down to after `}` on row 3, then mouse up.
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: text_x,
            row: y0,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: text_x + 1,
            row: y0 + 3,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some(json)
    ));

    // Selection renders distinctly on `{` in the Default theme (not confused with bracket_match).
    let default_palette = Theme::Default.palette();
    assert_ne!(default_palette.selection.bg, default_palette.bracket_match.bg);
    let brace_rect = ratatui::layout::Rect {
        x: text_x,
        y: y0,
        width: 1,
        height: 1,
    };
    let (_, _, brace_style) =
        find_char_cell_in_rect(&app, 120, 28, brace_rect, "{").expect("opening brace visible");
    assert_eq!(brace_style.bg, default_palette.selection.bg);

    // Mouse up ends drag while preserving selection.
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: text_x + 1,
            row: y0 + 3,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some(json)
    ));

    // Subsequent drag without pressing down does not change selection.
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: text_x,
            row: y0 + 1,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some(json)
    ));

    // Click `{` then Shift+Click end of line 1 to extend selection.
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: text_x,
            row: y0,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: text_x,
            row: y0,
            modifiers: KeyModifiers::NONE,
        },
        &hit,
    );
    app.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: text_x + 20,
            row: y0 + 1,
            modifiers: KeyModifiers::SHIFT,
        },
        &hit,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some("{\n  \"name\": \"Ada\",")
    ));

    std::fs::remove_dir_all(&dir).ok();
}
