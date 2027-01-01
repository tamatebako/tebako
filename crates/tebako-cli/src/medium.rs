//! The sneakernet medium (spec 50 §9): a directory an operator carries
//! between a connected host and an air-gapped appliance, carrying a
//! signed **media manifest** (`MEDIUM.yaml`) that pins every media file
//! by sha256 + size and the bundle digests of the bundles it carries.
//!
//! ```text
//! tebako bundle medium <artifact>... --output <dir|archive>
//!        (--expires <rfc3339> | --max-age <days>) [--revision <n>]
//!        [--key <keyid> | --key-file <path>]
//!        [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
//! tebako bundle verify <medium|MEDIUM.yaml> [--print-digest-banner] [--json]
//! ```
//!
//! The manifest is TUF-shaped: a **monotonic `revision`**, an **`expires`**
//! timestamp, the sha256 + size of every media file, and the bundle
//! digests of the bundles on the medium. It is signed with BOTH arms
//! (classical detached OpenPGP + PQC) through the compliance signing lane
//! — the delta's own rule. `bundle verify` checks the arms, every media
//! file and the completeness of the medium offline, then refuses an
//! expired manifest (84) and a rollback or replay of an accepted revision
//! (85) **by name**, recording the accepted revision in
//! `$TEBAKO_HOME/medium-state.yaml` only after full verification.
//!
//! `--print-digest-banner` prints the small-metadata channel: a compact
//! text block (revision, expiry, manifest digest, file count, signer)
//! short enough for a QR code, so a human can compare the value read off
//! the connected host against the appliance's own output out of band.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tebako_resolve::sha256_hex;

use crate::compliance::{self, SigningKeys};
use crate::error::TebakoError;

/// The media manifest's file name (YAML, schema 1).
pub const MEDIUM_FILE: &str = "MEDIUM.yaml";
/// The media manifest's schema version (1 forever, additive-only).
pub const MEDIUM_SCHEMA_VERSION: u32 = 1;
/// The host-side accepted-revision record (`$TEBAKO_HOME/medium-state.yaml`).
pub const MEDIUM_STATE_FILE: &str = "medium-state.yaml";
/// The `--json` document's version key and value.
pub const DOCUMENT_KEY: &str = "medium_schema";
pub const DOCUMENT_VERSION: u64 = 1;

const EX_USAGE: i32 = 65;
const EX_INTEGRITY: i32 = 70;
const EX_SIGNATURE: i32 = 71;
const EX_IO: i32 = 74;
/// The advisory/freshness class (spec 50 §6) — an expired manifest.
pub const EX_ADVISORY: i32 = tpkg::EX_TEBAKO_ADVISORY;
/// The rollback class (spec 50 §6/§9) — an older or replayed revision.
pub const EX_ROLLBACK: i32 = tpkg::EX_TEBAKO_ROLLBACK;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn parse_time(what: &str, value: &str) -> Result<u64, TebakoError> {
    crate::audit::parse_time(value).map_err(|_| {
        err(
            EX_USAGE,
            format!("{what} '{value}' is not RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)"),
        )
    })
}

// ---------------------------------------------------------------------
// The document shapes
// ---------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct GeneratorDoc {
    name: String,
    version: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SignerDoc {
    keyid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pqc_keyid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ArmDoc {
    path: String,
    arm: String,
    keyid: String,
    covers: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SignaturesDoc {
    arms: Vec<ArmDoc>,
}

/// One media file: its path on the medium, its role, and the digest +
/// size that pin its bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MediumFile {
    path: String,
    role: String,
    sha256: String,
    size: u64,
}

/// The bundle-level identity of one carried artifact: a bundle's own
/// bundle digest (+ payload identity), a delta's base/target digests, or
/// an advisory bundle's manifest digest.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct MediumArtifact {
    path: String,
    role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bundle_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_bundle_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_bundle_digest: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct MediumDoc {
    medium_manifest_schema: u32,
    generated_at: String,
    generator: GeneratorDoc,
    revision: u64,
    expires: String,
    files: Vec<MediumFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<MediumArtifact>,
    signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signer: Option<SignerDoc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signatures: Option<SignaturesDoc>,
}

/// `$TEBAKO_HOME/medium-state.yaml` (schema 1): the accepted revision.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MediumState {
    pub schema_version: u32,
    pub revision: u64,
    pub manifest_digest: String,
    pub expires: String,
    pub files: u64,
    pub accepted_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl MediumState {
    /// The accepted revision this host recorded, or `None` when no
    /// medium was ever verified here.
    pub fn accepted_revision(&self) -> u64 {
        self.revision
    }
}

// ---------------------------------------------------------------------
// The request + outcomes
// ---------------------------------------------------------------------

/// The inputs of one `tebako bundle medium` run.
#[derive(Debug, Clone)]
pub struct MediumRequest<'a> {
    /// The artifacts to place on the medium: verified bundles, deltas and
    /// advisory bundles (directories or `.tar.gz` archives).
    pub artifacts: &'a [PathBuf],
    /// The output path: a medium directory, or a `.tar.gz` / `.tgz` file.
    pub output: &'a Path,
    /// `--revision <n>`: the monotonic revision (default: the host's
    /// accepted revision + 1, or 1 when no medium was accepted yet).
    pub revision: Option<u64>,
    /// `--expires <rfc3339>`: the manifest's absolute expiry.
    pub expires: Option<&'a str>,
    /// `--max-age <days>`: the expiry as a window from `generated_at`.
    pub max_age_days: Option<u64>,
    /// The signing key flags (both arms are required for a medium).
    pub keys: &'a SigningKeys,
}

/// What a `bundle medium` run produced.
#[derive(Debug, Clone)]
pub struct MediumOutcome {
    pub dir: Option<PathBuf>,
    pub archive: Option<PathBuf>,
    pub revision: u64,
    pub expires: String,
    pub generated_at: String,
    pub manifest_digest: String,
    pub files: Vec<(String, String, u64)>,
    pub artifacts: Vec<(String, String, Option<String>, Option<String>)>,
    pub keyid: String,
    pub pqc_keyid: String,
}

/// What a `bundle verify <medium>` run confirmed.
#[derive(Debug, Clone)]
pub struct MediumVerifyOutcome {
    /// The medium root directory.
    pub root: PathBuf,
    pub revision: u64,
    pub expires: String,
    pub generated_at: String,
    pub manifest_digest: String,
    pub files: Vec<(String, String, u64)>,
    pub artifacts: Vec<(String, String, Option<String>, Option<String>)>,
    pub keyid: String,
    pub pqc_keyid: Option<String>,
    /// The revision the host had accepted before this run, when any.
    pub previous_revision: Option<u64>,
    /// Whether the accepted-revision record advanced on this run.
    pub recorded: bool,
}

impl MediumVerifyOutcome {
    /// The small-metadata channel: a compact text block a human compares
    /// against an out-of-band value (short enough for a QR code).
    pub fn digest_banner(&self) -> String {
        format!(
            "-----BEGIN TEBAKO MEDIUM DIGEST-----\nmedium sha256:{}\nrevision {}\nexpires {}\nfiles {}\nsigner {}\n-----END TEBAKO MEDIUM DIGEST-----",
            self.manifest_digest,
            self.revision,
            self.expires,
            self.files.len(),
            self.keyid
        )
    }
}

// ---------------------------------------------------------------------
// The accepted-revision state
// ---------------------------------------------------------------------

fn read_medium_state(home: &Path) -> Result<Option<MediumState>, TebakoError> {
    let path = home.join(MEDIUM_STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(err(
                EX_IO,
                format!("medium state record {} is unreadable: {e}", path.display()),
            ))
        }
    };
    let state: MediumState = serde_norway::from_str(&text).map_err(|e| {
        err(
            EX_USAGE,
            format!("medium state record {} does not parse: {e}", path.display()),
        )
    })?;
    if state.schema_version != 1 {
        return Err(err(
            EX_USAGE,
            format!(
                "medium state record {} carries schema_version {} — this tebako reads 1",
                path.display(),
                state.schema_version
            ),
        ));
    }
    Ok(Some(state))
}

fn write_medium_state(home: &Path, state: &MediumState) -> Result<(), TebakoError> {
    let path = home.join(MEDIUM_STATE_FILE);
    let text = serde_norway::to_string(state)
        .map_err(|e| err(EX_IO, format!("cannot render {}: {e}", path.display())))?;
    let tmp = home.join(format!("{MEDIUM_STATE_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| err(EX_IO, format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &path)
        .map_err(|e| err(EX_IO, format!("cannot write {}: {e}", path.display())))
}

// ---------------------------------------------------------------------
// `tebako bundle medium`
// ---------------------------------------------------------------------

/// Read the endpoint identities of one delta manifest (a `DELTA.yaml` on
/// a medium — read, never applied; the delta's own signature and blob
/// checks run when the delta is applied).
#[derive(Debug, serde::Deserialize)]
struct DeltaEndpoints {
    delta_bundle_schema: u32,
    base: DeltaSide,
    target: DeltaSide,
}

#[derive(Debug, serde::Deserialize)]
struct DeltaSide {
    bundle_digest: String,
    payload: String,
    version: String,
}

#[derive(Debug, serde::Deserialize)]
struct AdvisoryIdentity {
    advisory_bundle_schema: u32,
}

fn place_artifact(
    source: &Path,
    staging: &Path,
    names: &mut BTreeSet<String>,
) -> Result<(MediumFile, Option<MediumArtifact>), TebakoError> {
    use crate::bundle;
    let staged = bundle::stage_source_marked_any(
        source,
        &[
            tebako_verify::bundle::DESCRIPTOR_FILE,
            bundle::DELTA_FILE,
            "advisory-bundle.yaml",
        ],
        "medium artifact",
    )?;
    let root = &staged.root;
    let name = if source.is_dir() {
        let dir_name = source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if dir_name.is_empty() {
            return Err(err(
                EX_USAGE,
                format!(
                    "medium artifact {} has no directory name to place on the medium",
                    source.display()
                ),
            ));
        }
        format!("{dir_name}.tar.gz")
    } else {
        source
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    tebako_verify::bundle::validate_rel_path("medium artifact name", &name, EX_USAGE)?;
    if name == MEDIUM_FILE || name.starts_with("signatures/") {
        return Err(err(
            EX_USAGE,
            format!("medium artifact name '{name}' collides with the medium's own manifest layout"),
        ));
    }
    if !names.insert(name.clone()) {
        return Err(err(
            EX_USAGE,
            format!(
                "two medium artifacts share the name '{name}' — give the sources distinct names"
            ),
        ));
    }
    let placed = staging.join(&name);
    if source.is_dir() {
        let base = name.trim_end_matches(".tar.gz").to_string();
        bundle::pack_to(source, bundle::ArchiveFormat::TarGz, &base, &placed)?;
    } else {
        std::fs::copy(source, &placed).map_err(|e| {
            err(
                EX_IO,
                format!("cannot place {} on the medium: {e}", source.display()),
            )
        })?;
    }
    let bytes = std::fs::read(&placed)
        .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", placed.display())))?;
    let sha256 = sha256_hex(&bytes);
    let size = bytes.len() as u64;

    let (role, artifact) = if root.join(tebako_verify::bundle::DESCRIPTOR_FILE).is_file() {
        let verified = bundle::verify_root(root)?;
        let digest = bundle::bundle_digest_of(&verified.manifest);
        let identity = tebako_verify::bundle::identity_of(&verified.descriptor);
        (
            "bundle",
            Some(MediumArtifact {
                path: name.clone(),
                role: "bundle".to_string(),
                payload: Some(identity.payload),
                version: Some(identity.version),
                bundle_digest: Some(digest),
                base_bundle_digest: None,
                target_bundle_digest: None,
            }),
        )
    } else if root.join(bundle::DELTA_FILE).is_file() {
        let text = std::fs::read_to_string(root.join(bundle::DELTA_FILE)).map_err(|e| {
            err(
                EX_IO,
                format!(
                    "cannot read {}: {e}",
                    root.join(bundle::DELTA_FILE).display()
                ),
            )
        })?;
        let delta: DeltaEndpoints = serde_norway::from_str(&text).map_err(|e| {
            err(
                EX_USAGE,
                format!(
                    "delta manifest {}: {e}",
                    root.join(bundle::DELTA_FILE).display()
                ),
            )
        })?;
        if delta.delta_bundle_schema != 1 {
            return Err(err(
                EX_USAGE,
                format!(
                    "delta manifest {} carries delta_bundle_schema {} — this tebako reads 1",
                    root.join(bundle::DELTA_FILE).display(),
                    delta.delta_bundle_schema
                ),
            ));
        }
        (
            "delta",
            Some(MediumArtifact {
                path: name.clone(),
                role: "delta".to_string(),
                payload: Some(delta.target.payload.clone()),
                version: Some(delta.target.version.clone()),
                bundle_digest: None,
                base_bundle_digest: Some(delta.base.bundle_digest.clone()),
                target_bundle_digest: Some(delta.target.bundle_digest.clone()),
            }),
        )
    } else if root.join("advisory-bundle.yaml").is_file() {
        let manifest = root.join("advisory-bundle.yaml");
        let manifest_bytes = std::fs::read(&manifest)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", manifest.display())))?;
        let doc: AdvisoryIdentity =
            serde_norway::from_str(&String::from_utf8_lossy(&manifest_bytes)).map_err(|e| {
                err(
                    EX_USAGE,
                    format!("advisory manifest {}: {e}", manifest.display()),
                )
            })?;
        if doc.advisory_bundle_schema != 1 {
            return Err(err(
                EX_USAGE,
                format!(
                    "advisory manifest {} carries advisory_bundle_schema {} — this tebako reads 1",
                    manifest.display(),
                    doc.advisory_bundle_schema
                ),
            ));
        }
        (
            "advisory",
            Some(MediumArtifact {
                path: name.clone(),
                role: "advisory".to_string(),
                payload: None,
                version: None,
                bundle_digest: Some(format!("sha256:{}", sha256_hex(&manifest_bytes))),
                base_bundle_digest: None,
                target_bundle_digest: None,
            }),
        )
    } else {
        return Err(err(
            EX_USAGE,
            format!(
                "medium artifact {} carries no BUNDLE.yaml, DELTA.yaml or advisory-bundle.yaml — only bundles, deltas and advisory bundles ride a medium",
                source.display()
            ),
        ));
    };

    Ok((
        MediumFile {
            path: name,
            role: role.to_string(),
            sha256,
            size,
        },
        artifact,
    ))
}

fn write_medium_doc(path: &Path, doc: &MediumDoc) -> Result<(), TebakoError> {
    let text = serde_norway::to_string(doc)
        .map_err(|e| err(EX_USAGE, format!("cannot render {}: {e}", path.display())))?;
    std::fs::write(path, text)
        .map_err(|e| err(EX_IO, format!("cannot write {}: {e}", path.display())))
}

/// `tebako bundle medium <artifact>... --output <dir|archive>` — assemble
/// a sneakernet medium with its signed media manifest (spec 50 §9).
pub fn produce(req: &MediumRequest, home: &Path) -> Result<MediumOutcome, TebakoError> {
    if !req.keys.classical_requested() {
        return Err(err(
            EX_USAGE,
            "bundle medium must be signed with both arms (classical + PQC): pass --key <keyid> or --key-file <path> with a dual-mode (PQC-capable) key, or --pqc-key/--pqc-key-file",
        ));
    }
    if req.artifacts.is_empty() {
        return Err(err(
            EX_USAGE,
            "bundle medium carries at least one artifact (a bundle, a delta or an advisory bundle)",
        ));
    }
    if req.expires.is_some() && req.max_age_days.is_some() {
        return Err(err(
            EX_USAGE,
            "pass --expires <rfc3339> OR --max-age <days>, not both — a media manifest carries one expiry",
        ));
    }
    if req.expires.is_none() && req.max_age_days.is_none() {
        return Err(err(
            EX_USAGE,
            "a media manifest must carry an expiry: pass --expires <rfc3339> or --max-age <days>",
        ));
    }
    let generated_at = crate::reproducible_stamp();
    let generated_unix = parse_time("medium generated_at", &generated_at)?;
    let (expires, expires_unix) = match (req.expires, req.max_age_days) {
        (Some(raw), _) => {
            let unix = parse_time("--expires", raw)?;
            (crate::audit_event::rfc3339_utc(unix), unix)
        }
        (None, Some(days)) => {
            let unix = generated_unix.saturating_add(days.saturating_mul(86_400));
            (crate::audit_event::rfc3339_utc(unix), unix)
        }
        (None, None) => unreachable!("checked above"),
    };
    if expires_unix <= generated_unix {
        return Err(err(
            EX_USAGE,
            format!(
                "the media manifest expiry {expires} is not after its generation stamp {generated_at} — a medium is never born expired"
            ),
        ));
    }
    let revision = match req.revision {
        Some(revision) => revision,
        None => read_medium_state(home)?
            .map(|state| state.revision.saturating_add(1))
            .unwrap_or(1),
    };
    if revision == 0 {
        return Err(err(
            EX_USAGE,
            "a media manifest revision is a positive integer (the monotonic revision starts at 1)",
        ));
    }
    let output = req.output;
    if output.exists() {
        return Err(err(
            EX_USAGE,
            format!(
                "medium output {} already exists — choose an empty path (a medium never overwrites)",
                output.display()
            ),
        ));
    }
    let archive_mode = crate::bundle::is_archive_path(output);
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging = crate::bundle::fresh_staging_dir(parent, "medium-staging")?;
    let result = (|| -> Result<MediumOutcome, TebakoError> {
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut files: Vec<MediumFile> = Vec::new();
        let mut artifacts: Vec<MediumArtifact> = Vec::new();
        for source in req.artifacts {
            let (file, artifact) = place_artifact(source, &staging, &mut names)?;
            files.push(file);
            if let Some(artifact) = artifact {
                artifacts.push(artifact);
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        artifacts.sort_by(|a, b| a.path.cmp(&b.path));
        let mut doc = MediumDoc {
            medium_manifest_schema: MEDIUM_SCHEMA_VERSION,
            generated_at: generated_at.clone(),
            generator: GeneratorDoc {
                name: "tebako".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            revision,
            expires: expires.clone(),
            files: files.clone(),
            artifacts: artifacts.clone(),
            signed: true,
            signer: None,
            signatures: None,
        };
        let manifest_path = staging.join(MEDIUM_FILE);
        write_medium_doc(&manifest_path, &doc)?;
        // Pass 1 learns the signer keyids; pass 2 signs the final bytes
        // (the manifest records its own arms).
        let first =
            compliance::sign_paths_with(home, req.keys, std::slice::from_ref(&manifest_path))?;
        let Some(pqc_keyid) = first.pqc_keyid.clone() else {
            let _ =
                std::fs::remove_file(manifest_path.with_file_name(format!("{MEDIUM_FILE}.asc")));
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "bundle medium must be signed with both arms (classical + PQC): the signing key {} carries no PQC arm — use a dual-mode key or pass --pqc-key/--pqc-key-file",
                    first.keyid
                ),
            ));
        };
        let arms = vec![
            ArmDoc {
                path: compliance::signature_path_for(MEDIUM_FILE, false),
                arm: "classical".to_string(),
                keyid: first.keyid.clone(),
                covers: MEDIUM_FILE.to_string(),
            },
            ArmDoc {
                path: compliance::signature_path_for(MEDIUM_FILE, true),
                arm: "pqc".to_string(),
                keyid: pqc_keyid.clone(),
                covers: MEDIUM_FILE.to_string(),
            },
        ];
        doc.signer = Some(SignerDoc {
            keyid: first.keyid.clone(),
            pqc_keyid: Some(pqc_keyid.clone()),
        });
        doc.signatures = Some(SignaturesDoc { arms });
        write_medium_doc(&manifest_path, &doc)?;
        let second =
            compliance::sign_paths_with(home, req.keys, std::slice::from_ref(&manifest_path))?;
        if second.keyid != first.keyid || second.pqc_keyid.as_deref() != Some(pqc_keyid.as_str()) {
            return Err(err(
                EX_SIGNATURE,
                "bundle medium: the signing key resolved differently on the second signing pass — refusing to emit",
            ));
        }
        compliance::move_signature_pair(&staging, MEDIUM_FILE, true)?;
        let manifest_bytes = std::fs::read(&manifest_path).map_err(|e| {
            err(
                EX_IO,
                format!("cannot read {}: {e}", manifest_path.display()),
            )
        })?;
        Ok(MediumOutcome {
            dir: None,
            archive: None,
            revision,
            expires: expires.clone(),
            generated_at: generated_at.clone(),
            manifest_digest: sha256_hex(&manifest_bytes),
            files: files
                .iter()
                .map(|f| (f.path.clone(), f.sha256.clone(), f.size))
                .collect(),
            artifacts: artifacts
                .iter()
                .map(|a| {
                    (
                        a.path.clone(),
                        a.role.clone(),
                        a.payload.clone(),
                        a.version.clone(),
                    )
                })
                .collect(),
            keyid: first.keyid,
            pqc_keyid,
        })
    })();
    let mut outcome = match result {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    if archive_mode {
        let base = crate::bundle::archive_base(output);
        let packed = crate::bundle::pack_dir_deterministic(&staging, output, &base, &[]);
        let _ = std::fs::remove_dir_all(&staging);
        packed?;
        outcome.archive = Some(output.to_path_buf());
    } else if let Err(e) = std::fs::rename(&staging, output) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err(
            EX_USAGE,
            format!(
                "cannot move the staged medium into {}: {e}",
                output.display()
            ),
        ));
    } else {
        outcome.dir = Some(output.to_path_buf());
    }
    crate::bundle::journal(
        home,
        &format!(
            "event=medium-produced revision={} files={} expires={} manifest=sha256:{} source={}",
            outcome.revision,
            outcome.files.len(),
            outcome.expires,
            outcome.manifest_digest,
            output.display()
        ),
    );
    Ok(outcome)
}

// ---------------------------------------------------------------------
// `tebako bundle verify <medium|MEDIUM.yaml>`
// ---------------------------------------------------------------------

/// The medium root + manifest path for a `<medium|manifest>` argument.
fn resolve_medium_target(target: &Path) -> Result<(PathBuf, PathBuf), TebakoError> {
    if target.is_dir() {
        let manifest = target.join(MEDIUM_FILE);
        if !manifest.is_file() {
            return Err(err(
                EX_USAGE,
                format!(
                    "{} carries no {MEDIUM_FILE} — not a sneakernet medium",
                    target.display()
                ),
            ));
        }
        return Ok((target.to_path_buf(), manifest));
    }
    if target
        .file_name()
        .map(|n| n == MEDIUM_FILE)
        .unwrap_or(false)
    {
        let root = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return Ok((root, target.to_path_buf()));
    }
    Err(err(
        EX_USAGE,
        format!(
            "{} is neither a medium directory (carrying {MEDIUM_FILE}) nor a {MEDIUM_FILE} path",
            target.display()
        ),
    ))
}

/// Every regular file under `root`, as medium-relative `/` paths.
fn walk_medium(root: &Path) -> Result<Vec<String>, TebakoError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), TebakoError> {
        let mut children: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let path = child.path();
            let name = child.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| err(EX_IO, format!("cannot stat {}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(err(
                    EX_INTEGRITY,
                    format!(
                        "medium file '{rel}' is a symlink — a medium carries regular files only"
                    ),
                ));
            }
            if meta.is_dir() {
                walk(&path, &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(root, "", &mut out)?;
    Ok(out)
}

fn verify_medium_signatures(
    root: &Path,
    doc: &MediumDoc,
    home: &Path,
) -> Result<(String, Option<String>), TebakoError> {
    let Some(signer) = &doc.signer else {
        return Err(err(
            EX_SIGNATURE,
            format!("media manifest {MEDIUM_FILE} claims signed but records no signer — refusing an unverifiable medium"),
        ));
    };
    let Some(signatures) = &doc.signatures else {
        return Err(err(
            EX_SIGNATURE,
            format!("media manifest {MEDIUM_FILE} claims signed but declares no signature arms — refusing an unverifiable medium"),
        ));
    };
    if !doc.signed {
        return Err(err(
            EX_SIGNATURE,
            format!(
                "media manifest {} is UNSIGNED — a medium manifest must carry the classical and PQC signature arms",
                root.join(MEDIUM_FILE).display()
            ),
        ));
    }
    for arm in ["classical", "pqc"] {
        let present = signatures
            .arms
            .iter()
            .any(|a| a.arm == arm && a.covers == MEDIUM_FILE);
        if !present {
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "media manifest declares no {arm} signature arm over {MEDIUM_FILE} — a medium must be signed with both arms (classical + PQC)"
                ),
            ));
        }
    }
    let keyring = compliance::load_keyring(home)?;
    for arm in &signatures.arms {
        tebako_verify::bundle::validate_rel_path("medium signature path", &arm.path, EX_USAGE)?;
        if arm.covers != MEDIUM_FILE {
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "medium signature arm '{}' covers '{}' — a medium arm must cover {MEDIUM_FILE}",
                    arm.path, arm.covers
                ),
            ));
        }
        let expected_keyid = if arm.arm == "classical" {
            Some(signer.keyid.as_str())
        } else if arm.arm == "pqc" {
            signer.pqc_keyid.as_deref()
        } else {
            return Err(err(
                EX_USAGE,
                format!(
                    "medium signature arm '{}' declares unknown arm '{}' (expected classical or pqc)",
                    arm.path, arm.arm
                ),
            ));
        };
        match expected_keyid {
            Some(keyid) if arm.keyid.eq_ignore_ascii_case(keyid) => {}
            Some(keyid) => {
                return Err(err(
                    EX_SIGNATURE,
                    format!(
                        "medium signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                        arm.path, arm.keyid, arm.arm
                    ),
                ))
            }
            None => {
                let message = format!(
                    "medium signature arm '{}' is a {} arm but the manifest records no such signer",
                    arm.path, arm.arm
                );
                return Err(err(EX_SIGNATURE, message));
            }
        }
        if !root.join(&arm.path).is_file() {
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "media manifest declares signature arm '{}' but the file is missing",
                    arm.path
                ),
            ));
        }
        compliance::verify_arm_file(&keyring, root, &arm.covers, &arm.path)?;
    }
    Ok((signer.keyid.clone(), signer.pqc_keyid.clone()))
}

/// `tebako bundle verify <medium|MEDIUM.yaml>` — verify the media
/// manifest's signature arms, every media file and the medium's
/// completeness offline, refuse an expired manifest (84) and a rollback
/// or replay of an accepted revision (85) by name, and record the
/// accepted revision in `$TEBAKO_HOME/medium-state.yaml` only after full
/// verification.
pub fn verify_medium(target: &Path, home: &Path) -> Result<MediumVerifyOutcome, TebakoError> {
    let (root, manifest_path) = resolve_medium_target(target)?;
    let manifest_bytes = std::fs::read(&manifest_path).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read {}: {e}", manifest_path.display()),
        )
    })?;
    let doc: MediumDoc = serde_norway::from_str(&String::from_utf8_lossy(&manifest_bytes))
        .map_err(|e| {
            err(
                EX_USAGE,
                format!("media manifest {}: {e}", manifest_path.display()),
            )
        })?;
    if doc.medium_manifest_schema != MEDIUM_SCHEMA_VERSION {
        return Err(err(
            EX_USAGE,
            format!(
                "media manifest {} carries medium_manifest_schema {} — this tebako reads {MEDIUM_SCHEMA_VERSION}",
                manifest_path.display(),
                doc.medium_manifest_schema
            ),
        ));
    }
    if doc.files.is_empty() {
        return Err(err(
            EX_USAGE,
            format!(
                "media manifest {} lists no media files — a medium carries at least one artifact",
                manifest_path.display()
            ),
        ));
    }
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for entry in &doc.files {
        tebako_verify::bundle::validate_rel_path("medium file path", &entry.path, EX_USAGE)?;
        if entry.path == MEDIUM_FILE || entry.path.starts_with("signatures/") {
            return Err(err(
                EX_USAGE,
                format!(
                    "media manifest lists '{}' as a media file — the manifest and its arms never list themselves",
                    entry.path
                ),
            ));
        }
        if !seen.insert(entry.path.as_str()) {
            return Err(err(
                EX_USAGE,
                format!("media manifest lists '{}' twice", entry.path),
            ));
        }
        if entry.role.is_empty() {
            return Err(err(
                EX_USAGE,
                format!("media manifest entry '{}' carries no role", entry.path),
            ));
        }
    }
    for artifact in &doc.artifacts {
        if !seen.contains(artifact.path.as_str()) {
            return Err(err(
                EX_USAGE,
                format!(
                    "media manifest artifact '{}' is not one of its listed media files",
                    artifact.path
                ),
            ));
        }
    }

    // -- the signature arms (both, verified against the trusted keyring)
    let (keyid, pqc_keyid) = verify_medium_signatures(&root, &doc, home)?;

    // -- every listed media file, and nothing else on the medium
    for entry in &doc.files {
        let path = root.join(&entry.path);
        let bytes = std::fs::read(&path).map_err(|_| {
            err(
                EX_INTEGRITY,
                format!(
                    "media file '{}' listed in {MEDIUM_FILE} is missing from the medium ({})",
                    entry.path,
                    path.display()
                ),
            )
        })?;
        let sha256 = sha256_hex(&bytes);
        if !sha256.eq_ignore_ascii_case(&entry.sha256) {
            return Err(err(
                EX_INTEGRITY,
                format!(
                    "media file '{}' hashes to {sha256} but the media manifest pins {} — the medium was changed in transit",
                    entry.path, entry.sha256
                ),
            ));
        }
        if bytes.len() as u64 != entry.size {
            return Err(err(
                EX_INTEGRITY,
                format!(
                    "media file '{}' is {} byte(s) but the media manifest pins {}",
                    entry.path,
                    bytes.len(),
                    entry.size
                ),
            ));
        }
    }
    let mut allowed: BTreeSet<String> = doc.files.iter().map(|f| f.path.clone()).collect();
    allowed.insert(MEDIUM_FILE.to_string());
    if let Some(signatures) = &doc.signatures {
        for arm in &signatures.arms {
            allowed.insert(arm.path.clone());
        }
    }
    for file in walk_medium(&root)? {
        if !allowed.contains(&file) {
            return Err(err(
                EX_INTEGRITY,
                format!(
                    "unexpected file '{file}' on the medium is not listed in the media manifest — a medium carries exactly its listed files"
                ),
            ));
        }
    }
    let signatures_dir = root.join("signatures");
    if signatures_dir.is_dir() {
        let listed: BTreeSet<&str> = doc
            .signatures
            .as_ref()
            .map(|s| s.arms.iter().map(|a| a.path.as_str()).collect())
            .unwrap_or_default();
        let mut children: Vec<_> = std::fs::read_dir(&signatures_dir)
            .map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot list {}: {e}", signatures_dir.display()),
                )
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot list {}: {e}", signatures_dir.display()),
                )
            })?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let name = child.file_name().to_string_lossy().into_owned();
            let rel = format!("signatures/{name}");
            if !listed.contains(rel.as_str()) {
                return Err(err(
                    EX_INTEGRITY,
                    format!(
                        "unexpected file '{rel}' in the medium's signatures/ is not a declared arm"
                    ),
                ));
            }
        }
    }

    // -- freshness: an expired manifest is a named refusal (84)
    let expires_unix = parse_time("medium manifest expires", &doc.expires)?;
    let now = now_unix();
    if now > expires_unix {
        return Err(err(
            EX_ADVISORY,
            format!(
                "media manifest {} is EXPIRED: it expired at {} (generated {}, revision {}) — refresh the medium with `tebako bundle medium`",
                manifest_path.display(),
                doc.expires,
                doc.generated_at,
                doc.revision
            ),
        ));
    }

    // -- anti-rollback: an older revision, or a replay of the accepted
    //    one under a different manifest digest, is a named refusal (85)
    let manifest_digest = sha256_hex(&manifest_bytes);
    let previous = read_medium_state(home)?;
    if let Some(state) = &previous {
        if doc.revision < state.revision {
            return Err(err(
                EX_ROLLBACK,
                format!(
                    "medium rollback refused: manifest {} carries revision {} but this host already accepted revision {} (manifest sha256:{}, accepted at {}) — a medium revision only moves forward",
                    manifest_path.display(),
                    doc.revision,
                    state.revision,
                    state.manifest_digest,
                    crate::audit_event::rfc3339_utc(state.accepted_at)
                ),
            ));
        }
        if doc.revision == state.revision
            && !manifest_digest.eq_ignore_ascii_case(&state.manifest_digest)
        {
            return Err(err(
                EX_ROLLBACK,
                format!(
                    "medium replay refused: revision {} was already accepted with manifest sha256:{} but {} digests to sha256:{manifest_digest} — a revision names exactly one manifest",
                    doc.revision, state.manifest_digest, manifest_path.display()
                ),
            ));
        }
    }

    // -- accepted: record the revision only now, after every check
    let advance = previous
        .as_ref()
        .map(|state| {
            state.revision != doc.revision
                || !state.manifest_digest.eq_ignore_ascii_case(&manifest_digest)
        })
        .unwrap_or(true);
    if advance {
        let state = MediumState {
            schema_version: 1,
            revision: doc.revision,
            manifest_digest: manifest_digest.clone(),
            expires: doc.expires.clone(),
            files: doc.files.len() as u64,
            accepted_at: now,
            source: Some(root.display().to_string()),
        };
        std::fs::create_dir_all(home)
            .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", home.display())))?;
        write_medium_state(home, &state)?;
        crate::bundle::journal(
            home,
            &format!(
                "event=medium-accepted revision={} files={} expires={} manifest=sha256:{} source={}",
                doc.revision,
                doc.files.len(),
                doc.expires,
                manifest_digest,
                root.display()
            ),
        );
    }
    Ok(MediumVerifyOutcome {
        root,
        revision: doc.revision,
        expires: doc.expires,
        generated_at: doc.generated_at,
        manifest_digest,
        files: doc
            .files
            .iter()
            .map(|f| (f.path.clone(), f.sha256.clone(), f.size))
            .collect(),
        artifacts: doc
            .artifacts
            .iter()
            .map(|a| {
                (
                    a.path.clone(),
                    a.role.clone(),
                    a.payload.clone(),
                    a.version.clone(),
                )
            })
            .collect(),
        keyid,
        pqc_keyid,
        previous_revision: previous.map(|state| state.revision),
        recorded: advance,
    })
}

/// The `medium_schema: 1` document `--json` prints.
pub fn verify_document(outcome: &MediumVerifyOutcome) -> tebako_json::Value {
    use crate::compliance::{jnum, obj, s};
    let files: Vec<tebako_json::Value> = outcome
        .files
        .iter()
        .map(|(path, sha256, size)| {
            obj(vec![
                ("path", s(path)),
                ("sha256", s(sha256)),
                ("size", jnum(*size)),
            ])
        })
        .collect();
    let artifacts: Vec<tebako_json::Value> = outcome
        .artifacts
        .iter()
        .map(|(path, role, payload, version)| {
            obj(vec![
                ("path", s(path)),
                ("role", s(role)),
                (
                    "payload",
                    payload
                        .as_deref()
                        .map(s)
                        .unwrap_or(tebako_json::Value::Null),
                ),
                (
                    "version",
                    version
                        .as_deref()
                        .map(s)
                        .unwrap_or(tebako_json::Value::Null),
                ),
            ])
        })
        .collect();
    obj(vec![
        (DOCUMENT_KEY, jnum(DOCUMENT_VERSION)),
        ("tool", s("tebako")),
        ("version", s(env!("CARGO_PKG_VERSION"))),
        ("root", s(&outcome.root.display().to_string())),
        ("revision", jnum(outcome.revision)),
        ("expires", s(&outcome.expires)),
        ("generated_at", s(&outcome.generated_at)),
        ("manifest_sha256", s(&outcome.manifest_digest)),
        (
            "previous_revision",
            outcome
                .previous_revision
                .map(jnum)
                .unwrap_or(tebako_json::Value::Null),
        ),
        ("recorded", tebako_json::Value::Bool(outcome.recorded)),
        ("files", tebako_json::Value::Array(files)),
        ("artifacts", tebako_json::Value::Array(artifacts)),
        ("signer", s(&outcome.keyid)),
        (
            "pqc_keyid",
            outcome
                .pqc_keyid
                .as_deref()
                .map(s)
                .unwrap_or(tebako_json::Value::Null),
        ),
        ("digest_banner", s(&outcome.digest_banner())),
    ])
}

/// The one-line human summary.
pub fn summary(outcome: &MediumVerifyOutcome) -> String {
    format!(
        "medium OK — revision {}, expires {}, {} media file(s) verified, signer {}",
        outcome.revision,
        outcome.expires,
        outcome.files.len(),
        outcome.keyid
    )
}

/// Per-artifact human lines (role, identity, digest).
pub fn artifact_lines(outcome: &MediumVerifyOutcome) -> Vec<String> {
    outcome
        .artifacts
        .iter()
        .map(|(path, role, payload, version)| match (payload, version) {
            (Some(payload), Some(version)) => format!("{role} {path}: {payload} {version}"),
            _ => format!("{role} {path}"),
        })
        .collect()
}

/// The map of every listed file's digest — the testable half of the
/// manifest pin.
pub fn file_digests(outcome: &MediumVerifyOutcome) -> BTreeMap<String, String> {
    outcome
        .files
        .iter()
        .map(|(path, sha256, _)| (path.clone(), sha256.clone()))
        .collect()
}
