use ratatui::prelude::*;
use ratatui::widgets::{Block, Paragraph};

use super::super::app::{App, EditMode, HitMap, Pane, RowKind};
use super::super::theme::ThemePalette;
use super::widgets::{focused, panel};

pub(super) fn draw_pane_separator(
    frame: &mut Frame,
    app: &App,
    area: Rect,
    palette: &ThemePalette,
) {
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

pub(super) fn sidebar_width(app: &App, total_width: u16) -> u16 {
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

pub(super) fn draw_top_bar(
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

pub(super) fn draw_list(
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

pub(super) fn draw_status(frame: &mut Frame, app: &App, area: Rect, palette: &ThemePalette) {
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
                Span::styled("Shift+Arrows", palette.key_hint),
                Span::raw(" sel  "),
                Span::styled("^C/^X/^V", palette.key_hint),
                Span::raw(" clip  "),
                Span::styled("^G/^U", palette.key_hint),
                Span::raw(" match  "),
                Span::styled("^Z/^Y", palette.key_hint),
                Span::raw(" undo/redo  "),
                Span::styled("Tab/S-Tab", palette.key_hint),
                Span::raw(" indent  "),
                Span::styled("Esc", palette.key_hint),
                Span::raw(" apply"),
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
            Span::raw(" body ("),
            Span::styled("Shift+Arrows", palette.key_hint),
            Span::raw("/"),
            Span::styled("Ctrl/Alt+←→", palette.key_hint),
            Span::raw("/"),
            Span::styled("^A/C/X/V", palette.key_hint),
            Span::raw("/"),
            Span::styled("^G/U", palette.key_hint),
            Span::raw("/"),
            Span::styled("^Z/Y", palette.key_hint),
            Span::raw("/"),
            Span::styled("Tab", palette.key_hint),
            Span::raw(")  "),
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
            Span::styled("M", palette.key_hint),
            Span::raw(" mouse  "),
            Span::styled("q/Esc", palette.key_hint),
            Span::raw(" quit  "),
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
