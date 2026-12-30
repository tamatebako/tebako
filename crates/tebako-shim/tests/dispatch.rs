//! Hand-off composition (spec 07 §2.3 + spec 06 ABI v1 argv shape) and
//! zero-runtime dispatch (spec 03 §2.2).

mod common;

use common::*;
use tebako_shim::dispatch;
use tebako_shim::runtime::RuntimeResolution;

fn seed_tool(
    home: &std::path::Path,
    tool: &str,
    entry_yaml: &str,
    version: &str,
) -> std::path::PathBuf {
    write_payload(
        home,
        tool,
        version,
        &app_manifest(tool, version, entry_yaml),
    )
}

fn pin_env(ctx: &mut tebako_shim::Ctx, tool: &str, version: &str) {
    let var = tebako_shim::resolve::version_env_var(tool);
    ctx.env.insert(var, version.to_string());
}

#[test]
fn runtime_entrypoint_composes_the_abi_v1_handoff() {
    let tmp = TempDir::new("handoff");
    let home = tmp.path().join("home");
    let image = seed_tool(
        &home,
        "metanorma",
        "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      args_default: [\"--safe\"]\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
        "1.2.3",
    );
    let exe = write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan =
        dispatch::dispatch("metanorma", &["compile".into(), "doc.xml".into()], &ctx).unwrap();

    assert_eq!(plan.program, exe);
    assert!(matches!(plan.runtime, RuntimeResolution::Ready(_)));
    // <runtime> --tebako-image <image>:0:/ --tebako-entry <path> <user args>
    // tebako#503: args_default does NOT ride the handoff — the runtime
    // side composes it (spec 29 §1 / spec 17 §1); the shim carrying it
    // doubled the composition on the wrapper path.
    let expected: Vec<String> = vec![
        exe.to_string_lossy().into_owned(),
        "--tebako-image".into(),
        format!("{}:0:/", image.display()),
        "--tebako-entry".into(),
        "/app/bin/metanorma".into(),
        "compile".into(),
        "doc.xml".into(),
    ];
    assert_eq!(plan.argv, expected);
    // image-era runtime → TEBAKO_RUNTIME_IMAGE (spec 06 §2)
    let env_image = plan
        .env
        .iter()
        .find(|(k, _)| k == "TEBAKO_RUNTIME_IMAGE")
        .map(|(_, v)| v.clone());
    assert!(env_image.is_some(), "TEBAKO_RUNTIME_IMAGE must be exported");
    assert!(env_image.unwrap().ends_with(".tfs"));
    // mount set: payload only
    assert_eq!(plan.mounts.len(), 1);
    assert_eq!(plan.mounts[0].mount, "/");
}

#[test]
fn zero_runtime_entrypoint_skips_runtime_resolution() {
    let tmp = TempDir::new("zero-runtime");
    let home = tmp.path().join("home");
    // NO runtimes dir, NO mirror, NO config: a native entrypoint must not
    // touch runtime resolution at all.
    let _image = seed_tool(
        &home,
        "inkview",
        "  entrypoints:\n    - name: inkview\n      path: /app/bin/inkview\n",
        "8.1.0",
    );
    // The install-time materialization: <version>.tree/<in-image path>
    // (dispatch never materializes — install is the explicit verb).
    let entry_host = home
        .join("payloads")
        .join("inkview")
        .join("8.1.0.tree")
        .join("app/bin/inkview");
    std::fs::create_dir_all(entry_host.parent().unwrap()).unwrap();
    std::fs::write(&entry_host, b"#!/bin/sh\n").unwrap();
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "inkview", "8.1.0");

    let plan = dispatch::dispatch("inkview", &["file.svg".into()], &ctx).unwrap();

    assert!(matches!(plan.runtime, RuntimeResolution::Zero));
    assert_eq!(plan.program, entry_host);
    let expected: Vec<String> = vec![entry_host.to_string_lossy().into_owned(), "file.svg".into()];
    assert_eq!(plan.argv, expected);
    // Zero-runtime: the child runs from the store tree (host paths) — no
    // mounts, no preload shim (the openjdk JVM boot-classpath failure,
    // dogfood-found 2026-08-12).
    assert!(
        !plan.env.iter().any(|(k, _)| k == "TEBAKO_TFS_MOUNTS"),
        "TEBAKO_TFS_MOUNTS must NOT be exported for zero-runtime"
    );
    assert_eq!(plan.mounts.len(), 1);
}

#[test]
fn zero_runtime_entrypoint_keeps_args_default_in_the_argv() {
    // tebako#503: a zero-runtime entry HAS no runtime side to compose
    // args_default — the shim owns them (the program's leading args).
    // For a runtime entry the shim appends nothing (the driver
    // composes, spec 29 §1).
    let tmp = TempDir::new("zero-runtime-defaults");
    let home = tmp.path().join("home");
    let _image = seed_tool(
        &home,
        "inkview",
        "  entrypoints:\n    - name: inkview\n      path: /app/bin/inkview\n      args_default: [\"--batch\"]\n",
        "8.1.0",
    );
    let entry_host = home
        .join("payloads")
        .join("inkview")
        .join("8.1.0.tree")
        .join("app/bin/inkview");
    std::fs::create_dir_all(entry_host.parent().unwrap()).unwrap();
    std::fs::write(&entry_host, b"#!/bin/sh\n").unwrap();
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "inkview", "8.1.0");

    let plan = dispatch::dispatch("inkview", &["file.svg".into()], &ctx).unwrap();

    assert!(matches!(plan.runtime, RuntimeResolution::Zero));
    let expected: Vec<String> = vec![
        entry_host.to_string_lossy().into_owned(),
        "--batch".into(),
        "file.svg".into(),
    ];
    assert_eq!(plan.argv, expected);
}

#[test]
fn zero_runtime_entrypoint_without_materialization_is_a_named_error() {
    let tmp = TempDir::new("zero-runtime-unmat");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "inkview",
        "  entrypoints:\n    - name: inkview\n      path: /app/bin/inkview\n",
        "8.1.0",
    );
    // NO 8.1.0.tree/ — install's materialization never ran.
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "inkview", "8.1.0");

    let err = dispatch::dispatch("inkview", &["file.svg".into()], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE, "{err:?}");
    assert!(err.message.contains("not materialized"), "{}", err.message);
    assert!(err.message.contains("tebako install"), "{}", err.message);
}

#[test]
fn declared_dependency_mounts_join_the_mount_set() {
    let tmp = TempDir::new("dep-mounts");
    let home = tmp.path().join("home");
    let image = write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
            "requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    mount: /__app__/share/iso-codes\n",
        ),
    );
    let dep_old = write_payload(
        &home,
        "iso-codes",
        "2024.1",
        &data_manifest("iso-codes", "2024.1"),
    );
    let dep_new = write_payload(
        &home,
        "iso-codes",
        "2025.2",
        &data_manifest("iso-codes", "2025.2"),
    );
    let _ = dep_old;
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    assert_eq!(plan.mounts.len(), 2);
    assert_eq!(plan.mounts[0].image, image);
    assert_eq!(plan.mounts[1].image, dep_new, "newest satisfying dep");
    assert_eq!(plan.mounts[1].mount, "/__app__/share/iso-codes");
    // both mounts ride the argv shape
    let images: Vec<&String> = plan
        .argv
        .iter()
        .filter(|a| a.as_str() == "--tebako-image")
        .collect();
    assert_eq!(images.len(), 2);
}

// ---------------------------------------------------------------------
// tebako#460 (spec 05 §4a) — the dep-mount locked-fetch goldens: an edge
// carrying a `registry:` alias resolves a cache MISS at dispatch time
// through the alias's book entry, by the locked digest (fail-closed).
// ---------------------------------------------------------------------

/// A file:// registry (book alias `priv`) carrying one data payload row
/// whose universal release ref is pinned at the written bytes; `pin`
/// overrides the computed digest (the mismatch arm).
fn seed_lock_registry(
    home: &std::path::Path,
    tmp: &std::path::Path,
    name: &str,
    version: &str,
    bytes: &[u8],
    pin: Option<String>,
) {
    let image = tmp.join(format!("{name}-{version}.tfs"));
    std::fs::write(&image, bytes).expect("registry payload bytes");
    let pin = pin.unwrap_or_else(|| sha256_hex(bytes));
    let registry = tmp.join("priv-registry.yaml");
    std::fs::write(
        &registry,
        format!(
            "schema_version: 1\npayloads:\n  - name: {name}\n    kind: data\n    versions:\n      - version: {version}\n        platforms: universal\n        release: {{ref: '{}?sha256={pin}'}}\n",
            tebako_http::file_url(&image)
        ),
    )
    .expect("registry yaml");
    write_config(
        home,
        &format!(
            "registries:\n  - ref: {}\n    name: priv\n",
            tebako_http::file_url(&registry)
        ),
    );
}

const LOCK_EDGE: &str =
    "requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    mount: /__app__/share/iso-codes\n    registry: priv\n";

fn seed_lock_tool(home: &std::path::Path) {
    write_payload(
        home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            LOCK_EDGE,
        ),
    );
    write_runtime(home, "4.0.6", "0.16.0", false);
}

#[test]
fn dep_lock_fetch_resolves_a_cache_miss_through_the_edge_alias() {
    let tmp = TempDir::new("dep-lock-fetch");
    let home = tmp.path().join("home");
    seed_lock_tool(&home);
    seed_lock_registry(
        &home,
        tmp.path(),
        "iso-codes",
        "2025.2",
        b"locked bytes\n",
        None,
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();

    let cached = home.join("payloads").join("iso-codes").join("2025.2.tfs");
    assert!(
        cached.is_file(),
        "the locked fetch seeded the payload cache"
    );
    assert_eq!(plan.mounts.len(), 2);
    assert_eq!(plan.mounts[1].image, cached);
    assert_eq!(plan.mounts[1].mount, "/__app__/share/iso-codes");
}

#[test]
fn dep_lock_fetch_pin_mismatch_is_a_trust_error_and_caches_nothing() {
    let tmp = TempDir::new("dep-lock-mismatch");
    let home = tmp.path().join("home");
    seed_lock_tool(&home);
    seed_lock_registry(
        &home,
        tmp.path(),
        "iso-codes",
        "2025.2",
        b"locked bytes\n",
        Some("f".repeat(64)),
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();

    assert_eq!(err.code, tebako_shim::EX_TEBAKO_SHA, "{}", err.message);
    assert!(err.message.contains("iso-codes"), "{}", err.message);
    let entry_dir = home.join("payloads").join("iso-codes");
    assert!(
        !entry_dir.join("2025.2.tfs").exists()
            && !entry_dir.join("2025.2.tfs.sha256").exists()
            && !entry_dir.join("2025.2.manifest.yaml").exists(),
        "a pin mismatch cached a payload entry"
    );
}

#[test]
fn dep_lock_fetch_offline_keeps_the_cache_only_refusal() {
    let tmp = TempDir::new("dep-lock-offline");
    let home = tmp.path().join("home");
    seed_lock_tool(&home);
    seed_lock_registry(
        &home,
        tmp.path(),
        "iso-codes",
        "2025.2",
        b"locked bytes\n",
        None,
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");
    ctx.env
        .insert("TEBAKO_OFFLINE".to_string(), "1".to_string());

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();

    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST, "{}", err.message);
    assert!(
        err.message.contains("no satisfying version is installed"),
        "{}",
        err.message
    );
    assert!(
        !home.join("payloads").join("iso-codes").exists(),
        "an offline run wrote into the store"
    );
}

#[test]
fn dep_lock_fetch_unknown_alias_is_the_named_error() {
    let tmp = TempDir::new("dep-lock-noalias");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    mount: /__app__/share/iso-codes\n    registry: nosuch\n",
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    write_config(&home, "registries: []\n");
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();

    assert!(
        err.message.contains("UnknownRegistryAlias"),
        "{}",
        err.message
    );
    assert!(err.message.contains("nosuch"), "{}", err.message);
}

#[test]
fn missing_dependency_is_a_named_error() {
    let tmp = TempDir::new("dep-missing");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n",
            "requires:\n  - kind: toolkit\n    name: gtk-layer\n    constraint: \">= 3.24\"\n    mount: /__layers__/gtk\n",
        ),
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");
    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("gtk-layer"), "{}", err.message);
}

/// A triplet on the spec 03 §3 axis that is NOT this host (the
/// platform-negative case's pick).
fn non_host_triplet() -> String {
    tpkg::Platform::ALL
        .iter()
        .find(|p| **p != tpkg::Platform::host())
        .unwrap()
        .as_triplet()
        .to_string()
}

#[test]
fn platform_skipped_data_edge_contributes_no_mount_and_no_error() {
    // spec 03 §2.3 (schema_minor 9): an edge whose triplets: list does
    // not cover this host is SKIPPED — no mount, no resolution, and no
    // missing-dependency error (nothing is installed for the dep; an
    // unskipped edge would fail by name). The skip is journaled.
    let tmp = TempDir::new("edge-skip-mount");
    let home = tmp.path().join("home");
    let skipped = non_host_triplet();
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
            &format!("requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    triplets: [{skipped}]\n    mount: /__app__/share/iso-codes\n"),
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    assert_eq!(plan.mounts.len(), 1, "the skipped edge mounts nothing");
    assert_eq!(plan.mounts[0].mount, "/");
    let journal = std::fs::read_to_string(home.join("journal.log")).expect("the skip journals");
    assert!(
        journal.contains("event=edge-platform-skip edge=data:iso-codes"),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("host={}", tpkg::Platform::host().as_triplet())),
        "{journal}"
    );
}

#[test]
fn covering_data_edge_mounts_as_before() {
    // A triplets: list that COVERS the host is not a skip — the dep
    // resolves exactly like an unconditioned edge.
    let tmp = TempDir::new("edge-cover-mount");
    let home = tmp.path().join("home");
    let host = tpkg::Platform::host().as_triplet();
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
            &format!("requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    triplets: [{host}]\n    mount: /__app__/share/iso-codes\n"),
        ),
    );
    let dep = write_payload(
        &home,
        "iso-codes",
        "2025.2",
        &data_manifest("iso-codes", "2025.2"),
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    assert_eq!(plan.mounts.len(), 2, "the covering edge mounts");
    assert_eq!(plan.mounts[1].image, dep);
    if let Ok(journal) = std::fs::read_to_string(home.join("journal.log")) {
        assert!(
            !journal.contains("event=edge-platform-skip"),
            "no skip is journaled for a covering edge: {journal}"
        );
    }
}

#[test]
fn platform_skipped_spawn_edge_exports_no_lock_row() {
    // spec 03 §2.3 + spec 30 §4: a skipped spawned-runtime edge
    // contributes NO TEBAKO_SPAWN_LOCK row and registers no exposed
    // names — note the java runtime is deliberately NOT in the store:
    // any resolution attempt on the edge would fail loudly.
    let tmp = TempDir::new("edge-skip-spawn");
    let home = tmp.path().join("home");
    let skipped = non_host_triplet();
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            &format!("requires:\n  - {{kind: runtime, engine: java, constraint: \">= 21\", expose: [java], triplets: [{skipped}]}}\n"),
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    assert!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK").is_none(),
        "the skipped spawn edge exports no lock row"
    );
    assert_eq!(plan.mounts.len(), 1, "spawn edges never co-mount");
}

#[test]
fn dispatching_a_platform_skipped_exposed_name_is_exit_69() {
    // spec 03 §2.3: the skipped edge's exposed name registers NO claim
    // on this host; dispatching it is the named "not available on this
    // platform" refusal (exit 69) naming the claiming payload — never
    // the generic no-provider error, never a silent fallback.
    let tmp = TempDir::new("edge-skip-expose");
    let home = tmp.path().join("home");
    let skipped = non_host_triplet();
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            &format!("requires:\n  - {{kind: executable, name: xml2rfc, constraint: \">= 3.34\", expose: [xml2rfc], triplets: [{skipped}]}}\n"),
        ),
    );
    let ctx = ctx(&home, tmp.path());

    let err = dispatch::dispatch("xml2rfc", &["--help".into()], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE, "{err:?}");
    assert!(
        err.message.contains("not available on this platform"),
        "{}",
        err.message
    );
    assert!(err.message.contains("metanorma"), "{}", err.message);
}

#[test]
fn covering_expose_edge_routes_as_before() {
    // The covering expose claim routes exactly like an unconditioned
    // one: the scan answers Exposed and the edge rides the resolution.
    let tmp = TempDir::new("edge-cover-expose");
    let home = tmp.path().join("home");
    let host = tpkg::Platform::host().as_triplet();
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            &format!("requires:\n  - {{kind: executable, name: xml2rfc, constraint: \">= 3.34\", expose: [xml2rfc], triplets: [{host}]}}\n"),
        ),
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "xml2rfc", "1.2.3");

    let res = tebako_shim::resolve::resolve("xml2rfc", &ctx).unwrap();
    let Some(tpkg::Requirement::Executable { expose, .. }) = &res.exposed else {
        panic!("the covering edge rides the resolution: {res:?}");
    };
    assert_eq!(expose, &["xml2rfc".to_string()]);
}

#[test]
fn which_mode_never_downloads() {
    let tmp = TempDir::new("which-no-download");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "metanorma",
        &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        "1.2.3",
    );
    write_config(
        &home,
        "runtimes:\n  ruby:\n    version: 4.0.6\n    tebako: 0.16.0\n",
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");
    let res = tebako_shim::resolve::resolve("metanorma", &ctx).unwrap();
    let err = dispatch::plan(&res, &[], &ctx, false, Vec::new()).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE);
    assert!(err.message.contains("would download"), "{}", err.message);
}

/// THE suite proof (spec 07 §2.0 multi-command suites): ONE installed
/// suite payload, TWO shim commands, EACH resolving its OWN runtime
/// requirement — two commands of one package run DIFFERENT runtime
/// versions simultaneously (both dispatch plans are composed and usable
/// at once; the runtime swap never touches the payload).
#[test]
fn suite_commands_run_different_runtime_versions_simultaneously() {
    let tmp = TempDir::new("suite-two-runtimes");
    let home = tmp.path().join("home");
    // one suite payload, two entrypoints with DIFFERENT runtime
    // requirements (the metanorma/mn2pdf shape, spec 03 §6)
    write_payload(
        &home,
        "metasuite",
        "2.0.0",
        &app_manifest(
            "metasuite",
            "2.0.0",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n    - name: mn2pdf\n      path: /app/bin/mn2pdf\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.4.0\"}\n",
        ),
    );
    // two cached runtimes, one per abi line
    let exe_33 = write_runtime(&home, "3.3.9", "0.16.0", false);
    let exe_34 = write_runtime(&home, "3.4.2", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "2.0.0");
    pin_env(&mut ctx, "mn2pdf", "2.0.0");

    // both dispatch plans coexist — the simultaneous case
    let plan_a = dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    let plan_b = dispatch::dispatch("mn2pdf", &[], &ctx).unwrap();

    // each resolved its OWN abi line's newest cached runtime
    assert_eq!(plan_a.program, exe_33);
    assert_eq!(plan_b.program, exe_34);
    assert_ne!(plan_a.program, plan_b.program);
    // …and each hands off its own entrypoint of the SAME payload image
    let image = home.join("payloads/metasuite/2.0.0.tfs");
    assert_eq!(plan_a.mounts[0].image, image);
    assert_eq!(plan_b.mounts[0].image, image);
    assert!(plan_a.argv.iter().any(|a| a == "/app/bin/metanorma"));
    assert!(plan_b.argv.iter().any(|a| a == "/app/bin/mn2pdf"));
}

// ---------------------------------------------------------------------
// Jail flags (spec 08 §2/§4 — the dispatcher's tightening surface)
// ---------------------------------------------------------------------

fn env_get<'a>(plan: &'a dispatch::ExecPlan, key: &str) -> Option<&'a str> {
    plan.env
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// An app manifest mirror whose `capabilities.host` declares the jail
/// request (spec 08 §4) in the unified payload-manifest shape.
fn jailed_manifest(tool: &str, version: &str, host_yaml: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {tool}\n  version: \"{version}\"\n  producer: {{tool: tebako-shim-tests, tool_version: \"1\"}}\n  created: \"2026-07-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: {}\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {tool}\n      path: /app/bin/{tool}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true, host: {host_yaml}}}\n",
        "a".repeat(64),
        "b".repeat(64),
    )
}

fn seed_jailed_tool(
    home: &std::path::Path,
    tool: &str,
    host_yaml: &str,
    version: &str,
) -> std::path::PathBuf {
    write_payload(
        home,
        tool,
        version,
        &jailed_manifest(tool, version, host_yaml),
    )
}

#[test]
fn jail_flags_split_from_payload_args() {
    let args: Vec<String> = [
        "--no-host",
        "--jail=deny",
        "--mount",
        "/a:/a:ro",
        "in.csv",
        "--verbose",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (flags, rest) = dispatch::parse_jail_flags(&args).unwrap();
    assert!(flags.no_host);
    assert_eq!(flags.jail.as_deref(), Some("deny"));
    assert_eq!(flags.mounts, vec!["/a:/a:ro".to_string()]);
    assert_eq!(rest, vec!["in.csv".to_string(), "--verbose".to_string()]);

    // `--` ends the scan; a payload arg literally named --jail survives.
    let args: Vec<String> = ["--no-host", "--", "--jail", "x"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (flags, rest) = dispatch::parse_jail_flags(&args).unwrap();
    assert!(flags.no_host);
    assert_eq!(rest, vec!["--jail".to_string(), "x".to_string()]);

    // Unknown flags are the payload's (a shim forwards argv).
    let args: Vec<String> = ["--verbose", "--no-host"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (flags, rest) = dispatch::parse_jail_flags(&args).unwrap();
    assert!(!flags.no_host);
    assert_eq!(rest.len(), 2);

    // A missing value is a named usage error.
    let args: Vec<String> = vec!["--jail".to_string()];
    let err = dispatch::parse_jail_flags(&args).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_USAGE);
}

#[test]
fn dispatch_no_jail_anywhere_exports_no_jail_env() {
    let tmp = TempDir::new("jail-none");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "metanorma",
        &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["doc.xml".into()], &ctx).unwrap();
    assert_eq!(env_get(&plan, "TEBAKO_JAIL"), None);
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_SOURCE"), None);
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_JOURNAL"), None);
}

#[test]
fn dispatch_manifest_request_alone_maps_to_tebako_jail() {
    let tmp = TempDir::new("jail-manifest");
    let home = tmp.path().join("home");
    seed_jailed_tool(
        &home,
        "metanorma",
        "{default: deny, argument_files: auto-allowed}",
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    // An existing payload arg becomes the argument-file grant.
    let input = tmp.path().join("doc.xml");
    std::fs::write(&input, b"<doc/>").unwrap();
    let plan = dispatch::dispatch(
        "metanorma",
        &["compile".into(), input.to_string_lossy().into_owned()],
        &ctx,
    )
    .unwrap();
    assert_eq!(
        env_get(&plan, "TEBAKO_JAIL"),
        Some(format!("deny;@{}", input.display()).as_str())
    );
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_SOURCE"), Some("manifest"));
    assert_eq!(
        env_get(&plan, "TEBAKO_JAIL_JOURNAL"),
        Some(home.join("journal.log").to_string_lossy().as_ref())
    );
    // The payload args pass through untouched.
    assert_eq!(
        plan.argv.last().unwrap(),
        &input.to_string_lossy().into_owned()
    );
}

#[test]
fn dispatch_user_tightening_intersects_never_loosens() {
    let tmp = TempDir::new("jail-precedence");
    let home = tmp.path().join("home");
    // The manifest requests /data ro under deny; --no-host caps it.
    seed_jailed_tool(
        &home,
        "metanorma",
        "{default: deny, mounts: [{host: /data, mount: /data, access: ro}]}",
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["--no-host".into()], &ctx).unwrap();
    assert_eq!(env_get(&plan, "TEBAKO_JAIL"), Some("deny"));
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_SOURCE"), Some("manifest+user"));
    // And --no-host survives as a dispatcher flag, never reaching argv.
    assert!(!plan.argv.iter().any(|a| a == "--no-host"));
}

#[test]
fn dispatch_user_flags_alone_apply_when_the_manifest_is_silent() {
    let tmp = TempDir::new("jail-user");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "metanorma",
        &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let spec = format!("--mount={}:/work:rw", work.display());
    let plan = dispatch::dispatch(
        "metanorma",
        &["--jail".into(), "deny".into(), spec, "compile".into()],
        &ctx,
    )
    .unwrap();
    assert_eq!(
        env_get(&plan, "TEBAKO_JAIL"),
        Some(format!("deny;{}:/work:rw", work.display()).as_str())
    );
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_SOURCE"), Some("user"));
    assert_eq!(plan.argv.last().unwrap(), "compile");
}

#[test]
fn dispatch_airgap_flag_and_env_export_the_network_deny_policy() {
    let tmp = TempDir::new("jail-airgap");
    let home = tmp.path().join("home");
    seed_jailed_tool(
        &home,
        "metanorma",
        "{default: deny, network: [example.com:443]}",
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx1 = ctx(&home, tmp.path());
    pin_env(&mut ctx1, "metanorma", "1.2.3");

    // --airgap strips the manifest's network request and exports the token.
    let plan = dispatch::dispatch("metanorma", &["--airgap".into()], &ctx1).unwrap();
    let jail = env_get(&plan, "TEBAKO_JAIL").unwrap();
    assert!(jail.split(';').any(|t| t == "airgap"), "{jail}");
    assert!(!jail.contains("net:"), "airgap strips net grants: {jail}");
    assert_eq!(env_get(&plan, "TEBAKO_AIRGAP"), Some("1"));
    assert!(!plan.argv.iter().any(|a| a == "--airgap"));

    // TEBAKO_AIRGAP=1 alone does the same.
    let mut ctx2 = ctx(&home, tmp.path());
    pin_env(&mut ctx2, "metanorma", "1.2.3");
    ctx2.env
        .insert("TEBAKO_AIRGAP".to_string(), "1".to_string());
    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx2).unwrap();
    let jail = env_get(&plan, "TEBAKO_JAIL").unwrap();
    assert!(jail.split(';').any(|t| t == "airgap"), "{jail}");
    assert_eq!(env_get(&plan, "TEBAKO_AIRGAP"), Some("1"));

    // A malformed TEBAKO_AIRGAP is a named usage error.
    let mut ctx3 = ctx(&home, tmp.path());
    pin_env(&mut ctx3, "metanorma", "1.2.3");
    ctx3.env
        .insert("TEBAKO_AIRGAP".to_string(), "maybe".to_string());
    let err = dispatch::dispatch("metanorma", &["compile".into()], &ctx3).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_USAGE, "{}", err.message);
    assert!(err.message.contains("TEBAKO_AIRGAP"), "{}", err.message);
}

#[test]
fn dispatch_malformed_jail_flag_is_a_usage_error() {
    let tmp = TempDir::new("jail-bad");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "metanorma",
        &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &["--jail".into(), "frob".into()], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_USAGE);
    assert!(err.message.contains("invalid jail spec"), "{}", err.message);
}

// ---------------------------------------------------------------------
// spec 30: spawned-runtime edges — the dispatch-time lock (§4) and the
// expose-name dispatch (§3)
// ---------------------------------------------------------------------

const SPAWN_EDGE: &str =
    "requires:\n  - {kind: runtime, engine: java, constraint: \">= 21\", expose: [java, keytool]}\n";

#[test]
fn runtime_edge_is_never_co_mounted_and_exports_the_spawn_lock() {
    // spec 30 §1/§4: the edge rides the manifest, resolves at dispatch,
    // and pins the driver's spawn-time pick via TEBAKO_SPAWN_LOCK — the
    // mount set stays the payload alone.
    let tmp = TempDir::new("spawn-lock");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            SPAWN_EDGE,
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine(&home, "java", "21.0.8", "0.3.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();

    // The edge is never a mount; the payload alone rides.
    assert_eq!(plan.mounts.len(), 1);
    assert_eq!(plan.mounts[0].mount, "/");
    // The lock pins engine=lang_version:tebako_version.
    assert_eq!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK"),
        Some("java=21.0.8:0.3.0")
    );
}

#[test]
fn exposed_name_dispatches_the_runtime_boot() {
    // spec 30 §3: invoking an EXPOSED name boots the depended runtime
    // directly — no payload mounts, the bare entry name resolves through
    // the runtime's own manifest child-side (spec 17 §1's bare-name rule).
    let tmp = TempDir::new("expose-dispatch");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            SPAWN_EDGE,
        ),
    );
    let java = write_runtime_engine(&home, "java", "21.0.8", "0.3.0", true);
    let mut ctx = ctx(&home, tmp.path());
    // The exposed name keys the version chain on the CONSUMER payload
    // (spec 07's argv0 model — TEBAKO_JAVA_VERSION pins metanorma here).
    pin_env(&mut ctx, "java", "1.2.3");

    let plan = dispatch::dispatch("java", &["-version".into()], &ctx).unwrap();

    assert_eq!(plan.program, java);
    let expected: Vec<String> = vec![
        java.to_string_lossy().into_owned(),
        "--tebako-entry".into(),
        "java".into(),
        "-version".into(),
    ];
    assert_eq!(plan.argv, expected);
    assert!(plan.mounts.is_empty(), "the consumer payload never mounts");
    let image = env_get(&plan, "TEBAKO_RUNTIME_IMAGE").expect("the env image rides");
    assert!(image.ends_with(".tfs"), "the env image: {image}");
    assert!(matches!(plan.runtime, RuntimeResolution::Ready(_)));
    assert!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK").is_none(),
        "the expose boot carries no lock — the child IS the runtime"
    );
}

#[test]
fn expose_ambiguity_is_a_named_error() {
    // spec 30 §3: two installed payloads exposing the same name is the
    // suite-ambiguity class — named, never a coin flip.
    let tmp = TempDir::new("expose-ambig");
    let home = tmp.path().join("home");
    for (name, version) in [("metanorma", "1.2.3"), ("mn2pdf", "2.0")] {
        write_payload(
            &home,
            name,
            version,
            &app_manifest_requires(
                name,
                version,
                &entrypoint_yaml(RUBY_ENTRY, name),
                SPAWN_EDGE,
            ),
        );
    }
    let ctx = ctx(&home, tmp.path());
    let err = dispatch::dispatch("java", &[], &ctx).unwrap_err();
    assert!(
        err.message.contains("exposed by more than one"),
        "{}",
        err.message
    );
}

#[test]
fn spawn_edge_implementation_mismatch_is_a_named_error() {
    // spec 28 §8 × spec 30 §1: the edge's implementation axis filters the
    // cache; a version-matching runtime of the WRONG implementation is
    // ineligible — and the error says so (never "version not satisfied").
    let tmp = TempDir::new("spawn-impl");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "requires:\n  - {kind: runtime, engine: java, implementation: corretto, constraint: \">= 21\", expose: [java]}\n",
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine_meta(&home, "java", "21.0.8", "0.3.0", None, Some("temurin"));
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let res = tebako_shim::resolve::resolve("metanorma", &ctx).unwrap();
    // allow_download=false (the `which` surface): no network in tests.
    let err = dispatch::plan(&res, &[], &ctx, false, Vec::new()).unwrap_err();
    assert!(
        err.message.contains("implementation mismatch"),
        "{}",
        err.message
    );
}

#[test]
fn spawn_edge_requires_the_env_image_pair() {
    // spec 30 §4: a cached runtime WITHOUT the verified image pair can
    // never serve a spawn — named error, never a silent skip.
    let tmp = TempDir::new("spawn-noimg");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            SPAWN_EDGE,
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine(&home, "java", "21.0.8", "0.3.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let res = tebako_shim::resolve::resolve("metanorma", &ctx).unwrap();
    let err = dispatch::plan(&res, &[], &ctx, false, Vec::new()).unwrap_err();
    assert!(
        err.message.contains("no verified env image"),
        "{}",
        err.message
    );
}

// ---------------------------------------------------------------------
// spec 32: spawned-payload edges — the co-mount axis, the dispatch-time
// payload lock rows (§5), and the expose-name provider dispatch (§2/§3)
// ---------------------------------------------------------------------

/// A python-needing app entrypoint block (the xml2rfc provider's shape).
const PYTHON_ENTRY: &str = "  entrypoints:\n    - name: TOOL\n      path: /app/bin/TOOL\n      runtime_requirement: {engine: python, constraint: \">= 3.10\"}\n";

/// The consumer's executable edge, provider-pinned (metanorma's xml2rfc).
const EXEC_EDGE: &str =
    "requires:\n  - {kind: executable, name: xml2rfc, payload: xml2rfc, constraint: \">= 3.34\", expose: [xml2rfc], critical: true}\n";

/// The unpinned form (capability resolution answers the provider).
const EXEC_EDGE_UNPINNED: &str =
    "requires:\n  - {kind: executable, name: xml2rfc, constraint: \">= 3.34\", expose: [xml2rfc]}\n";

fn seed_xml2rfc_provider(home: &std::path::Path, name: &str, requires: &str) -> std::path::PathBuf {
    write_payload(
        home,
        name,
        "3.34.0",
        &app_manifest_requires(
            name,
            "3.34.0",
            &entrypoint_yaml(PYTHON_ENTRY, "xml2rfc"),
            requires,
        ),
    )
}

#[test]
fn executable_edge_co_mounts_on_the_mount_axis() {
    // spec 32 §1: mount and expose are ORTHOGONAL — a mount-only
    // executable edge co-mounts the provider image at the
    // consumer-declared path and exports NO spawn-lock row.
    let tmp = TempDir::new("exec-mount");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "requires:\n  - {kind: executable, name: dot, payload: graphviz, constraint: \">= 2.40\", mount: /opt/graphviz}\n",
        ),
    );
    let provider = write_payload(
        &home,
        "graphviz",
        "2.40.1",
        &app_manifest("graphviz", "2.40.1", &entrypoint_yaml(NATIVE_ENTRY, "dot")),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();

    assert_eq!(plan.mounts.len(), 2);
    assert_eq!(plan.mounts[1].image, provider);
    assert_eq!(plan.mounts[1].mount, "/opt/graphviz");
    assert!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK").is_none(),
        "a mount-only edge opens no spawn surface"
    );
}

#[test]
fn executable_edge_exports_the_payload_lock_row() {
    // spec 32 §5: the expose-carrying executable edge pins the provider
    // payload AND the provider's resolved runtime pair as the
    // `<payload>@<version>=<engine>=<lv>:<tebako>` row.
    let tmp = TempDir::new("exec-lock");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE,
        ),
    );
    seed_xml2rfc_provider(&home, "xml2rfc", "");
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine(&home, "python", "3.13.15", "2.1.10", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();

    // The edge is never a mount on its expose axis; the payload alone rides.
    assert_eq!(plan.mounts.len(), 1);
    assert_eq!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK"),
        Some("xml2rfc@3.34.0=python=3.13.15:2.1.10")
    );
}

#[test]
fn executable_edge_lock_composes_transitively() {
    // spec 32 §2: the provider's OWN spawn edges join the parent's lock
    // (the spawned child has no loader — the transitive pins compose at
    // dispatch).
    let tmp = TempDir::new("exec-lock-deep");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE,
        ),
    );
    // The provider itself spawns a java runtime.
    seed_xml2rfc_provider(&home, "xml2rfc", SPAWN_EDGE);
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine(&home, "python", "3.13.15", "2.1.10", true);
    write_runtime_engine(&home, "java", "21.0.8", "0.3.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();

    assert_eq!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK"),
        Some("xml2rfc@3.34.0=python=3.13.15:2.1.10;java=21.0.8:0.3.0")
    );
}

#[test]
fn exposed_executable_dispatches_the_provider_boot() {
    // spec 32 §2/§3: invoking an EXPOSED name composes the provider
    // payload's own managed dispatch as the child — the provider image
    // co-mounts at /, the entry resolves against the provider's
    // entrypoints, and the version chain keys on the CONSUMER (spec 07's
    // argv0 model). The consumer payload is never mounted in the child.
    //
    // White-box note: once the provider is INSTALLED, spec 07 §2.0's
    // own-claim precedence (a payload declaring the entrypoint beats an
    // exposer) routes the shim to the provider's own record — the
    // composition below is identical in shape either way (spec 32 §2).
    // The Exposed arm answers when no installed payload declares the
    // entrypoint; plan() is exercised directly with the edge resolve()
    // would have captured.
    let tmp = TempDir::new("exec-expose");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE_UNPINNED,
        ),
    );
    let provider_image = seed_xml2rfc_provider(&home, "xml2rfc-py", "");
    let python = write_runtime_engine(&home, "python", "3.13.15", "2.1.10", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let mut res = tebako_shim::resolve::resolve("metanorma", &ctx).unwrap();
    res.exposed = res
        .manifest
        .requires()
        .iter()
        .find(|r| matches!(r, tpkg::Requirement::Executable { .. }))
        .cloned();
    res.tool = "xml2rfc".to_string();
    res.entrypoint_name = "xml2rfc".to_string();

    let plan = dispatch::plan(&res, &["--help".into()], &ctx, false, Vec::new()).unwrap();

    assert_eq!(plan.program, python);
    let expected: Vec<String> = vec![
        python.to_string_lossy().into_owned(),
        "--tebako-image".into(),
        format!("{}:0:/", provider_image.display()),
        "--tebako-entry".into(),
        "xml2rfc".into(),
        "--help".into(),
    ];
    assert_eq!(plan.argv, expected);
    assert_eq!(plan.mounts.len(), 1);
    assert_eq!(plan.mounts[0].image, provider_image);
    let image = env_get(&plan, "TEBAKO_RUNTIME_IMAGE").expect("the env image rides");
    assert!(image.ends_with(".tfs"), "the env image: {image}");
    assert!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK").is_none(),
        "a provider without spawn edges exports no child lock"
    );
}

#[test]
fn exposed_executable_child_lock_carries_the_providers_own_edges() {
    // spec 32 §2 (locked): the child env SETS a fresh TEBAKO_SPAWN_LOCK
    // carrying the provider's own resolved pins — the parent's lock is
    // never inherited. (White-box on the Exposed arm — see the provider
    // boot test's note.)
    let tmp = TempDir::new("exec-expose-lock");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE_UNPINNED,
        ),
    );
    seed_xml2rfc_provider(&home, "xml2rfc-py", SPAWN_EDGE);
    write_runtime_engine(&home, "python", "3.13.15", "2.1.10", true);
    write_runtime_engine(&home, "java", "21.0.8", "0.3.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let mut res = tebako_shim::resolve::resolve("metanorma", &ctx).unwrap();
    res.exposed = res
        .manifest
        .requires()
        .iter()
        .find(|r| matches!(r, tpkg::Requirement::Executable { .. }))
        .cloned();
    res.tool = "xml2rfc".to_string();
    res.entrypoint_name = "xml2rfc".to_string();

    let plan = dispatch::plan(&res, &["--help".into()], &ctx, false, Vec::new()).unwrap();

    assert_eq!(
        env_get(&plan, "TEBAKO_SPAWN_LOCK"),
        Some("java=21.0.8:0.3.0"),
        "the child's fresh lock carries the provider's own pins"
    );
}

#[test]
fn executable_edge_missing_provider_is_dependency_not_found() {
    // spec 32 §5/§7: dispatch is cache-only for provider payloads — a
    // provider nobody installed is the named DependencyNotFound pointing
    // at the install verb, never a download and never a host fallback.
    let tmp = TempDir::new("exec-missing");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE_UNPINNED,
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap_err();
    assert!(
        err.message.contains("DependencyNotFound"),
        "{}",
        err.message
    );
    assert!(err.message.contains("tebako install"), "{}", err.message);
}

#[test]
fn executable_edge_ambiguous_provider_is_a_named_error() {
    // spec 03 §8 × spec 32 §1: two installed payloads providing the
    // capability is AmbiguousProvider — pin with `payload:`.
    let tmp = TempDir::new("exec-ambig");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE_UNPINNED,
        ),
    );
    seed_xml2rfc_provider(&home, "xml2rfc-py", "");
    seed_xml2rfc_provider(&home, "xml2rfc-alt", "");
    write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap_err();
    assert!(err.message.contains("AmbiguousProvider"), "{}", err.message);
    assert!(err.message.contains("payload:"), "{}", err.message);
}

#[test]
fn executable_edge_runtime_less_match_is_a_named_error() {
    // spec 32 §0/§1: an exposed name matching a runtime-less entry (a
    // native entrypoint) is a named resolution error — never an
    // exec-tier fallback.
    let tmp = TempDir::new("exec-native");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE,
        ),
    );
    // The provider's entrypoint carries NO runtime_requirement.
    write_payload(
        &home,
        "xml2rfc",
        "3.34.0",
        &app_manifest(
            "xml2rfc",
            "3.34.0",
            &entrypoint_yaml(NATIVE_ENTRY, "xml2rfc"),
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap_err();
    assert!(
        err.message.contains("no runtime_requirement"),
        "{}",
        err.message
    );
}

#[test]
fn executable_edge_cycle_is_a_named_error() {
    // spec 32 §2: a cycle through spawn edges is the resolver's named
    // cycle error, never a recursion trap.
    let tmp = TempDir::new("exec-cycle");
    let home = tmp.path().join("home");
    // metanorma exposes xml2rfc (unpinned) …
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            EXEC_EDGE_UNPINNED,
        ),
    );
    // … and the provider exposes metanorma back.
    write_payload(
        &home,
        "xml2rfc-py",
        "3.34.0",
        &app_manifest_requires(
            "xml2rfc-py",
            "3.34.0",
            &entrypoint_yaml(PYTHON_ENTRY, "xml2rfc"),
            "requires:\n  - {kind: executable, name: metanorma, constraint: \">= 1\", expose: [metanorma]}\n",
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    write_runtime_engine(&home, "python", "3.13.15", "2.1.10", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap_err();
    assert!(err.message.contains("cycle"), "{}", err.message);
}

#[test]
fn user_tightening_exports_the_hereditary_ceiling() {
    // spec 32 §4 (locked): operator tightening is HEREDITARY — the
    // parent's user directives ride TEBAKO_JAIL_TIGHTENING so every
    // spawned child re-applies them as the ceiling.
    let tmp = TempDir::new("jail-ceiling");
    let home = tmp.path().join("home");
    seed_tool(
        &home,
        "metanorma",
        &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        "1.2.3",
    );
    write_runtime(&home, "4.0.6", "0.16.0", false);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["--no-host".into()], &ctx).unwrap();
    assert_eq!(
        env_get(&plan, "TEBAKO_JAIL_TIGHTENING"),
        Some("deny"),
        "the tightening rides for spawned children"
    );
    // No flags: no ceiling channel at all.
    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();
    assert_eq!(env_get(&plan, "TEBAKO_JAIL_TIGHTENING"), None);
}

// ---------------------------------------------------------------------
// spec 33: runtime-on-runtime composition (the managed-mode handoff)
// ---------------------------------------------------------------------

/// The truffleruby shape (spec 33 §7): a ruby-engine DEPENDING runtime
/// whose release-index shard mirrors the on_runtime block — the owner
/// edge java:graalvm >= 24, the mount, the owner_contract constraint.
const TR_ON_RUNTIME_SHARD: &str = ", \"on_runtime\": {\"engine\": \"java\", \"implementation\": \"graalvm\", \"constraint\": \">= 24\", \"mount\": \"/__runners__/truffleruby\", \"owner_contract\": \">= 2\"}";

fn tr_entry(tool: &str) -> String {
    format!("  entrypoints:\n    - name: {tool}\n      path: /app/bin/{tool}\n      runtime_requirement: {{engine: ruby, constraint: \">= 34\"}}\n")
}

#[test]
fn on_runtime_dispatch_composes_the_owner_handoff() {
    let tmp = TempDir::new("on-runtime-handoff");
    let home = tmp.path().join("home");
    let image = seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    let dep_exe =
        write_runtime_engine_shard(&home, "ruby", "34.0.1", "2.4.0", true, TR_ON_RUNTIME_SHARD);
    let dep_image = dep_exe
        .parent()
        .unwrap()
        .join(format!("tebako-runtime-2.4.0-34.0.1-{}.tfs", platform()));
    let owner_exe = write_runtime_engine_shard(
        &home,
        "java",
        "25.0.4.1",
        "2.5.0",
        true,
        ", \"contract_version\": 2, \"implementation\": \"graalvm\"",
    );
    let owner_image = owner_exe
        .parent()
        .unwrap()
        .join(format!("tebako-runtime-2.5.0-25.0.4.1-{}.tfs", platform()));
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan =
        dispatch::dispatch("metanorma", &["compile".into(), "doc.xml".into()], &ctx).unwrap();

    // The OWNER's exe is the program; the depending runtime's exe never
    // runs — its env image co-mounts at the declared point, the first
    // triple (spec 33 §7's discovery order), ahead of the payload stack.
    assert_eq!(plan.program, owner_exe);
    let expected: Vec<String> = vec![
        owner_exe.to_string_lossy().into_owned(),
        "--tebako-image".into(),
        format!("{}:0:/__runners__/truffleruby", dep_image.display()),
        "--tebako-image".into(),
        format!("{}:0:/", image.display()),
        "--tebako-entry".into(),
        "/app/bin/metanorma".into(),
        "compile".into(),
        "doc.xml".into(),
    ];
    assert_eq!(plan.argv, expected);
    // The OWNER's env image rides TEBAKO_RUNTIME_IMAGE (never the dep's).
    assert_eq!(
        env_get(&plan, "TEBAKO_RUNTIME_IMAGE").map(String::from),
        Some(owner_image.to_string_lossy().into_owned())
    );
    // The plan's mount set is the full composition: dep image at its
    // declared mount, then the payload at /.
    assert_eq!(plan.mounts.len(), 2);
    assert_eq!(plan.mounts[0].mount, "/__runners__/truffleruby");
    assert_eq!(plan.mounts[0].image, dep_image);
    assert_eq!(plan.mounts[1].mount, "/");
    match plan.runtime {
        RuntimeResolution::Ready(rt) => assert_eq!(rt.engine, "java"),
        _ => panic!("the owner runtime is the plan's resolution"),
    }
}

#[test]
fn on_runtime_owner_contract_mismatch_fails_closed_75() {
    for (owner_extra, want_named) in [
        (
            ", \"contract_version\": 1, \"implementation\": \"graalvm\"",
            "contract_version 1",
        ),
        (", \"implementation\": \"graalvm\"", "no contract_version"),
    ] {
        let tmp = TempDir::new("on-runtime-contract");
        let home = tmp.path().join("home");
        seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
        write_runtime_engine_shard(&home, "ruby", "34.0.1", "2.4.0", true, TR_ON_RUNTIME_SHARD);
        // The owner sits on the 2.5.0 line so the LINE gate passes and
        // the CONTRACT gate is the one that fires.
        write_runtime_engine_shard(&home, "java", "25.0.4.1", "2.5.0", true, owner_extra);
        let mut ctx = ctx(&home, tmp.path());
        pin_env(&mut ctx, "metanorma", "1.2.3");

        let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
        assert_eq!(err.code, tebako_shim::EX_TEBAKO_CONTRACT, "{err:?}");
        assert!(err.message.contains(">= 2"), "{}", err.message);
        assert!(err.message.contains(want_named), "{}", err.message);
    }
}

#[test]
fn on_runtime_owner_line_predating_2_5_fails_closed_75() {
    // spec 33 §4's first gate: the owner's launcher line predates tebako
    // 2.5.0 — the first line implementing spec 33's entry rule — so the
    // composition would mis-join the entry onto the depending runtime's
    // env image. Fail closed naming the owner AND its line, even when
    // the declared contract would satisfy.
    let tmp = TempDir::new("on-runtime-old-line");
    let home = tmp.path().join("home");
    seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    write_runtime_engine_shard(&home, "ruby", "34.0.1", "2.4.0", true, TR_ON_RUNTIME_SHARD);
    write_runtime_engine_shard(
        &home,
        "java",
        "25.0.4.1",
        "2.4.1",
        true,
        ", \"contract_version\": 2, \"implementation\": \"graalvm\"",
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_CONTRACT, "{err:?}");
    assert!(err.message.contains("java"), "{}", err.message);
    assert!(err.message.contains("25.0.4.1"), "{}", err.message);
    assert!(err.message.contains("2.4.1"), "{}", err.message);
    assert!(err.message.contains("2.5.0"), "{}", err.message);
    assert!(
        err.message.contains("runtime-composition entry rule"),
        "{}",
        err.message
    );
}

#[test]
fn a_plain_dispatch_on_a_pre_2_5_line_runtime_is_unaffected() {
    // The line gate is the composition OWNER's gate: a payload riding
    // its own pre-2.5-line runtime (no on_runtime composition anywhere)
    // dispatches exactly as before.
    let tmp = TempDir::new("plain-pre-2-5");
    let home = tmp.path().join("home");
    let image = seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    let exe = write_runtime(&home, "34.0.1", "2.4.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &["compile".into()], &ctx).unwrap();
    assert_eq!(plan.program, exe);
    assert_eq!(plan.mounts.len(), 1);
    assert_eq!(plan.mounts[0].mount, "/");
    assert_eq!(plan.mounts[0].image, image);
}

#[test]
fn on_runtime_owner_unresolvable_is_the_named_69() {
    let tmp = TempDir::new("on-runtime-offline");
    let home = tmp.path().join("home");
    seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    write_runtime_engine_shard(&home, "ruby", "34.0.1", "2.4.0", true, TR_ON_RUNTIME_SHARD);
    // NO java runtime cached; TEBAKO_OFFLINE refuses the download.
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");
    ctx.env
        .insert("TEBAKO_OFFLINE".to_string(), "1".to_string());

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE, "{err:?}");
    assert!(err.message.contains("java"), "{}", err.message);
}

#[test]
fn on_runtime_dep_without_image_is_a_named_error() {
    let tmp = TempDir::new("on-runtime-no-image");
    let home = tmp.path().join("home");
    seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    // The shard says on_runtime but the dep's env image pair never
    // installed — the composition needs the image (it is what mounts).
    write_runtime_engine_shard(&home, "ruby", "34.0.1", "2.4.0", false, TR_ON_RUNTIME_SHARD);
    write_runtime_engine_shard(
        &home,
        "java",
        "25.0.4.1",
        "2.5.0",
        true,
        ", \"contract_version\": 2, \"implementation\": \"graalvm\"",
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE, "{err:?}");
    assert!(
        err.message.contains("no verified env image"),
        "{}",
        err.message
    );
}

#[test]
fn on_runtime_malformed_shard_is_a_manifest_error() {
    let tmp = TempDir::new("on-runtime-bad-shard");
    let home = tmp.path().join("home");
    seed_tool(&home, "metanorma", &tr_entry("metanorma"), "1.2.3");
    write_runtime_engine_shard(
        &home,
        "ruby",
        "34.0.1",
        "2.4.0",
        true,
        ", \"on_runtime\": \"garbage\"",
    );
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST, "{err:?}");
    assert!(err.message.contains("on_runtime"), "{}", err.message);
}

// ---------------------------------------------------------------------
// Arc-06 item 4 (spec 37 §3/§4 + spec 38 §11) — the cross-registry
// composition e2e: one dispatch composes a payload fetched through
// registry A (a `file:` channel) with a runtime fetched through registry
// B (an OCI-hosted index under a `channel: oci` book entry, the runtime
// bundle riding the row's per-triplet `oci:` mirror). The journal names
// each registry's ref — provenance, never a merged blur.
// ---------------------------------------------------------------------

/// Registry A (the `file:` channel): one data-payload row whose universal
/// release ref carries the digest pin (the dep-lock grammar, tebako#460).
/// Returns the registry's `file:` ref.
fn seed_alpha_registry(tmp: &std::path::Path, bytes: &[u8]) -> (String, std::path::PathBuf) {
    let image = tmp.join("iso-codes-2025.2.tfs");
    std::fs::write(&image, bytes).expect("registry payload bytes");
    let pin = sha256_hex(bytes);
    let registry = tmp.join("alpha-registry.yaml");
    std::fs::write(
        &registry,
        format!(
            "schema_version: 1\npayloads:\n  - name: iso-codes\n    kind: data\n    versions:\n      - version: 2025.2\n        platforms: universal\n        release: {{ref: '{}?sha256={pin}'}}\n",
            tebako_http::file_url(&image)
        ),
    )
    .expect("registry yaml");
    (tebako_http::file_url(&registry), image)
}

/// The two-entry book: A (`alpha`, file-served) + B (`beta`, an OCI-hosted
/// index under `channel: oci`).
fn seed_two_channel_config(home: &std::path::Path, alpha_ref: &str, beta_ref: &str) {
    write_config(
        home,
        &format!(
            "registries:\n  - ref: {alpha_ref}\n    name: alpha\n  - ref: {beta_ref}\n    name: beta\n    channel: oci\n"
        ),
    );
}

/// The root payload: a `publisher` app whose entry rides a java/temurin
/// runtime (registry B's rows) and whose data dep rides registry A.
fn seed_publisher(home: &std::path::Path) {
    write_payload(
        home,
        "publisher",
        "1.2.3",
        &app_manifest_requires(
            "publisher",
            "1.2.3",
            "  entrypoints:\n    - name: publisher\n      path: /app/bin/publisher\n      runtime_requirement: {engine: java, implementation: temurin, constraint: \">= 21\"}\n",
            "requires:\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    mount: /__app__/share/iso-codes\n    registry: alpha\n",
        ),
    );
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn cross_registry_dispatch_composes_a_file_channel_payload_and_an_oci_channel_runtime() {
    isolate_docker_config();
    let tmp = TempDir::new("cross-registry-compose");
    let home = tmp.path().join("home");

    // Registry B: the OCI endpoint serves the runtime bundle AND the
    // registry index (one mock distribution endpoint, both classes).
    let mock = OciDist::new();
    let publish = serve_oci_runtime(
        &mock,
        "reg.example",
        "runtimes/openjdk",
        "java",
        "temurin",
        "21.0.12",
        "2.5.0",
    );
    let beta_yaml = channel_oci_registry_yaml(
        "reg.example",
        "runtimes/openjdk",
        "java",
        "temurin",
        "21.0.12",
        "2.5.0",
        &publish,
    );
    let beta_ref = serve_oci_registry_index(&mock, "reg.example", "ns/tpkg-registry", &beta_yaml);

    // Registry A: the file: channel carrying the dep payload's row.
    let alpha_bytes = b"the alpha-channel iso-codes bytes\n";
    let (alpha_ref, _) = seed_alpha_registry(tmp.path(), alpha_bytes);

    seed_two_channel_config(&home, &alpha_ref, &beta_ref);
    seed_publisher(&home);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "publisher", "1.2.3");

    // Prime B's index through the mock: the registry YAML itself rides
    // the OCI verbs (spec 38 §4), cached fresh so the resolution walk's
    // own read never touches the network.
    let fetcher = tebako_resolve::Fetcher::with_transport(mock.clone());
    tebako_shim::regcache::registry_for_with(&home, &beta_ref, &fetcher, false, now_unix())
        .expect("B's index primes through the mock");
    assert!(mock.requested("/v2/ns/tpkg-registry/manifests/latest"));

    // The runtime fetches from B over the OCI channel.
    let rt = tebako_shim::runtime::resolve_runtime_edge_with(
        &mock,
        "java",
        Some("temurin"),
        &tpkg::Constraint::new(">= 21").unwrap(),
        None,
        None,
        true,
        &ctx,
    )
    .expect("the runtime resolves from B's OCI channel");
    assert_eq!(rt.lang_version, "21.0.12");
    assert_eq!(
        std::fs::read(&rt.exe).unwrap(),
        publish.exe,
        "the cached exe is B channel's bytes"
    );

    // ONE dispatch: the payload's dep fetches from A (file:), the runtime
    // serves from the B-channel cache entry.
    let plan = dispatch::dispatch("publisher", &["report.xml".into()], &ctx).unwrap();

    assert_eq!(plan.program, rt.exe);
    let dep_image = home.join("payloads").join("iso-codes").join("2025.2.tfs");
    assert_eq!(
        std::fs::read(&dep_image).unwrap(),
        alpha_bytes,
        "the mounted dep is A channel's bytes"
    );
    assert_eq!(plan.mounts.len(), 2);
    assert_eq!(plan.mounts[1].image, dep_image);
    assert_eq!(plan.mounts[1].mount, "/__app__/share/iso-codes");

    // The provenance: each source named, never a merged blur — B's
    // registry ref + OCI artifact base on the runtime side, A's registry
    // ref + artifact origin on the payload side.
    let journal = std::fs::read_to_string(home.join("journal.log")).expect("the journal");
    assert!(
        journal.contains(&format!(
            "event=runtime-source-registry engine=java registry={beta_ref} entry=tebako-runtime-temurin version=21.0.12"
        )),
        "{journal}"
    );
    assert!(
        journal.contains("event=unsigned-runtime-fetch"),
        "{journal}"
    );
    assert!(
        journal.contains("base=tfs+oci://reg.example/runtimes/openjdk"),
        "{journal}"
    );
    assert!(
        journal.contains("event=payload-installed name=iso-codes version=2025.2"),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("registry={alpha_ref}")),
        "{journal}"
    );
    // The wire: the bundle's tag resolve + digest re-resolve + the blob.
    assert!(mock.requested(&format!("/manifests/{}", publish.stem)));
    assert!(mock.requested(&format!("/blobs/sha256:{}", publish.bundle_hex)));
}

#[test]
fn cross_registry_a_broken_oci_runtime_channel_names_its_ref_and_tears_nothing() {
    isolate_docker_config();
    let tmp = TempDir::new("cross-registry-broken");
    let home = tmp.path().join("home");

    let mock = OciDist::new();
    let publish = serve_oci_runtime(
        &mock,
        "reg.example",
        "runtimes/openjdk",
        "java",
        "temurin",
        "21.0.12",
        "2.5.0",
    );
    // The broken arm: the pair's BLOB 404s mid-fetch.
    mock.drop_answer(&format!(
        "https://reg.example/v2/runtimes/openjdk/blobs/sha256:{}",
        publish.bundle_hex
    ));
    let beta_yaml = channel_oci_registry_yaml(
        "reg.example",
        "runtimes/openjdk",
        "java",
        "temurin",
        "21.0.12",
        "2.5.0",
        &publish,
    );
    let beta_ref = serve_oci_registry_index(&mock, "reg.example", "ns/tpkg-registry", &beta_yaml);

    let alpha_bytes = b"the alpha-channel iso-codes bytes\n";
    let (alpha_ref, _) = seed_alpha_registry(tmp.path(), alpha_bytes);
    seed_two_channel_config(&home, &alpha_ref, &beta_ref);
    let ctx = ctx(&home, tmp.path());

    // A's side lands FIRST (the dispatch's dep fetch, by its locked
    // digest): cached, provenance journaled.
    let image = tebako_shim::runtime::fetch_payload_by_lock(
        "iso-codes",
        &tebako_shim::versions::from_validated(&tpkg::Constraint::new(">= 2024.1").unwrap()),
        "alpha",
        &ctx,
    )
    .expect("A's locked fetch resolves")
    .expect("a satisfying row answers");
    assert_eq!(std::fs::read(&image).unwrap(), alpha_bytes);

    // B's index primes; the bundle card resolves (manifests serve)...
    let fetcher = tebako_resolve::Fetcher::with_transport(mock.clone());
    tebako_shim::regcache::registry_for_with(&home, &beta_ref, &fetcher, false, now_unix())
        .expect("B's index primes through the mock");

    // ...then the pair blob 404s: the named error names B's ref.
    let err = tebako_shim::runtime::resolve_runtime_edge_with(
        &mock,
        "java",
        Some("temurin"),
        &tpkg::Constraint::new(">= 21").unwrap(),
        None,
        None,
        true,
        &ctx,
    )
    .expect_err("the 404ing pair blob refuses by name");
    assert!(
        err.message.contains("reg.example"),
        "the error names B's host: {err:?}"
    );
    assert!(
        err.message.contains("runtimes/openjdk"),
        "the error names B's repo: {err:?}"
    );

    // Never a torn install: no runtime entry landed, A's payload stays
    // cached byte-identical with its trust anchor.
    let runtimes = home.join("runtimes");
    let landed: Vec<_> = std::fs::read_dir(&runtimes)
        .map(|rd| rd.filter_map(|e| e.ok()).collect())
        .unwrap_or_default();
    assert!(
        landed.is_empty(),
        "a partial runtime install is invisible: {landed:?}"
    );
    let entry = home.join("payloads").join("iso-codes");
    assert_eq!(
        std::fs::read(entry.join("2025.2.tfs")).unwrap(),
        alpha_bytes
    );
    assert!(entry.join("2025.2.tfs.sha256").is_file());
    let journal = std::fs::read_to_string(home.join("journal.log")).expect("the journal");
    assert!(
        journal.contains("event=payload-installed name=iso-codes version=2025.2"),
        "{journal}"
    );
    assert!(
        !journal.contains("event=runtime-fetch-verified"),
        "{journal}"
    );
}

// ---------------------------------------------------------------------
// capability-driven JIT policy (spec 13 §2a / spec 17 §2.2a)
// ---------------------------------------------------------------------

/// Overwrite a cached runtime entry's release-index mirror with a single
/// entry for its exe carrying `extra` (lead with `, ` when non-empty).
fn set_entry_extra(exe: &std::path::Path, extra: &str) {
    let dir = exe.parent().expect("runtime entry dir");
    let name = exe.file_name().expect("exe name").to_string_lossy();
    std::fs::write(
        dir.join("manifest.json"),
        format!("[{{\"filename\": \"{name}\"{extra}}}]\n"),
    )
    .expect("manifest.json");
}

fn plan_env(plan: &tebako_shim::dispatch::ExecPlan) -> std::collections::BTreeMap<String, String> {
    plan.env.iter().cloned().collect()
}

fn jit_seed(home: &std::path::Path, tool: &str, version: &str) -> std::path::PathBuf {
    seed_tool(
        home,
        tool,
        "  entrypoints:\n    - name: metronome\n      path: /app/bin/metronome\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
        version,
    )
}

#[test]
fn a_declared_jit_capability_drives_the_handoff_and_explicit_env_wins() {
    let tmp = TempDir::new("cap-jit");
    let home = tmp.path().join("home");
    let _image = jit_seed(&home, "metronome", "1.0.0");
    // A 3.3 line declaring zjit: the capability is the authority, so ZJIT
    // applies even though the version heuristic would pick YJIT.
    let exe = write_runtime(&home, "3.3.14", "0.16.0", true);
    set_entry_extra(&exe, ", \"capabilities\": [\"zjit\"]");
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metronome", "1.0.0");

    let plan = dispatch::dispatch("metronome", &[], &ctx).unwrap();
    let env = plan_env(&plan);
    assert_eq!(env.get("RUBY_ZJIT_ENABLE").map(String::as_str), Some("1"));
    assert_eq!(
        env.get("TEBAKO_JIT_DEFAULT").map(String::as_str),
        Some("zjit")
    );
    assert!(!env.contains_key("RUBY_YJIT_ENABLE"));

    // An explicit user env choice always wins over the capability default.
    ctx.env.insert("RUBY_ZJIT_ENABLE".into(), "0".into());
    let plan = dispatch::dispatch("metronome", &[], &ctx).unwrap();
    let env = plan_env(&plan);
    assert!(!env.contains_key("RUBY_ZJIT_ENABLE"), "{env:?}");
    assert!(!env.contains_key("TEBAKO_JIT_DEFAULT"), "{env:?}");
}

#[test]
fn an_absent_capabilities_field_keeps_the_version_heuristic() {
    let tmp = TempDir::new("legacy-jit");
    let home = tmp.path().join("home");
    let _image = jit_seed(&home, "metronome", "1.0.0");
    let exe = write_runtime(&home, "4.1.0", "0.16.0", true);
    set_entry_extra(&exe, "");
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metronome", "1.0.0");
    let plan = dispatch::dispatch("metronome", &[], &ctx).unwrap();
    let env = plan_env(&plan);
    if cfg!(windows) {
        // The legacy heuristic keeps upstream's no-mingw-JIT rule.
        assert!(!env.contains_key("RUBY_ZJIT_ENABLE"), "{env:?}");
        assert!(!env.contains_key("TEBAKO_JIT_DEFAULT"), "{env:?}");
    } else {
        assert_eq!(env.get("RUBY_ZJIT_ENABLE").map(String::as_str), Some("1"));
        assert_eq!(
            env.get("TEBAKO_JIT_DEFAULT").map(String::as_str),
            Some("zjit")
        );
    }
    drop(tmp);
}

#[test]
fn a_declared_yjit_only_capability_selects_yjit_over_the_version_heuristic() {
    let tmp = TempDir::new("yjit-only-jit");
    let home = tmp.path().join("home");
    let _image = jit_seed(&home, "metronome", "1.0.0");
    // A 4.1 line declaring only yjit: YJIT, never the heuristic's ZJIT.
    let exe = write_runtime(&home, "4.1.0", "0.16.0", true);
    set_entry_extra(&exe, ", \"capabilities\": [\"yjit\"]");
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metronome", "1.0.0");
    let plan = dispatch::dispatch("metronome", &[], &ctx).unwrap();
    let env = plan_env(&plan);
    assert_eq!(env.get("RUBY_YJIT_ENABLE").map(String::as_str), Some("1"));
    assert_eq!(
        env.get("TEBAKO_JIT_DEFAULT").map(String::as_str),
        Some("yjit")
    );
    assert!(!env.contains_key("RUBY_ZJIT_ENABLE"));
}
