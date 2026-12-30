//! `tebako oci export | import | verify` — the air-gap OCI image-layout
//! verbs (spec 38 §14). Strictly offline: temp TEBAKO_HOMEs, loopback
//! nothing, every command spawned against its own env.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-oci-layout-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

fn run(home: &Path, cwd: &Path, args: &[&str]) -> Run {
    let out = Command::new(tebako_bin())
        .args(args)
        .current_dir(cwd)
        .env("TEBAKO_HOME", home)
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .env_remove("SOURCE_DATE_EPOCH")
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The `--json` document on stdout (the banner rides stderr for `--json`).
fn json_doc(run: &Run) -> tebako_json::Value {
    tebako_json::parse(run.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not the JSON document: {e}\nstdout: {}\nstderr: {}",
            run.stdout, run.stderr
        )
    })
}

fn embedded_manifest_yaml(name: &str, version: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        "b".repeat(64)
    )
}

/// A ZIP image carrying an embedded manifest (mountable by the tfs ZIP
/// backend) — the fixture shape the install tests use.
fn make_payload(path: &Path, name: &str, version: &str, marker: &str) {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer
        .write_all(embedded_manifest_yaml(name, version).as_bytes())
        .unwrap();
    writer.start_file(format!("bin/{name}"), options).unwrap();
    writer
        .write_all(format!("#!/bin/sh\necho {marker}\n").as_bytes())
        .unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    fs::write(path, bytes).unwrap();
}

/// The platform string the runtime store scans by (the shard's `platform`).
fn host_platform() -> String {
    tpkg::runtime_store::platform_string().to_string()
}

/// A deterministic gzipped-tar runtime bundle (spec 36 §2): the exe, the
/// env image and the closing SHA256SUMS.
fn make_bundle(dir: &Path, lv: &str, tebako_version: &str) -> (PathBuf, String, Vec<u8>, Vec<u8>) {
    let platform = host_platform();
    let suffix = tpkg::runtime_store::exe_suffix();
    let stem = format!("tebako-runtime-{tebako_version}-ruby-{lv}-{platform}");
    let exe_name = format!("{stem}{suffix}");
    let image_name = format!("{stem}.tfs");
    let exe = format!("fake runtime exe {lv}\n").into_bytes();
    let image = format!("fake env image {lv}\n").into_bytes();
    let sums = format!(
        "{exe_sha}  {exe_name}\n{image_sha}  {image_name}\n",
        exe_sha = sha256_hex(&exe),
        image_sha = sha256_hex(&image)
    );
    let bundle_path = dir.join(format!("{stem}.tar.gz"));
    let file = fs::File::create(&bundle_path).unwrap();
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    for (name, bytes, mode) in [
        (exe_name.as_str(), exe.as_slice(), 0o755u32),
        (image_name.as_str(), image.as_slice(), 0o444u32),
        ("SHA256SUMS", sums.as_bytes(), 0o644u32),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(bytes.len() as u64);
        header.set_mode(mode);
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        builder.append_data(&mut header, name, bytes).unwrap();
    }
    let enc = builder.into_inner().unwrap();
    enc.finish().unwrap();
    let bundle_bytes = fs::read(&bundle_path).unwrap();
    let bundle_sha = sha256_hex(&bundle_bytes);
    let bundle_name = format!("{stem}.tar.gz");
    let shard = format!(
        "{{\"tebako_version\":\"{tebako_version}\",\"contract_version\":2,\"ruby_version\":\"{lv}\",\"platform\":\"{platform}\",\"filename\":\"{exe_name}\",\"sha256\":\"{}\",\"size_bytes\":{},\"image\":{{\"filename\":\"{image_name}\",\"sha256\":\"{}\",\"size_bytes\":{}}},\"bundle\":{{\"filename\":\"{bundle_name}\",\"sha256\":\"{bundle_sha}\",\"size_bytes\":{}}}}}",
        sha256_hex(&exe),
        exe.len(),
        sha256_hex(&image),
        image.len(),
        bundle_bytes.len(),
    );
    let shard_path = dir.join(format!("{stem}.manifest.json"));
    fs::write(&shard_path, &shard).unwrap();
    (bundle_path, shard_path.display().to_string(), exe, image)
}

/// Make a read-only layout blob writable (the reader discipline no longer
/// applies: the test is the tamperer).
fn make_writable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(not(unix))]
    {
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(path, perms).unwrap();
    }
}

#[test]
fn export_local_payload_signs_the_layout_manifest_and_verifies_offline() {
    let dir = scratch("sign");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");
    let layout = dir.join("layout");

    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &payload.display().to_string(),
            "--layout",
            &layout.display().to_string(),
            "--sign",
            "--json",
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    let doc = json_doc(&out);
    assert_eq!(
        doc.find("oci_layout_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(
        doc.find("command").and_then(|v| v.as_string()).as_deref(),
        Some("export")
    );
    let manifest = doc.find("layoutManifest").unwrap();
    assert_eq!(
        manifest
            .find("signed")
            .and_then(|v| { matches!(v, tebako_json::Value::Bool(true)).then_some(true) }),
        Some(true),
        "{doc:?}"
    );
    // the layout carrier is conformant: marker, index, blobs
    assert!(layout.join("oci-layout").is_file());
    assert!(layout.join("index.json").is_file());
    let index = fs::read_to_string(layout.join("index.json")).unwrap();
    assert!(
        index.contains("application/vnd.oci.image.index.v1+json"),
        "{index}"
    );
    assert!(
        index.contains("\"org.opencontainers.image.ref.name\":\"1.0\""),
        "{index}"
    );
    // the signature sibling artifact rode into the layout (the derived tag)
    let layer_sha = sha256_hex(&fs::read(&payload).unwrap());
    let sig_tag = format!("sha256-{layer_sha}.asc");
    assert!(
        index.contains(&format!(
            "\"org.opencontainers.image.ref.name\":\"{sig_tag}\""
        )),
        "{index}"
    );
    // the signed sidecar: tebako-layout.yaml + its classical arm
    let sidecar = layout.join("tebako-layout.yaml");
    assert!(sidecar.is_file());
    let sidecar_text = fs::read_to_string(&sidecar).unwrap();
    assert!(
        sidecar_text.contains("tebako-oci-layout-manifest"),
        "{sidecar_text}"
    );
    assert!(
        sidecar_text.contains(&format!("sha256:{layer_sha}")),
        "{sidecar_text}"
    );
    assert!(layout.join("tebako-layout.yaml.asc").is_file());

    // offline verification: digests + signatures, no network
    let verify = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            &layout.display().to_string(),
            "--require-signed",
            "--json",
        ],
    );
    assert_eq!(verify.code, 0, "{}", verify.all());
    let doc = json_doc(&verify);
    assert_eq!(
        doc.find("oci_layout_schema").and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(
        doc.find("command").and_then(|v| v.as_string()).as_deref(),
        Some("verify")
    );
    assert_eq!(
        doc.find("status").and_then(|v| v.as_string()).as_deref(),
        Some("verified"),
        "{doc:?}"
    );
    assert_eq!(
        doc.find("layoutManifest")
            .and_then(|m| m.find("state"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("verified")
    );
    let artifacts = match doc.find("artifacts") {
        Some(tebako_json::Value::Array(items)) => items,
        other => panic!("artifacts is not an array: {other:?}"),
    };
    let payload_row = artifacts
        .iter()
        .find(|a| a.find("class").and_then(|v| v.as_string()).as_deref() == Some("payload"))
        .expect("the payload artifact row");
    assert_eq!(
        payload_row
            .find("signature")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("verified"),
        "{payload_row:?}"
    );
    assert!(
        payload_row
            .find("signer")
            .and_then(|v| v.as_string())
            .is_some(),
        "{payload_row:?}"
    );
    // without --require-signed the same layout verifies too
    let plain = run(
        &home,
        &dir,
        &["oci", "verify", "--layout", &layout.display().to_string()],
    );
    assert_eq!(plain.code, 0, "{}", plain.all());
    assert!(plain.stdout.contains("verified"), "{}", plain.stdout);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_unsigned_layout_says_so_and_requires_signed_refuses_it_by_name() {
    let dir = scratch("unsigned");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");
    let layout = dir.join("layout");
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &payload.display().to_string(),
            "--layout",
            &layout.display().to_string(),
            "--json",
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    let doc = json_doc(&out);
    assert!(matches!(
        doc.find("layoutManifest").and_then(|m| m.find("signed")),
        Some(tebako_json::Value::Bool(false))
    ));

    let verify = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            &layout.display().to_string(),
            "--json",
        ],
    );
    assert_eq!(verify.code, 0, "{}", verify.all());
    let doc = json_doc(&verify);
    assert_eq!(
        doc.find("status").and_then(|v| v.as_string()).as_deref(),
        Some("unsigned")
    );
    let notes = doc.find("notes").unwrap();
    let tebako_json::Value::Array(items) = notes else {
        panic!("notes is not an array")
    };
    assert!(
        items.iter().any(|n| n
            .as_string()
            .is_some_and(|s| s.contains("unsigned") && s.contains("signature"))),
        "{items:?}"
    );

    let strict = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            &layout.display().to_string(),
            "--require-signed",
            "--json",
        ],
    );
    assert_eq!(strict.code, 71, "{}", strict.all());
    assert!(
        strict.all().contains("OciLayoutSignatureMissing"),
        "{}",
        strict.all()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_archive_is_deterministic_and_a_layout_round_trips_through_it() {
    let dir = scratch("archive");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");

    let mut archives = Vec::new();
    for parent in ["a", "b"] {
        let base = dir.join(parent);
        fs::create_dir_all(&base).unwrap();
        let layout = base.join("layout");
        let archive = base.join("layout.tar.gz");
        let out = run(
            &home,
            &base,
            &[
                "oci",
                "export",
                &payload.display().to_string(),
                "--layout",
                &layout.display().to_string(),
                "--archive",
                &archive.display().to_string(),
            ],
        );
        assert_eq!(out.code, 0, "{}", out.all());
        archives.push(archive);
    }
    let first = fs::read(&archives[0]).unwrap();
    let second = fs::read(&archives[1]).unwrap();
    assert_eq!(
        sha256_hex(&first),
        sha256_hex(&second),
        "two packs of unchanged bytes must be byte-identical"
    );

    // verify accepts the archive (extracted in-process)
    let verify = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            &archives[0].display().to_string(),
            "--json",
        ],
    );
    assert_eq!(verify.code, 0, "{}", verify.all());
    let doc = json_doc(&verify);
    assert_eq!(
        doc.find("status").and_then(|v| v.as_string()).as_deref(),
        Some("unsigned")
    );

    // re-export from the archive (no network): the index is reproduced
    let again = dir.join("again").join("layout");
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &archives[0].display().to_string(),
            "--layout",
            &again.display().to_string(),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    assert_eq!(
        fs::read_to_string(again.join("index.json")).unwrap(),
        fs::read_to_string(dir.join("a").join("layout").join("index.json")).unwrap()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_tampered_layout_fails_by_name_never_silently() {
    let dir = scratch("tamper");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");
    let payload_sha = sha256_hex(&fs::read(&payload).unwrap());

    // one pristine layout per case
    let fresh = |tag: &str| -> PathBuf {
        let layout = dir.join(tag);
        let out = run(
            &home,
            &dir,
            &[
                "oci",
                "export",
                &payload.display().to_string(),
                "--layout",
                &layout.display().to_string(),
            ],
        );
        assert_eq!(out.code, 0, "{}", out.all());
        layout
    };

    // 1. a tampered layer blob → Sha256Mismatch (70)
    let layout = fresh("blob");
    let blob = layout.join("blobs").join("sha256").join(&payload_sha);
    make_writable(&blob);
    fs::write(&blob, b"tampered payload bytes").unwrap();
    let out = run(
        &home,
        &dir,
        &["oci", "verify", "--layout", &layout.display().to_string()],
    );
    assert_eq!(out.code, 70, "{}", out.all());
    assert!(out.all().contains("Sha256Mismatch"), "{}", out.all());

    // 2. a missing blob → OciLayoutBlobMissing (69)
    let layout = fresh("missing");
    let blob = layout.join("blobs").join("sha256").join(&payload_sha);
    make_writable(&blob);
    fs::remove_file(&blob).unwrap();
    let out = run(
        &home,
        &dir,
        &["oci", "verify", "--layout", &layout.display().to_string()],
    );
    assert_eq!(out.code, 69, "{}", out.all());
    assert!(out.all().contains("OciLayoutBlobMissing"), "{}", out.all());

    // 3. an unknown media type in index.json → OciLayoutUnknownMediaType (65)
    let layout = fresh("media");
    let index_path = layout.join("index.json");
    let index = fs::read_to_string(&index_path).unwrap();
    let mutated = index.replace(
        "application/vnd.oci.image.manifest.v1+json",
        "application/vnd.example.unknown+json",
    );
    assert_ne!(index, mutated);
    fs::write(&index_path, mutated).unwrap();
    let out = run(
        &home,
        &dir,
        &["oci", "verify", "--layout", &layout.display().to_string()],
    );
    assert_eq!(out.code, 65, "{}", out.all());
    assert!(
        out.all().contains("OciLayoutUnknownMediaType"),
        "{}",
        out.all()
    );

    // 4. an edited sidecar (the payload's manifest digest swapped for
    //    another valid digest) → OciLayoutManifestMismatch (70)
    let layout = fresh("sidecar");
    let sidecar = layout.join("tebako-layout.yaml");
    let text = fs::read_to_string(&sidecar).unwrap();
    let marker = "manifest: sha256:";
    let start = text
        .find(marker)
        .expect("the sidecar lists a manifest digest")
        + marker.len();
    let end = start + 64;
    let zeros = "0".repeat(64);
    let mutated = format!("{}{}{}", &text[..start], zeros, &text[end..]);
    assert_ne!(text, mutated);
    fs::write(&sidecar, &mutated).unwrap();
    let out = run(
        &home,
        &dir,
        &["oci", "verify", "--layout", &layout.display().to_string()],
    );
    assert_eq!(out.code, 70, "{}", out.all());
    assert!(
        out.all().contains("OciLayoutManifestMismatch"),
        "{}",
        out.all()
    );

    // 5. a bogus signature artifact (a valid layout digest over forged
    //    .asc bytes) → OciLayoutSignatureInvalid (71)
    let layout = dir.join("badsig");
    let forged = dir.join("forged.asc");
    fs::write(&forged, b"-----BEGIN PGP SIGNATURE-----\nforged\n").unwrap();
    let payload_str = payload.display().to_string();
    let layout_str = layout.display().to_string();
    let forged_str = forged.display().to_string();
    let out = run(
        &home,
        &dir,
        &["oci", "export", &payload_str, "--layout", &layout_str],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &forged_str,
            "--class",
            "signature",
            "--subject-sha256",
            &payload_sha,
            "--layout",
            &layout_str,
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());
    let out = run(&home, &dir, &["oci", "verify", "--layout", &layout_str]);
    assert_eq!(out.code, 71, "{}", out.all());
    assert!(
        out.all().contains("OciLayoutSignatureInvalid"),
        "{}",
        out.all()
    );

    // 6. a not-a-layout directory → OciLayoutMalformed (65)
    let not_layout = dir.join("not-a-layout");
    fs::create_dir_all(&not_layout).unwrap();
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            &not_layout.display().to_string(),
        ],
    );
    assert_eq!(out.code, 65, "{}", out.all());
    assert!(out.all().contains("OciLayoutMalformed"), "{}", out.all());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_offline_store_materializes_a_payload_and_a_runtime_bundle() {
    let dir = scratch("store");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");
    let layout = dir.join("layout");
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &payload.display().to_string(),
            "--layout",
            &layout.display().to_string(),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());

    let (bundle, shard, exe, image) = make_bundle(&dir, "3.4.2", "0.17.0");
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &bundle.display().to_string(),
            "--class",
            "runtime-bundle",
            "--shard",
            &shard,
            "--layout",
            &layout.display().to_string(),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());

    let store = dir.join("store");
    let imported = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--layout",
            &layout.display().to_string(),
            "--offline-store",
            &store.display().to_string(),
            "--json",
        ],
    );
    assert_eq!(imported.code, 0, "{}", imported.all());
    let doc = json_doc(&imported);
    assert_eq!(
        doc.find("oci_layout_schema").and_then(|v| v.as_u64()),
        Some(1)
    );

    // the payload landed in the store grammar with its markers
    let cached = store.join("payloads").join("zotool").join("1.0.tfs");
    assert!(cached.is_file(), "{}", cached.display());
    assert_eq!(fs::read(&cached).unwrap(), fs::read(&payload).unwrap());
    let sha_marker = fs::read_to_string(store.join("payloads/zotool/1.0.tfs.sha256")).unwrap();
    assert_eq!(sha_marker.trim(), sha256_hex(&fs::read(&payload).unwrap()));
    let origin = fs::read_to_string(store.join("payloads/zotool/1.0.tfs.origin")).unwrap();
    assert!(origin.trim().starts_with("oci-layout@sha256:"), "{origin}");
    assert!(store.join("payloads/zotool/1.0.manifest.yaml").is_file());

    // the runtime bundle unpacked into its store entry (spec 36 §4)
    let entry = store
        .join("runtimes")
        .join(format!("ruby-3.4.2-0.17.0-{}", host_platform()));
    let exe_name = format!(
        "tebako-runtime-0.17.0-ruby-3.4.2-{}{}",
        host_platform(),
        tpkg::runtime_store::exe_suffix()
    );
    let image_name = format!("tebako-runtime-0.17.0-ruby-3.4.2-{}.tfs", host_platform());
    assert!(entry.join(&exe_name).is_file(), "{}", entry.display());
    assert_eq!(fs::read(entry.join(&exe_name)).unwrap(), exe);
    assert_eq!(fs::read(entry.join(&image_name)).unwrap(), image);
    assert!(entry.join("sha256").is_file());
    assert!(entry.join("origin").is_file());
    assert!(entry.join(format!("{image_name}.sha256")).is_file());
    assert!(entry.join("manifest.json").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            entry
                .join(&exe_name)
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(
            entry
                .join(&image_name)
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o444
        );
    }
    // the machine cache scan sees the entry as an installed runtime
    let scanned = tpkg::runtime_store::scan_cached(&store, "ruby");
    assert!(
        scanned.iter().any(|rt| rt.lang_version == "3.4.2"
            && rt.tebako_version == "0.17.0"
            && rt.image.is_some()),
        "{scanned:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_to_a_registry_verifies_first_and_names_its_refusals() {
    let dir = scratch("import");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let payload = dir.join("zotool-1.0.tfs");
    make_payload(&payload, "zotool", "1.0", "one");
    let layout = dir.join("layout");
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            &payload.display().to_string(),
            "--layout",
            &layout.display().to_string(),
        ],
    );
    assert_eq!(out.code, 0, "{}", out.all());

    // --to names a repository only — a tag is a usage refusal (64)
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--layout",
            &layout.display().to_string(),
            "--to",
            "tfs+oci://127.0.0.1:9/e2e/zotool:1.0",
        ],
    );
    assert_eq!(out.code, 64, "{}", out.all());

    // a destination is mandatory and exclusive
    let out = run(
        &home,
        &dir,
        &["oci", "import", "--layout", &layout.display().to_string()],
    );
    assert_eq!(out.code, 64, "{}", out.all());
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--layout",
            &layout.display().to_string(),
            "--to",
            "tfs+oci://127.0.0.1:9/e2e/zotool",
            "--offline-store",
            &dir.join("store").display().to_string(),
        ],
    );
    assert_eq!(out.code, 64, "{}", out.all());

    // a tampered layout imports NOTHING: the digest failure is named
    // before any transport is constructed (the closed port is never hit)
    let blob = layout
        .join("blobs")
        .join("sha256")
        .join(sha256_hex(&fs::read(&payload).unwrap()));
    make_writable(&blob);
    fs::write(&blob, b"tampered payload bytes").unwrap();
    let out = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--layout",
            &layout.display().to_string(),
            "--to",
            "tfs+oci://127.0.0.1:9/e2e/zotool",
        ],
    );
    assert_eq!(out.code, 70, "{}", out.all());
    assert!(out.all().contains("Sha256Mismatch"), "{}", out.all());
    let _ = fs::remove_dir_all(&dir);
}
