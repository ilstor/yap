# Plan: Streaming pretty-print for large JSON responses

Status: ready to execute (v3 — spike run in-repo; design and test baseline corrected)
Scope: `src/fmt.rs`, `src/output.rs`, `src/ui/app.rs`, `src/ui/mod.rs`,
`src/ui/render.rs`, `README.md` — no dependency or feature-flag changes
Driver: responses that are a small envelope object wrapping one or a few huge
nested arrays (paginated lists, log dumps, exports) — e.g. a 50 MB body.

## Problem

Today `fmt::pretty_json` parses the entire body into a `serde_json::Value`
tree and re-serializes it into a second giant String:

```rust
let value: serde_json::Value = serde_json::from_str(record.body.trim()).ok()?;
serde_json::to_string_pretty(&value).ok()
```

For a 50 MB JSON body this peaks at ~300–500 MB RAM (Value trees expand
5–10x) and is slow. It also **reorders object keys**, because `serde_json::Value`
uses a `BTreeMap` (`preserve_order` is not enabled): `{"b":1,"a":2}` prints as
`{"a": 2, "b": 1}`. Call sites:

- CLI: `output.rs` `print_body` → full body, uncapped. **The pain point.**
- TUI: `render.rs` `pretty_or_raw` (render.rs:1990, used at render.rs:1240) →
  input already truncated to `BODY_VIEW_CAP` (256 KiB) in `app.rs::finish_request`
  (app.rs:2673). The truncation cuts mid-array, producing **invalid JSON**, so
  `pretty_json` fails and the TUI falls back to raw minified text (often one
  giant unwrapped line) — and re-attempts the `from_str` parse on every frame
  (`TICK` = 60 ms → ~16 parses/s of 256 KiB, plus `wrapped_line_count` over the
  rebuilt `Vec<Line>`). Large JSON is effectively unreadable in the TUI today;
  this plan is the biggest functional fix there.
- History (`history.rs`) is already safe: 4 KiB cap + 200-entry rotation.
- Engine (`engine.rs:313-345`) buffers the full response ~3x (`bytes()` +
  `bytes.to_vec()` + `String::from_utf8_lossy().into_owned()`), plus a 4th full
  scan in `std::str::from_utf8(&bytes).is_ok()` for the `BodyKind` decision.
  Out of scope here, but see "Follow-ups".

## Spike (done — results, not a to-do)

A scratch harness was run against this crate's exact versions
(serde 1.0.229 / serde_json 1.0.154) and then deleted. Results below are
measured, not expected; they change the design in three places.

**Parity with `to_string_pretty` is achievable, with two caveats:**

1. **Numbers must be routed through serde_json, not Rust's `Display`.**
   `{:?}`/`{}` give `1` vs `1.0` and `1.2345678901234568e29` vs `…e+29`.
   Correct: `serde_json::Number::from_f64(v)` → `serde_json::to_string(&n)`.
   Verified identical for `1.0`, `-0.0`, `1e2`, `1e-7`, `1e+300`, and a
   30-digit integer (which serde_json demotes to f64 on both paths).
2. **The DOM baseline sorts keys**, so "byte-for-byte equality with
   `to_string_pretty`" is only meaningful for already-sorted documents. The
   streaming printer preserves document order — see "Key order" below.

**API facts (verified against serde source at v1.0.100/.150/.190 — these have
always been true; there is no version gotcha):**

- `Visitor` methods take `self` **by value**; there is no
  `impl Visitor for &mut T`. The plan's earlier `deserialize_any(&mut visitor)`
  does not compile. State lives *behind* the visitor: a small struct
  wrapping `&mut State<W>`, reborrowed at each recursion step
  (`serde`'s own `ExtendVecVisitor<'a, T>(&'a mut Vec<T>)` doc example is the pattern).
- `DeserializeSeed`'s method is `deserialize`, not `deserialize_seed`.
- Recursion: nesting depth 127 prints; **depth 128 fails** with
  `recursion limit exceeded`. Raising it is not planned.

**Empty containers need no output rollback** — this was the previous draft's
mistake and it does not survive against a streaming `W: Write`:

- In `visit_seq`, write only `[`, then drive elements through a
  **`ElemSeed`** that writes the prefix (`\n<indent>` if first, else
  `,\n<indent>`) *inside* `deserialize`, then calls `deserialize_any`.
  For an empty array `next_element_seed` returns `Ok(None)` without ever
  invoking the seed, so `[]` is emitted correctly with no seek/undo.
- In `visit_map` no seed is needed: `next_key()` yields `Option` *before*
  anything is written, so the separator can be emitted once the key is known.
  The asymmetry is easy to get wrong — call it out in the code comment.
- Result verified byte-for-byte against `to_string_pretty` (keys pre-sorted
  sample) writing into a plain `W: Write` byte-counting sink — never a String.

**Measured cost** (debug build, 8 MB array, print 5 + drain the rest):
**129 ms streamed** vs **689–737 ms and a 12 MB output String** for the DOM
path. Draining is cheap: `SeqAccess::next_element::<IgnoredAny>()` in the same
`visit_seq` counts *and* skips subtrees — **no separate counting visitor is
required**, and the per-array state is a local in `visit_seq`, so the
inner-clobbers-outer concern in v2 does not arise.

**Envelope end-to-end** (`{meta, items[50k], next_cursor}`, budgets 500/5000):
52,378 bytes of output, **one** elision line (`… 49500 more items`), and
`"next_cursor": "c"` printed. That is the target shape and it works.

## Design

### 1. Streaming pretty-printer (`fmt.rs`, new)

A `serde::de::Visitor` writing indentation and tokens straight into a
`Write`, driven event-by-event by `serde_json::Deserializer::from_slice`
(over the raw body bytes) + `deserialize_any`.

```rust
struct State<W: Write> {
    out: W,
    depth: usize,
    per_array: usize,   // fresh allowance for each array, default 500
    global: usize,      // hard cap across the whole doc, default 5_000
    printed: usize,     // pretty-printed elements so far (all depths)
}

// The Visitor is passed by value; mutable state is borrowed through it.
struct Vis<'a, W: Write>(&'a mut State<W>);
// writes the element separator, then the value — so an empty array emits []
struct ElemSeed<'a, W: Write> { st: &'a mut State<W>, first: bool }
```

Core rules:

- `visit_map` / `visit_seq` emit `{`/`[` + newlines + indentation; scalars
  emit inline. Memory is O(depth + one element), independent of body size.
- **Element budget — per array, with a global cap.** The target shape is an
  envelope with *one or a few* huge arrays (e.g. `{"meta": {...},
  "items": [50k objects], "next_cursor": "..."}`). A single global budget
  would starve later arrays: `{"warnings": [600], "data": [40_000]}` would
  print 0 `data` elements. So each array gets its own allowance, subject to
  a global hard cap that bounds total output size. On close of a drained
  array emit a summary line: `… 48,213 more items — use \`yap run … --out\`
  for the full body`. Trailing envelope keys *after* a collapsed array
  (`next_cursor`, `total`) still print in full — something byte truncation
  cannot do.
- **Budget rule (measured; replaces v2's unqualified per-array budget).**
  The global cap must be re-checked **inside the element loop, not only at
  `visit_seq` entry**: loop while `printed_here < per_array && printed <
  global`. If `allowance` is snapshotted once at entry, an outer array keeps
  pulling elements after a nested array exhausts the global budget, and each
  remaining element prints as a silently drained `[]` instead of the outer
  array collapsing.
- **One summary per collapse cause, and the count must be truthful.** A
  per-array-allowance collapse always emits its own `… N more items` line (the
  `warnings`/`data` case needs one per array). A *global-cap* collapse emits
  **at most one** line for the whole document (first collapsing array wins;
  later/deeper ones stay silent), otherwise the output spams notes.
  Measured on a `[{500 items}] × 500` document with 500/5000:
  | rule | output | notes | truthfulness |
  |---|---|---|---|
  | allowance snapshotted at entry | 59,603 B / 6,484 lines | 491 | each says "500 more" while 245,009 elements are dropped |
  | entry check + one note | 46,863 B | 1 | still reports 500, real total 245,009 |
  | **per-iteration check + one note** | **43,923 B / 5,014 lines** | **1** | **499, accurate** |
  | per-iteration check, no note | 43,901 B | 0 | truncates 490 elements silently |
  If the global-cap note is better shown once at the end of the document, keep
  an `omitted` counter and have the caller append a footer line — measured at
  43,950 B, same single note. Either way the element loop must re-check the
  cap.
- Also document that a single huge map (100k keys) or one huge string value
  still prints in full: memory stays O(depth), output size is not bounded in
  that case. Accepted for v1.
- **Key order is preserved.** `serde_json::Value` sorts keys; the streaming
  path prints them in wire order. This is a user-visible change (a fix) —
  see "Key order".
- Invalid JSON mid-stream: see "Parse errors" below.
- Top-level scalars: no indentation added; verified for `null`, `42`,
  `"s"`, `true`, top-level array.
- Empty/whitespace body: **short-circuit before dispatch** — a streaming
  parse of `""` fails with `EOF while parsing a value` where today's path
  just returns `None` and prints raw.
- Public API:

```rust
pub fn pretty_json_streamed(body: &[u8], cfg: BudgetCfg, w: &mut impl Write)
    -> PrettyResult;   // Ok | Err { printed: bool, message: String }
```

Keep the existing `pretty_json(&ResponseRecord) -> Option<String>` as the
small-body path (unchanged behavior, already tested). Dispatch:

```rust
// output.rs — NDJSON is a short-circuit REJECT, then content type OR sniff
let looks_json = !is_ndjson_content_type(record.content_type.as_deref())
    && (jsonish_content_type(record.content_type.as_deref())
        || starts_with_json_syntax(&record.body));
if record.body.len() < STREAMING_THRESHOLD || !looks_json {
    fmt::pretty_json(...)                 // small body or not JSON → raw path
} else {
    fmt::pretty_json_streamed(...)        // on parse error: see "Parse errors"
}
```

Gate details (v2's version was wrong twice over):

- `"application/x-ndjson".contains("json")` is **true**, so NDJSON enters the
  streaming path on content type alone and dies on `trailing characters`
  after the first object.
- A bullet-list of "exclude ndjson" checks does **not** help while the gate is
  an `||`: an `application/x-ndjson` body of `{"a":1}\n{"b":2}` still matches
  `starts_with_json_syntax` (`{`) and enters the streaming path. NDJSON must
  be a **short-circuit reject** in front of the OR, as in the snippet above.
- Use `ct.contains("json") || starts_with_json_syntax(body)` for the positive
  half, **not** `map(..).unwrap_or_else(sniff)`. Today `pretty_json` ORs
  content type with a `{`/`[` sniff, so a body mislabeled `text/html`
  pretty-prints; the v2 gate would pretty-print that body at 40 KiB and dump
  it raw at 70 KiB.

### 2. Parse errors and partial output (was: "flush, then report")

Partial output is already visible when a parse error strikes, so "print what
you got, then fall back to raw" prints the body **twice**. Two modes:

- **Collapsing active (TTY/TUI)** — output is bounded by the budget (tens of
  KB), so buffer the printed output in memory and commit only once the top-level
  parse succeeds. Clean fallback, no duplicate.
- **Unbounded (piped stdout)** — buffering would re-create the 80–100 MB output
  String this plan exists to remove. Stream straight through; fall back to raw
  **only if `printed == 0`**, otherwise flush what was written and report the
  error on **stderr**. NDJSON then degrades honestly to "first object pretty +
  stderr error". (NDJSON on a pipe should be rare once the content-type gate
  excludes `application/(x-)?ndjson` and friends.)

Error message carries the byte/line offset — strictly better than today's
silent fallback to raw.

### 3. Key order

`to_string_pretty` on a `Value` sorts keys (`BTreeMap`; `preserve_order` is
off and stays off). Measured:

```
streamed: {"b": 1, "a": 2, "c": [{"z": 1, "y": 2}]}   (wire order)
dom path: {"a": 2, "b": 1, "c": [{"y": 2, "z": 1}]}   (sorted)
```

Consequences: (a) the test baseline must be a golden string or a key-sorted
fixture, never `to_string_pretty` on arbitrary input; (b) the change fixes
key reordering for large bodies, which is user-visible — note it in README.

### 4. CLI wiring (`output.rs`)

- Factor the body printer so collapse policy is **testable without a pty**:

```rust
pub enum Collapse { Yes { per_array: usize, global: usize }, No }
pub fn write_body<W: Write>(w: &mut W, palette: &Palette, record: &ResponseRecord,
                            collapse: Collapse) -> io::Result<()>
```

  `print_body` becomes a thin wrapper choosing `Collapse` from `is_terminal()`
  and calling it with `std::io::stdout()`.
- **TTY vs piped**: collapse (element budget) only on a TTY; when piped
  (`yap run … | jq`) stream the FULL pretty output — memory is still
  O(depth), so piping stays cheap; only the summary line is TTY-only. This is
  exactly why the integration test must go through `write_body` with an
  explicit `Collapse::Yes`: `assert_cmd` pipes stdout, so a CLI-level
  "assert collapsed output on stdout" test can never pass.
- `BufWriter<Stdout>` interleaving: the surrounding code uses `println!`
  (`-- response body --` before, `wrote N bytes to …` after). Flush the
  `BufWriter` before the next `println!` or output order breaks when piped.
- `--json` (machine-readable record) and `--out` (raw full body) stay as-is —
  `--out` remains the escape hatch for collapsed output.
- Future flag: `--pretty-all` to force full output on a TTY. Not in v1.

### 5. TUI wiring (`app.rs`, `render.rs`)

- **Pretty-print in the worker thread**, not on the UI thread. The worker
  already delivers `Box<ResponseRecord>` via `WorkerMessage::Done`
  (ui/mod.rs:42,116) and `finish_request_with_script` runs inline in the event
  loop; scanning MBs there stalls the loop. Return the cached
  `Vec<ratatui::text::Line<'static>>` (or the formatted String) alongside the
  record and store it on `App`; `render.rs` `pretty_or_raw` then only reads it.
  Keep a `fmt`-level fallback for the non-JSON case.
- **Do not raise `BODY_VIEW_CAP` to 4 MiB.** That cap also governs *raw*
  rendering, and 4 MiB of raw text re-rendered at ~16 fps (plus
  `wrapped_line_count` walking it every frame) is a real regression for big
  text/log/NDJSON bodies. Keep the raw byte cap where it is (~256 KiB) and let
  the element budget bound JSON output. If the cached-lines path needs more
  input, feed the streaming printer from a larger buffer than the raw view uses
  — two caps, two purposes, stated as such.
  (Note the existing test at app.rs:4304-4317 builds `BODY_VIEW_CAP * 3`
  bodies; a 4 MiB cap would make it a 12 MiB allocation.)
- Collapse note: `finish_request_with_script` (app.rs:2695-2715) calls
  `note(...)` with the script summary **after** `finish_request`, which would
  clobber the collapse note (`note` assigns, app.rs:2731). Fix: make `note`
  append/join, or compose both messages in `finish_request_with_script`.
- `BodyKind::Binary` path unchanged.

## Impact & expectations (50 MB response, `{meta, items[50k], next_cursor}`)

| Metric | Today (CLI) | After plan (CLI) |
|---|---|---|
| Peak RAM | ~500–700 MB (engine ~150 MB + Value tree 250–500 MB + output String 80–100 MB) | ~150 MB (engine buffering unchanged; formatting O(depth)) |
| Formatting | seconds of DOM building | single linear scan; measured ~5x faster on an 8 MB body (129 ms vs 689–737 ms) and no output String |
| stdout | all 50k items dumped, envelope pushed off-screen | envelope + first 500 items + `… 49,500 more items`, trailing keys visible (measured: 52 KB, 1 elision, `next_cursor` present) |
| Key order | sorted alphabetically | wire order (changed behavior) |
| TUI | truncated mid-array → invalid JSON → raw minified fallback, re-parsed ~16x/s | formatted once in the worker, cached, head+tail envelope visible |

## What does not change

- **Network/engine buffering**: the engine still downloads and holds ~100–150 MB
  (`engine.rs:313-345`) before formatting starts — follow-up, not this plan.
- **Full-body scan time**: counting skipped items (`… 48,213 more`) and
  reaching trailing envelope keys still requires scanning all 50 MB of bytes —
  just without allocating.
- **Post-response scripts / `--json` / `--out`**: unchanged; `--out` remains the
  escape hatch for the full body, and a JS script calling `response.json()`
  still parses the full body.
- **Request-body pretty-print** (render.rs:928-933) still does its own
  `from_str` + `to_string_pretty`. Request bodies are small; left alone, noted
  here so it is not mistaken for an oversight.

## Testing

Unit tests in `fmt.rs`:

1. **Golden-string parity**, not `to_string_pretty`: nested sample with a
   deliberately **unsorted** key set, compared to a checked-in expected string.
   Assert document order is kept (this is a regression test for key sorting).
   Cover indent, empty map/array/`[[]]`/`[{}]`, unicode + escapes (`\/`, `\n`,
   `\u0001`), `-0.0`, `1.0`, `1e2`, `1e-7`, `1e+300`, 30-digit integer,
   top-level scalar, top-level array.
   A separate test may compare against `to_string_pretty` **only** for a
   key-sorted fixture.
2. Budget behaviour: 501-element array → exactly 500 printed + summary with
   the correct count.
2a. Multi-array envelope `{"warnings":[600],"data":[40000]}` → warnings print
    500 + summary, `data` still prints its own 500 + summary (no starvation);
    global cap enforced when many arrays each fit per-array.
2b. **Nested budget**: `[{500 items}] × 500` with 500/5000 → exactly one
    elision line (guards the 491-line regression).
2c. Trailing envelope keys after a collapsed array (`next_cursor`, `total`)
    print in full.
3. Invalid JSON mid-stream: with collapsing on, no partial output is committed
   and the error carries the offset; with collapsing off and `printed > 0`,
   partial output is flushed and the error goes to stderr (test via
    `write_body` into a `Vec<u8>` + captured stderr helper).
3a. Empty body / whitespace body short-circuits to raw; empty object/array.
3b. NDJSON (`{"a":1}\n{"b":2}` and content-type `application/x-ndjson`) stays
    on the raw path — regression test for the `contains("json")` substring trap.
4. Deep nesting: depth 127 prints; depth 128 reports a clean error and falls
    back to raw (do NOT test depth 1000, and do not raise the limit).
5. Large-input smoke: ~10 MB array, streaming completes and output length is
   bounded by the budget. Assert length + wall-clock bound only — there is no
   allocation profiler in dev-dependencies, so drop the "assert peak
   allocation" wording; an RSS-based check is platform-specific and not worth
   a flaky test.

Integration test in `tests/cli.rs` (loopback server, existing style,
tests/cli.rs:92): serve a large JSON envelope with a huge array; assert the
uncollapsed piped output contains every item and that `--out` writes the full
bytes. **Do not assert collapse through the CLI process** — `assert_cmd`
pipes stdout. Collapse assertions live in the `write_body` unit tests.

TUI test in `app.rs` test module: a response over the raw byte cap produces
the cached-lines state + collapse note (and the note survives
`finish_request_with_script`).

## Rollout order

1. `PrettyPrinter` Visitor + `ElemSeed` + budget rule + unit tests
   (golden strings, not DOM parity).
2. CLI wiring (`write_body` refactor, gate + NDJSON exclusion, TTY/piped,
   parse-error modes, BufWriter flush ordering) + integration test.
3. TUI: worker-side formatting, cached lines, cap separation,
   note-clobber fix + test.
4. README: body pane / `--out` rows (README.md:73,144) — mention the element
   budget, TTY-only collapse, and preserved key order.
5. Follow-ups (separate, not blocking):
   - Engine: drop `bytes.to_vec()` (keep `Bytes`, slice from it) — saves one
     full copy per response; also fold the separate `from_utf8` validity scan
     into `from_utf8_lossy`'s work.
   - Engine: optional `--max-body` download cap via chunked read.
   - `--pretty-all` flag.
   - Interactive JSON tree view built on the streaming printer.

## Out of scope

- Collapsing/folding interactive JSON tree view (a future TUI feature; the
  streaming printer is its foundation).
- NDJSON / JSON-lines *rendering*: the gate keeps NDJSON on the raw path.
  Pretty-rendering line-delimited JSON is a future feature.
- Exact number-literal preservation (`1.000`, raw escapes). Rejected:
  `arbitrary_precision` is a crate-wide Cargo feature (it would change
  `serde_json::Value` everywhere — history, `--json`, scripts, small-body
  path) and with it `deserialize_any` delivers numbers through serde_json's
  private number representation, complicating the Visitor for no user-visible
  gain. `--out` carries the exact original bytes. If exact literals ever
  matter, the escape hatch is a custom scanner, not a feature flag.
- Response bodies that are not JSON: unchanged (raw).

## Effort

| Piece | Estimate |
|---|---|
| PrettyPrinter + `ElemSeed` + budget rule + unit tests | ~1 day ( Visitor by-value plumbing, budget rule, golden strings) |
| CLI wiring (`write_body` refactor, gates, error modes) + integration test | ~2–3 h |
| TUI worker-side formatting + cached lines + caps + test | ~2–3 h |
| README + polish | ~0.5 h |
| **Total** | **~1.5–2 days** |

No new dependencies, no feature-flag changes. The spike step is done and was
folded into the design; `deserialize_any(&mut visitor)` from v2 does not
compile and must not be reintroduced.
