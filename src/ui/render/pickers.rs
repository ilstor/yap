use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph, Wrap};

use super::super::app::{
    App, EnvModalHitMap, HitMap, METHODS, MethodModalHitMap, ThemeModalHitMap,
};
use super::super::theme::{Theme, ThemePalette};

pub(super) fn draw_env_picker(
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

pub(super) fn draw_theme_picker(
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

pub(super) fn draw_method_picker(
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
            Span::styled(
                prefix,
                if is_cursor {
                    palette.row_selected
                } else {
                    Style::default()
                },
            ),
            Span::styled(format!("{method:<8}"), method_style),
            Span::styled(
                dot,
                if is_cursor {
                    palette.row_selected
                } else {
                    palette.env_active
                },
            ),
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
