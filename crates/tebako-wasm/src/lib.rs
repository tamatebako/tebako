//! The `wasm32-wasi` host form's contract layer (tamatebako/tebako#1309).
//!
//! A wasm-hosted runtime collapses the per-platform runtime pair into one
//! artifact: an interpreter module plus its environment image. The loader
//! for that world is a native host shim — it resolves the runtime pair
//! from the store, preopens the directories the guest may name, and
//! launches the module with the **unchanged spec-17 driver contract**
//! (tamatebako/tebako `docs/spec/17-runtime-driver-contract.md` §1):
//!
//! ```text
//! <runtime> --tebako-image <guest-image-path>:<slot|->:<mount> ...
//!           --tebako-entry <argv0> <user args...>
//! ```
//!
//! This crate owns the pure, host-independent half of that form: the
//! preopen plan (which host directory appears at which guest path), the
//! exact argv/env the guest driver reads, and the store resolution that
//! finds the portable runtime pair (spec 05 §3, one platform over).
//!
//! The engine binding is an OPTIONAL cargo feature (`wasmtime`, OFF by
//! default): no shipped tool links an engine, so the size-gated bootstrap
//! and every current artifact stay byte-identical. The pinned engine is
//! wasmtime/wasmtime-wasi 48.0.12 — the newest patched release of the 48
//! line, whose declared MSRV (1.95.0) is the CI toolchain. Without the
//! feature, the shim surface (`tebako_wasm::shim::run`) returns the named
//! `EngineNotLinked` outcome carrying the fully built plan.
//!
//! ## The guest namespace (the preopen contract)
//!
//! WASI preview1 grants the guest exactly the directories its host
//! preopens; it cannot open a host path that no preopen names. The host
//! shim therefore maps each image's **containing directory** to a fixed
//! guest directory, and hands the driver the guest spelling of the image
//! file:
//!
//! - the runtime's environment image directory → [`GUEST_ENV_DIR`]
//!   (`/tebako/env`); the guest env image is
//!   `/tebako/env/<image-file-name>`, exported as
//!   `TEBAKO_RUNTIME_IMAGE` (spec 17 §2).
//! - each payload image's directory → `/tebako/payload/<index>` (its
//!   argv-order index); the guest payload image is
//!   `/tebako/payload/<index>/<image-file-name>`.
//!
//! The image bytes reach the guest through the preopen only; nothing is
//! extracted, and the driver mounts them through the same TFS mount
//! fabric as a native boot.

use std::fmt;
use std::path::{Path, PathBuf};

pub mod aot;
pub mod shim;
pub mod store;
#[cfg(feature = "wasmtime")]
pub mod wasmtime_host;

pub use aot::{AotEntry, AotError, AotKey, AotLookup, ENGINE_VERSION};
pub use shim::{ShimError, ShimOutcome, ShimRequest};
pub use store::{resolve_wasm_pair, ResolveError};

/// Guest directory carrying the runtime's environment image
/// (preopen target of the env image's host directory).
pub const GUEST_ENV_DIR: &str = "/tebako/env";
/// Guest directory root carrying payload images: payload `i`'s host
/// directory is preopened at `/tebako/payload/<i>`.
pub const GUEST_PAYLOAD_ROOT: &str = "/tebako/payload";
/// The env variable naming the guest env image (spec 17 §2).
pub const RUNTIME_IMAGE_ENV: &str = "TEBAKO_RUNTIME_IMAGE";

/// The `--tebako-image` slot token (spec 17 §1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotToken {
    /// `-` — the whole file (a bare image; spec 17 §1's whole-file
    /// equivalence with slot `0`).
    Whole,
    /// A numeric slot: a bare file's `0` ≡ [`SlotToken::Whole`], or a
    /// packaged file's trailer-described region.
    Numeric(u32),
}

impl SlotToken {
    /// The wire spelling in a `--tebako-image` triple.
    pub fn wire(self) -> String {
        match self {
            SlotToken::Whole => "-".to_string(),
            SlotToken::Numeric(n) => n.to_string(),
        }
    }
}

/// One preopened host directory and the guest path it appears at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preopen {
    /// The host directory the wasm host preopens.
    pub host: PathBuf,
    /// The guest-visible path (POSIX absolute).
    pub guest: String,
}

/// The resolved runtime pair: the interpreter module and its environment
/// image (the two artifacts of the runtime-role payload, spec 03 §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePair {
    /// The portable wasm interpreter module (read by the host, never
    /// preopened into the guest).
    pub module: PathBuf,
    /// The environment image the driver mounts whole at the runtime root
    /// (`TEBAKO_RUNTIME_IMAGE`).
    pub env_image: PathBuf,
}

/// One payload image the driver mounts, in argv order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadImage {
    /// The image file (bare `.tfs` or packaged file) on the host.
    pub image: PathBuf,
    /// The spec-17 slot token for the image file.
    pub slot: SlotToken,
    /// The declared mount point (spec 17 §1: POSIX absolute, never a
    /// drive-qualified spelling).
    pub mount: String,
}

/// The loader invocation a wasm boot carries (spec 17 §1 + the launcher
/// ABI the package was called with).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// `argv[0]` the interpreter sees (its own program name).
    pub runtime_argv0: String,
    /// The `<argv0>` in `--tebako-entry <argv0> <user args...>` — the
    /// program name the payload receives at argv[0].
    pub entry_argv0: String,
    /// The user's arguments, verbatim after `--tebako-entry`.
    pub args: Vec<String>,
}

/// The host shim's complete launch plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmBootPlan {
    /// The wasm interpreter module to instantiate.
    pub module: PathBuf,
    /// Directories to preopen, in order (env image first, then payloads).
    pub preopens: Vec<Preopen>,
    /// The guest path the driver reads as `TEBAKO_RUNTIME_IMAGE`.
    pub guest_env_image: String,
    /// The complete guest argv: argv[0], then the spec-17 loader flags.
    pub guest_argv: Vec<String>,
    /// Environment pairs to export to the guest.
    pub env: Vec<(String, String)>,
}

/// A refused plan — every refusal names the offending input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// A host path the plan must map is not absolute.
    RelativeHostPath { role: &'static str, path: PathBuf },
    /// A host path has no file name to place under its guest directory.
    MissingFileName { role: &'static str, path: PathBuf },
    /// A host file name is not UTF-8, so the guest spelling is undefined.
    NonUtf8FileName { role: &'static str, path: PathBuf },
    /// A declared mount point is not the spec-17 POSIX-absolute form.
    InvalidMount { mount: String },
    /// `--tebako-entry` would carry an empty argv0.
    EmptyEntryArgv0,
    /// The interpreter's own argv[0] is empty.
    EmptyRuntimeArgv0,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlanError::RelativeHostPath { role, path } => write!(
                f,
                "wasm boot plan: the {role} path '{}' is not absolute",
                path.display()
            ),
            PlanError::MissingFileName { role, path } => write!(
                f,
                "wasm boot plan: the {role} path '{}' has no file name to map into the guest preopen",
                path.display()
            ),
            PlanError::NonUtf8FileName { role, path } => write!(
                f,
                "wasm boot plan: the {role} path '{}' has a non-UTF-8 file name",
                path.display()
            ),
            PlanError::InvalidMount { mount } => write!(
                f,
                "wasm boot plan: mount '{mount}' is malformed (want a POSIX absolute path with no ':' and no '..')"
            ),
            PlanError::EmptyEntryArgv0 => {
                f.write_str("wasm boot plan: --tebako-entry argv0 must not be empty")
            }
            PlanError::EmptyRuntimeArgv0 => {
                f.write_str("wasm boot plan: the interpreter argv0 must not be empty")
            }
        }
    }
}

impl std::error::Error for PlanError {}

/// The spec-17 mount grammar: a POSIX absolute path, no drive letter, no
/// `..` component.
fn valid_mount(mount: &str) -> bool {
    mount.starts_with('/')
        && !mount.contains(':')
        && !mount.split('/').any(|component| component == "..")
}

/// Resolve a host file into its guest spelling under `guest_dir`.
fn guest_file_path(
    role: &'static str,
    host: &Path,
    guest_dir: &str,
) -> Result<(PathBuf, String), PlanError> {
    if !host.is_absolute() {
        return Err(PlanError::RelativeHostPath {
            role,
            path: host.to_path_buf(),
        });
    }
    let name = host
        .file_name()
        .ok_or_else(|| PlanError::MissingFileName {
            role,
            path: host.to_path_buf(),
        })?
        .to_str()
        .ok_or_else(|| PlanError::NonUtf8FileName {
            role,
            path: host.to_path_buf(),
        })?;
    let parent = host
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| PlanError::MissingFileName {
            role,
            path: host.to_path_buf(),
        })?;
    let guest = format!("{}/{}", guest_dir.trim_end_matches('/'), name);
    Ok((parent.to_path_buf(), guest))
}

/// Build the wasm host plan for a resolved runtime pair and payload list.
///
/// The preopens are the env image's directory at [`GUEST_ENV_DIR`] then
/// each payload image's directory at `/tebako/payload/<i>`; the guest
/// argv is the spec-17 driver contract verbatim; the guest env carries
/// `TEBAKO_RUNTIME_IMAGE` (spec 17 §2).
pub fn plan_boot(
    runtime: &RuntimePair,
    payloads: &[PayloadImage],
    invocation: &Invocation,
) -> Result<WasmBootPlan, PlanError> {
    if invocation.runtime_argv0.is_empty() {
        return Err(PlanError::EmptyRuntimeArgv0);
    }
    if invocation.entry_argv0.is_empty() {
        return Err(PlanError::EmptyEntryArgv0);
    }
    if !runtime.module.is_absolute() {
        return Err(PlanError::RelativeHostPath {
            role: "runtime module",
            path: runtime.module.clone(),
        });
    }

    let mut preopens = Vec::with_capacity(payloads.len() + 1);
    let (env_parent, guest_env_image) =
        guest_file_path("runtime env image", &runtime.env_image, GUEST_ENV_DIR)?;
    preopens.push(Preopen {
        host: env_parent,
        guest: GUEST_ENV_DIR.to_string(),
    });

    let mut guest_argv = Vec::with_capacity(4 + payloads.len() * 2 + invocation.args.len());
    guest_argv.push(invocation.runtime_argv0.clone());

    for (index, payload) in payloads.iter().enumerate() {
        if !valid_mount(&payload.mount) {
            return Err(PlanError::InvalidMount {
                mount: payload.mount.clone(),
            });
        }
        let guest_dir = format!("{GUEST_PAYLOAD_ROOT}/{index}");
        let (host_dir, guest_image) = guest_file_path("payload image", &payload.image, &guest_dir)?;
        preopens.push(Preopen {
            host: host_dir,
            guest: guest_dir,
        });
        guest_argv.push("--tebako-image".to_string());
        guest_argv.push(format!(
            "{}:{}:{}",
            guest_image,
            payload.slot.wire(),
            payload.mount
        ));
    }

    guest_argv.push("--tebako-entry".to_string());
    guest_argv.push(invocation.entry_argv0.clone());
    guest_argv.extend(invocation.args.iter().cloned());

    let env = vec![(RUNTIME_IMAGE_ENV.to_string(), guest_env_image.clone())];

    Ok(WasmBootPlan {
        module: runtime.module.clone(),
        preopens,
        guest_env_image,
        guest_argv,
        env,
    })
}

/// The wasm-engine seam the native host shim drives.
///
/// The engine binding (wasmtime/wasmer — a dependency the workspace
/// toolchain floor has to admit) implements this trait; the launch
/// sequence below owns the ORDER (every preopen, then the environment,
/// then the module) so a binding cannot quietly skip a preopen or
/// reorder the contract.
pub trait WasmHost {
    /// The engine's own error type.
    type Error;

    /// Preopen the host directory `host` so the guest names it at
    /// `guest` (a POSIX absolute path from [`WasmBootPlan::preopens`]).
    fn preopen_directory(&mut self, host: &Path, guest: &str) -> Result<(), Self::Error>;

    /// Export one environment pair to the guest.
    fn set_env(&mut self, key: &str, value: &str) -> Result<(), Self::Error>;

    /// Instantiate `module` with the complete guest `argv` (argv[0]
    /// included) and run its `_start`; return the guest's exit code.
    fn run_module(&mut self, module: &Path, argv: &[String]) -> Result<i32, Self::Error>;
}

/// Which launch step failed, carrying the engine's own error.
#[derive(Debug)]
pub enum LaunchError<E> {
    /// A preopen call failed.
    Preopen {
        host: PathBuf,
        guest: String,
        source: E,
    },
    /// An environment export failed.
    Env { key: String, source: E },
    /// Module instantiation/execution failed.
    Run { source: E },
}

impl<E: fmt::Display> fmt::Display for LaunchError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchError::Preopen {
                host,
                guest,
                source,
            } => write!(
                f,
                "wasm host: preopen '{}' at '{guest}' failed: {source}",
                host.display()
            ),
            LaunchError::Env { key, source } => {
                write!(f, "wasm host: exporting {key} failed: {source}")
            }
            LaunchError::Run { source } => {
                write!(f, "wasm host: running the module failed: {source}")
            }
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for LaunchError<E> {}

/// Drive a [`WasmHost`] through a [`WasmBootPlan`]: preopen every
/// directory in order, export the environment, then run the module with
/// the spec-17 argv unchanged. Returns the guest's exit code.
pub fn launch<H: WasmHost>(
    plan: &WasmBootPlan,
    host: &mut H,
) -> Result<i32, LaunchError<H::Error>> {
    for preopen in &plan.preopens {
        host.preopen_directory(&preopen.host, &preopen.guest)
            .map_err(|source| LaunchError::Preopen {
                host: preopen.host.clone(),
                guest: preopen.guest.clone(),
                source,
            })?;
    }
    for (key, value) in &plan.env {
        host.set_env(key, value)
            .map_err(|source| LaunchError::Env {
                key: key.clone(),
                source,
            })?;
    }
    host.run_module(&plan.module, &plan.guest_argv)
        .map_err(|source| LaunchError::Run { source })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invocation() -> Invocation {
        Invocation {
            runtime_argv0: "tebako-runtime".to_string(),
            entry_argv0: "hello".to_string(),
            args: vec!["--version".to_string()],
        }
    }

    fn runtime() -> RuntimePair {
        RuntimePair {
            module: PathBuf::from("/store/runtimes/ruby-wasi/tebako-runtime-ruby.wasm"),
            env_image: PathBuf::from("/store/runtimes/ruby-wasi/env.tfs"),
        }
    }

    #[test]
    fn single_payload_maps_preopens_and_passes_spec17_contract_unchanged() {
        let plan = plan_boot(
            &runtime(),
            &[PayloadImage {
                image: PathBuf::from("/store/payloads/hello/1.0.0.tfs"),
                slot: SlotToken::Whole,
                mount: "/".to_string(),
            }],
            &invocation(),
        )
        .unwrap();

        assert_eq!(plan.module, runtime().module);
        assert_eq!(
            plan.preopens,
            vec![
                Preopen {
                    host: PathBuf::from("/store/runtimes/ruby-wasi"),
                    guest: "/tebako/env".to_string(),
                },
                Preopen {
                    host: PathBuf::from("/store/payloads/hello"),
                    guest: "/tebako/payload/0".to_string(),
                },
            ]
        );
        assert_eq!(plan.guest_env_image, "/tebako/env/env.tfs");
        assert_eq!(
            plan.guest_argv,
            vec![
                "tebako-runtime",
                "--tebako-image",
                "/tebako/payload/0/1.0.0.tfs:-:/",
                "--tebako-entry",
                "hello",
                "--version",
            ]
        );
        assert_eq!(
            plan.env,
            vec![(
                "TEBAKO_RUNTIME_IMAGE".to_string(),
                "/tebako/env/env.tfs".to_string()
            )]
        );
    }

    #[test]
    fn payload_order_and_numeric_slots_are_preserved() {
        let plan = plan_boot(
            &runtime(),
            &[
                PayloadImage {
                    image: PathBuf::from("/store/payloads/app/pkg.tpkg"),
                    slot: SlotToken::Numeric(2),
                    mount: "/app".to_string(),
                },
                PayloadImage {
                    image: PathBuf::from("/store/payloads/data/data.tfs"),
                    slot: SlotToken::Whole,
                    mount: "/data/sub".to_string(),
                },
            ],
            &Invocation {
                runtime_argv0: "/runtime".to_string(),
                entry_argv0: "/app/bin/app".to_string(),
                args: vec!["a".to_string(), "--tebako-entry".to_string()],
            },
        )
        .unwrap();

        // Two payload dirs, argv order preserved; each payload's guest
        // directory is its own index.
        assert_eq!(plan.preopens.len(), 3);
        assert_eq!(plan.preopens[1].guest, "/tebako/payload/0");
        assert_eq!(plan.preopens[2].guest, "/tebako/payload/1");
        assert_eq!(
            plan.guest_argv,
            vec![
                "/runtime",
                "--tebako-image",
                "/tebako/payload/0/pkg.tpkg:2:/app",
                "--tebako-image",
                "/tebako/payload/1/data.tfs:-:/data/sub",
                "--tebako-entry",
                "/app/bin/app",
                "a",
                "--tebako-entry",
            ]
        );
    }

    #[test]
    fn no_payloads_is_the_no_image_spec_form() {
        let plan = plan_boot(
            &runtime(),
            &[],
            &Invocation {
                runtime_argv0: "ruby".to_string(),
                entry_argv0: "/main.rb".to_string(),
                args: vec![],
            },
        )
        .unwrap();
        assert_eq!(plan.preopens.len(), 1);
        assert_eq!(plan.guest_argv, vec!["ruby", "--tebako-entry", "/main.rb"]);
    }

    #[test]
    fn relative_host_paths_are_refused_by_name() {
        let err = plan_boot(
            &RuntimePair {
                module: PathBuf::from("relative.wasm"),
                env_image: runtime().env_image,
            },
            &[],
            &invocation(),
        )
        .unwrap_err();
        assert_eq!(
            err,
            PlanError::RelativeHostPath {
                role: "runtime module",
                path: PathBuf::from("relative.wasm")
            }
        );

        let err = plan_boot(
            &RuntimePair {
                module: runtime().module,
                env_image: PathBuf::from("env.tfs"),
            },
            &[],
            &invocation(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            PlanError::RelativeHostPath {
                role: "runtime env image",
                ..
            }
        ));

        let err = plan_boot(
            &runtime(),
            &[PayloadImage {
                image: PathBuf::from("payload.tfs"),
                slot: SlotToken::Whole,
                mount: "/".to_string(),
            }],
            &invocation(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            PlanError::RelativeHostPath {
                role: "payload image",
                ..
            }
        ));
    }

    #[test]
    fn malformed_mounts_are_refused_by_name() {
        for mount in ["app", "C:/app", "/a/../b", ""] {
            let err = plan_boot(
                &runtime(),
                &[PayloadImage {
                    image: PathBuf::from("/store/payloads/hello/x.tfs"),
                    slot: SlotToken::Whole,
                    mount: mount.to_string(),
                }],
                &invocation(),
            )
            .unwrap_err();
            assert_eq!(
                err,
                PlanError::InvalidMount {
                    mount: mount.to_string()
                },
                "mount {mount:?}"
            );
        }
    }

    #[test]
    fn empty_argv0s_are_refused_by_name() {
        let mut inv = invocation();
        inv.runtime_argv0.clear();
        assert_eq!(
            plan_boot(&runtime(), &[], &inv).unwrap_err(),
            PlanError::EmptyRuntimeArgv0
        );
        let mut inv = invocation();
        inv.entry_argv0.clear();
        assert_eq!(
            plan_boot(&runtime(), &[], &inv).unwrap_err(),
            PlanError::EmptyEntryArgv0
        );
    }

    #[derive(Default)]
    struct RecordingHost {
        calls: Vec<String>,
        exit_code: i32,
        fail_preopen: bool,
    }

    impl RecordingHost {
        fn new() -> Self {
            RecordingHost {
                calls: Vec::new(),
                exit_code: 0,
                fail_preopen: false,
            }
        }
    }

    impl WasmHost for RecordingHost {
        type Error = String;

        fn preopen_directory(&mut self, host: &Path, guest: &str) -> Result<(), String> {
            self.calls
                .push(format!("preopen {} -> {}", host.display(), guest));
            if self.fail_preopen {
                return Err("preopen refused".to_string());
            }
            Ok(())
        }

        fn set_env(&mut self, key: &str, value: &str) -> Result<(), String> {
            self.calls.push(format!("env {key}={value}"));
            Ok(())
        }

        fn run_module(&mut self, module: &Path, argv: &[String]) -> Result<i32, String> {
            self.calls
                .push(format!("run {} {}", module.display(), argv.join(" ")));
            Ok(self.exit_code)
        }
    }

    #[test]
    fn launch_preopens_then_exports_then_runs_the_unchanged_contract() {
        let plan = plan_boot(
            &runtime(),
            &[PayloadImage {
                image: PathBuf::from("/store/payloads/hello/1.0.0.tfs"),
                slot: SlotToken::Whole,
                mount: "/".to_string(),
            }],
            &invocation(),
        )
        .unwrap();
        let mut host = RecordingHost::new();
        assert_eq!(launch(&plan, &mut host).unwrap(), 0);
        assert_eq!(
            host.calls,
            vec![
                "preopen /store/runtimes/ruby-wasi -> /tebako/env".to_string(),
                "preopen /store/payloads/hello -> /tebako/payload/0".to_string(),
                "env TEBAKO_RUNTIME_IMAGE=/tebako/env/env.tfs".to_string(),
                format!(
                    "run /store/runtimes/ruby-wasi/tebako-runtime-ruby.wasm {}",
                    plan.guest_argv.join(" ")
                ),
            ]
        );
    }

    #[test]
    fn launch_reports_the_failing_preopen_and_never_runs() {
        let plan = plan_boot(&runtime(), &[], &invocation()).unwrap();
        let mut host = RecordingHost::new();
        host.fail_preopen = true;
        let err = launch(&plan, &mut host).unwrap_err();
        match &err {
            LaunchError::Preopen {
                host,
                guest,
                source,
            } => {
                assert_eq!(host, &PathBuf::from("/store/runtimes/ruby-wasi"));
                assert_eq!(guest, "/tebako/env");
                assert_eq!(source, "preopen refused");
            }
            other => panic!("expected a preopen failure, got {other:?}"),
        }
        assert_eq!(
            host.calls.len(),
            1,
            "never sets env or runs after a failure"
        );
    }
}
