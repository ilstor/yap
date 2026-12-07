//! Human-readable CLI output: colour decisions and printing.
//!
//! The wording comes from `fmt`; this file only decides how it looks. Colour is
//! off when stdout is not a terminal, when NO_COLOR/TERM=dumb says so, or when
//! --no-color is passed — `Palette` is the one place that decides.

use std::io::{self, BufWriter, IsTerminal, Write};

use owo_colors::OwoColorize;

use crate::engine::PreparedRequest;
use crate::fmt::{self, Part};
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

pub fn summary_line(palette: &Palette, record: &ResponseRecord) -> String {
    let parts = fmt::summary(record)
        .into_iter()
        .map(|(kind, value)| match kind {
            Part::Method => palette.bold(&value),
            Part::Status => palette.status(record.status, &value),
            Part::ContentType => palette.dim(&value),
            _ => value,
        })
        .collect::<Vec<_>>();
    let separator = palette.dim(" · ");
    parts.join(&separator)
}

pub fn print_headers(palette: &Palette, record: &ResponseRecord) {
    for (name, value) in &record.headers {
        println!("{} {}", palette.dim(&format!("{name}:")), value);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collapse {
    Yes { per_array: usize, global: usize },
    No,
}

pub fn print_body(palette: &Palette, record: &ResponseRecord) {
    let collapse = if std::io::stdout().is_terminal() {
        Collapse::Yes {
            per_array: fmt::DEFAULT_PER_ARRAY_BUDGET,
            global: fmt::DEFAULT_GLOBAL_BUDGET,
        }
    } else {
        Collapse::No
    };
    let mut out = BufWriter::new(std::io::stdout().lock());
    if let Err(e) = write_body(&mut out, palette, record, collapse)
        && e.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("yap: could not print body: {e}");
    }
    let _ = out.flush();
}

pub fn write_body<W: Write>(
    w: &mut W,
    palette: &Palette,
    record: &ResponseRecord,
    collapse: Collapse,
) -> io::Result<()> {
    let mut err = io::stderr().lock();
    write_body_with_err(w, &mut err, palette, record, collapse)
}

fn write_body_with_err<W: Write, E: Write>(
    w: &mut W,
    err_w: &mut E,
    palette: &Palette,
    record: &ResponseRecord,
    collapse: Collapse,
) -> io::Result<()> {
    match record.body_kind {
        BodyKind::Empty => writeln!(w, "{}", palette.dim("(empty body)")),
        BodyKind::Binary => writeln!(
            w,
            "{}",
            palette.dim(&format!(
                "(binary body: {} bytes, not shown — use --out to save it)",
                record.size_bytes
            ))
        ),
        BodyKind::Text => {
            if record.body.trim().is_empty() || !fmt::looks_like_json(record) {
                return writeln!(w, "{}", record.body);
            }
            if record.body.len() < fmt::STREAMING_THRESHOLD {
                return match fmt::pretty_json(record) {
                    Some(pretty) => writeln!(w, "{pretty}"),
                    None => writeln!(w, "{}", record.body),
                };
            }

            match collapse {
                Collapse::Yes { per_array, global } => {
                    let mut buf = Vec::new();
                    let cfg = fmt::BudgetCfg { per_array, global };
                    match fmt::pretty_json_streamed(record.body.as_bytes(), cfg, &mut buf) {
                        fmt::PrettyResult::Ok { .. } => {
                            w.write_all(&buf)?;
                            writeln!(w)
                        }
                        fmt::PrettyResult::Err { message, .. } => {
                            writeln!(w, "{}", record.body)?;
                            w.flush()?;
                            writeln!(
                                err_w,
                                "{}",
                                palette.dim(&format!(
                                    "warning: invalid JSON ({message}); showing raw body"
                                ))
                            )
                        }
                    }
                }
                Collapse::No => {
                    match fmt::pretty_json_streamed(
                        record.body.as_bytes(),
                        fmt::BudgetCfg::unbounded(),
                        w,
                    ) {
                        fmt::PrettyResult::Ok { .. } => writeln!(w),
                        fmt::PrettyResult::Err { printed, message } => {
                            if !printed {
                                writeln!(w, "{}", record.body)?;
                                w.flush()?;
                                writeln!(
                                    err_w,
                                    "{}",
                                    palette.dim(&format!(
                                        "warning: invalid JSON ({message}); showing raw body"
                                    ))
                                )
                            } else {
                                writeln!(w)?;
                                w.flush()?;
                                writeln!(
                                    err_w,
                                    "{}",
                                    palette.dim(&format!("warning: JSON parse error ({message})"))
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What we are about to send, variables and all. This is the answer to
/// "why is the server complaining".
pub fn print_prepared(palette: &Palette, prepared: &PreparedRequest) {
    println!(
        "{} {}",
        palette.bold(prepared.method.as_str()),
        prepared.url
    );
    for h in &prepared.headers {
        println!("{} {}", palette.dim(&format!("{}:", h.name)), h.value);
    }
    if let Some(body) = &prepared.body {
        println!("{}", palette.dim("-- body --"));
        println!("{body}");
    }
    let proxy_part = match &prepared.proxy {
        Some(proxy) => format!(" · proxy: {proxy}"),
        None => String::new(),
    };
    println!(
        "{}",
        palette.dim(&format!(
            "timeout: {} · redirects: {}{proxy_part}",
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
    use crate::model::ResponseRecord;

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
    fn no_color_output_has_no_escape_codes_and_keeps_the_text() {
        let p = Palette { enabled: false };
        let line = summary_line(&p, &record());
        assert!(!line.contains('\x1b'), "got {line}");
        assert_eq!(line, fmt::plain_summary_line(&record()));
    }

    #[test]
    fn color_output_styles_but_does_not_change_the_text() {
        let p = Palette { enabled: true };
        let line = summary_line(&p, &record());
        assert!(line.contains('\x1b'));
        assert!(line.contains("404"));
    }

    #[test]
    fn an_explicit_choice_beats_terminal_detection() {
        assert!(!Palette::new(Some(false)).enabled);
        assert!(Palette::new(Some(true)).enabled);
    }

    fn large_array_record(items: usize) -> ResponseRecord {
        let mut r = record();
        let elems = (0..items).map(|i| format!(r#"{{"id":{i},"pad":"xxxxxxxxxx"}}"#)).collect::<Vec<_>>().join(",");
        r.body = format!(r#"{{"items":[{elems}],"next_cursor":"c"}}"#);
        assert!(r.body.len() >= fmt::STREAMING_THRESHOLD);
        r
    }

    #[test]
    fn write_body_collapses_when_requested_and_prints_full_when_unbounded() {
        let p = Palette { enabled: false };
        let r = large_array_record(3_000);

        let mut out_tty = Vec::new();
        let mut err_tty = Vec::new();
        write_body_with_err(
            &mut out_tty,
            &mut err_tty,
            &p,
            &r,
            Collapse::Yes {
                per_array: 500,
                global: 5_000,
            },
        )
        .unwrap();
        let s_tty = String::from_utf8(out_tty).unwrap();
        assert!(s_tty.contains("… 2,500 more items"));
        assert!(s_tty.contains("\"next_cursor\": \"c\""));
        assert!(err_tty.is_empty());

        let mut out_pipe = Vec::new();
        let mut err_pipe = Vec::new();
        write_body_with_err(&mut out_pipe, &mut err_pipe, &p, &r, Collapse::No).unwrap();
        let s_pipe = String::from_utf8(out_pipe).unwrap();
        assert!(!s_pipe.contains("more items"));
        assert!(s_pipe.contains("\"id\": 2999"));
        assert!(err_pipe.is_empty());
    }

    #[test]
    fn write_body_invalid_json_mid_stream_modes() {
        let p = Palette { enabled: false };
        let mut r = large_array_record(3_000);
        // Corrupt the JSON near the end so printed > 0
        r.body.truncate(r.body.len() - 25);
        r.body.push_str("BROKEN");

        // Collapse::Yes buffers and falls back cleanly to raw without duplicate output
        let mut out_tty = Vec::new();
        let mut err_tty = Vec::new();
        write_body_with_err(
            &mut out_tty,
            &mut err_tty,
            &p,
            &r,
            Collapse::Yes {
                per_array: 500,
                global: 5_000,
            },
        )
        .unwrap();
        let s_tty = String::from_utf8(out_tty).unwrap();
        let e_tty = String::from_utf8(err_tty).unwrap();
        assert_eq!(s_tty.trim_end(), r.body);
        assert!(e_tty.contains("invalid JSON"));
        assert!(e_tty.contains("line"), "{e_tty}");

        // Collapse::No streams partial output and reports error on stderr
        let mut out_pipe = Vec::new();
        let mut err_pipe = Vec::new();
        write_body_with_err(&mut out_pipe, &mut err_pipe, &p, &r, Collapse::No).unwrap();
        let s_pipe = String::from_utf8(out_pipe).unwrap();
        let e_pipe = String::from_utf8(err_pipe).unwrap();
        assert!(s_pipe.contains("\"id\": 0"));
        assert!(!s_pipe.contains("BROKEN"));
        assert!(e_pipe.contains("JSON parse error"));
        assert!(e_pipe.contains("line"), "{e_pipe}");

        // Collapse::No with nothing written yet falls back to raw and notes on stderr
        let mut raw = record();
        raw.body = "x".repeat(fmt::STREAMING_THRESHOLD + 16);
        let mut out_raw = Vec::new();
        let mut err_raw = Vec::new();
        write_body_with_err(&mut out_raw, &mut err_raw, &p, &raw, Collapse::No).unwrap();
        assert_eq!(String::from_utf8(out_raw).unwrap(), format!("{}\n", raw.body));
        let e_raw = String::from_utf8(err_raw).unwrap();
        assert!(e_raw.contains("invalid JSON"), "{e_raw}");
        assert!(e_raw.contains("line"), "{e_raw}");
    }

    #[test]
    fn write_body_ndjson_and_whitespace_stay_raw() {
        let p = Palette { enabled: false };
        let mut r = record();
        r.content_type = Some("application/x-ndjson".into());
        let line = "{\"a\":1}\n";
        r.body = line.repeat(10_000);
        assert!(r.body.len() >= fmt::STREAMING_THRESHOLD);

        let mut out = Vec::new();
        let mut err = Vec::new();
        write_body_with_err(&mut out, &mut err, &p, &r, Collapse::No).unwrap();
        assert_eq!(String::from_utf8(out).unwrap().trim_end(), r.body.trim_end());
        assert!(err.is_empty());

        let mut ws = record();
        ws.body = "   \n  ".into();
        let mut out_ws = Vec::new();
        let mut err_ws = Vec::new();
        write_body_with_err(&mut out_ws, &mut err_ws, &p, &ws, Collapse::No).unwrap();
        assert_eq!(String::from_utf8(out_ws).unwrap(), "   \n  \n");
        assert!(err_ws.is_empty());
    }
}
