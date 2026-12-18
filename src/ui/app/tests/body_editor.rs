use std::fs;

use super::*;
use crate::model::{Body, BodyLang, Collection, RequestDef};
use crate::ui::clipboard::MemoryClipboard;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

fn app_with_body(body: &str) -> (App, std::path::PathBuf) {
    let mut col = Collection::new("demo");
    let mut req = RequestDef::new("post", "POST", "https://api.test/items");
    req.body = Some(Body {
        lang: BodyLang::Json,
        content: body.to_string(),
    });
    col.requests.push(req);
    let (mut app, dir) = app_with(vec![col], vec![]);
    app.set_clipboard(Box::new(MemoryClipboard::new()));
    app.enter_dir("demo");
    (app, dir)
}

#[test]
fn body_editor_clipboard_ctrl_c_cut_paste_and_never_quits() {
    let (mut app, dir) = app_with_body("alpha\nbeta");

    // Ctrl+C in normal mode never quits.
    app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!app.quit);

    // Enter body editor (cursor starts at end of "beta").
    app_handle(&mut app, KeyCode::Char('b'));
    assert!(matches!(app.edit_mode(), EditMode::Body { .. }));

    // Ctrl+A selects all, Ctrl+C copies without quitting.
    app.handle_key(KeyCode::Char('a'), KeyModifiers::CONTROL);
    app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!app.quit);
    assert_eq!(app.message(), Some("copied"));

    // Ctrl+X cuts all and sets note.
    app.handle_key(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("cut"));
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text().is_empty()
    ));

    // Ctrl+V pastes back from MemoryClipboard.
    app.handle_key(KeyCode::Char('v'), KeyModifiers::CONTROL);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "alpha\nbeta"
    ));

    app_handle(&mut app, KeyCode::Esc);
    assert_eq!(
        app.selected_entry().unwrap().request.body.as_ref().unwrap().content,
        "alpha\nbeta"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_multicursor_ctrl_g_u_staged_esc_undo_redo_and_indent() {
    let (mut app, dir) = app_with_body("foo one\nfoo two\nfoo three");
    app_handle(&mut app, KeyCode::Char('b'));

    // Move to line 0, col 1 (inside "foo").
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    app.handle_key(KeyCode::Up, KeyModifiers::NONE);
    app.handle_key(KeyCode::Home, KeyModifiers::NONE);
    app.handle_key(KeyCode::Right, KeyModifiers::NONE);

    // Ctrl+G selects "foo" -> second Ctrl+G adds second "foo" -> third adds third.
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("1 selected"));
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("2 selected"));
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("3 selected"));
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("no more matches"));

    // Ctrl+U pops the 3rd occurrence back to 2 selections.
    app.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.selection_count() == 2
    ));

    // Ctrl+C with 2 selections reports "copied 2 selections".
    app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("copied 2 selections"));

    // Typing replaces both occurrences.
    type_text(&mut app, "bar");
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "bar one\nbar two\nfoo three"
    ));

    // Staged Esc: first Esc collapses multi-cursor and stays in edit mode.
    app_handle(&mut app, KeyCode::Esc);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if !editor.has_multi_cursors()
    ));

    // Ctrl+Z undoes multi-cursor edits back to "foo", Ctrl+Y and Ctrl+Shift+Z redo.
    for _ in 0..3 {
        app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    }
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "foo one\nfoo two\nfoo three"
    ));
    for _ in 0..3 {
        app.handle_key(KeyCode::Char('y'), KeyModifiers::CONTROL);
    }
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "bar one\nbar two\nfoo three"
    ));
    app.handle_key(KeyCode::Char('z'), KeyModifiers::CONTROL);
    app.handle_key(
        KeyCode::Char('Z'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "bar one\nbar two\nfoo three"
    ));

    // Undo/redo also restored the 2-cursor state; first Esc collapses to the primary
    // cursor (row 1), then Tab indents row 1, BackTab dedents it, and final Esc exits.
    app_handle(&mut app, KeyCode::Esc);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if !editor.has_multi_cursors() && editor.row() == 1
    ));
    app.handle_key(KeyCode::Home, KeyModifiers::NONE);
    app_handle(&mut app, KeyCode::Tab);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.lines()[1].starts_with("  bar")
    ));
    app_handle(&mut app, KeyCode::BackTab);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.lines()[1].starts_with("bar")
    ));

    // Final Esc commits & exits.
    app_handle(&mut app, KeyCode::Esc);
    assert!(matches!(app.edit_mode(), EditMode::None));
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_selection_and_word_navigation_ctrl_and_alt() {
    let (mut app, dir) = app_with_body("hello world test");
    app_handle(&mut app, KeyCode::Char('b'));

    // Ctrl+Left moves word left; Alt+Shift+Left extends selection one word left.
    app.handle_key(KeyCode::Left, KeyModifiers::CONTROL);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.col() == 12
    ));
    app.handle_key(KeyCode::Left, KeyModifiers::ALT | KeyModifiers::SHIFT);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. }
            if editor.col() == 6 && editor.copy_text().as_deref() == Some("world ")
    ));

    // Alt+Right moves word right (collapsing selection); Shift+End selects to EOL.
    app.handle_key(KeyCode::Right, KeyModifiers::ALT);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if !editor.has_selection() && editor.col() == 11
    ));
    app.handle_key(KeyCode::End, KeyModifiers::SHIFT);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some(" test")
    ));

    app_handle(&mut app, KeyCode::Esc);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn body_editor_selection_starts_from_opening_brace_with_keyboard_shortcuts() {
    let json = "{\n  \"name\": \"Ada\",\n  \"nested\": {\n    \"ok\": true\n  }\n}";
    let (mut app, dir) = app_with_body(json);
    app_handle(&mut app, KeyCode::Char('b'));

    // Ctrl+Home jumps to `(0, 0)` on `{`.
    app.handle_key(KeyCode::Home, KeyModifiers::CONTROL);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if (editor.row(), editor.col()) == (0, 0)
    ));

    // Ctrl+G on `{` starts selection on `{`, then Ctrl+Shift+Down extends across lines.
    app.handle_key(KeyCode::Char('g'), KeyModifiers::CONTROL);
    assert_eq!(app.message(), Some("1 selected"));
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some("{")
    ));
    app.handle_key(KeyCode::Down, KeyModifiers::CONTROL | KeyModifiers::SHIFT);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some("{\n ")
    ));

    // Ctrl+Shift+End extends selection all the way through closing `}`.
    app.handle_key(KeyCode::End, KeyModifiers::CONTROL | KeyModifiers::SHIFT);
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.copy_text().as_deref() == Some(json)
    ));

    app_handle(&mut app, KeyCode::Esc);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn handle_paste_supports_multiline_body_and_single_line_sanitized_inputs() {
    let (mut app, dir) = app_with_body("");

    // 1. Body editor preserves multi-line paste.
    app_handle(&mut app, KeyCode::Char('b'));
    app.handle_paste("{\r\n  \"a\": 1\r\n}");
    assert!(matches!(
        app.edit_mode(),
        EditMode::Body { editor, .. } if editor.text() == "{\n  \"a\": 1\n}"
    ));
    app_handle(&mut app, KeyCode::Esc);

    // 2. URL editor strips trailing newline and replaces internal newlines with spaces.
    app_handle(&mut app, KeyCode::Char('u'));
    app.handle_paste("/v1\r\n?x=1\n");
    assert!(matches!(
        app.edit_mode(),
        EditMode::Url { value, .. } if value == "https://api.test/items/v1 ?x=1"
    ));
    app_handle(&mut app, KeyCode::Esc);

    // 3. Kv header editor sanitizes newlines.
    app_handle(&mut app, KeyCode::Char('1'));
    app_handle(&mut app, KeyCode::Char('a'));
    app.handle_paste("X-Key:\nval\r\n");
    assert!(matches!(
        app.edit_mode(),
        EditMode::Kv { value, .. } if value == "X-Key: val"
    ));
    app_handle(&mut app, KeyCode::Esc);

    // 4. Filter input sanitizes newlines.
    app_handle(&mut app, KeyCode::Char('/'));
    app.handle_paste("po\nst\r\n");
    assert_eq!(app.filter(), "po st");
    app_handle(&mut app, KeyCode::Esc);
    app_handle(&mut app, KeyCode::Esc);

    // 5. AddDialog Input sanitizes newlines.
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    // Use open_add_dialog directly or Space on List:
    app.open_add_dialog();
    app_handle(&mut app, KeyCode::Enter);
    app.handle_paste("new\nreq\n");
    assert!(matches!(
        app.add_dialog(),
        Some(AddStep::Input { value, .. }) if value == "new req"
    ));

    fs::remove_dir_all(&dir).ok();
}
