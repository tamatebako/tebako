//! `tebako oci import/export` — the SOTA interop lane (spec 38 §15,
//! tebako#1460): foreign OCI images and migration bundles into payload
//! `.tfs` slices, the payload → OCI artifact export with its SBOM
//! referrer, and the named refusals of unsupported shapes. Every verb
//! is spawned against its own temp TEBAKO_HOME; nothing touches a
//! network.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-oci-interop-{tag}-{}", std::process::id()));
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

fn json_doc(run: &Run) -> tebako_json::Value {
    tebako_json::parse(run.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not the JSON document: {e}\nstdout: {}\nstderr: {}",
            run.stdout, run.stderr
        )
    })
}

fn jget<'a>(doc: &'a tebako_json::Value, key: &str) -> &'a tebako_json::Value {
    doc.find(key)
        .unwrap_or_else(|| panic!("the document carries no '{key}': {doc:?}"))
}

fn jstr_at<'a>(doc: &'a tebako_json::Value, key: &str) -> &'a str {
    match jget(doc, key) {
        tebako_json::Value::String(s) => s.as_str(),
        other => panic!("'{key}' is not a string: {other:?}"),
    }
}

// ---------------------------------------------------------------------
// OCI layout fixtures (standard OCI image layout, no tebako artifact)
// ---------------------------------------------------------------------

/// One gzipped-tar layer from `(path, bytes)` members plus the whiteout
/// members the caller spells with the `.wh.` names.
fn layer_tar_gz(members: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(omnizip::archive_core::formats::gzip::GzipWriter::new(
        Vec::new(),
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    ));
    for (path, bytes) in members {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        builder.append_data(&mut header, path, *bytes).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

/// Write one blob into the layout's content-addressed store.
fn put_blob(layout: &Path, bytes: &[u8]) -> String {
    let hex = sha256_hex(bytes);
    let dir = layout.join("blobs/sha256");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(&hex), bytes).unwrap();
    hex
}

/// Write a standards-conformant OCI image layout carrying one image:
/// `layers` are the raw layer bytes with their media types, `config`
/// the OCI image config JSON, `ref_name` the index entry's ref.
fn write_oci_image_layout(
    layout: &Path,
    layers: &[(&str, Vec<u8>)],
    config: &str,
    ref_name: &str,
) -> (String, String) {
    fs::create_dir_all(layout).unwrap();
    fs::write(
        layout.join("oci-layout"),
        b"{\"imageLayoutVersion\":\"1.0.0\"}\n",
    )
    .unwrap();
    let config_hex = put_blob(layout, config.as_bytes());
    let mut layer_descriptors = Vec::new();
    for (media_type, bytes) in layers {
        let hex = put_blob(layout, bytes);
        layer_descriptors.push(format!(
            "{{\"mediaType\":\"{media_type}\",\"digest\":\"sha256:{hex}\",\"size\":{}}}",
            bytes.len()
        ));
    }
    let manifest = format!(
        "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"config\":{{\"mediaType\":\"application/vnd.oci.image.config.v1+json\",\"digest\":\"sha256:{config_hex}\",\"size\":{}}},\"layers\":[{}]}}",
        config.len(),
        layer_descriptors.join(",")
    );
    let manifest_hex = put_blob(layout, manifest.as_bytes());
    let index = format!(
        "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.index.v1+json\",\"manifests\":[{{\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"digest\":\"sha256:{manifest_hex}\",\"size\":{},\"annotations\":{{\"org.opencontainers.image.ref.name\":\"{ref_name}\"}}}}]}}",
        manifest.len()
    );
    fs::write(layout.join("index.json"), index).unwrap();
    (manifest_hex, sha256_hex(&layers[0].1))
}

/// The OCI image config JSON with the given config block body (the
/// `config` object fields verbatim, e.g. `"Entrypoint":["/bin/hello"]`).
fn image_config(config_body: &str) -> String {
    format!(
        "{{\"architecture\":\"amd64\",\"os\":\"linux\",\"config\":{{{config_body}}},\"rootfs\":{{\"type\":\"layers\",\"diff_ids\":[]}}}}"
    )
}

const LAYER_TAR_GZIP: &str = "application/vnd.oci.image.layer.v1.tar+gzip";

// ---------------------------------------------------------------------
// The import lane: layers → slice
// ---------------------------------------------------------------------

/// A foreign OCI image (two layers, a whiteout, and the Entrypoint, Cmd,
/// Env and WorkingDir config fields) imports into a LimniFS slice whose
/// entrypoint resolves and whose whiteout applied: the imported tree
/// carries `/bin/hello` and `/data/b.txt`, never `/data/a.txt`.
#[test]
fn a_foreign_oci_image_imports_into_a_slice_with_its_entrypoint_and_whiteout_applied() {
    let dir = scratch("image-import");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let layout = dir.join("image-layout");

    let layer1 = layer_tar_gz(&[
        ("bin/hello", b"#!/bin/sh\necho hello\n"),
        ("data/a.txt", b"removed by the whiteout"),
        ("data/keep.txt", b"kept"),
    ]);
    let layer2 = layer_tar_gz(&[("data/.wh.a.txt", b""), ("data/b.txt", b"added by layer 2")]);
    let config = image_config(
        "\"Entrypoint\":[\"/bin/hello\"],\"Cmd\":[\"--flag\"],\"Env\":[\"FOO=bar\"],\"WorkingDir\":\"/app\"",
    );
    write_oci_image_layout(
        &layout,
        &[(LAYER_TAR_GZIP, layer1), (LAYER_TAR_GZIP, layer2)],
        &config,
        "hello:1.2.3",
    );

    let slice = dir.join("hello.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            layout.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "import must succeed: {}", r.all());
    let doc = json_doc(&r);
    assert_eq!(jstr_at(&doc, "lane"), "oci-image");
    assert_eq!(jstr_at(&doc, "name"), "hello");
    assert_eq!(jstr_at(&doc, "version"), "1.2.3");
    assert_eq!(
        jstr_at(&doc, "sliceSha256"),
        format!("sha256:{}", sha256_hex(&fs::read(&slice).unwrap()))
    );
    let entrypoint = jget(&doc, "entrypoint");
    assert_eq!(jstr_at(entrypoint, "name"), "hello");
    assert_eq!(jstr_at(entrypoint, "path"), "/bin/hello");

    // The slice is a limnifs image that mounts through the tfs backend.
    let mount = tfs::mount::build_from_file(&slice.to_string_lossy(), "/mnt")
        .expect("the imported slice mounts");
    assert_eq!(mount.backend.name().to_str().unwrap(), "LimniFS");
    let entry = mount
        .backend
        .stat("bin/hello")
        .expect("the entrypoint is in the slice");
    assert!(entry.size > 0);
    let keep = mount
        .backend
        .stat("data/keep.txt")
        .expect("layer 1's kept file survived");
    assert_eq!(keep.size, 4);
    let added = mount
        .backend
        .stat("data/b.txt")
        .expect("layer 2's file is in the slice");
    assert_eq!(added.size, 16);
    assert!(
        mount.backend.stat("data/a.txt").is_err(),
        "the whiteout removed data/a.txt"
    );

    // The generated manifest: the entrypoint + default args + the
    // Env/WorkingDir annotations (the model has no env field).
    let meta = mount
        .backend
        .stat("__tpkg__/manifest.yaml")
        .expect("the generated manifest is embedded");
    let mut text = vec![0u8; meta.size as usize];
    let n = mount
        .backend
        .pread("__tpkg__/manifest.yaml", &mut text, 0)
        .unwrap();
    let text = String::from_utf8(text[..n].to_vec()).unwrap();
    let manifest = tpkg::PayloadManifest::from_yaml(&text).expect("the generated manifest parses");
    assert_eq!(manifest.identity.name, "hello");
    assert_eq!(manifest.identity.version, "1.2.3");
    let tpkg::Provides::App(app) = &manifest.provides else {
        panic!("an image import is an app payload: {manifest:?}");
    };
    assert_eq!(app.entrypoints[0].name, "hello");
    assert_eq!(app.entrypoints[0].path, "/bin/hello");
    assert_eq!(app.entrypoints[0].args_default, vec!["--flag".to_string()]);
    assert_eq!(
        manifest.identity.annotations.get("oci.working_dir"),
        Some(&serde_norway::Value::String("/app".to_string()))
    );
    let env = manifest
        .identity
        .annotations
        .get("oci.env")
        .and_then(|v| v.as_sequence())
        .expect("oci.env annotation");
    assert_eq!(env.len(), 1);
    // The imager stamped the tree hash (never the placeholder).
    assert_ne!(
        manifest.identity.digest.tree_hash,
        format!("sha256:{}", "0".repeat(64))
    );
    let _ = fs::remove_dir_all(&dir);
}

/// The same image travels as a plain tar archive of the layout — the
/// importer sniffs tar (not the `.tar.gz` name) and imports it.
#[test]
fn a_layout_tar_archive_imports_the_same_slice() {
    let dir = scratch("tar-import");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let layout = dir.join("image-layout");
    let layer = layer_tar_gz(&[("bin/tool", b"#!/bin/sh\necho tool\n")]);
    write_oci_image_layout(
        &layout,
        &[(LAYER_TAR_GZIP, layer)],
        &image_config("\"Entrypoint\":[\"/bin/tool\"]"),
        "tool:0.1",
    );
    // A plain (uncompressed) tar of the layout directory.
    let archive = dir.join("image.tar");
    {
        let file = fs::File::create(&archive).unwrap();
        let mut builder = tar::Builder::new(file);
        builder.append_dir_all(".", &layout).unwrap();
        builder.finish().unwrap();
    }
    let slice = dir.join("tool.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            archive.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "tar archive import must succeed: {}", r.all());
    let doc = json_doc(&r);
    assert_eq!(jstr_at(&doc, "lane"), "oci-image");
    assert_eq!(jstr_at(&doc, "name"), "tool");
    assert_eq!(jstr_at(&doc, "version"), "0.1");
    let _ = fs::remove_dir_all(&dir);
}

/// `--name` / `--version` / `--entry` override the derived identity and
/// the entrypoint the image config would have chosen.
#[test]
fn the_identity_and_entrypoint_overrides_win() {
    let dir = scratch("overrides");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let layout = dir.join("image-layout");
    let layer = layer_tar_gz(&[("usr/local/bin/app", b"#!/bin/sh\necho app\n")]);
    write_oci_image_layout(
        &layout,
        &[(LAYER_TAR_GZIP, layer)],
        &image_config("\"Entrypoint\":[\"/usr/local/bin/app\"]"),
        "whatever:9.9",
    );
    let slice = dir.join("app.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            layout.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
            "--name",
            "custom-app",
            "--version",
            "2.0.0",
            "--entry",
            "/usr/local/bin/app",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.all());
    let doc = json_doc(&r);
    assert_eq!(jstr_at(&doc, "name"), "custom-app");
    assert_eq!(jstr_at(&doc, "version"), "2.0.0");
    let entrypoint = jget(&doc, "entrypoint");
    assert_eq!(jstr_at(entrypoint, "name"), "app");
    assert_eq!(jstr_at(entrypoint, "path"), "/usr/local/bin/app");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// The round trip: payload → OCI artifact (+ SBOM referrer) → payload
// ---------------------------------------------------------------------

/// `tebako oci export <slice.tfs> --layout <dir> --referrers` writes the
/// payload's §3 artifact with its SBOM referrer attached (subject = the
/// payload manifest, sibling digest-tag), and `tebako oci import --image
/// <dir>` recovers the IDENTICAL slice — the layer digest IS the
/// slice's sha256, and the imported bytes hash to the exported layer.
#[test]
fn export_then_import_round_trips_the_slice_byte_identically() {
    let dir = scratch("roundtrip");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    // Build a payload slice by importing a tiny image first (so the
    // fixture is a real limnifs payload with a generated manifest).
    let src_layout = dir.join("src-layout");
    let layer = layer_tar_gz(&[
        ("bin/hello", b"#!/bin/sh\necho hello\n"),
        ("lib/data.txt", b"payload data\n"),
    ]);
    write_oci_image_layout(
        &src_layout,
        &[(LAYER_TAR_GZIP, layer)],
        &image_config("\"Entrypoint\":[\"/bin/hello\"]"),
        "hello:1.0.0",
    );
    let slice = dir.join("hello.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            src_layout.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 0, "{}", r.all());
    let slice_bytes = fs::read(&slice).unwrap();
    let slice_sha = sha256_hex(&slice_bytes);

    // Export: the payload artifact + the SBOM referrer.
    let out_layout = dir.join("out-layout");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "export",
            slice.to_str().unwrap(),
            "--layout",
            out_layout.to_str().unwrap(),
            "--referrers",
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "export must succeed: {}", r.all());
    let doc = json_doc(&r);
    let tebako_json::Value::Array(artifacts) = jget(&doc, "artifacts") else {
        panic!("the export document carries no artifacts array: {doc:?}");
    };
    assert_eq!(
        artifacts.len(),
        2,
        "the payload + its SBOM referrer: {doc:?}"
    );
    let payload = artifacts
        .iter()
        .find(|a| a.find("class").and_then(|c| c.as_string()).as_deref() == Some("payload"))
        .expect("the payload artifact");
    assert_eq!(
        jstr_at(payload, "layerDigest"),
        format!("sha256:{slice_sha}"),
        "the payload layer digest IS the slice's sha256"
    );
    let sbom = artifacts
        .iter()
        .find(|a| a.find("class").and_then(|c| c.as_string()).as_deref() == Some("sbom"))
        .expect("the SBOM referrer");
    let sbom_subject = jget(sbom, "subject")
        .as_string()
        .expect("the referrer names its subject");
    assert_eq!(
        sbom_subject,
        jstr_at(payload, "manifestDigest"),
        "the SBOM's subject is the payload manifest descriptor"
    );
    // The layout verifies strictly (digests, shapes, subject links).
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "verify",
            "--layout",
            out_layout.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "the exported layout verifies: {}", r.all());

    // Import back: the payload artifact lane copies the layer verbatim.
    let back = dir.join("hello-back.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            out_layout.to_str().unwrap(),
            "--out",
            back.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "re-import must succeed: {}", r.all());
    let doc = json_doc(&r);
    assert_eq!(jstr_at(&doc, "lane"), "payload-artifact");
    assert_eq!(jstr_at(&doc, "name"), "hello");
    assert_eq!(jstr_at(&doc, "version"), "1.0.0");
    assert_eq!(
        jstr_at(&doc, "sliceSha256"),
        format!("sha256:{slice_sha}"),
        "the imported slice hashes to the exported layer digest"
    );
    assert_eq!(
        fs::read(&back).unwrap(),
        slice_bytes,
        "the round-tripped slice is byte-identical"
    );
    // …and it still mounts with its entry resolving.
    let mount = tfs::mount::build_from_file(&back.to_string_lossy(), "/mnt")
        .expect("the round-tripped slice mounts");
    assert!(mount.backend.stat("bin/hello").is_ok());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// Named refusals
// ---------------------------------------------------------------------

/// A zstd (or any non-tar) layer media type is refused by name.
#[test]
fn an_unsupported_layer_media_type_is_refused_by_name() {
    let dir = scratch("zstd-layer");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    for media_type in [
        "application/vnd.oci.image.layer.v1.tar+zstd",
        "application/vnd.oci.image.layer.nondistributable.v1.tar+gzip",
        "application/octet-stream",
    ] {
        let layout = dir.join(format!("layout-{}", media_type.len()));
        let _ = fs::remove_dir_all(&layout);
        let layer = layer_tar_gz(&[("bin/x", b"#!/bin/sh\n")]);
        write_oci_image_layout(
            &layout,
            &[(media_type, layer)],
            &image_config("\"Entrypoint\":[\"/bin/x\"]"),
            "x:1",
        );
        let slice = dir.join("x.tfs");
        let r = run(
            &home,
            &dir,
            &[
                "oci",
                "import",
                "--image",
                layout.to_str().unwrap(),
                "--out",
                slice.to_str().unwrap(),
            ],
        );
        assert_eq!(r.code, 65, "{media_type}: {}", r.all());
        assert!(
            r.all().contains("OciImportUnsupportedLayer"),
            "{media_type}: the refusal is named: {}",
            r.all()
        );
        assert!(!slice.exists(), "a refused import writes no slice");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// An image whose config declares no Entrypoint and no Cmd has nothing
/// to run — the named refusal.
#[test]
fn an_image_without_an_entrypoint_is_refused_by_name() {
    let dir = scratch("no-entry");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let layout = dir.join("layout");
    let layer = layer_tar_gz(&[("bin/x", b"#!/bin/sh\n")]);
    write_oci_image_layout(
        &layout,
        &[(LAYER_TAR_GZIP, layer)],
        &image_config("\"Env\":[\"A=b\"]"),
        "x:1",
    );
    let slice = dir.join("x.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            layout.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(r.all().contains("OciImportNoEntrypoint"), "{}", r.all());

    // The entrypoint named by the config but absent from the tree is
    // the same named refusal.
    let layout2 = dir.join("layout2");
    let layer = layer_tar_gz(&[("bin/other", b"#!/bin/sh\n")]);
    write_oci_image_layout(
        &layout2,
        &[(LAYER_TAR_GZIP, layer)],
        &image_config("\"Entrypoint\":[\"/bin/missing\"]"),
        "x:1",
    );
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            layout2.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(r.all().contains("OciImportNoEntrypoint"), "{}", r.all());
    let _ = fs::remove_dir_all(&dir);
}

/// A layout whose index names no OCI image manifest is refused by name.
#[test]
fn a_layout_without_an_image_manifest_is_refused_by_name() {
    let dir = scratch("no-manifest");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let layout = dir.join("layout");
    fs::create_dir_all(&layout).unwrap();
    fs::write(
        layout.join("oci-layout"),
        b"{\"imageLayoutVersion\":\"1.0.0\"}\n",
    )
    .unwrap();
    fs::write(
        layout.join("index.json"),
        b"{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.index.v1+json\",\"manifests\":[]}",
    )
    .unwrap();
    let slice = dir.join("x.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            layout.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(r.all().contains("OciImportUnsupportedImage"), "{}", r.all());
    let _ = fs::remove_dir_all(&dir);
}

/// A `--image` that is not a layout, and the migration flags composed
/// with the air-gap flags, are usage refusals.
#[test]
fn the_migration_lane_refuses_malformed_invocations() {
    let dir = scratch("usage");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let slice = dir.join("x.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            dir.join("nonexistent").to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 74, "{}", r.all());
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--image",
            "somewhere",
            "--out",
            slice.to_str().unwrap(),
            "--to",
            "tfs+oci://h/r",
        ],
    );
    assert_eq!(r.code, 64, "{}", r.all());
    let r = run(&home, &dir, &["oci", "import", "--image", "somewhere"]);
    assert_eq!(r.code, 64, "{}", r.all());
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// PyInstaller one-file archives
// ---------------------------------------------------------------------

/// Build a synthetic PyInstaller one-file archive: 64 bytes of fake
/// bootloader prefix, then the members, the TOC and the 88-byte MEI
/// cookie (`!8sIIII64s`, big-endian). `members` are `(name, body,
/// compress_flag, typecode)`.
fn make_pyinstaller_onefile(members: &[(&str, &[u8], u8, u8)]) -> Vec<u8> {
    let prefix = vec![0x7fu8; 64];
    let mut archive: Vec<u8> = Vec::new();
    // member bodies first (offsets are relative to the archive start)
    let mut placed: Vec<(usize, usize, usize, u8, u8, String)> = Vec::new();
    for (name, body, flag, typecode) in members {
        let offset = archive.len();
        let stored: Vec<u8>;
        let raw: &[u8] = if *flag == 1 {
            // a zlib stream: the 2-byte header + RFC 1951 stored blocks
            let deflated = omnizip::libdeflate::deflate::deflate_stored(body).unwrap();
            stored = [&[0x78u8, 0x01][..], &deflated[..]].concat();
            &stored
        } else {
            body
        };
        archive.extend_from_slice(raw);
        placed.push((
            offset,
            raw.len(),
            body.len(),
            *flag,
            *typecode,
            name.to_string(),
        ));
    }
    let toc_offset = archive.len();
    let mut toc: Vec<u8> = Vec::new();
    for (offset, compressed, uncompressed, flag, typecode, name) in &placed {
        let name_bytes = name.as_bytes();
        let entry_length = 18 + name_bytes.len() + 1;
        toc.extend_from_slice(&(entry_length as u32).to_be_bytes());
        toc.extend_from_slice(&(*offset as u32).to_be_bytes());
        toc.extend_from_slice(&(*compressed as u32).to_be_bytes());
        toc.extend_from_slice(&(*uncompressed as u32).to_be_bytes());
        toc.push(*flag);
        toc.push(*typecode);
        toc.extend_from_slice(name_bytes);
        toc.push(0);
    }
    let toc_length = toc.len();
    archive.extend_from_slice(&toc);
    // The package length spans the archive + the cookie: the archive
    // starts at file_len - package_length = the prefix's end.
    let package_length = archive.len() + 88;
    let mut file = prefix;
    file.extend_from_slice(&archive);
    // The cookie: magic, package length, TOC offset, TOC length, pyvers,
    // pylib name (64 bytes). The archive start is file_len -
    // package_length, so TOC offset is relative to the archive start.
    let mut cookie = Vec::with_capacity(88);
    cookie.extend_from_slice(b"MEI\x0c\x0b\x0a\x0b\x0e");
    cookie.extend_from_slice(&(package_length as u32).to_be_bytes());
    cookie.extend_from_slice(&(toc_offset as u32).to_be_bytes());
    cookie.extend_from_slice(&(toc_length as u32).to_be_bytes());
    cookie.extend_from_slice(&313u32.to_be_bytes());
    cookie.extend_from_slice(b"libpython3.13.so.1.0");
    cookie.resize(88, 0);
    file.extend_from_slice(&cookie);
    file
}

/// A PyInstaller one-file archive imports into a runnable slice: the
/// bootloader exe is the entrypoint (`/bin/<name>`) and the CArchive
/// members land under `/app` (stored and zlib-compressed members alike).
#[test]
fn a_pyinstaller_one_file_archive_imports_into_a_slice() {
    let dir = scratch("pyi");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let exe = dir.join("hello-pyi");
    let bytes = make_pyinstaller_onefile(&[
        ("hello", b"print('hello')\n", 1, b's'),
        ("data/config.txt", b"key = value\n", 0, b'x'),
        ("runtime-option", b"\x00\x00", 0, b'o'),
    ]);
    fs::write(&exe, &bytes).unwrap();
    let slice = dir.join("hello-pyi.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--from-pyinstaller",
            exe.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(r.code, 0, "PyInstaller import must succeed: {}", r.all());
    let doc = json_doc(&r);
    assert_eq!(jstr_at(&doc, "lane"), "pyinstaller");
    assert_eq!(jstr_at(&doc, "name"), "hello-pyi");
    let entrypoint = jget(&doc, "entrypoint");
    assert_eq!(jstr_at(entrypoint, "path"), "/bin/hello-pyi");
    assert_eq!(jstr_at(entrypoint, "name"), "hello-pyi");

    let mount = tfs::mount::build_from_file(&slice.to_string_lossy(), "/mnt")
        .expect("the imported PyInstaller slice mounts");
    // the bootloader exe is the entrypoint, byte-identical with the input
    let st = mount.backend.stat("bin/hello-pyi").expect("entry binary");
    assert_eq!(st.size as usize, bytes.len());
    // the compressed script inflated to its source
    let st = mount.backend.stat("app/hello").expect("script member");
    assert_eq!(st.size, 15);
    let mut buf = vec![0u8; st.size as usize];
    let n = mount.backend.pread("app/hello", &mut buf, 0).unwrap();
    assert_eq!(&buf[..n], b"print('hello')\n");
    // the stored data member
    let st = mount
        .backend
        .stat("app/data/config.txt")
        .expect("data member");
    assert_eq!(st.size, 12);
    // the runtime-option member is interpreter metadata: not extracted
    assert!(mount.backend.stat("app/runtime-option").is_err());
    let _ = fs::remove_dir_all(&dir);
}

/// A file without the MEI cookie is refused by name — a one-dir bundle
/// or another packager's executable is not this importer's shape.
#[test]
fn a_non_pyinstaller_file_is_refused_by_name() {
    let dir = scratch("pyi-refusal");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let exe = dir.join("plain");
    fs::write(&exe, vec![0x7fu8; 4096]).unwrap();
    let slice = dir.join("plain.tfs");
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--from-pyinstaller",
            exe.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(r.all().contains("PyInstallerCookieMissing"), "{}", r.all());

    // A cookie pointing past the archive end is the malformed refusal.
    let bad = dir.join("bad-pyi");
    let mut bytes = vec![0u8; 512];
    let len = bytes.len();
    bytes[len - 88..len - 80].copy_from_slice(b"MEI\x0c\x0b\x0a\x0b\x0e");
    bytes[len - 80..len - 76].copy_from_slice(&(100_000u32).to_be_bytes());
    fs::write(&bad, &bytes).unwrap();
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--from-pyinstaller",
            bad.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(
        r.all().contains("PyInstallerArchiveMalformed"),
        "{}",
        r.all()
    );
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// AppImage — refused by name
// ---------------------------------------------------------------------

/// Every AppImage shape is refused by name: type 2 is a SquashFS payload
/// (no in-process reader), type 1 an ISO 9660 image, and a non-ELF file
/// is not an AppImage at all.
#[test]
fn appimage_shapes_are_refused_by_name() {
    let dir = scratch("appimage");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let slice = dir.join("appimage.tfs");
    let mut elf = vec![0u8; 64];
    elf[..4].copy_from_slice(b"\x7fELF");
    for (type_byte, expected) in [
        (2u8, "AppImageSquashfsUnsupported"),
        (1u8, "AppImageType1Unsupported"),
        (7u8, "AppImageUnsupportedType"),
    ] {
        let file = dir.join(format!("app-{type_byte}.AppImage"));
        let mut bytes = elf.clone();
        bytes[8] = type_byte;
        fs::write(&file, &bytes).unwrap();
        let r = run(
            &home,
            &dir,
            &[
                "oci",
                "import",
                "--from-appimage",
                file.to_str().unwrap(),
                "--out",
                slice.to_str().unwrap(),
            ],
        );
        assert_eq!(r.code, 65, "{expected}: {}", r.all());
        assert!(r.all().contains(expected), "{}", r.all());
        assert!(!slice.exists(), "a refused import writes no slice");
    }
    let not_elf = dir.join("not-elf");
    fs::write(&not_elf, b"#!/bin/sh\n").unwrap();
    let r = run(
        &home,
        &dir,
        &[
            "oci",
            "import",
            "--from-appimage",
            not_elf.to_str().unwrap(),
            "--out",
            slice.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 65, "{}", r.all());
    assert!(r.all().contains("AppImageNotElf"), "{}", r.all());
    let _ = fs::remove_dir_all(&dir);
}
