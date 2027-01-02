//! The host shim's engine-agnostic surface (spec 17 §1a).
//!
//! A [`ShimRequest`] carries what the host shim knows before any engine
//! is involved: the store home, the runtime engine + constraint, the
//! payload images, and the spec-17 invocation. [`plan`] resolves the
//! portable runtime pair from the store and builds the complete
//! [`WasmBootPlan`] (the preopen contract the driver reads).
//!
//! [`run`] then drives the plan through the linked engine. Whether an
//! engine is linked is a BUILD property: the `wasmtime` cargo feature
//! (OFF by default) links the engine binding. Without it, [`run`] does
//! not fail silently or drop the plan — it returns the named
//! [`ShimOutcome::EngineNotLinked`] carrying the fully built plan, so the
//! caller can see exactly what would have been preopened and run.

use std::fmt;

use crate::store::{resolve_wasm_pair, ResolveError};
use crate::{plan_boot, Invocation, PayloadImage, PlanError, WasmBootPlan};

/// What the host shim is asked to run: the store home, the runtime
/// engine + constraint (the pair is resolved cache-only from the store),
/// the payload images, and the spec-17 invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimRequest {
    /// The machine store root (`$TEBAKO_HOME`).
    pub home: std::path::PathBuf,
    /// The runtime engine name (`ruby`).
    pub engine: String,
    /// The runtime constraint (spec 03's grammar; e.g. `>= 3.4, < 4.0`).
    pub runtime_constraint: String,
    /// The payload images in argv order.
    pub payloads: Vec<PayloadImage>,
    /// The spec-17 invocation.
    pub invocation: Invocation,
}

/// What a shim run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimOutcome {
    /// The linked engine ran the module; the value is the guest exit code.
    Ran(i32),
    /// This build carries no wasm engine (cargo feature `wasmtime` off):
    /// the plan is complete and returned, nothing was instantiated.
    EngineNotLinked { plan: WasmBootPlan },
}

/// A refused shim run — every variant names the step that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimError {
    /// The runtime pair could not be resolved from the store.
    Resolve(ResolveError),
    /// The boot plan was refused (the preopen contract's named errors).
    Plan(PlanError),
    /// The linked engine failed while preopening, exporting env, or
    /// running the module.
    Launch { detail: String },
    /// A caller-supplied request value failed (kept for the process
    /// surface's argument parsing).
    InvalidRequest { detail: String },
}

impl fmt::Display for ShimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShimError::Resolve(e) => write!(f, "{e}"),
            ShimError::Plan(e) => write!(f, "{e}"),
            ShimError::Launch { detail } => write!(f, "wasm host shim: {detail}"),
            ShimError::InvalidRequest { detail } => write!(f, "wasm host shim: {detail}"),
        }
    }
}

impl std::error::Error for ShimError {}

/// Resolve the runtime pair from the store and build the complete boot
/// plan. Pure: no engine, no module instantiation.
pub fn plan(request: &ShimRequest) -> Result<WasmBootPlan, ShimError> {
    let runtime = resolve_wasm_pair(&request.home, &request.engine, &request.runtime_constraint)
        .map_err(ShimError::Resolve)?;
    plan_boot(&runtime, &request.payloads, &request.invocation).map_err(ShimError::Plan)
}

/// Run the request. With the `wasmtime` feature the engine binding runs
/// the module and returns [`ShimOutcome::Ran`]; without it the fully
/// built plan is returned as the named [`ShimOutcome::EngineNotLinked`].
///
/// The engine binding drives the machine AOT cache under the request's
/// store home (`<home>/wasm-aot/…`, spec 17 §1a): the first run compiles
/// the runtime module and stores the keyed `.cwasm`, later runs load it.
#[cfg(feature = "wasmtime")]
pub fn run(request: &ShimRequest) -> Result<ShimOutcome, ShimError> {
    let plan = plan(request)?;
    let mut host = crate::wasmtime_host::WasmtimeHost::new().with_aot_cache(request.home.clone());
    let code = crate::launch(&plan, &mut host).map_err(|e| ShimError::Launch {
        detail: e.to_string(),
    })?;
    Ok(ShimOutcome::Ran(code))
}

/// Run the request. This build carries no wasm engine: the plan is built
/// (store resolution + the spec-17 contract) and returned as the named
/// [`ShimOutcome::EngineNotLinked`].
#[cfg(not(feature = "wasmtime"))]
pub fn run(request: &ShimRequest) -> Result<ShimOutcome, ShimError> {
    let plan = plan(request)?;
    Ok(ShimOutcome::EngineNotLinked { plan })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuntimePair;
    use tpkg::Platform;

    fn fixture_store(tmp: &std::path::Path) -> std::path::PathBuf {
        let platform = Platform::Wasm32Wasi.release_asset_name();
        let dir = tmp
            .join("runtimes")
            .join(format!("ruby-3.4.2-2.8.112-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("tebako-runtime-2.8.112-3.4.2-{platform}")),
            b"module",
        )
        .unwrap();
        let image = format!("tebako-runtime-2.8.112-3.4.2-{platform}.tfs");
        std::fs::write(dir.join(&image), b"env").unwrap();
        std::fs::write(dir.join(format!("{image}.sha256")), b"x").unwrap();
        dir
    }

    fn request(tmp: &std::path::Path, _dir: &std::path::Path) -> ShimRequest {
        let payload = tmp.join("payload.tfs");
        std::fs::write(&payload, b"payload").unwrap();
        ShimRequest {
            home: tmp.to_path_buf(),
            engine: "ruby".to_string(),
            runtime_constraint: ">= 3.4".to_string(),
            payloads: vec![PayloadImage {
                image: payload,
                slot: crate::SlotToken::Whole,
                mount: "/app".to_string(),
            }],
            invocation: Invocation {
                runtime_argv0: "ruby".to_string(),
                entry_argv0: "/app/hello.rb".to_string(),
                args: vec!["--version".to_string()],
            },
        }
    }

    #[test]
    fn plan_resolves_the_store_pair_and_builds_the_preopen_contract() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fixture_store(tmp.path());
        let plan = plan(&request(tmp.path(), &dir)).unwrap();
        assert_eq!(
            plan.module,
            dir.join("tebako-runtime-2.8.112-3.4.2-wasi-wasm32")
        );
        assert_eq!(
            plan.preopens[0].guest, "/tebako/env",
            "the env image's directory is the first preopen"
        );
        assert_eq!(plan.preopens[1].guest, "/tebako/payload/0");
        assert_eq!(
            plan.env,
            vec![(
                "TEBAKO_RUNTIME_IMAGE".to_string(),
                "/tebako/env/tebako-runtime-2.8.112-3.4.2-wasi-wasm32.tfs".to_string()
            )]
        );
    }

    #[test]
    fn a_missing_runtime_is_a_named_resolve_error() {
        let tmp = tempfile::tempdir().unwrap();
        let req = request(tmp.path(), tmp.path());
        match plan(&req).unwrap_err() {
            ShimError::Resolve(ResolveError::NoCachedRuntime { engine, .. }) => {
                assert_eq!(engine, "ruby");
            }
            other => panic!("expected NoCachedRuntime, got {other:?}"),
        }
    }

    #[cfg(not(feature = "wasmtime"))]
    #[test]
    fn without_the_engine_feature_run_names_the_engine_not_linked_outcome() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fixture_store(tmp.path());
        let req = request(tmp.path(), &dir);
        match run(&req).unwrap() {
            ShimOutcome::EngineNotLinked { plan } => {
                assert_eq!(plan.preopens.len(), 2);
                assert!(plan.guest_argv.contains(&"--tebako-entry".to_string()));
            }
            other => panic!("expected EngineNotLinked, got {other:?}"),
        }
    }

    #[cfg(feature = "wasmtime")]
    #[test]
    fn with_the_engine_feature_run_returns_the_guest_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let platform = Platform::Wasm32Wasi.release_asset_name();
        let dir = tmp
            .path()
            .join("runtimes")
            .join(format!("ruby-3.4.2-2.8.112-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        let module = dir.join(format!("tebako-runtime-2.8.112-3.4.2-{platform}"));
        std::fs::write(
            &module,
            r#"(module
                 (import "wasi_snapshot_preview1" "proc_exit"
                   (func $proc_exit (param i32)))
                 (memory (export "memory") 1)
                 (func (export "_start") (call $proc_exit (i32.const 7))))"#,
        )
        .unwrap();
        let image = format!("tebako-runtime-2.8.112-3.4.2-{platform}.tfs");
        std::fs::write(dir.join(&image), b"env").unwrap();
        std::fs::write(dir.join(format!("{image}.sha256")), b"x").unwrap();
        let req = request(tmp.path(), &dir);
        assert_eq!(run(&req).unwrap(), ShimOutcome::Ran(7));
        // The run drove the AOT cache under the request's store home: the
        // runtime module is compiled once and keyed under TEBAKO_HOME.
        let bytes = std::fs::read(&module).unwrap();
        let key = crate::AotKey::for_host_platform(&bytes, crate::ENGINE_VERSION).unwrap();
        let entry = match crate::aot::lookup(tmp.path(), &key).unwrap() {
            crate::AotLookup::Hit(entry) => entry,
            other => panic!("expected the shim run to store the keyed entry, got {other:?}"),
        };
        assert_eq!(
            entry.path,
            tmp.path()
                .join("wasm-aot")
                .join(key.host())
                .join(key.engine_version())
                .join(format!("{}.cwasm", key.module_digest()))
        );
        assert!(entry.path.is_file());
        assert!(key.anchor_path(tmp.path()).is_file());
        // A second run loads the stored entry and returns the same code.
        assert_eq!(run(&req).unwrap(), ShimOutcome::Ran(7));
    }

    #[test]
    fn runtime_pair_is_threaded_through_the_plan() {
        // Guard: the resolver's pair flows unchanged into the plan module.
        let tmp = tempfile::tempdir().unwrap();
        let dir = fixture_store(tmp.path());
        let pair = resolve_wasm_pair(tmp.path(), "ruby", ">= 3.4").unwrap();
        assert_eq!(
            pair,
            RuntimePair {
                module: dir.join("tebako-runtime-2.8.112-3.4.2-wasi-wasm32"),
                env_image: dir.join("tebako-runtime-2.8.112-3.4.2-wasi-wasm32.tfs"),
            }
        );
    }
}
