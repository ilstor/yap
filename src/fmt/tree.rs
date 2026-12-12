//! Collapsible JSON tree for the interactive TUI view.
//!
//! The streaming printer in `stream` throws structure away as it writes text;
//! the TUI's click-to-collapse Body pane needs the structure kept. The builder
//! below mirrors `pretty_json_streamed` exactly — same element budgets, same
//! key order, same number routing — but returns a tree the UI can fold.

use std::collections::HashSet;
use std::fmt as stdfmt;

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};

use super::{BudgetCfg, CountSeed, format_count};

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
        Ok(scalar_node(
            NodeKind::Bool,
            if v { "true" } else { "false" }.to_string(),
        ))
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

/// Semantic token classification for a [`FlatSeg`] in a flattened JSON tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonSegKind {
    Default,
    Key,
    String,
    Number,
    Bool,
    Null,
    Punct,
    Muted,
}

/// One rendered segment of a flattened line; `muted` segments get the UI's
/// dim style (collapse summaries, elision notes).
#[derive(Debug, Clone)]
pub struct FlatSeg {
    pub text: String,
    pub muted: bool,
    pub kind: JsonSegKind,
}

/// One rendered line of the collapsible view.
#[derive(Debug, Clone)]
pub struct FlatRow {
    pub segs: Vec<FlatSeg>,
    /// `Some` when this row opens a collapsible container: the path of child
    /// indices from the root, and whether the container is currently collapsed.
    pub toggle: Option<(Vec<usize>, bool)>,
}

fn seg(text: String, kind: JsonSegKind) -> FlatSeg {
    FlatSeg {
        text,
        muted: kind == JsonSegKind::Muted,
        kind,
    }
}

fn push_prefix(segs: &mut Vec<FlatSeg>, indent: &str, node: &JsonNode) {
    if !indent.is_empty() {
        segs.push(seg(indent.to_string(), JsonSegKind::Default));
    }
    if let Some(key) = &node.key {
        let quoted = serde_json::to_string(key).expect("serializing to a String is infallible");
        segs.push(seg(quoted, JsonSegKind::Key));
        segs.push(seg(": ".to_string(), JsonSegKind::Punct));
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
            segs: vec![seg(
                format!(
                    "… {} more {unit} elided — use `yap run … --out` for the full body",
                    format_count(tree.omitted_global)
                ),
                JsonSegKind::Muted,
            )],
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
            let mut segs = Vec::new();
            push_prefix(&mut segs, &indent, node);
            let mut brackets = format!("{open}{close}");
            if comma {
                brackets.push(',');
            }
            segs.push(seg(brackets, JsonSegKind::Punct));
            out.push(FlatRow { segs, toggle: None });
        }
        NodeKind::Object | NodeKind::Array => {
            if collapsed.contains(path.as_slice()) {
                // One line only: the header carries the folded container's summary.
                let count = node.children.len() + node.hidden;
                let mut segs = Vec::new();
                push_prefix(&mut segs, &indent, node);
                segs.push(seg(open.to_string(), JsonSegKind::Punct));
                if count > 0 {
                    segs.push(seg(
                        format!(" {} {} ", format_count(count), unit_of(node, count)),
                        JsonSegKind::Muted,
                    ));
                }
                let mut tail = close.to_string();
                if comma {
                    tail.push(',');
                }
                segs.push(seg(tail, JsonSegKind::Punct));
                out.push(FlatRow {
                    segs,
                    toggle: Some((path.clone(), true)),
                });
                return;
            }
            let mut open_segs = Vec::new();
            push_prefix(&mut open_segs, &indent, node);
            open_segs.push(seg(open.to_string(), JsonSegKind::Punct));
            out.push(FlatRow {
                segs: open_segs,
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
                    segs: vec![seg(
                        format!(
                            "{indent}  … {} more {}",
                            format_count(node.hidden),
                            unit_of(node, node.hidden)
                        ),
                        JsonSegKind::Muted,
                    )],
                    toggle: None,
                });
            }
            let mut tail = close.to_string();
            if comma {
                tail.push(',');
            }
            let mut close_segs = Vec::new();
            if !indent.is_empty() {
                close_segs.push(seg(indent, JsonSegKind::Default));
            }
            close_segs.push(seg(tail, JsonSegKind::Punct));
            out.push(FlatRow {
                segs: close_segs,
                toggle: None,
            });
        }
        _ => {
            let mut segs = Vec::new();
            push_prefix(&mut segs, &indent, node);
            let kind = match node.kind {
                NodeKind::String => JsonSegKind::String,
                NodeKind::Number => JsonSegKind::Number,
                NodeKind::Bool => JsonSegKind::Bool,
                NodeKind::Null => JsonSegKind::Null,
                NodeKind::Object | NodeKind::Array => JsonSegKind::Default,
            };
            segs.push(seg(node.scalar.clone(), kind));
            if comma {
                segs.push(seg(",".to_string(), JsonSegKind::Punct));
            }
            out.push(FlatRow { segs, toggle: None });
        }
    }
}
