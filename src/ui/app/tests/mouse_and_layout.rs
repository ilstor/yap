use std::fs;

use super::*;
use crate::model::{BodyLang, Collection, RequestDef};
use ratatui::crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

    #[test]
    fn compute_scrollbar_hit_hides_when_fitting_and_scales_when_overflowing() {
        let track = Rect::new(50, 2, 1, 10);
        assert_eq!(compute_scrollbar_hit(track, 0, 10, 10), None);
        assert_eq!(compute_scrollbar_hit(track, 0, 5, 10), None);

        let top = compute_scrollbar_hit(track, 0, 50, 10).unwrap();
        assert_eq!(top.track, track);
        assert_eq!(top.max_scroll, 40);
        assert_eq!(top.thumb_start, 0);
        assert_eq!(top.thumb_len, 2);

        let bottom = compute_scrollbar_hit(track, 40, 50, 10).unwrap();
        assert_eq!(bottom.thumb_start + bottom.thumb_len, track.height);

        // Even with minimal overflow (11 lines in 10-row viewport), thumb leaves 1 row of travel.
        let minimal = compute_scrollbar_hit(track, 0, 11, 10).unwrap();
        assert!(minimal.thumb_len < track.height);
    }

    #[test]
    fn scrollbar_drag_preserves_grab_offset_supports_horizontal_drift_and_ends_on_mouse_up() {
        let dir = std::env::temp_dir().join(format!("yap-app-sb-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        let mut col = Collection::new("demo");
        let mut req = RequestDef::new("long", "GET", "https://example.com");
        req.body = Some(crate::model::Body {
            lang: BodyLang::Text,
            content: (0..60).map(|i| format!("line-{i}")).collect::<Vec<_>>().join("\n"),
        });
        col.requests.push(req);
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        app.set_request_tab(RequestTab::Body);

        let sb = ScrollbarHit {
            track: Rect::new(80, 5, 1, 10),
            thumb_start: 0,
            thumb_len: 2,
            max_scroll: 40,
        };
        let hit = HitMap {
            request_scrollbar: Some(sb),
            request_area: Rect::new(30, 4, 52, 12),
            request_inner: Rect::new(31, 5, 49, 10),
            ..HitMap::default()
        };

        // 1. Grab thumb at offset 1 (row = 6); scroll must not jump on mouse-down.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 80,
                row: 6,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 0);
        assert_eq!(app.active_scrollbar_drag(), Some(ScrollbarTarget::RequestView));

        // 2. Drag down by 4 rows while drifting horizontally outside track column (col = 10).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 10,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 20);

        // 3. Mouse up ends drag; subsequent drag does nothing.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 10,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.active_scrollbar_drag(), None);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 10,
                row: 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 20);

        // 4. Clicking on track below thumb jumps proportionally and allows continuing drag.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 80,
                row: 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.request_scroll(), 40);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn split_heights_enforce_minimums_and_handle_tiny_terminals() {
        assert_eq!(compute_split_heights(0, 0.42), (0, 0, 0));
        assert_eq!(compute_split_heights(1, 0.42), (1, 0, 0));
        assert_eq!(compute_split_heights(2, 0.42), (1, 0, 1));
        assert_eq!(compute_split_heights(3, 0.42), (1, 1, 1));

        // Tiny terminal below 2 * MIN_PANE_HEIGHT + 1: neither pane collapses to 0.
        for h in 3..=8 {
            let (req, sep, resp) = compute_split_heights(h, 0.0);
            assert_eq!(sep, 1, "height {h}");
            assert!(req >= 1 && resp >= 1, "height {h}: req={req}, resp={resp}");
            assert_eq!(req + sep + resp, h);

            let (req_hi, sep_hi, resp_hi) = compute_split_heights(h, 1.0);
            assert_eq!(sep_hi, 1, "height {h}");
            assert!(
                req_hi >= 1 && resp_hi >= 1,
                "height {h}: req={req_hi}, resp={resp_hi}"
            );
            assert_eq!(req_hi + sep_hi + resp_hi, h);
        }

        // Normal terminal: clamped to MIN_PANE_HEIGHT on both extremes.
        let (req_min, sep, resp_max) = compute_split_heights(21, 0.0);
        assert_eq!((req_min, sep, resp_max), (MIN_PANE_HEIGHT, 1, 16));
        let (req_max, sep, resp_min) = compute_split_heights(21, 1.0);
        assert_eq!((req_max, sep, resp_min), (16, 1, MIN_PANE_HEIGHT));
    }

    #[test]
    fn separator_drag_updates_ratio_clamps_preserves_edit_and_does_not_leak_clicks() {
        let dir = std::env::temp_dir().join(format!("yap-app-split-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests.push(RequestDef {
            name: "ping".into(),
            method: "GET".into(),
            url: "https://example.com".into(),
            ..RequestDef::default()
        });
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        assert!((app.request_split_ratio() - DEFAULT_REQUEST_SPLIT_RATIO).abs() < 1e-6);
        assert!(!app.is_dragging_separator());

        // Enter Body edit mode and focus Request pane so we can verify drag
        // neither cancels edit mode nor leaks focus to Response.
        app.set_request_tab(RequestTab::Body);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // List -> Url
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE); // Url -> Request
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE); // Request Body -> EditMode::Body
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        let initial_focus = app.focus();

        let split_container = Rect::new(30, 4, 70, 21); // avail = 20
        let (req_h, _, _) = compute_split_heights(split_container.height, app.request_split_ratio());
        let sep_rect = Rect::new(30, split_container.y + req_h, 70, 1);
        let hit = HitMap {
            split_container,
            pane_separator: sep_rect,
            request_area: Rect::new(30, 4, 70, req_h),
            response_area: Rect::new(30, sep_rect.y + 1, 70, 21 - req_h - 1),
            ..HitMap::default()
        };

        // Mouse down on separator starts drag without cancelling edit mode.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: sep_rect.x + 5,
                row: sep_rect.y,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(app.is_dragging_separator());
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        assert_eq!(app.focus(), initial_focus);

        // Drag down to row 18 (rel = 14 out of 20 -> 0.70).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: split_container.y + 14,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.70).abs() < 1e-4);
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));

        // Drag above top clamps to MIN_PANE_HEIGHT (4 / 20 = 0.20).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 0,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.20).abs() < 1e-4);

        // Drag below bottom clamps to avail - MIN_PANE_HEIGHT (16 / 20 = 0.80).
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 40,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!((app.request_split_ratio() - 0.80).abs() < 1e-4);

        // Mouse up ends drag cleanly.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: sep_rect.x + 5,
                row: 40,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(!app.is_dragging_separator());
        assert!(matches!(app.edit_mode(), EditMode::Body { .. }));
        assert_eq!(app.focus(), initial_focus);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mouse_moved_updates_last_mouse_pos_without_triggering_clicks_or_focus() {
        let dir = std::env::temp_dir().join(format!("yap-mouse-move-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests
            .push(RequestDef::new("one", "GET", "https://example.com"));
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        let initial_focus = app.focus();
        assert_eq!(app.last_mouse_pos(), None);

        let hit = HitMap {
            url_area: Rect::new(20, 1, 60, 3),
            url_edit_text: Rect::new(27, 2, 50, 1),
            pane_separator: Rect::new(20, 15, 60, 1),
            ..Default::default()
        };

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 30,
                row: 2,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.last_mouse_pos(), Some((30, 2)));
        assert_eq!(app.focus(), initial_focus);
        assert!(matches!(app.edit_mode(), EditMode::None));
        assert!(!app.is_dragging_separator());
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        // Moving onto separator does not start dragging, only updates cursor to NsResize.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 30,
                row: 15,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert!(!app.is_dragging_separator());
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::NsResize);

        // Toggling mouse capture off with `M` clears position and resets cursor to Default.
        app.handle_key(KeyCode::Char('M'), KeyModifiers::NONE);
        assert!(!app.mouse_capture());
        assert_eq!(app.last_mouse_pos(), None);
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn mouse_cursor_handles_add_dialog_input_and_active_drags() {
        let dir = std::env::temp_dir().join(format!("yap-mouse-modals-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        col.requests
            .push(RequestDef::new("one", "GET", "https://example.com"));
        store.save_collection(&col).unwrap();

        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");

        let hit = HitMap {
            pane_separator: Rect::new(20, 15, 60, 1),
            split_container: Rect::new(20, 4, 60, 20),
            add_modal: Some(AddModalHitMap {
                popup: Rect::new(10, 5, 50, 6),
                options_inner: Rect::new(11, 6, 48, 1),
                confirm_button: Rect::new(11, 9, 12, 1),
                cancel_button: Rect::new(25, 9, 10, 1),
            }),
            ..Default::default()
        };

        // Active separator drag keeps NsResize even when mouse drifts outside separator.
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 25,
                row: 15,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 25,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::NsResize);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: 25,
                row: 10,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );

        // Open AddDialog -> Choose step -> confirm into Input step.
        app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE);
        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 15,
                row: 6,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Text);

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 15,
                row: 9,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Pointer);

        app.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Moved,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            },
            &hit,
        );
        assert_eq!(app.mouse_cursor(&hit), MouseCursor::Default);

        fs::remove_dir_all(&dir).ok();
    }
