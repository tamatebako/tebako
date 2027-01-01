//! The runtime env-image profile axis (spec 03 §2.11, spec 05 §5, spec 13
//! §2a): a payload's declared `runtime_profile` selects the runtime row —
//! the lean row resolves for a lean-pinned payload, a lean-pinned payload
//! with no lean row is the NAMED refusal (never the full row), and a
//! full-pinned payload never resolves a lean row.

mod common;

use common::*;
use tebako_shim::dispatch;
use tebako_shim::runtime::{RuntimeProfile, RuntimeResolution};
use tpkg::{Constraint, RuntimeRequirement, RuntimeRequirements};

fn req(constraint: &str) -> RuntimeRequirements {
    RuntimeRequirements::one(RuntimeRequirement {
        engine: "ruby".to_string(),
        constraint: Constraint::new(constraint).expect("test constraint parses"),
        implementation: None,
        abi: None,
    })
}

fn pin_env(ctx: &mut tebako_shim::Ctx, tool: &str, version: &str) {
    let var = tebako_shim::resolve::version_env_var(tool);
    ctx.env.insert(var, version.to_string());
}

#[test]
fn a_full_pinned_payload_resolves_the_full_row_beside_a_lean_one() {
    let tmp = TempDir::new("profile-full-both");
    let home = tmp.path().join("home");
    let image = write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_profiled(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "full",
        ),
    );
    let full = write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Full);
    let lean = write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Lean);
    assert_ne!(full, lean, "the two profiles are distinct store entries");
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();

    assert_eq!(plan.program, full);
    let env_image = plan
        .env
        .iter()
        .find(|(k, _)| k == "TEBAKO_RUNTIME_IMAGE")
        .map(|(_, v)| v.clone())
        .expect("TEBAKO_RUNTIME_IMAGE exported");
    assert!(
        !env_image.ends_with("-lean.tfs"),
        "a full-pinned payload resolved the lean env image: {env_image}"
    );
    assert!(
        matches!(&plan.runtime, RuntimeResolution::Ready(rt) if rt.profile == RuntimeProfile::Full)
    );
    let _ = image;
}

#[test]
fn a_lean_pinned_payload_resolves_the_lean_row() {
    let tmp = TempDir::new("profile-lean-hit");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_profiled(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "lean",
        ),
    );
    write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Full);
    let lean = write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Lean);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let plan = dispatch::dispatch("metanorma", &[], &ctx).unwrap();

    assert_eq!(plan.program, lean);
    assert!(
        matches!(&plan.runtime, RuntimeResolution::Ready(rt) if rt.profile == RuntimeProfile::Lean)
    );
    let env_image = plan
        .env
        .iter()
        .find(|(k, _)| k == "TEBAKO_RUNTIME_IMAGE")
        .map(|(_, v)| v.clone())
        .expect("TEBAKO_RUNTIME_IMAGE exported");
    assert!(
        env_image.ends_with("-lean.tfs"),
        "the lean env image is the handoff image: {env_image}"
    );
    assert!(
        lean.parent()
            .unwrap()
            .ends_with("ruby-4.0.6-0.16.0-".to_string() + platform() + "-lean"),
        "the lean row lives in its own store entry: {}",
        lean.display()
    );
}

#[test]
fn a_lean_pinned_payload_with_no_lean_row_is_refused_by_name() {
    let tmp = TempDir::new("profile-lean-miss");
    let home = tmp.path().join("home");
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest_profiled(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
            "lean",
        ),
    );
    // ONLY the full row is cached: the lean payload must not fall back.
    write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Full);
    let mut ctx = ctx(&home, tmp.path());
    pin_env(&mut ctx, "metanorma", "1.2.3");

    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();

    assert_eq!(
        err.code,
        tebako_shim::EX_TEBAKO_UNAVAILABLE,
        "{}",
        err.message
    );
    assert!(
        err.message.contains("lean env image"),
        "the refusal names the missing lean row: {}",
        err.message
    );
    assert!(
        err.message.contains("-lean/"),
        "the refusal names the store entry spelling: {}",
        err.message
    );
    assert!(
        err.message.contains("never a silent swap"),
        "the refusal states the no-fallback rule: {}",
        err.message
    );
}

#[test]
fn a_full_pinned_payload_never_resolves_a_lean_row() {
    let tmp = TempDir::new("profile-full-lean-only");
    let home = tmp.path().join("home");
    // ONLY a lean row is cached; the payload pins the default (full).
    write_runtime_profiled(&home, "ruby", "4.0.6", "0.16.0", true, RuntimeProfile::Lean);
    let mut ctx = ctx(&home, tmp.path());
    ctx.env
        .insert("TEBAKO_OFFLINE".to_string(), "1".to_string());

    let err = tebako_shim::runtime::resolve_runtime_profiled(
        Some(&req("~> 4.0.6")),
        None,
        RuntimeProfile::Full,
        true,
        &ctx,
    )
    .unwrap_err();
    assert_eq!(
        err.code,
        tebako_shim::EX_TEBAKO_UNAVAILABLE,
        "{}",
        err.message
    );
    assert!(
        !err.message.contains("lean"),
        "a full pick never offers the lean row: {}",
        err.message
    );

    // And the dispatch-level arm: the full-pinned payload (a manifest with
    // no runtime_profile key at all — the compat window) is refused, never
    // served the lean row.
    write_payload(
        &home,
        "metanorma",
        "1.2.3",
        &app_manifest(
            "metanorma",
            "1.2.3",
            &entrypoint_yaml(RUBY_ENTRY, "metanorma"),
        ),
    );
    pin_env(&mut ctx, "metanorma", "1.2.3");
    let err = dispatch::dispatch("metanorma", &[], &ctx).unwrap_err();
    assert_eq!(
        err.code,
        tebako_shim::EX_TEBAKO_UNAVAILABLE,
        "{}",
        err.message
    );
}
