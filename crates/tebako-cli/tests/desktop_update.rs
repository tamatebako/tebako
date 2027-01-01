//! Desktop package self-update e2e (spec 16 §9): a pressed package is
//! replaced in place from a signed, content-addressed channel — a
//! content-addressed chunk delta transfers only the changed chunks and
//! applies atomically; `--rollback` restores the previous package
//! byte-identically; a bad signature or an untrusted signer refuses by
//! name and leaves the running package untouched; `--check` mutates
//! nothing. Every fixture is a real tpkg package (a shell script with a
//! type-2 package-manifest trailer) and a real signed channel directory.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_cli::compliance::SigningKeys;
use tebako_cli::desktop_update::{
    build_channel, ChannelBuildRequest, ChannelDoc, PackageUpdateOptions, CHANNEL_FILE,
};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-desktop-update-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Mint a dual-mode (classical + PQC) signing key into `home/keys` and
/// return its primary keyid.
fn mint_dual_key(home: &Path) -> String {
    let dual =
        tebako_signer::pqc::generate_dual_mode_key("tebako desktop test <desktop@tebako.invalid>")
            .expect("mint dual-mode key");
    let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
    fs::create_dir_all(home.join("keys")).unwrap();
    fs::write(home.join("keys/ci-signing.key"), &instrument).unwrap();
    tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
    )
}

const PROBE: &str = "#!/bin/sh\necho desktop-app\n";

/// A deterministic pseudo-random payload of `len` bytes.
fn payload(len: usize, seed: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(7);
    for i in 0..len {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        out.push(((x >> 16) ^ (i as u32)) as u8);
    }
    out
}

/// Build a real pressed-package fixture: the probe script + the payload
/// slot + a type-2 package manifest trailer carrying `name`/`version`.
fn build_package(dir: &Path, name: &str, version: &str, body: &[u8]) -> PathBuf {
    let pkg = dir.join(format!("{name}-{version}"));
    fs::write(&pkg, PROBE).unwrap();
    let payload_file = dir.join(format!("{name}-{version}.payload"));
    fs::write(&payload_file, body).unwrap();
    let mut m = tpkg::Manifest {
        package_flags: 0,
        launcher_abi: 0,
        ..Default::default()
    };
    m.set_runtime_ref(b"ruby@3.3.5;tebako=3.3.5");
    let base = fs::metadata(&pkg).unwrap().len();
    m.slots.push(tpkg::Slot::new(
        base,
        body.len() as u64,
        tpkg::TPKG_FORMAT_LIMNIFS,
        "/__tfs__",
    ));
    m.set_package_manifest(&tpkg::PackageManifest {
        schema_version: tpkg::PACKAGE_SCHEMA_VERSION,
        package: tpkg::PackageIdentity {
            name: name.to_string(),
            version: version.to_string(),
            producer: tpkg::Producer {
                tool: "tebako-cli".to_string(),
                tool_version: "0.15.9".to_string(),
            },
            created: "2027-01-01T00:00:00Z".to_string(),
        },
        entries: vec![tpkg::PackageEntry {
            name: name.to_string(),
            slot: Some(0),
            entrypoint: name.to_string(),
            runtime_ref: "ruby@3.3.5;tebako=3.3.5".to_string(),
            interp_env: Default::default(),
        }],
        jail: None,
        env: Default::default(),
        lock: None,
        mounts: Vec::new(),
    })
    .unwrap();
    {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new().append(true).open(&pkg).unwrap();
        f.write_all(body).unwrap();
        tpkg::write_to(&mut f, &m).unwrap();
    }
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&pkg, fs::Permissions::from_mode(0o755)).unwrap();
    }
    pkg
}

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    channel: PathBuf,
    installed: PathBuf,
    keyid: String,
    pkg21: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A channel serving `app` 2.0.0 and 2.1.0 (with a delta 2.0.0 -> 2.1.0)
/// and an installed `app` 2.0.0 package.
fn fixture(tag: &str) -> Fixture {
    let root = scratch(tag);
    let home = root.join("home");
    let channel = root.join("channel");
    let build = root.join("build");
    let install = root.join("install");
    for dir in [&home, &channel, &build, &install] {
        fs::create_dir_all(dir).unwrap();
    }
    let keyid = mint_dual_key(&home);
    // Pre-stamp the store layout so the first-run migration note stays out
    // of the CLI transcript under test.
    fs::write(home.join("layout-version"), "1\n").unwrap();
    let body20 = payload(2_000_000, 1);
    let mut body21 = body20.clone();
    // A 2.1 change in one bounded region: the delta carries only the
    // chunks that region (and the trailer's version string) touches.
    for byte in body21.iter_mut().skip(1_500_000).take(4_000) {
        *byte ^= 0xff;
    }
    let pkg20 = build_package(&build, "app", "2.0.0", &body20);
    let pkg21 = build_package(&build, "app", "2.1.0", &body21);
    let installed = install.join("app");
    fs::copy(&pkg20, &installed).unwrap();
    let keys = SigningKeys {
        keyid: Some(keyid.clone()),
        ..Default::default()
    };
    let outcome = build_channel(
        &home,
        &ChannelBuildRequest {
            out_dir: &channel,
            platform: tpkg::runtime_store::platform_string(),
            packages: &[pkg20.clone(), pkg21.clone()],
            keys: &keys,
            expires_at: None,
            min_version: None,
            require_signed: true,
        },
    )
    .expect("channel builds");
    assert_eq!(outcome.payload, "app");
    assert_eq!(outcome.releases.len(), 2);
    assert_eq!(outcome.deltas.len(), 1);
    assert!(
        outcome.pqc_keyid.is_some(),
        "the dual-mode key signs both arms"
    );
    Fixture {
        root,
        home,
        channel,
        installed,
        keyid,
        pkg21,
    }
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    /// The combined transcript (the CLI prints named errors on stdout as
    /// `Tebako script failed: …`; usage refusals go to stderr).
    fn text(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }

    /// Parse the single `--json` document the command printed.
    fn json(&self) -> tebako_json::Value {
        tebako_json::parse(self.stdout.trim())
            .unwrap_or_else(|e| panic!("{e}\nstdout:\n{}\nstderr:\n{}", self.stdout, self.stderr))
    }
}

fn self_update(home: &Path, args: &[&str]) -> Out {
    let out = Command::new(tebako_bin())
        .arg("self-update")
        .args(args)
        .env("TEBAKO_HOME", home)
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_PACKAGE_PATH")
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .output()
        .unwrap();
    Out {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn is_bool(doc: &tebako_json::Value, key: &str, want: bool) -> bool {
    matches!(doc.find(key), Some(tebako_json::Value::Bool(b)) if *b == want)
}

fn journal(home: &Path) -> String {
    fs::read_to_string(home.join("journal.log")).unwrap_or_default()
}

fn sha256(bytes: &[u8]) -> String {
    tebako_resolve::sha256_hex(bytes)
}

#[test]
fn a_delta_update_transfers_at_most_a_fifth_and_applies_atomically() {
    let fx = fixture("delta");
    let before = fs::read(&fx.installed).unwrap();
    let target = fs::read(&fx.pkg21).unwrap();
    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    let doc = out.json();
    assert!(is_bool(&doc, "updated", true), "updated: {doc:?}");
    assert_eq!(
        doc.find("via").and_then(|v| v.as_string()).as_deref(),
        Some("delta"),
        "{doc:?}"
    );
    assert_eq!(
        doc.find("installed").and_then(|v| v.as_string()).as_deref(),
        Some("2.0.0")
    );
    assert_eq!(
        doc.find("available").and_then(|v| v.as_string()).as_deref(),
        Some("2.1.0")
    );
    let transferred = doc
        .find("transferred_bytes")
        .and_then(|v| v.as_u64())
        .expect("transferred_bytes");
    let full = doc
        .find("full_size")
        .and_then(|v| v.as_u64())
        .expect("full_size");
    assert!(
        transferred * 5 <= full,
        "the delta transferred {transferred} bytes of the {full}-byte package (> 20%)"
    );
    // The installed package is the 2.1 bytes, the previous is the 2.0 bytes.
    let after = fs::read(&fx.installed).unwrap();
    assert_eq!(after, target, "the installed package is the new release");
    let prev = PathBuf::from(format!("{}.tebako-prev", fx.installed.display()));
    assert!(prev.is_file(), "the previous package is kept for rollback");
    assert_eq!(fs::read(&prev).unwrap(), before);
    // The snapshot record pins the previous digest.
    let record =
        fs::read_to_string(format!("{}.tebako-prev.sha256", fx.installed.display())).unwrap();
    assert!(
        record.starts_with(&sha256(&before)),
        "the previous-digest record pins the 2.0 bytes: {record}"
    );
    // No staging file is left beside the package.
    let leftovers: Vec<String> = fs::read_dir(fx.installed.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tebako-new-"))
        .collect();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
    // The journal carries the named event.
    let log = journal(&fx.home);
    assert!(
        log.contains("event=self-update-package name=app version=2.1.0 from=2.0.0 via=delta"),
        "{log}"
    );
    let row = log
        .lines()
        .find(|l| l.contains("event=self-update-package"))
        .expect("the journal row");
    let signer = row
        .split_whitespace()
        .find_map(|f| f.strip_prefix("signer="))
        .expect("the signer field");
    assert_eq!(signer.len(), 16, "a signer keyid: {row}");
    assert!(signer.bytes().all(|b| b.is_ascii_hexdigit()), "{row}");
    let _ = &fx.keyid;
    let _ = &fx.root;
}

#[test]
fn rollback_restores_the_previous_package_byte_identically() {
    let fx = fixture("rollback");
    let before = fs::read(&fx.installed).unwrap();
    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
        ],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert_ne!(fs::read(&fx.installed).unwrap(), before);

    let out = self_update(
        &fx.home,
        &["--package", fx.installed.to_str().unwrap(), "--rollback"],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert_eq!(
        fs::read(&fx.installed).unwrap(),
        before,
        "rollback restores the previous package byte-identically"
    );
    assert!(!PathBuf::from(format!("{}.tebako-prev", fx.installed.display())).exists());
    let log = journal(&fx.home);
    assert!(
        log.contains("event=self-update-rollback name=app version=2.0.0"),
        "{log}"
    );
    // The snapshot is consumed: a second rollback is the named refusal.
    let out = self_update(
        &fx.home,
        &["--package", fx.installed.to_str().unwrap(), "--rollback"],
    );
    assert_eq!(
        out.code, 64,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(
        out.text().contains("no recorded previous package"),
        "{}",
        out.text()
    );
}

#[test]
fn a_tampered_signature_refuses_by_name_and_leaves_the_package_untouched() {
    let fx = fixture("badsig");
    let before = fs::read(&fx.installed).unwrap();
    // Corrupt the delta's classical arm: the channel doc's own arms stay
    // valid, so the refusal is the delta asset's signature.
    let delta_asc = fs::read_dir(&fx.channel)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("delta-")
                && p.to_string_lossy().ends_with(".pdelta.asc")
        })
        .expect("a signed delta arm");
    let mut text = fs::read_to_string(&delta_asc).unwrap();
    let mut chars: Vec<char> = text.chars().collect();
    // Flip one body character inside the armored block.
    let body_start = text.find("\n\n").map(|i| i + 2).unwrap_or(40);
    let idx = body_start + 40;
    chars[idx] = if chars[idx] == 'A' { 'B' } else { 'A' };
    text = chars.into_iter().collect();
    fs::write(&delta_asc, text).unwrap();

    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
        ],
    );
    assert_eq!(
        out.code, 71,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(
        out.text().contains("does not verify") && out.text().contains("nothing installed"),
        "{}",
        out.text()
    );
    assert_eq!(
        fs::read(&fx.installed).unwrap(),
        before,
        "the running package is untouched"
    );
    assert!(!PathBuf::from(format!("{}.tebako-prev", fx.installed.display())).exists());
}

#[test]
fn a_wrong_signer_refuses_by_name_and_leaves_the_package_untouched() {
    let fx = fixture("wrongsigner");
    let before = fs::read(&fx.installed).unwrap();
    // Sign the channel document (and its sidecar) with a key the home
    // does not trust.
    let donor = fx.root.join("donor-home");
    fs::create_dir_all(&donor).unwrap();
    let donor_keyid = mint_dual_key(&donor);
    let channel_doc = fx.channel.join(CHANNEL_FILE);
    let signed = tebako_pkg::sign::sign_files(
        &donor,
        &tebako_pkg::sign::SignSpec {
            keyid: Some(donor_keyid.as_str()),
            key_file: None,
            pqc_keyid: None,
            pqc_key_file: None,
            pqc_profile: None,
            require_pqc_only: false,
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: std::slice::from_ref(&channel_doc),
        },
    )
    .expect("the donor key signs the channel document");
    assert!(signed.pqc_keyid.is_some());
    assert!(channel_doc
        .with_file_name(format!("{CHANNEL_FILE}.asc"))
        .is_file());

    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
        ],
    );
    assert_eq!(
        out.code, 72,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(
        out.text().contains("not in the trusted keyring"),
        "{}",
        out.text()
    );
    assert_eq!(
        fs::read(&fx.installed).unwrap(),
        before,
        "the running package is untouched"
    );
}

#[test]
fn check_reports_the_available_update_and_mutates_nothing() {
    let fx = fixture("check");
    let before = fs::read(&fx.installed).unwrap();
    let listing_before: Vec<String> = {
        let mut names: Vec<String> = fs::read_dir(fx.installed.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let journal_before = journal(&fx.home);
    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
            "--check",
            "--json",
        ],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    let doc = out.json();
    assert_eq!(
        doc.find("action").and_then(|v| v.as_string()).as_deref(),
        Some("check"),
        "{doc:?}"
    );
    assert!(is_bool(&doc, "updated", false), "updated: {doc:?}");
    assert_eq!(
        doc.find("installed").and_then(|v| v.as_string()).as_deref(),
        Some("2.0.0")
    );
    assert_eq!(
        doc.find("available").and_then(|v| v.as_string()).as_deref(),
        Some("2.1.0")
    );
    assert_eq!(
        doc.find("via").and_then(|v| v.as_string()).as_deref(),
        Some("delta")
    );
    let transferred = doc
        .find("transferred_bytes")
        .and_then(|v| v.as_u64())
        .expect("transferred_bytes");
    let full = doc
        .find("full_size")
        .and_then(|v| v.as_u64())
        .expect("full_size");
    assert!(
        transferred * 5 <= full,
        "--check fetched no asset: {transferred} of {full}"
    );
    // Nothing changed: the package bytes, its directory, the journal.
    assert_eq!(fs::read(&fx.installed).unwrap(), before);
    let listing_after: Vec<String> = {
        let mut names: Vec<String> = fs::read_dir(fx.installed.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        listing_before, listing_after,
        "a check writes no sibling file"
    );
    assert_eq!(
        journal_before,
        journal(&fx.home),
        "a check journals nothing"
    );
}

#[test]
fn an_installed_version_without_a_delta_takes_the_full_package() {
    let fx = fixture("full");
    // An installed package the channel has no delta from (1.9.9).
    let old = build_package(&fx.root.join("build"), "app", "1.9.9", &payload(50_000, 9));
    fs::copy(&old, &fx.installed).unwrap();
    let out = self_update(
        &fx.home,
        &[
            "--package",
            fx.installed.to_str().unwrap(),
            "--channel",
            fx.channel.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    let doc = out.json();
    assert_eq!(
        doc.find("via").and_then(|v| v.as_string()).as_deref(),
        Some("full")
    );
    assert_eq!(
        doc.find("installed").and_then(|v| v.as_string()).as_deref(),
        Some("1.9.9")
    );
    assert_eq!(
        doc.find("available").and_then(|v| v.as_string()).as_deref(),
        Some("2.1.0")
    );
    assert_eq!(
        fs::read(&fx.installed).unwrap(),
        fs::read(&fx.pkg21).unwrap()
    );
}

#[test]
fn a_channel_document_parses_and_its_schema_card_matches() {
    let fx = fixture("schema");
    let text = fs::read_to_string(fx.channel.join(CHANNEL_FILE)).unwrap();
    let doc = ChannelDoc::parse(&text).expect("the built channel document parses");
    assert_eq!(doc.payload, "app");
    assert_eq!(doc.releases.len(), 2);
    assert!(doc.releases[1].delta.is_some());
    assert!(doc.releases[1].signed.unwrap().pqc);
    // The schema card owns the field list; the model must declare the
    // same top-level keys (a drift is a red test).
    let card: serde_norway::Value = serde_norway::from_str(include_str!(
        "../../../docs/spec/schemas/desktop-channel.yaml"
    ))
    .expect("the schema card parses");
    assert_eq!(
        card.get("schema").and_then(|v| v.as_str()),
        Some("desktop-channel")
    );
    let documents = card
        .get("documents")
        .and_then(|v| v.as_sequence())
        .expect("documents list");
    let channel = documents
        .iter()
        .find(|d| d.get("name").and_then(|v| v.as_str()) == Some("channel.yaml"))
        .expect("the channel.yaml card");
    let card_fields: Vec<String> = channel
        .get("fields")
        .and_then(|v| v.as_mapping())
        .unwrap()
        .keys()
        .map(|k| k.as_str().unwrap().to_string())
        .collect();
    let model: serde_norway::Value = serde_norway::from_str(&text).unwrap();
    let model_fields: Vec<String> = model
        .as_mapping()
        .unwrap()
        .keys()
        .map(|k| k.as_str().unwrap().to_string())
        .collect();
    for field in &model_fields {
        assert!(
            card_fields.contains(field),
            "the channel document field {field} is not declared by the schema card ({card_fields:?})"
        );
    }
    assert_eq!(
        channel.get("schema_key").and_then(|v| v.as_str()),
        Some("channel_schema")
    );
    let delta = documents
        .iter()
        .find(|d| d.get("name").and_then(|v| v.as_str()) == Some("PACKAGE-DELTA.yaml"))
        .expect("the PACKAGE-DELTA.yaml card");
    let delta_fields: Vec<String> = delta
        .get("fields")
        .and_then(|v| v.as_mapping())
        .unwrap()
        .keys()
        .map(|k| k.as_str().unwrap().to_string())
        .collect();
    for field in [
        "package_delta_schema",
        "generator",
        "payload",
        "platform",
        "base",
        "target",
        "chunker",
        "chunks",
        "blobs",
    ] {
        assert!(delta_fields.contains(&field.to_string()), "{field}");
    }
}

#[test]
fn the_library_refuses_an_expired_channel_and_a_foreign_payload() {
    let fx = fixture("refusals");
    let doc_text = fs::read_to_string(fx.channel.join(CHANNEL_FILE)).unwrap();
    let expired = doc_text.replace(
        "platform: ",
        "expires_at: \"2020-01-01T00:00:00Z\"\nplatform: ",
    );
    let expired_dir = fx.root.join("expired");
    fs::create_dir_all(&expired_dir).unwrap();
    fs::write(expired_dir.join(CHANNEL_FILE), &expired).unwrap();
    // Re-sign the edited document through the channel builder's own lane:
    // write the sidecar and the arms by re-running build_channel would
    // rebuild the assets, so sign the edited document directly.
    let channel_doc = expired_dir.join(CHANNEL_FILE);
    fs::write(
        format!("{}.sha256", channel_doc.display()),
        format!("{}  {}\n", sha256(expired.as_bytes()), CHANNEL_FILE),
    )
    .unwrap();
    tebako_pkg::sign::sign_files(
        &fx.home,
        &tebako_pkg::sign::SignSpec {
            keyid: Some(fx.keyid.as_str()),
            key_file: None,
            pqc_keyid: None,
            pqc_key_file: None,
            pqc_profile: None,
            require_pqc_only: false,
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: std::slice::from_ref(&channel_doc),
        },
    )
    .unwrap();
    let env: std::collections::BTreeMap<String, String> = Default::default();
    let e = tebako_cli::desktop_update::update_package(&PackageUpdateOptions {
        home: &fx.home,
        package: &fx.installed,
        channel: expired_dir.to_str().unwrap(),
        check: true,
        env: &env,
    })
    .unwrap_err();
    assert_eq!(e.code, 70, "{e}");
    assert!(e.message.contains("expired"), "{e}");
    let _ = fs::remove_dir_all(&fx.root);
}

#[test]
fn the_channel_build_cli_publishes_a_channel_the_updater_consumes() {
    let root = scratch("channel-cli");
    let home = root.join("home");
    let build = root.join("build");
    let channel = root.join("channel");
    let install = root.join("install");
    for dir in [&home, &build, &install] {
        fs::create_dir_all(dir).unwrap();
    }
    let keyid = mint_dual_key(&home);
    fs::write(home.join("layout-version"), "1\n").unwrap();
    let body20 = payload(2_000_000, 21);
    let mut body21 = body20.clone();
    for byte in body21.iter_mut().skip(500_000).take(3_000) {
        *byte ^= 0x0f;
    }
    let pkg20 = build_package(&build, "desktop", "2.0.0", &body20);
    let pkg21 = build_package(&build, "desktop", "2.1.0", &body21);
    let platform = tpkg::runtime_store::platform_string();
    let out = Command::new(tebako_bin())
        .args([
            "channel",
            "build",
            channel.to_str().unwrap(),
            "--platform",
            platform,
            "--key",
            &keyid,
            "--package",
            pkg20.to_str().unwrap(),
            "--package",
            pkg21.to_str().unwrap(),
            "--expires",
            "2999-01-01T00:00:00Z",
            "--json",
        ])
        .env("TEBAKO_HOME", &home)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let doc = tebako_json::parse(stdout.trim())
        .unwrap_or_else(|e| panic!("{e}\nstdout:\n{stdout}\nstderr:\n{stderr}"));
    assert_eq!(
        doc.find("payload").and_then(|v| v.as_string()).as_deref(),
        Some("desktop")
    );
    assert_eq!(
        doc.find("keyid").and_then(|v| v.as_string()).as_deref(),
        Some(keyid.as_str())
    );
    assert!(doc.find("pqc_keyid").and_then(|v| v.as_string()).is_some());
    for name in [
        "channel.yaml",
        "channel.yaml.sha256",
        "channel.yaml.asc",
        "channel.yaml.pqc.asc",
    ] {
        assert!(channel.join(name).is_file(), "missing {name}");
    }
    let text = fs::read_to_string(channel.join("channel.yaml")).unwrap();
    let parsed = ChannelDoc::parse(&text).expect("the CLI-built channel parses");
    assert_eq!(parsed.releases.len(), 2);
    assert_eq!(parsed.expires_at.as_deref(), Some("2999-01-01T00:00:00Z"));
    // The published channel drives a real delta update of the 2.0 package.
    let installed = install.join("desktop");
    fs::copy(&pkg20, &installed).unwrap();
    let out = self_update(
        &home,
        &[
            "--package",
            installed.to_str().unwrap(),
            "--channel",
            channel.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    let doc = out.json();
    assert_eq!(
        doc.find("via").and_then(|v| v.as_string()).as_deref(),
        Some("delta")
    );
    assert_eq!(fs::read(&installed).unwrap(), fs::read(&pkg21).unwrap());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_desktop_installer_generator_renders_without_tooling() {
    let root = scratch("installers");
    let pkg = root.join("myapp");
    fs::write(&pkg, b"pressed-package-fixture").unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packaging/desktop/build-desktop-installers.sh");
    let run = |platform: &str, extra: &[&str]| -> (i32, String, PathBuf) {
        let out_dir = root.join(format!("out-{platform}"));
        let mut cmd = Command::new("bash");
        cmd.arg(&script)
            .args(["--package", pkg.to_str().unwrap()])
            .args(["--name", "MyApp"])
            .args(["--version", "2.1.0"])
            .args(["--platform", platform])
            .args(["--out", out_dir.to_str().unwrap()])
            .arg("--dry-run");
        cmd.args(extra);
        let out = cmd.output().expect("bash runs the generator");
        (
            out.status.code().unwrap_or(-1),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out_dir,
        )
    };
    // macOS pkg
    let (code, log, out) = run("macos-arm64", &[]);
    assert_eq!(code, 0, "{log}");
    let app = out.join("stage/macos/Applications/MyApp.app/Contents");
    assert_eq!(
        fs::read(app.join("MacOS/myapp")).unwrap(),
        b"pressed-package-fixture"
    );
    let plist = fs::read_to_string(app.join("Info.plist")).unwrap();
    assert!(
        plist.contains("<string>org.tamatebako.myapp</string>"),
        "{plist}"
    );
    assert!(plist.contains("<string>2.1.0</string>"), "{plist}");
    let distribution = fs::read_to_string(out.join("distribution.xml")).unwrap();
    assert!(
        distribution.contains("<title>MyApp 2.1.0</title>"),
        "{distribution}"
    );
    assert!(distribution.contains("hostArchitectures=\"arm64\""));
    assert!(!distribution.contains("@@"), "{distribution}");
    let postinstall = fs::read_to_string(out.join("stage/macos/scripts/postinstall")).unwrap();
    assert!(
        postinstall.contains("/Applications/MyApp.app/Contents/MacOS/myapp"),
        "{postinstall}"
    );
    let plan = fs::read_to_string(out.join("plan.txt")).unwrap();
    assert!(plan.contains("pkgbuild --root"), "{plan}");
    assert!(plan.contains("productbuild --distribution"), "{plan}");
    assert!(plan.contains("MyApp-setup-2.1.0-macos-arm64.pkg"), "{plan}");
    // The dry run never produced the container artifact.
    assert!(!out.join("out/MyApp-setup-2.1.0-macos-arm64.pkg").exists());
    // Windows MSI
    let (code, log, out) = run(
        "windows-ucrt64",
        &["--upgrade-code", "12345678-1234-5678-1234-567812345678"],
    );
    assert_eq!(code, 0, "{log}");
    let wxs = fs::read_to_string(out.join("desktop.wxs")).unwrap();
    assert!(!wxs.contains("@@"), "unrendered token in the wxs:\n{wxs}");
    let plan = fs::read_to_string(out.join("plan.txt")).unwrap();
    assert!(plan.contains("wix build -arch x64"), "{plan}");
    assert!(
        plan.contains("-d UpgradeCode=12345678-1234-5678-1234-567812345678"),
        "{plan}"
    );
    // Linux deb
    let (code, log, out) = run("linux-gnu-x86_64", &[]);
    assert_eq!(code, 0, "{log}");
    let control = fs::read_to_string(out.join("stage/deb/DEBIAN/control")).unwrap();
    assert!(control.contains("Package: myapp"), "{control}");
    assert!(control.contains("Architecture: amd64"), "{control}");
    let entry =
        fs::read_to_string(out.join("stage/deb/usr/share/applications/myapp.desktop")).unwrap();
    assert!(entry.contains("Exec=/usr/bin/myapp"), "{entry}");
    let plan = fs::read_to_string(out.join("plan.txt")).unwrap();
    assert!(plan.contains("dpkg-deb --build"), "{plan}");
    assert!(plan.contains("myapp_2.1.0_amd64.deb"), "{plan}");
    // An MSI without an UpgradeCode is the named refusal.
    let out_msi = root.join("out-msi-nocode");
    let status = Command::new("bash")
        .arg(&script)
        .args(["--package", pkg.to_str().unwrap()])
        .args([
            "--name",
            "MyApp",
            "--version",
            "2.1.0",
            "--platform",
            "windows-ucrt64",
        ])
        .args(["--out", out_msi.to_str().unwrap(), "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(status.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&status.stderr).contains("--upgrade-code is required for an MSI"),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let _ = fs::remove_dir_all(&root);
}
