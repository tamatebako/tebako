//! The `wasi-wasm32` bootstrap form (spec 17 §1a, tebako#1466).
//!
//! A wasm package's bootstrap portion is the **portable bootstrap
//! module** — one `wasm32-wasip1` artifact serving every wasm host,
//! published with the product release as
//! `tebako-bootstrap-<version>-wasi-wasm32` (the release-asset spelling
//! of the `wasm32-wasi` platform, `tpkg::Platform::Wasm32Wasi`). The
//! native host shim (a per-host, engine-linked loader) reads the package
//! trailer and owns the spec-17 handoff; this module is the bootstrap
//! form that rides inside the package and carries the bootstrap's
//! self-description.
//!
//! Like the native `tebako-bootstrap`, the module embeds the marked
//! `artifact-info` card (spec 18 §2.2, spec 19 §7) built from this
//! crate's contract mirrors — era, artifact, version, launcher ABI,
//! spoken contract — so `tebako inspect` and any future press contract
//! check read it from the bytes without executing it. The grammar is
//! shared with the native bootstrap through `tebako-artifact-info`
//! (one owner of the markers and the read path).
//!
//! ## The entry
//!
//! WASI preview1 has no process spawning, so the module cannot hand off
//! to the interpreter itself — the native host shim performs the
//! spec-17 handoff (spec 17 §1a). The module's entry therefore answers
//! the bootstrap's own contract:
//!
//! - `--version` / `--help` — the module's identity and usage, exit 0;
//! - `--contract` — the embedded `artifact-info` card, exit 0;
//! - a bare launch or any loader flag — the named manifest refusal
//!   (exit 65): a bare module has no package to read, and the host shim
//!   owns the loader flags. Never a silent success.

use std::fmt;

pub use tebako_artifact_info::{extract, BLOCK_BEGIN, BLOCK_END, MAX_BLOCK};

/// The artifact name the card carries (the same spelling the native
/// bootstrap's card declares: the wasm form is the bootstrap, not a
/// different artifact class).
pub const ARTIFACT: &str = "tebako-bootstrap";

/// The launcher ABI this bootstrap form speaks (mirror of
/// `tebako-bootstrap`'s `LAUNCHER_ABI`; pinned by a parity test in
/// `tebako-bootstrap` — the size-gated loader and this module share the
/// value, which flows through the artifact-info card).
pub const LAUNCHER_ABI: u32 = 1;

/// The bootstrap↔runtime contract this form speaks (mirror of
/// `tebako-bootstrap`'s `SUPPORTED_CONTRACT`; canonical owner
/// `tebako-resolve::contract::SPOKEN_CONTRACT` — tebako-resolve cannot
/// link into a wasm module, so the value is asserted in parity from the
/// native side).
pub const SUPPORTED_CONTRACT: u32 = 2;

/// The contract era this form speaks (mirror of `tebako-bootstrap`'s
/// `SPOKEN_ERA`; canonical owner `tebako-resolve::contract::SPOKEN_ERA`).
pub const SPOKEN_ERA: u32 = 2;

/// The bootstrap version string (error messages and the card).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Exit code: the named manifest refusal (the bootstrap's own class,
/// `tebako-bootstrap::EX_TEBAKO_MANIFEST`).
pub const EX_TEBAKO_MANIFEST: u8 = 65;

const BLOCK: ([u8; MAX_BLOCK], usize) = tebako_artifact_info::block(
    SPOKEN_ERA,
    ARTIFACT,
    VERSION,
    LAUNCHER_ABI,
    SUPPORTED_CONTRACT,
);

/// The marked block as embedded in the module (`#[used]` — it survives
/// LTO and strip). Only the first `BLOCK.1` bytes carry content.
#[used]
pub static EMBEDDED: [u8; MAX_BLOCK] = BLOCK.0;

/// The artifact-info YAML body (the bytes between the markers).
pub fn yaml() -> &'static str {
    tebako_artifact_info::body(&EMBEDDED, BLOCK.1)
}

/// The platform this bootstrap form serves: the `wasm32-wasi` axis entry
/// and its release-asset spelling, from the single owner
/// (`tpkg::Platform`).
pub fn platform_triplet() -> &'static str {
    tpkg::Platform::Wasm32Wasi.as_triplet()
}

/// The release-asset spelling (`wasi-wasm32`) — the suffix the release
/// publishes the module under.
pub fn release_asset_name() -> &'static str {
    tpkg::Platform::Wasm32Wasi.release_asset_name()
}

/// What one module invocation answered: the exit code and the lines the
/// process surface writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub code: u8,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "exit {}", self.code)
    }
}

fn refuse(message: String) -> Outcome {
    Outcome {
        code: EX_TEBAKO_MANIFEST,
        stdout: None,
        stderr: Some(format!("tebako-bootstrap: {message}")),
    }
}

fn say(text: String) -> Outcome {
    Outcome {
        code: 0,
        stdout: Some(text),
        stderr: None,
    }
}

/// The module's entry: `args[0]` is argv[0], the rest the module's
/// arguments.
pub fn run(args: &[String]) -> Outcome {
    let tail = args.get(1..).unwrap_or(&[]);
    match tail {
        [flag] if flag == "--version" => say(format!(
            "tebako-bootstrap {VERSION} ({})",
            release_asset_name()
        )),
        [flag] if flag == "--help" => say(format!(
            "usage: tebako-bootstrap ({platform})\nThe portable bootstrap module of a wasm package (spec 17 §1a): it carries the bootstrap's artifact-info card; the native wasm host shim reads the package trailer and performs the spec-17 handoff.\nFlags: --version, --help, --contract\n",
            platform = platform_triplet()
        )),
        [flag] if flag == "--contract" => say(yaml().to_string()),
        [] => refuse(format!(
            "no package trailer: the {asset} bootstrap form is a portable module loaded by a native wasm host shim from a package (spec 17 §1a) — a bare module has no package to read",
            asset = release_asset_name()
        )),
        other => refuse(format!(
            "the {asset} bootstrap form takes no loader flags (got {other:?}): the native wasm host shim owns the spec-17 handoff (spec 17 §1a)",
            asset = release_asset_name()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(yaml: &'a str, key: &str) -> Option<&'a str> {
        let prefix = format!("{key}: ");
        yaml.lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .map(|v| v.trim_matches('"'))
    }

    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("tebako-wasm-bootstrap".to_string())
            .chain(args.iter().map(|a| a.to_string()))
            .collect()
    }

    #[test]
    fn the_card_flows_from_the_crate_constants() {
        let yaml = yaml();
        assert_eq!(field(yaml, "schema"), Some("artifact-info"));
        assert_eq!(field(yaml, "schema_version"), Some("1"));
        assert_eq!(
            field(yaml, "era").and_then(|v| v.parse::<u32>().ok()),
            Some(SPOKEN_ERA)
        );
        assert_eq!(field(yaml, "artifact"), Some(ARTIFACT));
        assert_eq!(field(yaml, "version"), Some(VERSION));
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
    fn the_platform_spelling_flows_from_tpkg() {
        assert_eq!(release_asset_name(), "wasi-wasm32");
        assert_eq!(platform_triplet(), "wasm32-wasi");
    }

    #[test]
    fn extract_round_trips_the_embedded_block() {
        assert_eq!(extract(&EMBEDDED), Some(yaml()));
        let mut blob = b"\0asm\x01\x00\x00\x00".to_vec();
        blob.extend_from_slice(&EMBEDDED);
        blob.extend_from_slice(b"package slots and trailer bytes");
        assert_eq!(extract(&blob), Some(yaml()));
        assert_eq!(extract(b"plain bytes with no card"), None);
    }

    #[test]
    fn the_card_survives_a_real_link() {
        // The test binary links this crate's lib the same way the wasm
        // module links it: the markers must be discoverable in the bytes
        // (`#[used]` holds; the release leg's gate re-proves it on the
        // built wasm module).
        let exe = std::env::current_exe().unwrap();
        let bytes = std::fs::read(&exe).unwrap();
        let found = extract(&bytes)
            .unwrap_or_else(|| panic!("no artifact-info block in {}", exe.display()));
        assert_eq!(found, yaml());
    }

    #[test]
    fn version_and_help_answer_named_identity_at_exit_zero() {
        let out = run(&argv(&["--version"]));
        assert_eq!(out.code, 0);
        let text = out.stdout.unwrap();
        assert!(text.contains(VERSION), "{text}");
        assert!(text.contains("wasi-wasm32"), "{text}");

        let out = run(&argv(&["--help"]));
        assert_eq!(out.code, 0);
        let text = out.stdout.unwrap();
        assert!(text.contains("--contract"), "{text}");
        assert!(text.contains("wasm32-wasi"), "{text}");
    }

    #[test]
    fn contract_prints_the_embedded_card() {
        let out = run(&argv(&["--contract"]));
        assert_eq!(out.code, 0);
        assert_eq!(out.stdout.as_deref(), Some(yaml()));
    }

    #[test]
    fn a_bare_launch_is_the_named_manifest_refusal() {
        let out = run(&argv(&[]));
        assert_eq!(out.code, EX_TEBAKO_MANIFEST);
        assert!(out.stdout.is_none());
        let err = out.stderr.unwrap();
        assert!(err.contains("tebako-bootstrap:"), "{err}");
        assert!(err.contains("wasi-wasm32"), "{err}");
        assert!(err.contains("no package trailer"), "{err}");
    }

    #[test]
    fn loader_flags_are_refused_by_name_never_silently_accepted() {
        let out = run(&argv(&["--tebako-image", "/app.tfs:-:/__tfs__"]));
        assert_eq!(out.code, EX_TEBAKO_MANIFEST);
        let err = out.stderr.unwrap();
        assert!(err.contains("host shim"), "{err}");
        assert!(err.contains("spec 17"), "{err}");
    }
}
