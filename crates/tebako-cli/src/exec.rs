//! `tebako exec --mount <slice>:<guest-path>[:ro] [--jail <spec>] --
//! <cmd> [args...]` (spec 07 §8 tier 1; spec 17 §2.1; tebako#1454): run
//! ANY dynamic binary with the declared slices mounted through the
//! preload interposition shim — the data-payload convenience.
//!
//! The launch itself is `tfs-cli`'s ONE preload exec path
//! ([`tfs_cli::cmd_exec`]: the shim lookup, the mount-spec parse, the
//! jail bind and the child env contract). This module only supplies the
//! `--mount` spelling — never a second launcher.

use crate::error::TebakoError;

/// Launch `cmd` with each `--mount` slice exposed at its guest path via
/// the preload shim. On success the process is replaced (never returns).
/// Option-order and path canonicalization follow `tfs exec`; a `:rw`
/// access is the mount grammar's named refusal, and a mount point no
/// slice can satisfy fails before the child is created.
pub fn exec_mounted(
    mounts: &[String],
    jail: Option<&str>,
    cmd: &[String],
) -> Result<(), TebakoError> {
    let options = tfs_cli::ExecOptions {
        images: mounts.to_vec(),
        jail: jail.map(|s| s.to_string()),
        compose: None,
        cmd: cmd.to_vec(),
    };
    tfs_cli::cmd_exec(&options).map_err(|(msg, code)| TebakoError::new(msg, code))
}
