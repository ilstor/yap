use std::collections::HashSet;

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
    let empties = format!(
        "[{}]",
        std::iter::repeat_n("[]", 505).collect::<Vec<_>>().join(",")
    );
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

#[test]
fn flatten_json_tags_segment_kinds_and_muted_flags() {
    let input = r#"{"s":"x","n":42,"b":true,"z":null,"arr":[1,2],"obj":{"k":1},"e":{}}"#;
    let tree = json_tree(input.as_bytes(), BudgetCfg::default()).unwrap();
    let collapsed: HashSet<Vec<usize>> = [vec![5]].into_iter().collect();
    let rows = flatten_json(&tree, &collapsed);
    let kinds = |r: usize| rows[r].segs.iter().map(|s| (s.text.as_str(), s.kind, s.muted)).collect::<Vec<_>>();
    assert_eq!(kinds(0), vec![("{", JsonSegKind::Punct, false)]);
    assert_eq!(kinds(1), vec![("  ", JsonSegKind::Default, false), ("\"s\"", JsonSegKind::Key, false), (": ", JsonSegKind::Punct, false), ("\"x\"", JsonSegKind::String, false), (",", JsonSegKind::Punct, false)]);
    assert_eq!(kinds(2)[3], ("42", JsonSegKind::Number, false));
    assert_eq!(kinds(3)[3], ("true", JsonSegKind::Bool, false));
    assert_eq!(kinds(4)[3], ("null", JsonSegKind::Null, false));
    assert_eq!(kinds(9), vec![("  ", JsonSegKind::Default, false), ("\"obj\"", JsonSegKind::Key, false), (": ", JsonSegKind::Punct, false), ("{", JsonSegKind::Punct, false), (" 1 key ", JsonSegKind::Muted, true), ("},", JsonSegKind::Punct, false)]);
    assert_eq!(kinds(10), vec![("  ", JsonSegKind::Default, false), ("\"e\"", JsonSegKind::Key, false), (": ", JsonSegKind::Punct, false), ("{}", JsonSegKind::Punct, false)]);
}
