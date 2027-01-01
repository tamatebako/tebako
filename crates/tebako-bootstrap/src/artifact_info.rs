//! The bootstrap's embedded self-description (spec 18 §2.2, scenario
//! S38): a marked `artifact-info.yaml` block compiled into the binary,
//! so a reader (`tebako inspect`, a press) can learn the binary's
//! contract set — era, version, launcher ABI, spoken contract — WITHOUT
//! executing it, and refuse an era-1 bootstrap (a binary with no block
//! declares nothing; undeclared = pre-era).
//!
//! The block grammar (markers, layout, read path) is owned by
//! `tebako-artifact-info` — the single owner every bootstrap form
//! shares (the portable wasi bootstrap module embeds the same grammar).
//! The values are assembled at compile time from this crate's own
//! constants ([`crate::SPOKEN_ERA`], [`crate::LAUNCHER_ABI`],
//! [`crate::SUPPORTED_CONTRACT`], `CARGO_PKG_VERSION`) — SSOT: the
//! values flow, nothing is hand-copied. `#[used]` keeps the block
//! through LTO and `strip`; readers scan the artifact's bytes for the
//! markers ([`extract`]).
//!
//! Note on the spec's "appended by the build": cargo has no post-link
//! hook, so the block rides the binary's read-only data instead of a
//! post-build append — same bytes discoverable by the same marker scan,
//! zero build plumbing. The release pipeline may additionally append it
//! (the markers make both placements readable); nothing downstream
//! re-authors it.

pub use tebako_artifact_info::{extract, BLOCK_BEGIN, BLOCK_END, MAX_BLOCK};

use crate::{LAUNCHER_ABI, SPOKEN_ERA, SUPPORTED_CONTRACT};

const BLOCK: ([u8; MAX_BLOCK], usize) = tebako_artifact_info::block(
    SPOKEN_ERA,
    "tebako-bootstrap",
    env!("CARGO_PKG_VERSION"),
    LAUNCHER_ABI,
    SUPPORTED_CONTRACT,
);

/// The marked block as embedded in the binary (`#[used]` — it survives
/// LTO and strip). Only the first `BLOCK.1` bytes carry content.
#[used]
pub static EMBEDDED: [u8; MAX_BLOCK] = BLOCK.0;

/// The artifact-info YAML body (the bytes between the markers), for
/// programmatic consumers — the binary itself and tests.
pub fn yaml() -> &'static str {
    tebako_artifact_info::body(&EMBEDDED, BLOCK.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EX_TEBAKO_MANIFEST;

    fn field<'a>(yaml: &'a str, key: &str) -> Option<&'a str> {
        let prefix = format!("{key}: ");
        yaml.lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .map(|v| v.trim_matches('"'))
    }

    #[test]
    fn the_yaml_flows_from_the_crate_constants() {
        let yaml = yaml();
        assert_eq!(field(yaml, "schema"), Some("artifact-info"));
        assert_eq!(field(yaml, "schema_version"), Some("1"));
        assert_eq!(
            field(yaml, "era").and_then(|v| v.parse::<u32>().ok()),
            Some(SPOKEN_ERA)
        );
        assert_eq!(field(yaml, "artifact"), Some("tebako-bootstrap"));
        assert_eq!(field(yaml, "version"), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(
            field(yaml, "launcher_abi").and_then(|v| v.parse::<u32>().ok()),
            Some(LAUNCHER_ABI)
        );
        assert_eq!(
            field(yaml, "contract_version").and_then(|v| v.parse::<u32>().ok()),
            Some(SUPPORTED_CONTRACT)
        );
    }

    #[test]
    fn extract_round_trips_the_embedded_block() {
        assert_eq!(extract(&EMBEDDED), Some(yaml()));
        // markers survive arbitrary surrounding bytes (a stitched package
        // prefixes the bootstrap with nothing and appends slots + a
        // trailer; a release append would suffix)
        let mut blob = b"MZ fake exe bytes".to_vec();
        blob.extend_from_slice(&EMBEDDED);
        blob.extend_from_slice(b"trailing trailer bytes");
        assert_eq!(extract(&blob), Some(yaml()));
        // no block → the era-1 signal
        assert_eq!(extract(b"plain old era-1 binary"), None);
    }

    #[test]
    fn the_block_survives_a_real_link() {
        // The strongest available proof short of the release build: this
        // very test binary links the crate — the markers must be
        // discoverable in its bytes (#[used] holds under the default
        // profile; the release profile adds fat LTO and the CI size gate
        // re-proves it there).
        let exe = std::env::current_exe().unwrap();
        let bytes = std::fs::read(&exe).unwrap();
        let found = extract(&bytes).unwrap_or_else(|| {
            panic!("no artifact-info block in {}", exe.display());
        });
        assert_eq!(found, yaml());
    }

    #[test]
    fn the_wasi_module_card_mirrors_this_crates_contract_constants() {
        // The portable wasi bootstrap module (crates/tebako-wasm-bootstrap)
        // cannot link tebako-resolve (gix/reqwest/rustls do not build for
        // wasm32-wasip1), so its contract values are mirrors; this parity
        // pin fails the native side when either drifts.
        assert_eq!(tebako_wasm_bootstrap::ARTIFACT, "tebako-bootstrap");
        assert_eq!(tebako_wasm_bootstrap::SPOKEN_ERA, SPOKEN_ERA);
        assert_eq!(tebako_wasm_bootstrap::LAUNCHER_ABI, LAUNCHER_ABI);
        assert_eq!(
            tebako_wasm_bootstrap::SUPPORTED_CONTRACT,
            SUPPORTED_CONTRACT
        );
        assert_eq!(
            tebako_wasm_bootstrap::EX_TEBAKO_MANIFEST,
            EX_TEBAKO_MANIFEST
        );
        assert_eq!(tebako_wasm_bootstrap::VERSION, env!("CARGO_PKG_VERSION"));
    }
}
