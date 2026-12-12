use ratatui::prelude::*;
use ratatui::widgets::Block;

use super::super::app::{App, Pane, ScrollbarHit};
use super::super::theme::ThemePalette;
use crate::model::Environment;
use crate::template::{self, VarStatus};

pub(super) fn focused(app: &App, pane: Pane) -> bool {
    app.focus() == pane
}

pub(super) fn panel(title: String, is_focused: bool, palette: &ThemePalette) -> Block<'static> {
    let block = Block::bordered().title(format!(" {title} "));
    if is_focused {
        block.border_style(palette.panel_focused)
    } else {
        block.border_style(palette.panel_unfocused)
    }
}

pub(super) fn cursor_spans(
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

pub(super) fn highlight_template_spans(
    text: &str,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Span<'static>> {
    highlight_template_spans_with_base(text, env, Style::default(), palette)
}

pub(super) fn highlight_template_spans_with_base(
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

pub(super) fn render_kv_rows(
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

pub(super) fn draw_scrollbar(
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

pub(super) fn wrapped_line_count(lines: &[Line<'_>], width: u16) -> usize {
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
