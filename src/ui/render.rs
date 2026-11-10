//! Drawing. Reads `App`, writes widgets — no state changes here.

use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::app::{App, Pane, RequestView};
use crate::fmt;
use crate::model::{BodyKind, ResponseRecord};

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let [body_area, status_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(area);
    let [list_area, right_area] =
        Layout::horizontal([Constraint::Percentage(34), Constraint::Min(24)]).areas(body_area);
    let [request_area, response_area] =
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(4)]).areas(right_area);

    draw_list(frame, app, list_area);
    draw_request(frame, app, request_area);
    draw_response(frame, app, response_area);
    draw_status(frame, app, status_area);
}

fn focused(app: &App, pane: Pane) -> bool {
    app.focus() == pane
}

fn panel(title: &str, focused: bool) -> Block<'static> {
    let block = Block::bordered().title(format!(" {title} "));
    if focused {
        block.border_style(Style::default().fg(Color::Cyan))
    } else {
        block.border_style(Style::default().fg(Color::DarkGray))
    }
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let rows = app.rows();
    let inner_height = area.height.saturating_sub(2) as usize;

    let mut lines: Vec<Line<'static>> = Vec::new();
    for row in &rows {
        if row.header {
            lines.push(
                Line::from(format!(" ▸ {}", row.label))
                    .style(Style::default().fg(Color::DarkGray).bold()),
            );
        } else {
            let style = if row.selected {
                Style::default().bg(Color::DarkGray).bold()
            } else {
                Style::default()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{:>6} ", row.method),
                    Style::default().fg(Color::Yellow),
                ),
                Span::styled(row.label.clone(), style),
            ]));
        }
    }

    // keep the selection on screen: the smallest offset that shows it
    let selected_row = rows.iter().position(|row| row.selected).unwrap_or(0);
    let offset = selected_row.saturating_sub(inner_height.saturating_sub(1)) as u16;

    let paragraph = Paragraph::new(lines).scroll((offset, 0)).block(panel(
        &format!(
            " requests {}{}",
            if app.filter().is_empty() {
                String::new()
            } else {
                format!(" filter={}", app.filter())
            },
            if app.entry_count() == 0 {
                " (none yet)"
            } else {
                ""
            }
        ),
        focused(app, Pane::List),
    ));
    frame.render_widget(paragraph, area);
}

fn draw_request(frame: &mut Frame, app: &App, area: Rect) {
    let title = match app.view() {
        RequestView::Stored => " stored request ",
        RequestView::Prepared => " what would be sent ",
    };
    let block = panel(title, false);

    let Some(entry) = app.selected_entry() else {
        frame.render_widget(
            Paragraph::new("no request selected — press / to filter, or create one with `yap new`")
                .wrap(Wrap { trim: false })
                .block(block),
            area,
        );
        return;
    };

    let mut lines: Vec<Line<'static>> = Vec::new();
    match app.view() {
        RequestView::Stored => {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} ", entry.request.method),
                    Style::default().fg(Color::Yellow).bold(),
                ),
                Span::raw(entry.request.url.clone()),
            ]));
            lines.push(Line::from(""));
            push_request_body(&mut lines, &entry.request);
        }
        RequestView::Prepared => match app.prepared() {
            Some(Err(error)) => lines.push(Line::from(format!("cannot resolve: {error}"))),
            Some(Ok(prepared)) => {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{} ", prepared.method),
                        Style::default().fg(Color::Yellow).bold(),
                    ),
                    Span::raw(prepared.url.clone()),
                ]));
                lines.push(Line::from(""));
                for header in &prepared.headers {
                    lines.push(Line::from(format!(
                        "{}: {}",
                        header.name,
                        fmt::truncate(&header.value, 100)
                    )));
                }
                if let Some(body) = &prepared.body {
                    lines.push(Line::from(""));
                    lines.push(
                        Line::from("--- body ---").style(Style::default().fg(Color::DarkGray)),
                    );
                    for line in body.lines().take(40) {
                        lines.push(Line::from(line.to_string()));
                    }
                }
            }
            None => lines.push(Line::from("(nothing selected)")),
        },
    }

    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(block),
        area,
    );
}

fn push_request_body(lines: &mut Vec<Line<'static>>, request: &crate::model::RequestDef) {
    if !request.headers.is_empty() {
        lines.push(Line::from("--- headers ---").style(Style::default().fg(Color::DarkGray)));
        for header in &request.headers {
            lines.push(Line::from(format!("{}: {}", header.name, header.value)));
        }
    }
    if !request.query.is_empty() {
        lines.push(Line::from("--- query ---").style(Style::default().fg(Color::DarkGray)));
        for (key, value) in &request.query {
            lines.push(Line::from(format!("{key}={value}")));
        }
    }
    if let Some(body) = &request.body {
        lines.push(
            Line::from(format!("--- body ({:?}) ---", body.lang))
                .style(Style::default().fg(Color::DarkGray)),
        );
        for line in body.content.lines().take(40) {
            lines.push(Line::from(line.to_string()));
        }
    }
}

fn draw_response(frame: &mut Frame, app: &App, area: Rect) {
    let block = panel(" response ", focused(app, Pane::Response));

    if app.pending() {
        frame.render_widget(
            Paragraph::new(format!("{} sending…", app.spinner_char())).block(block),
            area,
        );
        return;
    }

    let Some(record) = app.response() else {
        let hint = match app.message() {
            Some(message) => message.to_string(),
            None => "press r to send the selected request".to_string(),
        };
        frame.render_widget(
            Paragraph::new(hint).wrap(Wrap { trim: false }).block(block),
            area,
        );
        return;
    };

    let mut lines: Vec<Line<'static>> = Vec::new();
    for (kind, value) in fmt::summary(record) {
        let style = match kind {
            fmt::Part::Method => Style::default().bold(),
            fmt::Part::Status => status_style(record.status),
            fmt::Part::ContentType => Style::default().fg(Color::DarkGray),
            _ => Style::default(),
        };
        lines.push(Line::from(Span::styled(value, style)));
    }
    if record.final_url != record.url {
        lines.push(
            Line::from(format!("→ {}", record.final_url))
                .style(Style::default().fg(Color::DarkGray)),
        );
    }
    lines.push(Line::from(""));

    match record.body_kind {
        BodyKind::Empty => {
            lines.push(Line::from("(empty body)").style(Style::default().fg(Color::DarkGray)))
        }
        BodyKind::Binary => lines.push(
            Line::from(format!(
                "(binary body: {} bytes, not shown)",
                fmt::human_size(record.size_bytes)
            ))
            .style(Style::default().fg(Color::DarkGray)),
        ),
        BodyKind::Text => {
            let body = pretty_or_raw(record);
            lines.extend(body.lines().map(|line| Line::from(line.to_string())));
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
    } else if app.show_help() {
        Line::from(vec![
            Span::styled("q", Style::default().fg(Color::Cyan)),
            Span::raw(" quit   "),
            Span::styled("↑↓ j/k", Style::default().fg(Color::Cyan)),
            Span::raw(" select   "),
            Span::styled("/", Style::default().fg(Color::Cyan)),
            Span::raw(" filter   "),
            Span::styled("r", Style::default().fg(Color::Cyan)),
            Span::raw(" send   "),
            Span::styled("p", Style::default().fg(Color::Cyan)),
            Span::raw(" stored/sent   "),
            Span::styled("e", Style::default().fg(Color::Cyan)),
            Span::raw(" environment   "),
            Span::styled("tab", Style::default().fg(Color::Cyan)),
            Span::raw(" other pane   "),
            Span::styled("j/k", Style::default().fg(Color::Cyan)),
            Span::raw(" scroll body   "),
            Span::styled("c", Style::default().fg(Color::Cyan)),
            Span::raw(" clear   "),
            Span::styled("?", Style::default().fg(Color::Cyan)),
            Span::raw(" hide keys"),
        ])
    } else {
        let env = match app.env_name() {
            Some(name) => format!("env {name} ({} vars)", app.variable_count()),
            None if app.variable_count() == 0 => "no environment".to_string(),
            None => format!("{} vars", app.variable_count()),
        };
        Line::from(vec![
            Span::styled(
                format!("{}/{} ", app.selected_position() + 1, app.selected_count()),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(env, Style::default().fg(Color::DarkGray)),
            Span::raw("   press ? for keys"),
        ])
    };
    frame.render_widget(Paragraph::new(line), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Collection, Environment, RequestDef};
    use crate::store::Store;
    use ratatui::Terminal;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};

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
            r
        });
        store.save_collection(&collection).unwrap();
        let mut env = Environment::new("dev");
        env.set("base_url", "https://dev.test");
        store.save_env(&env).unwrap();
        (App::load(&store, None).unwrap(), dir)
    }

    fn render(app: &App, width: u16, height: u16) -> String {
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let width = buffer.area().width as usize;
        let cells: Vec<&str> = buffer.content().iter().map(|cell| cell.symbol()).collect();
        // rebuild rows so assertions match what a person would read
        cells
            .chunks(width)
            .map(|row| row.concat().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn empty_store_renders_guidance_instead_of_blanks() {
        let dir = std::env::temp_dir().join(format!("yap-ui-empty-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        let app = App::load(&store, None).unwrap();
        let text = render(&app, 90, 24);
        assert!(text.contains("no request selected"), "{text}");
        assert!(text.contains("yap new"), "{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn lists_collection_headers_and_requests() {
        let (app, _dir) = app();
        let text = render(&app, 100, 24);
        assert!(text.contains("demo"), "{text}");
        assert!(text.contains("list users"), "{text}");
        assert!(text.contains("GET"), "{text}");
        assert!(text.contains("https://api.test/users"), "{text}");
        assert!(text.contains("press r"), "{text}");
    }

    #[test]
    fn the_prepared_view_shows_resolved_urls_once_an_environment_is_chosen() {
        let (mut app, _dir) = app();
        for key in ['e', 'j', 'p'] {
            app.handle_key(KeyCode::Char(key), KeyModifiers::NONE);
        }
        let text = render(&app, 110, 30);
        assert!(text.contains("https://dev.test/users"), "{text}");
        assert!(text.contains("Accept: application/json"), "{text}");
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
            headers: vec![],
            content_type: Some("application/json".into()),
            body_kind: crate::model::BodyKind::Text,
            body: "{\"ok\":1}".into(),
            final_url: "https://api.test/users".into(),
        });
        let text = render(&app, 110, 30);
        assert!(text.contains("200 OK"), "{text}");
        assert!(text.contains("42 ms"), "{text}");
        assert!(text.contains("\"ok\": 1"), "{text}"); // pretty-printed
    }

    #[test]
    fn a_pending_request_shows_a_spinner() {
        let (mut app, _dir) = app();
        app.start_request();
        let text = render(&app, 80, 20);
        assert!(text.contains("sending"), "{text}");
    }
}
