//! Replay verdict-shape conformance (spec 44 §6): the contract suite locks
//! the `replay_report_schema: 1` document emitted by the real
//! `tebako_cli::replay` engine — its top-level key set, verdict vocabulary,
//! source-class shape, finding shape and finding-code vocabulary — against
//! `docs/spec/schemas/replay-report.yaml`, the grammar's single owner.
//!
//! The synthetic recorded run leaves `time` unpinned so the engine refuses
//! before touching the filesystem: the verdict is `refused` and the finding
//! names `source_class: time`. No compiler, no network, no host store.

use std::path::PathBuf;

use tebako_json::Value;

fn temp_dir(tag: &str) -> PathBuf {
    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "tebako-replay-conformance-{tag}-{}-{uniq}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn keys_of(value: &Value) -> Vec<String> {
    match value {
        Value::Object(items) => items.iter().map(|(k, _)| k.clone()).collect(),
        other => panic!("not a JSON object: {other:?}"),
    }
}

fn schema_keys(schema: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    let mut node = schema;
    for key in path {
        node = &node[*key];
    }
    node.as_sequence()
        .unwrap_or_else(|| panic!("schema {path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_str().expect("key is a string").to_string())
        .collect()
}

fn schema_mapping_keys(schema: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    let mut node = schema;
    for key in path {
        node = &node[*key];
    }
    match node {
        serde_norway::Value::Mapping(map) => map
            .keys()
            .filter_map(|k| k.as_str().map(str::to_string))
            .collect(),
        other => panic!("schema {path:?} is not a mapping: {other:?}"),
    }
}

/// One complete synthetic recorded run: time is wall (unpinned), entropy is
/// seeded (pinned), network is none (pinned).
fn synthetic_journal() -> String {
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let sha_c = "c".repeat(64);
    [
        format!(
            "1767225600 event=replay-run run=conformance-1 v=1 package=/nonexistent/pkg sha256={sha_a} size=1 cwd=/nonexistent"
        ),
        "1767225600 event=replay-argv run=conformance-1 i=0 value=alpha".to_string(),
        format!(
            "1767225600 event=replay-input run=conformance-1 kind=artifact path=/nonexistent/pkg sha256={sha_a} size=1"
        ),
        "1767225600 event=replay-seed run=conformance-1 key=TEBAKO_SEED value=seed".to_string(),
        "1767225600 event=replay-source run=conformance-1 axis=time class=wall pinned=false detail=wall%20clock".to_string(),
        "1767225600 event=replay-source run=conformance-1 axis=entropy class=seeded pinned=true detail=seed%20pins".to_string(),
        "1767225600 event=replay-source run=conformance-1 axis=network class=none pinned=true detail=declared".to_string(),
        format!(
            "1767225600 event=replay-output run=conformance-1 stream=stdout sha256={sha_b} size=42"
        ),
        format!(
            "1767225600 event=replay-output run=conformance-1 stream=stderr sha256={sha_c} size=0"
        ),
        "1767225600 event=replay-output run=conformance-1 kind=exit code=0".to_string(),
    ]
    .join("\n")
        + "\n"
}

#[test]
fn the_replay_verdict_shape_is_locked_against_the_schema() {
    let dir = temp_dir("shape");
    let journal = dir.join("journal.log");
    std::fs::write(&journal, synthetic_journal()).unwrap();

    let (out, code) = tebako_cli::replay::run(&[
        "conformance-1".to_string(),
        "--journal".to_string(),
        journal.to_string_lossy().into_owned(),
        "--json".to_string(),
    ])
    .expect("replay renders a document for a complete record");
    assert_eq!(code, 82, "an unpinned source class is a finding: {out}");

    let doc = tebako_json::parse(out.trim()).expect("JSON report");
    let schema_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/spec/schemas/replay-report.yaml");
    let schema_text = std::fs::read_to_string(&schema_path).unwrap();
    let schema: serde_norway::Value = serde_norway::from_str(&schema_text).unwrap();

    // Top-level key set matches the schema's `documents.report.keys`.
    assert_eq!(
        keys_of(&doc),
        schema_keys(&schema, &["documents", "report", "keys"]),
        "the report's top-level key set drifted from the schema"
    );

    // Nested shapes match their schema rows.
    assert_eq!(
        keys_of(doc.find("package").unwrap()),
        schema_keys(&schema, &["documents", "package", "keys"])
    );
    assert_eq!(
        keys_of(&doc.find("time_source").cloned().unwrap()),
        schema_keys(&schema, &["documents", "time_source", "keys"])
    );
    let read_set = match doc.find("read_set").unwrap() {
        Value::Array(items) => items,
        other => panic!("read_set not array: {other:?}"),
    };
    assert!(!read_set.is_empty());
    for entry in read_set {
        assert_eq!(
            keys_of(entry),
            schema_keys(&schema, &["documents", "read_set", "keys"])
        );
    }
    let outputs = match doc.find("outputs").unwrap() {
        Value::Array(items) => items,
        other => panic!("outputs not array: {other:?}"),
    };
    assert_eq!(outputs.len(), 2);
    for entry in outputs {
        assert_eq!(
            keys_of(entry),
            schema_keys(&schema, &["documents", "outputs", "keys"])
        );
    }
    assert_eq!(
        keys_of(doc.find("exit_code").unwrap()),
        schema_keys(&schema, &["documents", "exit_code", "keys"])
    );
    let sources = match doc.find("sources").unwrap() {
        Value::Array(items) => items,
        other => panic!("sources not array: {other:?}"),
    };
    assert_eq!(sources.len(), 3);
    for entry in sources {
        assert_eq!(
            keys_of(entry),
            schema_keys(&schema, &["documents", "sources", "keys"])
        );
    }

    // Verdict vocabulary is the schema's set, and this record's verdict is
    // `refused` (it was never executed).
    let verdict = doc
        .find("verdict")
        .and_then(Value::as_string)
        .expect("verdict string");
    let verdicts = schema_mapping_keys(&schema, &["documents", "report", "verdicts"]);
    assert!(verdicts.contains(&verdict), "{verdict} not in {verdicts:?}");
    assert_eq!(verdict, "refused");
    assert_eq!(
        doc.find("replay_report_schema").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        schema["schema_version"].as_u64(),
        Some(1),
        "schema_version and replay_report_schema stay one number"
    );

    // Findings lock the shape and the code/source-class vocabulary.
    let findings = match doc.find("findings").unwrap() {
        Value::Array(items) => items,
        other => panic!("findings not array: {other:?}"),
    };
    assert_eq!(findings.len(), 1);
    let mut finding_keys = keys_of(&findings[0]);
    finding_keys.sort();
    let mut shape_keys = schema_mapping_keys(&schema, &["documents", "findings", "shape"]);
    shape_keys.sort();
    assert_eq!(finding_keys, shape_keys);
    assert_eq!(
        findings[0].find("code").and_then(Value::as_string),
        Some("stochastic-input".to_string())
    );
    assert_eq!(
        findings[0].find("source_class").and_then(Value::as_string),
        Some("time".to_string())
    );
    let codes = schema_keys(&schema, &["documents", "findings", "codes"]);
    assert!(codes.contains(&"stochastic-input".to_string()));
    let time_source = doc.find("time_source").unwrap();
    assert_eq!(
        time_source.find("class").and_then(Value::as_string),
        Some("wall".to_string())
    );
    assert_eq!(time_source.find("epoch"), Some(&Value::Null));
    // Refused = not executed: actual digests are null and diff is empty.
    assert!(outputs
        .iter()
        .all(|o| o.find("actual_sha256") == Some(&Value::Null)));
    assert_eq!(doc.find("diff"), Some(&Value::Array(Vec::new())));

    let _ = std::fs::remove_dir_all(&dir);
}
