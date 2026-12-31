//! `tebako compliance cra` integration tests (spec 45 §12/§13): a signed
//! CRA technical-documentation pack built from a verified compliance
//! bundle, offline verification through the shared lane, determinism, and
//! the named failures (tampered evidence, missing section, broken
//! requirement map, tampered embedded bundle, missed Article 14 timeline,
//! forged or missing signature arms).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use tebako_cli::compliance::{self, BundleRequest};
use tebako_cli::cra::{self, CraRequest};
use tebako_json::Value;
use tebako_verify::cra::{
    CeReadiness, RequirementMap, ANNEX_I_REQUIREMENTS, ANNEX_VII_SECTIONS, CRA_PACK_MANIFEST,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Pin SOURCE_DATE_EPOCH (2027-01-15T08:00:00Z) for the whole test and
/// serialize the cra tests (the env var is process-global).
fn pinned() -> MutexGuard<'static, ()> {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("SOURCE_DATE_EPOCH", "1800000000");
    guard
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-cra-{tag}-{}-{}",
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
    component: rack
    pin: "3.1.0"
    severity: high
    status: open
    fixed_in: "3.1.1"
    remediation: bump rack to 3.1.1 or later
  - id: CVE-2026-0002
    component: addressable
    pin: "2.10.0"
    severity: medium
    status: not-applicable
    remediation: "no action: not applicable — vulnerable code path is unreachable"
    evidence: vulnerable code path is unreachable from the payload entrypoint
"#
    .to_string()
}

fn product_yaml(version: &str) -> String {
    format!(
        r#"schema_version: 1
product:
  name: tebako
  version: "{version}"
  purl: "pkg:generic/tebako@{version}"
  intended_purpose: "packaging into one self-contained executable"
  class: default
manufacturer:
  name: "Ribose Inc."
  address: "Hong Kong"
  web: "https://www.ribose.com"
  security_contact: "security@ribose.com"
support:
  end_date: "2030-12-31"
  statement: "Security updates are provided free of charge."
conformity:
  assessment: self-assessment
  procedure: "internal control (Annex VIII Part I)"
release:
  tag: "v{version}"
"#
    )
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    key_file: PathBuf,
    bundle_dir: PathBuf,
    product: PathBuf,
}

/// A signed compliance bundle (payload subject) + a product manifest.
fn fixture(tag: &str, signed_bundle: bool) -> Fixture {
    let dir = scratch(tag);
    let image = fixture_image(&dir);
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let advisories = dir.join("advisory-ledger.yaml");
    fs::write(&advisories, advisory_ledger()).unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    tebako_signer::press_local_key(&home).unwrap();
    let key_file = home.join("keys/press-local.key");
    let product = dir.join("product.yaml");
    fs::write(&product, product_yaml("2.8.113")).unwrap();
    let bundle_dir = dir.join("compliance-bundle");
    let mut req = BundleRequest {
        payload: Some(image.to_string_lossy().into_owned()),
        closure: Some(closure.clone()),
        advisories: Some(advisories.clone()),
        out: bundle_dir.clone(),
        ..Default::default()
    };
    if signed_bundle {
        req.key_file = Some(key_file.clone());
    }
    compliance::bundle(&req, &home).unwrap();
    Fixture {
        dir,
        home,
        key_file,
        bundle_dir,
        product,
    }
}

fn request(fx: &Fixture, out: &Path) -> CraRequest {
    CraRequest {
        product: fx.product.clone(),
        bundle: fx.bundle_dir.clone(),
        key_file: Some(fx.key_file.clone()),
        out: out.to_path_buf(),
        ..Default::default()
    }
}

fn read_json(path: &Path) -> Value {
    tebako_json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

/// Rewrite a JSON object file through tebako-json (keeps the house
/// deterministic formatting so a tamper is the only change).
fn rewrite_json(path: &Path, edit: impl FnOnce(&mut Vec<(String, Value)>)) {
    let mut doc = read_json(path);
    match &mut doc {
        Value::Object(members) => edit(members),
        _ => panic!("manifest is not an object"),
    }
    let mut text = tebako_json::to_string(&doc);
    text.push('\n');
    fs::write(path, text).unwrap();
}

fn object_field<'a>(doc: &'a Value, key: &str) -> &'a Value {
    doc.find(key)
        .unwrap_or_else(|| panic!("missing field {key}: {doc:?}"))
}

/// Refresh the cra-pack.json evidence digest/size for one rewritten
/// evidence file (keeps the manifest honest so the content-level check is
/// the one under test).
fn refresh_evidence_digest(pack: &Path, rel: &str) {
    let bytes = fs::read(pack.join(rel)).unwrap();
    let sha = tebako_resolve::sha256_hex(&bytes);
    let size = bytes.len() as u64;
    rewrite_json(&pack.join(CRA_PACK_MANIFEST), |members| {
        {
            let evidence = members
                .iter_mut()
                .find(|(k, _)| k == "evidence")
                .map(|(_, v)| v)
                .unwrap();
            if let Value::Array(items) = evidence {
                for item in items.iter_mut() {
                    if let Value::Object(fields) = item {
                        let is_target = fields
                            .iter()
                            .any(|(k, v)| k == "path" && v.as_string().as_deref() == Some(rel));
                        if is_target {
                            for (k, v) in fields.iter_mut() {
                                if k == "sha256" {
                                    *v = Value::String(sha.clone());
                                }
                                if k == "size" {
                                    *v = Value::Number(size.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        // the manifest's own reference digests for the three referenced files
        let reference = match rel {
            "requirement-map.yaml" => Some("requirement_map"),
            "eu-declaration-of-conformity.md" => Some("declaration"),
            "ce-readiness.yaml" => Some("ce_readiness"),
            _ => None,
        };
        if let Some(key) = reference {
            if let Some((_, Value::Object(fields))) = members.iter_mut().find(|(k, _)| k == key) {
                for (k, v) in fields.iter_mut() {
                    if k == "sha256" {
                        *v = Value::String(sha.clone());
                    }
                }
            }
        }
    });
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            copy_tree(&path, &dst.join(entry.file_name()));
        } else {
            fs::copy(&path, dst.join(entry.file_name())).unwrap();
        }
    }
}

fn read_map(pack: &Path) -> RequirementMap {
    serde_norway::from_str(&fs::read_to_string(pack.join("requirement-map.yaml")).unwrap()).unwrap()
}

#[test]
fn a_cra_pack_builds_from_a_verified_bundle_and_verifies_offline() {
    let _guard = pinned();
    let fx = fixture("build", true);
    let out = fx.dir.join("cra-pack");
    let outcome = cra::cra_pack(&request(&fx, &out), &fx.home).unwrap();
    assert_eq!(outcome.requirements, 22);
    assert!(outcome.satisfied >= 10, "{}", outcome.satisfied);
    assert_eq!(outcome.satisfied + outcome.attested, 22);
    assert_eq!(outcome.incidents, 0);
    assert_eq!(outcome.evidence_files, 14);

    // the layout: every Annex VII section, the map, the declaration, the
    // checklist, the Article 14 records, the embedded bundle, the README
    for (i, (id, _)) in ANNEX_VII_SECTIONS.iter().enumerate() {
        assert!(
            out.join(format!("annex-vii/{:02}-{id}.md", i + 1))
                .is_file(),
            "missing section {id}"
        );
    }
    for rel in [
        "requirement-map.yaml",
        "eu-declaration-of-conformity.md",
        "ce-readiness.yaml",
        "article-14/timeline.yaml",
        "article-14/csaf.json",
        "article-14/vex.json",
        "evidence/compliance-bundle.tar.gz",
        "README.txt",
        "signatures/cra-pack.json.asc",
        "signatures/requirement-map.yaml.asc",
        "signatures/annex-vii/02-design-and-development.md.asc",
    ] {
        assert!(out.join(rel).is_file(), "missing {rel}");
    }
    let manifest = read_json(&out.join(CRA_PACK_MANIFEST));
    assert_eq!(
        object_field(&manifest, "cra_pack_schema").as_u64().unwrap(),
        1
    );
    assert_eq!(object_field(&manifest, "signed"), &Value::Bool(true));
    assert_eq!(
        object_field(object_field(&manifest, "product"), "name")
            .as_string()
            .unwrap(),
        "tebako"
    );
    match object_field(&manifest, "sections") {
        Value::Array(items) => assert_eq!(items.len(), 6),
        _ => panic!("sections is not an array"),
    }

    // the requirement map: every Annex I requirement, evidence rows resolve
    let map = read_map(&out);
    assert_eq!(map.requirements.len(), ANNEX_I_REQUIREMENTS.len());
    assert_eq!(map.summary.requirements, 22);
    for (id, title) in ANNEX_I_REQUIREMENTS {
        let row = map
            .requirements
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("requirement {id} unmapped"));
        assert_eq!(row.title, title);
        assert!(!row.evidence.is_empty(), "requirement {id} has no evidence");
        for ev in &row.evidence {
            assert!(!ev.proves.trim().is_empty());
            if let Some(path) = &ev.path {
                let bytes = fs::read(out.join(path)).unwrap();
                assert_eq!(
                    tebako_resolve::sha256_hex(&bytes),
                    ev.sha256,
                    "requirement {id} evidence {path}"
                );
            }
            assert!(ev.path.is_some() ^ ev.bundle_path.is_some());
        }
    }
    // the machine-verifiable rows point into the embedded bundle
    let sbom_row = map.requirements.iter().find(|r| r.id == "II.1").unwrap();
    assert_eq!(sbom_row.status, "satisfied");
    assert!(sbom_row
        .evidence
        .iter()
        .any(|e| e.bundle_path.as_deref() == Some("sbom.cdx.json")));
    let integrity = map.requirements.iter().find(|r| r.id == "I.2.f").unwrap();
    assert_eq!(integrity.status, "satisfied");
    assert!(integrity
        .evidence
        .iter()
        .any(|e| e.bundle_path.as_deref() == Some("signatures/compliance.json.asc")));

    // the declaration is filled from the product manifest
    let declaration = fs::read_to_string(out.join("eu-declaration-of-conformity.md")).unwrap();
    assert!(declaration.contains("tebako"), "{declaration}");
    assert!(declaration.contains("2.8.113"), "{declaration}");
    assert!(declaration.contains("Ribose Inc."), "{declaration}");
    assert!(
        declaration.contains("Regulation (EU) 2024/2847"),
        "{declaration}"
    );

    // the CE-readiness checklist: mechanical items pass, ce-marking open
    let ce: CeReadiness =
        serde_norway::from_str(&fs::read_to_string(out.join("ce-readiness.yaml")).unwrap())
            .unwrap();
    assert_eq!(ce.items.len(), 10);
    assert_eq!(ce.summary.open, 1);
    let open: Vec<&str> = ce
        .items
        .iter()
        .filter(|i| i.status == "open")
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(open, vec!["ce-marking"]);

    // the shared offline verifier accepts the pack
    let report = compliance::verify(&out, &fx.home).expect("verify pack");
    assert!(report.signed);
    let cra = report.cra_pack.as_ref().expect("cra summary");
    assert_eq!(cra.sections, 6);
    assert_eq!(cra.requirements, 22);
    assert_eq!(cra.satisfied + cra.attested, 22);
    assert_eq!(cra.incidents, 0);
    assert_eq!(cra.bundle_subjects, 1);
    assert!(cra.bundle_signed);
    assert!(cra.bundle_signatures_verified > 0);
    // 14 evidence files + cra-pack.json, one classical arm each (the
    // press-local key carries no PQC subkey)
    assert_eq!(report.signatures_verified, 15);

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn tampered_or_missing_pack_evidence_fails_named() {
    let _guard = pinned();
    let fx = fixture("tamper", true);
    let out = fx.dir.join("cra-pack");
    cra::cra_pack(&request(&fx, &out), &fx.home).unwrap();

    // (1) a modified Annex VII section → 83 digest mismatch
    let section = out.join("annex-vii/04-sbom.md");
    let mut text = fs::read_to_string(&section).unwrap();
    text.push('\n');
    fs::write(&section, text).unwrap();
    let error = compliance::verify(&out, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("digest mismatch"), "{error:?}");
    assert!(error.message.contains("annex-vii/04-sbom.md"), "{error:?}");

    // (2) a removed evidence file → 83 missing
    let out2 = fx.dir.join("cra-pack-missing");
    cra::cra_pack(&request(&fx, &out2), &fx.home).unwrap();
    fs::remove_file(out2.join("eu-declaration-of-conformity.md")).unwrap();
    let error = compliance::verify(&out2, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("missing from the pack"), "{error:?}");
    assert!(
        error.message.contains("eu-declaration-of-conformity.md"),
        "{error:?}"
    );

    // (3) a removed Annex VII section entry → 83 named section
    let out3 = fx.dir.join("cra-pack-section");
    cra::cra_pack(&request(&fx, &out3), &fx.home).unwrap();
    rewrite_json(&out3.join(CRA_PACK_MANIFEST), |members| {
        let sections = members
            .iter_mut()
            .find(|(k, _)| k == "sections")
            .map(|(_, v)| v)
            .unwrap();
        if let Value::Array(items) = sections {
            items.retain(|item| {
                item.find("id").and_then(Value::as_string).as_deref()
                    != Some("conformity-assessment")
            });
        }
    });
    let error = compliance::verify(&out3, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error
            .message
            .contains("annex-vii section 'conformity-assessment'"),
        "{error:?}"
    );

    // (4) a tampered requirement evidence digest (manifest refreshed so the
    // map check is the one under test) → 83
    let out4 = fx.dir.join("cra-pack-map");
    cra::cra_pack(&request(&fx, &out4), &fx.home).unwrap();
    let map_text = fs::read_to_string(out4.join("requirement-map.yaml")).unwrap();
    let map = read_map(&out4);
    let sbom_sha = map
        .requirements
        .iter()
        .find(|r| r.id == "II.1")
        .unwrap()
        .evidence
        .iter()
        .find(|e| e.bundle_path.as_deref() == Some("sbom.cdx.json"))
        .unwrap()
        .sha256
        .clone();
    let tampered = map_text.replacen(&sbom_sha, &"0".repeat(64), 1);
    assert_ne!(tampered, map_text);
    fs::write(out4.join("requirement-map.yaml"), tampered).unwrap();
    refresh_evidence_digest(&out4, "requirement-map.yaml");
    let error = compliance::verify(&out4, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("digest mismatch"), "{error:?}");
    assert!(error.message.contains("sbom.cdx.json"), "{error:?}");

    // (5) a requirement dropped from the map → 83 named requirement
    let out5 = fx.dir.join("cra-pack-unmapped");
    cra::cra_pack(&request(&fx, &out5), &fx.home).unwrap();
    let map_text = fs::read_to_string(out5.join("requirement-map.yaml")).unwrap();
    let mut doc: serde_norway::Value = serde_norway::from_str(&map_text).unwrap();
    let rows = doc.get_mut("requirements").unwrap();
    if let serde_norway::Value::Sequence(items) = rows {
        items.retain(|row| row.get("id").and_then(|v| v.as_str()) != Some("II.8"));
    }
    let rewritten = serde_norway::to_string(&doc).unwrap();
    fs::write(out5.join("requirement-map.yaml"), &rewritten).unwrap();
    refresh_evidence_digest(&out5, "requirement-map.yaml");
    let error = compliance::verify(&out5, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error.message.contains("Annex I requirement 'II.8'"),
        "{error:?}"
    );

    // (6) a mechanical CE-readiness item switched to open → 83 named item
    let out6 = fx.dir.join("cra-pack-ce");
    cra::cra_pack(&request(&fx, &out6), &fx.home).unwrap();
    let ce_text = fs::read_to_string(out6.join("ce-readiness.yaml")).unwrap();
    let tampered = ce_text.replace(
        "  title: Machine-readable SBOM attached (Annex I Part II point 1)\n  status: pass",
        "  title: Machine-readable SBOM attached (Annex I Part II point 1)\n  status: open",
    );
    assert_ne!(tampered, ce_text, "{ce_text}");
    let tampered = tampered.replace("  pass: 9\n  open: 1", "  pass: 8\n  open: 2");
    assert_ne!(
        tampered, ce_text,
        "summary counts were not found in the checklist"
    );
    fs::write(out6.join("ce-readiness.yaml"), tampered).unwrap();
    refresh_evidence_digest(&out6, "ce-readiness.yaml");
    rewrite_json(&out6.join(CRA_PACK_MANIFEST), |members| {
        let ce = members
            .iter_mut()
            .find(|(k, _)| k == "ce_readiness")
            .map(|(_, v)| v)
            .unwrap();
        if let Value::Object(fields) = ce {
            for (k, v) in fields.iter_mut() {
                if k == "pass" {
                    *v = Value::Number("8".to_string());
                }
                if k == "open" {
                    *v = Value::Number("2".to_string());
                }
            }
        }
    });
    let error = compliance::verify(&out6, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error.message.contains("CE-readiness item 'sbom' is open"),
        "{error:?}"
    );

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn signature_arms_and_the_embedded_bundle_fail_closed() {
    let _guard = pinned();
    let fx = fixture("sig", true);
    let out = fx.dir.join("cra-pack");
    cra::cra_pack(&request(&fx, &out), &fx.home).unwrap();

    // a pack verifies only against a keyring trusting the signer (71)
    let other_home = fx.dir.join("other-home");
    fs::create_dir_all(&other_home).unwrap();
    let error = compliance::verify(&out, &other_home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(error.message.contains("untrusted"), "{error:?}");

    // a removed arm → 71 missing
    let out2 = fx.dir.join("cra-pack-missing-arm");
    cra::cra_pack(&request(&fx, &out2), &fx.home).unwrap();
    fs::remove_file(out2.join("signatures/annex-vii/02-design-and-development.md.asc")).unwrap();
    let error = compliance::verify(&out2, &fx.home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(error.message.contains("missing"), "{error:?}");

    // a rewritten arm → 71 invalid (the covered bytes changed)
    let out3 = fx.dir.join("cra-pack-forged");
    cra::cra_pack(&request(&fx, &out3), &fx.home).unwrap();
    let arm = out3.join("signatures/requirement-map.yaml.asc");
    let armored = fs::read_to_string(&arm).unwrap();
    let mut lines: Vec<String> = armored.lines().map(str::to_string).collect();
    let body_index = lines
        .iter()
        .position(|line| line.starts_with("iQ") || line.starts_with("wy") || line.starts_with("lQ"))
        .unwrap_or(3);
    let original = lines[body_index].clone();
    let mut bytes = original.into_bytes();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    lines[body_index] = String::from_utf8(bytes).unwrap();
    fs::write(&arm, lines.join("\n") + "\n").unwrap();
    let error = compliance::verify(&out3, &fx.home).unwrap_err();
    assert_eq!(error.code, 71, "{error:?}");
    assert!(
        error.message.contains("invalid") || error.message.contains("cannot be checked"),
        "{error:?}"
    );

    // an unexpected file in the pack → 83 named
    let out4 = fx.dir.join("cra-pack-extra");
    cra::cra_pack(&request(&fx, &out4), &fx.home).unwrap();
    fs::write(out4.join("notes.txt"), b"surprise\n").unwrap();
    let error = compliance::verify(&out4, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error.message.contains("unexpected file 'notes.txt'"),
        "{error:?}"
    );

    // a tampered embedded bundle: rewrite the bundle archive with a changed
    // inner evidence file and refresh the manifest digests, so the embedded
    // bundle verifier is the check that fires → 83 (the inner digest check)
    let out5 = fx.dir.join("cra-pack-bundle");
    cra::cra_pack(&request(&fx, &out5), &fx.home).unwrap();
    let archive_rel = "evidence/compliance-bundle.tar.gz";
    let temp = tempfile::Builder::new()
        .prefix("cra-test-bundle-")
        .tempdir()
        .unwrap();
    tebako_verify::compliance::extract_archive(&out5.join(archive_rel), temp.path()).unwrap();
    let inner_root = tebako_verify::compliance::locate_bundle_root(temp.path()).unwrap();
    let sbom = inner_root.join("sbom.cdx.json");
    let mut sbom_text = fs::read_to_string(&sbom).unwrap();
    sbom_text.push('\n');
    fs::write(&sbom, sbom_text).unwrap();
    let repacked = fx.dir.join("repacked.tar.gz");
    repack_dir(&inner_root, "compliance-bundle", &repacked);
    fs::copy(&repacked, out5.join(archive_rel)).unwrap();
    let bytes = fs::read(out5.join(archive_rel)).unwrap();
    let sha = tebako_resolve::sha256_hex(&bytes);
    let size = bytes.len() as u64;
    refresh_evidence_digest(&out5, archive_rel);
    rewrite_json(&out5.join(CRA_PACK_MANIFEST), |members| {
        let bundle = members
            .iter_mut()
            .find(|(k, _)| k == "bundle")
            .map(|(_, v)| v)
            .unwrap();
        if let Value::Object(fields) = bundle {
            for (k, v) in fields.iter_mut() {
                if k == "sha256" {
                    *v = Value::String(sha.clone());
                }
                if k == "size" {
                    *v = Value::Number(size.to_string());
                }
            }
        }
    });
    let error = compliance::verify(&out5, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(
        error.message.contains("embedded compliance bundle"),
        "{error:?}"
    );
    assert!(error.message.contains("sbom.cdx.json"), "{error:?}");

    let _ = fs::remove_dir_all(&fx.dir);
}

/// A plain deterministic tar.gz writer for the embedded-bundle tamper test
/// (the pack builder's own packer is private).
fn repack_dir(dir: &Path, base: &str, archive: &Path) {
    let file = fs::File::create(archive).unwrap();
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    fn walk(builder: &mut tar::Builder<impl std::io::Write>, dir: &Path, rel: &str, root: bool) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|e| e.file_name());
        if root {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            header.set_mtime(0);
            builder
                .append_data(&mut header, format!("{rel}/"), std::io::empty())
                .unwrap();
        }
        for entry in entries {
            let path = entry.path();
            let name = format!("{rel}/{}", entry.file_name().to_string_lossy());
            if path.is_dir() {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Directory);
                header.set_size(0);
                header.set_mode(0o755);
                header.set_mtime(0);
                builder
                    .append_data(&mut header, format!("{name}/"), std::io::empty())
                    .unwrap();
                walk(builder, &path, &name, false);
            } else {
                let bytes = fs::read(&path).unwrap();
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Regular);
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_mtime(0);
                builder
                    .append_data(&mut header, &name, bytes.as_slice())
                    .unwrap();
            }
        }
    }
    walk(&mut builder, dir, base, true);
    let enc = builder.into_inner().unwrap();
    enc.finish().unwrap();
}

#[test]
fn a_cra_pack_is_deterministic_for_pinned_inputs() {
    let _guard = pinned();
    let fx = fixture("determinism", true);
    let out_a = fx.dir.join("pack-a");
    let out_b = fx.dir.join("pack-b");
    cra::cra_pack(&request(&fx, &out_a), &fx.home).unwrap();
    cra::cra_pack(&request(&fx, &out_b), &fx.home).unwrap();
    let mut compared = 0;
    for rel in [
        "cra-pack.json",
        "README.txt",
        "requirement-map.yaml",
        "eu-declaration-of-conformity.md",
        "ce-readiness.yaml",
        "article-14/timeline.yaml",
        "article-14/csaf.json",
        "article-14/vex.json",
        "evidence/compliance-bundle.tar.gz",
        "annex-vii/01-product-description.md",
        "annex-vii/02-design-and-development.md",
        "annex-vii/03-vulnerability-handling.md",
        "annex-vii/04-sbom.md",
        "annex-vii/05-support-period.md",
        "annex-vii/06-conformity-assessment.md",
    ] {
        let a = fs::read(out_a.join(rel)).unwrap();
        let b = fs::read(out_b.join(rel)).unwrap();
        assert_eq!(a, b, "{rel} differs between two packs of the same inputs");
        compared += 1;
    }
    assert_eq!(compared, 15);
    // both verify
    compliance::verify(&out_a, &fx.home).unwrap();
    compliance::verify(&out_b, &fx.home).unwrap();
    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn a_profile_and_article14_incidents_ride_the_pack() {
    let _guard = pinned();
    let fx = fixture("profile", true);
    let profile = fx.dir.join("profile.yaml");
    fs::write(
        &profile,
        "schema_version: 1\nid: gov-1\nenvironment:\n  LANG: en_US.UTF-8\njail:\n  default: deny\n",
    )
    .unwrap();
    let incidents = fx.dir.join("incidents.yaml");
    fs::write(
        &incidents,
        r#"schema_version: 1
incidents:
  - id: INC-2027-001
    title: "actively exploited vulnerability in the parser"
    cve: CVE-2027-0001
    severity: critical
    affected_products:
      - product: tebako
        version: "2.8.113"
        purl: "pkg:generic/tebako@2.8.113"
    awareness_at: "2027-01-14T00:00:00Z"
    early_warning_at: "2027-01-14T20:00:00Z"
    description: "a crafted archive reaches the parser entry path"
    remediation: "upgrade to 2.8.114"
    reported_to: "CSIRT coordinator + ENISA"
"#,
    )
    .unwrap();
    let out = fx.dir.join("cra-pack");
    let mut req = request(&fx, &out);
    req.profile = Some(profile.clone());
    req.incidents = Some(incidents.clone());
    let outcome = cra::cra_pack(&req, &fx.home).unwrap();
    assert_eq!(outcome.incidents, 1);
    assert_eq!(outcome.evidence_files, 15); // 14 + evidence/profile.yaml

    let manifest = read_json(&out.join(CRA_PACK_MANIFEST));
    assert_eq!(
        object_field(object_field(&manifest, "profile"), "included"),
        &Value::Bool(true)
    );
    assert!(out.join("evidence/profile.yaml").is_file());
    // the profile is the secure-by-default / jail evidence for I.2.b
    let map = read_map(&out);
    let secure_default = map.requirements.iter().find(|r| r.id == "I.2.b").unwrap();
    assert!(secure_default
        .evidence
        .iter()
        .any(|e| e.path.as_deref() == Some("evidence/profile.yaml")));
    // section 2 carries the profile identity and jail declaration
    let design = fs::read_to_string(out.join("annex-vii/02-design-and-development.md")).unwrap();
    assert!(design.contains("gov-1"), "{design}");
    assert!(design.contains("jail policy declared"), "{design}");

    // the Article 14 records: 24h met, the rest pending at 2027-01-15T08:00Z
    let timeline = fs::read_to_string(out.join("article-14/timeline.yaml")).unwrap();
    assert!(timeline.contains("INC-2027-001"), "{timeline}");
    assert!(timeline.contains("status: met"), "{timeline}");
    assert!(timeline.contains("status: pending"), "{timeline}");
    let csaf = read_json(&out.join("article-14/csaf.json"));
    assert_eq!(
        object_field(object_field(&csaf, "document"), "csaf_version")
            .as_string()
            .unwrap(),
        "2.0"
    );
    match object_field(&csaf, "vulnerabilities") {
        Value::Array(items) => assert_eq!(items.len(), 1),
        _ => panic!("vulnerabilities is not an array"),
    }
    let vex = read_json(&out.join("article-14/vex.json"));
    match object_field(&vex, "statements") {
        Value::Array(items) => {
            assert_eq!(items.len(), 1);
            assert_eq!(
                object_field(&items[0], "status").as_string().unwrap(),
                "affected"
            );
        }
        _ => panic!("statements is not an array"),
    }
    let report = compliance::verify(&out, &fx.home).expect("verify pack with incidents");
    assert_eq!(report.cra_pack.as_ref().unwrap().incidents, 1);

    // a missed timeline refuses the pack by name (84) and emits nothing
    let missed = fx.dir.join("missed-incidents.yaml");
    fs::write(
        &missed,
        r#"schema_version: 1
incidents:
  - id: INC-2027-002
    title: "late incident"
    affected_products:
      - product: tebako
        version: "2.8.113"
    awareness_at: "2026-12-20T00:00:00Z"
"#,
    )
    .unwrap();
    let out_missed = fx.dir.join("cra-pack-missed");
    let mut req = request(&fx, &out_missed);
    req.incidents = Some(missed);
    let error = cra::cra_pack(&req, &fx.home).unwrap_err();
    assert_eq!(error.code, 84, "{error:?}");
    assert!(
        error.message.contains("article14-early-warning-missed"),
        "{error:?}"
    );
    assert!(
        error.message.contains("article14-final-report-missed"),
        "{error:?}"
    );
    assert!(!out_missed.exists(), "a refused pack must not be emitted");

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn the_pack_builder_refuses_bad_inputs_by_name() {
    let _guard = pinned();
    let fx = fixture("refusal", true);

    // unsigned pack request → 64 (a CRA pack is always signed)
    let out = fx.dir.join("unsigned-pack");
    let mut req = request(&fx, &out);
    req.key_file = None;
    let error = cra::cra_pack(&req, &fx.home).unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    assert!(error.message.contains("always signed"), "{error:?}");

    // a product manifest missing the security contact → 65 named
    let bad_product = fx.dir.join("bad-product.yaml");
    fs::write(
        &bad_product,
        product_yaml("2.8.113").replace("  security_contact: \"security@ribose.com\"\n", ""),
    )
    .unwrap();
    let mut req = request(&fx, &out);
    req.product = bad_product;
    let error = cra::cra_pack(&req, &fx.home).unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(
        error.message.contains("manufacturer.security_contact"),
        "{error:?}"
    );

    // a support end date in the past → 65 named
    let past_product = fx.dir.join("past-product.yaml");
    fs::write(
        &past_product,
        product_yaml("2.8.113").replace("2030-12-31", "2020-01-01"),
    )
    .unwrap();
    let mut req = request(&fx, &out);
    req.product = past_product;
    let error = cra::cra_pack(&req, &fx.home).unwrap_err();
    assert_eq!(error.code, 65, "{error:?}");
    assert!(error.message.contains("has already passed"), "{error:?}");

    // a tampered compliance bundle refused before embedding → 83 named
    let tampered_bundle = fx.dir.join("tampered-bundle");
    copy_tree(&fx.bundle_dir, &tampered_bundle);
    let sbom = tampered_bundle.join("sbom.cdx.json");
    let mut text = fs::read_to_string(&sbom).unwrap();
    text.push('\n');
    fs::write(&sbom, text).unwrap();
    let mut req = request(&fx, &out);
    req.bundle = tampered_bundle;
    let error = cra::cra_pack(&req, &fx.home).unwrap_err();
    assert_eq!(error.code, 83, "{error:?}");
    assert!(error.message.contains("failed verification"), "{error:?}");

    // an unsigned compliance bundle is embedded as such (loudly recorded)
    let fx_unsigned = fixture("unsigned-bundle", false);
    let out_unsigned = fx_unsigned.dir.join("cra-pack");
    let outcome = cra::cra_pack(&request(&fx_unsigned, &out_unsigned), &fx_unsigned.home).unwrap();
    assert_eq!(outcome.requirements, 22);
    let manifest = read_json(&out_unsigned.join(CRA_PACK_MANIFEST));
    assert_eq!(
        object_field(object_field(&manifest, "bundle"), "signed"),
        &Value::Bool(false)
    );
    let map = read_map(&out_unsigned);
    let distribution = map.requirements.iter().find(|r| r.id == "II.7").unwrap();
    assert_eq!(distribution.status, "attested");
    compliance::verify(&out_unsigned, &fx_unsigned.home).unwrap();

    let _ = fs::remove_dir_all(&fx.dir);
    let _ = fs::remove_dir_all(&fx_unsigned.dir);
}

#[test]
fn cli_compliance_cra_and_verify_round_trip() {
    let _guard = pinned();
    let fx = fixture("cli", true);
    let bin = env!("CARGO_BIN_EXE_tebako");
    let run = |args: &[&str]| -> (i32, String, String) {
        let output = std::process::Command::new(bin)
            .args(args)
            .env_clear()
            .env("HOME", &fx.dir)
            .env("TEBAKO_HOME", &fx.home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("SOURCE_DATE_EPOCH", "1800000000")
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
    let out = fx.dir.join("cli-pack");
    let out_s = out.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run(&[
        "compliance",
        "cra",
        "--product",
        &fx.product.to_string_lossy(),
        "--bundle",
        &fx.bundle_dir.to_string_lossy(),
        "--key-file",
        &fx.key_file.to_string_lossy(),
        "--out",
        &out_s,
        "--archive",
        "tar.gz",
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("compliance cra:"), "{stdout}");
    assert!(stdout.contains("22 requirements"), "{stdout}");
    let archive = format!("{out_s}.tar.gz");
    assert!(Path::new(&archive).is_file());
    assert!(stdout.contains("sha256"), "{stdout}");

    let (code, stdout, stderr) = run(&["compliance", "verify", &out_s]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("CRA technical-documentation pack"),
        "{stdout}"
    );
    assert!(stdout.contains("22 Annex I requirement(s)"), "{stdout}");

    // the archive round-trips through the same verb
    let (code, stdout, stderr) = run(&["compliance", "verify", &archive]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("CRA technical-documentation pack"),
        "{stdout}"
    );

    // tamper → exit 83 named
    let mut section = fs::read_to_string(out.join("annex-vii/01-product-description.md")).unwrap();
    section.push_str("\n<!-- tampered -->\n");
    fs::write(out.join("annex-vii/01-product-description.md"), section).unwrap();
    let (code, stdout, _stderr) = run(&["compliance", "verify", &out_s]);
    assert_eq!(code, 83, "{stdout}");
    assert!(stdout.contains("digest mismatch"), "{stdout}");

    // `tebako advisory timeline`: valid record → 0 + three files; missed → 84
    let incidents = fx.dir.join("incidents.yaml");
    fs::write(
        &incidents,
        r#"schema_version: 1
incidents:
  - id: INC-2027-001
    title: "actively exploited vulnerability"
    cve: CVE-2027-0001
    affected_products:
      - product: tebako
        version: "2.8.113"
    awareness_at: "2027-01-14T00:00:00Z"
    early_warning_at: "2027-01-14T20:00:00Z"
"#,
    )
    .unwrap();
    let tl_out = fx.dir.join("timeline-out");
    let (code, stdout, stderr) = run(&[
        "advisory",
        "timeline",
        "--incidents",
        &incidents.to_string_lossy(),
        "--out",
        &tl_out.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("advisory timeline: 1 incident"), "{stdout}");
    for name in ["timeline.yaml", "csaf.json", "vex.json"] {
        assert!(tl_out.join(name).is_file(), "missing {name}");
    }
    let missed = fx.dir.join("missed.yaml");
    fs::write(
        &missed,
        r#"schema_version: 1
incidents:
  - id: INC-2027-002
    title: "late incident"
    affected_products:
      - product: tebako
        version: "2.8.113"
    awareness_at: "2027-01-10T00:00:00Z"
"#,
    )
    .unwrap();
    let tl_missed = fx.dir.join("timeline-missed");
    let (code, stdout, stderr) = run(&[
        "advisory",
        "timeline",
        "--incidents",
        &missed.to_string_lossy(),
        "--out",
        &tl_missed.to_string_lossy(),
    ]);
    let combined = format!("{stdout}{stderr}");
    assert_eq!(code, 84, "{combined}");
    assert!(
        combined.contains("article14-early-warning-missed"),
        "{combined}"
    );
    assert!(
        combined.contains("article14-notification-missed"),
        "{combined}"
    );
    assert!(combined.contains("INC-2027-002"), "{combined}");
    // the record of the miss is kept
    assert!(tl_missed.join("timeline.yaml").is_file());
    assert!(fs::read_to_string(tl_missed.join("timeline.yaml"))
        .unwrap()
        .contains("status: missed"));

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn cli_compliance_cra_names_usage_errors() {
    let _guard = pinned();
    let fx = fixture("usage", true);
    let bin = env!("CARGO_BIN_EXE_tebako");
    let run = |args: &[&str]| -> (i32, String) {
        let output = std::process::Command::new(bin)
            .args(args)
            .env_clear()
            .env("HOME", &fx.dir)
            .env("TEBAKO_HOME", &fx.home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        )
    };
    // missing --key → 64 (a CRA pack is always signed)
    let out = fx.dir.join("no-key");
    let (code, text) = run(&[
        "compliance",
        "cra",
        "--product",
        &fx.product.to_string_lossy(),
        "--bundle",
        &fx.bundle_dir.to_string_lossy(),
        "--out",
        &out.to_string_lossy(),
    ]);
    assert_eq!(code, 64, "{text}");
    assert!(text.contains("always signed"), "{text}");

    // unknown option → 64 named
    let (code, text) = run(&["compliance", "cra", "--bogus", "x"]);
    assert_eq!(code, 64, "{text}");
    assert!(
        text.contains("unknown compliance cra option '--bogus'"),
        "{text}"
    );

    // --out occupied → 64 named
    let occupied = fx.dir.join("occupied");
    fs::create_dir_all(&occupied).unwrap();
    let (code, text) = run(&[
        "compliance",
        "cra",
        "--product",
        &fx.product.to_string_lossy(),
        "--bundle",
        &fx.bundle_dir.to_string_lossy(),
        "--key-file",
        &fx.key_file.to_string_lossy(),
        "--out",
        &occupied.to_string_lossy(),
    ]);
    assert_eq!(code, 64, "{text}");
    assert!(text.contains("already exists"), "{text}");

    let _ = fs::remove_dir_all(&fx.dir);
}
