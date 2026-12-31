//! The signed index mirror (spec 41 §10, tebako#1348): a static,
//! CDN-friendly mirror of registries, runtime lines and payload rows.
//!
//! The git registry stays the SSOT; the mirror is a cacheable
//! ENUMERATION surface with two object classes, both content-addressed
//! and immutable:
//!
//! ```text
//! v1/index.yaml                       mutable pointer (short TTL): revision + snapshot digest
//! v1/snapshots/<sha256>.yaml          the signed root snapshot (rows + status + advisories)
//! v1/snapshots/<sha256>.yaml.sha256   the per-object digest sidecar
//! v1/snapshots/<sha256>.yaml.asc      the detached classical OpenPGP signature
//! v1/snapshots/<sha256>.yaml.pqc.asc  the detached PQC arm (when the key carries one)
//! v1/objects/<sha256>.yaml            one source registry document (exact bytes)
//! v1/objects/<sha256>.yaml.{sha256,asc,pqc.asc}
//! ```
//!
//! A mirror can serve an OLDER signed snapshot — that is the one attack a
//! signature alone cannot catch — so the verifier keeps a per-mirror
//! state (`$TEBAKO_HOME/mirrors/<hash>.yaml`) and refuses any revision
//! lower than the last seen one (rollback) or a different snapshot at the
//! same revision (replay): both named ledger findings. The snapshot's
//! status section is cross-checked against the registry documents it
//! indexes and, when `--registry` is given, against the authoritative
//! local document — a mirror cannot suppress a signed yank/status row.
//!
//! No default host exists: a mirror is named explicitly (`mirror_index:`
//! on a registry-book entry, `TEBAKO_MIRROR`, or a CLI argument) and is a
//! `file://` directory or an `https://` base URL.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tebako_resolve::registry::{
    variant_id, Registry, RegistryPayload, RegistryPlatforms, RegistryRuntimeRequirement,
    RegistryVersion,
};
use tebako_resolve::{Fetcher, Reference, RegistryRef, ResolveError, Transport};
use tebako_signer::VerifyOutcome;

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;
const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

/// The schema MAJOR the pointer, snapshot and state documents speak.
pub const INDEX_MIRROR_SCHEMA_VERSION: u32 = 1;
/// The pointer document's `kind:`.
pub const POINTER_KIND: &str = "tebako-index-pointer";
/// The snapshot document's `kind:`.
pub const SNAPSHOT_KIND: &str = "tebako-index-snapshot";
/// The mirror-state document's `kind:`.
pub const STATE_KIND: &str = "tebako-index-mirror-state";

const POINTER_REL: &str = "v1/index.yaml";
const SNAPSHOT_DIR_REL: &str = "v1/snapshots";
const OBJECT_DIR_REL: &str = "v1/objects";
/// The environment variable that selects (or disables) a mirror for every
/// registry-book entry (spec 41 §10): `off`/`none` disables, otherwise a
/// `file://` or `https://` base. Absent = each entry's authored
/// `mirror_index:` decides; absent there too = no mirror.
pub const MIRROR_ENV: &str = "TEBAKO_MIRROR";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

fn sha256_hex(bytes: &[u8]) -> String {
    tebako_resolve::sha256_hex(bytes)
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

// ------------------------------------------------------------------ model

/// `v1/index.yaml` — the small mutable pointer. Short TTL; the snapshot
/// it names is immutable and signed, and the pointer's `snapshot` is that
/// snapshot's sha256 (content address).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pointer {
    pub schema_version: u32,
    pub kind: String,
    pub revision: u64,
    pub snapshot: String,
}

/// The signed root snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema_version: u32,
    pub kind: String,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    pub registries: Vec<SnapshotRegistry>,
    #[serde(default)]
    pub runtimes: Vec<IndexEntry>,
    #[serde(default)]
    pub payloads: Vec<IndexEntry>,
    #[serde(default)]
    pub status: Vec<StatusRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<AdvisoryBlockRow>,
}

/// One indexed registry document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRegistry {
    pub name: String,
    pub reference: String,
    pub document: String,
    pub rows: usize,
    pub root: String,
    pub states: StateCounts,
}

/// The four specified row states (spec 04 §2, MINOR 13), counted over the
/// registry's version rows. Every key is always emitted — a missing state
/// is a zero, never an absent key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateCounts {
    pub active: usize,
    pub withdrawn: usize,
    pub quarantined: usize,
    pub yanked: usize,
}

/// One resolution row: a per-platform (or per-variant arm) entry of one
/// payload or runtime line. The sort key is `(kind, name, version,
/// platform)` — byte order, never document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub kind: String,
    pub name: String,
    pub version: String,
    pub platform: String,
    pub sha256: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyid: Option<String>,
    pub registry: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entrypoints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_requirement: Option<RequirementRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirrors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oci: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blksum: Option<BlksumRow>,
}

/// The mirrored `runtime_requirement` (resolution fields only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementRow {
    pub engine: String,
    pub constraint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi: Option<String>,
}

/// The mirrored `blksum:` pin (spec 39 §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlksumRow {
    pub filename: String,
    pub sha256: String,
}

/// One non-active version row in the snapshot's status section — the
/// advisory/yank status snapshot. A mirror that omits a row the
/// authoritative registry declares non-active is refusing by name
/// (`MirrorYankSuppressed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusRow {
    pub registry: String,
    pub kind: String,
    pub name: String,
    pub version: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_signature: Option<StatusSignatureRow>,
}

/// The registry head key's detached status signature, carried verbatim so
/// the signed snapshot binds it (byte equality with the object document).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSignatureRow {
    pub keyid: String,
    pub sig: String,
}

/// One registry's advisory ledger block, verbatim (evidence only, spec 04
/// §2 — never a resolution input).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryBlockRow {
    pub registry: String,
    #[serde(default)]
    pub entries: Vec<tebako_advisory::AdvisoryEntry>,
}

/// `$TEBAKO_HOME/mirrors/<hash>.yaml` — the per-mirror last-seen view
/// (the replay/downgrade memory, the spec 41 §8.5 witness-memory shape).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MirrorState {
    pub schema_version: u32,
    pub kind: String,
    pub mirror: String,
    pub last_revision: u64,
    pub last_snapshot: String,
}

// ----------------------------------------------------------------- helpers

fn to_yaml<T: Serialize>(value: &T, what: &str) -> Result<String, TebakoError> {
    let mut text = serde_norway::to_string(value)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("cannot render {what}: {e}")))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn kind_str(kind: &tpkg::PayloadKind) -> &'static str {
    match kind {
        tpkg::PayloadKind::App => "app",
        tpkg::PayloadKind::Data => "data",
        tpkg::PayloadKind::Toolkit => "toolkit",
        tpkg::PayloadKind::Runtime => "runtime",
        tpkg::PayloadKind::Language => "language",
    }
}

/// The canonical reference spelling of a build/verify input: an existing
/// file becomes its `file://` URL (the same spelling a registry book
/// carries), anything else keeps its parsed registry-reference canonical
/// form. The result is the snapshot's matching key.
fn canonical_reference(input: &str) -> Result<String, TebakoError> {
    let path = PathBuf::from(input);
    if path.is_file() {
        return Ok(tebako_http::file_url(&path));
    }
    match RegistryRef::parse(input) {
        Ok(r) => Ok(r.as_canonical_string()),
        Err(e) => Err(err(
            EX_TEBAKO_MANIFEST,
            format!("'{input}' is neither an existing registry file nor a registry reference: {e}"),
        )),
    }
}

/// The human name of a registry reference (the repo segment, the OCI
/// repo tail, or the file stem).
fn registry_name(reference: &str) -> String {
    match RegistryRef::parse(reference) {
        Ok(RegistryRef::DefaultBranch { repo, .. }) => repo,
        Ok(RegistryRef::ReleaseArtifact(Reference::Service { repo, .. })) => repo,
        Ok(RegistryRef::Oci(Reference::Oci { repo, .. })) => {
            repo.rsplit('/').next().unwrap_or(&repo).to_string()
        }
        _ => {
            let p = Path::new(reference);
            p.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "registry".to_string())
        }
    }
}

fn release_pin(reference: &str) -> String {
    Reference::parse(reference)
        .ok()
        .and_then(|r| r.sha256().map(str::to_string))
        .unwrap_or_else(|| "-".to_string())
}

fn requirement_row(req: &RegistryRuntimeRequirement) -> RequirementRow {
    RequirementRow {
        engine: req.engine.clone(),
        constraint: req.constraint.clone(),
        implementation: req.implementation.clone(),
        abi: req.abi.clone(),
    }
}

fn blksum_row(pin: &tebako_resolve::registry::BlksumPin) -> BlksumRow {
    BlksumRow {
        filename: pin.filename.clone(),
        sha256: pin.sha256.clone(),
    }
}

// -------------------------------------------------------- snapshot model

struct RegistrySummary {
    registry: SnapshotRegistry,
    entries: Vec<IndexEntry>,
    status: Vec<StatusRow>,
    advisories: Option<AdvisoryBlockRow>,
}

fn summarize_registry(
    reference: &str,
    name: &str,
    document: &str,
    registry: &Registry,
) -> Result<RegistrySummary, TebakoError> {
    let lines = crate::registry_log::canonical_lines(registry)?;
    let root = crate::registry_log::hex(&crate::registry_log::tree_root(&lines));
    let mut states = StateCounts {
        active: 0,
        withdrawn: 0,
        quarantined: 0,
        yanked: 0,
    };
    let mut entries: Vec<IndexEntry> = Vec::new();
    let mut status: Vec<StatusRow> = Vec::new();
    for payload in &registry.payloads {
        let kind = kind_str(&payload.kind).to_string();
        for version in &payload.versions {
            match version.row_status() {
                tebako_resolve::registry::RowStatus::Active => states.active += 1,
                tebako_resolve::registry::RowStatus::Withdrawn => states.withdrawn += 1,
                tebako_resolve::registry::RowStatus::Quarantined => states.quarantined += 1,
                tebako_resolve::registry::RowStatus::Yanked => states.yanked += 1,
            }
            let state = version.status_display().to_string();
            let keyid = version.signature.as_ref().map(|s| s.keyid.clone());
            for entry in version_entries(reference, &kind, payload, version, &state, &keyid)? {
                entries.push(entry);
            }
            if state != "active" {
                status.push(StatusRow {
                    registry: reference.to_string(),
                    kind: kind.clone(),
                    name: payload.name.clone(),
                    version: version.version.clone(),
                    state,
                    reason: version.reason.clone(),
                    advisories: version.advisories.clone().unwrap_or_default(),
                    replacement: version.replacement.clone(),
                    effective: version.effective.clone(),
                    status_signature: version.status_signature.as_ref().map(|s| {
                        StatusSignatureRow {
                            keyid: s.keyid.clone(),
                            sig: s.sig.clone(),
                        }
                    }),
                });
            }
        }
    }
    entries.sort_by(|a, b| {
        (&a.kind, &a.name, &a.version, &a.platform).cmp(&(
            &b.kind,
            &b.name,
            &b.version,
            &b.platform,
        ))
    });
    status.sort_by(|a, b| {
        (&a.registry, &a.kind, &a.name, &a.version).cmp(&(
            &b.registry,
            &b.kind,
            &b.name,
            &b.version,
        ))
    });
    let advisories = registry.advisories.as_ref().map(|block| AdvisoryBlockRow {
        registry: reference.to_string(),
        entries: block.entries.clone(),
    });
    Ok(RegistrySummary {
        registry: SnapshotRegistry {
            name: name.to_string(),
            reference: reference.to_string(),
            document: document.to_string(),
            rows: lines.len(),
            root,
            states,
        },
        entries,
        status,
        advisories,
    })
}

fn version_entries(
    reference: &str,
    kind: &str,
    payload: &RegistryPayload,
    version: &RegistryVersion,
    state: &str,
    keyid: &Option<String>,
) -> Result<Vec<IndexEntry>, TebakoError> {
    let mut out = Vec::new();
    // The fields every platform/variant arm of one version row shares.
    let shared = IndexEntry {
        kind: kind.to_string(),
        name: payload.name.clone(),
        version: version.version.clone(),
        platform: String::new(),
        sha256: "-".to_string(),
        state: state.to_string(),
        keyid: keyid.clone(),
        registry: reference.to_string(),
        artifact: None,
        release_ref: Some(version.release.r#ref.clone()),
        entrypoints: version.entrypoints.clone(),
        runtime_requirement: version.runtime_requirement.as_ref().map(requirement_row),
        abi: None,
        mirrors: Vec::new(),
        oci: None,
        blksum: None,
    };
    match (&version.platforms, &version.variants) {
        (Some(platforms), None) => match platforms {
            RegistryPlatforms::Universal => {
                let mut entry = shared;
                entry.platform = "universal".to_string();
                entry.sha256 = release_pin(&version.release.r#ref);
                entry.mirrors = version.mirrors.clone().unwrap_or_default();
                entry.blksum = version.blksum.as_ref().map(blksum_row);
                out.push(entry);
            }
            RegistryPlatforms::PerTriplet(map) => {
                for (triplet, artifact) in map {
                    let mut entry = shared.clone();
                    entry.platform = triplet.to_string();
                    entry.sha256 = artifact.sha256.clone();
                    entry.artifact = Some(artifact.artifact.clone());
                    entry.release_ref = Some(
                        artifact
                            .release
                            .as_ref()
                            .map(|r| r.r#ref.clone())
                            .unwrap_or_else(|| version.release.r#ref.clone()),
                    );
                    entry.abi = artifact.abi.clone();
                    entry.mirrors = artifact.mirrors.clone().unwrap_or_default();
                    entry.oci = artifact.oci.clone();
                    entry.blksum = artifact.blksum.as_ref().map(blksum_row);
                    out.push(entry);
                }
            }
        },
        (None, Some(variants)) => {
            for arm in variants {
                let id = variant_id(arm.runtime_requirement.as_ref()).map_err(|e| {
                    err(
                        EX_TEBAKO_LEDGER,
                        format!(
                            "{} {} has a variant arm with no derivable id: {e}",
                            payload.name, version.version
                        ),
                    )
                })?;
                let mut base = shared.clone();
                base.runtime_requirement = arm
                    .runtime_requirement
                    .as_ref()
                    .map(requirement_row);
                match &arm.platforms {
                    RegistryPlatforms::Universal => {
                        let mut entry = base;
                        entry.platform = format!("{id}:universal");
                        entry.sha256 = release_pin(&version.release.r#ref);
                        entry.blksum = arm.blksum.as_ref().map(blksum_row);
                        out.push(entry);
                    }
                    RegistryPlatforms::PerTriplet(map) => {
                        for (triplet, artifact) in map {
                            let mut entry = base.clone();
                            entry.platform = format!("{id}:{triplet}");
                            entry.sha256 = artifact.sha256.clone();
                            entry.artifact = Some(artifact.artifact.clone());
                            entry.release_ref = Some(
                                artifact
                                    .release
                                    .as_ref()
                                    .map(|r| r.r#ref.clone())
                                    .unwrap_or_else(|| version.release.r#ref.clone()),
                            );
                            entry.abi = artifact.abi.clone();
                            entry.mirrors = artifact.mirrors.clone().unwrap_or_default();
                            entry.oci = artifact.oci.clone();
                            entry.blksum = artifact.blksum.as_ref().map(blksum_row);
                            out.push(entry);
                        }
                    }
                }
            }
        }
        _ => {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "{} {} carries neither exactly one of platforms:/variants: — the registry is not validated",
                    payload.name, version.version
                ),
            ))
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ build

/// `tebako registry index build` options.
pub struct BuildOptions<'a> {
    /// One or more registry inputs (local paths or registry references).
    pub inputs: &'a [String],
    /// The mirror directory to write (filesystem path).
    pub out_dir: &'a Path,
    /// The snapshot revision; absent = 1 on a fresh mirror, else the
    /// existing revision when the content is byte-identical, else + 1.
    pub revision: Option<u64>,
    /// The source git commit recorded in the snapshot (informational).
    pub source_commit: Option<&'a str>,
    /// The classical signing key (`--key <keyid>` under `$TEBAKO_HOME/keys`).
    pub key: Option<&'a str>,
    /// A detached secret key export for the classical arm.
    pub key_file: Option<&'a Path>,
    /// The PQC arm's key (`--pqc-key <keyid>`), or the signing key's own
    /// composite arm when absent.
    pub pqc_key: Option<&'a str>,
    /// A detached secret key export for the PQC arm.
    pub pqc_key_file: Option<&'a Path>,
}

/// What `build` wrote.
#[derive(Debug, Clone)]
pub struct BuildOutcome {
    pub revision: u64,
    pub snapshot: String,
    pub out_dir: PathBuf,
    pub registries: Vec<SnapshotRegistry>,
    pub keyid: Option<String>,
    pub pqc_keyid: Option<String>,
    pub signed: bool,
    pub objects: usize,
}

fn render_snapshot(snapshot: &Snapshot) -> Result<String, TebakoError> {
    to_yaml(snapshot, "the index mirror snapshot")
}

/// Build (and sign) a mirror from registry documents: deterministic for
/// one set of inputs + revision (+ source commit) — no timestamps, no host
/// names, sorted rows and registries.
pub fn build(home: &Path, opts: &BuildOptions<'_>) -> Result<BuildOutcome, TebakoError> {
    if opts.inputs.is_empty() {
        return Err(err(
            EX_USAGE,
            "no registry input — name at least one registry file or reference",
        ));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut documents: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut summaries: Vec<RegistrySummary> = Vec::new();
    for input in opts.inputs {
        let bytes = crate::registry::read_registry_bytes(input)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{input}: not UTF-8: {e}")))?;
        let registry = Registry::from_yaml(text).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("{input} is not a valid registry: {e}"),
            )
        })?;
        // A signed registry's status declarations verify before anything
        // is blessed into the mirror (fail closed like validate/install).
        tebako_shim::registry_status::verify_registry_status_signatures(&registry, None).map_err(
            |e| {
                err(
                    i32::from(tebako_shim::registry_status::registry_error_code(&e)),
                    e.to_string(),
                )
            },
        )?;
        let reference = canonical_reference(input)?;
        if !seen.insert(reference.clone()) {
            return Err(err(
                EX_USAGE,
                format!("the registry {reference} was passed more than once"),
            ));
        }
        let digest = sha256_hex(&bytes);
        let name = registry_name(&reference);
        summaries.push(summarize_registry(&reference, &name, &digest, &registry)?);
        documents.insert(digest, bytes);
    }
    summaries.sort_by(|a, b| a.registry.reference.cmp(&b.registry.reference));
    let registries: Vec<SnapshotRegistry> = summaries.iter().map(|s| s.registry.clone()).collect();
    let mut runtimes: Vec<IndexEntry> = Vec::new();
    let mut payloads: Vec<IndexEntry> = Vec::new();
    let mut status: Vec<StatusRow> = Vec::new();
    let mut advisories: Vec<AdvisoryBlockRow> = Vec::new();
    for summary in &summaries {
        for entry in &summary.entries {
            if entry.kind == "runtime" {
                runtimes.push(entry.clone());
            } else {
                payloads.push(entry.clone());
            }
        }
        status.extend(summary.status.clone());
        if let Some(block) = &summary.advisories {
            if !block.entries.is_empty() {
                advisories.push(block.clone());
            }
        }
    }
    let sort_key = |a: &IndexEntry, b: &IndexEntry| {
        (&a.kind, &a.name, &a.version, &a.platform, &a.registry).cmp(&(
            &b.kind,
            &b.name,
            &b.version,
            &b.platform,
            &b.registry,
        ))
    };
    runtimes.sort_by(sort_key);
    payloads.sort_by(sort_key);
    status.sort_by(|a, b| {
        (&a.registry, &a.kind, &a.name, &a.version).cmp(&(
            &b.registry,
            &b.kind,
            &b.name,
            &b.version,
        ))
    });
    advisories.sort_by(|a, b| a.registry.cmp(&b.registry));

    let make_snapshot = |revision: u64| Snapshot {
        schema_version: INDEX_MIRROR_SCHEMA_VERSION,
        kind: SNAPSHOT_KIND.to_string(),
        revision,
        source_commit: opts.source_commit.map(str::to_string),
        registries: registries.clone(),
        runtimes: runtimes.clone(),
        payloads: payloads.clone(),
        status: status.clone(),
        advisories: advisories.clone(),
    };

    // The revision: explicit wins; otherwise a fresh mirror starts at 1
    // and an existing mirror keeps its revision when the snapshot bytes
    // are byte-identical (idempotent rebuild) or advances by one.
    let pointer_path = opts.out_dir.join(POINTER_REL);
    let existing_pointer = std::fs::read(&pointer_path)
        .ok()
        .map(|bytes| parse_pointer(&bytes, &pointer_path.display().to_string()))
        .transpose()?;
    let (revision, snapshot_bytes) = match (opts.revision, &existing_pointer) {
        (Some(rev), _) => (rev, render_snapshot(&make_snapshot(rev))?),
        (None, Some(pointer)) => {
            let same = render_snapshot(&make_snapshot(pointer.revision))?;
            let existing = std::fs::read(
                opts.out_dir
                    .join(SNAPSHOT_DIR_REL)
                    .join(format!("{}.yaml", pointer.snapshot)),
            )
            .ok();
            if existing.as_deref() == Some(same.as_bytes()) {
                (pointer.revision, same)
            } else {
                let next = pointer.revision.saturating_add(1);
                let bytes = render_snapshot(&make_snapshot(next))?;
                (next, bytes)
            }
        }
        (None, None) => {
            let bytes = render_snapshot(&make_snapshot(1))?;
            (1, bytes)
        }
    };
    let snapshot_digest = sha256_hex(snapshot_bytes.as_bytes());

    // Objects + snapshot: content-addressed, immutable; an existing file
    // whose bytes differ from its address is a tampered mirror, refused.
    let mut written_objects = 0usize;
    let mut sign_targets: Vec<PathBuf> = Vec::new();
    let object_dir = opts.out_dir.join(OBJECT_DIR_REL);
    std::fs::create_dir_all(&object_dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", object_dir.display()),
        )
    })?;
    for (digest, bytes) in &documents {
        let path = object_dir.join(format!("{digest}.yaml"));
        write_content_addressed(&path, bytes, digest, "registry object")?;
        write_sidecar(&path, digest)?;
        sign_targets.push(path);
        written_objects += 1;
    }
    let snapshot_dir = opts.out_dir.join(SNAPSHOT_DIR_REL);
    std::fs::create_dir_all(&snapshot_dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", snapshot_dir.display()),
        )
    })?;
    let snapshot_path = snapshot_dir.join(format!("{snapshot_digest}.yaml"));
    write_content_addressed(
        &snapshot_path,
        snapshot_bytes.as_bytes(),
        &snapshot_digest,
        "index snapshot",
    )?;
    write_sidecar(&snapshot_path, &snapshot_digest)?;
    sign_targets.push(snapshot_path.clone());

    // Sign the snapshot and every object (classical .asc, plus .pqc.asc
    // when the key carries the composite arm). No aggregate SHA256SUMS:
    // every object carries its own sidecars.
    let outcome = tebako_pkg::sign::sign_files(
        home,
        &tebako_pkg::sign::SignSpec {
            keyid: opts.key,
            key_file: opts.key_file,
            pqc_keyid: opts.pqc_key,
            pqc_key_file: opts.pqc_key_file,
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: &sign_targets,
            pqc_profile: None,
            require_pqc_only: false,
        },
    )
    .map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("cannot sign the index mirror: {e}"),
        )
    })?;
    let signed = true;

    // The pointer last: a pointer never names an absent snapshot.
    let pointer = Pointer {
        schema_version: INDEX_MIRROR_SCHEMA_VERSION,
        kind: POINTER_KIND.to_string(),
        revision,
        snapshot: snapshot_digest.clone(),
    };
    let pointer_text = to_yaml(&pointer, "the index mirror pointer")?;
    crate::publish::write_atomic(&pointer_path, pointer_text.as_bytes())?;

    Ok(BuildOutcome {
        revision,
        snapshot: snapshot_digest,
        out_dir: opts.out_dir.to_path_buf(),
        registries,
        keyid: Some(outcome.keyid),
        pqc_keyid: outcome.pqc_keyid,
        signed,
        objects: written_objects,
    })
}

fn write_content_addressed(
    path: &Path,
    bytes: &[u8],
    digest: &str,
    what: &str,
) -> Result<(), TebakoError> {
    if let Ok(existing) = std::fs::read(path) {
        if existing != bytes {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorObjectDigestMismatch: {} already exists with different bytes — the {what} at {digest} is tampered; refusing to overwrite an immutable object",
                    path.display()
                ),
            ));
        }
        return Ok(());
    }
    crate::publish::write_atomic(path, bytes)
}

fn write_sidecar(path: &Path, digest: &str) -> Result<(), TebakoError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sidecar = path.with_file_name(format!("{name}.sha256"));
    let body = format!("{digest}  {name}\n");
    crate::publish::write_atomic(&sidecar, body.as_bytes())
}

// ------------------------------------------------------------ mirror base

#[derive(Debug, Clone, PartialEq, Eq)]
enum MirrorBase {
    Local(PathBuf),
    Url(String),
}

impl MirrorBase {
    /// The canonical label (also the state-file key): local paths as
    /// their `file://` URL so `file:///x` and `/x` share one state.
    fn label(&self) -> String {
        match self {
            MirrorBase::Local(dir) => tebako_http::file_url(dir),
            MirrorBase::Url(url) => url.clone(),
        }
    }
}

fn parse_mirror_base(input: &str) -> Result<MirrorBase, TebakoError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(err(
            EX_USAGE,
            "the index mirror is empty — name a file:// or https:// mirror base (no default host exists)",
        ));
    }
    if trimmed.starts_with("http://") {
        return Err(err(
            EX_USAGE,
            format!(
                "the index mirror '{input}' uses http:// — a plaintext mirror is refused; use https:// or file://"
            ),
        ));
    }
    if trimmed.starts_with("https://") {
        let url = trimmed.trim_end_matches('/').to_string();
        Reference::parse(&url).map_err(|e| {
            err(
                EX_USAGE,
                format!("invalid index mirror base '{input}': {e}"),
            )
        })?;
        return Ok(MirrorBase::Url(url));
    }
    if trimmed.starts_with("file://") {
        let reference = Reference::parse(trimmed).map_err(|e| {
            err(
                EX_USAGE,
                format!("invalid index mirror base '{input}': {e}"),
            )
        })?;
        if let Reference::File { path, .. } = reference {
            return Ok(MirrorBase::Local(PathBuf::from(path)));
        }
    }
    if trimmed.contains("://") {
        return Err(err(
            EX_USAGE,
            format!(
                "the index mirror '{input}' is not a supported mirror scheme — use file:// or https:// (no default host exists)"
            ),
        ));
    }
    Ok(MirrorBase::Local(PathBuf::from(trimmed)))
}

fn fetch_bytes<T: Transport>(
    fetcher: &Fetcher<T>,
    base: &MirrorBase,
    rel: &str,
) -> Result<Vec<u8>, TebakoError> {
    match base {
        MirrorBase::Local(dir) => {
            let path = dir.join(rel);
            match std::fs::read(&path) {
                Ok(bytes) => Ok(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "MirrorMissing: the mirror {} does not carry {rel} ({})",
                        base.label(),
                        path.display()
                    ),
                )),
                Err(e) => Err(err(
                    EX_TEBAKO_IO,
                    format!("cannot read {}: {e}", path.display()),
                )),
            }
        }
        MirrorBase::Url(url) => {
            if tebako_resolve::cache::offline() {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "Offline: the index mirror {url} is remote and TEBAKO_OFFLINE=1 — only file:// mirrors resolve"
                    ),
                ));
            }
            let full = format!("{url}/{rel}");
            let reference = Reference::parse(&full).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("invalid index mirror object URL '{full}': {e}"),
                )
            })?;
            match fetcher.fetch(&reference) {
                Ok(fetched) => Ok(fetched.bytes),
                Err(ResolveError::NotFound { .. }) => Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("MirrorMissing: {full} is not served by the mirror"),
                )),
                Err(e) => Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("MirrorMissing: cannot fetch {full}: {e}"),
                )),
            }
        }
    }
}

fn fetch_optional<T: Transport>(
    fetcher: &Fetcher<T>,
    base: &MirrorBase,
    rel: &str,
) -> Result<Option<Vec<u8>>, TebakoError> {
    match base {
        MirrorBase::Local(dir) => match std::fs::read(dir.join(rel)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", dir.join(rel).display()),
            )),
        },
        MirrorBase::Url(url) => {
            if tebako_resolve::cache::offline() {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "Offline: the index mirror {url} is remote and TEBAKO_OFFLINE=1 — only file:// mirrors resolve"
                    ),
                ));
            }
            let full = format!("{url}/{rel}");
            let reference = Reference::parse(&full).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("invalid index mirror object URL '{full}': {e}"),
                )
            })?;
            match fetcher.fetch(&reference) {
                Ok(fetched) => Ok(Some(fetched.bytes)),
                Err(ResolveError::NotFound { .. }) => Ok(None),
                Err(e) => Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("MirrorMissing: cannot fetch {full}: {e}"),
                )),
            }
        }
    }
}

fn parse_sidecar(text: &str, asset: &str) -> Option<String> {
    let mut parts = text.split_whitespace();
    let hex = parts.next()?;
    if !is_sha256_hex(hex) {
        return None;
    }
    if let Some(name) = parts.next() {
        if name.trim_start_matches('*') != asset {
            return None;
        }
    }
    Some(hex.to_ascii_lowercase())
}

fn check_sidecar<T: Transport>(
    fetcher: &Fetcher<T>,
    base: &MirrorBase,
    rel: &str,
    expected: &str,
    what: &str,
) -> Result<(), TebakoError> {
    let sidecar_rel = format!("{rel}.sha256");
    let bytes = match fetch_bytes(fetcher, base, &sidecar_rel) {
        Ok(bytes) => bytes,
        Err(e) if e.code == EX_TEBAKO_IO => return Err(e),
        Err(_) => {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "{what}: the required sha256 sidecar {sidecar_rel} is missing from the mirror (MirrorSidecarMissing)"
                ),
            ))
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let asset = rel.rsplit('/').next().unwrap_or(rel);
    match parse_sidecar(&text, asset) {
        Some(digest) if digest == expected => Ok(()),
        Some(digest) => Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "MirrorDigestMismatch: {what}: {sidecar_rel} pins {digest} but the object's content address is {expected}"
            ),
        )),
        None => Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "MirrorSidecarMalformed: {what}: {sidecar_rel} is not a coreutils sha256 sidecar"
            ),
        )),
    }
}

// -------------------------------------------------------- document parse

fn parse_pointer(bytes: &[u8], label: &str) -> Result<Pointer, TebakoError> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{label}: the index pointer is not UTF-8: {e}"),
        )
    })?;
    let pointer: Pointer = serde_norway::from_str(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{label}: not a tebako index mirror pointer: {e}"),
        )
    })?;
    if pointer.schema_version != INDEX_MIRROR_SCHEMA_VERSION {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{label}: index pointer schema_version {} is not spoken by this build (max {INDEX_MIRROR_SCHEMA_VERSION}) — upgrade tebako",
                pointer.schema_version
            ),
        ));
    }
    if pointer.kind != POINTER_KIND {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{label}: kind '{}' is not '{POINTER_KIND}' — not an index mirror pointer",
                pointer.kind
            ),
        ));
    }
    if !is_sha256_hex(&pointer.snapshot) {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{label}: snapshot '{}' is not a sha256 hex content address",
                pointer.snapshot
            ),
        ));
    }
    Ok(pointer)
}

fn parse_snapshot(bytes: &[u8], label: &str) -> Result<Snapshot, TebakoError> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{label}: the index snapshot is not UTF-8: {e}"),
        )
    })?;
    let snapshot: Snapshot = serde_norway::from_str(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{label}: not a tebako index mirror snapshot: {e}"),
        )
    })?;
    if snapshot.schema_version != INDEX_MIRROR_SCHEMA_VERSION {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{label}: index snapshot schema_version {} is not spoken by this build (max {INDEX_MIRROR_SCHEMA_VERSION}) — upgrade tebako",
                snapshot.schema_version
            ),
        ));
    }
    if snapshot.kind != SNAPSHOT_KIND {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{label}: kind '{}' is not '{SNAPSHOT_KIND}' — not an index mirror snapshot",
                snapshot.kind
            ),
        ));
    }
    for registry in &snapshot.registries {
        if !is_sha256_hex(&registry.document) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{label}: registry '{}' carries document '{}' — not a sha256 content address",
                    registry.reference, registry.document
                ),
            ));
        }
        if !is_sha256_hex(&registry.root) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{label}: registry '{}' carries root '{}' — not a sha256 hex",
                    registry.reference, registry.root
                ),
            ));
        }
    }
    Ok(snapshot)
}

// ------------------------------------------------------ signature arms

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureSummary {
    /// The verified classical arm's issuer keyid.
    pub classical: Option<String>,
    /// The verified PQC arm's issuer keyid.
    pub pqc: Option<String>,
    /// True when no signature arm verified (unsigned or unverifiable).
    pub unsigned: bool,
    /// Loud notes (unsigned accepted, PQC arm present but unverifiable).
    pub notes: Vec<String>,
}

impl SignatureSummary {
    pub fn describe(&self) -> String {
        match (&self.classical, &self.pqc) {
            (Some(c), Some(p)) => format!("classical trusted {c} + pqc trusted {p}"),
            (Some(c), None) => format!("classical trusted {c}"),
            (None, Some(p)) => format!("pqc trusted {p}"),
            (None, None) => "unsigned".to_string(),
        }
    }
}

fn verify_one_arm(
    home: &Path,
    data: &[u8],
    signature: &[u8],
    arm: &str,
    what: &str,
) -> Result<String, TebakoError> {
    let keyring = tebako_signer::verification_keyring(home).unwrap_or_default();
    let outcome = tebako_signer::verify_detached_full(&keyring, data, signature).map_err(|e| {
        let class = if arm == "PQC" {
            "MirrorPqcSignatureInvalid"
        } else {
            "MirrorSignatureInvalid"
        };
        err(
            EX_TEBAKO_SIGNATURE,
            format!("{what}: the {arm} signature cannot be verified: {e} ({class})"),
        )
    })?;
    match outcome {
        VerifyOutcome::Trusted(keyid) => Ok(keyid),
        VerifyOutcome::Untrusted(keyid) => Err(err(
            EX_TEBAKO_TRUST,
            format!(
                "MirrorSignerUntrusted: {what}: the {arm} signature is from {keyid}, which is not in the trust store — pin the key (`tebako keys import`) or remove the mirror"
            ),
        )),
        VerifyOutcome::Invalid(keyid) => {
            let class = if arm == "PQC" {
                "MirrorPqcSignatureInvalid"
            } else {
                "MirrorSignatureInvalid"
            };
            let issuer = keyid.map_or_else(String::new, |k| format!(" (issuer {k})"));
            Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{class}: {what}: the {arm} signature does not validate{issuer} — the bytes were tampered or the signature is forged"
                ),
            ))
        }
    }
}

fn verify_arms(
    home: &Path,
    what: &str,
    unsigned_class: &str,
    data: &[u8],
    classical: Option<&[u8]>,
    pqc: Option<&[u8]>,
    require_signed: bool,
) -> Result<SignatureSummary, TebakoError> {
    let mut notes = Vec::new();
    let mut classical_keyid = None;
    let mut pqc_keyid = None;
    if let Some(sig) = classical {
        classical_keyid = Some(verify_one_arm(home, data, sig, "classical", what)?);
    }
    if let Some(sig) = pqc {
        if tebako_signer::pqc::supports_pqc() {
            pqc_keyid = Some(verify_one_arm(home, data, sig, "PQC", what)?);
        } else if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "MirrorPqcUnverified: {what}: the PQC signature arm is present but this build cannot verify it ({}) — refusing under require-signed",
                    tebako_signer::pqc::compiled_out_reason()
                ),
            ));
        } else {
            notes.push(format!(
                "{what}: the PQC signature arm is present but this build cannot verify it ({}) — the classical arm carries the verdict",
                tebako_signer::pqc::compiled_out_reason()
            ));
        }
    }
    let unsigned = classical_keyid.is_none() && pqc_keyid.is_none();
    if unsigned {
        if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{unsigned_class}: {what} is unsigned and a signed mirror index is required — sign the snapshot with the release key, or unset TEBAKO_REQUIRE_SIGNED / drop --require-signed to accept unsigned mirrors"
                ),
            ));
        }
        notes.push(format!(
            "{what} is unsigned — accepted (unsigned is first-class); set TEBAKO_REQUIRE_SIGNED=1 to refuse unsigned mirrors"
        ));
    }
    Ok(SignatureSummary {
        classical: classical_keyid,
        pqc: pqc_keyid,
        unsigned,
        notes,
    })
}

// ------------------------------------------------------------ state file

/// The per-mirror state file's default path.
pub fn default_state_path(home: &Path, mirror_label: &str) -> PathBuf {
    let digest = sha256_hex(mirror_label.trim_end_matches('/').as_bytes());
    home.join("mirrors").join(format!("{}.yaml", &digest[..16]))
}

fn load_state(path: &Path) -> Result<Option<MirrorState>, TebakoError> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read the index mirror state {}: {e}", path.display()),
            ))
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let state: MirrorState = serde_norway::from_str(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the index mirror state {} does not parse: {e} — fix or remove the state file (it is the replay memory)",
                path.display()
            ),
        )
    })?;
    if state.schema_version != INDEX_MIRROR_SCHEMA_VERSION || state.kind != STATE_KIND {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the index mirror state {} declares schema_version {} kind '{}' — this build speaks {INDEX_MIRROR_SCHEMA_VERSION} '{STATE_KIND}'; fix or remove the state file",
                path.display(),
                state.schema_version,
                state.kind
            ),
        ));
    }
    Ok(Some(state))
}

fn write_state(
    path: &Path,
    mirror_label: &str,
    revision: u64,
    snapshot: &str,
) -> Result<(), TebakoError> {
    let state = MirrorState {
        schema_version: INDEX_MIRROR_SCHEMA_VERSION,
        kind: STATE_KIND.to_string(),
        mirror: mirror_label.to_string(),
        last_revision: revision,
        last_snapshot: snapshot.to_string(),
    };
    let text = to_yaml(&state, "the index mirror state")?;
    crate::publish::write_atomic(path, text.as_bytes())
}

fn check_monotonic(
    state: Option<&MirrorState>,
    min_revision: Option<u64>,
    revision: u64,
    snapshot: &str,
    mirror_label: &str,
) -> Result<(), TebakoError> {
    if let Some(min) = min_revision {
        if revision < min {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorRevisionRollback: the mirror {mirror_label} serves revision {revision} but --min-revision is {min}"
                ),
            ));
        }
    }
    if let Some(state) = state {
        if revision < state.last_revision {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorRevisionRollback: the mirror {mirror_label} serves revision {revision} after revision {} was already seen — a replay/downgrade against the signed status snapshot (refused)",
                    state.last_revision
                ),
            ));
        }
        if revision == state.last_revision && state.last_snapshot != snapshot {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorReplay: the mirror {mirror_label} presents snapshot {snapshot} at revision {revision}, but the last seen snapshot at that revision was {} — a divergent view at one revision",
                    state.last_snapshot
                ),
            ));
        }
    }
    Ok(())
}

// ------------------------------------------------------- load and verify

struct LoadedMirror {
    label: String,
    pointer: Pointer,
    snapshot: Snapshot,
    objects: BTreeMap<String, Vec<u8>>,
    signature: SignatureSummary,
    object_signatures: BTreeMap<String, SignatureSummary>,
    notes: Vec<String>,
}

/// Verification options shared by `index verify` and the resolver path.
#[derive(Debug, Clone, Default)]
pub struct VerifyOptions {
    pub require_signed: bool,
    pub state_path: Option<PathBuf>,
    pub record: bool,
    pub min_revision: Option<u64>,
    pub local_registry: Option<String>,
}

fn load_mirror<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    mirror: &str,
    opts: &VerifyOptions,
) -> Result<LoadedMirror, TebakoError> {
    let base = parse_mirror_base(mirror)?;
    let label = base.label();
    let pointer_bytes = fetch_bytes(fetcher, &base, POINTER_REL)?;
    let pointer = parse_pointer(&pointer_bytes, &format!("{label}/{POINTER_REL}"))?;

    let snap_rel = format!("{SNAPSHOT_DIR_REL}/{}.yaml", pointer.snapshot);
    let snapshot_bytes = fetch_bytes(fetcher, &base, &snap_rel)?;
    let actual = sha256_hex(&snapshot_bytes);
    if actual != pointer.snapshot {
        return Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "MirrorDigestMismatch: {label}/{snap_rel} hashes to {actual} but the pointer names {} — the snapshot bytes were tampered",
                pointer.snapshot
            ),
        ));
    }
    check_sidecar(
        fetcher,
        &base,
        &snap_rel,
        &pointer.snapshot,
        &format!("snapshot {}", pointer.snapshot),
    )?;
    let snapshot = parse_snapshot(&snapshot_bytes, &format!("{label}/{snap_rel}"))?;
    if snapshot.revision != pointer.revision {
        return Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "MirrorPointerMismatch: the pointer claims revision {} but {snap_rel} seals revision {} — the pointer is stale or forged",
                pointer.revision, snapshot.revision
            ),
        ));
    }

    let asc = fetch_optional(fetcher, &base, &format!("{snap_rel}.asc"))?;
    let pqc = fetch_optional(fetcher, &base, &format!("{snap_rel}.pqc.asc"))?;
    let signature = verify_arms(
        home,
        &format!("snapshot {}", pointer.snapshot),
        "UnsignedMirrorSnapshot",
        &snapshot_bytes,
        asc.as_deref(),
        pqc.as_deref(),
        opts.require_signed,
    )?;

    // Revision monotonicity against the last-seen state (and the caller's
    // floor): a mirror can never walk a client back to pre-yank bytes.
    let state_file = opts
        .state_path
        .clone()
        .unwrap_or_else(|| default_state_path(home, &label));
    let state = load_state(&state_file)?;
    check_monotonic(
        state.as_ref(),
        opts.min_revision,
        snapshot.revision,
        &pointer.snapshot,
        &label,
    )?;

    let mut notes = signature.notes.clone();
    let mut objects: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut object_signatures: BTreeMap<String, SignatureSummary> = BTreeMap::new();
    let mut seen_refs: BTreeSet<String> = BTreeSet::new();
    for entry in &snapshot.registries {
        if !seen_refs.insert(entry.reference.clone()) {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorIndexMismatch: the snapshot lists registry '{}' twice",
                    entry.reference
                ),
            ));
        }
        let obj_rel = format!("{OBJECT_DIR_REL}/{}.yaml", entry.document);
        let bytes = fetch_bytes(fetcher, &base, &obj_rel).map_err(|e| {
            if e.code == EX_TEBAKO_UNAVAILABLE {
                err(
                    EX_TEBAKO_LEDGER,
                    format!(
                        "MirrorObjectMissing: the snapshot names registry object {} ({}) but the mirror does not serve {obj_rel}",
                        entry.document, entry.reference
                    ),
                )
            } else {
                e
            }
        })?;
        let digest = sha256_hex(&bytes);
        if digest != entry.document {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorDigestMismatch: registry object {obj_rel} hashes to {digest} but the snapshot names {}",
                    entry.document
                ),
            ));
        }
        check_sidecar(
            fetcher,
            &base,
            &obj_rel,
            &entry.document,
            &format!("registry object {}", entry.document),
        )?;
        let obj_asc = fetch_optional(fetcher, &base, &format!("{obj_rel}.asc"))?;
        let obj_pqc = fetch_optional(fetcher, &base, &format!("{obj_rel}.pqc.asc"))?;
        let obj_sig = verify_arms(
            home,
            &format!("registry object {}", entry.document),
            "UnsignedMirrorObject",
            &bytes,
            obj_asc.as_deref(),
            obj_pqc.as_deref(),
            opts.require_signed,
        )?;
        for note in &obj_sig.notes {
            notes.push(note.clone());
        }
        object_signatures.insert(entry.document.clone(), obj_sig);

        let text = std::str::from_utf8(&bytes).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("{obj_rel}: the registry document is not UTF-8: {e}"),
            )
        })?;
        let registry = Registry::from_yaml(text).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("{obj_rel}: not a valid registry: {e}"),
            )
        })?;
        tebako_shim::registry_status::verify_registry_status_signatures(&registry, None).map_err(
            |e| {
                err(
                    i32::from(tebako_shim::registry_status::registry_error_code(&e)),
                    format!("{obj_rel}: {e}"),
                )
            },
        )?;
        let expected =
            summarize_registry(&entry.reference, &entry.name, &entry.document, &registry)?;
        if expected.registry != *entry {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorObjectInconsistent: the snapshot's registry entry '{}' disagrees with its document {} on its contract fields (rows/root/states/name) — the snapshot was not built from this document",
                    entry.reference, entry.document
                ),
            ));
        }
        // Cross-check the snapshot's rows and status against the document
        // it indexes: a snapshot may not omit a yank the document carries.
        let mut snap_runtime: Vec<IndexEntry> = snapshot
            .runtimes
            .iter()
            .filter(|e| e.registry == entry.reference)
            .cloned()
            .collect();
        let mut snap_payload: Vec<IndexEntry> = snapshot
            .payloads
            .iter()
            .filter(|e| e.registry == entry.reference)
            .cloned()
            .collect();
        snap_runtime.sort_by(|a, b| {
            (&a.kind, &a.name, &a.version, &a.platform).cmp(&(
                &b.kind,
                &b.name,
                &b.version,
                &b.platform,
            ))
        });
        snap_payload.sort_by(|a, b| {
            (&a.kind, &a.name, &a.version, &a.platform).cmp(&(
                &b.kind,
                &b.name,
                &b.version,
                &b.platform,
            ))
        });
        let expected_runtime: Vec<IndexEntry> = expected
            .entries
            .iter()
            .filter(|e| e.kind == "runtime")
            .cloned()
            .collect();
        let expected_payload: Vec<IndexEntry> = expected
            .entries
            .iter()
            .filter(|e| e.kind != "runtime")
            .cloned()
            .collect();
        if snap_runtime != expected_runtime || snap_payload != expected_payload {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorIndexMismatch: the snapshot's rows for '{}' do not match the registry document {} it indexes",
                    entry.reference, entry.document
                ),
            ));
        }
        let mut snap_status: Vec<StatusRow> = snapshot
            .status
            .iter()
            .filter(|s| s.registry == entry.reference)
            .cloned()
            .collect();
        snap_status.sort_by(|a, b| {
            (&a.registry, &a.kind, &a.name, &a.version).cmp(&(
                &b.registry,
                &b.kind,
                &b.name,
                &b.version,
            ))
        });
        for row in &expected.status {
            match snap_status
                .iter()
                .find(|s| s.name == row.name && s.version == row.version)
            {
                None => {
                    return Err(err(
                        EX_TEBAKO_LEDGER,
                        format!(
                            "MirrorYankSuppressed: '{}' {}@{} is {} in the registry document {} but the snapshot carries no status row for it — the mirror would suppress a signed yank/status",
                            entry.reference, row.name, row.version, row.state, entry.document
                        ),
                    ))
                }
                Some(s) if s != row => {
                    return Err(err(
                        EX_TEBAKO_LEDGER,
                        format!(
                            "MirrorStatusMismatch: the snapshot's status row for '{}' {}@{} ({}) disagrees with the registry document {} ({})",
                            entry.reference, row.name, row.version, s.state, entry.document, row.state
                        ),
                    ))
                }
                Some(_) => {}
            }
        }
        if snap_status.len() != expected.status.len() {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorStatusMismatch: the snapshot carries {} status row(s) for '{}' but the registry document {} declares {}",
                    snap_status.len(),
                    entry.reference,
                    entry.document,
                    expected.status.len()
                ),
            ));
        }
        let expected_advisory = expected.advisories.filter(|a| !a.entries.is_empty());
        let snap_advisory = snapshot
            .advisories
            .iter()
            .find(|a| a.registry == entry.reference)
            .cloned();
        if snap_advisory != expected_advisory {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorAdvisoryMismatch: the snapshot's advisories for '{}' disagree with the registry document {}",
                    entry.reference, entry.document
                ),
            ));
        }
        objects.insert(entry.document.clone(), bytes);
    }

    // No orphan rows: every row's registry must be listed above.
    for entry in snapshot.runtimes.iter().chain(snapshot.payloads.iter()) {
        if !seen_refs.contains(&entry.registry) {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorIndexMismatch: row {} {}@{} names registry '{}' which the snapshot does not list",
                    entry.kind, entry.name, entry.version, entry.registry
                ),
            ));
        }
    }
    for row in &snapshot.status {
        if !seen_refs.contains(&row.registry) {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorIndexMismatch: status row {}@{} names registry '{}' which the snapshot does not list",
                    row.name, row.version, row.registry
                ),
            ));
        }
    }
    for block in &snapshot.advisories {
        if !seen_refs.contains(&block.registry) {
            return Err(err(
                EX_TEBAKO_LEDGER,
                format!(
                    "MirrorIndexMismatch: advisories name registry '{}' which the snapshot does not list",
                    block.registry
                ),
            ));
        }
    }

    Ok(LoadedMirror {
        label,
        pointer,
        snapshot,
        objects,
        signature,
        object_signatures,
        notes,
    })
}

// ------------------------------------------- local authoritative check

/// The yank-inclusion gate: when the caller has the authoritative local
/// registry, the snapshot must carry every non-active row it declares
/// with the same state and signed fields — a mirror cannot suppress a
/// signed yank/status revision.
fn check_local_registry(snapshot: &Snapshot, input: &str) -> Result<(), TebakoError> {
    let bytes = crate::registry::read_registry_bytes(input)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{input}: not UTF-8: {e}")))?;
    let registry = Registry::from_yaml(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{input} is not a valid registry: {e}"),
        )
    })?;
    let canonical = canonical_reference(input).unwrap_or_else(|_| input.to_string());
    let digest = sha256_hex(&bytes);
    let entry = snapshot
        .registries
        .iter()
        .find(|r| r.reference == canonical || r.reference == input || r.document == digest);
    let Some(entry) = entry else {
        return Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "MirrorRegistryMissing: the mirror snapshot (revision {}) indexes no registry matching {input} (reference {canonical}, document {digest})",
                snapshot.revision
            ),
        ));
    };
    let lines = crate::registry_log::canonical_lines(&registry)?;
    let root = crate::registry_log::hex(&crate::registry_log::tree_root(&lines));
    if entry.root == root && entry.rows == lines.len() {
        return Ok(());
    }
    let expected = summarize_registry(&entry.reference, &entry.name, &entry.document, &registry)?;
    for row in &expected.status {
        match snapshot
            .status
            .iter()
            .find(|s| s.registry == entry.reference && s.name == row.name && s.version == row.version)
        {
            None => {
                return Err(err(
                    EX_TEBAKO_LEDGER,
                    format!(
                        "MirrorYankSuppressed: the authoritative registry {} declares {}@{} as {} but the mirror snapshot (revision {}) carries no such status row — a mirror may not suppress a signed yank/status revision",
                        entry.reference, row.name, row.version, row.state, snapshot.revision
                    ),
                ))
            }
            Some(s) if s != row => {
                return Err(err(
                    EX_TEBAKO_LEDGER,
                    format!(
                        "MirrorStatusMismatch: the authoritative registry {} declares {}@{} as {} but the mirror snapshot (revision {}) says {}",
                        entry.reference, row.name, row.version, row.state, snapshot.revision, s.state
                    ),
                ))
            }
            Some(_) => {}
        }
    }
    Ok(())
}

// ------------------------------------------------------------ the verbs

/// `tebako registry index verify <mirror>`: full offline verification —
/// pointer digest, snapshot signature arms, object digests + sidecars,
/// snapshot↔object consistency, yank inclusion, revision monotonicity.
pub fn verify<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    mirror: &str,
    opts: &VerifyOptions,
) -> Result<(String, String), TebakoError> {
    let loaded = load_mirror(home, fetcher, mirror, opts)?;
    if let Some(local) = &opts.local_registry {
        check_local_registry(&loaded.snapshot, local)?;
    }
    if opts.record {
        let state_file = opts
            .state_path
            .clone()
            .unwrap_or_else(|| default_state_path(home, &loaded.label));
        write_state(
            &state_file,
            &loaded.label,
            loaded.pointer.revision,
            &loaded.pointer.snapshot,
        )?;
    }
    let human = render_verify(&loaded);
    let json = render_verify_json(&loaded);
    Ok((human, json))
}

fn render_verify(loaded: &LoadedMirror) -> String {
    let snapshot = &loaded.snapshot;
    let yanked = snapshot
        .status
        .iter()
        .filter(|s| s.state == "yanked")
        .count();
    let quarantined = snapshot
        .status
        .iter()
        .filter(|s| s.state == "quarantined")
        .count();
    let withdrawn = snapshot
        .status
        .iter()
        .filter(|s| s.state == "withdrawn")
        .count();
    let mut out = String::new();
    out.push_str(&format!(
        "{}: revision {}, snapshot {}\n",
        loaded.label, snapshot.revision, loaded.pointer.snapshot
    ));
    out.push_str(&format!("  signature: {}\n", loaded.signature.describe()));
    for registry in &snapshot.registries {
        let objects = loaded
            .object_signatures
            .get(&registry.document)
            .map(SignatureSummary::describe)
            .unwrap_or_else(|| "missing".to_string());
        out.push_str(&format!(
            "  registry {}: {} row(s), root {}, document {} (signature: {objects})\n",
            registry.reference, registry.rows, registry.root, registry.document
        ));
    }
    out.push_str(&format!(
        "  rows: {} runtime, {} payload; status: {yanked} yanked, {quarantined} quarantined, {withdrawn} withdrawn\n",
        snapshot.runtimes.len(),
        snapshot.payloads.len()
    ));
    for note in &loaded.notes {
        out.push_str(&format!("  note: {note}\n"));
    }
    out.push_str("index mirror verify: sound\n");
    out
}

fn json_str(value: &str) -> tebako_json::Value {
    tebako_json::Value::String(value.to_string())
}

fn render_verify_json(loaded: &LoadedMirror) -> String {
    use tebako_json::Value as J;
    let snapshot = &loaded.snapshot;
    let registries: Vec<J> = snapshot
        .registries
        .iter()
        .map(|r| {
            J::Object(vec![
                ("name".to_string(), json_str(&r.name)),
                ("reference".to_string(), json_str(&r.reference)),
                ("document".to_string(), json_str(&r.document)),
                ("rows".to_string(), J::Number(r.rows.to_string())),
                ("root".to_string(), json_str(&r.root)),
                (
                    "signature".to_string(),
                    json_str(
                        &loaded
                            .object_signatures
                            .get(&r.document)
                            .map(SignatureSummary::describe)
                            .unwrap_or_else(|| "missing".to_string()),
                    ),
                ),
            ])
        })
        .collect();
    let doc = J::Object(vec![
        (
            "index_mirror_schema".to_string(),
            J::Number(INDEX_MIRROR_SCHEMA_VERSION.to_string()),
        ),
        ("verb".to_string(), json_str("verify")),
        ("mirror".to_string(), json_str(&loaded.label)),
        (
            "revision".to_string(),
            J::Number(snapshot.revision.to_string()),
        ),
        ("snapshot".to_string(), json_str(&loaded.pointer.snapshot)),
        ("signed".to_string(), J::Bool(!loaded.signature.unsigned)),
        (
            "signature".to_string(),
            json_str(&loaded.signature.describe()),
        ),
        ("registries".to_string(), J::Array(registries)),
        (
            "runtimes".to_string(),
            J::Number(snapshot.runtimes.len().to_string()),
        ),
        (
            "payloads".to_string(),
            J::Number(snapshot.payloads.len().to_string()),
        ),
        (
            "status".to_string(),
            J::Number(snapshot.status.len().to_string()),
        ),
        (
            "notes".to_string(),
            J::Array(loaded.notes.iter().map(|n| json_str(n)).collect()),
        ),
        ("verdict".to_string(), json_str("sound")),
    ]);
    format!("{}\n", tebako_json::to_string(&doc))
}

/// `tebako registry index build`: render the CLI report (human, JSON).
pub fn build_report(outcome: &BuildOutcome) -> (String, String) {
    use tebako_json::Value as J;
    let mut human = String::new();
    human.push_str(&format!(
        "built index mirror {}: revision {}, snapshot {}\n",
        outcome.out_dir.display(),
        outcome.revision,
        outcome.snapshot
    ));
    let sig = match (&outcome.keyid, &outcome.pqc_keyid) {
        (Some(c), Some(p)) => format!("classical trust {c} + pqc trust {p}"),
        (Some(c), None) => format!("classical trust {c}"),
        (None, Some(p)) => format!("pqc trust {p}"),
        (None, None) => "unsigned".to_string(),
    };
    human.push_str(&format!(
        "  signed: {sig}\n  header: v1/index.yaml\n  snapshot: v1/snapshots/{}.yaml (+ .sha256, .asc)\n  objects: {} registry document(s) under v1/objects/\n",
        outcome.snapshot, outcome.objects
    ));
    for registry in &outcome.registries {
        human.push_str(&format!(
            "  registry {}: {} row(s), root {}, document {}\n",
            registry.reference, registry.rows, registry.root, registry.document
        ));
    }
    let json = J::Object(vec![
        (
            "index_mirror_schema".to_string(),
            J::Number(INDEX_MIRROR_SCHEMA_VERSION.to_string()),
        ),
        ("verb".to_string(), json_str("build")),
        (
            "mirror".to_string(),
            json_str(&outcome.out_dir.display().to_string()),
        ),
        (
            "revision".to_string(),
            J::Number(outcome.revision.to_string()),
        ),
        ("snapshot".to_string(), json_str(&outcome.snapshot)),
        ("signed".to_string(), J::Bool(outcome.signed)),
        (
            "keyid".to_string(),
            outcome.keyid.as_deref().map_or(J::Null, json_str),
        ),
        (
            "pqc_keyid".to_string(),
            outcome.pqc_keyid.as_deref().map_or(J::Null, json_str),
        ),
        (
            "objects".to_string(),
            J::Number(outcome.objects.to_string()),
        ),
        (
            "registries".to_string(),
            J::Array(
                outcome
                    .registries
                    .iter()
                    .map(|r| {
                        J::Object(vec![
                            ("name".to_string(), json_str(&r.name)),
                            ("reference".to_string(), json_str(&r.reference)),
                            ("document".to_string(), json_str(&r.document)),
                            ("rows".to_string(), J::Number(r.rows.to_string())),
                            ("root".to_string(), json_str(&r.root)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    (human, format!("{}\n", tebako_json::to_string(&json)))
}

/// The resolver path: fetch a registry document through a mirror and
/// return the parsed, status-verified registry. The exact bytes were
/// digest-, sidecar- and signature-verified above; the book's pinned
/// fingerprint (when any) is applied to the registry status block too.
pub fn resolve_registry_via_mirror<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    mirror: &str,
    registry_ref: &str,
    require_signed: bool,
    signing_fingerprint: Option<&str>,
) -> Result<(Vec<u8>, Registry), TebakoError> {
    let opts = VerifyOptions {
        require_signed: require_signed || crate::install::require_signed(),
        state_path: None,
        record: false,
        min_revision: None,
        local_registry: None,
    };
    let loaded = load_mirror(home, fetcher, mirror, &opts)?;
    let wanted = canonical_reference(registry_ref).unwrap_or_else(|_| registry_ref.to_string());
    let entry = loaded
        .snapshot
        .registries
        .iter()
        .find(|r| r.reference == wanted || r.reference == registry_ref);
    let Some(entry) = entry else {
        let refs: Vec<&str> = loaded
            .snapshot
            .registries
            .iter()
            .map(|r| r.reference.as_str())
            .collect();
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "MirrorRegistryMissing: the index mirror {} (revision {}) indexes no registry matching '{registry_ref}' — indexed: {}",
                loaded.label,
                loaded.snapshot.revision,
                if refs.is_empty() { "(none)".to_string() } else { refs.join(", ") }
            ),
        ));
    };
    let bytes = loaded
        .objects
        .get(&entry.document)
        .cloned()
        .ok_or_else(|| {
            err(
                EX_TEBAKO_LEDGER,
                format!(
                "MirrorObjectMissing: the mirror does not carry the document {} for {registry_ref}",
                entry.document
            ),
            )
        })?;
    let text = std::str::from_utf8(&bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("mirror object {} is not UTF-8: {e}", entry.document),
        )
    })?;
    let registry = Registry::from_yaml(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "mirror object {} is not a valid registry: {e}",
                entry.document
            ),
        )
    })?;
    tebako_shim::registry_status::verify_registry_status_signatures(&registry, signing_fingerprint)
        .map_err(|e| {
            err(
                i32::from(tebako_shim::registry_status::registry_error_code(&e)),
                e.to_string(),
            )
        })?;
    let state_file = default_state_path(home, &loaded.label);
    write_state(
        &state_file,
        &loaded.label,
        loaded.pointer.revision,
        &loaded.pointer.snapshot,
    )?;
    Ok((bytes, registry))
}

/// `tebako registry index resolve <mirror> --registry-ref <ref>`: verify
/// the mirror and emit the named registry's exact bytes.
#[allow(clippy::too_many_arguments)]
pub fn resolve_verb<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    mirror: &str,
    registry_ref: &str,
    out: Option<&Path>,
    require_signed: bool,
    state_path: Option<PathBuf>,
    record: bool,
) -> Result<(String, String), TebakoError> {
    let opts = VerifyOptions {
        require_signed: require_signed || crate::install::require_signed(),
        state_path,
        record: false,
        min_revision: None,
        local_registry: None,
    };
    let loaded = load_mirror(home, fetcher, mirror, &opts)?;
    let wanted = canonical_reference(registry_ref).unwrap_or_else(|_| registry_ref.to_string());
    let entry = loaded
        .snapshot
        .registries
        .iter()
        .find(|r| r.reference == wanted || r.reference == registry_ref);
    let Some(entry) = entry else {
        let refs: Vec<&str> = loaded
            .snapshot
            .registries
            .iter()
            .map(|r| r.reference.as_str())
            .collect();
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "MirrorRegistryMissing: the index mirror {} (revision {}) indexes no registry matching '{registry_ref}' — indexed: {}",
                loaded.label,
                loaded.snapshot.revision,
                if refs.is_empty() { "(none)".to_string() } else { refs.join(", ") }
            ),
        ));
    };
    let bytes = loaded
        .objects
        .get(&entry.document)
        .cloned()
        .ok_or_else(|| {
            err(
                EX_TEBAKO_LEDGER,
                format!(
                "MirrorObjectMissing: the mirror does not carry the document {} for {registry_ref}",
                entry.document
            ),
            )
        })?;
    if let Some(path) = out {
        crate::publish::write_atomic(path, &bytes)?;
    }
    if record {
        let state_file = opts
            .state_path
            .clone()
            .unwrap_or_else(|| default_state_path(home, &loaded.label));
        write_state(
            &state_file,
            &loaded.label,
            loaded.pointer.revision,
            &loaded.pointer.snapshot,
        )?;
    }
    let human = format!(
        "{}: revision {}, snapshot {}\n  registry {}: {} row(s), root {}, document {}\n  bytes: {} -> {}\nindex mirror resolve: sound\n",
        loaded.label,
        loaded.snapshot.revision,
        loaded.pointer.snapshot,
        entry.reference,
        entry.rows,
        entry.root,
        entry.document,
        entry.document,
        out.map_or_else(|| "(not written; pass --out <path>)".to_string(), |p| p.display().to_string())
    );
    use tebako_json::Value as J;
    let json = J::Object(vec![
        (
            "index_mirror_schema".to_string(),
            J::Number(INDEX_MIRROR_SCHEMA_VERSION.to_string()),
        ),
        ("verb".to_string(), json_str("resolve")),
        ("mirror".to_string(), json_str(&loaded.label)),
        (
            "revision".to_string(),
            J::Number(loaded.snapshot.revision.to_string()),
        ),
        ("snapshot".to_string(), json_str(&loaded.pointer.snapshot)),
        ("registry".to_string(), json_str(&entry.reference)),
        ("document".to_string(), json_str(&entry.document)),
        ("rows".to_string(), J::Number(entry.rows.to_string())),
        ("root".to_string(), json_str(&entry.root)),
        (
            "out".to_string(),
            out.map_or(J::Null, |p| json_str(&p.display().to_string())),
        ),
        ("verdict".to_string(), json_str("sound")),
    ]);
    Ok((human, format!("{}\n", tebako_json::to_string(&json))))
}

/// The mirror base for a registry-book entry (spec 41 §10): `TEBAKO_MIRROR`
/// selects (`off`/`none` disables, anything else overrides), else the
/// entry's authored `mirror_index:`. Absent everywhere = no mirror — there
/// is no default host.
pub fn mirror_base_for(entry: &tebako_shim::config::RegistryBookEntry) -> Option<String> {
    match std::env::var(MIRROR_ENV) {
        Ok(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                entry.mirror_index.clone()
            } else if matches!(trimmed, "off" | "none" | "disabled" | "0") {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Err(_) => entry.mirror_index.clone(),
    }
}
