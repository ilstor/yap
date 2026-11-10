//! Human-readable output: status lines, headers, bodies.
//!
//! Colour is off when stdout is not a terminal, when NO_COLOR/TERM=dumb says
//! so, or when --no-color is passed. Every writer goes through `Palette`, so
//! there is exactly one place that decides.

use std::io::IsTerminal;

use owo_colors::OwoColorize;

use crate::engine::PreparedRequest;
use crate::model::{BodyKind, ResponseRecord};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub enabled: bool,
}

impl Palette {
    /// `force` carries the --color / --no-color decision: Some(false) turns
    /// colour off unconditionally, Some(true) forces it on even when piped.
    pub fn new(force: Option<bool>) -> Palette {
        if let Some(force) = force {
            return Palette { enabled: force };
        }
        let tty = std::io::stdout().is_terminal();
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let dumb = std::env::var_os("TERM").is_some_and(|v| v == "dumb");
        Palette {
            enabled: tty && !no_color && !dumb,
        }
    }

    pub fn dim(&self, text: &str) -> String {
        if self.enabled {
            text.bright_black().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn bold(&self, text: &str) -> String {
        if self.enabled {
            text.bold().to_string()
        } else {
            text.to_string()
        }
    }

    pub fn status(&self, code: u16, text: &str) -> String {
        if !self.enabled {
            return text.to_string();
        }
        match code {
            200..=299 => text.green().to_string(),
            300..=399 => text.cyan().to_string(),
            400..=499 => text.yellow().to_string(),
            _ => text.red().to_string(),
        }
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// `GET https://host/path · 200 OK · 341 ms · 1.2 KB · application/json`
pub fn summary_line(palette: &Palette, record: &ResponseRecord) -> String {
    let status = format!("{} {}", record.status, record.status_text)
        .trim()
        .to_string();
    let mut parts = vec![
        palette.bold(&record.method),
        record.url.clone(),
        palette.status(record.status, &status),
        format!("{} ms", record.elapsed_ms),
        human_size(record.size_bytes),
    ];
    if let Some(ct) = &record.content_type {
        parts.push(palette.dim(ct));
    }
    let sep = palette.dim(" · ");
    parts.join(&sep)
}

pub fn print_headers(palette: &Palette, record: &ResponseRecord) {
    for (name, value) in &record.headers {
        println!("{} {}", palette.dim(&format!("{name}:")), value);
    }
}

pub fn print_body(palette: &Palette, record: &ResponseRecord) {
    match record.body_kind {
        BodyKind::Empty => println!("{}", palette.dim("(empty body)")),
        BodyKind::Binary => println!(
            "{}",
            palette.dim(&format!(
                "(binary body: {} bytes, not shown — use --out to save it)",
                record.size_bytes
            ))
        ),
        BodyKind::Text => match pretty_json(record) {
            Some(pretty) => println!("{pretty}"),
            None => println!("{}", record.body),
        },
    }
}

/// Pretty-print bodies that are JSON, whether or not the server said so.
pub fn pretty_json(record: &ResponseRecord) -> Option<String> {
    let looks_json = record
        .content_type
        .as_deref()
        .is_some_and(|ct| ct.contains("json"))
        || record.body.trim_start().starts_with('{')
        || record.body.trim_start().starts_with('[');
    if !looks_json {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(record.body.trim()).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

/// What we are about to send, variables and all. This is the answer to
/// "why is the server complaining".
pub fn print_prepared(palette: &Palette, prepared: &PreparedRequest) {
    println!(
        "{} {}",
        palette.bold(prepared.method.as_str()),
        prepared.url
    );
    let width = prepared
        .headers
        .iter()
        .map(|h| h.name.len())
        .max()
        .unwrap_or(0);
    for h in &prepared.headers {
        println!(
            "{} {}",
            palette.dim(&format!("{}:", h.name)),
            // keep the alignment of long values readable
            h.value
                .replace("\n", &format!("\n{}", " ".repeat(width + 1)))
        );
    }
    if let Some(body) = &prepared.body {
        println!("{}", palette.dim("-- body --"));
        println!("{body}");
    }
    println!(
        "{}",
        palette.dim(&format!(
            "timeout: {} · redirects: {}",
            if prepared.timeout_ms == 0 {
                "none".to_string()
            } else {
                format!("{} ms", prepared.timeout_ms)
            },
            if prepared.follow_redirects {
                "follow"
            } else {
                "off"
            }
        ))
    );
}

/// The line above a response: what we actually sent, and where it came from.
pub fn print_sent_note(palette: &Palette, prepared: &PreparedRequest, source: &str) {
    println!(
        "{} {} {}",
        palette.bold(prepared.method.as_str()),
        prepared.url,
        palette.dim(&format!("({source})"))
    );
}

pub fn print_redirect_note(palette: &Palette, record: &ResponseRecord) {
    if record.final_url != record.url {
        println!(
            "{}",
            palette.dim(&format!("→ redirected to {}", record.final_url))
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BodyKind;

    fn record() -> ResponseRecord {
        ResponseRecord {
            timestamp: "2024-01-01T00:00:00Z".into(),
            request_ref: "demo/req".into(),
            method: "GET".into(),
            url: "https://example.com/a".into(),
            status: 404,
            status_text: "Not Found".into(),
            elapsed_ms: 7,
            size_bytes: 9,
            headers: vec![("content-type".into(), "application/json".into())],
            content_type: Some("application/json".into()),
            body_kind: BodyKind::Text,
            body: "{\"a\":1}".into(),
            final_url: "https://example.com/a".into(),
        }
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn no_color_output_has_no_escape_codes() {
        let p = Palette { enabled: false };
        let line = summary_line(&p, &record());
        assert!(!line.contains('\x1b'), "got {line}");
        assert!(line.contains("404 Not Found"));
        assert!(line.contains("9 B"));
        assert!(line.contains("application/json"));
    }

    #[test]
    fn color_output_colours_the_status_but_keeps_the_text() {
        let p = Palette { enabled: true };
        let line = summary_line(&p, &record());
        assert!(line.contains('\x1b'));
        assert!(line.contains("404"));
    }

    #[test]
    fn json_bodies_are_pretty_printed() {
        assert_eq!(pretty_json(&record()).unwrap(), "{\n  \"a\": 1\n}");
    }

    #[test]
    fn bodies_that_are_not_json_are_left_alone() {
        let mut r = record();
        r.content_type = Some("text/html".into());
        r.body = "<html><body>hi</body></html>".into();
        assert!(pretty_json(&r).is_none());
    }

    #[test]
    fn palette_follows_the_environment() {
        // an explicit decision always wins over terminal detection
        assert!(!Palette::new(Some(false)).enabled);
        assert!(Palette::new(Some(true)).enabled);
    }
}
