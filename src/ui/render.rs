//! Postman-style TUI drawing. Reads `App`, writes widgets — no state changes here.

use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::app::{
    App, EditMode, Entry, EnvModalHitMap, HitMap, KvTarget, Pane, RequestTab, ResponseTab, RowKind,
};
use crate::fmt;
use crate::model::{Auth, AuthLocation, BodyKind, BodyLang, Environment, ResponseRecord};
use crate::template::{self, VarStatus};

pub fn draw(frame: &mut Frame, app: &App) -> HitMap {
    let mut hit = HitMap::default();
    let area = frame.area();
    let [top_area, body_area, status_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(area);

    let (list_area, right_area) = if app.sidebar_collapsed() {
        (None, body_area)
    } else {
        let [list_area, right_area] =
            Layout::horizontal([Constraint::Percentage(30), Constraint::Min(30)]).areas(body_area);
        (Some(list_area), right_area)
    };

    let [url_area, request_area, response_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Percentage(42),
        Constraint::Min(5),
    ])
    .areas(right_area);

    draw_top_bar(frame, app, top_area, &mut hit);
    if let Some(list_area) = list_area {
        draw_list(frame, app, list_area, &mut hit);
    }
    draw_url_bar(frame, app, url_area, &mut hit);
    draw_request(frame, app, request_area, &mut hit);
    draw_response(frame, app, response_area, &mut hit);
    draw_status(frame, app, status_area);

    if app.env_picker_open() {
        draw_env_picker(frame, app, area, &mut hit);
    }

    hit
}

fn focused(app: &App, pane: Pane) -> bool {
    app.focus() == pane
}

fn panel(title: String, is_focused: bool) -> Block<'static> {
    let block = Block::bordered().title(format!(" {title} "));
    if is_focused {
        block.border_style(Style::default().fg(Color::Cyan))
    } else {
        block.border_style(Style::default().fg(Color::DarkGray))
    }
}

fn method_color(method: &str) -> Color {
    match method {
        "GET" => Color::Green,
        "POST" => Color::Yellow,
        "PUT" => Color::Blue,
        "PATCH" => Color::Magenta,
        "DELETE" => Color::Red,
        _ => Color::Cyan,
    }
}

fn cursor_spans(text: &str, cursor: usize, env: &Environment) -> Vec<Span<'static>> {
    let base = highlight_template_spans(text, env);
    let cursor_style = Style::default().fg(Color::Black).bg(Color::Yellow).bold();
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

fn draw_top_bar(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    let (toggle_text, toggle_style) = if app.sidebar_collapsed() {
        (
            " [▸ collections] ",
            Style::default().fg(Color::Black).bg(Color::Cyan).bold(),
        )
    } else {
        (" [◂] ", Style::default().fg(Color::Cyan).bold())
    };
    let toggle_w = toggle_text.chars().count() as u16;

    let mode_tag = if app.is_workspace() { ".http" } else { "store" };
    let title_text = format!(" yap ({mode_tag}) · {}", app.source_label());

    let (env_text, env_style) = match app.env_name() {
        Some(name) => (
            format!(" [ Env: {name} ({} vars) ] ", app.variable_count()),
            Style::default().fg(Color::Black).bg(Color::Green).bold(),
        ),
        None => (
            " [ Env: none ] ".to_string(),
            Style::default().fg(Color::DarkGray),
        ),
    };

    let [toggle_area, title_area, right_area] = Layout::horizontal([
        Constraint::Length(toggle_w),
        Constraint::Min(10),
        Constraint::Length(env_text.chars().count() as u16),
    ])
    .areas(area);

    hit.sidebar_toggle = toggle_area;
    hit.env_badge = right_area;

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(toggle_text, toggle_style))),
        toggle_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title_text,
            Style::default().fg(Color::White).bold(),
        ))),
        title_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(env_text, env_style))),
        right_area,
    );
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    let rows = app.rows();
    let inner_height = area.height.saturating_sub(2) as usize;

    let mut lines: Vec<Line<'static>> = Vec::new();
    for row in &rows {
        match row.kind {
            RowKind::Collection { collapsed, count } => {
                let arrow = if collapsed { "▸" } else { "▾" };
                let suffix = if collapsed {
                    format!(" ({count})")
                } else {
                    String::new()
                };
                let label = format!(" {arrow} {}/{suffix}", row.label);
                let style = if row.selected {
                    Style::default().bg(Color::DarkGray).fg(Color::White).bold()
                } else {
                    Style::default().fg(Color::Cyan).bold()
                };
                lines.push(Line::from(label).style(style));
            }
            RowKind::File => {
                lines.push(
                    Line::from(format!("   {}", row.label))
                        .style(Style::default().fg(Color::DarkGray).italic()),
                );
            }
            RowKind::Request => {
                let name_style = if row.selected {
                    Style::default().bg(Color::DarkGray).fg(Color::White).bold()
                } else {
                    Style::default()
                };
                let marker = if row.selected { "▸" } else { " " };
                let mut spans = vec![
                    Span::styled(
                        format!("{marker}{:>6} ", row.method),
                        Style::default().fg(method_color(&row.method)).bold(),
                    ),
                    Span::styled(row.label.clone(), name_style),
                ];
                if row.dirty {
                    spans.push(Span::styled(
                        " *",
                        Style::default().fg(Color::Yellow).bold(),
                    ));
                }
                if row.has_scripts {
                    spans.push(Span::styled(" [js]", Style::default().fg(Color::DarkGray)));
                }
                lines.push(Line::from(spans));
            }
        }
    }

    let selected_row = rows.iter().position(|row| row.selected).unwrap_or(0);
    let offset = selected_row.saturating_sub(inner_height.saturating_sub(1)) as u16;

    let title = format!(
        "collections{}{}",
        if app.filter().is_empty() {
            String::new()
        } else {
            format!(" · /{}", app.filter())
        },
        if app.entry_count() == 0 {
            " (none yet)"
        } else {
            ""
        }
    );

    let block = panel(title, focused(app, Pane::List));
    hit.list_area = area;
    hit.list_inner = block.inner(area);
    hit.list_scroll_offset = offset as usize;

    let paragraph = Paragraph::new(lines).scroll((offset, 0)).block(block);
    frame.render_widget(paragraph, area);
}

fn draw_url_bar(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    hit.url_area = area;

    let Some(entry) = app.selected_entry() else {
        let block = panel("request".to_string(), false);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "no request selected — press / to filter, or create one with `yap new`",
                Style::default().fg(Color::DarkGray),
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
                    .bg(method_color(&entry.request.method))
                    .bold(),
            ),
            Span::raw(" "),
        ];
        spans.extend(cursor_spans(value, *cursor, env));
        let block = Block::bordered()
            .title(format!(" {title} "))
            .border_style(Style::default().fg(Color::Yellow));
        let inner = block.inner(area);
        let prefix_w = (method_badge_text.chars().count() as u16).saturating_add(1);
        hit.url_edit_text = Rect {
            x: inner.x.saturating_add(prefix_w),
            y: inner.y,
            width: inner.width.saturating_sub(prefix_w),
            height: inner.height.min(1),
        };
        frame.render_widget(Paragraph::new(Line::from(spans)).block(block), area);
        return;
    }

    let title = if entry.script_count > 0 {
        format!("{breadcrumb}{dirty_mark} (scripts ignored)")
    } else {
        format!("{breadcrumb}{dirty_mark}")
    };

    let (method, url_display, resolved_err) = match app.request_tab() {
        RequestTab::Resolved => match app.prepared() {
            Some(Ok(prepared)) => (
                prepared.method.as_str().to_string(),
                prepared.url.clone(),
                None,
            ),
            Some(Err(err)) => (
                entry.request.method.clone(),
                entry.request.url.clone(),
                Some(err.as_str()),
            ),
            None => (
                entry.request.method.clone(),
                entry.request.url.clone(),
                None,
            ),
        },
        _ => (
            entry.request.method.clone(),
            entry.request.url.clone(),
            None,
        ),
    };

    let method_badge_text = format!(" {method} ");
    let mut spans = vec![
        Span::styled(
            method_badge_text.clone(),
            Style::default()
                .fg(Color::Black)
                .bg(method_color(&method))
                .bold(),
        ),
        Span::raw(" "),
    ];
    spans.extend(highlight_template_spans(&url_display, env));
    if resolved_err.is_some() {
        spans.push(Span::styled(
            "  [unresolved]",
            Style::default().fg(Color::Red).bold(),
        ));
    }

    let block = panel(title, false);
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
        Style::default().fg(Color::Black).bg(Color::Yellow).bold()
    } else {
        Style::default().fg(Color::Black).bg(Color::Cyan).bold()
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
            Paragraph::new(Line::from(Span::styled(
                save_label,
                Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
            ))),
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

fn highlight_template_spans(text: &str, env: &Environment) -> Vec<Span<'static>> {
    highlight_template_spans_with_base(text, env, Style::default())
}

fn highlight_template_spans_with_base(
    text: &str,
    env: &Environment,
    base_style: Style,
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
                VarStatus::Valid => Style::default().fg(Color::Yellow).bold(),
                VarStatus::Unresolved | VarStatus::Invalid => {
                    Style::default().fg(Color::White).bg(Color::Red).bold()
                }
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

fn draw_request(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    hit.request_area = area;

    let Some(entry) = app.selected_entry() else {
        let block = panel("details".to_string(), focused(app, Pane::Request));
        frame.render_widget(Paragraph::new("").block(block), area);
        return;
    };

    let header_count =
        entry.request.headers.len() + usize::from(!matches!(entry.request.auth, Auth::None));
    let param_count = entry.all_query_params().len();
    let body_label = if let Some(bf) = &entry.body_file {
        if bf.resolve_variables {
            "3 Body (<@file)".to_string()
        } else {
            "3 Body (<file)".to_string()
        }
    } else if let Some(body) = &entry.request.body {
        let lang = match body.lang {
            BodyLang::Json => "JSON",
            BodyLang::Form => "Form",
            BodyLang::Text => "Text",
        };
        format!("3 Body ({lang})")
    } else {
        "3 Body".to_string()
    };

    let tab_labels = [
        (RequestTab::Headers, format!("1 Headers ({header_count})")),
        (RequestTab::Params, format!("2 Params ({param_count})")),
        (RequestTab::Body, body_label),
        (RequestTab::Resolved, "4 Resolved".to_string()),
    ];

    let mut title_spans: Vec<Span<'static>> = Vec::new();
    let mut tab_x = area.x.saturating_add(1);
    let max_x = area.x.saturating_add(area.width.saturating_sub(1));
    for (idx, (tab, label)) in tab_labels.into_iter().enumerate() {
        if idx > 0 {
            title_spans.push(Span::styled(" │ ", Style::default().fg(Color::DarkGray)));
            tab_x = tab_x.saturating_add(3);
        }
        let (text, style) = if tab == app.request_tab() {
            (
                format!(" {label} "),
                Style::default().fg(Color::Black).bg(Color::Cyan).bold(),
            )
        } else {
            (label, Style::default().fg(Color::Gray))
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

    let editing_in_request = matches!(app.edit_mode(), EditMode::Kv { .. } | EditMode::Body { .. });
    let border_style = if editing_in_request {
        Style::default().fg(Color::Yellow)
    } else if focused(app, Pane::Request) {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let block = Block::bordered()
        .title(Line::from(title_spans))
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let env = app.effective_env();

    // Inline multi-line Body editor mode.
    if let EditMode::Body { lines, row, col } = app.edit_mode() {
        let [editor_area, hint_area] =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
        let editor_height = editor_area.height as usize;
        let scroll = row.saturating_sub(editor_height.saturating_sub(1)) as u16;
        hit.body_editor_inner = editor_area;
        hit.body_editor_scroll = scroll as usize;
        let rendered_lines: Vec<Line<'static>> = lines
            .iter()
            .enumerate()
            .map(|(i, text)| {
                let mut spans = vec![Span::styled(
                    format!("{:>3} │ ", i + 1),
                    Style::default().fg(if i == *row {
                        Color::Yellow
                    } else {
                        Color::DarkGray
                    }),
                )];
                if i == *row {
                    spans.extend(cursor_spans(text, *col, env));
                } else {
                    spans.extend(highlight_template_spans(text, env));
                }
                Line::from(spans)
            })
            .collect();
        frame.render_widget(
            Paragraph::new(rendered_lines).scroll((scroll, 0)),
            editor_area,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    " EDIT BODY ",
                    Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
                ),
                Span::raw(" "),
                Span::styled("Esc", Style::default().fg(Color::Cyan)),
                Span::raw(" apply  "),
                Span::styled("Ctrl+S", Style::default().fg(Color::Cyan)),
                Span::raw(" apply & save  "),
                Span::styled("Tab", Style::default().fg(Color::Cyan)),
                Span::raw(" indent"),
            ])),
            hint_area,
        );
        return;
    }

    // Optional inline KV editor prompt at the bottom of the Headers/Params pane.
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
            (render_request_headers(entry, cursor, env), cursor)
        }
        RequestTab::Params => {
            let has_params = !entry.all_query_params().is_empty();
            let cursor = req_focused
                .then_some(app.param_cursor())
                .filter(|_| has_params);
            (render_request_params(entry, cursor, env), cursor)
        }
        RequestTab::Body => (render_request_body(entry, env), None),
        RequestTab::Resolved => (render_request_resolved(app), None),
    };

    let content_height = content_area.height as usize;
    let scroll = match auto_scroll_row {
        Some(row) => row.saturating_sub(content_height.saturating_sub(1)) as u16,
        None => app
            .request_scroll()
            .min(lines.len().saturating_sub(content_height) as u16),
    };

    hit.request_inner = content_area;
    hit.request_scroll_offset = scroll as usize;

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        content_area,
    );

    if let (
        Some(prompt_area),
        EditMode::Kv {
            target,
            row,
            value,
            cursor,
        },
    ) = (kv_prompt_area, app.edit_mode())
    {
        let label = match (target, row) {
            (KvTarget::Header, None) => " add header (Name: Value): ",
            (KvTarget::Header, Some(_)) => " edit header (Name: Value): ",
            (KvTarget::Param, None) => " add param (key=value): ",
            (KvTarget::Param, Some(_)) => " edit param (key=value): ",
        };
        let prefix_w = (label.chars().count() as u16).saturating_add(1);
        hit.kv_edit_text = Rect {
            x: prompt_area.x.saturating_add(prefix_w),
            y: prompt_area.y,
            width: prompt_area.width.saturating_sub(prefix_w),
            height: prompt_area.height.min(1),
        };
        let mut spans = vec![
            Span::styled(
                label,
                Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
            ),
            Span::raw(" "),
        ];
        spans.extend(cursor_spans(value, *cursor, env));
        frame.render_widget(Paragraph::new(Line::from(spans)), prompt_area);
    }
}

fn render_kv_rows(
    pairs: &[(String, String)],
    empty_msg: &str,
    selected_row: Option<usize>,
    env: Option<&Environment>,
) -> Vec<Line<'static>> {
    if pairs.is_empty() {
        return vec![Line::from(empty_msg.to_string()).style(Style::default().fg(Color::DarkGray))];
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
                Style::default().fg(if is_selected {
                    Color::Yellow
                } else {
                    Color::DarkGray
                }),
            )];
            let padded_key = format!("{:<width$}", k, width = key_width);
            let key_style = Style::default().fg(Color::Cyan);
            if let Some(env) = env {
                spans.extend(highlight_template_spans_with_base(
                    &padded_key,
                    env,
                    key_style,
                ));
            } else {
                spans.push(Span::styled(padded_key, key_style));
            }
            spans.push(Span::styled(" : ", Style::default().fg(Color::DarkGray)));
            if let Some(env) = env {
                spans.extend(highlight_template_spans(v, env));
            } else {
                spans.push(Span::raw(v.clone()));
            }
            let line = Line::from(spans);
            if is_selected {
                line.style(Style::default().bg(Color::DarkGray))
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
    )
}

fn render_request_params(
    entry: &Entry,
    selected_row: Option<usize>,
    env: &Environment,
) -> Vec<Line<'static>> {
    let pairs = entry.all_query_params();
    render_kv_rows(
        &pairs,
        "(no query parameters — click or press a to add)",
        selected_row,
        Some(env),
    )
}

fn render_request_body(entry: &Entry, env: &Environment) -> Vec<Line<'static>> {
    if let Some(bf) = &entry.body_file {
        let prefix = if bf.resolve_variables { "<@" } else { "<" };
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("{prefix} {} ", bf.path.display()),
                Style::default().fg(Color::Cyan).bold(),
            ),
            Span::styled(
                if bf.resolve_variables {
                    "(external file, variables resolved)"
                } else {
                    "(external file, raw)"
                },
                Style::default().fg(Color::DarkGray),
            ),
        ])];
        lines.push(Line::from(""));
        match entry.read_body_file_preview() {
            Some(Ok(content)) => {
                for line in content.lines().take(200) {
                    if bf.resolve_variables {
                        lines.push(Line::from(highlight_template_spans(line, env)));
                    } else {
                        lines.push(Line::from(line.to_string()));
                    }
                }
            }
            Some(Err(err)) => {
                lines.push(Line::from(err).style(Style::default().fg(Color::Red)));
            }
            None => {}
        }
        return lines;
    }

    let Some(body) = &entry.request.body else {
        return vec![
            Line::from("(no request body — click or press b to edit inline, Ctrl+E for $EDITOR)")
                .style(Style::default().fg(Color::DarkGray)),
        ];
    };

    let formatted = if body.lang == BodyLang::Json {
        serde_json::from_str::<serde_json::Value>(body.content.trim())
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or_else(|| body.content.clone())
    } else {
        body.content.clone()
    };

    formatted
        .lines()
        .map(|line| Line::from(highlight_template_spans(line, env)))
        .collect()
}

fn render_request_resolved(app: &App) -> Vec<Line<'static>> {
    match app.prepared() {
        Some(Err(error)) => vec![
            Line::from(format!("cannot resolve: {error}")).style(Style::default().fg(Color::Red)),
            Line::from(""),
            Line::from("press e to cycle environments or E to open the environment switcher")
                .style(Style::default().fg(Color::DarkGray)),
        ],
        Some(Ok(prepared)) => {
            let mut lines: Vec<Line<'static>> = Vec::new();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} ", prepared.method),
                    Style::default()
                        .fg(method_color(prepared.method.as_str()))
                        .bold(),
                ),
                Span::raw(prepared.url.clone()),
            ]));
            lines.push(Line::from(""));
            if !prepared.headers.is_empty() {
                for header in &prepared.headers {
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{}: ", header.name),
                            Style::default().fg(Color::Cyan),
                        ),
                        Span::raw(fmt::truncate(&header.value, 120)),
                    ]));
                }
            }
            if let Some(body) = &prepared.body {
                lines.push(Line::from(""));
                lines.push(Line::from("--- body ---").style(Style::default().fg(Color::DarkGray)));
                for line in body.lines().take(200) {
                    lines.push(Line::from(line.to_string()));
                }
            }
            lines
        }
        None => vec![Line::from("(nothing selected)").style(Style::default().fg(Color::DarkGray))],
    }
}

fn draw_response(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    hit.response_area = area;

    let border_style = if focused(app, Pane::Response) {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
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
            None => "press r or Enter to send the selected request".to_string(),
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(Style::default().fg(Color::DarkGray))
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

    let body_tab_style = if app.response_tab() == ResponseTab::Body {
        Style::default().fg(Color::Black).bg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::Gray)
    };
    let hdr_tab_style = if app.response_tab() == ResponseTab::Headers {
        Style::default().fg(Color::Black).bg(Color::Cyan).bold()
    } else {
        Style::default().fg(Color::Gray)
    };

    let title_spans = vec![
        Span::raw(prefix_text),
        Span::styled(status_text, status_style(record.status)),
        Span::styled(meta_text, Style::default().fg(Color::DarkGray)),
        Span::styled(body_tab_text, body_tab_style),
        Span::styled(sep_text, Style::default().fg(Color::DarkGray)),
        Span::styled(hdr_tab_text, hdr_tab_style),
        Span::raw(" "),
    ];

    let block = Block::bordered()
        .title(Line::from(title_spans))
        .border_style(border_style);

    let mut lines: Vec<Line<'static>> = Vec::new();
    if record.final_url != record.url {
        lines.push(
            Line::from(format!("→ redirected to {}", record.final_url))
                .style(Style::default().fg(Color::DarkGray)),
        );
        lines.push(Line::from(""));
    }

    match app.response_tab() {
        ResponseTab::Body => match record.body_kind {
            BodyKind::Empty => {
                lines.push(Line::from("(empty body)").style(Style::default().fg(Color::DarkGray)));
            }
            BodyKind::Binary => {
                lines.push(
                    Line::from(format!(
                        "(binary body: {}, not shown — use `yap run … --out`)",
                        fmt::human_size(record.size_bytes)
                    ))
                    .style(Style::default().fg(Color::DarkGray)),
                );
            }
            BodyKind::Text => {
                let body = pretty_or_raw(record);
                lines.extend(body.lines().map(|line| Line::from(line.to_string())));
            }
        },
        ResponseTab::Headers => {
            lines.extend(render_kv_rows(
                &record.headers,
                "(no response headers)",
                None,
                None,
            ));
        }
    }

    let inner_height = area.height.saturating_sub(2) as usize;
    let scroll = app
        .scroll()
        .min((lines.len().saturating_sub(inner_height)) as u16);
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0))
            .block(block),
        area,
    );
}

fn draw_env_picker(frame: &mut Frame, app: &App, area: Rect, hit: &mut HitMap) {
    let modal_width = (area.width * 72 / 100).clamp(44, area.width.saturating_sub(2));
    let modal_height = (area.height * 65 / 100).clamp(10, area.height.saturating_sub(2));
    let popup = Rect {
        x: area.x + (area.width.saturating_sub(modal_width)) / 2,
        y: area.y + (area.height.saturating_sub(modal_height)) / 2,
        width: modal_width,
        height: modal_height,
    };

    frame.render_widget(Clear, popup);

    let outer = Block::bordered()
        .title(" switch environment ")
        .border_style(Style::default().fg(Color::Cyan));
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
            Style::default().bg(Color::DarkGray).fg(Color::White).bold()
        } else if is_active {
            Style::default().fg(Color::Green).bold()
        } else {
            Style::default()
        };
        env_lines.push(Line::from(format!("{prefix}{label}{dot}")).style(style));
    }

    let envs_block = Block::bordered()
        .title(" environments ")
        .border_style(Style::default().fg(Color::DarkGray));
    let envs_inner = envs_block.inner(envs_area);

    frame.render_widget(Paragraph::new(env_lines).block(envs_block), envs_area);

    // Right: variable preview for the highlighted environment.
    let preview = app.env_picker_preview();
    let var_lines: Vec<Line<'static>> = if app.env_picker_cursor() == 0 {
        vec![
            Line::from("no environment variables selected")
                .style(Style::default().fg(Color::DarkGray)),
            Line::from("(file-level @var declarations still resolve)")
                .style(Style::default().fg(Color::DarkGray)),
        ]
    } else if preview.is_empty() {
        vec![Line::from("(no variables)").style(Style::default().fg(Color::DarkGray))]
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
                        Style::default().fg(Color::Cyan),
                    ),
                    Span::styled(" = ", Style::default().fg(Color::DarkGray)),
                    Span::raw(display_val),
                ];
                if entry.secret {
                    spans.push(Span::styled(
                        " [private]",
                        Style::default().fg(Color::Yellow),
                    ));
                }
                Line::from(spans)
            })
            .collect()
    };

    frame.render_widget(
        Paragraph::new(var_lines).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(" variables ")
                .border_style(Style::default().fg(Color::DarkGray)),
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
            Span::styled(choose_key, Style::default().fg(Color::Cyan)),
            Span::raw(choose_txt),
            Span::styled(apply_key, Style::default().fg(Color::Cyan)),
            Span::raw(apply_txt),
            Span::raw(gap),
            Span::styled(secrets_key, Style::default().fg(Color::Cyan)),
            Span::raw(secrets_txt),
            Span::raw(gap),
            Span::styled(close_key, Style::default().fg(Color::Cyan)),
            Span::raw(close_txt),
        ])),
        footer_area,
    );
}

fn pretty_or_raw(record: &ResponseRecord) -> String {
    fmt::pretty_json(record).unwrap_or_else(|| record.body.clone())
}

fn status_style(status: u16) -> Style {
    let color = match status {
        200..=299 => Color::Green,
        300..=399 => Color::Cyan,
        400..=499 => Color::Yellow,
        _ => Color::Red,
    };
    Style::default().fg(color).bold()
}

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let line = if app.is_filtering() {
        Line::from(vec![
            Span::styled("filter: ", Style::default().fg(Color::DarkGray)),
            Span::raw(app.filter().to_string()),
            Span::styled(
                format!("  ({} of {})", app.selected_count(), app.entry_count()),
                Style::default().fg(Color::DarkGray),
            ),
        ])
    } else if let Some(message) = app.message() {
        Line::from(message.to_string())
    } else if app.is_editing() {
        match app.edit_mode() {
            EditMode::Url { .. } | EditMode::Kv { .. } => Line::from(vec![
                Span::styled(
                    " EDIT ",
                    Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
                ),
                Span::raw(" "),
                Span::styled("Enter", Style::default().fg(Color::Cyan)),
                Span::raw(" apply  "),
                Span::styled("Esc", Style::default().fg(Color::Cyan)),
                Span::raw(" cancel  "),
                Span::styled("←/→/Home/End", Style::default().fg(Color::Cyan)),
                Span::raw(" move"),
            ]),
            EditMode::Body { .. } => Line::from(vec![
                Span::styled(
                    " EDIT BODY ",
                    Style::default().fg(Color::Black).bg(Color::Yellow).bold(),
                ),
                Span::raw(" "),
                Span::styled("Esc", Style::default().fg(Color::Cyan)),
                Span::raw(" apply  "),
                Span::styled("Ctrl+S", Style::default().fg(Color::Cyan)),
                Span::raw(" apply & save  "),
                Span::styled("Arrows", Style::default().fg(Color::Cyan)),
                Span::raw(" move"),
            ]),
            EditMode::None => Line::from(""),
        }
    } else if app.show_help() {
        Line::from(vec![
            Span::styled("m", Style::default().fg(Color::Cyan)),
            Span::raw(" method  "),
            Span::styled("u", Style::default().fg(Color::Cyan)),
            Span::raw(" url  "),
            Span::styled("a/i/d", Style::default().fg(Color::Cyan)),
            Span::raw(" hdr/param  "),
            Span::styled("b/t", Style::default().fg(Color::Cyan)),
            Span::raw(" body/type  "),
            Span::styled("^E", Style::default().fg(Color::Cyan)),
            Span::raw(" $EDITOR  "),
            Span::styled("^S", Style::default().fg(Color::Cyan)),
            Span::raw(" save  "),
            Span::styled("r", Style::default().fg(Color::Cyan)),
            Span::raw(" send  "),
            Span::styled("e/E", Style::default().fg(Color::Cyan)),
            Span::raw(" env  "),
            Span::styled("R", Style::default().fg(Color::Cyan)),
            Span::raw(" reload  "),
            Span::styled("^B/\\", Style::default().fg(Color::Cyan)),
            Span::raw(" sidebar  "),
            Span::styled("M", Style::default().fg(Color::Cyan)),
            Span::raw(" mouse  "),
            Span::styled("?", Style::default().fg(Color::Cyan)),
            Span::raw(" hide"),
        ])
    } else {
        let pos = if app.selected_count() == 0 {
            "0/0".to_string()
        } else {
            format!("{}/{}", app.selected_position() + 1, app.selected_count())
        };
        Line::from(vec![
            Span::styled(format!(" {pos} "), Style::default().fg(Color::DarkGray)),
            Span::styled("· ", Style::default().fg(Color::DarkGray)),
            Span::styled("1-4", Style::default().fg(Color::Cyan)),
            Span::raw(" tabs  "),
            Span::styled("m/u/a/i/b", Style::default().fg(Color::Cyan)),
            Span::raw(" edit  "),
            Span::styled("^S", Style::default().fg(Color::Cyan)),
            Span::raw(" save  "),
            Span::styled("e/E", Style::default().fg(Color::Cyan)),
            Span::raw(" env  "),
            Span::styled("r", Style::default().fg(Color::Cyan)),
            Span::raw(" send  "),
            Span::styled("?", Style::default().fg(Color::Cyan)),
            Span::raw(" keys"),
        ])
    };
    frame.render_widget(Paragraph::new(line), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_file::{PRIVATE_ENV_FILE, PUBLIC_ENV_FILE};
    use crate::model::{Body, Collection, Environment, RequestDef};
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
        (App::load(&store, None).unwrap(), dir)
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
        assert!(text.contains("press r"), "{text}");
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

        // Tab 3 (Body): pretty-printed JSON body, separate from headers
        app.handle_key(KeyCode::Char('3'), KeyModifiers::NONE);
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

        // 4. Clicking Method badge cycles POST -> PUT; clicking URL opens URL editor.
        let (_, hit) = render_with_hit(&app, 110, 28);
        app.handle_mouse(
            mouse_click(hit.method_badge.x + 1, hit.method_badge.y),
            &hit,
        );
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
            body: "{}".into(),
            final_url: "https://dev.test/users".into(),
        });
        let (_, hit) = render_with_hit(&app, 110, 28);
        let resp_hdr_tab = hit
            .response_tabs
            .iter()
            .find(|(_, tab)| *tab == ResponseTab::Headers)
            .unwrap()
            .0;
        app.handle_mouse(mouse_click(resp_hdr_tab.x + 1, resp_hdr_tab.y), &hit);
        assert_eq!(app.response_tab(), ResponseTab::Headers);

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
    fn mouse_polish_save_button_editor_cursors_empty_states_and_modal_buttons() {
        let (mut app, dir) = app();

        // 1. Dirty request shows clickable `[ Save ]` button; clicking saves and clears dirty state.
        let (_, hit_clean) = render_with_hit(&app, 110, 28);
        assert_eq!(hit_clean.save_button.width, 0);

        app.handle_mouse(
            mouse_click(hit_clean.method_badge.x + 1, hit_clean.method_badge.y),
            &hit_clean,
        );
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

        // 3. Clicking empty-state prompts in Headers, Params, and Body opens inline add/edit.
        // `list users` has no headers, no params, and no body.
        let (_, hit) = render_with_hit(&app, 110, 28);
        app.handle_mouse(
            mouse_click(hit.request_inner.x + 2, hit.request_inner.y),
            &hit,
        );
        assert!(matches!(
            app.edit_mode(),
            EditMode::Kv {
                target: KvTarget::Header,
                row: None,
                ..
            }
        ));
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

        // Switch to Params tab and click empty row 0 -> opens add param prompt.
        let (_, hit) = render_with_hit(&app, 110, 28);
        let params_tab = hit
            .request_tabs
            .iter()
            .find(|(_, tab)| *tab == RequestTab::Params)
            .unwrap()
            .0;
        app.handle_mouse(mouse_click(params_tab.x + 1, params_tab.y), &hit);
        let (_, hit) = render_with_hit(&app, 110, 28);
        app.handle_mouse(
            mouse_click(hit.request_inner.x + 2, hit.request_inner.y),
            &hit,
        );
        assert!(matches!(
            app.edit_mode(),
            EditMode::Kv {
                target: KvTarget::Param,
                row: None,
                ..
            }
        ));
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

        // Params tab: file-level `@file_var` is yellow, missing `{{bad_param}}` is red.
        app.handle_key(KeyCode::Char('2'), KeyModifiers::NONE);
        assert_eq!(
            find_token_style(&app, 140, 28, "{{file_var}}"),
            Some((Color::Yellow, Color::Reset))
        );
        assert_eq!(
            find_token_style(&app, 140, 28, "{{bad_param}}"),
            Some((Color::White, Color::Red))
        );

        // Body tab: `{{host}}` is yellow, `{{missing_body}}` is red.
        app.handle_key(KeyCode::Char('3'), KeyModifiers::NONE);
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

        // Tab / BackTab skip hidden List pane and cycle cleanly between Request and Response.
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.focus(), Pane::Response);
        app.handle_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.focus(), Pane::Request);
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

        // `Ctrl+B` works regardless of focused pane (Request, Response, List) and even while editing.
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
}
