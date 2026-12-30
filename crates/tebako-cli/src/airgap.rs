//! The enforced air-gap mode at the CLI boundary (tebako#1397).
//!
//! `TEBAKO_AIRGAP=1` (and `tebako run --airgap`) denies every network
//! operation for the payload (the jail's `airgap` policy) and refuses any
//! store download, install, or registry action in the CLI itself. The
//! in-process HTTP gate in `tebako-http` is the second line of defense:
//! every fetch path answers the named `AirgapDenied` error when the mode
//! is on, so no code path can slip a download past this preflight.

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;

/// Is the air-gap mode active in the process environment? A malformed
/// `TEBAKO_AIRGAP` is a named usage error — a security mode never guesses.
pub fn active() -> Result<bool, TebakoError> {
    tpkg::jail::airgap_from_env(|k| std::env::var(k).ok())
        .map_err(|e| TebakoError::new(e, EX_USAGE))
}

/// The named air-gap refusal for a store download/install/registry verb.
pub fn refusal(what: &str) -> TebakoError {
    TebakoError::new(
        format!(
            "air-gap mode (TEBAKO_AIRGAP=1) refuses {what}: no store download, install, or registry action is permitted under air-gap mode — unset TEBAKO_AIRGAP, or use a pre-seeded store / an offline bundle"
        ),
        EX_USAGE,
    )
}

/// Refuse the CLI verbs that download, install, or mutate the store/registry
/// under the air-gap mode. `run`, `audit`, `replay`, `compliance`, the
/// offline bundle verbs, and read-only queries stay allowed (they are
/// cache-only or local by construction).
pub fn refuse_store_action(subcommand: &str, rest: &[String]) -> Result<(), TebakoError> {
    let first = rest.first().map(String::as_str);
    let refused = match subcommand {
        "install" => Some("'tebako install'"),
        "update-registries" => Some("'tebako update-registries'"),
        "add-registry" => Some("'tebako add-registry'"),
        "publish" => Some("'tebako publish'"),
        "self-update" => Some("'tebako self-update'"),
        "press" => Some("'tebako press'"),
        "cache" if first == Some("seal") => Some("'tebako cache seal'"),
        "registry" if matches!(first, Some("validate" | "doctor")) => {
            Some("the registry network probe")
        }
        _ => None,
    };
    match refused {
        Some(what) => Err(refusal(what)),
        None => Ok(()),
    }
}
