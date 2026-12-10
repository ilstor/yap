//! Text formatting with no opinion about colour or terminals.
//!
//! Both front-ends need the same strings — a size a human can read, a status
//! line, a pretty-printed body — so the construction lives here once. Colour is
//! added on top by `output` for the CLI and by the widgets in `ui`; neither
//! invents its own wording.

use std::collections::HashSet;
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

// ---- collapsible JSON tree (interactive TUI view) ------------------------
//
// The streaming printer above throws structure away as it writes text; the
// TUI's click-to-collapse Body pane needs the structure kept. The builder
// below mirrors `pretty_json_streamed` exactly — same element budgets, same
// key order, same number routing — but returns a tree the UI can fold.

/// What a JSON value is. Containers own `children`; scalars own `scalar`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
}

/// One JSON value of a parsed response body.
#[derive(Debug, Clone)]
pub struct JsonNode {
    /// Map key this value is stored under; `None` for the root and array elements.
    pub key: Option<String>,
    pub kind: NodeKind,
    /// Rendered scalar text: JSON-escaped string, number, `true`/`false`/`null`.
    pub scalar: String,
    /// Child values in document order (Object/Array only).
    pub children: Vec<JsonNode>,
    /// Array elements dropped by the element budget; rendered as an inline note.
    pub hidden: usize,
}

/// A parsed JSON body ready for the collapsible TUI view. The element
/// budgets of [`BudgetCfg`] apply while building, so a huge array keeps its
/// first `per_array` elements and a truthful `hidden` count.
#[derive(Debug, Clone)]
pub struct JsonTree {
    pub root: JsonNode,
    /// Total dropped elements across the document — both per-array and global
    /// budget drops — matching `pretty_json_streamed`'s `omitted`.
    pub omitted: usize,
    /// Elements dropped because the *global* budget ran out; rendered as a
    /// single footer note, mirroring `pretty_json_streamed`.
    pub omitted_global: usize,
}

struct TreeState {
    per_array: usize,
    global: usize,
    /// Elements printed so far at any depth, for the global cap.
    printed: usize,
    omitted: usize,
    omitted_global: usize,
}

struct ValueSeed<'a> {
    st: &'a mut TreeState,
}

struct TreeElemSeed<'a>(&'a mut TreeState);

// Bumps the global budget only once `SeqAccess` confirms an element exists,
// so nested arrays near `cfg.global` match `pretty_json_streamed` exactly.
impl<'de> DeserializeSeed<'de> for TreeElemSeed<'_> {
    type Value = JsonNode;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        self.0.printed += 1;
        deserializer.deserialize_any(ValueVis { st: self.0 })
    }
}

struct ValueVis<'a> {
    st: &'a mut TreeState,
}

fn scalar_node(kind: NodeKind, scalar: String) -> JsonNode {
    JsonNode {
        key: None,
        kind,
        scalar,
        children: Vec::new(),
        hidden: 0,
    }
}

fn render_scalar(value: &impl serde::Serialize) -> String {
    // Numbers and strings go through serde_json so the tree matches the
    // streaming printer byte-for-byte (1.0 stays 1.0, escapes stay escaped).
    serde_json::to_string(value).expect("serializing to a String is infallible")
}

impl<'de, 'a> DeserializeSeed<'de> for ValueSeed<'a> {
    type Value = JsonNode;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(ValueVis { st: self.st })
    }
}

impl<'de, 'a> Visitor<'de> for ValueVis<'a> {
    type Value = JsonNode;

    fn expecting(&self, f: &mut stdfmt::Formatter) -> stdfmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Bool, if v { "true" } else { "false" }.to_string()))
    }

    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Number, render_scalar(&v)))
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Number, render_scalar(&v)))
    }

    fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Number, render_scalar(&v)))
    }

    fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Number, render_scalar(&v)))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
        match serde_json::Number::from_f64(v) {
            Some(n) => Ok(scalar_node(NodeKind::Number, render_scalar(&n))),
            None => Ok(scalar_node(NodeKind::Null, "null".to_string())),
        }
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::String, render_scalar(&v)))
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Null, "null".to_string()))
    }

    fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
        Ok(scalar_node(NodeKind::Null, "null".to_string()))
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut children = Vec::new();
        let mut shown = 0usize;
        let mut hit_per_array = false;
        let mut hit_global = false;

        loop {
            if shown >= self.st.per_array {
                hit_per_array = true;
                break;
            }
            if self.st.printed >= self.st.global {
                hit_global = true;
                break;
            }
            match seq.next_element_seed(TreeElemSeed(&mut *self.st))? {
                Some(child) => {
                    children.push(child);
                    shown += 1;
                }
                None => break,
            }
        }

        let mut hidden = 0;
        if hit_per_array || hit_global {
            let mut drained = 0usize;
            while seq.next_element_seed(CountSeed(&mut drained))?.is_some() {}
            if drained > 0 {
                self.st.omitted += drained;
                if hit_per_array {
                    hidden = drained;
                } else {
                    // Global-cap drops stay silent inline and roll into the footer.
                    self.st.omitted_global += drained;
                }
            }
        }

        Ok(JsonNode {
            key: None,
            kind: NodeKind::Array,
            scalar: String::new(),
            children,
            hidden,
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        // Maps are not budgeted (same as the printer): `next_key` yields the
        // key before the value, so each child can be labelled as it deserializes.
        let mut children = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            let mut child = map.next_value_seed(ValueSeed { st: &mut *self.st })?;
            child.key = Some(key);
            children.push(child);
        }
        Ok(JsonNode {
            key: None,
            kind: NodeKind::Object,
            scalar: String::new(),
            children,
            hidden: 0,
        })
    }
}

/// Parse JSON into a collapsible tree, applying the same element budgets as
/// [`pretty_json_streamed`]; unlike the streaming printer it retains the whole
/// budgeted tree in memory. Errors carry the parser's message (including the
/// byte offset) like the printer does.
pub fn json_tree(body: &[u8], cfg: BudgetCfg) -> Result<JsonTree, String> {
    if body.trim_ascii().is_empty() {
        return Err("empty JSON body".to_string());
    }
    let mut st = TreeState {
        per_array: cfg.per_array,
        global: cfg.global,
        printed: 0,
        omitted: 0,
        omitted_global: 0,
    };
    let mut de = serde_json::Deserializer::from_slice(body);
    let root = de
        .deserialize_any(ValueVis { st: &mut st })
        .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(JsonTree {
        root,
        omitted: st.omitted,
        omitted_global: st.omitted_global,
    })
}

/// One rendered segment of a flattened line; `muted` segments get the UI's
/// dim style (collapse summaries, elision notes).
#[derive(Debug, Clone)]
pub struct FlatSeg {
    pub text: String,
    pub muted: bool,
}

/// One rendered line of the collapsible view.
#[derive(Debug, Clone)]
pub struct FlatRow {
    pub segs: Vec<FlatSeg>,
    /// `Some` when this row opens a collapsible container: the path of child
    /// indices from the root, and whether the container is currently collapsed.
    pub toggle: Option<(Vec<usize>, bool)>,
}

fn key_seg(node: &JsonNode) -> String {
    match &node.key {
        Some(key) => {
            let mut s = serde_json::to_string(key).expect("serializing to a String is infallible");
            s.push_str(": ");
            s
        }
        None => String::new(),
    }
}

fn unit_of(node: &JsonNode, count: usize) -> &'static str {
    if node.kind == NodeKind::Array {
        if count == 1 {
            "item"
        } else {
            "items"
        }
    } else if count == 1 {
        "key"
    } else {
        "keys"
    }
}

/// Flatten a [`JsonTree`] into display lines, honouring the `collapsed`
/// paths. The expanded shape matches `pretty_json_streamed` (indent, commas,
/// key order, element caps) apart from the shorter inline hidden note.
pub fn flatten_json(tree: &JsonTree, collapsed: &HashSet<Vec<usize>>) -> Vec<FlatRow> {
    let mut out = Vec::new();
    let mut path = Vec::new();
    walk_json(&tree.root, &mut path, 0, false, collapsed, &mut out);
    if tree.omitted_global > 0 {
        let unit = if tree.omitted_global == 1 {
            "element"
        } else {
            "elements"
        };
        out.push(FlatRow {
            segs: vec![FlatSeg {
                text: format!(
                    "… {} more {unit} elided — use `yap run … --out` for the full body",
                    format_count(tree.omitted_global)
                ),
                muted: true,
            }],
            toggle: None,
        });
    }
    out
}

fn walk_json(
    node: &JsonNode,
    path: &mut Vec<usize>,
    depth: usize,
    comma: bool,
    collapsed: &HashSet<Vec<usize>>,
    out: &mut Vec<FlatRow>,
) {
    let indent = "  ".repeat(depth);
    let (open, close) = if node.kind == NodeKind::Array {
        ("[", "]")
    } else {
        ("{", "}")
    };

    match node.kind {
        NodeKind::Object | NodeKind::Array if node.children.is_empty() && node.hidden == 0 => {
            // Empty containers stay inline: `{}` / `[]`, not collapsible.
            let mut text = format!("{indent}{}{open}{close}", key_seg(node));
            if comma {
                text.push(',');
            }
            out.push(FlatRow {
                segs: vec![FlatSeg { text, muted: false }],
                toggle: None,
            });
        }
        NodeKind::Object | NodeKind::Array => {
            if collapsed.contains(path.as_slice()) {
                // One line only: the header carries the folded container's summary.
                let count = node.children.len() + node.hidden;
                let mut segs = vec![FlatSeg {
                    text: format!("{indent}{}{open}", key_seg(node)),
                    muted: false,
                }];
                if count > 0 {
                    segs.push(FlatSeg {
                        text: format!(
                            " {} {} ",
                            format_count(count),
                            unit_of(node, count)
                        ),
                        muted: true,
                    });
                }
                let mut tail = close.to_string();
                if comma {
                    tail.push(',');
                }
                segs.push(FlatSeg { text: tail, muted: false });
                out.push(FlatRow {
                    segs,
                    toggle: Some((path.clone(), true)),
                });
                return;
            }
            out.push(FlatRow {
                segs: vec![FlatSeg {
                    text: format!("{indent}{}{open}", key_seg(node)),
                    muted: false,
                }],
                toggle: Some((path.clone(), false)),
            });
            let last = node.children.len().saturating_sub(1);
            for (i, child) in node.children.iter().enumerate() {
                path.push(i);
                walk_json(child, path, depth + 1, i < last, collapsed, out);
                path.pop();
            }
            if node.hidden > 0 {
                out.push(FlatRow {
                    segs: vec![FlatSeg {
                        text: format!(
                            "{indent}  … {} more {}",
                            format_count(node.hidden),
                            unit_of(node, node.hidden)
                        ),
                        muted: true,
                    }],
                    toggle: None,
                });
            }
            let mut tail = close.to_string();
            if comma {
                tail.push(',');
            }
            out.push(FlatRow {
                segs: vec![FlatSeg { text: format!("{indent}{tail}"), muted: false }],
                toggle: None,
            });
        }
        _ => {
            let mut text = format!("{indent}{}{}", key_seg(node), node.scalar);
            if comma {
                text.push(',');
            }
            out.push(FlatRow {
                segs: vec![FlatSeg { text, muted: false }],
                toggle: None,
            });
        }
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

    fn flatten_text(input: &str, cfg: BudgetCfg, collapsed: &HashSet<Vec<usize>>) -> String {
        let tree = json_tree(input.as_bytes(), cfg).unwrap();
        let rows = flatten_json(&tree, collapsed);
        rows.iter()
            .map(|r| {
                r.segs
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn tree_flatten_matches_the_streamed_printer_when_fully_expanded() {
        let input = concat!(
            r#"{"z":1,"a":[1,2,{"k":"v"}],"e":{},"ea":[],"s":"x\ty","#,
            r#""n":[-0.0,1.0,1e2,1e-7],"b":true,"nl":null}"#
        );
        let (_res, out) = stream_to_string(input, BudgetCfg::unbounded());
        assert_eq!(
            flatten_text(input, BudgetCfg::unbounded(), &HashSet::new()),
            out
        );
    }

    #[test]
    fn collapsed_container_hides_children_and_keeps_the_comma() {
        let input = r#"{"a":1,"b":{"x":1,"y":2},"c":3}"#;
        let collapsed: HashSet<Vec<usize>> = [vec![1]].into_iter().collect();
        assert_eq!(
            flatten_text(input, BudgetCfg::unbounded(), &collapsed),
            "{\n  \"a\": 1,\n  \"b\": { 2 keys },\n  \"c\": 3\n}"
        );
    }

    #[test]
    fn budget_hidden_counts_render_inline_and_survive_collapsing() {
        let input = format!(
            r#"{{"warnings":[{}],"next":"tail"}}"#,
            (0..600)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let expanded = flatten_text(&input, BudgetCfg::default(), &HashSet::new());
        assert!(expanded.contains("… 100 more items"), "{expanded}");
        assert!(expanded.contains("\"next\": \"tail\""), "{expanded}");

        let collapsed: HashSet<Vec<usize>> = [vec![0]].into_iter().collect();
        let text = flatten_text(&input, BudgetCfg::default(), &collapsed);
        // Collapsing shows the true total (500 kept + 100 budget-dropped) on one line.
        assert!(text.contains("\"warnings\": [ 600 items ],"), "{text}");
    }

    #[test]
    fn global_cap_drops_roll_into_a_single_footer() {
        let inner = format!(
            "[{}]",
            (0..500)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let outer = format!(
            "[{}]",
            std::iter::repeat_n(inner.as_str(), 500)
                .collect::<Vec<_>>()
                .join(",")
        );
        let tree = json_tree(outer.as_bytes(), BudgetCfg::default()).unwrap();
        assert!(tree.omitted_global > 0);
        let text = flatten_text(&outer, BudgetCfg::default(), &HashSet::new());
        assert_eq!(text.matches("more elements elided").count(), 1, "{text}");
    }

    #[test]
    fn json_tree_rejects_empty_and_invalid_bodies() {
        for empty in ["", "   \n\t "] {
            assert!(json_tree(empty.as_bytes(), BudgetCfg::default()).is_err());
        }
        assert!(json_tree(b"{\"a\": [1, 2,", BudgetCfg::default()).is_err());
        assert!(json_tree(b"xyz", BudgetCfg::default()).is_err());
        assert!(json_tree(b"{}", BudgetCfg::default()).is_ok());
        assert!(json_tree(b"[]", BudgetCfg::default()).is_ok());
        assert!(json_tree(b"42", BudgetCfg::default()).is_ok());
    }

    #[test]
    fn nested_collapses_use_independent_paths() {
        let input = r#"{"outer":{"inner":{"deep":1},"other":2},"tail":3}"#;
        let collapsed: HashSet<Vec<usize>> = [vec![0, 0]].into_iter().collect();
        assert_eq!(
            flatten_text(input, BudgetCfg::unbounded(), &collapsed),
            "{\n  \"outer\": {\n    \"inner\": { 1 key },\n    \"other\": 2\n  },\n  \"tail\": 3\n}"
        );
    }

    #[test]
    fn tree_counts_global_cap_drops_in_total_omitted() {
        let inner = format!(
            "[{}]",
            (0..500)
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let outer = format!(
            "[{}]",
            std::iter::repeat_n(inner.as_str(), 500)
                .collect::<Vec<_>>()
                .join(",")
        );
        let tree = json_tree(outer.as_bytes(), BudgetCfg::default()).unwrap();
        // Mirrors `pretty_json_streamed`'s `omitted_total` for the same fixture.
        assert_eq!(tree.omitted, 245_010);
    }

    #[test]
    fn tree_matches_streamed_for_nested_array_at_global_cap() {
        let cfg = BudgetCfg {
            per_array: 500,
            global: 1,
        };
        let input = "[[1]]";
        let (res, out) = stream_to_string(input, cfg);
        assert_eq!(res, PrettyResult::Ok { omitted: 1 });
        let tree = json_tree(input.as_bytes(), cfg).unwrap();
        assert_eq!(tree.omitted, 1);
        assert_eq!(flatten_text(input, cfg, &HashSet::new()), out);
    }

    #[test]
    fn per_array_zero_renders_inline_hidden_note_not_empty_brackets() {
        let cfg = BudgetCfg {
            per_array: 0,
            global: 5_000,
        };
        let text = flatten_text("[1,2]", cfg, &HashSet::new());
        assert!(text.contains("… 2 more items"), "{text}");
        assert!(!text.contains("[]"), "{text}");
    }

    #[test]
    fn singular_global_footer_uses_element() {
        let cfg = BudgetCfg {
            per_array: 500,
            global: 1,
        };
        let tree = json_tree(b"[[1]]", cfg).unwrap();
        assert_eq!(tree.omitted_global, 1);
        let text = flatten_text("[[1]]", cfg, &HashSet::new());
        assert!(text.contains("… 1 more element elided"), "{text}");
        assert!(!text.contains("more elements elided"), "{text}");
    }
}
