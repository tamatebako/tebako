//! `tebako compliance bundle` / `tebako compliance verify` integration
//! tests (spec 45): real zip-backend payload images, a local advisory
//! ledger snapshot, no network — bundle → verify, tamper detection,
//! signature arms (classical + PQC), mechanical VEX derivation and the
//! deterministic archive round-trip.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use tebako_cli::bundle::ArchiveFormat;
use tebako_cli::compliance::{self, BundleRequest};
use tebako_json::Value;

static ENV_LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-compliance-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest_yaml(name: &str, version: &str, kind: &str, requires: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: {kind}\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 2.8.85}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \"~> 4.0.0\", implementation: mri, abi: \"arm64-darwin-24\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n{requires}",
        "0".repeat(64),
        "0".repeat(64)
    )
}

const REQUIRES_RUBY: &str =
    "requires:\n  - kind: language\n    engine: ruby\n    constraint: \"~> 4.0.0\"\n";

/// A zip image carrying the manifest and, per entry in `files`, extra
/// in-image files (parent dirs get explicit entries — the tfs zip
/// backend's read_dir requires them).
fn zip_image(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let mut dirs = std::collections::BTreeSet::new();
    for (path, _) in files {
        for (i, c) in path.char_indices() {
            if c == '/' {
                dirs.insert(path[..=i].to_string());
            }
        }
    }
    for dir in dirs {
        writer.add_directory(dir, options).unwrap();
    }
    for (path, content) in files {
        writer.start_file(*path, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn fixture_image(dir: &Path) -> PathBuf {
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
            ("bin/probe", b"#!/bin/sh\n"),
        ]),
    )
    .unwrap();
    image
}

fn closure_text() -> String {
    let mut rows = String::from("# the feedstock closure — <gem>-<version> <sha256>\n");
    for (gem, sha) in [
        ("rack-3.1.0", "11"),
        ("addressable-2.10.0", "22"),
        ("nokogiri-1.18.9-arm64-darwin", "33"),
    ] {
        rows.push_str(&format!("{gem} {}\n", &sha.repeat(33)[..64]));
    }
    rows
}

fn advisory_ledger() -> String {
    r#"schema_version: 1
entries:
  - id: CVE-2026-0001
    aliases:
      - GHSA-aaaa-bbbb-cccc
    component: rack
    pin: "3.1.0"
    severity: high
    status: open
    fixed_in: "3.1.1"
    remediation: bump rack to 3.1.1 or later
    summary: example affected advisory
    references:
      - https://example.invalid/advisory/one
  - id: CVE-2026-0002
    component: addressable
    pin: "2.10.0"
    severity: medium
    status: not-applicable
    remediation: "no action: not applicable — vulnerable code path is unreachable"
    evidence: vulnerable code path is unreachable from the payload entrypoint
  - id: CVE-2026-0003
    component: nokogiri
    pin: "1.18.9"
    severity: low
    status: under-investigation
    remediation: "triage pending: assess reachability of the parser path"
"#
    .to_string()
}

/// A kind:runtime manifest (the env image's shape — spec 03 §2.2).
fn runtime_manifest_yaml() -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-ruby\n  version: \"0.0.7\"\n  producer: {{tool: tebako-runtime-ruby, tool_version: \"0.0.7\"}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides:\n    engine: ruby\n    version: \"4.0.9\"\n    abi_line: \"4.0\"\n    platform: aarch64-macos\n  built_from:\n    src_sha256: \"{}\"\n    patch_set: test-chain\n  capabilities: {{exec: true, read: true, runtime: true}}\n",
        "0".repeat(64),
        "0".repeat(64),
        "c".repeat(64)
    )
}

fn capture_fixture() -> String {
    format!(
        "{{\n  \"capture_schema\": 1,\n  \"tool\": \"sbom-cargo\",\n  \"tool_version\": \"2.8.85\",\n  \"package\": \"tebako-driver\",\n  \"target\": \"aarch64-testos\",\n  \"root\": \"pkg:cargo/tebako-driver@2.8.85\",\n  \"components\": [\n    {{\"name\": \"tebako-driver\", \"version\": \"2.8.85\", \"purl\": \"pkg:cargo/tebako-driver@2.8.85\", \"sha256\": null, \"license\": \"BSD-3-Clause\", \"source\": \"workspace\"}},\n    {{\"name\": \"dep\", \"version\": \"1.0.0\", \"purl\": \"pkg:cargo/dep@1.0.0\", \"sha256\": \"{}\", \"license\": \"MIT\", \"source\": \"registry\"}}\n  ],\n  \"edges\": [\n    {{\"ref\": \"pkg:cargo/tebako-driver@2.8.85\", \"depends_on\": [\"pkg:cargo/dep@1.0.0\"]}},\n    {{\"ref\": \"pkg:cargo/dep@1.0.0\", \"depends_on\": []}}\n  ]\n}}\n",
        "a".repeat(64)
    )
}

fn payload_request(image: &Path, closure: &Path, advisories: &Path, out: &Path) -> BundleRequest {
    BundleRequest {
        payload: Some(image.to_string_lossy().into_owned()),
        closure: Some(closure.to_path_buf()),
        advisories: Some(advisories.to_path_buf()),
        out: out.to_path_buf(),
        ..Default::default()
    }
}

fn write_fixture(dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let image = fixture_image(dir);
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let advisories = dir.join("advisory-ledger.yaml");
    fs::write(&advisories, advisory_ledger()).unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    (image, closure, advisories, home)
}

fn string_field(v: &Value, key: &str) -> String {
    v.find(key)
        .and_then(Value::as_string)
        .unwrap_or_else(|| panic!("missing string field {key}: {v:?}"))
}

fn read_json(path: &Path) -> Value {
    tebako_json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

trait Tables {
    fn tables(&self) -> Vec<&Value>;
}

impl Tables for Value {
    fn tables(&self) -> Vec<&Value> {
        match self {
            Value::Array(items) => items.iter().collect(),
            _ => Vec::new(),
        }
    }
}

/// Refresh the evidence digest/size in compliance.json for one rewritten
/// evidence file (keeps the manifest honest so the content-level check is
/// the one under test).
fn rewrite_evidence_digest(bundle: &Path, rel: &str) {
    let manifest_path = bundle.join("compliance.json");
    let mut manifest = read_json(&manifest_path);
    let bytes = fs::read(bundle.join(rel)).unwrap();
    let sha = tebako_resolve::sha256_hex(&bytes);
    let evidence = match &mut manifest {
        Value::Object(members) => members
            .iter_mut()
            .find(|(k, _)| k == "evidence")
            .map(|(_, v)| v)
            .unwrap(),
        _ => unreachable!(),
    };
    if let Value::Array(items) = evidence {
        for item in items {
            if let Value::Object(members) = item {
                let is_target = members
                    .iter()
                    .find(|(k, _)| k == "path")
                    .and_then(|(_, v)| v.as_string())
                    .as_deref()
                    == Some(rel);
                if is_target {
                    for (key, value) in members.iter_mut() {
                        if key == "sha256" {
                            *value = Value::String(sha.clone());
                        }
                        if key == "size" {
                            *value = Value::Number(bytes.len().to_string());
                        }
                    }
                }
            }
        }
    }
    fs::write(
        &manifest_path,
        format!("{}\n", tebako_json::to_string(&manifest)),
    )
    .unwrap();
}

#[test]
fn bundle_from_fixture_payload_and_advisories_verifies_offline() {
    let dir = scratch("bundle");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let out = dir.join("bundle-out");
    let outcome = compliance::bundle(&payload_request(&image, &closure, &advisories, &out), &home)
        .expect("bundle");
    assert!(!outcome.signed);
    assert!(outcome.keyid.is_none());
    assert_eq!(outcome.subjects.len(), 1);
    assert_eq!(outcome.subjects[0].role, "payload");
    assert_eq!(outcome.subjects[0].name, "probe");
    assert_eq!(outcome.subjects[0].version, "1.0.0");
    let image_sha = tebako_resolve::sha256_hex(&fs::read(&image).unwrap());
    assert_eq!(outcome.subjects[0].sha256, image_sha);
    assert_eq!(outcome.vex_statements, 3);

    for rel in [
        "compliance.json",
        "sbom.cdx.json",
        "provenance.intoto.json",
        "vex.json",
        "csaf.json",
        "advisories/advisory-ledger.yaml",
        "README.txt",
        "signatures/probe-1.0.0.tfs.sha256",
    ] {
        assert!(out.join(rel).is_file(), "missing bundle file {rel}");
    }
    assert!(!out.join("reproducibility.json").exists());
    assert!(!out.join("signatures/probe-1.0.0.tfs.sha256.asc").exists());

    // -- compliance.json: unsigned is recorded, never pretended
    let manifest = read_json(&out.join("compliance.json"));
    assert_eq!(
        manifest.find("compliance_bundle_schema").unwrap().as_u64(),
        Some(1)
    );
    assert_eq!(manifest.find("signed").unwrap(), &Value::Bool(false));
    assert_eq!(manifest.find("signer").unwrap(), &Value::Null);
    assert!(string_field(&manifest, "unsigned_note").contains("UNSIGNED"));
    assert_eq!(string_field(&manifest, "provenance_source"), "synthesized");
    let repro = manifest.find("reproducibility").unwrap();
    assert_eq!(repro.find("included").unwrap(), &Value::Bool(false));
    let summary = manifest.find("vex_summary").unwrap();
    assert_eq!(summary.find("statements").unwrap().as_u64(), Some(3));
    assert_eq!(summary.find("affected").unwrap().as_u64(), Some(1));
    assert_eq!(summary.find("not_affected").unwrap().as_u64(), Some(1));
    assert_eq!(
        summary.find("under_investigation").unwrap().as_u64(),
        Some(1)
    );
    let subject = &manifest.find("subjects").unwrap().tables()[0];
    assert_eq!(string_field(subject, "sha256"), image_sha);
    assert_eq!(string_field(subject, "sbom"), "sbom.cdx.json");
    assert_eq!(
        string_field(subject, "sidecar"),
        "signatures/probe-1.0.0.tfs.sha256"
    );
    // every evidence entry's digest matches the file
    for evidence in manifest.find("evidence").unwrap().tables() {
        let path = string_field(evidence, "path");
        let bytes = fs::read(out.join(&path)).unwrap();
        assert_eq!(
            string_field(evidence, "sha256"),
            tebako_resolve::sha256_hex(&bytes)
        );
        assert_eq!(
            evidence.find("size").unwrap().as_u64(),
            Some(bytes.len() as u64)
        );
    }
    let readme = fs::read_to_string(out.join("README.txt")).unwrap();
    assert!(readme.contains("tebako compliance verify"));
    assert!(readme.contains("UNSIGNED"));

    // -- the VEX is structurally valid and mechanically derived
    let sbom = read_json(&out.join("sbom.cdx.json"));
    let component_purls: Vec<String> = sbom
        .find("components")
        .unwrap()
        .tables()
        .iter()
        .map(|c| string_field(c, "purl"))
        .collect();
    let vex = read_json(&out.join("vex.json"));
    assert_eq!(
        string_field(&vex, "@context"),
        "https://openvex.dev/ns/v0.2.0"
    );
    assert_eq!(vex.find("version").unwrap().as_u64(), Some(1));
    let statements = vex.find("statements").unwrap().tables();
    assert_eq!(statements.len(), 3);
    let by_vuln = |id: &str| -> &Value {
        statements
            .iter()
            .find(|st| {
                st.find("vulnerability")
                    .map(|v| string_field(v, "name"))
                    .as_deref()
                    == Some(id)
            })
            .unwrap_or_else(|| panic!("no VEX statement for {id}"))
    };
    for statement in &statements {
        let purl = string_field(statement.find("products").unwrap().tables()[0], "@id");
        assert!(
            component_purls.contains(&purl),
            "VEX product {purl} is not an SBOM component"
        );
    }
    let affected = by_vuln("CVE-2026-0001");
    assert_eq!(string_field(affected, "status"), "affected");
    assert_eq!(
        string_field(affected.find("products").unwrap().tables()[0], "@id"),
        "pkg:gem/rack@3.1.0"
    );
    assert!(string_field(affected, "action_statement").contains("3.1.1"));
    let not_affected = by_vuln("CVE-2026-0002");
    assert_eq!(string_field(not_affected, "status"), "not_affected");
    assert_eq!(
        string_field(not_affected, "justification"),
        "vulnerable_code_not_in_execute_path"
    );
    assert!(string_field(not_affected, "impact_statement")
        .contains("unreachable from the payload entrypoint"));
    assert_eq!(
        string_field(not_affected.find("products").unwrap().tables()[0], "@id"),
        "pkg:gem/addressable@2.10.0"
    );
    let under = by_vuln("CVE-2026-0003");
    assert_eq!(string_field(under, "status"), "under_investigation");
    assert!(!string_field(under, "impact_statement").is_empty());
    assert!(under.find("justification").is_none());

    // -- verify: strictly offline (no network config, no fetch)
    let report = compliance::verify(&out, &home).expect("verify");
    assert!(!report.signed);
    assert_eq!(report.evidence_files, 7); // README, provenance, advisories, vex, csaf, sbom, cbom
    assert_eq!(report.subjects, 1);
    assert_eq!(report.sidecars, 1);
    assert_eq!(report.vex_statements, 3);
    assert_eq!(report.affected, 1);
    assert_eq!(report.not_affected, 1);
    assert_eq!(report.under_investigation, 1);
    assert_eq!(report.provenance_source, "synthesized");
    assert_eq!(report.advisories, 3);
    assert_eq!(report.signatures_verified, 0);
    assert!(report.components >= 4);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn archive_round_trip_is_deterministic_and_verifies() {
    let dir = scratch("archive");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let out = dir.join("bundle-out");
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    let mut req = payload_request(&image, &closure, &advisories, &out);
    req.archive = Some(ArchiveFormat::TarGz);
    let first = compliance::bundle(&req, &home).unwrap();
    let archive = first.archive.clone().expect("archive path");
    assert_eq!(archive, PathBuf::from(format!("{}.tar.gz", out.display())));
    let first_bytes = fs::read(&archive).unwrap();
    let report = compliance::verify(&archive, &home).expect("verify archive");
    assert_eq!(report.vex_statements, 3);
    // rebuild at the same path under the same pinned epoch: byte-identical
    fs::remove_dir_all(&out).unwrap();
    fs::remove_file(&archive).unwrap();
    let second = compliance::bundle(&req, &home).unwrap();
    let second_bytes = fs::read(second.archive.as_ref().unwrap()).unwrap();
    std::env::remove_var("SOURCE_DATE_EPOCH");
    assert_eq!(first_bytes, second_bytes, "archive must be deterministic");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tampered_evidence_fails_named() {
    let dir = scratch("tamper");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let out = dir.join("bundle-out");
    compliance::bundle(&payload_request(&image, &closure, &advisories, &out), &home).unwrap();
    // tamper an evidence file
    let sbom_path = out.join("sbom.cdx.json");
    let mut text = fs::read_to_string(&sbom_path).unwrap();
    text.push('\n');
    fs::write(&sbom_path, text).unwrap();
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("sbom.cdx.json"), "{error:?}");
    assert!(error.message.contains("digest mismatch"), "{error:?}");
    // a missing evidence file is named too
    fs::remove_file(out.join("README.txt")).unwrap();
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("README.txt"), "{error:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vex_is_checked_against_the_sbom_and_the_mechanical_derivation() {
    let dir = scratch("vex-check");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let make = |tag: &str| {
        let out = dir.join(tag);
        compliance::bundle(&payload_request(&image, &closure, &advisories, &out), &home).unwrap();
        out
    };

    // 1. a VEX statement referencing a component not in the SBOM fails named
    let out = make("unknown-component");
    let vex_path = out.join("vex.json");
    let replaced = fs::read_to_string(&vex_path)
        .unwrap()
        .replace("pkg:gem/rack@3.1.0", "pkg:gem/ghost@9.9.9");
    fs::write(&vex_path, replaced).unwrap();
    rewrite_evidence_digest(&out, "vex.json");
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error
            .message
            .contains("references component 'pkg:gem/ghost@9.9.9' not present in the SBOM"),
        "{error:?}"
    );

    // 2. a valid-looking but non-mechanical justification fails against
    //    the advisory-ledger derivation
    let out = make("non-mechanical");
    let vex_path = out.join("vex.json");
    let replaced = fs::read_to_string(&vex_path).unwrap().replace(
        "\"justification\": \"vulnerable_code_not_in_execute_path\"",
        "\"justification\": \"component_not_present\"",
    );
    fs::write(&vex_path, replaced).unwrap();
    rewrite_evidence_digest(&out, "vex.json");
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error
            .message
            .contains("do not match the mechanical derivation"),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn signed_bundle_verifies_both_arms_and_fails_closed_on_tamper_or_untrust() {
    let dir = scratch("signed");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let key = tebako_signer::press_local_key(&home).unwrap();
    let key_file = home.join("keys/press-local.key");
    let out = dir.join("signed-out");
    let mut req = payload_request(&image, &closure, &advisories, &out);
    req.key_file = Some(key_file);
    let outcome = compliance::bundle(&req, &home).unwrap();
    assert!(outcome.signed);
    assert_eq!(outcome.keyid.as_deref(), Some(key.keyid_hex().as_str()));

    let manifest = read_json(&out.join("compliance.json"));
    assert_eq!(manifest.find("signed").unwrap(), &Value::Bool(true));
    let signer = manifest.find("signer").unwrap();
    assert_eq!(string_field(signer, "keyid"), key.keyid_hex());
    let arms = manifest
        .find("signatures")
        .unwrap()
        .find("arms")
        .unwrap()
        .tables();
    assert!(!arms.is_empty());
    for arm in &arms {
        let path = string_field(arm, "path");
        assert!(out.join(&path).is_file(), "missing arm {path}");
        assert_eq!(string_field(arm, "keyid"), key.keyid_hex());
    }
    assert!(out.join("signatures/compliance.json.asc").is_file());
    assert!(out.join("signatures/sbom.cdx.json.asc").is_file());
    assert!(out.join("signatures/probe-1.0.0.tfs.sha256.asc").is_file());
    let arm_count = arms.len();
    let report = compliance::verify(&out, &home).expect("verify signed");
    assert!(report.signed);
    assert_eq!(report.signatures_verified, arm_count);

    // verifying against a keyring without the signer fails closed (71)
    let other_home = dir.join("other-home");
    fs::create_dir_all(&other_home).unwrap();
    let error = compliance::verify(&out, &other_home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(error.message.contains("untrusted"), "{error:?}");

    // a rewritten signature fails closed (71)
    let arm_path = out.join("signatures/sbom.cdx.json.asc");
    let armored = fs::read_to_string(&arm_path).unwrap();
    let mut lines: Vec<String> = armored.lines().map(str::to_string).collect();
    // find the first base64 body line (after the armor header + blank line)
    let body_index = lines
        .iter()
        .position(|line| line.starts_with("iQ") || line.starts_with("wy") || line.starts_with("lQ"))
        .unwrap_or(3);
    let original = lines[body_index].clone();
    let mut bytes = original.into_bytes();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    lines[body_index] = String::from_utf8(bytes).unwrap();
    fs::write(&arm_path, lines.join("\n") + "\n").unwrap();
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(
        error.message.contains("invalid") || error.message.contains("cannot be checked"),
        "{error:?}"
    );

    // complete evidence with a deleted arm fails closed (71)
    let out2 = dir.join("missing-arm");
    let mut req2 = payload_request(&image, &closure, &advisories, &out2);
    req2.key_file = Some(home.join("keys/press-local.key"));
    compliance::bundle(&req2, &home).unwrap();
    fs::remove_file(out2.join("signatures/provenance.intoto.json.asc")).unwrap();
    let error = compliance::verify(&out2, &home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(error.message.contains("missing"), "{error:?}");

    // an unsigned bundle claiming signed: true fails closed (71)
    let out3 = dir.join("claim-only");
    compliance::bundle(
        &payload_request(&image, &closure, &advisories, &out3),
        &home,
    )
    .unwrap();
    let manifest_path = out3.join("compliance.json");
    let text = fs::read_to_string(&manifest_path)
        .unwrap()
        .replace("\"signed\": false", "\"signed\": true");
    fs::write(&manifest_path, text).unwrap();
    let error = compliance::verify(&out3, &home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(error.message.contains("signed: true"), "{error:?}");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn dual_mode_key_emits_and_verifies_the_pqc_arm() {
    let dir = scratch("dual");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let dual =
        tebako_signer::pqc::generate_dual_mode_key("tebako compliance test <dual@tebako.invalid>")
            .expect("mint dual-mode key");
    let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
    fs::create_dir_all(home.join("keys")).unwrap();
    fs::write(home.join("keys/ci-signing.key"), &instrument).unwrap();
    let keyid = tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
    );
    let out = dir.join("pqc-out");
    let mut req = payload_request(&image, &closure, &advisories, &out);
    req.keyid = Some(keyid.clone());
    let outcome = compliance::bundle(&req, &home).unwrap();
    assert!(outcome.signed);
    assert_eq!(outcome.keyid.as_deref(), Some(keyid.as_str()));
    assert!(outcome.pqc_keyid.is_some(), "pqc arm must be emitted");
    assert!(out.join("signatures/compliance.json.asc").is_file());
    assert!(out.join("signatures/compliance.json.pqc.asc").is_file());
    assert!(out.join("signatures/vex.json.pqc.asc").is_file());
    let report = compliance::verify(&out, &home).expect("verify dual-mode bundle");
    assert!(report.signed);
    let arms = read_json(&out.join("compliance.json"))
        .find("signatures")
        .unwrap()
        .find("arms")
        .unwrap()
        .tables()
        .len();
    assert_eq!(report.signatures_verified, arms);
    // Remove the PQC arm for one evidence file: the signed-with-PQC claim
    // fails closed.
    fs::remove_file(out.join("signatures/vex.json.pqc.asc")).unwrap();
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(
        error.message.contains("missing") || error.message.contains("PQC"),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn optional_reproducibility_and_supplied_provenance_are_linked() {
    let dir = scratch("optional");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let repro = dir.join("reproducibility.json");
    fs::write(
        &repro,
        "{\"reproducibility_schema\": 1, \"verdict\": \"reproduced\"}\n",
    )
    .unwrap();
    let image_sha = tebako_resolve::sha256_hex(&fs::read(&image).unwrap());
    let provenance = dir.join("supplied.intoto.json");
    fs::write(
        &provenance,
        format!(
            "{{\"_type\":\"https://in-toto.io/Statement/v1\",\"subject\":[{{\"name\":\"probe-1.0.0.tfs\",\"digest\":{{\"sha256\":\"{image_sha}\"}}}}],\"predicateType\":\"https://slsa.dev/provenance/v1.1\",\"predicate\":{{\"buildDefinition\":{{\"buildType\":\"https://tebako.org/attestations/publish/v1\",\"externalParameters\":{{}}}},\"runDetails\":{{\"builder\":{{\"id\":\"ci\"}}}}}}}}"
        ),
    )
    .unwrap();
    let out = dir.join("bundle-out");
    let mut req = payload_request(&image, &closure, &advisories, &out);
    req.reproducibility = Some(repro.clone());
    req.provenance = Some(provenance);
    req.tag = Some("v1.0.0".to_string());
    compliance::bundle(&req, &home).unwrap();
    let manifest = read_json(&out.join("compliance.json"));
    assert_eq!(string_field(&manifest, "provenance_source"), "supplied");
    assert_eq!(string_field(&manifest, "tag"), "v1.0.0");
    let repro_ref = manifest.find("reproducibility").unwrap();
    assert_eq!(repro_ref.find("included").unwrap(), &Value::Bool(true));
    assert_eq!(
        string_field(repro_ref, "sha256"),
        tebako_resolve::sha256_hex(&fs::read(&repro).unwrap())
    );
    assert_eq!(
        fs::read(out.join("reproducibility.json")).unwrap(),
        fs::read(&repro).unwrap()
    );
    // the supplied statement is copied verbatim
    assert_eq!(
        fs::read(out.join("provenance.intoto.json")).unwrap(),
        fs::read(dir.join("supplied.intoto.json")).unwrap()
    );
    let report = compliance::verify(&out, &home).expect("verify with optional inputs");
    assert_eq!(report.provenance_source, "supplied");
    assert!(report.evidence_files == 8);

    // a supplied provenance that does not cover the subject is refused
    let bad = dir.join("bad.intoto.json");
    fs::write(
        &bad,
        "{\"_type\":\"https://in-toto.io/Statement/v1\",\"subject\":[{\"name\":\"other.tfs\",\"digest\":{\"sha256\":\"0000000000000000000000000000000000000000000000000000000000000000\"}}],\"predicateType\":\"https://slsa.dev/provenance/v1.1\",\"predicate\":{\"buildDefinition\":{\"buildType\":\"https://tebako.org/attestations/publish/v1\",\"externalParameters\":{}},\"runDetails\":{\"builder\":{\"id\":\"ci\"}}}}",
    )
    .unwrap();
    let mut req = payload_request(&image, &closure, &advisories, &dir.join("bad-out"));
    req.provenance = Some(bad);
    let error = compliance::bundle(&req, &home).unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(
        error.message.contains("does not cover subject"),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn runtime_image_and_exe_subjects_bundle_and_verify_with_empty_vex() {
    let dir = scratch("runtime-subjects");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    // -- runtime env image subject, no advisories: a valid, clearly-empty VEX
    let image = dir.join("tebako-runtime-0.0.7-ruby-4.0.9-macos-arm64.tfs");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", runtime_manifest_yaml().as_bytes()),
            (
                "lib/ruby/gems/4.0.0/specifications/rake-13.3.1.gemspec",
                b"Gem::Specification.new do |s|\n  s.name = \"rake\".freeze\n  s.version = \"13.3.1\".freeze\n  s.licenses = [\"MIT\".freeze]\nend\n",
            ),
        ]),
    )
    .unwrap();
    let out = dir.join("runtime-image-bundle");
    let outcome = compliance::bundle(
        &BundleRequest {
            runtime_image: Some(image.clone()),
            out: out.clone(),
            ..Default::default()
        },
        &home,
    )
    .expect("runtime image bundle");
    assert_eq!(outcome.subjects.len(), 1);
    assert_eq!(outcome.subjects[0].role, "runtime-image");
    assert_eq!(outcome.subjects[0].name, "tebako-runtime-ruby");
    assert_eq!(outcome.vex_statements, 0);
    let manifest = read_json(&out.join("compliance.json"));
    let evidence_entries = manifest.find("evidence").unwrap().tables();
    let advisories = evidence_entries
        .iter()
        .find(|e| string_field(e, "role") == "advisories")
        .unwrap();
    assert_eq!(string_field(advisories, "source"), "empty");
    let vex = read_json(&out.join("vex.json"));
    assert_eq!(
        string_field(&vex, "@context"),
        "https://openvex.dev/ns/v0.2.0"
    );
    assert!(vex.find("statements").unwrap().tables().is_empty());
    let summary = manifest.find("vex_summary").unwrap();
    assert_eq!(summary.find("statements").unwrap().as_u64(), Some(0));
    assert_eq!(summary.find("affected").unwrap().as_u64(), Some(0));
    let report = compliance::verify(&out, &home).expect("verify runtime image bundle");
    assert_eq!(report.vex_statements, 0);
    assert_eq!(report.advisories, 0);
    assert_eq!(report.subjects, 1);

    // -- runtime exe subject (build-time crate capture)
    let exe = dir.join("tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64");
    fs::write(&exe, b"fake exe bytes\n").unwrap();
    let crates = dir.join("crate-inventory.json");
    fs::write(&crates, capture_fixture()).unwrap();
    let out_exe = dir.join("runtime-exe-bundle");
    let outcome = compliance::bundle(
        &BundleRequest {
            runtime_exe: Some(exe),
            crates: Some(crates),
            exe_version: Some("0.17.15".to_string()),
            exe_engine: Some("ruby".to_string()),
            exe_engine_version: Some("4.0.9".to_string()),
            triplet: Some("macos-arm64".to_string()),
            out: out_exe.clone(),
            ..Default::default()
        },
        &home,
    )
    .expect("runtime exe bundle");
    assert_eq!(outcome.subjects.len(), 1);
    assert_eq!(outcome.subjects[0].role, "runtime-exe");
    assert_eq!(outcome.subjects[0].version, "0.17.15");
    let report = compliance::verify(&out_exe, &home).expect("verify runtime exe bundle");
    assert_eq!(report.subjects, 1);
    assert_eq!(report.vex_statements, 0);
    assert!(report.components >= 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn usage_errors_and_refusals_are_named() {
    let dir = scratch("usage");
    let (image, closure, advisories, home) = write_fixture(&dir);
    // no subject
    let error = compliance::bundle(
        &BundleRequest {
            out: dir.join("empty-out"),
            ..Default::default()
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("--payload"), "{error:?}");
    // occupied output
    let out = dir.join("occupied");
    fs::create_dir_all(&out).unwrap();
    let error = compliance::bundle(&payload_request(&image, &closure, &advisories, &out), &home)
        .unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("already exists"), "{error:?}");
    // zip archive unsupported
    let mut req = payload_request(&image, &closure, &advisories, &dir.join("zip-out"));
    req.archive = Some(ArchiveFormat::Zip);
    let error = compliance::bundle(&req, &home).unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("tar.gz"), "{error:?}");
    // pqc key without classical key
    let mut req = payload_request(&image, &closure, &advisories, &dir.join("pqc-out"));
    req.pqc_keyid = Some("0123456789abcdef".to_string());
    let error = compliance::bundle(&req, &home).unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("--key"), "{error:?}");
    // advisory entry naming a component the SBOM does not carry
    let bad = dir.join("bad-advisories.yaml");
    fs::write(
        &bad,
        "schema_version: 1\nentries:\n  - id: CVE-2026-9999\n    component: ghost\n    pin: \"1.0.0\"\n    severity: high\n    status: open\n    remediation: bump ghost\n",
    )
    .unwrap();
    let error = compliance::bundle(
        &payload_request(&image, &closure, &bad, &dir.join("ghost-out")),
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(
        error.message.contains("ghost") && error.message.contains("not present in the SBOM"),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_verify_runs_offline_and_exits_with_the_named_codes() {
    let dir = scratch("cli");
    let (image, closure, advisories, home) = write_fixture(&dir);
    let out = dir.join("bundle-out");
    compliance::bundle(&payload_request(&image, &closure, &advisories, &out), &home).unwrap();
    let bin = env!("CARGO_BIN_EXE_tebako");
    let run = |args: &[&str]| -> (i32, String, String) {
        let output = std::process::Command::new(bin)
            .args(args)
            .env_clear()
            .env("HOME", &dir)
            .env("TEBAKO_HOME", &home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            // a routing-broken proxy: any accidental HTTP would fail fast
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let out_str = out.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run(&["compliance", "verify", &out_str]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("compliance verify: OK"), "{stdout}");
    assert!(stdout.contains("UNSIGNED"), "{stdout}");

    // tamper → exit 83
    let sbom_path = out.join("sbom.cdx.json");
    let mut text = fs::read_to_string(&sbom_path).unwrap();
    text.push('\n');
    fs::write(&sbom_path, text).unwrap();
    let (code, stdout, _stderr) = run(&["compliance", "verify", &out_str]);
    assert_eq!(code, 83, "{stdout}");
    assert!(stdout.contains("digest mismatch"), "{stdout}");

    // signed claim without signature → exit 71
    let out2 = dir.join("claim-only");
    compliance::bundle(
        &payload_request(&image, &closure, &advisories, &out2),
        &home,
    )
    .unwrap();
    let manifest_path = out2.join("compliance.json");
    let text = fs::read_to_string(&manifest_path)
        .unwrap()
        .replace("\"signed\": false", "\"signed\": true");
    fs::write(&manifest_path, text).unwrap();
    let (code, stdout, _stderr) = run(&["compliance", "verify", &out2.to_string_lossy()]);
    assert_eq!(code, 71, "{stdout}");
    assert!(stdout.contains("signed: true"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// The release-asset lane (spec 45 §2.3 / §10): a whole release's
// published SBOMs + per-asset sidecars bundle as one compliance bundle
// — the artifact every product release attaches.
// ---------------------------------------------------------------------

/// One release `.cdx.json` SBOM document in the sbom-cargo shape the
/// product release publishes: metadata.component is the released asset
/// itself (name = the asset file name, its sha256 in hashes).
fn release_sbom(asset: &str, version: &str, tool: &str, sha: &str) -> String {
    format!(
        "{{\n  \"bomFormat\": \"CycloneDX\",\n  \"specVersion\": \"1.6\",\n  \"version\": 1,\n  \"metadata\": {{\n    \"timestamp\": \"2026-12-30T00:00:00Z\",\n    \"component\": {{\n      \"type\": \"application\",\n      \"name\": \"{asset}\",\n      \"version\": \"{version}\",\n      \"purl\": \"pkg:generic/{tool}@{version}\",\n      \"hashes\": [{{\"alg\": \"SHA-256\", \"content\": \"{sha}\"}}],\n      \"properties\": [\n        {{\"name\": \"tebako:tool\", \"value\": \"{tool}\"}},\n        {{\"name\": \"tebako:platform\", \"value\": \"macos-arm64\"}}\n      ]\n    }},\n    \"properties\": [\n      {{\"name\": \"tebako:sbom:inventory-source\", \"value\": \"cargo-resolution\"}},\n      {{\"name\": \"tebako:closure:complete\", \"value\": \"true\"}}\n    ]\n  }},\n  \"components\": [\n    {{\"type\": \"library\", \"name\": \"dep\", \"version\": \"1.0.0\", \"purl\": \"pkg:cargo/dep@1.0.0\"}}\n  ]\n}}\n"
    )
}

/// Stage a release SBOM set: (sbom file name, asset file name, digest).
fn release_assets_fixture(dir: &Path) -> PathBuf {
    let assets = dir.join("release-assets");
    fs::create_dir_all(&assets).unwrap();
    for (sbom, asset, tool, sha) in [
        (
            "link-unit-1.0.0-macos-arm64.cdx.json",
            "link-unit-1.0.0-macos-arm64.tar.gz",
            "link-unit",
            "c".repeat(64),
        ),
        (
            "tebako-1.0.0-linux-gnu-x86_64.cdx.json",
            "tebako-1.0.0-linux-gnu-x86_64",
            "tebako",
            "b".repeat(64),
        ),
        (
            "tebako-1.0.0-macos-arm64.cdx.json",
            "tebako-1.0.0-macos-arm64",
            "tebako",
            "a".repeat(64),
        ),
    ] {
        fs::write(assets.join(sbom), release_sbom(asset, "1.0.0", tool, &sha)).unwrap();
        fs::write(
            assets.join(format!("{asset}.sha256")),
            format!("{sha}  {asset}\n"),
        )
        .unwrap();
    }
    assets
}

#[test]
fn release_asset_lane_bundles_the_published_sboms_and_verifies_offline() {
    let dir = scratch("release-asset");
    let assets = release_assets_fixture(&dir);
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let out = dir.join("tebako-compliance-1.0.0");
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    let outcome = compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets.clone()),
            tag: Some("v1.0.0".to_string()),
            out: out.clone(),
            archive: Some(ArchiveFormat::TarGz),
            ..Default::default()
        },
        &home,
    )
    .expect("release-asset bundle");
    std::env::remove_var("SOURCE_DATE_EPOCH");
    assert!(!outcome.signed);
    assert_eq!(outcome.subjects.len(), 3);
    assert!(outcome.subjects.iter().all(|s| s.role == "release-asset"));
    // sorted by SBOM file name: the link-unit SBOM is primary
    assert_eq!(
        outcome.subjects[0].file,
        "link-unit-1.0.0-macos-arm64.tar.gz"
    );
    assert_eq!(outcome.subjects[0].sbom, "sbom.cdx.json");
    assert_eq!(
        outcome.subjects[0].sidecar,
        "signatures/link-unit-1.0.0-macos-arm64.tar.gz.sha256"
    );
    assert_eq!(
        outcome.subjects[1].sbom,
        "sbom.tebako-1.0.0-linux-gnu-x86_64.cdx.json"
    );
    assert_eq!(
        outcome.subjects[2].sbom,
        "sbom.tebako-1.0.0-macos-arm64.cdx.json"
    );
    // the archive name is the out directory's basename + .tar.gz — the
    // release lane names `--out tebako-compliance-<version>`
    let archive = outcome.archive.clone().expect("archive");
    assert_eq!(
        archive.file_name().unwrap().to_string_lossy(),
        "tebako-compliance-1.0.0.tar.gz"
    );
    assert_eq!(outcome.evidence_files, 9);
    assert_eq!(outcome.vex_statements, 0);

    for rel in [
        "compliance.json",
        "sbom.cdx.json",
        "sbom.tebako-1.0.0-linux-gnu-x86_64.cdx.json",
        "sbom.tebako-1.0.0-macos-arm64.cdx.json",
        "cbom.cdx.json",
        "provenance.intoto.json",
        "vex.json",
        "csaf.json",
        "advisories/advisory-ledger.yaml",
        "README.txt",
        "signatures/tebako-1.0.0-macos-arm64.sha256",
    ] {
        assert!(out.join(rel).is_file(), "missing bundle file {rel}");
    }
    // the SBOM evidence is the release's own document, copied verbatim
    assert_eq!(
        fs::read(out.join("sbom.cdx.json")).unwrap(),
        fs::read(assets.join("link-unit-1.0.0-macos-arm64.cdx.json")).unwrap()
    );
    let manifest = read_json(&out.join("compliance.json"));
    let subject = &manifest.find("subjects").unwrap().tables()[2];
    assert_eq!(string_field(subject, "role"), "release-asset");
    assert_eq!(string_field(subject, "file"), "tebako-1.0.0-macos-arm64");
    assert_eq!(string_field(subject, "sha256"), "a".repeat(64));

    let report = compliance::verify(&out, &home).expect("verify release bundle");
    assert_eq!(report.subjects, 3);
    assert_eq!(report.sidecars, 3);
    assert_eq!(report.evidence_files, 9);
    assert_eq!(report.advisories, 0);
    assert_eq!(report.provenance_source, "synthesized");
    let report = compliance::verify(&archive, &home).expect("verify release bundle archive");
    assert_eq!(report.subjects, 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_asset_lane_anchors_every_sbom_to_its_sidecar_and_tamper_fails_named() {
    let dir = scratch("release-asset-refusals");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    // a sidecar whose digest disagrees with the SBOM's is a named refusal
    let assets = release_assets_fixture(&dir.join("disagree"));
    let other = "d".repeat(64);
    fs::write(
        assets.join("tebako-1.0.0-macos-arm64.sha256"),
        format!("{other}  tebako-1.0.0-macos-arm64\n"),
    )
    .unwrap();
    let error = compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets.clone()),
            out: dir.join("disagree-out"),
            ..Default::default()
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(
        error.message.contains("tebako-1.0.0-macos-arm64"),
        "{error:?}"
    );
    assert!(error.message.contains("sidecar"), "{error:?}");

    // a missing sidecar is named by path
    fs::remove_file(assets.join("tebako-1.0.0-macos-arm64.sha256")).unwrap();
    let error = compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets.clone()),
            out: dir.join("missing-sidecar-out"),
            ..Default::default()
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(
        error.message.contains("tebako-1.0.0-macos-arm64.sha256"),
        "{error:?}"
    );

    // an empty SBOM set is a named refusal
    let empty = dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let error = compliance::bundle(
        &BundleRequest {
            release_assets: Some(empty),
            out: dir.join("empty-out"),
            ..Default::default()
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(error.message.contains("*.cdx.json"), "{error:?}");

    // tampering a bundled SBOM or sidecar fails by file name
    let assets = release_assets_fixture(&dir.join("tamper"));
    let out = dir.join("tamper-out");
    compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets),
            out: out.clone(),
            ..Default::default()
        },
        &home,
    )
    .unwrap();
    let sbom = out.join("sbom.tebako-1.0.0-macos-arm64.cdx.json");
    let mut text = fs::read_to_string(&sbom).unwrap();
    text.push('\n');
    fs::write(&sbom, text).unwrap();
    let error = compliance::verify(&out, &home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error
            .message
            .contains("sbom.tebako-1.0.0-macos-arm64.cdx.json"),
        "{error:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_asset_lane_is_exclusive_and_its_bundle_signs_both_arms() {
    let dir = scratch("release-asset-signed");
    let assets = release_assets_fixture(&dir);
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    // the lane is exclusive with the single-artifact subject flags (64)
    let error = compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets.clone()),
            payload: Some("probe-1.0.0.tfs".to_string()),
            out: dir.join("mixed-out"),
            ..Default::default()
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("exclusive"), "{error:?}");
    // payload-lane flags do not apply to the release lane (64)
    for req in [
        BundleRequest {
            release_assets: Some(assets.clone()),
            closure: Some(dir.join("closure.txt")),
            out: dir.join("closure-out"),
            ..Default::default()
        },
        BundleRequest {
            release_assets: Some(assets.clone()),
            triplet: Some("macos-arm64".to_string()),
            out: dir.join("triplet-out"),
            ..Default::default()
        },
    ] {
        let error = compliance::bundle(&req, &home).unwrap_err();
        assert_eq!(error.code, 64, "{error:?}");
    }

    // signed: every evidence file + sidecar + compliance.json carries its arm
    let _ = tebako_signer::press_local_key(&home).unwrap();
    let key_file = home.join("keys/press-local.key");
    let out = dir.join("signed-out");
    let outcome = compliance::bundle(
        &BundleRequest {
            release_assets: Some(assets),
            tag: Some("v1.0.0".to_string()),
            key_file: Some(key_file),
            out: out.clone(),
            ..Default::default()
        },
        &home,
    )
    .expect("signed release bundle");
    assert!(outcome.signed);
    assert!(out.join("signatures/compliance.json.asc").is_file());
    assert!(out.join("signatures/sbom.cdx.json.asc").is_file());
    assert!(out
        .join("signatures/sbom.tebako-1.0.0-macos-arm64.cdx.json.asc")
        .is_file());
    assert!(out
        .join("signatures/tebako-1.0.0-macos-arm64.sha256.asc")
        .is_file());
    let report = compliance::verify(&out, &home).expect("verify signed release bundle");
    assert!(report.signed);
    let arms = read_json(&out.join("compliance.json"))
        .find("signatures")
        .unwrap()
        .find("arms")
        .unwrap()
        .tables()
        .len();
    assert_eq!(report.signatures_verified, arms);
    // 9 evidence files + 3 subject sidecars + compliance.json, one
    // classical arm each (the press-local key carries no PQC subkey)
    assert_eq!(arms, 9 + 3 + 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_release_asset_lane_produces_and_verifies_the_named_archive() {
    let dir = scratch("release-asset-cli");
    let assets = release_assets_fixture(&dir);
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let bin = env!("CARGO_BIN_EXE_tebako");
    let run = |args: &[&str]| -> (i32, String, String) {
        let output = std::process::Command::new(bin)
            .args(args)
            .env_clear()
            .env("HOME", &dir)
            .env("TEBAKO_HOME", &home)
            .env("SOURCE_DATE_EPOCH", "1700000000")
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let out = dir.join("tebako-compliance-1.0.0");
    let archive = dir.join("tebako-compliance-1.0.0.tar.gz");
    let (code, stdout, stderr) = run(&[
        "compliance",
        "bundle",
        "--release-assets",
        &assets.to_string_lossy(),
        "--tag",
        "v1.0.0",
        "--out",
        &out.to_string_lossy(),
        "--archive",
        "tar.gz",
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(archive.is_file(), "archive {} missing", archive.display());
    assert!(stdout.contains("compliance bundle:"), "{stdout}");
    let (code, stdout, stderr) = run(&["compliance", "verify", &archive.to_string_lossy()]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("compliance verify: OK"), "{stdout}");
    assert!(stdout.contains("3 subject(s)"), "{stdout}");
    // the lane exclusivity is a named usage refusal on the CLI surface
    let (code, stdout, _stderr) = run(&[
        "compliance",
        "bundle",
        "--release-assets",
        &assets.to_string_lossy(),
        "--payload",
        "probe-1.0.0.tfs",
        "--out",
        &dir.join("mixed-out").to_string_lossy(),
    ]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("--release-assets"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}
