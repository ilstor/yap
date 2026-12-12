use super::*;
use crate::model::{BodyLang, Environment};
use crate::ui::Theme;
use ratatui::style::Color;

fn env_with_user() -> Environment {
    let mut env = Environment::new("dev");
    env.set("user_id", "42");
    env.set("name", "alice");
    env
}

fn concat_spans(spans: &[Span<'_>]) -> String {
    spans.iter().map(|s| s.content.as_ref()).collect()
}

fn style_at_char(spans: &[Span<'_>], target_col: usize) -> Option<Style> {
    let mut col = 0;
    for span in spans {
        let len = span.content.chars().count();
        if target_col >= col && target_col < col + len {
            return Some(span.style);
        }
        col += len;
    }
    None
}

#[test]
fn all_themes_define_distinct_readable_syntax_and_overlay_styles() {
    for theme in Theme::ALL {
        let p = theme.palette();
        assert_ne!(p.syn_key, Style::default(), "{theme:?}");
        assert_ne!(p.syn_string, Style::default(), "{theme:?}");
        assert_ne!(p.syn_number, Style::default(), "{theme:?}");
        assert_ne!(p.syn_bool_null, Style::default(), "{theme:?}");
        assert_ne!(p.syn_keyword, Style::default(), "{theme:?}");
        assert_ne!(p.syn_comment, Style::default(), "{theme:?}");
        assert_ne!(p.syn_punct, Style::default(), "{theme:?}");
        assert_ne!(p.indent_guide, Style::default(), "{theme:?}");
        assert_ne!(p.indent_guide_active, Style::default(), "{theme:?}");
        assert_ne!(p.bracket_match, Style::default(), "{theme:?}");
        assert_ne!(p.selection, Style::default(), "{theme:?}");
        assert_ne!(p.cursor_secondary, Style::default(), "{theme:?}");
        assert_ne!(p.cursor, p.cursor_secondary, "{theme:?}");

        if matches!(theme, Theme::Norton | Theme::Borland) {
            for s in [
                p.syn_key,
                p.syn_string,
                p.syn_number,
                p.syn_bool_null,
                p.syn_keyword,
                p.syn_comment,
                p.syn_punct,
                p.indent_guide,
                p.indent_guide_active,
            ] {
                assert_ne!(s.fg, Some(Color::Blue), "{theme:?} low contrast on blue bg");
                assert_ne!(
                    s.fg,
                    Some(Color::DarkGray),
                    "{theme:?} dark gray unreadable on blue bg"
                );
            }
        }
    }
}

#[test]
fn detect_body_lang_uses_declared_lang_content_type_and_sniff() {
    let plain = vec!["hello world".to_string()];
    assert_eq!(detect_body_lang(BodyLang::Json, None, &plain), SyntaxLang::Json);
    assert_eq!(
        detect_body_lang(BodyLang::Text, Some("application/problem+json"), &plain),
        SyntaxLang::Json
    );
    let jsonish = vec!["".to_string(), "  {\"a\": 1}".to_string()];
    assert_eq!(detect_body_lang(BodyLang::Text, None, &jsonish), SyntaxLang::Json);
    let arr = vec!["[1, 2]".to_string()];
    assert_eq!(detect_body_lang(BodyLang::Text, None, &arr), SyntaxLang::Json);
    assert_eq!(detect_body_lang(BodyLang::Text, Some("text/plain"), &plain), SyntaxLang::Plain);
}

#[test]
fn json_highlighter_handles_keys_values_templates_and_malformed_edits() {
    let p = Theme::Dracula.palette();
    let env = env_with_user();
    let mut state = BlockState::Normal;

    let line = r#"{"id": {{user_id}}, "name": "{{name}}", "bad": {{missing}}, "ok": true, "z": null, "n": -1.5e2}"#;
    let spans = highlight_line(line, SyntaxLang::Json, &mut state, Some(&env), &p);
    assert_eq!(concat_spans(&spans), line);
    assert_eq!(state, BlockState::Normal);

    // `"id"` is a key, `:` is punct, `{{user_id}}` is valid var, `{{name}}` is valid inside quotes.
    assert_eq!(style_at_char(&spans, 1), Some(p.syn_key));
    assert_eq!(style_at_char(&spans, 5), Some(p.syn_punct));
    assert_eq!(style_at_char(&spans, 9), Some(p.var_valid));
    assert_eq!(style_at_char(&spans, 28), Some(p.syn_string)); // opening quote of "{{name}}"
    assert_eq!(style_at_char(&spans, 31), Some(p.var_valid)); // inside {{name}}
    assert_eq!(style_at_char(&spans, 49), Some(p.var_invalid)); // {{missing}}
    assert_eq!(style_at_char(&spans, 67), Some(p.syn_bool_null)); // true
    assert_eq!(style_at_char(&spans, 79), Some(p.syn_bool_null)); // null
    assert_eq!(style_at_char(&spans, 91), Some(p.syn_number)); // -1.5e2

    // Incomplete/malformed JSON while editing should not panic or drop text.
    let broken = r#"  "unterminated: \"esc "#;
    let broken_spans = highlight_line(broken, SyntaxLang::Json, &mut state, None, &p);
    assert_eq!(concat_spans(&broken_spans), broken);
    assert_eq!(style_at_char(&broken_spans, 2), Some(p.syn_string));
}

#[test]
fn js_and_global_highlighting_track_multiline_comments_and_at_vars() {
    let p = Theme::Dracula.palette();
    let lines = vec![
        "@base = https://api.example.com/{{user_id}}".to_string(),
        "/* start comment".to_string(),
        "   still in comment".to_string(),
        "   end */ const x = 0xff; // tail".to_string(),
        "return x === undefined ? 'a' : `b`;".to_string(),
    ];

    assert_eq!(block_state_before_row(&lines, SyntaxLang::Global, 0), BlockState::Normal);
    assert_eq!(block_state_before_row(&lines, SyntaxLang::Global, 2), BlockState::InBlockComment);
    assert_eq!(block_state_before_row(&lines, SyntaxLang::Global, 4), BlockState::Normal);
    assert_eq!(block_state_before_row(&lines, SyntaxLang::Json, 2), BlockState::Normal);

    let env = env_with_user();
    let mut state = BlockState::Normal;
    let row0 = highlight_line(&lines[0], SyntaxLang::Global, &mut state, Some(&env), &p);
    assert_eq!(style_at_char(&row0, 0), Some(p.syn_key)); // @base
    assert_eq!(style_at_char(&row0, 6), Some(p.syn_punct)); // =
    assert_eq!(style_at_char(&row0, 10), Some(Style::default())); // https:// NOT a // comment
    assert_eq!(style_at_char(&row0, 34), Some(p.var_valid)); // {{user_id}}

    let row1 = highlight_line(&lines[1], SyntaxLang::Global, &mut state, None, &p);
    assert_eq!(state, BlockState::InBlockComment);
    assert_eq!(style_at_char(&row1, 0), Some(p.syn_comment));

    let row2 = highlight_line(&lines[2], SyntaxLang::Global, &mut state, None, &p);
    assert_eq!(state, BlockState::InBlockComment);
    assert_eq!(style_at_char(&row2, 5), Some(p.syn_comment));

    let row3 = highlight_line(&lines[3], SyntaxLang::Global, &mut state, None, &p);
    assert_eq!(state, BlockState::Normal);
    assert_eq!(style_at_char(&row3, 3), Some(p.syn_comment));
    assert_eq!(style_at_char(&row3, 10), Some(p.syn_keyword)); // const
    assert_eq!(style_at_char(&row3, 20), Some(p.syn_number)); // 0xff
    assert_eq!(style_at_char(&row3, 27), Some(p.syn_comment)); // // tail

    let row4 = highlight_line(&lines[4], SyntaxLang::Js, &mut state, None, &p);
    assert_eq!(style_at_char(&row4, 0), Some(p.syn_keyword)); // return
    assert_eq!(style_at_char(&row4, 13), Some(p.syn_bool_null)); // undefined
    assert_eq!(style_at_char(&row4, 25), Some(p.syn_string)); // 'a'
    assert_eq!(style_at_char(&row4, 31), Some(p.syn_string)); // `b`
}

#[test]
fn indent_step_and_guides_handle_two_four_blank_bridging_and_brackets() {
    let two_space: Vec<String> = [
        "{",
        "  \"user\": {",
        "    \"name\": \"alice\",",
        "",
        "    \"tags\": [",
        "      \"a\"",
        "    ]",
        "  }",
        "}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(detect_indent_step(&two_space), 2);

    let four_space: Vec<String> = [
        "function demo() {",
        "    /* comment",
        "     * aligned star",
        "     */",
        "    if (ok) {",
        "        return 1;",
        "    }",
        "}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(detect_indent_step(&four_space), 4);

    // Cursor inside `"user"` object (on blank line row 3): active scope is (1, 7) at col 2.
    let info = compute_indent_guides(&two_space, Some((3, 0)));
    assert_eq!(info.step, 2);
    assert_eq!(info.active_guide_col, Some(2));
    assert_eq!(info.active_range, Some((1, 7)));
    assert_eq!(info.matching_brackets, None);
    // Blank line row 3 bridges indent 4 -> guides at col 0 (inactive) and col 2 (active).
    assert_eq!(
        info.guide_columns_for_line(&two_space, 3),
        vec![(0, false), (2, true)]
    );
    assert_eq!(
        info.guide_columns_for_line(&two_space, 5),
        vec![(0, false), (2, true), (4, false)]
    );

    // Cursor immediately after closing `]` on row 6 col 5 matches `[` on row 4 col 12.
    let on_bracket = compute_indent_guides(&two_space, Some((6, 5)));
    assert_eq!(on_bracket.matching_brackets, Some(((4, 12), (6, 4))));

    // Brackets inside strings do not match structural brackets.
    let with_str_bracket = vec!["{\"url\": \"/{id}\"}".to_string()];
    let str_info = compute_indent_guides(&with_str_bracket, Some((0, 0)));
    assert_eq!(str_info.matching_brackets, Some(((0, 0), (0, 15))));
    let inside_str = compute_indent_guides(&with_str_bracket, Some((0, 10)));
    assert_eq!(inside_str.matching_brackets, None);
}

#[test]
fn style_editor_line_composites_layers_scroll_eol_cursor_and_utf8() {
    let p = Theme::Dracula.palette();
    let env = env_with_user();
    let mut state = BlockState::Normal;

    // Leading spaces with guide, key, value, and EOL cursor.
    let line = "    \"é\": \"{{name}}\"";
    let guides = [(0, false), (2, true)];
    let selections = [(5, 9)];
    let secondary = [6usize];
    let brackets = [4usize];
    let char_len = line.chars().count();

    let overlay = EditorLineOverlay {
        selections: &selections,
        cursor_col: Some(char_len),
        secondary_cursors: &secondary,
        indent_guides: &guides,
        matching_brackets: &brackets,
        scroll_x: 0,
        width: 0,
    };
    let spans = style_editor_line(line, SyntaxLang::Json, &mut state, &env, &p, &overlay);
    let rendered = concat_spans(&spans);
    assert_eq!(rendered, "│ │ \"é\": \"{{name}}\" ");
    assert_eq!(style_at_char(&spans, 0), Some(p.indent_guide));
    assert_eq!(style_at_char(&spans, 2), Some(p.indent_guide_active));
    assert_eq!(style_at_char(&spans, 4), Some(p.syn_key.patch(p.bracket_match)));
    assert_eq!(style_at_char(&spans, 5), Some(p.syn_key.patch(p.selection)));
    assert_eq!(style_at_char(&spans, 6), Some(p.cursor_secondary));
    assert_eq!(style_at_char(&spans, 11), Some(p.var_valid));
    assert_eq!(style_at_char(&spans, char_len), Some(p.cursor));

    // Horizontal scroll slices cleanly and still preserves EOL cursor within viewport.
    let scrolled = EditorLineOverlay {
        cursor_col: Some(char_len),
        scroll_x: 10,
        width: 12,
        ..Default::default()
    };
    let scrolled_spans = style_editor_line(line, SyntaxLang::Json, &mut state, &env, &p, &scrolled);
    assert_eq!(concat_spans(&scrolled_spans), "{{name}}\" ");
    assert_eq!(style_at_char(&scrolled_spans, 9), Some(p.cursor));

    // Blank line with bridged indent guides renders `│` even on an empty string.
    let blank_guides = [(0, false), (2, true)];
    let blank_overlay = EditorLineOverlay {
        cursor_col: Some(0),
        indent_guides: &blank_guides,
        ..Default::default()
    };
    let blank_spans = style_editor_line("", SyntaxLang::Json, &mut state, &env, &p, &blank_overlay);
    assert_eq!(concat_spans(&blank_spans), "│ │");
    assert_eq!(style_at_char(&blank_spans, 0), Some(p.cursor));
    assert_eq!(style_at_char(&blank_spans, 2), Some(p.indent_guide_active));
}
