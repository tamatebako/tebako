//! `tebako repl <engine>` — the runtime's own REPL (spec 16 §3.8,
//! tebako#1462): boot the engine's runtime through the ONE runtime-own
//! plan (`engine::run_engine_plan` — the same resolved store entry, env
//! image and handoff wire `tebako run <engine>` uses) and start the
//! engine's interactive evaluator in its place.
//!
//! The REPL command per engine is a closed table: an engine outside it is
//! a NAMED refusal (exit 64), never a guess — an interpreter that has no
//! interactive evaluator concept (a JVM runtime's `java` prints usage)
//! does not get one invented for it.

use crate::engine::{parse_engine_ref, run_engine_plan};
use crate::error::TebakoError;

/// The usage-error class (spec 07 §7).
const EX_USAGE: i32 = tebako_shim::EX_USAGE as i32;

/// The interactive-evaluator argv for an engine, appended after the
/// driver's `--tebako-entry self` token (they reach the interpreter
/// verbatim). `None` = the engine has no REPL concept.
///
/// - `ruby` / `jruby` / `truffleruby`: the interpreter starts IRB
///   (`-rirb -e "IRB.start"` — irb ships in the stdlib the env image
///   carries; a bare interpreter would read the script from stdin).
/// - `python`: a bare interpreter IS the REPL (no argv).
/// - `node`: a bare node IS the REPL (no argv).
/// - `bun`: `bun repl` is the REPL command.
pub fn repl_command(engine: &str) -> Option<Vec<String>> {
    match engine {
        "ruby" | "jruby" | "truffleruby" => Some(vec![
            "-rirb".to_string(),
            "-e".to_string(),
            "IRB.start".to_string(),
        ]),
        "python" | "node" => Some(Vec::new()),
        "bun" => Some(vec!["repl".to_string()]),
        _ => None,
    }
}

/// The REPL plan: the engine's runtime-own plan with the REPL command in
/// front of any extra args the user passed after `--`.
pub fn repl_plan(
    engine: &str,
    extra_args: &[String],
    airgap: bool,
) -> Result<crate::run::RunPlan, TebakoError> {
    let Some(mut argv) = repl_command(engine) else {
        return Err(TebakoError::new(
            format!(
                "tebako repl: the engine '{engine}' has no REPL — no interactive evaluator is defined for it (repl supports: ruby, jruby, truffleruby, python, node, bun); run `tebako run {engine}` for the engine's own surface"
            ),
            EX_USAGE,
        ));
    };
    if !tebako_shim::runtime_own::valid_engine_name(engine) {
        return Err(TebakoError::new(
            format!(
                "tebako repl: invalid engine name '{engine}' (the engine names [a-z][a-z0-9-]*)"
            ),
            EX_USAGE,
        ));
    }
    argv.extend(extra_args.iter().cloned());
    let erf = parse_engine_ref(engine)?.ok_or_else(|| {
        TebakoError::new(
            format!(
                "tebako repl: invalid engine name '{engine}' (the engine names [a-z][a-z0-9-]*)"
            ),
            EX_USAGE,
        )
    })?;
    run_engine_plan(&erf, &argv, airgap)
}

/// `tebako repl <engine> [-- <repl args>...]` — exec the runtime with the
/// engine's REPL command. Never returns on success on unix (the
/// interpreter replaces the process, `crate::run::exec_plan`).
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    const USAGE: &str = "usage: tebako repl <engine> [-- <args>...]";
    let mut engine: Option<&str> = None;
    let mut extra: Vec<String> = Vec::new();
    let mut after_dash = false;
    for arg in args {
        if after_dash {
            extra.push(arg.clone());
            continue;
        }
        match arg.as_str() {
            "--" => after_dash = true,
            other if other.starts_with('-') => {
                return Err(TebakoError::new(
                    format!("tebako repl: unknown option '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
            other if engine.is_none() => engine = Some(other),
            other => {
                return Err(TebakoError::new(
                    format!(
                        "tebako repl: unexpected argument '{other}' — {USAGE} (pass REPL args after `--`)"
                    ),
                    EX_USAGE,
                ));
            }
        }
    }
    let Some(engine) = engine else {
        return Err(TebakoError::new(
            format!("tebako repl: no engine given — {USAGE}"),
            EX_USAGE,
        ));
    };
    let airgap = crate::airgap::active()?;
    let plan = repl_plan(engine, &extra, airgap)?;
    Err(crate::run::exec_plan(&plan))
}
