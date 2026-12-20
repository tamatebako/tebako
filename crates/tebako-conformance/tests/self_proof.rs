//! The cited self-proof certification records: green reports captured from
//! the live metanorma registry and the live runtime factory release, each
//! pinned to the current clause map.

use std::path::PathBuf;

use tebako_conformance::clause_map::ClauseMap;

fn report_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/self-proof")
        .join(name)
}

fn load(name: &str) -> serde_json::Value {
    let path = report_path(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()))
}

fn assert_green_current(name: &str, expected_total: u64) -> serde_json::Value {
    let doc = load(name);
    let map = ClauseMap::embedded().unwrap();
    assert_eq!(doc["conformance_report_schema"].as_u64(), Some(1));
    assert_eq!(doc["kit"].as_str(), Some("tebako-conformance"));
    assert_eq!(doc["verdict"].as_str(), Some("green"), "{name}");
    assert_eq!(doc["summary"]["failed"].as_u64(), Some(0));
    assert_eq!(
        doc["summary"]["total"].as_u64(),
        Some(expected_total),
        "{name}"
    );
    assert_eq!(
        doc["clause_map"]["sha256"].as_str(),
        Some(map.digest_sha256().as_str()),
        "{name} was produced by a different clause map"
    );
    for check in doc["checks"].as_array().unwrap() {
        assert_eq!(check["status"].as_str(), Some("pass"), "{check}");
        assert!(check["clause"].as_str().unwrap().starts_with("spec "));
        assert!(check["id"].as_str().is_some());
    }
    doc
}

#[test]
fn cited_metanorma_registry_report_is_green() {
    let doc = assert_green_current("metanorma-registry.report.json", 9);
    let ids: Vec<&str> = doc["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"REG-04-2-CONCRETE-ROWS"));
    assert!(ids.contains(&"REG-05-5-REQUIREMENTS"));
    assert!(doc["target"]["input"]
        .as_str()
        .unwrap()
        .contains("tebako-packages/metanorma"));
}

#[test]
fn cited_runtime_factory_release_report_is_green() {
    let doc = assert_green_current("runtime-factory-release.report.json", 8);
    let ids: Vec<&str> = doc["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"FAC-13-2A-SHARD-SHAPE"));
    assert!(ids.contains(&"FAC-09-5B-ARMS-VERIFY"));
    assert!(doc["target"]["input"]
        .as_str()
        .unwrap()
        .contains("tebako-runtime-ruby"));
}
