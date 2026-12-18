use ratatui::Terminal;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use super::super::super::app::{App, EditMode, Pane};
use super::super::super::theme::Theme;
use super::super::draw;
use super::{app, mouse_click, render, render_with_hit};
use crate::workspace::Workspace;

#[test]
fn collections_pane_collapses_and_expands_via_keyboard_and_mouse() {
    let (mut app, dir) = app();

    // Initially expanded: collections list takes left column, top bar shows `[◂]`.
    let (expanded_text, hit) = render_with_hit(&app, 110, 28);
    assert!(!app.sidebar_collapsed());
    assert!(expanded_text.contains("[◂]"), "{expanded_text}");
    assert!(hit.list_area.width > 0);
    assert!(hit.request_area.width < 110);
    assert_eq!(app.focus(), Pane::List);

    // Clicking top-bar toggle collapses sidebar, moves focus off List, and widens Request pane.
    app.handle_mouse(
        mouse_click(hit.sidebar_toggle.x + 1, hit.sidebar_toggle.y),
        &hit,
    );
    assert!(app.sidebar_collapsed());
    assert_eq!(app.focus(), Pane::Request);
    let (collapsed_text, hit_collapsed) = render_with_hit(&app, 110, 28);
    assert!(
        collapsed_text.contains("[▸ collections]"),
        "{collapsed_text}"
    );
    assert_eq!(hit_collapsed.list_area.width, 0);
    assert_eq!(hit_collapsed.request_area.width, 110);

    // Tab / BackTab skip hidden List pane and cycle cleanly between Request, Response, and Url.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Response);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Url);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Request);
    app.handle_key(KeyCode::BackTab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Url);
    app.handle_key(KeyCode::BackTab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Response);

    // Clicking `[▸ collections]` expands sidebar again and focuses List.
    app.handle_mouse(
        mouse_click(
            hit_collapsed.sidebar_toggle.x + 2,
            hit_collapsed.sidebar_toggle.y,
        ),
        &hit_collapsed,
    );
    assert!(!app.sidebar_collapsed());
    assert_eq!(app.focus(), Pane::List);

    // `Ctrl+B` works regardless of focused pane (Url, Request, Response, List) and even while editing.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Url);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Request);
    app.handle_key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(app.sidebar_collapsed());
    assert_eq!(app.focus(), Pane::Request);

    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Response);
    app.handle_key(KeyCode::Char('B'), KeyModifiers::CONTROL);
    assert!(!app.sidebar_collapsed());

    // `Ctrl+B` while editing URL or Body toggles sidebar without cancelling the edit.
    app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
    assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
    app.handle_key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(app.sidebar_collapsed());
    assert!(matches!(app.edit_mode(), EditMode::Url { .. }));
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

    // `\` toggles in normal mode, and `/` while collapsed auto-expands.
    app.handle_key(KeyCode::Char('\\'), KeyModifiers::NONE);
    assert!(!app.sidebar_collapsed());

    app.handle_key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(app.sidebar_collapsed());
    app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
    assert!(!app.sidebar_collapsed());
    assert!(app.is_filtering());
    // `Ctrl+B` even works while filtering.
    app.handle_key(KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert!(app.sidebar_collapsed());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn neon_theme_renders_midnight_background_and_switches_via_modal_and_key() {
    let (mut app, dir) = app();
    assert_eq!(app.theme(), Theme::Default);

    let (text, hit) = render_with_hit(&app, 110, 24);
    assert!(text.contains("[ Theme: default ]"), "{text}");

    // Clicking the theme badge opens the theme switcher modal.
    app.handle_mouse(
        mouse_click(hit.theme_badge.x + 2, hit.theme_badge.y),
        &hit,
    );
    assert!(app.theme_picker_open());

    let (modal_text, modal_hit) = render_with_hit(&app, 110, 24);
    assert!(modal_text.contains("switch theme"), "{modal_text}");
    assert!(modal_text.contains("neon"), "{modal_text}");
    let modal_rects = modal_hit.theme_modal.clone().expect("theme modal hit map");

    // Clicking `neon` (row 1) immediately switches the live screen theme!
    app.handle_mouse(
        mouse_click(modal_rects.themes_inner.x + 2, modal_rects.themes_inner.y + 1),
        &modal_hit,
    );
    assert!(app.theme_picker_open());
    assert_eq!(app.theme_picker_cursor(), 1);
    assert_eq!(app.theme(), Theme::Neon);

    // Cancelling with Esc restores the previous theme (`default`).
    app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.theme_picker_open());
    assert_eq!(app.theme(), Theme::Default);

    // Re-open, select `neon`, and click `apply_button` to keep it.
    app.handle_mouse(
        mouse_click(hit.theme_badge.x + 2, hit.theme_badge.y),
        &hit,
    );
    app.handle_mouse(
        mouse_click(modal_rects.themes_inner.x + 2, modal_rects.themes_inner.y + 1),
        &modal_hit,
    );
    app.handle_mouse(
        mouse_click(modal_rects.apply_button.x + 1, modal_rects.apply_button.y),
        &modal_hit,
    );
    assert!(!app.theme_picker_open());
    assert_eq!(app.theme(), Theme::Neon);
    assert_eq!(app.message(), Some("theme: neon"));

    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
    terminal
        .draw(|frame| {
            draw(frame, &app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let neon = Theme::Neon.palette();
    // Top bar uses elevated bar bg, main panels use Neon midnight void background.
    assert_eq!(buffer[(10, 0)].bg, neon.top_bar.bg.unwrap());
    assert_eq!(buffer[(5, 5)].bg, neon.base.bg.unwrap());

    // `Shift+T` still quick-cycles to the next theme (`amber`).
    app.handle_key(KeyCode::Char('T'), KeyModifiers::SHIFT);
    assert_eq!(app.theme(), Theme::Amber);
    assert_eq!(app.message(), Some("theme: amber"));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sidebar_width_scales_with_content_between_min_and_max() {
    let (app, dir) = app();
    // Short names on a very wide terminal stay compact instead of taking 30% (60 cols).
    let (_, hit_wide) = render_with_hit(&app, 200, 24);
    assert!(hit_wide.list_area.width >= 26);
    assert!(hit_wide.list_area.width <= 36);

    // Even on a narrow terminal, sidebar respects the minimum width.
    let (_, hit_narrow) = render_with_hit(&app, 80, 24);
    assert!(hit_narrow.list_area.width >= 26);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn url_pane_up_down_opens_method_picker_and_keeps_url_cursor_after_closing() {
    let (mut app, dir) = app();
    // Tab into URL pane (enters EditMode::Url with cursor).
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(app.focus(), Pane::Url);
    assert!(matches!(app.edit_mode(), EditMode::Url { .. }));

    // Pressing Down opens the method picker dialog.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    assert!(app.method_picker_open());

    let (text, _hit) = render_with_hit(&app, 100, 24);
    assert!(text.contains("select method"), "{text}");
    assert!(text.contains("DELETE"), "{text}");

    // Move down to POST and press Enter -> updates method and keeps URL edit active.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.method_picker_open());
    assert_eq!(app.selected_entry().unwrap().request.method, "POST");
    assert!(matches!(app.edit_mode(), EditMode::Url { .. }));

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn space_in_collections_opens_contextual_add_dialog_and_creates_items() {
    let root = std::env::temp_dir().join(format!("yap-ui-add-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("users")).unwrap();
    std::fs::write(
        root.join("users/crud.http"),
        "### List users\nGET https://api.test/users\n",
    )
    .unwrap();

    let ws = Workspace::load(&root).unwrap();
    let mut app = App::load_workspace(ws, None).unwrap();

    // 1. At root, folder `users/` is selected -> Space must NOT offer `New script`.
    app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
    assert!(app.add_dialog_open());
    let text = render(&app, 100, 24);
    assert!(!text.contains("New script"), "{text}");
    assert!(text.contains("New .http file"), "{text}");
    assert!(text.contains("New folder"), "{text}");

    // 2. Choose `New folder` (index 1) and create `payments`.
    app.handle_key(KeyCode::Down, KeyModifiers::NONE);
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    for c in "payments".chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.add_dialog_open());
    assert!(root.join("payments").is_dir());
    assert!(app.rows().iter().any(|r| r.label == "payments"));

    // 3. Enter empty `payments/` (`..` is selected) -> still no `New script`; create `charge.http`.
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.current_dir(), "payments");
    app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
    let text = render(&app, 100, 24);
    assert!(!text.contains("New script"), "{text}");
    assert!(text.contains("New .http file"), "{text}");

    app.handle_key(KeyCode::Enter, KeyModifiers::NONE); // choose New .http file
    for c in "charge".chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.add_dialog_open());
    assert!(root.join("payments/charge.http").is_file());
    assert_eq!(
        app.selected_entry().unwrap().request.name,
        "Sample POST request"
    );
    assert_eq!(app.selected_entry().unwrap().request.method, "POST");

    // 4. Now a request inside `charge.http` is selected -> Space offers `New script`!
    app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
    let text = render(&app, 100, 24);
    assert!(text.contains("New script"), "{text}");
    assert!(text.contains("in charge.http"), "{text}");

    app.handle_key(KeyCode::Enter, KeyModifiers::NONE); // choose New script
    for c in "Refund".chars() {
        app.handle_key(KeyCode::Char(c), KeyModifiers::NONE);
    }
    app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.add_dialog_open());
    assert_eq!(app.selected_entry().unwrap().request.name, "Refund");
    let saved_http = std::fs::read_to_string(root.join("payments/charge.http")).unwrap();
    assert!(saved_http.contains("### Refund"), "{saved_http}");

    std::fs::remove_dir_all(&root).ok();
}
