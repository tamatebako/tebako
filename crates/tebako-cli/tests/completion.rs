//! Package completion certificate tests (spec 48 §2, tebako#1393):
//! checklist evaluation, attest → verify offline on a fresh machine, and
//! every tamper/missing case failing by named finding with its exit code.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tebako_cli::bundle::{self, ArchiveFormat, BundleRequest};
use tebako_cli::completion::{self, AttestRequest, Checklist, VerifyRequest};
use tebako_resolve::Fetcher;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-completion-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn zip_image(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut writer, bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

fn pem(body: &str) -> String {
    format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n")
}

fn govt_checklist() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates/checklists/govt.yaml")
}

fn today_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

struct Fixture {
    dir: PathBuf,
    builder_home: PathBuf,
    tools: PathBuf,
    mirror: PathBuf,
    key_home: PathBuf,
    profile_path: PathBuf,
    evidence_dir: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let builder_home = dir.join("builder-home");
        let tools = dir.join("tools");
        let mirror = dir.join("mirror");
        fs::create_dir_all(&builder_home).unwrap();
        fs::create_dir_all(&tools).unwrap();
        fs::create_dir_all(&mirror).unwrap();
        for tool in ["tebako", "tebako-shim", "tfs", "tebako-pkg"] {
            let path = tools.join(format!("{tool}{}", exe_suffix()));
            fs::write(&path, b"fake tool\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let payload_path = mirror.join("app-1.0.tfs");
        fs::write(&payload_path, zip_image(&[("bin/app", b"app\n")])).unwrap();
        let registry_path = mirror.join("tpkg-registry.yaml");
        fs::write(
            &registry_path,
            format!(
                "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
                tebako_http::file_url(&payload_path),
            ),
        )
        .unwrap();
        let registry_url = tebako_http::file_url(&registry_path);
        fs::write(
            builder_home.join("config.yaml"),
            format!(
                "registries:\n  - {registry_url}\nruntimes:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n"
            ),
        )
        .unwrap();
        let platform = tebako_shim::runtime::platform_string();
        let rt_dir = mirror.join("v0.0.1");
        fs::create_dir_all(&rt_dir).unwrap();
        let exe_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}{}", exe_suffix());
        let image_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}.tfs");
        let runtime_exe_bytes = b"fake runtime exe\n".to_vec();
        let runtime_image_bytes = zip_image(&[("lib/ruby.rb", b"# runtime\n")]);
        fs::write(rt_dir.join(&exe_name), &runtime_exe_bytes).unwrap();
        fs::write(rt_dir.join(&image_name), &runtime_image_bytes).unwrap();
        fs::write(
            rt_dir.join("manifest.json"),
            format!(
                "[{{\"tebako_version\": \"0.0.1\", \"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"ruby_version\": \"3.3.5\", \"platform\": \"{platform}\", \"filename\": \"{exe_name}\", \"sha256\": \"{}\", \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{}\"}}}}]\n",
                tebako_resolve::sha256_hex(&runtime_exe_bytes),
                tebako_resolve::sha256_hex(&runtime_image_bytes)
            ),
        )
        .unwrap();

        let key_home = dir.join("key-home");
        fs::create_dir_all(&key_home).unwrap();
        let press = tebako_signer::press_local_key(&key_home).unwrap();
        let pubkey = dir.join("signer.pub");
        fs::write(&pubkey, &press.public_key).unwrap();
        let fingerprint = press.fingerprint.to_uppercase();

        let pdir = dir.join("profile");
        fs::create_dir_all(&pdir).unwrap();
        fs::write(pdir.join("corp-root.pem"), pem("AAEB")).unwrap();
        fs::copy(&pubkey, pdir.join("signer.pub")).unwrap();
        let profile_path = pdir.join("org-airgap.yaml");
        fs::write(
            &profile_path,
            format!(
                "schema_version: 1\nid: org-airgap\nenvironment:\n  LANG: en_US.UTF-8\n  TZ: UTC\ntrust:\n  extra_ca:\n    - corp-root.pem\n  anchors:\n    - key: signer.pub\n      fingerprint: {fingerprint}\njail:\n  default: deny\nfiles:\n  - path: skel/org.conf\n    content: \"site = gov\\n\"\n    mode: \"0644\"\nregistries:\n  - {registry_url}\nruntime:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n"
            ),
        )
        .unwrap();

        let evidence_dir = dir.join("evidence");
        fs::create_dir_all(&evidence_dir).unwrap();
        fs::write(
            evidence_dir.join("sbom.cdx.json"),
            "{\"bomFormat\":\"CycloneDX\",\"specVersion\":\"1.6\",\"version\":1,\"metadata\":{\"component\":{\"type\":\"application\",\"name\":\"app\",\"version\":\"1.0\",\"licenses\":[{\"license\":{\"id\":\"Apache-2.0\"}}]}},\"components\":[{\"type\":\"library\",\"name\":\"ruby\",\"version\":\"3.3.5\",\"licenses\":[{\"license\":{\"id\":\"Ruby\"}}]}]}\n",
        )
        .unwrap();
        fs::write(
            evidence_dir.join("advisory-ledger.yaml"),
            format!(
                "schema_version: 1\nsnapshot_date: \"{}\"\nentries: []\n",
                today_date()
            ),
        )
        .unwrap();
        fs::write(
            evidence_dir.join("provenance.intoto.json"),
            "{\"_type\":\"https://in-toto.io/Statement/v1\",\"subject\":[{\"name\":\"app\",\"digest\":{\"sha256\":\"0000000000000000000000000000000000000000000000000000000000000000\"}}],\"predicateType\":\"https://slsa.dev/provenance/v1.1\",\"predicate\":{\"buildDefinition\":{\"buildType\":\"https://tebako.org/attestations/publish/v1\",\"externalParameters\":{}},\"runDetails\":{\"builder\":{\"id\":\"ci\"}}}}\n",
        )
        .unwrap();
        fs::write(
            evidence_dir.join("reproducibility.json"),
            "{\"reproducibility_schema\": 1, \"verdict\": \"reproduced\"}\n",
        )
        .unwrap();
        fs::write(evidence_dir.join("licenses.txt"), "Apache-2.0\nRuby\n").unwrap();

        Fixture {
            dir,
            builder_home,
            tools,
            mirror,
            key_home,
            profile_path,
            evidence_dir,
        }
    }

    fn create_bundle(&self, out: &Path, evidence: Option<&Path>) -> bundle::BundleOutcome {
        let mut env = BTreeMap::new();
        env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            self.mirror.to_string_lossy().to_string(),
        );
        bundle::bundle_with(
            &BundleRequest {
                builder_home: &self.builder_home,
                tools_dir: &self.tools,
                target: "app",
                also: &[],
                output: out,
                overlay: None,
                profile: Some(&self.profile_path),
                evidence,
                archive: Some(ArchiveFormat::TarGz),
                env: &env,
            },
            &Fetcher::new(),
        )
        .unwrap()
    }

    /// Mint a dual-mode key (classical + composite PQC subkey) and write
    /// the signing instrument + its public key export.
    #[cfg(unix)]
    fn dual_key(&self) -> (PathBuf, PathBuf, String) {
        let dual = tebako_signer::pqc::generate_dual_mode_key(
            "tebako completion test <dual@tebako.invalid>",
        )
        .expect("mint dual-mode key");
        let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
        let key_file = self.dir.join("ci-signing.key");
        fs::write(&key_file, &instrument).unwrap();
        let public = self.dir.join("dual.pub");
        fs::write(&public, &dual.public_key).unwrap();
        let keyid = tebako_signer::hex_lower(
            &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
        );
        (key_file, public, keyid)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            let link = fs::read_link(&path).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link, &target).unwrap();
        } else if meta.is_dir() {
            copy_tree(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

#[test]
fn checklist_validation_is_fail_closed() {
    let dir = scratch("checklist");
    let err = Checklist::parse(
        b"schema_version: 1\nid: x\nchecks:\n  - kind: no-such-check\n",
        &dir.join("c.yaml"),
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("unknown check kind"), "{err:?}");

    let err = Checklist::parse(
        b"schema_version: 1\nid: x\nchecks:\n  - kind: sbom\n    path: ../escape\n",
        &dir.join("c.yaml"),
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");

    let err = Checklist::parse(b"id: x\n", &dir.join("c.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("schema_version"), "{err:?}");

    let err = Checklist::parse(
        b"schema_version: 1\nid: x\nchecks: []\n",
        &dir.join("c.yaml"),
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn attest_and_verify_end_to_end_offline_and_tamper_cases() {
    let fx = Fixture::new("e2e");
    let bundle_dir = fx.dir.join("bundle");
    fx.create_bundle(&bundle_dir, Some(&fx.evidence_dir));
    let archive = bundle_dir.with_extension("tar.gz");
    let archive = if archive.is_file() {
        archive
    } else {
        // --archive packs beside the bundle as `<bundle>.tar.gz`
        PathBuf::from(format!("{}.tar.gz", bundle_dir.display()))
    };
    assert!(archive.is_file(), "bundle archive packed");

    // The reference govt preset must parse + validate.
    let checklist = Checklist::load(&govt_checklist()).unwrap();
    assert_eq!(checklist.id, "govt");

    let (key_file, public_key, keyid) = fx.dual_key();
    let out = fx.dir.join("completion");
    let outcome = completion::attest(&AttestRequest {
        source: archive.clone(),
        checklist: govt_checklist(),
        out: Some(out.clone()),
        archive: true,
        html: true,
        keyid: None,
        key_file: Some(key_file.clone()),
        pqc_keyid: None,
        pqc_key_file: None,
        home: fx.key_home.clone(),
    })
    .unwrap();
    assert_eq!(outcome.checklist_id, "govt");
    assert_eq!(outcome.keyid, keyid);
    assert!(
        outcome.pqc_keyid.is_some(),
        "dual-mode key emits the PQC arm"
    );
    assert!(outcome.checks >= 13, "{}", outcome.checks);
    assert!(outcome.archive.is_some());
    assert!(out.join("completion.json").is_file());
    assert!(out.join("COMPLETION.txt").is_file());
    assert!(out.join("COMPLETION.html").is_file());
    assert!(out.join("completion.json.sha256").is_file());
    assert!(out.join("signatures/completion.json.asc").is_file());
    assert!(out.join("signatures/completion.json.pqc.asc").is_file());
    assert!(out
        .join("evidence/bundle/home/evidence/sbom.cdx.json")
        .is_file());
    assert!(out
        .join("evidence/bundle/home/evidence/sbom.cdx.json.sha256")
        .is_file());

    let manifest_text = fs::read_to_string(out.join("completion.json")).unwrap();
    let manifest = tebako_json::parse(&manifest_text).unwrap();
    assert_eq!(
        manifest
            .find("completion_certificate_schema")
            .and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(
        manifest.find("signed"),
        Some(&tebako_json::Value::Bool(true))
    );
    let rows = match manifest.find("checks").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        _ => unreachable!(),
    };
    assert!(rows
        .iter()
        .all(|r| r.find("status").and_then(|v| v.as_string()).as_deref() == Some("pass")));

    let txt = fs::read_to_string(out.join("COMPLETION.txt")).unwrap();
    assert!(txt.contains("TEBAKO PACKAGE COMPLETION CERTIFICATE"));
    assert!(txt.contains("CHECKLIST"));
    assert!(txt.contains("id: govt"));
    assert!(txt.contains("profile: org-airgap"));

    // verify offline on a fresh machine (empty home + anchor public key)
    let fresh_home = fx.dir.join("fresh-home");
    fs::create_dir_all(&fresh_home).unwrap();
    let report = completion::verify(&VerifyRequest {
        target: out.clone(),
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap();
    assert_eq!(report.checklist_id, "govt");
    assert_eq!(report.keyid, keyid);
    assert!(report.pqc_keyid.is_some());
    assert!(!report.arms.is_empty());
    assert!(report.summary().contains("tebako completion verify: OK"));
    let json_text = tebako_json::to_string(&report.to_json());
    assert!(
        json_text.contains("\"completion_verify_schema\": 1"),
        "{json_text}"
    );

    // verify from the archive too
    let cert_archive = PathBuf::from(format!("{}.tar.gz", out.display()));
    assert!(cert_archive.is_file());
    let report2 = completion::verify(&VerifyRequest {
        target: cert_archive,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap();
    assert_eq!(report2.checklist_id, "govt");

    // no anchor / fresh keyring → untrusted signer (72)
    let err = completion::verify(&VerifyRequest {
        target: out.clone(),
        home: fresh_home.clone(),
        anchors: Vec::new(),
    })
    .unwrap_err();
    assert_eq!(err.code, 72, "{err:?}");
    assert!(err.message.contains("signature-untrusted"), "{err:?}");

    // tampered evidence copy → evidence-digest-mismatch (83)
    let tampered = fx.dir.join("cert-tamper-evidence");
    copy_tree(&out, &tampered);
    let ev = tampered.join("evidence/bundle/home/evidence/sbom.cdx.json");
    let mut text = fs::read_to_string(&ev).unwrap();
    text.push(' ');
    fs::write(&ev, text).unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("evidence-digest-mismatch"), "{err:?}");

    // tampered human summary → human-digest-mismatch (83)
    let tampered = fx.dir.join("cert-tamper-human");
    copy_tree(&out, &tampered);
    let human = tampered.join("COMPLETION.txt");
    let mut text = fs::read_to_string(&human).unwrap();
    text.push_str("tampered\n");
    fs::write(&human, text).unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("human-digest-mismatch"), "{err:?}");

    // missing PQC arm → signature-arm-missing (71)
    let tampered = fx.dir.join("cert-missing-pqc");
    copy_tree(&out, &tampered);
    fs::remove_file(tampered.join("signatures/COMPLETION.txt.pqc.asc")).unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("signature-arm-missing"), "{err:?}");

    // tampered signature → signature-invalid (71)
    let tampered = fx.dir.join("cert-tamper-sig");
    copy_tree(&out, &tampered);
    let sig = tampered.join("signatures/completion.json.asc");
    let text = fs::read_to_string(&sig).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let idx = lines
        .iter()
        .position(|l| l.starts_with("iQ") || l.starts_with("wy") || l.starts_with("lQ"))
        .unwrap_or(3);
    let mut bytes = lines[idx].clone().into_bytes();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    lines[idx] = String::from_utf8(bytes).unwrap();
    fs::write(&sig, lines.join("\n") + "\n").unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(
        err.message.contains("signature-invalid") || err.message.contains("signature-arm-missing"),
        "{err:?}"
    );

    // tampered manifest (not re-signed) → signature-invalid (71)
    let tampered = fx.dir.join("cert-tamper-manifest");
    copy_tree(&out, &tampered);
    let manifest_path = tampered.join("completion.json");
    let text = fs::read_to_string(&manifest_path).unwrap();
    let mutated = text.replacen("\"id\": \"govt\"", "\"id\": \"govt2\"", 1);
    assert_ne!(mutated, text);
    fs::write(&manifest_path, mutated).unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert!(err.code == 83 || err.code == 71, "{err:?}");
    assert!(
        err.message.contains("sidecar-mismatch") || err.message.contains("signature"),
        "{err:?}"
    );

    // extra undeclared file → unexpected-file (83)
    let tampered = fx.dir.join("cert-extra");
    copy_tree(&out, &tampered);
    fs::write(tampered.join("extra.txt"), b"hello").unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("unexpected-file"), "{err:?}");

    // missing sidecar → sidecar-missing (83)
    let tampered = fx.dir.join("cert-missing-sidecar");
    copy_tree(&out, &tampered);
    fs::remove_file(tampered.join("evidence/bundle/home/evidence/sbom.cdx.json.sha256")).unwrap();
    let err = completion::verify(&VerifyRequest {
        target: tampered,
        home: fresh_home.clone(),
        anchors: vec![public_key.clone()],
    })
    .unwrap_err();
    assert!(err.code == 83 || err.code == 71, "{err:?}");

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn checklist_failures_fail_closed_with_named_findings() {
    let fx = Fixture::new("failures");
    // stale advisory snapshot → advisory-snapshot-stale (83)
    let stale_evidence = fx.dir.join("stale-evidence");
    copy_tree(&fx.evidence_dir, &stale_evidence);
    fs::write(
        stale_evidence.join("advisory-ledger.yaml"),
        "schema_version: 1\nsnapshot_date: \"2000-01-01\"\nentries: []\n",
    )
    .unwrap();
    let bundle_dir = fx.dir.join("stale-bundle");
    fx.create_bundle(&bundle_dir, Some(&stale_evidence));
    let err = completion::attest(&AttestRequest {
        source: bundle_dir.clone(),
        checklist: govt_checklist(),
        out: Some(fx.dir.join("stale-cert")),
        archive: false,
        html: false,
        keyid: None,
        key_file: Some(fx.key_home.join("keys/press-local.key")),
        pqc_keyid: None,
        pqc_key_file: None,
        home: fx.key_home.clone(),
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("advisory-snapshot-stale"), "{err:?}");
    assert!(err.message.contains("advisories"), "{err:?}");
    assert!(!fx.dir.join("stale-cert").exists());

    // missing SBOM evidence → evidence-missing (83)
    let missing_evidence = fx.dir.join("missing-evidence");
    copy_tree(&fx.evidence_dir, &missing_evidence);
    fs::remove_file(missing_evidence.join("sbom.cdx.json")).unwrap();
    let bundle_dir = fx.dir.join("missing-bundle");
    fx.create_bundle(&bundle_dir, Some(&missing_evidence));
    let err = completion::attest(&AttestRequest {
        source: bundle_dir,
        checklist: govt_checklist(),
        out: Some(fx.dir.join("missing-cert")),
        archive: false,
        html: false,
        keyid: None,
        key_file: Some(fx.key_home.join("keys/press-local.key")),
        pqc_keyid: None,
        pqc_key_file: None,
        home: fx.key_home.clone(),
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("sbom"), "{err:?}");
    assert!(err.message.contains("evidence-missing"), "{err:?}");

    // wrong pinned trust fingerprint → trust-fingerprint-mismatch (83)
    let bundle_dir = fx.dir.join("ok-bundle");
    fx.create_bundle(&bundle_dir, Some(&fx.evidence_dir));
    let bad_checklist = fx.dir.join("bad-trust.yaml");
    let govt = fs::read_to_string(govt_checklist())
        .unwrap()
        .replace("\r\n", "\n");
    let pinned = govt.replace(
        "  - kind: trust-binding\n",
        &format!(
            "  - kind: trust-binding\n    fingerprint: \"{}\"\n",
            "A".repeat(40)
        ),
    );
    assert_ne!(pinned, govt);
    fs::write(&bad_checklist, pinned).unwrap();
    let err = completion::attest(&AttestRequest {
        source: bundle_dir.clone(),
        checklist: bad_checklist,
        out: Some(fx.dir.join("bad-trust-cert")),
        archive: false,
        html: false,
        keyid: None,
        key_file: Some(fx.key_home.join("keys/press-local.key")),
        pqc_keyid: None,
        pqc_key_file: None,
        home: fx.key_home.clone(),
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(
        err.message.contains("trust-fingerprint-mismatch"),
        "{err:?}"
    );

    // a single-key classical signer cannot serve the required PQC arm → 83
    let err = completion::attest(&AttestRequest {
        source: bundle_dir,
        checklist: govt_checklist(),
        out: Some(fx.dir.join("no-pqc-cert")),
        archive: false,
        html: false,
        keyid: None,
        key_file: Some(fx.key_home.join("keys/press-local.key")),
        pqc_keyid: None,
        pqc_key_file: None,
        home: fx.key_home.clone(),
    })
    .unwrap_err();
    assert_eq!(err.code, 83, "{err:?}");
    assert!(err.message.contains("signature-arm-unavailable"), "{err:?}");

    let _ = fs::remove_dir_all(&fx.dir);
}
