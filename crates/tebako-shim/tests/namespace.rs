//! Spec 07 §1a — the namespaced shim grammar end-to-end: exposure
//! naming, namespaced dispatch (primary chain + secondary entrypoint),
//! aliases (round-trip, collision, upgrade survival, list separation),
//! bare-secondary opt-in, the collision matrix, and the host-shadow
//! guard (a payload's `metanorma` primary with a `fontist` secondary
//! never shadows the host's `fontist`).

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::*;
use tebako_shim::namespace::{self, HostShadow};
use tebako_shim::{Action, Ctx};

fn run_ok(argv: &[String], ctx: &Ctx) -> Action {
    tebako_shim::run(argv, ctx).expect("run")
}

fn printed(action: Action) -> (String, u8) {
    match action {
        Action::Print { text, code } => (text, code),
        Action::Exec(_) => panic!("expected Print, got Exec"),
    }
}

fn suite_manifest(version: &str) -> String {
    app_manifest(
        "metanorma",
        version,
        "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n    - name: fontist\n      path: /app/bin/fontist\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
    )
}

fn seed_suite(home: &Path, version: &str) {
    write_payload(home, "metanorma", version, &suite_manifest(version));
    write_runtime(home, "4.0.6", "0.16.0", true);
}

fn pin(ctx: &mut Ctx, tool: &str, version: &str) {
    ctx.env.insert(
        tebako_shim::resolve::version_env_var(tool),
        version.to_string(),
    );
}

fn write_exec(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn dispatcher(tmp: &TempDir) -> PathBuf {
    let path = tmp.path().join("dispatcher-bin");
    std::fs::write(&path, b"dispatcher\n").unwrap();
    path
}

#[test]
fn namespaced_dispatch_selects_the_secondary_entrypoint_with_the_primarys_chain() {
    let tmp = TempDir::new("ns-dispatch");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    // The chain is the PRIMARY's: TEBAKO_METANORMA_VERSION, not
    // TEBAKO_FONTIST_VERSION.
    pin(&mut ctx, "metanorma", "1.2.3");

    let plan = tebako_shim::dispatch::dispatch("metanorma.fontist", &["--help".into()], &ctx)
        .expect("namespaced dispatch");
    let entry = plan
        .argv
        .windows(2)
        .find(|w| w[0] == "--tebako-entry")
        .map(|w| w[1].clone());
    assert_eq!(
        entry.as_deref(),
        Some("/app/bin/fontist"),
        "{:?}",
        plan.argv
    );
    assert_eq!(plan.argv.last().map(String::as_str), Some("--help"));
    // never entries[0]
    assert!(!plan.argv.iter().any(|a| a == "/app/bin/metanorma"));
}

#[test]
fn unknown_primary_and_undeclared_secondary_are_named_errors_never_entries0() {
    let tmp = TempDir::new("ns-errors");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // unknown primary
    let err = tebako_shim::dispatch::dispatch("ghost.fontist", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("ghost"), "{}", err.message);

    // undeclared secondary: named error, never a fallback to entries[0]
    let err = tebako_shim::dispatch::dispatch("metanorma.ghost", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(
        err.message.contains("no namespaced-capable secondary"),
        "{}",
        err.message
    );
    assert!(err.message.contains("ghost"), "{}", err.message);

    // entries[0] is not namespaced-capable
    let err = tebako_shim::dispatch::dispatch("metanorma.metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(
        err.message.contains("no namespaced-capable secondary"),
        "{}",
        err.message
    );

    // malformed name (two dots) is a named grammar error
    let err = tebako_shim::dispatch::dispatch("a.b.c", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("spec 07 §1a"), "{}", err.message);
}

#[test]
fn underscored_secondaries_are_namespaced_and_legacy_dotted_secondaries_never_dispatch() {
    let tmp = TempDir::new("ns-underscore");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest(
            "metanorma",
            "1.2.3",
            "  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n    - name: png_conform\n      path: /app/bin/png_conform\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n    - name: convert2oscalyaml.rb\n      path: /app/bin/convert2oscalyaml.rb\n      active: false\n      runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
        ),
    );
    write_runtime(&home, "4.0.6", "0.16.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // underscore is a component character, not a namespace separator
    let plan = tebako_shim::dispatch::dispatch("metanorma.png_conform", &[], &ctx)
        .expect("underscored secondary dispatch");
    let entry = plan
        .argv
        .windows(2)
        .find(|w| w[0] == "--tebako-entry")
        .map(|w| w[1].clone());
    assert_eq!(
        entry.as_deref(),
        Some("/app/bin/png_conform"),
        "{:?}",
        plan.argv
    );

    // a legacy dot-bearing secondary is tolerated in the manifest but
    // never parses as a namespaced shim (the dot is the separator)
    let err =
        tebako_shim::dispatch::dispatch("metanorma.convert2oscalyaml.rb", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("spec 07 §1a"), "{}", err.message);
}

#[test]
fn namespaced_expose_dispatch_and_the_expose_primary_mark() {
    let tmp = TempDir::new("ns-expose");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_requires(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "requires:\n  - {kind: runtime, engine: java, constraint: \">= 21\", expose: [java, keytool], expose_primary: [keytool]}\n",
        ),
    );
    let java = write_runtime_engine(&home, "java", "21.0.8", "0.3.0", true);
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // java is a secondary expose → dispatched namespaced under the
    // consumer's primary; the runtime boot receives the bare entry name.
    let plan = tebako_shim::dispatch::dispatch("metanorma.java", &[], &ctx).unwrap();
    assert_eq!(plan.program, java);
    let entry = plan
        .argv
        .windows(2)
        .find(|w| w[0] == "--tebako-entry")
        .map(|w| w[1].clone());
    assert_eq!(entry.as_deref(), Some("java"));

    // keytool is marked primary (bare) → not namespaced-capable
    let err = tebako_shim::dispatch::dispatch("metanorma.keytool", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("PRIMARY"), "{}", err.message);
}

#[test]
fn alias_roundtrip_collision_list_separation_and_upgrade_survival() {
    let tmp = TempDir::new("alias-roundtrip");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // Bind the bare convenience name to the namespaced shim.
    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "alias".into(),
            "mnfont".into(),
            "metanorma.fontist".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("aliased mnfont -> metanorma.fontist"),
        "{text}"
    );

    // The alias is a link (platform filename) + a user-tier record.
    let link = home
        .join("shims")
        .join(tebako_shim::manage::shim_file_name("mnfont"));
    assert!(link.exists(), "alias link materialized");
    assert!(tebako_shim::config::load_aliases(&home)
        .unwrap()
        .contains_key("mnfont"));

    // Dispatch of the alias reaches the namespaced secondary.
    match run_ok(&["mnfont".into(), "--version".into()], &ctx) {
        Action::Exec(plan) => {
            assert!(plan.argv.iter().any(|a| a == "/app/bin/fontist"));
            assert_eq!(plan.argv.last().unwrap(), "--version");
        }
        Action::Print { .. } => panic!("expected dispatch"),
    }

    // `list` separates shims and aliases.
    let (text, _) = printed(run_ok(&["tebako-shim".into(), "list".into()], &ctx));
    assert!(text.contains("aliases:"), "{text}");
    assert!(text.contains("alias mnfont -> metanorma.fontist"), "{text}");
    assert!(text.contains("command metanorma.fontist"), "{text}");
    let (json, _) = printed(run_ok(
        &["tebako-shim".into(), "list".into(), "--json".into()],
        &ctx,
    ));
    assert!(json.contains("\"aliases\""), "{json}");
    assert!(json.contains("mnfont"), "{json}");

    // Collision: an alias named after a primary claim is the named
    // conflict, never an overwrite.
    let err = tebako_shim::run(
        &[
            "tebako-shim".into(),
            "alias".into(),
            "metanorma".into(),
            "metanorma.fontist".into(),
        ],
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("metanorma"), "{}", err.message);
    assert!(err.message.contains("1.2.3"), "{}", err.message);

    // Unknown target is a named error.
    let err = tebako_shim::run(
        &[
            "tebako-shim".into(),
            "alias".into(),
            "ghostalias".into(),
            "metanorma.ghost".into(),
        ],
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);

    // Upgrade: the alias binds the NAME, not a version.
    write_payload(&home, "metanorma", "2.0.0", &suite_manifest("2.0.0"));
    pin(&mut ctx, "metanorma", "2.0.0");
    let plan = tebako_shim::dispatch::dispatch("mnfont", &[], &ctx).unwrap();
    assert!(plan.argv.iter().any(|a| a == "/app/bin/fontist"));
    assert!(plan
        .mounts
        .iter()
        .any(|m| m.image.ends_with("metanorma/2.0.0.tfs")));

    // `which` renders the alias target.
    let (text, code) = printed(run_ok(
        &["tebako-shim".into(), "which".into(), "mnfont".into()],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("alias of: metanorma.fontist"), "{text}");

    // `alias --list` and `--unset` round-trip.
    let (text, _) = printed(run_ok(
        &["tebako-shim".into(), "alias".into(), "--list".into()],
        &ctx,
    ));
    assert!(text.contains("mnfont -> metanorma.fontist"), "{text}");
    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "alias".into(),
            "--unset".into(),
            "mnfont".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(!link.exists(), "alias link removed");
    assert!(!tebako_shim::config::load_aliases(&home)
        .unwrap()
        .contains_key("mnfont"));
}

#[test]
fn bare_secondary_opt_in_requires_from_runs_the_collision_check_and_warns_on_host_shadow() {
    let tmp = TempDir::new("bare-secondary");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // Without --from the bare secondary link is refused, steering to the
    // namespaced default / alias / opt-in.
    let err = tebako_shim::run(
        &["tebako-shim".into(), "enable".into(), "fontist".into()],
        &ctx,
    )
    .unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("metanorma.fontist"), "{}", err.message);
    assert!(err.message.contains("--from"), "{}", err.message);

    // A host `fontist` outside the shim dir triggers the bare-vs-local
    // warning at the opt-in (opt-out + namespaced suggestion named).
    let host = tmp.path().join("hostbin");
    let host_fontist = write_exec(&host, "fontist");
    let shims = home.join("shims");
    let path = std::env::join_paths([host.as_path(), shims.as_path()])
        .unwrap()
        .to_string_lossy()
        .into_owned();
    ctx.env.insert("PATH".into(), path);

    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "enable".into(),
            "fontist".into(),
            "--from".into(),
            "metanorma".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("bare opt-in"), "{text}");
    assert!(
        text.contains("tebako shim hide fontist"),
        "names the opt-out: {text}"
    );
    assert!(
        text.contains("metanorma.fontist"),
        "names the namespaced form: {text}"
    );
    assert!(home
        .join("shims")
        .join(tebako_shim::manage::shim_file_name("fontist"))
        .exists());
    // The host binary is untouched.
    assert!(host_fontist.is_file());
    assert!(matches!(
        namespace::host_resolution(&ctx.env, &home, "fontist"),
        Some(HostShadow::Shadows(_) | HostShadow::Trails(_) | HostShadow::NotOnPath(_))
    ));

    // Another payload claiming the bare name is the named conflict.
    write_payload(
        &home,
        "pandora",
        "1.0.0",
        &app_manifest(
            "pandora",
            "1.0.0",
            "  entrypoints:\n    - name: other\n      path: /app/bin/other\n",
        ),
    );
    // Claim `fontist` bare via a payload whose primary is fontist.
    write_payload(
        &home,
        "fontist-host",
        "2.0.0",
        &app_manifest(
            "fontist-host",
            "2.0.0",
            "  entrypoints:\n    - name: fontist\n      path: /app/bin/fontist\n",
        ),
    );
    // Re-run the opt-in with a colliding owner.
    let err = tebako_shim::run(
        &[
            "tebako-shim".into(),
            "enable".into(),
            "fontist".into(),
            "--from".into(),
            "metanorma".into(),
        ],
        &ctx,
    )
    .unwrap_err();
    // The standing link-owner from the first opt-in is the same payload
    // (excluded) — the new payload claims bare fontist in the scan; the
    // opt-in's own prior link was not yet overwritten, so the conflict
    // names both origins.
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_MANIFEST);
    assert!(err.message.contains("fontist-host"), "{}", err.message);
    assert!(err.message.contains("2.0.0"), "{}", err.message);
    assert!(err.message.contains("metanorma"), "{}", err.message);
}

#[test]
fn namespaced_payload_with_fontist_secondary_never_shadows_a_host_fontist() {
    let tmp = TempDir::new("no-shadow-fontist");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // The default exposure links the primary bare and the secondary
    // namespaced — the host's own `fontist` keeps its PATH name.
    let bin = dispatcher(&tmp);
    let (links, _notes) = tebako_shim::manage::link_shims(
        &home,
        &bin,
        &["metanorma".to_string(), "metanorma.fontist".to_string()],
    )
    .unwrap();
    assert_eq!(links.len(), 2);
    assert!(home
        .join("shims")
        .join(tebako_shim::manage::shim_file_name("metanorma.fontist"))
        .exists());
    assert!(
        !home
            .join("shims")
            .join(tebako_shim::manage::shim_file_name("fontist"))
            .exists(),
        "no bare fontist shim is ever created by default"
    );

    let host = tmp.path().join("hostbin");
    let host_fontist = write_exec(&host, "fontist");
    let shims = home.join("shims");
    let path = std::env::join_paths([shims.as_path(), host.as_path()])
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let env: BTreeMap<String, String> = BTreeMap::from([("PATH".to_string(), path)]);
    let shadow = namespace::host_resolution(&env, &home, "fontist").expect("host fontist resolves");
    assert_eq!(shadow.existing(), host_fontist.as_path());
    assert_eq!(
        shadow,
        HostShadow::Shadows(host_fontist.clone()),
        "the host fontist remains the PATH resolution (the shims dir has no fontist)"
    );

    // The namespaced shim dispatches the payload's fontist entry.
    let plan = tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).unwrap();
    assert!(plan.argv.iter().any(|a| a == "/app/bin/fontist"));
}

#[test]
fn hide_is_the_bare_vs_local_opt_out_and_frees_the_name() {
    let tmp = TempDir::new("hide-optout");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");
    let bin = dispatcher(&tmp);
    tebako_shim::manage::link_shims(&home, &bin, &["metanorma".to_string()]).unwrap();

    let (text, code) = printed(run_ok(
        &["tebako-shim".into(), "hide".into(), "metanorma".into()],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(!home
        .join("shims")
        .join(tebako_shim::manage::shim_file_name("metanorma"))
        .exists());
    // The claim remains dispatchable.
    match run_ok(&["metanorma".into()], &ctx) {
        Action::Exec(_) => {}
        Action::Print { .. } => panic!("expected dispatch after hide"),
    }
}

#[test]
fn enable_materializes_a_namespaced_secondary_link() {
    let tmp = TempDir::new("enable-ns");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "enable".into(),
            "metanorma.fontist".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    let link = home
        .join("shims")
        .join(tebako_shim::manage::shim_file_name("metanorma.fontist"));
    assert!(
        link.exists(),
        "the namespaced secondary link materialized: {text}"
    );
    let plan = tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).unwrap();
    assert!(plan.argv.iter().any(|a| a == "/app/bin/fontist"));
}

#[test]
fn alias_to_a_bare_primary_dispatches_the_primary_entry() {
    let tmp = TempDir::new("alias-primary");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "alias".into(),
            "mn".into(),
            "metanorma".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    match run_ok(&["mn".into()], &ctx) {
        Action::Exec(plan) => {
            assert!(plan.argv.iter().any(|a| a == "/app/bin/metanorma"));
        }
        Action::Print { .. } => panic!("expected dispatch"),
    }
}

#[test]
fn disable_and_enable_roundtrip_the_namespaced_secondary_and_the_primary() {
    let tmp = TempDir::new("ns-disable");
    let home = tmp.path().join("home");
    seed_suite(&home, "1.2.3");
    let mut ctx = ctx(&home, tmp.path());
    pin(&mut ctx, "metanorma", "1.2.3");

    // Baseline: both the primary and the namespaced secondary dispatch.
    assert!(tebako_shim::dispatch::dispatch("metanorma", &[], &ctx).is_ok());
    assert!(tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).is_ok());

    // Gate the namespaced secondary alone: the primary stays dispatchable.
    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "disable".into(),
            "metanorma.fontist".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("disabled metanorma.fontist"), "{text}");
    let err = tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE);
    assert!(err.message.contains("disabled"), "{}", err.message);
    assert!(
        err.message.contains("tebako-shim enable metanorma.fontist"),
        "{}",
        err.message
    );
    let plan = tebako_shim::dispatch::dispatch("metanorma", &[], &ctx).unwrap();
    assert!(plan.argv.iter().any(|a| a == "/app/bin/metanorma"));

    // Enable restores it (the exact hint the refusal printed works).
    let (text, code) = printed(run_ok(
        &[
            "tebako-shim".into(),
            "enable".into(),
            "metanorma.fontist".into(),
        ],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("enabled metanorma.fontist"), "{text}");
    assert!(tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).is_ok());

    // Gating the primary gates its namespaced secondaries too.
    let (text, code) = printed(run_ok(
        &["tebako-shim".into(), "disable".into(), "metanorma".into()],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    let err = tebako_shim::dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE);
    let err = tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).unwrap_err();
    assert_eq!(err.code, tebako_shim::EX_TEBAKO_UNAVAILABLE);

    // Re-enabling the primary restores both.
    let (text, code) = printed(run_ok(
        &["tebako-shim".into(), "enable".into(), "metanorma".into()],
        &ctx,
    ));
    assert_eq!(code, 0, "{text}");
    assert!(tebako_shim::dispatch::dispatch("metanorma", &[], &ctx).is_ok());
    assert!(tebako_shim::dispatch::dispatch("metanorma.fontist", &[], &ctx).is_ok());
}

#[test]
fn help_documents_the_namespaced_grammar_and_the_bare_secondary_opt_in() {
    let tmp = TempDir::new("ns-help");
    let home = tmp.path().join("home");
    let ctx = ctx(&home, tmp.path());
    let (text, code) = printed(run_ok(&["tebako-shim".into(), "--help".into()], &ctx));
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("<primary>.<secondary>"), "{text}");
    assert!(text.contains("namespaced by default"), "{text}");
    assert!(text.contains("--from <payload>"), "{text}");
    assert!(text.contains("bare secondary"), "{text}");
}
