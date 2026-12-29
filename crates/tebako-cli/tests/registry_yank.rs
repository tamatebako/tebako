//! Registry row-state tests (spec 04 §2, schema MINOR 13, issue #1353):
//! signed yanked/quarantined rows, the status validator, status-aware
//! resolution (skip with a healthy alternative, named refusal when only a
//! blocked row matches), the `TEBAKO_ALLOW_YANKED` forensic override and
//! the journaled events. Everything runs against `file://` mirrors and
//! temp TEBAKO_HOMEs — no network. The env-mutating legs serialize on one
//! lock (this test binary is dedicated to them).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use tebako_cli::install;
use tebako_resolve::sha256_hex;

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-yank-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn entry_image(bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("payload", options).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

fn toolkit_image(name: &str, version: &str) -> Vec<u8> {
    zip_image_with_manifest(&format!(
        "identity:\n  schema_version: 1\n  kind: toolkit\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n    blob_sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  platforms: universal\n  capabilities: {{exec: false, read: true}}\n"
    ))
}

fn fixture_tree_hash() -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tebako-cli-yank-tree-{}-{n}", std::process::id()));
    let src = dir.join("tree");
    let _ = fs::remove_dir_all(&dir);
    let dest = src.join("app/bin/app");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"#!/bin/sh\n").unwrap();
    let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(&src)).unwrap();
    let rendered = tpkg::render_tree_hash(&digest);
    let _ = fs::remove_dir_all(&dir);
    rendered
}

fn restamp_tree_hash(manifest_yaml: &str, real: &str) -> String {
    let mut out = String::with_capacity(manifest_yaml.len());
    for line in manifest_yaml.lines() {
        if line.trim_start().starts_with("tree_hash:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(&format!("{indent}tree_hash: \"{real}\"\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn zip_image_with_manifest(manifest_yaml: &str) -> Vec<u8> {
    let stamped = restamp_tree_hash(manifest_yaml, &fixture_tree_hash());
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer.write_all(stamped.as_bytes()).unwrap();
    writer.add_directory("app/", options).unwrap();
    writer.add_directory("app/bin/", options).unwrap();
    writer.start_file("app/bin/app", options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

fn cached_ruby_runtimes(home: &Path) {
    for (lv, ver) in [("3.3.5", "0.0.1"), ("3.4.2", "0.3.0")] {
        let platform = tebako_shim::runtime::platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("ruby-{lv}-{ver}-{platform}"));
        fs::create_dir_all(&dir).unwrap();
        let exe = format!(
            "tebako-runtime-{ver}-{lv}-{platform}{}",
            tebako_shim::runtime::exe_suffix()
        );
        fs::write(dir.join(&exe), b"fake ruby runtime exe\n").unwrap();
        let image = entry_image(b"runtime-image");
        let image_name = format!("tebako-runtime-{ver}-{lv}-{platform}.tfs");
        fs::write(dir.join(&image_name), &image).unwrap();
        fs::write(
            dir.join(format!("{image_name}.sha256")),
            format!("{}  {image_name}\n", sha256_hex(&image)),
        )
        .unwrap();
    }
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    mirror: PathBuf,
    shim_binary: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let home = dir.join("home");
        let mirror = dir.join("mirror");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&mirror).unwrap();
        let shim_binary = dir.join("tebako-shim");
        fs::write(&shim_binary, b"#!/bin/sh\n").unwrap();
        cached_ruby_runtimes(&home);
        Fixture {
            dir,
            home,
            mirror,
            shim_binary,
        }
    }

    fn payload(&self, file: &str, bytes: &[u8]) -> String {
        let out = if file.ends_with(".tfs") && !bytes.starts_with(b"PK\x03\x04") {
            entry_image(bytes)
        } else {
            bytes.to_vec()
        };
        fs::write(self.mirror.join(file), out).unwrap();
        tebako_http::file_url(&self.mirror.join(file))
    }

    fn registry(&self, file: &str, yaml: &str) -> String {
        fs::write(self.mirror.join(file), yaml).unwrap();
        tebako_http::file_url(&self.mirror.join(file))
    }

    fn payloads_dir(&self) -> PathBuf {
        self.home.join("payloads")
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.home.join("journal.log")).unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// One app version row (active shorthand; fields appended verbatim).
fn app_row(version: &str, ref_: &str, fields: &str) -> String {
    format!(
        "      - version: {version}\n        platforms: universal\n        release: {{ref: {ref_}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n{fields}"
    )
}

/// A two-row app registry: 1.0 active, 1.1 with `status_fields`.
fn app_registry(ok_ref: &str, bad_ref: &str, status_fields: &str) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n{}{}{}    default: 1.1\n",
        app_row("1.0", ok_ref, ""),
        app_row("1.1", bad_ref, status_fields),
        ""
    )
}

fn yanked_fields(replacement: &str) -> String {
    format!(
        "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: {replacement}\n        effective: 2026-12-28\n"
    )
}

// ---------------------------------------------------------------------
// yanked-only refusal + healthy sibling + skip selection
// ---------------------------------------------------------------------

#[test]
fn yanked_only_install_refuses_by_name_with_advisory_and_replacement() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("yanked-only");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bad-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &app_registry(&ok_ref, &bad_ref, &yanked_fields("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // the exact pin of the yanked row refuses, naming the advisory, the
    // reason and the replacement — never a silent fallback
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("YankedPayload"), "{err:?}");
    assert!(err.message.contains("CVE-2026-99999"), "{err:?}");
    assert!(err.message.contains("malicious payload"), "{err:?}");
    assert!(err.message.contains("replacement: 1.0"), "{err:?}");
    assert!(err.message.contains("TEBAKO_ALLOW_YANKED"), "{err:?}");
    assert!(!fx.payloads_dir().join("app").exists());

    let journal = fx.journal();
    assert!(
        journal.contains("event=yank-refused")
            && journal.contains("payload=app")
            && journal.contains("version=1.1")
            && journal.contains("status=yanked")
            && journal.contains("advisories=CVE-2026-99999"),
        "{journal}"
    );

    // the healthy sibling installs cleanly
    let out = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
}

#[test]
fn a_cached_version_that_is_later_yanked_still_refuses() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("cache-hit-yanked");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bytes");
    // first: 1.1 is healthy and installs into the cache
    let reg_ref = fx.registry("tpkg-registry.yaml", &app_registry(&ok_ref, &bad_ref, ""));
    install::add_registry(&fx.home, &reg_ref).unwrap();
    install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap();
    assert!(fx.payloads_dir().join("app/1.1.tfs").is_file());

    // the publisher then yanks 1.1 in the registry document
    let yanked = fx.registry(
        "tpkg-registry.yaml",
        &app_registry(&ok_ref, &bad_ref, &yanked_fields("1.0")),
    );
    assert!(yanked.ends_with("tpkg-registry.yaml"));
    // the cache hit never bypasses the status check: a named refusal with
    // the advisory/replacement, and the cached artifact is not deleted
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("YankedPayload"), "{err:?}");
    assert!(err.message.contains("CVE-2026-99999"), "{err:?}");
    assert!(fx.payloads_dir().join("app/1.1.tfs").is_file());
}

#[test]
fn quarantined_row_is_skipped_for_a_healthy_alternative_with_a_named_note() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("quarantined-skip");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bytes");
    let fields = "        status: quarantined\n        reason: investigating a report\n        advisories: [CVE-2026-11111]\n        replacement: 1.0\n";
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &app_registry(&ok_ref, &bad_ref, fields),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // the default (1.1, quarantined) is skipped for the healthy 1.0
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    let journal = fx.journal();
    assert!(
        journal.contains("event=yank-skip")
            && journal.contains("version=1.1")
            && journal.contains("status=quarantined"),
        "{journal}"
    );

    // the exact pin still refuses by name
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("QuarantinedPayload"), "{err:?}");
    assert!(err.message.contains("investigating a report"), "{err:?}");
    assert!(err.message.contains("CVE-2026-11111"), "{err:?}");
}

#[test]
fn dependency_edge_skips_quarantined_and_refuses_yanked_only() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("dep-edge");
    // A toolkit registry: 1.3 healthy, 1.4 quarantined.
    let t13 = fx.payload("inkscape-1.3.0.tfs", &toolkit_image("inkscape", "1.3.0"));
    let t14 = fx.payload("inkscape-1.4.0.tfs", &toolkit_image("inkscape", "1.4.0"));
    let fields14 =
        "        status: quarantined\n        reason: under review\n        replacement: 1.3.0\n";
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: inkscape\n    kind: toolkit\n    versions:\n      - version: 1.3.0\n        platforms: universal\n        release: {{ref: {t13}}}\n      - version: 1.4.0\n        platforms: universal\n        release: {{ref: {t14}}}\n{fields14}"
    );
    let inkscape_reg = fx.registry("inkscape-registry.yaml", &yaml);
    install::add_registry(&fx.home, &inkscape_reg).unwrap();

    // an app requiring inkscape >= 1.3 skips the quarantined 1.4 to 1.3
    let app_image = zip_image_with_manifest(
        "identity:\n  schema_version: 1\n  kind: app\n  name: app\n  version: 1.0\n  producer: {tool: tebako, tool_version: 0.15.9}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n    blob_sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n  signing: {state: unsigned}\n  encryption: {state: none}\nprovides:\n  entrypoints:\n    - name: app\n      path: /app/bin/app\n      runtime_requirement: {engine: ruby, constraint: \">= 3.1\"}\n  platforms: universal\n  capabilities: {exec: true, read: true}\nrequires:\n  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &format!(
            "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {app_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
        ),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    assert!(
        fx.payloads_dir().join("inkscape/1.3.0.tfs").is_file(),
        "the healthy 1.3.0 was installed instead of the quarantined 1.4.0"
    );
    assert!(!fx.payloads_dir().join("inkscape/1.4.0.tfs").exists());
    let journal = fx.journal();
    assert!(
        journal.contains("event=yank-skip")
            && journal.contains("payload=inkscape")
            && journal.contains("version=1.4.0"),
        "{journal}"
    );
}

// ---------------------------------------------------------------------
// TEBAKO_ALLOW_YANKED forensic override (env-mutating legs)
// ---------------------------------------------------------------------

#[test]
fn allow_yanked_override_resolves_forensically_and_fails_closed_on_garbage() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("override");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bad-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &app_registry(&ok_ref, &bad_ref, &yanked_fields("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // a malformed override fails closed (usage class), never a guess
    std::env::set_var("TEBAKO_ALLOW_YANKED", "maybe");
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    std::env::remove_var("TEBAKO_ALLOW_YANKED");
    assert_eq!(err.code, 64, "{err:?}");
    assert!(err.message.contains("InvalidOverride"), "{err:?}");
    assert!(!fx.payloads_dir().join("app").exists());

    // 0/false keep refusing
    std::env::set_var("TEBAKO_ALLOW_YANKED", "0");
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    std::env::remove_var("TEBAKO_ALLOW_YANKED");
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("YankedPayload"), "{err:?}");

    // 1 admits the yanked row for forensics, loudly journaled
    std::env::set_var("TEBAKO_ALLOW_YANKED", "1");
    let out = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary));
    std::env::remove_var("TEBAKO_ALLOW_YANKED");
    let out = out.unwrap();
    assert_eq!(out.version, "1.1");
    let journal = fx.journal();
    assert!(
        journal.contains("event=yank-bypass")
            && journal.contains("payload=app")
            && journal.contains("version=1.1")
            && journal.contains("status=yanked")
            && journal.contains("override=TEBAKO_ALLOW_YANKED"),
        "{journal}"
    );
}

// ---------------------------------------------------------------------
// signed status rows: presence + crypto verification (fail closed)
// ---------------------------------------------------------------------

fn signing_block(key: &tebako_signer::PressKey) -> String {
    let armored = String::from_utf8(key.public_key.clone()).unwrap();
    let indented = armored
        .lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "signing:\n  key: |\n{indented}\n  fingerprint: {}\n",
        key.fingerprint
    )
}

fn status_payload(
    version: &str,
    status: &str,
    reason: &str,
    advisories: &str,
    replacement: &str,
) -> String {
    format!("tebako-registry-status-1\napp\n{version}\n{status}\n{reason}\n{advisories}\n{replacement}\n-\n")
}

fn signed_status_registry(key: &tebako_signer::PressKey, ok_ref: &str, bad_ref: &str) -> String {
    let keyid = key.keyid_hex();
    let payload = status_payload(
        "1.1",
        "yanked",
        "malicious payload",
        "CVE-2026-99999",
        "1.0",
    );
    let sig = tebako_signer::sign_detached(payload.as_bytes(), &key.secret_key, &key.fingerprint)
        .unwrap();
    // spec 41 §4's inline signature spelling: hex-encoded OpenPGP packets
    let sig_hex: String = sig.iter().map(|b| format!("{b:02x}")).collect();
    let fields = format!(
        "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: 1.0\n        status_signature:\n          keyid: \"{keyid}\"\n          sig: \"{sig_hex}\"\n"
    );
    format!(
        "schema_version: 1\n{}payloads:\n  - name: app\n    kind: app\n    versions:\n{}{}    default: 1.1\n",
        signing_block(key),
        app_row("1.0", ok_ref, ""),
        app_row("1.1", bad_ref, &fields),
    )
}

#[test]
fn signed_status_row_verifies_and_tampering_fails_closed() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("signed");
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bad-bytes");
    let yaml = signed_status_registry(&key, &ok_ref, &bad_ref);
    let reg_ref = fx.registry("tpkg-registry.yaml", &yaml);
    tebako_signer::register_trusted(&fx.home, &key.public_key).unwrap();
    // add-registry verifies the status signature against the head key
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // the valid signed yanked row refuses by name (69) — signature verified
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("YankedPayload"), "{err:?}");

    // validate passes the signed registry
    let path = fx.mirror.join("tpkg-registry.yaml");
    let (report, code) = tebako_cli::registry::validate(path.to_str().unwrap(), false).unwrap();
    assert_eq!(code, 0, "{report}");

    // tamper the reason WITHOUT re-signing → status signature fails closed
    let tampered = yaml.replace("reason: malicious payload", "reason: tampered reason");
    fs::write(&path, &tampered).unwrap();
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("StatusSignatureInvalid"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.1.tfs").exists());

    let (report, code) = tebako_cli::registry::validate(path.to_str().unwrap(), false).unwrap();
    assert_eq!(code, 65, "{report}");
    assert!(report.contains("StatusSignatureInvalid"), "{report}");
}

#[test]
fn unsigned_status_row_on_a_signed_registry_is_refused() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("unsigned-status");
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bad-bytes");
    // signed registry, yanked row WITHOUT status_signature
    let yaml = format!(
        "schema_version: 1\n{}payloads:\n  - name: app\n    kind: app\n    versions:\n{}{}{}    default: 1.1\n",
        signing_block(&key),
        app_row("1.0", &ok_ref, ""),
        app_row("1.1", &bad_ref, &yanked_fields("1.0")),
        ""
    );
    let reg_ref = fx.registry("tpkg-registry.yaml", &yaml);
    let err = install::add_registry(&fx.home, &reg_ref).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("UnsignedStatusRow"), "{err:?}");

    // validate reports the same named refusal
    let path = fx.mirror.join("tpkg-registry.yaml");
    let (report, code) = tebako_cli::registry::validate(path.to_str().unwrap(), false).unwrap();
    assert_eq!(code, 65, "{report}");
    assert!(report.contains("UnsignedStatusRow"), "{report}");
}

#[test]
fn registry_validate_reports_bad_status_rows_by_name() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("validate");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bad-bytes");
    let path = fx.mirror.join("tpkg-registry.yaml");
    let run = |yaml: &str| {
        fs::write(&path, yaml).unwrap();
        tebako_cli::registry::validate(path.to_str().unwrap(), false).unwrap()
    };
    // valid yanked row → OK
    let (report, code) = run(&app_registry(&ok_ref, &bad_ref, &yanked_fields("1.0")));
    assert_eq!(code, 0, "{report}");
    // yanked without reason
    let fields =
        "        status: yanked\n        advisories: [CVE-2026-1]\n        replacement: 1.0\n";
    let (report, code) = run(&app_registry(&ok_ref, &bad_ref, fields));
    assert_eq!(code, 65, "{report}");
    assert!(report.contains("YankedRequiresReason"), "{report}");
    // yanked without advisories
    let fields = "        status: yanked\n        reason: bad\n        replacement: 1.0\n";
    let (report, code) = run(&app_registry(&ok_ref, &bad_ref, fields));
    assert_eq!(code, 65, "{report}");
    assert!(report.contains("YankedRequiresAdvisories"), "{report}");
    // replacement names no declared version
    let fields = "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 9.9\n";
    let (report, code) = run(&app_registry(&ok_ref, &bad_ref, fields));
    assert_eq!(code, 65, "{report}");
    assert!(report.contains("ReplacementNotDeclared"), "{report}");
}

// ---------------------------------------------------------------------
// The documented takedown exercise (tebako#1380)
// ---------------------------------------------------------------------

fn jget<'a>(value: &'a tebako_json::Value, path: &[&str]) -> Option<&'a tebako_json::Value> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    Some(cur)
}

fn jstr(value: &tebako_json::Value, path: &[&str]) -> String {
    jget(value, path)
        .and_then(tebako_json::Value::as_string)
        .unwrap_or_else(|| panic!("missing string at {path:?}: {value:?}"))
}

/// docs/commons-governance.md §6's executable exercise: a published row
/// is quarantined as a synthetic takedown; the document gate accepts the
/// row, the resolver treats it as the named `QuarantinedPayload` error
/// (library and CLI alike — never a crash), the VEX document derived
/// from the row reflects `quarantined`/`affected`, and a re-signed
/// active revision restores service.
#[test]
fn takedown_exercise_quarantined_row_is_a_named_error_and_vex_reflects_it() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = Fixture::new("takedown");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-bytes");
    let reason = "reported as malware (takedown exercise)";
    let fields = format!(
        "        status: quarantined\n        reason: {reason}\n        advisories: [CVE-2026-13800]\n        replacement: 1.0\n        effective: 2026-12-29\n"
    );
    let yaml = app_registry(&ok_ref, &bad_ref, &fields);
    let reg_ref = fx.registry("tpkg-registry.yaml", &yaml);
    let reg_path = fx.mirror.join("tpkg-registry.yaml");

    // The document gate accepts the quarantined row as valid.
    let (report, code) = tebako_cli::registry::validate(reg_path.to_str().unwrap(), false).unwrap();
    assert_eq!(code, 0, "{report}");
    assert!(!report.contains("QuarantinedRequiresReason"), "{report}");

    install::add_registry(&fx.home, &reg_ref).unwrap();

    // Default selection skips the quarantined row for the healthy 1.0 and
    // journals the skip (a loud note, never silent).
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    let journal = fx.journal();
    assert!(
        journal.contains("event=yank-skip")
            && journal.contains("payload=app")
            && journal.contains("version=1.1")
            && journal.contains("status=quarantined"),
        "{journal}"
    );

    // An exact pin of the quarantined row is the named resolver error.
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("QuarantinedPayload"), "{err:?}");
    assert!(err.message.contains(reason), "{err:?}");
    assert!(err.message.contains("CVE-2026-13800"), "{err:?}");
    assert!(err.message.contains("replacement: 1.0"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.1.tfs").exists());

    // The CLI binary end to end: exit 69 with the named error on stderr,
    // never a panic (a crash would be exit 101 / a Rust panic banner).
    let cli = std::process::Command::new(env!("CARGO_BIN_EXE_tebako"))
        .args(["install", "app@1.1"])
        .env("TEBAKO_HOME", &fx.home)
        .env("TEBAKO_SHIM_BINARY", &fx.shim_binary)
        .env("TEBAKO_SIGN", "0")
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    let code = cli.status.code().unwrap_or(-1);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&cli.stdout),
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(code, 69, "{text}");
    assert!(text.contains("QuarantinedPayload"), "{text}");
    assert!(text.contains(reason), "{text}");
    assert!(text.contains("CVE-2026-13800"), "{text}");
    assert!(!text.contains("panicked at"), "{text}");
    assert!(!fx.payloads_dir().join("app/1.1.tfs").exists());

    // VEX propagation: the row's status declaration maps into the shared
    // advisory model and its machine-readable VEX document.
    let registry = tebako_resolve::registry::Registry::from_yaml(&yaml).unwrap();
    let entries = registry
        .payload("app")
        .unwrap()
        .version("1.1")
        .unwrap()
        .status_advisory_entries("app")
        .unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].id, "CVE-2026-13800");
    assert_eq!(entries[0].component, "app");
    assert_eq!(entries[0].pin, "1.1");
    assert_eq!(
        entries[0].status,
        tebako_advisory::AdvisoryStatus::Quarantined
    );
    assert_eq!(entries[0].evidence.as_deref(), Some(reason));
    assert_eq!(entries[0].fixed_in.as_deref(), Some("1.0"));
    let vex = tebako_json::parse(&tebako_advisory::vex_json(&entries)).unwrap();
    assert_eq!(
        jget(&vex, &["tebako_vex_schema"]).and_then(tebako_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(jstr(&vex, &["@context"]), "https://openvex.dev/ns/v0.2.0");
    let statement = match vex.find("statements").unwrap() {
        tebako_json::Value::Array(items) => items.first().cloned().unwrap(),
        other => panic!("statements is not an array: {other:?}"),
    };
    assert_eq!(jstr(&statement, &["status"]), "affected");
    assert_eq!(jstr(&statement, &["tebako_status"]), "quarantined");
    assert_eq!(
        jstr(&statement, &["vulnerability", "name"]),
        "CVE-2026-13800"
    );
    let product = match statement.find("products").unwrap() {
        tebako_json::Value::Array(items) => items.first().cloned().unwrap(),
        other => panic!("products is not an array: {other:?}"),
    };
    assert_eq!(jstr(&product, &["component"]), "app");
    assert_eq!(jstr(&product, &["pin"]), "1.1");
    assert_eq!(jstr(&product, &["fixed_in"]), "1.0");
    assert_eq!(jstr(&statement, &["justification"]), reason);
    let action = jstr(&statement, &["action_statement"]);
    assert!(action.contains("quarantined"), "{action}");
    assert!(action.contains("use 1.0"), "{action}");

    // Rollback / appeal: a new revision of the row (status fields
    // removed) restores the version; nothing was deleted, the journal
    // keeps both states.
    let restored = fx.registry("tpkg-registry.yaml", &app_registry(&ok_ref, &bad_ref, ""));
    assert!(restored.ends_with("tpkg-registry.yaml"));
    let ok = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(ok.version, "1.1");
    assert!(fx.payloads_dir().join("app/1.1.tfs").is_file());
}
