//! Postman-style TUI drawing. Reads `App`, writes widgets — no state changes here.

use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::app::{
    AddKind, AddModalHitMap, AddStep, App, CollapsibleHit, EditMode, Entry, EnvModalHitMap,
    HitMap, METHODS, MethodModalHitMap, Pane, RequestTab, ResponseTab, RowKind, ScrollbarHit,
    ScrollbarTarget, TextTarget, ThemeModalHitMap, clamp_editor_scroll, compute_scrollbar_hit,
    compute_split_heights, line_number_gutter_width,
};
use super::theme::{Theme, ThemePalette};
use crate::fmt;
use crate::model::{Auth, AuthLocation, BodyKind, Environment, ResponseRecord};
use crate::script;
use crate::template::{self, VarStatus};

pub fn draw(frame: &mut Frame, app: &App) -> HitMap {
    let mut hit = HitMap::default();
    let palette = app.theme().palette();
    let area = frame.area();
    if palette.base != Style::new() {
        frame.render_widget(Block::default().style(palette.base), area);
    }
    let [top_area, body_area, status_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(area);

    let (list_area, right_area) = if app.sidebar_collapsed() {
        (None, body_area)
    } else {
        let width = sidebar_width(app, body_area.width);
        let [list_area, right_area] =
            Layout::horizontal([Constraint::Length(width), Constraint::Min(30)]).areas(body_area);
        (Some(list_area), right_area)
    };

    let [url_area, split_container] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(1),
    ])
    .areas(right_area);

    let (req_h, sep_h, resp_h) =
        compute_split_heights(split_container.height, app.request_split_ratio());
    let [request_area, separator_area, response_area] = Layout::vertical([
        Constraint::Length(req_h),
        Constraint::Length(sep_h),
        Constraint::Length(resp_h),
    ])
    .areas(split_container);

    hit.split_container = split_container;
    hit.pane_separator = separator_area;

    draw_top_bar(frame, app, top_area, &mut hit, &palette);
    if let Some(list_area) = list_area {
        draw_list(frame, app, list_area, &mut hit, &palette);
    }
    draw_url_bar(frame, app, url_area, &mut hit, &palette);
    draw_request(frame, app, request_area, &mut hit, &palette);
    draw_pane_separator(frame, app, separator_area, &palette);
    draw_response(frame, app, response_area, &mut hit, &palette);
    draw_status(frame, app, status_area, &palette);

    if app.env_picker_open() {
        draw_env_picker(frame, app, area, &mut hit, &palette);
    }
    if app.theme_picker_open() {
        draw_theme_picker(frame, app, area, &mut hit, &palette);
    }
    if app.method_picker_open() {
        draw_method_picker(frame, app, area, &mut hit, &palette);
    }
    if app.add_dialog_open() {
        draw_add_dialog(frame, app, area, &mut hit, &palette);
    }

    hit
}

fn focused(app: &App, pane: Pane) -> bool {
    app.focus() == pane
}

fn draw_pane_separator(frame: &mut Frame, app: &App, area: Rect, palette: &ThemePalette) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let style = if app.is_dragging_separator() {
        palette.pane_separator_dragging
    } else {
        palette.pane_separator
    };
    let handle = " ═══ ";
    let w = area.width as usize;
    let handle_len = handle.chars().count();
    let line_text = if w <= handle_len {
        "─".repeat(w)
    } else {
        let side = w - handle_len;
        let left = side / 2;
        let right = side - left;
        format!("{}{}{}", "─".repeat(left), handle, "─".repeat(right))
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(line_text, style))),
        area,
    );
}

fn sidebar_width(app: &App, total_width: u16) -> u16 {
    const MIN_SIDEBAR: u16 = 26;
    const MAX_SIDEBAR: u16 = 46;
    const MIN_RIGHT_PANE: u16 = 30;

    let max_allowed = total_width
        .saturating_sub(MIN_RIGHT_PANE)
        .clamp(MIN_SIDEBAR.min(total_width), MAX_SIDEBAR);
    let min_allowed = MIN_SIDEBAR.min(max_allowed);

    let max_row_w = app
        .rows()
        .iter()
        .map(|row| match row.kind {
            RowKind::ParentDir => 4, // " .. "
            RowKind::Dir => 2 + row.label.chars().count() + 1, // " " + label + "/"
            RowKind::File => 2 + row.label.chars().count(),
            RowKind::Request => {
                // "▸" + 6-char method + " " + label + optional " *" + optional " [js]"
                8 + row.label.chars().count()
                    + if row.dirty { 2 } else { 0 }
                    + if row.has_scripts { 5 } else { 0 }
            }
        })
        .max()
        .unwrap_or(20);

    // +2 for left/right borders, +1 for breathing room
    (max_row_w as u16).saturating_add(3).clamp(min_allowed, max_allowed)
}

fn panel(title: String, is_focused: bool, palette: &ThemePalette) -> Block<'static> {
    let block = Block::bordered().title(format!(" {title} "));
    if is_focused {
        block.border_style(palette.panel_focused)
    } else {
        block.border_style(palette.panel_unfocused)
    }
}

fn cursor_spans(
    text: &str,
    cursor: usize,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Span<'static>> {
    let base = highlight_template_spans(text, env, palette);
    let cursor_style = palette.cursor;
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut placed = false;

    for span in base {
        let style = span.style;
        let chars: Vec<char> = span.content.chars().collect();
        let len = chars.len();
        if !placed && cursor < pos + len {
            let offset = cursor - pos;
            if offset > 0 {
                out.push(Span::styled(
                    chars[..offset].iter().collect::<String>(),
                    style,
                ));
            }
            out.push(Span::styled(chars[offset].to_string(), cursor_style));
            if offset + 1 < len {
                out.push(Span::styled(
                    chars[offset + 1..].iter().collect::<String>(),
                    style,
                ));
            }
            placed = true;
        } else {
            out.push(span);
        }
        pos += len;
    }
    if !placed {
        out.push(Span::styled(" ".to_string(), cursor_style));
    }
    out
}

fn draw_top_bar(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    if palette.top_bar != Style::new() {
        frame.render_widget(Block::default().style(palette.top_bar), area);
    }
    let (toggle_text, toggle_style) = if app.sidebar_collapsed() {
        (" [▸ collections] ", palette.sidebar_toggle_collapsed)
    } else {
        (" [◂] ", palette.sidebar_toggle_expanded)
    };
    let toggle_w = toggle_text.chars().count() as u16;

    let mode_tag = if app.is_workspace() { ".http" } else { "store" };
    let title_text = format!(
        " yap {} ({mode_tag}) · {}",
        crate::VERSION_LABEL,
        app.source_label()
    );

    let theme_text = format!(" [ Theme: {} ] ", app.theme().name());
    let (env_text, env_style) = match app.env_name() {
        Some(name) => (
            format!(" [ Env: {name} ({} vars) ] ", app.variable_count()),
            palette.env_badge_active,
        ),
        None => (" [ Env: none ] ".to_string(), palette.env_badge_none),
    };

    let [toggle_area, title_area, theme_area, right_area] = Layout::horizontal([
        Constraint::Length(toggle_w),
        Constraint::Min(10),
        Constraint::Length(theme_text.chars().count() as u16),
        Constraint::Length(env_text.chars().count() as u16),
    ])
    .areas(area);

    hit.sidebar_toggle = toggle_area;
    hit.theme_badge = theme_area;
    hit.env_badge = right_area;

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(toggle_text, toggle_style))),
        toggle_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(title_text, palette.top_bar_title))),
        title_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(theme_text, palette.theme_badge))),
        theme_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(env_text, env_style))),
        right_area,
    );
}

fn draw_list(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    let rows = app.rows();
    let inner_height = area.height.saturating_sub(2) as usize;

    let mut lines: Vec<Line<'static>> = Vec::new();
    for row in &rows {
        match row.kind {
            RowKind::ParentDir => {
                let marker = if row.selected { "▸" } else { " " };
                let style = if row.selected {
                    palette.collection_header_selected
                } else {
                    palette.collection_header
                };
                lines.push(Line::from(format!("{marker}..")).style(style));
            }
            RowKind::Dir => {
                let marker = if row.selected { "▸" } else { " " };
                let style = if row.selected {
                    palette.collection_header_selected
                } else {
                    palette.collection_header
                };
                lines.push(Line::from(format!("{marker}{}/", row.label)).style(style));
            }
            RowKind::File => {
                lines.push(Line::from(format!(" {}", row.label)).style(palette.file_divider));
            }
            RowKind::Request => {
                let name_style = if row.selected {
                    palette.row_selected
                } else {
                    Style::default()
                };
                let marker = if row.selected { "▸" } else { " " };
                let mut spans = vec![
                    Span::styled(
                        format!("{marker}{:>6} ", row.method),
                        Style::default().fg(palette.method_color(&row.method)).bold(),
                    ),
                    Span::styled(row.label.clone(), name_style),
                ];
                if row.dirty {
                    spans.push(Span::styled(" *", palette.dirty_marker));
                }
                if row.has_scripts {
                    spans.push(Span::styled(" [js]", palette.muted));
                }
                lines.push(Line::from(spans));
            }
        }
    }

    let selected_row = rows.iter().position(|row| row.selected).unwrap_or(0);
    let offset = selected_row.saturating_sub(inner_height.saturating_sub(1)) as u16;

    let title = format!(
        "collections{}{}",
        if !app.filter().is_empty() {
            format!(" · /{}", app.filter())
        } else if !app.current_dir().is_empty() {
            format!(" · {}/", app.current_dir())
        } else {
            String::new()
        },
        if app.entry_count() == 0 {
            " (none yet)"
        } else {
            ""
        }
    );

    let block = panel(title, focused(app, Pane::List), palette);
    hit.list_area = area;
    hit.list_inner = block.inner(area);
    hit.list_scroll_offset = offset as usize;

    let paragraph = Paragraph::new(lines).scroll((offset, 0)).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_url_bar(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    hit.url_area = area;

    let Some(entry) = app.selected_entry() else {
        let block = panel("request".to_string(), focused(app, Pane::Url), palette);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "no request selected — press / to filter, or create one with `yap new`",
                palette.muted,
            )))
            .block(block),
            area,
        );
        return;
    };

    let breadcrumb = match &entry.file {
        Some(file) => format!("{} / {} · {}", entry.collection, file, entry.request.name),
        None => format!("{} · {}", entry.collection, entry.request.name),
    };
    let dirty_mark = if app.selected_is_dirty() { " *" } else { "" };

    let env = app.effective_env();

    if let EditMode::Url { value, cursor } = app.edit_mode() {
        let title = format!("{breadcrumb}{dirty_mark} [editing URL]");
        let method_badge_text = format!(" {} ", entry.request.method);
        let mut spans = vec![
            Span::styled(
                method_badge_text.clone(),
                Style::default()
                    .fg(Color::Black)
                    .bg(palette.method_color(&entry.request.method))
                    .bold(),
            ),
            Span::raw(" "),
        ];
        spans.extend(cursor_spans(value, *cursor, env, palette));
        let block = Block::bordered()
            .title(format!(" {title} "))
            .border_style(palette.panel_editing);
        let inner = block.inner(area);
        let badge_w = (method_badge_text.chars().count() as u16).min(inner.width);
        hit.method_badge = Rect {
            x: inner.x,
            y: inner.y,
            width: badge_w,
            height: inner.height.min(1),
        };
        let prefix_w = badge_w.saturating_add(1);
        hit.url_edit_text = Rect {
            x: inner.x.saturating_add(prefix_w),
            y: inner.y,
            width: inner.width.saturating_sub(prefix_w),
            height: inner.height.min(1),
        };
        frame.render_widget(Paragraph::new(Line::from(spans)).block(block), area);
        return;
    }

    let title = format!("{breadcrumb}{dirty_mark}");

    let method = entry.request.method.as_str();
    let method_badge_text = format!(" {method} ");
    let mut spans = vec![
        Span::styled(
            method_badge_text.clone(),
            Style::default()
                .fg(Color::Black)
                .bg(palette.method_color(method))
                .bold(),
        ),
        Span::raw(" "),
    ];
    spans.extend(highlight_template_spans(&entry.request.url, env, palette));

    let block = panel(title, focused(app, Pane::Url), palette);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let badge_w = (method_badge_text.chars().count() as u16).min(inner.width);
    hit.method_badge = Rect {
        x: inner.x,
        y: inner.y,
        width: badge_w,
        height: inner.height.min(1),
    };
    let url_prefix_w = badge_w.saturating_add(1);
    hit.url_edit_text = Rect {
        x: inner.x.saturating_add(url_prefix_w),
        y: inner.y,
        width: inner.width.saturating_sub(url_prefix_w),
        height: inner.height.min(1),
    };

    let send_label = if app.pending() {
        " Sending… "
    } else {
        " Send ▸ "
    };
    let send_width = send_label.chars().count() as u16;
    let send_style = if app.pending() {
        palette.send_pending
    } else {
        palette.send_idle
    };

    let save_label = " Save ";
    let save_width = save_label.chars().count() as u16;

    if app.selected_is_dirty() && inner.width > save_width + 1 + send_width + 10 {
        let [url_inner, save_inner, _gap, send_inner] = Layout::horizontal([
            Constraint::Min(1),
            Constraint::Length(save_width),
            Constraint::Length(1),
            Constraint::Length(send_width),
        ])
        .areas(inner);
        hit.save_button = save_inner;
        hit.send_button = send_inner;
        frame.render_widget(Paragraph::new(Line::from(spans)), url_inner);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(save_label, palette.save_button))),
            save_inner,
        );
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(send_label, send_style))),
            send_inner,
        );
    } else if inner.width > send_width + 10 {
        let [url_inner, send_inner] =
            Layout::horizontal([Constraint::Min(1), Constraint::Length(send_width)]).areas(inner);
        hit.send_button = send_inner;
        frame.render_widget(Paragraph::new(Line::from(spans)), url_inner);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(send_label, send_style))),
            send_inner,
        );
    } else {
        frame.render_widget(Paragraph::new(Line::from(spans)), inner);
    }
}

fn highlight_template_spans(
    text: &str,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Span<'static>> {
    highlight_template_spans_with_base(text, env, Style::default(), palette)
}

fn highlight_template_spans_with_base(
    text: &str,
    env: &Environment,
    base_style: Style,
    palette: &ThemePalette,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        if start > 0 {
            spans.push(Span::styled(rest[..start].to_string(), base_style));
        }
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let raw = &after[..end];
            let token = format!("{{{{{raw}}}}}");
            let style = match template::classify(raw, env) {
                VarStatus::Valid => palette.var_valid,
                VarStatus::Unresolved | VarStatus::Invalid => palette.var_invalid,
            };
            spans.push(Span::styled(token, style));
            rest = &after[end + 2..];
        } else {
            spans.push(Span::styled(rest[start..].to_string(), base_style));
            return spans;
        }
    }
    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_string(), base_style));
    }
    spans
}

fn draw_request(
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
    if let EditMode::Body {
        target,
        lines,
        row,
        col,
        scroll,
    } = app.edit_mode()
    {
        let badge = match target {
            TextTarget::Body => " EDIT BODY ",
            TextTarget::Pre => " EDIT PRE ",
            TextTarget::Post => " EDIT POST ",
            TextTarget::Global => " EDIT GLOBAL ",
        };
        let [editor_area, hint_area] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        let editor_height = editor_area.height as usize;
        let effective_scroll = if app.body_editor_follow_cursor() {
            clamp_editor_scroll(*scroll, *row, lines.len(), editor_height)
        } else {
            let max_scroll = lines.len().saturating_sub(editor_height.max(1));
            (*scroll).min(max_scroll)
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
        let num_width = line_number_gutter_width(lines.len()).saturating_sub(3);
        hit.body_editor_inner = text_area;
        hit.body_editor_scroll = effective_scroll;
        hit.body_editor_scrollbar = scrollbar;
        let rendered_lines: Vec<Line<'static>> = lines
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let mut spans = vec![Span::styled(
                    format!("{:>width$} │ ", i + 1, width = num_width),
                    if i == *row {
                        palette.line_num_active
                    } else {
                        palette.line_num_inactive
                    },
                )];
                if i == *row {
                    spans.extend(cursor_spans(text, *col, env, palette));
                } else {
                    spans.extend(highlight_template_spans(text, env, palette));
                }
                Line::from(spans)
            })
            .collect();
        frame.render_widget(
            Paragraph::new(rendered_lines).scroll((effective_scroll as u16, 0)),
            text_area,
        );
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
                Span::styled("Esc", palette.key_hint),
                Span::raw(" apply  "),
                Span::styled("Ctrl+S", palette.key_hint),
                Span::raw(" apply & save  "),
                Span::styled("Tab", palette.key_hint),
                Span::raw(" next pane"),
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

fn render_kv_rows(
    pairs: &[(String, String)],
    empty_msg: &str,
    selected_row: Option<usize>,
    env: Option<&Environment>,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    if pairs.is_empty() {
        return vec![Line::from(empty_msg.to_string()).style(palette.muted)];
    }
    let key_width = pairs
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(10)
        .clamp(8, 28);

    pairs
        .iter()
        .enumerate()
        .map(|(idx, (k, v))| {
            let is_selected = selected_row == Some(idx);
            let marker = if is_selected { "▸ " } else { "  " };
            let mut spans = vec![Span::styled(
                marker,
                if is_selected {
                    palette.kv_marker_selected
                } else {
                    palette.kv_marker_unselected
                },
            )];
            let padded_key = format!("{:<width$}", k, width = key_width);
            let key_style = palette.kv_key;
            if let Some(env) = env {
                spans.extend(highlight_template_spans_with_base(
                    &padded_key,
                    env,
                    key_style,
                    palette,
                ));
            } else {
                spans.push(Span::styled(padded_key, key_style));
            }
            spans.push(Span::styled(" : ", palette.muted));
            if let Some(env) = env {
                spans.extend(highlight_template_spans(v, env, palette));
            } else {
                spans.push(Span::raw(v.clone()));
            }
            let line = Line::from(spans);
            if is_selected {
                line.style(palette.kv_selected_bg)
            } else {
                line
            }
        })
        .collect()
}

fn render_request_headers(
    entry: &Entry,
    selected_row: Option<usize>,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    let mut pairs: Vec<(String, String)> = entry
        .request
        .headers
        .iter()
        .map(|h| (h.name.clone(), h.value.clone()))
        .collect();

    match &entry.request.auth {
        Auth::None => {}
        Auth::Bearer { token } => {
            pairs.push(("Authorization (auth)".into(), format!("Bearer {token}")))
        }
        Auth::Basic { username, .. } => pairs.push((
            "Authorization (auth)".into(),
            format!("Basic {username}:••••"),
        )),
        Auth::ApiKey {
            key,
            value,
            location: AuthLocation::Header,
        } => pairs.push((format!("{key} (api-key)"), value.clone())),
        Auth::ApiKey {
            key,
            value,
            location: AuthLocation::Query,
        } => pairs.push((format!("{key} (api-key query)"), value.clone())),
    }

    render_kv_rows(
        &pairs,
        "(no headers — click or press a to add)",
        selected_row,
        Some(env),
        palette,
    )
}

fn render_request_body(
    entry: &Entry,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    if let Some(bf) = &entry.body_file {
        let prefix = if bf.resolve_variables { "<@" } else { "<" };
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("{prefix} {} ", bf.path.display()),
                palette.kv_key.bold(),
            ),
            Span::styled(
                if bf.resolve_variables {
                    "(external file, variables resolved)"
                } else {
                    "(external file, raw)"
                },
                palette.muted,
            ),
        ])];
        lines.push(Line::from(""));
        match entry.read_body_file_preview() {
            Some(Ok(content)) => {
                const MAX_PREVIEW_LINES: usize = 2_000;
                let mut iter = content.lines();
                for line in iter.by_ref().take(MAX_PREVIEW_LINES) {
                    if bf.resolve_variables {
                        lines.push(Line::from(highlight_template_spans(line, env, palette)));
                    } else {
                        lines.push(Line::from(line.to_string()));
                    }
                }
                let remaining = iter.count();
                if remaining > 0 {
                    lines.push(
                        Line::from(format!(
                            "… ({remaining} more lines not shown in preview; full file is sent)"
                        ))
                        .style(palette.muted),
                    );
                }
            }
            Some(Err(err)) => {
                lines.push(Line::from(err).style(palette.error));
            }
            None => {}
        }
        return lines;
    }

    let Some(body) = &entry.request.body else {
        return vec![
            Line::from("(no request body — click or press b to edit inline, Ctrl+E for $EDITOR)")
                .style(palette.muted),
        ];
    };

    let formatted = serde_json::from_str::<serde_json::Value>(body.content.trim())
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| body.content.clone());

    formatted
        .lines()
        .map(|line| Line::from(highlight_template_spans(line, env, palette)))
        .collect()
}

fn render_request_script(
    entry: &Entry,
    scripts: &[String],
    empty_msg: &str,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    if scripts.is_empty() {
        return vec![Line::from(empty_msg.to_string()).style(palette.muted)];
    }
    let base_dir = entry.file_path.as_deref().and_then(|p| p.parent());
    let mut lines = Vec::new();
    for (idx, raw) in scripts.iter().enumerate() {
        if idx > 0 {
            lines.push(Line::from(""));
        }
        match script::extract_script_source(raw, base_dir) {
            Ok(code) => {
                for l in code.lines() {
                    lines.push(Line::from(l.to_string()));
                }
            }
            Err(err) => {
                lines.push(Line::from(err).style(palette.error));
            }
        }
    }
    lines
}

fn render_request_global(app: &App, palette: &ThemePalette) -> Vec<Line<'static>> {
    let (vars, scripts) = app.current_file_global_setup();
    let session = app.session_globals();
    let mut lines: Vec<Line<'static>> = Vec::new();

    if vars.is_empty() && scripts.is_empty() {
        lines.push(
            Line::from("(no file global @vars or setup JS — click or press Enter to edit)")
                .style(palette.muted),
        );
    } else {
        if !vars.is_empty() {
            lines.push(Line::from("file @variables").style(palette.muted));
            for (k, v) in &vars {
                lines.push(Line::from(vec![
                    Span::styled(format!("@{k}"), palette.kv_key),
                    Span::styled(" = ", palette.muted),
                    Span::raw(v.clone()),
                ]));
            }
        }
        if !scripts.is_empty() {
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            lines.push(Line::from("global setup JS").style(palette.muted));
            let base_dir = app
                .selected_entry()
                .and_then(|e| e.file_path.as_deref())
                .and_then(|p| p.parent());
            for raw in &scripts {
                match script::extract_script_source(raw, base_dir) {
                    Ok(code) => {
                        for l in code.lines() {
                            lines.push(Line::from(l.to_string()));
                        }
                    }
                    Err(err) => lines.push(Line::from(err).style(palette.error)),
                }
            }
        }
    }

    if !session.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from("session globals (client.global)").style(palette.muted));
        for (k, v) in session {
            lines.push(Line::from(vec![
                Span::styled(k.clone(), palette.kv_key),
                Span::styled(" = ", palette.muted),
                Span::raw(v.clone()),
            ]));
        }
    }

    lines
}

fn render_request_resolved(app: &App, palette: &ThemePalette) -> Vec<Line<'static>> {
    match app.prepared() {
        Some(Err(error)) => vec![
            Line::from(format!("cannot resolve: {error}")).style(palette.error),
            Line::from(""),
            Line::from("press e to cycle environments or E to open the environment switcher")
                .style(palette.muted),
        ],
        Some(Ok(prepared)) => {
            let mut lines: Vec<Line<'static>> = Vec::new();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} ", prepared.method),
                    Style::default()
                        .fg(palette.method_color(prepared.method.as_str()))
                        .bold(),
                ),
                Span::raw(prepared.url.clone()),
            ]));
            if let Some(proxy) = &prepared.proxy {
                lines.push(Line::from(vec![
                    Span::styled("proxy: ", palette.muted),
                    Span::styled(proxy.clone(), palette.kv_key),
                ]));
            }
            lines.push(Line::from(""));
            if !prepared.headers.is_empty() {
                for header in &prepared.headers {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{}: ", header.name), palette.kv_key),
                        Span::raw(fmt::truncate(&header.value, 120)),
                    ]));
                }
            }
            if let Some(body) = &prepared.body {
                lines.push(Line::from(""));
                lines.push(Line::from("--- body ---").style(palette.muted));
                const MAX_PREVIEW_LINES: usize = 2_000;
                let mut iter = body.lines();
                for line in iter.by_ref().take(MAX_PREVIEW_LINES) {
                    lines.push(Line::from(line.to_string()));
                }
                let remaining = iter.count();
                if remaining > 0 {
                    lines.push(
                        Line::from(format!(
                            "… ({remaining} more lines not shown in preview; full body is sent)"
                        ))
                        .style(palette.muted),
                    );
                }
            }
            lines
        }
        None => vec![Line::from("(nothing selected)").style(palette.muted)],
    }
}

fn draw_response(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    hit.response_area = area;

    let border_style = if focused(app, Pane::Response) {
        palette.panel_focused
    } else {
        palette.panel_unfocused
    };

    if app.pending() {
        let block = Block::bordered()
            .title(" response ")
            .border_style(border_style);
        frame.render_widget(
            Paragraph::new(format!("{} sending…", app.spinner_char())).block(block),
            area,
        );
        return;
    }

    let Some(record) = app.response() else {
        let block = Block::bordered()
            .title(" response ")
            .border_style(border_style);
        let hint = match app.message() {
            Some(message) => message.to_string(),
            None => "press Ctrl+Enter or Ctrl+R to send the selected request".to_string(),
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(palette.muted)
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        return;
    };

    let prefix_text = " response · ";
    let status_text = fmt::status_text(record);
    let meta_text = format!(
        " · {} ms · {}   ",
        record.elapsed_ms,
        fmt::human_size(record.size_bytes)
    );
    let body_tab_text = " Body ";
    let sep_text = " │ ";
    let hdr_tab_text = format!(" Headers ({}) ", record.headers.len());
    let tests_tab_text = match app.script_outcome() {
        Some(out) if !out.tests.is_empty() => {
            format!(" Tests ({}/{}) ", out.passed_count(), out.tests.len())
        }
        Some(out) if !out.logs.is_empty() || !out.errors.is_empty() => " Tests • ".to_string(),
        _ => " Tests ".to_string(),
    };

    let mut tab_x = area.x.saturating_add(1);
    tab_x = tab_x
        .saturating_add(prefix_text.chars().count() as u16)
        .saturating_add(status_text.chars().count() as u16)
        .saturating_add(meta_text.chars().count() as u16);

    let max_x = area.x.saturating_add(area.width.saturating_sub(1));
    let body_w = body_tab_text.chars().count() as u16;
    if tab_x < max_x {
        hit.response_tabs.push((
            Rect {
                x: tab_x,
                y: area.y,
                width: body_w.min(max_x.saturating_sub(tab_x)),
                height: 1,
            },
            ResponseTab::Body,
        ));
    }
    tab_x = tab_x
        .saturating_add(body_w)
        .saturating_add(sep_text.chars().count() as u16);

    let hdr_w = hdr_tab_text.chars().count() as u16;
    if tab_x < max_x {
        hit.response_tabs.push((
            Rect {
                x: tab_x,
                y: area.y,
                width: hdr_w.min(max_x.saturating_sub(tab_x)),
                height: 1,
            },
            ResponseTab::Headers,
        ));
    }
    tab_x = tab_x
        .saturating_add(hdr_w)
        .saturating_add(sep_text.chars().count() as u16);

    let tests_w = tests_tab_text.chars().count() as u16;
    if tab_x < max_x {
        hit.response_tabs.push((
            Rect {
                x: tab_x,
                y: area.y,
                width: tests_w.min(max_x.saturating_sub(tab_x)),
                height: 1,
            },
            ResponseTab::Tests,
        ));
    }

    let body_tab_style = if app.response_tab() == ResponseTab::Body {
        palette.tab_active
    } else {
        palette.tab_inactive
    };
    let hdr_tab_style = if app.response_tab() == ResponseTab::Headers {
        palette.tab_active
    } else {
        palette.tab_inactive
    };
    let tests_tab_style = if app.response_tab() == ResponseTab::Tests {
        palette.tab_active
    } else {
        palette.tab_inactive
    };

    let title_spans = vec![
        Span::raw(prefix_text),
        Span::styled(status_text, palette.status_style(record.status)),
        Span::styled(meta_text, palette.muted),
        Span::styled(body_tab_text, body_tab_style),
        Span::styled(sep_text, palette.muted),
        Span::styled(hdr_tab_text, hdr_tab_style),
        Span::styled(sep_text, palette.muted),
        Span::styled(tests_tab_text, tests_tab_style),
        Span::raw(" "),
    ];

    let block = Block::bordered()
        .title(Line::from(title_spans))
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut toggle_lines: Vec<(usize, Vec<usize>)> = Vec::new();
    if record.final_url != record.url {
        lines.push(
            Line::from(format!("→ redirected to {}", record.final_url)).style(palette.muted),
        );
        lines.push(Line::from(""));
    }

    match app.response_tab() {
        ResponseTab::Body => match record.body_kind {
            BodyKind::Empty => {
                lines.push(Line::from("(empty body)").style(palette.muted));
            }
            BodyKind::Binary => {
                lines.push(
                    Line::from(format!(
                        "(binary body: {}, not shown — use `yap run … --out`)",
                        fmt::human_size(record.size_bytes)
                    ))
                    .style(palette.muted),
                );
            }
            BodyKind::Text => {
                if let Some(rows) = app.response_rows() {
                    // Collapsible JSON view: every container header gets a ▾/▸
                    // gutter marker that `handle_mouse` turns into a fold toggle.
                    // Rows are pre-flattened on the worker thread — this loop only
                    // wraps them and records gutter hit areas.
                    let inner_width = inner.width;
                    let mut visual_row = wrapped_line_count(&lines, inner_width);
                    for row in rows {
                        let mut spans = vec![];
                        let (marker, marker_style) = match &row.toggle {
                            Some((_, true)) => ("▸ ", palette.muted),
                            Some((_, false)) => ("▾ ", palette.env_active),
                            None => ("  ", palette.muted),
                        };
                        spans.push(Span::styled(marker, marker_style));
                        for seg in &row.segs {
                            let style = if seg.muted { palette.muted } else { palette.base };
                            spans.push(Span::styled(seg.text.clone(), style));
                        }
                        let line = Line::from(spans);
                        let height = wrapped_line_count(std::slice::from_ref(&line), inner_width);
                        if let Some((path, _)) = &row.toggle {
                            toggle_lines.push((lines.len(), path.clone()));
                            hit.response_collapsible.push(CollapsibleHit {
                                start: visual_row,
                                height,
                                path: path.clone(),
                            });
                        }
                        visual_row += height;
                        lines.push(line);
                    }
                } else {
                    let body = pretty_or_raw(record);
                    lines.extend(body.lines().map(|line| Line::from(line.to_string())));
                }
            }
        },
        ResponseTab::Headers => {
            lines.extend(render_kv_rows(
                &record.headers,
                "(no response headers)",
                None,
                None,
                palette,
            ));
        }
        ResponseTab::Tests => {
            if let Some(outcome) = app.script_outcome()
                && outcome.has_activity()
            {
                for test in &outcome.tests {
                    if test.passed {
                        lines.push(Line::from(vec![
                            Span::styled("✓ ", palette.env_active),
                            Span::raw(test.name.clone()),
                        ]));
                    } else {
                        let mut spans = vec![
                            Span::styled("✗ ", palette.error_bold),
                            Span::styled(test.name.clone(), palette.error_bold),
                        ];
                        if let Some(msg) = &test.message {
                            spans.push(Span::styled(format!(" — {msg}"), palette.error));
                        }
                        lines.push(Line::from(spans));
                    }
                }
                if !outcome.logs.is_empty() {
                    if !lines.is_empty() {
                        lines.push(Line::from(""));
                    }
                    lines.push(Line::from("console").style(palette.muted));
                    for log in &outcome.logs {
                        lines.push(Line::from(format!("  {log}")));
                    }
                }
                if !outcome.errors.is_empty() {
                    if !lines.is_empty() {
                        lines.push(Line::from(""));
                    }
                    lines.push(Line::from("errors").style(palette.error_bold));
                    for err in &outcome.errors {
                        lines.push(Line::from(format!("  {err}")).style(palette.error));
                    }
                }
            } else {
                lines.push(
                    Line::from("(no script tests or console output)").style(palette.muted),
                );
            }
        }
    }

    let inner_height = inner.height as usize;
    let inner_width = inner.width;
    let initial_total = wrapped_line_count(&lines, inner_width);
    let has_scrollbar =
        initial_total > inner_height && inner_width >= 2 && inner_height >= 1;
    let text_area = if has_scrollbar {
        Rect {
            width: inner.width - 1,
            ..inner
        }
    } else {
        inner
    };
    if has_scrollbar && !toggle_lines.is_empty() {
        hit.response_collapsible.clear();
        let mut visual_row = 0usize;
        let mut toggle_iter = toggle_lines.into_iter().peekable();
        for (idx, line) in lines.iter().enumerate() {
            let h = wrapped_line_count(std::slice::from_ref(line), text_area.width);
            if let Some((t_idx, _)) = toggle_iter.peek()
                && *t_idx == idx
            {
                let (_, path) = toggle_iter.next().unwrap();
                hit.response_collapsible.push(CollapsibleHit {
                    start: visual_row,
                    height: h,
                    path,
                });
            }
            visual_row += h;
        }
    }
    let total_lines = if has_scrollbar {
        wrapped_line_count(&lines, text_area.width)
    } else {
        initial_total
    };
    let max_scroll = total_lines.saturating_sub(inner_height) as u16;
    let scroll = app.scroll().min(max_scroll);
    let scrollbar = if has_scrollbar {
        let track = Rect {
            x: inner.x + inner.width - 1,
            y: inner.y,
            width: 1,
            height: inner.height,
        };
        compute_scrollbar_hit(track, scroll as usize, total_lines, inner_height)
    } else {
        None
    };
    hit.response_max_scroll = max_scroll;
    hit.response_scrollbar = scrollbar;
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
            app.active_scrollbar_drag() == Some(ScrollbarTarget::ResponseView),
            palette,
        );
    }
}

fn draw_scrollbar(
    frame: &mut Frame,
    sb: ScrollbarHit,
    active: bool,
    palette: &ThemePalette,
) {
    let buf = frame.buffer_mut();
    let thumb_style = if active {
        palette.scrollbar_thumb_active
    } else {
        palette.scrollbar_thumb
    };
    let thumb_end = sb.thumb_start.saturating_add(sb.thumb_len);
    for rel_y in 0..sb.track.height {
        let y = sb.track.y + rel_y;
        let is_thumb = rel_y >= sb.thumb_start && rel_y < thumb_end;
        let (symbol, style) = if is_thumb {
            ("█", thumb_style)
        } else {
            ("│", palette.scrollbar_track)
        };
        if let Some(cell) = buf.cell_mut((sb.track.x, y)) {
            cell.set_symbol(symbol).set_style(style);
        }
    }
}

fn wrapped_line_count(lines: &[Line<'_>], width: u16) -> usize {
    let w = width.max(1) as usize;
    lines
        .iter()
        .map(|line| {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            if text.is_empty() {
                return 1;
            }
            let mut rows = 1usize;
            let mut col = 0usize;
            let mut chars = text.chars().peekable();
            while let Some(&ch) = chars.peek() {
                let is_ws = ch.is_whitespace();
                let mut token_len = 0usize;
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() != is_ws {
                        break;
                    }
                    chars.next();
                    token_len += 1;
                }
                if col > 0 && col + token_len > w {
                    rows += 1;
                    col = 0;
                }
                if token_len > w {
                    let extra = (token_len - 1) / w;
                    rows += extra;
                    col = token_len - extra * w;
                } else {
                    col += token_len;
                }
            }
            rows
        })
        .sum()
}

fn draw_env_picker(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    let modal_width = (area.width * 72 / 100).clamp(44, area.width.saturating_sub(2));
    let modal_height = (area.height * 65 / 100).clamp(10, area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(modal_width)) / 2,
        y: area.y + (area.height.saturating_sub(modal_height)) / 2,
        width: modal_width,
        height: modal_height,
    };

    frame.render_widget(Clear, popup);
    if palette.base != Style::new() {
        frame.render_widget(Block::default().style(palette.base), popup);
    }

    let outer = Block::bordered()
        .title(" switch environment ")
        .border_style(palette.panel_focused);
    let inner = outer.inner(popup);
    frame.render_widget(outer, popup);

    let [content_area, footer_area] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).areas(inner);
    let [envs_area, vars_area] =
        Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)])
            .areas(content_area);

    // Left: environment list (`(none)` + named environments).
    let mut env_lines: Vec<Line<'static>> = Vec::new();
    let active_cursor = app
        .env_name()
        .and_then(|active| app.env_names().iter().position(|n| n == active))
        .map_or(0, |i| i + 1);

    for idx in 0..=app.env_names().len() {
        let label = if idx == 0 {
            "(none)".to_string()
        } else {
            app.env_names()[idx - 1].clone()
        };
        let is_cursor = idx == app.env_picker_cursor();
        let is_active = idx == active_cursor;
        let prefix = if is_cursor { "▸ " } else { "  " };
        let dot = if is_active { " ●" } else { "" };
        let style = if is_cursor {
            palette.row_selected
        } else if is_active {
            palette.env_active
        } else {
            Style::default()
        };
        env_lines.push(Line::from(format!("{prefix}{label}{dot}")).style(style));
    }

    let envs_block = Block::bordered()
        .title(" environments ")
        .border_style(palette.panel_unfocused);
    let envs_inner = envs_block.inner(envs_area);

    frame.render_widget(Paragraph::new(env_lines).block(envs_block), envs_area);

    // Right: variable preview for the highlighted environment.
    let preview = app.env_picker_preview();
    let var_lines: Vec<Line<'static>> = if app.env_picker_cursor() == 0 {
        vec![
            Line::from("no environment variables selected").style(palette.muted),
            Line::from("(file-level @var declarations still resolve)").style(palette.muted),
        ]
    } else if preview.is_empty() {
        vec![Line::from("(no variables)").style(palette.muted)]
    } else {
        let key_w = preview
            .iter()
            .map(|e| e.key.chars().count())
            .max()
            .unwrap_or(8)
            .clamp(6, 22);
        preview
            .iter()
            .map(|entry| {
                let display_val = if entry.secret && !app.env_picker_reveal_secrets() {
                    "••••••••".to_string()
                } else {
                    entry.value.clone()
                };
                let mut spans = vec![
                    Span::styled(
                        format!("{:<width$}", entry.key, width = key_w),
                        palette.kv_key,
                    ),
                    Span::styled(" = ", palette.muted),
                    Span::raw(display_val),
                ];
                if entry.secret {
                    spans.push(Span::styled(" [private]", palette.secret_badge));
                }
                Line::from(spans)
            })
            .collect()
    };

    frame.render_widget(
        Paragraph::new(var_lines).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(" variables ")
                .border_style(palette.panel_unfocused),
        ),
        vars_area,
    );

    let choose_key = " ↑↓ ";
    let choose_txt = "choose  ";
    let apply_key = "Enter ";
    let apply_txt = "apply";
    let gap = "  ";
    let secrets_key = "s ";
    let secrets_txt = if app.env_picker_reveal_secrets() {
        "hide secrets"
    } else {
        "show secrets"
    };
    let close_key = "Esc ";
    let close_txt = "close";

    let mut fx = footer_area.x;
    let max_fx = footer_area.x.saturating_add(footer_area.width);
    fx = fx
        .saturating_add(choose_key.chars().count() as u16)
        .saturating_add(choose_txt.chars().count() as u16);

    let apply_w = (apply_key.chars().count() + apply_txt.chars().count()) as u16;
    let apply_button = Rect {
        x: fx,
        y: footer_area.y,
        width: apply_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };
    fx = fx
        .saturating_add(apply_w)
        .saturating_add(gap.chars().count() as u16);

    let secrets_w = (secrets_key.chars().count() + secrets_txt.chars().count()) as u16;
    let secrets_button = Rect {
        x: fx,
        y: footer_area.y,
        width: secrets_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };
    fx = fx
        .saturating_add(secrets_w)
        .saturating_add(gap.chars().count() as u16);

    let close_w = (close_key.chars().count() + close_txt.chars().count()) as u16;
    let close_button = Rect {
        x: fx,
        y: footer_area.y,
        width: close_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };

    hit.env_modal = Some(EnvModalHitMap {
        popup,
        envs_inner,
        apply_button,
        secrets_button,
        close_button,
    });

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(choose_key, palette.key_hint),
            Span::raw(choose_txt),
            Span::styled(apply_key, palette.key_hint),
            Span::raw(apply_txt),
            Span::raw(gap),
            Span::styled(secrets_key, palette.key_hint),
            Span::raw(secrets_txt),
            Span::raw(gap),
            Span::styled(close_key, palette.key_hint),
            Span::raw(close_txt),
        ])),
        footer_area,
    );
}

fn draw_theme_picker(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    let rows: Vec<String> = Theme::ALL
        .iter()
        .map(|&theme| format!("{:<7}  {}", theme.name(), theme.description()))
        .collect();
    let content_w = rows
        .iter()
        .map(|r| r.chars().count())
        .max()
        .unwrap_or(32)
        .saturating_add(2); // leading `▸ ` / `  `
    let modal_width = (content_w as u16 + 4).clamp(38, area.width.saturating_sub(2));
    let modal_height = (Theme::ALL.len() as u16 + 5).clamp(7, area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(modal_width)) / 2,
        y: area.y + (area.height.saturating_sub(modal_height)) / 2,
        width: modal_width,
        height: modal_height,
    };

    frame.render_widget(Clear, popup);
    if palette.base != Style::new() {
        frame.render_widget(Block::default().style(palette.base), popup);
    }

    let outer = Block::bordered()
        .title(" switch theme ")
        .border_style(palette.panel_focused);
    let inner = outer.inner(popup);
    frame.render_widget(outer, popup);

    let [themes_area, footer_area] =
        Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(inner);

    let mut theme_lines: Vec<Line<'static>> = Vec::new();
    for (idx, text) in rows.iter().enumerate() {
        let is_cursor = idx == app.theme_picker_cursor();
        let prefix = if is_cursor { "▸ " } else { "  " };
        let style = if is_cursor {
            palette.row_selected
        } else {
            Style::default()
        };
        theme_lines.push(Line::from(format!("{prefix}{text}")).style(style));
    }

    let themes_inner = themes_area;
    frame.render_widget(Paragraph::new(theme_lines), themes_area);

    let choose_key = " ↑↓ ";
    let choose_txt = "choose  ";
    let apply_key = "Enter ";
    let apply_txt = "apply";
    let gap = "  ";
    let close_key = "Esc ";
    let close_txt = "cancel";

    let mut fx = footer_area.x;
    let max_fx = footer_area.x.saturating_add(footer_area.width);
    fx = fx
        .saturating_add(choose_key.chars().count() as u16)
        .saturating_add(choose_txt.chars().count() as u16);

    let apply_w = (apply_key.chars().count() + apply_txt.chars().count()) as u16;
    let apply_button = Rect {
        x: fx,
        y: footer_area.y,
        width: apply_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };
    fx = fx
        .saturating_add(apply_w)
        .saturating_add(gap.chars().count() as u16);

    let close_w = (close_key.chars().count() + close_txt.chars().count()) as u16;
    let close_button = Rect {
        x: fx,
        y: footer_area.y,
        width: close_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };

    hit.theme_modal = Some(ThemeModalHitMap {
        popup,
        themes_inner,
        apply_button,
        close_button,
    });

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(choose_key, palette.key_hint),
            Span::raw(choose_txt),
            Span::styled(apply_key, palette.key_hint),
            Span::raw(apply_txt),
            Span::raw(gap),
            Span::styled(close_key, palette.key_hint),
            Span::raw(close_txt),
        ])),
        footer_area,
    );
}

fn draw_method_picker(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    let modal_width = 36u16.clamp(24, area.width.saturating_sub(2));
    let modal_height = (METHODS.len() as u16 + 5).clamp(7, area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(modal_width)) / 2,
        y: area.y + (area.height.saturating_sub(modal_height)) / 2,
        width: modal_width,
        height: modal_height,
    };

    frame.render_widget(Clear, popup);
    if palette.base != Style::new() {
        frame.render_widget(Block::default().style(palette.base), popup);
    }

    let outer = Block::bordered()
        .title(" select method ")
        .border_style(palette.panel_focused);
    let inner = outer.inner(popup);
    frame.render_widget(outer, popup);

    let [methods_area, footer_area] =
        Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(inner);

    let active_method = app
        .selected_entry()
        .map(|e| e.request.method.as_str())
        .unwrap_or("");

    let mut method_lines: Vec<Line<'static>> = Vec::new();
    for (idx, &method) in METHODS.iter().enumerate() {
        let is_cursor = idx == app.method_picker_cursor();
        let is_active = method.eq_ignore_ascii_case(active_method);
        let prefix = if is_cursor { "▸ " } else { "  " };
        let dot = if is_active { " ●" } else { "" };
        let method_style = if is_cursor {
            palette.row_selected
        } else {
            Style::default().fg(palette.method_color(method)).bold()
        };
        let row_line = Line::from(vec![
            Span::styled(prefix, if is_cursor { palette.row_selected } else { Style::default() }),
            Span::styled(format!("{method:<8}"), method_style),
            Span::styled(dot, if is_cursor { palette.row_selected } else { palette.env_active }),
        ]);
        method_lines.push(if is_cursor {
            row_line.style(palette.row_selected)
        } else {
            row_line
        });
    }

    frame.render_widget(Paragraph::new(method_lines), methods_area);

    let choose_key = " ↑↓ ";
    let choose_txt = "choose  ";
    let apply_key = "Enter ";
    let apply_txt = "apply";
    let gap = "  ";
    let close_key = "Esc ";
    let close_txt = "cancel";

    let mut fx = footer_area.x;
    let max_fx = footer_area.x.saturating_add(footer_area.width);
    fx = fx
        .saturating_add(choose_key.chars().count() as u16)
        .saturating_add(choose_txt.chars().count() as u16);

    let apply_w = (apply_key.chars().count() + apply_txt.chars().count()) as u16;
    let apply_button = Rect {
        x: fx,
        y: footer_area.y,
        width: apply_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };
    fx = fx
        .saturating_add(apply_w)
        .saturating_add(gap.chars().count() as u16);

    let close_w = (close_key.chars().count() + close_txt.chars().count()) as u16;
    let close_button = Rect {
        x: fx,
        y: footer_area.y,
        width: close_w.min(max_fx.saturating_sub(fx)),
        height: footer_area.height.min(1),
    };

    hit.method_modal = Some(MethodModalHitMap {
        popup,
        methods_inner: methods_area,
        apply_button,
        close_button,
    });

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(choose_key, palette.key_hint),
            Span::raw(choose_txt),
            Span::styled(apply_key, palette.key_hint),
            Span::raw(apply_txt),
            Span::raw(gap),
            Span::styled(close_key, palette.key_hint),
            Span::raw(close_txt),
        ])),
        footer_area,
    );
}

fn draw_add_dialog(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    hit: &mut HitMap,
    palette: &ThemePalette,
) {
    let Some(step) = app.add_dialog() else {
        return;
    };

    match step {
        AddStep::Choose { options, cursor } => {
            let target_label = app.add_request_target_label();
            let labels: Vec<(String, String)> = options
                .iter()
                .map(|&kind| match kind {
                    AddKind::Request => {
                        let desc = target_label
                            .as_deref()
                            .map(|t| format!("in {t}"))
                            .unwrap_or_else(|| "sample POST request".to_string());
                        ("New script".to_string(), desc)
                    }
                    AddKind::HttpFile => (
                        "New .http file".to_string(),
                        "with sample POST request".to_string(),
                    ),
                    AddKind::Folder => {
                        let name = if app.is_workspace() {
                            "New folder"
                        } else {
                            "New collection"
                        };
                        let loc = if app.current_dir().is_empty() {
                            "in root".to_string()
                        } else {
                            format!("in {}/", app.current_dir())
                        };
                        (name.to_string(), loc)
                    }
                })
                .collect();

            let content_w = labels
                .iter()
                .map(|(l, d)| 2 + l.chars().count().max(15) + 2 + d.chars().count())
                .max()
                .unwrap_or(34);
            let modal_width = (content_w as u16 + 4).clamp(40, area.width.saturating_sub(2));
            let modal_height = (options.len() as u16 + 5).clamp(6, area.height.saturating_sub(2));
            let popup = Rect {
                x: area.x + (area.width.saturating_sub(modal_width)) / 2,
                y: area.y + (area.height.saturating_sub(modal_height)) / 2,
                width: modal_width,
                height: modal_height,
            };

            frame.render_widget(Clear, popup);
            if palette.base != Style::new() {
                frame.render_widget(Block::default().style(palette.base), popup);
            }

            let outer = Block::bordered()
                .title(" add ")
                .border_style(palette.panel_focused);
            let inner = outer.inner(popup);
            frame.render_widget(outer, popup);

            let [options_area, footer_area] =
                Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);

            let lines: Vec<Line<'static>> = labels
                .iter()
                .enumerate()
                .map(|(idx, (title, desc))| {
                    let is_cursor = idx == *cursor;
                    let prefix = if is_cursor { "▸ " } else { "  " };
                    if is_cursor {
                        Line::from(format!("{prefix}{title:<15}  {desc}"))
                            .style(palette.row_selected)
                    } else {
                        Line::from(vec![
                            Span::raw(format!("{prefix}{title:<15}  ")),
                            Span::styled(desc.clone(), palette.muted),
                        ])
                    }
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), options_area);

            let choose_key = " ↑↓ ";
            let choose_txt = "choose  ";
            let confirm_key = "Enter ";
            let confirm_txt = "next";
            let gap = "  ";
            let cancel_key = "Esc ";
            let cancel_txt = "cancel";

            let mut fx = footer_area.x;
            let max_fx = footer_area.x.saturating_add(footer_area.width);
            fx = fx
                .saturating_add(choose_key.chars().count() as u16)
                .saturating_add(choose_txt.chars().count() as u16);

            let confirm_w = (confirm_key.chars().count() + confirm_txt.chars().count()) as u16;
            let confirm_button = Rect {
                x: fx,
                y: footer_area.y,
                width: confirm_w.min(max_fx.saturating_sub(fx)),
                height: footer_area.height.min(1),
            };
            fx = fx
                .saturating_add(confirm_w)
                .saturating_add(gap.chars().count() as u16);

            let cancel_w = (cancel_key.chars().count() + cancel_txt.chars().count()) as u16;
            let cancel_button = Rect {
                x: fx,
                y: footer_area.y,
                width: cancel_w.min(max_fx.saturating_sub(fx)),
                height: footer_area.height.min(1),
            };

            hit.add_modal = Some(AddModalHitMap {
                popup,
                options_inner: options_area,
                confirm_button,
                cancel_button,
            });

            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(choose_key, palette.key_hint),
                    Span::raw(choose_txt),
                    Span::styled(confirm_key, palette.key_hint),
                    Span::raw(confirm_txt),
                    Span::raw(gap),
                    Span::styled(cancel_key, palette.key_hint),
                    Span::raw(cancel_txt),
                ])),
                footer_area,
            );
        }
        AddStep::Input {
            kind,
            value,
            cursor,
            ..
        } => {
            let (title, prompt) = match kind {
                AddKind::Request => (" new script ", "Request name: "),
                AddKind::HttpFile => (" new .http file ", "File name (.http): "),
                AddKind::Folder => {
                    if app.is_workspace() {
                        (" new folder ", "Folder name: ")
                    } else {
                        (" new collection ", "Collection name: ")
                    }
                }
            };

            let modal_width = 52u16.clamp(34, area.width.saturating_sub(2));
            let modal_height = 6u16.clamp(5, area.height.saturating_sub(2));
            let popup = Rect {
                x: area.x + (area.width.saturating_sub(modal_width)) / 2,
                y: area.y + (area.height.saturating_sub(modal_height)) / 2,
                width: modal_width,
                height: modal_height,
            };

            frame.render_widget(Clear, popup);
            if palette.base != Style::new() {
                frame.render_widget(Block::default().style(palette.base), popup);
            }

            let outer = Block::bordered()
                .title(title)
                .border_style(palette.panel_editing);
            let inner = outer.inner(popup);
            frame.render_widget(outer, popup);

            let [input_area, _spacer, footer_area] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .areas(inner);

            let mut spans = vec![Span::styled(prompt, palette.kv_key)];
            let chars: Vec<char> = value.chars().collect();
            let pos = (*cursor).min(chars.len());
            if pos > 0 {
                spans.push(Span::raw(chars[..pos].iter().collect::<String>()));
            }
            if pos < chars.len() {
                spans.push(Span::styled(chars[pos].to_string(), palette.cursor));
                if pos + 1 < chars.len() {
                    spans.push(Span::raw(chars[pos + 1..].iter().collect::<String>()));
                }
            } else {
                spans.push(Span::styled(" ", palette.cursor));
            }
            frame.render_widget(Paragraph::new(Line::from(spans)), input_area);

            let confirm_key = " Enter ";
            let confirm_txt = "create";
            let gap = "  ";
            let cancel_key = "Esc ";
            let cancel_txt = "back";

            let mut fx = footer_area.x;
            let max_fx = footer_area.x.saturating_add(footer_area.width);
            let confirm_w = (confirm_key.chars().count() + confirm_txt.chars().count()) as u16;
            let confirm_button = Rect {
                x: fx,
                y: footer_area.y,
                width: confirm_w.min(max_fx.saturating_sub(fx)),
                height: footer_area.height.min(1),
            };
            fx = fx
                .saturating_add(confirm_w)
                .saturating_add(gap.chars().count() as u16);

            let cancel_w = (cancel_key.chars().count() + cancel_txt.chars().count()) as u16;
            let cancel_button = Rect {
                x: fx,
                y: footer_area.y,
                width: cancel_w.min(max_fx.saturating_sub(fx)),
                height: footer_area.height.min(1),
            };

            hit.add_modal = Some(AddModalHitMap {
                popup,
                options_inner: input_area,
                confirm_button,
                cancel_button,
            });

            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(confirm_key, palette.key_hint),
                    Span::raw(confirm_txt),
                    Span::raw(gap),
                    Span::styled(cancel_key, palette.key_hint),
                    Span::raw(cancel_txt),
                ])),
                footer_area,
            );
        }
    }
}

fn pretty_or_raw(record: &ResponseRecord) -> String {
    fmt::pretty_json(record).unwrap_or_else(|| record.body.clone())
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect, palette: &ThemePalette) {
    let line = if app.is_filtering() {
        Line::from(vec![
            Span::styled("filter: ", palette.muted),
            Span::raw(app.filter().to_string()),
            Span::styled(
                format!("  ({} of {})", app.selected_count(), app.entry_count()),
                palette.muted,
            ),
        ])
    } else if let Some(message) = app.message() {
        Line::from(message.to_string())
    } else if app.is_editing() {
        match app.edit_mode() {
            EditMode::Url { .. } | EditMode::Kv { .. } => Line::from(vec![
                Span::styled(" EDIT ", palette.edit_badge),
                Span::raw(" "),
                Span::styled("Enter", palette.key_hint),
                Span::raw(" apply  "),
                Span::styled("Esc", palette.key_hint),
                Span::raw(" cancel  "),
                Span::styled("←/→/Home/End", palette.key_hint),
                Span::raw(" move"),
            ]),
            EditMode::Body { .. } => Line::from(vec![
                Span::styled(" EDIT BODY ", palette.edit_badge),
                Span::raw(" "),
                Span::styled("Esc", palette.key_hint),
                Span::raw(" apply  "),
                Span::styled("Ctrl+S", palette.key_hint),
                Span::raw(" apply & save  "),
                Span::styled("Arrows", palette.key_hint),
                Span::raw(" move"),
            ]),
            EditMode::None => Line::from(""),
        }
    } else if app.show_help() {
        Line::from(vec![
            Span::styled("m", palette.key_hint),
            Span::raw(" method  "),
            Span::styled("u", palette.key_hint),
            Span::raw(" url  "),
            Span::styled("a/i/d", palette.key_hint),
            Span::raw(" hdr  "),
            Span::styled("b", palette.key_hint),
            Span::raw(" body  "),
            Span::styled("^E", palette.key_hint),
            Span::raw(" $EDITOR  "),
            Span::styled("^S", palette.key_hint),
            Span::raw(" save  "),
            Span::styled("^D", palette.key_hint),
            Span::raw(" dup  "),
            Span::styled("^Enter/^R", palette.key_hint),
            Span::raw(" send  "),
            Span::styled("e/E", palette.key_hint),
            Span::raw(" env  "),
            Span::styled("T", palette.key_hint),
            Span::raw(" theme  "),
            Span::styled("R", palette.key_hint),
            Span::raw(" reload  "),
            Span::styled("^B/\\", palette.key_hint),
            Span::raw(" sidebar  "),
            Span::styled("click ▾/▸", palette.key_hint),
            Span::raw(" fold JSON  "),
            Span::styled("M", palette.key_hint),
            Span::raw(" mouse  "),
            Span::styled("?", palette.key_hint),
            Span::raw(" hide"),
        ])
    } else {
        let pos = if app.selected_count() == 0 {
            "0/0".to_string()
        } else {
            format!("{}/{}", app.selected_position() + 1, app.selected_count())
        };
        Line::from(vec![
            Span::styled(format!(" {pos} "), palette.muted),
            Span::styled("· ", palette.muted),
            Span::styled("1-6", palette.key_hint),
            Span::raw(" tabs  "),
            Span::styled("m/u/a/i/b", palette.key_hint),
            Span::raw(" edit  "),
            Span::styled("^S", palette.key_hint),
            Span::raw(" save  "),
            Span::styled("^D", palette.key_hint),
            Span::raw(" dup  "),
            Span::styled("e/E", palette.key_hint),
            Span::raw(" env  "),
            Span::styled("^Enter/^R", palette.key_hint),
            Span::raw(" send  "),
            Span::styled("?", palette.key_hint),
            Span::raw(" keys"),
        ])
    };
    frame.render_widget(Paragraph::new(line).style(palette.status_bar), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
    use crate::model::{Body, BodyLang, Collection, Environment, RequestDef};
    use crate::store::Store;
    use crate::workspace::Workspace;
    use ratatui::Terminal;
    use ratatui::crossterm::event::{
        KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };

    fn app() -> (App, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("yap-ui-render-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut collection = Collection::new("demo");
        collection.requests.push(RequestDef::new(
            "list users",
            "GET",
            "https://api.test/users",
        ));
        collection.requests.push({
            let mut r = RequestDef::new("create user", "POST", "{{base_url}}/users");
            r.headers.push(crate::model::Header {
                name: "Accept".into(),
                value: "application/json".into(),
            });
            r.body = Some(Body {
                lang: BodyLang::Json,
                content: r#"{"name":"Ada"}"#.into(),
            });
            r
        });
        store.save_collection(&collection).unwrap();
        let mut env = Environment::new("dev");
        env.set("base_url", "https://dev.test");
        store.save_env(&env).unwrap();
        let mut app = App::load(&store, None).unwrap();
        app.enter_dir("demo");
        (app, dir)
    }

    fn render_with_hit(app: &App, width: u16, height: u16) -> (String, HitMap) {
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        let mut hit = HitMap::default();
        terminal
            .draw(|frame| {
                hit = draw(frame, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let width = buffer.area().width as usize;
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        // rebuild rows so assertions match what a person would read
        let text = cells
            .chunks(width)
            .map(|row| row.concat().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        (text, hit)
    }

    fn render(app: &App, width: u16, height: u16) -> String {
        render_with_hit(app, width, height).0
    }

    #[test]
    fn empty_store_renders_guidance_instead_of_blanks() {
        let dir = std::env::temp_dir().join(format!("yap-ui-empty-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let app = App::load(&store, None).unwrap();
        let text = render(&app, 100, 24);
        assert!(text.contains("no request selected"), "{text}");
        assert!(text.contains("yap new"), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lists_collection_headers_and_requests() {
        let (app, _dir) = app();
        let text = render(&app, 110, 26);
        assert!(text.contains("demo/"), "{text}");
        assert!(text.contains("list users"), "{text}");
        assert!(text.contains("GET"), "{text}");
        assert!(text.contains("https://api.test/users"), "{text}");
        assert!(text.contains("press Ctrl+Enter or Ctrl+R"), "{text}");
    }

    #[test]
    fn postman_tabs_separate_url_headers_and_body() {
        let (mut app, _dir) = app();
        // Select `create user`
        app.handle_key(KeyCode::Char('j'), KeyModifiers::NONE);

        // Default tab (1 Headers): URL bar + headers table
        let headers_view = render(&app, 110, 28);
        assert!(headers_view.contains("POST"), "{headers_view}");
        assert!(
            headers_view.contains("{{base_url}}/users"),
            "{headers_view}"
        );
        assert!(headers_view.contains("Accept"), "{headers_view}");
        assert!(headers_view.contains("application/json"), "{headers_view}");

        // Tab 2 (Body): pretty-printed JSON body, separate from headers
        app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
        let body_view = render(&app, 110, 28);
        assert!(body_view.contains("\"name\": \"Ada\""), "{body_view}");
        assert!(body_view.contains("{{base_url}}/users"), "{body_view}");
    }

    #[test]
    fn the_prepared_view_shows_resolved_urls_once_an_environment_is_chosen() {
        let (mut app, _dir) = app();
        for key in ['e', 'j', 'p'] {
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
        }
        let text = render(&app, 110, 30);
        assert!(text.contains("Env: dev"), "{text}");
        assert!(text.contains("https://dev.test/users"), "{text}");
        assert!(text.contains("Accept: application/json"), "{text}");
    }

    #[test]
    fn workspace_tui_renders_folder_collections_and_env_picker_modal() {
        let root = std::env::temp_dir().join(format!("yap-ui-ws-render-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("users")).unwrap();
        std::fs::create_dir_all(root.join("billing")).unwrap();
        std::fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join(PRIVATE_ENV_FILE),
            r#"{"dev": {"token": "super-secret"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("users/crud.http"),
            "### List users\nGET {{host}}/users?page=1\nAuthorization: Bearer {{token}}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("billing/invoices.http"),
            "### Invoices\nGET {{host}}/invoices\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("dev")).unwrap();

        let main_screen = render(&app, 110, 28);
        assert!(main_screen.contains("billing/"), "{main_screen}");
        assert!(main_screen.contains("users/"), "{main_screen}");
        assert!(main_screen.contains("Env: dev"), "{main_screen}");

        // Open Environment Switcher modal: private secret is masked by default.
        app.handle_key(KeyCode::Char('E'), KeyModifiers::NONE);
        let modal = render(&app, 110, 28);
        assert!(modal.contains("switch environment"), "{modal}");
        assert!(modal.contains("••••••••"), "{modal}");
        assert!(!modal.contains("super-secret"), "{modal}");

        // Press `s` to reveal private secrets.
        app.handle_key(KeyCode::Char('s'), KeyModifiers::NONE);
        let revealed = render(&app, 110, 28);
        assert!(revealed.contains("super-secret"), "{revealed}");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_response_is_rendered_with_its_status_and_body() {
        let (mut app, _dir) = app();
        app.start_request();
        app.finish_request(ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/list users".into(),
            method: "GET".into(),
            url: "https://api.test/users".into(),
            status: 200,
            status_text: "OK".into(),
            elapsed_ms: 42,
            size_bytes: 9,
            headers: vec![("x-trace".into(), "abc-123".into())],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: "{\"ok\":1}".into(),
            final_url: "https://api.test/users".into(),
        });
        let text = render(&app, 110, 30);
        assert!(text.contains("200 OK"), "{text}");
        assert!(text.contains("42 ms"), "{text}");
        assert!(text.contains("\"ok\": 1"), "{text}"); // pretty-printed

        // Toggle response headers tab
        app.handle_key(KeyCode::Char('H'), KeyModifiers::NONE);
        let hdrs = render(&app, 110, 30);
        assert!(hdrs.contains("x-trace"), "{hdrs}");
        assert!(hdrs.contains("abc-123"), "{hdrs}");
    }

    #[test]
    fn a_pending_request_shows_a_spinner() {
        let (mut app, _dir) = app();
        app.start_request();
        let text = render(&app, 100, 24);
        assert!(text.contains("sending"), "{text}");
    }

    #[test]
    fn editing_modes_and_dirty_markers_render_clearly() {
        let (mut app, dir) = app();
        // Cycle method -> marks dirty (`*` appears in list & URL bar)
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        let dirty_view = render(&app, 110, 28);
        assert!(dirty_view.contains("list users *"), "{dirty_view}");
        assert!(dirty_view.contains("POST"), "{dirty_view}");

        // URL edit mode
        app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
        let url_edit = render(&app, 110, 28);
        assert!(url_edit.contains("[editing URL]"), "{url_edit}");
        assert!(url_edit.contains("EDIT"), "{url_edit}");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

        // Header add prompt
        app.handle_key(KeyCode::Char('1'), KeyModifiers::NONE);
        app.handle_key(KeyCode::Char('a'), KeyModifiers::NONE);
        let kv_edit = render(&app, 110, 28);
        assert!(kv_edit.contains("add header (Name: Value):"), "{kv_edit}");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

        // Inline body editor
        app.handle_key(KeyCode::Char('b'), KeyModifiers::NONE);
        let body_edit = render(&app, 110, 28);
        assert!(body_edit.contains("EDIT BODY"), "{body_edit}");
        assert!(body_edit.contains("1 │"), "{body_edit}");
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

        std::fs::remove_dir_all(&dir).ok();
    }

    fn mouse_click(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn mouse_scroll(col: u16, row: u16, down: bool) -> MouseEvent {
        MouseEvent {
            kind: if down {
                MouseEventKind::ScrollDown
            } else {
                MouseEventKind::ScrollUp
            },
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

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
            body: (1..=30).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"),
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
        assert!(items.start > 3, "wrapped rows should push the gutter down: {}", items.start);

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
            EditMode::Body { row: 1, col: 2, .. }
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
        assert!(matches!(app.edit_mode(), EditMode::Body { row: 0, .. }));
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

    fn find_token_style(app: &App, width: u16, height: u16, token: &str) -> Option<(Color, Color)> {
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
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
                let cell = &buffer[(col, y as u16)];
                return Some((cell.fg, cell.bg));
            }
        }
        None
    }

    #[test]
    fn invalid_and_unresolved_variables_are_highlighted_in_red() {
        let root = std::env::temp_dir().join(format!("yap-ui-var-hl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(
            root.join(PUBLIC_ENV_FILE),
            r#"{"dev": {"host": "https://dev.test"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("api/check.http"),
            concat!(
                "@file_var = ok\n\n",
                "### Check vars\n",
                "POST {{host}}/{{missing_path}}?a={{file_var}}&b={{bad_param}}\n",
                "X-Valid: {{$uuid}}\n",
                "X-Invalid: {{$bogus}}\n",
                "X-Malformed: {{bad name}}\n\n",
                "{\"ok\": \"{{host}}\", \"err\": \"{{missing_body}}\"}\n",
            ),
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("api");

        // With no environment selected: `{{host}}` and `{{missing_path}}` are red-highlighted.
        assert_eq!(
            find_token_style(&app, 140, 28, "{{host}}"),
            Some((Color::White, Color::Red))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{missing_path}}"),
            Some((Color::White, Color::Red))
        );
        // Valid dynamic `{{$uuid}}` is yellow; unknown `{{$bogus}}` and malformed `{{bad name}}` are red.
        assert_eq!(
            find_token_style(&app, 140, 28, "{{$uuid}}"),
            Some((Color::Yellow, Color::Reset))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{$bogus}}"),
            Some((Color::White, Color::Red))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{bad name}}"),
            Some((Color::White, Color::Red))
        );

        // Select `dev` env: `{{host}}` turns yellow while `{{missing_path}}` stays red.
        app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
        assert_eq!(app.env_name(), Some("dev"));
        assert_eq!(
            find_token_style(&app, 140, 28, "{{host}}"),
            Some((Color::Yellow, Color::Reset))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{missing_path}}"),
            Some((Color::White, Color::Red))
        );

        // Query params in URL bar: file-level `@file_var` is yellow, missing `{{bad_param}}` is red.
        assert_eq!(
            find_token_style(&app, 140, 28, "{{file_var}}"),
            Some((Color::Yellow, Color::Reset))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{bad_param}}"),
            Some((Color::White, Color::Red))
        );

        // Body tab (2): `{{host}}` is yellow, `{{missing_body}}` is red.
        app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
        assert_eq!(
            find_token_style(&app, 140, 28, "{{missing_body}}"),
            Some((Color::White, Color::Red))
        );

        // Inline URL editing also highlights unresolved variables live.
        app.handle_key(KeyCode::Char('u'), KeyModifiers::NONE);
        assert_eq!(
            find_token_style(&app, 140, 28, "{{missing_path}}"),
            Some((Color::White, Color::Red))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{host}}"),
            Some((Color::Yellow, Color::Reset))
        );
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);

        std::fs::remove_dir_all(&root).ok();
    }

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
    fn norton_theme_renders_commander_blue_background_and_switches_via_modal_and_key() {
        let (mut app, dir) = app();
        assert_eq!(app.theme(), super::super::theme::Theme::Default);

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
        assert!(modal_text.contains("norton"), "{modal_text}");
        let modal_rects = modal_hit.theme_modal.clone().expect("theme modal hit map");

        // Clicking `norton` (row 1) immediately switches the live screen theme!
        app.handle_mouse(
            mouse_click(modal_rects.themes_inner.x + 2, modal_rects.themes_inner.y + 1),
            &modal_hit,
        );
        assert!(app.theme_picker_open());
        assert_eq!(app.theme_picker_cursor(), 1);
        assert_eq!(app.theme(), super::super::theme::Theme::Norton);

        // Cancelling with Esc restores the previous theme (`default`).
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!app.theme_picker_open());
        assert_eq!(app.theme(), super::super::theme::Theme::Default);

        // Re-open, select `norton`, and click `apply_button` to keep it.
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
        assert_eq!(app.theme(), super::super::theme::Theme::Norton);
        assert_eq!(app.message(), Some("theme: norton"));

        let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(110, 24)).unwrap();
        terminal
            .draw(|frame| {
                draw(frame, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        // Top bar uses cyan background, main panels use Norton blue background.
        assert_eq!(buffer[(10, 0)].bg, Color::Cyan);
        assert_eq!(buffer[(5, 5)].bg, Color::Blue);

        // `Shift+T` still quick-cycles to the next theme (`borland`).
        app.handle_key(KeyCode::Char('T'), KeyModifiers::SHIFT);
        assert_eq!(app.theme(), super::super::theme::Theme::Borland);
        assert_eq!(app.message(), Some("theme: borland"));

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
    fn shared_file_vars_current_file_wins_and_pre_post_global_tests_tabs_render() {
        let root = std::env::temp_dir().join(format!("yap-ui-js-tabs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::write(
            root.join("a/one.http"),
            "@shared = from-a\n@collide = from-a\n\n### One\nGET https://api.test/one\n",
        )
        .unwrap();
        std::fs::write(
            root.join("b/two.http"),
            "@collide = from-b\n\n< {%\n    client.global.set('boot', 'yes');\n%}\n\n### Two\nGET https://api.test/{{shared}}/{{collide}}\n\n> {%\n    client.test('ok', () => client.assert(response.status === 200));\n%}\n",
        )
        .unwrap();

        let ws = Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, None).unwrap();
        app.enter_dir("b");

        // Shared @var from a/one.http is visible, and b/two.http's @collide wins!
        let env = app.effective_env();
        assert_eq!(env.get("shared"), Some("from-a"));
        assert_eq!(env.get("collide"), Some("from-b"));

        // 3 Pre, 4 Post, 5 Global tabs render their content cleanly on a 140+ col terminal.
        app.handle_key(KeyCode::Char('4'), KeyModifiers::NONE);
        assert_eq!(app.request_tab(), RequestTab::Post);
        let post_text = render(&app, 150, 28);
        assert!(post_text.contains("3 Pre"), "{post_text}");
        assert!(post_text.contains("4 Post •"), "{post_text}");
        assert!(post_text.contains("5 Global •"), "{post_text}");
        assert!(post_text.contains("6 Resolved"), "{post_text}");
        assert!(post_text.contains("client.test('ok'"), "{post_text}");

        app.handle_key(KeyCode::Char('5'), KeyModifiers::NONE);
        assert_eq!(app.request_tab(), RequestTab::Global);
        let global_text = render(&app, 150, 28);
        assert!(global_text.contains("@collide"), "{global_text}");
        assert!(global_text.contains("client.global.set('boot', 'yes')"), "{global_text}");

        // Simulate script execution outcome and inspect Response `Tests` tab.
        let mut outcome = crate::script::ScriptOutcome::default();
        outcome.globals.insert("auth_token".into(), "tok_123".into());
        outcome.tests.push(crate::script::TestResult {
            name: "ok".into(),
            passed: true,
            message: None,
        });
        outcome.logs.push("hello from js".into());
        app.finish_request_with_script(
            ResponseRecord {
                timestamp: "2026-01-01T00:00:00Z".into(),
                request_ref: "b/Two".into(),
                method: "GET".into(),
                url: "https://api.test/from-a/from-b".into(),
                final_url: "https://api.test/from-a/from-b".into(),
                status: 200,
                status_text: "OK".into(),
                elapsed_ms: 10,
                size_bytes: 2,
                content_type: Some("application/json".into()),
                headers: vec![],
                body_kind: BodyKind::Text,
                body: "{}".into(),
            },
            outcome,
        );
        assert_eq!(app.effective_env().get("auth_token"), Some("tok_123"));

        // Switch Response tab to Tests (H twice: Body -> Headers -> Tests).
        app.handle_key(KeyCode::Char('H'), KeyModifiers::SHIFT);
        app.handle_key(KeyCode::Char('H'), KeyModifiers::SHIFT);
        assert_eq!(app.response_tab(), ResponseTab::Tests);
        let resp_text = render(&app, 150, 28);
        assert!(resp_text.contains("Tests (1/1)"), "{resp_text}");
        assert!(resp_text.contains("✓ ok"), "{resp_text}");
        assert!(resp_text.contains("hello from js"), "{resp_text}");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolved_tab_displays_environment_specific_proxy() {
        let root = std::env::temp_dir().join(format!("yap-ui-proxy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(
            root.join("http-client.env.json"),
            r#"{
  "direct": {
    "base_url": "https://api.test"
  },
  "corp": {
    "base_url": "https://api.test",
    "http_proxy_host": "proxy.corp.local",
    "http_proxy_port": 8080
  }
}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("api/health.http"),
            "### Health\nGET {{base_url}}/health\n\n### Local\nGET http://127.0.0.1:8080/health\n",
        )
        .unwrap();

        let ws = crate::workspace::Workspace::load(&root).unwrap();
        let mut app = App::load_workspace(ws, Some("corp")).unwrap();
        app.enter_dir("api");
        app.handle_key(KeyCode::Char('6'), KeyModifiers::NONE);

        let corp_text = render(&app, 120, 24);
        assert!(
            corp_text.contains("proxy: http://proxy.corp.local:8080"),
            "{corp_text}"
        );

        // Localhost/loopback requests in the same `corp` environment bypass the proxy.
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        let local_corp_text = render(&app, 120, 24);
        assert!(!local_corp_text.contains("proxy.corp.local"), "{local_corp_text}");
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);

        // Switch to `direct` environment: proxy disappears.
        app.handle_key(KeyCode::Char('e'), KeyModifiers::NONE);
        let direct_text = render(&app, 120, 24);
        assert!(!direct_text.contains("proxy.corp.local"), "{direct_text}");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn body_editor_cursor_moves_across_viewport_before_scrolling_and_clicks_stay_put() {
        let dir = std::env::temp_dir().join(format!("yap-ui-body-scroll-{}", uuid::Uuid::new_v4()));
        let store = crate::store::Store::at(&dir);
        let mut col = crate::model::Collection::new("demo");
        let mut r = crate::model::RequestDef::new("long", "POST", "https://api.test/items");
        let body_text = (0..80)
            .map(|i| format!("line-{i:02} value"))
            .collect::<Vec<_>>()
            .join("\n");
        r.body = Some(crate::model::Body {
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
            app.sync_body_editor_viewport(
                hit.body_editor_scroll,
                hit.body_editor_inner.height as usize,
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
        assert!(matches!(app.edit_mode(), EditMode::Body { row: 79, .. }));

        // Moving Up moves the cursor from bottom to top of the visible page
        // WITHOUT scrolling the viewport until it reaches the top line.
        for step in 1..height {
            app.handle_key(KeyCode::Up, KeyModifiers::NONE);
            let hit = sync_draw(&mut app);
            let expected_row = 79 - step;
            assert!(
                matches!(app.edit_mode(), EditMode::Body { row, .. } if *row == expected_row),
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
            EditMode::Body { row, .. } if *row == bottom_scroll - 1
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
            EditMode::Body { row, col: 4, .. } if *row == scrolled_top + 2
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
        let screen = render(&app, 120, 24);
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
            EditMode::Body { row, col: 3, .. } if *row == scrolled_top + 1
        ));

        std::fs::remove_dir_all(&dir).ok();
    }

    fn mouse_drag(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn mouse_up(col: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind: MouseEventKind::Up(MouseButton::Left),
            column: col,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn scrollbars_hide_when_fitting_and_render_and_drag_in_request_edit_and_response_panes() {
        let dir = std::env::temp_dir().join(format!("yap-ui-scrollbars-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        let mut col = Collection::new("demo");

        // Request 1: short content that fits without scrollbars.
        let mut short_req = RequestDef::new("short", "GET", "https://example.com/short");
        short_req.headers = vec![crate::model::Header {
            name: "Accept".into(),
            value: "application/json".into(),
        }];
        short_req.body = Some(crate::model::Body {
            lang: BodyLang::Text,
            content: "short body".into(),
        });
        col.requests.push(short_req);

        // Request 2: long headers and long body that overflow in view and edit modes.
        let mut long_req = RequestDef::new("long", "POST", "https://example.com/long");
        long_req.headers = (0..40)
            .map(|i| crate::model::Header {
                name: format!("X-Header-{i:02}"),
                value: format!("value-{i:02}"),
            })
            .collect();
        long_req.body = Some(crate::model::Body {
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
            app.sync_body_editor_viewport(
                hit.body_editor_scroll,
                hit.body_editor_inner.height as usize,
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
        assert_eq!(app.edit_mode(), &EditMode::None);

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
        assert_eq!(app.edit_mode(), &EditMode::None);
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
        assert!(matches!(app.edit_mode(), EditMode::Body { row: 79, .. }));
        assert!(hit_ed.body_editor_scroll > 0);

        // Click track at the top to jump to top of file; cursor remains at row 79,
        // and subsequent draws MUST NOT snap back to row 79!
        app.handle_mouse(mouse_click(ed_sb.track.x, ed_sb.track.y), &hit_ed);
        app.handle_mouse(mouse_up(ed_sb.track.x, ed_sb.track.y), &hit_ed);
        let (_, hit_ed_top) = sync_draw(&mut app);
        assert_eq!(hit_ed_top.body_editor_scroll, 0);
        assert!(
            matches!(app.edit_mode(), EditMode::Body { row: 79, .. }),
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
        let cached = crate::ui::app::format_response_body(&resp_record);
        app.finish_request_with_script_and_cache(resp_record, crate::script::ScriptOutcome::default(), cached);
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
        assert_eq!(hit_resp_scrolled.response_collapsible.len(), hit_resp.response_collapsible.len());

        std::fs::remove_dir_all(&dir).ok();
    }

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
        req.body = Some(crate::model::Body {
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
            app.sync_body_editor_viewport(
                hit.body_editor_scroll,
                hit.body_editor_inner.height as usize,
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
        use crate::ui::MouseCursor;

        let dir = std::env::temp_dir().join(format!("yap-mouse-cursor-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let mut col = Collection::new("demo");
        let mut req = RequestDef::new("users", "GET", "https://example.com/users");
        req.headers.push(crate::model::Header {
            name: "Accept".into(),
            value: "application/json".into(),
        });
        req.body = Some(crate::model::Body {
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
            app.sync_body_editor_viewport(
                hit.body_editor_scroll,
                hit.body_editor_inner.height as usize,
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
}
