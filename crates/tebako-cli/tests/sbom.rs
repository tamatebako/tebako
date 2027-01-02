//! `tebako sbom` integration tests (spec 15 §8): real zip-backend images
//! (manifest + gemspecs), the store resolve, and the determinism law —
//! temp dirs only, no network.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-sbom-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Tests that pin `SOURCE_DATE_EPOCH` mutate process-global state; the
/// determinism tests hold this lock across set → emit → remove so a
/// parallel test in the same binary never observes the window.
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
/// in-image files (gemspecs, staged layouts). Parent directories get
/// explicit entries — the tfs zip backend's C++ parity requires a real
/// `dir/` entry to read_dir a non-root directory, and the real image
/// writers emit them.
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

fn closure_text() -> String {
    let mut rows = String::from("# the feedstock closure — <gem>-<version> <sha256>\n");
    for (gem, sha) in [
        ("activesupport-8.1.4.1", "11"),
        ("addressable-2.10.0", "22"),
        ("nokogiri-1.18.9-arm64-darwin", "33"),
    ] {
        rows.push_str(&format!("{gem} {}\n", &sha.repeat(33)[..64]));
    }
    rows
}

/// A gemspec in the installed-specification rendering: rubygems freezes
/// each scalar and each licenses ARRAY element individually (the real
/// in-image shape). `licenses` is the element list the caller spells,
/// frozen elements and all (`"\"MIT\".freeze, \"Apache-2.0\".freeze"`).
fn gemspec(name: &str, version: &str, licenses: &str) -> String {
    format!(
        "Gem::Specification.new do |s|\n  s.name = \"{name}\".freeze\n  s.version = \"{version}\".freeze\n  s.licenses = [{licenses}]\nend\n"
    )
}

fn opts(target: &Path, closure: Option<&Path>, out: &Path) -> tebako_cli::sbom::SbomOptions {
    tebako_cli::sbom::SbomOptions {
        target: target.to_string_lossy().into_owned(),
        closure: closure.map(|p| p.to_path_buf()),
        ecosystem: None,
        triplet: None,
        out: Some(out.to_path_buf()),
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        prefer_embedded: false,
    }
}

/// A kind:runtime manifest (the env image's shape — spec 03 §2.2): one
/// provided engine entry plus the build's source pin and patch set.
fn runtime_manifest_yaml() -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-ruby\n  version: \"0.0.7\"\n  producer: {{tool: tebako-runtime-ruby, tool_version: \"0.0.7\"}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides:\n    engine: ruby\n    version: \"4.0.9\"\n    abi_line: \"4.0\"\n    platform: aarch64-macos\n  built_from:\n    src_sha256: \"{}\"\n    patch_set: test-chain\n  capabilities: {{exec: true, read: true, runtime: true}}\n",
        "0".repeat(64),
        "0".repeat(64),
        "c".repeat(64)
    )
}

/// The exe mode's SbomOptions: target = the exe path, the capture +
/// version required, the rest defaults.
fn exe_opts(target: &Path, crates: &Path, out: &Path) -> tebako_cli::sbom::SbomOptions {
    tebako_cli::sbom::SbomOptions {
        target: target.to_string_lossy().into_owned(),
        closure: None,
        ecosystem: None,
        triplet: Some("macos-arm64".to_string()),
        out: Some(out.to_path_buf()),
        random_serial: false,
        runtime: false,
        runtime_exe: true,
        crates: Some(crates.to_path_buf()),
        name: None,
        version: Some("0.17.15".to_string()),
        engine: Some("ruby".to_string()),
        engine_version: Some("4.0.9".to_string()),
        crypto: false,
        pqc_profile: None,
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        prefer_embedded: false,
    }
}

#[test]
fn closure_mode_emits_the_complete_hashed_inventory() {
    let dir = scratch("closure");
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
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let out = dir.join("out.cdx.json");

    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let result = tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &out), &home).unwrap();
    assert!(result.complete);
    assert_eq!(result.components, 3);
    let json = fs::read_to_string(&out).unwrap();
    // Identity from the manifest; the engine maps gem by default; the
    // gem platform rides as a property, never in the purl.
    assert!(json.contains("\"purl\": \"pkg:generic/probe@1.0.0\""));
    assert!(json.contains("pkg:gem/activesupport@8.1.4.1"));
    assert!(json.contains("pkg:gem/addressable@2.10.0"));
    assert!(json.contains("pkg:gem/nokogiri@1.18.9"));
    assert!(json.contains("\"tebako:gem:platform\""));
    assert!(json.contains("\"tebako:payload:engine\""));
    assert!(json.contains("\"tebako:payload:signing\""));
    assert!(json.contains("\"tebako:closure:complete\",\n        \"value\": \"true\""));
    assert!(json.contains("\"tebako:sbom:inventory-source\",\n        \"value\": \"closure\""));
    // Every closure row's hash lands as the component's SHA-256.
    assert!(json.contains(&"2".repeat(64)));
    // No annotation in complete mode.
    assert!(!json.contains("\"annotations\""));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn closure_mode_is_deterministic_byte_for_byte_under_source_date_epoch() {
    let dir = scratch("determinism");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[("__tpkg__/manifest.yaml", manifest.as_bytes())]),
    )
    .unwrap();
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let out1 = dir.join("one.cdx.json");
    let out2 = dir.join("two.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    // The operator's reproducibility pin (the press's convention): with
    // it set, two runs on unchanged inputs are byte-identical.
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &out1), &home).unwrap();
    tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &out2), &home).unwrap();
    std::env::remove_var("SOURCE_DATE_EPOCH");
    let first = fs::read(&out1).unwrap();
    let second = fs::read(&out2).unwrap();
    assert_eq!(first, second);
    let text = String::from_utf8(first).unwrap();
    assert!(text.contains("\"timestamp\": \"2023-11-14T22:13:20Z\""));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn degraded_mode_says_so_and_carries_gemspec_licenses() {
    let dir = scratch("degraded");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    let rack = gemspec("rack", "3.1.0", "\"MIT\".freeze");
    let rake = gemspec("rake", "13.2.1", "\"MIT\".freeze, \"Apache-2.0\".freeze");
    let broken = "this is not a gemspec at all";
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
            ("specifications/rack-3.1.0.gemspec", rack.as_bytes()),
            ("specifications/rake-13.2.1.gemspec", rake.as_bytes()),
            ("specifications/broken-9.gemspec", broken.as_bytes()),
        ]),
    )
    .unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let result = tebako_cli::sbom::sbom(&opts(&image, None, &out), &home).unwrap();
    assert!(!result.complete);
    assert_eq!(result.components, 2);
    let json = fs::read_to_string(&out).unwrap();
    // Completeness is NOT claimed; the annotation explains in words,
    // including the skipped spec's name.
    assert!(json.contains("\"tebako:closure:complete\",\n        \"value\": \"false\""));
    assert!(json.contains("\"annotations\""));
    assert!(json.contains("broken-9.gemspec"));
    // The gemspecs' licenses land as CycloneDX license expressions.
    assert!(json.contains("\"expression\": \"MIT\""));
    assert!(json.contains("\"expression\": \"MIT AND Apache-2.0\""));
    // No component hashes anywhere in degraded mode: the document's one
    // SHA-256 block is the SUBJECT's image hash (metadata.component) —
    // counting it beats string-section surgery, which metadata.tools'
    // own components array defeats.
    assert_eq!(json.matches("\"alg\": \"SHA-256\"").count(), 1);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn degraded_mode_finds_the_staged_runtime_layout() {
    let dir = scratch("staged-layout");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    let rack = gemspec("rack", "3.1.0", "\"MIT\".freeze");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
            (
                "lib/ruby/gems/4.0.0/specifications/rack-3.1.0.gemspec",
                rack.as_bytes(),
            ),
        ]),
    )
    .unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let result = tebako_cli::sbom::sbom(&opts(&image, None, &out), &home).unwrap();
    assert_eq!(result.components, 1);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn degraded_mode_refuses_an_image_without_gemspecs_named() {
    let dir = scratch("no-gemspecs");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[("__tpkg__/manifest.yaml", manifest.as_bytes())]),
    )
    .unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let error = tebako_cli::sbom::sbom(&opts(&image, None, &out), &home).unwrap_err();
    assert_eq!(error.code, 65);
    assert!(error.message.contains("--closure"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn filename_fallback_names_a_manifestless_image_loudly() {
    let dir = scratch("fallback");
    let image = dir.join("probe-1.2.3-macos-arm64.tfs");
    fs::write(&image, zip_image(&[("bin/probe", b"#!/bin/sh\n")])).unwrap();
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let result = tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &out), &home).unwrap();
    assert_eq!(result.components, 3);
    let json = fs::read_to_string(&out).unwrap();
    // The identity comes from the filename stem; kind unknown.
    assert!(json.contains("\"purl\": \"pkg:generic/probe@1.2.3\""));
    assert!(json.contains("\"tebako:payload:kind\",\n          \"value\": \"unknown\""));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn filename_fallback_refuses_a_versionless_stem_named() {
    let dir = scratch("fallback-refuse");
    let image = dir.join("probe.tfs");
    fs::write(&image, zip_image(&[("bin/probe", b"#!/bin/sh\n")])).unwrap();
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let error = tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &out), &home).unwrap_err();
    assert_eq!(error.code, 65);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn store_resolve_carries_origin_and_newest_version() {
    let dir = scratch("store");
    let home = dir.join("home");
    let payload_dir = home.join("payloads/probe");
    fs::create_dir_all(&payload_dir).unwrap();
    let rack = gemspec("rack", "3.1.0", "\"MIT\".freeze");
    for version in ["1.0.0", "2.0.0"] {
        // The store entry's manifest carries ITS OWN version — the
        // in-image manifest is the doc's authoritative identity, so the
        // resolved newest version shows through it.
        let manifest = manifest_yaml("probe", version, "app", REQUIRES_RUBY);
        let image = payload_dir.join(format!("{version}.tfs"));
        fs::write(
            &image,
            zip_image(&[
                ("__tpkg__/manifest.yaml", manifest.as_bytes()),
                ("specifications/rack-3.1.0.gemspec", rack.as_bytes()),
            ]),
        )
        .unwrap();
        fs::write(
            payload_dir.join(format!("{version}.tfs.sha256")),
            format!(
                "{}  {version}.tfs\n",
                tebako_resolve::sha256_hex(&fs::read(&image).unwrap())
            ),
        )
        .unwrap();
        if version == "2.0.0" {
            fs::write(
                payload_dir.join(format!("{version}.tfs.origin")),
                "https://example.com/probe-2.0.0.tfs\n",
            )
            .unwrap();
            fs::write(
                payload_dir.join(format!("{version}.tfs.registry")),
                "tfs:github:example/probe\n",
            )
            .unwrap();
        }
    }
    // The bare name resolves the newest installed; the origin and
    // registry markers land as evidence.
    let out = dir.join("out.cdx.json");
    let target_opts = tebako_cli::sbom::SbomOptions {
        target: "probe".to_string(),
        closure: None,
        ecosystem: None,
        triplet: None,
        out: Some(out.clone()),
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        prefer_embedded: false,
    };
    let result = tebako_cli::sbom::sbom(&target_opts, &home).unwrap();
    assert_eq!(result.components, 1);
    let json = fs::read_to_string(&out).unwrap();
    assert!(json.contains("\"version\": \"2.0.0\""));
    assert!(json.contains("\"type\": \"distribution\""));
    assert!(json.contains("https://example.com/probe-2.0.0.tfs"));
    assert!(json.contains("tfs:github:example/probe"));
    // An explicit version resolves exactly; a missing name is the named
    // error, never a guess.
    let out2 = dir.join("out2.cdx.json");
    let exact = tebako_cli::sbom::SbomOptions {
        target: "probe@1.0.0".to_string(),
        closure: None,
        ecosystem: None,
        triplet: None,
        out: Some(out2),
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        prefer_embedded: false,
    };
    tebako_cli::sbom::sbom(&exact, &home).unwrap();
    let absent = tebako_cli::sbom::SbomOptions {
        target: "absent".to_string(),
        closure: None,
        ecosystem: None,
        triplet: None,
        out: Some(dir.join("out3.cdx.json")),
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        prefer_embedded: false,
    };
    let error = tebako_cli::sbom::sbom(&absent, &home).unwrap_err();
    assert_eq!(error.code, 65);
    fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------
// The runtime-artifact modes (spec 15 §8a, tebako#1121)
// ---------------------------------------------------------------------

#[test]
fn runtime_mode_emits_the_interpreter_build_and_both_gem_classes() {
    let dir = scratch("runtime");
    let image = dir.join("tebako-runtime-0.0.7-ruby-4.0.9-macos-arm64.tfs");
    let rake = gemspec("rake", "13.3.1", "\"MIT\".freeze");
    let digest = gemspec("digest", "3.2.1", "\"Ruby\".freeze");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", runtime_manifest_yaml().as_bytes()),
            (
                "lib/ruby/gems/4.0.0/specifications/rake-13.3.1.gemspec",
                rake.as_bytes(),
            ),
            (
                "lib/ruby/gems/4.0.0/specifications/default/digest-3.2.1.gemspec",
                digest.as_bytes(),
            ),
            ("lib/ruby/4.0.0/bundled_gems.rb", b"# stdlib\n"),
        ]),
    )
    .unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut runtime_opts = opts(&image, None, &out);
    runtime_opts.runtime = true;
    let result = tebako_cli::sbom::sbom(&runtime_opts, &home).unwrap();
    // Never complete in the closure sense; three components: the
    // interpreter build + one bundled gem + one default gem.
    assert!(!result.complete);
    assert_eq!(result.components, 3);
    let json = fs::read_to_string(&out).unwrap();
    // The subject is the image (kind runtime → platform), manifest-named.
    assert!(json.contains("\"purl\": \"pkg:generic/tebako-runtime-ruby@0.0.7\""));
    assert!(json.contains("\"tebako:payload:kind\",\n          \"value\": \"runtime\""));
    assert!(json.contains("\"tebako:triplet\",\n          \"value\": \"aarch64-macos\""));
    // The interpreter build component: the declared engine with its
    // build facts — the source pin and patch set are properties (never a
    // binary hash: the interpreter is statically linked into the exe).
    assert!(json.contains("\"purl\": \"pkg:generic/ruby@4.0.9\""));
    assert!(json.contains("\"tebako:runtime:abi_line\",\n          \"value\": \"4.0\""));
    assert!(json.contains("\"tebako:runtime:platform\",\n          \"value\": \"aarch64-macos\""));
    assert!(json.contains(&format!(
        "\"tebako:runtime:src_sha256\",\n          \"value\": \"{}\"",
        "c".repeat(64)
    )));
    assert!(json.contains("\"tebako:runtime:patch_set\",\n          \"value\": \"test-chain\""));
    // Both gem classes land, with the class evidence as a property —
    // never a purl facet.
    assert!(json.contains("\"purl\": \"pkg:gem/rake@13.3.1\""));
    assert!(json.contains("\"purl\": \"pkg:gem/digest@3.2.1\""));
    assert!(json.contains("\"tebako:gem:default\",\n          \"value\": \"false\""));
    assert!(json.contains("\"tebako:gem:default\",\n          \"value\": \"true\""));
    // The metadata frame: the runtime inventory source + the closure
    // claim honestly false, and the annotation names what the inventory
    // IS (counts, the sibling exe document).
    assert!(
        json.contains("\"tebako:sbom:inventory-source\",\n        \"value\": \"runtime-image\"")
    );
    assert!(json.contains("\"tebako:closure:complete\",\n        \"value\": \"false\""));
    assert!(json.contains("\"annotations\""));
    assert!(json.contains("1 bundled + 1 default"));
    assert!(json.contains("--runtime-exe"));
    // No component hashes: the subject's image hash is the only SHA-256.
    assert_eq!(json.matches("\"alg\": \"SHA-256\"").count(), 1);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn runtime_mode_refuses_non_runtime_images_named() {
    let dir = scratch("runtime-refuse");
    // An app manifest through the runtime gate is the named refusal.
    let image = dir.join("probe-1.0.0.tfs");
    fs::write(
        &image,
        zip_image(&[(
            "__tpkg__/manifest.yaml",
            manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY).as_bytes(),
        )]),
    )
    .unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut runtime_opts = opts(&image, None, &dir.join("out.cdx.json"));
    runtime_opts.runtime = true;
    let error = tebako_cli::sbom::sbom(&runtime_opts, &home).unwrap_err();
    assert_eq!(error.code, 65);
    assert!(error.message.contains("kind: app"));
    // A manifestless image likewise: no interpreter declaration, no
    // runtime document.
    let plain = dir.join("plain-1.0.0.tfs");
    fs::write(&plain, zip_image(&[("bin/x", b"x\n")])).unwrap();
    let mut plain_opts = opts(&plain, None, &dir.join("out2.cdx.json"));
    plain_opts.runtime = true;
    let error = tebako_cli::sbom::sbom(&plain_opts, &home).unwrap_err();
    assert_eq!(error.code, 65);
    assert!(error.message.contains("manifest"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn payload_lane_on_a_runtime_image_stays_on_its_own_inventory() {
    let dir = scratch("runtime-payload-lane");
    let image = dir.join("tebako-runtime-0.0.7-ruby-4.0.9-macos-arm64.tfs");
    let rake = gemspec("rake", "13.3.1", "\"MIT\".freeze");
    let digest = gemspec("digest", "3.2.1", "\"Ruby\".freeze");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", runtime_manifest_yaml().as_bytes()),
            (
                "lib/ruby/gems/4.0.0/specifications/rake-13.3.1.gemspec",
                rake.as_bytes(),
            ),
            (
                "lib/ruby/gems/4.0.0/specifications/default/digest-3.2.1.gemspec",
                digest.as_bytes(),
            ),
        ]),
    )
    .unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    // The payload lane (no --runtime) keeps its own degraded-inventory
    // discipline: the bundled specifications dir only, never the
    // default-gem class — the runtime mode is the lane that widens.
    let result = tebako_cli::sbom::sbom(&opts(&image, None, &out), &home).unwrap();
    assert!(!result.complete);
    assert_eq!(result.components, 1);
    let json = fs::read_to_string(&out).unwrap();
    assert!(json.contains("pkg:gem/rake@13.3.1"));
    assert!(!json.contains("pkg:gem/digest@3.2.1"));
    fs::remove_dir_all(&dir).unwrap();
}

/// The exe mode's capture fixture (schema 1, hand-spelled — the wire
/// grammar itself is under test, not the emitter).
fn capture_fixture() -> String {
    format!(
        "{{\n  \"capture_schema\": 1,\n  \"tool\": \"sbom-cargo\",\n  \"tool_version\": \"2.8.85\",\n  \"package\": \"tebako-driver\",\n  \"target\": \"aarch64-testos\",\n  \"root\": \"pkg:cargo/tebako-driver@2.8.85\",\n  \"components\": [\n    {{\"name\": \"tebako-driver\", \"version\": \"2.8.85\", \"purl\": \"pkg:cargo/tebako-driver@2.8.85\", \"sha256\": null, \"license\": \"BSD-3-Clause\", \"source\": \"workspace\"}},\n    {{\"name\": \"dep\", \"version\": \"1.0.0\", \"purl\": \"pkg:cargo/dep@1.0.0\", \"sha256\": \"{}\", \"license\": \"MIT\", \"source\": \"registry\"}}\n  ],\n  \"edges\": [\n    {{\"ref\": \"pkg:cargo/tebako-driver@2.8.85\", \"depends_on\": [\"pkg:cargo/dep@1.0.0\"]}},\n    {{\"ref\": \"pkg:cargo/dep@1.0.0\", \"depends_on\": []}}\n  ]\n}}\n",
        "a".repeat(64)
    )
}

#[test]
fn exe_mode_resubjects_the_capture_to_the_exes_bytes() {
    let dir = scratch("exe");
    let exe = dir.join("tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64");
    fs::write(&exe, b"fake exe bytes\n").unwrap();
    let crates = dir.join("crate-inventory.json");
    fs::write(&crates, capture_fixture()).unwrap();
    let out = dir.join("out.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let result = tebako_cli::sbom::sbom(&exe_opts(&exe, &crates, &out), &home).unwrap();
    assert!(result.complete);
    assert_eq!(result.components, 2);
    let json = fs::read_to_string(&out).unwrap();
    // The subject: name defaults to the exe's stem, the version is the
    // explicit flag, and the digest is the exe's own bytes.
    assert!(json.contains(
        "\"purl\": \"pkg:generic/tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64@0.17.15\""
    ));
    let exe_sha = tebako_resolve::sha256_hex(b"fake exe bytes\n");
    assert!(json.contains(&exe_sha));
    assert!(json.contains("\"tebako:payload:kind\",\n          \"value\": \"runtime\""));
    assert!(json.contains("\"tebako:platform\",\n          \"value\": \"macos-arm64\""));
    assert!(json.contains("\"tebako:target\",\n          \"value\": \"aarch64-testos\""));
    assert!(json.contains("\"tebako:runtime:engine\",\n          \"value\": \"ruby\""));
    assert!(json.contains("\"tebako:runtime:engine_version\",\n          \"value\": \"4.0.9\""));
    // The crates: the workspace root names its source, the registry dep
    // carries its lock checksum and license.
    assert!(json.contains("\"purl\": \"pkg:cargo/tebako-driver@2.8.85\""));
    assert!(json.contains("\"tebako:crate:source\",\n          \"value\": \"workspace\""));
    assert!(json.contains(&"a".repeat(64)));
    assert!(json.contains("\"expression\": \"MIT\""));
    // The capture's provenance and completeness frame.
    assert!(json.contains(
        "\"tebako:sbom:inventory-source\",\n        \"value\": \"cargo-resolution-capture\""
    ));
    assert!(json.contains("\"tebako:closure:complete\",\n        \"value\": \"true\""));
    assert!(json.contains("\"tebako:capture:tool\",\n        \"value\": \"sbom-cargo\""));
    // The graph: the subject roots at the capture's root crate, and the
    // capture's own edges survive.
    let deps = json.split("\"dependencies\"").nth(1).unwrap();
    let root = deps
        .split("\"ref\": \"pkg:generic/tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64@0.17.15\"")
        .nth(1)
        .unwrap();
    assert!(root.contains("pkg:cargo/tebako-driver@2.8.85"));
    let driver = deps
        .split("\"ref\": \"pkg:cargo/tebako-driver@2.8.85\"")
        .nth(1)
        .unwrap();
    assert!(driver.contains("pkg:cargo/dep@1.0.0"));
    // Complete by construction — no annotation.
    assert!(!json.contains("\"annotations\""));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exe_mode_refuses_a_wrong_schema_capture_named() {
    let dir = scratch("exe-schema");
    let exe = dir.join("tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64");
    fs::write(&exe, b"fake exe bytes\n").unwrap();
    let crates = dir.join("crate-inventory.json");
    fs::write(
        &crates,
        capture_fixture().replace("\"capture_schema\": 1", "\"capture_schema\": 2"),
    )
    .unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let error = tebako_cli::sbom::sbom(&exe_opts(&exe, &crates, &dir.join("out.cdx.json")), &home)
        .unwrap_err();
    assert_eq!(error.code, 65);
    assert!(error.message.contains("capture_schema"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exe_and_runtime_modes_are_deterministic_byte_for_byte_under_source_date_epoch() {
    let dir = scratch("runtime-determinism");
    let image = dir.join("tebako-runtime-0.0.7-ruby-4.0.9-macos-arm64.tfs");
    let rake = gemspec("rake", "13.3.1", "\"MIT\".freeze");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", runtime_manifest_yaml().as_bytes()),
            (
                "lib/ruby/gems/4.0.0/specifications/rake-13.3.1.gemspec",
                rake.as_bytes(),
            ),
        ]),
    )
    .unwrap();
    let exe = dir.join("tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64");
    fs::write(&exe, b"fake exe bytes\n").unwrap();
    let crates = dir.join("crate-inventory.json");
    fs::write(&crates, capture_fixture()).unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    // The runtime env image document: two runs, one pinned epoch,
    // byte-identical.
    let r1 = dir.join("r1.cdx.json");
    let r2 = dir.join("r2.cdx.json");
    let mut runtime_opts1 = opts(&image, None, &r1);
    runtime_opts1.runtime = true;
    let mut runtime_opts2 = opts(&image, None, &r2);
    runtime_opts2.runtime = true;
    tebako_cli::sbom::sbom(&runtime_opts1, &home).unwrap();
    tebako_cli::sbom::sbom(&runtime_opts2, &home).unwrap();
    assert_eq!(fs::read(&r1).unwrap(), fs::read(&r2).unwrap());
    assert!(fs::read_to_string(&r1)
        .unwrap()
        .contains("\"timestamp\": \"2023-11-14T22:13:20Z\""));
    // The exe document: same law.
    let e1 = dir.join("e1.cdx.json");
    let e2 = dir.join("e2.cdx.json");
    tebako_cli::sbom::sbom(&exe_opts(&exe, &crates, &e1), &home).unwrap();
    tebako_cli::sbom::sbom(&exe_opts(&exe, &crates, &e2), &home).unwrap();
    assert_eq!(fs::read(&e1).unwrap(), fs::read(&e2).unwrap());
    assert!(fs::read_to_string(&e1)
        .unwrap()
        .contains("\"timestamp\": \"2023-11-14T22:13:20Z\""));
    std::env::remove_var("SOURCE_DATE_EPOCH");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn crypto_mode_emits_the_cbom_for_the_same_subject() {
    let dir = scratch("cbom");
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
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let out = dir.join("cbom.cdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let mut crypto = opts(&image, Some(&closure), &out);
    crypto.crypto = true;
    crypto.pqc_profile = Some("cnsa2".to_string());
    let result = tebako_cli::sbom::sbom(&crypto, &home).unwrap();
    assert_eq!(
        result.components,
        tebako_sbom::cbom::tebako_crypto_assets().len()
    );
    let text = fs::read_to_string(&out).unwrap();
    assert!(text.contains("\"bomFormat\": \"CycloneDX\""));
    assert!(text.contains("\"specVersion\": \"1.6\""));
    assert!(text.contains("\"type\": \"cryptographic-asset\""));
    assert!(text.contains("\"crypto:ml-dsa-87\""));
    assert!(text.contains("\"crypto:ml-dsa-65\""));
    assert!(text.contains("\"tebako:pqc-profile\",\n        \"value\": \"cnsa2\""));
    assert!(text.contains("\"purl\": \"pkg:generic/probe@1.0.0\""));
    assert!(text.contains("\"alg\": \"SHA-256\""));
    // The SBOM's components do not leak into the CBOM: the CBOM is the
    // crypto inventory of the subject, not its package list.
    assert!(!text.contains("pkg:gem/rack@3.1.0"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pqc_profile_belongs_to_crypto_and_unknown_profiles_are_named() {
    let dir = scratch("cbom-usage");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[("__tpkg__/manifest.yaml", manifest.as_bytes())]),
    )
    .unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("TEBAKO_HOME", &home);

    let path = image.display().to_string();
    let err = tebako_cli::sbom::run(&[
        path.clone(),
        "--pqc-profile".to_string(),
        "cnsa2".to_string(),
    ])
    .unwrap_err();
    assert_eq!(err.code, 64, "{err:?}");
    assert!(
        err.message.contains("--pqc-profile belongs to --crypto"),
        "{err:?}"
    );

    let err = tebako_cli::sbom::run(&[
        path.clone(),
        "--crypto".to_string(),
        "--pqc-profile".to_string(),
        "bogus".to_string(),
    ])
    .unwrap_err();
    assert_eq!(err.code, 64, "{err:?}");
    assert!(
        err.message.contains("unknown PQC profile 'bogus'"),
        "{err:?}"
    );

    std::env::remove_var("TEBAKO_HOME");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_spdx_format_emits_the_spdx_3_0_document_for_the_same_inventory() {
    let dir = scratch("spdx-format");
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[("__tpkg__/manifest.yaml", manifest.as_bytes())]),
    )
    .unwrap();
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let cdx_out = dir.join("out.cdx.json");
    let spdx_out = dir.join("out.spdx.json");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    tebako_cli::sbom::sbom(&opts(&image, Some(&closure), &cdx_out), &home).unwrap();
    let mut spdx_opts = opts(&image, Some(&closure), &spdx_out);
    spdx_opts.format = tebako_cli::sbom::SbomFormat::Spdx;
    let result = tebako_cli::sbom::sbom(&spdx_opts, &home).unwrap();
    assert_eq!(result.components, 3);

    let spdx_text = fs::read_to_string(&spdx_out).unwrap();
    let spdx = tebako_json::parse(&spdx_text).unwrap();
    assert_eq!(
        spdx.find("@context").unwrap().as_string().unwrap(),
        "https://spdx.org/rdf/3.0.1/spdx-context.jsonld"
    );
    let graph = match spdx.find("@graph").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("@graph is not an array: {other:?}"),
    };
    // the same inventory as the CycloneDX twin: one package per component
    let packages: Vec<&tebako_json::Value> = graph
        .iter()
        .filter(|item| {
            item.find("type").and_then(|t| t.as_string()).as_deref() == Some("software_Package")
        })
        .collect();
    assert_eq!(packages.len(), 4, "the subject plus three gem components");
    for purl in [
        "pkg:generic/probe@1.0.0",
        "pkg:gem/activesupport@8.1.4.1",
        "pkg:gem/addressable@2.10.0",
        "pkg:gem/nokogiri@1.18.9",
    ] {
        assert!(
            packages.iter().any(|p| p
                .find("software_packageUrl")
                .and_then(|u| u.as_string())
                .as_deref()
                == Some(purl)),
            "the SPDX document misses {purl}"
        );
    }
    // the CycloneDX document is unchanged: the default format stays 1.6
    let cdx = fs::read_to_string(&cdx_out).unwrap();
    assert!(cdx.contains("\"specVersion\": \"1.6\""));

    // --crypto is the CycloneDX CBOM: it refuses --format spdx (64)
    let mut cbom_opts = opts(&image, Some(&closure), &dir.join("cbom.json"));
    cbom_opts.crypto = true;
    cbom_opts.format = tebako_cli::sbom::SbomFormat::Spdx;
    let error = tebako_cli::sbom::sbom(&cbom_opts, &home).unwrap_err();
    assert_eq!(error.code, 64, "{error:?}");
    fs::remove_dir_all(&dir).unwrap();
}

// ---------------------------------------------------------------------
// The embedded composite SBOM (spec 15 §8c, tebako#1475)
// ---------------------------------------------------------------------

/// A composite document whose subject is the payload `probe 1.0.0`
/// (composed through the one composer, subject digest = tree hash).
fn composite_document(tree_hash: &str) -> String {
    use tebako_sbom::compose::{compose_at, SourceBom, SourceRole, Subject};
    use tebako_sbom::{Component, ComponentType, DependencyGraph, Document, SerialMode};
    let mut root = Component::new(
        ComponentType::Application,
        "probe",
        "1.0.0",
        "pkg:generic/probe@1.0.0",
    );
    root.sha256 = Some("aa".repeat(32));
    let mut rack = Component::new(
        ComponentType::Library,
        "rack",
        "3.1.0",
        "pkg:gem/rack@3.1.0",
    );
    rack.sha256 = Some("11".repeat(32));
    let source = Document {
        metadata_component: root,
        metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
        tool: ("tebako".to_string(), "2.8.114".to_string()),
        components: vec![rack],
        graph: DependencyGraph::Flat,
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: Some(1_700_000_000),
    }
    .emit()
    .unwrap();
    let sources = vec![SourceBom {
        role: SourceRole::Payload,
        label: "payload".to_string(),
        text: source,
        expected_subject_digest: None,
    }];
    let subject = Subject::with_tree_hash("probe", "1.0.0", "pkg:generic/probe@1.0.0", tree_hash);
    compose_at(&subject, &sources, Some(1_700_000_000))
        .unwrap()
        .emit()
        .unwrap()
}

fn manifest_with_sbom_ref() -> String {
    manifest_yaml("probe", "\"1.0.0\"", "app", REQUIRES_RUBY).replace(
        "  digest:",
        "  sbom: {ref: \"/__tpkg__/sbom.cdx.json\"}\n  digest:",
    )
}

#[test]
fn the_verb_reads_the_embedded_composite_verbatim_and_refuses_a_malformed_one_named() {
    let dir = scratch("embedded");
    let tree_hash = "99".repeat(32);
    let composite = composite_document(&tree_hash);
    let manifest = manifest_with_sbom_ref();
    let bytes = zip_image(&[
        ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ("__tpkg__/sbom.cdx.json", composite.as_bytes()),
        ("local/hello.txt", b"hi"),
    ]);
    let image = dir.join("probe.tfs");
    fs::write(&image, bytes).unwrap();
    let out = dir.join("read.cdx.json");
    let mut options = opts(&image, None, &out);
    options.prefer_embedded = true;
    let outcome = tebako_cli::sbom::sbom(&options, &dir).unwrap();
    assert_eq!(fs::read_to_string(&out).unwrap(), composite);
    assert_eq!(outcome.components, 2);
    // --format spdx renders the SPDX twin of the embedded inventory
    let spdx_out = dir.join("read.spdx.json");
    let mut spdx_options = opts(&image, None, &spdx_out);
    spdx_options.prefer_embedded = true;
    spdx_options.format = tebako_cli::sbom::SbomFormat::Spdx;
    tebako_cli::sbom::sbom(&spdx_options, &dir).unwrap();
    let spdx = fs::read_to_string(&spdx_out).unwrap();
    assert!(spdx.contains("software_Sbom"));
    assert!(spdx.contains("rack"));
    // --no-embedded (prefer_embedded: false) regenerates the payload-only
    // document (from the closure here — the fixture carries no gemspecs)
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let plain_out = dir.join("plain.cdx.json");
    let plain = opts(&image, Some(&closure), &plain_out);
    tebako_cli::sbom::sbom(&plain, &dir).unwrap();
    let plain_text = fs::read_to_string(&plain_out).unwrap();
    assert_ne!(plain_text, composite);

    // a malformed embedded document is the named refusal, never a silent
    // regeneration
    let bad = dir.join("bad.tfs");
    let bytes = zip_image(&[
        ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ("__tpkg__/sbom.cdx.json", b"{ not a cyclonedx document"),
        ("local/hello.txt", b"hi"),
    ]);
    fs::write(&bad, bytes).unwrap();
    let bad_out = dir.join("bad.cdx.json");
    let mut bad_options = opts(&bad, None, &bad_out);
    bad_options.prefer_embedded = true;
    let err = tebako_cli::sbom::sbom(&bad_options, &dir).unwrap_err();
    assert_eq!(err.code, 65);
    assert!(err.message.contains("composite SBOM"), "{}", err.message);
}

// ---------------------------------------------------------------------
// The tebako stack aggregate (spec 15 §8c.6, tebako#1476)
// ---------------------------------------------------------------------

/// One release per-asset SBOM document in the sbom-cargo shape: the
/// subject is the asset (`tebako:tool` + `tebako:platform`), the
/// components are the crates the asset resolved.
fn stack_per_asset_sbom(
    tool: &str,
    platform: &str,
    version: &str,
    sha: &str,
    crates: &[(&str, &str, &str, &str)],
) -> String {
    use tebako_sbom::{Component, ComponentType, DependencyGraph, Document, SerialMode};
    let mut subject = Component::new(
        ComponentType::Application,
        &format!("{tool}-{version}-{platform}"),
        version,
        &format!("pkg:generic/{tool}@{version}"),
    );
    subject.sha256 = Some(sha.to_string());
    subject.properties = vec![
        ("tebako:tool".to_string(), tool.to_string()),
        ("tebako:platform".to_string(), platform.to_string()),
    ];
    let components = crates
        .iter()
        .map(|(name, ver, purl, sha)| {
            let mut c = Component::new(ComponentType::Library, name, ver, purl);
            c.sha256 = Some(sha.to_string());
            c
        })
        .collect();
    Document {
        metadata_component: subject,
        metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
        tool: ("tebako".to_string(), version.to_string()),
        components,
        graph: DependencyGraph::Flat,
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: Some(1_700_000_000),
    }
    .emit()
    .unwrap()
}

/// Three per-asset SBOMs of one release on macos-arm64: the bootstrap
/// (no crates), the link unit (the tfs + dwarfs-t crate graph) and the
/// CLI.
fn write_stack_inputs(dir: &Path, version: &str, platform: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for (tool, sha, crates) in [
        ("tebako-bootstrap", "a1".repeat(32), vec![]),
        (
            "link-unit",
            "b2".repeat(32),
            vec![
                ("tfs", "2.8.114", "pkg:cargo/tfs@2.8.114", "51".repeat(32)),
                (
                    "dwarfs-t-rs",
                    "0.1.0",
                    "pkg:cargo/dwarfs-t-rs@0.1.0",
                    "52".repeat(32),
                ),
                (
                    "rnp-src",
                    "0.3.13",
                    "pkg:cargo/rnp-src@0.3.13",
                    "53".repeat(32),
                ),
            ],
        ),
        (
            "tebako",
            "c3".repeat(32),
            vec![("ureq", "3.0.0", "pkg:cargo/ureq@3.0.0", "61".repeat(32))],
        ),
    ] {
        let owned: Vec<(String, String, String, String)> = crates
            .into_iter()
            .map(|(n, v, p, s)| (n.to_string(), v.to_string(), p.to_string(), s))
            .collect();
        let rows: Vec<(&str, &str, &str, &str)> = owned
            .iter()
            .map(|(n, v, p, s)| (n.as_str(), v.as_str(), p.as_str(), s.as_str()))
            .collect();
        let text = stack_per_asset_sbom(tool, platform, version, &sha, &rows);
        let path = dir.join(format!("{tool}-{version}-{platform}.cdx.json"));
        fs::write(&path, text).unwrap();
        paths.push(path);
    }
    paths
}

fn stack_opts(sboms: Vec<PathBuf>, out: &Path) -> tebako_cli::sbom::StackOptions {
    tebako_cli::sbom::StackOptions {
        triplet: None,
        version: None,
        sboms,
        crate_inventories: Vec::new(),
        out: Some(out.to_path_buf()),
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        random_serial: false,
        json: false,
    }
}

#[test]
fn stack_mode_emits_a_deterministic_aggregate_for_version_and_triplet() {
    let dir = scratch("stack");
    let sboms = write_stack_inputs(&dir, "2.8.114", "macos-arm64");
    let out1 = dir.join("one.cdx.json");
    let out2 = dir.join("two.cdx.json");
    // two runs on the same inputs are byte-identical (SOURCE_DATE_EPOCH
    // pinned — the release pipeline's determinism convention)
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    tebako_cli::sbom::stack_sbom(&stack_opts(sboms.clone(), &out1)).unwrap();
    tebako_cli::sbom::stack_sbom(&stack_opts(sboms.clone(), &out2)).unwrap();
    std::env::remove_var("SOURCE_DATE_EPOCH");
    drop(_guard);
    let first = fs::read_to_string(&out1).unwrap();
    assert_eq!(first, fs::read_to_string(&out2).unwrap());

    let parsed = tebako_sbom::compose::parse_cyclonedx(&first, "stack").unwrap();
    // subject = tebako version × triplet, derived from the sources
    assert_eq!(parsed.subject.name, "tebako");
    assert_eq!(parsed.subject.version, "2.8.114");
    assert_eq!(
        parsed.subject.purl,
        "pkg:generic/tebako@2.8.114?platform=macos-arm64"
    );
    assert!(parsed.subject.sha256.is_some());
    // the composition marker and the source trail
    let meta = |name: &str| {
        parsed
            .metadata_properties
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(meta("tebako:sbom:composition").as_deref(), Some("stack"));
    assert_eq!(meta("tebako:sbom:source-count").as_deref(), Some("3"));
    assert_eq!(meta("tebako:sbom:aggregate").as_deref(), Some("complete"));
    let sources: Vec<&String> = parsed
        .metadata_properties
        .iter()
        .filter(|(k, _)| k == "tebako:sbom:source")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(sources.len(), 3);
    for label in ["tebako-bootstrap", "link-unit", "tebako"] {
        assert!(
            sources
                .iter()
                .any(|s| s.starts_with(&format!("stack:{label}:sha256:"))),
            "{label}: {sources:?}"
        );
    }
    // the expected component groups: the three asset roots + their crates
    for purl in [
        "pkg:generic/tebako-bootstrap@2.8.114",
        "pkg:generic/link-unit@2.8.114",
        "pkg:generic/tebako@2.8.114",
        "pkg:cargo/tfs@2.8.114",
        "pkg:cargo/dwarfs-t-rs@0.1.0",
        "pkg:cargo/rnp-src@0.3.13",
        "pkg:cargo/ureq@3.0.0",
    ] {
        assert!(
            parsed.components.iter().any(|c| c.purl == purl),
            "missing {purl}"
        );
    }
    // every component carries the stack layer; the subject edge names the
    // three group roots
    for c in &parsed.components {
        let layer = c
            .properties
            .iter()
            .find(|(k, _)| k == tebako_sbom::compose::LAYER_PROPERTY)
            .map(|(_, v)| v.as_str());
        assert_eq!(layer, Some("stack"), "{}", c.purl);
    }
    let subject_edge = parsed
        .dependencies
        .iter()
        .find(|(refr, _)| refr == "pkg:generic/tebako@2.8.114?platform=macos-arm64")
        .expect("the subject's edge");
    assert_eq!(subject_edge.1.len(), 3);
}

#[test]
fn stack_mode_accepts_explicit_triplet_version_and_reproduces_the_published_bytes() {
    let dir = scratch("stack-published");
    let sboms = write_stack_inputs(&dir, "2.8.114", "macos-arm64");
    let published = dir.join("tebako-2.8.114-stack-macos-arm64.cdx.json");
    let again = dir.join("again.cdx.json");
    {
        // byte-equality across two invocations is the determinism law:
        // the epoch pin is the release pipeline's SOURCE_DATE_EPOCH
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
        let mut opts = stack_opts(sboms.clone(), &published);
        opts.triplet = Some("macos-arm64".to_string());
        opts.version = Some("2.8.114".to_string());
        tebako_cli::sbom::stack_sbom(&opts).unwrap();
        // the release invokes --version/--triplet/--out on the same
        // per-asset SBOMs; the bytes are the same document (the flags pin
        // the identity, they never re-stamp it)
        let mut opts2 = stack_opts(sboms.clone(), &again);
        opts2.triplet = Some("macos-arm64".to_string());
        opts2.version = Some("2.8.114".to_string());
        tebako_cli::sbom::stack_sbom(&opts2).unwrap();
        std::env::remove_var("SOURCE_DATE_EPOCH");
    }
    assert_eq!(
        fs::read_to_string(&published).unwrap(),
        fs::read_to_string(&again).unwrap()
    );

    // a version or triplet that contradicts the sources is refused named
    let mut bad_version = stack_opts(sboms.clone(), &dir.join("bad-v.cdx.json"));
    bad_version.version = Some("9.9.9".to_string());
    let err = tebako_cli::sbom::stack_sbom(&bad_version).unwrap_err();
    assert_eq!(err.code, 65);
    assert!(err.message.contains("9.9.9"), "{}", err.message);
    let mut bad_triplet = stack_opts(sboms.clone(), &dir.join("bad-t.cdx.json"));
    bad_triplet.triplet = Some("linux-gnu-x86_64".to_string());
    let err = tebako_cli::sbom::stack_sbom(&bad_triplet).unwrap_err();
    assert_eq!(err.code, 65);
    assert!(err.message.contains("linux-gnu-x86_64"), "{}", err.message);

    // mixing two releases' assets is refused named (never a cross-release
    // merge)
    let other_dir = dir.join("other");
    fs::create_dir_all(&other_dir).unwrap();
    let mut mixed = sboms.clone();
    mixed.push(
        write_stack_inputs(&other_dir, "2.8.115", "macos-arm64")
            .pop()
            .unwrap(),
    );
    let err =
        tebako_cli::sbom::stack_sbom(&stack_opts(mixed, &dir.join("mixed.cdx.json"))).unwrap_err();
    assert_eq!(err.code, 65);
    assert!(err.message.contains("2.8.115"), "{}", err.message);
}

#[test]
fn stack_mode_reads_crate_inventories_and_the_argv_surface_is_guarded() {
    let dir = scratch("stack-capture");
    let capture = dir.join("crate-inventory.json");
    fs::write(&capture, capture_fixture()).unwrap();
    let out = dir.join("stack.cdx.json");
    let opts = tebako_cli::sbom::StackOptions {
        triplet: Some("macos-arm64".to_string()),
        version: Some("2.8.114".to_string()),
        sboms: Vec::new(),
        crate_inventories: vec![capture.clone()],
        out: Some(out.clone()),
        format: tebako_cli::sbom::SbomFormat::CycloneDx,
        random_serial: false,
        json: false,
    };
    let _guard = ENV_LOCK.lock().unwrap();
    std::env::set_var("SOURCE_DATE_EPOCH", "1700000000");
    tebako_cli::sbom::stack_sbom(&opts).unwrap();
    let parsed =
        tebako_sbom::compose::parse_cyclonedx(&fs::read_to_string(&out).unwrap(), "stack").unwrap();
    assert_eq!(parsed.subject.name, "tebako");
    assert_eq!(parsed.subject.version, "2.8.114");
    // the capture's crates ride the stack aggregate under their own group
    // root (`crate-inventory-tebako-driver`)
    for purl in [
        "pkg:cargo/tebako-driver@2.8.85",
        "pkg:cargo/dep@1.0.0",
        "pkg:generic/crate-inventory-tebako-driver@2.8.114",
    ] {
        assert!(
            parsed.components.iter().any(|c| c.purl == purl),
            "missing {purl}"
        );
    }

    // the argv surface: --stack is its own mode, its required inputs and
    // flag ownership are named refusals
    let run = |args: &[&str]| {
        tebako_cli::sbom::run(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    };
    let err = run(&["--stack"]).unwrap_err();
    assert_eq!(err.code, 64);
    assert!(
        err.message.contains("--stack needs at least one"),
        "{}",
        err.message
    );
    // --triplet is required when no source carries tebako:platform
    let err = run(&[
        "--stack",
        "--crate-inventory",
        &capture.display().to_string(),
    ])
    .unwrap_err();
    assert_eq!(err.code, 64);
    assert!(err.message.contains("--triplet"), "{}", err.message);
    // --json needs --out (stdout stays free for the document otherwise)
    let err = run(&[
        "--stack",
        "--triplet",
        "macos-arm64",
        "--crate-inventory",
        &capture.display().to_string(),
        "--json",
    ])
    .unwrap_err();
    assert_eq!(err.code, 64);
    assert!(err.message.contains("--json"), "{}", err.message);
    // mode flags never mix with --stack
    let err = run(&["--stack", "--crypto", &capture.display().to_string()]).unwrap_err();
    assert_eq!(err.code, 64);
    // --crate-inventory belongs to --stack
    let err = run(&[
        "probe.tfs",
        "--crate-inventory",
        &capture.display().to_string(),
    ])
    .unwrap_err();
    assert_eq!(err.code, 64);
    assert!(err.message.contains("--stack"), "{}", err.message);
    // the full release-invocation argv: --stack --version --triplet --out --json
    let out2 = dir.join("argv.cdx.json");
    run(&[
        "--stack",
        "--version",
        "2.8.114",
        "--triplet",
        "macos-arm64",
        "--out",
        &out2.display().to_string(),
        "--json",
        "--crate-inventory",
        &capture.display().to_string(),
    ])
    .unwrap();
    std::env::remove_var("SOURCE_DATE_EPOCH");
    drop(_guard);
    assert_eq!(
        fs::read_to_string(&out).unwrap(),
        fs::read_to_string(&out2).unwrap()
    );
}

#[test]
fn press_uses_the_release_stack_asset_by_default_and_an_explicit_stack_sbom_wins() {
    let dir = scratch("press-stack-default");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    let image = dir.join("probe.tfs");
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
            ("local/hello.txt", b"hi"),
        ]),
    )
    .unwrap();
    let tree_hash = "99".repeat(32);

    // the bootstrap with the release's stack asset beside it (the store
    // entry layout: bootstraps/<ver>-<platform>/ holds both)
    let share = dir.join("store-entry");
    fs::create_dir_all(&share).unwrap();
    let bootstrap = share.join("tebako-bootstrap-2.8.114-macos-arm64");
    fs::write(&bootstrap, b"bootstrap bytes").unwrap();
    let sbom_dir = dir.join("sboms");
    fs::create_dir_all(&sbom_dir).unwrap();
    let per_asset = write_stack_inputs(&sbom_dir, "2.8.114", "macos-arm64");
    let stack_asset = share.join("tebako-2.8.114-stack-macos-arm64.cdx.json");
    tebako_cli::sbom::stack_sbom(&stack_opts(per_asset.clone(), &stack_asset)).unwrap();

    let compose = |stack_sboms: &[PathBuf]| {
        tebako_cli::sbom::compose_sbom_document(&tebako_cli::sbom::CompositeInputs {
            image: &image,
            name: "probe",
            version: "1.0.0",
            tree_hash: &tree_hash,
            embedded: true,
            artifacts: tebako_cli::sbom::CompositeArtifacts {
                runtime_exe: None,
                runtime_image: None,
                bootstrap: Some(&bootstrap),
                runtime_version: "2.8.114",
                tebako_version: "2.8.114",
            },
            runtime_sboms: &[],
            stack_sboms,
            tebako_home: Path::new("."),
        })
        .unwrap()
        .emit()
        .unwrap()
    };

    // 1. default: the stack asset beside the bootstrap IS the stack source
    let text = compose(&[]);
    let parsed = tebako_sbom::compose::parse_cyclonedx(&text, "composite").unwrap();
    let sources: Vec<&String> = parsed
        .metadata_properties
        .iter()
        .filter(|(k, _)| k == "tebako:sbom:source")
        .map(|(_, v)| v)
        .collect();
    let stack_doc_sha = tebako_resolve::sha256_hex(&fs::read(&stack_asset).unwrap());
    assert!(
        sources
            .iter()
            .any(|s| s == &&format!("stack:tebako@2.8.114:sha256:{stack_doc_sha}")),
        "{sources:?}"
    );
    // the stack asset embeds its components inline (no network needed to
    // read the composite afterwards): the link unit's crates are there
    assert!(parsed
        .components
        .iter()
        .any(|c| c.purl == "pkg:cargo/dwarfs-t-rs@0.1.0"));
    // and it covers the bootstrap — no synthesized root-only source
    assert!(!text.contains("synthesized-root"), "{text}");

    // 2. an explicit --sbom-stack wins over the default asset: a supplied
    // bootstrap SBOM (digest-checked against the bootstrap bytes) is
    // merged instead of the stack aggregate
    let bootstrap_sha = tebako_resolve::sha256_hex(b"bootstrap bytes");
    let mut root = tebako_sbom::Component::new(
        tebako_sbom::ComponentType::Application,
        "tebako-bootstrap-2.8.114-macos-arm64",
        "2.8.114",
        "pkg:generic/tebako-bootstrap@2.8.114",
    );
    root.sha256 = Some(bootstrap_sha.clone());
    let supplied_text = tebako_sbom::Document {
        metadata_component: root,
        metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
        tool: ("tebako".to_string(), "2.8.114".to_string()),
        components: Vec::new(),
        graph: tebako_sbom::DependencyGraph::Flat,
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: tebako_sbom::SerialMode::ContentDerived,
        epoch_override: Some(1_700_000_000),
    }
    .emit()
    .unwrap();
    let supplied = dir.join("supplied-bootstrap.cdx.json");
    fs::write(&supplied, &supplied_text).unwrap();
    let explicit = compose(std::slice::from_ref(&supplied));
    let parsed_explicit = tebako_sbom::compose::parse_cyclonedx(&explicit, "composite").unwrap();
    let sources: Vec<&String> = parsed_explicit
        .metadata_properties
        .iter()
        .filter(|(k, _)| k == "tebako:sbom:source")
        .map(|(_, v)| v)
        .collect();
    assert!(
        sources
            .iter()
            .any(|s| s.starts_with("stack:bootstrap:sha256:")),
        "{sources:?}"
    );
    assert!(
        !sources
            .iter()
            .any(|s| s.contains(&format!("sha256:{stack_doc_sha}"))),
        "the explicit --sbom-stack wins; the default asset must not be merged: {sources:?}"
    );
    assert!(!parsed_explicit
        .components
        .iter()
        .any(|c| c.purl == "pkg:cargo/tfs@2.8.114"));

    // 3. missing stack asset: the pre-existing behaviour (a root-only
    // synthesized bootstrap source, loudly marked) is unchanged
    fs::remove_file(&stack_asset).unwrap();
    let fallback = compose(&[]);
    assert!(fallback.contains("synthesized-root"), "{fallback}");
    assert!(fallback.contains("pkg:generic/tebako-bootstrap-2.8.114-macos-arm64@2.8.114"));
}
