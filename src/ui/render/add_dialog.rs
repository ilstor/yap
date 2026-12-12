use ratatui::prelude::*;
use ratatui::widgets::{Block, Clear, Paragraph};

use super::super::app::{AddKind, AddModalHitMap, AddStep, App, HitMap};
use super::super::theme::ThemePalette;

pub(super) fn draw_add_dialog(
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
