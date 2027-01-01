//! CLI integration tests for the standalone offline verifier: every
//! subcommand (bundle / certificate / compliance / verdict / signature)
//! with a good input, a tampered input, a missing input, the named exit
//! codes and the `--json` document shape — all from the BARE binary with
//! `TEBAKO_HOME` unset (pointed at a nonexistent path) and no network.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use tebako_json::Value;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-verify-cli-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako-verify"))
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let out = Command::new(bin())
        .args(args)
        .env_remove("TEBAKO_HOME")
        .env("TEBAKO_HOME", "/nonexistent/tebako-home-must-not-be-used")
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .output()
        .expect("spawn tebako-verify");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn json_of(run: &Run) -> Value {
    tebako_json::parse(run.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not a JSON document ({e}):\nstdout: {}\nstderr: {}",
            run.stdout, run.stderr
        )
    })
}

fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn tar_gz_tree(root: &Path, tar_path: &Path) {
    let file = fs::File::create(tar_path).unwrap();
    let enc = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(enc);
    fn add(
        builder: &mut tar::Builder<flate2::write::GzEncoder<fs::File>>,
        base: &Path,
        rel: &Path,
    ) {
        let path = base.join(rel);
        let meta = fs::symlink_metadata(&path).unwrap();
        let name = rel.to_string_lossy().to_string();
        if meta.is_dir() {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{name}/"), std::io::empty())
                .unwrap();
            let mut children: Vec<_> = fs::read_dir(&path).unwrap().map(|e| e.unwrap()).collect();
            children.sort_by_key(|e| e.file_name());
            for child in children {
                add(builder, base, &rel.join(child.file_name()));
            }
        } else {
            let bytes = fs::read(&path).unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, &name, bytes.as_slice())
                .unwrap();
        }
    }
    let parent = root.parent().expect("fixture parent");
    add(
        &mut builder,
        parent,
        Path::new(root.file_name().expect("fixture name")),
    );
    let enc = builder.into_inner().unwrap();
    let mut file = enc.finish().unwrap();
    file.flush().unwrap();
}

// --------------------------------------------------------------------- bundle

/// A minimal bundle tree: BUNDLE.yaml + bin/probe + BUNDLE.files.yaml.
fn bundle_fixture(dir: &Path, tag: &str) -> PathBuf {
    let root = dir.join(tag);
    fs::create_dir_all(root.join("bin")).unwrap();
    let bundle_yaml = "schema_version: 1\npayload: probe\nversion: 1.0.0\nplatform: macos-arm64\ntebako: 2.8.112\nmanifest: BUNDLE.files.yaml\ncommands:\n  - probe\n";
    fs::write(root.join("BUNDLE.yaml"), bundle_yaml).unwrap();
    fs::write(root.join("bin/probe"), b"#!/bin/sh\nprintf probe\n").unwrap();
    let mut files = String::from("schema_version: 1\nfiles:\n");
    let mut entries: Vec<(String, PathBuf)> = vec![
        ("BUNDLE.yaml".to_string(), root.join("BUNDLE.yaml")),
        ("bin/probe".to_string(), root.join("bin/probe")),
    ];
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, path) in entries {
        let bytes = fs::read(&path).unwrap();
        files.push_str(&format!(
            "  - path: {rel}\n    sha256: {}\n    size: {}\n",
            sha256_hex(&bytes),
            bytes.len()
        ));
    }
    fs::write(root.join("BUNDLE.files.yaml"), files).unwrap();
    root
}

#[test]
fn bundle_passes_clean_fails_tampered_and_extra_files() {
    let dir = scratch("bundle");
    let root = bundle_fixture(&dir, "bundle");
    let r = run(&["bundle", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    assert_eq!(doc.find("verify_schema"), Some(&Value::Number("1".into())));
    assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));
    assert_eq!(
        doc.find("findings").and_then(|f| match f {
            Value::Array(a) => Some(a.len()),
            _ => None,
        }),
        Some(0)
    );
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("payload"), Some(&s("probe")));
    assert_eq!(result.find("files"), Some(&Value::Number("2".into())));

    // Human output (no --json).
    let human = run(&["bundle", root.to_str().unwrap()]);
    assert_eq!(human.code, 0);
    assert!(human.stdout.contains("OK"), "{}", human.stdout);

    // A tampered file is the integrity class (70), named in the JSON.
    fs::write(root.join("bin/probe"), b"#!/bin/sh\nprintf hacked\n").unwrap();
    let r = run(&["bundle", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 70, "{}", r.stdout);
    let doc = json_of(&r);
    assert_eq!(doc.find("ok"), Some(&Value::Bool(false)));
    assert_eq!(doc.find("exit_code"), Some(&Value::Number("70".into())));
    let findings = doc.find("findings").unwrap();
    assert!(tebako_json::to_string(findings).contains("bin/probe"));

    // Restore, then add an unlisted file.
    fs::write(root.join("bin/probe"), b"#!/bin/sh\nprintf probe\n").unwrap();
    fs::write(root.join("bin/extra"), b"surprise").unwrap();
    let r = run(&["bundle", root.to_str().unwrap()]);
    assert_eq!(r.code, 70);
    assert!(r.stderr.contains("unexpected file"), "{}", r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bundle_archive_round_trip_and_tamper() {
    let dir = scratch("bundle-archive");
    let root = bundle_fixture(&dir, "bundle");
    let archive = dir.join("bundle.tar.gz");
    tar_gz_tree(&root, &archive);
    let r = run(&["bundle", archive.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));

    // Tamper inside the archive: rebuild after modifying the file.
    fs::write(root.join("bin/probe"), b"tampered").unwrap();
    let bad = dir.join("bad.tar.gz");
    tar_gz_tree(&root, &bad);
    let r = run(&["bundle", bad.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 70, "{}", r.stdout);
    // A missing file named in the manifest.
    let r = run(&["bundle", dir.join("nope").to_str().unwrap()]);
    assert_ne!(r.code, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bundle_with_profile_verifies_and_fails_tampered_profile() {
    let dir = scratch("bundle-profile");
    let root = dir.join("profile-bundle");
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("home/profile/files")).unwrap();
    let profile = "schema_version: 1\nid: org-airgap\nenvironment:\n  TEBAKO_OFFLINE: \"1\"\nfiles:\n  - path: site.conf\n";
    fs::write(root.join("home/profile/profile.yaml"), profile).unwrap();
    fs::write(root.join("home/profile/files/site.conf"), b"locale=C\n").unwrap();
    let profile_sha = sha256_hex(profile.as_bytes());
    fs::write(
        root.join("home/config.yaml"),
        format!(
            "profile:\n  id: org-airgap\n  sha256: {profile_sha}\nenvironment:\n  TEBAKO_OFFLINE: \"1\"\n"
        ),
    )
    .unwrap();
    fs::write(
        root.join("BUNDLE.yaml"),
        format!(
            "schema_version: 1\npayload: probe\nversion: 1.0.0\nplatform: linux-gnu-x86_64\ntebako: 2.8.112\nmanifest: BUNDLE.files.yaml\ncommands:\n  - probe\nprofile: {{id: org-airgap, sha256: {profile_sha}}}\n"
        ),
    )
    .unwrap();
    fs::write(root.join("bin/probe"), b"#!/bin/sh\nprintf probe\n").unwrap();
    let mut files = String::from("schema_version: 1\nprofile:\n  id: org-airgap\n");
    files.push_str(&format!("  sha256: {profile_sha}\n"));
    files.push_str("  path: home/profile/profile.yaml\n  files:\n");
    files.push_str(&format!(
        "    - path: site.conf\n      staged: home/profile/files/site.conf\n      sha256: {}\n      size: 9\n      mode: \"0644\"\n",
        sha256_hex(b"locale=C\n")
    ));
    files.push_str("  ca: []\n  anchors: []\nfiles:\n");
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for rel in [
        "BUNDLE.yaml",
        "bin/probe",
        "home/config.yaml",
        "home/profile/files/site.conf",
        "home/profile/profile.yaml",
    ] {
        entries.push((rel.to_string(), root.join(rel)));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, path) in &entries {
        let bytes = fs::read(path).unwrap();
        files.push_str(&format!(
            "  - path: {rel}\n    sha256: {}\n    size: {}\n",
            sha256_hex(&bytes),
            bytes.len()
        ));
    }
    fs::write(root.join("BUNDLE.files.yaml"), files).unwrap();

    let r = run(&["bundle", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let profile = doc.find("result").unwrap().find("profile").unwrap();
    assert_eq!(profile.find("id"), Some(&s("org-airgap")));
    assert_eq!(
        profile.find("files"),
        Some(&Value::Array(vec![s("site.conf")]))
    );
    assert_eq!(
        doc.find("result").unwrap().find("files"),
        Some(&Value::Number("5".into()))
    );

    // Tamper the staged profile bytes: the manifest sha256 check fails (70).
    fs::write(
        root.join("home/profile/profile.yaml"),
        "schema_version: 1\nid: org-airgap\nenvironment:\n  TEBAKO_OFFLINE: \"0\"\n",
    )
    .unwrap();
    let r = run(&["bundle", root.to_str().unwrap()]);
    assert_eq!(r.code, 70, "{}", r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bundle_help_and_version_are_clean() {
    let v = run(&["--version"]);
    assert_eq!(v.code, 0);
    assert!(v.stdout.starts_with("tebako-verify "));
    let h = run(&["--help"]);
    assert_eq!(h.code, 0);
    assert!(h.stdout.contains("verify_schema"));
    let bad = run(&["frobnicate"]);
    assert_eq!(bad.code, 64);
}

// --------------------------------------------------------------- compliance

struct ComplianceFixture {
    dir: PathBuf,
    subject_sha: String,
}

fn write_compliance_bundle(root: &Path, subject_sha: &str) -> Vec<(String, String, String)> {
    fs::create_dir_all(root.join("advisories")).unwrap();
    fs::create_dir_all(root.join("signatures")).unwrap();
    let sbom = format!(
        r#"{{"bomFormat":"CycloneDX","specVersion":"1.6","metadata":{{"component":{{"type":"application","name":"probe","version":"1.0.0","purl":"pkg:generic/probe@1.0.0","hashes":[{{"alg":"SHA-256","content":"{subject_sha}"}}]}}}},"components":[{{"name":"rack","version":"3.1.0","purl":"pkg:gem/rack@3.1.0"}}]}}"#
    );
    let provenance = format!(
        r#"{{"_type":"https://in-toto.io/Statement/v1","predicateType":"https://slsa.dev/provenance/v1.1","subject":[{{"name":"probe-1.0.0.tfs","digest":{{"sha256":"{subject_sha}"}}}}],"predicate":{{"buildDefinition":{{"buildType":"https://tebako.org/build/v1","externalParameters":{{}}}},"runDetails":{{"builder":{{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}}}}}"#
    );
    let ledger = "schema_version: 1\nentries: []\n";
    let vex = r#"{"@context":"https://openvex.dev/ns/v0.2.0","@id":"https://example.invalid/vex/probe","author":"verify test","timestamp":"2026-12-30T00:00:00Z","tooling":"tebako-verify test","version":1,"statements":[]}"#;
    let readme = "compliance bundle fixture\n";
    fs::write(root.join("sbom.cdx.json"), sbom).unwrap();
    fs::write(root.join("provenance.intoto.json"), provenance).unwrap();
    fs::write(root.join("advisories/advisory-ledger.yaml"), ledger).unwrap();
    fs::write(root.join("vex.json"), vex).unwrap();
    fs::write(root.join("README.txt"), readme).unwrap();
    let sidecar_rel = "signatures/probe-1.0.0.tfs.sha256";
    let sidecar_text = format!("{subject_sha}  probe-1.0.0.tfs\n");
    fs::write(root.join(sidecar_rel), &sidecar_text).unwrap();
    let evidence_files = [
        ("sbom.cdx.json", "sbom", Value::Null),
        ("provenance.intoto.json", "provenance", s("synthesized")),
        ("advisories/advisory-ledger.yaml", "advisories", s("empty")),
        ("vex.json", "vex", Value::Null),
        ("README.txt", "readme", Value::Null),
    ];
    let mut evidence = Vec::new();
    let mut rows = Vec::new();
    for (path, role, source) in evidence_files {
        let bytes = fs::read(root.join(path)).unwrap();
        let sha = sha256_hex(&bytes);
        rows.push((path.to_string(), sha.clone(), bytes.len().to_string()));
        let mut members = vec![
            ("path", s(path)),
            ("role", s(role)),
            ("sha256", s(&sha)),
            ("size", Value::Number(bytes.len().to_string())),
        ];
        if !matches!(source, Value::Null) {
            members.push(("source", source.clone()));
        }
        evidence.push(obj(members));
    }
    let manifest = obj(vec![
        ("compliance_bundle_schema", Value::Number("1".into())),
        ("generated_at", s("2026-12-30T00:00:00Z")),
        (
            "generator",
            obj(vec![("name", s("tebako")), ("version", s("2.8.112"))]),
        ),
        ("signed", Value::Bool(false)),
        ("signer", Value::Null),
        ("provenance_source", s("synthesized")),
        (
            "reproducibility",
            obj(vec![
                ("included", Value::Bool(false)),
                ("note", s("not included")),
            ]),
        ),
        (
            "vex_summary",
            obj(vec![
                ("statements", Value::Number("0".into())),
                ("affected", Value::Number("0".into())),
                ("not_affected", Value::Number("0".into())),
                ("under_investigation", Value::Number("0".into())),
            ]),
        ),
        (
            "subjects",
            Value::Array(vec![obj(vec![
                ("role", s("payload")),
                ("name", s("probe")),
                ("version", s("1.0.0")),
                ("purl", s("pkg:generic/probe@1.0.0")),
                ("sha256", s(subject_sha)),
                ("file", s("probe-1.0.0.tfs")),
                ("sbom", s("sbom.cdx.json")),
                ("sidecar", s(sidecar_rel)),
            ])]),
        ),
        ("evidence", Value::Array(evidence)),
        (
            "signatures",
            obj(vec![
                ("arms", Value::Array(Vec::new())),
                (
                    "sidecars",
                    Value::Array(vec![obj(vec![
                        ("path", s(sidecar_rel)),
                        ("artifact", s("probe-1.0.0.tfs")),
                        ("sha256", s(subject_sha)),
                    ])]),
                ),
            ]),
        ),
    ]);
    fs::write(
        root.join("compliance.json"),
        tebako_json::to_string(&manifest),
    )
    .unwrap();
    rows
}

fn compliance_fixture(dir: &Path, tag: &str) -> ComplianceFixture {
    let root = dir.join(tag);
    fs::create_dir_all(&root).unwrap();
    let subject_sha = "ab".repeat(32);
    write_compliance_bundle(&root, &subject_sha);
    ComplianceFixture {
        dir: root,
        subject_sha,
    }
}

#[test]
fn compliance_passes_clean_and_fails_tampered_or_missing() {
    let dir = scratch("compliance");
    let fx = compliance_fixture(&dir, "bundle");
    let r = run(&["compliance", fx.dir.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));
    let result = doc.find("result").unwrap();
    assert_eq!(
        result.find("evidence_files"),
        Some(&Value::Number("5".into()))
    );
    assert_eq!(result.find("subjects"), Some(&Value::Number("1".into())));
    assert_eq!(result.find("signed"), Some(&Value::Bool(false)));

    // Tamper an evidence file: 83 (EX_TEBAKO_EVIDENCE).
    let sbom = fx.dir.join("sbom.cdx.json");
    let mut text = fs::read_to_string(&sbom).unwrap();
    text.push(' ');
    fs::write(&sbom, text).unwrap();
    let r = run(&["compliance", fx.dir.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 83, "{}", r.stdout);
    let doc = json_of(&r);
    let findings = tebako_json::to_string(doc.find("findings").unwrap());
    assert!(findings.contains("sbom.cdx.json"), "{findings}");
    let _ = fx.subject_sha;

    // Missing evidence file: 83.
    let fx2 = compliance_fixture(&dir, "bundle2");
    fs::remove_file(fx2.dir.join("README.txt")).unwrap();
    let r = run(&["compliance", fx2.dir.to_str().unwrap()]);
    assert_eq!(r.code, 83, "{}", r.stderr);
    assert!(r.stderr.contains("README.txt"), "{}", r.stderr);

    // A bundle-shaped tree is not a compliance bundle: 65.
    let bad = dir.join("not-compliance");
    fs::create_dir_all(&bad).unwrap();
    let r = run(&["compliance", bad.to_str().unwrap()]);
    assert_eq!(r.code, 65);

    // Archive round-trip (a fresh, untampered bundle).
    let fx_archive = compliance_fixture(&dir, "bundle-archive");
    let archive = dir.join("compliance.tar.gz");
    tar_gz_tree(&fx_archive.dir, &archive);
    let r = run(&["compliance", archive.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

// --------------------------------------------------------------- certificate

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

/// The committed real completion certificate (spec 48 §3): a
/// `completion.json` + evidence copies + sidecars + classical signature
/// arms, signed by the fixture key whose public half is
/// `tests/fixtures/sign/public.asc`.
fn completion_fixture(dir: &Path, tag: &str) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/completion");
    let dst = dir.join(tag);
    copy_dir(&src, &dst);
    dst
}

fn fixture_pubkey() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sign/public.asc")
        .to_string_lossy()
        .into_owned()
}

fn fixture_other_key() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sign/other.asc")
        .to_string_lossy()
        .into_owned()
}

#[test]
fn certificate_verifies_the_real_completion_certificate_and_fails_tampered() {
    let dir = scratch("certificate");
    let pubkey = fixture_pubkey();
    let root = completion_fixture(&dir, "cert");
    let r = run(&[
        "certificate",
        root.to_str().unwrap(),
        "--anchors",
        &pubkey,
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("checklist_id"), Some(&s("govt-fixture")));
    assert_eq!(result.find("verified"), Some(&Value::Bool(true)));

    // Without the anchor the signer is untrusted: 72.
    let r = run(&["certificate", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 72, "{}", r.stdout);
    // A foreign keyring: still untrusted (72).
    let r = run(&[
        "certificate",
        root.to_str().unwrap(),
        "--anchors",
        &fixture_other_key(),
        "--json",
    ]);
    assert_eq!(r.code, 72, "{}", r.stdout);

    // Tamper an evidence copy: 83 (evidence-digest-mismatch).
    let ev = root.join("evidence/bundle/BUNDLE.yaml");
    let mut bytes = fs::read(&ev).unwrap();
    bytes[0] ^= 0x01;
    fs::write(&ev, bytes).unwrap();
    let r = run(&[
        "certificate",
        root.to_str().unwrap(),
        "--anchors",
        &pubkey,
        "--json",
    ]);
    assert_eq!(r.code, 83, "{}", r.stdout);
    assert!(
        r.stdout.contains("evidence-digest-mismatch"),
        "{}",
        r.stdout
    );
    let clean = completion_fixture(&dir, "cert-clean");
    fs::copy(clean.join("evidence/bundle/BUNDLE.yaml"), &ev).unwrap();

    // Tamper a signature arm: 71.
    let sig = root.join("signatures/completion.json.asc");
    let text = fs::read_to_string(&sig).unwrap();
    let tampered = text.replace(
        "-----END PGP SIGNATURE-----",
        "AAAA\n-----END PGP SIGNATURE-----",
    );
    fs::write(&sig, tampered).unwrap();
    let r = run(&[
        "certificate",
        root.to_str().unwrap(),
        "--anchors",
        &pubkey,
        "--json",
    ]);
    assert_eq!(r.code, 71, "{}", r.stdout);
    let r = fs::copy(clean.join("signatures/completion.json.asc"), &sig);
    assert!(r.is_ok());

    // A missing arm file: 71 (signature-arm-missing).
    let arm = root.join("signatures/completion.json.sha256.asc");
    fs::remove_file(&arm).unwrap();
    let r = run(&["certificate", root.to_str().unwrap(), "--anchors", &pubkey]);
    assert_eq!(r.code, 71, "{}", r.stderr);
    assert!(r.stderr.contains("signature-arm-missing"), "{}", r.stderr);

    // An unexpected extra file: 83.
    let extra = completion_fixture(&dir, "cert-extra");
    fs::write(extra.join("stray.txt"), b"stray").unwrap();
    let r = run(&["certificate", extra.to_str().unwrap(), "--anchors", &pubkey]);
    assert_eq!(r.code, 83, "{}", r.stderr);
    assert!(r.stderr.contains("unexpected-file"), "{}", r.stderr);

    // Archive round-trip.
    let clean2 = completion_fixture(&dir, "cert-archive");
    let archive = dir.join("cert.tar.gz");
    tar_gz_tree(&clean2, &archive);
    let r = run(&[
        "certificate",
        archive.to_str().unwrap(),
        "--anchors",
        &pubkey,
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

// -------------------------------------------------------------------- verdict

fn verdict_doc(evidence: &[(&str, String)]) -> Value {
    let evidence_rows = evidence
        .iter()
        .map(|(name, sha)| obj(vec![("name", s(name)), ("sha256", s(sha))]))
        .collect();
    obj(vec![
        ("schema_version", Value::Number("1".into())),
        ("kind", s("reproducibility")),
        ("id", s("repro-1")),
        ("created_at", s("2026-12-30T00:00:00Z")),
        (
            "subject",
            Value::Array(vec![obj(vec![
                ("kind", s("tag")),
                ("ref", s("v2.8.112")),
                ("commit", s(&"12".repeat(20))),
            ])]),
        ),
        (
            "inputs",
            obj(vec![
                ("runner", s("github-actions ubuntu-24.04")),
                ("toolchain", s("rust 1.88 + ruby 3.4.2")),
                ("os", s("linux")),
                ("triplet", s("x86_64-linux")),
                ("tebako_version", s("2.8.112")),
                ("source_commit", s(&"12".repeat(20))),
            ]),
        ),
        (
            "result",
            obj(vec![
                ("status", s("pass")),
                (
                    "checks",
                    Value::Array(vec![obj(vec![
                        ("name", s("reproducible-press")),
                        ("status", s("pass")),
                        ("detail", s("image bytes are deterministic")),
                    ])]),
                ),
            ]),
        ),
        ("evidence", Value::Array(evidence_rows)),
        ("signature", obj(vec![("signed", Value::Bool(false))])),
    ])
}

fn verdict_fixture(dir: &Path, tag: &str) -> PathBuf {
    let root = dir.join(tag);
    fs::create_dir_all(&root).unwrap();
    let evidence = b"evidence bytes\n";
    fs::write(root.join("repro.json"), evidence).unwrap();
    let sha = sha256_hex(evidence);
    let doc = verdict_doc(&[("repro.json", sha)]);
    fs::write(
        root.join("repro.verdict.json"),
        tebako_json::to_string(&doc),
    )
    .unwrap();
    root
}

#[test]
fn verdict_passes_clean_and_fails_tampered_or_missing_evidence() {
    let dir = scratch("verdict");
    let root = verdict_fixture(&dir, "v");
    let r = run(&["verdict", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));
    assert_eq!(
        doc.find("result").unwrap().find("verified"),
        Some(&Value::Number("1".into()))
    );

    // Tamper the evidence: 83.
    fs::write(root.join("repro.json"), b"tampered\n").unwrap();
    let r = run(&["verdict", root.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 83, "{}", r.stdout);
    assert!(
        r.stdout.contains("evidence-digest-mismatch"),
        "{}",
        r.stdout
    );

    // Missing evidence: 83.
    fs::remove_file(root.join("repro.json")).unwrap();
    let r = run(&["verdict", root.to_str().unwrap()]);
    assert_eq!(r.code, 83, "{}", r.stderr);
    assert!(r.stderr.contains("evidence-missing"), "{}", r.stderr);

    // A malformed verdict: 65.
    fs::write(root.join("repro.verdict.json"), b"{not json").unwrap();
    let r = run(&["verdict", root.to_str().unwrap()]);
    assert_eq!(r.code, 65);
    let _ = fs::remove_dir_all(&dir);
}

// -------------------------------------------------------- signed (rnp) cases

#[cfg(not(windows))]
mod signed {
    use super::*;

    fn rnp_ctx() -> rnp::Context {
        rnp::Context::new().expect("ctx")
    }

    /// A v4 Ed25519 signing key: (public armored, secret armored, fingerprint).
    fn v4_key(userid: &str) -> (Vec<u8>, Vec<u8>, String) {
        let ctx = rnp_ctx();
        let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
            .hash(rnp::Hash::Sha256)
            .userid(userid)
            .add_usage(rnp::KeyUsage::Sign)
            .build(&ctx)
            .expect("v4 key mint");
        let fp = key.fingerprint().expect("fingerprint");
        let public = key
            .export(
                rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS,
            )
            .unwrap();
        let secret = key
            .export(
                rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS,
            )
            .unwrap();
        (public, secret, fp)
    }

    fn sign(secret: &[u8], fingerprint: &str, data: &[u8]) -> Vec<u8> {
        let ctx = rnp_ctx();
        ctx.load_keys(
            rnp::KeyringFormat::Gpg,
            secret,
            rnp::LoadSaveFlags::PUBLIC | rnp::LoadSaveFlags::SECRET,
        )
        .expect("load key");
        let key = ctx
            .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
            .expect("find")
            .expect("key");
        rnp::sign_detached(&ctx, data, &key).expect("sign")
    }

    fn keyid_of(fp: &str) -> String {
        if fp.len() == 40 {
            fp[fp.len() - 16..].to_ascii_lowercase()
        } else {
            fp[..16].to_ascii_lowercase()
        }
    }

    #[test]
    fn signature_subcommand_trusted_tampered_untrusted_missing() {
        let dir = scratch("signature");
        let (public, secret, fp) = v4_key("signature test <sig@tebako.invalid>");
        let keyring = dir.join("keyring.asc");
        fs::write(&keyring, &public).unwrap();
        let artifact = dir.join("probe-1.0.0.tfs");
        fs::write(&artifact, b"artifact bytes").unwrap();
        let sig = sign(&secret, &fp, b"artifact bytes");
        fs::write(dir.join("probe-1.0.0.tfs.asc"), &sig).unwrap();

        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        let doc = json_of(&r);
        assert_eq!(doc.find("ok"), Some(&Value::Bool(true)));
        let result = doc.find("result").unwrap();
        assert_eq!(result.find("state"), Some(&s("trusted")));
        let arms = match result.find("arms") {
            Some(Value::Array(a)) => a,
            _ => panic!("arms array"),
        };
        assert_eq!(arms.len(), 1);
        assert_eq!(arms[0].find("arm"), Some(&s("classical")));
        assert_eq!(arms[0].find("keyid"), Some(&s(&keyid_of(&fp))));
        assert_eq!(arms[0].find("algorithm"), Some(&s("EdDSALegacy")));

        // Explicit signature path.
        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            dir.join("probe-1.0.0.tfs.asc").to_str().unwrap(),
        ]);
        assert_eq!(r.code, 0, "{}", r.stderr);

        // A tampered artifact: 71.
        fs::write(&artifact, b"artifact bytez").unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 71, "{}", r.stdout);
        let doc = json_of(&r);
        assert_eq!(
            doc.find("result").unwrap().find("state"),
            Some(&s("invalid"))
        );
        fs::write(&artifact, b"artifact bytes").unwrap();

        // A different keyring: the signer is untrusted — 72.
        let (other_public, _other_secret, _other_fp) =
            v4_key("other signer <other@tebako.invalid>");
        let other_keyring = dir.join("other.asc");
        fs::write(&other_keyring, &other_public).unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            other_keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 72, "{}", r.stdout);
        let doc = json_of(&r);
        assert_eq!(
            doc.find("result").unwrap().find("state"),
            Some(&s("untrusted"))
        );

        // No signature file at all: 71.
        fs::remove_file(dir.join("probe-1.0.0.tfs.asc")).unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 71, "{}", r.stdout);
        assert!(r.stdout.contains("signature-missing"), "{}", r.stdout);

        // Without --keyring: usage (64).
        let r = run(&["signature", artifact.to_str().unwrap()]);
        assert_eq!(r.code, 64);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn signature_verifies_both_arms_of_a_v6_dual_mode_key() {
        let dir = scratch("signature-pqc");
        let ctx = rnp_ctx();
        let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
            .userid("dual-mode cli <dual-cli@tebako.invalid>")
            .hash(rnp::Hash::Sha256)
            .add_usage(rnp::KeyUsage::Certify)
            .v6()
            .build(&ctx)
            .expect("v6 primary");
        let primary_fp = primary.fingerprint().unwrap();
        rnp::SubkeyBuilder::new_pqc(rnp::PqcAlgorithm::MlDsa65Ed25519)
            .add_usage(rnp::KeyUsage::Sign)
            .build(&ctx, &primary)
            .expect("composite arm");
        rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
            .add_usage(rnp::KeyUsage::Sign)
            .build(&ctx, &primary)
            .expect("classical arm");
        let primary = ctx
            .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
            .unwrap()
            .unwrap();
        let public = primary
            .export(
                rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS,
            )
            .unwrap();
        let secret = primary
            .export(
                rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS,
            )
            .unwrap();
        let mut classical_fp = String::new();
        let mut pqc_fp = String::new();
        for sub in primary.subkeys().unwrap() {
            let fp = sub.fingerprint().unwrap();
            let alg = sub.alg().map(|a| a.to_string()).unwrap_or_default();
            if alg.eq_ignore_ascii_case("ML-DSA-65+ED25519") {
                pqc_fp = fp;
            } else {
                classical_fp = fp;
            }
        }
        assert!(!classical_fp.is_empty() && !pqc_fp.is_empty());
        let keyring = dir.join("dual.asc");
        fs::write(&keyring, &public).unwrap();
        let artifact = dir.join("payload.tfs");
        fs::write(&artifact, b"dual-arm artifact").unwrap();
        let classical_sig = sign(&secret, &classical_fp, b"dual-arm artifact");
        let pqc_sig = sign(&secret, &pqc_fp, b"dual-arm artifact");
        fs::write(dir.join("payload.tfs.asc"), &classical_sig).unwrap();
        fs::write(dir.join("payload.tfs.pqc.asc"), &pqc_sig).unwrap();

        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        let doc = json_of(&r);
        let result = doc.find("result").unwrap();
        assert_eq!(result.find("state"), Some(&s("trusted")));
        let arms = match result.find("arms") {
            Some(Value::Array(a)) => a.clone(),
            _ => panic!("arms"),
        };
        assert_eq!(arms.len(), 2, "{}", r.stdout);
        let algorithms: Vec<String> = arms
            .iter()
            .map(|a| {
                a.find("algorithm")
                    .and_then(Value::as_string)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        assert!(
            algorithms.contains(&"ML-DSA-65+Ed25519".to_string()),
            "{algorithms:?}"
        );
        assert!(
            algorithms.contains(&"EdDSALegacy".to_string()),
            "{algorithms:?}"
        );

        // Corrupt the PQC arm: the declared arm fails and there is no
        // silent fallback — 71.
        let mut pqc_binary = fs::read(dir.join("payload.tfs.pqc.asc")).unwrap();
        let last = pqc_binary.len() - 1;
        pqc_binary[last] = if pqc_binary[last] == b'A' { b'B' } else { b'A' };
        fs::write(dir.join("payload.tfs.pqc.asc"), pqc_binary).unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            keyring.to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 71, "{}", r.stdout);
        let doc = json_of(&r);
        assert_eq!(
            doc.find("result").unwrap().find("state"),
            Some(&s("invalid"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn anchors_pin_signers_and_reject_unknown_pins() {
        let dir = scratch("anchors");
        let (public, secret, fp) = v4_key("anchor signer <anchor@tebako.invalid>");
        let keyfile = dir.join("signer.asc");
        fs::write(&keyfile, &public).unwrap();
        let artifact = dir.join("artifact.bin");
        fs::write(&artifact, b"payload").unwrap();
        fs::write(dir.join("artifact.bin.asc"), sign(&secret, &fp, b"payload")).unwrap();

        // A missing --keyring file is a named I/O failure (74).
        let r = run(&[
            "signature",
            "--keyring",
            dir.join("missing.asc").to_str().unwrap(),
            artifact.to_str().unwrap(),
        ]);
        assert_eq!(r.code, 74, "{}", r.stderr);

        // --anchors directory carrying the public key: the trust set
        // includes it (signature uses --keyring; anchors also load).
        let anchors_dir = dir.join("anchors");
        fs::create_dir_all(&anchors_dir).unwrap();
        fs::write(anchors_dir.join("signer.asc"), &public).unwrap();
        // A pinned fingerprint matching the anchor key is accepted.
        fs::write(anchors_dir.join("pins.txt"), format!("{fp}\n")).unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            anchor_keyring(&dir, &public).to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--anchors",
            anchors_dir.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        let doc = json_of(&r);
        let trust = doc.find("trust").unwrap();
        assert!(
            tebako_json::to_string(trust).contains(&fp.to_ascii_uppercase()),
            "anchor fingerprint recorded in trust"
        );

        // An unknown pin fails closed: 72.
        let bad_anchors = dir.join("bad-anchors");
        fs::create_dir_all(&bad_anchors).unwrap();
        fs::write(
            bad_anchors.join("pins.txt"),
            format!("{}\n", "00".repeat(20)),
        )
        .unwrap();
        let r = run(&[
            "signature",
            "--keyring",
            anchor_keyring(&dir, &public).to_str().unwrap(),
            artifact.to_str().unwrap(),
            "--anchors",
            bad_anchors.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 72, "{}", r.stdout);
        assert!(
            r.stdout.contains("matches no embedded root"),
            "{}",
            r.stdout
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn anchor_keyring(dir: &Path, public: &[u8]) -> PathBuf {
        let path = dir.join("trusted-keyring.asc");
        fs::write(&path, public).unwrap();
        path
    }

    #[test]
    fn signed_verdict_verifies_with_anchors() {
        let dir = scratch("signed-docs");
        let (public, secret, fp) = v4_key("doc signer <doc@tebako.invalid>");
        let keyfile = dir.join("signer.asc");
        fs::write(&keyfile, &public).unwrap();

        // -- signed verdict: verdict.json + evidence + verdict.json.asc
        let vdir = dir.join("verdict");
        fs::create_dir_all(&vdir).unwrap();
        let evidence = b"repro evidence\n";
        fs::write(vdir.join("repro.json"), evidence).unwrap();
        let sha = sha256_hex(evidence);
        let mut doc = verdict_doc(&[("repro.json", sha)]);
        // set signature.signed = true with a classical arm
        let signed_sig = obj(vec![
            ("signed", Value::Bool(true)),
            (
                "classical",
                obj(vec![
                    ("asc", s("repro.verdict.json.asc")),
                    ("keyid", s(&keyid_of(&fp))),
                ]),
            ),
        ]);
        if let Value::Object(members) = &mut doc {
            for (k, v) in members.iter_mut() {
                if k == "signature" {
                    *v = signed_sig.clone();
                }
            }
        }
        let verdict_bytes = tebako_json::to_string(&doc).into_bytes();
        fs::write(vdir.join("repro.verdict.json"), &verdict_bytes).unwrap();
        fs::write(
            vdir.join("repro.verdict.json.asc"),
            sign(&secret, &fp, &verdict_bytes),
        )
        .unwrap();
        let r = run(&[
            "verdict",
            vdir.to_str().unwrap(),
            "--anchors",
            keyfile.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        // Without the anchor: the signer is untrusted — 72.
        let r = run(&["verdict", vdir.to_str().unwrap(), "--json"]);
        assert_eq!(r.code, 72, "{}", r.stdout);
        assert!(r.stdout.contains("signature-untrusted"), "{}", r.stdout);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn signed_compliance_bundle_verifies_with_anchors() {
        let dir = scratch("signed-compliance");
        let fx = compliance_fixture(&dir, "bundle");
        let (public, secret, fp) = v4_key("compliance signer <comp@tebako.invalid>");
        let keyfile = dir.join("signer.asc");
        fs::write(&keyfile, &public).unwrap();
        let keyid = keyid_of(&fp);
        // Sign compliance.json, every evidence file and every sidecar.
        let manifest =
            tebako_json::parse(&fs::read_to_string(fx.dir.join("compliance.json")).unwrap())
                .unwrap();
        let mut targets: Vec<String> = vec!["compliance.json".to_string()];
        for item in match manifest.find("evidence") {
            Some(Value::Array(a)) => a,
            _ => panic!("evidence"),
        } {
            targets.push(
                item.find("path")
                    .and_then(Value::as_string)
                    .unwrap()
                    .to_string(),
            );
        }
        for item in match manifest.find("signatures").and_then(|s| s.find("sidecars")) {
            Some(Value::Array(a)) => a,
            _ => panic!("sidecars"),
        } {
            targets.push(
                item.find("path")
                    .and_then(Value::as_string)
                    .unwrap()
                    .to_string(),
            );
        }
        let mut arms = Vec::new();
        for target in &targets {
            let sig = sign(&secret, &fp, &fs::read(fx.dir.join(target)).unwrap());
            let arm_path = format!("signatures/{target}.asc");
            fs::create_dir_all(Path::new(&fx.dir.join(&arm_path)).parent().unwrap()).unwrap();
            fs::write(fx.dir.join(&arm_path), sig).unwrap();
            arms.push(obj(vec![
                ("path", s(&arm_path)),
                ("arm", s("classical")),
                ("keyid", s(&keyid)),
                ("covers", s(target)),
            ]));
        }
        let mut updated =
            tebako_json::parse(&fs::read_to_string(fx.dir.join("compliance.json")).unwrap())
                .unwrap();
        if let Value::Object(members) = &mut updated {
            for (k, v) in members.iter_mut() {
                match k.as_str() {
                    "signed" => *v = Value::Bool(true),
                    "signer" => *v = obj(vec![("keyid", s(&keyid)), ("pqc_keyid", Value::Null)]),
                    "signatures" => {
                        if let Value::Object(sig_members) = v {
                            for (sk, sv) in sig_members.iter_mut() {
                                if sk == "arms" {
                                    *sv = Value::Array(arms.clone());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        fs::write(
            fx.dir.join("compliance.json"),
            tebako_json::to_string(&updated),
        )
        .unwrap();
        // Re-sign compliance.json after the update? The arms cover the
        // pre-update bytes; sign again so the manifest matches the arms.
        let final_bytes = tebako_json::to_string(&updated).into_bytes();
        // The arms list does not cover compliance.json in the new bytes
        // until we rewrite its signature too: sign the final bytes.
        let sig = sign(&secret, &fp, &final_bytes);
        fs::write(fx.dir.join("signatures/compliance.json.asc"), sig).unwrap();

        let r = run(&[
            "compliance",
            fx.dir.to_str().unwrap(),
            "--anchors",
            keyfile.to_str().unwrap(),
            "--json",
        ]);
        assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
        let doc = json_of(&r);
        let result = doc.find("result").unwrap();
        assert_eq!(result.find("signed"), Some(&Value::Bool(true)));
        assert_eq!(
            result.find("signatures_verified"),
            Some(&Value::Number(arms.len().to_string()))
        );
        // Without anchors the signer is untrusted: 71.
        let r = run(&["compliance", fx.dir.to_str().unwrap(), "--json"]);
        assert_eq!(r.code, 71, "{}", r.stdout);
        assert!(r.stdout.contains("untrusted"), "{}", r.stdout);
        let _ = fs::remove_dir_all(&dir);
    }
}

// ----------------------------------------------------------------- policy

#[test]
fn policy_allows_a_verified_bundle_and_denies_the_declared_requirements() {
    let dir = scratch("policy");
    let fx = compliance_fixture(&dir, "bundle");

    // no requirements: the bundle's own verification is the gate → allow
    let r = run(&["policy", fx.dir.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(
        result.find("policy_summary_schema"),
        Some(&Value::Number("1".into()))
    );
    assert_eq!(result.find("decision"), Some(&s("allow")));
    assert_eq!(result.find("exit_code"), Some(&Value::Number("0".into())));
    assert_eq!(
        result.find("bundle").unwrap().find("verified"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        result.find("policy").unwrap().find("id"),
        Some(&s("tebako-compliance"))
    );
    let checks = match result.find("checks").unwrap() {
        Value::Array(items) => items.clone(),
        other => panic!("checks is not an array: {other:?}"),
    };
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].find("id"), Some(&s("bundle_integrity")));
    assert_eq!(checks[0].find("status"), Some(&s("pass")));

    // require_signed + require_cbom on the unsigned, CBOM-less fixture → deny
    let out = dir.join("policy-out.json");
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--require-signed",
        "--require-cbom",
        "--require-provenance",
        "synthesized",
        "--out",
        out.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("decision"), Some(&s("deny")));
    assert_eq!(result.find("exit_code"), Some(&Value::Number("83".into())));
    let reasons = tebako_json::to_string(result.find("deny_reasons").unwrap());
    assert!(reasons.contains("require_signed"), "{reasons}");
    assert!(reasons.contains("require_cbom"), "{reasons}");
    let checks = match result.find("checks").unwrap() {
        Value::Array(items) => items.clone(),
        other => panic!("checks is not an array: {other:?}"),
    };
    // bundle_integrity + the three declared requirements
    assert_eq!(checks.len(), 4);
    let by_id = |id: &str| {
        checks
            .iter()
            .find(|c| c.find("id").and_then(|v| v.as_string()).as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no check {id}"))
            .clone()
    };
    assert_eq!(by_id("bundle_integrity").find("status"), Some(&s("pass")));
    assert_eq!(by_id("require_signed").find("status"), Some(&s("fail")));
    assert_eq!(by_id("require_cbom").find("status"), Some(&s("fail")));
    assert_eq!(by_id("require_provenance").find("status"), Some(&s("pass")));

    // the --out document is the same summary, written for the deny too
    let on_disk = tebako_json::parse(&fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(on_disk.find("decision"), Some(&s("deny")));
    assert_eq!(
        on_disk.find("policy_summary_schema"),
        Some(&Value::Number("1".into()))
    );

    // an unverified bundle is always a deny — requirements never rescue it
    let tampered = fx.dir.join("sbom.cdx.json");
    let mut text = fs::read_to_string(&tampered).unwrap();
    text.push(' ');
    fs::write(&tampered, text).unwrap();
    let r = run(&["policy", fx.dir.to_str().unwrap(), "--json"]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("decision"), Some(&s("deny")));
    assert_eq!(
        result.find("bundle").unwrap().find("verified"),
        Some(&Value::Bool(false))
    );
    let reasons = tebako_json::to_string(result.find("deny_reasons").unwrap());
    assert!(reasons.contains("bundle_integrity"), "{reasons}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn policy_refuses_a_malformed_requirement_value() {
    let dir = scratch("policy-usage");
    let fx = compliance_fixture(&dir, "bundle");
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--require-provenance",
        "invented",
    ]);
    assert_eq!(r.code, 64, "{}\n{}", r.stdout, r.stderr);
    let r = run(&["policy", fx.dir.to_str().unwrap(), "--max-affected", "many"]);
    assert_eq!(r.code, 64, "{}\n{}", r.stdout, r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn policy_reflects_a_refreshed_advisory_ledger_offline() {
    let dir = scratch("policy-advisories");
    let fx = compliance_fixture(&dir, "bundle");

    // The bundle's own advisory snapshot is empty: require-no-affected allows.
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--require-no-affected",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("decision"), Some(&s("allow")));
    assert_eq!(result.find("advisory_refresh"), Some(&Value::Null));

    // A refreshed advisory ledger (the air-gap host's applied snapshot)
    // naming an installed component with an open advisory: the gate now
    // denies — the refreshed state, evaluated offline.
    let snapshot_dir = dir.join("advisories");
    fs::create_dir_all(&snapshot_dir).unwrap();
    let ledger = snapshot_dir.join("advisory-ledger.yaml");
    fs::write(
        &ledger,
        "schema_version: 1\nentries:\n  - id: CVE-2026-7777\n    component: rack\n    pin: \"3.1.0\"\n    severity: high\n    status: open\n    remediation: upgrade rack to 3.2.0\n",
    )
    .unwrap();
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--require-no-affected",
        "--advisories",
        ledger.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("decision"), Some(&s("deny")));
    // The bundle's own observations are unchanged; the refresh block and
    // the advisory gates carry the refreshed derivation.
    assert_eq!(
        result
            .find("observations")
            .unwrap()
            .find("vex")
            .unwrap()
            .find("affected"),
        Some(&Value::Number("0".into()))
    );
    let refresh = result.find("advisory_refresh").unwrap();
    assert_eq!(
        refresh.find("advisory_entries"),
        Some(&Value::Number("1".into()))
    );
    assert_eq!(
        refresh.find("vex").unwrap().find("affected"),
        Some(&Value::Number("1".into()))
    );
    let checks = match result.find("checks").unwrap() {
        Value::Array(items) => items.clone(),
        other => panic!("checks is not an array: {other:?}"),
    };
    let by_id = |id: &str| {
        checks
            .iter()
            .find(|c| c.find("id").and_then(|v| v.as_string()).as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no check {id}"))
            .clone()
    };
    assert_eq!(by_id("bundle_integrity").find("status"), Some(&s("pass")));
    assert_eq!(by_id("advisory_refresh").find("status"), Some(&s("pass")));
    assert_eq!(
        by_id("require_no_affected").find("status"),
        Some(&s("fail"))
    );
    assert!(
        by_id("require_no_affected")
            .find("detail")
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .contains("1 affected"),
        "{checks:?}"
    );

    // The directory spelling (the applied snapshot dir) resolves its
    // advisory-ledger.yaml and gives the same decision.
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--require-no-affected",
        "--advisories",
        snapshot_dir.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);
    let dir_doc = json_of(&r);
    assert_eq!(
        dir_doc
            .find("result")
            .unwrap()
            .find("advisory_refresh")
            .unwrap()
            .find("vex")
            .unwrap()
            .find("affected"),
        Some(&Value::Number("1".into()))
    );

    // A refreshed ledger that does not parse fails the refresh check by
    // name — a deny, never a silent pass.
    let broken = dir.join("broken-ledger.yaml");
    fs::write(&broken, "entries: not-a-list\n").unwrap();
    let r = run(&[
        "policy",
        fx.dir.to_str().unwrap(),
        "--advisories",
        broken.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let reasons = tebako_json::to_string(doc.find("result").unwrap().find("deny_reasons").unwrap());
    assert!(reasons.contains("advisory_refresh"), "{reasons}");

    let _ = fs::remove_dir_all(&dir);
}
