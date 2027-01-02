//! Schema-card accept/reject tests for `docs/spec/schemas/covenant.yaml`
//! (spec 27 §11): the authored covenant document, the produced metrics
//! document and the verdict document.

use tebako_bench::covenant::{
    evaluate, Class, Comparison, CovenantFile, MetricsFile, WITNESS_MIN_HISTORY, WITNESS_TOLERANCE,
    WITNESS_WINDOW,
};

const CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/covenant.yaml"
));

fn yaml(text: &str) -> serde_norway::Value {
    serde_norway::from_str(text).expect("YAML parses")
}

fn at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a serde_norway::Value {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(*key)
            .unwrap_or_else(|| panic!("missing {key} in {path:?}"));
    }
    cur
}

fn text_at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a str {
    at(v, path)
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} is not a string"))
}

fn map_keys(v: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    at(v, path)
        .as_mapping()
        .unwrap_or_else(|| panic!("{path:?} is not a mapping"))
        .keys()
        .map(|k| k.as_str().expect("key string").to_string())
        .collect()
}

fn seq_strings(v: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    at(v, path)
        .as_sequence()
        .unwrap_or_else(|| panic!("{path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_str().expect("sequence item string").to_string())
        .collect()
}

fn card() -> serde_norway::Value {
    let card = yaml(CARD);
    assert_eq!(text_at(&card, &["schema"]), "covenant");
    assert_eq!(at(&card, &["schema_version"]).as_u64(), Some(1));
    assert_eq!(at(&card, &["schema_minor"]).as_u64(), Some(1));
    assert_eq!(text_at(&card, &["status"]), "normative");
    assert!(
        text_at(&card, &["declaration", "bounds_owner"]).contains("ONE owner"),
        "the card names the authored document as the one owner of every bound"
    );
    assert!(text_at(&card, &["owner"]).contains("crates/tebako-bench"));
    for key in [
        "major_minor",
        "unknown_fields",
        "unknown_major",
        "missing_schema_version",
        "type_changes",
        "deprecation_window",
        "critical_flag",
        "lists_stay_lists",
    ] {
        assert!(
            at(&card, &["evolution"]).get(key).is_some(),
            "evolution key {key:?}"
        );
    }
    card
}

fn cell_yaml(source: &str) -> String {
    format!(
        "schema_version: 1\ncells:\n  - id: test.cell\n    bound: 1.0\n    comparison: le\n    source: {{{source}}}\n"
    )
}

fn valid_source() -> &'static str {
    "workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: ratio, aggregate: worst"
}

#[test]
fn schema_card_enums_match_the_models() {
    let card = card();
    let g = &card["grammar"];
    assert_eq!(
        seq_strings(
            g,
            &[
                "covenant_document",
                "fields",
                "cells",
                "entry",
                "comparison",
                "values"
            ]
        ),
        vec!["le", "ge"]
    );
    assert_eq!(
        seq_strings(
            g,
            &[
                "covenant_document",
                "fields",
                "cells",
                "entry",
                "source",
                "fields",
                "mode",
                "values"
            ]
        ),
        vec!["cold", "warm"]
    );
    assert_eq!(
        seq_strings(
            g,
            &[
                "covenant_document",
                "fields",
                "cells",
                "entry",
                "source",
                "fields",
                "measure",
                "values"
            ]
        ),
        vec!["wall", "rss"]
    );
    assert_eq!(
        seq_strings(
            g,
            &[
                "covenant_document",
                "fields",
                "cells",
                "entry",
                "source",
                "fields",
                "shape",
                "values"
            ]
        ),
        vec![
            "ratio",
            "speedup",
            "absolute",
            "teardown-delta",
            "first-output"
        ]
    );
    assert_eq!(
        seq_strings(
            g,
            &[
                "covenant_document",
                "fields",
                "cells",
                "entry",
                "source",
                "fields",
                "aggregate",
                "values"
            ]
        ),
        vec!["worst"]
    );

    let witness = &g["cell_witness"];
    assert_eq!(
        witness["constants"]["witness_window"].as_u64(),
        Some(WITNESS_WINDOW as u64)
    );
    assert_eq!(
        witness["constants"]["witness_min_history"].as_u64(),
        Some(WITNESS_MIN_HISTORY as u64)
    );
    assert_eq!(
        witness["constants"]["witness_tolerance"].as_f64(),
        Some(WITNESS_TOLERANCE)
    );
    assert_eq!(
        seq_strings(
            g,
            &[
                "verdict_document",
                "fields",
                "cells",
                "entry",
                "class",
                "values"
            ]
        ),
        vec![
            Class::FleetMove.token(),
            Class::Regression.token(),
            Class::Mechanical.token(),
            Class::Ambiguous.token()
        ]
    );
    assert_eq!(Comparison::Le.token(), "<=");
    assert_eq!(Comparison::Ge.token(), ">=");
    assert_eq!(
        seq_strings(
            g,
            &[
                "verdict_document",
                "fields",
                "cells",
                "entry",
                "comparison",
                "values"
            ]
        ),
        vec!["<=", ">="]
    );
}

#[test]
fn authored_covenant_validates_against_the_schema_card() {
    let card = card();
    let repo = format!(
        "{}/../../benchmarks/covenant.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&repo).expect("benchmarks/covenant.yaml readable");
    let parsed = CovenantFile::from_yaml(&text).expect("repo covenant parses");
    let raw = yaml(&text);
    assert_eq!(at(&raw, &["schema_version"]).as_u64(), Some(1));

    // Every authored cell carries every declared key and enum value is legal.
    let cell_fields = map_keys(
        &card,
        &["grammar", "covenant_document", "fields", "cells", "entry"],
    );
    let source_fields = map_keys(
        &card,
        &[
            "grammar",
            "covenant_document",
            "fields",
            "cells",
            "entry",
            "source",
            "fields",
        ],
    );
    let cells = raw.get("cells").and_then(|v| v.as_sequence()).unwrap();
    assert_eq!(cells.len(), parsed.cells.len());
    for (raw_cell, model_cell) in cells.iter().zip(&parsed.cells) {
        let keys: Vec<String> = raw_cell
            .as_mapping()
            .unwrap()
            .keys()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        for key in &keys {
            assert!(
                cell_fields.contains(key),
                "authored cell {} has undeclared key {key:?}",
                model_cell.id
            );
        }
        let source = raw_cell
            .get("source")
            .expect("every authored cell carries source");
        let source_keys: Vec<String> = source
            .as_mapping()
            .unwrap()
            .keys()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        for key in &source_keys {
            assert!(
                source_fields.contains(key),
                "authored cell {} source has undeclared key {key:?}",
                model_cell.id
            );
        }
        assert!(!model_cell.id.contains(' '));
        let source_model = model_cell.source.as_ref().expect("model source");
        assert!(!source_model.workloads.is_empty());
        assert!(!source_model.target.is_empty());
    }
}

#[test]
fn authored_planned_rows_validate_against_the_schema_card() {
    let card = card();
    let repo = format!(
        "{}/../../benchmarks/covenant.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&repo).expect("benchmarks/covenant.yaml readable");
    let parsed = CovenantFile::from_yaml(&text).expect("repo covenant parses");
    let raw = yaml(&text);
    let planned = raw
        .get("planned")
        .and_then(|v| v.as_sequence())
        .expect("authored planned rows");
    assert_eq!(planned.len(), parsed.planned.len());
    assert!(!parsed.planned.is_empty());
    let planned_fields = map_keys(&card, &["grammar", "planned_rows", "fields"]);
    let source_fields = map_keys(
        &card,
        &[
            "grammar",
            "covenant_document",
            "fields",
            "cells",
            "entry",
            "source",
            "fields",
        ],
    );
    // One id namespace: no planned row collides with a gated cell.
    let cell_ids: Vec<&str> = parsed.cells.iter().map(|c| c.id.as_str()).collect();
    for (raw_row, model_row) in planned.iter().zip(&parsed.planned) {
        let keys: Vec<String> = raw_row
            .as_mapping()
            .unwrap()
            .keys()
            .map(|k| k.as_str().unwrap().to_string())
            .collect();
        for key in &keys {
            assert!(
                planned_fields.contains(key),
                "authored planned row {} has undeclared key {key:?}",
                model_row.id
            );
        }
        assert!(!model_row.id.contains(' '));
        assert!(!cell_ids.contains(&model_row.id.as_str()));
        assert!(!model_row.acceptance.trim().is_empty());
        // `source` is optional on a planned row (the card's planned grammar
        // marks it required: false): a producer that is not a dashboard
        // selection (the boot-bytes trace event, the update-bytes press
        // leg, the store-size journal) omits it and names its channel in
        // `note`; a row that carries one obeys the gated source grammar.
        assert_eq!(
            at(&card, &["grammar", "planned_rows", "fields", "source"])
                .get("required")
                .and_then(|v| v.as_bool()),
            Some(false),
            "the card's planned source stays optional"
        );
        if let Some(source) = raw_row.get("source") {
            for key in source.as_mapping().unwrap().keys() {
                assert!(
                    source_fields.contains(&key.as_str().unwrap().to_string()),
                    "authored planned row {} source has undeclared key {key:?}",
                    model_row.id
                );
            }
        } else {
            assert!(
                model_row
                    .note
                    .as_deref()
                    .is_some_and(|n| !n.trim().is_empty()),
                "a source-less planned row {} names its producer channel in note",
                model_row.id
            );
        }
    }
    // The planned rows carry no bound: the card's planned grammar has no
    // `bound` field and no authored row is allowed to smuggle one in.
    assert!(!planned_fields.contains(&"bound".to_string()));
    for raw_row in planned {
        assert!(raw_row.get("bound").is_none());
        assert!(raw_row.get("comparison").is_none());
    }
}

#[test]
fn valid_covenant_documents_are_accepted() {
    let cases = [
        valid_source().to_string(),
        "workloads: [\"-boot\"], target: \"tebako-\", mode: cold, measure: wall, shape: absolute, aggregate: worst"
            .to_string(),
        "workloads: [\"-fib\"], target: \"tebako-\", mode: warm, measure: wall, shape: speedup, aggregate: worst"
            .to_string(),
        "workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: rss, shape: absolute, aggregate: worst"
            .to_string(),
        "workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: teardown-delta, aggregate: worst"
            .to_string(),
        "workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: first-output, aggregate: worst"
            .to_string(),
        "workloads: [\"-spawn\"], target: \"tebako-\", baseline: \"extract-\", mode: warm, measure: wall, shape: ratio, aggregate: worst"
            .to_string(),
    ];
    for source in cases {
        let doc = cell_yaml(&source);
        let parsed = CovenantFile::from_yaml(&doc)
            .unwrap_or_else(|e| panic!("valid source accepted: {source}: {e}"));
        assert_eq!(parsed.cells.len(), 1);
    }

    // comparison ge is valid too
    let ge = "schema_version: 1\ncells:\n  - id: test.ge\n    bound: 0.5\n    comparison: ge\n    source: {workloads: [\"-fib\"], target: \"tebako-\", mode: warm, measure: wall, shape: ratio, aggregate: worst}\n";
    assert!(CovenantFile::from_yaml(ge).is_ok());
}

#[test]
fn invalid_covenant_documents_are_rejected() {
    let bad = [
        (
            "version",
            "schema_version: 2\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        ("empty cells", "schema_version: 1\ncells: []\n"),
        (
            "empty id",
            "schema_version: 1\ncells:\n  - id: \"\"\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "space id",
            "schema_version: 1\ncells:\n  - id: \"a b\"\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "duplicate id",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n  - id: a\n    bound: 2\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "bad comparison",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: lt\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "bad mode",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: hot, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "bad measure",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: time, shape: absolute, aggregate: worst}\n",
        ),
        (
            "bad shape",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: ratio-ish, aggregate: worst}\n",
        ),
        (
            "bad aggregate",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: best}\n",
        ),
        (
            "empty workloads",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "empty workload selector",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "empty target",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "teardown-delta on rss",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: rss, shape: teardown-delta, aggregate: worst}\n",
        ),
        (
            "first-output on rss",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: rss, shape: first-output, aggregate: worst}\n",
        ),
        (
            "baseline on absolute",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", baseline: x, mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
        (
            "baseline on teardown-delta",
            "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", baseline: x, mode: warm, measure: wall, shape: teardown-delta, aggregate: worst}\n",
        ),
        (
            "non-finite bound",
            "schema_version: 1\ncells:\n  - id: a\n    bound: .nan\n    comparison: le\n    source: {workloads: [\"-boot\"], target: \"tebako-\", mode: warm, measure: wall, shape: absolute, aggregate: worst}\n",
        ),
    ];
    for (name, doc) in bad {
        assert!(
            CovenantFile::from_yaml(doc).is_err(),
            "{name} must be rejected"
        );
    }
    // A source-less cell is tolerated by the reader (pre-amendment) but the
    // schema card requires it for producers.
    let no_source = "schema_version: 1\ncells:\n  - id: a\n    bound: 1\n    comparison: le\n";
    assert!(CovenantFile::from_yaml(no_source).is_ok());
}

#[test]
fn metrics_and_verdict_documents_match_the_card_fields() {
    let card = card();
    let doc = cell_yaml(valid_source());
    let covenant = CovenantFile::from_yaml(&doc).unwrap();
    let metrics = MetricsFile {
        schema_version: 1,
        release: Some("v2.8.100".to_string()),
        metrics: [("test.cell".to_string(), 0.5)].into_iter().collect(),
        witness: Default::default(),
    };
    let report = evaluate(&covenant, &metrics, None);

    let metrics_json = serde_json::to_value(&metrics).unwrap();
    let card_metrics_fields = map_keys(&card, &["grammar", "metrics_document", "fields"]);
    for key in metrics_json.as_object().unwrap().keys() {
        assert!(
            card_metrics_fields.contains(key),
            "metrics JSON key {key:?} missing from card"
        );
    }
    assert!(card_metrics_fields.contains(&"schema_version".to_string()));
    assert!(card_metrics_fields.contains(&"metrics".to_string()));
    assert!(card_metrics_fields.contains(&"witness".to_string()));

    let verdict_json = serde_json::to_value(&report).unwrap();
    let card_verdict_fields = map_keys(&card, &["grammar", "verdict_document", "fields"]);
    for key in verdict_json.as_object().unwrap().keys() {
        assert!(
            card_verdict_fields.contains(key),
            "verdict JSON key {key:?} missing from card"
        );
    }
    let card_cell_fields = map_keys(
        &card,
        &["grammar", "verdict_document", "fields", "cells", "entry"],
    );
    let cell = &verdict_json["cells"][0];
    for key in cell.as_object().unwrap().keys() {
        assert!(
            card_cell_fields.contains(key),
            "verdict cell key {key:?} missing from card"
        );
    }
    assert_eq!(verdict_json["verdict"], "pass");
}
