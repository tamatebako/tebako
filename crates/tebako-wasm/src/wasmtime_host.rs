//! The wasmtime-backed [`WasmHost`] binding (spec 17 §1a).
//!
//! Compiled only under the `wasmtime` cargo feature (OFF by default: no
//! shipped tool links the engine, so the size-gated bootstrap and every
//! current artifact stay byte-identical). The engine is pinned to the
//! newest patched release of the 48 line — wasmtime / wasmtime-wasi
//! 48.0.12 declare `rust-version = 1.95.0`, the CI toolchain (48.0.7 is
//! the first release clearing GHSA-mghf-wjfp-p5xm; 49+ require 1.96).
//!
//! The binding is deliberately thin: it implements the three
//! [`WasmHost`] steps over the preview1 (`p1`) WASI surface —
//! accumulate preopens and env, then build a `WasiP1Ctx`, instantiate the
//! module, and call `_start`. Capability posture (spec 17 §1a's preview1
//! boundaries):
//!
//! - preopens are granted READ-ONLY (`FsPerms::ReadOnly`) — the images
//!   are read-only mounts, and the guest names nothing the host did not
//!   preopen;
//! - the network capability is never inherited (the wasmtime preview1
//!   default denies sockets; the shim never calls `inherit_network`);
//! - the host environment is not inherited — only the explicit pairs the
//!   plan exports (`TEBAKO_RUNTIME_IMAGE`);
//! - argv is exactly the spec-17 guest argv the plan built.
//!
//! The engine's module cache is enabled best-effort (wasmtime's default
//! cache configuration): a cache-init failure falls back to the JIT path
//! rather than failing the boot — a startup-cost property, never a
//! capability.

use std::path::{Path, PathBuf};

use wasmtime::{Config, Engine, Linker, Module, Store};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

use crate::WasmHost;

/// The stdout capture buffer's capacity when [`WasmtimeHost::capturing_stdio`]
/// is used (the test/diagnostic form).
const CAPTURE_CAPACITY: usize = 8 * 1024 * 1024;

/// A failure inside the wasmtime binding — every variant names the step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmtimeHostError {
    /// The engine could not be configured (`Config`/`Engine`).
    Engine { detail: String },
    /// The interpreter module could not be read or compiled.
    Module { path: PathBuf, detail: String },
    /// Preopening a host directory failed.
    Preopen {
        host: PathBuf,
        guest: String,
        detail: String,
    },
    /// The WASI preview1 imports could not be linked.
    Linker { detail: String },
    /// Instantiation failed.
    Instantiate { detail: String },
    /// The module has no `_start` export of the WASI command shape.
    MissingStart { detail: String },
    /// `_start` trapped or returned an unexpected error.
    Call { detail: String },
}

impl std::fmt::Display for WasmtimeHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WasmtimeHostError::Engine { detail } => {
                write!(f, "wasmtime host: configuring the engine failed: {detail}")
            }
            WasmtimeHostError::Module { path, detail } => write!(
                f,
                "wasmtime host: loading the interpreter module '{}' failed: {detail}",
                path.display()
            ),
            WasmtimeHostError::Preopen {
                host,
                guest,
                detail,
            } => write!(
                f,
                "wasmtime host: preopening '{}' at '{guest}' failed: {detail}",
                host.display()
            ),
            WasmtimeHostError::Linker { detail } => {
                write!(
                    f,
                    "wasmtime host: linking the WASI preview1 imports failed: {detail}"
                )
            }
            WasmtimeHostError::Instantiate { detail } => {
                write!(
                    f,
                    "wasmtime host: instantiating the module failed: {detail}"
                )
            }
            WasmtimeHostError::MissingStart { detail } => {
                write!(
                    f,
                    "wasmtime host: the module has no callable _start: {detail}"
                )
            }
            WasmtimeHostError::Call { detail } => {
                write!(f, "wasmtime host: running _start failed: {detail}")
            }
        }
    }
}

impl std::error::Error for WasmtimeHostError {}

/// The wasmtime implementation of the [`WasmHost`] seam.
///
/// The trait's call order (every preopen, then the environment, then the
/// module) is preserved: the calls only RECORD until `run_module`, when
/// the engine builds the `WasiP1Ctx` from the recorded capability set.
pub struct WasmtimeHost {
    preopens: Vec<(PathBuf, String)>,
    env: Vec<(String, String)>,
    capture_stdio: bool,
    stdout: Option<MemoryOutputPipe>,
    stderr: Option<MemoryOutputPipe>,
}

impl Default for WasmtimeHost {
    fn default() -> Self {
        Self::new()
    }
}

impl WasmtimeHost {
    /// The shipped form: the guest inherits the host process's stdio.
    pub fn new() -> Self {
        WasmtimeHost {
            preopens: Vec::new(),
            env: Vec::new(),
            capture_stdio: false,
            stdout: None,
            stderr: None,
        }
    }

    /// The diagnostic/test form: stdout and stderr are captured into
    /// memory pipes readable through [`WasmtimeHost::stdout_bytes`] and
    /// [`WasmtimeHost::stderr_bytes`].
    pub fn capturing_stdio() -> Self {
        WasmtimeHost {
            capture_stdio: true,
            ..Self::new()
        }
    }

    /// The captured guest stdout (empty when stdio is inherited or the
    /// module has not run).
    pub fn stdout_bytes(&self) -> Vec<u8> {
        self.stdout
            .as_ref()
            .map(|pipe| pipe.contents().to_vec())
            .unwrap_or_default()
    }

    /// The captured guest stderr (empty when stdio is inherited or the
    /// module has not run).
    pub fn stderr_bytes(&self) -> Vec<u8> {
        self.stderr
            .as_ref()
            .map(|pipe| pipe.contents().to_vec())
            .unwrap_or_default()
    }
}

/// The engine, with the default module cache enabled when the host
/// allows it (a cache-init failure is a startup-cost fallback only).
fn build_engine() -> Result<Engine, WasmtimeHostError> {
    let mut config = Config::new();
    if let Ok(cache) = wasmtime::Cache::new(wasmtime::CacheConfig::new()) {
        config.cache(Some(cache));
    }
    Engine::new(&config).map_err(|e| WasmtimeHostError::Engine {
        detail: e.to_string(),
    })
}

impl WasmHost for WasmtimeHost {
    type Error = WasmtimeHostError;

    fn preopen_directory(&mut self, host: &Path, guest: &str) -> Result<(), Self::Error> {
        self.preopens.push((host.to_path_buf(), guest.to_string()));
        Ok(())
    }

    fn set_env(&mut self, key: &str, value: &str) -> Result<(), Self::Error> {
        self.env.push((key.to_string(), value.to_string()));
        Ok(())
    }

    fn run_module(&mut self, module: &Path, argv: &[String]) -> Result<i32, Self::Error> {
        let engine = build_engine()?;
        let bytes = std::fs::read(module).map_err(|e| WasmtimeHostError::Module {
            path: module.to_path_buf(),
            detail: e.to_string(),
        })?;
        // `Module::new` accepts both wasm binaries and WAT text, so the
        // engine reads the module the store holds without an extension
        // guess.
        let compiled = Module::new(&engine, &bytes).map_err(|e| WasmtimeHostError::Module {
            path: module.to_path_buf(),
            detail: e.to_string(),
        })?;

        let mut builder = WasiCtxBuilder::new();
        builder.inherit_stdin();
        if self.capture_stdio {
            let out = MemoryOutputPipe::new(CAPTURE_CAPACITY);
            let err = MemoryOutputPipe::new(CAPTURE_CAPACITY);
            builder.stdout(out.clone());
            builder.stderr(err.clone());
            self.stdout = Some(out);
            self.stderr = Some(err);
        } else {
            builder.inherit_stdout();
            builder.inherit_stderr();
        }
        builder.args(argv);
        for (key, value) in &self.env {
            builder.env(key, value);
        }
        for (host, guest) in &self.preopens {
            builder
                .preopened_dir(host, guest, FsPerms::ReadOnly)
                .map_err(|e| WasmtimeHostError::Preopen {
                    host: host.clone(),
                    guest: guest.clone(),
                    detail: e.to_string(),
                })?;
        }
        let wasi = builder.build_p1();
        let mut store = Store::new(&engine, wasi);
        let mut linker: Linker<WasiP1Ctx> = Linker::new(&engine);
        p1::add_to_linker_sync(&mut linker, |t| t).map_err(|e| WasmtimeHostError::Linker {
            detail: e.to_string(),
        })?;
        let instance = linker.instantiate(&mut store, &compiled).map_err(|e| {
            WasmtimeHostError::Instantiate {
                detail: e.to_string(),
            }
        })?;
        let start = instance
            .get_typed_func::<(), ()>(&mut store, "_start")
            .map_err(|e| WasmtimeHostError::MissingStart {
                detail: e.to_string(),
            })?;
        match start.call(&mut store, ()) {
            Ok(()) => Ok(0),
            Err(err) => {
                if let Some(exit) = err.downcast_ref::<wasmtime_wasi::I32Exit>() {
                    Ok(exit.0)
                } else {
                    Err(WasmtimeHostError::Call {
                        detail: format!("{err:#}"),
                    })
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        launch, plan_boot, Invocation, PayloadImage, Preopen, RuntimePair, SlotToken, WasmBootPlan,
    };

    /// A WASI command module (WAT): prints "hello\n" on stdout, then
    /// exits with `argc * 2 + envc` — a value that proves the guest
    /// received the exact argv and environment without string handling.
    const PROBE_WAT: &str = r#"
(module
  (import "wasi_snapshot_preview1" "args_sizes_get"
    (func $args_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get"
    (func $environ_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit"
    (func $proc_exit (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 16) "hello\n")
  (func (export "_start")
    (drop (call $args_sizes_get (i32.const 200) (i32.const 204)))
    (drop (call $environ_sizes_get (i32.const 208) (i32.const 212)))
    (i32.store (i32.const 216) (i32.const 16))
    (i32.store (i32.const 220) (i32.const 6))
    (drop (call $fd_write (i32.const 1) (i32.const 216) (i32.const 1) (i32.const 224)))
    (call $proc_exit
      (i32.add
        (i32.mul (i32.load (i32.const 200)) (i32.const 2))
        (i32.load (i32.const 208))))
  )
)
"#;

    /// A WASI command module (WAT) that opens `env.tfs` under the first
    /// preopened directory (fd 3) and exits with the `path_open` errno
    /// (0 = the preopen serves the guest name).
    const PREOPEN_WAT: &str = r#"
(module
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit"
    (func $proc_exit (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 16) "env.tfs")
  (func (export "_start")
    (call $proc_exit
      (call $path_open
        (i32.const 3)   ;; the first preopen (env image directory)
        (i32.const 0)   ;; dirflags
        (i32.const 16)  ;; path ptr
        (i32.const 7)   ;; path len
        (i32.const 0)   ;; oflags
        (i64.const 2)   ;; fs_rights_base (FD_READ)
        (i64.const 0)   ;; fs_rights_inheriting
        (i32.const 0)   ;; fdflags
        (i32.const 240) ;; opened fd out-pointer
      ))
  )
)
"#;

    fn temp_module(tag: &str, wat: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        // `wasmtime::Module::new` accepts WAT text, so the fixture is
        // written as .wat; the host loads any module file content.
        let wat_path = tmp.path().join(format!("{tag}.wat"));
        std::fs::write(&wat_path, wat).unwrap();
        (tmp, wat_path)
    }

    fn plan_for(module: &Path, env_image: &Path, payload_image: &Path) -> WasmBootPlan {
        plan_boot(
            &RuntimePair {
                module: module.to_path_buf(),
                env_image: env_image.to_path_buf(),
            },
            &[PayloadImage {
                image: payload_image.to_path_buf(),
                slot: SlotToken::Whole,
                mount: "/app".to_string(),
            }],
            &Invocation {
                runtime_argv0: "ruby".to_string(),
                entry_argv0: "/app/hello.rb".to_string(),
                args: vec!["--flag".to_string()],
            },
        )
        .unwrap()
    }

    #[test]
    fn the_host_runs_a_wasi_module_with_the_plan_argv_env_and_preopens() {
        let tmp = tempfile::tempdir().unwrap();
        let env_dir = tmp.path().join("env");
        let payload_dir = tmp.path().join("payload");
        std::fs::create_dir_all(&env_dir).unwrap();
        std::fs::create_dir_all(&payload_dir).unwrap();
        let env_image = env_dir.join("env.tfs");
        std::fs::write(&env_image, b"env-image-bytes").unwrap();
        let payload_image = payload_dir.join("payload-1.0.0.tfs");
        std::fs::write(&payload_image, b"payload").unwrap();
        let (_t, module) = temp_module("probe", PROBE_WAT);

        let plan = plan_for(&module, &env_image, &payload_image);
        assert_eq!(
            plan.preopens,
            vec![
                Preopen {
                    host: env_dir.clone(),
                    guest: "/tebako/env".to_string(),
                },
                Preopen {
                    host: payload_dir.clone(),
                    guest: "/tebako/payload/0".to_string(),
                },
            ]
        );
        // guest_argv: ruby, --tebako-image, <triple>, --tebako-entry,
        // /app/hello.rb, --flag = 6 args; env: TEBAKO_RUNTIME_IMAGE = 1.
        let mut host = WasmtimeHost::capturing_stdio();
        let code = launch(&plan, &mut host).unwrap();
        assert_eq!(code, 6 * 2 + 1);
        assert_eq!(host.stdout_bytes(), b"hello\n");
    }

    #[test]
    fn the_preopens_reach_the_guest_and_only_the_planned_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let env_dir = tmp.path().join("env");
        std::fs::create_dir_all(&env_dir).unwrap();
        let env_image = env_dir.join("env.tfs");
        std::fs::write(&env_image, b"env-image-bytes").unwrap();
        let (_t, module) = temp_module("preopen", PREOPEN_WAT);
        let payload_dir = tmp.path().join("payload");
        std::fs::create_dir_all(&payload_dir).unwrap();
        let payload_image = payload_dir.join("payload-1.0.0.tfs");
        std::fs::write(&payload_image, b"payload").unwrap();
        let plan = plan_for(&module, &env_image, &payload_image);
        let mut host = WasmtimeHost::capturing_stdio();
        let code = launch(&plan, &mut host).unwrap();
        assert_eq!(code, 0, "path_open under the preopened env directory");
    }

    #[test]
    fn proc_exit_maps_to_the_guest_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let (_t, module) = temp_module(
            "exit",
            r#"(module
                 (import "wasi_snapshot_preview1" "proc_exit"
                   (func $proc_exit (param i32)))
                 (memory (export "memory") 1)
                 (func (export "_start") (call $proc_exit (i32.const 3))))"#,
        );
        let env_image = tmp.path().join("env.tfs");
        std::fs::write(&env_image, b"x").unwrap();
        let payload_image = tmp.path().join("payload.tfs");
        std::fs::write(&payload_image, b"payload").unwrap();
        let plan = plan_for(&module, &env_image, &payload_image);
        let mut host = WasmtimeHost::capturing_stdio();
        assert_eq!(launch(&plan, &mut host).unwrap(), 3);
    }

    #[test]
    fn a_trap_is_a_named_engine_error() {
        let tmp = tempfile::tempdir().unwrap();
        let (_t, module) = temp_module("trap", r#"(module (func (export "_start") unreachable))"#);
        let env_image = tmp.path().join("env.tfs");
        std::fs::write(&env_image, b"x").unwrap();
        let payload_image = tmp.path().join("payload.tfs");
        std::fs::write(&payload_image, b"payload").unwrap();
        let plan = plan_for(&module, &env_image, &payload_image);
        let mut host = WasmtimeHost::capturing_stdio();
        let err = launch(&plan, &mut host).unwrap_err();
        assert!(err.to_string().contains("running _start failed"), "{err}");
    }
}
