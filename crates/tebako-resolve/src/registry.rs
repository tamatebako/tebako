//! The registry (spec 04 §2): the developer-hosted `tpkg-registry.yaml`
//! model and its resolution. A registry is ANY git host repo carrying the
//! file; the git host's releases ARE the storage — zero central
//! infrastructure.
//!
//! The model MIRRORS only resolution-relevant fields (spec 03 §4 tier 3):
//! the dispatcher resolves — and selects the host-triplet artifact
//! DECLARATIVELY (`platforms[host].artifact` or `universal`) — without
//! downloading every payload. Reading is two-step, mirroring tpkg's
//! manifest discipline: [`Registry::from_yaml`] parses (serde) and
//! validates (semantics); unknown keys are tolerated for forward
//! compatibility.
//!
//! Registry resolution (locked — exactly one location per form, no
//! fallback chain; spec 37 §4 adds the explicit-host forms and the HTTPS
//! registry location, amending spec 04 §2's "no other locations" by that
//! one form):
//!
//! ```text
//! tfs:<svc>:owner/repo                          → /tpkg-registry.yaml on the
//!                                                 DEFAULT branch (contents API)
//! tfs+<svc>://host/owner/repo                   → the same at an explicit
//!                                                 host (GHE/self-hosted)
//! tfs:<svc>:owner/repo:version#tpkg-registry.yaml → release artifact
//! tfs+<svc>://host/owner/repo:version#tpkg-registry.yaml
//!                                               → release artifact, explicit host
//! tfs+git://host/owner/repo.git[@ref]#path      → git blob
//! tfs+https://host/path/tpkg-registry.yaml      → the registry file itself
//!                                                 over plain HTTPS (static
//!                                                 server, S3/CDN, generic repo)
//! file:///abs/path/tpkg-registry.yaml           → local mirror (tests,
//!                                                 air-gapped sites)
//! ```

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tpkg::{PayloadKind, Platform};

pub use tebako_advisory::{
    AdvisoryBlock as RegistryAdvisories, AdvisoryEntry as RegistryAdvisoryEntry, AdvisoryStatus,
    Severity,
};

use crate::error::{ReferenceError, RegistryError, ResolveError};
use crate::fetch::Fetcher;
use crate::reference::{check_component, Reference, Service};
use crate::transport::Transport;

/// The only `schema_version` this implementation reads and writes.
pub const REGISTRY_SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------
// The model
// ---------------------------------------------------------------------

/// A `tpkg-registry.yaml` document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    /// The schema MAJOR this document declares (spec 18 C8: missing =
    /// era 1, refused by name; newer = the upgrade refusal). Optional at
    /// the serde level so the reader can name the era-1 case — the
    /// validator refuses `None`; writers always set
    /// [`REGISTRY_SCHEMA_VERSION`].
    #[serde(default)]
    pub schema_version: Option<u32>,
    /// The registry publisher's signing key (spec 09 §9.1, schema MINOR
    /// 7): the add-registry TOFU channel — the reader displays the
    /// fingerprint for out-of-band confirmation and pins the key on
    /// consent. Additive: pre-MINOR-7 readers ignore the block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing: Option<RegistrySigning>,
    /// The additive head `advisories:` block (spec 04 §2, schema MINOR
    /// 12): machine-visible advisory evidence naming matched CVEs and
    /// their status (`open` / `fixed-in-pin` / `not-applicable`). Schema
    /// versioned (`advisories.schema_version: 1`) and NEVER a resolution
    /// gate — an open advisory changes nothing about which row resolves;
    /// pre-MINOR-12 readers ignore the block as an unknown key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisories: Option<RegistryAdvisories>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub payloads: Vec<RegistryPayload>,
    /// The registry-of-registries axis (spec 04 §2a, tebako#1100):
    /// `packages:` rows point at OTHER registries' documents — a
    /// catalog. A payload-name miss in this registry chases each row's
    /// `registry:` exactly ONE bounded hop (a chased document's own
    /// `packages:` rows are inert — never a transitive chase, never a
    /// loop; [`chase_packages`] owns the walk).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<RegistryPackage>,
}

/// One `packages:` row of a registry-of-registries (spec 04 §2a): the
/// catalog entry pointing at the feedstock registry that serves
/// `name`. Only resolution-relevant fields are modeled — a row's extra
/// keys (the intake lane's `key_url:`, future additions) parse and are
/// ignored, the schema's evolution law (spec 18 §3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryPackage {
    /// The payload the row's feedstock serves (a cache key — the same
    /// path-component rule as a payload name).
    pub name: String,
    /// The row's declared kind — informational at resolution time (the
    /// chased registry's own payload row governs). Optional on read so
    /// already-published catalogs keep resolving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PayloadKind>,
    /// The one-line display summary (optional, never resolved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The feedstock registry document — a spec 04 §2 registry
    /// reference (any form; a `?sha256=` pin verifies the document).
    pub registry: String,
}

/// The registry head's `signing:` block (spec 09 §9.1): the publisher's
/// armored public key, its primary fingerprint (the TOFU comparison
/// value), and an optional canonical URL where the same key is published
/// for cross-checking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistrySigning {
    /// The armored public key (`-----BEGIN PGP PUBLIC KEY BLOCK-----`).
    pub key: String,
    /// The key's primary fingerprint (40 hex v4 / 64 hex v6, either case — comparisons
    /// normalize).
    pub fingerprint: String,
    /// Where the same key is published for out-of-band confirmation
    /// (the publisher's well-known page).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// One listed payload: name, kind, the version entries, and the
/// registry-side default the dispatcher's version chain ends on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryPayload {
    pub name: String,
    pub kind: PayloadKind,
    /// The engine a `kind: runtime` entry serves (spec 30 §1's
    /// edge-discovery key, schema MINOR 1): edges resolve runtimes by
    /// (engine, implementation?, constraint). Absent on a runtime entry
    /// = pre-discovery legacy — resolvable by name, invisible to edges.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    /// spec 28 §8's implementation axis (e.g. temurin): an edge naming
    /// an implementation matches only entries carrying the same value.
    /// Wins over the version-level compat spelling (MINOR 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    pub versions: Vec<RegistryVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// spec 28 §3's no-selector pick (schema MINOR 9): the variant id
    /// (derived, never authored as a key — it appears here only as the
    /// SELECTION) resolution starts from. Validated against the default
    /// version's variants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
}

/// One version entry of a payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryVersion {
    pub version: String,
    /// The pre-MINOR-1 spelling of the payload-level `implementation`
    /// axis (MINOR 2's compat read) — never authored anew; the
    /// payload-level key wins when both are present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    /// The single-variant shorthand's platform axis (spec 04 §2): present
    /// exactly when `variants:` is absent (spec 28 §3's MECE law — both
    /// at once is a named validation error; neither is too).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platforms: Option<RegistryPlatforms>,
    /// The universal row's blksum sidecar pin (spec 39 §3, MINOR 4): a
    /// `platforms: universal` row names ONE artifact by the single-.tfs
    /// rule, so its sidecar pin lives at the version level — spelled on
    /// a per-triplet row it is a named validation error (the pins live
    /// in `platforms[<triplet>].blksum`; exactly one location per form).
    /// On a variants entry each arm carries its own pin (arm-level
    /// `blksum`, universal arms only) — the version-level spelling is a
    /// named error there too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blksum: Option<BlksumPin>,
    /// The row's ordered fallback locators (spec 04 §2, additive —
    /// registry MINOR 10): ordinary references naming other places that
    /// serve the SAME bytes. The row's `sha256` stays the only anchor —
    /// the primary is tried first, each mirror afterwards, and every
    /// attempt is verified against that pin, so a mirror can only serve
    /// those bytes or fail by name. Valid on a `platforms: universal`
    /// shorthand row ONLY (a per-triplet row carries its list on the
    /// platform entry), and only when the release ref pins `?sha256=` —
    /// an unanchored mirror list is a named authoring error, never a
    /// search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirrors: Option<Vec<String>>,
    /// The payload's release home — a spec 04 §1 reference (any class;
    /// per-triplet `platforms` require a service release, since artifact
    /// names only exist there).
    pub release: ReleaseRef,
    /// Opt-in OpenPGP signature of the artifact (spec 09): the signing
    /// key's PRIMARY keyid (16 lowercase hex — the identity, not the
    /// instrument; a signature issuing from a signing subkey resolves to
    /// its primary at verification) and the detached `.asc` — an asset
    /// name within the same release, or a full reference. One signature
    /// covers exactly one artifact, so per-triplet releases carry one asc
    /// per artifact by convention (`<artifact>.asc`) and the installer
    /// verifies the SELECTED artifact against its own asc; `asc` names
    /// the exact asset only for universal payloads. On a `tfs+oci:`
    /// release ref the asc locator is DERIVED (spec 38 §3's
    /// `sha256-<signed blob hex>.asc` sibling tag) and `asc` must be
    /// absent — an authored one is a named validation error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignaturePin>,
    /// Additive PQC arm (spec 09 §5b's hybrid form): a detached
    /// `<artifact>.pqc.asc` from the anchor's composite ML-DSA-65+Ed25519
    /// signing subkey (RFC 9980) over the same bytes as `signature.asc`.
    /// Same pin shape and validation rules as `signature`; absent on
    /// pre-hybrid releases, ignored by consumers that do not understand
    /// the key (additive schema rule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pqc_signature: Option<SignaturePin>,
    /// The runtime the payload's entrypoints need (spec 03 §2.2);
    /// mirrored for dispatch-time runtime resolution. Part of the
    /// single-variant shorthand — a variants entry carries the mirror per
    /// arm (the arm's requirement IS the variant's key, spec 28 §3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_requirement: Option<RegistryRuntimeRequirement>,
    /// The command names the payload PROVIDES (spec 03 §4 tier 3); each
    /// becomes a registered shim at install.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoints: Vec<String>,
    /// spec 04 §2 (schema MINOR 13): the row's state —
    /// `active | withdrawn | quarantined | yanked`; absence means active.
    /// An `Option<String>`, not an enum, for forward tolerance: unknown
    /// values parse and are inert; [`RegistryVersion::row_status`] names
    /// the four recognized values (and `is_withdrawn` / `is_yanked` /
    /// `is_quarantined` the refusal classes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// Why the row left the active set — REQUIRED for `yanked` and
    /// `quarantined`; optional on the legacy `withdrawn` tombstone
    /// (pre-MINOR-13 rows carry no reason). Single line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Advisory ids backing the status (CVE/OSV/GHSA ids) — REQUIRED
    /// (non-empty) for `yanked`; optional for `quarantined`/`withdrawn`.
    /// They map into the advisory/VEX ledger via
    /// `tebako_advisory::vex::status_advisory_entries`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisories: Option<Vec<String>>,
    /// The replacement — a version of THIS payload (validated to name a
    /// declared, active version) or a spec 04 §1 reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    /// The announced effective date (`YYYY-MM-DD`). Informational: the
    /// resolver honors the row's status immediately as published
    /// (deterministic, offline-safe — never a client-side timer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<String>,
    /// Detached OpenPGP signature over the canonical status payload
    /// (`tebako-registry-status-1\n<payload>\n<version>\n<status>\n<reason>\n<advisories>\n<replacement>\n<effective>\n`)
    /// by the registry's head key (`signing:` block). Required on a
    /// signed registry for `yanked`/`quarantined` rows; verified by the
    /// trust layer (tebako-shim / tebako-cli, which link tebako-signer);
    /// the model layer validates its shape and presence only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_signature: Option<StatusSignature>,
    /// The variant arms (spec 28 §3, schema MINOR 9): one
    /// `{runtime_requirement, platforms}` row per build of this version.
    /// MECE with the shorthand — a version carries EITHER the top-level
    /// `platforms:` (+ `runtime_requirement:`) OR `variants:`, never
    /// both, never neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variants: Option<Vec<RegistryVariant>>,
}

/// One variant arm of a version entry (spec 28 §3): the runtime
/// requirement that KEYS the variant (the variant id derives from it —
/// spec 28 §2 — and is never authored) plus the arm's own platforms map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistryVariant {
    /// Absent keys the `universal` variant (a data slice, or a
    /// pure-language build — exactly one per version, the variant law).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_requirement: Option<RegistryRuntimeRequirement>,
    pub platforms: RegistryPlatforms,
    /// The arm's universal row sidecar pin (spec 39 §3's version-level
    /// rule applied per arm): present iff the arm's platforms are
    /// `universal`; on a per-triplet arm the pins live in the platforms
    /// map entries — the one-location-per-form rule, per arm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blksum: Option<BlksumPin>,
}

/// The platform axis (spec 04 §2): EITHER the bare string `universal`
/// (pure-language payloads — one artifact, selected by the single-`.tfs`
/// rule of spec 04 §1) OR a triplet → artifact map (native-extension
/// payloads — the declarative host selection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryPlatforms {
    Universal,
    PerTriplet(BTreeMap<Platform, PlatformArtifact>),
}

/// The per-triplet artifact entry: the asset name within the release and
/// its sha256 pin (the registry-supplied trust anchor, spec 05 §4). The
/// additive `oci:` field (spec 38 §7) mirrors the artifact's OCI
/// locator — a MIRROR, never a second authority: the primary
/// `release.ref` resolves unless the book declares `channel: oci`;
/// pre-OCI readers ignore the field (spec 37 §2's forward-compat
/// leniency for unknown registry keys). The additive `blksum:` field
/// (spec 39 §3, MINOR 4) pins the artifact's lazy-mount digest sidecar.
/// The additive `release:` field (spec 04 §2, MINOR 6; tebako#711) names
/// the shard release carrying THIS row's bytes when a version line unions
/// rows from several per-platform shard tags (the version-level
/// `release.ref` cannot name the tag serving a given row); MINOR readers
/// prefer the row's ref, pre-MINOR readers ignore it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformArtifact {
    pub artifact: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oci: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blksum: Option<BlksumPin>,
    /// The row's ordered fallback locators (spec 04 §2, additive —
    /// registry MINOR 10): ordinary references serving the SAME bytes as
    /// the primary, tried in order after it and held to this row's
    /// `sha256` (the only anchor). A mirror that serves different bytes
    /// fails by name; a mirror whose reference does not parse is a
    /// producer-gate violation, never a silent skip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirrors: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseRef>,
    /// The additive platform-ABI line (spec 05 §5, registry MINOR 11;
    /// tebako#1047): the platform line THIS row's artifact was built
    /// against (`arm64-darwin-24`), stamped by the factory from its own
    /// manifest at publish — the SSOT flows from the factory, the
    /// registry renderer never hand-writes it. A native-extension
    /// payload's `runtime_requirement.abi` excludes a non-matching row
    /// from the download pick BEFORE any byte moves; an absent key is
    /// pre-MINOR-11 — unknown, never excluded (the post-download check
    /// stays the backstop).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}

/// `blksum: {filename, sha256}` (spec 39 §3, additive — MINOR 4): the
/// pin anchoring the artifact's `<image>.blksum.json` lazy-mount digest
/// sidecar — the sidecar is fetched and verified against THIS sha256
/// BEFORE the first range read, exactly like `image.sha256` anchors the
/// image itself. Mirror-only (spec 03 §4's tier-3 rule): the sidecar
/// itself carries the per-group digests; a resolver never derives one.
/// Where the index is signed (spec 09 §5) the field is covered exactly
/// like `image.sha256`. Present but torn (a missing/empty half) is a
/// named validation error — never a silent downgrade to the eager path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlksumPin {
    /// The sidecar's asset name within the same release
    /// (`<artifact>.blksum.json`).
    pub filename: String,
    /// The sidecar bytes' sha256 (64 lowercase hex).
    pub sha256: String,
}

/// `release: {ref: …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseRef {
    pub r#ref: String,
}

/// `status_signature: {keyid: …, sig: …}` (spec 04 §2, MINOR 13): the
/// detached OpenPGP signature over a row's canonical status payload.
/// `keyid` is the signing key's PRIMARY keyid (16 lowercase hex, the
/// same identity rule as `signature.keyid` — spec 09 §9); `sig` is the
/// armored detached signature block (inline — no release asset exists
/// for a status declaration).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSignature {
    pub keyid: String,
    pub sig: String,
}

/// The recognized row states (spec 04 §2, schema MINOR 13). Unknown
/// `status:` values stay forward-tolerant and read as [`RowStatus::Active`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowStatus {
    Active,
    Withdrawn,
    Quarantined,
    Yanked,
}

impl RowStatus {
    /// The accepted YAML spelling of the status value.
    pub fn as_str(self) -> &'static str {
        match self {
            RowStatus::Active => "active",
            RowStatus::Withdrawn => "withdrawn",
            RowStatus::Quarantined => "quarantined",
            RowStatus::Yanked => "yanked",
        }
    }
}

/// The canonical status-payload tag the registry status signature covers
/// (spec 04 §2 / spec 09 §9.1, mirrors spec 41 §4's head payload tag).
pub const STATUS_SIGNATURE_TAG: &str = "tebako-registry-status-1";

/// The forensic override variable (spec 04 §2): resolves yanked and
/// quarantined rows with a loud warning and a journal event. Accepted
/// values: `1/true/yes/on` (override on) and `0/false/no/off` (off);
/// anything else fails closed (`RegistryError::InvalidOverride`).
pub const ALLOW_YANKED_ENV: &str = "TEBAKO_ALLOW_YANKED";

/// Parse `TEBAKO_ALLOW_YANKED` (spec 04 §2). `None`/empty = off; a
/// malformed value is the named refusal, never a silent interpretation.
pub fn parse_allow_yanked(raw: Option<&str>) -> Result<bool, RegistryError> {
    let Some(value) = raw else { return Ok(false) };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(RegistryError::InvalidOverride {
            variable: ALLOW_YANKED_ENV.to_string(),
            value: value.to_string(),
        }),
    }
}

/// What a version request asks for (spec 04 §2's selection grammar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionRequest<'a> {
    /// The registry default (`default:`); a blocked default skips to the
    /// newest active row when one exists.
    Any,
    /// An explicit pin — exact identity, never substituted.
    Exact(&'a str),
    /// A dependency edge / runtime requirement — the newest satisfying
    /// row, skipping blocked rows when a healthy alternative exists.
    Constraint(&'a str),
}

/// The status-aware selection outcome for one version request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SelectionOutcome<'a> {
    /// An active row.
    Healthy(&'a RegistryVersion),
    /// The selected row is withdrawn — the named refusal (never skipped;
    /// the legacy tombstone law).
    Withdrawn(&'a RegistryVersion),
    /// No healthy row remains and the newest matching row is
    /// yanked/quarantined — the named refusal (unless the forensic
    /// override applies).
    Blocked(&'a RegistryVersion),
    /// No row matched the request.
    None,
}

/// A status-aware selection plus the blocked rows it skipped in favour of
/// a healthy alternative (journaled as `event=yank-skip`).
#[derive(Debug, Clone)]
pub struct VersionSelection<'a> {
    pub outcome: SelectionOutcome<'a>,
    pub skipped: Vec<&'a RegistryVersion>,
}

/// The selected row + what the override did (reported so the caller can
/// warn and journal).
#[derive(Debug, Clone)]
pub struct SelectedRow<'a> {
    pub row: &'a RegistryVersion,
    /// Blocked rows the selection skipped in favour of a healthy
    /// alternative (`event=yank-skip`).
    pub skipped: Vec<&'a RegistryVersion>,
    /// True when the selected row is yanked/quarantined and was admitted
    /// ONLY through `TEBAKO_ALLOW_YANKED` (forensic override).
    pub bypass: bool,
}

/// `signature: {keyid: …, asc: …}` (opt-in). `asc` names the detached
/// signature's locator — an asset name within the same release, or a
/// full reference; it is REQUIRED on every class except `tfs+oci:`
/// release refs, where the locator DERIVES from the signed blob's digest
/// (the `sha256-<hex>.asc` sibling tag, spec 38 §3) and an authored
/// `asc` is a named validation error (a locator that would be ignored
/// is an authoring bug).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignaturePin {
    pub keyid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asc: Option<String>,
}

/// `runtime_requirement: {engine: …, constraint: …, implementation?,
/// abi?}` (optional mirror). `abi` is the runtime's platform string a
/// native-extension payload was built against (ruby:
/// `Gem::Platform.local.to_s`) — the resolution checks BOTH the version
/// line and the platform line (spec 05 §5); absent means pure-language
/// (the version line alone). `implementation` (spec 28 §8) mirrors the
/// L1 entry's implementation axis — REQUIRED in the mirror when `abi`
/// is present (an abi is per-implementation by construction). The abi is
/// per-triplet by construction, so the mirror carries it only when one
/// value holds for the whole entry (a `universal` or single-platform
/// row); a multi-platform per-triplet entry omits it — the authoritative
/// per-platform abi lives in each slice's embedded manifest (tebako#440).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryRuntimeRequirement {
    pub engine: String,
    pub constraint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}

impl Serialize for RegistryPlatforms {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            RegistryPlatforms::Universal => s.serialize_str("universal"),
            RegistryPlatforms::PerTriplet(m) => m.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for RegistryPlatforms {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<RegistryPlatforms, D::Error> {
        // tebako#1496: keys are read as raw strings and each is mapped
        // through [`Platform::from_triplet`] — a platform triplet THIS CLI
        // does not know (a registry published by a newer tebako with a
        // platform added after this build) is skipped, its value read as
        // `IgnoredAny` so an unfamiliar row shape cannot fail the parse
        // either. The known rows of the version, and the rest of the
        // registry, stay readable: a new platform never blinds an older
        // reader. A version whose platforms this CLI knows none of still
        // parses (empty map) and the resolver's "no eligible platform"
        // named refusal applies at select time (spec 04 §2, spec 37 §2's
        // forward-compat leniency).
        struct PlatformsVisitor;

        impl<'de> serde::de::Visitor<'de> for PlatformsVisitor {
            type Value = RegistryPlatforms;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("\"universal\" or a map of platform triplet to artifact")
            }

            fn visit_str<E: serde::de::Error>(self, s: &str) -> Result<Self::Value, E> {
                if s == "universal" {
                    Ok(RegistryPlatforms::Universal)
                } else {
                    Err(E::custom(format_args!(
                        "platforms must be \"universal\" or a triplet map, got {s:?}"
                    )))
                }
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = BTreeMap::new();
                let mut seen = 0usize;
                while let Some(key) = access.next_key::<String>()? {
                    seen += 1;
                    match Platform::from_triplet(&key) {
                        Some(p) => {
                            let artifact: PlatformArtifact = access.next_value()?;
                            out.insert(p, artifact);
                        }
                        None => {
                            let _: serde::de::IgnoredAny = access.next_value()?;
                        }
                    }
                }
                // An AUTHORED empty map is still the producer-gate refusal
                // (use "universal"); a map whose rows were all unknown
                // triplets is reader tolerance and stays an empty
                // PerTriplet (refused at select time, never at parse).
                if seen == 0 {
                    return Err(serde::de::Error::custom(
                        "platforms map is empty (use \"universal\")",
                    ));
                }
                Ok(RegistryPlatforms::PerTriplet(out))
            }
        }

        d.deserialize_any(PlatformsVisitor)
    }
}

// ---------------------------------------------------------------------
// Parse + validate (the tpkg manifest discipline)
// ---------------------------------------------------------------------

fn invalid_entry(reason: impl Into<String>) -> RegistryError {
    RegistryError::Invalid {
        reason: reason.into(),
    }
}

/// Names and versions become cache path components; entrypoints become
/// shim file names. The rule is the payload cache's key rule.
fn check_path_safe(what: &str, value: &str) -> Result<(), RegistryError> {
    let bad = value.is_empty()
        || value == "."
        || value == ".."
        || value
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control() || c.is_whitespace());
    if bad {
        return Err(invalid_entry(format!(
            "{what} '{value}' must be a single non-empty path component"
        )));
    }
    Ok(())
}

fn check_sha256(what: &str, value: &str) -> Result<(), RegistryError> {
    let ok = value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !ok {
        return Err(invalid_entry(format!(
            "{what} must be 64 lowercase hex characters, got '{value}'"
        )));
    }
    Ok(())
}

/// The additive blksum sidecar pin (spec 39 §3): present but torn (an
/// empty filename or a malformed digest) is a named error — the lazy
/// reader's loud "blksum-missing" eager fallback applies to an ABSENT
/// pin, never to a broken one.
fn check_blksum_pin(what: &str, pin: &BlksumPin) -> Result<(), RegistryError> {
    if pin.filename.is_empty() {
        return Err(invalid_entry(format!("{what}.filename must not be empty")));
    }
    check_sha256(&format!("{what}.sha256"), &pin.sha256)
}

/// The row's ordered mirror list (spec 04 §2, MINOR 10): non-empty, and
/// every entry parses as an ordinary reference. The list is a fallback
/// chain, not a search — an unparsable member is a named authoring
/// error, never skipped at read time.
fn check_mirror_list(what: &str, mirrors: &[String]) -> Result<(), RegistryError> {
    if mirrors.is_empty() {
        return Err(invalid_entry(format!(
            "{what} lists no mirrors — drop the key or name at least one"
        )));
    }
    for (i, mirror) in mirrors.iter().enumerate() {
        if mirror.trim().is_empty() {
            return Err(invalid_entry(format!("{what}[{i}] must not be empty")));
        }
        Reference::parse(mirror)
            .map_err(|e| invalid_entry(format!("{what}[{i}] '{mirror}' does not parse: {e}")))?;
    }
    Ok(())
}

impl Registry {
    /// Parse and validate a `tpkg-registry.yaml` document.
    pub fn from_yaml(text: &str) -> Result<Registry, RegistryError> {
        // tebako#1245: an empty document is a transport that answered
        // NOTHING, never a registry. Named here — an empty yaml otherwise
        // reads as "no schema_version", the pre-era refusal, and sends
        // the user to republish a registry that is fine.
        if text.trim().is_empty() {
            return Err(invalid_entry(
                "the registry document is empty — the source answered nothing; this is not a registry (a GitHub registry over 1 MB needs a current tebako)".to_string(),
            ));
        }
        let registry: Registry = serde_norway::from_str(text).map_err(|e| RegistryError::Yaml {
            reason: e.to_string(),
        })?;
        registry.validate()?;
        Ok(registry)
    }

    /// Serialize back to YAML (round-trip identity with [`Registry::from_yaml`]).
    pub fn to_yaml(&self) -> Result<String, RegistryError> {
        serde_norway::to_string(self)
            .map(|yaml| tpkg::yaml_compat::quote_yaml11_scalars(&yaml))
            .map_err(|e| RegistryError::Yaml {
                reason: e.to_string(),
            })
    }

    /// The payload named `name`, if the registry lists it.
    pub fn payload(&self, name: &str) -> Option<&RegistryPayload> {
        self.payloads.iter().find(|p| p.name == name)
    }

    /// The `kind: runtime` entries serving `engine` (spec 30 §1's edge
    /// discovery): an entry without the payload-level `engine` key is
    /// pre-discovery legacy — resolvable by name, invisible here.
    /// `Some(w)` narrows to the implementation axis (spec 28 §8 — an
    /// edge naming an implementation matches only entries carrying the
    /// same value, MINOR 2's compat read included); `None` lists every
    /// entry of the engine.
    pub fn runtime_entries(
        &self,
        engine: &str,
        implementation: Option<&str>,
    ) -> Vec<&RegistryPayload> {
        self.payloads
            .iter()
            .filter(|p| p.kind == PayloadKind::Runtime)
            .filter(|p| p.engine() == Some(engine))
            .filter(|p| match implementation {
                Some(w) => p.implementation() == Some(w),
                None => true,
            })
            .collect()
    }

    fn validate(&self) -> Result<(), RegistryError> {
        match self.schema_version {
            // spec 18 C8/S46: no `schema_version` is an era-1 document —
            // refused by name, never a silent default.
            None => return Err(RegistryError::PreEra),
            // S45: a newer MAJOR is the upgrade refusal.
            Some(v) if v > REGISTRY_SCHEMA_VERSION => {
                return Err(invalid_entry(format!(
                    "schema_version {v} is newer than this tebako speaks ({REGISTRY_SCHEMA_VERSION}) — upgrade tebako"
                )));
            }
            Some(v) if v < REGISTRY_SCHEMA_VERSION => {
                return Err(invalid_entry(format!(
                    "schema_version {v} is not a valid registry schema ({REGISTRY_SCHEMA_VERSION} expected)"
                )));
            }
            Some(_) => {}
        }
        if let Some(signing) = &self.signing {
            signing.validate()?;
        }
        if let Some(advisories) = &self.advisories {
            advisories
                .validate("registry")
                .map_err(|e| invalid_entry(e.to_string()))?;
        }
        for payload in &self.payloads {
            payload.validate(self.signing.is_some())?;
        }
        let mut names: Vec<&str> = self.payloads.iter().map(|p| p.name.as_str()).collect();
        names.sort();
        if names.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid_entry("duplicate payload name"));
        }
        // spec 04 §2a's producer gate: a `packages:` row is validated
        // where it is read — a bad name, an unparsable chase ref, or a
        // duplicate is a named error at from_yaml (the same gate
        // `tebako registry validate` reports).
        for row in &self.packages {
            check_path_safe("packages row name", &row.name)?;
            RegistryRef::parse(&row.registry).map_err(|e| {
                invalid_entry(format!(
                    "packages row '{}' carries an unresolvable registry ref: {e}",
                    row.name
                ))
            })?;
        }
        let mut chased: Vec<&str> = self.packages.iter().map(|p| p.name.as_str()).collect();
        chased.sort();
        if chased.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid_entry("duplicate packages row name"));
        }
        Ok(())
    }
}

impl RegistrySigning {
    /// The shape checks a pure-YAML reader can run (spec 09 §9.1). The
    /// cryptographic half — the declared fingerprint must BE the key's
    /// primary fingerprint — needs the OpenPGP stack and runs at the
    /// add-registry / registry-validate layer (tebako-cli), keeping this
    /// crate rnp-free for the size-gated bootstrap.
    fn validate(&self) -> Result<(), RegistryError> {
        let fp = &self.fingerprint;
        // The version-keyed grammar (RFC 4880 §12.2 / RFC 9580 §5.5.4):
        // 40 hex for a v4 key, 64 hex for a v6 key.
        if !matches!(fp.len(), 40 | 64) || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid_entry(format!(
                "signing.fingerprint '{fp}' is not a fingerprint (want 40 hex (v4) or 64 hex (v6))"
            )));
        }
        if !self.key.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----")
            || !self.key.contains("-----END PGP PUBLIC KEY BLOCK-----")
        {
            return Err(invalid_entry(
                "signing.key is not an armored PGP public key block",
            ));
        }
        if let Some(url) = &self.url {
            if !url.starts_with("https://") {
                return Err(invalid_entry(format!(
                    "signing.url '{url}' is not an https URL — the cross-check page is a publication, fetched out of band"
                )));
            }
        }
        Ok(())
    }
}

impl RegistryPayload {
    fn validate(&self, registry_signed: bool) -> Result<(), RegistryError> {
        check_path_safe("payload name", &self.name)?;
        if let Some(engine) = &self.engine {
            if engine.is_empty() {
                return Err(invalid_entry(format!(
                    "payload '{}' engine must not be empty",
                    self.name
                )));
            }
        }
        if let Some(implementation) = &self.implementation {
            if implementation.is_empty() {
                return Err(invalid_entry(format!(
                    "payload '{}' implementation must not be empty",
                    self.name
                )));
            }
        }
        if self.versions.is_empty() {
            return Err(invalid_entry(format!(
                "payload '{}' lists no versions",
                self.name
            )));
        }
        for v in &self.versions {
            v.validate(self, registry_signed)?;
        }
        let mut versions: Vec<&str> = self.versions.iter().map(|v| v.version.as_str()).collect();
        versions.sort();
        if versions.windows(2).any(|w| w[0] == w[1]) {
            return Err(invalid_entry(format!(
                "payload '{}' lists a duplicate version",
                self.name
            )));
        }
        // spec 04 §2 (MINOR 13): a row's `replacement` must resolve to a
        // declared, active version of the same payload (or parse as a
        // spec 04 §1 reference). Checked after every row is classified so
        // the target's own status is known.
        for v in &self.versions {
            let Some(replacement) = &v.replacement else {
                continue;
            };
            let reference_like = replacement.contains("://")
                || replacement.starts_with("tfs:")
                || replacement.starts_with("file:");
            if reference_like {
                Reference::parse(replacement).map_err(|e| {
                    invalid_entry(format!(
                        "payload '{}' {} replacement '{replacement}' does not parse as a reference (ReplacementInvalid): {e}",
                        self.name, v.version
                    ))
                })?;
                continue;
            }
            let Some(target) = self.version(replacement) else {
                let declared = self
                    .versions
                    .iter()
                    .map(|row| row.version.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(invalid_entry(format!(
                    "payload '{}' {} replacement '{replacement}' names no declared version (ReplacementNotDeclared) — declared: {declared}",
                    self.name, v.version
                )));
            };
            if target.version == v.version {
                return Err(invalid_entry(format!(
                    "payload '{}' {} replacement names the row itself (ReplacementSelf) — point at a different declared version",
                    self.name, v.version
                )));
            }
            if target.row_status() != RowStatus::Active {
                return Err(invalid_entry(format!(
                    "payload '{}' {} replacement '{replacement}' names a {} row (ReplacementInactive) — a replacement must be an active row",
                    self.name,
                    v.version,
                    target.row_status().as_str()
                )));
            }
        }
        if let Some(default) = &self.default {
            if self.version(default).is_none() {
                return Err(invalid_entry(format!(
                    "payload '{}' default '{default}' names no listed version",
                    self.name
                )));
            }
        }
        // spec 28 §3/§10: `default_variant` is the no-selector pick among
        // the DEFAULT version's variants — it must exist (a default
        // version carrying variants), and it must name one of them.
        if let Some(dv) = &self.default_variant {
            let Some(default) = &self.default else {
                return Err(invalid_entry(format!(
                    "payload '{}' default_variant '{dv}' is declared but the payload pins no default version — the no-selector pick starts from the default version's variants",
                    self.name
                )));
            };
            let entry = self.version(default).expect("the default validated above");
            let Some(arms) = &entry.variants else {
                return Err(invalid_entry(format!(
                    "payload '{}' default_variant '{dv}' is declared but the default version {default} carries no variants:",
                    self.name
                )));
            };
            let mut ids = Vec::with_capacity(arms.len());
            for arm in arms {
                let (id, _) = variant_key(arm.runtime_requirement.as_ref()).map_err(|reason| {
                    invalid_entry(format!(
                        "payload '{}' {default} variant: {reason}",
                        self.name
                    ))
                })?;
                ids.push(id);
            }
            if !ids.iter().any(|id| id == dv) {
                return Err(invalid_entry(format!(
                    "payload '{}' default_variant '{dv}' names no variant of the default version {default} (variants: {})",
                    self.name,
                    ids.join(", ")
                )));
            }
        }
        // spec 28 §4 rule 1's authoring gate: variants spanning
        // IMPLEMENTATIONS need the declared default — the newest-line
        // rule is defined within one implementation, never across them.
        for v in &self.versions {
            let Some(arms) = &v.variants else { continue };
            let mut impls: Vec<&str> = arms
                .iter()
                .filter_map(|a| {
                    a.runtime_requirement
                        .as_ref()
                        .and_then(|r| r.implementation.as_deref())
                })
                .collect();
            impls.sort_unstable();
            impls.dedup();
            if impls.len() > 1 && self.default_variant.is_none() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} variants span implementations ({}) but the payload declares no default_variant — the no-selector pick never guesses across implementations",
                    self.name,
                    v.version,
                    impls.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// The entry for version `version`.
    pub fn version(&self, version: &str) -> Option<&RegistryVersion> {
        self.versions.iter().find(|v| v.version == version)
    }

    /// The registry-side default entry (spec 07 §2.1, last chain link).
    pub fn default_version(&self) -> Option<&RegistryVersion> {
        self.default.as_deref().and_then(|d| self.version(d))
    }

    /// Status-aware selection among this payload's rows (spec 04 §2,
    /// MINOR 13): the outcome plus the blocked rows skipped in favour of
    /// a healthy alternative. Withdrawn keeps its legacy refusal
    /// semantics (the selected row refuses, never a silent skip).
    pub fn select_version<'a>(&'a self, request: VersionRequest<'_>) -> VersionSelection<'a> {
        match request {
            VersionRequest::Exact(version) => match self.version(version) {
                None => VersionSelection {
                    outcome: SelectionOutcome::None,
                    skipped: Vec::new(),
                },
                Some(row) => VersionSelection {
                    outcome: match row.row_status() {
                        RowStatus::Active => SelectionOutcome::Healthy(row),
                        RowStatus::Withdrawn => SelectionOutcome::Withdrawn(row),
                        RowStatus::Quarantined | RowStatus::Yanked => {
                            SelectionOutcome::Blocked(row)
                        }
                    },
                    skipped: Vec::new(),
                },
            },
            VersionRequest::Any => {
                let Some(default) = self.default_version() else {
                    return VersionSelection {
                        outcome: SelectionOutcome::None,
                        skipped: Vec::new(),
                    };
                };
                match default.row_status() {
                    RowStatus::Active => VersionSelection {
                        outcome: SelectionOutcome::Healthy(default),
                        skipped: Vec::new(),
                    },
                    RowStatus::Withdrawn => VersionSelection {
                        outcome: SelectionOutcome::Withdrawn(default),
                        skipped: Vec::new(),
                    },
                    RowStatus::Quarantined | RowStatus::Yanked => {
                        let healthy = self
                            .versions
                            .iter()
                            .filter(|v| v.row_status() == RowStatus::Active)
                            .max_by(|a, b| tpkg::versions::compare(&a.version, &b.version));
                        match healthy {
                            Some(row) => VersionSelection {
                                outcome: SelectionOutcome::Healthy(row),
                                skipped: vec![default],
                            },
                            None => VersionSelection {
                                outcome: SelectionOutcome::Blocked(default),
                                skipped: Vec::new(),
                            },
                        }
                    }
                }
            }
            VersionRequest::Constraint(constraint) => {
                let Ok(eval) = tpkg::versions::parse_constraint(constraint) else {
                    return VersionSelection {
                        outcome: SelectionOutcome::None,
                        skipped: Vec::new(),
                    };
                };
                self.select_satisfying(|version| eval.matches(version))
            }
        }
    }

    /// Status-aware selection over an arbitrary version predicate (the
    /// runtime-requirement `any_of` form, spec 28 §8): newest satisfying
    /// active row; blocked rows skipped when one exists; a newest
    /// satisfying withdrawn row keeps its named refusal; with no active
    /// row the newest blocked row refuses.
    pub fn select_satisfying<'a>(&'a self, matches: impl Fn(&str) -> bool) -> VersionSelection<'a> {
        let matching: Vec<&RegistryVersion> = self
            .versions
            .iter()
            .filter(|v| matches(&v.version))
            .collect();
        if matching.is_empty() {
            return VersionSelection {
                outcome: SelectionOutcome::None,
                skipped: Vec::new(),
            };
        }
        fn newest<'a>(
            rows: impl Iterator<Item = &'a RegistryVersion>,
        ) -> Option<&'a RegistryVersion> {
            rows.max_by(|a, b| tpkg::versions::compare(&a.version, &b.version))
        }
        let overall = newest(matching.iter().copied()).expect("matching is non-empty");
        if overall.row_status() == RowStatus::Withdrawn {
            return VersionSelection {
                outcome: SelectionOutcome::Withdrawn(overall),
                skipped: Vec::new(),
            };
        }
        let skipped: Vec<&RegistryVersion> = matching
            .iter()
            .copied()
            .filter(|v| v.is_blocked())
            .collect();
        if let Some(healthy) = newest(
            matching
                .iter()
                .copied()
                .filter(|v| v.row_status() == RowStatus::Active),
        ) {
            return VersionSelection {
                outcome: SelectionOutcome::Healthy(healthy),
                skipped,
            };
        }
        if let Some(blocked) = newest(matching.iter().copied().filter(|v| v.is_blocked())) {
            return VersionSelection {
                outcome: SelectionOutcome::Blocked(blocked),
                skipped: Vec::new(),
            };
        }
        VersionSelection {
            outcome: SelectionOutcome::None,
            skipped: Vec::new(),
        }
    }

    /// Apply the selection + `TEBAKO_ALLOW_YANKED` policy (spec 04 §2):
    /// `Ok(None)` when no row matched; a named refusal when the selected
    /// row is withdrawn or (without the override) yanked/quarantined;
    /// `bypass = true` marks a row admitted ONLY by the forensic override.
    fn apply_override<'a>(
        &self,
        selection: VersionSelection<'a>,
        allow_yanked: bool,
    ) -> Result<Option<SelectedRow<'a>>, RegistryError> {
        match selection.outcome {
            SelectionOutcome::Healthy(row) => Ok(Some(SelectedRow {
                row,
                skipped: selection.skipped,
                bypass: false,
            })),
            SelectionOutcome::Withdrawn(row) => Err(row
                .refusal_error(&self.name)
                .expect("withdrawn row has a refusal")),
            SelectionOutcome::Blocked(row) => {
                if allow_yanked {
                    Ok(Some(SelectedRow {
                        row,
                        skipped: selection.skipped,
                        bypass: true,
                    }))
                } else {
                    Err(row
                        .refusal_error(&self.name)
                        .expect("blocked row has a refusal"))
                }
            }
            SelectionOutcome::None => Ok(None),
        }
    }

    /// [`select_version`](Self::select_version) + the override policy.
    pub fn resolve_version<'a>(
        &'a self,
        request: VersionRequest<'_>,
        allow_yanked: bool,
    ) -> Result<Option<SelectedRow<'a>>, RegistryError> {
        self.apply_override(self.select_version(request), allow_yanked)
    }

    /// [`select_satisfying`](Self::select_satisfying) + the override policy.
    pub fn resolve_satisfying<'a>(
        &'a self,
        matches: impl Fn(&str) -> bool,
        allow_yanked: bool,
    ) -> Result<Option<SelectedRow<'a>>, RegistryError> {
        self.apply_override(self.select_satisfying(matches), allow_yanked)
    }

    /// The engine axis (the payload-level key; spec 30 §1).
    pub fn engine(&self) -> Option<&str> {
        self.engine.as_deref()
    }

    /// The implementation axis (spec 28 §8): the payload-level key wins;
    /// absent there, MINOR 2's compat read — the version-level spelling
    /// when every version carrying one AGREES (a disagreement is no
    /// axis, never a guess).
    pub fn implementation(&self) -> Option<&str> {
        if let Some(implementation) = &self.implementation {
            return Some(implementation);
        }
        let mut carried = self
            .versions
            .iter()
            .filter_map(|v| v.implementation.as_deref());
        let first = carried.next()?;
        carried.all(|i| i == first).then_some(first)
    }
}

fn check_status_text(what: &str, value: &str) -> Result<(), RegistryError> {
    if value.trim().is_empty() {
        return Err(invalid_entry(format!("{what} must not be empty")));
    }
    if value
        .chars()
        .any(|c| c == '\n' || c == '\r' || c.is_control())
    {
        return Err(invalid_entry(format!(
            "{what} must be a single line (no newline or control characters)"
        )));
    }
    Ok(())
}

fn check_effective_date(what: &str, value: &str) -> Result<(), RegistryError> {
    let bytes = value.as_bytes();
    let shape = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shape {
        return Err(invalid_entry(format!(
            "{what} '{value}' is not a YYYY-MM-DD date"
        )));
    }
    let year: u32 = value[0..4].parse().unwrap_or(0);
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => {
            return Err(invalid_entry(format!(
                "{what} '{value}' is not a YYYY-MM-DD date (month {month})"
            )))
        }
    };
    if day == 0 || day > max_day {
        return Err(invalid_entry(format!(
            "{what} '{value}' is not a YYYY-MM-DD date (day {day})"
        )));
    }
    Ok(())
}

impl RegistryVersion {
    /// The row's recognized state (spec 04 §2, MINOR 13). Unknown
    /// `status:` values are forward-tolerant and read as active.
    pub fn row_status(&self) -> RowStatus {
        match self.status.as_deref() {
            Some("withdrawn") => RowStatus::Withdrawn,
            Some("quarantined") => RowStatus::Quarantined,
            Some("yanked") => RowStatus::Yanked,
            _ => RowStatus::Active,
        }
    }

    /// The verbatim `status:` value, or `active` when absent — the
    /// listing/snapshot spelling (spec 41 §2: spec 04's value verbatim).
    pub fn status_display(&self) -> &str {
        match self.status.as_deref() {
            Some(s) if !s.is_empty() => s,
            _ => "active",
        }
    }

    /// `status: quarantined` — withheld pending investigation.
    pub fn is_quarantined(&self) -> bool {
        self.row_status() == RowStatus::Quarantined
    }

    /// `status: yanked` — a signed, advisory-backed takedown.
    pub fn is_yanked(&self) -> bool {
        self.row_status() == RowStatus::Yanked
    }

    /// True when the row is yanked or quarantined (the states a healthy
    /// alternative skips and only `TEBAKO_ALLOW_YANKED` resolves).
    pub fn is_blocked(&self) -> bool {
        matches!(
            self.row_status(),
            RowStatus::Quarantined | RowStatus::Yanked
        )
    }

    /// The canonical status payload the `status_signature` covers
    /// (spec 04 §2, MINOR 13; mirrors spec 41 §4's head payload shape):
    /// one tagged line per field, `-` for an absent value, advisories
    /// comma-joined in authored order.
    pub fn status_signature_payload(&self, payload_name: &str) -> String {
        let advisories = self
            .advisories
            .as_ref()
            .filter(|a| !a.is_empty())
            .map(|a| a.join(","))
            .unwrap_or_else(|| "-".to_string());
        format!(
            "{STATUS_SIGNATURE_TAG}\n{payload_name}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.version,
            self.status_display(),
            self.reason.as_deref().unwrap_or("-"),
            advisories,
            self.replacement.as_deref().unwrap_or("-"),
            self.effective.as_deref().unwrap_or("-"),
        )
    }

    /// Map this row's status declaration into the shared advisory model
    /// (spec 04 §2, MINOR 13's VEX coupling): an active or legacy
    /// withdrawn row carries no status advisory; a yanked/quarantined row
    /// becomes one `AdvisoryEntry` per advisory id (see
    /// `tebako_advisory::vex::status_advisory_entries`).
    pub fn status_advisory_entries(
        &self,
        payload_name: &str,
    ) -> Result<Vec<tebako_advisory::AdvisoryEntry>, tebako_advisory::AdvisoryError> {
        match self.row_status() {
            RowStatus::Active | RowStatus::Withdrawn => Ok(Vec::new()),
            RowStatus::Yanked | RowStatus::Quarantined => tebako_advisory::status_advisory_entries(
                payload_name,
                &self.version,
                self.row_status().as_str(),
                self.reason.as_deref().unwrap_or(""),
                self.advisories.as_deref().unwrap_or(&[]),
                self.replacement.as_deref(),
                self.effective.as_deref(),
            ),
        }
    }

    /// The named refusal for a non-active row (spec 04 §2): `None` for an
    /// active row.
    pub fn refusal_error(&self, payload: &str) -> Option<RegistryError> {
        let advisories = self.advisories.clone().unwrap_or_default();
        match self.row_status() {
            RowStatus::Active => None,
            RowStatus::Withdrawn => Some(RegistryError::Withdrawn {
                payload: payload.to_string(),
                version: self.version.clone(),
            }),
            RowStatus::Yanked => Some(RegistryError::Yanked {
                payload: payload.to_string(),
                version: self.version.clone(),
                detail: Box::new(crate::error::StatusRefusal {
                    reason: self.reason.clone().unwrap_or_default(),
                    advisories,
                    replacement: self.replacement.clone(),
                }),
            }),
            RowStatus::Quarantined => Some(RegistryError::Quarantined {
                payload: payload.to_string(),
                version: self.version.clone(),
                detail: Box::new(crate::error::StatusRefusal {
                    reason: self.reason.clone().unwrap_or_default(),
                    advisories,
                    replacement: self.replacement.clone(),
                }),
            }),
        }
    }

    fn validate_status(
        &self,
        payload: &RegistryPayload,
        registry_signed: bool,
    ) -> Result<(), RegistryError> {
        let loc = format!("payload '{}' {}", payload.name, self.version);
        let status = self.status.as_deref();
        let active = matches!(status, None | Some("active"));
        if active {
            if self.reason.is_some()
                || self.advisories.is_some()
                || self.replacement.is_some()
                || self.effective.is_some()
                || self.status_signature.is_some()
            {
                return Err(invalid_entry(format!(
                    "{loc} carries status fields (reason/advisories/replacement/effective/status_signature) with no non-active status (StatusFieldsOnActiveRow) — an active row carries none"
                )));
            }
            return Ok(());
        }
        let known = matches!(status, Some("withdrawn" | "quarantined" | "yanked"));
        if let Some(reason) = &self.reason {
            check_status_text(&format!("{loc} reason"), reason)?;
        }
        if let Some(advisories) = &self.advisories {
            if advisories.is_empty() {
                return Err(invalid_entry(format!(
                    "{loc} advisories is an empty list (AdvisoriesInvalid) — drop the key or name the advisory ids"
                )));
            }
            let mut seen: Vec<&str> = Vec::with_capacity(advisories.len());
            for (i, id) in advisories.iter().enumerate() {
                if id.trim().is_empty() || id.chars().any(|c| c.is_whitespace() || c == ',') {
                    return Err(invalid_entry(format!(
                        "{loc} advisories[{i}] '{id}' must be a non-empty advisory id with no whitespace or comma (AdvisoriesInvalid)"
                    )));
                }
                if seen.contains(&id.as_str()) {
                    return Err(invalid_entry(format!(
                        "{loc} advisories lists '{id}' twice (AdvisoriesInvalid)"
                    )));
                }
                seen.push(id.as_str());
            }
        }
        if let Some(replacement) = &self.replacement {
            check_status_text(&format!("{loc} replacement"), replacement)?;
        }
        if let Some(effective) = &self.effective {
            check_effective_date(&format!("{loc} effective"), effective)?;
        }
        if let Some(sig) = &self.status_signature {
            if !registry_signed {
                return Err(invalid_entry(format!(
                    "{loc} carries status_signature but the registry has no head signing: block (StatusSignatureWithoutSigningKey) — there is no key to verify it against"
                )));
            }
            let keyid_ok = sig.keyid.len() == 16
                && sig
                    .keyid
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !keyid_ok {
                return Err(invalid_entry(format!(
                    "{loc} status_signature.keyid must be 16 lowercase hex (the primary keyid, spec 09 §9)"
                )));
            }
            // `sig` is the inline detached OpenPGP signature: the
            // hex-encoded binary form (spec 41 §4's head-record
            // spelling) or an armored PGP SIGNATURE block.
            let trimmed = sig.sig.trim();
            let armored = trimmed.contains("-----BEGIN PGP SIGNATURE-----")
                && trimmed.contains("-----END PGP SIGNATURE-----");
            let hex_form = !trimmed.is_empty()
                && trimmed.len() % 2 == 0
                && trimmed.bytes().all(|b| b.is_ascii_hexdigit());
            if !armored && !hex_form {
                return Err(invalid_entry(format!(
                    "{loc} status_signature.sig must be a hex-encoded detached OpenPGP signature (as in spec 41's head records) or an armored PGP SIGNATURE block"
                )));
            }
        }
        if known {
            match status {
                Some("yanked") => {
                    if self
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        return Err(invalid_entry(format!(
                            "{loc} status yanked requires reason (YankedRequiresReason)"
                        )));
                    }
                    if self.advisories.as_ref().map(Vec::is_empty).unwrap_or(true) {
                        return Err(invalid_entry(format!(
                            "{loc} status yanked requires advisories — at least one advisory id (YankedRequiresAdvisories)"
                        )));
                    }
                    if registry_signed && self.status_signature.is_none() {
                        return Err(RegistryError::UnsignedStatus {
                            payload: payload.name.clone(),
                            version: self.version.clone(),
                            status: "yanked",
                        });
                    }
                }
                Some("quarantined") => {
                    if self
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        return Err(invalid_entry(format!(
                            "{loc} status quarantined requires reason (QuarantinedRequiresReason)"
                        )));
                    }
                    if registry_signed && self.status_signature.is_none() {
                        return Err(RegistryError::UnsignedStatus {
                            payload: payload.name.clone(),
                            version: self.version.clone(),
                            status: "quarantined",
                        });
                    }
                }
                // Legacy tombstone (pre-MINOR-13): reason optional, no
                // signature required so already-published tombstones and
                // `tebako registry retire` keep reading.
                Some("withdrawn") => {}
                _ => {}
            }
        }
        Ok(())
    }

    fn validate(
        &self,
        payload: &RegistryPayload,
        registry_signed: bool,
    ) -> Result<(), RegistryError> {
        check_path_safe("version", &self.version)?;
        self.validate_status(payload, registry_signed)?;
        if let Some(implementation) = &self.implementation {
            if implementation.is_empty() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} implementation must not be empty",
                    payload.name, self.version
                )));
            }
        }
        let release = Reference::parse(&self.release.r#ref).map_err(|e| {
            invalid_entry(format!(
                "payload '{}' {} release.ref does not parse: {e}",
                payload.name, self.version
            ))
        })?;
        if let Reference::Service {
            artifact: Some(_), ..
        } = release
        {
            return Err(invalid_entry(format!(
                "payload '{}' {} release.ref carries an #artifact — artifact selection belongs to the platforms map",
                payload.name, self.version
            )));
        }
        // spec 28 §3's MECE law: a version entry carries EITHER the
        // shorthand (top-level `platforms:` + `runtime_requirement:` —
        // exactly the single-variant form) OR `variants:`, never both,
        // never neither.
        match (&self.platforms, &self.variants) {
            (Some(_), Some(_)) => {
                return Err(invalid_entry(format!(
                    "payload '{}' {} carries both the shorthand (platforms:) and variants: — one form per version entry",
                    payload.name, self.version
                )));
            }
            (None, None) => {
                return Err(invalid_entry(format!(
                    "payload '{}' {} carries neither platforms: nor variants: — a version entry names its artifacts in exactly one of the two forms",
                    payload.name, self.version
                )));
            }
            (Some(platforms), None) => {
                validate_platforms_map(
                    &payload.name,
                    &self.version,
                    "platforms",
                    platforms,
                    &release,
                )?;
            }
            (None, Some(variants)) => {
                if self.runtime_requirement.is_some() {
                    return Err(invalid_entry(format!(
                        "payload '{}' {} runtime_requirement at the version level is the shorthand's mirror — a variants entry mirrors the requirement per arm (it is each variant's key)",
                        payload.name, self.version
                    )));
                }
                if variants.is_empty() {
                    return Err(invalid_entry(format!(
                        "payload '{}' {} variants: lists no arms",
                        payload.name, self.version
                    )));
                }
                let mut ids: Vec<String> = Vec::with_capacity(variants.len());
                for (i, variant) in variants.iter().enumerate() {
                    if let Some(req) = &variant.runtime_requirement {
                        if req.engine.is_empty() || req.constraint.is_empty() {
                            return Err(invalid_entry(format!(
                                "payload '{}' {} variants[{i}] runtime_requirement needs engine and constraint",
                                payload.name, self.version
                            )));
                        }
                    }
                    let (id, _) =
                        variant_key(variant.runtime_requirement.as_ref()).map_err(|reason| {
                            invalid_entry(format!(
                                "payload '{}' {} variants[{i}]: {reason}",
                                payload.name, self.version
                            ))
                        })?;
                    // The variant law (spec 28 §1): two arms of one
                    // version declaring the same requirement are the same
                    // variant — a duplicate key is a named authoring
                    // error.
                    if ids.contains(&id) {
                        return Err(invalid_entry(format!(
                            "payload '{}' {} lists the variant '{id}' twice — two builds of one version that declare the same requirement are the same variant",
                            payload.name, self.version
                        )));
                    }
                    validate_platforms_map(
                        &payload.name,
                        &self.version,
                        &format!("variants[{id}].platforms"),
                        &variant.platforms,
                        &release,
                    )?;
                    // spec 39 §3's one-location rule, per arm: the
                    // arm-level pin exists iff the arm names ONE
                    // artifact (its platforms are universal).
                    if let Some(blksum) = &variant.blksum {
                        if !matches!(variant.platforms, RegistryPlatforms::Universal) {
                            return Err(invalid_entry(format!(
                                "payload '{}' {} variants[{id}].blksum names the arm's single artifact — a per-triplet arm pins the sidecar in its platforms map entries",
                                payload.name, self.version
                            )));
                        }
                        check_blksum_pin(
                            &format!(
                                "payload '{}' {} variants[{id}].blksum",
                                payload.name, self.version
                            ),
                            blksum,
                        )?;
                    }
                    ids.push(id);
                }
            }
        }
        // The universal shorthand row's sidecar pin (spec 39 §3): a
        // `platforms: universal` row names ONE artifact by the
        // single-.tfs rule, so the pin lives at the version level;
        // spelled on a per-triplet row it duplicates the platforms map's
        // job — a named error. On a variants entry each arm carries its
        // own pin (variants[].blksum, universal arms only).
        if let Some(blksum) = &self.blksum {
            if self.variants.is_some() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} blksum at the version level has no meaning on a variants entry — each arm carries its own (variants[].blksum on a universal arm; the platforms map entries otherwise)",
                    payload.name, self.version
                )));
            }
            if !matches!(self.platforms, Some(RegistryPlatforms::Universal)) {
                return Err(invalid_entry(format!(
                    "payload '{}' {} blksum at the version level names the universal payload's single artifact — per-triplet pins live in platforms[<triplet>].blksum",
                    payload.name, self.version
                )));
            }
            check_blksum_pin(
                &format!("payload '{}' {} blksum", payload.name, self.version),
                blksum,
            )?;
        }
        // The additive per-row OCI mirror / blksum pin / shard release
        // ref checks run inside validate_platforms_map (per shorthand map
        // and per variant arm's map).
        // The row's ordered mirrors list (spec 04 §2, MINOR 10): the same
        // one-location discipline as `blksum` — a universal shorthand row
        // carries it at the version level; per-triplet rows and variant
        // arms carry it inside their platforms maps. A universal row
        // pins nothing but its ref's `?sha256=`, so an unanchored list is
        // the named authoring error (a mirror holds to that pin or the
        // install has nothing to hold it to).
        if let Some(mirrors) = &self.mirrors {
            if self.variants.is_some() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} mirrors at the version level has no meaning on a variants entry — each arm's platforms map entries carry their own lists",
                    payload.name, self.version
                )));
            }
            if !matches!(self.platforms, Some(RegistryPlatforms::Universal)) {
                return Err(invalid_entry(format!(
                    "payload '{}' {} mirrors at the version level names the universal payload's single artifact — per-triplet lists live in platforms[<triplet>].mirrors",
                    payload.name, self.version
                )));
            }
            if release.sha256().is_none() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} mirrors is declared on a universal row whose release.ref carries no ?sha256= pin — a mirror list needs the row's digest as its only anchor",
                    payload.name, self.version
                )));
            }
            check_mirror_list(
                &format!("payload '{}' {} mirrors", payload.name, self.version),
                mirrors,
            )?;
        }
        // The signature pins (`signature` + the additive `pqc_signature`
        // of spec 09 §5b) share one validation shape: the keyid is 16
        // lowercase hex, and the asc locator follows the release ref's
        // derivation rule.
        for (pin_name, pin) in [
            ("signature", &self.signature),
            ("pqc_signature", &self.pqc_signature),
        ] {
            let Some(sig) = pin else { continue };
            let keyid_ok = sig.keyid.len() == 16
                && sig
                    .keyid
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !keyid_ok {
                return Err(invalid_entry(format!(
                    "payload '{}' {} {pin_name}.keyid must be 16 lowercase hex (the low 64 bits of the OpenPGP fingerprint)",
                    payload.name, self.version
                )));
            }
            // spec 38 §3: on a tfs+oci: release ref the asc locator
            // DERIVES from the signed blob's digest (the sibling
            // digest-tag) — an authored one is a locator that would be
            // ignored, i.e. an authoring bug, named here.
            let is_oci = matches!(release, Reference::Oci { .. });
            match (&sig.asc, is_oci) {
                (Some(_), true) => {
                    return Err(invalid_entry(format!(
                        "payload '{}' {} {pin_name}.asc is authored on a tfs+oci: release ref — the asc locator derives from the signed blob's digest (the sha256-<hex>.asc sibling tag); drop the asc key",
                        payload.name, self.version
                    )));
                }
                (Some(asc), false) if asc.is_empty() => {
                    return Err(invalid_entry(format!(
                        "payload '{}' {} {pin_name}.asc must not be empty",
                        payload.name, self.version
                    )));
                }
                (None, false) => {
                    return Err(invalid_entry(format!(
                        "payload '{}' {} {pin_name}.asc is required (only a tfs+oci: release ref derives it)",
                        payload.name, self.version
                    )));
                }
                _ => {}
            }
        }
        if let Some(req) = &self.runtime_requirement {
            if req.engine.is_empty() || req.constraint.is_empty() {
                return Err(invalid_entry(format!(
                    "payload '{}' {} runtime_requirement needs engine and constraint",
                    payload.name, self.version
                )));
            }
        }
        // Entrypoints are the dispatchable view's mirror (spec 03 §4 tier
        // 3, spec 07 §1: app entrypoints ∪ toolkit executables, one view):
        // an app declares at least one command; a toolkit declares its
        // executables (a pure-library toolkit none); every other kind
        // declares none — its consumption is mount-only.
        match payload.kind {
            PayloadKind::App if self.entrypoints.is_empty() => {
                return Err(invalid_entry(format!(
                    "payload '{}' {} is an app but declares no entrypoints",
                    payload.name, self.version
                )));
            }
            PayloadKind::App | PayloadKind::Toolkit => {}
            _ if !self.entrypoints.is_empty() => {
                return Err(invalid_entry(format!(
                    "payload '{}' {} is kind {:?} — only apps and toolkits declare entrypoints",
                    payload.name, self.version, payload.kind
                )));
            }
            _ => {}
        }
        for ep in &self.entrypoints {
            check_path_safe("entrypoint", ep)?;
        }
        Ok(())
    }

    /// The no-selector variant resolution (spec 28 §4 rule 1): the
    /// shorthand is the single-variant case; on a variants entry the
    /// payload's declared `default_variant` wins when it names a variant
    /// of THIS version (a mismatch is a named error — never a silent
    /// fallthrough), a one-arm entry resolves to its arm, and otherwise
    /// the variant whose requirement's line is NEWEST wins (a `universal`
    /// variant orders below every line-carrying one).
    pub fn resolve_variant(
        &self,
        default_variant: Option<&str>,
    ) -> Result<VariantView<'_>, RegistryError> {
        let Some(variants) = &self.variants else {
            let platforms = self.platforms.as_ref().ok_or_else(|| {
                invalid_entry(format!(
                    "version {} carries neither platforms: nor variants:",
                    self.version
                ))
            })?;
            return Ok(VariantView {
                id: None,
                picked_by: VariantPick::Shorthand,
                runtime_requirement: self.runtime_requirement.as_ref(),
                platforms,
                blksum: self.blksum.as_ref(),
            });
        };
        let mut arms: Vec<(String, Option<String>, &RegistryVariant)> = Vec::new();
        for variant in variants {
            let (id, line) =
                variant_key(variant.runtime_requirement.as_ref()).map_err(|reason| {
                    invalid_entry(format!("version {} variant: {reason}", self.version))
                })?;
            arms.push((id, line, variant));
        }
        let (picked, picked_by) = if let Some(dv) = default_variant {
            (
                arms.iter().find(|(id, _, _)| id == dv).ok_or_else(|| {
                    invalid_entry(format!(
                        "default_variant '{dv}' names no variant of version {} (variants: {})",
                        self.version,
                        arms.iter()
                            .map(|(id, _, _)| id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?,
                VariantPick::Default,
            )
        } else if arms.len() == 1 {
            (&arms[0], VariantPick::Only)
        } else {
            (
                arms.iter()
                    .max_by(|a, b| match (&a.1, &b.1) {
                        (Some(x), Some(y)) => tpkg::versions::compare(x, y),
                        (Some(_), None) => std::cmp::Ordering::Greater,
                        (None, Some(_)) => std::cmp::Ordering::Less,
                        (None, None) => std::cmp::Ordering::Equal,
                    })
                    .expect("variants non-empty post-validation"),
                VariantPick::NewestLine,
            )
        };
        Ok(VariantView {
            id: Some(picked.0.clone()),
            picked_by,
            runtime_requirement: picked.2.runtime_requirement.as_ref(),
            platforms: &picked.2.platforms,
            blksum: picked.2.blksum.as_ref(),
        })
    }

    /// spec 04 §2: the row is yanked (`status: withdrawn`) —
    /// resolvers refuse it by name ([`RegistryError::Withdrawn`]), never a
    /// silent skip, never a fallback to it.
    pub fn is_withdrawn(&self) -> bool {
        self.status.as_deref() == Some("withdrawn")
    }

    /// Every runtime-requirement mirror this version carries: the
    /// shorthand's plus each variant arm's (spec 28 §3). Consumers that
    /// scan requirements (the authoring gate, the retire gate) walk this
    /// — never the fields directly.
    pub fn requirement_mirrors(&self) -> impl Iterator<Item = &RegistryRuntimeRequirement> {
        self.runtime_requirement.iter().chain(
            self.variants
                .iter()
                .flatten()
                .filter_map(|a| a.runtime_requirement.as_ref()),
        )
    }

    /// Every (requirement mirror, its row's per-triplet platform count)
    /// pair — the authoring gate's per-triplet abi rule reads the count
    /// of the ROW the mirror sits on (the shorthand map, or the arm's
    /// map; universal rows count 0).
    pub fn requirement_rows(&self) -> Vec<(&RegistryRuntimeRequirement, usize)> {
        fn rows(p: &RegistryPlatforms) -> usize {
            match p {
                RegistryPlatforms::PerTriplet(m) => m.len(),
                RegistryPlatforms::Universal => 0,
            }
        }
        let mut out = Vec::new();
        if let (Some(req), Some(platforms)) = (&self.runtime_requirement, self.platforms.as_ref()) {
            out.push((req, rows(platforms)));
        }
        for arm in self.variants.iter().flatten() {
            if let Some(req) = &arm.runtime_requirement {
                out.push((req, rows(&arm.platforms)));
            }
        }
        out
    }
}

/// The resolved per-variant view of a version entry (spec 28 §3): the
/// shorthand is the one-variant case. The declarative host selection
/// lives here — a consumer never reads the version's `platforms`
/// directly.
#[derive(Debug, Clone)]
pub struct VariantView<'a> {
    /// The derived variant id (spec 28 §2); `None` for the shorthand.
    pub id: Option<String>,
    /// How the no-selector pick chose this arm (§4 rule 1's journal
    /// fields).
    pub picked_by: VariantPick,
    /// The picked arm's runtime requirement mirror (the shorthand's
    /// version-level mirror for the single-variant form).
    pub runtime_requirement: Option<&'a RegistryRuntimeRequirement>,
    pub platforms: &'a RegistryPlatforms,
    /// The universal row's sidecar pin (spec 39 §3): the version-level
    /// pin for the shorthand, the arm-level pin for a universal variant.
    pub blksum: Option<&'a BlksumPin>,
}

/// How [`RegistryVersion::resolve_variant`] picked the arm (spec 28 §4
/// rule 1's `source=` journal field).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariantPick {
    /// The shorthand — one variant by construction.
    Shorthand,
    /// The payload's declared `default_variant`.
    Default,
    /// §4 rule 1's fallback: the newest requirement line.
    NewestLine,
    /// A one-arm `variants:` list.
    Only,
}

impl VariantView<'_> {
    /// The declarative host-triplet selection (spec 04 §2): `universal` →
    /// the release's single-`.tfs` rule (no artifact name; the release
    /// ref's own `?sha256=` pin is the digest channel); per-triplet →
    /// `platforms[host]`, `None` when the host triplet is not published.
    pub fn select(&self, host: Platform) -> Option<PlatformSelection<'_>> {
        match self.platforms {
            RegistryPlatforms::Universal => Some(PlatformSelection::Universal),
            RegistryPlatforms::PerTriplet(map) => {
                map.get(&host).map(|e| PlatformSelection::Selected {
                    artifact: e.artifact.as_str(),
                    sha256: e.sha256.as_str(),
                    oci: e.oci.as_deref(),
                    release: e.release.as_ref().map(|r| r.r#ref.as_str()),
                    mirrors: e.mirrors.as_deref(),
                    abi: e.abi.as_deref(),
                })
            }
        }
    }

    /// The triplets this variant is published for (for the named
    /// platform-missing error); empty for universal rows.
    pub fn published_triplets(&self) -> Vec<Platform> {
        match self.platforms {
            RegistryPlatforms::Universal => Vec::new(),
            RegistryPlatforms::PerTriplet(map) => map.keys().copied().collect(),
        }
    }
}

/// spec 28 §2's derived variant id: `(id, line)` where `line` is the
/// ABI line the id carries (`None` for the `universal` variant — it
/// orders below every line-carrying variant in the §4 rule-1 pick).
///
/// - No requirement → `universal`.
/// - `abi:` with no `implementation` → a named error (spec 28 §10's
///   registry-load gate: an abi is per-implementation by construction).
/// - No `abi:` and no `implementation` → `universal` (a pure-language
///   build serves every implementation its requirement admits — the
///   axis does not fork a pure variant).
/// - `implementation` present (with or without the mirror's abi key —
///   the abi is per-triplet by construction, so a multi-platform arm's
///   mirror omits it): the constraint must be the single ABI-line clause
///   `~> X.Y[.0]` → `<engine>-<implementation>-<X.Y>`; anything else
///   cannot canonize → a named error. (A range constraint with an
///   implementation axis but no abi is a pure-language requirement —
///   `universal`.)
pub fn variant_id(req: Option<&RegistryRuntimeRequirement>) -> Result<String, String> {
    variant_key(req).map(|(id, _)| id)
}

fn variant_key(
    req: Option<&RegistryRuntimeRequirement>,
) -> Result<(String, Option<String>), String> {
    let Some(req) = req else {
        return Ok(("universal".to_string(), None));
    };
    match (&req.implementation, &req.abi) {
        (None, Some(_)) => Err(
            "runtime_requirement carries abi with no implementation — an abi is per-implementation by construction"
                .to_string(),
        ),
        (None, None) => Ok(("universal".to_string(), None)),
        (Some(implementation), abi) => {
            match pessimistic_line(&req.constraint) {
                Some(line) => Ok((
                    format!("{}-{}-{}", req.engine, implementation, line),
                    Some(line),
                )),
                // The ABI-line clause is the native lock's shape. With an
                // abi in force anything else is uncanonizable (spec 28 §2's
                // "anything else" rule); without one the row is a
                // pure-language requirement — the universal variant.
                None if abi.is_some() => Err(format!(
                    "runtime_requirement constraint {:?} cannot canonize to a variant id — the variant grammar keys ABI-line builds (\"~> X.Y[.0]\")",
                    req.constraint
                )),
                None => Ok(("universal".to_string(), None)),
            }
        }
    }
}

/// `~> X.Y` / `~> X.Y.0` → `Some("X.Y")` (the ABI line); anything else
/// → `None`.
fn pessimistic_line(constraint: &str) -> Option<String> {
    let rest = constraint.trim().strip_prefix("~>")?.trim();
    let mut parts = rest.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next();
    if parts.next().is_some() {
        return None;
    }
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !numeric(major) || !numeric(minor) {
        return None;
    }
    match patch {
        None => Some(format!("{major}.{minor}")),
        Some("0") => Some(format!("{major}.{minor}")),
        _ => None,
    }
}

/// The platforms-map checks, shared by the shorthand and every variant
/// arm: the release-ref class rules (spec 04 §2, spec 38 §2/§3) and the
/// per-row additive mirrors (spec 38 §7's `oci:`, spec 39 §3's `blksum:`,
/// MINOR 6's shard `release:`). `loc` is the map's key path in error
/// messages (`platforms` for the shorthand, `variants[<id>].platforms`
/// per arm).
fn validate_platforms_map(
    payload_name: &str,
    version: &str,
    loc: &str,
    platforms: &RegistryPlatforms,
    release: &Reference,
) -> Result<(), RegistryError> {
    match (platforms, release) {
        (RegistryPlatforms::PerTriplet(map), Reference::Service { sha256, .. }) => {
            if sha256.is_some() {
                return Err(invalid_entry(format!(
                    "payload '{payload_name}' {version} release.ref carries a ?sha256= pin but platforms is per-triplet — the pins live in platforms[<triplet>].sha256"
                )));
            }
            // An authored empty map is refused at parse (the TripletMap
            // reader); an empty map HERE can only be a row whose platform
            // rows this reader does not know (tebako#1496) — it stays
            // readable and refuses at select time (no eligible platform).
            for (platform, entry) in map {
                if entry.artifact.is_empty() {
                    return Err(invalid_entry(format!(
                        "payload '{payload_name}' {version} {loc}[{platform}].artifact must not be empty"
                    )));
                }
                check_sha256(
                    &format!("payload '{payload_name}' {version} {loc}[{platform}].sha256"),
                    &entry.sha256,
                )?;
            }
        }
        // spec 38 §2/§3: a per-triplet payload published to OCI. The
        // platform rows keep their declarative pins (the sha256 binds
        // the channels — spec 38 §11); the per-triplet TAG derives
        // (<version>-<triplet>, the registry's declarative selection
        // unchanged), so the ref itself must not carry a selector.
        (RegistryPlatforms::PerTriplet(map), Reference::Oci { tag, digest, .. }) => {
            if tag.is_some() || digest.is_some() {
                return Err(invalid_entry(format!(
                    "payload '{payload_name}' {version} release.ref is tfs+oci: with per-triplet platforms but carries a :tag/@digest — the per-triplet tag derives as <version>-<triplet>; name the bare tfs+oci://<host>/<repo>"
                )));
            }
            // An authored empty map is refused at parse (the TripletMap
            // reader); an empty map HERE can only be a row whose platform
            // rows this reader does not know (tebako#1496) — it stays
            // readable and refuses at select time (no eligible platform).
            for (platform, entry) in map {
                if entry.artifact.is_empty() {
                    return Err(invalid_entry(format!(
                        "payload '{payload_name}' {version} {loc}[{platform}].artifact must not be empty"
                    )));
                }
                check_sha256(
                    &format!("payload '{payload_name}' {version} {loc}[{platform}].sha256"),
                    &entry.sha256,
                )?;
            }
        }
        (RegistryPlatforms::PerTriplet(_), _) => {
            return Err(invalid_entry(format!(
                "payload '{payload_name}' {version} has per-triplet platforms but release.ref is not a service release — artifact names only exist on tfs:<service>: releases"
            )));
        }
        (RegistryPlatforms::Universal, _) => {}
    }
    // The additive per-row OCI mirror (spec 38 §7): when spelled it
    // parses as a `tfs+oci:` reference (the row's artifact at its OCI
    // locator — a mirror of resolution fields, never a second
    // authority).
    if let RegistryPlatforms::PerTriplet(map) = platforms {
        for (platform, entry) in map {
            if let Some(oci) = &entry.oci {
                match Reference::parse(oci) {
                    Ok(Reference::Oci { .. }) => {}
                    Ok(_) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].oci is not a tfs+oci: reference"
                        )))
                    }
                    Err(e) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].oci does not parse: {e}"
                        )))
                    }
                }
            }
            if let Some(blksum) = &entry.blksum {
                check_blksum_pin(
                    &format!("payload '{payload_name}' {version} {loc}[{platform}].blksum"),
                    blksum,
                )?;
            }
            // The row's ordered mirrors list (spec 04 §2, MINOR 10):
            // anchored by this entry's own `sha256` (checked above), so
            // the list needs no separate pin.
            if let Some(mirrors) = &entry.mirrors {
                check_mirror_list(
                    &format!("payload '{payload_name}' {version} {loc}[{platform}].mirrors"),
                    mirrors,
                )?;
            }
            // The additive platform-ABI line (spec 05 §5, MINOR 11;
            // tebako#1047): present but empty is a named authoring error
            // (a row that does not know its line omits the key — the
            // compat window is absence, never a blank).
            if let Some(abi) = &entry.abi {
                if abi.trim().is_empty() {
                    return Err(invalid_entry(format!(
                        "payload '{payload_name}' {version} {loc}[{platform}].abi must not be empty — a row without a known platform line omits the key"
                    )));
                }
            }
            // The additive per-row shard release ref (spec 04 §2,
            // MINOR 6; tebako#711): the same grammar discipline as the
            // version-level ref under per-triplet platforms — no
            // `#artifact` (artifact selection belongs to THIS map
            // entry), no `?sha256=` pin (the row's `sha256` key is the
            // digest channel), and a class whose releases carry named
            // artifacts (a shard tag names a service release; OCI rows
            // keep the derived <version>-<triplet> tag on the
            // version-level ref).
            if let Some(row_release) = &entry.release {
                match Reference::parse(&row_release.r#ref) {
                    Ok(Reference::Service {
                        artifact: None,
                        sha256: None,
                        ..
                    }) => {}
                    Ok(Reference::Service {
                        artifact: Some(_), ..
                    }) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].release.ref carries an #artifact — artifact selection belongs to the platforms map entry"
                        )));
                    }
                    Ok(Reference::Service {
                        sha256: Some(_), ..
                    }) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].release.ref carries a ?sha256= pin — the row's sha256 key is the digest channel"
                        )));
                    }
                    Ok(_) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].release.ref is not a service release — artifact names only exist on tfs:<service>: releases"
                        )));
                    }
                    Err(e) => {
                        return Err(invalid_entry(format!(
                            "payload '{payload_name}' {version} {loc}[{platform}].release.ref does not parse: {e}"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The outcome of [`VariantView::select`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlatformSelection<'a> {
    /// Pure-language payload: the release's single `.tfs` asset (spec 04
    /// §1 no-`#` rule), pinned only when the release ref carries
    /// `?sha256=`.
    Universal,
    /// The host triplet's declared artifact + sha256 pin. `oci` mirrors
    /// the artifact's `tfs+oci:` locator (spec 38 §7) — read only when
    /// the book declares `channel: oci`; the sha256 pin binds both
    /// channels. `release` is the row's additive shard release ref
    /// (MINOR 6; tebako#711): when spelled it names the shard tag
    /// carrying THIS row's bytes, winning over the version-level
    /// `release.ref`.
    Selected {
        artifact: &'a str,
        sha256: &'a str,
        oci: Option<&'a str>,
        release: Option<&'a str>,
        /// The entry's ordered fallback locators (spec 04 §2, MINOR
        /// 10) — tried after the primary, held to `sha256`.
        mirrors: Option<&'a [String]>,
        /// The row's platform-ABI line (spec 05 §5, MINOR 11;
        /// tebako#1047) — the download pick's pre-download exclusion
        /// key for native-extension payloads; `None` is the pre-amendment
        /// compat window (unknown, never excluded).
        abi: Option<&'a str>,
    },
}

// ---------------------------------------------------------------------
// The registry reference (spec 04 §2 — exactly one location per form)
// ---------------------------------------------------------------------

/// A parsed registry reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryRef {
    /// `tfs:<svc>:owner/repo[?sha256=<hex>]` — `/tpkg-registry.yaml` at
    /// the DEFAULT branch via the service contents API. The explicit-host
    /// form `tfs+<svc>://host/owner/repo` (spec 37 §4) carries the host;
    /// `None` is the service's canonical SaaS host. The pin (query form,
    /// any class — spec 04 §1) verifies the registry file itself.
    DefaultBranch {
        service: Service,
        /// The explicit host of the `tfs+<svc>://host/…` form (spec 37
        /// §4); `None` on the SaaS forms.
        host: Option<String>,
        owner: String,
        repo: String,
        sha256: Option<String>,
    },
    /// `tfs:<svc>:owner/repo:version#tpkg-registry.yaml` (or the
    /// explicit-host form, spec 37 §4) — the registry file as a release
    /// artifact (pinned-immutable, versioned with its payloads).
    ReleaseArtifact(Reference),
    /// `tfs+git://…#path` — a blob in any git ref/path.
    GitBlob(Reference),
    /// `tfs+https://host/path/tpkg-registry.yaml` — the registry file
    /// itself over plain HTTPS (spec 37 §4: the one new registry
    /// location; artifact refs inside it stay ordinary spec 04
    /// references). The File-like variant over [`Reference::Https`].
    Https(Reference),
    /// `tfs+oci://host/repo[:tag|@sha256:digest]` — the registry index
    /// as a spec 38 §3 registry-class artifact (the third location
    /// form). A tag pull rides the dispatch-time cache's 24 h TTL; a
    /// digest pull is the pinned-immutable form (spec 38 §4).
    Oci(Reference),
    /// `file:///abs/path` — local mirror (tests, air-gapped sites).
    File(Reference),
}

impl RegistryRef {
    /// Parse a registry reference. Anything outside the forms is a named
    /// error listing them — no search, no fallback chain (spec 04 §2;
    /// spec 37 §4's federation refusals ride along by name).
    pub fn parse(input: &str) -> Result<RegistryRef, RegistryError> {
        let bad = |reason: String| RegistryError::BadRef {
            input: input.to_string(),
            reason,
        };
        let input = input.trim();
        for (prefix, service) in [
            ("tfs:github:", Service::Github),
            ("tfs:gitlab:", Service::Gitlab),
            ("tfs:bb:", Service::Bitbucket),
        ] {
            if let Some(rest) = input.strip_prefix(prefix) {
                return parse_service_registry(input, rest, service, None);
            }
        }
        for (prefix, service) in [
            ("tfs+github://", Service::Github),
            ("tfs+gitlab://", Service::Gitlab),
        ] {
            if let Some(rest) = input.strip_prefix(prefix) {
                return parse_hosted_service_registry(input, rest, service);
            }
        }
        // The federation refusals (spec 37 §4) keep their names on the
        // registry path too — BadRef's reason carries the named message.
        for prefix in ["tfs+bb://", "tfs+bitbucket://"] {
            if input.starts_with(prefix) {
                return Err(bad(ReferenceError::UnsupportedService {
                    input: input.to_string(),
                }
                .to_string()));
            }
        }
        if crate::reference::is_ssh_form(input) {
            return Err(bad(ReferenceError::SshTransportUnsupported {
                input: input.to_string(),
            }
            .to_string()));
        }
        if input.starts_with("tfs+git://") {
            let reference = Reference::parse(input).map_err(|e| bad(format!("{e}")))?;
            return match &reference {
                Reference::Git { path: Some(_), .. } => Ok(RegistryRef::GitBlob(reference)),
                Reference::Git { url, .. } => Err(bad(format!(
                    "tfs+git://{url} names a repository, not the registry file — add #path"
                ))),
                _ => unreachable!("tfs+git:// parses as Reference::Git"),
            };
        }
        if input.starts_with("tfs+https://") {
            // The HTTPS registry location (spec 37 §4): the registry file
            // itself over plain HTTPS — the File-like variant.
            let reference = Reference::parse(input).map_err(|e| bad(format!("{e}")))?;
            return Ok(RegistryRef::Https(reference));
        }
        if input.starts_with("tfs+oci://") {
            // The OCI registry location (spec 38 §4): the index as a
            // registry-class artifact, tag- or digest-pulled.
            let reference = Reference::parse(input).map_err(|e| bad(format!("{e}")))?;
            return Ok(RegistryRef::Oci(reference));
        }
        if input.starts_with("file://") {
            let reference = Reference::parse(input).map_err(|e| bad(format!("{e}")))?;
            return Ok(RegistryRef::File(reference));
        }
        Err(bad("no registry form matches".to_string()))
    }

    /// The canonical string form (what `add-registry` stores).
    pub fn as_canonical_string(&self) -> String {
        match self {
            RegistryRef::DefaultBranch {
                service,
                host,
                owner,
                repo,
                sha256,
            } => {
                let base = match host {
                    Some(h) => format!("tfs+{}://{h}/{owner}/{repo}", service.scheme()),
                    None => format!("tfs:{}:{owner}/{repo}", service.scheme()),
                };
                match sha256 {
                    Some(sha) => format!("{base}?sha256={sha}"),
                    None => base,
                }
            }
            RegistryRef::ReleaseArtifact(r)
            | RegistryRef::GitBlob(r)
            | RegistryRef::Https(r)
            | RegistryRef::Oci(r)
            | RegistryRef::File(r) => r.to_string(),
        }
    }

    /// True when resolution needs the network (TEBAKO_OFFLINE gate; only
    /// `file://` mirrors resolve offline).
    pub fn is_remote(&self) -> bool {
        !matches!(self, RegistryRef::File(_))
    }

    /// The pinned-immutable registry forms (spec 38 §4): a digest-pulled
    /// OCI registry is cached forever, never re-fetched — the digest
    /// names the bytes, the TTL is inapplicable.
    pub fn is_digest_pinned(&self) -> bool {
        matches!(
            self,
            RegistryRef::Oci(Reference::Oci {
                digest: Some(_),
                ..
            })
        )
    }
}

impl std::fmt::Display for RegistryRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.as_canonical_string())
    }
}

/// The service forms: `owner/repo` (default branch) vs
/// `owner/repo:version#tpkg-registry.yaml` (release artifact). The split
/// mirrors `parse_service`'s grammar; a version WITHOUT the `#artifact`
/// is a payload reference, not a registry one — named error. `host` is
/// the explicit host of the `tfs+<svc>://host/…` form (spec 37 §4);
/// `None` is the SaaS form. ONE code path — the host is a parameter.
fn parse_service_registry(
    input: &str,
    rest: &str,
    service: Service,
    host: Option<&str>,
) -> Result<RegistryRef, RegistryError> {
    let bad = |reason: String| RegistryError::BadRef {
        input: input.to_string(),
        reason,
    };
    // Strip the fragment and query to see the grammar shape: a `:version`
    // suffix means the release-artifact form, its absence the
    // default-branch form.
    let before_frag = rest.split_once('#').map(|(b, _)| b).unwrap_or(rest);
    let body = before_frag
        .split_once('?')
        .map(|(b, _)| b)
        .unwrap_or(before_frag);
    if body.contains(':') {
        // Versioned form: must parse as a payload reference and carry the
        // #artifact (the registry file's name within the release).
        let reference = Reference::parse(input).map_err(|e| bad(format!("{e}")))?;
        return match &reference {
            Reference::Service {
                artifact: Some(_), ..
            } => Ok(RegistryRef::ReleaseArtifact(reference)),
            Reference::Service { .. } => Err(bad(
                "a versioned registry ref names the registry file as a release artifact: tfs:<service>:owner/repo:version#tpkg-registry.yaml"
                    .to_string(),
            )),
            _ => unreachable!("tfs:<svc>: parses as Reference::Service"),
        };
    }
    // Default-branch form: owner/repo, an optional ?sha256= pin, and no
    // fragment (the file's path is locked — never silently dropped).
    if rest.contains('#') {
        return Err(bad(
            "the default-branch form takes no #fragment — the file is /tpkg-registry.yaml"
                .to_string(),
        ));
    }
    let (body, query) = match rest.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (rest, None),
    };
    let sha256 = crate::reference::parse_exact_pin(input, query).map_err(|e: ReferenceError| {
        RegistryError::BadRef {
            input: input.to_string(),
            reason: e.to_string(),
        }
    })?;
    let Some((owner, repo)) = body.rsplit_once('/') else {
        return Err(bad("missing 'owner/repo' path".to_string()));
    };
    check_component(input, "owner", owner, &['?', '#', ':', '@'])
        .map_err(|e: ReferenceError| bad(e.to_string()))?;
    check_component(input, "repo", repo, &['?', '#', ':', '@'])
        .map_err(|e: ReferenceError| bad(e.to_string()))?;
    Ok(RegistryRef::DefaultBranch {
        service,
        host: host.map(str::to_string),
        owner: owner.to_string(),
        repo: repo.to_string(),
        sha256,
    })
}

/// The explicit-host service forms (spec 37 §4):
/// `tfs+<svc>://host/owner/repo[?sha256=…]` (default branch at a GHE /
/// self-hosted GitLab host) and `…:version#tpkg-registry.yaml` (release
/// artifact). The host splits off at the FIRST '/' — a `host:port` never
/// collides with the grammar-shape detection on the body.
fn parse_hosted_service_registry(
    input: &str,
    rest: &str,
    service: Service,
) -> Result<RegistryRef, RegistryError> {
    let bad = |reason: String| RegistryError::BadRef {
        input: input.to_string(),
        reason,
    };
    let Some((host, body)) = rest.split_once('/') else {
        return Err(bad(format!(
            "missing 'owner/repo' path — the form is tfs+{}://host/owner/repo[:version#tpkg-registry.yaml]",
            service.scheme()
        )));
    };
    check_component(input, "host", host, &['?', '#', '@'])
        .map_err(|e: ReferenceError| bad(e.to_string()))?;
    parse_service_registry(input, body, service, Some(host))
}

// ---------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------

/// The registry document's fixed name inside a library directory (spec 37
/// §2; the guides' `file:///opt/my-library` form).
pub const REGISTRY_DOCUMENT_NAME: &str = "tpkg-registry.yaml";

/// A `file://` registry ref that names a DIRECTORY resolves to the registry
/// document inside it (tebako#916): a library is a directory by design, the
/// document's name there is fixed, and the guide's first command is
/// `tebako add-registry file:///opt/my-library`. A path that is not a
/// directory — a file, or one that does not exist — is returned as written,
/// so a missing file's error still names exactly what was tried.
fn reference_in_directory(reference: &Reference) -> Reference {
    let Reference::File { path, sha256 } = reference else {
        return reference.clone();
    };
    let p = std::path::Path::new(path);
    if !p.is_dir() {
        return reference.clone();
    }
    Reference::File {
        path: p
            .join(REGISTRY_DOCUMENT_NAME)
            .to_string_lossy()
            .into_owned(),
        sha256: sha256.clone(),
    }
}

impl<T: Transport> Fetcher<T> {
    /// tebako#980: the git-transport URL for a DefaultBranch registry
    /// read, when the read may ride it. Some only for an ANONYMOUS read of
    /// the SaaS github shape with the `git` feature built in: the git
    /// protocol's fetch of the default-branch HEAD is push-fresh (refs
    /// move atomically at push — the raw-CDN staleness that rules out
    /// raw.githubusercontent.com does not exist on it) and spends no
    /// api.github.com budget (60 req/h unauthenticated, routinely
    /// exhausted on shared-egress machines — the pkg's detached seed runs
    /// exactly such a read as root). Credentialed reads keep the contents
    /// API: the authed budget is high, private registries answer nowhere
    /// else, and custom hosts speak the adapter's api/v3 base. Not a
    /// fallback chain — a transport selection made once per read (spec 04
    /// §2's one-location rule is about the document's location, which is
    /// unchanged: the repo's default branch HEAD).
    fn git_registry_url(
        &self,
        service: Service,
        host: &Option<String>,
        owner: &str,
        repo: &str,
        alias: Option<&str>,
    ) -> Option<String> {
        #[cfg(not(feature = "git"))]
        {
            let _ = (service, host, owner, repo, alias);
            None
        }
        #[cfg(feature = "git")]
        {
            if service != Service::Github || host.is_some() {
                return None;
            }
            // Ask about the URL the API read would hit: the ambient
            // github token attaches to api.github.com only, so a present
            // token keeps the API path (its budget is high and private
            // registries need it). And a registry whose DECLARED
            // credential's env var is unset (`looked_for: Some(_)`) keeps
            // the API path too — that read is supposed to fail closed
            // with the named CredentialRequired, not to retry anonymous
            // over git (tebako#981's credentials e2e). Only the genuinely
            // anonymous read moves.
            let api_url = format!("https://api.github.com/repos/{owner}/{repo}");
            let anonymous = matches!(
                self.effective_book()
                    .decide(alias, &api_url, Some(Service::Github)),
                crate::credentials::Decision::Anonymous { looked_for: None }
            );
            anonymous.then(|| format!("github.com/{owner}/{repo}"))
        }
    }

    /// Fetch the registry file a [`RegistryRef`] names (spec 04 §2).
    /// `TEBAKO_OFFLINE=1`: only `file://` mirrors resolve — anything
    /// remote is the named hard error (spec 05 §4).
    pub fn fetch_registry(&self, r: &RegistryRef) -> Result<Vec<u8>, ResolveError> {
        if r.is_remote() && crate::cache::offline() {
            return Err(ResolveError::Offline {
                what: format!("registry {r}"),
            });
        }
        // The tier-1 key (spec 37 §5): the registry-file fetch matches
        // its OWN registry's alias — the book's ref reverse-lookup.
        let alias = self.effective_book().alias_of(&r.as_canonical_string());
        match r {
            RegistryRef::DefaultBranch {
                service,
                host,
                owner,
                repo,
                sha256,
            } => {
                let bytes =
                    match self.git_registry_url(*service, host, owner, repo, alias.as_deref()) {
                        // The same default-branch HEAD, read over the git
                        // protocol — the document's location is unchanged;
                        // only the transport moves (tebako#980). Without the
                        // git feature (the bootstrap's build shape) this arm
                        // compiles out and every read keeps the adapter path.
                        #[cfg(feature = "git")]
                        Some(url) => match &self.git_reader {
                            Some(reader) => reader(&url, None, crate::adapters::REGISTRY_FILE)?,
                            None => {
                                crate::git::fetch_blob(&url, None, crate::adapters::REGISTRY_FILE)?
                            }
                        },
                        _ => {
                            let scoped = self.scoped_transport(
                                alias.as_deref(),
                                Some(*service),
                                host.clone(),
                            );
                            crate::adapters::adapter_for_host(*service, host.as_deref())?
                                .registry_file(&scoped, owner, repo)?
                        }
                    };
                if let Some(expected) = sha256 {
                    let actual = crate::fetch::sha256_hex(&bytes);
                    if &actual != expected {
                        return Err(ResolveError::Sha256Mismatch {
                            origin: r.as_canonical_string(),
                            expected: expected.clone(),
                            actual,
                        });
                    }
                }
                Ok(bytes)
            }
            // tebako#916: a `file://` ref naming a directory is the
            // registry document inside it.
            RegistryRef::File(reference) => {
                let resolved = reference_in_directory(reference);
                Ok(self.fetch_scoped(&resolved, alias.as_deref())?.bytes)
            }
            RegistryRef::ReleaseArtifact(reference)
            | RegistryRef::GitBlob(reference)
            | RegistryRef::Https(reference) => {
                Ok(self.fetch_scoped(reference, alias.as_deref())?.bytes)
            }
            RegistryRef::Oci(reference) => {
                #[cfg(feature = "oci")]
                {
                    let (bytes, _origin) = crate::oci::fetch_registry_file(
                        &self.transport,
                        reference,
                        alias.as_deref(),
                    )?;
                    Ok(bytes)
                }
                #[cfg(not(feature = "oci"))]
                {
                    let _ = reference;
                    Err(ResolveError::OciAdapterDisabled {
                        reference: r.as_canonical_string(),
                    })
                }
            }
        }
    }

    /// Fetch and parse the registry a [`RegistryRef`] names.
    pub fn resolve_registry(&self, r: &RegistryRef) -> Result<Registry, ResolveError> {
        let bytes = self.fetch_registry(r)?;
        let text = String::from_utf8(bytes).map_err(|e| RegistryError::Yaml {
            reason: format!("{e} decoding the registry file"),
        })?;
        Ok(Registry::from_yaml(&text)?)
    }

    /// [`fetch_registry`] plus, for an OCI registry ref, the manifest
    /// digest the bytes were pulled under (spec 38 §4's dispatch-cache
    /// sidecar — the digest flows out of the pull's own digest-pinned
    /// origin, never a second manifest read; `None` for non-OCI refs).
    pub fn fetch_registry_with_oci_digest(
        &self,
        r: &RegistryRef,
    ) -> Result<(Vec<u8>, Option<String>), ResolveError> {
        let RegistryRef::Oci(reference) = r else {
            return Ok((self.fetch_registry(r)?, None));
        };
        #[cfg(feature = "oci")]
        {
            if crate::cache::offline() {
                return Err(ResolveError::Offline {
                    what: format!("registry {r}"),
                });
            }
            let alias = self.effective_book().alias_of(&r.as_canonical_string());
            let (bytes, origin) =
                crate::oci::fetch_registry_file(&self.transport, reference, alias.as_deref())?;
            let digest = match Reference::parse(&origin) {
                Ok(Reference::Oci { digest, .. }) => digest,
                _ => None,
            };
            Ok((bytes, digest))
        }
        #[cfg(not(feature = "oci"))]
        {
            let _ = reference;
            Err(ResolveError::OciAdapterDisabled {
                reference: r.as_canonical_string(),
            })
        }
    }

    /// spec 38 §4's re-serve check: the manifest digest an OCI registry
    /// ref resolves to right now (None for non-OCI refs) — the dispatch
    /// cache compares it against the digest recorded at fetch time and
    /// re-serves the cached bytes when they agree, saving the blob pull.
    pub fn oci_manifest_digest(&self, r: &RegistryRef) -> Result<Option<String>, ResolveError> {
        #[cfg(feature = "oci")]
        {
            let RegistryRef::Oci(reference) = r else {
                return Ok(None);
            };
            let alias = self.effective_book().alias_of(&r.as_canonical_string());
            crate::oci::resolve_manifest_digest(&self.transport, reference, alias.as_deref())
                .map(Some)
        }
        #[cfg(not(feature = "oci"))]
        {
            let _ = r;
            Ok(None)
        }
    }
}

// ---------------------------------------------------------------------
// The chase (spec 04 §2a, tebako#1100): `packages:` rows resolve one
// bounded hop
// ---------------------------------------------------------------------

/// One chased hop's outcome. A hop is ONE row's `registry:` reference,
/// fetched once (a registry two rows name is fetched once) and probed
/// for the payload name that missed in the chasing registry.
#[derive(Debug, Clone, PartialEq)]
pub enum ChaseHop {
    /// The chased registry fetched and carries the payload — the
    /// resolution hit. `registry_ref` is the row's reference as
    /// authored; the payload is the chased document's own row.
    Hit {
        registry_ref: String,
        payload: RegistryPayload,
    },
    /// The chased registry fetched but does not carry the payload.
    Miss { registry_ref: String },
    /// The chased registry failed to fetch or parse — soft, never
    /// silent (spec 04 §2a): the rest of the chase proceeds, and the
    /// miss report names this ref with its `reason`.
    Failed {
        registry_ref: String,
        reason: String,
    },
    /// The chased registry carries its own `packages:` rows — INERT by
    /// the one-hop bound: recorded (the journal line), never followed.
    /// The payload probe of the SAME document already happened — this
    /// marker rides alongside a Hit or a Miss, never replaces one.
    NestedInert { registry_ref: String, rows: usize },
}

/// What a chase did: the ordered hop outcomes of one payload-name chase.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChaseReport {
    pub hops: Vec<ChaseHop>,
}

impl ChaseReport {
    /// True when no hop ran (the chasing registry carries no
    /// `packages:` rows — the pre-chase shape).
    pub fn is_empty(&self) -> bool {
        self.hops.is_empty()
    }

    /// The hits — (the row's registry ref, the chased payload row).
    pub fn hits(&self) -> impl Iterator<Item = (&str, &RegistryPayload)> {
        self.hops.iter().filter_map(|h| match h {
            ChaseHop::Hit {
                registry_ref,
                payload,
            } => Some((registry_ref.as_str(), payload)),
            _ => None,
        })
    }

    /// The chased registries by name for the miss listing (spec 04 §2a:
    /// an overall miss is the same named miss as before, extended to
    /// list every chased registry, each failed hop with its reason).
    pub fn chased_listing(&self) -> String {
        let mut lines = Vec::new();
        for hop in &self.hops {
            match hop {
                ChaseHop::Hit { registry_ref, .. } | ChaseHop::Miss { registry_ref } => {
                    lines.push(format!("    - {registry_ref}"))
                }
                ChaseHop::Failed {
                    registry_ref,
                    reason,
                } => lines.push(format!("    - {registry_ref} (chase failed: {reason})")),
                ChaseHop::NestedInert { .. } => {}
            }
        }
        lines.join("\n")
    }

    /// One journal line per hop (`event=registry-chase` — spec 04 §2a:
    /// the journal records every hop). The caller owns the journal.
    pub fn journal_lines(&self, primary_ref: &str, name: &str) -> Vec<String> {
        self.hops
            .iter()
            .map(|hop| {
                let (outcome, registry_ref, detail) = match hop {
                    ChaseHop::Hit { registry_ref, .. } => ("hit", registry_ref.as_str(), ""),
                    ChaseHop::Miss { registry_ref } => ("miss", registry_ref.as_str(), ""),
                    ChaseHop::Failed {
                        registry_ref,
                        reason,
                    } => ("failed", registry_ref.as_str(), reason.as_str()),
                    ChaseHop::NestedInert { registry_ref, rows } => {
                        return format!(
                            "event=registry-chase primary={primary_ref} chased={registry_ref} name={name} outcome=nested-inert rows={rows}"
                        );
                    }
                };
                let suffix = if detail.is_empty() {
                    String::new()
                } else {
                    format!(" reason={detail}")
                };
                format!(
                    "event=registry-chase primary={primary_ref} chased={registry_ref} name={name} outcome={outcome}{suffix}"
                )
            })
            .collect()
    }
}

/// Chase a chasing registry's `packages:` rows for the payload `name`
/// that missed in it (spec 04 §2a): each row's `registry:` resolves
/// exactly ONE bounded hop — fetched through the caller's `fetch`
/// (the install path's fetcher, the shim's dispatch cache — the same
/// machinery any registry document rides) and probed for `name`.
///
/// The walk:
///
/// - rows chase in document order; a registry two rows name fetches once;
/// - a row naming the chasing registry itself (canonical equality) is
///   the hard `ChaseCycle` refusal — a malformation, never a miss;
/// - a hop that fails to fetch or parse is recorded soft (`Failed`) and
///   the rest of the chase proceeds;
/// - a chased document's own `packages:` rows are INERT (`NestedInert`,
///   journaled) — never followed, so the graph can never loop.
///
/// `primary_ref` is the chasing registry's canonical reference (the
/// cycle check's comparison and the journal's `primary=`).
pub fn chase_packages(
    primary_ref: &str,
    primary: &Registry,
    name: &str,
    mut fetch: impl FnMut(&str) -> Result<Registry, String>,
) -> Result<ChaseReport, ResolveError> {
    let mut report = ChaseReport::default();
    let mut fetched: Vec<String> = Vec::new();
    for row in &primary.packages {
        let canonical = match RegistryRef::parse(&row.registry) {
            Ok(r) => r.as_canonical_string(),
            Err(e) => {
                // from_yaml's producer gate refuses unparsable refs, so
                // this is unreachable from a validated registry — the
                // soft arm keeps a hand-built model honest.
                report.hops.push(ChaseHop::Failed {
                    registry_ref: row.registry.clone(),
                    reason: format!("the row's registry ref does not parse: {e}"),
                });
                continue;
            }
        };
        if canonical == primary_ref {
            return Err(ResolveError::ChaseCycle {
                registry: primary_ref.to_string(),
                row: row.registry.clone(),
            });
        }
        if fetched.iter().any(|seen| seen == &canonical) {
            continue;
        }
        fetched.push(canonical);
        let registry = match fetch(&row.registry) {
            Ok(registry) => registry,
            Err(reason) => {
                report.hops.push(ChaseHop::Failed {
                    registry_ref: row.registry.clone(),
                    reason,
                });
                continue;
            }
        };
        report.hops.push(match registry.payload(name) {
            Some(payload) => ChaseHop::Hit {
                registry_ref: row.registry.clone(),
                payload: payload.clone(),
            },
            None => ChaseHop::Miss {
                registry_ref: row.registry.clone(),
            },
        });
        if !registry.packages.is_empty() {
            report.hops.push(ChaseHop::NestedInert {
                registry_ref: row.registry.clone(),
                rows: registry.packages.len(),
            });
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tebako#916: the guides' first command is
    /// `tebako add-registry file:///opt/my-library`, and a library is a
    /// directory — the fetch resolves the document inside it instead of
    /// handing the directory to the reader (`Is a directory (os error 21)`).
    #[test]
    fn a_directory_registry_ref_resolves_its_document() {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-registry-dir-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(REGISTRY_DOCUMENT_NAME),
            "schema_version: 1\npayloads: []\n",
        )
        .unwrap();

        // `file_url` owns the RFC 8089 spelling — three slashes when the
        // path is a Windows drive path (`file:///C:/…`), two on POSIX.
        // Building it by hand with `file://{display}` produced
        // `file://C:\…`, which the grammar refuses by name, and only the
        // windows leg could see it.
        let r = RegistryRef::parse(&tebako_http::file_url(&dir)).unwrap();
        let bytes = Fetcher::new()
            .fetch_registry(&r)
            .expect("a directory ref resolves its document");
        assert!(
            String::from_utf8_lossy(&bytes).contains("schema_version"),
            "read the document, not the directory"
        );

        // An empty directory still fails, and the error names the document
        // it looked for — never a bare "Is a directory".
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let r = RegistryRef::parse(&tebako_http::file_url(&empty)).unwrap();
        let err = Fetcher::new().fetch_registry(&r).unwrap_err();
        assert!(err.to_string().contains(REGISTRY_DOCUMENT_NAME), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// tebako#980: the anonymous SaaS-github registry read selects the git
    /// transport (push-fresh, no api.github.com budget); credentialed
    /// reads, custom hosts and other services keep the contents-API path.
    #[test]
    fn the_anonymous_github_registry_read_selects_the_git_transport() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // The ambient github token must not leak into the decision (CI
        // runners export GITHUB_TOKEN) — pin it absent, then present.
        let saved: Vec<(&str, Option<String>)> =
            ["TEBAKO_GITHUB_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"]
                .iter()
                .map(|k| (*k, std::env::var(k).ok()))
                .collect();
        std::env::remove_var("TEBAKO_GITHUB_TOKEN");
        std::env::remove_var("GITHUB_TOKEN");
        std::env::remove_var("GH_TOKEN");

        let f = Fetcher::new();
        assert_eq!(
            f.git_registry_url(Service::Github, &None, "acme", "widgets", None)
                .as_deref(),
            Some("github.com/acme/widgets")
        );
        // A custom host keeps the API path (the adapter's api/v3 base).
        assert!(f
            .git_registry_url(
                Service::Github,
                &Some("ghe.example.com".to_string()),
                "acme",
                "widgets",
                None
            )
            .is_none());
        // A non-github service keeps its own adapter.
        assert!(f
            .git_registry_url(Service::Gitlab, &None, "acme", "widgets", None)
            .is_none());

        // A credentialed read keeps the API path: the ambient github token
        // attaches to api.github.com and moves the decision off anonymous.
        std::env::set_var("GITHUB_TOKEN", "ci-token");
        assert!(f
            .git_registry_url(Service::Github, &None, "acme", "widgets", None)
            .is_none());

        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }

    const EXAMPLE: &str = r#"
schema_version: 1
payloads:
  - name: metanorma
    kind: app
    versions:
      - version: 1.2.3
        platforms:
          x86_64-linux-gnu:
            artifact: metanorma-1.2.3-linux-gnu-x86_64.tfs
            sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
          aarch64-macos:
            artifact: metanorma-1.2.3-macos-arm64.tfs
            sha256: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        release: {ref: tfs:github:metanorma/metanorma:1.2.3}
        signature: {keyid: "0123456789abcdef", asc: "metanorma-1.2.3-macos-arm64.tfs.asc"}
        runtime_requirement: {engine: ruby, constraint: "~> 3.3.0"}
        entrypoints: [metanorma]
    default: 1.2.3
  - name: pure-tool
    kind: app
    versions:
      - version: 2.0
        platforms: universal
        release: {ref: tfs:github:acme/pure-tool:2.0}
        entrypoints: [pure-tool]
"#;

    #[test]
    fn a_registry_without_schema_version_is_the_era_1_refusal() {
        // spec 18 C8/S46: missing schema_version is pre-era — "republish
        // the registry", never a silent default.
        let err = Registry::from_yaml("payloads: []\n").unwrap_err();
        assert!(matches!(err, RegistryError::PreEra));
        let msg = err.to_string();
        assert!(msg.contains("pre-era"), "{msg}");
        assert!(msg.contains("republish the registry"), "{msg}");
        // an explicit null is the same absence
        let err = Registry::from_yaml("schema_version: null\npayloads: []\n").unwrap_err();
        assert!(matches!(err, RegistryError::PreEra));
    }

    #[test]
    fn an_empty_document_is_never_the_pre_era_refusal() {
        // tebako#1245: the over-1 MB contents answer is an empty body.
        for text in ["", "\n", "  \n\t\n"] {
            let err = Registry::from_yaml(text).unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("empty"), "{msg}");
            assert!(!msg.contains("pre-era"), "{msg}");
        }
    }

    #[test]
    fn unknown_platform_keys_are_skipped_not_fatal() {
        // tebako#1496: a registry published by a NEWER tebako naming a
        // platform triplet this build does not know must not fail the
        // whole parse — the known rows of the row, and the rest of the
        // registry, stay readable.
        let whole = "a".repeat(64);
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          aarch64-macos:\n            artifact: a.tfs\n            sha256: \"{whole}\"\n          riscv64-linux-gnu:\n            artifact: r.tfs\n            sha256: \"{whole}\"\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n  - name: y\n    kind: app\n    versions:\n      - version: 2.0\n        platforms: universal\n        release: {{ref: tfs:github:o/y:2.0}}\n        entrypoints: [y]\n"
        );
        let registry = Registry::from_yaml(&yaml).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let Some(RegistryPlatforms::PerTriplet(map)) = &v.platforms else {
            panic!("per-triplet platforms");
        };
        assert_eq!(map.len(), 1);
        assert_eq!(map[&Platform::Aarch64Macos].artifact, "a.tfs");
        // the rest of the registry is untouched
        assert!(registry.payload("y").is_some());

        // a row whose platforms this CLI knows NONE of still parses (the
        // empty map) — the no-eligible-platform refusal lives at select
        // time, not at parse time
        let unknown_only = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          riscv64-linux-gnu:\n            artifact: r.tfs\n            sha256: \"{whole}\"\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n"
        );
        let registry = Registry::from_yaml(&unknown_only).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let Some(RegistryPlatforms::PerTriplet(map)) = &v.platforms else {
            panic!("per-triplet platforms");
        };
        assert!(map.is_empty());

        // an AUTHORED empty map is still the named producer-gate refusal
        let empty = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: {{}}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n"
        );
        let err = Registry::from_yaml(&empty).unwrap_err();
        assert!(err.to_string().contains("platforms map is empty"), "{err}");

        // an unknown field on a known row stays tolerated (additive rows)
        let additive = yaml.replace(
            "artifact: a.tfs",
            "artifact: a.tfs\n            future_field: 1",
        );
        let registry = Registry::from_yaml(&additive).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let Some(RegistryPlatforms::PerTriplet(map)) = &v.platforms else {
            panic!("per-triplet platforms");
        };
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn a_newer_schema_major_is_the_upgrade_refusal() {
        // spec 18 C8/S45.
        let err = Registry::from_yaml("schema_version: 99\npayloads: []\n").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("schema_version 99"), "{msg}");
        assert!(msg.contains("speaks (1)"), "{msg}");
        assert!(msg.contains("upgrade tebako"), "{msg}");
        // distinct from the era-1 message class
        assert!(!msg.contains("pre-era"), "{msg}");
    }

    #[test]
    fn model_round_trips_the_spec_example() {
        let registry = Registry::from_yaml(EXAMPLE).unwrap();
        assert_eq!(registry.schema_version, Some(1));
        assert_eq!(registry.payloads.len(), 2);

        let m = registry.payload("metanorma").unwrap();
        assert_eq!(m.kind, PayloadKind::App);
        assert_eq!(m.default.as_deref(), Some("1.2.3"));
        let v = m.default_version().unwrap();
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(view.id, None);
        assert_eq!(view.picked_by, VariantPick::Shorthand);
        assert_eq!(
            view.select(Platform::Aarch64Macos),
            Some(PlatformSelection::Selected {
                artifact: "metanorma-1.2.3-macos-arm64.tfs",
                sha256: &"b".repeat(64),
                oci: None,
                release: None,
                mirrors: None,
                abi: None,
            })
        );
        assert_eq!(
            view.select(Platform::X86_64LinuxGnu),
            Some(PlatformSelection::Selected {
                artifact: "metanorma-1.2.3-linux-gnu-x86_64.tfs",
                sha256: &"a".repeat(64),
                oci: None,
                release: None,
                mirrors: None,
                abi: None,
            })
        );
        // a triplet the registry does not publish → None (the caller's
        // named error lists published_triplets)
        assert_eq!(view.select(Platform::X86_64WindowsUcrt), None);
        assert_eq!(
            view.published_triplets(),
            vec![Platform::Aarch64Macos, Platform::X86_64LinuxGnu]
        );
        assert_eq!(v.signature.as_ref().unwrap().keyid, "0123456789abcdef");

        let p = registry.payload("pure-tool").unwrap();
        let v = &p.versions[0];
        assert!(matches!(v.platforms, Some(RegistryPlatforms::Universal)));
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(
            view.select(Platform::X86_64WindowsUcrt),
            Some(PlatformSelection::Universal)
        );
        assert!(p.default_version().is_none());

        // round-trip identity
        let yaml = registry.to_yaml().unwrap();
        let again = Registry::from_yaml(&yaml).unwrap();
        assert_eq!(registry, again);
    }

    #[test]
    fn the_blksum_pin_round_trips_and_torn_pins_are_named() {
        // spec 39 §3's additive row field: the pin anchoring an
        // artifact's `<image>.blksum.json` sidecar — per-triplet rows
        // carry it in the platforms map entry, a universal row at the
        // version level (exactly one location per form).
        let whole = "a".repeat(64);
        let pin_sha = "c".repeat(64);
        let per_triplet = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          aarch64-macos:\n            artifact: a.tfs\n            sha256: \"{whole}\"\n            blksum: {{filename: a.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n"
        );
        let registry = Registry::from_yaml(&per_triplet).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        assert!(v.blksum.is_none());
        let Some(RegistryPlatforms::PerTriplet(map)) = &v.platforms else {
            panic!("per-triplet platforms");
        };
        let pin = map[&Platform::Aarch64Macos].blksum.as_ref().unwrap();
        assert_eq!(pin.filename, "a.tfs.blksum.json");
        assert_eq!(pin.sha256, pin_sha);
        // round-trip identity with the pin present
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        let universal = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        blksum: {{filename: x-1.0.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n"
        );
        let registry = Registry::from_yaml(&universal).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let pin = v.blksum.as_ref().unwrap();
        assert_eq!(pin.filename, "x-1.0.tfs.blksum.json");
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        // Torn pins are named errors — the loud "blksum-missing" eager
        // fallback (spec 39 §3) applies to an ABSENT pin, never a
        // broken one.
        let bad_sha = per_triplet.replace(&pin_sha, "zz23");
        let err = Registry::from_yaml(&bad_sha).unwrap_err();
        assert!(
            err.to_string()
                .contains("platforms[aarch64-macos].blksum.sha256 must be 64 lowercase hex"),
            "{err}"
        );
        let empty_name = per_triplet.replace("filename: a.tfs.blksum.json", "filename: \"\"");
        let err = Registry::from_yaml(&empty_name).unwrap_err();
        assert!(
            err.to_string()
                .contains("blksum.filename must not be empty"),
            "{err}"
        );
        // A pin missing a required half inside the platforms map fails
        // at the untagged platforms parse — the same named YAML refusal
        // a missing `artifact`/`sha256` key produces there.
        let missing_half = per_triplet.replace(&format!(", sha256: \"{pin_sha}\"",), "");
        let err = Registry::from_yaml(&missing_half).unwrap_err();
        assert!(matches!(err, RegistryError::Yaml { .. }), "{err}");
        let torn_universal = universal.replace(
            &format!("filename: x-1.0.tfs.blksum.json, sha256: \"{pin_sha}\""),
            "filename: x-1.0.tfs.blksum.json",
        );
        let err = Registry::from_yaml(&torn_universal).unwrap_err();
        assert!(err.to_string().contains("sha256"), "{err}");
        // The version-level spelling on a per-triplet row duplicates the
        // platforms map's job — refused by name.
        let misplaced = per_triplet.replace(
            "        release:",
            &format!("        blksum: {{filename: a.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n        release:"),
        );
        let err = Registry::from_yaml(&misplaced).unwrap_err();
        assert!(
            err.to_string()
                .contains("per-triplet pins live in platforms[<triplet>].blksum"),
            "{err}"
        );
    }

    #[test]
    fn the_row_mirrors_list_round_trips_and_bad_lists_are_named() {
        // spec 04 §2's additive mirrors list (MINOR 10): ordered fallback
        // locators held to the row's sha256 — one location per form (the
        // version level on a universal shorthand row, the platforms map
        // entry on a per-triplet row).
        let whole = "a".repeat(64);
        let per_triplet = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          aarch64-macos:\n            artifact: a.tfs\n            sha256: \"{whole}\"\n            mirrors:\n              - tfs:gitlab:o/x:1.0#a.tfs\n              - https://mirror.example/a.tfs?sha256={whole}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n"
        );
        let registry = Registry::from_yaml(&per_triplet).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let Some(RegistryPlatforms::PerTriplet(map)) = &v.platforms else {
            panic!("per-triplet platforms");
        };
        let mirrors = map[&Platform::Aarch64Macos].mirrors.as_ref().unwrap();
        assert_eq!(mirrors.len(), 2);
        assert_eq!(mirrors[0], "tfs:gitlab:o/x:1.0#a.tfs");
        // round-trip identity with the list present
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        // A universal row pins only through its ref; the list is valid
        // exactly when that pin exists.
        let universal = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: tfs:github:o/x:1.0?sha256={whole}}}\n        mirrors:\n          - tfs:gitlab:o/x:1.0#x-1.0.tfs\n        entrypoints: [x]\n"
        );
        let registry = Registry::from_yaml(&universal).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        assert_eq!(v.mirrors.as_ref().unwrap().len(), 1);
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        let unpinned = universal.replace(&format!("?sha256={whole}"), "");
        let err = Registry::from_yaml(&unpinned).unwrap_err();
        assert!(err.to_string().contains("carries no ?sha256= pin"), "{err}");

        // The version-level spelling on a per-triplet row duplicates the
        // platforms map's job — refused by name.
        let misplaced = per_triplet.replace(
            "        release:",
            "        mirrors:\n          - tfs:gitlab:o/x:1.0#a.tfs\n        release:",
        );
        let err = Registry::from_yaml(&misplaced).unwrap_err();
        assert!(
            err.to_string()
                .contains("per-triplet lists live in platforms[<triplet>].mirrors"),
            "{err}"
        );

        // An unparsable member is a producer-gate refusal, never skipped.
        let unparsable = per_triplet.replace("tfs:gitlab:o/x:1.0#a.tfs", "not a reference");
        let err = Registry::from_yaml(&unparsable).unwrap_err();
        assert!(err.to_string().contains("does not parse"), "{err}");

        // An empty list is meaningless — name it.
        let empty = per_triplet.replace(
            "            mirrors:\n              - tfs:gitlab:o/x:1.0#a.tfs\n              - https://mirror.example/a.tfs?sha256=",
            "            mirrors: []\n            #",
        );
        let err = Registry::from_yaml(&empty).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("lists no mirrors") || matches!(err, RegistryError::Yaml { .. }),
            "{text}"
        );
    }

    #[test]
    fn the_per_row_shard_release_ref_round_trips_and_torn_refs_are_named() {
        // spec 04 §2 (MINOR 6; tebako#711): a version line unioning rows
        // from several per-platform shard tags carries the serving tag on
        // the ROW — the version-level ref cannot name the tag a given
        // row's bytes come from.
        let whole = "a".repeat(64);
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: 4.0.7-0.17.1\n        platforms:\n          aarch64-macos:\n            artifact: tebako-runtime-0.17.1-ruby-4.0-aarch64-macos.tfs\n            sha256: \"{whole}\"\n            release: {{ref: tfs:github:o/ruby:v0.17.1-ruby4.0-macos}}\n          x86_64-linux-gnu:\n            artifact: tebako-runtime-0.17.1-ruby-4.0-x86_64-linux-gnu.tfs\n            sha256: \"{whole}\"\n        release: {{ref: tfs:github:o/ruby:v0.17.1}}\n"
        );
        let registry = Registry::from_yaml(&yaml).unwrap();
        let v = registry
            .payload("ruby")
            .unwrap()
            .version("4.0.7-0.17.1")
            .unwrap();
        let view = v.resolve_variant(None).unwrap();
        // the shard row flows its own ref …
        assert_eq!(
            view.select(Platform::Aarch64Macos),
            Some(PlatformSelection::Selected {
                artifact: "tebako-runtime-0.17.1-ruby-4.0-aarch64-macos.tfs",
                sha256: &whole,
                oci: None,
                release: Some("tfs:github:o/ruby:v0.17.1-ruby4.0-macos"),
                mirrors: None,
                abi: None,
            })
        );
        // … and the unsharded row flows None (the version-level ref
        // serves it).
        assert_eq!(
            view.select(Platform::X86_64LinuxGnu),
            Some(PlatformSelection::Selected {
                artifact: "tebako-runtime-0.17.1-ruby-4.0-x86_64-linux-gnu.tfs",
                sha256: &whole,
                oci: None,
                release: None,
                mirrors: None,
                abi: None,
            })
        );
        // round-trip identity with the field present
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        // Torn spellings are named errors, never silently ignored.
        for (mutated, needle) in [
            (
                yaml.replace("tfs:github:o/ruby:v0.17.1-ruby4.0-macos", "bogus"),
                "platforms[aarch64-macos].release.ref does not parse",
            ),
            (
                yaml.replace(
                    "tfs:github:o/ruby:v0.17.1-ruby4.0-macos",
                    "tfs:github:o/ruby:v0.17.1-ruby4.0-macos#a.tfs",
                ),
                "carries an #artifact",
            ),
            (
                yaml.replace(
                    "tfs:github:o/ruby:v0.17.1-ruby4.0-macos",
                    &format!("tfs:github:o/ruby:v0.17.1-ruby4.0-macos?sha256={whole}"),
                ),
                "carries a ?sha256= pin",
            ),
            (
                yaml.replace("tfs:github:o/ruby:v0.17.1-ruby4.0-macos", "file:///m/a.tfs"),
                "not a service release",
            ),
        ] {
            let err = Registry::from_yaml(&mutated).unwrap_err();
            assert!(
                err.to_string().contains(needle),
                "expected '{needle}' in: {err}"
            );
        }
    }

    #[test]
    fn the_per_triplet_abi_line_round_trips_and_an_empty_one_is_named() {
        // spec 05 §5 (registry MINOR 11; tebako#1047): a kind:runtime
        // row's per-triplet platform entry carries the platform line its
        // artifact was built against; the selection flows it to the
        // download pick's pre-download exclusion. Absence is the compat
        // window (None); present-but-empty is a named authoring error.
        let whole = "a".repeat(64);
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: 4.0.7-0.17.13\n        platforms:\n          aarch64-macos:\n            artifact: tebako-runtime-0.17.13-ruby-4.0-aarch64-macos.tfs\n            sha256: \"{whole}\"\n            abi: arm64-darwin-24\n          x86_64-linux-gnu:\n            artifact: tebako-runtime-0.17.13-ruby-4.0-x86_64-linux-gnu.tfs\n            sha256: \"{whole}\"\n        release: {{ref: tfs:github:o/ruby:v0.17.13}}\n"
        );
        let registry = Registry::from_yaml(&yaml).unwrap();
        let v = registry
            .payload("ruby")
            .unwrap()
            .version("4.0.7-0.17.13")
            .unwrap();
        let view = v.resolve_variant(None).unwrap();
        // the carrying row flows its line …
        assert_eq!(
            view.select(Platform::Aarch64Macos),
            Some(PlatformSelection::Selected {
                artifact: "tebako-runtime-0.17.13-ruby-4.0-aarch64-macos.tfs",
                sha256: &whole,
                oci: None,
                release: None,
                mirrors: None,
                abi: Some("arm64-darwin-24"),
            })
        );
        // … and the omitting row flows None — the pre-MINOR-11 compat
        // window, never an exclusion of its own.
        assert_eq!(
            view.select(Platform::X86_64LinuxGnu),
            Some(PlatformSelection::Selected {
                artifact: "tebako-runtime-0.17.13-ruby-4.0-x86_64-linux-gnu.tfs",
                sha256: &whole,
                oci: None,
                release: None,
                mirrors: None,
                abi: None,
            })
        );
        // round-trip identity with the field present
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        // Present but empty is a named authoring error — the compat
        // window is ABSENCE, never a blank.
        let empty = yaml.replace("abi: arm64-darwin-24", "abi: \"\"");
        let err = Registry::from_yaml(&empty).unwrap_err();
        assert!(
            err.to_string()
                .contains("platforms[aarch64-macos].abi must not be empty"),
            "{err}"
        );
        // A blank-but-spaced value is the same error (trimmed).
        let blank = yaml.replace("abi: arm64-darwin-24", "abi: \"  \"");
        let err = Registry::from_yaml(&blank).unwrap_err();
        assert!(err.to_string().contains("abi must not be empty"), "{err}");
    }

    #[test]
    fn the_head_signing_block_round_trips_and_torn_blocks_are_named() {
        // spec 09 §9.1 (MINOR 7; tebako#617): the registry head MAY carry
        // the publisher's signing key for the add-registry TOFU pin.
        let yaml = "schema_version: 1\nsigning:\n  key: |\n    -----BEGIN PGP PUBLIC KEY BLOCK-----\n    mDMEAAAA\n    -----END PGP PUBLIC KEY BLOCK-----\n  fingerprint: 9E210CA8E9FDE9E6587740B2EFC3C250F7862A48\n  url: https://example.com/.well-known/tebako-key.asc\npayloads: []\n";
        let registry = Registry::from_yaml(yaml).unwrap();
        let signing = registry.signing.as_ref().unwrap();
        assert_eq!(
            signing.fingerprint,
            "9E210CA8E9FDE9E6587740B2EFC3C250F7862A48"
        );
        assert!(signing.key.contains("BEGIN PGP PUBLIC KEY BLOCK"));
        assert_eq!(
            signing.url.as_deref(),
            Some("https://example.com/.well-known/tebako-key.asc")
        );
        // round-trip identity with the block present
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);
        // a block-less document parses to None (the pre-MINOR-7 shape)
        let plain = Registry::from_yaml("schema_version: 1\npayloads: []\n").unwrap();
        assert_eq!(plain.signing, None);
        // Torn blocks are named errors, never silently ignored.
        for (mutated, needle) in [
            (
                yaml.replace(
                    "9E210CA8E9FDE9E6587740B2EFC3C250F7862A48",
                    "efc3c250f7862a48",
                ),
                "signing.fingerprint 'efc3c250f7862a48' is not a fingerprint (want 40 hex (v4) or 64 hex (v6))",
            ),
            (
                yaml.replace("    -----BEGIN PGP PUBLIC KEY BLOCK-----\n", ""),
                "signing.key is not an armored PGP public key block",
            ),
            (
                yaml.replace(
                    "https://example.com/.well-known/tebako-key.asc",
                    "http://example.com/key.asc",
                ),
                "signing.url 'http://example.com/key.asc' is not an https URL",
            ),
        ] {
            let err = Registry::from_yaml(&mutated).unwrap_err();
            assert!(
                err.to_string().contains(needle),
                "expected '{needle}' in: {err}"
            );
        }
    }

    #[test]
    fn schema_errors_are_named() {
        for (yaml, needle) in [
            ("schema_version: 2\npayloads: []\n", "schema_version 2"),
            ("schema_version: 0\npayloads: []\n", "schema_version 0"),
            ("schema_version: one\n", "yaml"), // structural
            (
                "schema_version: 1\npayloads:\n  - {name: '', kind: app, versions: []}\n",
                "payload name",
            ),
            (
                "schema_version: 1\npayloads:\n  - {name: x, kind: app, versions: []}\n",
                "lists no versions",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: bogus}, entrypoints: [x]}\n",
                "release.ref does not parse",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: {aarch64-macos: {artifact: a.tfs, sha256: zz}}, release: {ref: tfs:github:o/x:1.0}, entrypoints: [x]}\n",
                "64 lowercase hex",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: {aarch64-macos: {artifact: a.tfs, sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}}, release: {ref: file:///m/a.tfs}, entrypoints: [x]}\n",
                "not a service release",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: tfs:github:o/x:1.0}}\n",
                "declares no entrypoints",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: data\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: file:///m/a.tfs}, entrypoints: [x]}\n",
                "only apps and toolkits declare entrypoints",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    default: 9.9\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: tfs:github:o/x:1.0}, entrypoints: [x]}\n",
                "default '9.9'",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: tfs:github:o/x:1.0#a.tfs}, entrypoints: [x]}\n",
                "carries an #artifact",
            ),
            (
                "schema_version: 1\npayloads:\n  - {name: x, kind: app, versions: [{version: 1.0, platforms: universal, release: {ref: tfs:github:o/x:1.0}, entrypoints: [x]}]}\n  - {name: x, kind: app, versions: [{version: 2.0, platforms: universal, release: {ref: tfs:github:o/x:2.0}, entrypoints: [x]}]}\n",
                "duplicate payload name",
            ),
            (
                "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - {version: 1.0, platforms: universal, release: {ref: tfs:github:o/x:1.0}, entrypoints: [x], signature: {keyid: XYZ, asc: a.asc}}\n",
                "16 lowercase hex",
            ),
        ] {
            let err = Registry::from_yaml(yaml).unwrap_err();
            assert!(
                err.to_string().contains(needle),
                "expected '{needle}' in: {err}"
            );
        }
    }

    #[test]
    fn registry_ref_forms() {
        let r = RegistryRef::parse("tfs:github:metanorma/metanorma").unwrap();
        assert_eq!(
            r,
            RegistryRef::DefaultBranch {
                service: Service::Github,
                host: None,
                owner: "metanorma".into(),
                repo: "metanorma".into(),
                sha256: None,
            }
        );
        assert_eq!(r.as_canonical_string(), "tfs:github:metanorma/metanorma");
        assert!(r.is_remote());

        // the default-branch form takes the ?sha256= pin (any class) and
        // keeps it; a #fragment is a named error, never silently dropped
        let sha = "f".repeat(64);
        let r = RegistryRef::parse(&format!("tfs:bb:o/r?sha256={sha}")).unwrap();
        assert_eq!(
            r,
            RegistryRef::DefaultBranch {
                service: Service::Bitbucket,
                host: None,
                owner: "o".into(),
                repo: "r".into(),
                sha256: Some(sha.clone()),
            }
        );
        assert_eq!(r.as_canonical_string(), format!("tfs:bb:o/r?sha256={sha}"));

        let r = RegistryRef::parse("tfs:gitlab:group/sub/r:v1#tpkg-registry.yaml").unwrap();
        assert!(matches!(r, RegistryRef::ReleaseArtifact(_)));
        assert_eq!(
            r.as_canonical_string(),
            "tfs:gitlab:group/sub/r:v1#tpkg-registry.yaml"
        );

        let r = RegistryRef::parse("tfs+git://h/registry.git@main#tpkg-registry.yaml").unwrap();
        assert!(matches!(r, RegistryRef::GitBlob(_)));

        let r = RegistryRef::parse("file:///mirror/tpkg-registry.yaml").unwrap();
        assert!(matches!(r, RegistryRef::File(_)));
        assert!(!r.is_remote());

        for (bad, needle) in [
            // a versioned service ref without the #artifact is a payload ref
            ("tfs:github:o/r:v1", "release artifact"),
            ("tfs:github:o", "owner/repo"),
            ("tfs:github:o/r#x.yaml", "no #fragment"),
            ("tfs:github:o/r?x=1", "sha256"),
            ("tfs+git://h/registry.git", "add #path"),
            ("https://cdn/r.yaml", "no registry form matches"),
            ("metanorma", "no registry form matches"),
        ] {
            let err = RegistryRef::parse(bad).unwrap_err();
            assert!(
                matches!(err, RegistryError::BadRef { .. }),
                "{bad} must be BadRef, got {err:?}"
            );
            assert!(
                err.to_string().contains(needle),
                "{bad}: expected '{needle}' in: {err}"
            );
        }
    }

    // -----------------------------------------------------------------
    // The federation grammar (spec 37 §4): explicit hosts, the HTTPS
    // registry location, the two named refusals.
    // -----------------------------------------------------------------

    #[test]
    fn hosted_registry_refs_round_trip() {
        // default-branch registry at a GHE host
        let r = RegistryRef::parse("tfs+github://ghe.corp.internal/owner/repo").unwrap();
        assert_eq!(
            r,
            RegistryRef::DefaultBranch {
                service: Service::Github,
                host: Some("ghe.corp.internal".into()),
                owner: "owner".into(),
                repo: "repo".into(),
                sha256: None,
            }
        );
        assert_eq!(
            r.as_canonical_string(),
            "tfs+github://ghe.corp.internal/owner/repo"
        );
        assert!(r.is_remote());

        // the pin rides the hosted default-branch form
        let sha = "e".repeat(64);
        let r = RegistryRef::parse(&format!(
            "tfs+github://ghe.corp.internal:8443/owner/repo?sha256={sha}"
        ))
        .unwrap();
        assert_eq!(
            r,
            RegistryRef::DefaultBranch {
                service: Service::Github,
                host: Some("ghe.corp.internal:8443".into()),
                owner: "owner".into(),
                repo: "repo".into(),
                sha256: Some(sha.clone()),
            }
        );
        assert_eq!(
            r.as_canonical_string(),
            format!("tfs+github://ghe.corp.internal:8443/owner/repo?sha256={sha}")
        );

        // release-artifact form at a self-hosted gitlab, nested groups
        let r = RegistryRef::parse(
            "tfs+gitlab://gitlab.corp.internal/group/sub/r:v1#tpkg-registry.yaml",
        )
        .unwrap();
        assert!(matches!(r, RegistryRef::ReleaseArtifact(_)));
        assert_eq!(
            r.as_canonical_string(),
            "tfs+gitlab://gitlab.corp.internal/group/sub/r:v1#tpkg-registry.yaml"
        );

        for (bad, needle) in [
            (
                "tfs+github://ghe.corp.internal/owner/repo:v1",
                "release artifact",
            ),
            ("tfs+github://ghe.corp.internal", "owner/repo"),
            ("tfs+github://ghe.corp.internal/owner", "owner/repo"),
            ("tfs+github://ghe.corp.internal/o/r#x.yaml", "no #fragment"),
        ] {
            let err = RegistryRef::parse(bad).unwrap_err();
            assert!(
                matches!(err, RegistryError::BadRef { .. }),
                "{bad} must be BadRef, got {err:?}"
            );
            assert!(
                err.to_string().contains(needle),
                "{bad}: expected '{needle}' in: {err}"
            );
        }
    }

    #[test]
    fn the_https_registry_location_parses_and_round_trips() {
        // spec 37 §4: the registry file itself over plain HTTPS — the one
        // new registry location (static server, S3/CDN, generic repo).
        let r = RegistryRef::parse("tfs+https://artifacts.corp.internal/tebako/tpkg-registry.yaml")
            .unwrap();
        assert!(
            matches!(&r, RegistryRef::Https(Reference::Https { url, sha256: None }) if url == "https://artifacts.corp.internal/tebako/tpkg-registry.yaml")
        );
        assert_eq!(
            r.as_canonical_string(),
            "tfs+https://artifacts.corp.internal/tebako/tpkg-registry.yaml"
        );
        assert!(r.is_remote());

        // the digest pin (query form, any class) verifies the file itself
        let sha = "d".repeat(64);
        let r = RegistryRef::parse(&format!(
            "tfs+https://artifacts.corp.internal/tebako/tpkg-registry.yaml?sha256={sha}"
        ))
        .unwrap();
        assert!(
            matches!(&r, RegistryRef::Https(Reference::Https { sha256: Some(s), .. }) if s == &sha)
        );
        assert_eq!(
            r.as_canonical_string(),
            format!("tfs+https://artifacts.corp.internal/tebako/tpkg-registry.yaml?sha256={sha}")
        );

        // the bare https:// form stays outside the registry grammar
        let err =
            RegistryRef::parse("https://artifacts.corp.internal/tpkg-registry.yaml").unwrap_err();
        assert!(
            err.to_string().contains("no registry form matches"),
            "{err}"
        );
    }

    #[test]
    fn the_federation_refusals_keep_their_names_on_the_registry_path() {
        // Bitbucket Data Center is not a registry host variant of tfs:bb:
        let err = RegistryRef::parse("tfs+bb://bbdc.corp.internal/o/r").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("UnsupportedService"), "{msg}");
        assert!(
            msg.contains("bitbucket data center is not bitbucket cloud"),
            "{msg}"
        );

        // any ssh/git@ form fails closed by name
        for bad in [
            "git@ghe.corp.internal:o/r.git#tpkg-registry.yaml",
            "ssh://git@ghe.corp.internal/o/r.git",
        ] {
            let err = RegistryRef::parse(bad).unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("SshTransportUnsupported"), "{bad}: {msg}");
            assert!(msg.contains("no-shell-outs law"), "{bad}: {msg}");
        }
    }

    // -----------------------------------------------------------------
    // The registry runtime axis (spec 30 §1's edge-discovery key, spec
    // 28 §8's implementation axis; schema MINOR 1/2).
    // -----------------------------------------------------------------

    const RUNTIME_AXIS: &str = r#"
schema_version: 1
payloads:
  - name: tebako-runtime-ruby
    kind: runtime
    engine: ruby
    versions:
      - {version: '3.4.2-0.4.0', platforms: universal, release: {ref: tfs:github:tamatebako/tebako-runtime-ruby:3.4.2-0.4.0}}
  - name: tebako-runtime-java-temurin
    kind: runtime
    engine: java
    implementation: temurin
    versions:
      - {version: '21.0.12-0.4.0', platforms: universal, release: {ref: tfs:github:tamatebako/tebako-runtime-java:21.0.12-0.4.0}}
  - name: tebako-runtime-java-zulu
    kind: runtime
    engine: java
    implementation: zulu
    versions:
      - {version: '21.0.11-0.4.0', platforms: universal, release: {ref: tfs:github:tamatebako/tebako-runtime-java:21.0.11-0.4.0}}
  - name: legacy-runtime
    kind: runtime
    versions:
      - {version: '1.0', platforms: universal, release: {ref: tfs:github:acme/legacy-runtime:1.0}}
  - name: version-keyed
    kind: runtime
    engine: java
    versions:
      - {version: '21.0.1', implementation: temurin, platforms: universal, release: {ref: tfs:github:acme/version-keyed:21.0.1}}
      - {version: '21.0.2', implementation: temurin, platforms: universal, release: {ref: tfs:github:acme/version-keyed:21.0.2}}
  - name: disagreeing
    kind: runtime
    engine: java
    versions:
      - {version: '21.0.1', implementation: temurin, platforms: universal, release: {ref: tfs:github:acme/disagreeing:21.0.1}}
      - {version: '21.0.2', implementation: zulu, platforms: universal, release: {ref: tfs:github:acme/disagreeing:21.0.2}}
  - name: both-spellings
    kind: runtime
    engine: java
    implementation: zulu
    versions:
      - {version: '21.0.1', implementation: temurin, platforms: universal, release: {ref: tfs:github:acme/both-spellings:21.0.1}}
"#;

    fn entry_names(entries: Vec<&RegistryPayload>) -> Vec<&str> {
        entries.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn the_payload_level_engine_and_implementation_keys_parse_and_round_trip() {
        let registry = Registry::from_yaml(RUNTIME_AXIS).unwrap();
        let temurin = registry.payload("tebako-runtime-java-temurin").unwrap();
        assert_eq!(temurin.engine(), Some("java"));
        assert_eq!(temurin.implementation(), Some("temurin"));
        let ruby = registry.payload("tebako-runtime-ruby").unwrap();
        assert_eq!(ruby.engine(), Some("ruby"));
        assert_eq!(ruby.implementation(), None);
        // the keys survive the write/read round-trip
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);
    }

    #[test]
    fn the_version_level_implementation_is_the_minor_2_compat_read() {
        let registry = Registry::from_yaml(RUNTIME_AXIS).unwrap();
        // every version carrying the key AGREES → the payload reads it
        assert_eq!(
            registry.payload("version-keyed").unwrap().implementation(),
            Some("temurin")
        );
        // a disagreement across versions is no axis, never a guess
        assert_eq!(
            registry.payload("disagreeing").unwrap().implementation(),
            None
        );
        // the payload-level key wins over the version-level spelling
        assert_eq!(
            registry.payload("both-spellings").unwrap().implementation(),
            Some("zulu")
        );
    }

    #[test]
    fn an_engine_less_runtime_resolves_by_name_but_stays_invisible_to_edges() {
        let registry = Registry::from_yaml(RUNTIME_AXIS).unwrap();
        // pre-discovery legacy: payload() still resolves it…
        let legacy = registry.payload("legacy-runtime").unwrap();
        assert_eq!(legacy.kind, PayloadKind::Runtime);
        assert_eq!(legacy.engine(), None);
        // …and no edge listing ever contains it
        for engine in ["ruby", "java"] {
            for implementation in [None, Some("temurin")] {
                assert!(
                    !entry_names(registry.runtime_entries(engine, implementation))
                        .contains(&"legacy-runtime"),
                    "legacy-runtime leaked into runtime_entries({engine}, {implementation:?})"
                );
            }
        }
    }

    #[test]
    fn runtime_entries_filters_the_engine_and_implementation_axes() {
        let registry = Registry::from_yaml(RUNTIME_AXIS).unwrap();
        // the engine axis alone lists every edge-visible entry serving it
        assert_eq!(
            entry_names(registry.runtime_entries("java", None)),
            vec![
                "tebako-runtime-java-temurin",
                "tebako-runtime-java-zulu",
                "version-keyed",
                "disagreeing",
                "both-spellings",
            ]
        );
        assert_eq!(
            entry_names(registry.runtime_entries("ruby", None)),
            vec!["tebako-runtime-ruby"]
        );
        // an edge naming an implementation matches only entries carrying
        // the same value — payload-level and (agreeing) compat-read alike;
        // a disagreement (None) never matches a named implementation
        assert_eq!(
            entry_names(registry.runtime_entries("java", Some("temurin"))),
            vec!["tebako-runtime-java-temurin", "version-keyed"]
        );
        assert_eq!(
            entry_names(registry.runtime_entries("java", Some("zulu"))),
            vec!["tebako-runtime-java-zulu", "both-spellings"]
        );
        // an unknown engine is no answer, never a guess
        assert!(registry.runtime_entries("python", None).is_empty());
    }

    #[test]
    fn the_runtime_axis_keys_are_non_empty_when_present() {
        for (yaml, needle) in [
            (
                "schema_version: 1\npayloads:\n  - {name: x, kind: runtime, engine: '', versions: [{version: '1.0', platforms: universal, release: {ref: file:///m/a.tfs}}]}\n",
                "engine must not be empty",
            ),
            (
                "schema_version: 1\npayloads:\n  - {name: x, kind: runtime, implementation: '', versions: [{version: '1.0', platforms: universal, release: {ref: file:///m/a.tfs}}]}\n",
                "implementation must not be empty",
            ),
            (
                "schema_version: 1\npayloads:\n  - {name: x, kind: runtime, versions: [{version: '1.0', implementation: '', platforms: universal, release: {ref: file:///m/a.tfs}}]}\n",
                "implementation must not be empty",
            ),
        ] {
            let err = Registry::from_yaml(yaml).unwrap_err();
            assert!(
                err.to_string().contains(needle),
                "expected '{needle}' in: {err}"
            );
        }
    }

    #[test]
    fn a_version_level_engine_key_is_parse_dropped_never_an_axis() {
        // tebako#549's silent-drop class: the model owns the engine axis
        // at the payload level — a version-level spelling parses away
        // under reader leniency (never a coercion), leaving the entry
        // edge-invisible. The producer gate (tebako registry validate)
        // names the misplaced key; the reader must NOT invent one.
        let yaml = "schema_version: 1\npayloads:\n  - name: x\n    kind: runtime\n    versions:\n      - {version: '1.0', engine: java, platforms: universal, release: {ref: file:///m/a.tfs}}\n";
        let registry = Registry::from_yaml(yaml).unwrap();
        let p = registry.payload("x").unwrap();
        assert_eq!(p.engine(), None);
        assert!(registry.runtime_entries("java", None).is_empty());
    }

    // -----------------------------------------------------------------
    // The withdrawal axis (spec 04 §2,)
    // -----------------------------------------------------------------

    #[test]
    fn a_withdrawn_row_parses_flags_and_round_trips() {
        let yaml = r#"
schema_version: 1
payloads:
  - name: metanorma
    kind: app
    versions:
      - {version: 1.2.3, status: withdrawn, platforms: universal, release: {ref: tfs:github:o/m:1.2.3}, entrypoints: [metanorma]}
      - {version: 1.2.4, platforms: universal, release: {ref: tfs:github:o/m:1.2.4}, entrypoints: [metanorma]}
    default: 1.2.4
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        let m = registry.payload("metanorma").unwrap();
        assert!(m.version("1.2.3").unwrap().is_withdrawn());
        assert!(!m.version("1.2.4").unwrap().is_withdrawn());
        // the key survives the write/read round-trip
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);
    }

    #[test]
    fn an_unknown_status_is_forward_tolerant_and_inert() {
        // Option<String>, not an enum: a status this build predates parses
        // and carries no refusal semantics.
        let yaml = r#"
schema_version: 1
payloads:
  - name: tool
    kind: app
    versions:
      - {version: 2.0, status: deprecated, platforms: universal, release: {ref: tfs:github:o/tool:2.0}, entrypoints: [tool]}
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        let v = registry.payload("tool").unwrap().version("2.0").unwrap();
        assert_eq!(v.status.as_deref(), Some("deprecated"));
        assert!(!v.is_withdrawn());
    }

    #[test]
    fn the_withdrawn_error_names_the_payload_and_version() {
        let err = RegistryError::Withdrawn {
            payload: "metanorma".to_string(),
            version: "1.2.3".to_string(),
        };
        let msg = err.to_string();
        assert!(msg.contains("WithdrawnPayload"), "{msg}");
        assert!(msg.contains("metanorma"), "{msg}");
        assert!(msg.contains("1.2.3"), "{msg}");
        assert!(msg.contains("status: withdrawn"), "{msg}");
        // the L3 wrapper carries it through verbatim
        let wrapped = ResolveError::from(err);
        assert!(wrapped.to_string().contains("WithdrawnPayload"));
    }

    // -----------------------------------------------------------------
    // Row states (spec 04 §2, schema MINOR 13): yanked/quarantined rows,
    // required fields, status signatures' presence rules, status-aware
    // selection and the TEBAKO_ALLOW_YANKED forensic override.
    // -----------------------------------------------------------------

    fn status_registry(row: &str) -> String {
        format!(
            "schema_version: 1\npayloads:\n  - name: tool\n    kind: app\n    versions:\n{row}    default: 1.0\n"
        )
    }

    fn plain_row(version: &str) -> String {
        format!(
            "      - version: {version}\n        platforms: universal\n        release: {{ref: tfs:github:o/tool:{version}}}\n        entrypoints: [tool]\n"
        )
    }

    fn status_row(version: &str, fields: &str) -> String {
        format!(
            "      - version: {version}\n        platforms: universal\n        release: {{ref: tfs:github:o/tool:{version}}}\n        entrypoints: [tool]\n{fields}"
        )
    }

    #[test]
    fn a_valid_yanked_row_parses_round_trips_and_validates() {
        let yaml = status_registry(&format!(
            "{}{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: truncated release archive\n        advisories: [CVE-2026-12345, GHSA-aaaa-bbbb-cccc]\n        replacement: 1.0\n        effective: 2026-12-28\n"
            ),
            status_row(
                "1.2",
                "        status: quarantined\n        reason: investigating a reported issue\n"
            )
        ));
        let registry = Registry::from_yaml(&yaml).unwrap();
        let p = registry.payload("tool").unwrap();
        let yanked = p.version("1.1").unwrap();
        assert_eq!(yanked.row_status(), RowStatus::Yanked);
        assert!(yanked.is_yanked() && yanked.is_blocked());
        assert_eq!(yanked.reason.as_deref(), Some("truncated release archive"));
        assert_eq!(
            yanked.advisories.as_deref(),
            Some(
                [
                    "CVE-2026-12345".to_string(),
                    "GHSA-aaaa-bbbb-cccc".to_string()
                ]
                .as_slice()
            )
        );
        assert_eq!(yanked.replacement.as_deref(), Some("1.0"));
        assert_eq!(yanked.effective.as_deref(), Some("2026-12-28"));
        let q = p.version("1.2").unwrap();
        assert_eq!(q.row_status(), RowStatus::Quarantined);
        assert!(q.is_quarantined() && q.is_blocked());
        // round-trip through YAML keeps every field
        let back = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(back, registry);
    }

    #[test]
    fn yanked_and_quarantined_required_fields_are_named_refusals() {
        // yanked without reason
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: yanked\n        advisories: [CVE-2026-1]\n",
        )))
        .unwrap_err();
        assert!(err.to_string().contains("YankedRequiresReason"), "{err}");
        // yanked without advisories
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: bad bytes\n",
        )))
        .unwrap_err();
        assert!(
            err.to_string().contains("YankedRequiresAdvisories"),
            "{err}"
        );
        // quarantined without reason
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: quarantined\n        advisories: [CVE-2026-1]\n",
        )))
        .unwrap_err();
        assert!(
            err.to_string().contains("QuarantinedRequiresReason"),
            "{err}"
        );
    }

    #[test]
    fn status_field_validation_rejects_bad_values_by_name() {
        // replacement naming no declared version
        let err = Registry::from_yaml(&status_registry(&format!(
            "{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 9.9\n"
            )
        )))
        .unwrap_err();
        assert!(err.to_string().contains("ReplacementNotDeclared"), "{err}");
        // replacement naming the row itself
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 1.1\n",
        )))
        .unwrap_err();
        assert!(err.to_string().contains("ReplacementSelf"), "{err}");
        // replacement naming a non-active row
        let err = Registry::from_yaml(&status_registry(&format!(
            "{}{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 1.2\n"
            ),
            status_row(
                "1.2",
                "        status: quarantined\n        reason: investigating\n"
            )
        )))
        .unwrap_err();
        assert!(err.to_string().contains("ReplacementInactive"), "{err}");
        // malformed effective date
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        effective: 2026-13-40\n",
        )))
        .unwrap_err();
        assert!(err.to_string().contains("YYYY-MM-DD"), "{err}");
        // status fields on an active row
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        reason: why\n",
        )))
        .unwrap_err();
        assert!(err.to_string().contains("StatusFieldsOnActiveRow"), "{err}");
        // advisories with a comma/whitespace
        let err = Registry::from_yaml(&status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: bad\n        advisories: [\"CVE-2026 1\"]\n",
        )))
        .unwrap_err();
        assert!(err.to_string().contains("AdvisoriesInvalid"), "{err}");
    }

    fn signed_status_registry(signature: Option<&str>) -> String {
        let key = "    -----BEGIN PGP PUBLIC KEY BLOCK-----\n    fake\n    -----END PGP PUBLIC KEY BLOCK-----";
        let sig = match signature {
            Some(sig) => format!(
                "        status_signature:\n          keyid: \"0123456789abcdef\"\n          sig: |\n{}",
                sig.lines().map(|l| format!("            {l}\n")).collect::<String>()
            ),
            None => String::new(),
        };
        let rows = format!(
            "{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                &format!("        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 1.0\n{sig}")
            )
        );
        format!(
            "schema_version: 1\nsigning:\n  key: |\n{key}\n  fingerprint: {}\npayloads:\n  - name: tool\n    kind: app\n    versions:\n{rows}    default: 1.0\n",
            "a".repeat(40),
        )
    }

    #[test]
    fn signed_registry_status_rows_require_a_signature_and_signing_key() {
        // unsigned status row on a signed registry → named UnsignedStatus
        let err = Registry::from_yaml(&signed_status_registry(None)).unwrap_err();
        assert!(matches!(err, RegistryError::UnsignedStatus { .. }), "{err}");
        assert!(err.to_string().contains("UnsignedStatusRow"), "{err}");
        // signed status row with a well-shaped signature parses
        let ok = Registry::from_yaml(&signed_status_registry(Some(
            "-----BEGIN PGP SIGNATURE-----\nfake\n-----END PGP SIGNATURE-----",
        )))
        .unwrap();
        let row = ok.payload("tool").unwrap().version("1.1").unwrap();
        assert!(row.status_signature.is_some());
        // a status_signature without the head signing block is refused
        let yaml = status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        status_signature:\n          keyid: \"0123456789abcdef\"\n          sig: |\n            -----BEGIN PGP SIGNATURE-----\n            fake\n            -----END PGP SIGNATURE-----\n",
        ));
        let err = Registry::from_yaml(&yaml).unwrap_err();
        assert!(
            err.to_string().contains("StatusSignatureWithoutSigningKey"),
            "{err}"
        );
        // malformed keyid is named
        let yaml = signed_status_registry(Some(
            "-----BEGIN PGP SIGNATURE-----\nfake\n-----END PGP SIGNATURE-----",
        ))
        .replace("0123456789abcdef", "NOTHEX");
        let err = Registry::from_yaml(&yaml).unwrap_err();
        assert!(err.to_string().contains("status_signature.keyid"), "{err}");
    }

    #[test]
    fn selection_skips_blocked_rows_for_a_healthy_alternative() {
        let yaml = status_registry(&format!(
            "{}{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: bad\n        advisories: [CVE-2026-1]\n        replacement: 1.0\n"
            ),
            status_row(
                "1.2",
                "        status: quarantined\n        reason: investigating\n        replacement: 1.0\n"
            )
        ));
        let registry = Registry::from_yaml(&yaml).unwrap();
        let p = registry.payload("tool").unwrap();
        // constraint: newest are blocked (1.2 quarantined, 1.1 yanked), the
        // healthy 1.0 wins and both blocked rows are reported skipped.
        let sel = p.select_version(VersionRequest::Constraint(">= 1.0"));
        match sel.outcome {
            SelectionOutcome::Healthy(row) => assert_eq!(row.version, "1.0"),
            other => panic!("expected Healthy(1.0), got {other:?}"),
        }
        assert_eq!(sel.skipped.len(), 2);
        assert!(sel.skipped.iter().any(|r| r.version == "1.1"));
        assert!(sel.skipped.iter().any(|r| r.version == "1.2"));
        // default (1.0) is healthy: direct pick
        let sel = p.select_version(VersionRequest::Any);
        match sel.outcome {
            SelectionOutcome::Healthy(row) => assert_eq!(row.version, "1.0"),
            other => panic!("expected Healthy(1.0), got {other:?}"),
        }
        assert!(sel.skipped.is_empty());
        // exact pin of the yanked row still refuses (never substituted)
        let err = p
            .resolve_version(VersionRequest::Exact("1.1"), false)
            .unwrap_err();
        assert!(matches!(err, RegistryError::Yanked { .. }), "{err}");
        // the override admits it, marked bypass
        let selected = p
            .resolve_version(VersionRequest::Exact("1.1"), true)
            .unwrap()
            .unwrap();
        assert_eq!(selected.row.version, "1.1");
        assert!(selected.bypass);
    }

    #[test]
    fn yanked_only_refusal_carries_advisory_reason_and_replacement() {
        let yaml = status_registry(&format!(
            "{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: 1.0\n"
            )
        ));
        let registry = Registry::from_yaml(&yaml).unwrap();
        let p = registry.payload("tool").unwrap();
        // only 1.1 satisfies ">= 1.1" and it is yanked → the named refusal
        // carries the advisory, reason and replacement suggestion.
        let err = p
            .resolve_version(VersionRequest::Constraint(">= 1.1"), false)
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("YankedPayload"), "{msg}");
        assert!(msg.contains("CVE-2026-99999"), "{msg}");
        assert!(msg.contains("malicious payload"), "{msg}");
        assert!(msg.contains("replacement: 1.0"), "{msg}");
        assert!(msg.contains("TEBAKO_ALLOW_YANKED=1"), "{msg}");
        // the forensic override admits the exact pin for forensics only
        let selected = p
            .resolve_version(VersionRequest::Constraint(">= 1.1"), true)
            .unwrap()
            .unwrap();
        assert_eq!(selected.row.version, "1.1");
        assert!(selected.bypass);
        // a blocked default with no healthy alternative refuses too
        let only_yanked = status_registry(&status_row(
            "1.1",
            "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n",
        ))
        .replace("    default: 1.0\n", "    default: 1.1\n");
        let registry = Registry::from_yaml(&only_yanked).unwrap();
        let err = registry
            .payload("tool")
            .unwrap()
            .resolve_version(VersionRequest::Any, false)
            .unwrap_err();
        assert!(matches!(err, RegistryError::Yanked { .. }), "{err}");
        // quarantined names the quarantine
        let only_quarantined = status_registry(&status_row(
            "1.1",
            "        status: quarantined\n        reason: under review\n",
        ))
        .replace("    default: 1.0\n", "    default: 1.1\n");
        let registry = Registry::from_yaml(&only_quarantined).unwrap();
        let err = registry
            .payload("tool")
            .unwrap()
            .resolve_version(VersionRequest::Any, false)
            .unwrap_err();
        assert!(err.to_string().contains("QuarantinedPayload"), "{err}");
        assert!(err.to_string().contains("under review"), "{err}");
    }

    #[test]
    fn yanked_rows_map_into_the_advisory_vex_entries() {
        let yaml = status_registry(&format!(
            "{}{}",
            plain_row("1.0"),
            status_row(
                "1.1",
                "        status: yanked\n        reason: malicious payload\n        advisories: [CVE-2026-99999]\n        replacement: 1.0\n"
            )
        ));
        let registry = Registry::from_yaml(&yaml).unwrap();
        let p = registry.payload("tool").unwrap();
        assert!(p
            .version("1.0")
            .unwrap()
            .status_advisory_entries("tool")
            .unwrap()
            .is_empty());
        let entries = p
            .version("1.1")
            .unwrap()
            .status_advisory_entries("tool")
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "CVE-2026-99999");
        assert_eq!(entries[0].component, "tool");
        assert_eq!(entries[0].pin, "1.1");
        assert_eq!(entries[0].status, tebako_advisory::AdvisoryStatus::Yanked);
        assert_eq!(entries[0].fixed_in.as_deref(), Some("1.0"));
    }

    #[test]
    fn withdrawn_newest_satisfying_keeps_its_named_refusal() {
        let yaml = status_registry(&format!(
            "{}{}",
            plain_row("1.0"),
            status_row("1.4", "        status: withdrawn\n")
        ));
        let registry = Registry::from_yaml(&yaml).unwrap();
        let p = registry.payload("tool").unwrap();
        let err = p
            .resolve_version(VersionRequest::Constraint(">= 1.0"), false)
            .unwrap_err();
        assert!(matches!(err, RegistryError::Withdrawn { .. }), "{err}");
        assert!(err.to_string().contains("WithdrawnPayload"), "{err}");
        // the override never bypasses a withdrawn row
        let err = p
            .resolve_version(VersionRequest::Exact("1.4"), true)
            .unwrap_err();
        assert!(matches!(err, RegistryError::Withdrawn { .. }), "{err}");
    }

    #[test]
    fn allow_yanked_override_parses_booleans_and_fails_closed_on_garbage() {
        assert!(!parse_allow_yanked(None).unwrap());
        assert!(!parse_allow_yanked(Some("0")).unwrap());
        assert!(!parse_allow_yanked(Some("false")).unwrap());
        assert!(parse_allow_yanked(Some("1")).unwrap());
        assert!(parse_allow_yanked(Some("yes")).unwrap());
        assert!(parse_allow_yanked(Some("TRUE")).unwrap());
        let err = parse_allow_yanked(Some("maybe")).unwrap_err();
        assert!(
            matches!(err, RegistryError::InvalidOverride { .. }),
            "{err}"
        );
        assert!(err.to_string().contains("InvalidOverride"), "{err}");
    }

    // -----------------------------------------------------------------
    // The variant dimension (spec 28 §2/§3/§4 rule 1; schema MINOR 9)
    // -----------------------------------------------------------------

    /// spec 28 §3's two-arm example: the 3.3 line's arm is the
    /// multi-platform mirror (the abi omitted per tebako#440), the 4.0
    /// line's arm a single-platform row (its abi kept — one value holds).
    fn variants_fixture(default_variant: Option<&str>) -> String {
        let sha_a = "a".repeat(64);
        let sha_b = "b".repeat(64);
        let dv = default_variant
            .map(|d| format!("    default_variant: {d}\n"))
            .unwrap_or_default();
        format!(
            "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    default: 1.16.9\n{dv}    versions:\n      - version: 1.16.9\n        release: {{ref: tfs:github:tebako-packages/metanorma:1.16.9-4}}\n        entrypoints: [metanorma]\n        variants:\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: metanorma-1.16.9-ruby3.3-macos-arm64.tfs, sha256: \"{sha_a}\"}}\n              x86_64-linux-gnu: {{artifact: metanorma-1.16.9-ruby3.3-linux-gnu-x86_64.tfs, sha256: \"{sha_a}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 4.0.0\", abi: arm64-darwin-24}}\n            platforms:\n              aarch64-macos: {{artifact: metanorma-1.16.9-ruby4.0-macos-arm64.tfs, sha256: \"{sha_b}\"}}\n"
        )
    }

    #[test]
    fn variants_parse_resolve_and_round_trip() {
        let registry = Registry::from_yaml(&variants_fixture(None)).unwrap();
        let m = registry.payload("metanorma").unwrap();
        let v = m.version("1.16.9").unwrap();
        assert!(
            v.platforms.is_none(),
            "a variants entry carries no shorthand"
        );
        assert_eq!(v.variants.as_ref().unwrap().len(), 2);

        // §4 rule 1's newest-line fallback (no declared default).
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(view.id.as_deref(), Some("ruby-mri-4.0"));
        assert_eq!(view.picked_by, VariantPick::NewestLine);
        assert_eq!(view.runtime_requirement.unwrap().constraint, "~> 4.0.0");
        assert_eq!(
            view.select(Platform::Aarch64Macos),
            Some(PlatformSelection::Selected {
                artifact: "metanorma-1.16.9-ruby4.0-macos-arm64.tfs",
                sha256: &"b".repeat(64),
                oci: None,
                release: None,
                mirrors: None,
                abi: None,
            })
        );
        // …scoped to the variant: the 4.0 arm is not published for linux.
        assert_eq!(view.select(Platform::X86_64LinuxGnu), None);
        assert_eq!(view.published_triplets(), vec![Platform::Aarch64Macos]);

        // The declared default wins over the newest-line rule.
        let registry = Registry::from_yaml(&variants_fixture(Some("ruby-mri-3.3"))).unwrap();
        let m = registry.payload("metanorma").unwrap();
        let v = m.version("1.16.9").unwrap();
        let view = v.resolve_variant(m.default_variant.as_deref()).unwrap();
        assert_eq!(view.id.as_deref(), Some("ruby-mri-3.3"));
        assert_eq!(view.picked_by, VariantPick::Default);
        assert_eq!(
            view.published_triplets(),
            vec![Platform::Aarch64Macos, Platform::X86_64LinuxGnu]
        );
        // round-trip identity, variants form included
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);
    }

    #[test]
    fn the_variants_shorthand_mece_law_is_named() {
        let sha = "a".repeat(64);
        let row = format!("aarch64-macos: {{artifact: a.tfs, sha256: \"{sha}\"}}");
        // both forms at once
        let both = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          {row}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - platforms:\n              {row}\n"
        );
        let err = Registry::from_yaml(&both).unwrap_err();
        assert!(err.to_string().contains("both the shorthand"), "{err}");
        // neither form
        let neither = "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        release: {ref: tfs:github:o/x:1.0}\n        entrypoints: [x]\n";
        let err = Registry::from_yaml(neither).unwrap_err();
        assert!(
            err.to_string().contains("neither platforms: nor variants:"),
            "{err}"
        );
        // the shorthand's requirement mirror on a variants entry
        let req_too = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.3\"}}\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - platforms:\n              {row}\n"
        );
        let err = Registry::from_yaml(&req_too).unwrap_err();
        assert!(err.to_string().contains("per arm"), "{err}");
        // an empty arms list
        let empty = "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        release: {ref: tfs:github:o/x:1.0}\n        entrypoints: [x]\n        variants: []\n";
        let err = Registry::from_yaml(empty).unwrap_err();
        assert!(err.to_string().contains("lists no arms"), "{err}");
    }

    #[test]
    fn a_duplicate_variant_id_is_a_named_error() {
        // §1's variant law: two arms declaring the same requirement are
        // the same variant — a duplicate key is a named authoring error.
        let sha = "a".repeat(64);
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: a-3.3.tfs, sha256: \"{sha}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              x86_64-linux-gnu: {{artifact: b-3.3.tfs, sha256: \"{sha}\"}}\n"
        );
        let err = Registry::from_yaml(&yaml).unwrap_err();
        assert!(
            err.to_string()
                .contains("lists the variant 'ruby-mri-3.3' twice"),
            "{err}"
        );
    }

    #[test]
    fn variant_id_derivation_rules() {
        let req = |implementation: Option<&str>, constraint: &str, abi: Option<&str>| {
            RegistryRuntimeRequirement {
                engine: "ruby".to_string(),
                constraint: constraint.to_string(),
                implementation: implementation.map(str::to_string),
                abi: abi.map(str::to_string),
            }
        };
        // no requirement → universal (a data slice)
        assert_eq!(variant_id(None).unwrap(), "universal");
        // a pure-language constraint → universal (the implementation axis
        // does not fork a pure variant)
        assert_eq!(
            variant_id(Some(&req(None, ">= 3.3, < 5.0", None))).unwrap(),
            "universal"
        );
        // … even when the pure requirement names an implementation
        assert_eq!(
            variant_id(Some(&req(Some("jruby"), ">= 9.4, < 10.0", None))).unwrap(),
            "universal"
        );
        // abi with no implementation → §10's registry-load gate
        let err = variant_id(Some(&req(None, "~> 3.3.0", Some("arm64-darwin-23")))).unwrap_err();
        assert!(err.contains("abi with no implementation"), "{err}");
        // the ABI-line clause canonizes — with or without the mirror's
        // abi key (a multi-platform arm omits it, tebako#440)
        assert_eq!(
            variant_id(Some(&req(Some("mri"), "~> 3.3.0", Some("arm64-darwin-23")))).unwrap(),
            "ruby-mri-3.3"
        );
        assert_eq!(
            variant_id(Some(&req(Some("mri"), "~> 4.0", None))).unwrap(),
            "ruby-mri-4.0"
        );
        assert_eq!(
            variant_id(Some(&req(
                Some("jruby"),
                "~> 9.4.0",
                Some("universal-java")
            )))
            .unwrap(),
            "ruby-jruby-9.4"
        );
        // a non-ABI-line constraint with an abi in force cannot canonize
        let err = variant_id(Some(&req(
            Some("mri"),
            ">= 3.3, < 5.0",
            Some("x86_64-linux"),
        )))
        .unwrap_err();
        assert!(err.contains("cannot canonize"), "{err}");
        let err =
            variant_id(Some(&req(Some("mri"), "~> 3.3.5", Some("x86_64-linux")))).unwrap_err();
        assert!(err.contains("cannot canonize"), "{err}");
    }

    #[test]
    fn default_variant_validation_is_named() {
        // naming no variant of the default version
        let err = Registry::from_yaml(&variants_fixture(Some("ruby-mri-9.9"))).unwrap_err();
        assert!(
            err.to_string()
                .contains("default_variant 'ruby-mri-9.9' names no variant of the default version 1.16.9 (variants: ruby-mri-3.3, ruby-mri-4.0)"),
            "{err}"
        );
        // declared without a payload default version
        let no_default =
            variants_fixture(Some("ruby-mri-3.3")).replace("    default: 1.16.9\n", "");
        let err = Registry::from_yaml(&no_default).unwrap_err();
        assert!(err.to_string().contains("pins no default version"), "{err}");
        // the default version carries no variants
        let shorthand = variants_fixture(Some("ruby-mri-3.3")).replace(
            "        variants:\n          - runtime_requirement: {engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}\n            platforms:\n              aarch64-macos: {artifact: metanorma-1.16.9-ruby3.3-macos-arm64.tfs, sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n              x86_64-linux-gnu: {artifact: metanorma-1.16.9-ruby3.3-linux-gnu-x86_64.tfs, sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n          - runtime_requirement: {engine: ruby, implementation: mri, constraint: \"~> 4.0.0\", abi: arm64-darwin-24}\n            platforms:\n              aarch64-macos: {artifact: metanorma-1.16.9-ruby4.0-macos-arm64.tfs, sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}\n",
            "        platforms: universal\n        runtime_requirement: {engine: ruby, constraint: \">= 3.3, < 5.0\"}\n",
        );
        let err = Registry::from_yaml(&shorthand).unwrap_err();
        assert!(err.to_string().contains("carries no variants:"), "{err}");
        // and at resolution: a default naming no variant of THIS
        // (non-default) version is a named error, never a fallthrough
        let sha = "a".repeat(64);
        let two_versions = format!(
            "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    default: 1.16.9\n    default_variant: ruby-mri-3.3\n    versions:\n      - version: 1.16.9\n        release: {{ref: tfs:github:o/m:1.16.9}}\n        entrypoints: [metanorma]\n        variants:\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: m-33.tfs, sha256: \"{sha}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 4.0.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: m-40.tfs, sha256: \"{sha}\"}}\n      - version: 1.17.0\n        release: {{ref: tfs:github:o/m:1.17.0}}\n        entrypoints: [metanorma]\n        variants:\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 4.1.0\"}}\n            platforms: universal\n"
        );
        let registry = Registry::from_yaml(&two_versions).unwrap();
        let v = registry
            .payload("metanorma")
            .unwrap()
            .version("1.17.0")
            .unwrap();
        let err = v.resolve_variant(Some("ruby-mri-3.3")).unwrap_err();
        assert!(
            err.to_string()
                .contains("default_variant 'ruby-mri-3.3' names no variant of version 1.17.0"),
            "{err}"
        );
    }

    #[test]
    fn implementation_spanning_variants_need_the_declared_default() {
        // §4 rule 1's authoring gate: the newest-line rule never picks
        // across implementations.
        let sha = "a".repeat(64);
        let yaml = |dv: &str| {
            format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    default: 1.0\n{dv}    versions:\n      - version: 1.0\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: x-mri.tfs, sha256: \"{sha}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: jruby, constraint: \"~> 9.4.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: x-jruby.tfs, sha256: \"{sha}\"}}\n"
        )
        };
        let err = Registry::from_yaml(&yaml("")).unwrap_err();
        assert!(
            err.to_string()
                .contains("variants span implementations (jruby, mri)"),
            "{err}"
        );
        let registry = Registry::from_yaml(&yaml("    default_variant: ruby-jruby-9.4\n")).unwrap();
        let m = registry.payload("x").unwrap();
        let view = m
            .version("1.0")
            .unwrap()
            .resolve_variant(m.default_variant.as_deref())
            .unwrap();
        assert_eq!(view.id.as_deref(), Some("ruby-jruby-9.4"));
        assert_eq!(view.picked_by, VariantPick::Default);
    }

    #[test]
    fn the_newest_line_pick_orders_universal_below() {
        // A universal arm (a pure-language build) beside a line-carrying
        // arm: the line wins the no-selector pick.
        let sha = "a".repeat(64);
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    default: 1.0\n    versions:\n      - version: 1.0\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - platforms:\n              aarch64-macos: {{artifact: x-pure.tfs, sha256: \"{sha}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: x-33.tfs, sha256: \"{sha}\"}}\n"
        );
        let registry = Registry::from_yaml(&yaml).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(view.id.as_deref(), Some("ruby-mri-3.3"));
        assert_eq!(view.picked_by, VariantPick::NewestLine);
        // a one-arm variants: list resolves to its arm
        let one = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - platforms:\n              aarch64-macos: {{artifact: x.tfs, sha256: \"{sha}\"}}\n"
        );
        let registry = Registry::from_yaml(&one).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(view.id.as_deref(), Some("universal"));
        assert_eq!(view.picked_by, VariantPick::Only);
    }

    #[test]
    fn variant_arm_blksum_discipline() {
        // spec 39 §3 per arm: the arm-level pin exists iff the arm is
        // universal; on a per-triplet arm the platforms map carries it.
        let sha = "a".repeat(64);
        let pin_sha = "c".repeat(64);
        let ok = format!(
            "schema_version: 1\npayloads:\n  - name: x\n    kind: app\n    versions:\n      - version: 1.0\n        release: {{ref: tfs:github:o/x:1.0}}\n        entrypoints: [x]\n        variants:\n          - platforms: universal\n            blksum: {{filename: x-1.0.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            platforms:\n              aarch64-macos: {{artifact: x-33.tfs, sha256: \"{sha}\"}}\n"
        );
        let registry = Registry::from_yaml(&ok).unwrap();
        let v = registry.payload("x").unwrap().version("1.0").unwrap();
        let arms = v.variants.as_ref().unwrap();
        assert_eq!(
            arms[0].blksum.as_ref().unwrap().filename,
            "x-1.0.tfs.blksum.json"
        );
        let view = v.resolve_variant(None).unwrap();
        assert_eq!(view.id.as_deref(), Some("ruby-mri-3.3"));
        assert!(view.blksum.is_none());

        // a per-triplet arm carrying the arm-level pin → named
        let bad = ok.replace(
            "          - runtime_requirement: {engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}\n            platforms:\n              aarch64-macos: {artifact: x-33.tfs, sha256: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"}\n",
            &format!(
                "          - runtime_requirement: {{engine: ruby, implementation: mri, constraint: \"~> 3.3.0\"}}\n            blksum: {{filename: x-33.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n            platforms:\n              aarch64-macos: {{artifact: x-33.tfs, sha256: \"{sha}\"}}\n"
            ),
        );
        let err = Registry::from_yaml(&bad).unwrap_err();
        assert!(
            err.to_string()
                .contains("variants[ruby-mri-3.3].blksum names the arm's single artifact"),
            "{err}"
        );

        // the version-level pin on a variants entry → named
        let bad = ok.replace(
            "        variants:\n",
            &format!(
                "        blksum: {{filename: x-1.0.tfs.blksum.json, sha256: \"{pin_sha}\"}}\n        variants:\n"
            ),
        );
        let err = Registry::from_yaml(&bad).unwrap_err();
        assert!(
            err.to_string()
                .contains("blksum at the version level has no meaning on a variants entry"),
            "{err}"
        );
    }

    // -----------------------------------------------------------------
    // The chase (spec 04 §2a, tebako#1100)
    // -----------------------------------------------------------------

    /// A catalog document: `packages:` rows only, (name, registry ref)
    /// pairs in document order.
    fn catalog_yaml(rows: &[(&str, &str)]) -> String {
        let mut yaml = "schema_version: 1\npackages:\n".to_string();
        for (name, registry) in rows {
            yaml.push_str(&format!(
                "  - name: {name}\n    kind: toolkit\n    summary: the {name} feedstock\n    registry: {registry}\n"
            ));
        }
        yaml
    }

    /// A feedstock document carrying the one payload `name`.
    fn feedstock_yaml(name: &str) -> String {
        format!(
            "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    default: 1.0\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: tfs:github:o/{name}:1.0}}\n        entrypoints: [{name}]\n"
        )
    }

    /// The in-memory chase fixture: refs → documents, plus the fetch log
    /// (the dedup and inertness proofs read it).
    struct FixtureFetcher {
        registries: std::collections::HashMap<String, Registry>,
        fetched: std::cell::RefCell<Vec<String>>,
    }

    impl FixtureFetcher {
        fn new(pairs: &[(&str, &str)]) -> Self {
            Self {
                registries: pairs
                    .iter()
                    .map(|(r, yaml)| (r.to_string(), Registry::from_yaml(yaml).unwrap()))
                    .collect(),
                fetched: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn fetch(&self, r: &str) -> Result<Registry, String> {
            self.fetched.borrow_mut().push(r.to_string());
            self.registries
                .get(r)
                .cloned()
                .ok_or_else(|| format!("404: {r} is not served"))
        }
    }

    #[test]
    fn packages_rows_parse_and_round_trip() {
        let yaml = "schema_version: 1\npackages:\n  - name: hello\n    kind: toolkit\n    summary: GNU hello\n    registry: tfs:github:tebako-packages/hello\n    key_url: https://example.com/hello.asc\n";
        let registry = Registry::from_yaml(yaml).unwrap();
        assert_eq!(registry.packages.len(), 1);
        let row = &registry.packages[0];
        assert_eq!(row.name, "hello");
        assert_eq!(row.kind, Some(PayloadKind::Toolkit));
        assert_eq!(row.summary.as_deref(), Some("GNU hello"));
        assert_eq!(row.registry, "tfs:github:tebako-packages/hello");
        // key_url: rides the evolution law — parsed, ignored, dropped on
        // the round trip (only the grammar's fields serialize).
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);
        // kind is optional on read — already-published catalogs keep
        // resolving.
        let bare = "schema_version: 1\npackages:\n  - name: hello\n    registry: tfs:github:tebako-packages/hello\n";
        let registry = Registry::from_yaml(bare).unwrap();
        assert_eq!(registry.packages[0].kind, None);
        assert_eq!(registry.packages[0].summary, None);
    }

    #[test]
    fn packages_row_validation_is_the_producer_gate() {
        // a name that is not a single path component → named
        let err = Registry::from_yaml(&catalog_yaml(&[("a/b", "tfs:github:o/r")])).unwrap_err();
        assert!(err.to_string().contains("packages row name"), "{err}");
        // an unresolvable registry ref → named, naming the row
        let err = Registry::from_yaml(&catalog_yaml(&[(
            "hello",
            "https://example.com/tpkg-registry.yaml",
        )]))
        .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("packages row 'hello'"), "{msg}");
        assert!(msg.contains("unresolvable registry ref"), "{msg}");
        // duplicate row names → named
        let err = Registry::from_yaml(&catalog_yaml(&[
            ("hello", "tfs:github:o/r1"),
            ("hello", "tfs:github:o/r2"),
        ]))
        .unwrap_err();
        assert!(
            err.to_string().contains("duplicate packages row name"),
            "{err}"
        );
    }

    #[test]
    fn the_chase_resolves_a_hit() {
        let primary = catalog_yaml(&[
            ("goodbye", "tfs:github:o/nocarry"),
            ("hello", "tfs:github:tebako-packages/hello"),
        ]);
        let primary = Registry::from_yaml(&primary).unwrap();
        let fixture = FixtureFetcher::new(&[
            ("tfs:github:o/nocarry", "schema_version: 1\npayloads: []\n"),
            ("tfs:github:tebako-packages/hello", &feedstock_yaml("hello")),
        ]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        let hits: Vec<_> = report.hits().collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, "tfs:github:tebako-packages/hello");
        assert_eq!(hits[0].1.name, "hello");
        assert_eq!(hits[0].1.default.as_deref(), Some("1.0"));
        // rows chase in document order — the miss precedes the hit
        assert!(matches!(report.hops[0], ChaseHop::Miss { .. }));
        assert!(matches!(report.hops[1], ChaseHop::Hit { .. }));
        assert_eq!(
            fixture.fetched.borrow().as_slice(),
            ["tfs:github:o/nocarry", "tfs:github:tebako-packages/hello"]
        );
    }

    #[test]
    fn the_chase_miss_lists_every_chased_registry() {
        let primary = Registry::from_yaml(&catalog_yaml(&[
            ("hello", "tfs:github:o/r1"),
            ("world", "tfs:github:o/r2"),
        ]))
        .unwrap();
        let fixture = FixtureFetcher::new(&[
            ("tfs:github:o/r1", "schema_version: 1\npayloads: []\n"),
            ("tfs:github:o/r2", "schema_version: 1\npayloads: []\n"),
        ]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        assert!(report.hits().next().is_none());
        let listing = report.chased_listing();
        assert!(listing.contains("tfs:github:o/r1"), "{listing}");
        assert!(listing.contains("tfs:github:o/r2"), "{listing}");
        assert!(!listing.contains("chase failed"), "{listing}");
    }

    #[test]
    fn a_self_naming_row_is_the_chase_cycle_refusal() {
        let primary =
            Registry::from_yaml(&catalog_yaml(&[("hello", "tfs:github:o/catalog")])).unwrap();
        let fixture = FixtureFetcher::new(&[]);
        let err = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap_err();
        match err {
            ResolveError::ChaseCycle { registry, row } => {
                assert_eq!(registry, "tfs:github:o/catalog");
                assert_eq!(row, "tfs:github:o/catalog");
            }
            other => panic!("expected ChaseCycle, got {other}"),
        }
        // the cycle is refused BEFORE any fetch — a malformation, never
        // a miss
        assert!(fixture.fetched.borrow().is_empty());
    }

    #[test]
    fn a_failed_hop_is_soft_and_the_chase_proceeds() {
        let primary = Registry::from_yaml(&catalog_yaml(&[
            ("gone", "tfs:github:o/broken"),
            ("hello", "tfs:github:tebako-packages/hello"),
        ]))
        .unwrap();
        let fixture =
            FixtureFetcher::new(&[("tfs:github:tebako-packages/hello", &feedstock_yaml("hello"))]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        // the broken row is recorded with its reason …
        match &report.hops[0] {
            ChaseHop::Failed {
                registry_ref,
                reason,
            } => {
                assert_eq!(registry_ref, "tfs:github:o/broken");
                assert!(reason.contains("404"), "{reason}");
            }
            other => panic!("expected Failed, got {other:?}"),
        }
        // … and the rest of the chase still resolves
        assert_eq!(report.hits().count(), 1);
        let listing = report.chased_listing();
        assert!(
            listing.contains("- tfs:github:o/broken (chase failed: 404"),
            "{listing}"
        );
    }

    #[test]
    fn a_chased_documents_own_packages_rows_are_inert() {
        // The nested catalog carries hello AND its own packages: rows —
        // the probe answers the hit, the nested rows are recorded and
        // NEVER followed (the one-hop bound: no transitive chase, no
        // loop).
        let nested = format!(
            "{}\npackages:\n  - name: other\n    registry: tfs:github:o/never-fetched\n",
            feedstock_yaml("hello").trim_end()
        );
        let primary =
            Registry::from_yaml(&catalog_yaml(&[("hello", "tfs:github:o/nested-catalog")]))
                .unwrap();
        let fixture = FixtureFetcher::new(&[("tfs:github:o/nested-catalog", &nested)]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        assert_eq!(report.hits().count(), 1);
        match &report.hops[1] {
            ChaseHop::NestedInert { registry_ref, rows } => {
                assert_eq!(registry_ref, "tfs:github:o/nested-catalog");
                assert_eq!(*rows, 1);
            }
            other => panic!("expected NestedInert, got {other:?}"),
        }
        assert_eq!(
            fixture.fetched.borrow().as_slice(),
            ["tfs:github:o/nested-catalog"]
        );
    }

    #[test]
    fn two_rows_naming_one_registry_fetch_once() {
        let primary = Registry::from_yaml(&catalog_yaml(&[
            ("hello", "tfs:github:tebako-packages/hello"),
            ("hello-tools", "tfs:github:tebako-packages/hello"),
        ]))
        .unwrap();
        let fixture =
            FixtureFetcher::new(&[("tfs:github:tebako-packages/hello", &feedstock_yaml("hello"))]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        assert_eq!(report.hits().count(), 1);
        assert_eq!(
            fixture.fetched.borrow().as_slice(),
            ["tfs:github:tebako-packages/hello"]
        );
    }

    #[test]
    fn the_journal_records_every_hop() {
        let nested = format!(
            "{}\npackages:\n  - name: other\n    registry: tfs:github:o/never-fetched\n",
            feedstock_yaml("hello").trim_end()
        );
        let primary = Registry::from_yaml(&catalog_yaml(&[
            ("gone", "tfs:github:o/broken"),
            ("hello", "tfs:github:o/nested-catalog"),
            ("absent", "tfs:github:o/nocarry"),
        ]))
        .unwrap();
        let fixture = FixtureFetcher::new(&[
            ("tfs:github:o/nested-catalog", &nested),
            ("tfs:github:o/nocarry", "schema_version: 1\npayloads: []\n"),
        ]);
        let report = chase_packages("tfs:github:o/catalog", &primary, "hello", |r| {
            fixture.fetch(r)
        })
        .unwrap();
        let lines = report.journal_lines("tfs:github:o/catalog", "hello");
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            "event=registry-chase primary=tfs:github:o/catalog chased=tfs:github:o/broken name=hello outcome=failed reason=404: tfs:github:o/broken is not served"
        );
        assert_eq!(
            lines[1],
            "event=registry-chase primary=tfs:github:o/catalog chased=tfs:github:o/nested-catalog name=hello outcome=hit"
        );
        assert_eq!(
            lines[2],
            "event=registry-chase primary=tfs:github:o/catalog chased=tfs:github:o/nested-catalog name=hello outcome=nested-inert rows=1"
        );
        assert_eq!(
            lines[3],
            "event=registry-chase primary=tfs:github:o/catalog chased=tfs:github:o/nocarry name=hello outcome=miss"
        );
    }

    // -----------------------------------------------------------------
    // The head advisories: block (spec 04 §2, registry schema MINOR 12)
    // -----------------------------------------------------------------

    const ADVISORIES_REGISTRY: &str = r#"
schema_version: 1
advisories:
  schema_version: 1
  entries:
    - id: CVE-2026-118765
      aliases: [OSV-2026-118765]
      component: botan
      pin: "3.13.0"
      severity: high
      status: open
      fixed_in: "3.14.1"
      remediation: "bump botan pin 3.13.0 to 3.14.1 or later"
      references: [https://botan.randombit.net/security.html]
    - id: CVE-2026-104267
      component: botan
      pin: "3.14.1"
      severity: high
      status: fixed-in-pin
      fixed_in: "3.13.0"
      remediation: "no action: pin 3.14.1 is at or past the fix (3.13.0)"
    - id: CVE-2026-99999
      component: json-c
      pin: "0.17"
      severity: medium
      status: not-applicable
      remediation: "no action: not applicable"
      evidence: "librnp vendors nlohmann/json"
payloads:
  - name: app
    kind: app
    versions:
      - version: "1.0"
        platforms: universal
        release: {ref: tfs:github:o/app:1.0}
        entrypoints: [app]
    default: "1.0"
"#;

    #[test]
    fn advisories_block_parses_validates_and_round_trips() {
        let registry = Registry::from_yaml(ADVISORIES_REGISTRY).unwrap();
        let advisories = registry.advisories.as_ref().expect("advisories block");
        assert_eq!(
            advisories.schema_version,
            Some(tebako_advisory::ADVISORIES_SCHEMA_VERSION)
        );
        assert_eq!(advisories.entries.len(), 3);
        assert_eq!(advisories.entries[0].id, "CVE-2026-118765");
        assert_eq!(advisories.entries[0].status, AdvisoryStatus::Open);
        assert_eq!(advisories.entries[0].severity, Severity::High);
        assert_eq!(advisories.entries[1].status, AdvisoryStatus::FixedInPin);
        assert_eq!(advisories.entries[2].status, AdvisoryStatus::NotApplicable);
        assert_eq!(
            advisories.entries[2].evidence.as_deref(),
            Some("librnp vendors nlohmann/json")
        );
        let again = Registry::from_yaml(&registry.to_yaml().unwrap()).unwrap();
        assert_eq!(registry, again);

        // Pre-MINOR-12 registries carry no advisories: still parse, None.
        let plain = Registry::from_yaml("schema_version: 1\npayloads: []\n").unwrap();
        assert_eq!(plain.advisories, None);
    }

    #[test]
    fn advisories_block_rejections_are_named() {
        for (mutated, needle) in [
            (
                ADVISORIES_REGISTRY.replace("advisories:\n  schema_version: 1\n", "advisories:\n"),
                "carries no schema_version",
            ),
            (
                ADVISORIES_REGISTRY.replace(
                    "advisories:\n  schema_version: 1",
                    "advisories:\n  schema_version: 2",
                ),
                "upgrade",
            ),
            (
                ADVISORIES_REGISTRY
                    .replace("      evidence: \"librnp vendors nlohmann/json\"\n", ""),
                "requires evidence",
            ),
            (
                ADVISORIES_REGISTRY.replace("      fixed_in: \"3.13.0\"\n", ""),
                "requires fixed_in",
            ),
            (
                ADVISORIES_REGISTRY.replace("status: open", "status: bogus"),
                "yaml",
            ),
        ] {
            let err = Registry::from_yaml(&mutated).unwrap_err();
            assert!(
                err.to_string().contains(needle),
                "expected '{needle}' in: {err}"
            );
        }
        let duplicate = ADVISORIES_REGISTRY.replace(
            "    - id: CVE-2026-104267\n      component: botan\n      pin: \"3.14.1\"",
            "    - id: CVE-2026-118765\n      component: botan\n      pin: \"3.14.1\"",
        );
        let err = Registry::from_yaml(&duplicate).unwrap_err();
        assert!(
            err.to_string().contains("duplicate advisory entry"),
            "{err}"
        );
    }

    #[test]
    fn open_advisories_never_gate_resolution() {
        let registry = Registry::from_yaml(ADVISORIES_REGISTRY).unwrap();
        // The open advisory is machine-visible evidence, not a gate: the
        // payload and its version row still resolve exactly as without it.
        let payload = registry.payload("app").expect("payload resolves");
        let row = payload.version("1.0").expect("version row resolves");
        assert_eq!(row.version, "1.0");
        assert_eq!(registry.payloads.len(), 1);
        let advisories = registry.advisories.as_ref().unwrap();
        assert!(advisories
            .entries
            .iter()
            .any(|e| e.status == AdvisoryStatus::Open));
    }
}
