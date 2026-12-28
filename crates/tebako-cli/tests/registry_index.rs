//! Signed index mirror tests (spec 41 §10, tebako#1348): deterministic
//! build, offline verification, tamper/replay/rollback/yank refusals, the
//! resolve verb, the book's `mirror_index:` + `TEBAKO_MIRROR` selection,
//! and the installer's mirror-first path with named fallback. Everything
//! runs against `file://` mirrors and temp TEBAKO_HOMEs — no network.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use tebako_cli::error::TebakoError;
use tebako_cli::install;
use tebako_cli::registry_index::{self, BuildOptions, Pointer, Snapshot, VerifyOptions};
use tebako_resolve::{sha256_hex, Fetcher};

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-index-{tag}-{}", std::process::id()));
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

fn app_row(version: &str, ref_: &str, fields: &str) -> String {
    format!(
        "      - version: {version}\n        platforms: universal\n        release: {{ref: {ref_}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n{fields}"
    )
}

fn app_registry(rows: &[(&str, &str, &str)]) -> String {
    let mut yaml =
        String::from("schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n");
    for (version, ref_, fields) in rows {
        yaml.push_str(&app_row(version, ref_, fields));
    }
    yaml.push_str("    default: 1.0\n");
    yaml
}

fn yanked_fields() -> &'static str {
    "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: 1.0\n"
}

fn build(
    home: &Path,
    out: &Path,
    inputs: &[String],
    revision: Option<u64>,
    source_commit: Option<&str>,
) -> registry_index::BuildOutcome {
    registry_index::build(
        home,
        &BuildOptions {
            inputs,
            out_dir: out,
            revision,
            source_commit,
            key: None,
            key_file: None,
            pqc_key: None,
            pqc_key_file: None,
        },
    )
    .expect("build")
}

fn verify(
    home: &Path,
    mirror: &Path,
    opts: VerifyOptions,
) -> Result<(String, String), TebakoError> {
    registry_index::verify(home, &Fetcher::new(), mirror.to_str().unwrap(), &opts)
}

fn fresh_state(dir: &Path, tag: &str) -> Option<PathBuf> {
    Some(dir.join(format!("state-{tag}.yaml")))
}

fn expect_err(result: Result<(String, String), TebakoError>) -> TebakoError {
    match result {
        Ok((human, _)) => panic!("expected an error, got:\n{human}"),
        Err(e) => e,
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Sign a replacement snapshot with the press-local key and point the
/// pointer at it (a mirror run by a holder of the signing key).
fn publish_signed_snapshot(out: &Path, home: &Path, snapshot: &Snapshot) -> String {
    let mut bytes = serde_norway::to_string(snapshot).unwrap().into_bytes();
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    let digest = sha256_hex(&bytes);
    let dir = out.join("v1/snapshots");
    let name = format!("{digest}.yaml");
    fs::write(dir.join(&name), &bytes).unwrap();
    fs::write(
        dir.join(format!("{name}.sha256")),
        format!("{digest}  {name}\n"),
    )
    .unwrap();
    let key = tebako_signer::press_local_key(home).unwrap();
    let sig = tebako_signer::sign_detached(&bytes, &key.secret_key, &key.fingerprint).unwrap();
    fs::write(dir.join(format!("{name}.asc")), &sig).unwrap();
    let pointer = Pointer {
        schema_version: 1,
        kind: registry_index::POINTER_KIND.to_string(),
        revision: snapshot.revision,
        snapshot: digest.clone(),
    };
    let mut text = serde_norway::to_string(&pointer).unwrap();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    fs::write(out.join("v1/index.yaml"), text).unwrap();
    digest
}

fn load_snapshot(out: &Path, digest: &str) -> Snapshot {
    let path = out.join("v1/snapshots").join(format!("{digest}.yaml"));
    serde_norway::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

// ---------------------------------------------------------------------
// build determinism + verify sound
// ---------------------------------------------------------------------

#[test]
fn build_is_deterministic_and_verify_is_sound() {
    let dir = scratch("build");
    let home = dir.join("home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    fs::write(work.join("app-1.1.tfs"), b"app-1.1").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let r11 = tebako_http::file_url(&work.join("app-1.1.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    let bytes = app_registry(&[("1.0", &r10, ""), ("1.1", &r11, "")]);
    fs::write(&registry, &bytes).unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let out1 = dir.join("mirror1");
    let out2 = dir.join("mirror2");

    let first = build(&home, &out1, &inputs, None, None);
    assert_eq!(first.revision, 1);
    assert!(first.signed);
    assert_eq!(first.objects, 1);
    assert_eq!(first.snapshot.len(), 64);
    assert!(out1.join("v1/index.yaml").is_file());
    let snap_rel = format!("v1/snapshots/{}.yaml", first.snapshot);
    assert!(out1.join(&snap_rel).is_file());
    assert!(out1.join(format!("{snap_rel}.sha256")).is_file());
    assert!(out1.join(format!("{snap_rel}.asc")).is_file());

    // verify is sound and names the signed snapshot
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "build"),
        ..VerifyOptions::default()
    };
    let (human, json) = verify(&home, &out1, opts).unwrap();
    assert!(human.contains("index mirror verify: sound"), "{human}");
    assert!(human.contains("classical trusted"), "{human}");
    assert!(json.contains("\"verdict\": \"sound\""), "{json}");

    // an idempotent rebuild keeps the revision and the snapshot digest
    let again = build(&home, &out1, &inputs, None, None);
    assert_eq!(again.revision, 1);
    assert_eq!(again.snapshot, first.snapshot);

    // a fresh directory at the same revision renders byte-identical bytes
    let other = build(&home, &out2, &inputs, Some(1), None);
    assert_eq!(other.revision, 1);
    assert_eq!(other.snapshot, first.snapshot);
    assert_eq!(
        fs::read(out1.join(&snap_rel)).unwrap(),
        fs::read(out2.join(&snap_rel)).unwrap()
    );

    // a registry change advances the revision
    let changed = app_registry(&[("1.0", &r10, ""), ("1.1", &r11, ""), ("1.2", &r11, "")]);
    fs::write(&registry, &changed).unwrap();
    let second = build(&home, &out1, &inputs, None, None);
    assert_eq!(second.revision, 2);
    assert_ne!(second.snapshot, first.snapshot);
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "build2"),
        ..VerifyOptions::default()
    };
    let (human, _) = verify(&home, &out1, opts).unwrap();
    assert!(human.contains("index mirror verify: sound"), "{human}");

    // resolve emits the exact registry bytes
    let resolved = dir.join("resolved.yaml");
    let (human, json) = registry_index::resolve_verb(
        &home,
        &Fetcher::new(),
        out1.to_str().unwrap(),
        &tebako_http::file_url(&registry),
        Some(&resolved),
        true,
        fresh_state(&dir, "resolve"),
        false,
    )
    .unwrap();
    assert!(human.contains("index mirror resolve: sound"), "{human}");
    assert_eq!(fs::read(&resolved).unwrap(), changed.as_bytes());
    assert!(
        json.contains(&format!(
            "\"document\": \"{}\"",
            sha256_hex(changed.as_bytes())
        )),
        "{json}"
    );

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tamper refusals
// ---------------------------------------------------------------------

#[test]
fn verify_refuses_tampered_pointer_objects_and_signatures() {
    let dir = scratch("tamper");
    let home = dir.join("home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    fs::write(&registry, app_registry(&[("1.0", &r10, "")])).unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let baseline = dir.join("baseline");
    let built = build(&home, &baseline, &inputs, None, None);
    let object_digest = built.registries[0].document.clone();

    let check = |mirror: &Path, tag: &str, want_code: i32, want: &str| {
        let opts = VerifyOptions {
            require_signed: true,
            state_path: fresh_state(&dir, tag),
            ..VerifyOptions::default()
        };
        let err = expect_err(verify(&home, mirror, opts));
        assert_eq!(err.code, want_code, "{tag}: {err:?}");
        assert!(err.message.contains(want), "{tag}: {err:?}");
    };

    // the baseline is sound
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "ok"),
        ..VerifyOptions::default()
    };
    verify(&home, &baseline, opts).unwrap();

    // pointer revision disagrees with the snapshot
    let m = dir.join("m-pointer");
    copy_tree(&baseline, &m);
    let pointer = fs::read_to_string(m.join("v1/index.yaml"))
        .unwrap()
        .replace("revision: 1", "revision: 2");
    fs::write(m.join("v1/index.yaml"), pointer).unwrap();
    check(&m, "pointer", 80, "MirrorPointerMismatch");

    // snapshot bytes tampered under the same content address
    let m = dir.join("m-snapshot");
    copy_tree(&baseline, &m);
    let snap_path = m
        .join("v1/snapshots")
        .join(format!("{}.yaml", built.snapshot));
    let mut bytes = fs::read(&snap_path).unwrap();
    bytes.push(b'\n');
    fs::write(&snap_path, bytes).unwrap();
    check(&m, "snapshot", 80, "MirrorDigestMismatch");

    // missing snapshot sidecar
    let m = dir.join("m-sidecar");
    copy_tree(&baseline, &m);
    let sidecar = m
        .join("v1/snapshots")
        .join(format!("{}.yaml.sha256", built.snapshot));
    fs::remove_file(&sidecar).unwrap();
    check(&m, "sidecar", 80, "MirrorSidecarMissing");

    // object bytes tampered under the snapshot's document digest
    let m = dir.join("m-object");
    copy_tree(&baseline, &m);
    let obj = m.join("v1/objects").join(format!("{object_digest}.yaml"));
    let mut bytes = fs::read(&obj).unwrap();
    bytes.push(b' ');
    fs::write(&obj, bytes).unwrap();
    check(&m, "object", 80, "MirrorDigestMismatch");

    // forged snapshot signature: the valid signature over the OBJECT's
    // bytes does not validate over the snapshot bytes (same trusted key)
    let m = dir.join("m-sig");
    copy_tree(&baseline, &m);
    let object_asc = m
        .join("v1/objects")
        .join(format!("{object_digest}.yaml.asc"));
    let asc = asc_path(&m, &built.snapshot);
    fs::copy(&object_asc, &asc).unwrap();
    check(&m, "sig", 71, "MirrorSignatureInvalid");

    // unsigned snapshot: refused under require_signed, accepted loud otherwise
    let m = dir.join("m-unsigned");
    copy_tree(&baseline, &m);
    fs::remove_file(&asc_path(&m, &built.snapshot)).unwrap();
    let pqc = asc_path(&m, &built.snapshot).with_extension("pqc.asc");
    let _ = fs::remove_file(pqc);
    check(&m, "unsigned", 71, "UnsignedMirrorSnapshot");
    let opts = VerifyOptions {
        state_path: fresh_state(&dir, "unsigned-ok"),
        ..VerifyOptions::default()
    };
    let (human, _) = verify(&home, &m, opts).unwrap();
    assert!(human.contains("unsigned"), "{human}");

    let _ = fs::remove_dir_all(&dir);
}

fn asc_path(mirror: &Path, snapshot: &str) -> PathBuf {
    mirror
        .join("v1/snapshots")
        .join(format!("{snapshot}.yaml.asc"))
}

#[test]
fn an_untrusted_signer_is_a_72_refusal() {
    let dir = scratch("untrusted");
    let home = dir.join("home");
    let other = dir.join("other-home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    fs::write(&registry, app_registry(&[("1.0", &r10, "")])).unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let out = dir.join("mirror");
    build(&home, &out, &inputs, None, None);

    // populate the other home's trust store with a DIFFERENT key
    tebako_signer::press_local_key(&other).unwrap();

    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "untrusted"),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&other, &out, opts));
    assert_eq!(err.code, 72, "{err:?}");
    assert!(err.message.contains("MirrorSignerUntrusted"), "{err:?}");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// yank suppression + index mismatch + local authoritative check
// ---------------------------------------------------------------------

#[test]
fn verify_refuses_yank_suppression_and_index_mismatch() {
    let dir = scratch("yank");
    let home = dir.join("home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    fs::write(work.join("app-1.1.tfs"), b"app-1.1").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let r11 = tebako_http::file_url(&work.join("app-1.1.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    let yanked = app_registry(&[("1.0", &r10, ""), ("1.1", &r11, yanked_fields())]);
    fs::write(&registry, &yanked).unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let out = dir.join("mirror");
    let built = build(&home, &out, &inputs, None, None);

    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "base"),
        local_registry: Some(registry.to_string_lossy().into_owned()),
        ..VerifyOptions::default()
    };
    let (human, _) = verify(&home, &out, opts).unwrap();
    assert!(human.contains("1 yanked"), "{human}");

    // a snapshot that drops the yanked status row (re-signed by the key
    // holder) is still caught: the document declares the yank
    let suppressed = dir.join("m-suppressed");
    copy_tree(&out, &suppressed);
    let mut snapshot = load_snapshot(&suppressed, &built.snapshot);
    assert_eq!(snapshot.status.len(), 1);
    snapshot.status.clear();
    let digest = publish_signed_snapshot(&suppressed, &home, &snapshot);
    assert_ne!(digest, built.snapshot);
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "suppressed"),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &suppressed, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorYankSuppressed"), "{err:?}");

    // a snapshot whose row disagrees with its document is an index mismatch
    let drifted = dir.join("m-drifted");
    copy_tree(&out, &drifted);
    let mut snapshot = load_snapshot(&drifted, &built.snapshot);
    snapshot.payloads[0].sha256 = "0".repeat(64);
    publish_signed_snapshot(&drifted, &home, &snapshot);
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "drifted"),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &drifted, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorIndexMismatch"), "{err:?}");

    // the authoritative local document yanked a row the mirror (built
    // earlier) still shows active: --registry catches the suppression
    let yank_10 = "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: 1.1\n";
    let later = app_registry(&[("1.0", &r10, yank_10), ("1.1", &r11, "")]);
    fs::write(&registry, &later).unwrap();
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "local"),
        local_registry: Some(registry.to_string_lossy().into_owned()),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &out, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorYankSuppressed"), "{err:?}");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// replay and rollback memory
// ---------------------------------------------------------------------

#[test]
fn replay_and_rollback_are_refused_against_the_state_memory() {
    let dir = scratch("rollback");
    let home = dir.join("home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    fs::write(work.join("app-1.1.tfs"), b"app-1.1").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let r11 = tebako_http::file_url(&work.join("app-1.1.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    fs::write(&registry, app_registry(&[("1.0", &r10, "")])).unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let out = dir.join("mirror");
    let state = dir.join("state.yaml");

    let rev1 = build(&home, &out, &inputs, None, None);
    assert_eq!(rev1.revision, 1);
    let pointer_rev1 = fs::read(out.join("v1/index.yaml")).unwrap();
    let opts = VerifyOptions {
        require_signed: true,
        state_path: Some(state.clone()),
        record: true,
        ..VerifyOptions::default()
    };
    verify(&home, &out, opts).unwrap();
    let recorded = fs::read_to_string(&state).unwrap();
    assert!(recorded.contains("last_revision: 1"), "{recorded}");

    // revision 2 recorded in the same memory
    fs::write(
        &registry,
        app_registry(&[("1.0", &r10, ""), ("1.1", &r11, "")]),
    )
    .unwrap();
    let rev2 = build(&home, &out, &inputs, None, None);
    assert_eq!(rev2.revision, 2);
    let opts = VerifyOptions {
        require_signed: true,
        state_path: Some(state.clone()),
        record: true,
        ..VerifyOptions::default()
    };
    verify(&home, &out, opts).unwrap();
    assert!(fs::read_to_string(&state)
        .unwrap()
        .contains("last_revision: 2"));

    // the same revision with a different snapshot is a replay
    let replayed = build(
        &home,
        &out,
        &inputs,
        Some(2),
        Some("ffffffffffffffffffffffffffffffffffffffff"),
    );
    assert_eq!(replayed.revision, 2);
    assert_ne!(replayed.snapshot, rev2.snapshot);
    let opts = VerifyOptions {
        require_signed: true,
        state_path: Some(state.clone()),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &out, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorReplay"), "{err:?}");

    // republishing the older pointer is a rollback for a client that saw 2
    fs::write(out.join("v1/index.yaml"), &pointer_rev1).unwrap();
    let opts = VerifyOptions {
        require_signed: true,
        state_path: Some(state.clone()),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &out, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorRevisionRollback"), "{err:?}");

    // rollback works for a fresh client with no memory ...
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "fresh"),
        ..VerifyOptions::default()
    };
    let (human, _) = verify(&home, &out, opts).unwrap();
    assert!(human.contains("index mirror verify: sound"), "{human}");

    // ... and --min-revision refuses it even without a state file
    let opts = VerifyOptions {
        require_signed: true,
        state_path: fresh_state(&dir, "floor"),
        min_revision: Some(2),
        ..VerifyOptions::default()
    };
    let err = expect_err(verify(&home, &out, opts));
    assert_eq!(err.code, 80, "{err:?}");
    assert!(err.message.contains("MirrorRevisionRollback"), "{err:?}");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// the remaining named refusal classes
// ---------------------------------------------------------------------

#[test]
fn named_refusals_cover_objects_sidecars_status_and_resolve() {
    let dir = scratch("objects");
    let home = dir.join("home");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("app-1.0.tfs"), b"app-1.0").unwrap();
    fs::write(work.join("app-1.1.tfs"), b"app-1.1").unwrap();
    let r10 = tebako_http::file_url(&work.join("app-1.0.tfs"));
    let r11 = tebako_http::file_url(&work.join("app-1.1.tfs"));
    let registry = work.join("tpkg-registry.yaml");
    fs::write(
        &registry,
        app_registry(&[("1.0", &r10, ""), ("1.1", &r11, "")]),
    )
    .unwrap();
    let inputs = vec![registry.to_string_lossy().into_owned()];
    let out = dir.join("mirror");
    let built = build(&home, &out, &inputs, None, None);
    let document = built.registries[0].document.clone();

    let check = |mirror: &Path, tag: &str, want_code: i32, want: &str| {
        let opts = VerifyOptions {
            require_signed: true,
            state_path: fresh_state(&dir, tag),
            ..VerifyOptions::default()
        };
        let err = expect_err(verify(&home, mirror, opts));
        assert_eq!(err.code, want_code, "{tag}: {err:?}");
        assert!(err.message.contains(want), "{tag}: {err:?}");
    };

    // a build refuses to overwrite an immutable object with different bytes
    let tampered = dir.join("m-build");
    copy_tree(&out, &tampered);
    fs::write(
        tampered.join("v1/objects").join(format!("{document}.yaml")),
        b"different bytes at the same content address",
    )
    .unwrap();
    let err = registry_index::build(
        &home,
        &BuildOptions {
            inputs: &inputs,
            out_dir: &tampered,
            revision: None,
            source_commit: None,
            key: None,
            key_file: None,
            pqc_key: None,
            pqc_key_file: None,
        },
    )
    .unwrap_err();
    assert_eq!(err.code, 80, "{err:?}");
    assert!(
        err.message.contains("MirrorObjectDigestMismatch"),
        "{err:?}"
    );

    // a malformed sidecar is not a silent missing-sidecar
    let m = dir.join("m-malformed");
    copy_tree(&out, &m);
    let snap_sidecar = m
        .join("v1/snapshots")
        .join(format!("{}.yaml.sha256", built.snapshot));
    fs::write(&snap_sidecar, "not a sha256 sidecar\n").unwrap();
    check(&m, "malformed", 80, "MirrorSidecarMalformed");

    // a snapshot naming an object the mirror does not serve
    let m = dir.join("m-missing");
    copy_tree(&out, &m);
    fs::remove_file(m.join("v1/objects").join(format!("{document}.yaml"))).unwrap();
    check(&m, "missing", 80, "MirrorObjectMissing");

    // an unsigned object is refused under require_signed
    let m = dir.join("m-unsigned-object");
    copy_tree(&out, &m);
    fs::remove_file(m.join("v1/objects").join(format!("{document}.yaml.asc"))).unwrap();
    let _ = fs::remove_file(
        m.join("v1/objects")
            .join(format!("{document}.yaml.pqc.asc")),
    );
    check(&m, "unsigned-object", 71, "UnsignedMirrorObject");

    // a snapshot registry entry that disagrees with its document
    let m = dir.join("m-inconsistent");
    copy_tree(&out, &m);
    let mut snapshot = load_snapshot(&m, &built.snapshot);
    snapshot.registries[0].rows += 1;
    publish_signed_snapshot(&m, &home, &snapshot);
    check(&m, "inconsistent", 80, "MirrorObjectInconsistent");

    // resolve naming a registry the mirror does not index
    let err = registry_index::resolve_verb(
        &home,
        &Fetcher::new(),
        out.to_str().unwrap(),
        "tfs:github:someone/other-registry",
        None,
        true,
        fresh_state(&dir, "resolve-missing"),
        false,
    )
    .unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("MirrorRegistryMissing"), "{err:?}");

    // status and advisory rows the document declares cannot be altered
    let yanked = format!(
        "{}advisories:\n  schema_version: 1\n  entries:\n    - id: CVE-2026-99999\n      component: app\n      pin: \"1.1\"\n      severity: high\n      status: open\n      remediation: upgrade past 1.1\n",
        app_registry(&[("1.0", &r10, ""), ("1.1", &r11, yanked_fields())])
    );
    fs::write(&registry, &yanked).unwrap();
    let out_yank = dir.join("mirror-yank");
    let built_yank = build(&home, &out_yank, &inputs, None, None);
    let mut snapshot = load_snapshot(&out_yank, &built_yank.snapshot);
    assert_eq!(snapshot.status.len(), 1);
    snapshot.status[0].state = "withdrawn".to_string();
    let m = dir.join("m-status");
    copy_tree(&out_yank, &m);
    publish_signed_snapshot(&m, &home, &snapshot);
    check(&m, "status", 80, "MirrorStatusMismatch");

    let mut snapshot = load_snapshot(&out_yank, &built_yank.snapshot);
    assert_eq!(snapshot.advisories.len(), 1);
    snapshot.advisories.clear();
    let m = dir.join("m-advisory");
    copy_tree(&out_yank, &m);
    publish_signed_snapshot(&m, &home, &snapshot);
    check(&m, "advisory", 80, "MirrorAdvisoryMismatch");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// installer: mirror-first, tamper falls back by name, TEBAKO_MIRROR
// ---------------------------------------------------------------------

struct InstallFixture {
    dir: PathBuf,
    home: PathBuf,
    work: PathBuf,
    shim_binary: PathBuf,
}

impl InstallFixture {
    fn new(tag: &str) -> InstallFixture {
        let dir = scratch(tag);
        let home = dir.join("home");
        let work = dir.join("work");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&work).unwrap();
        let shim_binary = dir.join("tebako-shim");
        fs::write(&shim_binary, b"#!/bin/sh\n").unwrap();
        cached_ruby_runtimes(&home);
        InstallFixture {
            dir,
            home,
            work,
            shim_binary,
        }
    }

    fn payload(&self, name: &str, bytes: &[u8]) -> String {
        let path = self.work.join(name);
        fs::write(&path, entry_image(bytes)).unwrap();
        tebako_http::file_url(&path)
    }

    fn journal(&self) -> String {
        fs::read_to_string(self.home.join("journal.log")).unwrap_or_default()
    }
}

impl Drop for InstallFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn install_tries_the_mirror_first_and_falls_back_by_name() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = InstallFixture::new("install");
    let r10 = fx.payload("app-1.0.tfs", b"app-1.0-bytes");
    let r20 = fx.payload("app-2.0.tfs", b"app-2.0-bytes");
    let registry = fx.work.join("tpkg-registry.yaml");
    let yaml = app_registry(&[("1.0", &r10, ""), ("2.0", &r20, "")]);
    fs::write(&registry, &yaml).unwrap();
    let reg_url = tebako_http::file_url(&registry);
    let mirror = fx.dir.join("mirror");
    build(
        &fx.home,
        &mirror,
        &[registry.to_string_lossy().into_owned()],
        None,
        None,
    );
    let mirror_base = tebako_http::file_url(&mirror);
    let opts = tebako_shim::config::AddRegistryOptions {
        mirror_index: Some(mirror_base.clone()),
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_url,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();

    // 1.0 resolves through the mirror
    let outcome = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(outcome.version, "1.0");
    let journal = fx.journal();
    assert!(
        journal.contains("event=index-mirror-resolved")
            && journal.contains(&format!("registry={reg_url}"))
            && journal.contains(&format!("mirror={mirror_base}")),
        "{journal}"
    );
    assert!(
        !journal.contains("event=index-mirror-fallback"),
        "{journal}"
    );

    // tamper the mirror's snapshot signature: 2.0 falls back to the
    // registry's own ref, with the named refusal in the journal
    let snapshot_asc = fs::read_dir(mirror.join("v1/snapshots"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.ends_with(".yaml.asc")
        })
        .unwrap();
    let object_asc = fs::read_dir(mirror.join("v1/objects"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.ends_with(".yaml.asc")
        })
        .unwrap();
    fs::copy(&object_asc, &snapshot_asc).unwrap();
    let outcome = install::install(&fx.home, "app@2.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(outcome.version, "2.0");
    let journal = fx.journal();
    assert!(
        journal.contains("event=index-mirror-refused")
            && journal.contains("code=71")
            && journal.contains("MirrorSignatureInvalid"),
        "{journal}"
    );
    assert!(
        journal.contains("event=index-mirror-fallback") && journal.contains("source=primary"),
        "{journal}"
    );

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn mirror_index_config_grammar_and_tebako_mirror_override() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = scratch("cfg");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let reg_ref = tebako_http::file_url(&dir.join("tpkg-registry.yaml"));
    let base = tebako_http::file_url(&mirror);

    // http:// is refused by name at config write time (no default host,
    // no plaintext mirror)
    let bad = tebako_shim::config::AddRegistryOptions {
        mirror_index: Some("http://mirror.example/tpkg".to_string()),
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let err = tebako_shim::config::add_registry(&home, &reg_ref, &bad).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("mirror_index"), "{err:?}");

    // the file:// base round-trips through the config book
    let ok = tebako_shim::config::AddRegistryOptions {
        mirror_index: Some(base.clone()),
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    tebako_shim::config::add_registry(&home, &reg_ref, &ok).unwrap();
    let cfg = tebako_shim::config::load_config(&home).unwrap();
    let rows = cfg.registry_book().unwrap();
    assert_eq!(rows.len(), 1);
    let entry = rows[0].entry;
    assert_eq!(entry.mirror_index.as_deref(), Some(base.as_str()));

    // TEBAKO_MIRROR: absent/empty defers, off disables, any base overrides
    let original = std::env::var(registry_index::MIRROR_ENV).ok();
    std::env::remove_var(registry_index::MIRROR_ENV);
    assert_eq!(registry_index::mirror_base_for(entry), Some(base.clone()));
    std::env::set_var(registry_index::MIRROR_ENV, "");
    assert_eq!(registry_index::mirror_base_for(entry), Some(base.clone()));
    std::env::set_var(registry_index::MIRROR_ENV, "off");
    assert_eq!(registry_index::mirror_base_for(entry), None);
    std::env::set_var(registry_index::MIRROR_ENV, "none");
    assert_eq!(registry_index::mirror_base_for(entry), None);
    std::env::set_var(registry_index::MIRROR_ENV, "https://mirror.example/tpkg");
    assert_eq!(
        registry_index::mirror_base_for(entry).as_deref(),
        Some("https://mirror.example/tpkg")
    );
    match original {
        Some(v) => std::env::set_var(registry_index::MIRROR_ENV, v),
        None => std::env::remove_var(registry_index::MIRROR_ENV),
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn offline_refuses_a_remote_mirror_and_resolves_from_the_primary() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = InstallFixture::new("offline");
    let r10 = fx.payload("app-1.0.tfs", b"app-1.0-bytes");
    let registry = fx.work.join("tpkg-registry.yaml");
    fs::write(&registry, app_registry(&[("1.0", &r10, "")])).unwrap();
    let reg_url = tebako_http::file_url(&registry);
    let opts = tebako_shim::config::AddRegistryOptions {
        mirror_index: Some("https://mirror.invalid/tpkg".to_string()),
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_url,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let saved_offline = std::env::var("TEBAKO_OFFLINE").ok();
    let saved_mirror = std::env::var(registry_index::MIRROR_ENV).ok();
    // cache the payload online with the mirror disabled (the remote
    // mirror is never contacted in this test), so the offline pass is a
    // cache hit after resolving the registry from the primary ref
    std::env::set_var(registry_index::MIRROR_ENV, "off");
    std::env::remove_var("TEBAKO_OFFLINE");
    install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary))
        .expect("online pre-install caches the payload");
    std::env::remove_var(registry_index::MIRROR_ENV);
    std::env::set_var("TEBAKO_OFFLINE", "1");
    let result = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary));
    match saved_offline {
        Some(v) => std::env::set_var("TEBAKO_OFFLINE", v),
        None => std::env::remove_var("TEBAKO_OFFLINE"),
    }
    match saved_mirror {
        Some(v) => std::env::set_var(registry_index::MIRROR_ENV, v),
        None => std::env::remove_var(registry_index::MIRROR_ENV),
    }
    let outcome = result.expect("offline install via the primary registry");
    assert_eq!(outcome.version, "1.0");
    let journal = fx.journal();
    assert!(
        journal.contains("event=index-mirror-refused")
            && journal.contains("code=69")
            && journal.contains("Offline"),
        "{journal}"
    );
    assert!(journal.contains("event=index-mirror-fallback"), "{journal}");

    let _ = fs::remove_dir_all(&fx.dir);
}
