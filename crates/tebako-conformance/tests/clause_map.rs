//! The clause map and the resolver surface: embedded map validity, id
//! coverage across every surface, the reference resolver's green run, and
//! the candidate-outcomes judgement path.

use std::collections::BTreeSet;
use std::path::PathBuf;

use tebako_conformance::clause_map::ClauseMap;
use tebako_conformance::{factory_checks, registry_checks, resolver_checks};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn ids_for(map: &ClauseMap, surfaces: &[&str]) -> BTreeSet<String> {
    map.tests_for(surfaces)
        .into_iter()
        .map(|(_, t)| t.id.clone())
        .collect()
}

#[test]
fn embedded_clause_map_is_valid_and_covers_three_surfaces() {
    let map = ClauseMap::embedded().expect("the embedded clause map parses and validates");
    assert_eq!(map.schema, "tebako-conformance-clause-map");
    assert_eq!(map.schema_version, 1);
    assert_eq!(map.kit, "tebako-conformance");
    let registry = ids_for(&map, &["registry"]);
    let factory = ids_for(&map, &["factory-index", "factory-release"]);
    let resolver = ids_for(&map, &["resolver"]);
    assert!(!registry.is_empty());
    assert!(!factory.is_empty());
    assert!(!resolver.is_empty());
    let all: BTreeSet<&String> = registry.iter().chain(&factory).chain(&resolver).collect();
    assert_eq!(all.len(), registry.len() + factory.len() + resolver.len());
    assert_eq!(map.digest_sha256().len(), 64);
    for (group, test) in
        map.tests_for(&["registry", "factory-index", "factory-release", "resolver"])
    {
        let clause = test.clause.as_deref().unwrap_or(&group.clause);
        assert!(
            clause.starts_with("spec "),
            "{} has clause {clause}",
            test.id
        );
        assert!(
            !test.description.is_empty(),
            "{} has no description",
            test.id
        );
    }
}

#[test]
fn resolver_reference_run_is_green_for_every_vector() {
    let map = ClauseMap::embedded().unwrap();
    let report = resolver_checks::run_reference(&map).unwrap();
    assert!(report.is_green(), "{}", report.text());
    let expected = ids_for(&map, &["resolver"]);
    assert_eq!(report.summary.total, expected.len());
    assert_eq!(report.summary.passed, expected.len());
    let produced: BTreeSet<String> = report.checks.iter().map(|c| c.id.clone()).collect();
    assert_eq!(produced, expected);
    for check in &report.checks {
        assert_eq!(check.status, "pass", "{}: {}", check.id, check.detail);
    }
}

#[test]
fn every_registry_clause_has_a_produced_check() {
    let map = ClauseMap::embedded().unwrap();
    let report =
        registry_checks::run(fixture("metanorma-tpkg-registry.yaml").to_str().unwrap()).unwrap();
    let expected = ids_for(&map, &["registry"]);
    let produced: BTreeSet<String> = report.checks.iter().map(|c| c.id.clone()).collect();
    assert_eq!(produced, expected);
}

#[test]
fn every_factory_clause_has_a_produced_check() {
    let map = ClauseMap::embedded().unwrap();
    let index_report = factory_checks::run(
        fixture("tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64.manifest.json")
            .to_str()
            .unwrap(),
        false,
        &[],
    )
    .unwrap();
    let produced: BTreeSet<String> = index_report.checks.iter().map(|c| c.id.clone()).collect();
    assert_eq!(produced, ids_for(&map, &["factory-index"]));
}

#[test]
fn candidate_outcomes_roundtrip_green_and_tampering_turns_red() {
    let map = ClauseMap::embedded().unwrap();
    let reference = resolver_checks::reference_outcomes(&map);
    let dir = tempfile::tempdir().unwrap();

    let good = serde_json::to_string_pretty(&reference).unwrap();
    let good_path = dir.path().join("outcomes.json");
    std::fs::write(&good_path, &good).unwrap();
    let green = resolver_checks::run_candidate(&map, &good_path).unwrap();
    assert!(green.is_green(), "{}", green.text());
    assert_eq!(green.summary.total, ids_for(&map, &["resolver"]).len());

    let mut tampered = reference.clone();
    let target = tampered
        .outcomes
        .iter_mut()
        .find(|o| o.id == "RES-04-2-WITHDRAWN-REFUSE")
        .expect("the withdrawn vector is present");
    target.outcome = "ok".to_string();
    target.value = Some("1.0.0".to_string());
    target.error = None;
    target.exit_code = None;
    let bad_path = dir.path().join("tampered.json");
    std::fs::write(&bad_path, serde_json::to_string_pretty(&tampered).unwrap()).unwrap();
    let red = resolver_checks::run_candidate(&map, &bad_path).unwrap();
    assert!(!red.is_green(), "{}", red.text());
    let row = red
        .checks
        .iter()
        .find(|c| c.id == "RES-04-2-WITHDRAWN-REFUSE")
        .unwrap();
    assert_eq!(row.status, "fail");
    assert_eq!(row.clause, "spec 04 §2");
    assert_eq!(row.expected, "error:WithdrawnPayload@69");
    assert!(row.observed.starts_with("ok"), "{}", row.observed);

    let mut missing = reference.clone();
    missing.outcomes.retain(|o| {
        o.id != "RES-09-5B-ARMS-VERIFY-NOT-A-REAL-ID" && o.id != "RES-09-5B-CLASSICAL-ONLY"
    });
    let missing_path = dir.path().join("missing.json");
    std::fs::write(
        &missing_path,
        serde_json::to_string_pretty(&missing).unwrap(),
    )
    .unwrap();
    let red = resolver_checks::run_candidate(&map, &missing_path).unwrap();
    assert!(!red.is_green());
    let row = red
        .checks
        .iter()
        .find(|c| c.id == "RES-09-5B-CLASSICAL-ONLY")
        .unwrap();
    assert_eq!(row.status, "fail");
    assert_eq!(row.observed, "missing");

    let mut extra = reference.clone();
    extra
        .outcomes
        .push(tebako_conformance::resolver_checks::ResolverOutcome {
            id: "RES-NOT-IN-THE-MAP".to_string(),
            outcome: "ok".to_string(),
            value: None,
            error: None,
            exit_code: None,
            detail: None,
        });
    let extra_path = dir.path().join("extra.json");
    std::fs::write(&extra_path, serde_json::to_string_pretty(&extra).unwrap()).unwrap();
    let err = resolver_checks::run_candidate(&map, &extra_path).unwrap_err();
    assert_eq!(err.code, 65);
    assert!(
        err.message.contains("RES-NOT-IN-THE-MAP"),
        "{}",
        err.message
    );
}

#[test]
fn vectors_manifest_carries_inputs_without_expectations() {
    let map = ClauseMap::embedded().unwrap();
    let text = resolver_checks::vectors_json(&map).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(doc["conformance_vectors_schema"].as_u64(), Some(1));
    assert_eq!(doc["kit"], "tebako-conformance");
    let vectors = doc["vectors"].as_array().unwrap();
    assert_eq!(vectors.len(), ids_for(&map, &["resolver"]).len());
    for vector in vectors {
        assert!(vector.get("id").is_some());
        assert!(vector.get("operation").is_some());
        assert!(vector.get("input").is_some());
        assert!(
            vector.get("expected").is_none(),
            "vectors never leak expectations"
        );
    }
    let ids: BTreeSet<&str> = vectors.iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert!(ids.contains("RES-04-2-WITHDRAWN-REFUSE"));
    assert!(ids.contains("RES-09-5B-INVALID-ARM-FAILS"));
}
