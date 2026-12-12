mod basic;
mod chrome_and_modals;
mod highlighting;
mod mouse;
mod scrolling;
mod separator_and_cursor;

use ratatui::Terminal;
use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::prelude::Color;

use super::super::app::{App, HitMap};
use super::draw;
use crate::model::{Body, BodyLang, Collection, Environment, RequestDef};
use crate::store::Store;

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
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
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

fn find_token_style(app: &App, width: u16, height: u16, token: &str) -> Option<(Color, Color)> {
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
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
