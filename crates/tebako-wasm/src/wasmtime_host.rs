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
//!
//! **The tebako AOT cache (spec 17 §1a).** Besides wasmtime's internal
//! cache, the host drives the store's own content-addressed cache
//! (`tebako_wasm::aot`): [`WasmtimeHost::with_aot_cache`] names the
//! machine store home, and `run_module` then looks the module up under
//! `$TEBAKO_HOME/wasm-aot/<host>/<engine-version>/<module-digest>.cwasm`
//! — a verified hit deserializes without compiling, a miss compiles and
//! stores the artifact for the next start. The trust anchor is verified
//! before anything is deserialized; a tampered or unanchored entry is a
//! named [`WasmtimeHostError::Aot`] refusal, never a silent recompile. A
//! failure to WRITE the entry after compiling is reported through
//! [`WasmtimeHost::aot_report`] as [`AotReport::CompiledStoreFailed`]
//! while the boot proceeds on the just-compiled module (the cache is a
//! startup-cost product, never a capability).

use std::path::{Path, PathBuf};

use wasmtime::{Config, Engine, Linker, Module, Store};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::MemoryOutputPipe;
use wasmtime_wasi::{FsPerms, WasiCtxBuilder};

use crate::aot::{self, AotEntry, AotError, AotKey, AotLookup};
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
    /// The AOT module cache refused the module: a key that cannot be
    /// derived, a tampered/unanchored cache entry, or a cache artifact
    /// this engine cannot deserialize.
    Aot { module: PathBuf, detail: String },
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
            WasmtimeHostError::Aot { module, detail } => write!(
                f,
                "wasmtime host: the AOT module cache for '{}' refused: {detail}",
                module.display()
            ),
        }
    }
}

impl std::error::Error for WasmtimeHostError {}

/// What the AOT cache did for the last module load (the startup-cost
/// path made observable — never a silent fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AotReport {
    /// The module loaded from an anchor-verified cache entry; nothing was
    /// compiled.
    Hit(AotEntry),
    /// The module compiled and the cache entry was stored for next time.
    CompiledAndStored(AotEntry),
    /// The module compiled, but storing the cache entry failed; the boot
    /// continues on the compiled module and the failure is named here.
    CompiledStoreFailed { path: PathBuf, detail: String },
}

/// A refused precompile/measure operation — every variant names the
/// step, so the operator surface can map a trust-anchor refusal apart
/// from an unreadable module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrecompileError {
    /// The engine could not be configured.
    Engine { detail: String },
    /// The module could not be read or compiled.
    Module { path: PathBuf, detail: String },
    /// The AOT cache refused the key or entry (tampered, unanchored,
    /// malformed anchor, I/O).
    Aot(AotError),
    /// A caller-supplied parameter was malformed (e.g. zero iterations).
    InvalidInput { detail: String },
}

impl std::fmt::Display for PrecompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PrecompileError::Engine { detail } => write!(
                f,
                "tebako-wasm AOT: configuring the engine failed: {detail}"
            ),
            PrecompileError::Module { path, detail } => write!(
                f,
                "tebako-wasm AOT: the module '{}' failed: {detail}",
                path.display()
            ),
            PrecompileError::Aot(e) => write!(f, "{e}"),
            PrecompileError::InvalidInput { detail } => {
                write!(f, "tebako-wasm AOT: invalid input: {detail}")
            }
        }
    }
}

impl std::error::Error for PrecompileError {}

/// A measured cold-compile vs warm-load comparison for one module (the
/// acceptance evidence for spec 17 §1a's AOT cache).
#[derive(Debug, Clone, PartialEq)]
pub struct AotMeasurement {
    /// The module file's byte length.
    pub module_bytes: u64,
    /// The cached `.cwasm`'s byte length.
    pub cwasm_bytes: u64,
    /// Mean cold compile+instantiate-free `Module::new` milliseconds.
    pub compile_ms: f64,
    /// Mean warm anchor-verified `Module::deserialize` milliseconds.
    pub load_ms: f64,
    /// Iterations averaged per arm.
    pub iterations: u32,
    /// The verified cache entry the warm arm loaded.
    pub entry: AotEntry,
}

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
    aot_home: Option<PathBuf>,
    aot_report: Option<AotReport>,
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
            aot_home: None,
            aot_report: None,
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

    /// Drive the tebako AOT cache under the machine store `home` (spec 17
    /// §1a): a verified entry keyed by (module digest, engine version,
    /// host) is deserialized instead of compiled; a miss compiles and
    /// stores the artifact under `<home>/wasm-aot/…`.
    pub fn with_aot_cache(mut self, home: PathBuf) -> Self {
        self.aot_home = Some(home);
        self
    }

    /// The AOT cache home, when one is configured.
    pub fn aot_cache_home(&self) -> Option<&Path> {
        self.aot_home.as_deref()
    }

    /// What the AOT cache did for the last module load (`None` when no
    /// cache is configured or no module has run).
    pub fn aot_report(&self) -> Option<&AotReport> {
        self.aot_report.as_ref()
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

/// The AOT cache key for a module's bytes on this host and this engine.
fn aot_key(module: &Path, bytes: &[u8]) -> Result<AotKey, WasmtimeHostError> {
    AotKey::for_host_platform(bytes, aot::ENGINE_VERSION).map_err(|e| WasmtimeHostError::Aot {
        module: module.to_path_buf(),
        detail: e.to_string(),
    })
}

/// The one compile-and-serialize step every AOT write path shares:
/// compile the module (wasm binary or WAT text) and return it with its
/// serialized `.cwasm` bytes.
fn compile_and_serialize(
    engine: &Engine,
    module: &Path,
    bytes: &[u8],
) -> Result<(Module, Vec<u8>), WasmtimeHostError> {
    // `Module::new` accepts both wasm binaries and WAT text, so the
    // engine reads the module the store holds without an extension
    // guess.
    let compiled = Module::new(engine, bytes).map_err(|e| WasmtimeHostError::Module {
        path: module.to_path_buf(),
        detail: e.to_string(),
    })?;
    let cwasm = compiled.serialize().map_err(|e| WasmtimeHostError::Aot {
        module: module.to_path_buf(),
        detail: format!("serializing the compiled module failed: {e}"),
    })?;
    Ok((compiled, cwasm))
}

/// Precompile `module` into the AOT cache under `home` (spec 17 §1a):
/// derive the key, return an existing verified entry unchanged, refuse a
/// tampered/unanchored one by name, and compile + store on a miss.
///
/// This is the install-time / operator surface (`tebako-wasm-aot
/// precompile`); the host shim's first run drives the same path through
/// [`WasmtimeHost::with_aot_cache`].
pub fn precompile_module(home: &Path, module: &Path) -> Result<AotEntry, PrecompileError> {
    let bytes = std::fs::read(module).map_err(|e| PrecompileError::Module {
        path: module.to_path_buf(),
        detail: e.to_string(),
    })?;
    let key = aot_key(module, &bytes).map_err(precompile_host_error)?;
    match aot::lookup(home, &key).map_err(PrecompileError::Aot)? {
        AotLookup::Hit(entry) => Ok(entry),
        AotLookup::Miss => {
            let engine = build_engine().map_err(host_to_precompile)?;
            let (_compiled, cwasm) =
                compile_and_serialize(&engine, module, &bytes).map_err(host_to_precompile)?;
            aot::store(home, &key, &cwasm, Some(module)).map_err(PrecompileError::Aot)
        }
    }
}

/// `aot_key`'s failure is a key refusal (the module path names the
/// input on this surface).
fn precompile_host_error(e: WasmtimeHostError) -> PrecompileError {
    match e {
        WasmtimeHostError::Aot { module, detail } => PrecompileError::Module {
            path: module,
            detail,
        },
        other => PrecompileError::Engine {
            detail: other.to_string(),
        },
    }
}

fn host_to_precompile(e: WasmtimeHostError) -> PrecompileError {
    match e {
        WasmtimeHostError::Engine { detail } => PrecompileError::Engine { detail },
        WasmtimeHostError::Module { path, detail } => PrecompileError::Module { path, detail },
        other => PrecompileError::Engine {
            detail: other.to_string(),
        },
    }
}

/// Measure the cold compile against the warm cache load for `module`
/// under `home` (the acceptance evidence for spec 17 §1a): ensures the
/// cache entry exists, then averages `iterations` cold `Module::new`
/// compiles and `iterations` anchor-verified `Module::deserialize` loads.
///
/// `iterations` must be ≥ 1 (a zero-iteration measurement is refused, not
/// guessed).
pub fn measure_module(
    home: &Path,
    module: &Path,
    iterations: u32,
) -> Result<AotMeasurement, PrecompileError> {
    if iterations == 0 {
        return Err(PrecompileError::InvalidInput {
            detail: "iterations must be at least 1".to_string(),
        });
    }
    let bytes = std::fs::read(module).map_err(|e| PrecompileError::Module {
        path: module.to_path_buf(),
        detail: e.to_string(),
    })?;
    let entry = precompile_module(home, module)?;
    let engine = build_engine().map_err(host_to_precompile)?;
    let (entry, cwasm) = match aot::read_verified(home, &entry.key).map_err(PrecompileError::Aot)? {
        Some((entry, cwasm)) => (entry, cwasm),
        None => {
            return Err(PrecompileError::Aot(AotError::CacheIo {
                path: entry.path,
                detail: "the just-stored cache entry disappeared".to_string(),
            }))
        }
    };
    let started = std::time::Instant::now();
    for _ in 0..iterations {
        let compiled = Module::new(&engine, &bytes).map_err(|e| PrecompileError::Module {
            path: module.to_path_buf(),
            detail: e.to_string(),
        })?;
        std::hint::black_box(&compiled);
    }
    let compile_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(iterations);
    let started = std::time::Instant::now();
    for _ in 0..iterations {
        // SAFETY: `cwasm` came through `read_verified`, whose sha256 trust
        // anchor matched; the engine rejects a foreign artifact.
        let loaded = unsafe { Module::deserialize(&engine, &cwasm) }.map_err(|e| {
            PrecompileError::Aot(AotError::CacheIo {
                path: entry.path.clone(),
                detail: format!("deserializing the cache entry failed: {e}"),
            })
        })?;
        std::hint::black_box(&loaded);
    }
    let load_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(iterations);
    Ok(AotMeasurement {
        module_bytes: bytes.len() as u64,
        cwasm_bytes: cwasm.len() as u64,
        compile_ms,
        load_ms,
        iterations,
        entry,
    })
}

impl WasmtimeHost {
    /// Load the module for `run_module`: through the AOT cache when one is
    /// configured (verified hit deserializes, miss compiles and stores),
    /// else a plain compile. Returns the module and records the cache
    /// outcome in [`WasmtimeHost::aot_report`].
    fn load_module(
        &mut self,
        engine: &Engine,
        module: &Path,
        bytes: &[u8],
    ) -> Result<Module, WasmtimeHostError> {
        let Some(home) = self.aot_home.clone() else {
            return Ok(compile_and_serialize(engine, module, bytes)?.0);
        };
        let key = aot_key(module, bytes)?;
        match aot::read_verified(&home, &key) {
            Ok(Some((entry, cached))) => {
                // SAFETY: `read_verified` returned these bytes only after
                // the entry's sha256 trust anchor matched; the engine
                // rejects an artifact from a different wasmtime release or
                // configuration with an error rather than mis-loading it.
                let loaded = unsafe { Module::deserialize(engine, &cached) }.map_err(|e| {
                    WasmtimeHostError::Aot {
                        module: module.to_path_buf(),
                        detail: format!(
                            "deserializing the cache entry '{}' failed: {e}",
                            entry.path.display()
                        ),
                    }
                })?;
                self.aot_report = Some(AotReport::Hit(entry));
                Ok(loaded)
            }
            Ok(None) => {
                let (compiled, cwasm) = compile_and_serialize(engine, module, bytes)?;
                self.aot_report = Some(match aot::store(&home, &key, &cwasm, Some(module)) {
                    Ok(entry) => AotReport::CompiledAndStored(entry),
                    Err(e) => AotReport::CompiledStoreFailed {
                        path: key.entry_path(&home),
                        detail: e.to_string(),
                    },
                });
                Ok(compiled)
            }
            Err(e) => Err(WasmtimeHostError::Aot {
                module: module.to_path_buf(),
                detail: e.to_string(),
            }),
        }
    }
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
        let compiled = self.load_module(&engine, module, &bytes)?;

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

    fn aot_fixture(tag: &str) -> (tempfile::TempDir, PathBuf, WasmBootPlan) {
        let tmp = tempfile::tempdir().unwrap();
        let env_dir = tmp.path().join("env");
        let payload_dir = tmp.path().join("payload");
        std::fs::create_dir_all(&env_dir).unwrap();
        std::fs::create_dir_all(&payload_dir).unwrap();
        let env_image = env_dir.join("env.tfs");
        std::fs::write(&env_image, b"env-image-bytes").unwrap();
        let payload_image = payload_dir.join("payload.tfs");
        std::fs::write(&payload_image, b"payload").unwrap();
        let (_mod_tmp, module) = temp_module(tag, PROBE_WAT);
        // Keep the module's tempdir alive by leaking it into the plan's
        // fixture dir: move the module beside the payloads.
        let kept = tmp.path().join(format!("{tag}.wat"));
        std::fs::copy(&module, &kept).unwrap();
        let plan = plan_for(&kept, &env_image, &payload_image);
        (tmp, kept, plan)
    }

    #[test]
    fn the_first_run_stores_a_keyed_aot_entry_and_the_second_run_loads_it() {
        let (tmp, module, plan) = aot_fixture("probe");
        let home = tmp.path().join("home");
        let module_bytes = std::fs::read(&module).unwrap();
        let key = AotKey::for_host_platform(&module_bytes, aot::ENGINE_VERSION).unwrap();
        let expected_path = home
            .join("wasm-aot")
            .join(key.host())
            .join(key.engine_version())
            .join(format!("{}.cwasm", key.module_digest()));

        // Cold: nothing cached — the module compiles and the entry lands.
        let mut cold = WasmtimeHost::capturing_stdio().with_aot_cache(home.clone());
        assert_eq!(launch(&plan, &mut cold).unwrap(), 6 * 2 + 1);
        assert_eq!(cold.stdout_bytes(), b"hello\n");
        let stored = match cold.aot_report() {
            Some(AotReport::CompiledAndStored(entry)) => entry.clone(),
            other => panic!("expected CompiledAndStored, got {other:?}"),
        };
        assert_eq!(stored.path, expected_path);
        assert_eq!(stored.key, key);
        assert!(
            stored.path.is_file(),
            "the entry is stored under TEBAKO_HOME"
        );
        assert!(key.anchor_path(&home).is_file(), "the trust anchor lands");
        assert!(key.origin_path(&home).is_file(), "the origin marker lands");
        assert_eq!(
            stored.digest,
            tpkg::lazy::sha256_hex(&std::fs::read(&stored.path).unwrap())
        );

        // Warm: the same module loads from the verified entry.
        let mut warm = WasmtimeHost::capturing_stdio().with_aot_cache(home.clone());
        assert_eq!(launch(&plan, &mut warm).unwrap(), 6 * 2 + 1);
        assert_eq!(warm.stdout_bytes(), b"hello\n");
        match warm.aot_report() {
            Some(AotReport::Hit(entry)) => {
                assert_eq!(entry.path, expected_path);
                assert_eq!(entry.digest, stored.digest);
            }
            other => panic!("expected Hit, got {other:?}"),
        }
    }

    #[test]
    fn precompile_populates_the_cache_before_any_run() {
        let (tmp, module, plan) = aot_fixture("pre");
        let home = tmp.path().join("home");
        let entry = precompile_module(&home, &module).unwrap();
        assert!(entry.path.is_file());
        assert_eq!(
            entry.path,
            home.join("wasm-aot")
                .join(tpkg::Platform::host().release_asset_name())
                .join(aot::ENGINE_VERSION)
                .join(format!("{}.cwasm", entry.key.module_digest()))
        );
        // Idempotent: a second precompile returns the same entry.
        let again = precompile_module(&home, &module).unwrap();
        assert_eq!(again, entry);

        let mut host = WasmtimeHost::capturing_stdio().with_aot_cache(home);
        assert_eq!(launch(&plan, &mut host).unwrap(), 6 * 2 + 1);
        assert!(matches!(host.aot_report(), Some(AotReport::Hit(_))));
    }

    #[test]
    fn a_tampered_aot_entry_is_refused_by_name_and_never_runs() {
        let (tmp, module, plan) = aot_fixture("tamper");
        let home = tmp.path().join("home");
        let entry = precompile_module(&home, &module).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&entry.path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(not(unix))]
        {
            let mut perms = std::fs::metadata(&entry.path).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            std::fs::set_permissions(&entry.path, perms).unwrap();
        }
        std::fs::write(&entry.path, b"TAMPERED-CWASM").unwrap();

        let mut host = WasmtimeHost::capturing_stdio().with_aot_cache(home);
        let err = launch(&plan, &mut host).unwrap_err();
        let text = err.to_string();
        assert!(text.contains("AOT module cache"), "{text}");
        assert!(text.contains("trust anchor pins"), "{text}");
        assert!(host.aot_report().is_none(), "no module was loaded");
        assert_eq!(host.stdout_bytes(), b"", "the guest never ran");
    }

    #[test]
    fn an_unwritable_cache_reports_the_store_failure_and_still_boots() {
        let (tmp, _module, plan) = aot_fixture("storefail");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        // A regular file where the cache directory must be makes the
        // store fail without touching process-wide state.
        std::fs::write(home.join("wasm-aot"), b"not a directory").unwrap();
        let mut host = WasmtimeHost::capturing_stdio().with_aot_cache(home.clone());
        assert_eq!(launch(&plan, &mut host).unwrap(), 6 * 2 + 1);
        assert_eq!(host.stdout_bytes(), b"hello\n");
        match host.aot_report() {
            Some(AotReport::CompiledStoreFailed { path, detail }) => {
                assert!(path.starts_with(home.join("wasm-aot")), "{path:?}");
                assert!(detail.contains("wasm AOT cache"), "{detail}");
            }
            other => panic!("expected CompiledStoreFailed, got {other:?}"),
        }
    }
}
