//! Postman-style TUI drawing. Reads `App`, writes widgets — no state changes here.

mod add_dialog;
mod chrome;
mod pickers;
mod request;
mod request_tabs;
mod response;
mod url_bar;
mod widgets;

#[cfg(test)]
mod tests;

use ratatui::prelude::*;
use ratatui::widgets::Block;

use super::app::{App, HitMap, compute_split_heights};

use add_dialog::draw_add_dialog;
use chrome::{draw_list, draw_pane_separator, draw_status, draw_top_bar, sidebar_width};
use pickers::{draw_env_picker, draw_method_picker, draw_theme_picker};
use request::draw_request;
use response::draw_response;
use url_bar::draw_url_bar;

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
