use ratatui::prelude::*;

use super::super::app::{App, Entry};
use super::super::highlight::{BlockState, SyntaxLang, detect_body_lang, highlight_line};
use super::super::theme::ThemePalette;
use super::widgets::render_kv_rows;
use crate::fmt;
use crate::model::{Auth, AuthLocation, BodyLang, Environment};
use crate::script;

pub(super) fn render_request_headers(
    entry: &Entry,
    selected_row: Option<usize>,
    env: &Environment,
    palette: &ThemePalette,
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
        palette,
    )
}

pub(super) fn render_request_body(
    entry: &Entry,
    env: &Environment,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    if let Some(bf) = &entry.body_file {
        let prefix = if bf.resolve_variables { "<@" } else { "<" };
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("{prefix} {} ", bf.path.display()),
                palette.kv_key.bold(),
            ),
            Span::styled(
                if bf.resolve_variables {
                    "(external file, variables resolved)"
                } else {
                    "(external file, raw)"
                },
                palette.muted,
            ),
        ])];
        lines.push(Line::from(""));
        match entry.read_body_file_preview() {
            Some(Ok(content)) => {
                const MAX_PREVIEW_LINES: usize = 2_000;
                let mut iter = content.lines();
                let preview: Vec<String> = iter
                    .by_ref()
                    .take(MAX_PREVIEW_LINES)
                    .map(str::to_string)
                    .collect();
                let content_type = entry
                    .request
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-type"))
                    .map(|h| h.value.as_str());
                let lang = detect_body_lang(BodyLang::Text, content_type, &preview);
                let mut block_state = BlockState::Normal;
                let env_opt = bf.resolve_variables.then_some(env);
                for line in &preview {
                    lines.push(Line::from(highlight_line(
                        line,
                        lang,
                        &mut block_state,
                        env_opt,
                        palette,
                    )));
                }
                let remaining = iter.count();
                if remaining > 0 {
                    lines.push(
                        Line::from(format!(
                            "… ({remaining} more lines not shown in preview; full file is sent)"
                        ))
                        .style(palette.muted),
                    );
                }
            }
            Some(Err(err)) => {
                lines.push(Line::from(err).style(palette.error));
            }
            None => {}
        }
        return lines;
    }

    let Some(body) = &entry.request.body else {
        return vec![
            Line::from("(no request body — click or press b to edit inline, Ctrl+E for $EDITOR)")
                .style(palette.muted),
        ];
    };

    let formatted = serde_json::from_str::<serde_json::Value>(body.content.trim())
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| body.content.clone());

    let content_type = entry
        .request
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.as_str());
    let sample: Vec<String> = formatted.lines().take(8).map(str::to_string).collect();
    let lang = detect_body_lang(body.lang, content_type, &sample);
    let mut block_state = BlockState::Normal;
    formatted
        .lines()
        .map(|line| {
            Line::from(highlight_line(
                line,
                lang,
                &mut block_state,
                Some(env),
                palette,
            ))
        })
        .collect()
}

pub(super) fn render_request_script(
    entry: &Entry,
    scripts: &[String],
    empty_msg: &str,
    palette: &ThemePalette,
) -> Vec<Line<'static>> {
    if scripts.is_empty() {
        return vec![Line::from(empty_msg.to_string()).style(palette.muted)];
    }
    let base_dir = entry.file_path.as_deref().and_then(|p| p.parent());
    let mut lines = Vec::new();
    for (idx, raw) in scripts.iter().enumerate() {
        if idx > 0 {
            lines.push(Line::from(""));
        }
        match script::extract_script_source(raw, base_dir) {
            Ok(code) => {
                let mut block_state = BlockState::Normal;
                for l in code.lines() {
                    lines.push(Line::from(highlight_line(
                        l,
                        SyntaxLang::Js,
                        &mut block_state,
                        None,
                        palette,
                    )));
                }
            }
            Err(err) => {
                lines.push(Line::from(err).style(palette.error));
            }
        }
    }
    lines
}

pub(super) fn render_request_global(app: &App, palette: &ThemePalette) -> Vec<Line<'static>> {
    let (vars, scripts) = app.current_file_global_setup();
    let session = app.session_globals();
    let mut lines: Vec<Line<'static>> = Vec::new();

    if vars.is_empty() && scripts.is_empty() {
        lines.push(
            Line::from("(no file global @vars or setup JS — click or press Enter to edit)")
                .style(palette.muted),
        );
    } else {
        if !vars.is_empty() {
            lines.push(Line::from("file @variables").style(palette.muted));
            let env = app.effective_env();
            let mut block_state = BlockState::Normal;
            for (k, v) in &vars {
                let line_text = format!("@{k} = {v}");
                lines.push(Line::from(highlight_line(
                    &line_text,
                    SyntaxLang::Global,
                    &mut block_state,
                    Some(env),
                    palette,
                )));
            }
        }
        if !scripts.is_empty() {
            if !lines.is_empty() {
                lines.push(Line::from(""));
            }
            lines.push(Line::from("global setup JS").style(palette.muted));
            let base_dir = app
                .selected_entry()
                .and_then(|e| e.file_path.as_deref())
                .and_then(|p| p.parent());
            for raw in &scripts {
                match script::extract_script_source(raw, base_dir) {
                    Ok(code) => {
                        let mut block_state = BlockState::Normal;
                        for l in code.lines() {
                            lines.push(Line::from(highlight_line(
                                l,
                                SyntaxLang::Global,
                                &mut block_state,
                                None,
                                palette,
                            )));
                        }
                    }
                    Err(err) => lines.push(Line::from(err).style(palette.error)),
                }
            }
        }
    }

    if !session.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from("session globals (client.global)").style(palette.muted));
        for (k, v) in session {
            lines.push(Line::from(vec![
                Span::styled(k.clone(), palette.kv_key),
                Span::styled(" = ", palette.muted),
                Span::raw(v.clone()),
            ]));
        }
    }

    lines
}

pub(super) fn render_request_resolved(app: &App, palette: &ThemePalette) -> Vec<Line<'static>> {
    match app.prepared() {
        Some(Err(error)) => vec![
            Line::from(format!("cannot resolve: {error}")).style(palette.error),
            Line::from(""),
            Line::from("press e to cycle environments or E to open the environment switcher")
                .style(palette.muted),
        ],
        Some(Ok(prepared)) => {
            let mut lines: Vec<Line<'static>> = Vec::new();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{} ", prepared.method),
                    Style::default()
                        .fg(palette.method_color(prepared.method.as_str()))
                        .bold(),
                ),
                Span::raw(prepared.url.clone()),
            ]));
            if let Some(proxy) = &prepared.proxy {
                lines.push(Line::from(vec![
                    Span::styled("proxy: ", palette.muted),
                    Span::styled(proxy.clone(), palette.kv_key),
                ]));
            }
            lines.push(Line::from(""));
            if !prepared.headers.is_empty() {
                for header in &prepared.headers {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{}: ", header.name), palette.kv_key),
                        Span::raw(fmt::truncate(&header.value, 120)),
                    ]));
                }
            }
            if let Some(body) = &prepared.body {
                lines.push(Line::from(""));
                lines.push(Line::from("--- body ---").style(palette.muted));
                const MAX_PREVIEW_LINES: usize = 2_000;
                let mut iter = body.lines();
                for line in iter.by_ref().take(MAX_PREVIEW_LINES) {
                    lines.push(Line::from(line.to_string()));
                }
                let remaining = iter.count();
                if remaining > 0 {
                    lines.push(
                        Line::from(format!(
                            "… ({remaining} more lines not shown in preview; full body is sent)"
                        ))
                        .style(palette.muted),
                    );
                }
            }
            lines
        }
        None => vec![Line::from("(nothing selected)").style(palette.muted)],
    }
}
