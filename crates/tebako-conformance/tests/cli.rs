//! CLI surface: exit classes, JSON report shape, clause-map and vectors
//! subcommands, and report-out.

use std::path::PathBuf;
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako-conformance"))
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin()).args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn clause_map_prints_the_embedded_contract() {
    let (code, stdout, stderr) = run(&["clause-map"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("schema: tebako-conformance-clause-map"));
    assert!(stdout.contains("RES-09-5B-INVALID-ARM-FAILS"));
}

#[test]
fn registry_self_proof_emits_a_green_json_report() {
    let path = fixture("metanorma-tpkg-registry.yaml");
    let (code, stdout, stderr) = run(&["registry", path.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(doc["conformance_report_schema"].as_u64(), Some(1));
    assert_eq!(doc["kit"], "tebako-conformance");
    assert_eq!(doc["verdict"], "green");
    assert_eq!(doc["summary"]["total"].as_u64(), Some(9));
    assert_eq!(doc["summary"]["failed"].as_u64(), Some(0));
    assert_eq!(doc["clause_map"]["sha256"].as_str().unwrap().len(), 64);
    let checks = doc["checks"].as_array().unwrap();
    assert!(checks
        .iter()
        .any(|c| c["id"] == "REG-04-2-PAYLOAD-IDENTITY"));
    assert!(checks
        .iter()
        .all(|c| c["clause"].as_str().unwrap().starts_with("spec ")));
}

#[test]
fn resolver_reference_and_factory_index_self_proofs_are_green() {
    let (code, stdout, stderr) = run(&["resolver", "--json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(doc["verdict"], "green");
    assert!(doc["summary"]["total"].as_u64().unwrap() >= 30);

    let shard = fixture("tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64.manifest.json");
    let (code, stdout, stderr) = run(&["factory", shard.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(doc["target"]["kind"], "factory-index");
    assert_eq!(doc["verdict"], "green");
    assert_eq!(doc["summary"]["total"].as_u64(), Some(3));
}

#[test]
fn vectors_lists_the_resolver_contract_inputs() {
    let (code, stdout, stderr) = run(&["vectors", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(doc["conformance_vectors_schema"].as_u64(), Some(1));
    let ids: Vec<&str> = doc["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"RES-04-2-WITHDRAWN-REFUSE"));
    assert!(ids.contains(&"RES-09-5B-INVALID-ARM-FAILS"));
}

#[test]
fn report_out_writes_the_certification_record() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("report.json");
    let path = fixture("metanorma-tpkg-registry.yaml");
    let (code, stdout, stderr) = run(&[
        "registry",
        path.to_str().unwrap(),
        "--report-out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("verdict: GREEN"), "{stdout}");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(saved["verdict"], "green");
    assert_eq!(saved["conformance_report_schema"].as_u64(), Some(1));

    // a red report exits 1 and still writes the record
    let bad = dir.path().join("tpkg-registry.yaml");
    std::fs::write(&bad, "payloads: []\n").unwrap();
    let out2 = dir.path().join("bad-report.json");
    let (code, _stdout, stderr) = run(&[
        "registry",
        bad.to_str().unwrap(),
        "--report-out",
        out2.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{stderr}");
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&out2).unwrap()).unwrap();
    assert_eq!(saved["verdict"], "red");
}

#[test]
fn usage_and_malformed_inputs_carry_named_exit_classes() {
    let (code, _stdout, stderr) = run(&[]);
    assert_eq!(code, 64);
    assert!(stderr.contains("usage:"), "{stderr}");

    let (code, _stdout, stderr) = run(&["registry", "not-a-file-and-not-a-ref"]);
    assert_eq!(code, 65, "{stderr}");
    assert!(stderr.contains("does not parse as a registry reference"));

    let (code, _stdout, stderr) = run(&["registry", "missing-file.tpkg-registry"]);
    assert_eq!(code, 65, "{stderr}");
    assert!(stderr.contains("tebako-conformance:"));
}
