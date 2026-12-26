#![cfg(feature = "signing")]

//! The factory surface: self-proof against the captured runtime factory
//! release index, an end-to-end signed local release mirror, and the named
//! failure classes for drift and tampering.

use std::fs;
use std::path::{Path, PathBuf};

use tebako_conformance::clause_map::ClauseMap;
use tebako_conformance::factory_checks;
use tebako_conformance::report::Report;
use tebako_signer::{press_key_from_secret_bytes, sign_detached, PressKey};

const EXE: &str = "demo-runtime-2.0.0-ruby-3.3.0-macos-arm64";
const IMAGE: &str = "demo-runtime-2.0.0-ruby-3.3.0-macos-arm64.tfs";
const SHARD: &str = "demo-runtime-2.0.0-ruby-3.3.0-macos-arm64.manifest.json";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn sha256(bytes: &[u8]) -> String {
    tebako_resolve::sha256_hex(bytes)
}

fn sidecar_text(name: &str, bytes: &[u8]) -> String {
    format!("{}  {name}\n", sha256(bytes))
}

fn sign(key: &PressKey, data: &[u8]) -> Vec<u8> {
    sign_detached(data, &key.secret_key, &key.fingerprint).expect("test key signs")
}

/// Build a complete signed local release mirror in `dir`. Returns the
/// public-key path to pass as `--trust-key`.
fn build_release(dir: &Path) -> PathBuf {
    let public = fixture("keys/test-signing.pub.asc");
    let secret = fs::read(fixture("keys/test-signing.key.asc")).expect("test key");
    let key = press_key_from_secret_bytes(&secret).expect("test key loads");
    let keyid = key.keyid_hex();
    let exe_bytes = b"demo executable bytes".to_vec();
    let image_bytes = b"demo env image bytes".to_vec();
    fs::write(dir.join(EXE), &exe_bytes).unwrap();
    fs::write(dir.join(IMAGE), &image_bytes).unwrap();
    let exe_sidecar = sidecar_text(EXE, &exe_bytes);
    let image_sidecar = sidecar_text(IMAGE, &image_bytes);
    fs::write(dir.join(format!("{EXE}.sha256")), &exe_sidecar).unwrap();
    fs::write(dir.join(format!("{IMAGE}.sha256")), &image_sidecar).unwrap();

    let shard = serde_json::json!({
        "tebako_version": "2.0.0",
        "contract_era": 2,
        "contract_version": 2,
        "ruby_version": "3.3.0",
        "platform": "macos-arm64",
        "filename": EXE,
        "sha256": sha256(&exe_bytes),
        "size_bytes": exe_bytes.len(),
        "mount_root": "/__tfs__",
        "image_layout": 1,
        "abi": "arm64-darwin-23",
        "image": {
            "filename": IMAGE,
            "sha256": sha256(&image_bytes),
            "size_bytes": image_bytes.len(),
            "signature": {"keyid": keyid, "asc": format!("{IMAGE}.asc")}
        },
        "signature": {"keyid": keyid, "asc": format!("{EXE}.asc")}
    });
    let mut shard_text = serde_json::to_string_pretty(&shard).unwrap();
    shard_text.push('\n');
    fs::write(dir.join(SHARD), shard_text.as_bytes()).unwrap();

    let files: Vec<(String, Vec<u8>)> = vec![
        (format!("{EXE}.asc"), exe_bytes.clone()),
        (format!("{IMAGE}.asc"), image_bytes.clone()),
        (format!("{SHARD}.asc"), shard_text.into_bytes()),
        (format!("{EXE}.sha256.asc"), exe_sidecar.as_bytes().to_vec()),
        (
            format!("{IMAGE}.sha256.asc"),
            image_sidecar.as_bytes().to_vec(),
        ),
    ];
    for (asc_name, data) in files {
        fs::write(dir.join(asc_name), sign(&key, &data)).unwrap();
    }
    public
}

fn run_release(dir: &Path, trust: &[PathBuf]) -> Report {
    factory_checks::run(dir.to_str().unwrap(), false, trust)
        .expect("the release target is readable")
}

fn check<'a>(report: &'a Report, id: &str) -> &'a tebako_conformance::report::CheckOutcome {
    report
        .checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check row for {id}"))
}

#[test]
fn self_proof_real_runtime_release_index_is_green() {
    let map = ClauseMap::embedded().unwrap();
    let path = fixture("tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64.manifest.json");
    let report = factory_checks::run(path.to_str().unwrap(), false, &[]).unwrap();
    assert!(report.is_green(), "{}", report.text());
    assert_eq!(report.target.kind, "factory-index");
    assert_eq!(
        report.summary.total,
        map.tests_for(&["factory-index"]).len()
    );
    assert_eq!(report.summary.total, 3);
    for c in &report.checks {
        assert_eq!(c.status, "pass", "{}: {}", c.id, c.detail);
    }
    // The captured index is a real tamatebako runtime factory shard.
    let raw: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(raw["contract_version"], 2);
    assert_eq!(raw["mount_root"], "/__tfs__");
}

#[test]
fn self_proof_signed_local_release_mirror_is_green() {
    let map = ClauseMap::embedded().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let public = build_release(dir.path());
    let report = run_release(dir.path(), std::slice::from_ref(&public));
    assert!(report.is_green(), "{}", report.text());
    assert_eq!(report.target.kind, "factory-release");
    assert_eq!(
        report.summary.total,
        map.tests_for(&["factory-index", "factory-release"]).len()
    );
    assert_eq!(report.summary.total, 8);
    let arms = check(&report, "FAC-09-5B-ARMS-VERIFY");
    assert_eq!(arms.status, "pass");
    assert!(arms.detail.contains("verified"), "{}", arms.detail);
}

#[test]
fn a_tampered_sidecar_is_a_sidecar_violation() {
    let dir = tempfile::tempdir().unwrap();
    let public = build_release(dir.path());
    fs::write(
        dir.path().join(format!("{IMAGE}.sha256")),
        format!("{}  {IMAGE}\n", "0".repeat(64)),
    )
    .unwrap();
    let report = run_release(dir.path(), std::slice::from_ref(&public));
    assert!(!report.is_green(), "{}", report.text());
    let sidecar = check(&report, "FAC-13-2A-SIDECARS");
    assert_eq!(sidecar.status, "fail");
    assert!(sidecar.detail.contains("pins"), "{}", sidecar.detail);
}

#[test]
fn a_missing_served_asc_is_a_signature_coverage_violation() {
    let dir = tempfile::tempdir().unwrap();
    let public = build_release(dir.path());
    fs::remove_file(dir.path().join(format!("{EXE}.sha256.asc"))).unwrap();
    let report = run_release(dir.path(), std::slice::from_ref(&public));
    assert!(!report.is_green(), "{}", report.text());
    let coverage = check(&report, "FAC-09-5-EVERY-SERVED-NAME-SIGNED");
    assert_eq!(coverage.status, "fail");
    assert!(
        coverage.detail.contains(&format!("{EXE}.sha256.asc")),
        "{}",
        coverage.detail
    );
}

#[test]
fn a_monolith_asset_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let public = build_release(dir.path());
    fs::write(dir.path().join("manifest.json"), "[]\n").unwrap();
    fs::write(dir.path().join("SHA256SUMS"), "").unwrap();
    let report = run_release(dir.path(), std::slice::from_ref(&public));
    assert!(!report.is_green());
    let monolith = check(&report, "FAC-13-2A-NO-MONOLITH");
    assert_eq!(monolith.status, "fail");
    assert!(monolith.detail.contains("manifest.json"));
    assert!(monolith.detail.contains("SHA256SUMS"));
}

#[test]
fn a_declared_arm_over_wrong_bytes_fails_seventy_one() {
    let dir = tempfile::tempdir().unwrap();
    let public = build_release(dir.path());
    let secret = fs::read(fixture("keys/test-signing.key.asc")).unwrap();
    let key = press_key_from_secret_bytes(&secret).unwrap();
    fs::write(
        dir.path().join(format!("{EXE}.asc")),
        sign(&key, b"the wrong bytes"),
    )
    .unwrap();
    let report = run_release(dir.path(), std::slice::from_ref(&public));
    assert!(!report.is_green(), "{}", report.text());
    let arms = check(&report, "FAC-09-5B-ARMS-VERIFY");
    assert_eq!(arms.status, "fail");
    assert_eq!(arms.exit_code, Some(71));
    assert!(arms.observed.contains("71"), "{}", arms.observed);
    assert!(
        arms.detail.contains("DeclaredArmInvalid"),
        "{}",
        arms.detail
    );
}

#[test]
fn an_untrusted_signer_fails_seventy_two() {
    let dir = tempfile::tempdir().unwrap();
    let _public = build_release(dir.path());
    // No --trust-key: the embedded tamatebako roots do not hold the test key.
    let report = run_release(dir.path(), &[]);
    assert!(!report.is_green(), "{}", report.text());
    let arms = check(&report, "FAC-09-5B-ARMS-VERIFY");
    assert_eq!(arms.status, "fail");
    assert_eq!(arms.exit_code, Some(72));
    assert!(arms.detail.contains("UntrustedSigner"), "{}", arms.detail);
}

#[test]
fn an_index_missing_the_contract_era_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut shard: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture(
            "tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64.manifest.json",
        ))
        .unwrap(),
    )
    .unwrap();
    shard.as_object_mut().unwrap().remove("contract_era");
    let path = dir.path().join(format!("{EXE}.manifest.json"));
    fs::write(&path, serde_json::to_string_pretty(&shard).unwrap()).unwrap();
    let report = factory_checks::run(path.to_str().unwrap(), false, &[]).unwrap();
    assert!(!report.is_green(), "{}", report.text());
    let contract = check(&report, "FAC-18-C2-CONTRACT");
    assert_eq!(contract.status, "fail");
    assert!(
        contract.detail.contains("contract_era"),
        "{}",
        contract.detail
    );
}

#[test]
fn a_malformed_index_is_a_red_report_not_an_operational_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.manifest.json");
    fs::write(&path, "{ not json").unwrap();
    let report = factory_checks::run(path.to_str().unwrap(), false, &[]).unwrap();
    assert!(!report.is_green());
    for c in &report.checks {
        assert_eq!(c.status, "fail", "{}: {}", c.id, c.detail);
    }
    let shape = check(&report, "FAC-13-2A-SHARD-SHAPE");
    assert!(shape.detail.contains("not valid JSON"), "{}", shape.detail);
}

#[test]
fn an_index_array_is_accepted_as_a_release_index() {
    let dir = tempfile::tempdir().unwrap();
    let shard: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture(
            "tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64.manifest.json",
        ))
        .unwrap(),
    )
    .unwrap();
    let path = dir.path().join("manifest.json");
    fs::write(
        &path,
        serde_json::to_string_pretty(&serde_json::Value::Array(vec![shard])).unwrap(),
    )
    .unwrap();
    let report = factory_checks::run(path.to_str().unwrap(), false, &[]).unwrap();
    assert!(report.is_green(), "{}", report.text());
    assert_eq!(report.summary.total, 3);
}
