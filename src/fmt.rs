//! Text formatting with no opinion about colour or terminals.
//!
//! Both front-ends need the same strings — a size a human can read, a status
//! line, a pretty-printed body — so the construction lives here once. Colour is
//! added on top by `output` for the CLI and by the widgets in `ui`; neither
//! invents its own wording.

use std::fmt as stdfmt;
use std::io::{self, Write};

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

struct State<W: Write> {
    out: W,
    depth: usize,
    per_array: usize,
    global: usize,
    printed: usize,
    printed_any: bool,
    /// Elements dropped due to the global cap; reported once in a footer.
    omitted_global: usize,
    omitted_total: usize,
}

/// Skips one value while counting the elements it hides — array elements at any
/// depth, every other value (and empty arrays) as one — so collapse notes stay
/// truthful for nested arrays without silently dropping empty containers.
struct SkippedCounter<'a>(&'a mut usize);

struct CountSeed<'a>(&'a mut usize);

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

struct Vis<'a, W: Write>(&'a mut State<W>);

struct VisSeed<'a, W: Write>(&'a mut State<W>);

// Writes the element separator + indent only once `SeqAccess` confirms an element exists,
// so empty arrays emit `[]` with no output rollback.
struct ElemSeed<'a, W: Write> {
    st: &'a mut State<W>,
    first: bool,
}

fn write_indent(out: &mut impl Write, depth: usize) -> io::Result<()> {
    for _ in 0..depth {
        out.write_all(b"  ")?;
    }
    Ok(())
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

fn io_err<E: serde::de::Error>(err: impl stdfmt::Display) -> E {
    serde::de::Error::custom(err)
}

impl<'de, 'a, W: Write> DeserializeSeed<'de> for VisSeed<'a, W> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(Vis(self.0))
    }
}

impl<'de, 'a, W: Write> DeserializeSeed<'de> for ElemSeed<'a, W> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        if self.first {
            self.st.out.write_all(b"\n").map_err(io_err)?;
        } else {
            self.st.out.write_all(b",\n").map_err(io_err)?;
        }
        write_indent(&mut self.st.out, self.st.depth).map_err(io_err)?;
        self.st.printed += 1;
        deserializer.deserialize_any(Vis(self.st))
    }
}

impl<'de, 'a, W: Write> Visitor<'de> for Vis<'a, W> {
    type Value = ();

    fn expecting(&self, f: &mut stdfmt::Formatter) -> stdfmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<(), E> {
        self.0
            .out
            .write_all(if v { b"true" } else { b"false" })
            .map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<(), E> {
        serde_json::to_writer(&mut self.0.out, &v).map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<(), E> {
        serde_json::to_writer(&mut self.0.out, &v).map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<(), E> {
        serde_json::to_writer(&mut self.0.out, &v).map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<(), E> {
        serde_json::to_writer(&mut self.0.out, &v).map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<(), E> {
        match serde_json::Number::from_f64(v) {
            Some(n) => serde_json::to_writer(&mut self.0.out, &n).map_err(io_err)?,
            None => self.0.out.write_all(b"null").map_err(io_err)?,
        }
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<(), E> {
        serde_json::to_writer(&mut self.0.out, v).map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<(), E> {
        self.0.out.write_all(b"null").map_err(io_err)?;
        self.0.printed_any = true;
        Ok(())
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<(), E> {
        self.visit_unit()
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.0.out.write_all(b"[").map_err(io_err)?;
        self.0.printed_any = true;
        self.0.depth += 1;

        let mut printed_here: usize = 0;
        let mut hit_per_array = false;
        let mut hit_global = false;

        loop {
            if printed_here >= self.0.per_array {
                hit_per_array = true;
                break;
            }
            if self.0.printed >= self.0.global {
                hit_global = true;
                break;
            }
            let first = printed_here == 0;
            match seq.next_element_seed(ElemSeed {
                st: self.0,
                first,
            })? {
                Some(()) => printed_here += 1,
                None => break,
            }
        }

        let mut note_emitted = false;
        if hit_per_array || hit_global {
            let mut drained: usize = 0;
            while seq.next_element_seed(CountSeed(&mut drained))?.is_some() {}
            if drained > 0 {
                self.0.omitted_total += drained;
                if hit_per_array {
                    // Per-array collapses report their own inline count so each
                    // array in a multi-array envelope (`warnings`/`data`) gets a note.
                    self.0.out.write_all(b"\n").map_err(io_err)?;
                    write_indent(&mut self.0.out, self.0.depth).map_err(io_err)?;
                    let unit = if drained == 1 { "item" } else { "items" };
                    write!(
                        self.0.out,
                        "… {} more {unit} — use `yap run … --out` for the full body",
                        format_count(drained)
                    )
                    .map_err(io_err)?;
                    note_emitted = true;
                } else {
                    // Global-cap collapses stay silent inline and roll up into a
                    // single truthful footer at the end of the document.
                    self.0.omitted_global += drained;
                }
            }
        }

        self.0.depth -= 1;
        if printed_here > 0 || note_emitted {
            self.0.out.write_all(b"\n").map_err(io_err)?;
            write_indent(&mut self.0.out, self.0.depth).map_err(io_err)?;
        }
        self.0.out.write_all(b"]").map_err(io_err)?;
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.0.out.write_all(b"{").map_err(io_err)?;
        self.0.printed_any = true;
        self.0.depth += 1;
        let mut first = true;

        // Unlike `visit_seq` (which needs `ElemSeed` because `next_element` deserializes
        // the value before returning), `next_key` yields `Option<String>` before the value
        // is deserialized, so we can emit the separator only once a key is present.
        while let Some(key) = map.next_key::<String>()? {
            if first {
                self.0.out.write_all(b"\n").map_err(io_err)?;
                first = false;
            } else {
                self.0.out.write_all(b",\n").map_err(io_err)?;
            }
            write_indent(&mut self.0.out, self.0.depth).map_err(io_err)?;
            serde_json::to_writer(&mut self.0.out, &key).map_err(io_err)?;
            self.0.out.write_all(b": ").map_err(io_err)?;
            map.next_value_seed(VisSeed(self.0))?;
        }

        self.0.depth -= 1;
        if !first {
            self.0.out.write_all(b"\n").map_err(io_err)?;
            write_indent(&mut self.0.out, self.0.depth).map_err(io_err)?;
        }
        self.0.out.write_all(b"}").map_err(io_err)?;
        Ok(())
    }
}

/// Stream-format JSON bytes straight into `w` with O(depth) memory, preserving
/// document key order and optionally collapsing large arrays.
pub fn pretty_json_streamed(body: &[u8], cfg: BudgetCfg, w: &mut impl Write) -> PrettyResult {
    if body.trim_ascii().is_empty() {
        return PrettyResult::Err {
            printed: false,
            message: "empty JSON body".to_string(),
        };
    }

    let mut state = State {
        out: w,
        depth: 0,
        per_array: cfg.per_array,
        global: cfg.global,
        printed: 0,
        printed_any: false,
        omitted_global: 0,
        omitted_total: 0,
    };

    let mut de = serde_json::Deserializer::from_slice(body);
    match de.deserialize_any(Vis(&mut state)).and_then(|()| de.end()) {
        Ok(()) => {
            if state.omitted_global > 0 {
                let unit = if state.omitted_global == 1 {
                    "element"
                } else {
                    "elements"
                };
                if let Err(e) = write!(
                    state.out,
                    "\n… {} more {unit} elided — use `yap run … --out` for the full body",
                    format_count(state.omitted_global)
                ) {
                    return PrettyResult::Err {
                        printed: state.printed_any,
                        message: e.to_string(),
                    };
                }
            }
            PrettyResult::Ok {
                omitted: state.omitted_total,
            }
        }
        Err(e) => PrettyResult::Err {
            printed: state.printed_any,
            message: e.to_string(),
        },
    }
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

    fn stream_to_string(input: &str, cfg: BudgetCfg) -> (PrettyResult, String) {
        let mut buf = Vec::new();
        let res = pretty_json_streamed(input.as_bytes(), cfg, &mut buf);
        (res, String::from_utf8(buf).unwrap())
    }

    #[test]
    fn streamed_golden_parity_preserves_key_order_and_edge_values() {
        let input = r#"{"z":1,"a":2,"empty_obj":{},"empty_arr":[],"nested":[ [], {} ],"esc":"a\/b\nc\u0001é🎯","nums":[-0.0,1.0,1e2,1e-7,1e+300,123456789012345678901234567890]}"#;
        let expected = concat!(
            "{\n",
            "  \"z\": 1,\n",
            "  \"a\": 2,\n",
            "  \"empty_obj\": {},\n",
            "  \"empty_arr\": [],\n",
            "  \"nested\": [\n",
            "    [],\n",
            "    {}\n",
            "  ],\n",
            "  \"esc\": \"a/b\\nc\\u0001é🎯\",\n",
            "  \"nums\": [\n",
            "    -0.0,\n",
            "    1.0,\n",
            "    100.0,\n",
            "    1e-7,\n",
            "    1e+300,\n",
            "    1.2345678901234568e+29\n",
            "  ]\n",
            "}"
        );
        let (res, out) = stream_to_string(input, BudgetCfg::unbounded());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });
        assert_eq!(out, expected);
    }

    #[test]
    fn streamed_matches_to_string_pretty_for_key_sorted_fixture_and_scalars() {
        let sorted = r#"{"a":[1,true,false,null,"x"],"b":{"c":1.5,"d":{}}}"#;
        let dom: serde_json::Value = serde_json::from_str(sorted).unwrap();
        let dom_pretty = serde_json::to_string_pretty(&dom).unwrap();
        let (res, out) = stream_to_string(sorted, BudgetCfg::unbounded());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });
        assert_eq!(out, dom_pretty);

        for scalar in ["null", "42", "\"s\"", "true", "[1,2]"] {
            let dom: serde_json::Value = serde_json::from_str(scalar).unwrap();
            let (res, out) = stream_to_string(scalar, BudgetCfg::unbounded());
            assert_eq!(res, PrettyResult::Ok { omitted: 0 });
            assert_eq!(out, serde_json::to_string_pretty(&dom).unwrap());
        }
    }

    #[test]
    fn streamed_budget_collapses_501_but_not_500_elements() {
        let exact_500 = format!(
            "[{}]",
            (0..500).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        );
        let (res, out) = stream_to_string(&exact_500, BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });
        assert!(!out.contains("more items"));

        let over_501 = format!(
            "[{}]",
            (0..501).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        );
        let (res, out) = stream_to_string(&over_501, BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 1 });
        assert!(out.contains("… 1 more item — use `yap run … --out` for the full body"));
    }

    #[test]
    fn streamed_multi_array_envelope_does_not_starve_later_arrays_and_prints_trailing_keys() {
        let warnings = (0..600).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let data = (0..2000).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let input = format!(
            r#"{{"warnings":[{warnings}],"data":[{data}],"next_cursor":"abc","total":2600}}"#
        );
        let (res, out) = stream_to_string(&input, BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 100 + 1500 });
        assert!(out.contains("… 100 more items"));
        assert!(out.contains("… 1,500 more items"));
        assert!(out.contains("\"next_cursor\": \"abc\""));
        assert!(out.contains("\"total\": 2600"));
    }

    #[test]
    fn streamed_nested_budget_emits_one_truthful_global_cap_footer() {
        let inner = format!(
            "[{}]",
            (0..500).map(|i| i.to_string()).collect::<Vec<_>>().join(",")
        );
        let outer = format!(
            "[{}]",
            std::iter::repeat_n(inner.as_str(), 500)
                .collect::<Vec<_>>()
                .join(",")
        );
        let (res, out) = stream_to_string(&outer, BudgetCfg::default());
        // 9 full inner arrays (9 * 501 = 4,509) + 10th outer slot (4,510) +
        // 490 elements of the 10th inner array hit the 5,000 global cap, leaving
        // 10 items in the 10th inner array + 490 * 500 = 245,000 in the rest.
        assert_eq!(res, PrettyResult::Ok { omitted: 245_010 });
        assert_eq!(out.matches("more item").count(), 0, "{out}");
        assert_eq!(out.matches("more elements elided").count(), 1, "{out}");
        assert!(out.contains("… 245,010 more elements elided"), "{out}");

        // Collapsed arrays of empty arrays still report their true count instead of 0.
        let empties = format!("[{}]", std::iter::repeat_n("[]", 505).collect::<Vec<_>>().join(","));
        let (res, out) = stream_to_string(&empties, BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 5 });
        assert!(out.contains("… 5 more items"), "{out}");
    }

    #[test]
    fn streamed_parse_errors_report_offset_and_whether_output_was_written() {
        let (res, _) = stream_to_string("{\"a\": [1, 2,", BudgetCfg::unbounded());
        match res {
            PrettyResult::Err { printed, message } => {
                assert!(printed, "partial output was already written");
                assert!(message.contains("line"), "{message}");
            }
            other => panic!("expected Err, got {other:?}"),
        }

        let (res, out) = stream_to_string("xyz", BudgetCfg::unbounded());
        match res {
            PrettyResult::Err { printed, message } => {
                assert!(!printed, "nothing should be written before failing");
                assert!(message.contains("line"), "{message}");
            }
            other => panic!("expected Err, got {other:?}"),
        }
        assert!(out.is_empty());

        let (res, _) = stream_to_string("{\"a\":1}\n{\"b\":2}", BudgetCfg::unbounded());
        match res {
            PrettyResult::Err { printed, message } => {
                assert!(printed);
                assert!(message.contains("trailing characters"), "{message}");
            }
            other => panic!("expected Err, got {other:?}"),
        }
    }

    #[test]
    fn streamed_empty_and_ndjson_handling() {
        for empty in ["", "   \n\t "] {
            let (res, out) = stream_to_string(empty, BudgetCfg::default());
            assert!(matches!(res, PrettyResult::Err { printed: false, .. }));
            assert!(out.is_empty());

            let mut r = record();
            r.body = empty.into();
            assert!(!looks_like_json(&r));
        }

        let (res, out) = stream_to_string("{}", BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });
        assert_eq!(out, "{}");

        let (res, out) = stream_to_string("[]", BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });
        assert_eq!(out, "[]");

        for ct in [
            "application/x-ndjson",
            "application/jsonl; charset=utf-8",
            "application/json-lines",
            "application/json-seq",
        ] {
            let mut ndjson = record();
            ndjson.content_type = Some(ct.into());
            ndjson.body = "{\"a\":1}\n{\"b\":2}".into();
            assert!(is_ndjson_content_type(ndjson.content_type.as_deref()), "{ct}");
            assert!(!looks_like_json(&ndjson), "{ct}");
        }

        // A body mislabeled text/html still qualifies via the `{` sniff.
        let mut mislabeled = record();
        mislabeled.content_type = Some("text/html".into());
        mislabeled.body = "{\"a\":1}".into();
        assert!(looks_like_json(&mislabeled));

        let (res, _out) = stream_to_string("{\"a\":1}\n{\"b\":2}", BudgetCfg::default());
        assert!(matches!(res, PrettyResult::Err { printed: true, .. }));
    }

    #[test]
    fn format_count_adds_thousands_separators() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_000), "1,000");
        assert_eq!(format_count(245_010), "245,010");
    }

    #[test]
    fn streamed_deep_nesting_respects_serde_limit() {
        let ok_127 = format!("{}{}{}", "[".repeat(127), "1", "]".repeat(127));
        let (res, _out) = stream_to_string(&ok_127, BudgetCfg::default());
        assert_eq!(res, PrettyResult::Ok { omitted: 0 });

        let fail_128 = format!("{}{}{}", "[".repeat(128), "1", "]".repeat(128));
        let (res, _out) = stream_to_string(&fail_128, BudgetCfg::default());
        assert!(matches!(res, PrettyResult::Err { .. }));
    }

    #[test]
    fn streamed_large_input_smoke_is_bounded_and_fast() {
        // ~10 MB array of objects
        let item = r#"{"id":123,"name":"alice","active":true},"#;
        let count = (10 * 1024 * 1024) / item.len();
        let mut body = String::with_capacity(count * item.len() + 32);
        body.push_str("{\"items\":[");
        for _ in 0..count {
            body.push_str(item);
        }
        body.push_str("{\"id\":999}],\"next\":\"end\"}");

        let start = std::time::Instant::now();
        let (res, out) = stream_to_string(&body, BudgetCfg::default());
        let elapsed = start.elapsed();

        assert!(matches!(res, PrettyResult::Ok { omitted } if omitted > 100_000));
        assert!(out.len() < 100 * 1024, "output was {} bytes", out.len());
        assert!(out.contains("\"next\": \"end\""));
        assert!(elapsed.as_secs() < 5, "took {elapsed:?}");
    }
}
