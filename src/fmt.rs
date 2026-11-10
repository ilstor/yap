//! Text formatting with no opinion about colour or terminals.
//!
//! Both front-ends need the same strings — a size a human can read, a status
//! line, a pretty-printed body — so the construction lives here once. Colour is
//! added on top by `output` for the CLI and by the widgets in `ui`; neither
//! invents its own wording.

use crate::model::ResponseRecord;

/// One field of a response summary, tagged so a front-end can style it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Method,
    Url,
    Status,
    Elapsed,
    Size,
    ContentType,
}

/// The summary of a response, in display order.
pub fn summary(record: &ResponseRecord) -> Vec<(Part, String)> {
    let mut parts = vec![
        (Part::Method, record.method.clone()),
        (Part::Url, record.url.clone()),
        (Part::Status, status_text(record)),
        (Part::Elapsed, format!("{} ms", record.elapsed_ms)),
        (Part::Size, human_size(record.size_bytes)),
    ];
    if let Some(content_type) = &record.content_type {
        parts.push((Part::ContentType, content_type.clone()));
    }
    parts
}

/// `404 Not Found`, with no trailing space when the reason phrase is missing.
pub fn status_text(record: &ResponseRecord) -> String {
    format!("{} {}", record.status, record.status_text)
        .trim()
        .to_string()
}

/// The summary with no styling, for logs, the TUI's status bar and tests.
pub fn plain_summary_line(record: &ResponseRecord) -> String {
    summary(record)
        .into_iter()
        .map(|(_, value)| value)
        .collect::<Vec<_>>()
        .join(" · ")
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

/// Cut to `max` characters on a character boundary, with an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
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
    fn summary_is_ordered_and_styleable() {
        let parts = summary(&record());
        let kinds: Vec<Part> = parts.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            vec![
                Part::Method,
                Part::Url,
                Part::Status,
                Part::Elapsed,
                Part::Size,
                Part::ContentType
            ]
        );
        assert_eq!(
            plain_summary_line(&record()),
            "GET · https://example.com/a · 404 Not Found · 7 ms · 9 B · application/json"
        );
    }

    #[test]
    fn no_content_type_means_no_extra_separator() {
        let mut r = record();
        r.content_type = None;
        let line = plain_summary_line(&r);
        assert!(line.ends_with("9 B"), "{line}");
        assert!(!line.ends_with("·"));
    }

    #[test]
    fn status_without_a_reason_phrase_has_no_trailing_space() {
        let mut r = record();
        r.status_text = String::new();
        assert_eq!(status_text(&r), "404");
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
    fn truncating_stays_on_a_character_boundary() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 5), "hell…");
        let result = truncate("émoji 🎯 test", 4);
        assert_eq!(result, "émo…");
        assert!(result.chars().all(|c| c != '\u{fffd}'));
    }
}
