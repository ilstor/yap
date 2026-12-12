//! Text formatting with no opinion about colour or terminals.
//!
//! Both front-ends need the same strings — a size a human can read, a status
//! line, a pretty-printed body — so the construction lives here once. Colour is
//! added on top by `output` for the CLI and by the widgets in `ui`; neither
//! invents its own wording.

mod stream;
mod tree;

#[cfg(test)]
mod tests;

pub use stream::pretty_json_streamed;
pub use tree::{
    FlatRow, FlatSeg, JsonNode, JsonSegKind, JsonTree, NodeKind, flatten_json, json_tree,
};

use std::fmt as stdfmt;

use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::model::ResponseRecord;

/// Bodies at or above this size use the streaming JSON pretty-printer.
pub const STREAMING_THRESHOLD: usize = 64 * 1024;

/// Default per-array and global element caps when collapsing large JSON responses.
pub const DEFAULT_PER_ARRAY_BUDGET: usize = 500;
pub const DEFAULT_GLOBAL_BUDGET: usize = 5_000;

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

/// True when `content_type` is a line-delimited JSON format (NDJSON / JSONL / json-seq).
///
/// Must be checked as a short-circuit reject before `jsonish_content_type` or
/// `starts_with_json_syntax`, because `"application/x-ndjson".contains("json")`
/// is true and NDJSON lines also start with `{` or `[`.
pub fn is_ndjson_content_type(ct: Option<&str>) -> bool {
    let Some(ct) = ct else {
        return false;
    };
    let media = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    media.contains("ndjson")
        || media.contains("jsonl")
        || media.contains("json-lines")
        || media.contains("jsonlines")
        || media.contains("json-seq")
}

pub fn jsonish_content_type(ct: Option<&str>) -> bool {
    ct.is_some_and(|ct| ct.to_ascii_lowercase().contains("json"))
}

pub fn starts_with_json_syntax(body: &str) -> bool {
    let trimmed = body.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

/// Gate for whether a response body should be routed to the JSON pretty-printer:
/// non-empty, not NDJSON, and either declared JSON or starting with JSON syntax.
pub fn looks_like_json(record: &ResponseRecord) -> bool {
    !record.body.trim().is_empty()
        && !is_ndjson_content_type(record.content_type.as_deref())
        && (jsonish_content_type(record.content_type.as_deref())
            || starts_with_json_syntax(&record.body))
}

/// Element budget for `pretty_json_streamed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetCfg {
    pub per_array: usize,
    pub global: usize,
}

impl Default for BudgetCfg {
    fn default() -> Self {
        Self {
            per_array: DEFAULT_PER_ARRAY_BUDGET,
            global: DEFAULT_GLOBAL_BUDGET,
        }
    }
}

impl BudgetCfg {
    pub fn unbounded() -> Self {
        Self {
            per_array: usize::MAX,
            global: usize::MAX,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrettyResult {
    Ok {
        /// Total array elements omitted across all collapsed arrays.
        omitted: usize,
    },
    Err {
        printed: bool,
        message: String,
    },
}

pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Cut to `max` characters on a character boundary, with an ellipsis.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Skips one value while counting the elements it hides — array elements at any
/// depth, every other value (and empty arrays) as one — so collapse notes stay
/// truthful for nested arrays without silently dropping empty containers.
struct SkippedCounter<'a>(&'a mut usize);

pub(super) struct CountSeed<'a>(pub(super) &'a mut usize);

impl<'de> DeserializeSeed<'de> for CountSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(SkippedCounter(self.0))
    }
}

impl<'de> Visitor<'de> for SkippedCounter<'_> {
    type Value = ();

    fn expecting(&self, f: &mut stdfmt::Formatter) -> stdfmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, _v: bool) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_i64<E: serde::de::Error>(self, _v: i64) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_u64<E: serde::de::Error>(self, _v: u64) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_i128<E: serde::de::Error>(self, _v: i128) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_u128<E: serde::de::Error>(self, _v: u128) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_f64<E: serde::de::Error>(self, _v: f64) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_str<E: serde::de::Error>(self, _v: &str) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        *self.0 += 1;
        Ok(())
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        *self.0 += 1;
        while map.next_key::<IgnoredAny>()?.is_some() {
            map.next_value::<IgnoredAny>()?;
        }
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut saw_any = false;
        while seq.next_element_seed(CountSeed(self.0))?.is_some() {
            saw_any = true;
        }
        if !saw_any {
            *self.0 += 1;
        }
        Ok(())
    }
}
