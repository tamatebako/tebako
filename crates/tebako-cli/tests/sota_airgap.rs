//! SOTA air-gap (spec 50): offline delta bundles, atomic delta upgrades,
//! rollback snapshots, and the portable advisory/VEX snapshot with its
//! `--max-age` freshness gate. Every step runs against `file://` mirrors,
//! an isolated `TEBAKO_HOME` and `TEBAKO_OFFLINE=1` — no network.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tebako_cli::bundle::{self, BundleOutcome, BundleRequest, InstallRequest};
use tebako_resolve::{sha256_hex, Fetcher};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-sota-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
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

/// A bundle fixture carrying two payload releases of `app` (1.0 and 2.0)
/// so a v1 bundle and a v2 bundle differ in the payload and its pins,
/// while the tools, runtime and shims stay identical.
struct Fixture {
    dir: PathBuf,
    builder_home: PathBuf,
    tools: PathBuf,
    mirror: PathBuf,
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
        let v1 = mirror.join("app-1.0.tfs");
        let v2 = mirror.join("app-2.0.tfs");
        fs::write(&v1, zip_image(&[("bin/app", b"app v1\n")])).unwrap();
        fs::write(&v2, zip_image(&[("bin/app", b"app v2\n")])).unwrap();
        let registry_path = mirror.join("tpkg-registry.yaml");
        fs::write(
            &registry_path,
            format!(
                "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n      - version: 2.0\n        platforms: universal\n        release: {{ref: {}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
                tebako_http::file_url(&v1),
                tebako_http::file_url(&v2),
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
                sha256_hex(&runtime_exe_bytes),
                sha256_hex(&runtime_image_bytes)
            ),
        )
        .unwrap();
        Fixture {
            dir,
            builder_home,
            tools,
            mirror,
        }
    }

    fn bundle(&self, target: &str, out: &Path) -> BundleOutcome {
        let mut env = BTreeMap::new();
        env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            self.mirror.to_string_lossy().to_string(),
        );
        bundle::bundle_with(
            &BundleRequest {
                builder_home: &self.builder_home,
                tools_dir: &self.tools,
                target,
                also: &[],
                output: out,
                overlay: None,
                profile: None,
                evidence: None,
                archive: None,
                env: &env,
            },
            &Fetcher::new(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

/// Run the CLI with an isolated TEBAKO_HOME, TEBAKO_OFFLINE=1 and the
/// enforced air-gap mode (`TEBAKO_AIRGAP=1`, spec 08 §2.4): every
/// spec-50 offline verb must keep working under air-gap mode.
fn cli(home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(tebako_bin());
    cmd.env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .env("TEBAKO_AIRGAP", "1")
        .env_remove("SOURCE_DATE_EPOCH")
        .env_remove("TEBAKO_REQUIRE_SIGNED");
    for arg in args {
        cmd.arg(arg);
    }
    cmd.output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn combined(out: &Output) -> String {
    format!("{}{}", stdout(out), stderr(out))
}

fn exit_code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

/// Mint a dual-mode (classical + PQC) signing key in the home's key
/// store and return its primary keyid.
fn mint_dual_key(home: &Path) -> String {
    let dual = tebako_signer::pqc::generate_dual_mode_key("tebako sota test <sota@tebako.invalid>")
        .expect("mint dual-mode key");
    let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
    fs::create_dir_all(home.join("keys")).unwrap();
    fs::write(home.join("keys/ci-signing.key"), &instrument).unwrap();
    tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
    )
}

fn read_yaml(path: &Path) -> serde_norway::Value {
    serde_norway::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

/// The manifest entries as a path → (sha256-or-link) map.
fn manifest_entries(bundle_root: &Path) -> BTreeMap<String, String> {
    let doc = read_yaml(&bundle_root.join("BUNDLE.files.yaml"));
    let mut out = BTreeMap::new();
    for entry in doc.get("files").and_then(|f| f.as_sequence()).unwrap() {
        let path = entry
            .get("path")
            .and_then(|p| p.as_str())
            .unwrap()
            .to_string();
        let value = entry
            .get("sha256")
            .and_then(|s| s.as_str())
            .or_else(|| entry.get("symlink").and_then(|s| s.as_str()))
            .unwrap()
            .to_string();
        out.insert(path, value);
    }
    out
}

fn delta_entries(delta_root: &Path) -> Vec<(String, String)> {
    let doc = read_yaml(&delta_root.join("DELTA.yaml"));
    doc.get("entries")
        .and_then(|e| e.as_sequence())
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry
                    .get("path")
                    .and_then(|p| p.as_str())
                    .unwrap()
                    .to_string(),
                entry
                    .get("op")
                    .and_then(|p| p.as_str())
                    .unwrap()
                    .to_string(),
            )
        })
        .collect()
}

#[test]
fn offline_delta_upgrade_rollback_and_advisory_freshness_e2e() {
    let fx = Fixture::new("e2e");
    let bundle_v1 = fx.dir.join("bundle-v1");
    let bundle_v2 = fx.dir.join("bundle-v2");
    fx.bundle("app@1.0", &bundle_v1);
    fx.bundle("app@2.0", &bundle_v2);

    // A bundle install into an isolated TEBAKO_HOME (the air-gap host).
    let home = fx.dir.join("airgap-home");
    fs::create_dir_all(&home).unwrap();
    let out = cli(
        &home,
        &[
            "bundle",
            "install",
            &bundle_v1.to_string_lossy(),
            "--home",
            &home.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        fs::read(home.join("payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-installed name=app version=1.0 mode=home"),
        "{journal}"
    );

    // The delta is produced (and signed with both arms) against the
    // isolated home's key store.
    let keyid = mint_dual_key(&home);
    let delta_dir = fx.dir.join("delta-v1-v2");
    let out = cli(
        &home,
        &[
            "bundle",
            "delta",
            &bundle_v1.to_string_lossy(),
            &bundle_v2.to_string_lossy(),
            "--output",
            &delta_dir.to_string_lossy(),
            "--key",
            &keyid,
            "--json",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let doc = tebako_json::parse(&stdout(&out)).expect("delta --json document");
    assert_eq!(doc.find("schema_version").and_then(|v| v.as_u64()), Some(1));

    // -- the delta carries only changed content, content-addressed
    let entries = delta_entries(&delta_dir);
    let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
    assert!(
        entries
            .iter()
            .any(|(p, op)| p == "home/payloads/app/2.0.tfs" && op == "add"),
        "{entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|(p, op)| p == "home/payloads/app/1.0.tfs" && op == "remove"),
        "{entries:?}"
    );
    // Untouched entries are NOT carried (tools, runtime, shims): any path
    // whose manifest digest is identical in both bundles keeps its
    // content address and has no blob in the delta.
    let v1_manifest = manifest_entries(&bundle_v1);
    let v2_manifest = manifest_entries(&bundle_v2);
    let untouched: Vec<&String> = v2_manifest
        .keys()
        .filter(|p| v1_manifest.get(*p) == v2_manifest.get(*p))
        .collect();
    assert!(
        untouched.iter().any(|p| p.starts_with("bin/")),
        "{untouched:?}"
    );
    assert!(
        untouched.iter().any(|p| p.starts_with("home/runtimes/")),
        "{untouched:?}"
    );
    for path in &untouched {
        assert!(
            !paths.contains(&path.as_str()),
            "untouched {path} must not appear in the delta: {entries:?}"
        );
    }
    // The blob set is EXACTLY the content addresses the delta references
    // (the changed/added files + the target manifest): an untouched
    // entry's content is never carried.
    let raw_delta = read_yaml(&delta_dir.join("DELTA.yaml"));
    let mut referenced: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for entry in raw_delta
        .get("entries")
        .and_then(|e| e.as_sequence())
        .unwrap()
    {
        if let Some(sha) = entry.get("sha256").and_then(|v| v.as_str()) {
            referenced.insert(sha.to_string());
        }
    }
    referenced.insert(
        raw_delta
            .get("manifest")
            .and_then(|m| m.get("sha256"))
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string(),
    );
    let mut carried: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for blob in fs::read_dir(delta_dir.join("blobs/sha256")).unwrap() {
        let path = blob.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name, sha256_hex(&fs::read(&path).unwrap()));
        carried.insert(name);
    }
    assert_eq!(carried, referenced);
    for path in &untouched {
        if !referenced.contains(&v2_manifest[*path]) {
            assert!(
                !carried.contains(&v2_manifest[*path]),
                "untouched {path} must keep its content address without a carried blob"
            );
        }
    }
    // Both signature arms over the delta manifest, over the base/target binding.
    assert!(delta_dir.join("signatures/DELTA.yaml.asc").is_file());
    assert!(delta_dir.join("signatures/DELTA.yaml.pqc.asc").is_file());
    let delta_doc = read_yaml(&delta_dir.join("DELTA.yaml"));
    let base_digest = delta_doc
        .get("base")
        .and_then(|b| b.get("bundle_digest"))
        .and_then(|d| d.as_str())
        .unwrap()
        .to_string();
    let target_digest = delta_doc
        .get("target")
        .and_then(|b| b.get("bundle_digest"))
        .and_then(|d| d.as_str())
        .unwrap()
        .to_string();
    assert!(base_digest.starts_with("sha256:"));
    assert_ne!(base_digest, target_digest);
    assert_eq!(
        delta_doc.get("signed").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert!(delta_doc
        .get("signer")
        .and_then(|s| s.get("pqc_keyid"))
        .and_then(|v| v.as_str())
        .is_some());

    // A file untouched by the upgrade stays in place (same inode) across
    // the delta apply.
    let runtime_artifact = untouched
        .iter()
        .find(|p| p.starts_with("home/runtimes/"))
        .unwrap()
        .to_string();
    let runtime_dest = home.join(runtime_artifact.strip_prefix("home/").unwrap());
    assert!(runtime_dest.is_file(), "{}", runtime_dest.display());
    #[cfg(unix)]
    let untouched_ino = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&runtime_dest).unwrap().ino()
    };

    // -- delta upgrade on the isolated home (offline)
    let out = cli(
        &home,
        &[
            "bundle",
            "upgrade",
            &home.to_string_lossy(),
            &delta_dir.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        fs::read(home.join("payloads/app/2.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-2.0.tfs")).unwrap()
    );
    assert!(!home.join("payloads/app/1.0.tfs").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(&runtime_dest).unwrap().ino(),
            untouched_ino,
            "untouched file must be preserved by the delta apply"
        );
    }
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-upgrade name=app version=2.0 mode=home via=delta"),
        "{journal}"
    );
    let state = fs::read_to_string(home.join("bundle-state.yaml")).unwrap();
    assert!(state.contains(&target_digest), "{state}");
    let rollback_dir = fx.dir.join(".tebako-bundle-rollback-airgap-home");
    assert!(rollback_dir.join("state.yaml").is_file());

    // -- wrong base digest: the same delta applied to the upgraded home
    //    fails by name and touches nothing.
    let out = cli(
        &home,
        &[
            "bundle",
            "upgrade",
            &home.to_string_lossy(),
            &delta_dir.to_string_lossy(),
        ],
    );
    assert_eq!(exit_code(&out), 70, "{}", combined(&out));
    assert!(
        combined(&out).contains("base digest mismatch"),
        "{}",
        combined(&out)
    );
    assert_eq!(
        fs::read(home.join("payloads/app/2.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-2.0.tfs")).unwrap()
    );

    // -- rollback restores the previous snapshot, journaled
    let out = cli(&home, &["bundle", "rollback", &home.to_string_lossy()]);
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        fs::read(home.join("payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    assert!(!home.join("payloads/app/2.0.tfs").exists());
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-rollback name=app version=1.0 mode=home"),
        "{journal}"
    );
    let state = fs::read_to_string(home.join("bundle-state.yaml")).unwrap();
    assert!(state.contains(&base_digest), "{state}");
    assert!(!rollback_dir.exists());
    // The snapshot is consumed once: a second rollback has nothing to restore.
    let out = cli(&home, &["bundle", "rollback", &home.to_string_lossy()]);
    assert_eq!(exit_code(&out), 65, "{}", combined(&out));
    assert!(
        combined(&out).contains("no recorded previous snapshot"),
        "{}",
        combined(&out)
    );

    // -- the advisory snapshot bundle for the installed set
    let ledger = fx.dir.join("ledger.yaml");
    fs::write(
        &ledger,
        "schema_version: 1\nentries:\n  - id: CVE-2026-0001\n    component: app\n    pin: \"1.0\"\n    severity: high\n    status: open\n    remediation: upgrade to app 2.0\n",
    )
    .unwrap();
    let advisory_bundle = fx.dir.join("advisory-bundle");
    let out = cli(
        &home,
        &[
            "advisory",
            "bundle",
            "--ledger",
            &ledger.to_string_lossy(),
            "--max-age",
            "30",
            "--out",
            &advisory_bundle.to_string_lossy(),
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(advisory_bundle
        .join("advisories/advisory-ledger.yaml")
        .is_file());
    assert!(advisory_bundle.join("vex.json").is_file());
    assert!(advisory_bundle.join("signatures/vex.json.asc").is_file());
    assert!(advisory_bundle
        .join("signatures/vex.json.pqc.asc")
        .is_file());
    let advisory_doc = read_yaml(&advisory_bundle.join("advisory-bundle.yaml"));
    assert_eq!(
        advisory_doc.get("signed").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        advisory_doc
            .get("inventory_source")
            .and_then(|v| v.as_str()),
        Some("installed-store")
    );
    let vex_text = fs::read_to_string(advisory_bundle.join("vex.json")).unwrap();
    let vex = tebako_json::parse(&vex_text).unwrap();
    assert!(
        matches!(vex.find("statements"), Some(tebako_json::Value::Array(items)) if items.len() == 1),
        "{vex_text}"
    );
    assert!(vex_text.contains("\"affected\""), "{vex_text}");

    // The bundle verifies offline before it is applied.
    let out = cli(
        &home,
        &["advisory", "verify", &advisory_bundle.to_string_lossy()],
    );
    assert!(out.status.success(), "{}", combined(&out));

    // -- apply replaces the local snapshot, atomically and journaled
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &advisory_bundle.to_string_lossy(),
            "--offline",
            "--json",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let applied = tebako_json::parse(&stdout(&out)).expect("advisory apply --json");
    assert_eq!(
        applied.find("advisory_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert!(home.join("advisories/advisory-ledger.yaml").is_file());
    assert!(home.join("advisories/vex.json").is_file());
    assert!(home.join("advisories/snapshot.yaml").is_file());
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(journal.contains("event=advisory-applied"), "{journal}");

    // Fresh: the gate passes (default window) and under an explicit --max-age.
    let out = cli(&home, &["advisory", "verify"]);
    assert!(out.status.success(), "{}", combined(&out));
    let out = cli(&home, &["advisory", "verify", "--max-age", "30", "--json"]);
    assert!(out.status.success(), "{}", combined(&out));
    let verified = tebako_json::parse(&stdout(&out)).expect("advisory verify --json");
    assert_eq!(
        verified.find("advisory_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert!(
        stdout(&out).contains("\"fresh\": true") || stdout(&out).contains("\"fresh\":true"),
        "{}",
        stdout(&out)
    );
    let out = cli(&home, &["audit", "--max-age", "30", "--count"]);
    assert!(out.status.success(), "{}", combined(&out));

    // Stale: an aged snapshot fails freshness BY NAME (exit 84), never silent.
    let snapshot_path = home.join("advisories/snapshot.yaml");
    let mut snapshot: serde_norway::Value =
        serde_norway::from_str(&fs::read_to_string(&snapshot_path).unwrap()).unwrap();
    let map = snapshot.as_mapping_mut().unwrap();
    map.insert(
        serde_norway::Value::String("generated_at".to_string()),
        serde_norway::Value::String("2020-01-01T00:00:00Z".to_string()),
    );
    map.insert(
        serde_norway::Value::String("expires_at".to_string()),
        serde_norway::Value::String("2020-01-31T00:00:00Z".to_string()),
    );
    fs::write(&snapshot_path, serde_norway::to_string(&snapshot).unwrap()).unwrap();
    let out = cli(&home, &["advisory", "verify", "--max-age", "30"]);
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("stale"), "{}", combined(&out));
    let out = cli(&home, &["advisory", "verify"]);
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("stale"), "{}", combined(&out));
    let out = cli(&home, &["audit", "--max-age", "30", "--count"]);
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("stale"), "{}", combined(&out));

    // A bundle generated in the past (SOURCE_DATE_EPOCH) with a 1-day
    // window is refused at apply and at verify by name.
    let stale_bundle = fx.dir.join("stale-advisory-bundle");
    let mut cmd = Command::new(tebako_bin());
    cmd.env("TEBAKO_HOME", &home)
        .env("TEBAKO_OFFLINE", "1")
        .env("TEBAKO_AIRGAP", "1")
        .env("SOURCE_DATE_EPOCH", "1577836800")
        .args([
            "advisory",
            "bundle",
            "--ledger",
            &ledger.to_string_lossy(),
            "--max-age",
            "1",
            "--out",
            &stale_bundle.to_string_lossy(),
            "--key",
            &keyid,
        ]);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", combined(&out));
    let out = cli(
        &home,
        &["advisory", "verify", &stale_bundle.to_string_lossy()],
    );
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("stale"), "{}", combined(&out));
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &stale_bundle.to_string_lossy(),
            "--offline",
        ],
    );
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("stale"), "{}", combined(&out));

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn delta_archive_applies_to_a_prefix_and_rolls_back() {
    let fx = Fixture::new("prefix");
    let bundle_v1 = fx.dir.join("bundle-v1");
    let bundle_v2 = fx.dir.join("bundle-v2");
    fx.bundle("app@1.0", &bundle_v1);
    fx.bundle("app@2.0", &bundle_v2);

    let home = fx.dir.join("key-home");
    fs::create_dir_all(&home).unwrap();
    let keyid = mint_dual_key(&home);

    // Prefix install: the integrity manifest is the installed state.
    let prefix = fx.dir.join("installed");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &bundle_v1,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    let manifest_v1 = fs::read(prefix.join("BUNDLE.files.yaml")).unwrap();
    let tool_dest = prefix.join(format!("bin/tebako{}", exe_suffix()));
    #[cfg(unix)]
    let tool_ino = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&tool_dest).unwrap().ino()
    };

    // A `.tar.gz` delta archive.
    let delta_archive = fx.dir.join("app-1.0-to-2.0.tar.gz");
    bundle::delta(
        &bundle::DeltaRequest {
            old: &bundle_v1,
            new: &bundle_v2,
            output: &delta_archive,
            keys: &tebako_cli::compliance::SigningKeys {
                keyid: Some(keyid.clone()),
                ..Default::default()
            },
        },
        &home,
    )
    .unwrap();
    assert!(delta_archive.is_file());

    let outcome = bundle::upgrade_bundle_in(&prefix, &delta_archive, &home).unwrap();
    assert_eq!(outcome.layout, "prefix");
    assert!(outcome.added >= 1, "{outcome:?}");
    assert!(!outcome.removed.is_empty(), "{outcome:?}");
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/2.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-2.0.tfs")).unwrap()
    );
    assert!(!prefix.join("home/payloads/app/1.0.tfs").exists());
    assert_eq!(
        fs::read(prefix.join("BUNDLE.files.yaml")).unwrap(),
        fs::read(bundle_v2.join("BUNDLE.files.yaml")).unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            fs::metadata(&tool_dest).unwrap().ino(),
            tool_ino,
            "untouched tools keep their inode"
        );
    }
    let journal = fs::read_to_string(prefix.join("home/journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-upgrade name=app version=2.0 mode=prefix via=delta"),
        "{journal}"
    );

    // The same delta again: the base digest no longer matches.
    let err = bundle::upgrade_bundle_in(&prefix, &delta_archive, &home).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("base digest mismatch"), "{err:?}");

    // Rollback restores the v1 payload and the v1 manifest.
    let rolled = bundle::rollback_bundle(&prefix).unwrap();
    assert_eq!(rolled.layout, "prefix");
    assert_eq!(rolled.version, "1.0");
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    assert!(!prefix.join("home/payloads/app/2.0.tfs").exists());
    assert_eq!(
        fs::read(prefix.join("BUNDLE.files.yaml")).unwrap(),
        manifest_v1
    );
    let journal = fs::read_to_string(prefix.join("home/journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-rollback name=app version=1.0 mode=prefix"),
        "{journal}"
    );
    let err = bundle::rollback_bundle(&prefix).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains("no recorded previous snapshot"),
        "{err:?}"
    );

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn delta_requires_both_signature_arms_and_fails_closed_on_tamper() {
    let fx = Fixture::new("arms");
    let bundle_v1 = fx.dir.join("bundle-v1");
    let bundle_v2 = fx.dir.join("bundle-v2");
    fx.bundle("app@1.0", &bundle_v1);
    fx.bundle("app@2.0", &bundle_v2);
    let home = fx.dir.join("key-home");
    fs::create_dir_all(&home).unwrap();

    // No key: a delta must be signed — a named refusal.
    let out = fx.dir.join("delta-unsigned");
    let err = bundle::delta(
        &bundle::DeltaRequest {
            old: &bundle_v1,
            new: &bundle_v2,
            output: &out,
            keys: &tebako_cli::compliance::SigningKeys::default(),
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("must be signed"), "{err:?}");
    assert!(!out.exists());

    // A classical-only key cannot serve the PQC arm: refused by name.
    let classical = tebako_signer::press_local_key(&home).unwrap();
    let err = bundle::delta(
        &bundle::DeltaRequest {
            old: &bundle_v1,
            new: &bundle_v2,
            output: &out,
            keys: &tebako_cli::compliance::SigningKeys {
                key_file: Some(home.join("keys/press-local.key")),
                ..Default::default()
            },
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("both arms"), "{err:?}");
    assert!(classical.keyid_hex().len() == 16);

    // Dual key: both arms, and a tampered arm or a dropped PQC arm fails closed.
    let keyid = mint_dual_key(&home);
    let delta_dir = fx.dir.join("delta");
    bundle::delta(
        &bundle::DeltaRequest {
            old: &bundle_v1,
            new: &bundle_v2,
            output: &delta_dir,
            keys: &tebako_cli::compliance::SigningKeys {
                keyid: Some(keyid),
                ..Default::default()
            },
        },
        &home,
    )
    .unwrap();
    let prefix = fx.dir.join("prefix");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &bundle_v1,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();

    // Tampered manifest bytes: the classical arm no longer verifies (71).
    let manifest_path = delta_dir.join("DELTA.yaml");
    let original = fs::read_to_string(&manifest_path).unwrap();
    fs::write(&manifest_path, original.replace("op: add", "op: change")).unwrap();
    let err = bundle::upgrade_bundle_in(&prefix, &delta_dir, &home).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    fs::write(&manifest_path, &original).unwrap();

    // A dropped PQC arm: the signed-with-both-arms claim fails closed (71).
    fs::remove_file(delta_dir.join("signatures/DELTA.yaml.pqc.asc")).unwrap();
    let err = bundle::upgrade_bundle_in(&prefix, &delta_dir, &home).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(
        err.message.contains("pqc") || err.message.contains("PQC"),
        "{err:?}"
    );
    // Nothing was touched by either refusal.
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn advisory_bundle_supports_an_sbom_and_unsigned_is_loud_and_refusable() {
    let fx = Fixture::new("advisory-unsigned");
    let bundle_v1 = fx.dir.join("bundle-v1");
    fx.bundle("app@1.0", &bundle_v1);
    let home = fx.dir.join("airgap-home");
    fs::create_dir_all(&home).unwrap();
    let out = cli(
        &home,
        &[
            "bundle",
            "install",
            &bundle_v1.to_string_lossy(),
            "--home",
            &home.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));

    let ledger = fx.dir.join("ledger.yaml");
    fs::write(
        &ledger,
        "schema_version: 1\nentries:\n  - id: CVE-2026-0002\n    component: app\n    pin: \"1.0\"\n    severity: critical\n    status: fixed-in-pin\n    fixed_in: \"2.0\"\n    remediation: upgrade to app 2.0\n",
    )
    .unwrap();
    // A minimal CycloneDX 1.6 document naming the same subject.
    let sbom = fx.dir.join("sbom.cdx.json");
    fs::write(
        &sbom,
        format!(
            "{{\"bomFormat\":\"CycloneDX\",\"specVersion\":\"1.6\",\"version\":1,\"metadata\":{{\"component\":{{\"type\":\"application\",\"name\":\"app\",\"version\":\"1.0\",\"purl\":\"pkg:generic/app@1.0\",\"hashes\":[{{\"alg\":\"SHA-256\",\"content\":\"{}\"}}]}}}},\"components\":[]}}\n",
            sha256_hex(b"subject")
        ),
    )
    .unwrap();

    // Unsigned (no key): loud, never pretending to be signed.
    let advisory_bundle = fx.dir.join("advisory-unsigned");
    let out = cli(
        &home,
        &[
            "advisory",
            "bundle",
            "--sbom",
            &sbom.to_string_lossy(),
            "--ledger",
            &ledger.to_string_lossy(),
            "--out",
            &advisory_bundle.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(stdout(&out).contains("UNSIGNED"), "{}", stdout(&out));
    assert!(stderr(&out).contains("UNSIGNED"), "{}", stderr(&out));
    assert!(advisory_bundle.join("sbom.cdx.json").is_file());
    assert!(!advisory_bundle.join("signatures").exists());
    let doc = read_yaml(&advisory_bundle.join("advisory-bundle.yaml"));
    assert_eq!(doc.get("signed").and_then(|v| v.as_bool()), Some(false));
    assert_eq!(
        doc.get("inventory_source").and_then(|v| v.as_str()),
        Some("sbom")
    );
    assert_eq!(
        doc.get("ledger_source").and_then(|v| v.as_str()),
        Some("supplied")
    );
    // The fixed-in-pin entry derives a not_affected VEX statement.
    let vex_text = fs::read_to_string(advisory_bundle.join("vex.json")).unwrap();
    assert!(vex_text.contains("not_affected"), "{vex_text}");
    assert!(vex_text.contains("pkg:generic/app@1.0"), "{vex_text}");

    // TEBAKO_REQUIRE_SIGNED=1 refuses the unsigned snapshot by name.
    let out = Command::new(tebako_bin())
        .env("TEBAKO_HOME", &home)
        .env("TEBAKO_OFFLINE", "1")
        .env("TEBAKO_AIRGAP", "1")
        .env("TEBAKO_REQUIRE_SIGNED", "1")
        .args([
            "advisory",
            "apply",
            &advisory_bundle.to_string_lossy(),
            "--offline",
        ])
        .output()
        .unwrap();
    assert_eq!(exit_code(&out), 71, "{}", combined(&out));
    assert!(combined(&out).contains("UNSIGNED"), "{}", combined(&out));

    // Tampered evidence fails the digest check by name (65).
    let vex_path = advisory_bundle.join("vex.json");
    let original = fs::read_to_string(&vex_path).unwrap();
    fs::write(&vex_path, original.replace("not_affected", "affected")).unwrap();
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &advisory_bundle.to_string_lossy(),
            "--offline",
        ],
    );
    assert_eq!(exit_code(&out), 65, "{}", combined(&out));
    fs::write(&vex_path, &original).unwrap();

    // Without the env gate the unsigned bundle applies (with a warning).
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &advisory_bundle.to_string_lossy(),
            "--offline",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(stderr(&out).contains("UNSIGNED"), "{}", stderr(&out));
    let out = cli(&home, &["advisory", "verify"]);
    assert!(out.status.success(), "{}", combined(&out));
    assert!(stdout(&out).contains("UNSIGNED"), "{}", stdout(&out));

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn delta_upgrade_and_rollback_preserve_an_applied_profile() {
    let fx = Fixture::new("profile-delta");
    // Two bundles carrying a declarative profile (spec 48 §1): v2 changes
    // the profile's environment default and a staged file's content.
    let profile_v1 = fx.dir.join("profile-v1.yaml");
    let profile_v2 = fx.dir.join("profile-v2.yaml");
    fs::write(
        &profile_v1,
        "schema_version: 1\nid: org-airgap\nenvironment:\n  LANG: en_US.UTF-8\nfiles:\n  - path: etc/app.conf\n    content: |\n      mode=a\n    mode: \"0600\"\n",
    )
    .unwrap();
    fs::write(
        &profile_v2,
        "schema_version: 1\nid: org-airgap\nenvironment:\n  LANG: en_US.UTF-8\n  TZ: UTC\nfiles:\n  - path: etc/app.conf\n    content: |\n      mode=b\n    mode: \"0600\"\n",
    )
    .unwrap();
    let bundle_with_profile = |target: &str, profile: &Path, out: &Path| {
        let mut env = BTreeMap::new();
        env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            fx.mirror.to_string_lossy().to_string(),
        );
        bundle::bundle_with(
            &BundleRequest {
                builder_home: &fx.builder_home,
                tools_dir: &fx.tools,
                target,
                also: &[],
                output: out,
                overlay: None,
                profile: Some(profile),
                evidence: None,
                archive: None,
                env: &env,
            },
            &Fetcher::new(),
        )
        .unwrap()
    };
    let bundle_v1 = fx.dir.join("bundle-v1");
    let bundle_v2 = fx.dir.join("bundle-v2");
    bundle_with_profile("app@1.0", &profile_v1, &bundle_v1);
    bundle_with_profile("app@2.0", &profile_v2, &bundle_v2);

    let home = fx.dir.join("key-home");
    fs::create_dir_all(&home).unwrap();
    let keyid = mint_dual_key(&home);

    let prefix = fx.dir.join("installed");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &bundle_v1,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    let staged_conf = prefix.join("home/profile/files/etc/app.conf");
    let staged_profile = prefix.join("home/profile/profile.yaml");
    assert!(staged_profile.is_file());
    assert_eq!(fs::read_to_string(&staged_conf).unwrap(), "mode=a\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&staged_conf).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let profile_v1_bytes = fs::read(&staged_profile).unwrap();

    // Delta + upgrade carry the profile's staged files as ordinary
    // content-addressed entries and re-apply the declared modes.
    let delta_dir = fx.dir.join("delta");
    bundle::delta(
        &bundle::DeltaRequest {
            old: &bundle_v1,
            new: &bundle_v2,
            output: &delta_dir,
            keys: &tebako_cli::compliance::SigningKeys {
                keyid: Some(keyid),
                ..Default::default()
            },
        },
        &home,
    )
    .unwrap();
    let entries = delta_entries(&delta_dir);
    assert!(
        entries
            .iter()
            .any(|(p, op)| p == "home/profile/profile.yaml" && op == "change"),
        "{entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|(p, op)| p == "home/profile/files/etc/app.conf" && op == "change"),
        "{entries:?}"
    );
    let outcome = bundle::upgrade_bundle_in(&prefix, &delta_dir, &home).unwrap();
    assert_eq!(outcome.layout, "prefix");
    assert_eq!(fs::read_to_string(&staged_conf).unwrap(), "mode=b\n");
    assert_eq!(
        fs::read(&staged_profile).unwrap(),
        fs::read(bundle_v2.join("home/profile/profile.yaml")).unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&staged_conf).unwrap().permissions().mode() & 0o777,
            0o600,
            "the profile's declared mode is re-applied after a delta upgrade"
        );
    }
    let journal = fs::read_to_string(prefix.join("home/journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-upgrade name=app version=2.0 mode=prefix via=delta"),
        "{journal}"
    );
    assert!(
        journal.contains("event=profile-applied id=org-airgap"),
        "{journal}"
    );

    // Rollback restores the profile and its staged file with the recorded
    // mode.
    bundle::rollback_bundle(&prefix).unwrap();
    assert_eq!(fs::read(&staged_profile).unwrap(), profile_v1_bytes);
    assert_eq!(fs::read_to_string(&staged_conf).unwrap(), "mode=a\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&staged_conf).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let _ = fs::remove_dir_all(&fx.dir);
}

// ---------------------------------------------------------------------
// The sneakernet medium (spec 50 §9): a signed media manifest with a
// monotonic revision and an expiry, offline verification with named
// rollback/expiry refusals, and the offline upgrade/advisory refresh
// carried on the medium.
// ---------------------------------------------------------------------

fn medium_state(home: &Path) -> serde_norway::Value {
    serde_norway::from_str(&fs::read_to_string(home.join("medium-state.yaml")).unwrap()).unwrap()
}

#[test]
fn medium_manifest_offline_upgrade_rollback_expiry_and_advisory_refresh_e2e() {
    let fx = Fixture::new("medium");
    let bundle_v1 = fx.dir.join("bundle-v1");
    let bundle_v2 = fx.dir.join("bundle-v2");
    fx.bundle("app@1.0", &bundle_v1);
    fx.bundle("app@2.0", &bundle_v2);

    // The air-gap host: an isolated TEBAKO_HOME with the 1.0 bundle
    // installed (and the trusted keyring the medium is signed with).
    let home = fx.dir.join("airgap-home");
    fs::create_dir_all(&home).unwrap();
    let out = cli(
        &home,
        &[
            "bundle",
            "install",
            &bundle_v1.to_string_lossy(),
            "--home",
            &home.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let keyid = mint_dual_key(&home);

    // The delta (app 1.0 -> 2.0) and an advisory snapshot for the
    // installed set, both made on the connected host.
    let delta_dir = fx.dir.join("delta-v1-v2");
    let out = cli(
        &home,
        &[
            "bundle",
            "delta",
            &bundle_v1.to_string_lossy(),
            &bundle_v2.to_string_lossy(),
            "--output",
            &delta_dir.to_string_lossy(),
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let ledger = fx.dir.join("ledger.yaml");
    fs::write(
        &ledger,
        "schema_version: 1\nentries:\n  - id: CVE-2026-0001\n    component: app\n    pin: \"1.0\"\n    severity: high\n    status: fixed-in-pin\n    fixed_in: \"2.0\"\n    remediation: upgrade to app 2.0\n",
    )
    .unwrap();
    let advisory_r1 = fx.dir.join("advisory-r1");
    let out = cli(
        &home,
        &[
            "advisory",
            "bundle",
            "--ledger",
            &ledger.to_string_lossy(),
            "--max-age",
            "30",
            "--revision",
            "1",
            "--out",
            &advisory_r1.to_string_lossy(),
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        read_yaml(&advisory_r1.join("advisory-bundle.yaml"))
            .get("revision")
            .and_then(|v| v.as_u64()),
        Some(1)
    );

    // A second advisory snapshot, revision 2, for the same installed set
    // (built here, before the upgrade, so the inventory stays the 1.0
    // set) — newer revision, applied after the refresh below.
    let advisory_r2 = fx.dir.join("advisory-r2");
    let out = cli(
        &home,
        &[
            "advisory",
            "bundle",
            "--ledger",
            &ledger.to_string_lossy(),
            "--max-age",
            "30",
            "--revision",
            "2",
            "--out",
            &advisory_r2.to_string_lossy(),
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));

    // -- the medium, revision 1: the delta + the advisory snapshot.
    let medium = fx.dir.join("medium-r1");
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &delta_dir.to_string_lossy(),
            &advisory_r1.to_string_lossy(),
            "--output",
            &medium.to_string_lossy(),
            "--max-age",
            "30",
            "--revision",
            "1",
            "--key",
            &keyid,
            "--json",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let produced = tebako_json::parse(&stdout(&out)).unwrap_or_else(|e| {
        panic!(
            "bundle medium --json: {e}\nstdout: {}\nstderr: {}",
            stdout(&out),
            stderr(&out)
        )
    });
    assert_eq!(
        produced.find("medium_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(produced.find("revision").and_then(|v| v.as_u64()), Some(1));
    let manifest_sha = produced
        .find("manifest_sha256")
        .and_then(|v| v.as_string())
        .unwrap();
    assert_eq!(
        manifest_sha,
        sha256_hex(&fs::read(medium.join("MEDIUM.yaml")).unwrap())
    );
    // The medium holds the two artifacts, the manifest and both arms.
    assert!(medium.join("delta-v1-v2.tar.gz").is_file());
    assert!(medium.join("advisory-r1.tar.gz").is_file());
    assert!(medium.join("MEDIUM.yaml").is_file());
    assert!(medium.join("signatures/MEDIUM.yaml.asc").is_file());
    assert!(medium.join("signatures/MEDIUM.yaml.pqc.asc").is_file());
    let doc = read_yaml(&medium.join("MEDIUM.yaml"));
    assert_eq!(doc.get("revision").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        doc.get("medium_manifest_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(doc.get("signed").and_then(|v| v.as_bool()), Some(true));
    let expires = doc
        .get("expires")
        .and_then(|v| v.as_str())
        .unwrap()
        .to_string();
    assert!(expires.ends_with('Z'), "{expires}");
    let files = doc.get("files").and_then(|v| v.as_sequence()).unwrap();
    assert_eq!(files.len(), 2, "{files:?}");
    let artifacts = doc.get("artifacts").and_then(|v| v.as_sequence()).unwrap();
    let delta_artifact = artifacts
        .iter()
        .find(|a| a.get("role").and_then(|r| r.as_str()) == Some("delta"))
        .expect("the delta artifact identity is on the medium manifest");
    assert!(delta_artifact
        .get("target_bundle_digest")
        .and_then(|d| d.as_str())
        .is_some_and(|d| d.starts_with("sha256:")));
    assert!(delta_artifact
        .get("base_bundle_digest")
        .and_then(|d| d.as_str())
        .is_some_and(|d| d.starts_with("sha256:")));
    assert!(artifacts
        .iter()
        .any(|a| a.get("role").and_then(|r| r.as_str()) == Some("advisory")));
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=medium-produced revision=1"),
        "{journal}"
    );

    // -- verify offline: every media file + both arms + the revision
    //    recorded only after full verification.
    let out = cli(
        &home,
        &[
            "bundle",
            "verify",
            &medium.to_string_lossy(),
            "--print-digest-banner",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let verified = stdout(&out);
    assert!(verified.contains("medium OK — revision 1"), "{verified}");
    assert!(verified.contains("2 media file(s) verified"), "{verified}");
    // The small-metadata channel: the banner names the digest, the
    // revision and the expiry.
    assert!(
        verified.contains("-----BEGIN TEBAKO MEDIUM DIGEST-----"),
        "{verified}"
    );
    assert!(
        verified.contains(&format!("medium sha256:{manifest_sha}")),
        "{verified}"
    );
    assert!(verified.contains("revision 1"), "{verified}");
    assert!(
        verified.contains(&format!("expires {expires}")),
        "{verified}"
    );
    assert!(
        verified.contains("-----END TEBAKO MEDIUM DIGEST-----"),
        "{verified}"
    );
    // The manifest path is accepted as the target spelling too.
    let out = cli(
        &home,
        &[
            "bundle",
            "verify",
            &medium.join("MEDIUM.yaml").to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let state = medium_state(&home);
    assert_eq!(state.get("revision").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        state.get("manifest_digest").and_then(|v| v.as_str()),
        Some(manifest_sha.as_str())
    );
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=medium-accepted revision=1"),
        "{journal}"
    );

    // -- a tampered media file is refused BY NAME (70) and the accepted
    //    state is untouched.
    let delta_on_medium = medium.join("delta-v1-v2.tar.gz");
    let original = fs::read(&delta_on_medium).unwrap();
    let mut tampered = original.clone();
    tampered.push(b'X');
    fs::write(&delta_on_medium, &tampered).unwrap();
    let out = cli(&home, &["bundle", "verify", &medium.to_string_lossy()]);
    assert_eq!(exit_code(&out), 70, "{}", combined(&out));
    assert!(
        combined(&out).contains("delta-v1-v2.tar.gz"),
        "{}",
        combined(&out)
    );
    assert!(
        combined(&out).contains("pins"),
        "the refusal names the pinned digest: {}",
        combined(&out)
    );
    fs::write(&delta_on_medium, &original).unwrap();
    // An unlisted file on the medium is refused too.
    fs::write(medium.join("smuggled.bin"), b"surprise\n").unwrap();
    let out = cli(&home, &["bundle", "verify", &medium.to_string_lossy()]);
    assert_eq!(exit_code(&out), 70, "{}", combined(&out));
    assert!(
        combined(&out).contains("smuggled.bin"),
        "{}",
        combined(&out)
    );
    fs::remove_file(medium.join("smuggled.bin")).unwrap();

    // -- the offline upgrade from the medium (app 1.0 -> 2.0): the delta
    //    archive rides the medium and applies as-is.
    let out = cli(
        &home,
        &[
            "bundle",
            "upgrade",
            &home.to_string_lossy(),
            &delta_on_medium.to_string_lossy(),
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        fs::read(home.join("payloads/app/2.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-2.0.tfs")).unwrap()
    );
    assert!(!home.join("payloads/app/1.0.tfs").exists());

    // -- the offline advisory/VEX refresh from the medium.
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &medium.join("advisory-r1.tar.gz").to_string_lossy(),
            "--offline",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(home.join("advisories/advisory-ledger.yaml").is_file());
    let snapshot = read_yaml(&home.join("advisories/snapshot.yaml"));
    assert_eq!(snapshot.get("revision").and_then(|v| v.as_u64()), Some(1));
    let out = cli(&home, &["advisory", "verify"]);
    assert!(out.status.success(), "{}", combined(&out));

    // -- a newer revision (2) supersedes revision 1; the replay of
    //    revision 1 is refused BY NAME (85) and records nothing.
    let medium2 = fx.dir.join("medium-r2");
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &delta_dir.to_string_lossy(),
            &advisory_r1.to_string_lossy(),
            "--output",
            &medium2.to_string_lossy(),
            "--max-age",
            "30",
            "--revision",
            "2",
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    let out = cli(&home, &["bundle", "verify", &medium2.to_string_lossy()]);
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        medium_state(&home).get("revision").and_then(|v| v.as_u64()),
        Some(2)
    );
    let out = cli(&home, &["bundle", "verify", &medium.to_string_lossy()]);
    assert_eq!(exit_code(&out), 85, "{}", combined(&out));
    assert!(
        combined(&out).contains("rollback refused"),
        "{}",
        combined(&out)
    );
    assert!(
        combined(&out).contains("already accepted revision 2"),
        "{}",
        combined(&out)
    );
    assert_eq!(
        medium_state(&home).get("revision").and_then(|v| v.as_u64()),
        Some(2),
        "a refused rollback records nothing"
    );

    // -- an expired manifest is refused BY NAME (84): produced with an
    //    old SOURCE_DATE_EPOCH and a one-day window.
    let expired = fx.dir.join("medium-expired");
    let past = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 2 * 86_400;
    let out = Command::new(tebako_bin())
        .env("TEBAKO_HOME", &home)
        .env("TEBAKO_OFFLINE", "1")
        .env("TEBAKO_AIRGAP", "1")
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .env("SOURCE_DATE_EPOCH", past.to_string())
        .args([
            "bundle",
            "medium",
            &delta_dir.to_string_lossy(),
            "--output",
            &expired.to_string_lossy(),
            "--max-age",
            "1",
            "--revision",
            "3",
            "--key",
            &keyid,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", combined(&out));
    let out = cli(&home, &["bundle", "verify", &expired.to_string_lossy()]);
    assert_eq!(exit_code(&out), 84, "{}", combined(&out));
    assert!(combined(&out).contains("EXPIRED"), "{}", combined(&out));
    assert_eq!(
        medium_state(&home).get("revision").and_then(|v| v.as_u64()),
        Some(2),
        "an expired manifest is never accepted"
    );

    // -- the advisory rollback is refused by the same revision rule: an
    //    applied revision 2 refuses the revision-1 snapshot by name (85).
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &advisory_r2.to_string_lossy(),
            "--offline",
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert_eq!(
        read_yaml(&home.join("advisories/snapshot.yaml"))
            .get("revision")
            .and_then(|v| v.as_u64()),
        Some(2)
    );
    let out = cli(
        &home,
        &[
            "advisory",
            "apply",
            &advisory_r1.to_string_lossy(),
            "--offline",
        ],
    );
    assert_eq!(exit_code(&out), 85, "{}", combined(&out));
    assert!(
        combined(&out).contains("advisory rollback refused"),
        "{}",
        combined(&out)
    );
    assert_eq!(
        read_yaml(&home.join("advisories/snapshot.yaml"))
            .get("revision")
            .and_then(|v| v.as_u64()),
        Some(2),
        "a refused advisory rollback leaves the applied snapshot in place"
    );

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn medium_manifest_requires_both_arms_and_fails_closed_on_tamper() {
    let fx = Fixture::new("medium-arms");
    let bundle_v1 = fx.dir.join("bundle-v1");
    fx.bundle("app@1.0", &bundle_v1);
    let home = fx.dir.join("key-home");
    fs::create_dir_all(&home).unwrap();
    let medium = fx.dir.join("medium");

    // No key: a medium must be signed — a named refusal (65).
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &bundle_v1.to_string_lossy(),
            "--output",
            &medium.to_string_lossy(),
            "--max-age",
            "30",
        ],
    );
    assert_eq!(exit_code(&out), 65, "{}", combined(&out));
    assert!(
        combined(&out).contains("must be signed"),
        "{}",
        combined(&out)
    );
    assert!(!medium.exists());

    // No expiry: a named refusal (65) — the manifest always carries one.
    let keyid = mint_dual_key(&home);
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &bundle_v1.to_string_lossy(),
            "--output",
            &medium.to_string_lossy(),
            "--key",
            &keyid,
        ],
    );
    assert_eq!(exit_code(&out), 65, "{}", combined(&out));
    assert!(combined(&out).contains("expiry"), "{}", combined(&out));

    // A classical-only key cannot serve the PQC arm: refused by name (71).
    tebako_signer::press_local_key(&home).unwrap();
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &bundle_v1.to_string_lossy(),
            "--output",
            &medium.to_string_lossy(),
            "--max-age",
            "30",
            "--key-file",
            &home.join("keys/press-local.key").to_string_lossy(),
        ],
    );
    assert_eq!(exit_code(&out), 71, "{}", combined(&out));
    assert!(combined(&out).contains("both arms"), "{}", combined(&out));

    // Dual key: the medium is emitted with both arms.
    let out = cli(
        &home,
        &[
            "bundle",
            "medium",
            &bundle_v1.to_string_lossy(),
            "--output",
            &medium.to_string_lossy(),
            "--max-age",
            "30",
            "--key",
            &keyid,
        ],
    );
    assert!(out.status.success(), "{}", combined(&out));
    assert!(medium.join("signatures/MEDIUM.yaml.asc").is_file());
    assert!(medium.join("signatures/MEDIUM.yaml.pqc.asc").is_file());

    // A tampered manifest (revision rewritten) breaks the classical arm (71).
    let manifest = medium.join("MEDIUM.yaml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, original.replace("revision: 1", "revision: 9")).unwrap();
    let out = cli(&home, &["bundle", "verify", &medium.to_string_lossy()]);
    assert_eq!(exit_code(&out), 71, "{}", combined(&out));
    fs::write(&manifest, &original).unwrap();

    // A dropped PQC arm fails the both-arms claim closed (71).
    fs::remove_file(medium.join("signatures/MEDIUM.yaml.pqc.asc")).unwrap();
    let out = cli(&home, &["bundle", "verify", &medium.to_string_lossy()]);
    assert_eq!(exit_code(&out), 71, "{}", combined(&out));
    assert!(
        combined(&out).contains("pqc") || combined(&out).contains("PQC"),
        "{}",
        combined(&out)
    );
    // Nothing was accepted by either refusal.
    assert!(!home.join("medium-state.yaml").exists());
    assert!(
        !home.join("journal.log").exists()
            || !fs::read_to_string(home.join("journal.log"))
                .unwrap()
                .contains("event=medium-accepted")
    );

    let _ = fs::remove_dir_all(&fx.dir);
}
