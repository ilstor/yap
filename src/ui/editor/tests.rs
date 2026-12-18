use super::*;
use crate::ui::clipboard::{Clipboard, MemoryClipboard};

fn type_str(ed: &mut BodyEditor, s: &str) {
    for ch in s.chars() {
        ed.insert_char(ch);
    }
}

#[test]
fn construction_normalizes_newlines_and_clamps_from_lines() {
    let ed = BodyEditor::from_text("a\r\nb\rc", DEFAULT_INDENT_WIDTH);
    assert_eq!(ed.lines(), &["a", "b", "c"]);
    assert_eq!(ed.text(), "a\nb\nc");
    assert_eq!((ed.row(), ed.col()), (0, 0));
    assert_eq!(ed.selection_count(), 1);
    assert!(!ed.has_multi_cursors());
    assert!(!ed.has_selection());

    let clamped = BodyEditor::from_lines(vec!["hi".into()], 99, 99, 99);
    assert_eq!((clamped.row(), clamped.col()), (0, 2));
    assert_eq!(clamped.scroll_y(), 0);

    let empty = BodyEditor::from_lines(vec![], 3, 3, 3);
    assert_eq!(empty.lines(), &[""]);
    assert_eq!((empty.row(), empty.col()), (0, 0));
}

#[test]
fn navigation_and_unicode_char_indexing() {
    let mut ed = BodyEditor::from_text("café\n🚀x", 2);
    ed.move_right(false);
    ed.move_right(false);
    ed.move_right(false);
    assert_eq!((ed.row(), ed.col()), (0, 3));
    ed.move_right(true);
    assert_eq!(ed.copy_text().as_deref(), Some("é"));

    // Extend across line boundary onto emoji line.
    ed.move_right(true);
    ed.move_right(true);
    assert_eq!(ed.copy_text().as_deref(), Some("é\n🚀"));

    // Non-extending right collapses to end of selection; left collapses to start.
    ed.move_right(false);
    assert_eq!((ed.row(), ed.col()), (1, 1));
    assert!(!ed.has_selection());

    ed.move_home(true);
    assert_eq!(ed.copy_text().as_deref(), Some("🚀"));
    ed.move_left(false);
    assert_eq!((ed.row(), ed.col()), (1, 0));
    ed.move_left(false);
    assert_eq!((ed.row(), ed.col()), (0, 4));
    ed.move_end(false);
    assert_eq!((ed.row(), ed.col()), (0, 4));
    ed.move_home(false);
    assert_eq!((ed.row(), ed.col()), (0, 0));

    // Up / Down clamp column cleanly.
    ed.set_cursor(0, 4);
    ed.move_down(false);
    assert_eq!((ed.row(), ed.col()), (1, 2));
    ed.move_up(false);
    assert_eq!((ed.row(), ed.col()), (0, 2));
}

#[test]
fn word_navigation_and_paging() {
    let mut ed = BodyEditor::from_text("  foo.bar  baz", 2);
    ed.move_word_right(false);
    assert_eq!(ed.col(), 5);
    ed.move_word_right(false);
    assert_eq!(ed.col(), 6);
    ed.move_word_right(false);
    assert_eq!(ed.col(), 9);
    ed.move_word_right(true);
    assert_eq!(ed.copy_text().as_deref(), Some("  baz"));

    ed.move_word_left(false);
    assert_eq!(ed.col(), 11);
    ed.move_word_left(false);
    assert_eq!(ed.col(), 6);

    let lines: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
    let mut paged = BodyEditor::from_lines(lines, 0, 2, 0);
    paged.page_down(5, false);
    assert_eq!(paged.row(), 5);
    paged.page_up(3, false);
    assert_eq!(paged.row(), 2);
    paged.select_all();
    assert!(paged.has_selection());
    assert_eq!(paged.primary_selection().start(), Position::new(0, 0));
}

#[test]
fn select_next_occurrence_wraps_skips_and_unselects_in_order() {
    let mut ed = BodyEditor::from_text("foo bar\nfoo baz\nfoo qux", 2);
    // Start on second line's "foo".
    ed.set_cursor(1, 1);
    assert_eq!(ed.select_next_occurrence(), Some(1));
    assert_eq!(ed.copy_text().as_deref(), Some("foo"));

    // Next selects row 2 "foo".
    assert_eq!(ed.select_next_occurrence(), Some(2));
    assert_eq!(ed.primary_selection().start(), Position::new(2, 0));

    // Next wraps around to row 0 "foo".
    assert_eq!(ed.select_next_occurrence(), Some(3));
    assert_eq!(ed.primary_selection().start(), Position::new(0, 0));

    // All occurrences selected -> None.
    assert_eq!(ed.select_next_occurrence(), None);

    // Ctrl+U removes most recently added (row 0), leaving row 2 as primary.
    assert!(ed.unselect_last_occurrence());
    assert_eq!(ed.selection_count(), 2);
    assert_eq!(ed.primary_selection().start(), Position::new(2, 0));

    // Ctrl+U removes row 2, leaving original row 1.
    assert!(ed.unselect_last_occurrence());
    assert_eq!(ed.selection_count(), 1);
    assert_eq!(ed.primary_selection().start(), Position::new(1, 0));
    assert!(!ed.unselect_last_occurrence());

    // Isolated whitespace cursor (not touching any word) returns None.
    let mut ws = BodyEditor::from_text("foo   bar", 2);
    ws.set_cursor(0, 4);
    assert_eq!(ws.select_next_occurrence(), None);
}

#[test]
fn selection_can_start_from_json_brace_and_extend_freely() {
    let json = "{\n  \"a\": {\n    \"x\": 1\n  }\n}";
    let mut ed = BodyEditor::from_text(json, 2);

    // Ctrl+G on opening `{` selects `{`, can match next `{`, and can extend freely.
    ed.set_cursor(0, 0);
    assert_eq!(ed.select_next_occurrence(), Some(1));
    assert_eq!(ed.copy_text().as_deref(), Some("{"));
    assert_eq!(ed.select_next_occurrence(), Some(2));
    assert_eq!(ed.selection_count(), 2);
    assert!(ed.unselect_last_occurrence());

    // Extend from `{` to end of JSON document via Ctrl+Shift+End equivalent.
    ed.move_doc_end(true);
    assert_eq!(ed.copy_text().as_deref(), Some(json));

    // extend_selection_to works forward from `{` and backward from `}`.
    ed.set_cursor(0, 0);
    ed.extend_selection_to(4, 1);
    assert_eq!(ed.copy_text().as_deref(), Some(json));

    ed.set_cursor(4, 1);
    ed.extend_selection_to(0, 0);
    assert_eq!(ed.copy_text().as_deref(), Some(json));

    // move_doc_start with extend selects back to `{`.
    ed.set_cursor(2, 4);
    ed.move_doc_start(true);
    assert_eq!(ed.copy_text().as_deref(), Some("{\n  \"a\": {\n    "));
}

#[test]
fn adjacent_occurrences_stay_distinct_and_collapse_to_primary() {
    let mut ed = BodyEditor::from_text("aaaa", 2);
    ed.set_cursor(0, 0);
    ed.move_right(true);
    ed.move_right(true);
    assert_eq!(ed.select_next_occurrence(), Some(2));
    assert_eq!(ed.selections().len(), 2);
    assert_eq!(ed.primary_selection().range(), (Position::new(0, 2), Position::new(0, 4)));

    ed.insert_char('X');
    assert_eq!(ed.text(), "XX");
    assert_eq!(ed.selections().len(), 2);

    assert!(ed.collapse_to_primary());
    assert!(!ed.has_multi_cursors());
    assert_eq!(ed.col(), 2);
    assert!(!ed.collapse_to_primary());
}

#[test]
fn multi_cursor_editing_same_line_and_multiline_undo_redo() {
    let mut ed = BodyEditor::from_text("id = 1, id = 2, id = 3", 2);
    ed.set_cursor(0, 0);
    assert_eq!(ed.select_next_occurrence(), Some(1));
    assert_eq!(ed.select_next_occurrence(), Some(2));
    assert_eq!(ed.select_next_occurrence(), Some(3));

    type_str(&mut ed, "uid");
    assert_eq!(ed.text(), "uid = 1, uid = 2, uid = 3");
    assert_eq!(ed.selection_count(), 3);

    // Multi-cursor edits do not coalesce across keystrokes.
    assert!(ed.undo());
    assert_eq!(ed.text(), "ui = 1, ui = 2, ui = 3");
    assert!(ed.undo());
    assert_eq!(ed.text(), "u = 1, u = 2, u = 3");
    assert!(ed.undo());
    assert_eq!(ed.text(), "id = 1, id = 2, id = 3");
    assert_eq!(ed.selection_count(), 3);
    assert!(ed.redo());
    assert_eq!(ed.text(), "u = 1, u = 2, u = 3");
}

#[test]
fn auto_indent_and_two_space_indent_dedent() {
    let mut ed = BodyEditor::from_text("{", 2);
    ed.set_cursor(0, 1);
    ed.insert_newline();
    assert_eq!(ed.text(), "{\n  ");
    assert_eq!((ed.row(), ed.col()), (1, 2));

    type_str(&mut ed, "\"items\": [");
    ed.insert_newline();
    assert_eq!(ed.text(), "{\n  \"items\": [\n    ");
    assert_eq!((ed.row(), ed.col()), (2, 4));

    // Plain line keeps existing indent.
    type_str(&mut ed, "1");
    ed.insert_newline();
    assert_eq!(ed.text(), "{\n  \"items\": [\n    1\n    ");

    // Empty caret Tab inserts 2 spaces; Shift+Tab dedents.
    ed.indent();
    assert_eq!(ed.lines()[3], "      ");
    ed.dedent();
    assert_eq!(ed.lines()[3], "    ");

    // Selection spanning multiple lines (excluding trailing col 0) indents touched lines.
    let mut block = BodyEditor::from_text("a\nb\nc", 2);
    block.set_cursor(0, 0);
    block.move_down(true);
    block.move_down(true);
    block.indent();
    assert_eq!(block.text(), "  a\n  b\nc");
    block.dedent();
    assert_eq!(block.text(), "a\nb\nc");

    // Tab dedent removes 1 leading tab.
    let mut tabbed = BodyEditor::from_text("\tx", 2);
    tabbed.dedent();
    assert_eq!(tabbed.text(), "x");
}

#[test]
fn copy_cut_paste_and_memory_clipboard() {
    let mut cb = MemoryClipboard::new();
    let mut ed = BodyEditor::from_text("alpha\nbeta\ngamma", 2);
    ed.set_cursor(1, 2);

    // Empty selection copies current line.
    let line = ed.copy_text().unwrap();
    cb.set_text(&line).unwrap();
    assert_eq!(cb.get_text().unwrap(), "beta");

    // Empty selection cut deletes current line as a single undo step.
    assert_eq!(ed.cut_text().as_deref(), Some("beta"));
    assert_eq!(ed.text(), "alpha\ngamma");
    assert!(ed.undo());
    assert_eq!(ed.text(), "alpha\nbeta\ngamma");

    // Multi-cursor 1-to-1 line paste + full paste.
    let mut mc = BodyEditor::from_text("x = _\nx = _", 2);
    mc.set_cursor(0, 4);
    assert_eq!(mc.select_next_occurrence(), Some(1));
    assert_eq!(mc.select_next_occurrence(), Some(2));
    mc.paste("10\r\n20");
    assert_eq!(mc.text(), "x = 10\nx = 20");
    assert!(mc.undo());
    assert_eq!(mc.text(), "x = _\nx = _");

    // Mismatched line count pastes full normalized text at each cursor.
    mc.paste("A\rB\r\nC");
    assert_eq!(mc.text(), "x = A\nB\nC\nx = A\nB\nC");
}

#[test]
fn coalesced_single_cursor_undo_redo_and_cap() {
    let mut ed = BodyEditor::from_text("", 2);
    type_str(&mut ed, "hello");
    assert_eq!(ed.text(), "hello");
    // Coalesced into 1 undo step.
    assert!(ed.undo());
    assert_eq!(ed.text(), "");
    assert!(!ed.undo());
    assert!(ed.redo());
    assert_eq!(ed.text(), "hello");

    // Cursor move breaks coalescing.
    ed.move_left(false);
    ed.move_right(false);
    type_str(&mut ed, "!");
    assert_eq!(ed.text(), "hello!");
    assert!(ed.undo());
    assert_eq!(ed.text(), "hello");

    // Consecutive backspaces coalesce, even across line boundary.
    let mut bs = BodyEditor::from_text("ab\ncd", 2);
    bs.set_cursor(1, 1);
    bs.backspace();
    bs.backspace();
    bs.backspace();
    assert_eq!(bs.text(), "ad");
    assert!(bs.undo());
    assert_eq!(bs.text(), "ab\ncd");

    // History cap ~200 entries.
    let mut capped = BodyEditor::from_text("", 2);
    for i in 0..250 {
        capped.insert_char(if i % 2 == 0 { 'a' } else { 'b' });
        capped.move_end(false);
    }
    let mut undos = 0;
    while capped.undo() {
        undos += 1;
    }
    assert_eq!(undos, 200);
}

#[test]
fn backspace_and_delete_edge_cases() {
    let mut ed = BodyEditor::from_text("aé\nbc", 2);
    ed.set_cursor(0, 2);
    ed.delete();
    assert_eq!(ed.text(), "aébc");
    ed.backspace();
    assert_eq!(ed.text(), "abc");
    ed.set_cursor(0, 0);
    ed.backspace();
    assert_eq!(ed.text(), "abc");
    ed.set_cursor(0, 3);
    ed.delete();
    assert_eq!(ed.text(), "abc");

    // Empty buffer copy/cut returns None.
    let mut empty = BodyEditor::from_text("", 2);
    assert_eq!(empty.copy_text(), None);
    assert_eq!(empty.cut_text(), None);

    // Cutting all lines via multi-cursor empty carets leaves [""] and undoes cleanly.
    let mut cut_all = BodyEditor::from_text("row0\nrow1", 2);
    cut_all.set_cursor(0, 0);
    cut_all.move_right(true);
    cut_all.move_right(true);
    cut_all.move_right(true);
    // Select "row" on both lines, then collapse? Instead select "row" on both, move_left to carets:
    assert_eq!(cut_all.select_next_occurrence(), Some(2));
    cut_all.move_left(false);
    assert_eq!(cut_all.cut_text().as_deref(), Some("row0\nrow1"));
    assert_eq!(cut_all.lines(), &[""]);
    assert!(cut_all.undo());
    assert_eq!(cut_all.text(), "row0\nrow1");
}

#[test]
fn viewport_sync_tracks_vertical_and_horizontal_scroll() {
    let mut ed = BodyEditor::from_text("0123456789abcdef\n1\n2\n3\n4\n5", 2);
    ed.set_cursor(0, 16);
    ed.sync_viewport(3, 10);
    assert_eq!(ed.scroll_y(), 0);
    assert_eq!(ed.scroll_x(), 7);

    ed.set_cursor(0, 2);
    ed.sync_viewport(3, 10);
    assert_eq!(ed.scroll_x(), 2);

    ed.set_cursor(5, 0);
    ed.sync_viewport(3, 10);
    assert_eq!(ed.scroll_x(), 0);
    assert_eq!(ed.scroll_y(), 3);

    ed.set_scroll_y(99);
    assert_eq!(ed.scroll_y(), 5);
}
