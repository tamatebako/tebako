//! The registry surface: self-proof against the captured metanorma
//! registry, plus the named failure classes for invalid documents.

use std::path::PathBuf;

use tebako_conformance::registry_checks;
use tebako_conformance::report::SingleResult;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn result_for(text: &str, id: &str) -> SingleResult {
    registry_checks::check_text(text)
        .get(id)
        .cloned()
        .unwrap_or_else(|| panic!("no result for {id}"))
}

#[test]
fn self_proof_metanorma_registry_is_green() {
    let path = fixture("metanorma-tpkg-registry.yaml");
    let report = registry_checks::run(path.to_str().unwrap()).unwrap();
    assert!(report.is_green(), "{}", report.text());
    assert_eq!(report.target.kind, "registry");
    assert_eq!(report.summary.total, 9);
    assert_eq!(report.summary.failed, 0);
    assert!(report
        .checks
        .iter()
        .any(|c| c.id == "REG-04-2-ENGINE-GRAMMAR" && c.status == "pass"));
    assert!(report
        .checks
        .iter()
        .any(|c| c.id == "REG-09-9-SIGNING-BLOCK" && c.status == "pass"));
    assert!(report.json().contains("\"conformance_report_schema\": 1"));
}

#[test]
fn a_pre_era_registry_is_named() {
    let out = result_for("payloads: []\n", "REG-18-C8-SCHEMA");
    assert!(!out.passed);
    assert_eq!(out.observed, "error:PreEra");
    assert_eq!(out.exit_code, Some(65));
    assert!(out.detail.contains("schema_version"), "{}", out.detail);
}

#[test]
fn a_dangling_default_is_a_payload_identity_violation() {
    let yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: "tfs:github:owner/app:1.0.0"}
        entrypoints: [app]
    default: 9.9.9
"#;
    let out = result_for(yaml, "REG-04-2-PAYLOAD-IDENTITY");
    assert!(!out.passed);
    assert!(out.detail.contains("default '9.9.9'"), "{}", out.detail);
}

#[test]
fn both_platform_forms_at_once_is_refused() {
    let yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: "tfs:github:owner/app:1.0.0"}
        variants:
          - runtime_requirement: {engine: ruby, constraint: "~> 3.3.0"}
            platforms: universal
        entrypoints: [app]
    default: 1.0.0
"#;
    let out = result_for(yaml, "REG-04-2-CONCRETE-ROWS");
    assert!(!out.passed);
    assert_eq!(out.observed, "error:Invalid");
}

#[test]
fn a_version_level_implementation_is_a_producer_gate_violation() {
    let yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        implementation: mri
        platforms: universal
        release: {ref: "tfs:github:owner/app:1.0.0"}
        entrypoints: [app]
    default: 1.0.0
"#;
    let out = result_for(yaml, "REG-04-2-ENGINE-GRAMMAR");
    assert!(!out.passed);
    assert!(out.detail.contains("version level"), "{}", out.detail);
}

#[test]
fn a_misplaced_version_engine_key_is_caught_by_the_raw_scan() {
    let yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        engine: ruby
        platforms: universal
        release: {ref: "tfs:github:owner/app:1.0.0"}
        entrypoints: [app]
    default: 1.0.0
"#;
    let out = result_for(yaml, "REG-04-2-ENGINE-GRAMMAR");
    assert!(!out.passed);
    assert!(
        out.detail.contains("version-level engine"),
        "{}",
        out.detail
    );
}

#[test]
fn an_unparseable_constraint_and_abi_rules_fail_the_requirements_clause() {
    let yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: "tfs:github:owner/app:1.0.0"}
        entrypoints: [app]
        runtime_requirement: {engine: ruby, constraint: ">= x.y"}
    default: 1.0.0
"#;
    let out = result_for(yaml, "REG-05-5-REQUIREMENTS");
    assert!(!out.passed);
    assert!(out.detail.contains("does not parse"), "{}", out.detail);

    let abi_yaml = r#"
schema_version: 1
payloads:
  - name: app
    kind: app
    versions:
      - version: 1.0.0
        platforms:
          x86_64-linux-gnu:
            artifact: app.tfs
            sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
          aarch64-macos:
            artifact: app-macos.tfs
            sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        release: {ref: "tfs:github:owner/app:1.0.0"}
        entrypoints: [app]
        runtime_requirement: {engine: ruby, constraint: "~> 3.3.0", abi: "arm64-darwin-23"}
    default: 1.0.0
"#;
    let out = result_for(abi_yaml, "REG-05-5-REQUIREMENTS");
    assert!(!out.passed);
    assert!(out.detail.contains("per-triplet row"), "{}", out.detail);
    assert!(
        out.detail.contains("no implementation axis"),
        "{}",
        out.detail
    );
}

#[cfg(feature = "signing")]
#[test]
fn the_signing_block_key_must_match_its_fingerprint() {
    let key = std::fs::read_to_string(fixture("keys/test-signing.pub.asc"))
        .expect("public test key fixture");
    let actual = tebako_signer::public_key_fingerprint(key.as_bytes()).expect("fingerprint");
    let indented: String = key
        .lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let good = format!(
        "schema_version: 1\nsigning:\n  key: |\n{indented}\n  fingerprint: \"{actual}\"\n  url: \"https://example.com/key.asc\"\npayloads: []\n"
    );
    let out = result_for(&good, "REG-09-9-SIGNING-BLOCK");
    assert!(out.passed, "{}", out.detail);

    let bad = format!(
        "schema_version: 1\nsigning:\n  key: |\n{indented}\n  fingerprint: \"{}\"\npayloads: []\n",
        "0".repeat(40)
    );
    let out = result_for(&bad, "REG-09-9-SIGNING-BLOCK");
    assert!(!out.passed);
    assert!(
        out.detail.contains("not the block key's own fingerprint"),
        "{}",
        out.detail
    );

    let http_url = format!(
        "schema_version: 1\nsigning:\n  key: |\n{indented}\n  fingerprint: \"{actual}\"\n  url: \"http://example.com/key.asc\"\npayloads: []\n"
    );
    let out = result_for(&http_url, "REG-09-9-SIGNING-BLOCK");
    assert!(!out.passed);
    assert!(out.detail.contains("not an https URL"), "{}", out.detail);
}

#[test]
fn a_bad_catalog_row_is_named() {
    let yaml = r#"
schema_version: 1
packages:
  - name: app
    registry: "not-a-registry-reference"
"#;
    let out = result_for(yaml, "REG-04-2A-CATALOG");
    assert!(!out.passed);
    assert!(
        out.detail.contains("unresolvable registry ref"),
        "{}",
        out.detail
    );
}

#[test]
fn an_unreadable_target_is_an_operational_error_not_a_red_report() {
    let err =
        registry_checks::run("this-path-does-not-exist-and-is-not-a-registry-ref").unwrap_err();
    assert_eq!(err.code, 65);
    assert!(err
        .message
        .contains("does not parse as a registry reference"));
}
