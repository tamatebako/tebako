//! Store resolution for the wasm host form (spec 17 §1a, spec 05 §3).
//!
//! The host shim resolves the portable `wasm32-wasi` runtime pair from
//! the same machine store a native boot reads — "the same resolution,
//! store layout, and trust machinery as a native boot — nothing forks"
//! (spec 17 §1a). The store entry's platform suffix is the release-asset
//! spelling (`wasi-wasm32`, spec 03 §3); the scan itself is
//! `tpkg::runtime_store`'s (the grammar's single owner), parameterized
//! by platform so the host platform's entries stay invisible to a wasm
//! resolution and vice versa.
//!
//! Cache-only: resolution never downloads (`tebako install` is the
//! explicit verb; spec 05 §3's store discipline). A missing or
//! image-less entry is a named refusal, never a guess.

use std::fmt;
use std::path::{Path, PathBuf};

use tpkg::Platform;

use crate::RuntimePair;

/// A refused store resolution — every refusal names the offending input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// The runtime constraint does not parse (spec 03's grammar).
    InvalidConstraint {
        engine: String,
        constraint: String,
        detail: String,
    },
    /// No cached `wasi-wasm32` runtime of `engine` satisfies the
    /// constraint (the caller installs one first — resolution never
    /// downloads).
    NoCachedRuntime { engine: String, constraint: String },
    /// The entry carries the module but no verified env image (the
    /// `.tfs` plus its `.sha256` marker) — a wasm runtime pair is two
    /// artifacts, so an entry without both cannot boot.
    MissingEnvImage { entry: PathBuf },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::InvalidConstraint {
                engine,
                constraint,
                detail,
            } => write!(
                f,
                "wasm runtime store: the {engine} constraint '{constraint}' is malformed: {detail}"
            ),
            ResolveError::NoCachedRuntime { engine, constraint } => write!(
                f,
                "wasm runtime store: no cached {engine} runtime for wasi-wasm32 satisfies '{constraint}' — install one first (`tebako install`), a shim resolves cache-only"
            ),
            ResolveError::MissingEnvImage { entry } => write!(
                f,
                "wasm runtime store: the cached entry '{}' has no verified env image (.tfs + .sha256) — a wasi runtime pair is the module plus its env image (spec 03 §3)",
                entry.display()
            ),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Resolve the newest cached `wasi-wasm32` runtime pair of `engine`
/// satisfying `constraint` under `home` (`$TEBAKO_HOME`).
///
/// The newest-compatible pick is `tpkg::runtime_store::newest_compatible`
/// (the native boot's tie-break: language version, then tebako version);
/// the entry's module is the cached "exe" asset and its env image is the
/// image the store scan verified (`.tfs` + `.sha256` sidecar present).
pub fn resolve_wasm_pair(
    home: &Path,
    engine: &str,
    constraint: &str,
) -> Result<RuntimePair, ResolveError> {
    let parsed = tpkg::versions::parse_constraint(constraint).map_err(|e| {
        ResolveError::InvalidConstraint {
            engine: engine.to_string(),
            constraint: constraint.to_string(),
            detail: e.to_string(),
        }
    })?;
    let platform = Platform::Wasm32Wasi.release_asset_name();
    let cached = tpkg::runtime_store::scan_cached_for_platform(home, engine, platform);
    let hit = tpkg::runtime_store::newest_compatible(&cached, &parsed).ok_or_else(|| {
        ResolveError::NoCachedRuntime {
            engine: engine.to_string(),
            constraint: constraint.to_string(),
        }
    })?;
    let env_image = hit.image.ok_or(ResolveError::MissingEnvImage {
        entry: hit.dir.clone(),
    })?;
    Ok(RuntimePair {
        module: hit.exe,
        env_image,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_entry(home: &Path, engine: &str, lv: &str, ver: &str, with_image: bool) -> PathBuf {
        let platform = Platform::Wasm32Wasi.release_asset_name();
        let dir = home
            .join("runtimes")
            .join(format!("{engine}-{lv}-{ver}-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        let module = format!("tebako-runtime-{ver}-{lv}-{platform}");
        std::fs::write(dir.join(&module), b"wasm-module").unwrap();
        if with_image {
            let image = format!("tebako-runtime-{ver}-{lv}-{platform}.tfs");
            std::fs::write(dir.join(&image), b"env-image").unwrap();
            std::fs::write(dir.join(format!("{image}.sha256")), b"deadbeef").unwrap();
        }
        dir
    }

    #[test]
    fn resolves_the_newest_compatible_wasm_pair_from_the_store() {
        let tmp = tempfile::tempdir().unwrap();
        fixture_entry(tmp.path(), "ruby", "3.4.1", "2.8.112", true);
        let dir = fixture_entry(tmp.path(), "ruby", "3.4.9", "2.8.112", true);
        let pair = resolve_wasm_pair(tmp.path(), "ruby", ">= 3.4, < 4.0").unwrap();
        assert_eq!(
            pair.module,
            dir.join("tebako-runtime-2.8.112-3.4.9-wasi-wasm32")
        );
        assert_eq!(
            pair.env_image,
            dir.join("tebako-runtime-2.8.112-3.4.9-wasi-wasm32.tfs")
        );
    }

    #[test]
    fn a_host_platform_entry_is_invisible_to_the_wasm_resolver() {
        let tmp = tempfile::tempdir().unwrap();
        let host_platform = tpkg::Platform::host().release_asset_name();
        let dir = tmp
            .path()
            .join("runtimes")
            .join(format!("ruby-3.4.9-2.8.112-{host_platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("tebako-runtime-2.8.112-3.4.9-{host_platform}")),
            b"native-exe",
        )
        .unwrap();
        assert_eq!(
            resolve_wasm_pair(tmp.path(), "ruby", ">= 3.0").unwrap_err(),
            ResolveError::NoCachedRuntime {
                engine: "ruby".to_string(),
                constraint: ">= 3.0".to_string(),
            }
        );
    }

    #[test]
    fn an_image_less_entry_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = fixture_entry(tmp.path(), "ruby", "3.4.1", "2.8.112", false);
        assert_eq!(
            resolve_wasm_pair(tmp.path(), "ruby", ">= 3.0").unwrap_err(),
            ResolveError::MissingEnvImage { entry: dir }
        );
    }

    #[test]
    fn a_malformed_constraint_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let err = resolve_wasm_pair(tmp.path(), "ruby", ">>= nope").unwrap_err();
        match err {
            ResolveError::InvalidConstraint {
                engine, constraint, ..
            } => {
                assert_eq!(engine, "ruby");
                assert_eq!(constraint, ">>= nope");
            }
            other => panic!("expected InvalidConstraint, got {other:?}"),
        }
    }
}
