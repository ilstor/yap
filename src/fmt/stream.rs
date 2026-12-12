//! Streaming JSON pretty-printer with O(depth) memory and element budgets.

use std::fmt as stdfmt;
use std::io::{self, Write};

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};

use super::{BudgetCfg, CountSeed, PrettyResult, format_count};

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
