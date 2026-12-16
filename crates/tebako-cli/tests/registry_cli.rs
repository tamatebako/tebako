//! Binary-level smoke of the registry/install surface: main.rs argv
//! handling end to end (add-registry → list-registries → install →
//! uninstall) against a file:// mirror and a temp TEBAKO_HOME.

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::Command;

/// The registered shim path for a command — windows names it
/// `<command>.exe` (production's own mapping, tebako-shim#manage).
fn shim_path(home: &std::path::Path, command: &str) -> PathBuf {
    home.join("shims")
        .join(tebako_shim::manage::shim_file_name(command))
}

/// A mountable manifest-less image (the install path reads it cleanly;
/// plain fake bytes fail closed since tebako#744).
fn entry_image(bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("payload", options).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-reg-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(home: &PathBuf, shim: &PathBuf, args: &[&str]) -> (i32, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_SHIM_BINARY", shim)
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn setup_takes_no_arguments() {
    let dir = scratch("setupargs");
    let home = dir.join("home");
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    let (code, text) = run(&home, &shim, &["setup", "bogus"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("usage: tebako setup"), "{text}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn registry_install_uninstall_smoke() {
    let dir = scratch("smoke");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    fs::write(mirror.join("app-1.0.tfs"), entry_image(b"app-bytes")).unwrap();
    let app_url = tebako_http::file_url(&mirror.join("app-1.0.tfs"));
    fs::write(
        mirror.join("tpkg-registry.yaml"),
        format!(
            "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {app_url}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
        ),
    )
    .unwrap();
    let reg_ref = tebako_http::file_url(&mirror.join("tpkg-registry.yaml"));

    let (code, text) = run(&home, &shim, &["add-registry", &reg_ref]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("registered registry"), "{text}");
    assert!(text.contains("1 payload(s): app"), "{text}");

    let (code, text) = run(&home, &shim, &["list-registries"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(&reg_ref), "{text}");

    // update-registries: a file:// registry is reported as local (nothing
    // to cache), exit 0
    let (code, text) = run(&home, &shim, &["update-registries"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("nothing to cache"), "{text}");

    let (code, text) = run(&home, &shim, &["install", "app"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("installed app 1.0"), "{text}");
    assert!(home.join("payloads/app/1.0.tfs").is_file(), "{text}");
    assert!(shim_path(&home, "app").exists(), "{text}");

    // the legacy unsigned warning fires on stderr but does not fail
    assert!(text.contains("WARNING"), "{text}");

    // nickname resolution error surfaces with the registry list + hint
    let (code, text) = run(&home, &shim, &["install", "bogus"]);
    assert_ne!(code, 0);
    assert!(
        text.contains("no registered registry carries a payload named 'bogus'"),
        "{text}"
    );
    assert!(text.contains("tebako add-registry <ref>"), "{text}");

    let (code, text) = run(&home, &shim, &["uninstall", "app"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("removed app (1.0)"), "{text}");
    assert!(!home.join("payloads/app").exists());
    assert!(!shim_path(&home, "app").exists());

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// #459 — add-registry → install in one home, no refresh (the bench
// dogfood scenario): the registered set IS visible to install; a
// `requires:` edge whose carrier is not registered is the named 65,
// and registering the carrier lets the same home's retry proceed.
// ---------------------------------------------------------------------

/// A zip image with an embedded manifest (the tfs zip backend reads it)
/// — the same fixture shape the library-level install tests use.
fn zip_image(manifest_yaml: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer.write_all(manifest_yaml.as_bytes()).unwrap();
    writer.start_file("app/bin/app", options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

/// An app image whose embedded manifest carries one toolkit `requires:`
/// edge (the metanorma → inkscape shape that #459 dogfooded).
fn app_image_requiring(name: &str, version: &str, dep: &str, constraint: &str) -> Vec<u8> {
    zip_image(&format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /app/bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\nrequires:\n  - kind: toolkit\n    name: {dep}\n    constraint: \"{constraint}\"\n    mount: /opt/{dep}\n",
        "0".repeat(64),
        "b".repeat(64)
    ))
}

/// A toolkit image: an embedded kind:toolkit manifest with no
/// executables (a pure mountable layer — nothing to materialize).
fn toolkit_image(name: &str, version: &str) -> Vec<u8> {
    zip_image(&format!(
        "identity:\n  schema_version: 1\n  kind: toolkit\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  platforms: universal\n  capabilities: {{exec: false, read: true}}\n",
        "0".repeat(64),
        "b".repeat(64)
    ))
}

#[test]
fn add_registry_then_install_resolves_the_requires_closure_no_refresh() {
    let dir = scratch("closure");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    fs::write(
        mirror.join("app-1.0.tfs"),
        app_image_requiring("app", "1.0", "demotool", ">= 1.3"),
    )
    .unwrap();
    let app_url = tebako_http::file_url(&mirror.join("app-1.0.tfs"));
    fs::write(
        mirror.join("app-registry.yaml"),
        format!(
            "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {app_url}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
        ),
    )
    .unwrap();
    let app_reg = tebako_http::file_url(&mirror.join("app-registry.yaml"));

    fs::write(
        mirror.join("demotool-1.4.tfs"),
        toolkit_image("demotool", "1.4"),
    )
    .unwrap();
    let tool_url = tebako_http::file_url(&mirror.join("demotool-1.4.tfs"));
    fs::write(
        mirror.join("demotool-registry.yaml"),
        format!(
            "schema_version: 1\npayloads:\n  - name: demotool\n    kind: toolkit\n    versions:\n      - version: \"1.4\"\n        platforms: universal\n        release: {{ref: {tool_url}}}\n    default: \"1.4\"\n",
        ),
    )
    .unwrap();
    let tool_reg = tebako_http::file_url(&mirror.join("demotool-registry.yaml"));

    // add-registry → install in one home, no refresh: the freshly
    // registered registry IS seen (the #459 claim). The install fails on
    // the DEPENDENCY nobody carries — the error names it and lists the
    // registered registry, proving visibility.
    let (code, text) = run(&home, &shim, &["add-registry", &app_reg]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = run(&home, &shim, &["install", "app@1.0"]);
    assert_eq!(code, 65, "{text}");
    assert!(
        text.contains("app 1.0 requires toolkit demotool (>= 1.3)"),
        "{text}"
    );
    assert!(text.contains("no registered registry carries it"), "{text}");
    assert!(
        text.contains(&app_reg),
        "the registered registry is listed — install saw it\n{text}"
    );

    // Register the carrier and retry in the SAME home, still no refresh:
    // the walk resolves the edge and the closure lands.
    let (code, text) = run(&home, &shim, &["add-registry", &tool_reg]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = run(&home, &shim, &["install", "app@1.0"]);
    assert_eq!(code, 0, "{text}");
    // the retry is a cache hit for the app plus the closure walk — the
    // failed first attempt left the app's verified record (resume
    // semantics, library-pinned by install.rs's dep_walk_missing_dep
    // test: "the app stays installed")
    assert!(text.contains("app 1.0 is already installed"), "{text}");
    assert!(home.join("payloads/app/1.0.tfs").is_file(), "{text}");
    assert!(
        home.join("payloads/demotool/1.4.tfs").is_file(),
        "the dependency closure landed\n{text}"
    );
    assert!(home.join("payloads/demotool/1.4.manifest.yaml").is_file());
    assert!(
        !shim_path(&home, "demotool").exists(),
        "an executable-less toolkit gets no shim"
    );

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako registry <verb> (tebako#675 retire, tebako#680 validate)
// ---------------------------------------------------------------------

/// stdout and stderr separately — the `--json` purity assertion needs
/// stdout alone (the banner must land on stderr).
fn run_split(home: &PathBuf, shim: &PathBuf, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_SHIM_BINARY", shim)
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const TWO_ROW_REGISTRY: &str = "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {ref: tfs:github:o/app:1.0}\n        runtime_requirement: {engine: ruby, constraint: \">= 3.1\"}\n        entrypoints: [app]\n      - version: 2.0\n        platforms: universal\n        release: {ref: tfs:github:o/app:2.0}\n        runtime_requirement: {engine: ruby, constraint: \">= 3.1\"}\n        entrypoints: [app]\n    default: 2.0\n";

#[test]
fn registry_validate_is_the_ci_gate() {
    let dir = scratch("validate");
    let home = dir.join("home");
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();
    let registry = dir.join("tpkg-registry.yaml");
    fs::write(&registry, TWO_ROW_REGISTRY).unwrap();
    let path = registry.to_str().unwrap();

    // a sound registry validates 0 …
    let (code, text) = run(&home, &shim, &["registry", "validate", path]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("OK (1 payload(s), 2 version row(s))"),
        "{text}"
    );

    // … a dangling default (tebako#680's class) is the verbatim client
    // refusal at 65 …
    fs::write(
        &registry,
        TWO_ROW_REGISTRY.replace("    default: 2.0\n", "    default: 9.9\n"),
    )
    .unwrap();
    let (code, text) = run(&home, &shim, &["registry", "validate", path]);
    assert_eq!(code, 65, "{text}");
    assert!(
        text.contains("default '9.9' names no listed version"),
        "{text}"
    );

    // … and --json keeps stdout pure (the banner rides stderr).
    let (code, stdout, stderr) = run_split(&home, &shim, &["registry", "validate", path, "--json"]);
    assert_eq!(code, 65, "{stdout}{stderr}");
    let doc = tebako_pkg::json_parse(&stdout).unwrap();
    assert!(matches!(
        doc.find("ok"),
        Some(tebako_pkg::JsonValue::Bool(false))
    ));
    assert!(!stdout.contains("Tebako executable packager"), "{stdout}");
    assert!(stderr.contains("Tebako executable packager"), "{stderr}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn registry_retire_tombstones_by_default_forces_removal_and_refuses_a_dangling_default() {
    let dir = scratch("retire");
    let home = dir.join("home");
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();
    let registry = dir.join("tpkg-registry.yaml");
    fs::write(&registry, TWO_ROW_REGISTRY).unwrap();
    let path = registry.to_str().unwrap();

    // … the default's row refuses without --force (65, named) — while a
    // second row survives, so only the dangling-default class fires …
    let (code, text) = run(&home, &shim, &["registry", "retire", path, "app@2.0"]);
    assert_eq!(code, 65, "{text}");
    assert!(text.contains("RegistryDefaultWouldDangle"), "{text}");
    assert!(fs::read_to_string(&registry)
        .unwrap()
        .contains("version: 2.0"));

    // … then the plain (non-default) row retires as a tombstone: the row
    // STAYS with status: withdrawn (spec 41 §6) and the snapshot keeps it …
    let (code, text) = run(&home, &shim, &["registry", "retire", path, "app@1.0"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("retired app@1.0"), "{text}");
    let after = tebako_resolve::Registry::from_yaml(&fs::read_to_string(&registry).unwrap())
        .expect("the rewritten registry parses");
    assert_eq!(
        after
            .payload("app")
            .unwrap()
            .versions
            .iter()
            .map(|v| v.version.as_str())
            .collect::<Vec<_>>(),
        vec!["1.0", "2.0"],
        "the tombstoned row stays in the document"
    );
    assert!(after
        .payload("app")
        .unwrap()
        .version("1.0")
        .unwrap()
        .is_withdrawn());
    let (code, snapshot) = run(&home, &shim, &["registry", "snapshot", path]);
    assert_eq!(code, 0, "{snapshot}");
    assert!(
        snapshot.contains("app app@1.0 universal - withdrawn -"),
        "{snapshot}"
    );
    assert!(
        fs::read_to_string(home.join("journal.log"))
            .unwrap()
            .contains("event=registry-row-retired"),
        "the retirement journaled"
    );

    // … and --force removes the row outright (the operator override) …
    let (code, text) = run(
        &home,
        &shim,
        &["registry", "retire", path, "app@1.0", "--force"],
    );
    assert_eq!(code, 0, "{text}");
    let after = tebako_resolve::Registry::from_yaml(&fs::read_to_string(&registry).unwrap())
        .expect("the forced registry parses");
    assert_eq!(
        after
            .payload("app")
            .unwrap()
            .versions
            .iter()
            .map(|v| v.version.as_str())
            .collect::<Vec<_>>(),
        vec!["2.0"],
        "forced removal drops the row"
    );

    // … and usage errors are usage (1), never a verdict code.
    let (code, text) = run(&home, &shim, &["registry", "retire", path]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("usage: tebako registry retire"), "{text}");
    let (code, text) = run(&home, &shim, &["registry", "bogusverb"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("unknown registry verb"), "{text}");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako#617 + tebako#541 — the trust surface at the binary level:
// add-registry's TOFU gate (unattended refusal, the --expect-fingerprint
// mismatch/match), keys list/remove, trust add/list/remove.
// ---------------------------------------------------------------------

#[test]
fn trust_and_keys_verbs_smoke() {
    let dir = scratch("trustkeys");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    // a registry carrying a spec 09 §9.1 signing block
    let donor = dir.join("donor");
    fs::create_dir_all(&donor).unwrap();
    let key = tebako_signer::press_local_key(&donor).unwrap();
    let fp = key.fingerprint.to_uppercase();
    let armored = String::from_utf8(key.public_key.clone()).unwrap();
    let indented = armored
        .lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(mirror.join("app-1.0.tfs"), entry_image(b"app-bytes")).unwrap();
    let app_url = tebako_http::file_url(&mirror.join("app-1.0.tfs"));
    fs::write(
        mirror.join("tpkg-registry.yaml"),
        format!(
            "schema_version: 1\nsigning:\n  key: |\n{indented}\n  fingerprint: {fp}\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {app_url}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
        ),
    )
    .unwrap();
    let reg_ref = tebako_http::file_url(&mirror.join("tpkg-registry.yaml"));

    // piped stdin is not a terminal: the unattended refusal names the
    // out-of-band channel
    let (code, text) = run(&home, &shim, &["add-registry", &reg_ref]);
    assert_eq!(code, 65, "{text}");
    assert!(text.contains("--expect-fingerprint"), "{text}");
    assert!(text.contains(&fp), "{text}");

    // a wrong expectation is the trust class, printing both
    let wrong = "F".repeat(40);
    let (code, text) = run(
        &home,
        &shim,
        &["add-registry", &reg_ref, "--expect-fingerprint", &wrong],
    );
    assert_eq!(code, 72, "{text}");
    assert!(text.contains(&fp) && text.contains(&wrong), "{text}");

    // the matching expectation pins and registers
    let (code, text) = run(
        &home,
        &shim,
        &["add-registry", &reg_ref, "--expect-fingerprint", &fp],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("registered registry"), "{text}");
    assert!(home.join(format!("trust/{fp}.pub")).is_file(), "{text}");

    // keys list shows the pin with its registry binding; remove drops it
    let (code, text) = run(&home, &shim, &["keys", "list"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(tebako_signer::root_fingerprint()), "{text}");
    assert!(text.contains(&fp), "{text}");
    assert!(text.contains("pin"), "{text}");
    let (code, text) = run(&home, &shim, &["keys", "remove", &fp]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = run(&home, &shim, &["keys", "list"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains(&fp), "{text}");
    let (code, text) = run(&home, &shim, &["keys", "remove", &fp]);
    assert_eq!(code, 72, "{text}");

    // the CA store verbs
    let pem = dir.join("corp.pem");
    fs::write(
        &pem,
        "-----BEGIN CERTIFICATE-----\nAAEB\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let (code, text) = run(&home, &shim, &["trust", "add", pem.to_str().unwrap()]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("added corp"), "{text}");
    assert!(home.join("trust/ca/corp.pem").is_file());
    let (code, text) = run(&home, &shim, &["trust", "list"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("corp  (1 certificate(s)"), "{text}");
    let (code, text) = run(&home, &shim, &["trust", "remove", "corp"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = run(&home, &shim, &["trust", "list"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("no CA certificates"), "{text}");

    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako#1100 (spec 04 §2a) — the registry-of-registries chase at the
// binary level: a catalog (packages: rows only) registered, a payload
// resolved through ONE bounded hop into the feedstock's registry.
// ---------------------------------------------------------------------

/// The feedstock document: one payload row for `name` whose universal
/// release ref is the mirror's image.
fn chase_feedstock_yaml(name: &str, image_url: &str) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {image_url}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{name}]\n    default: 1.0\n"
    )
}

/// The catalog document: `packages:` rows only, (name, registry ref)
/// pairs in document order.
fn chase_catalog_yaml(rows: &[(&str, &str)]) -> String {
    let mut yaml = "schema_version: 1\npackages:\n".to_string();
    for (name, registry) in rows {
        yaml.push_str(&format!(
            "  - name: {name}\n    kind: app\n    summary: the {name} feedstock\n    registry: {registry}\n"
        ));
    }
    yaml
}

/// The mirror pair: the hello image + the feedstock registry carrying
/// it. Answers the feedstock registry's file:// ref.
fn write_feedstock(mirror: &std::path::Path) -> String {
    fs::write(mirror.join("hello-1.0.tfs"), entry_image(b"hello-bytes")).unwrap();
    let image_url = tebako_http::file_url(&mirror.join("hello-1.0.tfs"));
    fs::write(
        mirror.join("feedstock-registry.yaml"),
        chase_feedstock_yaml("hello", &image_url),
    )
    .unwrap();
    tebako_http::file_url(&mirror.join("feedstock-registry.yaml"))
}

#[test]
fn the_chase_resolves_through_a_catalog() {
    let dir = scratch("chase");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    let feedstock_ref = write_feedstock(&mirror);
    fs::write(
        mirror.join("catalog-registry.yaml"),
        chase_catalog_yaml(&[("hello", &feedstock_ref)]),
    )
    .unwrap();
    let catalog_ref = tebako_http::file_url(&mirror.join("catalog-registry.yaml"));

    // add-registry probes the chase and reports it — the add succeeds on
    // the catalog document alone.
    let (code, text) = run(&home, &shim, &["add-registry", &catalog_ref]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("registered registry"), "{text}");
    assert!(
        text.contains("chase probe: 1 feedstock registries, 1 payload rows"),
        "{text}"
    );

    // the payload resolves through the chase — the catalog carries no
    // payload rows at all.
    let (code, text) = run(&home, &shim, &["install", "hello"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("installed hello 1.0"), "{text}");
    assert!(home.join("payloads/hello/1.0.tfs").is_file(), "{text}");
    assert!(shim_path(&home, "hello").exists(), "{text}");

    // every hop journaled: the chasing registry, the chased ref, the
    // payload name, the outcome.
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=registry-chase")
            && journal.contains(&format!("chased={feedstock_ref}"))
            && journal.contains("name=hello outcome=hit"),
        "{journal}"
    );

    // an overall miss is the same named miss, extended with the chased
    // registries by name.
    let (code, text) = run(&home, &shim, &["install", "bogus"]);
    assert_eq!(code, 65, "{text}");
    assert!(
        text.contains("no registered registry carries a payload named 'bogus'"),
        "{text}"
    );
    assert!(text.contains("chased from "), "{text}");
    assert!(text.contains(&feedstock_ref), "{text}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_chase_refuses_a_self_naming_row() {
    let dir = scratch("chasecycle");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    // the catalog's row names the catalog itself — the add parses (the
    // cycle is a LOOKUP-time malformation, not a document one) …
    let catalog_path = mirror.join("catalog-registry.yaml");
    let catalog_ref = tebako_http::file_url(&catalog_path);
    fs::write(
        &catalog_path,
        chase_catalog_yaml(&[("hello", &catalog_ref)]),
    )
    .unwrap();
    let (code, text) = run(&home, &shim, &["add-registry", &catalog_ref]);
    assert_eq!(code, 0, "{text}");

    // … and the lookup refuses by name: ChaseCycle, never a fetch loop.
    let (code, text) = run(&home, &shim, &["install", "hello"]);
    assert_eq!(code, 65, "{text}");
    assert!(text.contains("ChaseCycle"), "{text}");
    assert!(text.contains("naming itself"), "{text}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_chase_row_is_named_and_the_chase_proceeds() {
    let dir = scratch("chasebroken");
    let home = dir.join("home");
    let mirror = dir.join("mirror");
    fs::create_dir_all(&mirror).unwrap();
    let shim = dir.join("tebako-shim");
    fs::write(&shim, b"#!/bin/sh\n").unwrap();

    let feedstock_ref = write_feedstock(&mirror);
    let broken_ref = tebako_http::file_url(&mirror.join("no-such-registry.yaml"));
    fs::write(
        mirror.join("catalog-registry.yaml"),
        chase_catalog_yaml(&[("gone", &broken_ref), ("hello", &feedstock_ref)]),
    )
    .unwrap();
    let catalog_ref = tebako_http::file_url(&mirror.join("catalog-registry.yaml"));

    // the add succeeds on the catalog document; the probe names the
    // broken row as a warning, never a failure.
    let (code, text) = run(&home, &shim, &["add-registry", &catalog_ref]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("chase probe: 2 feedstock registries, 2 payload rows"),
        "{text}"
    );
    assert!(
        text.contains("warning: chase probe") && text.contains(&broken_ref),
        "{text}"
    );

    // the broken row never takes the good one down with it.
    let (code, text) = run(&home, &shim, &["install", "hello"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("installed hello 1.0"), "{text}");
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(journal.contains("outcome=failed"), "{journal}");
    assert!(journal.contains("outcome=hit"), "{journal}");

    // an overall miss lists the failed hop with its reason.
    let (code, text) = run(&home, &shim, &["install", "bogus"]);
    assert_eq!(code, 65, "{text}");
    assert!(text.contains("chase failed:"), "{text}");
    assert!(text.contains(&broken_ref), "{text}");

    let _ = fs::remove_dir_all(&dir);
}
