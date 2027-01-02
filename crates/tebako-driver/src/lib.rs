//! The spec-17 runtime driver (language-agnostic).
//!
//! Linked into every tebako runtime executable, the driver performs the
//! loader-side half of the launcher handoff BEFORE the interpreter starts:
//!
//! ```text
//! <runtime> --tebako-image <self|image-path>:<slot|->:<mount> ...
//!           --tebako-entry <argv0> <user args...>
//! ```
//!
//! - the **env image** (`TEBAKO_RUNTIME_IMAGE`) mounts whole at the
//!   runtime root the interpreter was compiled against — a bare `.tfs`,
//!   or the slot form `<package-path>:<slot>` (spec 23 §13.1: the carried
//!   pair's env image riding INSIDE the stitched package);
//! - each **payload triple** mounts its image: a bare file whole (slot `0`
//!   ≡ `-`), or a package file's trailer-described slot region;
//! - `TEBAKO_JAIL` is parsed and installed (after the mounts — the mount
//!   family's image read is itself policy-gated once a policy is active);
//! - argv is rewritten to `[<original argv0>, <entry resolved in the VFS>,
//!   <user args…>]` — the program name stays at index 0 so the
//!   interpreter takes the entry as its script.
//!
//! Any failure unmounts everything and returns a named error carrying the
//! loader's exit codes (spec 06 §4): never a partial mount, never a
//! crash. The interpreter's `main` calls [`ffi::tebako_driver_boot`]
//! first and continues with the rewritten argv on success.
//!
//! This crate is the Rust successor of the v1 C++ `tebako-main` driver:
//! no embedded-image knowledge (the image era), no `/local/stub.rb`
//! convention, multi-mount by construction.
//!
//! The driver executes in one of two patterns (spec 17 §6, spec 29):
//! LINKED into the interpreter exe (factory-built runtimes — [`ffi`]
//! entries) or as the WRAPPER exe for repacked runtimes ([`wrapper`] —
//! the `tebako-runtime-launcher` binary crate is the pattern's one
//! home). The wire and the boot are identical; only the handoff target
//! differs (an in-process interpreter vs an exec'd one).

#![deny(unsafe_code)]

pub mod alias;
pub(crate) mod cgroup;
pub mod driver;
pub mod env_scrub;
pub(crate) mod exe_shape;
pub mod exec_cache;
pub mod ffi;
pub mod handoff;
pub(crate) mod hardened;
pub mod injection;
pub mod layout;
pub mod layout_grants;
pub mod lazy;
pub mod materialize;
pub(crate) mod netns;
pub mod on_runtime;
pub mod path_env;
pub(crate) mod quota;
pub(crate) mod resources;
pub mod spawn;
pub mod wrapper;

pub use driver::{
    boot, boot_with_mount_modes, BootOutcome, DriverError, Env, MountModes, OwnTrailer, ProcessEnv,
};
pub use handoff::{Handoff, ImageSource, ImageSpec, SlotRef};
pub use wrapper::{BootAction, Launch};

/// The tfs context and the process env are process-global: unit tests
/// that mount, unmount, or mutate the process env serialize on this
/// lock (each integration-test binary carries its own file-local LOCK —
/// the same pattern, one process each).
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The bootstrap↔runtime contract semantics this driver implements
/// (spec 06 §6): spec 17's widened grammar — image-path triples,
/// bare-file slot tokens (`0` ≡ `-`), env-image-first multi-mount, and
/// direct `--tebako-entry` execution. Compiled into the runtime and
/// declared in its release manifest; the loader refuses anything newer.
pub const TEBAKO_CONTRACT_VERSION: u32 = 2;

// The loader's named exit codes (spec 06 §4) the driver reports with.
pub(crate) const EX_TEBAKO_MANIFEST: i32 = 65;
pub(crate) const EX_TEBAKO_UNAVAILABLE: i32 = 69;
// spec 06 §4's sha256-mismatch code — the driver's class-R verification
// failure (a tampered/corrupt materialized copy; spec 22 §4 Rule R3).
pub(crate) const EX_TEBAKO_SHA: i32 = 70;
pub(crate) const EX_TEBAKO_JAIL: i32 = 73;
pub(crate) const EX_TEBAKO_IO: i32 = 74;
// spec 18 §7: the env-image layout check (C3) — the driver's own code,
// the 65–76 loader allocation untouched.
pub(crate) const EX_TEBAKO_LAYOUT: i32 = 78;
