use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph};

use super::super::app::{App, EditMode, HitMap, Pane};
use super::super::theme::ThemePalette;
use super::widgets::{cursor_spans, focused, highlight_template_spans, panel};

pub(super) fn draw_url_bar(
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
