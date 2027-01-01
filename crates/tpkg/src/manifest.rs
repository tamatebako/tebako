//! The payload manifest: the in-image self-description every payload
//! carries at [`PAYLOAD_MANIFEST_PATH`] (spec 03 — IDENTITY + PROVIDES +
//! DEPENDS on a common provenance/trust layer).
//!
//! Unlike the trailer (see the crate docs), the payload manifest is
//! **authored YAML**, never JSON (owner rule), versioned by
//! `identity.schema_version` ([`PAYLOAD_SCHEMA_VERSION`]) and pinned by the
//! JSON Schema in `schema/tpkg-manifest-v1.schema.json`. The three tiers do
//! not duplicate authority: this in-image manifest is the rich layer, the
//! trailer stays minimal and REFERENCES manifests by image digest, and the
//! registry mirrors only resolution-relevant fields.
//!
//! Reading is two-step, mirroring the trailer's parse-then-validate
//! discipline: [`PayloadManifest::from_yaml`] does both (serde structure,
//! then [`PayloadManifest::validate`] semantics). Unknown keys are
//! tolerated at every section level for forward compatibility; only
//! `identity.annotations` is guaranteed lossless (free-form k/v, preserved
//! on round-trip).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

/// Well-known in-image path of the payload manifest (spec 03 §1).
pub const PAYLOAD_MANIFEST_PATH: &str = "/__tpkg__/manifest.yaml";

/// The env-image layout declaration's in-image path RELATIVE to the
/// runtime root (spec 18 C3 — `/lib/tebako/layout.yaml` once mounted).
/// THE SINGLE OWNER: the driver (tebako-driver::layout re-exports it) and
/// the install-time runtime-own surface (tebako-cli::engine) both flow it
/// from here (spec 00 §10 — an in-image layout path never gets a second
/// hand-written copy).
pub const LAYOUT_IMAGE_PATH: &str = "lib/tebako/layout.yaml";

/// The only `identity.schema_version` this implementation reads and writes.
pub const PAYLOAD_SCHEMA_VERSION: u32 = 1;

/// The highest `identity.schema_minor` this implementation reads and
/// writes (spec 18 §3's additive counter) — the code-side mirror of
/// `docs/spec/schemas/payload-manifest.yaml`'s `schema_minor:` head,
/// kept in sync in the same PR (the schema file owns the grammar).
/// Within one MAJOR a reader TOLERATES a newer minor on a clean parse
/// (unknown keys change nothing it does); the counter's diagnostic use
/// is the parse-FAILURE path, where a declared minor above this one is
/// the difference between "the payload speaks a newer schema" and "the
/// payload is corrupt" (tebako#536).
pub const PAYLOAD_SCHEMA_MINOR: u32 = 22;

/// Error returned by payload-manifest operations.
///
/// Deliberately separate from [`crate::TpkgError`]: `TpkgError`'s codes are
/// 1:1 with the C implementation's `TPKG_ERR_*` values and the payload
/// manifest has no C counterpart.
#[derive(Debug)]
pub enum ManifestError {
    /// YAML parse/serialize failure (structural — the document does not
    /// match the serde model).
    Yaml(serde_norway::Error),
    /// Semantic validation failure (`validate()`).
    Invalid(&'static str),
    /// Semantic validation failure carrying a formatted reason (the
    /// constraint-grammar errors name the offending source string —
    /// versions.rs is the only producer).
    InvalidOwned(String),
    /// The `capabilities.host` jail block failed its own validation
    /// (spec 08 §4 — the reason travels with the jail error).
    Jail(crate::jail::JailError),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Yaml(e) => write!(f, "payload manifest yaml error: {e}"),
            ManifestError::Invalid(m) => write!(f, "invalid payload manifest: {m}"),
            ManifestError::InvalidOwned(m) => write!(f, "invalid payload manifest: {m}"),
            ManifestError::Jail(e) => write!(f, "invalid payload manifest capabilities.host: {e}"),
        }
    }
}

impl std::error::Error for ManifestError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ManifestError::Yaml(e) => Some(e),
            ManifestError::Invalid(_) | ManifestError::InvalidOwned(_) => None,
            ManifestError::Jail(e) => Some(e),
        }
    }
}

impl From<serde_norway::Error> for ManifestError {
    fn from(e: serde_norway::Error) -> ManifestError {
        ManifestError::Yaml(e)
    }
}

// ---------------------------------------------------------------------
// Platform axis (spec 03 §3)
// ---------------------------------------------------------------------

/// One platform of the locked vcpkg-triplet axis.
///
/// The SINGLE owner of the triplet ↔ release-asset-name mapping (spec 03
/// §3): dispatcher, release tooling and registry all consume this mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Platform {
    Aarch64Macos,
    X86_64Macos,
    X86_64LinuxGnu,
    Aarch64LinuxGnu,
    X86_64LinuxMusl,
    Aarch64LinuxMusl,
    X86_64WindowsUcrt,
    Aarch64WindowsUcrt,
    /// The WASI preview1 target (spec 03 §3): a pure-language payload's
    /// one artifact for every wasm host. Carries no C-backed backend
    /// (tfs is LimniFS-only under wasm32-wasip1) and is never a native
    /// host (`Platform::host()` names it only when compiled for
    /// `wasm32-wasip1`).
    Wasm32Wasi,
}

impl Platform {
    /// Every variant.
    pub const ALL: [Platform; 9] = [
        Platform::Aarch64Macos,
        Platform::X86_64Macos,
        Platform::X86_64LinuxGnu,
        Platform::Aarch64LinuxGnu,
        Platform::X86_64LinuxMusl,
        Platform::Aarch64LinuxMusl,
        Platform::X86_64WindowsUcrt,
        Platform::Aarch64WindowsUcrt,
        Platform::Wasm32Wasi,
    ];

    /// The vcpkg-form triplet (`aarch64-macos`, `x86_64-linux-gnu`, …).
    pub fn as_triplet(self) -> &'static str {
        match self {
            Platform::Aarch64Macos => "aarch64-macos",
            Platform::X86_64Macos => "x86_64-macos",
            Platform::X86_64LinuxGnu => "x86_64-linux-gnu",
            Platform::Aarch64LinuxGnu => "aarch64-linux-gnu",
            Platform::X86_64LinuxMusl => "x86_64-linux-musl",
            Platform::Aarch64LinuxMusl => "aarch64-linux-musl",
            Platform::X86_64WindowsUcrt => "x86_64-windows-ucrt",
            Platform::Aarch64WindowsUcrt => "aarch64-windows-ucrt",
            Platform::Wasm32Wasi => "wasm32-wasi",
        }
    }

    /// Parse a vcpkg-form triplet (`None` for strings outside the axis).
    pub fn from_triplet(triplet: &str) -> Option<Platform> {
        Platform::ALL
            .iter()
            .copied()
            .find(|p| p.as_triplet() == triplet)
    }

    /// The release-asset-name form (`macos-arm64`, `linux-gnu-x86_64`,
    /// `windows-ucrt64`, …) — the suffix used in published artifact names,
    /// matching `tebako-bootstrap`'s `platform_string()`.
    pub fn release_asset_name(self) -> &'static str {
        match self {
            Platform::Aarch64Macos => "macos-arm64",
            Platform::X86_64Macos => "macos-x86_64",
            Platform::X86_64LinuxGnu => "linux-gnu-x86_64",
            Platform::Aarch64LinuxGnu => "linux-gnu-arm64",
            Platform::X86_64LinuxMusl => "linux-musl-x86_64",
            Platform::Aarch64LinuxMusl => "linux-musl-arm64",
            Platform::X86_64WindowsUcrt => "windows-ucrt64",
            Platform::Aarch64WindowsUcrt => "windows-ucrt-arm64",
            Platform::Wasm32Wasi => "wasi-wasm32",
        }
    }

    /// Parse a release-asset name (`None` for names outside the axis).
    pub fn from_release_asset_name(name: &str) -> Option<Platform> {
        Platform::ALL
            .iter()
            .copied()
            .find(|p| p.release_asset_name() == name)
    }

    /// The per-platform shard-tag segment (spec 36 §6): the trailing
    /// segment of a `v<tebako>-<engine><line>-<segment>` shard release
    /// tag. One shard release carries every arch leg of its platform
    /// group (`macos` serves x86_64 + arm64 alike).
    pub fn shard_tag_segment(self) -> &'static str {
        match self {
            Platform::X86_64LinuxGnu | Platform::Aarch64LinuxGnu => "linux-gnu",
            Platform::X86_64LinuxMusl | Platform::Aarch64LinuxMusl => "linux-musl",
            Platform::Aarch64Macos | Platform::X86_64Macos => "macos",
            Platform::X86_64WindowsUcrt | Platform::Aarch64WindowsUcrt => "windows",
            Platform::Wasm32Wasi => "wasi",
        }
    }

    /// The Platform of the compile target — the single owner of host
    /// detection. Every "what platform am I" question (bootstrap, shim,
    /// cli) delegates here; unsupported targets fail to compile.
    pub fn host() -> Platform {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return Platform::Aarch64Macos;
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        return Platform::X86_64Macos;
        #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
        return Platform::X86_64LinuxGnu;
        #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"))]
        return Platform::Aarch64LinuxGnu;
        #[cfg(all(target_os = "linux", target_env = "musl", target_arch = "x86_64"))]
        return Platform::X86_64LinuxMusl;
        #[cfg(all(target_os = "linux", target_env = "musl", target_arch = "aarch64"))]
        return Platform::Aarch64LinuxMusl;
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        return Platform::X86_64WindowsUcrt;
        #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
        return Platform::Aarch64WindowsUcrt;
        #[cfg(all(target_os = "wasi", target_arch = "wasm32"))]
        return Platform::Wasm32Wasi;
        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"),
            all(target_os = "linux", target_env = "gnu", target_arch = "aarch64"),
            all(target_os = "linux", target_env = "musl", target_arch = "x86_64"),
            all(target_os = "linux", target_env = "musl", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "aarch64"),
            all(target_os = "wasi", target_arch = "wasm32")
        )))]
        compile_error!("unsupported platform (outside the supported platform-triplet axis)");
    }
}

/// The per-platform shard-tag vocabulary (spec 36 §6): the trailing
/// segment set of a `v<tebako>-<engine><line>-<segment>` shard release
/// tag. ONE owner — the factories publish under it, the loaders derive
/// from it; never a second spelling anywhere.
pub const SHARD_TAG_SEGMENTS: [&str; 5] = ["linux-gnu", "linux-musl", "macos", "windows", "wasi"];

/// The shard segment a release tag carries (`v0.17.1-ruby3.3-windows`
/// → `windows`), `None` when the tag ends outside the vocabulary — an
/// opaque tag (`v2.5.1`), a line shard (`v0.17.0-ruby3.4`), or a
/// monolith (`v0.16.28`) is never rewritten.
pub fn shard_tag_segment_of(tag: &str) -> Option<&'static str> {
    SHARD_TAG_SEGMENTS
        .iter()
        .copied()
        .find(|s| tag.strip_suffix(s).is_some_and(|head| head.ends_with('-')))
}

/// The tag with its shard segment substituted for `host`'s:
/// `v0.17.1-ruby3.3-windows` on a macOS host → `v0.17.1-ruby3.3-macos`.
/// A registry's version-level `release.ref` names any one published
/// shard of the version (spec 36 §6); the reader's own platform segment
/// replaces it. `None` when the tag carries no shard segment — verbatim
/// is correct.
pub fn shard_tag_substitute(tag: &str, host: Platform) -> Option<String> {
    let segment = shard_tag_segment_of(tag)?;
    let head = &tag[..tag.len() - segment.len()];
    Some(format!("{head}{}", host.shard_tag_segment()))
}

/// The per-platform shard tag of a line-level pin (`v0.17.1-ruby3.3` +
/// a macOS host → `v0.17.1-ruby3.3-macos`). Caller-gated on the ≥ 0.17
/// era — a ≤ 0.16 monolithic tag has no shard to name.
pub fn shard_tag_append(tag: &str, host: Platform) -> String {
    format!("{tag}-{}", host.shard_tag_segment())
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_triplet())
    }
}

impl FromStr for Platform {
    type Err = ManifestError;
    fn from_str(s: &str) -> Result<Platform, ManifestError> {
        Platform::from_triplet(s).ok_or(ManifestError::Invalid("unknown platform triplet"))
    }
}

impl Serialize for Platform {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_triplet())
    }
}

impl<'de> Deserialize<'de> for Platform {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Platform, D::Error> {
        let s = String::deserialize(d)?;
        Platform::from_triplet(&s)
            .ok_or_else(|| serde::de::Error::custom(format_args!("unknown platform triplet {s:?}")))
    }
}

/// The `platforms` axis (spec 03 §3): EITHER `"universal"` OR an explicit
/// triplet list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Platforms {
    /// Pure-ruby / data payloads: runs anywhere.
    Universal,
    /// Explicit vcpkg-form triplet list.
    Triplets(Vec<Platform>),
}

impl Platforms {
    fn validate(&self) -> Result<(), ManifestError> {
        if let Platforms::Triplets(ts) = self {
            if ts.is_empty() {
                return Err(ManifestError::Invalid(
                    "platforms list must not be empty (use \"universal\")",
                ));
            }
            check_platforms(ts)?;
        }
        Ok(())
    }

    /// True when this coverage declaration covers `platform` (universal
    /// covers everything). The compose document's `platforms:` coverage
    /// assertion (spec 23 §13.3) and the lock's per-host digest-pin lookup
    /// both phrase their checks in terms of this.
    pub fn covers(&self, platform: Platform) -> bool {
        match self {
            Platforms::Universal => true,
            Platforms::Triplets(ts) => ts.contains(&platform),
        }
    }
}

/// Shared triplet-list checks (app `platforms`, toolkit-dep `triplets`).
fn check_platforms(ts: &[Platform]) -> Result<(), ManifestError> {
    let mut seen = ts.to_vec();
    seen.sort();
    if seen.windows(2).any(|w| w[0] == w[1]) {
        return Err(ManifestError::Invalid("duplicate platform triplet"));
    }
    Ok(())
}

impl Serialize for Platforms {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Platforms::Universal => s.serialize_str("universal"),
            Platforms::Triplets(ts) => ts.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for Platforms {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Platforms, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Str(String),
            List(Vec<Platform>),
        }
        match Repr::deserialize(d)? {
            Repr::Str(s) if s == "universal" => Ok(Platforms::Universal),
            Repr::Str(s) => Err(serde::de::Error::custom(format_args!(
                "platforms must be \"universal\" or a triplet list, got {s:?}"
            ))),
            Repr::List(ts) => Ok(Platforms::Triplets(ts)),
        }
    }
}

// ---------------------------------------------------------------------
// Version constraint grammar
// ---------------------------------------------------------------------

/// A version constraint (`constraint:`), validated at construction.
///
/// The grammar is deliberately NOT cargo-semver: spec 03 mixes cargo-style
/// ranges (`">= 3.3, < 5.0"`), ruby-style abi lines (`"~> 3.3.0"`) and
/// datever (`">= 2024.1"`). v1 is **parse-only** — the type guarantees the
/// grammar, evaluation against concrete versions lands with the resolver
/// (spec 05). Grammar:
///
/// ```text
/// constraint := clause ("," clause)*
/// clause     := op? version
/// op         := ">=" | "<=" | "~>" | ">" | "<" | "!=" | "="
/// version    := component ("." component){0,3}   # 1..=4 components
/// component  := digits ["-" label]               # label: [0-9A-Za-z-]+
/// ```
///
/// The optional `-label` suffix (payload-manifest schema_minor 12) is the
/// variant-line shape versions already carry (spec 05 §5's ordering
/// rules) — it lets an exact pin NAME a base/runtime line
/// (`= 1.16.9-ruby4.0`, spec 03 §2.8's binding rule against a line-split
/// base). Matching semantics (suffix-exact equality, `compare()` ordering,
/// numeric-core pessimistic bounds) are spec 05 §5's, owned by
/// `tpkg::versions`.
///
/// The original string is kept verbatim (lossless round-trip).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Constraint(String);

impl Constraint {
    /// Parse and validate a constraint string.
    pub fn new(s: &str) -> Result<Constraint, ManifestError> {
        check_constraint(s)?;
        Ok(Constraint(s.to_string()))
    }

    /// The constraint exactly as authored.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// True when the constraint is ONE exact-pin clause (`= x.y.z`, or
    /// the bare-version spelling, which the grammar reads as exact-match)
    /// — spec 03 §2.8's binding rule for a gem-closure slice. This is a
    /// grammar-level question; matching semantics live in `versions`.
    pub fn is_exact_pin(&self) -> bool {
        let s = self.0.trim();
        if s.contains(',') {
            return false;
        }
        s.starts_with('=') || s.bytes().next().is_some_and(|b| b.is_ascii_digit())
    }
}

fn check_constraint(s: &str) -> Result<(), ManifestError> {
    const OPS: [&str; 7] = [">=", "<=", "~>", ">", "<", "!=", "="];
    if s.trim().is_empty() {
        return Err(ManifestError::Invalid("constraint must not be empty"));
    }
    for clause in s.split(',') {
        let clause = clause.trim();
        if clause.is_empty() {
            return Err(ManifestError::Invalid("constraint has an empty clause"));
        }
        // Longest-operator-first is implicit: every two-char op sorts
        // before its single-char prefix in OPS (">=" ahead of ">", …).
        let version = OPS
            .iter()
            .find_map(|op| clause.strip_prefix(op))
            .unwrap_or(clause)
            .trim();
        let parts: Vec<&str> = version.split('.').collect();
        if parts.is_empty()
            || parts.len() > 4
            || parts.iter().any(|p| !check_constraint_component(p))
        {
            return Err(ManifestError::Invalid(
                "constraint clause version must be 1..=4 dot-separated components (leading decimals, optional -label suffix)",
            ));
        }
    }
    Ok(())
}

/// One constraint-version component (payload-manifest schema_minor 12):
/// 1+ leading ASCII decimals, then an optional `-label` variant suffix of
/// 1+ ASCII alphanumerics or `-` — the same component shape versions
/// already carry (spec 05 §5's ordering rules).
fn check_constraint_component(p: &str) -> bool {
    let digits = p.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return false;
    }
    match p[digits..].strip_prefix('-') {
        // No suffix: the component is all decimals.
        None => digits == p.len(),
        // A suffix must carry 1+ label chars (an empty label or a stray
        // byte — non-ASCII, `_`, … — is a named error, never a guess).
        Some(label) => {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Constraint {
    type Err = ManifestError;
    fn from_str(s: &str) -> Result<Constraint, ManifestError> {
        Constraint::new(s)
    }
}

impl Serialize for Constraint {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Constraint {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Constraint, D::Error> {
        let s = String::deserialize(d)?;
        Constraint::new(&s).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------
// Small shared validators
// ---------------------------------------------------------------------

fn check_non_empty(s: &str, what: &'static str) -> Result<(), ManifestError> {
    if s.is_empty() {
        return Err(ManifestError::Invalid(what));
    }
    Ok(())
}

/// The declared command-name grammar (spec 07 §1a): app entrypoints,
/// runtime spawn entrypoints, toolkit executables, and expose names are
/// dot-free `[a-z0-9][a-z0-9_-]*` primary/secondary names — a dot is the
/// namespace separator, never part of a declared name. Enforced at
/// AUTHORING time (`validate_authoring`) only: the consumer arm admits
/// published legacy manifests (e.g. a dot-bearing secondary entrypoint
/// from an older press) under the schema evolution law — those names
/// stay dispatchable but are never exposed as shims.
fn check_shim_component_name(name: &str, what: &'static str) -> Result<(), ManifestError> {
    if !crate::shim_names::is_valid_component(name) {
        return Err(ManifestError::InvalidOwned(
            crate::shim_names::grammar_error(what, name),
        ));
    }
    Ok(())
}

fn check_abs_path(s: &str, what: &'static str) -> Result<(), ManifestError> {
    if !s.starts_with('/') {
        return Err(ManifestError::Invalid(what));
    }
    Ok(())
}

/// The `interp_env` key grammar (spec 03 §2.7 — the SINGLE owner; the
/// user-config layer's per-tool `env:` map obeys the same grammar at
/// read): `[A-Z_][A-Z0-9_]*`, and never the `TEBAKO` namespace — those
/// vars are dispatcher/driver-owned, never payload-declared.
pub fn valid_interp_env_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_uppercase() || first == b'_') {
        return false;
    }
    if !bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
        return false;
    }
    key != "TEBAKO" && !key.starts_with("TEBAKO_")
}

fn check_sha256(s: &str, what: &'static str) -> Result<(), ManifestError> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ManifestError::Invalid(what));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// IDENTITY (spec 03 §2.1 — every payload)
// ---------------------------------------------------------------------

/// The payload kind (spec 03: `app | data | toolkit | runtime | language`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PayloadKind {
    App,
    Data,
    Toolkit,
    Runtime,
    Language,
}

/// Who produced the payload (`producer: {tool, tool_version}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Producer {
    pub tool: String,
    pub tool_version: String,
}

/// Provenance digests (`source:`) — whichever apply to the payload kind:
/// source tarball hash / app commit / builder id. At least one required
/// when the block is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder: Option<String>,
}

/// SBOM reference (`sbom: {ref: …, sha256: …}`, optional).
///
/// `ref` is the in-image location of the embedded composite SBOM (spec 15
/// §8c); `sha256` (additive, spec 03 §2.1/§7) pins the embedded
/// document's bytes — the SBOM never states a digest of the manifest
/// that carries it, so there is no cycle: the manifest pins the SBOM,
/// the SBOM describes the payload's `tree_hash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sbom {
    pub r#ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The two digests (spec 03 §2.1): `tree_hash` is the plaintext merkle
/// root — the payload's semantic identity (CAS) — rendered
/// `"<algorithm>:<64 lowercase hex>"` because the key does not name an
/// algorithm; `blob_sha256` is the transport identity (bare 64 lowercase
/// hex — the algorithm is in the key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digest {
    pub tree_hash: String,
    pub blob_sha256: String,
}

/// `signing.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningState {
    Unsigned,
    Signed,
}

/// `signing.mechanism` — only OpenPGP in v1 (spec 09).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningMechanism {
    Openpgp,
}

/// Signing state (spec 03 §2.1). `unsigned` carries no key material;
/// `signed` requires the signer `keyid` (16 lowercase hex — the low 64
/// bits of the OpenPGP fingerprint, as in the trailer's v2 extension) and
/// the `mechanism`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signing {
    pub state: SigningState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanism: Option<SigningMechanism>,
}

/// `encryption.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncryptionState {
    None,
    Encrypted,
}

/// One encrypted part (spec 03 §2.1: `{paths, algorithm, envelope_refs}` —
/// **NEVER keys**; `envelope_refs` are references to the externally-held
/// grant envelopes of spec 10, never key material).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptionPart {
    pub paths: Vec<String>,
    pub algorithm: String,
    pub envelope_refs: Vec<String>,
}

/// Encryption state: `state: none`, or `state: encrypted` with a non-empty
/// per-part list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Encryption {
    pub state: EncryptionState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<EncryptionPart>,
}

/// The IDENTITY block (spec 03 §2.1) — the common provenance/trust layer
/// every payload carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub schema_version: u32,
    pub kind: PayloadKind,
    pub name: String,
    /// Free-form version string (semver AND datever payloads exist —
    /// e.g. `4.0.6`, `2024.11`); constraints interpret it, not the model.
    pub version: String,
    pub producer: Producer,
    /// Creation timestamp (RFC 3339 rendering; kept as a string — the
    /// model does not interpret time).
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// The contract era this payload's manifest speaks (spec 18's
    /// contract-graph vocabulary): absent = era 1 (the undeclared
    /// pre-era), a declared value is >= 2 — consumers that require the
    /// contract refuse by name (spec 18 §2.2), never guess. Additive;
    /// old readers ignore the key (the unknown-field rule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub era: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sbom: Option<Sbom>,
    pub digest: Digest,
    pub signing: Signing,
    pub encryption: Encryption,
    /// Free-form k/v (spec 03: unknown keys preserved on round-trip).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub annotations: BTreeMap<String, serde_norway::Value>,
}

impl Identity {
    fn validate(&self) -> Result<(), ManifestError> {
        if self.schema_version != PAYLOAD_SCHEMA_VERSION {
            return Err(ManifestError::Invalid(
                "identity.schema_version is not supported",
            ));
        }
        check_non_empty(&self.name, "identity.name must not be empty")?;
        check_non_empty(&self.version, "identity.version must not be empty")?;
        check_non_empty(
            &self.producer.tool,
            "identity.producer.tool must not be empty",
        )?;
        check_non_empty(
            &self.producer.tool_version,
            "identity.producer.tool_version must not be empty",
        )?;
        check_non_empty(&self.created, "identity.created must not be empty")?;
        if let Some(source) = &self.source {
            if source.src_sha256.is_none() && source.commit.is_none() && source.builder.is_none() {
                return Err(ManifestError::Invalid(
                    "identity.source must carry at least one digest/id",
                ));
            }
            if let Some(src) = &source.src_sha256 {
                check_sha256(src, "identity.source.src_sha256 must be 64 lowercase hex")?;
            }
        }
        if let Some(sbom) = &self.sbom {
            check_non_empty(&sbom.r#ref, "identity.sbom.ref must not be empty")?;
            if let Some(sha256) = &sbom.sha256 {
                check_sha256(sha256, "identity.sbom.sha256 must be 64 lowercase hex")?;
            }
        }
        check_tree_hash(&self.digest.tree_hash)?;
        check_sha256(
            &self.digest.blob_sha256,
            "identity.digest.blob_sha256 must be 64 lowercase hex",
        )?;
        match self.signing.state {
            SigningState::Unsigned => {
                if self.signing.keyid.is_some() || self.signing.mechanism.is_some() {
                    return Err(ManifestError::Invalid(
                        "identity.signing: unsigned payloads carry neither keyid nor mechanism",
                    ));
                }
            }
            SigningState::Signed => {
                let keyid = self.signing.keyid.as_ref().ok_or(ManifestError::Invalid(
                    "identity.signing: signed payloads require keyid",
                ))?;
                if !crate::envelope::is_valid_keyid(keyid) {
                    return Err(ManifestError::Invalid(
                        "identity.signing.keyid must be 16 lowercase hex (low 64 bits of the OpenPGP fingerprint)",
                    ));
                }
                if self.signing.mechanism.is_none() {
                    return Err(ManifestError::Invalid(
                        "identity.signing: signed payloads require mechanism",
                    ));
                }
            }
        }
        match self.encryption.state {
            EncryptionState::None => {
                if !self.encryption.parts.is_empty() {
                    return Err(ManifestError::Invalid(
                        "identity.encryption: state none carries no parts",
                    ));
                }
            }
            EncryptionState::Encrypted => {
                if self.encryption.parts.is_empty() {
                    return Err(ManifestError::Invalid(
                        "identity.encryption: state encrypted requires a non-empty parts list",
                    ));
                }
                for part in &self.encryption.parts {
                    if part.paths.is_empty() {
                        return Err(ManifestError::Invalid(
                            "identity.encryption parts require a non-empty paths list",
                        ));
                    }
                    for p in &part.paths {
                        check_abs_path(p, "identity.encryption part paths must be absolute")?;
                    }
                    check_non_empty(
                        &part.algorithm,
                        "identity.encryption part algorithm must not be empty",
                    )?;
                    if part.envelope_refs.is_empty()
                        || part.envelope_refs.iter().any(|r| r.is_empty())
                    {
                        return Err(ManifestError::Invalid(
                            "identity.encryption parts require non-empty envelope_refs (references, NEVER keys)",
                        ));
                    }
                }
            }
        }
        if self.annotations.keys().any(|k| k.is_empty()) {
            return Err(ManifestError::Invalid(
                "identity.annotations keys must not be empty",
            ));
        }
        Ok(())
    }
}

fn check_tree_hash(s: &str) -> Result<(), ManifestError> {
    // "<algorithm>:<64 lowercase hex>" — the algorithm is not fixed by the
    // key name (unlike blob_sha256), so the value self-describes.
    let (alg, hex) = s.split_once(':').ok_or(ManifestError::Invalid(
        "identity.digest.tree_hash must be \"<algorithm>:<64 lowercase hex>\"",
    ))?;
    if alg.is_empty()
        || !alg
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return Err(ManifestError::Invalid(
            "identity.digest.tree_hash algorithm must be lowercase alnum",
        ));
    }
    check_sha256(
        hex,
        "identity.digest.tree_hash must be \"<algorithm>:<64 lowercase hex>\"",
    )?;
    Ok(())
}

// ---------------------------------------------------------------------
// PROVIDES (spec 03 §2.2 — kind-specialized)
// ---------------------------------------------------------------------

/// The capability block. The per-kind truth table is locked (spec 03
/// §2.2) and enforced by [`PayloadManifest::validate`]:
/// app `{exec: true, read: true}`, runtime `{exec: true, read: true,
/// runtime: true}`, data `{exec: false, read: true}`.
///
/// `host` (spec 08 §4) is orthogonal to the truth table and may ride any
/// kind: the host access the payload was BUILT TO NEED (e.g. metanorma:
/// read the input file's directory, write the output directory). It is a
/// REQUEST, never a grant to itself — dispatch surfaces compose it with
/// the user's tightening (`manifest request ∩ user policy = effective
/// jail`, spec 08 §2). Absent = the open default (today's behavior).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub exec: bool,
    pub read: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<crate::jail::HostJail>,
}

impl Capabilities {
    /// The spec 08 §4 block validates itself (mount-point shape etc.).
    fn validate_host(&self) -> Result<(), ManifestError> {
        if let Some(host) = &self.host {
            host.validate().map_err(ManifestError::Jail)?;
        }
        Ok(())
    }
}

/// One runtime-requirement entry (`{engine, constraint,
/// implementation?, abi?}`): a range like `">= 3.3, < 5.0"` for pure
/// payloads, an abi-line like `"~> 3.3.0"` for native-extension ones
/// (spec 03 §2.2). `implementation` (spec 28 §8) narrows the entry to
/// one implementation of the engine — the constraint then matches the
/// runtime's OWN version line; absent, the entry matches at the
/// language level (the runtime's `language_version`, falling back to
/// its `version` on pre-field shards). `abi` is the runtime's own
/// platform string the payload's native extensions were built against
/// (ruby: `Gem::Platform.local.to_s`, e.g. `arm64-darwin-23`); present
/// iff the payload carries native extensions — the version line and the
/// platform line are orthogonal constraints and resolution checks both
/// (spec 05 §5). An `abi` in force REQUIRES `implementation` (an ABI is
/// per-implementation by construction) — an AUTHORING rule, enforced by
/// `PayloadManifest::validate_authoring` at press/publish; consumers
/// never refuse a pre-axis published manifest over it (tebako#556, the
/// schema evolution law).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeRequirement {
    pub engine: String,
    pub constraint: Constraint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}

/// The `runtime_requirement` value (spec 28 §8, schema_minor 7): ONE
/// requirement map (the long-standing spelling) or a LIST of maps —
/// `any_of`, OR in declaration order — for pure-language payloads whose
/// admissible set differs per implementation. Every entry names the
/// SAME engine and the list is never empty (both named manifest errors,
/// enforced at validate). The single-entry form serializes as the bare
/// map, so existing manifests round-trip byte-identically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRequirements(Vec<RuntimeRequirement>);

impl RuntimeRequirements {
    /// A single-entry requirement (the N=1 spelling).
    pub fn one(req: RuntimeRequirement) -> Self {
        Self(vec![req])
    }

    /// The `any_of` list form (spec 28 §8) from entries — the non-empty
    /// and same-engine rules are the manifest validator's; this is the
    /// in-memory spelling (tests, synthesized manifests).
    pub fn many(entries: Vec<RuntimeRequirement>) -> Self {
        Self(entries)
    }

    /// The entries in declaration order (never empty post-validation).
    pub fn entries(&self) -> &[RuntimeRequirement] {
        &self.0
    }

    /// The shared engine (validation pins every entry to the SAME engine
    /// — the implementation is a sub-axis of the requirement, never a
    /// second engine axis). Callers hold a validated manifest; an
    /// unvalidated empty vec would panic here, so validation runs first.
    pub fn engine(&self) -> &str {
        &self.0[0].engine
    }
}

impl Serialize for RuntimeRequirements {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let [one] = self.0.as_slice() {
            one.serialize(s)
        } else {
            self.0.serialize(s)
        }
    }
}

impl<'de> Deserialize<'de> for RuntimeRequirements {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            One(RuntimeRequirement),
            Many(Vec<RuntimeRequirement>),
        }
        Ok(Self(match Repr::deserialize(d)? {
            Repr::One(one) => vec![one],
            Repr::Many(many) => many,
        }))
    }
}

impl fmt::Display for RuntimeRequirements {
    /// The constraint source for one entry; `"c1" | "c2"` for the
    /// `any_of` list (callers add their own quoting).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            &self
                .entries()
                .iter()
                .map(|r| r.constraint.as_str())
                .collect::<Vec<_>>()
                .join(" | "),
        )
    }
}

/// One entrypoint of an app (spec 03 §2.2 — the ARRAY allows multi-entry
/// suites; N=1 for simple apps).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entrypoint {
    /// The command name (the shim registers under this).
    pub name: String,
    /// The entrypoint path inside the image.
    pub path: String,
    #[serde(default)]
    pub args_default: Vec<String>,
    /// `None` = a native / self-contained entrypoint: zero-runtime
    /// dispatch (spec 03 §2.2 locked — the dispatcher mounts zero runtime
    /// payloads). Omit the key entirely on the wire for those. The value
    /// is one requirement map or (spec 28 §8) the `any_of` list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_requirement: Option<RuntimeRequirements>,
    /// The payload's default PATH exposure (spec 03 §2.2 completeness):
    /// `Some(false)` = declared and dispatchable (`tebako shim enable`
    /// links it on demand) but NOT registered at install. Absent/true =
    /// registered. Additive: pre-flag readers ignore the key and register
    /// every entrypoint (the pre-flag behavior).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    /// The entrypoint's declared parameters (spec 03 §2.2, additive —
    /// schema_minor 22; old readers ignore the key): the ONE declaration a
    /// tool author writes, from which the MCP gateway derives the tool's
    /// `inputSchema` and the argv it passes (spec 46 §3.5). An argument
    /// the entrypoint does not declare is refused by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<EntrypointParam>,
}

impl Entrypoint {
    /// Whether install registers this command by default (spec 03 §2.2).
    pub fn is_active(&self) -> bool {
        self.active != Some(false)
    }
}

/// The declared value type of an entrypoint parameter (spec 03 §2.2,
/// additive — schema_minor 22): the JSON-schema primitive the gateway's
/// tool schema advertises and the type a call's argument is validated
/// against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamType {
    String,
    Integer,
    Boolean,
}

impl ParamType {
    /// The JSON-schema `type` keyword of this parameter type.
    pub fn json_type(&self) -> &'static str {
        match self {
            ParamType::String => "string",
            ParamType::Integer => "integer",
            ParamType::Boolean => "boolean",
        }
    }
}

/// One declared entrypoint parameter (spec 03 §2.2, additive — schema_minor
/// 22; spec 46 §3.5). The manifest is the single owner of the tool's call
/// surface: the gateway advertises exactly these parameters in the tool's
/// `inputSchema`, binds each to the entrypoint's argv through `argv:`, and
/// refuses any other argument by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntrypointParam {
    /// The parameter name: the MCP `arguments` member name, and the
    /// default long-option spelling `--<name>`.
    pub name: String,
    /// The value type (`string` | `integer` | `boolean`).
    #[serde(rename = "type")]
    pub kind: ParamType,
    /// Optional human-readable description, carried into the tool schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Whether every call must supply the parameter (spec 46 §3.5).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// The argv tokens this parameter contributes, in order; `{value}` is
    /// replaced by the rendered value (`true`/`false` for a boolean, the
    /// decimal text for an integer, the string itself). Empty = the
    /// default: `["--<name>", "{value}"]` for `string`/`integer`, and
    /// `["--<name>"]` for a `boolean` (a false boolean contributes
    /// nothing).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
}

impl EntrypointParam {
    /// The argv tokens this parameter contributes for `value`, or `None`
    /// when the parameter contributes nothing (an omitted optional value,
    /// a false boolean). A token without `{value}` is passed verbatim.
    pub fn argv_tokens(&self, value: &str) -> Vec<String> {
        if self.argv.is_empty() {
            return match self.kind {
                ParamType::Boolean => {
                    if value == "true" {
                        vec![format!("--{}", self.name)]
                    } else {
                        Vec::new()
                    }
                }
                _ => vec![format!("--{}", self.name), value.to_string()],
            };
        }
        if self.kind == ParamType::Boolean && value != "true" {
            return Vec::new();
        }
        self.argv
            .iter()
            .map(|token| token.replace("{value}", value))
            .collect()
    }

    /// Whether the declared `argv:` template can carry the value at all
    /// (a value parameter must have a `{value}` placeholder; a boolean
    /// template takes none). The one rule shared by authoring validation
    /// and the call-time binder.
    pub fn argv_template_is_valid(&self) -> bool {
        let carries = self.argv.iter().any(|t| t.contains("{value}"));
        match self.kind {
            ParamType::Boolean => !carries,
            _ => self.argv.is_empty() || carries,
        }
    }
}

/// The argument names the gateway itself owns in every tool's call
/// surface (spec 46 §3.3): a declared parameter may not take one of them.
pub const MCP_RESERVED_ARGUMENTS: &[&str] = &["argv", "cwd", "env", "limits"];

/// The declared-parameter name grammar: one token, no whitespace, no `=`
/// and no `;` (the journal line grammar), no leading `-` (so `argv:`
/// default spellings are unambiguous long options).
pub fn valid_param_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b > 0x20 && b != 0x7f && b != b'=' && b != b';' && b != b',')
}

/// Validate one entrypoint's declared parameter list (spec 03 §2.2,
/// additive — schema_minor 22): names are one token, unique within the
/// entrypoint and never a gateway-owned argument name; every argv
/// template carries a `{value}` placeholder for a value parameter.
fn check_entrypoint_params(ep: &Entrypoint) -> Result<(), ManifestError> {
    for (i, param) in ep.params.iter().enumerate() {
        if !valid_param_name(&param.name) {
            return Err(ManifestError::Invalid(
                "provides.entrypoints[].params[].name must be one argument token (no whitespace, '=', ';' or ',', no leading '-')",
            ));
        }
        if MCP_RESERVED_ARGUMENTS.contains(&param.name.as_str()) {
            return Err(ManifestError::Invalid(
                "provides.entrypoints[].params[].name must not be one of the gateway's own arguments (argv, cwd, env, limits)",
            ));
        }
        if ep.params[..i].iter().any(|p| p.name == param.name) {
            return Err(ManifestError::Invalid(
                "provides.entrypoints[].params[] declares one parameter name twice",
            ));
        }
        if param.argv.iter().any(|t| t.is_empty()) {
            return Err(ManifestError::Invalid(
                "provides.entrypoints[].params[].argv must not carry an empty token",
            ));
        }
        if !param.argv_template_is_valid() {
            return Err(ManifestError::Invalid(
                "provides.entrypoints[].params[].argv must carry a {value} placeholder for a string/integer parameter and none for a boolean",
            ));
        }
    }
    Ok(())
}

/// PROVIDES of kind `app`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppProvides {
    pub entrypoints: Vec<Entrypoint>,
    pub platforms: Platforms,
    /// WHERE extension slices may land (spec 03 §2.8, additive —
    /// schema_minor 10; old readers ignore the key): the declared points
    /// a slice's `augments[].extension_point` names. Absent = the payload
    /// accepts no extensions, and the dispatcher never scans for slices
    /// (spec 07 §2 step 3a gates on the key).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extension_points: Vec<ExtensionPoint>,
    /// The staged gem inventory (spec 03 §2.8, additive — schema_minor
    /// 10): GENERATED by the builder's `specifications/*.gemspec` scan
    /// before the image seals, never hand-authored (spec 00 §10: one
    /// generator, two consumers — the dispatcher's slice-overlap journal
    /// reads this key, the release exports the same inventory as
    /// `closure.json`). REQUIRED at authoring time when an extension
    /// point of layout `gem-home` is declared — the KEY's presence, not
    /// its length: an empty inventory (`gems: []`) is a valid statement
    /// (the base stages no gems of its own), and the option round-trips
    /// the presence exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gems: Option<Vec<GemVersion>>,
    pub capabilities: Capabilities,
}

/// An extension point's content layout (`layout:`, spec 03 §2.8).
/// Strict: an unknown spelling is a named structural error at parse
/// (the [`PayloadKind`] discipline), never a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionLayout {
    /// Each mounted child is a mini GEM_HOME (`gems/`,
    /// `specifications/`); composition is the language ecosystem's own
    /// multi-home search list (GEM_PATH), never a union mount — two
    /// slices carrying different versions of one gem stay
    /// visible-and-resolvable.
    GemHome,
    /// Opaque content the application enumerates itself
    /// (`<mount>/<slice>/…` — fonts, codelists).
    Files,
}

/// One `provides.extension_points[]` entry (spec 03 §2.8): WHERE an
/// extension slice lands on the base. The base declares the point; a
/// slice's `augments[].extension_point` names it; the slice mounts BELOW
/// the point at `<mount>/<slice.name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionPoint {
    /// The symbolic name slices reference.
    pub name: String,
    /// VFS-absolute mount root; the slices mount below it.
    pub mount: String,
    pub layout: ExtensionLayout,
}

/// One `provides.gems[]` entry (spec 03 §2.8): one gem of the staged gem
/// home — `{name, version}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GemVersion {
    pub name: String,
    pub version: String,
}

/// The shared `provides.gems[]` entry checks (app and data both carry
/// the inventory — spec 03 §2.8).
fn check_gems(gems: &[GemVersion]) -> Result<(), ManifestError> {
    for gem in gems {
        check_non_empty(&gem.name, "provides.gems[].name must not be empty")?;
        check_non_empty(&gem.version, "provides.gems[].version must not be empty")?;
    }
    Ok(())
}

/// One engine a runtime provides (`{engine, version, abi_line,
/// platform, implementation?}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineProvides {
    pub engine: String,
    pub version: String,
    /// The abi line this build satisfies (e.g. `"4.0"`) — what
    /// native-extension payloads match their `"~> x.y.z"` against.
    pub abi_line: String,
    pub platform: Platform,
    /// The engine implementation this build is (spec 28 §8 — e.g. `mri`
    /// / `jruby` / `truffleruby` for engine `ruby`): what a spawned
    /// dependency edge's `implementation` filter matches. Additive —
    /// absent on single-implementation engines and on manifests that
    /// predate the field (the compat window: eligible, never a match
    /// failure of its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    /// The language level this build implements (spec 28 §8 — jruby 9.4 →
    /// `"3.1"`; for mri it equals `version`): what a language-level
    /// requirement entry (one WITHOUT `implementation`) matches. Additive
    /// — absent on manifests that predate the field (the compat window:
    /// eligible, never a match failure of its own; matchers fall back to
    /// `version`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_version: Option<String>,
}

/// The runtime-on-runtime composition block (spec 33 §2 — additive,
/// schema_minor 6; old readers ignore it, new readers enforce): a
/// `kind: runtime` payload carrying an OWNER edge (an expose-less
/// `requires` entry of `kind: runtime`) declares here how its env image
/// composes onto the owner's boot — where the image mounts and the argv
/// between the owner's interpreter token and the entry. REQUIRED iff the
/// owner edge exists (the coupling is the manifest-level validator's —
/// the JSON Schema cannot express it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnRuntime {
    /// Where THIS runtime's env image mounts on the owner's boot —
    /// POSIX-absolute (spec 17 §1's uniform namespace), never `/`.
    pub mount: String,
    /// The argv between the owner's interpreter token and the entry
    /// (spec 33 §3): strings, the single placeholder `{mount}` expanding
    /// to this boot's effective mount point at boot time (driver-side —
    /// an unknown placeholder or a post-expansion escape of the mount is
    /// the named boot error 65 there).
    pub argv_template: Vec<String>,
    /// The constraint the owner's `contract_version` must satisfy
    /// (fail-closed at dispatch, the exit-75 class). Absent = the
    /// default `>= 2`, applied at negotiation — never written back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_contract: Option<Constraint>,
}

impl OnRuntime {
    /// The default owner-contract constraint (spec 33 §2): contract 2 is
    /// the spec-17 widened grammar the composition's wire rides.
    pub const DEFAULT_OWNER_CONTRACT: &'static str = ">= 2";

    /// The effective owner-contract constraint (the declared one, else
    /// [`Self::DEFAULT_OWNER_CONTRACT`]).
    pub fn owner_contract(&self) -> Constraint {
        self.owner_contract
            .clone()
            .unwrap_or_else(|| Constraint::new(Self::DEFAULT_OWNER_CONTRACT).unwrap())
    }

    fn validate(&self) -> Result<(), ManifestError> {
        check_abs_path(
            &self.mount,
            "provides.on_runtime.mount must be absolute (the mount namespace is uniform)",
        )?;
        if self.mount == "/" {
            return Err(ManifestError::Invalid(
                "provides.on_runtime.mount must not be \"/\" — the depending runtime's env image never mounts over the owner's root",
            ));
        }
        if self.argv_template.is_empty() {
            return Err(ManifestError::Invalid(
                "provides.on_runtime.argv_template must not be empty — the template is the composition's rewrite",
            ));
        }
        for token in &self.argv_template {
            check_non_empty(
                token,
                "provides.on_runtime.argv_template[] must not be empty",
            )?;
        }
        Ok(())
    }
}

/// Runtime provenance (`built_from: {src_sha256, patch_set}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltFrom {
    pub src_sha256: String,
    pub patch_set: String,
}

/// The windows boot tier a runtime declares (spec 17 §7, additive —
/// schema_minor 11; old readers ignore the key and simply never
/// materialize). The single locked value is `materialize`: the runtime's
/// interpreter cannot consume the driver's mounted images on windows
/// (no interposition tier exists for it — the zero-patch contract), so
/// the driver boots it from the content-addressed exec cache instead.
/// Absent = the runtime's interpreter reads the mounts directly (ruby's
/// patched IO — POSIX behavior on every platform).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowsBoot {
    /// Boot from the extracted host tree (spec 17 §7).
    Materialize,
}

/// PROVIDES of kind `runtime` (spec 03 §2.2).
///
/// `provides` is one-or-many on the wire: a single `{engine, …}` mapping
/// (the spec's N=1 form) or a list — one entry per platform the image
/// covers (e.g. a universal2 macOS runtime covering both macOS triplets
/// in one image).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeProvides {
    #[serde(with = "one_or_many")]
    pub provides: Vec<EngineProvides>,
    pub built_from: BuiltFrom,
    /// Environment defaults the dispatcher composes into the mount stack.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// The spawn surface (spec 30 §2): the commands this runtime boots as
    /// a separate process for a consumer payload's `runtime` edge
    /// `expose` list. The app-entrypoint grammar minus
    /// `runtime_requirement` (a runtime runs on itself). Additive —
    /// absent/empty = the runtime exposes no spawn commands and serves
    /// only as the primary co-mounted runtime.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoints: Vec<Entrypoint>,
    /// The runtime-on-runtime composition block (spec 33 §2 — additive,
    /// schema_minor 6): present iff this runtime declares an owner edge
    /// (the coupling validates at the manifest level). Old readers
    /// ignore the key — and find no owner edge to act on either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_runtime: Option<OnRuntime>,
    /// The runtime-side layout grants (spec 03 §2.8's amendment —
    /// additive, schema_minor 18): the library-layout roles slices may
    /// augment. Old readers ignore the key (a slice riding it fails
    /// dispatch with UnknownLayoutGrant there — loud, never silent).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout_grants: Vec<LayoutGrant>,
    /// The windows boot tier (spec 17 §7 — additive, schema_minor 11):
    /// present iff this runtime's interpreter cannot consume the
    /// driver's mounted images on windows and boots from the
    /// materialized exec-cache tree instead. Old readers ignore the key
    /// and keep the mounted-boot behavior (which for such a runtime is
    /// the pre-tier refusal, never a silent change). POSIX boots never
    /// read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_boot: Option<WindowsBoot>,
    pub capabilities: Capabilities,
}

/// One executable a toolkit provides (`{name, path, version?}`) — a
/// native, zero-runtime program (spec 03 §2.2: toolkit executables
/// never carry a runtime_requirement; the dispatcher materializes and
/// execs them directly).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolkitExecutable {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// One library a toolkit provides (`{name, path}`) — linkable content
/// other payloads consume (informational in v1; the DEPENDS edges carry
/// the consumption).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolkitLibrary {
    pub name: String,
    pub path: String,
}

/// PROVIDES of kind `toolkit`: native executables (zero-runtime
/// dispatch) plus the libraries the toolkit carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolkitProvides {
    /// The shim-registered commands (N>=0 — a pure-library toolkit
    /// registers none).
    #[serde(default)]
    pub executables: Vec<ToolkitExecutable>,
    #[serde(default)]
    pub libraries: Vec<ToolkitLibrary>,
    pub platforms: Platforms,
    pub capabilities: Capabilities,
}

/// Suggested mount semantics of a data payload (`{suggested: …}`).
/// SUGGESTED only — the MOUNT RULE (spec 03 §2.3) gives the mount
/// decision to the consumer's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountSemantics {
    pub suggested: String,
}

/// The VFS drive of a runtime root: `A:/t` → `Some("A:")`;
/// `/__tfs__` → `None` (POSIX — no drive qualification). Spec 17 §1.
pub fn vfs_drive(runtime_root: &str) -> Option<&str> {
    let b = runtime_root.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        Some(&runtime_root[..2])
    } else {
        None
    }
}

/// Windows (spec 17 §1): a declared mount is a POSIX absolute path in
/// the VFS namespace (`/`, `/t`, `/opt/x`); on windows the namespace
/// presents on its own drive — the drive of the runtime root (`A:/t`,
/// short by owner decision: MAX_PATH headroom on every in-image path).
/// The driver therefore mounts every declared point at `<drive><mount>`,
/// and every consumer spelling an in-VFS path qualifies it by the same
/// rule. Ruby's C-level path expansion re-roots drive-relative paths
/// (`/...`) onto the process cwd drive; only drive-qualified paths are
/// stable across expansion, so qualifying is what keeps payload paths
/// inside the VFS. POSIX roots carry no drive: the mount is used as
/// declared. A relative mount (the grammar admits it) is never
/// qualified.
pub fn qualify_mount(mount: &str, runtime_root: &str) -> String {
    match vfs_drive(runtime_root) {
        Some(drive) if mount.starts_with('/') => format!("{drive}{mount}"),
        _ => mount.to_string(),
    }
}

/// PROVIDES of kind `data`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataProvides {
    pub mount_semantics: MountSemantics,
    /// Known consumers (informational reverse edges, e.g. `[metanorma]`).
    #[serde(default)]
    pub consumers: Vec<String>,
    /// The staged gem inventory (spec 03 §2.8, additive — schema_minor
    /// 10) — declared by any data payload staging a gem home, a
    /// gem-carrying extension slice included: the dispatcher's
    /// slice-overlap journal (spec 07 §2 step 3a) matches the base's and
    /// the slice's inventories by name. GENERATED by the builder's
    /// `specifications/*.gemspec` scan, never hand-authored. The option
    /// round-trips the key's presence exactly (an empty inventory is a
    /// valid statement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gems: Option<Vec<GemVersion>>,
    pub capabilities: Capabilities,
}

/// The kind-specialized PROVIDES block. The variant is selected by
/// `identity.kind` at parse time (see `PayloadManifest`'s `Deserialize`
/// impl); `language` has no locked v1 shape and round-trips verbatim as
/// [`Provides::Other`].
#[derive(Debug, Clone, PartialEq)]
pub enum Provides {
    App(AppProvides),
    Runtime(RuntimeProvides),
    Data(DataProvides),
    Toolkit(ToolkitProvides),
    /// `language`: no locked v1 shape — preserved losslessly.
    Other(BTreeMap<String, serde_norway::Value>),
}

impl Provides {
    fn validate(&self) -> Result<(), ManifestError> {
        match self {
            Provides::App(p) => p.validate(),
            Provides::Runtime(p) => p.validate(),
            Provides::Data(p) => p.validate(),
            Provides::Toolkit(p) => p.validate(),
            Provides::Other(_) => Ok(()),
        }
    }
}

impl Serialize for Provides {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Provides::App(p) => p.serialize(s),
            Provides::Runtime(p) => p.serialize(s),
            Provides::Data(p) => p.serialize(s),
            Provides::Toolkit(p) => p.serialize(s),
            Provides::Other(m) => m.serialize(s),
        }
    }
}

impl AppProvides {
    fn validate(&self) -> Result<(), ManifestError> {
        if self.entrypoints.is_empty() {
            return Err(ManifestError::Invalid(
                "provides.entrypoints must not be empty (N>=1)",
            ));
        }
        for ep in &self.entrypoints {
            check_non_empty(&ep.name, "provides.entrypoints[].name must not be empty")?;
            check_abs_path(
                &ep.path,
                "provides.entrypoints[].path must be absolute (inside the image)",
            )?;
            check_entrypoint_params(ep)?;
            if let Some(reqs) = &ep.runtime_requirement {
                if reqs.entries().is_empty() {
                    return Err(ManifestError::Invalid(
                        "provides.entrypoints[].runtime_requirement list must not be empty",
                    ));
                }
                let engine = reqs.engine();
                for req in reqs.entries() {
                    check_non_empty(
                        &req.engine,
                        "provides.entrypoints[].runtime_requirement.engine must not be empty",
                    )?;
                    if req.engine != engine {
                        return Err(ManifestError::Invalid(
                            "provides.entrypoints[].runtime_requirement: every entry of the list names the SAME engine (the implementation is a sub-axis, never a second engine axis)",
                        ));
                    }
                    if let Some(implementation) = &req.implementation {
                        check_non_empty(
                            implementation,
                            "provides.entrypoints[].runtime_requirement.implementation must not be empty when present",
                        )?;
                    }
                    if let Some(abi) = &req.abi {
                        check_non_empty(
                            abi,
                            "provides.entrypoints[].runtime_requirement.abi must not be empty when present",
                        )?;
                        // The abi⇒implementation refusal lives in
                        // `validate_authoring` — an authoring rule, never a
                        // consumer refusal of a pre-axis published manifest
                        // (tebako#556, the schema evolution law).
                    }
                }
                if reqs.entries().len() > 1 && reqs.entries().iter().any(|r| r.abi.is_some()) {
                    return Err(ManifestError::Invalid(
                        "provides.entrypoints[].runtime_requirement: the list form is forbidden for a native-extension requirement (a second implementation means a second build — one entry per variant)",
                    ));
                }
            }
        }
        // spec 03 §2.8 (schema_minor 10): the extension-point grammar —
        // a slice mounts at <mount>/<slice.name>, so the mount is
        // VFS-absolute, escape-free, and never "/" itself (the child
        // join must stay well-formed); a re-declared point name is an
        // authoring ambiguity, never a silent winner.
        for (i, point) in self.extension_points.iter().enumerate() {
            check_non_empty(
                &point.name,
                "provides.extension_points[].name must not be empty (slices reference it as augments[].extension_point)",
            )?;
            check_abs_path(
                &point.mount,
                "provides.extension_points[].mount must be absolute (slices mount below it at <mount>/<slice.name>)",
            )?;
            if point.mount == "/" {
                return Err(ManifestError::Invalid(
                    "provides.extension_points[].mount must not be \"/\" — the slice mounts at <mount>/<slice.name>, a child path",
                ));
            }
            if point.mount.split('/').any(|c| c == "..") {
                return Err(ManifestError::Invalid(
                    "provides.extension_points[].mount must not contain '..' components",
                ));
            }
            if self.extension_points[..i]
                .iter()
                .any(|prior| prior.name == point.name)
            {
                return Err(ManifestError::Invalid(
                    "provides.extension_points[] declares a duplicate name — an authoring ambiguity, never a silent winner",
                ));
            }
        }
        check_gems(self.gems.as_deref().unwrap_or(&[]))?;
        self.platforms.validate()?;
        let caps = &self.capabilities;
        if !caps.exec || !caps.read || caps.runtime.is_some() {
            return Err(ManifestError::Invalid(
                "provides.capabilities for kind app is exactly {exec: true, read: true}",
            ));
        }
        caps.validate_host()?;
        Ok(())
    }
}

impl ToolkitProvides {
    fn validate(&self) -> Result<(), ManifestError> {
        for exe in &self.executables {
            check_non_empty(&exe.name, "provides.executables[].name must not be empty")?;
            check_abs_path(
                &exe.path,
                "provides.executables[].path must be absolute (inside the image)",
            )?;
        }
        for lib in &self.libraries {
            check_non_empty(&lib.name, "provides.libraries[].name must not be empty")?;
            check_abs_path(
                &lib.path,
                "provides.libraries[].path must be absolute (inside the image)",
            )?;
        }
        self.platforms.validate()?;
        let caps = &self.capabilities;
        if !caps.read {
            return Err(ManifestError::Invalid(
                "provides.capabilities for kind toolkit must carry read: true",
            ));
        }
        caps.validate_host()?;
        Ok(())
    }
}

impl RuntimeProvides {
    fn validate(&self) -> Result<(), ManifestError> {
        if self.provides.is_empty() {
            return Err(ManifestError::Invalid(
                "provides.provides must not be empty (N>=1)",
            ));
        }
        for ep in &self.provides {
            check_non_empty(&ep.engine, "provides.provides[].engine must not be empty")?;
            check_non_empty(&ep.version, "provides.provides[].version must not be empty")?;
            check_non_empty(
                &ep.abi_line,
                "provides.provides[].abi_line must not be empty",
            )?;
            if let Some(implementation) = &ep.implementation {
                check_non_empty(
                    implementation,
                    "provides.provides[].implementation must not be empty when present",
                )?;
            }
            if let Some(language_version) = &ep.language_version {
                check_non_empty(
                    language_version,
                    "provides.provides[].language_version must not be empty when present",
                )?;
            }
        }
        for ep in &self.entrypoints {
            check_non_empty(&ep.name, "provides.entrypoints[].name must not be empty")?;
            check_abs_path(
                &ep.path,
                "provides.entrypoints[].path must be absolute (inside the image)",
            )?;
            check_entrypoint_params(ep)?;
            if ep.runtime_requirement.is_some() {
                return Err(ManifestError::Invalid(
                    "provides.entrypoints[].runtime_requirement is meaningless on a runtime (it runs on itself)",
                ));
            }
        }
        check_sha256(
            &self.built_from.src_sha256,
            "provides.built_from.src_sha256 must be 64 lowercase hex",
        )?;
        check_non_empty(
            &self.built_from.patch_set,
            "provides.built_from.patch_set must not be empty",
        )?;
        if self.env.keys().any(|k| k.is_empty()) {
            return Err(ManifestError::Invalid(
                "provides.env keys must not be empty",
            ));
        }
        if let Some(on) = &self.on_runtime {
            on.validate()?;
        }
        let mut roles = std::collections::BTreeSet::new();
        for grant in &self.layout_grants {
            grant.validate()?;
            if !roles.insert(grant.role.as_str()) {
                return Err(ManifestError::InvalidOwned(format!(
                    "layout_grants declares the role {:?} twice — one grant per role",
                    grant.role
                )));
            }
        }
        let caps = &self.capabilities;
        if !caps.exec || !caps.read || caps.runtime != Some(true) {
            return Err(ManifestError::Invalid(
                "provides.capabilities for kind runtime is exactly {exec: true, read: true, runtime: true}",
            ));
        }
        caps.validate_host()?;
        Ok(())
    }
}

impl DataProvides {
    fn validate(&self) -> Result<(), ManifestError> {
        check_abs_path(
            &self.mount_semantics.suggested,
            "provides.mount_semantics.suggested must be absolute",
        )?;
        if self.consumers.iter().any(|c| c.is_empty()) {
            return Err(ManifestError::Invalid(
                "provides.consumers entries must not be empty",
            ));
        }
        check_gems(self.gems.as_deref().unwrap_or(&[]))?;
        let caps = &self.capabilities;
        if caps.exec || !caps.read || caps.runtime.is_some() {
            return Err(ManifestError::Invalid(
                "provides.capabilities for kind data is exactly {exec: false, read: true}",
            ));
        }
        caps.validate_host()?;
        Ok(())
    }
}

/// Serde helper: one-or-many — a single mapping N=1 (the spec's runtime
/// example) or a list. Serializes a single entry as a mapping, so the
/// N=1 wire shape round-trips.
mod one_or_many {
    use super::EngineProvides;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &[EngineProvides], s: S) -> Result<S::Ok, S::Error> {
        if let [one] = v {
            one.serialize(s)
        } else {
            v.serialize(s)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<EngineProvides>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            One(EngineProvides),
            Many(Vec<EngineProvides>),
        }
        Ok(match Repr::deserialize(d)? {
            Repr::One(one) => vec![one],
            Repr::Many(many) => many,
        })
    }
}

// ---------------------------------------------------------------------
// DEPENDS (spec 03 §2.3 — `requires:`)
// ---------------------------------------------------------------------

/// The registry-alias grammar (spec 37 §2): `[a-z][a-z0-9-]*`. THE SINGLE
/// OWNER — the edge `registry:` pin validates against it here, and the
/// config book's own alias checks (tebako-shim's `config`) flow it from
/// here (tpkg is the lower crate; the flow direction cannot reverse).
pub fn valid_registry_alias(alias: &str) -> bool {
    let mut chars = alias.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// One dependency edge, tagged by `kind`. The MOUNT RULE (locked): the
/// `mount` is declared HERE, in the CONSUMER's manifest — the provider
/// never dictates its mount location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Requirement {
    /// A language-runtime edge (`{kind: language, engine, constraint}`).
    /// FORBIDS `triplets` (spec 03 §2.3, schema_minor 9): a skipped
    /// language edge would boot a payload with no runtime — platform
    /// reach of the runtime is the payload-level `platforms:` axis's
    /// statement. The field exists so a manifest carrying the key is a
    /// NAMED parse-time refusal (validate), never a silently ignored
    /// unknown key.
    Language {
        engine: String,
        constraint: Constraint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triplets: Option<Vec<Platform>>,
    },
    /// A native toolkit layer (`{kind: toolkit, name, constraint,
    /// triplets?, mount?, registry?}`); `triplets` conditions the edge per
    /// host (spec 03 §2.3).
    Toolkit {
        name: String,
        constraint: Constraint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triplets: Option<Vec<Platform>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mount: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
    },
    /// A data-payload edge (`{kind: data, name, constraint, triplets?,
    /// mount?, registry?}`).
    Data {
        name: String,
        constraint: Constraint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triplets: Option<Vec<Platform>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mount: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
    },
    /// A spawned-runtime edge (`{kind: runtime, engine,
    /// implementation?, constraint, expose?, triplets?, registry?}`) —
    /// spec 30 §1
    /// (schema_minor 4): the depended runtime resolves through the
    /// RUNTIME index into the store's runtimes/ area and is NEVER
    /// co-mounted; its exposed entrypoints are spawned through the §2
    /// dispatch. `implementation` narrows the engine axis (spec 28 §8);
    /// `expose` names the depended entries the payload surfaces (the §3
    /// shim surface) — bare command names, like library_aliases names.
    /// `triplets` (schema_minor 9) conditions the whole edge — resolve,
    /// spawn surface, exposed names — per host (spec 03 §2.3). `registry`
    /// (spec 37 §3/§8, additive — schema_minor 14) scopes the runtime
    /// discovery to the one book entry the alias names — an unknown alias
    /// is the named `UnknownRegistryAlias` at resolution.
    Runtime {
        engine: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        implementation: Option<String>,
        constraint: Constraint,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expose: Vec<String>,
        /// The exposed names the author marks PRIMARY (spec 07 §1a +
        /// spec 30 §3 — additive): names in `expose` exposed bare; the
        /// remaining exposed names are secondaries exposed namespaced
        /// `<payload-primary>.<name>`. Must be a subset of `expose`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expose_primary: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triplets: Option<Vec<Platform>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
    },
    /// An executable-capability edge (`{kind: executable, name,
    /// payload?, constraint, mount?, expose?, critical?, triplets?,
    /// registry?}`) — spec 03
    /// §8 and spec 32 §1 (schema_minor 5): an executable another
    /// payload PROVIDES, exact-name matched against
    /// `provides.executables` ∪ `provides.entrypoints[].name`. `mount` and `expose` are the two
    /// ORTHOGONAL surfaces: `mount` co-mounts the provider image at the
    /// consumer-declared path (the VFS surface); `expose` opens the
    /// SPAWN surface — each exposed name dispatches the provider's own
    /// spec-17 dispatch as a child process, and an exposed name never
    /// takes the exec-tier path. `payload` is the by-name provider pin
    /// (the AmbiguousProvider escape hatch); `critical` is the schema
    /// evolution law's flag (a reader predating schema_minor 5 must
    /// refuse the edge, never skip it silently). `triplets`
    /// (schema_minor 9) conditions the edge per host (spec 03 §2.3);
    /// the skip applies regardless of `critical` — `critical` governs
    /// reader-ERA refusal, never platform reach. `registry` (spec 37 §3,
    /// additive — schema_minor 14) scopes the provider's registry
    /// resolution to the one book entry the alias names.
    Executable {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<String>,
        constraint: Constraint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mount: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expose: Vec<String>,
        /// The exposed names the author marks PRIMARY (spec 07 §1a +
        /// spec 30 §3 — additive): names in `expose` exposed bare; the
        /// remaining exposed names are secondaries exposed namespaced
        /// `<payload-primary>.<name>`. Must be a subset of `expose`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        expose_primary: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        critical: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        triplets: Option<Vec<Platform>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        registry: Option<String>,
    },
}

/// Serde helper: `critical: false` is the default and stays off the wire.
fn is_false(b: &bool) -> bool {
    !*b
}

/// The spawn-surface name grammar (spec 30 §1/§3, spec 32 §1 — one owner,
/// both spawn-carrying edge kinds ride it): exposed entries are bare
/// command names (no path separator, no drive qualifier — the
/// library_aliases grammar), never repeated.
fn check_expose_names(expose: &[String], expose_primary: &[String]) -> Result<(), ManifestError> {
    let mut seen = std::collections::HashSet::new();
    for e in expose {
        check_non_empty(e, "requires[].expose[] must not be empty")?;
        if e.bytes().any(|b| b == b'/' || b == b'\\' || b == b':') {
            return Err(ManifestError::Invalid(
                "requires[].expose[] must be a bare command name — no path separator, no drive qualifier",
            ));
        }
        if !seen.insert(e) {
            return Err(ManifestError::Invalid(
                "requires[].expose[] must not repeat a command name",
            ));
        }
    }
    let mut primary_seen = std::collections::HashSet::new();
    for e in expose_primary {
        check_non_empty(e, "requires[].expose_primary[] must not be empty")?;
        if !seen.contains(e) {
            return Err(ManifestError::InvalidOwned(format!(
                "requires[].expose_primary[] names {e:?}, which is absent from expose[] — expose_primary is a subset of expose"
            )));
        }
        if !primary_seen.insert(e) {
            return Err(ManifestError::Invalid(
                "requires[].expose_primary[] must not repeat a command name",
            ));
        }
    }
    Ok(())
}

/// Shared per-edge `triplets` checks (spec 03 §2.3, schema_minor 9):
/// non-empty when present, then the §3 list grammar (no duplicates).
fn check_edge_triplets(triplets: &Option<Vec<Platform>>) -> Result<(), ManifestError> {
    if let Some(ts) = triplets {
        if ts.is_empty() {
            return Err(ManifestError::Invalid(
                "requires[].triplets must not be empty when present",
            ));
        }
        check_platforms(ts)?;
    }
    Ok(())
}

/// Shared per-edge `registry:` check (spec 37 §3): when present, the pin
/// is a registry alias — the `[a-z][a-z0-9-]*` grammar
/// ([`valid_registry_alias`], the one owner). Whether the alias EXISTS is
/// resolution-time's `UnknownRegistryAlias`, never the manifest's call —
/// a manifest is installable against a book that names it.
fn check_edge_registry(registry: &Option<String>) -> Result<(), ManifestError> {
    if let Some(alias) = registry {
        if !valid_registry_alias(alias) {
            return Err(ManifestError::Invalid(
                "requires[].registry must be a registry alias ([a-z][a-z0-9-]*)",
            ));
        }
    }
    Ok(())
}

impl Requirement {
    /// The edge's OPTIONAL platform conditioning (spec 03 §2.3,
    /// schema_minor 9): `None` = universal — the edge resolves on every
    /// host. A validated `kind: language` edge always returns `None`
    /// (the kind refuses the key at parse).
    pub fn triplets(&self) -> Option<&[Platform]> {
        match self {
            Requirement::Language { triplets, .. }
            | Requirement::Toolkit { triplets, .. }
            | Requirement::Data { triplets, .. }
            | Requirement::Runtime { triplets, .. }
            | Requirement::Executable { triplets, .. } => triplets.as_deref(),
        }
    }

    /// The edge's OPTIONAL registry scope (spec 37 §3): the alias of the
    /// one book entry the edge resolves through. `None` = the bare rule
    /// (every registered registry). Never present on a `kind: language`
    /// edge — the primary runtime's `runtime_requirement` carries no
    /// alias field (spec 37 §8).
    pub fn registry(&self) -> Option<&str> {
        match self {
            Requirement::Language { .. } => None,
            Requirement::Toolkit { registry, .. }
            | Requirement::Data { registry, .. }
            | Requirement::Runtime { registry, .. }
            | Requirement::Executable { registry, .. } => registry.as_deref(),
        }
    }

    /// The spawn-carrying edge's `expose:` list (spec 30 §1/§3, spec 32
    /// §1): empty for every other edge kind.
    pub fn exposed_names(&self) -> &[String] {
        match self {
            Requirement::Runtime { expose, .. } | Requirement::Executable { expose, .. } => expose,
            _ => &[],
        }
    }

    /// The exposed names the author marked PRIMARY (exposed bare instead
    /// of namespaced `<payload-primary>.<name>`, spec 07 §1a + spec 30
    /// §3 — the additive `expose_primary:` field): empty for every other
    /// edge kind.
    pub fn expose_primary_names(&self) -> &[String] {
        match self {
            Requirement::Runtime { expose_primary, .. }
            | Requirement::Executable { expose_primary, .. } => expose_primary,
            _ => &[],
        }
    }

    /// True when this edge resolves on `host`: a universal edge covers
    /// every host; a listed edge covers the listed hosts only. A
    /// non-covering edge is SKIPPED — loud and journaled, never an
    /// error (spec 03 §2.3).
    pub fn covers_host(&self, host: Platform) -> bool {
        self.triplets().is_none_or(|ts| ts.contains(&host))
    }

    /// The edge's display identity (`data:iso-codes`, `runtime:java`, …)
    /// — the skip notes and journals name the edge through this ONE
    /// spelling (spec 00 invariant 10).
    pub fn edge_label(&self) -> String {
        match self {
            Requirement::Language { engine, .. } => format!("language:{engine}"),
            Requirement::Toolkit { name, .. } => format!("toolkit:{name}"),
            Requirement::Data { name, .. } => format!("data:{name}"),
            Requirement::Runtime { engine, .. } => format!("runtime:{engine}"),
            Requirement::Executable { name, .. } => format!("executable:{name}"),
        }
    }

    /// The loud skip note (spec 03 §2.3): every consumer phrases the
    /// skip identically; the channel (stderr note / journal line) is the
    /// consumer's. Only meaningful for a non-covering edge — callers
    /// gate on [`covers_host`](Self::covers_host).
    pub fn platform_skip_note(&self, host: Platform) -> String {
        let covers = self
            .triplets()
            .map(|ts| {
                ts.iter()
                    .map(|t| t.as_triplet())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        format!(
            "skipping dependency edge {} — not available on this platform ({host}); the edge covers: {covers}",
            self.edge_label()
        )
    }

    /// The journal line for the skip (spec 03 §2.3): the shim/store
    /// journal convention, `event=<name> k=v …`.
    pub fn platform_skip_journal(&self, host: Platform) -> String {
        format!(
            "event=edge-platform-skip edge={} host={host}",
            self.edge_label()
        )
    }

    fn validate(&self) -> Result<(), ManifestError> {
        match self {
            Requirement::Language {
                engine, triplets, ..
            } => {
                check_non_empty(engine, "requires[].engine must not be empty")?;
                if triplets.is_some() {
                    return Err(ManifestError::Invalid(
                        "requires[].triplets is not allowed on a kind: language edge — platform reach of the runtime is the payload-level platforms: axis's statement",
                    ));
                }
            }
            Requirement::Toolkit {
                name,
                triplets,
                mount,
                registry,
                ..
            } => {
                check_non_empty(name, "requires[].name must not be empty")?;
                check_edge_triplets(triplets)?;
                check_edge_registry(registry)?;
                if let Some(m) = mount {
                    check_abs_path(m, "requires[].mount must be absolute (consumer-declared)")?;
                }
            }
            Requirement::Data {
                name,
                triplets,
                mount,
                registry,
                ..
            } => {
                check_non_empty(name, "requires[].name must not be empty")?;
                check_edge_triplets(triplets)?;
                check_edge_registry(registry)?;
                if let Some(m) = mount {
                    check_abs_path(m, "requires[].mount must be absolute (consumer-declared)")?;
                }
            }
            Requirement::Runtime {
                engine,
                implementation,
                expose,
                expose_primary,
                triplets,
                registry,
                ..
            } => {
                check_non_empty(engine, "requires[].engine must not be empty")?;
                if let Some(imp) = implementation {
                    check_non_empty(
                        imp,
                        "requires[].implementation must not be empty when present",
                    )?;
                }
                check_edge_triplets(triplets)?;
                check_edge_registry(registry)?;
                // spec 30 §1/§3: exposed entries are bare command names
                // (the shared spawn-surface grammar).
                check_expose_names(expose, expose_primary)?;
            }
            Requirement::Executable {
                name,
                payload,
                mount,
                expose,
                expose_primary,
                triplets,
                registry,
                ..
            } => {
                check_non_empty(name, "requires[].name must not be empty")?;
                if let Some(p) = payload {
                    check_non_empty(p, "requires[].payload must not be empty when present")?;
                }
                check_edge_triplets(triplets)?;
                check_edge_registry(registry)?;
                if let Some(m) = mount {
                    check_abs_path(m, "requires[].mount must be absolute (consumer-declared)")?;
                }
                // spec 32 §1: mount and expose are the orthogonal axes —
                // an edge declaring NEITHER opens no surface and is a
                // contentless dependency, a named error.
                if mount.is_none() && expose.is_empty() {
                    return Err(ManifestError::Invalid(
                        "requires[] executable edge declares neither mount nor expose — a contentless edge opens no surface",
                    ));
                }
                // spec 32 §1: the spawn-surface grammar is spec 30 §1's,
                // and the depended capability must itself be surfaced.
                check_expose_names(expose, expose_primary)?;
                if !expose.is_empty() && !expose.iter().any(|e| e == name) {
                    return Err(ManifestError::Invalid(
                        "requires[] executable edge with expose requires name ∈ expose — the depended capability must be surfaced",
                    ));
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// AUGMENTS (spec 03 §2.8 — `augments:`, additive: schema_minor 10)
// ---------------------------------------------------------------------

/// The mount-position marker a runtime-form augments edge rides on the
/// handoff wire (`<image>:<slot>:role+<grant>` — spec 03 §2.8's layout
/// grant amendment): the loader emits it, the driver resolves role →
/// path against the env image's declared grants. One owner, both sides
/// of the wire. The separator is `+`, never `:` — the triple grammar
/// right-splits on the last two colons, so the mount position carries
/// no colon.
pub const AUGMENT_ROLE_PREFIX: &str = "role+";

/// Press-tooling provenance of a deduped slice (`built_against:`): the
/// exact base release whose gem-closure inventory the press subtracted.
/// Its PRESENCE is what makes the slice a gem-closure slice — the
/// binding rule (exact pin) applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltAgainst {
    /// The exact base version whose inventory was subtracted.
    pub version: String,
    /// The subtracted closure's digest (64 lowercase hex).
    pub closure_sha256: String,
}

/// The runtime-side grant's content convention (spec 03 §2.8's
/// layout-grants amendment): which multi-home/search semantics the
/// mounted slices ride. `Files` is opaque content the runtime's own code
/// enumerates; the other three are the engines' import-root conventions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutKind {
    /// A mini GEM_HOME per slice (gems/, specifications/).
    GemHome,
    /// A flat import-root tree (python's site-packages shape).
    PythonSite,
    /// A flat package-root tree (node's node_modules shape).
    NodeModules,
    /// Opaque content.
    Files,
}

/// One runtime-side layout grant (spec 03 §2.8, additive — schema_minor
/// 17): a symbolic `role` the runtime opens for slice augmentation, the
/// VFS-absolute directory slices mount BELOW (`<slices_at>/<slice>`),
/// the content convention, and the environment variable the driver
/// extends (AFTER the runtime's own entries — the runtime's stdlib wins
/// every name collision).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutGrant {
    /// The symbolic name slices augment by (`site-packages`, `gems`, …).
    pub role: String,
    /// VFS-absolute directory the slices mount below. The runtime's env
    /// image leaves it EMPTY (the factory proves it at build), so a slice
    /// never shadows the runtime's own library tree.
    pub slices_at: String,
    pub layout: LayoutKind,
    /// The environment variable the driver extends with each attached
    /// slice's mount (GEM_PATH / PYTHONPATH / NODE_PATH / …).
    pub search_env: String,
}

impl LayoutGrant {
    fn validate(&self) -> Result<(), ManifestError> {
        check_non_empty(&self.role, "layout_grants[].role must not be empty")?;
        check_non_empty(
            &self.search_env,
            "layout_grants[].search_env must not be empty",
        )?;
        if !self.slices_at.starts_with('/') {
            return Err(ManifestError::InvalidOwned(format!(
                "layout_grants[].slices_at {:?} is not absolute",
                self.slices_at
            )));
        }
        Ok(())
    }
}

/// One `augments:` entry — the REVERSE dependency edge (spec 03 §2.8).
/// MECE per entry: exactly the payload form (attach below an app
/// payload's declared extension point) or the runtime form (augment the
/// runtime's layout grant, schema_minor 18). An entry mixing the two
/// forms matches NEITHER variant (both deny unknown keys) and fails the
/// manifest parse with the untagged-enum error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AugmentsEdge {
    /// The payload form (`{payload, constraint, extension_point,
    /// built_against?}`).
    Payload(AugmentsPayloadEdge),
    /// The runtime form (`{runtime, role, constraint}`) — augment the
    /// engine runtime's declared `layout_grants` role.
    Runtime(AugmentsRuntimeEdge),
}

/// The payload form of an `augments:` entry: this slice extends the
/// named base payload and attaches below the base's declared extension
/// point. The constraint binds against the base's RESOLVED version;
/// dispatch semantics live in spec 07 §2 step 3a.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AugmentsPayloadEdge {
    /// The base payload's name.
    pub payload: String,
    /// The constraint against the base's RESOLVED version. A gem-closure
    /// slice (one carrying `built_against`) pins EXACTLY (`= x.y.z`) —
    /// the binding rule: subtraction is sound only against the exact
    /// inventory it subtracted. Range constraints remain legal for
    /// content that honestly spans (a `layout: files` pack carries no
    /// `built_against`).
    pub constraint: Constraint,
    /// The base's declared `extension_points[].name`.
    pub extension_point: String,
    /// Press-tooling provenance — the exact base release whose closure
    /// inventory was subtracted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_against: Option<BuiltAgainst>,
}

/// The runtime form of an `augments:` entry (spec 03 §2.8's layout-grant
/// amendment): this slice augments the resolved runtime's declared
/// `layout_grants` role. The constraint binds against the runtime's
/// `language_version` line (spec 05 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AugmentsRuntimeEdge {
    /// The engine name (spec 05 §5's engine spelling).
    pub runtime: String,
    /// The runtime's declared `layout_grants[].role`.
    pub role: String,
    /// The constraint against the runtime's language line.
    pub constraint: Constraint,
}

impl AugmentsEdge {
    fn validate(&self) -> Result<(), ManifestError> {
        match self {
            AugmentsEdge::Payload(edge) => edge.validate(),
            AugmentsEdge::Runtime(edge) => edge.validate(),
        }
    }
}

impl AugmentsPayloadEdge {
    fn validate(&self) -> Result<(), ManifestError> {
        check_non_empty(&self.payload, "augments[].payload must not be empty")?;
        check_non_empty(
            &self.extension_point,
            "augments[].extension_point must not be empty",
        )?;
        if let Some(built) = &self.built_against {
            check_non_empty(
                &built.version,
                "augments[].built_against.version must not be empty",
            )?;
            check_sha256(
                &built.closure_sha256,
                "augments[].built_against.closure_sha256 must be 64 lowercase hex",
            )?;
            // The binding rule (spec 03 §2.8): a slice deduped against
            // the base's closure pins EXACTLY — one slice release per
            // base release, shipped in lockstep.
            if !self.constraint.is_exact_pin() {
                return Err(ManifestError::Invalid(
                    "augments[].constraint must pin exactly (\"= x.y.z\") when built_against is declared — the gem-closure subtraction is sound only against the exact inventory it subtracted",
                ));
            }
        }
        Ok(())
    }
}

impl AugmentsRuntimeEdge {
    fn validate(&self) -> Result<(), ManifestError> {
        check_non_empty(&self.runtime, "augments[].runtime must not be empty")?;
        check_non_empty(&self.role, "augments[].role must not be empty")?;
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The manifest itself
// ---------------------------------------------------------------------

/// One `library_aliases:` entry (spec 03 §2.5, additive — schema_minor
/// 2): the exact bare name a loader call presents (`name` — no path
/// separator, no drive qualifier) resolving to the in-image absolute
/// file `path`. The declarative half of the windows Class-L bare-name
/// rule (spec 22 §2.1): a bare name matching no entry is a HOST
/// reference and passes through untouched; matching is verbatim and
/// case-insensitive (the windows loader's own comparison), never
/// extension-completed (`foo` does not match `foo.dll`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryAlias {
    /// The exact bare spelling a loader call presents.
    pub name: String,
    /// The in-image absolute file the name resolves to.
    pub path: String,
}

/// A check's `entry` (spec 26 §1): EITHER the reserved spelling `self` —
/// legal only when `identity.kind == Runtime` (§1.1: the runtime exe
/// itself, with the env image mounted) — OR the absolute in-image path
/// of the executable the check runs. A check never names a host system
/// executable (invariant 1). ABSENT `entry` is not this type's question:
/// it makes the check STRUCTURAL (see [`Check`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckEntry {
    /// `self` — the runtime exe (runtime slices only, spec 26 §1.1).
    SelfExe,
    /// An absolute in-image path.
    Path(String),
}

impl Serialize for CheckEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            CheckEntry::SelfExe => s.serialize_str("self"),
            CheckEntry::Path(p) => s.serialize_str(p),
        }
    }
}

impl<'de> Deserialize<'de> for CheckEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<CheckEntry, D::Error> {
        let s = String::deserialize(d)?;
        Ok(if s == "self" {
            CheckEntry::SelfExe
        } else {
            CheckEntry::Path(s)
        })
    }
}

/// A platform family of a check's `when:` filter (spec 26 §1): the OS
/// family axis (`windows | macos | linux`), NOT the spec 03 §3 triplet
/// axis — a check's filter is behavioral (the engine's per-platform
/// SKIP), never ABI-bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckPlatform {
    Windows,
    Macos,
    Linux,
}

/// One `needs:` entry of a check (spec 26 §1: additive host needs for
/// the check run ONLY — rare): a minimal mirror of the spec 23 §2 D1
/// entry grammar, `{path, access, when?, why?}`. The engine composes
/// them into the run's effective policy; the model only carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckNeed {
    /// Host path (absolute, or a spec 23 §2 symbolic atom).
    pub path: String,
    /// The grant bit — the same `ro | rw` axis as the jail model.
    pub access: crate::jail::JailAccess,
    /// Optional platform filter (the OS family axis).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<CheckPlatform>,
    /// Documentation for the reviewer (spec 23 §2's `why`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// A check's `requires:` block (spec 26 §1): the capabilities the
/// resolved composition must provide. An unmet prerequisite SKIPs the
/// check (loud, the missing capability named), never FAILs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRequires {
    pub provides: Vec<String>,
}

/// A check's `expect:` block (spec 26 §1) — the assertions. Byte-golden
/// assertions do not exist by construction: there is no such field
/// (output bytes churn with dependency versions; the Homebrew test's
/// `assert_path_exists` is the parity bar, invariant 8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckExpect {
    /// Expected exit status (default 0).
    #[serde(default, skip_serializing_if = "u32_is_zero")]
    pub exit: u32,
    /// Scratch-relative paths asserted to exist and be non-empty after
    /// the run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// One regex the run's stdout must match. Carried UNCOMPILED — tpkg
    /// has no regex dependency by design; the check engine (spec 26 §2)
    /// compiles it at run time. Validated here only for non-emptiness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    /// In-image absolute paths asserted to exist and be non-empty — the
    /// STRUCTURAL check's assertion channel (spec 26 §1.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_files: Vec<String>,
}

impl CheckExpect {
    fn is_default(&self) -> bool {
        self == &CheckExpect::default()
    }
}

fn u32_is_zero(v: &u32) -> bool {
    *v == 0
}

/// One `checks:` entry (spec 26 §1, additive — schema_minor 3): the
/// payload's own acceptance contract, declared in-image — "given my
/// declared needs, I do my one real thing". Any kind may declare checks.
///
/// The shape is decided by ONE key, never a `kind:` flag (MECE, spec 26
/// §1.1): a check WITH `entry` is an EXEC check (the engine runs it
/// under the resolved composition); a check WITHOUT `entry` is a
/// STRUCTURAL check (the data-slice shape — the engine mounts the image
/// and asserts `expect.image_files`, no runtime, no composition).
///
/// The fixture families are MECE across the two `checks:` contexts
/// (spec 26 §2.1): a SLICE manifest speaks the in-image `fixtures`; a
/// COMPOSITION document (which has no image of its own) speaks
/// `fixtures_inline`/`fixtures_host`. Each family is a named validation
/// error in the other's context ([`Check::validate`] vs
/// [`Check::validate_composition`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// Exec checks: the in-image executable — or `self` on a runtime
    /// slice (spec 26 §1.1). Absent ⇒ STRUCTURAL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<CheckEntry>,
    /// Exec-check argv. `{scratch}` is the ONE substitution token (the
    /// per-run host scratch directory, spec 26 §2) — at most one
    /// occurrence per entry; every other spelling is literal
    /// passthrough. The engine substitutes; the model only carries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// In-image fixtures directory whose CONTENTS land at the HOST
    /// scratch root (never VFS-spelled — the consumer may be the
    /// payload's own raw-surface component, spec 26 §1). Exec-only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures: Option<String>,
    /// Composition-check fixture source (spec 26 §2.1): fixture name →
    /// content, written into the scratch root. Valid ONLY in a
    /// composition document's `checks:` block (a composition has no
    /// image of its own); a slice manifest declaring it is a named
    /// validation error — the fixture families are MECE.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fixtures_inline: BTreeMap<String, String>,
    /// Composition-check fixture source (spec 26 §2.1): a path relative
    /// to the composition FILE (the org repo's checked-in fixtures),
    /// copied to scratch. Valid ONLY in a composition document (the same
    /// MECE rule as [`Check::fixtures_inline`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures_host: Option<String>,
    /// The assertions (absent = the default `exit: 0`).
    #[serde(default, skip_serializing_if = "CheckExpect::is_default")]
    pub expect: CheckExpect,
    /// Additive host needs for the check run ONLY (spec 23 §2 grammar).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<CheckNeed>,
    /// Composition prerequisites; unmet ⇒ SKIP, never FAIL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<CheckRequires>,
    /// Platform filter (the OS family axis); absent = every platform.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<CheckPlatform>,
    /// Per-check timeout in seconds; expiry is a FAIL (spec 26 §2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

/// The check-name grammar (spec 26 §1): names appear in report lines
/// and scratch dir names — `[A-Za-z0-9][A-Za-z0-9._-]*`. Uniqueness is
/// enforced by the map's own deserializer (see `checks_map`). Public so
/// the composition-document model (spec 26 §2.1) validates its own
/// check blocks with the same rule.
pub fn check_check_name(name: &str) -> Result<(), ManifestError> {
    let ok = matches!(name.bytes().next(), Some(b) if b.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !ok {
        return Err(ManifestError::Invalid(
            "checks[] names must match [A-Za-z0-9][A-Za-z0-9._-]* (they surface in report lines and scratch dir names)",
        ));
    }
    Ok(())
}

/// Serde helper: the checks map refuses a re-declared name — an
/// authoring ambiguity is a named structural error, never a silent
/// winner (the duplicate-alias discipline; serde_norway's plain map read
/// is last-wins, so the refusal lives here, not in `validate`).
/// Public for the other `checks:`-block surface — the spec 26 §2.1
/// composition document (tebako-cli's check engine) deserializes its
/// map through the same refusal.
pub mod checks_map {
    use super::Check;
    use serde::{de, Deserializer};
    use std::collections::BTreeMap;

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, Check>, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = BTreeMap<String, Check>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a map of check name to check")
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = BTreeMap::new();
                while let Some((name, check)) = map.next_entry::<String, Check>()? {
                    if out.insert(name.clone(), check).is_some() {
                        return Err(de::Error::custom(format_args!(
                            "checks: duplicate check name {name:?} — an authoring ambiguity, never a silent winner"
                        )));
                    }
                }
                Ok(out)
            }
        }
        d.deserialize_map(Visitor)
    }
}

impl Check {
    /// The check context the grammar is validated under (spec 26 §2.1's
    /// MECE fixture rule): a SLICE check speaks the in-image `fixtures`;
    /// a COMPOSITION check speaks `fixtures_inline`/`fixtures_host` (the
    /// composition has no image of its own). Each family is a named
    /// error in the other's context.
    fn validate_in(&self, kind: PayloadKind, composition: bool) -> Result<(), ManifestError> {
        match &self.entry {
            Some(CheckEntry::SelfExe) => {
                // §1.1: the reserved spelling names the runtime exe — a
                // tebako artifact paired with the env image. On any
                // other kind it names nothing.
                if kind != PayloadKind::Runtime {
                    return Err(ManifestError::Invalid(
                        "checks[].entry: \"self\" is reserved for kind runtime",
                    ));
                }
            }
            Some(CheckEntry::Path(p)) => {
                check_abs_path(p, "checks[].entry must be absolute (inside the image)")?;
                if p.split('/').any(|component| component == "..") {
                    return Err(ManifestError::Invalid(
                        "checks[].entry must not contain '..' components",
                    ));
                }
            }
            None => {
                // STRUCTURAL (spec 26 §1.1 — the data-slice shape): no
                // exec surface at all, so the exec-only keys are a named
                // error and the only assertion channel is image_files.
                if !self.argv.is_empty() {
                    return Err(ManifestError::Invalid(
                        "checks[].argv is exec-only — a structural check (no entry) declares none",
                    ));
                }
                if self.fixtures.is_some()
                    || !self.fixtures_inline.is_empty()
                    || self.fixtures_host.is_some()
                {
                    return Err(ManifestError::Invalid(
                        "checks[].fixtures/fixtures_inline/fixtures_host are exec-only — a structural check (no entry) declares none",
                    ));
                }
                if self.expect.image_files.is_empty() {
                    return Err(ManifestError::Invalid(
                        "a structural check (no entry) requires a non-empty expect.image_files — its only assertion channel",
                    ));
                }
            }
        }
        for arg in &self.argv {
            if arg.matches("{scratch}").count() > 1 {
                return Err(ManifestError::Invalid(
                    "checks[].argv carries the {scratch} token at most once per entry",
                ));
            }
        }
        if let Some(fixtures) = &self.fixtures {
            check_abs_path(
                fixtures,
                "checks[].fixtures must be absolute (inside the image)",
            )?;
            if fixtures.split('/').any(|component| component == "..") {
                return Err(ManifestError::Invalid(
                    "checks[].fixtures must not contain '..' components",
                ));
            }
        }
        // The fixture-family rule (spec 26 §2.1, MECE): `fixtures` is the
        // slice family's in-image source; `fixtures_inline`/`fixtures_host`
        // are the composition family's. Each is a named error in the
        // other's context (never a silent ignore under the unknown-field
        // rule — these keys are KNOWN, and refused here).
        if composition {
            if self.fixtures.is_some() {
                return Err(ManifestError::Invalid(
                    "checks[].fixtures names an in-image dir a composition does not have — a composition check declares fixtures_inline or fixtures_host",
                ));
            }
        } else if !self.fixtures_inline.is_empty() || self.fixtures_host.is_some() {
            return Err(ManifestError::Invalid(
                "checks[].fixtures_inline/fixtures_host belong to composition checks — a slice check's fixtures are in-image (fixtures:)",
            ));
        }
        for name in self.fixtures_inline.keys() {
            if name.is_empty()
                || name.starts_with('/')
                || name.split('/').any(|c| c == "..")
                || name.split('/').any(|c| c.is_empty())
            {
                return Err(ManifestError::Invalid(
                    "checks[].fixtures_inline names must be non-empty scratch-relative file paths (never absolute, no '..' components)",
                ));
            }
        }
        if let Some(host) = &self.fixtures_host {
            check_non_empty(
                host,
                "checks[].fixtures_host must not be empty (a path relative to the composition file)",
            )?;
            // The absolute spellings of EITHER platform family (POSIX
            // `/…`, windows `X:…`/`\\…`) are refused everywhere — the
            // path is relative to the composition file by contract, and
            // a validator's answer never depends on the host OS.
            let drive_qualified = host.len() >= 2
                && host.as_bytes()[0].is_ascii_alphabetic()
                && host.as_bytes()[1] == b':';
            if host.starts_with('/')
                || host.starts_with('\\')
                || drive_qualified
                || host.split(['/', '\\']).any(|c| c == "..")
            {
                return Err(ManifestError::Invalid(
                    "checks[].fixtures_host must be relative to the composition file (never absolute, no '..' components)",
                ));
            }
        }
        for f in &self.expect.files {
            if f.is_empty() || f.starts_with('/') || f.split('/').any(|c| c == "..") {
                return Err(ManifestError::Invalid(
                    "checks[].expect.files entries must be non-empty scratch-relative paths (never absolute, no '..' components)",
                ));
            }
        }
        if let Some(stdout) = &self.expect.stdout {
            check_non_empty(
                stdout,
                "checks[].expect.stdout must not be empty (one regex the run's stdout must match)",
            )?;
        }
        for f in &self.expect.image_files {
            check_abs_path(
                f,
                "checks[].expect.image_files entries must be absolute (inside the image)",
            )?;
            if f.split('/').any(|component| component == "..") {
                return Err(ManifestError::Invalid(
                    "checks[].expect.image_files entries must not contain '..' components",
                ));
            }
        }
        for need in &self.needs {
            check_non_empty(&need.path, "checks[].needs[].path must not be empty")?;
            if let Some(why) = &need.why {
                check_non_empty(why, "checks[].needs[].why must not be empty when present")?;
            }
        }
        if let Some(requires) = &self.requires {
            if requires.provides.is_empty() || requires.provides.iter().any(|p| p.is_empty()) {
                return Err(ManifestError::Invalid(
                    "checks[].requires.provides must be a non-empty list of non-empty capabilities",
                ));
            }
        }
        if let Some(timeout) = self.timeout {
            if timeout == 0 {
                return Err(ManifestError::Invalid(
                    "checks[].timeout must be positive (seconds)",
                ));
            }
        }
        Ok(())
    }

    /// Slice-context validation (spec 26 §1 — the in-image manifest's
    /// `checks:` block): the grammar with the in-image fixture family.
    fn validate(&self, kind: PayloadKind) -> Result<(), ManifestError> {
        self.validate_in(kind, false)
    }

    /// Composition-context validation (spec 26 §2.1 — a composition
    /// document's `checks:` block): the slice grammar minus the in-image
    /// `fixtures` (the composition has no image), with `entry: self`
    /// still reserved for runtime slices (a composition check names a
    /// mounted slice's executable). Structural composition checks are
    /// legal: the engine asserts `expect.image_files` against the
    /// mounted slice set.
    pub fn validate_composition(&self) -> Result<(), ManifestError> {
        // Any non-runtime kind keeps `self` reserved — the composition
        // document is kind-less, so the runtime-only spelling never
        // binds here.
        self.validate_in(PayloadKind::App, true)
    }
}

/// The payload manifest (spec 03): IDENTITY + PROVIDES + DEPENDS on a
/// common provenance/trust layer, carried at [`PAYLOAD_MANIFEST_PATH`].
///
/// `provides` is kind-specialized — deserializing binds the
/// [`Provides`] variant to `identity.kind` (a mismatch is a structural
/// error, not a validation one); [`PayloadManifest::validate`] re-checks
/// the binding for programmatically built manifests.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PayloadManifest {
    pub identity: Identity,
    pub provides: Provides,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<Requirement>,
    /// The REVERSE dependency edge (spec 03 §2.8, additive —
    /// schema_minor 10; old readers ignore the key, the slice then
    /// simply attaches nothing): non-empty marks this payload an
    /// EXTENSION SLICE of the named base — in-process content only
    /// (`capabilities.exec: false`, enforced at validate), attaching
    /// below the base's declared extension point at dispatch (spec 07
    /// §2 step 3a). Absent = the payload augments nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub augments: Vec<AugmentsEdge>,
    /// The spec-22 §4 class-R boot materialization list (additive —
    /// schema_minor 1; old readers ignore it, new readers enforce):
    /// absolute in-image paths of regular files the driver extracts to
    /// the exec cache after the mounts, before the interpreter handoff.
    /// Any kind may declare it (the runtime env image's own resource
    /// default is the canonical entry). Absent = nothing to materialize.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materialize: Vec<String>,
    /// The spec-22 §4 directory arm of boot materialization (additive —
    /// schema_minor 19; old readers ignore it, new readers enforce):
    /// absolute in-image paths of DIRECTORIES the driver extracts
    /// recursively into the exec cache after the mounts — the windows
    /// native-data seam (tebako#1192: a native extension's OS-level IO
    /// never walks the interpreter's patched path, so in-image data a
    /// native library reads must exist on the host). Any kind may
    /// declare it. The boot effect is windows-only: POSIX interposes
    /// below libc, so native code there already reads the mounted image
    /// and the declaration is inert. Absent = nothing to materialize.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub materialize_dirs: Vec<String>,
    /// The spec-22 §2.1 windows Class-L bare-name declarations
    /// (additive — schema_minor 2; old readers ignore it, new readers
    /// enforce): the ONLY bare library names resolving to the image's
    /// own files. Any kind may declare; no platform filter (native
    /// images are triplet-bound — an alias is platform surface by
    /// construction). Absent = no declared aliases.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_aliases: Vec<LibraryAlias>,
    /// The spec-26 §1 payload checks (additive — schema_minor 3; old
    /// readers ignore the key, new readers enforce): the payload's own
    /// acceptance contracts, check-name → [`Check`]. Any kind may
    /// declare; a re-declared name is a named structural error (the
    /// duplicate-alias discipline, never a silent winner). Absent = no
    /// declared checks (an executable kind declaring none is a
    /// press-time lint WARNING — spec 26 §1 — never a manifest error).
    /// Note the map renders sorted on serialize; spec 26 §2's
    /// declaration-order run rule is the ENGINE's read of the in-image
    /// YAML mapping, not this model's storage order.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub checks: BTreeMap<String, Check>,
    /// The minimum tebako version of the runtime tooling this payload
    /// runs on (spec 03 §2.9, additive — schema_minor 15, tebako#666;
    /// old readers ignore the key): set when the payload starts
    /// depending on a newer runtime/driver capability. Resolution
    /// discards cached runtimes below the floor and fetches instead
    /// (spec 05 §5); a runtime/driver below the floor refuses the
    /// manifest BY NAME (spec 17 §8) instead of failing with
    /// payload-blaming wording. Absent = no floor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_runtime_tebako: Option<String>,
    /// The slice author's interpreter-option defaults (spec 03 §2.7,
    /// additive — schema_minor 8; old readers ignore the key and ship
    /// the interpreter's built-in default): ordered KEY=VALUE pairs the
    /// dispatcher exports into the runtime process at dispatch, subject
    /// to the spec 07 §9.1 chain (user env > user config > package
    /// manifest > this map > interpreter built-in). Any kind may
    /// declare. Keys obey [`valid_interp_env_key`]; values are literal
    /// strings — no expansion, no execution, no references. Absent = the
    /// slice declares no defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub interp_env: BTreeMap<String, String>,
    /// The packager's env pass-through list (spec 03 §2.10, additive —
    /// schema_minor 16, tebako#737; old readers ignore the key):
    /// `TEBAKO_*` variable names the packaged run KEEPS despite the
    /// driver's packager-credential scrub (every non-contract
    /// `TEBAKO_*` variable is blanked at boot — a packaged app must
    /// not exfiltrate the packager's credentials, TEBAKO_GITHUB_TOKEN
    /// above all). Names are `TEBAKO_`-prefixed uppercase
    /// alphanumerics/underscore; anything else is a named manifest
    /// error at parse. Absent = the scrub takes everything
    /// non-contract.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_pass: Vec<String>,
    /// The runtime env-image profile this payload is pinned to (spec 03
    /// §2.11, additive — schema_minor 22; old readers ignore the key):
    /// `full` (the default — an ABSENT key reads `full`, the compat
    /// window) or `lean` (the runtime's lean env image, a DISTINCT
    /// runtime row — spec 05 §5, spec 13 §2a). Resolution picks ONLY the
    /// declared profile's row: a `full`-pinned payload never resolves a
    /// `lean` row, and a `lean`-pinned payload never falls back to
    /// `full`. A kind with no runtime choice (`data`, `language`) may
    /// not declare one (named manifest error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_profile: Option<crate::runtime_store::RuntimeProfile>,
}

impl<'de> Deserialize<'de> for PayloadManifest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PayloadManifest, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            identity: Identity,
            provides: serde_norway::Value,
            #[serde(default)]
            requires: Vec<Requirement>,
            #[serde(default)]
            augments: Vec<AugmentsEdge>,
            #[serde(default)]
            materialize: Vec<String>,
            #[serde(default)]
            materialize_dirs: Vec<String>,
            #[serde(default)]
            library_aliases: Vec<LibraryAlias>,
            #[serde(default, deserialize_with = "checks_map::deserialize")]
            checks: BTreeMap<String, Check>,
            #[serde(default)]
            min_runtime_tebako: Option<String>,
            #[serde(default)]
            interp_env: BTreeMap<String, String>,
            #[serde(default)]
            env_pass: Vec<String>,
            #[serde(default)]
            runtime_profile: Option<crate::runtime_store::RuntimeProfile>,
        }
        let raw = Raw::deserialize(d)?;
        let provides = match raw.identity.kind {
            PayloadKind::App => Provides::App(
                AppProvides::deserialize(raw.provides).map_err(serde::de::Error::custom)?,
            ),
            PayloadKind::Runtime => Provides::Runtime(
                RuntimeProvides::deserialize(raw.provides).map_err(serde::de::Error::custom)?,
            ),
            PayloadKind::Data => Provides::Data(
                DataProvides::deserialize(raw.provides).map_err(serde::de::Error::custom)?,
            ),
            PayloadKind::Toolkit => Provides::Toolkit(
                ToolkitProvides::deserialize(raw.provides).map_err(serde::de::Error::custom)?,
            ),
            PayloadKind::Language => Provides::Other(
                BTreeMap::<String, serde_norway::Value>::deserialize(raw.provides)
                    .map_err(serde::de::Error::custom)?,
            ),
        };
        Ok(PayloadManifest {
            identity: raw.identity,
            provides,
            requires: raw.requires,
            augments: raw.augments,
            materialize: raw.materialize,
            materialize_dirs: raw.materialize_dirs,
            library_aliases: raw.library_aliases,
            checks: raw.checks,
            min_runtime_tebako: raw.min_runtime_tebako,
            interp_env: raw.interp_env,
            env_pass: raw.env_pass,
            runtime_profile: raw.runtime_profile,
        })
    }
}

impl PayloadManifest {
    /// The runtime env-image profile this payload pins (spec 03 §2.11):
    /// the declared `runtime_profile`, else `full` — an absent key reads
    /// `full` (the compat window; every pre-profile manifest resolved the
    /// full env image). The ONE reader the dispatcher, the installer and
    /// the inspect surfaces share.
    pub fn runtime_profile(&self) -> crate::runtime_store::RuntimeProfile {
        self.runtime_profile.unwrap_or_default()
    }

    /// Parse and validate a payload manifest from YAML text.
    ///
    /// This is the CONSUMER arm (dispatch/install/spawn/info): it never
    /// refuses a published, previously valid artifact — the schema
    /// evolution law (spec 18 §3) forbids a MINOR-era reader tightening
    /// that invalidates pre-existing documents (tebako#556). Rules that
    /// discipline NEW authoring live in [`Self::validate_authoring`].
    pub fn from_yaml(text: &str) -> Result<PayloadManifest, ManifestError> {
        let manifest: PayloadManifest = serde_norway::from_str(text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// The PRODUCER arm (`tebako publish` — the registry-emission gate):
    /// everything `validate()` checks, plus the authoring rules that a
    /// pre-axis published manifest legitimately violates and must
    /// therefore never hit a consumer path. First such rule (spec 28
    /// §8): an `abi` in force REQUIRES `implementation` — an ABI is
    /// per-implementation by construction. Pre-axis artifacts
    /// (metanorma 1.16.9-*, xml2rfc 3.34.0) declare `abi` without it and
    /// stay dispatchable, installable, checkable, and composable through
    /// the compat window; anything newly PUBLISHED must name the
    /// implementation (nothing authoring-dirty becomes resolvable).
    /// Second (spec 03 §2.8, schema_minor 10): a declared `gem-home`
    /// extension point REQUIRES the generated `gems` inventory —
    /// consumers only ever READ `gems` for the informational overlap
    /// journal, so dispatch never refuses over it.
    pub fn validate_authoring(&self) -> Result<(), ManifestError> {
        self.validate()?;
        // spec 07 §1a: the declared shim-name alphabet is an AUTHORING
        // rule. Published manifests authored before it (and real command
        // names carrying a dot) stay consumable; anything newly pressed
        // or published must use the dot-free `[a-z0-9][a-z0-9_-]*`
        // primary/secondary grammar on every name that can surface as a
        // shim.
        match &self.provides {
            Provides::App(app) => {
                for ep in &app.entrypoints {
                    check_shim_component_name(&ep.name, "provides.entrypoints[].name")?;
                }
            }
            Provides::Runtime(rt) => {
                for ep in &rt.entrypoints {
                    check_shim_component_name(&ep.name, "provides.entrypoints[].name")?;
                }
            }
            Provides::Toolkit(tk) => {
                for exe in &tk.executables {
                    check_shim_component_name(&exe.name, "provides.executables[].name")?;
                }
            }
            Provides::Data(_) | Provides::Other(_) => {}
        }
        for req in &self.requires {
            let (expose, expose_primary) = match req {
                Requirement::Runtime {
                    expose,
                    expose_primary,
                    ..
                }
                | Requirement::Executable {
                    expose,
                    expose_primary,
                    ..
                } => (expose, expose_primary),
                _ => continue,
            };
            for e in expose {
                check_shim_component_name(e, "requires[].expose[]")?;
            }
            for e in expose_primary {
                check_shim_component_name(e, "requires[].expose_primary[]")?;
            }
        }
        if let Provides::App(app) = &self.provides {
            for ep in &app.entrypoints {
                if let Some(reqs) = &ep.runtime_requirement {
                    for req in reqs.entries() {
                        if req.abi.is_some() && req.implementation.is_none() {
                            return Err(ManifestError::Invalid(
                                "provides.entrypoints[].runtime_requirement: an abi in force requires implementation (an ABI is per-implementation by construction — authoring rule, enforced at press/publish; pre-axis published manifests stay dispatchable)",
                            ));
                        }
                    }
                }
            }
            if app
                .extension_points
                .iter()
                .any(|p| p.layout == ExtensionLayout::GemHome)
                && app.gems.is_none()
            {
                return Err(ManifestError::Invalid(
                    "provides.gems is REQUIRED when a gem-home extension point is declared — the KEY's presence, not its length: an empty inventory (gems: []) validly states the base stages no gems of its own; generated by the builder's specifications/*.gemspec scan, never hand-authored",
                ));
            }
        }
        Ok(())
    }

    /// Parse + the authoring validation (the producer arm of
    /// [`Self::from_yaml`]) — the publish call shape.
    pub fn from_yaml_authoring(text: &str) -> Result<PayloadManifest, ManifestError> {
        let manifest: PayloadManifest = serde_norway::from_str(text)?;
        manifest.validate_authoring()?;
        Ok(manifest)
    }

    /// Validate and serialize to YAML text.
    pub fn to_yaml(&self) -> Result<String, ManifestError> {
        self.validate()?;
        Ok(crate::yaml_compat::quote_yaml11_scalars(
            &serde_norway::to_string(self)?,
        ))
    }

    /// The declared `min_runtime_tebako` floor of a manifest TEXT,
    /// tolerantly extracted (spec 03 §2.9, tebako#666) — for the
    /// stale-runtime error path, where the manifest may use grammar this
    /// reader predates and the full parse has ALREADY failed. A
    /// top-level string scalar only; anything else (absent, non-scalar,
    /// unparsable YAML) is None and the caller keeps the plain
    /// corrupt-manifest wording.
    pub fn declared_min_runtime_tebako(text: &str) -> Option<String> {
        let value: serde_norway::Value = serde_norway::from_str(text).ok()?;
        value
            .get("min_runtime_tebako")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }

    /// The declared `identity.schema_minor` of a manifest TEXT,
    /// tolerantly extracted (tebako#536) — for the parse-failure error
    /// path, where the document almost certainly speaks grammar this
    /// reader predates and the full parse has ALREADY failed. A
    /// non-negative integer scalar only; anything else (absent,
    /// non-integer, unparsable YAML) is None and the caller keeps the
    /// plain corrupt-manifest wording.
    pub fn declared_schema_minor(text: &str) -> Option<u32> {
        let value: serde_norway::Value = serde_norway::from_str(text).ok()?;
        value
            .get("identity")
            .and_then(|i| i.get("schema_minor"))
            .and_then(|v| v.as_u64())
            .and_then(|n| u32::try_from(n).ok())
    }

    /// Semantic checks beyond the serde structure: schema version,
    /// kind ↔ provides binding, the locked capability truth tables,
    /// digest/keyid shapes, signing/encryption state consistency, the
    /// absolute-path rules, the
    /// materialize grammar (spec 22 §4), the library_aliases
    /// grammar (spec 03 §2.5 / spec 22 §2.1), the checks grammar
    /// (spec 26 §1: name grammar, exec/structural split, `entry: self`
    /// kind binding, path rules, platform filter), the augments
    /// grammar (spec 03 §2.8: edge shape, exact-pin binding rule,
    /// content-only lock), and the interp_env key grammar (spec 03
    /// §2.7), and the runtime_profile kind rule (spec 03 §2.11). Unknown
    /// keys are
    /// tolerated everywhere (only `annotations` is lossless by contract).
    pub fn validate(&self) -> Result<(), ManifestError> {
        self.identity.validate()?;
        // spec 03 §2.11 (schema_minor 22): the runtime env-image profile
        // is a RUNTIME choice — only the kinds that can carry a runtime
        // may declare one. A data slice or a language shard declaring a
        // profile is a contradiction, named at parse.
        if self.runtime_profile.is_some()
            && matches!(
                self.identity.kind,
                PayloadKind::Data | PayloadKind::Language
            )
        {
            return Err(ManifestError::Invalid(
                "runtime_profile is meaningless on a payload that carries no runtime (only app, toolkit and runtime payloads may declare it — spec 03 §2.11)",
            ));
        }
        let bound = matches!(
            (self.identity.kind, &self.provides),
            (PayloadKind::App, Provides::App(_))
                | (PayloadKind::Runtime, Provides::Runtime(_))
                | (PayloadKind::Data, Provides::Data(_))
                | (PayloadKind::Toolkit, Provides::Toolkit(_))
                | (PayloadKind::Language, Provides::Other(_))
        );
        if !bound {
            return Err(ManifestError::Invalid(
                "provides does not match identity.kind",
            ));
        }
        self.provides.validate()?;
        for req in &self.requires {
            req.validate()?;
        }
        // spec 03 §2.8 (schema_minor 10): the reverse edge. A slice is
        // in-process CONTENT — `capabilities.exec: false`. The per-kind
        // truth tables pin app/runtime to exec: true, so the lock keeps
        // `augments` off the executable kinds (an extension carrying
        // executables rides the forward requires/expose machinery,
        // spec 30 — MECE); Provides::Other declares no capabilities and
        // has nothing to lock.
        for edge in &self.augments {
            edge.validate()?;
        }
        if !self.augments.is_empty() {
            let exec = match &self.provides {
                Provides::App(p) => Some(p.capabilities.exec),
                Provides::Runtime(p) => Some(p.capabilities.exec),
                Provides::Data(p) => Some(p.capabilities.exec),
                Provides::Toolkit(p) => Some(p.capabilities.exec),
                Provides::Other(_) => None,
            };
            if exec == Some(true) {
                return Err(ManifestError::Invalid(
                    "augments declares an extension slice — in-process CONTENT only: capabilities.exec must be false",
                ));
            }
        }
        // spec 33 §1/§2 (schema_minor 6): the on_runtime coupling. On a
        // kind:runtime payload an expose-less `kind: runtime` requires
        // entry is an OWNER edge — at most one, and the
        // `provides.on_runtime` block exists iff one does (both
        // directions named errors: the composition declares its rewrite
        // or it is not a composition). On a NON-runtime payload an
        // expose-less runtime edge is spec 30's ordinary dependency (it
        // surfaces no shim names) — never an owner edge, and no block
        // can exist (the field lives on RuntimeProvides only).
        if let Provides::Runtime(rt) = &self.provides {
            let owner_edges = self
                .requires
                .iter()
                .filter(|r| matches!(r, Requirement::Runtime { expose, .. } if expose.is_empty()))
                .count();
            if owner_edges > 1 {
                return Err(ManifestError::Invalid(
                    "requires[] carries more than one owner edge (expose-less entries of kind: runtime) — a runtime composes on at most one owner; a runtime needing two process owners is two payloads",
                ));
            }
            match (owner_edges, &rt.on_runtime) {
                (1, None) => {
                    return Err(ManifestError::Invalid(
                        "a kind: runtime payload with an owner edge (an expose-less requires entry of kind: runtime) must declare provides.on_runtime — the composition declares its rewrite or it is not a composition",
                    ));
                }
                (0, Some(_)) => {
                    return Err(ManifestError::Invalid(
                        "provides.on_runtime requires exactly one owner edge (an expose-less requires entry of kind: runtime) — the block declares the composition the edge names",
                    ));
                }
                _ => {}
            }
        }
        // spec 30 §3, extended one class by spec 32 §1: an exposed
        // depended-entry name never collides with the payload's OWN
        // entrypoints — a named error at press, whether the exposing edge
        // is a runtime edge or an executable edge (this cross-field rule
        // is the model's; the JSON Schema cannot express the set
        // intersection).
        if let Provides::App(app) = &self.provides {
            for req in &self.requires {
                let expose = match req {
                    Requirement::Runtime { expose, .. } => expose,
                    Requirement::Executable { expose, .. } => expose,
                    _ => continue,
                };
                for e in expose {
                    if app.entrypoints.iter().any(|ep| &ep.name == e) {
                        return Err(ManifestError::Invalid(
                            "requires[].expose[] collides with the payload's own entrypoint name",
                        ));
                    }
                }
            }
        }
        for p in &self.materialize {
            check_abs_path(p, "materialize[] must be absolute (inside the image)")?;
            if p.split('/').any(|component| component == "..") {
                return Err(ManifestError::Invalid(
                    "materialize[] must not contain '..' components (the extraction target derives from the entry)",
                ));
            }
        }
        // spec 03 §2.4a (schema_minor 19): the directory arm rides the
        // same path grammar; an entry colliding with a materialize file
        // entry is contradictory by construction (one path cannot be
        // both a whole file and a subtree root) — a named structural
        // error, never a guess at which arm wins.
        for p in &self.materialize_dirs {
            check_abs_path(p, "materialize_dirs[] must be absolute (inside the image)")?;
            if p.split('/').any(|component| component == "..") {
                return Err(ManifestError::Invalid(
                    "materialize_dirs[] must not contain '..' components (the extraction target derives from the entry)",
                ));
            }
            if self.materialize.iter().any(|f| f == p) {
                return Err(ManifestError::Invalid(
                    "materialize_dirs[] collides with a materialize[] entry — one path cannot be both a whole file and a subtree root",
                ));
            }
        }
        // spec 03 §2.9 (schema_minor 15): the min-runtime floor carries
        // the version shape — 1..=4 dot-separated components of the
        // schema_minor-12 component grammar (leading decimals, optional
        // -label suffix).
        if let Some(floor) = &self.min_runtime_tebako {
            let components: Vec<&str> = floor.split('.').collect();
            if components.is_empty()
                || components.len() > 4
                || !components.iter().all(|c| check_constraint_component(c))
            {
                return Err(ManifestError::Invalid(
                    "min_runtime_tebako must be 1..=4 dot-separated components (leading decimals, optional -label suffix)",
                ));
            }
        }
        // spec 03 §2.10 (schema_minor 16): every env_pass name is a
        // TEBAKO_-prefixed variable of uppercase alphanumerics and
        // underscore — the scrub's opt-in may only name what the scrub
        // itself could take.
        for name in &self.env_pass {
            let body = name.strip_prefix("TEBAKO_").unwrap_or("");
            if body.is_empty()
                || !body
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(ManifestError::Invalid(
                    "env_pass entries must be TEBAKO_-prefixed variable names (uppercase alphanumerics and underscore)",
                ));
            }
        }
        for (i, alias) in self.library_aliases.iter().enumerate() {
            check_non_empty(&alias.name, "library_aliases[].name must be non-empty")?;
            // The bare-name grammar (spec 03 §2.5): no path separator,
            // no drive qualifier. Rejecting ':' covers the drive form
            // ('C:foo.dll') and every other qualified spelling.
            if alias
                .name
                .bytes()
                .any(|b| b == b'/' || b == b'\\' || b == b':')
            {
                return Err(ManifestError::Invalid(
                    "library_aliases[].name must be a bare name — no path separator, no drive qualifier",
                ));
            }
            check_abs_path(
                &alias.path,
                "library_aliases[].path must be absolute (inside the image)",
            )?;
            if alias.path.split('/').any(|component| component == "..") {
                return Err(ManifestError::Invalid(
                    "library_aliases[].path must not contain '..' components (the materialization target derives from the entry)",
                ));
            }
            // A duplicate name within one image is an authoring
            // ambiguity — a named manifest error, never a silent winner
            // (the comparison is the match rule: verbatim,
            // case-insensitive).
            if self.library_aliases[..i]
                .iter()
                .any(|prior| prior.name.eq_ignore_ascii_case(&alias.name))
            {
                return Err(ManifestError::Invalid(
                    "library_aliases[] declares a duplicate name (case-insensitive) — an authoring ambiguity, never a silent winner",
                ));
            }
        }
        for (name, check) in &self.checks {
            check_check_name(name)?;
            check.validate(self.identity.kind)?;
        }
        // spec 03 §2.7 (schema_minor 8): the interp_env key grammar —
        // the named grammar error at READ, never a silent skip.
        for key in self.interp_env.keys() {
            if !valid_interp_env_key(key) {
                return Err(ManifestError::InvalidOwned(format!(
                    "interp_env key '{key}' is malformed — the grammar is [A-Z_][A-Z0-9_]*, and the TEBAKO_ namespace is dispatcher/driver-owned, never payload-declared"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(c: u8) -> String {
        // deterministic 64-hex placeholder
        (0..64)
            .map(|i| b"0123456789abcdef"[((c + i as u8) % 16) as usize] as char)
            .collect()
    }

    #[test]
    fn vfs_drive_reads_the_root_drive() {
        assert_eq!(vfs_drive("A:/t"), Some("A:"));
        assert_eq!(vfs_drive("a:/t"), Some("a:"));
        assert_eq!(vfs_drive("A:"), Some("A:"));
        assert_eq!(vfs_drive("/__tfs__"), None);
        assert_eq!(vfs_drive("//share/x"), None);
        assert_eq!(vfs_drive("1:/x"), None);
        assert_eq!(vfs_drive(""), None);
    }

    #[test]
    fn qualify_mount_qualifies_posix_absolute_mounts_onto_the_drive() {
        assert_eq!(qualify_mount("/bench-fixture", "A:/t"), "A:/bench-fixture");
        assert_eq!(qualify_mount("/", "A:/t"), "A:/");
        // POSIX roots carry no drive: the declared mount, unchanged
        assert_eq!(
            qualify_mount("/bench-fixture", "/__tfs__"),
            "/bench-fixture"
        );
        // a relative mount is never qualified
        assert_eq!(qualify_mount("rel/x", "A:/t"), "rel/x");
        // already drive-qualified: unchanged
        assert_eq!(qualify_mount("A:/x", "A:/t"), "A:/x");
    }

    #[test]
    fn platform_triplet_roundtrip() {
        for p in Platform::ALL {
            assert_eq!(Platform::from_triplet(p.as_triplet()), Some(p));
        }
        assert_eq!(Platform::from_triplet("x86_64-unknown-linux-gnu"), None);
        assert_eq!(Platform::from_triplet("universal"), None);
        assert_eq!(Platform::from_triplet(""), None);
    }

    #[test]
    fn entrypoint_active_flag_defaults_true_and_roundtrips() {
        // spec 03 §2.2: absent/true = registered at install; explicit
        // false = declared-but-inactive. The key is additive on the wire
        // (a pre-flag reader ignores it — serde's unknown-field default).
        let text = format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: x\n  version: 1.0.0\n\
             \x20 producer: {{tool: t, tool_version: 1}}\n  created: now\n\
             \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
             \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints:\n    - name: metanorma\n      path: /bin/metanorma\n\
             \x20   - name: fontist\n      path: /bin/fontist\n      active: false\n\
             \x20 platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            sha(1),
            sha(2),
        );
        let m = PayloadManifest::from_yaml(&text).unwrap();
        let Provides::App(app) = &m.provides else {
            panic!("expected app provides");
        };
        assert!(app.entrypoints[0].is_active());
        assert!(!app.entrypoints[1].is_active());
        assert_eq!(app.entrypoints[1].active, Some(false));

        // the wire form omits the key unless explicitly false
        let out = serde_norway::to_string(app).unwrap();
        assert!(!out.contains("active: true"), "{out}");
        assert!(out.contains("active: false"), "{out}");
    }

    #[test]
    fn platform_release_asset_name_roundtrip() {
        for p in Platform::ALL {
            assert_eq!(
                Platform::from_release_asset_name(p.release_asset_name()),
                Some(p)
            );
        }
        // the locked examples (spec 03 §3)
        assert_eq!(
            Platform::from_release_asset_name("macos-arm64"),
            Some(Platform::Aarch64Macos)
        );
        assert_eq!(
            Platform::from_release_asset_name("linux-gnu-x86_64"),
            Some(Platform::X86_64LinuxGnu)
        );
        assert_eq!(
            Platform::from_release_asset_name("windows-ucrt64"),
            Some(Platform::X86_64WindowsUcrt)
        );
        assert_eq!(Platform::from_release_asset_name("windows-x86_64"), None);
        assert_eq!(Platform::from_release_asset_name("linux-gnu-aarch64"), None);
    }

    #[test]
    fn platform_host_is_on_the_axis() {
        let h = Platform::host();
        assert!(Platform::ALL.contains(&h));
    }

    #[test]
    fn wasm32_wasi_is_on_the_axis() {
        // spec 03 §3: the wasi axis entry (schema_minor 21) — one
        // artifact for every wasm host, release-asset and shard forms
        // owned here.
        let p = Platform::Wasm32Wasi;
        assert_eq!(p.as_triplet(), "wasm32-wasi");
        assert_eq!(Platform::from_triplet("wasm32-wasi"), Some(p));
        assert_eq!(p.release_asset_name(), "wasi-wasm32");
        assert_eq!(Platform::from_release_asset_name("wasi-wasm32"), Some(p));
        assert_eq!(p.shard_tag_segment(), "wasi");
        assert!(Platform::ALL.contains(&p));
        assert!(SHARD_TAG_SEGMENTS.contains(&p.shard_tag_segment()));
        // shard tags spell the wasm group and substitute like any other
        assert_eq!(shard_tag_segment_of("v0.17.1-ruby3.4-wasi"), Some("wasi"));
        assert_eq!(
            shard_tag_substitute("v0.17.1-ruby3.4-windows", p).as_deref(),
            Some("v0.17.1-ruby3.4-wasi")
        );
    }

    #[test]
    fn shard_tag_segment_covers_the_axis() {
        assert_eq!(Platform::X86_64LinuxGnu.shard_tag_segment(), "linux-gnu");
        assert_eq!(Platform::Aarch64LinuxGnu.shard_tag_segment(), "linux-gnu");
        assert_eq!(Platform::X86_64LinuxMusl.shard_tag_segment(), "linux-musl");
        assert_eq!(Platform::Aarch64LinuxMusl.shard_tag_segment(), "linux-musl");
        assert_eq!(Platform::Aarch64Macos.shard_tag_segment(), "macos");
        assert_eq!(Platform::X86_64Macos.shard_tag_segment(), "macos");
        assert_eq!(Platform::X86_64WindowsUcrt.shard_tag_segment(), "windows");
        assert_eq!(Platform::Aarch64WindowsUcrt.shard_tag_segment(), "windows");
        for p in Platform::ALL {
            assert!(SHARD_TAG_SEGMENTS.contains(&p.shard_tag_segment()));
        }
    }

    #[test]
    fn shard_tag_segment_of_reads_only_the_vocabulary() {
        assert_eq!(
            shard_tag_segment_of("v0.17.1-ruby3.3-windows"),
            Some("windows")
        );
        assert_eq!(
            shard_tag_segment_of("v0.17.1-ruby3.3-linux-gnu"),
            Some("linux-gnu")
        );
        assert_eq!(
            shard_tag_segment_of("v0.17.1-python3.12-linux-musl"),
            Some("linux-musl")
        );
        assert_eq!(shard_tag_segment_of("v0.17.1-jruby10-macos"), Some("macos"));
        // line shards, monoliths, and opaque tags carry no segment
        assert_eq!(shard_tag_segment_of("v0.17.0-ruby3.3"), None);
        assert_eq!(shard_tag_segment_of("v0.16.28"), None);
        assert_eq!(shard_tag_segment_of("v2.5.1"), None);
        // a bare suffix without the '-' join is not a segment
        assert_eq!(shard_tag_segment_of("windows"), None);
    }

    #[test]
    fn shard_tag_substitute_rewrites_the_segment_for_the_host() {
        assert_eq!(
            shard_tag_substitute("v0.17.1-ruby3.3-windows", Platform::Aarch64Macos),
            Some("v0.17.1-ruby3.3-macos".to_string())
        );
        assert_eq!(
            shard_tag_substitute("v0.17.1-ruby3.3-linux-gnu", Platform::X86_64WindowsUcrt),
            Some("v0.17.1-ruby3.3-windows".to_string())
        );
        // the two-segment linux forms substitute whole
        assert_eq!(
            shard_tag_substitute("v0.17.1-ruby3.3-linux-musl", Platform::X86_64LinuxGnu),
            Some("v0.17.1-ruby3.3-linux-gnu".to_string())
        );
        // already the host's shard: no rewrite (the caller keeps verbatim)
        assert_eq!(
            shard_tag_substitute("v0.17.1-ruby3.3-macos", Platform::X86_64Macos),
            Some("v0.17.1-ruby3.3-macos".to_string())
        );
        // no segment → no opinion
        assert_eq!(shard_tag_substitute("v2.5.1", Platform::Aarch64Macos), None);
    }

    #[test]
    fn shard_tag_append_names_the_host_shard() {
        assert_eq!(
            shard_tag_append("v0.17.1-ruby3.3", Platform::Aarch64LinuxMusl),
            "v0.17.1-ruby3.3-linux-musl"
        );
    }

    #[test]
    fn platform_serde_is_triplet_string() {
        let y = serde_norway::to_string(&Platform::Aarch64Macos).unwrap();
        assert_eq!(y.trim(), "aarch64-macos");
        let p: Platform = serde_norway::from_str("x86_64-linux-musl").unwrap();
        assert_eq!(p, Platform::X86_64LinuxMusl);
        assert!(serde_norway::from_str::<Platform>("riscv64-linux-gnu").is_err());
    }

    #[test]
    fn platforms_axis_serde() {
        let u: Platforms = serde_norway::from_str("universal").unwrap();
        assert_eq!(u, Platforms::Universal);
        assert_eq!(serde_norway::to_string(&u).unwrap().trim(), "universal");
        let l: Platforms = serde_norway::from_str("[aarch64-macos, x86_64-linux-gnu]").unwrap();
        assert_eq!(
            l,
            Platforms::Triplets(vec![Platform::Aarch64Macos, Platform::X86_64LinuxGnu])
        );
        assert!(serde_norway::from_str::<Platforms>("everywhere").is_err());
    }

    #[test]
    fn constraint_accepts_spec_examples() {
        for ok in [
            ">= 3.3, < 5.0",
            "~> 3.3.0",
            ">= 3.24, < 3.25",
            ">= 2024.1",
            "4.0.6",
            "= 1.2.3.4",
            "!= 3.0.0",
            ">2,<3",
            // schema_minor 12: the variant-suffixed component — an exact
            // pin names a base/runtime line (spec 05 §5).
            "= 1.16.9-ruby4.0",
            ">= 1.16.9-ruby4.0, < 1.17",
            "3.3-rc1",
            "~> 3.13.15-jit",
        ] {
            Constraint::new(ok).unwrap_or_else(|e| panic!("{ok:?} should parse: {e}"));
        }
    }

    #[test]
    fn constraint_rejects_garbage() {
        for bad in [
            "",
            "   ",
            ">= , < 5.0",
            ">= 3.3,",
            ", >= 3.3",
            "=> 3.3",
            "3..3",
            "3.3.3.3.3",
            "~>",
            ">= abc",
            // The suffix grammar (schema_minor 12): an empty label, a
            // charset outsider, and a label with no leading decimals are
            // named errors, never silently accepted.
            "3.3-",
            "3.3-rc_1",
            "3.-rc1",
            "1.2.3.4.5-x",
        ] {
            assert!(Constraint::new(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn constraint_serde_is_verbatim_string() {
        let c = Constraint::new(">= 3.3, < 5.0").unwrap();
        let y = serde_norway::to_string(&c).unwrap();
        let back: Constraint = serde_norway::from_str(&y).unwrap();
        assert_eq!(back.as_str(), ">= 3.3, < 5.0");
        let c2: Constraint = serde_norway::from_str("\"~> 3.3.0\"").unwrap();
        assert_eq!(c2.as_str(), "~> 3.3.0");
        assert!(serde_norway::from_str::<Constraint>("\"3..3\"").is_err());
    }

    #[test]
    fn constraint_exact_pin_detection() {
        // spec 03 §2.8's binding rule: `= x.y.z` and the bare-version
        // spelling (exact-match by grammar) are exact pins; every other
        // clause shape is not.
        for pin in ["= 1.16.2", "1.16.2", "=4.0.6"] {
            assert!(Constraint::new(pin).unwrap().is_exact_pin(), "{pin}");
        }
        for open in [
            ">= 1.16, < 2.0",
            "~> 1.16",
            ">= 1.16",
            "!= 1.16.2",
            "< 2.0",
            "> 1.0",
        ] {
            assert!(!Constraint::new(open).unwrap().is_exact_pin(), "{open}");
        }
    }

    fn minimal_identity(kind: PayloadKind) -> Identity {
        Identity {
            schema_version: PAYLOAD_SCHEMA_VERSION,
            kind,
            name: "x".to_string(),
            version: "1.0.0".to_string(),
            era: None,
            producer: Producer {
                tool: "tebako-cli".to_string(),
                tool_version: "0.16.0".to_string(),
            },
            created: "2026-07-26T00:00:00Z".to_string(),
            source: None,
            sbom: None,
            digest: Digest {
                tree_hash: format!("sha256:{}", sha(3)),
                blob_sha256: sha(7),
            },
            signing: Signing {
                state: SigningState::Unsigned,
                keyid: None,
                mechanism: None,
            },
            encryption: Encryption {
                state: EncryptionState::None,
                parts: Vec::new(),
            },
            annotations: BTreeMap::new(),
        }
    }

    #[test]
    fn runtime_provides_accepts_one_or_many() {
        let one: RuntimeProvides = serde_norway::from_str(
            "provides: {engine: ruby, version: 4.0.6, abi_line: \"4.0\", platform: x86_64-linux-gnu}\n\
             built_from: {src_sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\", patch_set: \"v0.2.8\"}\n\
             capabilities: {exec: true, read: true, runtime: true}\n",
        )
        .unwrap();
        assert_eq!(one.provides.len(), 1);
        // N=1 serializes back as a mapping (the spec's wire shape)
        let y = serde_norway::to_string(&one).unwrap();
        assert!(y.contains("provides:\n  engine: ruby"), "{y}");
        let two: RuntimeProvides = serde_norway::from_str(
            "provides:\n\
             \x20 - {engine: ruby, version: 4.0.6, abi_line: \"4.0\", platform: aarch64-macos}\n\
             \x20 - {engine: ruby, version: 4.0.6, abi_line: \"4.0\", platform: x86_64-macos}\n\
             built_from: {src_sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\", patch_set: \"v0.2.8\"}\n\
             capabilities: {exec: true, read: true, runtime: true}\n",
        )
        .unwrap();
        assert_eq!(two.provides.len(), 2);
    }

    #[test]
    fn unquoted_timestamp_and_dates_stay_strings() {
        // YAML 1.2 core schema: timestamps are NOT resolved, so the spec's
        // unquoted `created: 2026-07-26T00:00:00Z` parses as a string.
        let v: serde_norway::Value = serde_norway::from_str("2026-07-26T00:00:00Z").unwrap();
        assert!(matches!(v, serde_norway::Value::String(_)), "{v:?}");
        // …but a two-component datever like 2024.11 IS a float — authors
        // must quote it (identity.version is a string).
        let v: serde_norway::Value = serde_norway::from_str("2024.11").unwrap();
        assert!(matches!(v, serde_norway::Value::Number(_)), "{v:?}");
    }

    #[test]
    fn kind_binds_provides_variant_at_parse() {
        let mk = |provides: &str| {
            format!(
                "identity:\n  schema_version: 1\n  kind: data\n  name: x\n  version: 1.0.0\n\
                 \x20 producer: {{tool: t, tool_version: 1}}\n  created: now\n\
                 \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
                 \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
                 provides:\n{provides}",
                sha(1),
                sha(2),
            )
        };
        // kind data with a data-shaped provides parses…
        let ok = mk("  mount_semantics: {suggested: /usr/share/fonts}\n  capabilities: {exec: false, read: true}\n");
        let m: PayloadManifest = serde_norway::from_str(&ok).unwrap();
        assert!(matches!(m.provides, Provides::Data(_)));
        // …kind data with an app-shaped provides is a structural error.
        let bad = mk(
            "  entrypoints: []\n  platforms: universal\n  capabilities: {exec: true, read: true}\n",
        );
        assert!(serde_norway::from_str::<PayloadManifest>(&bad).is_err());
    }

    #[test]
    fn validate_rejects_kind_provides_mismatch_when_built_programmatically() {
        let m = PayloadManifest {
            identity: minimal_identity(PayloadKind::App),
            provides: Provides::Other(BTreeMap::new()),
            requires: Vec::new(),
            augments: Vec::new(),
            materialize: Vec::new(),
            materialize_dirs: Vec::new(),
            library_aliases: Vec::new(),
            checks: BTreeMap::new(),
            min_runtime_tebako: None,
            interp_env: BTreeMap::new(),
            env_pass: Vec::new(),
            runtime_profile: None,
        };
        assert!(matches!(m.validate(), Err(ManifestError::Invalid(_))));
    }

    #[test]
    fn validate_capability_truth_tables() {
        let caps = |exec, read, runtime| Capabilities {
            exec,
            read,
            runtime,
            host: None,
        };
        let base = |c: Capabilities| AppProvides {
            entrypoints: vec![Entrypoint {
                name: "x".into(),
                path: "/x".into(),
                args_default: vec![],
                runtime_requirement: Some(RuntimeRequirements::one(RuntimeRequirement {
                    engine: "ruby".into(),
                    constraint: Constraint::new(">= 3.3, < 5.0").unwrap(),
                    implementation: None,
                    abi: None,
                })),
                active: None,
                params: Vec::new(),
            }],
            platforms: Platforms::Universal,
            extension_points: Vec::new(),
            gems: None,
            capabilities: c,
        };
        assert!(base(caps(true, true, None)).validate().is_ok());
        assert!(base(caps(false, true, None)).validate().is_err());
        assert!(base(caps(true, true, Some(true))).validate().is_err());
    }

    #[test]
    fn capabilities_host_block_round_trips_and_validates() {
        // spec 08 §4: capabilities.host rides the truth-table kinds as the
        // payload's declared host-access REQUEST.
        let mut app = AppProvides {
            entrypoints: vec![Entrypoint {
                name: "x".into(),
                path: "/x".into(),
                args_default: vec![],
                runtime_requirement: Some(RuntimeRequirements::one(RuntimeRequirement {
                    engine: "ruby".into(),
                    constraint: Constraint::new(">= 3.3, < 5.0").unwrap(),
                    implementation: None,
                    abi: None,
                })),
                active: None,
                params: Vec::new(),
            }],
            platforms: Platforms::Universal,
            extension_points: Vec::new(),
            gems: None,
            capabilities: Capabilities {
                exec: true,
                read: true,
                runtime: None,
                host: Some(crate::jail::HostJail::from_yaml(
                    "default: deny\nmounts: [{host: /work, mount: /work, access: rw}]\nargument_files: auto-allowed\n",
                ).unwrap()),
            },
        };
        app.validate().unwrap();
        let y = serde_norway::to_string(&app).unwrap();
        assert!(y.contains("host:"), "{y}");
        assert!(y.contains("default: deny"), "{y}");
        let back: AppProvides = serde_norway::from_str(&y).unwrap();
        assert_eq!(back, app);
        // A bad jail block surfaces as the Jail error kind.
        app.capabilities.host = Some(crate::jail::HostJail {
            mounts: vec![crate::jail::JailMount {
                host: "/h".into(),
                mount: "relative".into(),
                access: crate::jail::JailAccess::Ro,
            }],
            ..crate::jail::HostJail::deny()
        });
        assert!(matches!(app.validate(), Err(ManifestError::Jail(_))));
    }

    #[test]
    fn validate_signing_and_encryption_states() {
        let mut id = minimal_identity(PayloadKind::Data);
        id.signing.keyid = Some("0123456789abcdef".into());
        assert!(id.validate().is_err()); // unsigned must not carry keyid
        id.signing.state = SigningState::Signed;
        assert!(id.validate().is_err()); // signed requires mechanism
        id.signing.mechanism = Some(SigningMechanism::Openpgp);
        assert!(id.validate().is_ok());
        id.signing.keyid = Some("0123456789abcdeg".into());
        assert!(id.validate().is_err()); // non-hex keyid
        id.signing.keyid = Some("0123456789abcdef".into());

        id.encryption.parts = vec![EncryptionPart {
            paths: vec!["/secret".into()],
            algorithm: "age-x25519".into(),
            envelope_refs: vec!["vault:x#1".into()],
        }];
        assert!(id.validate().is_err()); // state none carries no parts
        id.encryption.state = EncryptionState::Encrypted;
        assert!(id.validate().is_ok());
        id.encryption.parts[0].paths = vec!["relative".into()];
        assert!(id.validate().is_err());
    }

    /// A minimal kind-data document with `extra` appended verbatim (the
    /// materialize tests' vehicle).
    fn minimal_data_yaml(extra: &str) -> String {
        format!(
            "identity:\n  schema_version: 1\n  kind: data\n  name: x\n  version: 1.0.0\n\
             \x20 producer: {{tool: t, tool_version: \"1\"}}\n  created: now\n\
             \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
             \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  mount_semantics: {{suggested: /usr/share/x}}\n  capabilities: {{exec: false, read: true}}\n{extra}",
            sha(1),
            sha(2),
        )
    }

    #[test]
    fn emitted_yaml_quotes_yaml11_timestamps() {
        // YAML 1.1 consumers (Ruby's Psych safe loader in the feedstock
        // and runtime factories) resolve an unquoted RFC 3339 created
        // scalar as Time and refuse it; the emitted manifest must quote
        // it even though YAML 1.2 / serde_norway parses it as a string.
        let text =
            minimal_data_yaml("").replace("created: now", "created: \"2026-12-22T18:33:21Z\"");
        let m = PayloadManifest::from_yaml(&text).unwrap();
        let yaml = m.to_yaml().unwrap();
        assert!(yaml.contains("created: \"2026-12-22T18:33:21Z\""), "{yaml}");
        let back = PayloadManifest::from_yaml(&yaml).unwrap();
        assert_eq!(back.identity.created, "2026-12-22T18:33:21Z");
    }

    #[test]
    fn materialize_defaults_empty_and_round_trips() {
        // spec 22 §4 class R (schema_minor 1): the additive boot-
        // materialization key — absolute in-image paths the driver
        // extracts to the exec cache before the interpreter handoff.
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert!(bare.materialize.is_empty());
        // An absent key never serializes (additive on the wire: old
        // readers see the document they always saw).
        assert!(!bare.to_yaml().unwrap().contains("materialize"));

        let with = PayloadManifest::from_yaml(&minimal_data_yaml(
            "materialize: [/lib/tebako/cacert.pem, /share/icu/icudt.dat]\n",
        ))
        .unwrap();
        assert_eq!(
            with.materialize,
            vec![
                "/lib/tebako/cacert.pem".to_string(),
                "/share/icu/icudt.dat".to_string()
            ]
        );
        let rendered = with.to_yaml().unwrap();
        assert!(rendered.contains("materialize:"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn materialize_entries_must_be_absolute_and_escape_free() {
        // A relative entry is a named validation error.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml("materialize: [lib/x.pem]\n"))
            .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("materialize")),
            "{err}"
        );
        // A '..' component would escape the exec-cache resources
        // namespace on the host — rejected at validation, never at write.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml("materialize: [/../../host/x]\n"))
            .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("materialize")),
            "{err}"
        );
        // A scalar is a structural error, never a one-item list.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml("materialize: /x\n")).unwrap_err();
        assert!(matches!(err, ManifestError::Yaml(_)), "{err}");
    }

    #[test]
    fn materialize_dirs_defaults_empty_and_round_trips() {
        // spec 22 §4's directory arm (schema_minor 19, tebako#1192): the
        // windows native-data seam — in-image directories a native
        // library must read through its own OS-level IO.
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert!(bare.materialize_dirs.is_empty());
        assert!(!bare.to_yaml().unwrap().contains("materialize_dirs"));

        let with = PayloadManifest::from_yaml(&minimal_data_yaml(
            "materialize_dirs: [/lib/ruby/gems/4.0.0/gems/rhoella-cldr-0.2.4/data, /share/icu]\n",
        ))
        .unwrap();
        assert_eq!(
            with.materialize_dirs,
            vec![
                "/lib/ruby/gems/4.0.0/gems/rhoella-cldr-0.2.4/data".to_string(),
                "/share/icu".to_string()
            ]
        );
        let rendered = with.to_yaml().unwrap();
        assert!(rendered.contains("materialize_dirs:"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn materialize_dirs_entries_must_be_absolute_escape_free_and_uncontradicted() {
        let err = PayloadManifest::from_yaml(&minimal_data_yaml("materialize_dirs: [lib/x]\n"))
            .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("materialize_dirs")),
            "{err}"
        );
        let err =
            PayloadManifest::from_yaml(&minimal_data_yaml("materialize_dirs: [/../../host/x]\n"))
                .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("materialize_dirs")),
            "{err}"
        );
        // One path cannot be both a whole file and a subtree root.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "materialize: [/share/icu]\nmaterialize_dirs: [/share/icu]\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("collides")),
            "{err}"
        );
        // A scalar is a structural error, never a one-item list.
        let err =
            PayloadManifest::from_yaml(&minimal_data_yaml("materialize_dirs: /x\n")).unwrap_err();
        assert!(matches!(err, ManifestError::Yaml(_)), "{err}");
    }

    #[test]
    fn min_runtime_tebako_defaults_absent_and_round_trips() {
        // spec 03 §2.9 (schema_minor 15, tebako#666): the additive
        // min-runtime floor — absent on pre-floor documents, never
        // serialized when absent (old readers see the document they
        // always saw).
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert_eq!(bare.min_runtime_tebako, None);
        assert!(!bare.to_yaml().unwrap().contains("min_runtime_tebako"));

        let floored =
            PayloadManifest::from_yaml(&minimal_data_yaml("min_runtime_tebako: \"2.8.8\"\n"))
                .unwrap();
        assert_eq!(floored.min_runtime_tebako.as_deref(), Some("2.8.8"));
        let rendered = floored.to_yaml().unwrap();
        assert!(rendered.contains("min_runtime_tebako"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, floored);
        // The variant-suffixed component shape (schema_minor 12 grammar)
        // is admissible.
        let suffixed =
            PayloadManifest::from_yaml(&minimal_data_yaml("min_runtime_tebako: \"2.8.8-rc1\"\n"))
                .unwrap();
        assert_eq!(suffixed.min_runtime_tebako.as_deref(), Some("2.8.8-rc1"));
    }

    #[test]
    fn min_runtime_tebako_grammar_is_the_version_shape() {
        for bad in ["abc", "2..8", "2.8.", "2.8.8.1.5", "v2.8.8", "2.8beta"] {
            let yaml = minimal_data_yaml(&format!("min_runtime_tebako: \"{bad}\"\n"));
            let err = PayloadManifest::from_yaml(&yaml).unwrap_err();
            let ManifestError::Invalid(m) = &err else {
                panic!("{bad}: expected Invalid, got {err}");
            };
            assert!(m.contains("min_runtime_tebako"), "{bad}: {err}");
        }
    }

    #[test]
    fn env_pass_defaults_absent_and_round_trips() {
        // spec 03 §2.10 (schema_minor 16, tebako#737): the scrub's
        // opt-in — absent by default, never serialized when absent.
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert!(bare.env_pass.is_empty());
        assert!(!bare.to_yaml().unwrap().contains("env_pass"));

        let passing =
            PayloadManifest::from_yaml(&minimal_data_yaml("env_pass: [TEBAKO_FLAVOR_KEY]\n"))
                .unwrap();
        assert_eq!(passing.env_pass, vec!["TEBAKO_FLAVOR_KEY".to_string()]);
        let rendered = passing.to_yaml().unwrap();
        assert!(rendered.contains("env_pass"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, passing);
    }

    #[test]
    fn env_pass_grammar_is_tebako_prefixed_names() {
        // The opt-in may only name what the scrub itself could take:
        // TEBAKO_-prefixed uppercase alphanumerics and underscore.
        for bad in [
            "GITHUB_TOKEN",
            "TEBAKO_",
            "TEBAKO_lower",
            "TEBAKO_A-B",
            "tebako_x",
        ] {
            let yaml = minimal_data_yaml(&format!("env_pass: [\"{bad}\"]\n"));
            let err = PayloadManifest::from_yaml(&yaml).unwrap_err();
            let ManifestError::Invalid(m) = &err else {
                panic!("{bad}: expected Invalid, got {err}");
            };
            assert!(m.contains("env_pass"), "{bad}: {err}");
        }
    }

    #[test]
    fn declared_min_runtime_tebako_tolerates_unparsable_manifests() {
        // tebako#666 proposal 3: the stale-runtime error path reads the
        // floor out of a manifest THIS reader cannot fully parse (a
        // requires edge kind from a later schema_minor, say) — the loose
        // scan answers from the raw text.
        let future = "identity:\n  schema_version: 1\n  kind: app\n  name: x\n  version: 1.0.0\n\
                      \x20 producer: {tool: t, tool_version: \"1\"}\n  created: now\n\
                      \x20 digest: {tree_hash: \"sha256:00\", blob_sha256: \"00\"}\n\
                      \x20 signing: {state: unsigned}\n  encryption: {state: none}\n\
                      min_runtime_tebako: \"2.8.8\"\n\
                      provides:\n  entrypoints: []\n  capabilities: {exec: true, read: true}\n\
                      requires:\n  - kind: quantum\n    name: q\n    constraint: \">= 1\"\n";
        assert!(PayloadManifest::from_yaml(future).is_err());
        assert_eq!(
            PayloadManifest::declared_min_runtime_tebako(future),
            Some("2.8.8".to_string())
        );
        // Absent key, non-scalar value, and unparsable YAML all answer
        // None — the caller keeps the plain corrupt-manifest wording.
        assert_eq!(
            PayloadManifest::declared_min_runtime_tebako(&minimal_data_yaml("")),
            None
        );
        assert_eq!(
            PayloadManifest::declared_min_runtime_tebako("min_runtime_tebako: [1, 2]\n"),
            None
        );
        assert_eq!(
            PayloadManifest::declared_min_runtime_tebako("{{{{not yaml"),
            None
        );
    }

    #[test]
    fn declared_schema_minor_tolerates_unparsable_manifests() {
        // tebako#536: the schema-skew error path reads the declared
        // minor out of a manifest THIS reader cannot fully parse (a
        // requires edge kind from a later schema_minor, say) — the
        // loose scan answers from the raw text.
        let future = "identity:\n  schema_version: 1\n  schema_minor: 99\n  kind: app\n  name: x\n  version: 1.0.0\n\
                      \x20 producer: {tool: t, tool_version: \"1\"}\n  created: now\n\
                      \x20 digest: {tree_hash: \"sha256:00\", blob_sha256: \"00\"}\n\
                      \x20 signing: {state: unsigned}\n  encryption: {state: none}\n\
                      provides:\n  entrypoints: []\n  capabilities: {exec: true, read: true}\n\
                      requires:\n  - kind: quantum\n    name: q\n    constraint: \">= 1\"\n";
        assert!(PayloadManifest::from_yaml(future).is_err());
        assert_eq!(PayloadManifest::declared_schema_minor(future), Some(99));
        // Absent key, non-integer value, and unparsable YAML all answer
        // None — the caller keeps the plain corrupt-manifest wording.
        assert_eq!(
            PayloadManifest::declared_schema_minor(&minimal_data_yaml("")),
            None
        );
        assert_eq!(
            PayloadManifest::declared_schema_minor("identity:\n  schema_minor: soon\n"),
            None
        );
        assert_eq!(
            PayloadManifest::declared_schema_minor("schema_minor: 99\n"),
            None
        );
        assert_eq!(PayloadManifest::declared_schema_minor("{{{{not yaml"), None);
    }

    #[test]
    fn windows_boot_defaults_absent_and_round_trips() {
        // spec 17 §7 (schema_minor 11): the additive windows boot-tier
        // declaration on a runtime's provides — `materialize` opts the
        // runtime into the exec-cache tree boot (the zero-patch
        // interpreter contract; ruby never declares it).
        let bare = PayloadManifest::from_yaml(&minimal_runtime_yaml("")).unwrap();
        let Provides::Runtime(rt) = &bare.provides else {
            panic!("minimal_runtime_yaml is a runtime")
        };
        assert_eq!(rt.windows_boot, None);
        // An absent key never serializes (additive on the wire: old
        // readers see the document they always saw).
        assert!(!bare.to_yaml().unwrap().contains("windows_boot"));

        let with =
            PayloadManifest::from_yaml(&minimal_runtime_yaml("  windows_boot: materialize\n"))
                .unwrap();
        let Provides::Runtime(rt) = &with.provides else {
            panic!("minimal_runtime_yaml is a runtime")
        };
        assert_eq!(rt.windows_boot, Some(WindowsBoot::Materialize));
        let rendered = with.to_yaml().unwrap();
        assert!(rendered.contains("windows_boot: materialize"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn windows_boot_rejects_an_unknown_tier() {
        // The enum is closed: any other spelling is a structural error,
        // never a silent ignore.
        let err =
            PayloadManifest::from_yaml(&minimal_runtime_yaml("  windows_boot: mount-anyway\n"))
                .unwrap_err();
        assert!(matches!(err, ManifestError::Yaml(_)), "{err}");
    }

    #[test]
    fn library_aliases_default_empty_and_round_trip() {
        // spec 03 §2.5 (schema_minor 2): the additive windows Class-L
        // bare-name declarations — name → in-image file.
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert!(bare.library_aliases.is_empty());
        // An absent key never serializes (additive on the wire: old
        // readers see the document they always saw).
        assert!(!bare.to_yaml().unwrap().contains("library_aliases"));

        let with = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {name: libfoo-3.dll, path: /lib/libfoo-3.dll}\n  - {name: bar.dll, path: /vendor/bar.dll}\n",
        ))
        .unwrap();
        assert_eq!(
            with.library_aliases,
            vec![
                LibraryAlias {
                    name: "libfoo-3.dll".to_string(),
                    path: "/lib/libfoo-3.dll".to_string(),
                },
                LibraryAlias {
                    name: "bar.dll".to_string(),
                    path: "/vendor/bar.dll".to_string(),
                },
            ]
        );
        let rendered = with.to_yaml().unwrap();
        assert!(rendered.contains("library_aliases:"), "{rendered}");
        let back = PayloadManifest::from_yaml(&rendered).unwrap();
        assert_eq!(back, with);
    }

    #[test]
    fn library_alias_names_must_be_bare() {
        // The bare-name grammar (spec 03 §2.5): no path separator, no
        // drive qualifier — a named validation error, never a guess.
        for bad in [
            "lib/foo.dll",
            "lib\\foo.dll",
            "C:foo.dll",
            "C:\\lib\\foo.dll",
        ] {
            // Single-quoted YAML scalars: a backslash stays literal
            // (double quotes would eat it as an escape).
            let err = PayloadManifest::from_yaml(&minimal_data_yaml(&format!(
                "library_aliases:\n  - {{name: '{bad}', path: /lib/foo.dll}}\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("library_aliases")),
                "{bad}: {err}"
            );
        }
        // An empty name is a structural nothing.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {name: \"\", path: /lib/foo.dll}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("library_aliases")),
            "{err}"
        );
        // A missing name or path key is a structural error.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {path: /lib/foo.dll}\n",
        ))
        .unwrap_err();
        assert!(matches!(err, ManifestError::Yaml(_)), "{err}");
    }

    #[test]
    fn library_alias_paths_must_be_absolute_and_escape_free() {
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {name: foo.dll, path: lib/foo.dll}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("library_aliases")),
            "{err}"
        );
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {name: foo.dll, path: /../../host/foo.dll}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("library_aliases")),
            "{err}"
        );
    }

    #[test]
    fn library_alias_duplicate_names_are_a_named_error() {
        // A duplicate within one image — on the match rule's own
        // comparison (verbatim, case-insensitive) — is an authoring
        // ambiguity, never a silent winner (spec 03 §2.5).
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "library_aliases:\n  - {name: Foo.dll, path: /lib/a.dll}\n  - {name: foo.DLL, path: /lib/b.dll}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("duplicate")),
            "{err}"
        );
    }

    /// A minimal kind-app document with `extra` appended verbatim (the
    /// checks tests' vehicle).
    fn minimal_app_yaml(extra: &str) -> String {
        format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: x\n  version: 1.0.0\n\
             \x20 producer: {{tool: t, tool_version: \"1\"}}\n  created: now\n\
             \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
             \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints: [{{name: x, path: /x}}]\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n{extra}",
            sha(1),
            sha(2),
        )
    }

    /// A minimal kind-runtime document with `extra` appended verbatim.
    fn minimal_runtime_yaml(extra: &str) -> String {
        format!(
            "identity:\n  schema_version: 1\n  kind: runtime\n  name: x\n  version: 4.0.6\n\
             \x20 producer: {{tool: t, tool_version: \"1\"}}\n  created: now\n\
             \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
             \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  provides: {{engine: ruby, version: 4.0.6, abi_line: \"4.0\", platform: aarch64-macos}}\n\
             \x20 built_from: {{src_sha256: {}, patch_set: v0.2.8}}\n  capabilities: {{exec: true, read: true, runtime: true}}\n{extra}",
            sha(1),
            sha(2),
            sha(3),
        )
    }

    #[test]
    fn checks_default_empty_and_round_trip() {
        // spec 26 §1 (schema_minor 3): the additive `checks:` key —
        // the payload's own acceptance contracts, declared in-image.
        let bare = PayloadManifest::from_yaml(&minimal_data_yaml("")).unwrap();
        assert!(bare.checks.is_empty());
        // An absent key never serializes (additive on the wire: old
        // readers see the document they always saw).
        assert!(!bare.to_yaml().unwrap().contains("checks"));

        // A full EXEC check (the spec 26 §4 metanorma shape) round-trips.
        let with = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  html-xml:\n    entry: /bin/metanorma\n\
             \x20   argv: [\"--type\", \"iso\", \"{scratch}/test-iso.adoc\", \"--agree-to-terms\"]\n\
             \x20   fixtures: /__tpkg__/check/html-xml\n\
             \x20   expect: {exit: 0, files: [test-iso.xml, test-iso.html], stdout: '\"ok\":1'}\n\
             \x20   needs: [{path: /opt/vendor-tool, access: ro, when: [macos], why: \"probes its install root\"}]\n\
             \x20   requires: {provides: [jvm]}\n\
             \x20   when: [windows, macos, linux]\n\
             \x20   timeout: 180\n",
        ))
        .unwrap();
        let check = &with.checks["html-xml"];
        assert_eq!(
            check.entry,
            Some(CheckEntry::Path("/bin/metanorma".to_string()))
        );
        assert_eq!(
            check.argv,
            vec![
                "--type",
                "iso",
                "{scratch}/test-iso.adoc",
                "--agree-to-terms"
            ]
        );
        assert_eq!(check.fixtures.as_deref(), Some("/__tpkg__/check/html-xml"));
        assert_eq!(check.expect.exit, 0);
        assert_eq!(check.expect.files, vec!["test-iso.xml", "test-iso.html"]);
        assert_eq!(check.expect.stdout.as_deref(), Some("\"ok\":1"));
        assert_eq!(
            check.needs,
            vec![CheckNeed {
                path: "/opt/vendor-tool".to_string(),
                access: crate::jail::JailAccess::Ro,
                when: vec![CheckPlatform::Macos],
                why: Some("probes its install root".to_string()),
            }]
        );
        assert_eq!(
            check.requires,
            Some(CheckRequires {
                provides: vec!["jvm".to_string()]
            })
        );
        assert_eq!(
            check.when,
            vec![
                CheckPlatform::Windows,
                CheckPlatform::Macos,
                CheckPlatform::Linux
            ]
        );
        assert_eq!(check.timeout, Some(180));
        let back = PayloadManifest::from_yaml(&with.to_yaml().unwrap()).unwrap();
        assert_eq!(back, with);

        // A STRUCTURAL check (no entry — the data-slice shape, spec 26
        // §1.1) round-trips; the all-default expect stays absent on the
        // wire.
        let structural = PayloadManifest::from_yaml(&minimal_data_yaml(
            "checks:\n  layout:\n    expect:\n      image_files: [/templates/org/cover.adoc, /templates/org/header.html]\n",
        ))
        .unwrap();
        let check = &structural.checks["layout"];
        assert_eq!(check.entry, None);
        assert_eq!(
            check.expect.image_files,
            vec!["/templates/org/cover.adoc", "/templates/org/header.html"]
        );
        let back = PayloadManifest::from_yaml(&structural.to_yaml().unwrap()).unwrap();
        assert_eq!(back, structural);
        // An exec check asserting only the default exit carries no
        // expect block on the wire at all.
        let smoke = PayloadManifest::from_yaml(&minimal_runtime_yaml(
            "checks:\n  boot:\n    entry: self\n    argv: [\"-e\", \"puts 1\"]\n",
        ))
        .unwrap();
        assert!(!smoke.to_yaml().unwrap().contains("expect"));
    }

    #[test]
    fn checks_entry_self_is_runtime_only() {
        // spec 26 §1.1: `self` names the runtime exe — legal on kind
        // runtime only (the ruby runtime's boot-and-stdlib shape).
        let ok = PayloadManifest::from_yaml(&minimal_runtime_yaml(
            "checks:\n  boot-and-stdlib:\n    entry: self\n\
             \x20   argv: [\"-e\", 'require \"json\"; puts JSON.generate({ok: 1})']\n\
             \x20   expect: {exit: 0, stdout: '\"ok\":1'}\n    timeout: 60\n",
        ))
        .unwrap();
        assert_eq!(
            ok.checks["boot-and-stdlib"].entry,
            Some(CheckEntry::SelfExe)
        );
        // On any other kind the reserved spelling names nothing — a
        // named validation error.
        let err = PayloadManifest::from_yaml(&minimal_app_yaml("checks:\n  c:\n    entry: self\n"))
            .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("self")),
            "{err}"
        );
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "checks:\n  c:\n    entry: self\n    expect: {image_files: [/x]}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("self")),
            "{err}"
        );
    }

    #[test]
    fn checks_structural_rejects_exec_only_keys() {
        // spec 26 §1.1 (MECE — one key decides the shape): a check with
        // no entry is structural BY GRAMMAR; argv/fixtures are exec-only.
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "checks:\n  layout:\n    argv: [\"-e\", \"puts 1\"]\n    expect: {image_files: [/x]}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("argv")),
            "{err}"
        );
        let err = PayloadManifest::from_yaml(&minimal_data_yaml(
            "checks:\n  layout:\n    fixtures: /x\n    expect: {image_files: [/x]}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("fixtures")),
            "{err}"
        );
        // A structural check with no image_files asserts nothing at all.
        let err =
            PayloadManifest::from_yaml(&minimal_data_yaml("checks:\n  layout: {}\n")).unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("image_files")),
            "{err}"
        );
    }

    #[test]
    fn checks_path_rules() {
        // expect.files are scratch-RELATIVE: never absolute, no '..'.
        for bad in ["/abs/out.xml", "../escape.xml", "a/../../escape.xml"] {
            let err = PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  c:\n    entry: /bin/x\n    expect: {{files: ['{bad}']}}\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("files")),
                "{bad}: {err}"
            );
        }
        // expect.image_files and fixtures are in-image ABSOLUTE, no '..'.
        for (key, bad) in [
            ("image_files", "rel/x.adoc"),
            ("image_files", "/a/../b.adoc"),
        ] {
            let err = PayloadManifest::from_yaml(&minimal_data_yaml(&format!(
                "checks:\n  layout:\n    expect: {{{key}: ['{bad}']}}\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("image_files")),
                "{bad}: {err}"
            );
        }
        for bad in ["rel/fixtures", "/a/../fixtures"] {
            let err = PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  c:\n    entry: /bin/x\n    fixtures: '{bad}'\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("fixtures")),
                "{bad}: {err}"
            );
        }
        // …and entry itself is an in-image absolute path.
        for bad in ["bin/x", "/a/../x"] {
            let err = PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  c:\n    entry: '{bad}'\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("entry")),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn checks_when_values_come_from_the_platform_family_set() {
        // A value outside windows/macos/linux is a named structural
        // error (serde names the variant set).
        let err = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    when: [solaris]\n",
        ))
        .unwrap_err();
        assert!(matches!(err, ManifestError::Yaml(_)), "{err}");
        // The full set round-trips in declaration order.
        let ok = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    when: [linux, windows]\n",
        ))
        .unwrap();
        assert_eq!(
            ok.checks["c"].when,
            vec![CheckPlatform::Linux, CheckPlatform::Windows]
        );
    }

    #[test]
    fn checks_name_grammar() {
        // Names surface in report lines and scratch dir names:
        // [A-Za-z0-9][A-Za-z0-9._-]*.
        for good in ["html-xml", "boot.v2_ok", "9lives"] {
            PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  {good}:\n    entry: /bin/x\n"
            )))
            .unwrap_or_else(|e| panic!("{good:?} should parse: {e}"));
        }
        for bad in ["-lead", ".lead", "has space", "has/slash"] {
            let err = PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  '{bad}':\n    entry: /bin/x\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("checks[] names")),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn checks_timeout_stdout_requires_rules() {
        // timeout is positive seconds.
        let err = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    timeout: 0\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("timeout")),
            "{err}"
        );
        // stdout is one non-empty regex (carried uncompiled — the engine
        // compiles it; tpkg has no regex dependency by design).
        let err = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    expect: {stdout: \"\"}\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("stdout")),
            "{err}"
        );
        // requires.provides is a non-empty list of non-empty names.
        for bad in ["{provides: []}", "{provides: [\"\"]}"] {
            let err = PayloadManifest::from_yaml(&minimal_app_yaml(&format!(
                "checks:\n  c:\n    entry: /bin/x\n    requires: {bad}\n"
            )))
            .unwrap_err();
            assert!(
                matches!(err, ManifestError::Invalid(m) if m.contains("provides")),
                "{bad}: {err}"
            );
        }
    }

    #[test]
    fn checks_scratch_token_at_most_once_per_arg() {
        // `{scratch}` is the ONE argv substitution (spec 26 §1): at most
        // one occurrence per entry — one per arg across several args is
        // fine; twice in one arg is a named error.
        let ok = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    argv: [\"{scratch}/a.adoc\", \"--out\", \"{scratch}/b\"]\n",
        ))
        .unwrap();
        assert_eq!(ok.checks["c"].argv.len(), 3);
        let err = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    argv: [\"{scratch}/a:{scratch}/b\"]\n",
        ))
        .unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("{scratch}")),
            "{err}"
        );
    }

    #[test]
    fn checks_tolerate_unknown_keys() {
        // The crate's forward-compat discipline (spec 18 §3's
        // unknown-field rule) applies INSIDE the block too: a key the
        // model does not own changes nothing it does. NOTE: spec 26 §1's
        // "unknown keys a named error" mis-describes the spec-03
        // discipline — toleration is what makes the additive MINOR
        // mechanism work (a schema_minor 4 field must not break a
        // schema_minor 3 reader).
        let m = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n    future_key: {x: 1}\n",
        ))
        .expect("unknown key inside a check tolerated");
        assert!(m.checks.contains_key("c"));
    }

    #[test]
    fn checks_duplicate_names_are_a_named_error() {
        // A re-declared check name is an authoring ambiguity — the map's
        // deserializer refuses it (never a silent winner; serde_norway's
        // plain map read would be last-wins, cf. the duplicate-alias rule).
        let err = PayloadManifest::from_yaml(&minimal_app_yaml(
            "checks:\n  c:\n    entry: /bin/x\n  c:\n    entry: /bin/y\n",
        ))
        .unwrap_err();
        let msg = err.to_string();
        assert!(
            matches!(err, ManifestError::Yaml(_)) && msg.contains("duplicate check name"),
            "{msg}"
        );
    }

    #[test]
    fn interp_env_roundtrips_and_defaults_absent() {
        let m = PayloadManifest::from_yaml(&minimal_app_yaml(
            "interp_env:\n  RUBY_YJIT_ENABLE: \"1\"\n  RUBY_GC_HEAP_FREE_SLOTS: \"500000\"\n",
        ))
        .expect("a well-formed interp_env parses");
        assert_eq!(
            m.interp_env.get("RUBY_YJIT_ENABLE").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            m.interp_env
                .get("RUBY_GC_HEAP_FREE_SLOTS")
                .map(String::as_str),
            Some("500000")
        );
        // Serialization stays byte-identical for a manifest that declares
        // nothing (the pre-minor-8 shape carries no key).
        let plain = PayloadManifest::from_yaml(&minimal_app_yaml("")).unwrap();
        assert!(plain.interp_env.is_empty());
        assert!(!plain.to_yaml().unwrap().contains("interp_env"));
    }

    #[test]
    fn interp_env_keys_obey_the_grammar() {
        assert!(valid_interp_env_key("RUBY_YJIT_ENABLE"));
        assert!(valid_interp_env_key("PYTHON_JIT"));
        assert!(valid_interp_env_key("_PRIVATE"));
        for bad in [
            "",
            "ruby_yjit_enable",
            "1ST",
            "HAS-DASH",
            "HAS SPACE",
            "TEBAKO",
            "TEBAKO_JAIL",
            "TEBAKO_MOUNT_ROOT",
        ] {
            assert!(!valid_interp_env_key(bad), "{bad}");
        }
        // …and through the manifest: an offending key is the named
        // grammar error at read, never a silent skip.
        let err =
            PayloadManifest::from_yaml(&minimal_app_yaml("interp_env:\n  TEBAKO_JAIL: \"none\"\n"))
                .unwrap_err();
        assert!(
            matches!(err, ManifestError::InvalidOwned(ref m) if m.contains("TEBAKO_JAIL")),
            "{err}"
        );
        let err =
            PayloadManifest::from_yaml(&minimal_app_yaml("interp_env:\n  lowercase: \"1\"\n"))
                .unwrap_err();
        assert!(
            matches!(err, ManifestError::InvalidOwned(ref m) if m.contains("lowercase")),
            "{err}"
        );
    }

    #[test]
    fn runtime_profile_is_additive_and_reads_full_when_absent() {
        // spec 03 §2.11 (schema_minor 22): the profile is an additive
        // payload-level field. Absent = `full` (the compat window — every
        // pre-profile manifest resolved the full env image).
        let bare = PayloadManifest::from_yaml(&minimal_app_yaml("")).unwrap();
        assert_eq!(bare.runtime_profile, None);
        assert_eq!(
            bare.runtime_profile(),
            crate::runtime_store::RuntimeProfile::Full
        );
        assert!(!bare.to_yaml().unwrap().contains("runtime_profile"));

        // `lean` reads back as the enum and round-trips through YAML.
        let lean =
            PayloadManifest::from_yaml(&minimal_app_yaml("runtime_profile: lean\n")).unwrap();
        assert_eq!(
            lean.runtime_profile(),
            crate::runtime_store::RuntimeProfile::Lean
        );
        let yaml = lean.to_yaml().unwrap();
        assert!(yaml.contains("runtime_profile: lean"), "{yaml}");
        let back = PayloadManifest::from_yaml(&yaml).unwrap();
        assert_eq!(back, lean);

        // An explicit `full` is recorded and round-trips too (the press
        // writes the requested profile verbatim).
        let full =
            PayloadManifest::from_yaml(&minimal_app_yaml("runtime_profile: full\n")).unwrap();
        assert_eq!(
            full.runtime_profile,
            Some(crate::runtime_store::RuntimeProfile::Full)
        );
        assert!(full.to_yaml().unwrap().contains("runtime_profile: full"));

        // Any other spelling is the named grammar error, never a guess.
        let err =
            PayloadManifest::from_yaml(&minimal_app_yaml("runtime_profile: slim\n")).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("slim"), "{msg}");

        // A kind with no runtime choice may not declare one: the named
        // manifest error at parse.
        let data = format!(
            "{}\nruntime_profile: lean\n",
            include_str!("../tests/fixtures/manifests/data.yaml")
        );
        let err = PayloadManifest::from_yaml(&data).unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid(m) if m.contains("runtime_profile")),
            "{err}"
        );

        // A runtime payload is the env image itself — its own manifest may
        // declare the profile it was built for.
        let runtime =
            PayloadManifest::from_yaml(&minimal_runtime_yaml("runtime_profile: lean\n")).unwrap();
        assert_eq!(
            runtime.runtime_profile(),
            crate::runtime_store::RuntimeProfile::Lean
        );
    }
}

#[cfg(test)]
mod sbom_ref_tests {
    use super::*;

    fn manifest_with_sbom(sha256: Option<&str>) -> String {
        let z = "0".repeat(64);
        let sha = sha256
            .map(|s| format!(", sha256: \"{s}\""))
            .unwrap_or_default();
        format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: probe\n  version: \"1.0.0\"\n  \
             producer: {{tool: tebako-press, tool_version: \"2.8.114\"}}\n  \
             created: \"2026-01-01T00:00:00Z\"\n  \
             sbom: {{ref: \"/__tpkg__/sbom.cdx.json\"{sha}}}\n  \
             digest: {{tree_hash: sha256:{z}, blob_sha256: {z}}}\n  \
             signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints: [{{name: probe, path: /local/probe}}]\n  platforms: universal\n  \
             capabilities: {{exec: true, read: true}}\n"
        )
    }

    #[test]
    fn sbom_sha256_round_trips_and_is_omitted_when_absent() {
        let sha = "ab".repeat(32);
        let manifest = PayloadManifest::from_yaml(&manifest_with_sbom(Some(&sha))).unwrap();
        let sbom = manifest.identity.sbom.clone().unwrap();
        assert_eq!(sbom.r#ref, "/__tpkg__/sbom.cdx.json");
        assert_eq!(sbom.sha256.as_deref(), Some(sha.as_str()));
        let yaml = manifest.to_yaml().unwrap();
        assert!(yaml.contains(&format!("sha256: {sha}")), "{yaml}");
        let reparsed = PayloadManifest::from_yaml(&yaml).unwrap();
        assert_eq!(reparsed.identity.sbom, manifest.identity.sbom);
        // absent: the key is not serialized (additive, old readers unaffected)
        let bare = PayloadManifest::from_yaml(&manifest_with_sbom(None)).unwrap();
        assert_eq!(bare.identity.sbom.as_ref().unwrap().sha256, None);
        let yaml = bare.to_yaml().unwrap();
        let sbom_line = yaml
            .lines()
            .find(|l| l.contains("sbom:"))
            .unwrap()
            .to_string();
        assert!(!sbom_line.contains("sha256"), "{sbom_line}");
    }

    #[test]
    fn a_malformed_sbom_sha256_is_refused_named() {
        let err = PayloadManifest::from_yaml(&manifest_with_sbom(Some("not-hex"))).unwrap_err();
        assert!(err.to_string().contains("identity.sbom.sha256"), "{err}");
        // uppercase hex is not the grammar either
        let upper = "AB".repeat(32);
        let err = PayloadManifest::from_yaml(&manifest_with_sbom(Some(&upper))).unwrap_err();
        assert!(err.to_string().contains("identity.sbom.sha256"), "{err}");
        // a short digest is refused too
        let err = PayloadManifest::from_yaml(&manifest_with_sbom(Some("abcd"))).unwrap_err();
        assert!(err.to_string().contains("identity.sbom.sha256"), "{err}");
    }
}
