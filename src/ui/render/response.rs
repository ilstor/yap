use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph, Wrap};

use super::super::app::{
    App, CollapsibleHit, HitMap, Pane, ResponseTab, ScrollbarTarget, compute_scrollbar_hit,
};
use super::super::theme::ThemePalette;
use super::widgets::{draw_scrollbar, focused, render_kv_rows, wrapped_line_count};
use crate::fmt;
use crate::model::{BodyKind, ResponseRecord};

pub(super) fn draw_response(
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
                            let style = match seg.kind {
                                fmt::JsonSegKind::Default => palette.base,
                                fmt::JsonSegKind::Key => palette.syn_key,
                                fmt::JsonSegKind::String => palette.syn_string,
                                fmt::JsonSegKind::Number => palette.syn_number,
                                fmt::JsonSegKind::Bool | fmt::JsonSegKind::Null => {
                                    palette.syn_bool_null
                                }
                                fmt::JsonSegKind::Punct => palette.syn_punct,
                                fmt::JsonSegKind::Muted => palette.muted,
                            };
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

fn pretty_or_raw(record: &ResponseRecord) -> String {
    fmt::pretty_json(record).unwrap_or_else(|| record.body.clone())
}
