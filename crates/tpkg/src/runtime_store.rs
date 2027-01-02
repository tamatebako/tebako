//! The runtime store's entry grammar and cache scan (spec 05 §3) — the
//! SINGLE owner of both (spec 00 §10; spec 30 §1's spawned-runtime edge
//! made the shim's private copy a shared contract: tebako-shim resolves
//! and downloads through it, tebako-driver's spawn interception scans
//! cache-only through it, tebako-cli installs through the shim).
//!
//! The store entry is
//! `runtimes/<engine>-<lv>-<ver>-<triplet>/tebako-runtime-<ver>-[<engine>-]<lv>-<triplet>[.exe]`
//! plus the image-era env image and the trust markers; the grammar and
//! the asset-name flow (the cached release index's verbatim `filename`
//! spellings — spec 05 §2, tebako#456's suffix-less windows exes — else
//! the synthesized fallback) live here and nowhere else. tebako#716's
//! era law: flowed names are era-agnostic (the new era inserts the
//! engine segment; the immutable ≤ v0.16.32 lines keep the engine-less
//! spelling forever); the SYNTHESIZED fallback below deliberately
//! composes the pre-#716 spelling only — it fires solely for index-less
//! entries (fat/carried installs, pre-identity releases), all
//! pre-#716-shaped by construction.
//!
//! Download, the release-index consultation, the contract gate and the
//! trust markers' WRITE side stay in tebako-shim's `runtime` module —
//! this module is the READ side every consumer shares (pure fs + the
//! cached index mirror; no network, no unsafe).

use std::path::{Path, PathBuf};

use crate::versions::{self, Constraint};

/// Runtime-package platform string for asset-name construction.
/// [`crate::Platform`] owns the vocabulary and host detection (spec 03
/// §3); this is the `&'static str` convenience over it.
pub fn platform_string() -> &'static str {
    crate::Platform::host().release_asset_name()
}

pub fn exe_suffix() -> &'static str {
    #[cfg(windows)]
    return ".exe";
    #[cfg(not(windows))]
    return "";
}

/// The runtime env-image profile (spec 05 §5, spec 13 §2a): the ONE
/// vocabulary for which env image a runtime row serves.
///
/// `full` is the default and the pre-profile spelling — every runtime
/// entry, release-card row and payload manifest written before the axis
/// existed is `full` by construction (the compat window: absence reads
/// `full`, never a refusal). `lean` is the smaller env image a factory
/// publishes BESIDE the full one: a DISTINCT row in the release card
/// (the additive `image_lean` facet) and a DISTINCT store entry
/// (`runtimes/<lang>-<lv>-<ver>-<triplet>-lean/`), never a silent
/// mutation of the full image.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeProfile {
    #[default]
    Full,
    Lean,
}

/// The store entry directory suffix that names the lean row (spec 05
/// §3): `<lang>-<lv>-<ver>-<triplet>` is `full`, `…-lean` is `lean`.
pub const LEAN_ENTRY_SUFFIX: &str = "-lean";

/// The release-card facet that names the lean env image (spec 13 §2a,
/// additive): `image_lean: {filename, sha256}` beside the row's `image`.
pub const LEAN_IMAGE_FACET: &str = "image_lean";

impl RuntimeProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeProfile::Full => "full",
            RuntimeProfile::Lean => "lean",
        }
    }

    /// Parse the `--runtime-profile` / manifest spelling. Anything else
    /// is the named error, never a guess.
    pub fn parse(s: &str) -> Result<RuntimeProfile, String> {
        match s.trim() {
            "full" => Ok(RuntimeProfile::Full),
            "lean" => Ok(RuntimeProfile::Lean),
            other => Err(format!(
                "unknown runtime profile '{other}' (full, lean expected)"
            )),
        }
    }

    pub fn is_full(self) -> bool {
        self == RuntimeProfile::Full
    }

    /// The store entry directory name for one runtime identity at this
    /// profile: `<engine>-<lv>-<ver>-<platform>` (`full`) or
    /// `…-lean` (`lean`). The ONE owner of that spelling.
    pub fn entry_dir_name(self, engine: &str, lv: &str, ver: &str, platform: &str) -> String {
        match self {
            RuntimeProfile::Full => format!("{engine}-{lv}-{ver}-{platform}"),
            RuntimeProfile::Lean => {
                format!("{engine}-{lv}-{ver}-{platform}{LEAN_ENTRY_SUFFIX}")
            }
        }
    }
}

impl std::fmt::Display for RuntimeProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------
// the machine cache scan (spec 05 §3)
// ---------------------------------------------------------------------

/// A cached runtime entry
/// `runtimes/<lang>-<lv>-<ver>-<triplet>/tebako-runtime-<ver>-[<lang>-]<lv>-<triplet>[.exe]`
/// (tebako#716's dual-era spelling: the exe/image names flow from the
/// cached release index verbatim, era-agnostic — the new era inserts
/// the engine segment, ≤ v0.16.32 entries keep the engine-less one).
#[derive(Debug, Clone)]
pub struct CachedRuntime {
    pub engine: String,
    /// Language version (`<lv>`), e.g. `4.0.6`.
    pub lang_version: String,
    /// Tebako (launcher abi) version (`<ver>`), e.g. `0.16.0`.
    pub tebako_version: String,
    pub dir: PathBuf,
    pub exe: PathBuf,
    /// The image-era runtime image, present iff both the `.tfs` and its
    /// `.sha256` trust marker are cached.
    pub image: Option<PathBuf>,
    /// The LAZY_SEEDING state (spec 39 §4): the entry's env image is
    /// being seeded group-by-group — the descriptor is present and
    /// valid, the image ABSENT. `None` for sealed and embedded-era
    /// entries. A lazy entry counts as INSTALLED for resolution (the
    /// spec 05 §5 pick sees it) and reports distinctly on every
    /// listing surface.
    pub lazy: Option<LazySeeding>,
    /// The runtime's own platform string (ruby: `Gem::Platform.local` —
    /// from the release index's `abi` key); `None` for releases that
    /// predate the field (the compat window — eligible, never a match
    /// failure of its own).
    pub abi: Option<String>,
    /// The runtime's implementation (spec 28 §8 — `mri`/`jruby`,
    /// `temurin` for a java engine) from the release index's
    /// `implementation` key; `None` for releases that predate the field
    /// (the same compat-window rule as `abi`: eligible, never a match
    /// failure of its own).
    pub implementation: Option<String>,
    /// The language level this build implements (spec 28 §8 — jruby 9.4 →
    /// `"3.1"`) from the release index's `language_version` key; `None`
    /// for releases that predate the field — a language-level requirement
    /// entry then matches `lang_version` itself (the compat window: for
    /// mri the two are equal by construction).
    pub language_version: Option<String>,
    /// The runtime entry's declared capabilities (spec 13 §2a) from the
    /// cached release index's additive `capabilities` array; `None` for a
    /// legacy manifest (no field, or no cached index mirror) — the
    /// caller's JIT policy then falls back to the version heuristic
    /// (spec 17 §2.2a). Unknown strings ride along as named diagnostics
    /// ([`crate::capability::Capabilities::diagnostics`]).
    pub capabilities: Option<crate::capability::Capabilities>,
    /// The env-image profile this entry serves (spec 05 §5): `lean` when
    /// the entry directory carries the `-lean` suffix, `full` otherwise.
    /// The pick filters on it — a full-pinned payload never resolves a
    /// lean row, and a lean-pinned payload never falls back to `full`.
    pub profile: RuntimeProfile,
}

/// The LAZY_SEEDING half of a cache entry (spec 39 §4): the validated
/// seed descriptor plus the seeded-group count at scan time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LazySeeding {
    /// The env image's file name within the entry (`<name>.tfs` — the
    /// flowed index spelling, else the synthesized fallback).
    pub image_base: String,
    /// The validated seed descriptor.
    pub seed: crate::lazy::LazySeed,
    /// Seeded groups at scan time (the listing surfaces' numerator).
    pub present: u64,
}

impl CachedRuntime {
    /// Does this entry serve an env image — sealed (`image`) or
    /// LAZY_SEEDING (`lazy`)? The resolution pick's eligibility test
    /// (spec 39 §4: a LAZY_SEEDING entry counts as installed).
    pub fn has_env_image(&self) -> bool {
        self.image.is_some() || self.lazy.is_some()
    }

    /// The path the handoff exports as `TEBAKO_RUNTIME_IMAGE`: the
    /// sealed image, or — LAZY_SEEDING — the entry's image path whose
    /// ABSENCE the driver state-detects against the descriptor (spec
    /// 39 §9: the path names the entry; the driver reads the on-disk
    /// state). `None` for an embedded-era entry.
    pub fn image_handoff_path(&self) -> Option<PathBuf> {
        if let Some(image) = &self.image {
            return Some(image.clone());
        }
        self.lazy
            .as_ref()
            .map(|lazy| self.dir.join(&lazy.image_base))
    }
}

/// Parse a cache entry directory name `<lang>-<lv>-<ver>-<triplet>`:
/// the triplet is the known platform suffix, `<lang>` the first segment,
/// `<ver>` the last, `<lv>` everything between (language versions may
/// carry dashes, e.g. prereleases). A trailing `-lean` names the lean
/// profile's row (spec 05 §3: `…-<triplet>-lean`); the suffix is stripped
/// before the platform suffix so the identity triple parses unchanged.
fn parse_entry_name(
    name: &str,
    platform: &str,
) -> Option<(String, String, String, RuntimeProfile)> {
    let (base, profile) = match name.strip_suffix(LEAN_ENTRY_SUFFIX) {
        Some(base) => (base, RuntimeProfile::Lean),
        None => (name, RuntimeProfile::Full),
    };
    let rest = base.strip_suffix(platform)?.strip_suffix('-')?;
    let (engine, tail) = rest.split_once('-')?;
    let (lv, ver) = tail.rsplit_once('-')?;
    if engine.is_empty() || lv.is_empty() || ver.is_empty() {
        return None;
    }
    Some((engine.to_string(), lv.to_string(), ver.to_string(), profile))
}

/// Synthesized exe name (spec 05 §3's fallback spelling) — deliberately
/// the PRE-tebako#716 (engine-less) spelling, era law rule 4: the
/// fallback fires only for entries with no cached release index
/// (fat/carried installs, pre-identity releases), all pre-#716-shaped by
/// construction. An index-carrying entry flows `filename` verbatim.
fn entry_exe_name(lv: &str, ver: &str, platform: &str) -> String {
    format!("tebako-runtime-{ver}-{lv}-{platform}{}", exe_suffix())
}

/// Synthesized env-image name (spec 05 §3's fallback spelling) — the
/// same deliberate pre-tebako#716 spelling as [`entry_exe_name`] (era
/// law rule 4: index-less entries only). The lean profile's fallback
/// carries the `-lean` asset suffix (spec 13 §2a).
fn synthesized_image_base(lv: &str, ver: &str, platform: &str, profile: RuntimeProfile) -> String {
    match profile {
        RuntimeProfile::Full => format!("tebako-runtime-{ver}-{lv}-{platform}.tfs"),
        RuntimeProfile::Lean => format!("tebako-runtime-{ver}-{lv}-{platform}-lean.tfs"),
    }
}

/// The release-card facet name that carries the env image of `profile`
/// (spec 13 §2a): `image` for `full`, the additive `image_lean` for
/// `lean`.
fn image_facet(profile: RuntimeProfile) -> &'static str {
    match profile {
        RuntimeProfile::Full => "image",
        RuntimeProfile::Lean => LEAN_IMAGE_FACET,
    }
}

/// Match a release-index entry by the identity triple (spec 05 §2):
/// `tebako_version` + `{engine}_version` + `platform` as strings.
/// The runtime factory publishes windows exe assets SUFFIX-LESS, so the
/// entry's `filename` is the ONLY authoritative asset spelling (spec 00
/// §10 SSOT; tebako#456).
pub fn release_index_entry<'m>(
    manifest: &'m tebako_json::Value,
    engine: &str,
    lang_version: &str,
    tebako_version: &str,
    platform: &str,
) -> Option<&'m tebako_json::Value> {
    let tebako_json::Value::Array(entries) = manifest else {
        return None;
    };
    let lang_key = format!("{engine}_version");
    entries.iter().find(|e| {
        [
            ("tebako_version", tebako_version),
            (lang_key.as_str(), lang_version),
            ("platform", platform),
        ]
        .iter()
        .all(|(k, want)| e.find(k).and_then(|v| v.as_string()).as_deref() == Some(*want))
    })
}

/// `filename` of the entry itself (`facet: None`) or of a facet object
/// (`image` / `dll`) — verbatim, including any platform suffix.
pub fn entry_filename(entry: &tebako_json::Value, facet: Option<&str>) -> Option<String> {
    let node = match facet {
        Some(f) => entry.find(f)?,
        None => entry,
    };
    node.find("filename")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
}

/// The parsed `signature` block of a release-index entry (spec 13 §2a):
/// the signing key's PRIMARY keyid (16 lowercase hex — spec 09 §9's
/// identity-not-instrument rule) + the exact `.asc` asset name within the
/// same release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntrySignature {
    pub keyid: String,
    pub asc: String,
}

/// The `signature` block of the entry itself (`facet: None`) or of a
/// facet object (`image` / `dll`). `Ok(None)` = the key is absent — the
/// pre-signing keep-forever line (spec 13 §2a). A PRESENT but torn block
/// (not a map, empty/absent `keyid` or `asc`) is the named error: an
/// index the fetch path already trusted is lying about its trust anchors
/// — never a silent downgrade to the unsigned rule (spec 00 §9).
pub fn entry_signature(
    entry: &tebako_json::Value,
    facet: Option<&str>,
) -> Result<Option<EntrySignature>, String> {
    let node = match facet {
        Some(f) => entry.find(f),
        None => Some(entry),
    };
    let Some(node) = node else { return Ok(None) };
    let Some(sig) = node.find("signature") else {
        return Ok(None);
    };
    let where_ = match facet {
        Some(f) => format!("the entry's {f}.signature"),
        None => "the entry's signature".to_string(),
    };
    if !matches!(sig, tebako_json::Value::Object(_)) {
        return Err(format!("{where_} must be a map"));
    }
    let field = |name: &str| -> Result<String, String> {
        sig.find(name)
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("{where_} lacks a usable {name}"))
    };
    Ok(Some(EntrySignature {
        keyid: field("keyid")?,
        asc: field("asc")?,
    }))
}

/// The exe / env-image names for a cache entry: flow the cached release
/// index verbatim when it names this identity, else the synthesized
/// fallback (`{name}.exe` on windows, `{name}` on posix — spec 05 §2's
/// pre-identity fallback). The download side (tebako-shim) reads the
/// same pair BEFORE the entry exists — same function, same grammar.
///
/// `profile` selects the env-image facet (spec 13 §2a): `full` flows the
/// row's `image.filename`, `lean` the additive `image_lean.filename`; the
/// exe is the SAME interpreter asset on both profiles (the profile picks
/// the env image). A lean row whose card declares no `image_lean` facet
/// synthesizes `…-lean.tfs` — the file it looks for is the (absent) lean
/// image, never the full one.
pub fn entry_asset_names(
    entry_dir: &Path,
    engine: &str,
    lv: &str,
    ver: &str,
    platform: &str,
    profile: RuntimeProfile,
) -> (String, String) {
    let flowed = std::fs::read_to_string(entry_dir.join("manifest.json"))
        .ok()
        .and_then(|text| {
            let parsed = tebako_json::parse(&text).ok()?;
            let e = release_index_entry(&parsed, engine, lv, ver, platform)?;
            Some((
                entry_filename(e, None),
                entry_filename(e, Some(image_facet(profile))),
            ))
        });
    let exe = flowed
        .as_ref()
        .and_then(|(f, _)| f.clone())
        .unwrap_or_else(|| entry_exe_name(lv, ver, platform));
    let image = flowed
        .as_ref()
        .and_then(|(_, i)| i.clone())
        .unwrap_or_else(|| synthesized_image_base(lv, ver, platform, profile));
    (exe, image)
}

/// The lean env-image asset a release card declares for the identity
/// (`image_lean.filename`, spec 13 §2a): `None` when the cached card is
/// absent, names another identity, or carries no lean facet — the named
/// "this runtime line publishes no lean env image" signal the resolution
/// refusal is built from (never a silent fallback to the full image).
pub fn entry_lean_image_filename(
    entry_dir: &Path,
    engine: &str,
    lv: &str,
    ver: &str,
    platform: &str,
) -> Option<String> {
    let text = std::fs::read_to_string(entry_dir.join("manifest.json")).ok()?;
    let parsed = tebako_json::parse(&text).ok()?;
    let e = release_index_entry(&parsed, engine, lv, ver, platform)?;
    entry_filename(e, Some(LEAN_IMAGE_FACET))
}

/// A metadata key of the cached release index's entry for the exe
/// `exe_name` (`abi`, `implementation`, …): `None` when the entry or the
/// key is absent (pre-field releases — the compat window).
pub fn entry_meta(entry_dir: &Path, exe_name: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(entry_dir.join("manifest.json")).ok()?;
    let parsed = tebako_json::parse(&text).ok()?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return None;
    };
    entries.iter().find_map(|entry| {
        (entry
            .find("filename")
            .and_then(|f| f.as_string())
            .as_deref()
            == Some(exe_name))
        .then(|| entry.find(key).and_then(|a| a.as_string()))
        .flatten()
    })
}

/// The cached release index entry's additive `capabilities` field (spec
/// 13 §2a) for the exe `exe_name`. `None` when the mirror, the entry,
/// or the field itself is absent (a legacy manifest — the caller uses
/// the version heuristic, spec 17 §2.2a).
pub fn entry_capabilities(
    entry_dir: &Path,
    exe_name: &str,
) -> Option<crate::capability::Capabilities> {
    let text = std::fs::read_to_string(entry_dir.join("manifest.json")).ok()?;
    let parsed = tebako_json::parse(&text).ok()?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return None;
    };
    entries.iter().find_map(|entry| {
        (entry
            .find("filename")
            .and_then(|f| f.as_string())
            .as_deref()
            == Some(exe_name))
        .then(|| crate::capability::Capabilities::parse(entry))
        .flatten()
    })
}

/// The release-index entry's additive `precompiled` block (spec 17
/// §2.2b, runtime-manifest MINOR 6, tebako#1439): the precompiled
/// interpreter state the env image declares. `Ok(None)` when the field
/// is absent (not precompiled — the additive rule); a present but torn
/// or non-deterministic block is the named error (the `entry_signature`
/// rule — never a silent drop).
pub fn entry_precompiled(
    entry: &tebako_json::Value,
) -> Result<Option<crate::precompiled::Precompiled>, String> {
    crate::precompiled::Precompiled::parse(entry)
}

/// The cached entry's `precompiled` block (`<entry_dir>/manifest.json`
/// for the exe `exe_name`). `Ok(None)` when the mirror, the entry, or
/// the field is absent; a present but torn block is the named error
/// [`entry_precompiled`] returns.
pub fn entry_precompiled_in_dir(
    entry_dir: &Path,
    exe_name: &str,
) -> Result<Option<crate::precompiled::Precompiled>, String> {
    let Ok(text) = std::fs::read_to_string(entry_dir.join("manifest.json")) else {
        return Ok(None);
    };
    let parsed = tebako_json::parse(&text)
        .map_err(|e| format!("the cached release index is unreadable: {e}"))?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return Ok(None);
    };
    let Some(entry) = entries
        .iter()
        .find(|e| e.find("filename").and_then(|f| f.as_string()).as_deref() == Some(exe_name))
    else {
        return Ok(None);
    };
    entry_precompiled(entry)
}

/// The cached index entry's `contract_version` (spec 18) as a version
/// string — the factory index writes it as a JSON NUMBER; the string
/// spelling reads too. `None` when the mirror, the entry, or the key is
/// absent (the pre-era signal — the caller's negotiation decides what
/// absence means; spec 33 §4 fails it closed).
pub fn entry_contract_version(entry_dir: &Path, exe_name: &str) -> Option<String> {
    let text = std::fs::read_to_string(entry_dir.join("manifest.json")).ok()?;
    let parsed = tebako_json::parse(&text).ok()?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return None;
    };
    entries.iter().find_map(|entry| {
        (entry
            .find("filename")
            .and_then(|f| f.as_string())
            .as_deref()
            == Some(exe_name))
        .then(|| {
            entry.find("contract_version").and_then(|v| match v {
                tebako_json::Value::Number(n) => Some(n.clone()),
                tebako_json::Value::String(s) => Some(s.clone()),
                _ => None,
            })
        })
        .flatten()
    })
}

// ---------------------------------------------------------------------
// the windows dll facet (tebako-runtime-ruby#40) — one grammar, read here
// ---------------------------------------------------------------------

/// The release index's `dll` facet of the exe entry `exe_name`
/// (tebako-runtime-ruby#40 — the additive `dll` key, windows packages
/// only): the dll asset's `filename`, the bare PE name it installs under
/// next to the exe (`install_as` — the factory's RubyVersion#msys_dll_name
/// is its single owner; never derived), and the pinned `sha256`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryDll {
    pub filename: String,
    pub install_as: String,
    pub sha256: String,
}

// ---------------------------------------------------------------------
// the release bundle (spec 36) — one grammar, read here
// ---------------------------------------------------------------------

/// The release-index entry's additive `bundle` block (spec 36 §3): one
/// `<stem>.tar.gz` carrying the leg's bytes (exe + env image + dll when
/// declared + the closing SHA256SUMS). `filename` + `sha256` pin the
/// SERVED bundle (re-anchored to the served bytes at publish); the
/// per-member sha fields keep pinning the UNPACKED members. `signature`
/// parses through the generic facet accessor (`entry_signature(e,
/// Some("bundle"))`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryBundle {
    pub filename: String,
    pub sha256: String,
    pub size_bytes: Option<u64>,
}

/// The `bundle` block of a release-index entry. `None` when the key is
/// absent (the per-file era, forever) — and when the block is torn
/// (not a map, or an empty/absent `filename` or `sha256`): the facet
/// rule (a torn facet is no facet), so the fetch path then fails loud on
/// the absent per-file assets of a bundle-era release rather than
/// silently half-honoring the block. A torn `signature` INSIDE the block
/// stays the named error via `entry_signature`.
pub fn entry_bundle(entry: &tebako_json::Value) -> Option<EntryBundle> {
    let bundle = entry.find("bundle")?;
    let filename = bundle
        .find("filename")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())?;
    let sha256 = bundle
        .find("sha256")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())?;
    let size_bytes = bundle.find("size_bytes").and_then(|v| match v {
        tebako_json::Value::Number(n) => n.parse::<u64>().ok(),
        tebako_json::Value::String(s) => s.parse::<u64>().ok(),
        _ => None,
    });
    Some(EntryBundle {
        filename,
        sha256,
        size_bytes,
    })
}

/// The entry's TOP-LEVEL `per_file_assets` bool (spec 36 §3's co-publish
/// witness, runtime-manifest MINOR 2): `true` declares the release serves
/// the per-file assets (the bare exe under its historical spelling,
/// `<stem>.tfs`, the windows dll) as standalone assets BESIDE the bundle
/// — the spec 39 §7 lazy arm's serving requirement on a bundle-declaring
/// shard. The entry object IS the shard card: both loaders normalize a
/// consumed shard to the one-entry array shape at the boundary, so the
/// schema's document-top-level key reads as the matched entry's
/// top-level key. Absent reads false (the additive rule); present but
/// not a bool reads false too — `entry_bundle`'s facet doctrine (a torn
/// facet is no facet): a torn witness never ARMS the lazy gate, the
/// bundle fetch stays the eager default.
pub fn entry_per_file_assets(entry: &tebako_json::Value) -> bool {
    matches!(
        entry.find("per_file_assets"),
        Some(tebako_json::Value::Bool(true))
    )
}

// ---------------------------------------------------------------------
// the image blksum sidecar pin (spec 39 §3) — additive, mirror-only
// ---------------------------------------------------------------------

/// The release-index entry's additive `image.blksum` block (spec 39
/// §3): the publisher-authored sidecar's asset name within the same
/// release and its sha256 pin — the tier-3 mirror of the sidecar's own
/// anchor, covered by the index's signature exactly like
/// `image.sha256` where the index is signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryBlksum {
    /// The sidecar asset's filename within the release.
    pub filename: String,
    /// The sidecar bytes' sha256 pin.
    pub sha256: String,
}

/// The `blksum` block of a release-index entry's `image` facet.
/// `Ok(None)` when the facet or the key is absent (every pre-2026
/// release — the loader's loud-eager-fallback case when lazy was
/// requested). A PRESENT but torn block (not a map, empty/absent
/// `filename` or `sha256`) is the named error: the index the fetch
/// path already trusted is lying about a trust anchor — never a silent
/// downgrade to the eager path (the `entry_signature` rule).
pub fn entry_blksum(entry: &tebako_json::Value) -> Result<Option<EntryBlksum>, String> {
    let Some(image) = entry.find("image") else {
        return Ok(None);
    };
    let Some(block) = image.find("blksum") else {
        return Ok(None);
    };
    if !matches!(block, tebako_json::Value::Object(_)) {
        return Err("the entry's image.blksum must be a map".to_string());
    }
    let field = |name: &str| -> Result<String, String> {
        block
            .find(name)
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("the entry's image.blksum lacks a usable {name}"))
    };
    Ok(Some(EntryBlksum {
        filename: field("filename")?,
        sha256: field("sha256")?,
    }))
}

// ---------------------------------------------------------------------
// the boot set (spec 39 §4) — additive, mirror-equivalent on the card
// ---------------------------------------------------------------------

/// The release-index entry's additive `image.startup` list (spec 39
/// §4, runtime-manifest MINOR 5): the runtime's boot set — the paths
/// the runtime opens during start-up, each with its content digest and
/// the image byte extent carrying it. The factory derives the list from
/// a `tebako trace run` / record-mode jail capture over a real boot and
/// asserts it against the image it just built.
///
/// Absent (every pre-`startup` card) = the empty list — today's mount,
/// byte for byte. The block is a PREFETCH HINT: a torn element is
/// DROPPED (never fails a parse, never fails an install — the spec 39
/// §4 fallback law), so this accessor is total.
pub fn entry_startup(entry: &tebako_json::Value) -> Vec<crate::lazy::StartupEntry> {
    entry
        .find("image")
        .and_then(|image| image.find("startup"))
        .map(|list| crate::lazy::parse_startup_list(Some(list)))
        .unwrap_or_default()
}

/// Parse the `dll` facet out of a release-index text for the exe entry
/// `exe_name`. `None` when the entry carries no `dll` key (every POSIX
/// entry) or the key is incomplete — the facet is manifest-keyed.
pub fn entry_dll_from_index(text: &str, exe_name: &str) -> Option<EntryDll> {
    let parsed = tebako_json::parse(text).ok()?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return None;
    };
    entries.iter().find_map(|entry| {
        if entry
            .find("filename")
            .and_then(|f| f.as_string())
            .as_deref()
            != Some(exe_name)
        {
            return None;
        }
        let dll = entry.find("dll")?;
        let filename = dll.find("filename").and_then(|v| v.as_string())?;
        let install_as = dll.find("install_as").and_then(|v| v.as_string())?;
        let sha256 = dll.find("sha256").and_then(|v| v.as_string())?;
        Some(EntryDll {
            filename,
            install_as,
            sha256,
        })
    })
}

/// The cached entry's dll facet (`<entry_dir>/manifest.json` + the exe
/// entry's `dll` key); `None` when the entry has no cached index mirror,
/// no entry for the exe, or no complete facet. A carried-staged cache
/// entry (spec 23 §13.6's lock install) carries no index, so its dll
/// records nowhere — the press that carried it already pinned the bytes
/// in the lock row.
pub fn entry_dll(entry_dir: &Path, exe_name: &str) -> Option<EntryDll> {
    let text = std::fs::read_to_string(entry_dir.join("manifest.json")).ok()?;
    entry_dll_from_index(&text, exe_name)
}

// ---------------------------------------------------------------------
// spec 33 §1: the on_runtime release-index mirror
// ---------------------------------------------------------------------

/// The `on_runtime` key of a cached release-index entry (spec 33 §1):
/// the depending runtime's owner edge + mount + owner-contract, flowed
/// verbatim from the factory's release index. The in-image L1 block
/// stays the sole authority — the DRIVER cross-checks this mirror
/// against it at boot (a disagreement is "the release is lying", the
/// named boot error 65); the loader side (no image reader) plans the
/// composition from this mirror alone.
#[derive(Debug, Clone)]
pub struct OnRuntimeMirror {
    /// The owner runtime's engine (`java`, …).
    pub engine: String,
    /// The owner runtime's implementation requirement (`graalvm`, …);
    /// `None` = any implementation of the engine satisfies the edge.
    pub implementation: Option<String>,
    /// The owner runtime's language-version constraint.
    pub constraint: crate::manifest::Constraint,
    /// Where the depending runtime's env image mounts on the owner's
    /// boot (the `--tebako-image <dep>:-:<mount>` triple's point).
    pub mount: String,
    /// The declared owner-contract constraint; `None` = the spec 33 §2
    /// default, applied at negotiation, never written back.
    pub owner_contract: Option<crate::manifest::Constraint>,
}

impl OnRuntimeMirror {
    /// The effective owner-contract constraint (the declared one, else
    /// [`crate::manifest::OnRuntime::DEFAULT_OWNER_CONTRACT`]).
    pub fn owner_contract(&self) -> crate::manifest::Constraint {
        self.owner_contract.clone().unwrap_or_else(|| {
            crate::manifest::Constraint::new(crate::manifest::OnRuntime::DEFAULT_OWNER_CONTRACT)
                .unwrap()
        })
    }
}

/// The `on_runtime` mirror of the cached index entry for the exe
/// `exe_name` (spec 33 §1): `None` when the mirror file, the entry, or
/// the key is absent (every pre-spec-33 runtime — no composition, the
/// same compat window as [`entry_meta`]). A PRESENT but malformed key
/// is the named error: the shard the resolution already trusted is
/// lying — never a guessed composition.
pub fn on_runtime_mirror(
    entry_dir: &Path,
    exe_name: &str,
) -> Result<Option<OnRuntimeMirror>, String> {
    let Ok(text) = std::fs::read_to_string(entry_dir.join("manifest.json")) else {
        return Ok(None);
    };
    let Ok(parsed) = tebako_json::parse(&text) else {
        return Ok(None);
    };
    let tebako_json::Value::Array(entries) = &parsed else {
        return Ok(None);
    };
    let Some(entry) = entries
        .iter()
        .find(|e| e.find("filename").and_then(|f| f.as_string()).as_deref() == Some(exe_name))
    else {
        return Ok(None);
    };
    let Some(key) = entry.find("on_runtime") else {
        return Ok(None);
    };
    let bad = |why: String| format!("the cached release index's on_runtime for {exe_name}: {why}");
    if !matches!(key, tebako_json::Value::Object(_)) {
        return Err(bad("must be a map".to_string()));
    }
    let required = |name: &str| -> Result<String, String> {
        key.find(name)
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad(format!("{name} is required")))
    };
    let parse_constraint =
        |name: &str, src: String| -> Result<crate::manifest::Constraint, String> {
            crate::manifest::Constraint::new(&src)
                .map_err(|e| bad(format!("{name} is not a constraint: {e}")))
        };
    let engine = required("engine")?;
    let implementation = key
        .find("implementation")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty());
    let constraint = parse_constraint("constraint", required("constraint")?)?;
    let mount = required("mount")?;
    let owner_contract = key
        .find("owner_contract")
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
        .map(|s| parse_constraint("owner_contract", s))
        .transpose()?;
    Ok(Some(OnRuntimeMirror {
        engine,
        implementation,
        constraint,
        mount,
        owner_contract,
    }))
}

/// One entry's LAZY_SEEDING state for the CachedRuntime constructions
/// outside the scan (the download path's raced/installed returns): the
/// validated descriptor + the seeded count, `None` when the image is
/// sealed, the descriptor is absent, or the descriptor is torn (the
/// scan's rule — never a heal).
pub fn cached_lazy(entry_dir: &Path, image_base: &str) -> Option<LazySeeding> {
    if entry_dir.join(image_base).is_file() {
        return None;
    }
    crate::lazy::seed_state(entry_dir, image_base)
        .ok()
        .flatten()
        .map(|state| LazySeeding {
            image_base: image_base.to_string(),
            present: state.present.len() as u64,
            seed: state.seed,
        })
}

/// One store entry dir → a [`CachedRuntime`] when it is well-formed
/// (parseable name for this platform, exe present); `None` otherwise.
/// Lenient by design: malformed entries are invisible to resolution
/// (doctor reports them).
fn scan_entry(
    entry_dir: &Path,
    name: &str,
    platform: &str,
) -> Option<(String, String, String, CachedRuntime)> {
    let (lang, lv, ver, profile) = parse_entry_name(name, platform)?;
    let (exe_name, image_base) = entry_asset_names(entry_dir, &lang, &lv, &ver, platform, profile);
    let exe = entry_dir.join(&exe_name);
    if !exe.is_file() {
        return None;
    }
    let image = entry_dir.join(&image_base);
    let image = if image.is_file() && entry_dir.join(format!("{image_base}.sha256")).is_file() {
        Some(image)
    } else {
        None
    };
    // The LAZY_SEEDING state (spec 39 §4): the image absent, the
    // descriptor present AND valid. A torn descriptor scans as no lazy
    // state — the entry reads embedded-era (never eligible for an
    // image-requiring pick) and doctor names the inconsistency; the
    // scan never heals.
    let lazy = if image.is_none() {
        cached_lazy(entry_dir, &image_base)
    } else {
        None
    };
    let rt = CachedRuntime {
        engine: lang.clone(),
        lang_version: lv.clone(),
        tebako_version: ver.clone(),
        dir: entry_dir.to_path_buf(),
        exe,
        image,
        lazy,
        abi: entry_meta(entry_dir, &exe_name, "abi"),
        implementation: entry_meta(entry_dir, &exe_name, "implementation"),
        language_version: entry_meta(entry_dir, &exe_name, "language_version"),
        capabilities: entry_capabilities(entry_dir, &exe_name),
        profile,
    };
    Some((lang, lv, ver, rt))
}

/// Scan `~/.tebako/runtimes/` for cached runtimes of `engine` on this
/// platform.
pub fn scan_cached(home: &Path, engine: &str) -> Vec<CachedRuntime> {
    scan_cached_for_platform(home, engine, platform_string())
}

/// Scan `~/.tebako/runtimes/` for cached runtimes of `engine` on the
/// release-asset spelling `platform` (the store entry's suffix —
/// `macos-arm64`, `wasi-wasm32`, …). The host callers pass
/// [`platform_string`]; the wasm host shim resolves the portable
/// `wasi-wasm32` pair through this door (spec 17 §1a) so the store
/// grammar stays one owner.
pub fn scan_cached_for_platform(home: &Path, engine: &str, platform: &str) -> Vec<CachedRuntime> {
    let dir = home.join("runtimes");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let entry_dir = entry.path();
        if !entry_dir.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((lang, .., rt)) = scan_entry(&entry_dir, &name, platform) else {
            continue;
        };
        if lang == engine {
            out.push(rt);
        }
    }
    out
}

/// Scan `~/.tebako/runtimes/` for cached runtimes of EVERY engine on
/// this platform — the info surface's machine view (resolution itself
/// always asks per engine).
pub fn scan_all_cached(home: &Path) -> Vec<CachedRuntime> {
    let platform = platform_string();
    let dir = home.join("runtimes");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let entry_dir = entry.path();
        if !entry_dir.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((.., rt)) = scan_entry(&entry_dir, &name, platform) {
            out.push(rt);
        }
    }
    out
}

/// The newest cached runtime satisfying `constraint` (spec 05 §5:
/// range → any newer within range; abi-line `~>` → the locked line).
/// Two cache entries may share the language version (different tebako
/// builds): the tie breaks on the tebako version, newer first — an
/// arbitrary pick would let a stale runtime shadow a fresh one.
pub fn newest_compatible(
    cached: &[CachedRuntime],
    constraint: &Constraint,
) -> Option<CachedRuntime> {
    cached
        .iter()
        .filter(|c| constraint.matches(&c.lang_version))
        .max_by(|a, b| {
            versions::compare(&a.lang_version, &b.lang_version)
                .then_with(|| versions::compare(&a.tebako_version, &b.tebako_version))
        })
        .cloned()
}

/// The implementation-axis match (spec 28 §8; spec 30 §1): an edge
/// naming an implementation matches only cache entries declaring THAT
/// implementation; an edge omitting it matches any. A cache entry whose
/// release index predates the key (`implementation: None`) stays
/// eligible — the compat window, never a match failure of its own.
pub fn implementation_matches(cached: &CachedRuntime, want: Option<&str>) -> bool {
    match want {
        None => true,
        Some(w) => cached
            .implementation
            .as_deref()
            .is_none_or(|have| have == w),
    }
}

/// The spawned-runtime edge pick (spec 30 §1/§2): engine + optional
/// implementation + constraint against the cache, requiring the env
/// image (the spec-29 wrapper mounts it — an entry without the verified
/// image pair is pre-era or partial and can never serve a spawn; a
/// LAZY_SEEDING entry (spec 39 §4) COUNTS — its descriptor is the
/// verified pair in progress). Newest-compatible wins; `None` is data
/// for the caller's named error (never a guess).
pub fn resolve_spawned(
    home: &Path,
    engine: &str,
    implementation: Option<&str>,
    constraint: &Constraint,
) -> Option<CachedRuntime> {
    resolve_spawned_profiled(
        home,
        engine,
        implementation,
        constraint,
        RuntimeProfile::Full,
    )
}

/// [`resolve_spawned`] on one env-image profile (spec 05 §5): the pick
/// sees ONLY rows of `profile` — a full-pinned payload never resolves a
/// lean row, and a lean-pinned payload never falls back to `full`.
pub fn resolve_spawned_profiled(
    home: &Path,
    engine: &str,
    implementation: Option<&str>,
    constraint: &Constraint,
    profile: RuntimeProfile,
) -> Option<CachedRuntime> {
    let cached: Vec<CachedRuntime> = scan_cached(home, engine)
        .into_iter()
        .filter(|c| {
            c.has_env_image() && c.profile == profile && implementation_matches(c, implementation)
        })
        .collect();
    newest_compatible(&cached, constraint)
}

/// One requirement entry against one cache entry (spec 28 §8): the
/// implementation axis (the compat-window rule of
/// [`implementation_matches`]), the abi axis re-asserted (both sides
/// `Option` — a pre-field cache entry stays eligible, never a match
/// failure of its own), then the version line: an
/// implementation-narrowed entry matches the runtime's OWN version; a
/// language-level entry matches the runtime's `language_version`,
/// falling back to its version on pre-field shards.
pub fn entry_matches(cached: &CachedRuntime, req: &crate::manifest::RuntimeRequirement) -> bool {
    if !implementation_matches(cached, req.implementation.as_deref()) {
        return false;
    }
    if let (Some(want), Some(have)) = (&req.abi, &cached.abi) {
        if want != have {
            return false;
        }
    }
    let line = if req.implementation.is_some() {
        &cached.lang_version
    } else {
        cached
            .language_version
            .as_deref()
            .unwrap_or(&cached.lang_version)
    };
    versions::from_validated(&req.constraint).matches(line)
}

/// The newest cached runtime matching ANY entry of `reqs` (spec 28 §8's
/// `any_of` pick — the entries are OR-ed; newest by (language version,
/// tebako version) as in [`newest_compatible`]).
pub fn newest_compatible_any(
    cached: &[CachedRuntime],
    reqs: &crate::manifest::RuntimeRequirements,
) -> Option<CachedRuntime> {
    cached
        .iter()
        .filter(|c| reqs.entries().iter().any(|r| entry_matches(c, r)))
        .max_by(|a, b| {
            versions::compare(&a.lang_version, &b.lang_version)
                .then_with(|| versions::compare(&a.tebako_version, &b.tebako_version))
        })
        .cloned()
}

/// The `any_of` spawn pick (spec 28 §8 over spec 30 §1's rule): the
/// newest cache entry matching ANY entry of the requirement list, the
/// env image still required. Single-entry requirements answer exactly
/// what [`resolve_spawned`] answers for the same axes on pre-field
/// shards.
pub fn resolve_spawned_any(
    home: &Path,
    reqs: &crate::manifest::RuntimeRequirements,
) -> Option<CachedRuntime> {
    resolve_spawned_any_profiled(home, reqs, RuntimeProfile::Full)
}

/// [`resolve_spawned_any`] on one env-image profile (spec 05 §5): the
/// `any_of` pick over rows of `profile` only.
pub fn resolve_spawned_any_profiled(
    home: &Path,
    reqs: &crate::manifest::RuntimeRequirements,
    profile: RuntimeProfile,
) -> Option<CachedRuntime> {
    let cached: Vec<CachedRuntime> = scan_cached(home, reqs.engine())
        .into_iter()
        .filter(|c| c.has_env_image() && c.profile == profile)
        .collect();
    newest_compatible_any(&cached, reqs)
}

// ---------------------------------------------------------------------
// the spawn lock (spec 30 §3) — the dispatch-time pin the shim exports
// and the driver honors at spawn
// ---------------------------------------------------------------------

/// The `TEBAKO_SPAWN_LOCK` channel's variable name (spec 30 §3).
pub const SPAWN_LOCK_VAR: &str = "TEBAKO_SPAWN_LOCK";

/// The `TEBAKO_JAIL_TIGHTENING` channel's variable name (spec 32 §4):
/// the dispatch surface's USER tightening (`--jail` / `--no-host` /
/// `--mount`) exported as an env spec so every spawned child re-applies
/// it as the hereditary ceiling over its own recomputed union — a
/// spawned child never holds a grant the operator denied the parent.
pub const JAIL_TIGHTENING_VAR: &str = "TEBAKO_JAIL_TIGHTENING";

/// One locked entry of the dispatch-time spawn pin (spec 30 §3, spec 32
/// §5). Two MECE row shapes share the channel:
///
/// - **runtime row** — `payload: None`: `engine` resolves to exactly
///   `<lang_version>` of tebako `<tebako_version>`.
/// - **payload row** — `payload: Some((name, version))`: the pinned
///   PROVIDER payload of an expose-carrying `kind: executable` edge; the
///   entry's engine/version triple then nests the provider's OWN resolved
///   runtime pair exactly as a runtime row spells it.
///
/// Either way the versions are the dispatcher's picks, so a payload's
/// spawned children run the SAME artifacts the dispatch resolved (never
/// a newer cache arrival mid-run).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnLockEntry {
    pub engine: String,
    pub lang_version: String,
    pub tebako_version: String,
    /// The payload row's provider pin (spec 32 §5): `(name, version)`.
    pub payload: Option<(String, String)>,
}

/// The wire form of one runtime lock entry:
/// `engine=lang_version:tebako_version`. The alphabets
/// (`[A-Za-z0-9._-]` — store entry names) keep the `=` `:` `;`
/// delimiters unambiguous.
pub fn spawn_lock_entry(engine: &str, lang_version: &str, tebako_version: &str) -> String {
    format!("{engine}={lang_version}:{tebako_version}")
}

/// The wire form of one payload lock entry (spec 32 §5):
/// `payload@payload_version=engine=lang_version:tebako_version` — the
/// `@`-in-subject form is the MECE discriminator (`@` appears in neither
/// engine names nor the runtime row's subject); the value nests the
/// provider's resolved runtime pair exactly as a runtime row spells it.
pub fn spawn_lock_payload_entry(
    payload: &str,
    payload_version: &str,
    engine: &str,
    lang_version: &str,
    tebako_version: &str,
) -> String {
    format!("{payload}@{payload_version}={engine}={lang_version}:{tebako_version}")
}

/// Parse the lock value: `;`-joined [`spawn_lock_entry`] and
/// [`spawn_lock_payload_entry`] forms. An empty value is no lock; a
/// malformed entry fails the whole parse (the channel is machine-written
/// — a torn value is a bug to surface, never to guess around).
pub fn parse_spawn_lock(value: &str) -> Result<Vec<SpawnLockEntry>, String> {
    let mut out = Vec::new();
    for raw in value.split(';') {
        let entry = raw.trim();
        if entry.is_empty() {
            continue;
        }
        let (subject, versions) = entry
            .split_once('=')
            .ok_or_else(|| format!("spawn-lock entry {entry:?} lacks '='"))?;
        // The `@`-in-subject discriminator (spec 32 §5): a subject
        // carrying `@` is a payload row, and its value nests the
        // provider's runtime pair (`engine=<lv>:<tv>`).
        let (payload, engine, pair) = if subject.contains('@') {
            let (name, pversion) = subject
                .split_once('@')
                .ok_or_else(|| format!("spawn-lock entry {entry:?} has a torn payload subject"))?;
            let (engine, pair) = versions
                .split_once('=')
                .ok_or_else(|| format!("spawn-lock entry {entry:?} lacks the nested engine"))?;
            (Some((name.to_string(), pversion.to_string())), engine, pair)
        } else {
            (None, subject, versions)
        };
        let (lv, tv) = pair
            .split_once(':')
            .ok_or_else(|| format!("spawn-lock entry {entry:?} lacks '<lv>:<tv>'"))?;
        if engine.is_empty() || lv.is_empty() || tv.is_empty() {
            return Err(format!("spawn-lock entry {entry:?} has an empty segment"));
        }
        if let Some((name, pversion)) = &payload {
            if name.is_empty() || pversion.is_empty() {
                return Err(format!(
                    "spawn-lock entry {entry:?} has an empty payload segment"
                ));
            }
        }
        out.push(SpawnLockEntry {
            engine: engine.to_string(),
            lang_version: lv.to_string(),
            tebako_version: tv.to_string(),
            payload,
        });
    }
    Ok(out)
}

/// The locked-entry pick (spec 30 §3): exactly the dispatcher-pinned
/// (lang_version, tebako_version) for `engine`, image required, the
/// implementation axis still applied. `None` means the locked entry
/// vanished from the store — data for the caller's named error.
pub fn resolve_locked(
    home: &Path,
    engine: &str,
    implementation: Option<&str>,
    lang_version: &str,
    tebako_version: &str,
) -> Option<CachedRuntime> {
    scan_cached(home, engine).into_iter().find(|c| {
        c.lang_version == lang_version
            && c.tebako_version == tebako_version
            && c.image.is_some()
            && implementation_matches(c, implementation)
    })
}

// ---------------------------------------------------------------------
// the store root (spec 00 §8) — the home resolution grammar
// ---------------------------------------------------------------------

/// Where the resolved tebako home came from (spec 05 §3.1). Reported by
/// [`tebako_home_with`]; [`tebako_home`] discards it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeSource {
    /// `$TEBAKO_HOME` (non-empty).
    Env,
    /// The bundle-sibling tier: the process image sits inside a tebako
    /// store tree (spec 05 §3.1's three seats).
    BundleSibling,
    /// The platform default.
    Default,
}

/// The store-grammar markers the bundle-sibling tier probes (spec 05
/// §3.1): any one present makes a directory a tebako home.
const STORE_GRAMMAR_MARKERS: &[&str] = &[
    "config.yaml",
    "shims",
    "payloads",
    "runtimes",
    "registries",
    "keys",
    "trust",
];

fn has_store_grammar(dir: &Path) -> bool {
    STORE_GRAMMAR_MARKERS
        .iter()
        .any(|marker| dir.join(marker).exists())
}

/// The bundle-sibling probe (spec 05 §3.1): the process image `exe`
/// sitting in a tebako store tree makes that tree the home. Three seats:
///
/// - `<root>/<seat>/<tool>` beside a grammar-carrying `<root>/home`
///   (the bundle's `bin/`; any seat name — the grammar is the witness,
///   so `/usr/local/bin` never false-triggers);
/// - `<home>/shims/<tool>` (the windows shim copies);
/// - `<home>/runtimes/<entry>/<exe>` (a store runtime — what the driver
///   resolves through at spawn).
///
/// Identity-preserving for managed installs: every managed seat resolves
/// to the home the default tier would pick anyway (or does not fire),
/// so the tier only ever lights up for a foreign tree — a bundle.
pub fn bundle_sibling_home(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    // <root>/<seat>/<tool> beside <root>/home.
    if let Some(root) = dir.parent() {
        let home = root.join("home");
        if home.is_dir() && has_store_grammar(&home) {
            return Some(home);
        }
    }
    // <home>/shims/<tool> (windows copies; a unix shim symlink resolves
    // to the real binary and takes the first seat instead).
    if dir.file_name().and_then(|n| n.to_str()) == Some("shims") {
        if let Some(home) = dir.parent() {
            if has_store_grammar(home) {
                return Some(home.to_path_buf());
            }
        }
    }
    // <home>/runtimes/<entry>/<exe>.
    if dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        == Some("runtimes")
    {
        if let Some(home) = dir.parent().and_then(|p| p.parent()) {
            if has_store_grammar(home) {
                return Some(home.to_path_buf());
            }
        }
    }
    None
}

/// The tebako home resolution (spec 00 §8, spec 05 §3.1): the first hit
/// wins of `$TEBAKO_HOME`, then the bundle-sibling tier
/// ([`bundle_sibling_home`] over the current process image), then the
/// platform default (`~/.tebako`; windows: `%LOCALAPPDATA%\tebako` then
/// `%USERPROFILE%\.tebako`). The SINGLE owner of the grammar (spec 00
/// §10) — tebako-shim's dispatcher and tebako-driver's spawn
/// interception both resolve through here; `get` reads the caller's
/// environment (tests inject a map).
pub fn tebako_home(get: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    tebako_home_with(get, std::env::current_exe().ok().as_deref()).map(|(home, _source)| home)
}

/// [`tebako_home`] with the exe path injected (tests) and the winning
/// tier reported. `exe: None` skips the bundle-sibling tier.
pub fn tebako_home_with(
    get: impl Fn(&str) -> Option<String>,
    exe: Option<&Path>,
) -> Result<(PathBuf, HomeSource), String> {
    if let Some(home) = get("TEBAKO_HOME").filter(|v| !v.is_empty()) {
        return Ok((PathBuf::from(home), HomeSource::Env));
    }
    if let Some(exe) = exe {
        if let Some(home) = bundle_sibling_home(exe) {
            return Ok((home, HomeSource::BundleSibling));
        }
    }
    #[cfg(windows)]
    {
        if let Some(home) = get("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return Ok((PathBuf::from(home).join("tebako"), HomeSource::Default));
        }
        if let Some(home) = get("USERPROFILE").filter(|v| !v.is_empty()) {
            return Ok((PathBuf::from(home).join(".tebako"), HomeSource::Default));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = get("HOME").filter(|v| !v.is_empty()) {
            return Ok((PathBuf::from(home).join(".tebako"), HomeSource::Default));
        }
    }
    Err("cannot determine tebako home (set TEBAKO_HOME)".to_string())
}

/// The trust-store root (`<home>/trust`): pinned third-party signing
/// keys (`<FINGERPRINT>.pub` — the add-registry TOFU pin layout, spec 09
/// §9.1, written by tebako-signer) and the operator CA bundle's `ca/`
/// subdirectory (spec 22 §4's store arm). The single owner of both
/// spellings: tebako-signer flows [`trust_dir`], tebako-cli's trust
/// verbs and tebako-driver's cert arm flow [`trust_ca_dir`].
pub fn trust_dir(home: &Path) -> PathBuf {
    home.join("trust")
}

/// The operator CA certificate store (`<home>/trust/ca`): one validated
/// PEM per file, merged into the boot's cert bundle when non-empty
/// (spec 22 §4's store arm).
pub fn trust_ca_dir(home: &Path) -> PathBuf {
    trust_dir(home).join("ca")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn the_trust_store_spellings() {
        let home = Path::new("/h");
        assert_eq!(trust_dir(home), PathBuf::from("/h/trust"));
        assert_eq!(trust_ca_dir(home), PathBuf::from("/h/trust/ca"));
    }

    #[test]
    fn entry_name_parses_engine_lv_ver() {
        let platform = "aarch64-macos";
        let (engine, lv, ver, profile) =
            parse_entry_name("ruby-4.0.6-0.16.6-aarch64-macos", platform).unwrap();
        assert_eq!(profile, RuntimeProfile::Full);
        assert_eq!(
            (engine.as_str(), lv.as_str(), ver.as_str()),
            ("ruby", "4.0.6", "0.16.6")
        );
        // Language versions may carry dashes (prereleases).
        let (engine, lv, ver, profile) =
            parse_entry_name("java-21-rc1-0.3.0-aarch64-macos", platform).unwrap();
        assert_eq!(profile, RuntimeProfile::Full);
        assert_eq!(
            (engine.as_str(), lv.as_str(), ver.as_str()),
            ("java", "21-rc1", "0.3.0")
        );
        // Other platforms' entries are invisible.
        assert!(parse_entry_name("ruby-4.0.6-0.16.6-x86_64-linux", platform).is_none());
        // Empty segments are malformed.
        assert!(parse_entry_name("ruby--0.16.6-aarch64-macos", platform).is_none());
        assert!(parse_entry_name("-3.3.12-0.16.6-aarch64-macos", platform).is_none());
    }

    #[test]
    fn exe_and_image_names_follow_the_platform() {
        let exe = entry_exe_name("4.0.6", "0.16.6", "aarch64-macos");
        let image =
            synthesized_image_base("4.0.6", "0.16.6", "aarch64-macos", RuntimeProfile::Full);
        #[cfg(windows)]
        assert!(exe.ends_with(".exe"));
        #[cfg(not(windows))]
        assert!(!exe.ends_with(".exe"));
        assert!(exe.starts_with("tebako-runtime-0.16.6-4.0.6-aarch64-macos"));
        assert_eq!(image, "tebako-runtime-0.16.6-4.0.6-aarch64-macos.tfs");
    }

    #[test]
    fn the_lean_profile_is_a_distinct_entry_and_asset() {
        let platform = "aarch64-macos";
        // The identity triple parses unchanged; the `-lean` suffix is the
        // profile, never part of the triplet.
        let (engine, lv, ver, profile) =
            parse_entry_name("ruby-4.0.6-0.17.0-aarch64-macos-lean", platform).unwrap();
        assert_eq!(
            (engine.as_str(), lv.as_str(), ver.as_str()),
            ("ruby", "4.0.6", "0.17.0")
        );
        assert_eq!(profile, RuntimeProfile::Lean);
        // The spelling round-trips: entry_dir_name owns the grammar.
        assert_eq!(
            RuntimeProfile::Lean.entry_dir_name("ruby", "4.0.6", "0.17.0", platform),
            "ruby-4.0.6-0.17.0-aarch64-macos-lean"
        );
        assert_eq!(
            RuntimeProfile::Full.entry_dir_name("ruby", "4.0.6", "0.17.0", platform),
            "ruby-4.0.6-0.17.0-aarch64-macos"
        );
        // The synthesized fallback names the lean ASSET, never the full one.
        assert_eq!(
            synthesized_image_base("4.0.6", "0.17.0", platform, RuntimeProfile::Lean),
            "tebako-runtime-0.17.0-4.0.6-aarch64-macos-lean.tfs"
        );
        // The vocabulary is closed: anything else is the named error.
        assert_eq!(RuntimeProfile::parse("lean").unwrap(), RuntimeProfile::Lean);
        assert_eq!(
            RuntimeProfile::parse(" full ").unwrap(),
            RuntimeProfile::Full
        );
        let err = RuntimeProfile::parse("slim").unwrap_err();
        assert!(err.contains("unknown runtime profile 'slim'"), "{err}");
    }

    #[test]
    fn the_lean_image_flows_from_the_additive_image_lean_facet() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-lean-asset-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let dir = tmp.join("runtimes").join("ruby-4.0.6-0.17.0-lean-probe");
        std::fs::create_dir_all(&dir).unwrap();
        let card = r#"[{"filename": "rt-exe", "ruby_version": "4.0.6", "tebako_version": "0.17.0", "platform": "PROBE", "image": {"filename": "full.tfs", "sha256": "aa"}, "image_lean": {"filename": "lean.tfs", "sha256": "bb"}}]"#.replace("PROBE", platform);
        std::fs::write(dir.join("manifest.json"), card).unwrap();
        assert_eq!(
            entry_asset_names(
                &dir,
                "ruby",
                "4.0.6",
                "0.17.0",
                platform,
                RuntimeProfile::Full
            ),
            ("rt-exe".to_string(), "full.tfs".to_string())
        );
        // The lean profile reads ONLY the additive facet — the full image
        // is never substituted.
        assert_eq!(
            entry_asset_names(
                &dir,
                "ruby",
                "4.0.6",
                "0.17.0",
                platform,
                RuntimeProfile::Lean
            ),
            ("rt-exe".to_string(), "lean.tfs".to_string())
        );
        assert_eq!(
            entry_lean_image_filename(&dir, "ruby", "4.0.6", "0.17.0", platform).as_deref(),
            Some("lean.tfs")
        );
        // A card with no lean facet: the lean lookup synthesizes the lean
        // asset name and reports no published lean image (never the full).
        let bare = tmp.join("runtimes").join("ruby-4.0.6-0.17.1-lean-probe");
        std::fs::create_dir_all(&bare).unwrap();
        let card = r#"[{"filename": "rt-exe", "ruby_version": "4.0.6", "tebako_version": "0.17.1", "platform": "PROBE", "image": {"filename": "full.tfs", "sha256": "aa"}}]"#.replace("PROBE", platform);
        std::fs::write(bare.join("manifest.json"), card).unwrap();
        assert_eq!(
            entry_asset_names(
                &bare,
                "ruby",
                "4.0.6",
                "0.17.1",
                platform,
                RuntimeProfile::Lean
            )
            .1,
            "tebako-runtime-0.17.1-4.0.6-".to_string() + platform + "-lean.tfs"
        );
        assert_eq!(
            entry_lean_image_filename(&bare, "ruby", "4.0.6", "0.17.1", platform),
            None
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_scan_tags_profiles_and_the_full_pick_never_sees_a_lean_row() {
        let platform = platform_string();
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-lean-scan-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        fixture_entry_engine(&tmp, "ruby", "4.0.6", "0.17.0", true, None);
        fixture_lean_entry(&tmp, "4.0.6", "0.17.0");
        let cached = scan_cached(&tmp, "ruby");
        assert_eq!(cached.len(), 2, "full and lean are two rows");
        assert_eq!(
            cached
                .iter()
                .filter(|c| c.profile == RuntimeProfile::Full)
                .count(),
            1
        );
        assert_eq!(
            cached
                .iter()
                .filter(|c| c.profile == RuntimeProfile::Lean)
                .count(),
            1
        );
        let lean = cached
            .iter()
            .find(|c| c.profile == RuntimeProfile::Lean)
            .unwrap();
        assert!(lean.has_env_image());
        assert_eq!(
            lean.dir,
            tmp.join("runtimes")
                .join(RuntimeProfile::Lean.entry_dir_name("ruby", "4.0.6", "0.17.0", platform))
        );
        // Both rows carry the same identity triple.
        assert_eq!(
            (lean.lang_version.as_str(), lean.tebako_version.as_str()),
            ("4.0.6", "0.17.0")
        );
        // The unprofiled pick is the FULL row (a full-pinned manifest
        // never resolves the lean one)…
        let c = versions::from_validated(&crate::Constraint::new("~> 4.0.6").unwrap());
        let full_pick = resolve_spawned(&tmp, "ruby", None, &c).unwrap();
        assert_eq!(full_pick.profile, RuntimeProfile::Full);
        assert_eq!(
            full_pick.dir,
            tmp.join("runtimes")
                .join(RuntimeProfile::Full.entry_dir_name("ruby", "4.0.6", "0.17.0", platform))
        );
        // …and a lean pick resolves ONLY a lean row.
        let lean_pick =
            resolve_spawned_profiled(&tmp, "ruby", None, &c, RuntimeProfile::Lean).unwrap();
        assert_eq!(lean_pick.profile, RuntimeProfile::Lean);
        // A lean pick with no lean row present is None — never the full row.
        let only_full = tmp.join("only-full");
        fixture_entry_engine(&only_full, "ruby", "4.0.7", "0.17.0", true, None);
        let c7 = versions::from_validated(&crate::Constraint::new("~> 4.0.7").unwrap());
        assert!(
            resolve_spawned_profiled(&only_full, "ruby", None, &c7, RuntimeProfile::Lean).is_none()
        );
        assert!(resolve_spawned(&only_full, "ruby", None, &c7).is_some());
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::remove_dir_all(&only_full);
    }

    /// The lean row's store entry: the same exe asset, the lean image
    /// pair, in the `-lean` entry directory (spec 05 §3).
    fn fixture_lean_entry(home: &Path, lv: &str, ver: &str) {
        let platform = platform_string();
        let dir = home
            .join("runtimes")
            .join(RuntimeProfile::Lean.entry_dir_name("ruby", lv, ver, platform));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(entry_exe_name(lv, ver, platform)), b"exe").unwrap();
        let image = synthesized_image_base(lv, ver, platform, RuntimeProfile::Lean);
        std::fs::write(dir.join(&image), b"lean image").unwrap();
        std::fs::write(dir.join(format!("{image}.sha256")), b"x").unwrap();
    }

    /// A fixture store entry: exe + optional image pair + optional
    /// release-index mirror carrying the given per-entry keys.
    fn fixture_entry(
        home: &Path,
        lv: &str,
        ver: &str,
        with_image: bool,
        index_entry: Option<String>,
    ) {
        fixture_entry_engine(home, "java", lv, ver, with_image, index_entry)
    }

    fn fixture_entry_engine(
        home: &Path,
        engine: &str,
        lv: &str,
        ver: &str,
        with_image: bool,
        index_entry: Option<String>,
    ) {
        let platform = platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("{engine}-{lv}-{ver}-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = entry_exe_name(lv, ver, platform);
        std::fs::write(dir.join(&exe), b"exe").unwrap();
        if with_image {
            let image = synthesized_image_base(lv, ver, platform, RuntimeProfile::Full);
            std::fs::write(dir.join(&image), b"image").unwrap();
            std::fs::write(dir.join(format!("{image}.sha256")), b"x").unwrap();
        }
        if let Some(entry) = index_entry {
            std::fs::write(dir.join("manifest.json"), format!("[{entry}]")).unwrap();
        }
    }

    #[test]
    fn the_platform_scan_sees_a_wasi_wasm32_entry_apart_from_the_host() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-wasi-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let dir = tmp.join("runtimes").join("ruby-3.4.2-2.8.112-wasi-wasm32");
        std::fs::create_dir_all(&dir).unwrap();
        let module = entry_exe_name("3.4.2", "2.8.112", "wasi-wasm32");
        std::fs::write(dir.join(&module), b"wasm").unwrap();
        let image = synthesized_image_base("3.4.2", "2.8.112", "wasi-wasm32", RuntimeProfile::Full);
        std::fs::write(dir.join(&image), b"image").unwrap();
        std::fs::write(dir.join(format!("{image}.sha256")), b"x").unwrap();
        let cached = scan_cached_for_platform(&tmp, "ruby", "wasi-wasm32");
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].exe, dir.join(&module));
        assert_eq!(cached[0].image, Some(dir.join(&image)));
        // The host platform's scan never sees the portable entry.
        assert!(scan_cached(&tmp, "ruby").is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_scan_flows_implementation_and_abi_from_the_cached_index() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-scan-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let exe = entry_exe_name("21.0.12", "0.3.0", platform);
        fixture_entry(
            &tmp,
            "21.0.12",
            "0.3.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"abi\": \"x\", \"implementation\": \"temurin\"}}"
            )),
        );
        // An entry predating the keys: both read as None (the compat
        // window — eligible, never a match failure).
        fixture_entry(&tmp, "21.0.11", "0.3.0", true, None);
        let cached = scan_cached(&tmp, "java");
        assert_eq!(cached.len(), 2);
        let new = cached.iter().find(|c| c.lang_version == "21.0.12").unwrap();
        assert_eq!(new.implementation.as_deref(), Some("temurin"));
        assert_eq!(new.abi.as_deref(), Some("x"));
        let old = cached.iter().find(|c| c.lang_version == "21.0.11").unwrap();
        assert_eq!(old.implementation, None);
        assert_eq!(old.abi, None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_scan_flows_declared_capabilities_and_keeps_legacy_entries_none() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-caps-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let declared_exe = entry_exe_name("4.1.0", "0.17.0", platform);
        fixture_entry_engine(
            &tmp,
            "ruby",
            "4.1.0",
            "0.17.0",
            true,
            Some(format!(
                "{{\"filename\": \"{declared_exe}\", \"capabilities\": [\"zjit\", \"parjit\"]}}"
            )),
        );
        // Legacy entry: the index carries no `capabilities` field.
        let legacy_exe = entry_exe_name("3.3.14", "0.17.0", platform);
        fixture_entry_engine(
            &tmp,
            "ruby",
            "3.3.14",
            "0.17.0",
            true,
            Some(format!("{{\"filename\": \"{legacy_exe}\"}}")),
        );
        let cached = scan_cached(&tmp, "ruby");
        let declared = cached.iter().find(|c| c.lang_version == "4.1.0").unwrap();
        let caps = declared.capabilities.as_ref().expect("declared");
        assert_eq!(caps.names(), vec!["zjit"]);
        assert_eq!(caps.unknown(), &["parjit".to_string()]);
        assert_eq!(caps.diagnostics().len(), 1);
        let legacy = cached.iter().find(|c| c.lang_version == "3.3.14").unwrap();
        assert_eq!(legacy.capabilities, None);
        // The direct reader agrees and a torn field declares nothing.
        let dir = declared.dir.clone();
        let direct = entry_capabilities(&dir, &declared_exe).expect("direct read");
        assert!(direct.has(crate::capability::Capability::Zjit));
        std::fs::write(
            dir.join("manifest.json"),
            format!("[{{\"filename\": \"{declared_exe}\", \"capabilities\": \"zjit\"}}]"),
        )
        .unwrap();
        let torn = entry_capabilities(&dir, &declared_exe).expect("present field");
        assert!(torn.declared().is_empty());
        assert_eq!(torn.diagnostics().len(), 1);
        assert!(entry_capabilities(&dir, "never-released").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_spawned_requires_the_image_and_honors_the_axes() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-resolve-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        // temurin 21.0.12 with image; pre-key 21.0.11 with image;
        // temurin 22 WITHOUT the image pair (never serves a spawn).
        fixture_entry(
            &tmp,
            "21.0.12",
            "0.3.0",
            true,
            Some(format!(
                "{{\"filename\": \"{}\", \"implementation\": \"temurin\"}}",
                entry_exe_name("21.0.12", "0.3.0", platform)
            )),
        );
        fixture_entry(&tmp, "21.0.11", "0.3.0", true, None);
        fixture_entry(
            &tmp,
            "22",
            "0.3.0",
            false,
            Some(format!(
                "{{\"filename\": \"{}\", \"implementation\": \"temurin\"}}",
                entry_exe_name("22", "0.3.0", platform)
            )),
        );
        let ge21 = crate::Constraint::new(">= 21").unwrap();
        let c = versions::from_validated(&ge21);
        // Newest compatible WITH an image: 21.0.12 (22 lacks the image).
        let pick = resolve_spawned(&tmp, "java", None, &c).unwrap();
        assert_eq!(pick.lang_version, "21.0.12");
        // The implementation axis narrows; a named one matching wins.
        let pick = resolve_spawned(&tmp, "java", Some("temurin"), &c).unwrap();
        assert_eq!(pick.lang_version, "21.0.12");
        // A named implementation nobody declares: the pre-key entry is
        // the compat window and wins as the only eligible candidate.
        let pick = resolve_spawned(&tmp, "java", Some("zulu"), &c).unwrap();
        assert_eq!(pick.lang_version, "21.0.11");
        // An unknown engine is no answer.
        assert!(resolve_spawned(&tmp, "python", None, &c).is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -------------------------------------------------------------
    // the LAZY_SEEDING state (spec 39 §4) and the index blksum pin
    // -------------------------------------------------------------

    #[test]
    fn entry_blksum_reads_the_additive_row_field_by_name() {
        let entry = tebako_json::parse(
            "{\"filename\": \"exe\", \"image\": {\"filename\": \"img.tfs\", \"sha256\": \"aa\", \"blksum\": {\"filename\": \"img.tfs.blksum.json\", \"sha256\": \"bb\"}}}",
        )
        .unwrap();
        let pin = entry_blksum(&entry).unwrap().unwrap();
        assert_eq!(pin.filename, "img.tfs.blksum.json");
        assert_eq!(pin.sha256, "bb");
        // No image facet, or an image facet predating the key: None.
        let no_image = tebako_json::parse("{\"filename\": \"exe\"}").unwrap();
        assert_eq!(entry_blksum(&no_image).unwrap(), None);
        let pre_key = tebako_json::parse(
            "{\"filename\": \"exe\", \"image\": {\"filename\": \"img.tfs\", \"sha256\": \"aa\"}}",
        )
        .unwrap();
        assert_eq!(entry_blksum(&pre_key).unwrap(), None);
        // A torn block is the named error (the entry_signature rule —
        // never a guess).
        for torn in [
            "{\"image\": {\"blksum\": \"yes\"}}",
            "{\"image\": {\"blksum\": {\"filename\": \"f\"}}}",
            "{\"image\": {\"blksum\": {\"sha256\": \"s\"}}}",
            "{\"image\": {\"blksum\": {\"filename\": \"\", \"sha256\": \"s\"}}}",
        ] {
            let entry = tebako_json::parse(torn).unwrap();
            let err = entry_blksum(&entry).unwrap_err();
            assert!(err.contains("image.blksum"), "{torn} -> {err}");
        }
    }

    #[test]
    fn entry_precompiled_reads_the_additive_row_field_by_name() {
        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let entry = tebako_json::parse(&format!(
            "{{\"filename\": \"exe\", \"precompiled\": {{\"reproducible\": true, \"source_date_epoch\": 7, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"/lib/tebako/precompiled/app.jsa\", \"sha256\": \"{sha}\", \"flag\": \"-XX:SharedArchiveFile=\"}}]}}}}"
        ))
        .unwrap();
        let p = entry_precompiled(&entry).unwrap().expect("declared");
        assert_eq!(p.kinds(), vec!["java-cds"]);
        assert_eq!(p.source_date_epoch, Some(7));
        assert_eq!(p.assets()[0].sha256, sha);
        // An entry predating the key: None (not precompiled).
        let absence = tebako_json::parse("{\"filename\": \"exe\"}").unwrap();
        assert_eq!(entry_precompiled(&absence).unwrap(), None);
        // A torn block is the named error (the entry_signature rule).
        for torn in [
            "{\"precompiled\": \"yes\"}",
            "{\"precompiled\": {\"reproducible\": false, \"assets\": []}}",
            "{\"precompiled\": {\"reproducible\": true, \"assets\": []}}",
            "{\"precompiled\": {\"reproducible\": true, \"assets\": [{\"kind\": \"java-cds\", \"path\": \"rel\", \"sha256\": \"aa\"}]}}",
        ] {
            let entry = tebako_json::parse(torn).unwrap();
            let err = entry_precompiled(&entry).unwrap_err();
            assert!(err.contains("precompiled"), "{torn} -> {err}");
        }
        // The cached-entry reader flows the same grammar off manifest.json.
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-precompiled-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let exe = entry_exe_name("4.0.6", "0.17.0", platform_string());
        fixture_entry_engine(
            &tmp,
            "ruby",
            "4.0.6",
            "0.17.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"kind\": \"ruby-index\", \"path\": \"/lib/tebako/precompiled/index.bin\", \"sha256\": \"{sha}\"}}]}}}}"
            )),
        );
        let dir = tmp.join(format!("runtimes/ruby-4.0.6-0.17.0-{}", platform_string()));
        let cached = entry_precompiled_in_dir(&dir, &exe)
            .expect("cached read")
            .expect("declared");
        assert_eq!(cached.kinds(), vec!["ruby-index"]);
        // Another exe name in the same mirror: no entry → None.
        assert_eq!(
            entry_precompiled_in_dir(&dir, "never-released").unwrap(),
            None
        );
        // No cached mirror at all: None (additive tolerance).
        assert_eq!(
            entry_precompiled_in_dir(&tmp.join("absent"), &exe).unwrap(),
            None
        );
        // A torn cached block is refused by name.
        let torn = format!(
            "[{{\"filename\": \"{exe}\", \"precompiled\": {{\"reproducible\": false, \"assets\": []}}}}]"
        );
        std::fs::write(dir.join("manifest.json"), torn).unwrap();
        let err = entry_precompiled_in_dir(&dir, &exe).unwrap_err();
        assert!(err.contains("reproducible: false"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A LAZY_SEEDING fixture entry: exe + descriptor + `groups`
    /// seeded block files, no image.
    fn fixture_lazy_entry(home: &Path, lv: &str, ver: &str, groups: u64) {
        let platform = platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("java-{lv}-{ver}-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(entry_exe_name(lv, ver, platform)), b"exe").unwrap();
        let image = synthesized_image_base(lv, ver, platform, RuntimeProfile::Full);
        let seed = crate::lazy::LazySeed {
            source: "https://example.test/img.tfs".to_string(),
            sha256: "a".repeat(64),
            blksum_sha256: "b".repeat(64),
            size_bytes: 4 * crate::lazy::LAZY_GROUP_SIZE,
            group_count: 4,
            startup: Vec::new(),
        };
        crate::lazy::write_descriptor(&dir, &image, &seed).unwrap();
        let blocks = crate::lazy::blocks_dir(&dir, &image);
        std::fs::create_dir_all(&blocks).unwrap();
        for index in 0..groups {
            std::fs::write(
                blocks.join(crate::lazy::block_name(index)),
                vec![0u8; crate::lazy::LAZY_GROUP_SIZE as usize],
            )
            .unwrap();
        }
    }

    #[test]
    fn a_lazy_seeding_entry_scans_as_installed_with_its_state() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-lazy-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        fixture_lazy_entry(&tmp, "21.0.12", "0.3.0", 2);
        // A sealed entry beside it for the contrast.
        fixture_entry(&tmp, "21.0.11", "0.3.0", true, None);
        let cached = scan_cached(&tmp, "java");
        assert_eq!(cached.len(), 2);
        let lazy = cached.iter().find(|c| c.lang_version == "21.0.12").unwrap();
        assert_eq!(lazy.image, None);
        let seeding = lazy.lazy.as_ref().unwrap();
        assert_eq!(seeding.present, 2);
        assert_eq!(seeding.seed.group_count, 4);
        // Installed for resolution: the spawn pick's eligibility test
        // sees the env image; the handoff path names the absent image
        // (the driver state-detects against the descriptor).
        assert!(lazy.has_env_image());
        let platform = platform_string();
        assert_eq!(
            lazy.image_handoff_path().unwrap(),
            lazy.dir.join(synthesized_image_base(
                "21.0.12",
                "0.3.0",
                platform,
                RuntimeProfile::Full
            ))
        );
        let sealed = cached.iter().find(|c| c.lang_version == "21.0.11").unwrap();
        assert_eq!(sealed.lazy, None);
        assert!(sealed.has_env_image());
        assert_eq!(sealed.image_handoff_path(), sealed.image.clone());
        // The spawn pick takes the LAZY_SEEDING newest.
        let ge21 = crate::Constraint::new(">= 21").unwrap();
        let c = versions::from_validated(&ge21);
        let pick = resolve_spawned(&tmp, "java", None, &c).unwrap();
        assert_eq!(pick.lang_version, "21.0.12");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_torn_descriptor_scans_as_no_lazy_state() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-torn-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        fixture_lazy_entry(&tmp, "21.0.12", "0.3.0", 0);
        let platform = platform_string();
        let dir = tmp
            .join("runtimes")
            .join(format!("java-21.0.12-0.3.0-{platform}"));
        let image = synthesized_image_base("21.0.12", "0.3.0", platform, RuntimeProfile::Full);
        std::fs::write(crate::lazy::descriptor_path(&dir, &image), "{{").unwrap();
        let cached = scan_cached(&tmp, "java");
        assert_eq!(cached.len(), 1);
        // The scan never guesses and never heals: the entry reads
        // embedded-era (no image, no lazy state) and is invisible to an
        // image-requiring pick.
        assert_eq!(cached[0].lazy, None);
        assert!(!cached[0].has_env_image());
        assert_eq!(cached[0].image_handoff_path(), None);
        let ge21 = crate::Constraint::new(">= 21").unwrap();
        let c = versions::from_validated(&ge21);
        assert!(resolve_spawned(&tmp, "java", None, &c).is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// spec 28 §8 fixtures: a truffleruby shard (the implementation +
    /// language_version + abi keys) and a pre-field mri shard (no keys —
    /// the compat window), plus an imageless newest shard that never
    /// serves a spawn.
    fn spec28_shards(home: &Path) {
        let platform = platform_string();
        fixture_entry_engine(
            home,
            "ruby",
            "34.0.1",
            "0.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{}\", \"implementation\": \"truffleruby\", \"language_version\": \"3.4\", \"abi\": \"arm64-darwin-23\"}}",
                entry_exe_name("34.0.1", "0.4.0", platform)
            )),
        );
        fixture_entry_engine(home, "ruby", "3.4.2", "0.4.0", true, None);
        fixture_entry_engine(
            home,
            "ruby",
            "35.0.0",
            "0.4.0",
            false,
            Some(format!(
                "{{\"filename\": \"{}\", \"implementation\": \"truffleruby\", \"language_version\": \"3.5\"}}",
                entry_exe_name("35.0.0", "0.4.0", platform)
            )),
        );
    }

    fn req28(
        implementation: Option<&str>,
        constraint: &str,
    ) -> crate::manifest::RuntimeRequirement {
        crate::manifest::RuntimeRequirement {
            engine: "ruby".to_string(),
            constraint: crate::Constraint::new(constraint).unwrap(),
            implementation: implementation.map(str::to_string),
            abi: None,
        }
    }

    #[test]
    fn entry_matches_reads_the_language_version_line() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-entry-matches-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        spec28_shards(&tmp);
        let cached = scan_cached(&tmp, "ruby");
        let truffle = cached.iter().find(|c| c.lang_version == "34.0.1").unwrap();
        assert_eq!(truffle.implementation.as_deref(), Some("truffleruby"));
        assert_eq!(truffle.language_version.as_deref(), Some("3.4"));
        let mri = cached.iter().find(|c| c.lang_version == "3.4.2").unwrap();
        assert_eq!(mri.language_version, None);

        // A language-level entry matches the shard's language_version —
        // truffleruby 34.0.1 speaks ruby 3.4…
        let language = req28(None, ">= 3.3, < 5.0");
        assert!(entry_matches(truffle, &language));
        assert!(entry_matches(mri, &language));
        // …and never the shard's OWN version when language_version
        // exists: 34.0.1 is not "< 5.0", yet the entry matched above;
        // ">= 34" reads the language line and fails.
        assert!(!entry_matches(truffle, &req28(None, ">= 34")));
        // On a pre-field shard the fallback IS the own version (for mri
        // the two lines are one).
        assert!(entry_matches(mri, &req28(None, "~> 3.4")));

        // An implementation-narrowed entry matches the OWN version line…
        assert!(entry_matches(
            truffle,
            &req28(Some("truffleruby"), "~> 34.0")
        ));
        // …never the language line…
        assert!(!entry_matches(
            truffle,
            &req28(Some("truffleruby"), ">= 3.3, < 5.0")
        ));
        // …and filters the implementation axis (mri declares none — the
        // compat window keeps it eligible on its own line, but "~> 34.0"
        // is not 3.4.2; a named implementation on a DECLARING shard must
        // agree).
        assert!(!entry_matches(mri, &req28(Some("truffleruby"), "~> 34.0")));
        assert!(!entry_matches(
            truffle,
            &req28(Some("jruby"), ">= 3.3, < 5.0")
        ));
        // The compat window: a named implementation nobody declares stays
        // eligible on a pre-key shard (implementation_matches's rule).
        assert!(entry_matches(mri, &req28(Some("jruby"), "~> 3.4")));

        // The abi axis re-asserts: only the shard carrying the payload's
        // platform string matches (both sides Some); a pre-field shard
        // (abi: None) stays eligible.
        let native = |abi: &str| crate::manifest::RuntimeRequirement {
            abi: Some(abi.to_string()),
            ..req28(Some("truffleruby"), "~> 34.0")
        };
        assert!(entry_matches(truffle, &native("arm64-darwin-23")));
        assert!(!entry_matches(truffle, &native("x86_64-linux-gnu")));
        // A pre-key shard stays eligible through the abi axis too: the
        // same axes on mri's OWN line ("~> 3.4" reads 3.4.2 — the
        // implementation-named compat window plus abi: None both stay
        // eligible) match mri and never the truffleruby shard, whose
        // own line is 34.0.1.
        let native_mri = |abi: &str| crate::manifest::RuntimeRequirement {
            abi: Some(abi.to_string()),
            ..req28(Some("truffleruby"), "~> 3.4")
        };
        assert!(entry_matches(mri, &native_mri("arm64-darwin-23")));
        assert!(!entry_matches(truffle, &native_mri("arm64-darwin-23")));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn resolve_spawned_any_picks_the_newest_match_across_the_any_of_entries() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-spawned-any-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        spec28_shards(&tmp);
        // any_of: the language level OR truffleruby's own line — both
        // imaged shards admit (truffleruby via either entry, mri via the
        // language entry); newest by (language version, tebako version)
        // wins, and the imageless 35.0.0 never serves a spawn.
        let list = crate::manifest::RuntimeRequirements::many(vec![
            req28(None, ">= 3.3, < 5.0"),
            req28(Some("truffleruby"), "~> 34.0"),
        ]);
        let pick = resolve_spawned_any(&tmp, &list).unwrap();
        assert_eq!(pick.lang_version, "34.0.1");
        // A requirement no entry satisfies is no answer (never a guess).
        let none = crate::manifest::RuntimeRequirements::many(vec![
            req28(None, ">= 5.0"),
            req28(Some("jruby"), "~> 9.5"),
        ]);
        assert!(resolve_spawned_any(&tmp, &none).is_none());
        // The single-entry form diverges from resolve_spawned exactly
        // where spec 28 §8 says it must: the language-level entry reads
        // the shard's language_version line, so "3.4" on truffleruby
        // 34.0.1 matches "~> 3.4" and the newest MATCH is the
        // truffleruby shard — while resolve_spawned reads the own line
        // only and stays on mri 3.4.2.
        let single = crate::manifest::RuntimeRequirements::one(req28(None, "~> 3.4"));
        let pick = resolve_spawned_any(&tmp, &single).unwrap();
        assert_eq!(pick.lang_version, "34.0.1");
        let c = versions::from_validated(&crate::Constraint::new("~> 3.4").unwrap());
        let own_line = resolve_spawned(&tmp, "ruby", None, &c).unwrap();
        assert_eq!(own_line.lang_version, "3.4.2");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn newest_compatible_ties_break_on_the_tebako_version() {
        let mk = |lv: &str, ver: &str| CachedRuntime {
            engine: "ruby".to_string(),
            lang_version: lv.to_string(),
            tebako_version: ver.to_string(),
            dir: PathBuf::new(),
            exe: PathBuf::new(),
            image: None,
            lazy: None,
            abi: None,
            implementation: None,
            language_version: None,
            capabilities: None,
            profile: RuntimeProfile::Full,
        };
        let cached = vec![
            mk("3.3.12", "0.16.5"),
            mk("3.3.12", "0.16.6"),
            mk("3.2.9", "9.9.9"),
        ];
        let validated = crate::Constraint::new("~> 3.3.0").unwrap();
        let c = versions::from_validated(&validated);
        let pick = newest_compatible(&cached, &c).unwrap();
        assert_eq!(pick.tebako_version, "0.16.6");
        assert!(versions::compare(pick.lang_version.as_str(), "3.3.11") == Ordering::Greater);
    }

    #[test]
    fn spawn_lock_round_trips_and_rejects_torn_values() {
        let wire = format!(
            "{};{}",
            spawn_lock_entry("java", "21.0.12", "0.3.0"),
            spawn_lock_entry("ruby", "3.3.12", "0.16.17")
        );
        assert_eq!(wire, "java=21.0.12:0.3.0;ruby=3.3.12:0.16.17");
        let entries = parse_spawn_lock(&wire).unwrap();
        assert_eq!(
            entries,
            vec![
                SpawnLockEntry {
                    engine: "java".to_string(),
                    lang_version: "21.0.12".to_string(),
                    tebako_version: "0.3.0".to_string(),
                    payload: None,
                },
                SpawnLockEntry {
                    engine: "ruby".to_string(),
                    lang_version: "3.3.12".to_string(),
                    tebako_version: "0.16.17".to_string(),
                    payload: None,
                },
            ]
        );
        // Empty is no lock; blank segments tolerate trailing ';'.
        assert_eq!(parse_spawn_lock("").unwrap(), vec![]);
        assert_eq!(parse_spawn_lock("java=21:0.3.0;").unwrap().len(), 1);
        // Torn values fail the whole parse — never a guessed half-lock.
        assert!(parse_spawn_lock("java-21").is_err());
        assert!(parse_spawn_lock("java=21").is_err());
        assert!(parse_spawn_lock("=21:0.3.0").is_err());
        assert!(parse_spawn_lock("java=:0.3.0").is_err());
    }

    #[test]
    fn spawn_lock_payload_rows_round_trip_and_reject_torn_values() {
        // spec 32 §5: the payload row nests the provider's resolved
        // runtime pair; the `@`-in-subject form is the MECE
        // discriminator against the runtime row's bare-engine subject.
        let wire = format!(
            "{};{}",
            spawn_lock_entry("java", "21.0.12", "0.3.0"),
            spawn_lock_payload_entry("xml2rfc", "3.34.0", "python", "3.13.15", "2.1.10")
        );
        assert_eq!(
            wire,
            "java=21.0.12:0.3.0;xml2rfc@3.34.0=python=3.13.15:2.1.10"
        );
        let entries = parse_spawn_lock(&wire).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].payload, None);
        assert_eq!(
            entries[1].payload,
            Some(("xml2rfc".to_string(), "3.34.0".to_string()))
        );
        assert_eq!(entries[1].engine, "python");
        assert_eq!(entries[1].lang_version, "3.13.15");
        assert_eq!(entries[1].tebako_version, "2.1.10");
        // Torn payload rows fail the whole parse — never a guessed half-lock.
        assert!(parse_spawn_lock("xml2rfc@3.34.0=3.13.15:2.1.10").is_err());
        assert!(parse_spawn_lock("xml2rfc@=python=3.13.15:2.1.10").is_err());
        assert!(parse_spawn_lock("@3.34.0=python=3.13.15:2.1.10").is_err());
        assert!(parse_spawn_lock("xml2rfc@3.34.0=python=:2.1.10").is_err());
    }

    #[test]
    fn resolve_locked_pins_the_exact_pair() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-runtime-store-locked-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        fixture_entry(
            &tmp,
            "21.0.12",
            "0.3.0",
            true,
            Some(format!(
                "{{\"filename\": \"{}\", \"implementation\": \"temurin\"}}",
                entry_exe_name("21.0.12", "0.3.0", platform)
            )),
        );
        fixture_entry(&tmp, "21.0.11", "0.3.0", true, None);
        // The exact pin wins over the newer compatible entry's pull.
        let pick = resolve_locked(&tmp, "java", None, "21.0.11", "0.3.0").unwrap();
        assert_eq!(pick.lang_version, "21.0.11");
        // A vanished lock entry is no answer (the caller's named error).
        assert!(resolve_locked(&tmp, "java", None, "21.0.10", "0.3.0").is_none());
        // The implementation axis still applies to the pinned entry.
        assert!(resolve_locked(&tmp, "java", Some("temurin"), "21.0.12", "0.3.0").is_some());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn tebako_home_prefers_the_env_var_then_the_platform_default() {
        let home = tebako_home(|k| (k == "TEBAKO_HOME").then(|| "/x/tebako".to_string())).unwrap();
        assert_eq!(home, PathBuf::from("/x/tebako"));
        // An empty override is no override.
        let home = tebako_home(|k| match k {
            "TEBAKO_HOME" => Some(String::new()),
            #[cfg(not(windows))]
            "HOME" => Some("/u".to_string()),
            #[cfg(windows)]
            "LOCALAPPDATA" => Some("C:/App/Local".to_string()),
            _ => None,
        })
        .unwrap();
        #[cfg(not(windows))]
        assert_eq!(home, PathBuf::from("/u/.tebako"));
        #[cfg(windows)]
        assert_eq!(home, PathBuf::from("C:/App/Local\\tebako"));
        // Nothing resolveable is a named error, never a guess.
        assert!(tebako_home(|_| None).is_err());
    }

    /// The bundle probe's scratch tree; returns the root (callers
    /// remove). Manual tempdir + cleanup, this module's house style.
    fn bundle_tree(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tpkg-bundle-home-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn bundle_sibling_home_recognizes_the_three_seats() {
        let root = bundle_tree("seats");
        // Seat 1: <root>/bin/<tool> beside a grammar-carrying home/.
        let home = root.join("bundle").join("home");
        std::fs::create_dir_all(home.join("shims")).unwrap();
        let exe = root.join("bundle").join("bin").join("tebako-shim");
        assert_eq!(bundle_sibling_home(&exe).as_deref(), Some(home.as_path()));
        // Seat 2: <home>/shims/<tool>.exe (the windows shim copy).
        let exe = home.join("shims").join("hello-ruby.exe");
        assert_eq!(bundle_sibling_home(&exe).as_deref(), Some(home.as_path()));
        // Seat 3: <home>/runtimes/<entry>/<exe> — the driver's seat.
        let exe = home
            .join("runtimes")
            .join("ruby-4.0.6-0.16.6-aarch64-macos")
            .join("tebako-runtime-0.16.6-4.0.6-aarch64-macos");
        assert_eq!(bundle_sibling_home(&exe).as_deref(), Some(home.as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundle_sibling_home_never_fires_without_the_grammar() {
        let root = bundle_tree("no-grammar");
        // A sibling "home" that carries no store grammar is not one.
        std::fs::create_dir_all(root.join("bundle").join("home")).unwrap();
        let exe = root.join("bundle").join("bin").join("tebako");
        assert_eq!(bundle_sibling_home(&exe), None);
        // Nothing anywhere.
        let exe = root.join("elsewhere").join("bin").join("tebako");
        assert_eq!(bundle_sibling_home(&exe), None);
        // A config.yaml alone is grammar (the minimal seeded home).
        let home = root.join("seeded").join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.yaml"), "defaults: {}\n").unwrap();
        let exe = root.join("seeded").join("bin").join("tebako");
        assert_eq!(bundle_sibling_home(&exe).as_deref(), Some(home.as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tebako_home_with_orders_env_then_bundle_then_default() {
        let root = bundle_tree("order");
        let bundle_home = root.join("bundle").join("home");
        std::fs::create_dir_all(bundle_home.join("payloads")).unwrap();
        let exe = root.join("bundle").join("bin").join("tebako");
        // The env wins over a bundle seat.
        let (home, source) = tebako_home_with(
            |k| (k == "TEBAKO_HOME").then(|| "/x/env".to_string()),
            Some(&exe),
        )
        .unwrap();
        assert_eq!(home, PathBuf::from("/x/env"));
        assert_eq!(source, HomeSource::Env);
        // The bundle seat beats the platform default.
        let (home, source) = tebako_home_with(
            |k| match k {
                #[cfg(not(windows))]
                "HOME" => Some("/u".to_string()),
                #[cfg(windows)]
                "LOCALAPPDATA" => Some("C:/App/Local".to_string()),
                _ => None,
            },
            Some(&exe),
        )
        .unwrap();
        assert_eq!(home, bundle_home);
        assert_eq!(source, HomeSource::BundleSibling);
        // No bundle seat: the default answers, reported as such.
        let (home, source) = tebako_home_with(
            |k| match k {
                #[cfg(not(windows))]
                "HOME" => Some("/u".to_string()),
                #[cfg(windows)]
                "LOCALAPPDATA" => Some("C:/App/Local".to_string()),
                _ => None,
            },
            Some(&root.join("elsewhere").join("bin").join("tebako")),
        )
        .unwrap();
        #[cfg(not(windows))]
        assert_eq!(home, PathBuf::from("/u/.tebako"));
        #[cfg(windows)]
        assert_eq!(home, PathBuf::from("C:/App/Local\\tebako"));
        assert_eq!(source, HomeSource::Default);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn entry_contract_version_reads_the_numeric_and_string_spellings() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-contract-version-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let exe = entry_exe_name("25.0.4.1", "2.4.1", platform);
        // the factory index's spelling: a JSON NUMBER
        fixture_entry(
            &tmp,
            "25.0.4.1",
            "2.4.1",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"contract_version\": 2}}"
            )),
        );
        let dir = tmp
            .join("runtimes")
            .join(format!("java-25.0.4.1-2.4.1-{platform}"));
        assert_eq!(entry_contract_version(&dir, &exe).as_deref(), Some("2"));
        // the string spelling reads too
        fixture_entry(
            &tmp,
            "21.0.12",
            "0.3.0",
            true,
            Some(format!(
                "{{\"filename\": \"{}\", \"contract_version\": \"1\"}}",
                entry_exe_name("21.0.12", "0.3.0", platform)
            )),
        );
        let dir2 = tmp
            .join("runtimes")
            .join(format!("java-21.0.12-0.3.0-{platform}"));
        let exe2 = entry_exe_name("21.0.12", "0.3.0", platform);
        assert_eq!(entry_contract_version(&dir2, &exe2).as_deref(), Some("1"));
        // absent key, absent entry, absent mirror: the pre-era None
        let exe3 = entry_exe_name("21.0.11", "0.3.0", platform);
        fixture_entry(&tmp, "21.0.11", "0.3.0", true, None);
        let dir3 = tmp
            .join("runtimes")
            .join(format!("java-21.0.11-0.3.0-{platform}"));
        assert_eq!(entry_contract_version(&dir3, &exe3), None);
        assert_eq!(entry_contract_version(&dir3, "never-released"), None);
        assert_eq!(entry_contract_version(&tmp.join("runtimes"), &exe3), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    // -----------------------------------------------------------------
    // spec 13 §2a: the per-artifact signature block
    // -----------------------------------------------------------------

    #[test]
    fn entry_signature_reads_the_entry_and_facet_blocks() {
        let parsed = tebako_json::parse(
            r#"[{"filename": "exe",
                 "signature": {"keyid": "efc3c250f7862a48", "asc": "exe.asc"},
                 "image": {"filename": "img.tfs",
                            "signature": {"keyid": "efc3c250f7862a48", "asc": "img.tfs.asc"}},
                 "dll": {"filename": "d.dll"}}]"#,
        )
        .unwrap();
        let tebako_json::Value::Array(entries) = &parsed else {
            panic!("an array parses");
        };
        let entry = &entries[0];
        let exe_sig = entry_signature(entry, None).unwrap().expect("declared");
        assert_eq!(exe_sig.keyid, "efc3c250f7862a48");
        assert_eq!(exe_sig.asc, "exe.asc");
        let img_sig = entry_signature(entry, Some("image"))
            .unwrap()
            .expect("declared");
        assert_eq!(img_sig.asc, "img.tfs.asc");
        // Absent key (entry-level on a facet, whole entry without it):
        // the pre-signing keep-forever line — Ok(None), never an error.
        assert_eq!(entry_signature(entry, Some("dll")).unwrap(), None);
        let bare = tebako_json::parse(r#"[{"filename": "old-exe"}]"#).unwrap();
        let tebako_json::Value::Array(entries) = &bare else {
            panic!("an array parses");
        };
        assert_eq!(entry_signature(&entries[0], None).unwrap(), None);
        assert_eq!(entry_signature(&entries[0], Some("image")).unwrap(), None);
    }

    #[test]
    fn entry_signature_torn_blocks_are_named_errors() {
        let parsed = tebako_json::parse(
            r#"[{"filename": "exe", "signature": "garbage"},
                 {"filename": "exe2", "signature": {"keyid": "efc3c250f7862a48"}},
                 {"filename": "exe3", "image": {"signature": {"keyid": "", "asc": "x.asc"}}}]"#,
        )
        .unwrap();
        let tebako_json::Value::Array(entries) = &parsed else {
            panic!("an array parses");
        };
        let err = entry_signature(&entries[0], None).unwrap_err();
        assert!(err.contains("must be a map"), "{err}");
        let err = entry_signature(&entries[1], None).unwrap_err();
        assert!(err.contains("asc"), "{err}");
        let err = entry_signature(&entries[2], Some("image")).unwrap_err();
        assert!(err.contains("image.signature"), "{err}");
        assert!(err.contains("keyid"), "{err}");
    }

    // -----------------------------------------------------------------
    // spec 33 §1: the on_runtime release-index mirror
    // -----------------------------------------------------------------

    #[test]
    fn on_runtime_mirror_parses_the_full_shape() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-on-runtime-mirror-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let exe = entry_exe_name("34.0.1", "2.4.0", platform);
        // the truffleruby shape: the DEPENDING runtime is a ruby engine
        // whose on_runtime edge names the java owner
        fixture_entry_engine(
            &tmp,
            "ruby",
            "34.0.1",
            "2.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"on_runtime\": {{\"engine\": \"java\", \"implementation\": \"graalvm\", \"constraint\": \">= 24\", \"mount\": \"/__runners__/truffleruby\", \"owner_contract\": \">= 2\"}}}}"
            )),
        );
        let mirror = on_runtime_mirror(
            &tmp.join("runtimes")
                .join(format!("ruby-34.0.1-2.4.0-{platform}")),
            &exe,
        )
        .unwrap()
        .expect("the mirror parses");
        assert_eq!(mirror.engine, "java");
        assert_eq!(mirror.implementation.as_deref(), Some("graalvm"));
        assert_eq!(mirror.constraint.as_str(), ">= 24");
        assert_eq!(mirror.mount, "/__runners__/truffleruby");
        assert_eq!(mirror.owner_contract().as_str(), ">= 2");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn on_runtime_mirror_minimal_and_absent() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-on-runtime-min-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let exe = entry_exe_name("9.4.8.0", "2.4.0", platform);
        // minimal: no implementation, no owner_contract — the ">= 2"
        // default applies at negotiation, never written back
        // (the jruby shape: a ruby engine riding a java owner)
        fixture_entry_engine(
            &tmp,
            "ruby",
            "9.4.8.0",
            "2.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"on_runtime\": {{\"engine\": \"java\", \"constraint\": \">= 21\", \"mount\": \"/__runners__/jruby\"}}}}"
            )),
        );
        let dir = tmp
            .join("runtimes")
            .join(format!("ruby-9.4.8.0-2.4.0-{platform}"));
        let mirror = on_runtime_mirror(&dir, &exe)
            .unwrap()
            .expect("minimal parses");
        assert_eq!(mirror.implementation, None);
        assert_eq!(
            mirror.owner_contract().as_str(),
            crate::manifest::OnRuntime::DEFAULT_OWNER_CONTRACT
        );
        // the key absent: no composition (every pre-spec-33 runtime)
        fixture_entry(&tmp, "21.0.12", "0.3.0", true, None);
        let platform2 = platform_string();
        let exe2 = entry_exe_name("21.0.12", "0.3.0", platform2);
        assert!(on_runtime_mirror(
            &tmp.join("runtimes")
                .join(format!("java-21.0.12-0.3.0-{platform2}")),
            &exe2
        )
        .unwrap()
        .is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn on_runtime_mirror_malformed_is_a_named_error() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-on-runtime-bad-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        // the key not a map
        let exe = entry_exe_name("9.4.8.0", "2.4.0", platform);
        fixture_entry(
            &tmp,
            "9.4.8.0",
            "2.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"on_runtime\": \"garbage\"}}"
            )),
        );
        let dir = tmp
            .join("runtimes")
            .join(format!("java-9.4.8.0-2.4.0-{platform}"));
        let err = on_runtime_mirror(&dir, &exe).unwrap_err();
        assert!(err.contains("on_runtime"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp);

        // engine missing
        let tmp2 = std::env::temp_dir().join(format!(
            "tpkg-on-runtime-bad2-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        fixture_entry(
            &tmp2,
            "9.4.8.0",
            "2.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"on_runtime\": {{\"constraint\": \">= 21\", \"mount\": \"/x\"}}}}"
            )),
        );
        let dir2 = tmp2
            .join("runtimes")
            .join(format!("java-9.4.8.0-2.4.0-{platform}"));
        let err = on_runtime_mirror(&dir2, &exe).unwrap_err();
        assert!(err.contains("engine"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp2);

        // a constraint that is not a constraint
        let tmp3 = std::env::temp_dir().join(format!(
            "tpkg-on-runtime-bad3-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        fixture_entry(
            &tmp3,
            "9.4.8.0",
            "2.4.0",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"on_runtime\": {{\"engine\": \"java\", \"constraint\": \"bogus\", \"mount\": \"/x\"}}}}"
            )),
        );
        let dir3 = tmp3
            .join("runtimes")
            .join(format!("java-9.4.8.0-2.4.0-{platform}"));
        let err = on_runtime_mirror(&dir3, &exe).unwrap_err();
        assert!(err.contains("constraint"), "{err}");
        let _ = std::fs::remove_dir_all(&tmp3);
    }

    // -----------------------------------------------------------------
    // the release bundle grammar (spec 36 §3)
    // -----------------------------------------------------------------

    #[test]
    fn entry_bundle_reads_the_complete_block_only() {
        let index = tebako_json::parse(
            r#"[
            {"filename": "exe-a", "bundle": {"filename": "stem.tar.gz",
                "sha256": "cc", "size_bytes": 46012377,
                "signature": {"keyid": "efc3c250f7862a48", "asc": "stem.tar.gz.asc"}}},
            {"filename": "exe-b", "bundle": {"filename": "torn.tar.gz"}},
            {"filename": "exe-c", "bundle": {"filename": "", "sha256": "dd"}},
            {"filename": "exe-d"}
        ]"#,
        )
        .unwrap();
        let tebako_json::Value::Array(entries) = &index else {
            panic!("the fixture is an array");
        };
        let bundle = entry_bundle(&entries[0]).expect("the full block reads");
        assert_eq!(
            bundle,
            EntryBundle {
                filename: "stem.tar.gz".to_string(),
                sha256: "cc".to_string(),
                size_bytes: Some(46_012_377),
            }
        );
        // The block's signature rides the generic facet accessor.
        let sig = entry_signature(&entries[0], Some("bundle"))
            .expect("a well-formed block")
            .expect("the declared signature reads");
        assert_eq!(sig.asc, "stem.tar.gz.asc");
        // Torn blocks (no sha256 / empty filename) and the absent key all
        // read as None — the facet rule, never a guessed half-block.
        assert_eq!(entry_bundle(&entries[1]), None);
        assert_eq!(entry_bundle(&entries[2]), None);
        assert_eq!(entry_bundle(&entries[3]), None);
    }

    #[test]
    fn entry_per_file_assets_reads_the_witness() {
        let index = tebako_json::parse(
            r#"[
            {"filename": "exe-a", "per_file_assets": true,
                "bundle": {"filename": "stem.tar.gz", "sha256": "cc"}},
            {"filename": "exe-b", "per_file_assets": false,
                "bundle": {"filename": "stem.tar.gz", "sha256": "cc"}},
            {"filename": "exe-c", "per_file_assets": "yes",
                "bundle": {"filename": "stem.tar.gz", "sha256": "cc"}},
            {"filename": "exe-d",
                "bundle": {"filename": "stem.tar.gz", "sha256": "cc"}},
            {"filename": "exe-e"}
        ]"#,
        )
        .unwrap();
        let tebako_json::Value::Array(entries) = &index else {
            panic!("the fixture is an array");
        };
        // The co-publish witness arms the lazy gate only as the
        // document-top-level bool `true` (spec 36 §3, MINOR 2).
        assert!(entry_per_file_assets(&entries[0]));
        // Explicit false and the absent key both read false (the additive
        // rule); a present-but-torn (non-bool) value reads false too —
        // the facet rule: a torn witness never arms the gate.
        assert!(!entry_per_file_assets(&entries[1]));
        assert!(!entry_per_file_assets(&entries[2]));
        assert!(!entry_per_file_assets(&entries[3]));
        // The pre-bundle card shape carries no witness at all (its
        // per-file enumeration is the only shape).
        assert!(!entry_per_file_assets(&entries[4]));
        // A nested same-named key is NOT the witness — the key is
        // document-top-level.
        let nested =
            tebako_json::parse(r#"{"filename": "exe-f", "image": {"per_file_assets": true}}"#)
                .unwrap();
        assert!(!entry_per_file_assets(&nested));
    }

    // -----------------------------------------------------------------
    // the windows dll facet grammar (tebako-runtime-ruby#40)
    // -----------------------------------------------------------------

    #[test]
    fn entry_dll_from_index_reads_the_complete_facet_only() {
        let index = r#"[
            {"filename": "exe-a", "dll": {"filename": "ruby340.dll",
                "install_as": "x64-ucrt-ruby340.dll",
                "sha256": "aa"}},
            {"filename": "exe-b", "dll": {"filename": "d.dll", "install_as": "d.dll"}},
            {"filename": "exe-c"}
        ]"#;
        let dll = entry_dll_from_index(index, "exe-a").expect("the full facet reads");
        assert_eq!(
            dll,
            EntryDll {
                filename: "ruby340.dll".to_string(),
                install_as: "x64-ucrt-ruby340.dll".to_string(),
                sha256: "aa".to_string(),
            }
        );
        // An incomplete facet (no sha256) and an entry without the key
        // both read as None — never a guessed half-facet.
        assert_eq!(entry_dll_from_index(index, "exe-b"), None);
        assert_eq!(entry_dll_from_index(index, "exe-c"), None);
        assert_eq!(entry_dll_from_index(index, "exe-never-released"), None);
        assert_eq!(entry_dll_from_index("not json", "exe-a"), None);
    }

    #[test]
    fn entry_dll_reads_the_cached_index_mirror() {
        let tmp = std::env::temp_dir().join(format!(
            "tpkg-entry-dll-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let platform = platform_string();
        let exe = entry_exe_name("4.0.6", "0.16.6", platform);
        fixture_entry(
            &tmp,
            "4.0.6",
            "0.16.6",
            true,
            Some(format!(
                "{{\"filename\": \"{exe}\", \"dll\": {{\"filename\": \"ruby406.dll\", \"install_as\": \"x64-ucrt-ruby406.dll\", \"sha256\": \"bb\"}}}}"
            )),
        );
        let dir = tmp
            .join("runtimes")
            .join(format!("java-4.0.6-0.16.6-{platform}"));
        let dll = entry_dll(&dir, &exe).expect("the mirror's facet reads");
        assert_eq!(dll.install_as, "x64-ucrt-ruby406.dll");
        assert_eq!(dll.sha256, "bb");
        // No cached index (the carried-staged entry): no dll recorded.
        fixture_entry(&tmp, "4.0.5", "0.16.6", true, None);
        let staged = tmp
            .join("runtimes")
            .join(format!("java-4.0.5-0.16.6-{platform}"));
        let staged_exe = entry_exe_name("4.0.5", "0.16.6", platform);
        assert_eq!(entry_dll(&staged, &staged_exe), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
