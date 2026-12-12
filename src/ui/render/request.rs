use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::super::app::{
    App, EditMode, HitMap, Pane, RequestTab, ScrollbarTarget, TextTarget, clamp_editor_scroll,
    compute_scrollbar_hit, line_number_gutter_width,
};
use super::super::highlight::{
    EditorLineOverlay, SyntaxLang, block_state_before_row, compute_indent_guides,
    detect_body_lang, style_editor_line,
};
use super::super::theme::ThemePalette;
use super::request_tabs::{
    render_request_body, render_request_global, render_request_headers, render_request_resolved,
    render_request_script,
};
use super::widgets::{cursor_spans, draw_scrollbar, focused, panel, wrapped_line_count};
use crate::model::{Auth, BodyLang};

pub(super) fn draw_request(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    hit.request_area = area;

    let Some(entry) = app.selected_entry() else {
        let block = panel("details".to_string(), focused(app, Pane::Request), palette);
        frame.render_widget(Paragraph::new("").block(block), area);
        return;
    };

    let header_count =
        entry.request.headers.len() + usize::from(!matches!(entry.request.auth, Auth::None));
    let body_label = if let Some(bf) = &entry.body_file {
        if bf.resolve_variables {
            "2 Body (<@file)".to_string()
        } else {
            "2 Body (<file)".to_string()
        }
    } else if entry.request.body.is_some() {
        "2 Body (JSON)".to_string()
    } else {
        "2 Body".to_string()
    };

    let pre_label = if entry.pre_scripts.is_empty() {
        "3 Pre".to_string()
    } else {
        "3 Pre •".to_string()
    };
    let post_label = if entry.post_scripts.is_empty() {
        "4 Post".to_string()
    } else {
        "4 Post •".to_string()
    };
    let (g_vars, g_scripts) = app.current_file_global_setup();
    let global_label = if g_vars.is_empty() && g_scripts.is_empty() && app.session_globals().is_empty()
    {
        "5 Global".to_string()
    } else {
        "5 Global •".to_string()
    };

    let tab_labels = [
        (RequestTab::Headers, format!("1 Headers ({header_count})")),
        (RequestTab::Body, body_label),
        (RequestTab::Pre, pre_label),
        (RequestTab::Post, post_label),
        (RequestTab::Global, global_label),
        (RequestTab::Resolved, "6 Resolved".to_string()),
    ];

    let mut title_spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut tab_x = area.x.saturating_add(2);
    let max_x = area.x.saturating_add(area.width.saturating_sub(1));
    for (idx, (tab, label)) in tab_labels.into_iter().enumerate() {
        if idx > 0 {
            title_spans.push(Span::styled(" │ ", palette.muted));
            tab_x = tab_x.saturating_add(3);
        }
        let (text, style) = if tab == app.request_tab() {
            (format!(" {label} "), palette.tab_active)
        } else {
            (label, palette.tab_inactive)
        };
        let width = text.chars().count() as u16;
        if tab_x < max_x {
            let clamped_w = width.min(max_x.saturating_sub(tab_x));
            hit.request_tabs.push((
                Rect {
                    x: tab_x,
                    y: area.y,
                    width: clamped_w,
                    height: 1,
                },
                tab,
            ));
        }
        tab_x = tab_x.saturating_add(width);
        title_spans.push(Span::styled(text, style));
    }
    title_spans.push(Span::raw(" "));

    let editing_in_request = matches!(app.edit_mode(), EditMode::Kv { .. } | EditMode::Body { .. });
    let border_style = if editing_in_request {
        palette.panel_editing
    } else if focused(app, Pane::Request) {
        palette.panel_focused
    } else {
        palette.panel_unfocused
    };
    let block = Block::bordered()
        .title(Line::from(title_spans))
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let env = app.effective_env();

    // Inline multi-line Body / Pre / Post / Global editor mode.
    if let EditMode::Body { target, editor } = app.edit_mode() {
        let badge = match target {
            TextTarget::Body => " EDIT BODY ",
            TextTarget::Pre => " EDIT PRE ",
            TextTarget::Post => " EDIT POST ",
            TextTarget::Global => " EDIT GLOBAL ",
        };
        let [editor_area, hint_area] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        let lines = editor.lines();
        let editor_height = editor_area.height as usize;
        let effective_scroll = if app.body_editor_follow_cursor() {
            clamp_editor_scroll(editor.scroll_y(), editor.row(), lines.len(), editor_height)
        } else {
            let max_scroll = lines.len().saturating_sub(editor_height.max(1));
            editor.scroll_y().min(max_scroll)
        };
        let scrollbar = if editor_area.width >= 2 {
            let track = Rect {
                x: editor_area.x + editor_area.width - 1,
                y: editor_area.y,
                width: 1,
                height: editor_area.height,
            };
            compute_scrollbar_hit(track, effective_scroll, lines.len(), editor_height)
        } else {
            None
        };
        let text_area = if scrollbar.is_some() {
            Rect {
                width: editor_area.width - 1,
                ..editor_area
            }
        } else {
            editor_area
        };
        let gutter_width = line_number_gutter_width(lines.len());
        let num_width = gutter_width.saturating_sub(3);
        let text_width = (text_area.width as usize).saturating_sub(gutter_width);
        let effective_scroll_x = if app.body_editor_follow_cursor() && text_width > 0 {
            let mut sx = editor.scroll_x();
            let col = editor.col();
            if col < sx {
                sx = col;
            } else if col >= sx + text_width {
                sx = col + 1 - text_width;
            }
            sx
        } else {
            editor.scroll_x()
        };

        hit.body_editor_inner = text_area;
        hit.body_editor_scroll = effective_scroll;
        hit.body_editor_scrollbar = scrollbar;

        let lang = match target {
            TextTarget::Body => {
                let content_type = entry
                    .request
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-type"))
                    .map(|h| h.value.as_str());
                let body_lang = entry.request.body.as_ref().map_or(BodyLang::Text, |b| b.lang);
                detect_body_lang(body_lang, content_type, lines)
            }
            TextTarget::Pre | TextTarget::Post => SyntaxLang::Js,
            TextTarget::Global => SyntaxLang::Global,
        };
        let guide_info = compute_indent_guides(lines, Some((editor.row(), editor.col())));
        let vis_start = effective_scroll;
        let vis_end = (effective_scroll + editor_height.max(1)).min(lines.len());
        let mut block_state = block_state_before_row(lines, lang, vis_start);

        let primary_idx = editor.primary_index();
        let primary_sel = editor.primary_selection();
        let selections = editor.selections();

        let mut rendered_lines: Vec<Line<'static>> = Vec::with_capacity(vis_end - vis_start);
        for row_idx in vis_start..vis_end {
            let line_str = &lines[row_idx];
            let line_len = line_str.chars().count();
            let has_cursor_on_row = selections.iter().any(|s| s.head.row == row_idx);
            let mut spans = vec![Span::styled(
                format!("{:>width$} │ ", row_idx + 1, width = num_width),
                if has_cursor_on_row {
                    palette.line_num_active
                } else {
                    palette.line_num_inactive
                },
            )];

            let mut sel_ranges: Vec<(usize, usize)> = Vec::new();
            let mut sec_cols: Vec<usize> = Vec::new();
            for (idx, sel) in selections.iter().enumerate() {
                if idx != primary_idx && sel.head.row == row_idx {
                    sec_cols.push(sel.head.col);
                }
                if !sel.is_empty() {
                    let (start, end) = sel.range();
                    if row_idx >= start.row && row_idx <= end.row {
                        let (s, e) = if start.row == end.row {
                            (start.col, end.col)
                        } else if row_idx == start.row {
                            (start.col, line_len + 1)
                        } else if row_idx < end.row {
                            (0, line_len + 1)
                        } else {
                            (0, end.col)
                        };
                        if s < e {
                            sel_ranges.push((s, e));
                        }
                    }
                }
            }

            let cursor_col = (primary_sel.head.row == row_idx).then_some(primary_sel.head.col);
            let guides_for_line = guide_info.guide_columns_for_line(lines, row_idx);
            let mut bracket_cols: Vec<usize> = Vec::new();
            if let Some((b1, b2)) = guide_info.matching_brackets {
                if b1.0 == row_idx {
                    bracket_cols.push(b1.1);
                }
                if b2.0 == row_idx && b2 != b1 {
                    bracket_cols.push(b2.1);
                }
            }

            let overlay = EditorLineOverlay {
                selections: &sel_ranges,
                cursor_col,
                secondary_cursors: &sec_cols,
                indent_guides: &guides_for_line,
                matching_brackets: &bracket_cols,
                scroll_x: effective_scroll_x,
                width: text_width,
            };
            spans.extend(style_editor_line(
                line_str,
                lang,
                &mut block_state,
                env,
                palette,
                &overlay,
            ));
            rendered_lines.push(Line::from(spans));
        }

        frame.render_widget(Paragraph::new(rendered_lines), text_area);
        if let Some(sb) = scrollbar {
            draw_scrollbar(
                frame,
                sb,
                app.active_scrollbar_drag() == Some(ScrollbarTarget::RequestEdit),
                palette,
            );
        }
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(badge, palette.edit_badge),
                Span::raw(" "),
                Span::styled("^C", palette.key_hint),
                Span::raw(" copy  "),
                Span::styled("^X", palette.key_hint),
                Span::raw(" cut  "),
                Span::styled("^V", palette.key_hint),
                Span::raw(" paste  "),
                Span::styled("^G", palette.key_hint),
                Span::raw(" match  "),
                Span::styled("^Z", palette.key_hint),
                Span::raw(" undo  "),
                Span::styled("Esc", palette.key_hint),
                Span::raw(" apply  "),
                Span::styled("^S", palette.key_hint),
                Span::raw(" save"),
            ])),
            hint_area,
        );
        return;
    }

    // Optional inline KV editor prompt at the bottom of the Headers pane.
    let (content_area, kv_prompt_area) = if matches!(app.edit_mode(), EditMode::Kv { .. }) {
        let [top, bottom] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        (top, Some(bottom))
    } else {
        (inner, None)
    };

    let req_focused = focused(app, Pane::Request);
    let (lines, auto_scroll_row) = match app.request_tab() {
        RequestTab::Headers => {
            let cursor = req_focused
                .then_some(app.header_cursor())
                .filter(|_| !entry.request.headers.is_empty());
            (render_request_headers(entry, cursor, env, palette), cursor)
        }
        RequestTab::Body => (render_request_body(entry, env, palette), None),
        RequestTab::Pre => (
            render_request_script(
                entry,
                &entry.pre_scripts,
                "(no pre-request JS — click or press Enter to add)",
                palette,
            ),
            None,
        ),
        RequestTab::Post => (
            render_request_script(
                entry,
                &entry.post_scripts,
                "(no post-response JS — click or press Enter to add)",
                palette,
            ),
            None,
        ),
        RequestTab::Global => (render_request_global(app, palette), None),
        RequestTab::Resolved => (render_request_resolved(app, palette), None),
    };

    let content_height = content_area.height as usize;
    let initial_total = wrapped_line_count(&lines, content_area.width);
    let has_scrollbar =
        initial_total > content_height && content_area.width >= 2 && content_height >= 1;
    let text_area = if has_scrollbar {
        Rect {
            width: content_area.width - 1,
            ..content_area
        }
    } else {
        content_area
    };
    let total_lines = if has_scrollbar {
        wrapped_line_count(&lines, text_area.width)
    } else {
        initial_total
    };
    let max_scroll = total_lines.saturating_sub(content_height) as u16;
    let scroll = match auto_scroll_row {
        Some(row) if app.request_follow_cursor() => {
            row.saturating_sub(content_height.saturating_sub(1)) as u16
        }
        _ => app.request_scroll().min(max_scroll),
    };
    let scrollbar = if has_scrollbar {
        let track = Rect {
            x: content_area.x + content_area.width - 1,
            y: content_area.y,
            width: 1,
            height: content_area.height,
        };
        compute_scrollbar_hit(track, scroll as usize, total_lines, content_height)
    } else {
        None
    };

    hit.request_inner = text_area;
    hit.request_scroll_offset = scroll as usize;
    hit.request_max_scroll = max_scroll;
    hit.request_scrollbar = scrollbar;

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        text_area,
    );
    if let Some(sb) = scrollbar {
        draw_scrollbar(
            frame,
            sb,
            app.active_scrollbar_drag() == Some(ScrollbarTarget::RequestView),
            palette,
        );
    }

    if let (Some(prompt_area), EditMode::Kv { row, value, cursor }) =
        (kv_prompt_area, app.edit_mode())
    {
        let label = match row {
            None => " add header (Name: Value): ",
            Some(_) => " edit header (Name: Value): ",
        };
        let prefix_w = (label.chars().count() as u16).saturating_add(1);
        hit.kv_edit_text = Rect {
            x: prompt_area.x.saturating_add(prefix_w),
            y: prompt_area.y,
            width: prompt_area.width.saturating_sub(prefix_w),
            height: prompt_area.height.min(1),
        };
        let mut spans = vec![
            Span::styled(label, palette.edit_badge),
            Span::raw(" "),
        ];
        spans.extend(cursor_spans(value, *cursor, env, palette));
        frame.render_widget(Paragraph::new(Line::from(spans)), prompt_area);
    }
}
