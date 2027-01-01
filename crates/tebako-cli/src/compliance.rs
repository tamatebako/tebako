//! `tebako compliance bundle` and `tebako compliance verify` (spec 45):
//! one self-contained, offline-verifiable CRA/VEX evidence bundle.
//!
//! `compliance bundle` composes the evidence tebako already owns — the
//! CycloneDX 1.6 SBOM (`crate::sbom`, one document per subject artifact),
//! the CycloneDX 1.6 CBOM (`tebako_sbom::cbom`, `cbom.cdx.json`),
//! the in-toto/SLSA provenance statement (`crate::provenance`, copied and
//! verified when supplied, synthesized otherwise), the advisory ledger
//! snapshot (`tebako-advisory`), a mechanically derived OpenVEX document,
//! the optional reproducibility verdict, per-subject `.sha256` sidecars
//! and the detached signature arms (`tebako-pkg::sign`) — into one
//! directory described by `compliance.json`. When no signing key is
//! supplied the bundle is emitted UNSIGNED, loudly, and `compliance.json`
//! records `signed: false`; it never pretends to be signed.
//!
//! `compliance verify <bundle-dir-or-archive>` is strictly offline: it
//! checks every manifest digest, the signature arms against the trusted
//! keyring, the provenance attestation, and the internal consistency
//! between the SBOM components, the advisory snapshot and the VEX
//! statements. Any tamper or inconsistency is a named error with a
//! non-zero exit code; success prints a clear `OK` summary.
//!
//! ```text
//! tebako compliance bundle (--payload <image.tfs | name[@version]> | --runtime-image <tfs> |
//!                           --runtime-exe <exe> --crates <capture.json> --version <ver> |
//!                           --release-assets <dir>)
//!                          [--closure <path>] [--ecosystem <e>] [--triplet <t>]
//!                          [--tag <tag>] [--release <ref>]
//!                          [--advisories <ledger.yaml>] [--provenance <statement.json>]
//!                          [--reproducibility <verdict.json>]
//!                          [--key <keyid> | --key-file <path>]
//!                          [--pqc-key <keyid> | --pqc-key-file <path>]
//!                          --out <dir> [--archive tar.gz]
//! tebako compliance verify <bundle-dir-or-archive>
//! ```

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tebako_advisory::Ledger;
use tebako_json::Value;

use crate::bundle::ArchiveFormat;
use crate::error::TebakoError;
pub(crate) use tebako_verify::compliance::{
    csaf_document_for_inventory, derive_vex_statements, get_array, is_sha256_hex,
    parse_sbom_doc_inventory, safe_basename, safe_rel_path, vex_document, write_bytes, write_json,
    Inventory, CSAF_NAMESPACE, CSAF_PUBLISHER, CSAF_TITLE,
};
use tebako_verify::compliance::{parse_sbom_doc, read_text, SbomSubject};

/// Shared with `crate::completion` (spec 48 §3): the provenance
/// statement validator owned by `tebako-verify::compliance`.
pub(crate) use tebako_verify::compliance::validate_provenance;

/// The compliance verify report (the ONE implementation, owned by
/// `tebako-verify` and shared with the standalone verifier).
pub use tebako_verify::compliance::{render_vex_attachment, verify as verify_shared, VerifyReport};

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

pub(crate) fn s(value: &str) -> Value {
    tebako_verify::compliance::s(value)
}

pub(crate) fn jnum(n: u64) -> Value {
    tebako_verify::compliance::jnum(n)
}

pub(crate) fn obj(pairs: Vec<(&str, Value)>) -> Value {
    tebako_verify::compliance::obj(pairs)
}

/// The CLI's `compliance verify`: the store keyring (`$TEBAKO_HOME`) and
/// the librnp engine over the shared verification rules.
pub fn verify(target: &Path, home: &Path) -> Result<VerifyReport, TebakoError> {
    let keyring = crate::rnp_verify::StoreKeyring(home);
    verify_shared(target, &keyring, &crate::rnp_verify::RnpVerifier).map_err(TebakoError::from)
}

pub use tebako_verify::compliance::SCHEMA_VERSION;
/// The spec 45 verify-finding exit class: a digest mismatch, a missing or
/// unexpected bundle file, or an SBOM/VEX/provenance consistency failure.
pub const EX_TEBAKO_COMPLIANCE: i32 = 83;
/// The signature-failure class (the publish lane's own code).
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_IO: i32 = 74;

const USAGE: &str = "usage: tebako compliance bundle (--payload <image.tfs | name[@version]> | --runtime-image <tfs> | --runtime-exe <exe> --crates <crate-inventory.json> --version <ver> | --release-assets <dir>) [--closure <path>] [--ecosystem <e>] [--triplet <t>] [--tag <tag>] [--release <ref>] [--advisories <ledger.yaml>] [--provenance <statement.json>] [--reproducibility <verdict.json>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] --out <dir> [--archive tar.gz]\n       tebako compliance verify <bundle-dir-or-archive>";

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------
// The bundle request
// ---------------------------------------------------------------------

/// The inputs of one `tebako compliance bundle` run.
#[derive(Debug, Clone, Default)]
pub struct BundleRequest {
    /// `--payload <image.tfs | name[@version]>` (the payload lane).
    pub payload: Option<String>,
    /// `--closure <feedstock closure>` (payload lane SBOM inventory).
    pub closure: Option<PathBuf>,
    /// `--ecosystem gem|pypi|npm|cargo|generic` (payload lane SBOM).
    pub ecosystem: Option<String>,
    /// `--triplet <triplet>` (SBOM platform evidence).
    pub triplet: Option<String>,
    /// `--runtime-image <env-image.tfs>` (runtime env image lane).
    pub runtime_image: Option<PathBuf>,
    /// `--runtime-exe <exe>` (runtime interpreter exe lane).
    pub runtime_exe: Option<PathBuf>,
    /// `--crates <crate-inventory.json>` (required with `--runtime-exe`).
    pub crates: Option<PathBuf>,
    /// `--name <name>` (the exe subject's name).
    pub exe_name: Option<String>,
    /// `--version <ver>` (the exe subject's version — required there).
    pub exe_version: Option<String>,
    /// `--engine <engine>` (the exe's runtime engine evidence).
    pub exe_engine: Option<String>,
    /// `--engine-version <ver>` (the engine's version evidence).
    pub exe_engine_version: Option<String>,
    /// `--sbom-payload-only` (spec 15 §8c, tebako#1475): keep the
    /// payload-only SBOM for a payload image that carries an embedded
    /// composite. The composite is the default: the bundle carries the
    /// artifact-bound sidecar (subject = the payload image's file sha256,
    /// the digest the bundle's subject cross-check reads).
    pub sbom_payload_only: bool,
    /// `--release-assets <dir>`: the release-asset lane (spec 45 §2.3) —
    /// a directory holding a release's published `*.cdx.json` SBOM
    /// documents and the `<asset>.sha256` sidecars they describe. One
    /// subject per SBOM, role `release-asset`.
    pub release_assets: Option<PathBuf>,
    /// `--tag <vX.Y.Z>`: the release tag context (recorded; defaults the
    /// synthesized provenance's `release` when `--release` is absent).
    pub tag: Option<String>,
    /// `--release <ref>`: the provenance release reference.
    pub release: Option<String>,
    /// `--advisories <ledger.yaml>`: the advisory ledger snapshot.
    pub advisories: Option<PathBuf>,
    /// `--provenance <statement.json>`: a supplied in-toto/SLSA
    /// statement (validated and copied); synthesized when absent.
    pub provenance: Option<PathBuf>,
    /// `--reproducibility <verdict.json>`: the optional verdict record.
    pub reproducibility: Option<PathBuf>,
    /// `--key <keyid>`: the signing key under `$TEBAKO_HOME/keys`.
    pub keyid: Option<String>,
    /// `--key-file <path>`: an armored/binary secret key export.
    pub key_file: Option<PathBuf>,
    /// `--pqc-key <keyid>`: the PQC arm's key under `$TEBAKO_HOME/keys`.
    pub pqc_keyid: Option<String>,
    /// `--pqc-key-file <path>`: the PQC arm's secret key export.
    pub pqc_key_file: Option<PathBuf>,
    /// `--out <dir>`: the bundle directory (created; must not exist).
    pub out: PathBuf,
    /// `--archive tar.gz`: pack the bundle beside itself.
    pub archive: Option<ArchiveFormat>,
}

impl BundleRequest {
    fn signing_requested(&self) -> bool {
        self.keyid.is_some() || self.key_file.is_some()
    }

    fn pqc_requested(&self) -> bool {
        self.pqc_keyid.is_some() || self.pqc_key_file.is_some()
    }
}

/// One subject artifact covered by the bundle.
#[derive(Debug, Clone)]
pub struct SubjectSummary {
    pub role: String,
    pub name: String,
    pub version: String,
    pub purl: String,
    pub sha256: String,
    pub file: String,
    pub sbom: String,
    pub sidecar: String,
}

/// What a bundle run produced.
#[derive(Debug, Clone)]
pub struct BundleOutcome {
    pub dir: PathBuf,
    pub archive: Option<PathBuf>,
    pub signed: bool,
    pub keyid: Option<String>,
    pub pqc_keyid: Option<String>,
    pub subjects: Vec<SubjectSummary>,
    pub evidence_files: usize,
    pub vex_statements: usize,
}

// ---------------------------------------------------------------------
// Validation + subject planning
// ---------------------------------------------------------------------

fn validate_request(req: &BundleRequest) -> Result<(), TebakoError> {
    let has_payload = req.payload.is_some();
    let has_runtime_image = req.runtime_image.is_some();
    let has_runtime_exe = req.runtime_exe.is_some();
    let has_release_assets = req.release_assets.is_some();
    if !has_payload && !has_runtime_image && !has_runtime_exe && !has_release_assets {
        return Err(err(
            EX_USAGE,
            format!(
                "a compliance bundle needs at least one subject artifact: --payload <image.tfs | name[@version]>, --runtime-image <tfs>, --runtime-exe <exe>, or --release-assets <dir>\n{USAGE}"
            ),
        ));
    }
    if req.out.as_os_str().is_empty() {
        return Err(err(EX_USAGE, format!("--out <dir> is required\n{USAGE}")));
    }
    if has_release_assets && (has_payload || has_runtime_image || has_runtime_exe) {
        return Err(err(
            EX_USAGE,
            format!(
                "--release-assets is the release-set lane and is exclusive with --payload/--runtime-image/--runtime-exe (one bundle describes one subject set)\n{USAGE}"
            ),
        ));
    }
    if has_release_assets {
        let mut flags: Vec<&str> = Vec::new();
        if req.closure.is_some() {
            flags.push("--closure");
        }
        if req.ecosystem.is_some() {
            flags.push("--ecosystem");
        }
        if req.triplet.is_some() {
            flags.push("--triplet");
        }
        if !flags.is_empty() {
            return Err(err(
                EX_USAGE,
                format!(
                    "{} do(es) not apply to --release-assets (the release's SBOM documents already carry the platform evidence)\n{USAGE}",
                    flags.join(", ")
                ),
            ));
        }
    }
    if (req.closure.is_some() || req.ecosystem.is_some()) && !has_payload {
        return Err(err(
            EX_USAGE,
            format!("--closure/--ecosystem belong to the --payload lane\n{USAGE}"),
        ));
    }
    let exe_flags = req.crates.is_some()
        || req.exe_name.is_some()
        || req.exe_version.is_some()
        || req.exe_engine.is_some()
        || req.exe_engine_version.is_some();
    if exe_flags && !has_runtime_exe {
        return Err(err(
            EX_USAGE,
            format!("--crates/--name/--version/--engine/--engine-version belong to --runtime-exe\n{USAGE}"),
        ));
    }
    if has_runtime_exe {
        let mut missing = Vec::new();
        if req.crates.is_none() {
            missing.push("--crates <crate-inventory.json>");
        }
        if req.exe_version.is_none() {
            missing.push("--version <ver>");
        }
        if !missing.is_empty() {
            return Err(err(
                EX_USAGE,
                format!(
                    "--runtime-exe requires {} (the exe's bytes carry no recoverable version; the crate set is the build-time capture)\n{USAGE}",
                    missing.join(" and ")
                ),
            ));
        }
    }
    if req.pqc_requested() && !req.signing_requested() {
        return Err(err(
            EX_USAGE,
            format!("--pqc-key/--pqc-key-file require --key/--key-file — the PQC arm rides a signed bundle\n{USAGE}"),
        ));
    }
    if matches!(req.archive, Some(ArchiveFormat::Zip)) {
        return Err(err(
            EX_USAGE,
            format!("compliance bundle --archive supports tar.gz only (zip is not implemented)\n{USAGE}"),
        ));
    }
    Ok(())
}

struct PlannedSubject {
    role: &'static str,
    file_name: String,
    sha256: String,
    sbom_rel: String,
    sidecar_rel: String,
}

/// The release-asset lane (spec 45 §2.3): one subject per published
/// `*.cdx.json` SBOM document, its identity taken from the document's
/// `metadata.component` and anchored to the release's own
/// `<asset>.sha256` sidecar. The SBOM is the release's build-time
/// evidence, copied verbatim; the lane never re-generates it.
fn plan_release_subjects(
    req: &BundleRequest,
    staging: &Path,
) -> Result<Vec<PlannedSubject>, TebakoError> {
    let dir = req.release_assets.clone().unwrap_or_default();
    if !dir.is_dir() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--release-assets names the directory of the release's published *.cdx.json SBOM documents and the <asset>.sha256 sidecars they describe; '{}' is not a directory",
                dir.display()
            ),
        ));
    }
    let entries = std::fs::read_dir(&dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    let mut sboms: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.ends_with(".cdx.json") && path.is_file() {
            sboms.push((name, path));
        }
    }
    sboms.sort_by(|a, b| a.0.cmp(&b.0));
    if sboms.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--release-assets {} carries no *.cdx.json SBOM documents — nothing to describe",
                dir.display()
            ),
        ));
    }
    let mut planned: Vec<PlannedSubject> = Vec::new();
    let mut file_names: BTreeSet<String> = BTreeSet::new();
    for (sbom_file, sbom_path) in sboms {
        let text = read_text(&sbom_path)?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{sbom_file}: {e}")))?;
        let (subject, _) = parse_sbom_doc(&doc, EX_TEBAKO_MANIFEST, &sbom_file)?;
        let file_name = subject.name.clone();
        if !safe_basename(&file_name) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{sbom_file}: metadata.component.name '{file_name}' is not a bare asset file name"
                ),
            ));
        }
        if !file_names.insert(file_name.clone()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{sbom_file}: two release SBOMs describe the asset file name '{file_name}'"
                ),
            ));
        }
        let sidecar_path = dir.join(format!("{file_name}.sha256"));
        let sidecar_text = std::fs::read_to_string(&sidecar_path).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{sbom_file} describes the released asset '{file_name}' but its sidecar {} cannot be read ({e}) — the release-asset lane needs the release's <asset>.sha256 beside the SBOM",
                    sidecar_path.display()
                ),
            )
        })?;
        let mut tokens = sidecar_text.split_whitespace();
        let want = tokens.next().unwrap_or("");
        if !is_sha256_hex(want) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} is not a coreutils sha256 sidecar ('<sha256>  {file_name}')",
                    sidecar_path.display()
                ),
            ));
        }
        if let Some(named) = tokens.next() {
            if named != file_name {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "{} names artifact '{named}' but {sbom_file} describes '{file_name}'",
                        sidecar_path.display()
                    ),
                ));
            }
        }
        if !want.eq_ignore_ascii_case(&subject.sha256) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{sbom_file} records asset '{file_name}' sha256 {} but its release sidecar {} declares {want} — the SBOM and the sidecar disagree",
                    subject.sha256,
                    sidecar_path.display()
                ),
            ));
        }
        let sbom_rel = if planned.is_empty() {
            "sbom.cdx.json".to_string()
        } else {
            format!("sbom.{file_name}.cdx.json")
        };
        write_bytes(&staging.join(&sbom_rel), text.as_bytes())?;
        let sidecar_rel = format!("signatures/{file_name}.sha256");
        write_bytes(
            &staging.join(&sidecar_rel),
            format!("{}  {file_name}\n", subject.sha256).as_bytes(),
        )?;
        planned.push(PlannedSubject {
            role: "release-asset",
            file_name,
            sha256: subject.sha256,
            sbom_rel,
            sidecar_rel,
        });
    }
    Ok(planned)
}

fn plan_subjects(
    req: &BundleRequest,
    home: &Path,
    staging: &Path,
) -> Result<Vec<PlannedSubject>, TebakoError> {
    if req.release_assets.is_some() {
        return plan_release_subjects(req, staging);
    }
    let roles: Vec<&'static str> = [
        req.payload.is_some().then_some("payload"),
        req.runtime_image.is_some().then_some("runtime-image"),
        req.runtime_exe.is_some().then_some("runtime-exe"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let primary = roles[0];
    let mut planned = Vec::new();
    let mut file_names = BTreeSet::new();
    for role in roles {
        let (input, file) = match role {
            "payload" => {
                let target = req.payload.clone().unwrap_or_default();
                let candidate = PathBuf::from(&target);
                let path = if candidate.is_file() {
                    candidate
                } else {
                    crate::sbom::resolve_store(home, &target)?.path
                };
                (target, path)
            }
            "runtime-image" => {
                let path = req.runtime_image.clone().unwrap_or_default();
                if !path.is_file() {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "--runtime-image names the runtime env image (a .tfs file); '{}' is not a file",
                            path.display()
                        ),
                    ));
                }
                let input = path.to_string_lossy().into_owned();
                (input, path)
            }
            "runtime-exe" => {
                let path = req.runtime_exe.clone().unwrap_or_default();
                if !path.is_file() {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "--runtime-exe names the runtime interpreter exe; '{}' is not a file",
                            path.display()
                        ),
                    ));
                }
                let input = path.to_string_lossy().into_owned();
                (input, path)
            }
            other => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!("unknown subject role '{other}'"),
                ))
            }
        };
        let file_name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| {
                err(
                    EX_USAGE,
                    format!("cannot derive a file name from {}", file.display()),
                )
            })?;
        if !file_names.insert(file_name.clone()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "two subject artifacts share the file name '{file_name}' — the signatures/ sidecars would collide"
                ),
            ));
        }
        let sha256 = crate::resolve::sha256_file_hex(&file).ok_or_else(|| {
            err(
                EX_TEBAKO_IO,
                format!("cannot hash the subject artifact {}", file.display()),
            )
        })?;
        let sbom_rel = if role == primary {
            "sbom.cdx.json".to_string()
        } else {
            format!("sbom.{role}.cdx.json")
        };
        let sidecar_rel = format!("signatures/{file_name}.sha256");
        // spec 15 §8c (tebako#1475): a payload image that carries an
        // embedded composite contributes its artifact-bound sidecar (the
        // same composed components, subject = the payload image's file
        // sha256 — the digest the bundle's subject cross-check reads),
        // unless --sbom-payload-only keeps the payload-only document.
        // A verifier refusal here is surfaced by name with its reason,
        // never a silent fallback.
        if role == "payload" && !req.sbom_payload_only {
            if let Some(embedded) = crate::sbom::read_embedded_sbom(Path::new(&input))? {
                let text = crate::sbom::sidecar_from_embedded(&embedded, &sha256)?;
                write_bytes(&staging.join(&sbom_rel), text.as_bytes())?;
                let doc = tebako_json::parse(&text)
                    .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{sbom_rel}: {e}")))?;
                let (sbom_subject, _) = parse_sbom_doc(&doc, EX_TEBAKO_MANIFEST, &sbom_rel)?;
                if sbom_subject.sha256 != sha256 {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "{sbom_rel}: the composite sidecar subject's sha256 ({}) does not match the artifact {} ({sha256})",
                            sbom_subject.sha256,
                            file.display()
                        ),
                    ));
                }
                let _ = sbom_subject;
                write_bytes(
                    &staging.join(&sidecar_rel),
                    format!("{sha256}  {file_name}\n").as_bytes(),
                )?;
                planned.push(PlannedSubject {
                    role,
                    file_name,
                    sha256,
                    sbom_rel,
                    sidecar_rel,
                });
                continue;
            }
        }
        // Run the one SBOM owner for this subject, writing straight into
        // the bundle directory.
        let sbom_opts = crate::sbom::SbomOptions {
            target: input.clone(),
            closure: (role == "payload").then(|| req.closure.clone()).flatten(),
            ecosystem: (role == "payload").then(|| req.ecosystem.clone()).flatten(),
            triplet: req.triplet.clone(),
            out: Some(staging.join(&sbom_rel)),
            random_serial: false,
            runtime: role == "runtime-image",
            runtime_exe: role == "runtime-exe",
            crates: (role == "runtime-exe")
                .then(|| req.crates.clone())
                .flatten(),
            name: (role == "runtime-exe")
                .then(|| req.exe_name.clone())
                .flatten(),
            version: (role == "runtime-exe")
                .then(|| req.exe_version.clone())
                .flatten(),
            engine: (role == "runtime-exe")
                .then(|| req.exe_engine.clone())
                .flatten(),
            engine_version: (role == "runtime-exe")
                .then(|| req.exe_engine_version.clone())
                .flatten(),
            crypto: false,
            pqc_profile: None,
            format: crate::sbom::SbomFormat::CycloneDx,
            prefer_embedded: false,
        };
        crate::sbom::sbom(&sbom_opts, home)?;
        let text = read_text(&staging.join(&sbom_rel))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{sbom_rel}: {e}")))?;
        let (sbom_subject, _) = parse_sbom_doc(&doc, EX_TEBAKO_MANIFEST, &sbom_rel)?;
        if sbom_subject.sha256 != sha256 {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{sbom_rel}: the SBOM subject's sha256 ({}) does not match the artifact {} ({sha256})",
                    sbom_subject.sha256,
                    file.display()
                ),
            ));
        }
        write_bytes(
            &staging.join(&sidecar_rel),
            format!("{sha256}  {file_name}\n").as_bytes(),
        )?;
        planned.push(PlannedSubject {
            role,
            file_name,
            sha256,
            sbom_rel,
            sidecar_rel,
        });
    }
    Ok(planned)
}

// ---------------------------------------------------------------------
// Signing helpers (tebako-pkg::sign, the one signing lane)
// ---------------------------------------------------------------------

/// The signing-key flags every signed evidence artifact shares (the
/// compliance bundle, the delta bundle, the advisory bundle): one lane,
/// `tebako-pkg::sign`.
#[derive(Debug, Clone, Default)]
pub struct SigningKeys {
    pub keyid: Option<String>,
    pub key_file: Option<PathBuf>,
    pub pqc_keyid: Option<String>,
    pub pqc_key_file: Option<PathBuf>,
}

impl SigningKeys {
    pub fn classical_requested(&self) -> bool {
        self.keyid.is_some() || self.key_file.is_some()
    }

    pub fn pqc_requested(&self) -> bool {
        self.pqc_keyid.is_some() || self.pqc_key_file.is_some()
    }
}

fn keyring(home: &Path) -> Result<Vec<u8>, TebakoError> {
    tebako_signer::verification_keyring(home).map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("cannot load the trusted keyring: {e}"),
        )
    })
}

/// Verify one detached signature arm over `covers` against the trusted
/// keyring (`$TEBAKO_HOME/keyring/trusted.pgp` + pins + embedded roots).
pub(crate) fn verify_arm_file(
    keyring: &[u8],
    root: &Path,
    covers: &str,
    arm_path: &str,
) -> Result<(), TebakoError> {
    let target = std::fs::read(root.join(covers)).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("cannot read '{covers}' for signature verification: {e}"),
        )
    })?;
    let signature = std::fs::read(root.join(arm_path)).map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("cannot read signature '{arm_path}': {e}"),
        )
    })?;
    match tebako_signer::verify_detached_full(keyring, &target, &signature) {
        Ok(tebako_signer::VerifyOutcome::Trusted(_)) => Ok(()),
        Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!(
                "signature '{arm_path}' over '{covers}' is signed by an untrusted key (keyid {keyid}) — import the signer's public key into $TEBAKO_HOME's trusted keyring (tebako keys import)"
            ),
        )),
        Ok(tebako_signer::VerifyOutcome::Invalid(_)) => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!(
                "signature '{arm_path}' over '{covers}' is invalid (forged or the covered bytes changed)"
            ),
        )),
        Err(e) => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!("signature '{arm_path}' over '{covers}' cannot be checked: {e}"),
        )),
    }
}

pub(crate) fn load_keyring(home: &Path) -> Result<Vec<u8>, TebakoError> {
    keyring(home)
}

/// Sign `paths` through the one signing lane (`tebako-pkg::sign`,
/// `--no-sums` — the evidence artifacts carry no monolith sum file).
pub(crate) fn sign_paths_with(
    home: &Path,
    keys: &SigningKeys,
    paths: &[PathBuf],
) -> Result<tebako_pkg::sign::SignOutcome, TebakoError> {
    tebako_pkg::sign::sign_files(
        home,
        &tebako_pkg::sign::SignSpec {
            keyid: keys.keyid.as_deref(),
            key_file: keys.key_file.as_deref(),
            pqc_keyid: keys.pqc_keyid.as_deref(),
            pqc_key_file: keys.pqc_key_file.as_deref(),
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: paths,
            pqc_profile: None,
            require_pqc_only: false,
        },
    )
    .map_err(|e| err(EX_TEBAKO_SIGNATURE, e))
}

fn sign_paths(
    home: &Path,
    req: &BundleRequest,
    paths: &[PathBuf],
) -> Result<tebako_pkg::sign::SignOutcome, TebakoError> {
    let keys = SigningKeys {
        keyid: req.keyid.clone(),
        key_file: req.key_file.clone(),
        pqc_keyid: req.pqc_keyid.clone(),
        pqc_key_file: req.pqc_key_file.clone(),
    };
    sign_paths_with(home, &keys, paths)
}

pub(crate) fn signature_path_for(covered: &str, pqc: bool) -> String {
    let suffix = if pqc { ".pqc.asc" } else { ".asc" };
    if covered.starts_with("signatures/") {
        format!("{covered}{suffix}")
    } else {
        format!("signatures/{covered}{suffix}")
    }
}

/// Move the sidecars `sign_files` wrote beside an evidence file into
/// `signatures/<relative path>.asc` (the bundle's signature layout).
pub(crate) fn move_signature_pair(staging: &Path, rel: &str, pqc: bool) -> Result<(), TebakoError> {
    let suffixes: &[&str] = if pqc {
        &[".asc", ".pqc.asc"]
    } else {
        &[".asc"]
    };
    for suffix in suffixes {
        let src = staging.join(format!("{rel}{suffix}"));
        let dst = staging.join(signature_path_for(rel, *suffix == ".pqc.asc"));
        if src == dst {
            continue;
        }
        if !src.is_file() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "signing did not emit the expected signature file {}",
                    src.display()
                ),
            ));
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
        std::fs::rename(&src, &dst).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot move {} to {}: {e}", src.display(), dst.display()),
            )
        })?;
    }
    Ok(())
}

// ---------------------------------------------------------------------
// README (the offline verification instructions)
// ---------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_readme(
    req: &BundleRequest,
    subjects: &[SubjectSummary],
    advisories_source: &str,
    advisory_entries: usize,
    provenance_source: &str,
    reproducibility_included: bool,
    signed: bool,
) -> String {
    let mut out = String::new();
    out.push_str("Tebako compliance bundle\n");
    out.push_str(&format!("compliance_bundle_schema: {SCHEMA_VERSION}\n"));
    out.push_str(&format!(
        "generator: tebako {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    if let Some(tag) = &req.tag {
        out.push_str(&format!("tag: {tag}\n"));
    }
    if let Some(release) = &req.release {
        out.push_str(&format!("release: {release}\n"));
    }
    out.push('\n');
    if signed {
        out.push_str("SIGNED: yes — detached classical .asc and (when the key carries the\n");
        out.push_str("composite arm or --pqc-key/--pqc-key-file was given) .pqc.asc arms are\n");
        out.push_str("under signatures/. Verification needs the signer's public key in the\n");
        out.push_str(
            "verifier's $TEBAKO_HOME trusted keyring (tebako keys import <public-key>).\n",
        );
        out.push_str("The signer keyids and every arm are recorded in compliance.json.\n");
    } else {
        out.push_str("SIGNED: NO — THIS BUNDLE IS UNSIGNED.\n");
        out.push_str("No signing key was supplied at bundle time (--key/--key-file).\n");
        out.push_str("compliance.json records \"signed\": false and no signature arms exist.\n");
        out.push_str("This is an evidence bundle, not a signed release artifact.\n");
    }
    out.push('\n');
    out.push_str("Subjects:\n");
    for subject in subjects {
        out.push_str(&format!(
            "  {} {} {} ({}, sha256 {})\n    sbom: {}\n    sidecar: {}\n",
            subject.role,
            subject.name,
            subject.version,
            subject.file,
            subject.sha256,
            subject.sbom,
            subject.sidecar
        ));
    }
    out.push('\n');
    out.push_str(&format!(
        "Advisory snapshot: {advisory_entries} entr{} (source: {advisories_source})\n",
        if advisory_entries == 1 { "y" } else { "ies" }
    ));
    out.push_str(&format!(
        "Provenance statement: source {provenance_source}\n"
    ));
    out.push_str(
        "Advisory exports: vex.json (OpenVEX 0.2.0) and csaf.json (CSAF 2.0 VEX profile)\n",
    );
    out.push_str("Cryptography bill of materials: cbom.cdx.json (CycloneDX 1.6 CBOM)\n");
    if reproducibility_included {
        out.push_str("Reproducibility verdict: included (reproducibility.json)\n");
    } else {
        out.push_str(
            "Reproducibility verdict: not included (no --reproducibility verdict supplied)\n",
        );
    }
    out.push('\n');
    out.push_str("Offline verification (no network access is used):\n");
    out.push_str("  tebako compliance verify <this-directory>\n");
    out.push_str("  tebako compliance verify <bundle>.tar.gz   # when packed\n");
    out.push_str("From inside this directory:\n");
    out.push_str("  tebako compliance verify .\n");
    out
}

// ---------------------------------------------------------------------
// Bundle assembly
// ---------------------------------------------------------------------

struct StageMeta {
    signed: bool,
    keyid: Option<String>,
    pqc_keyid: Option<String>,
    subjects: Vec<SubjectSummary>,
    evidence_files: usize,
    vex_statements: usize,
}

fn evidence_entry(
    root: &Path,
    rel: &str,
    role: &str,
    source: Option<&str>,
) -> Result<Value, TebakoError> {
    let bytes = std::fs::read(root.join(rel)).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read {}: {e}", root.join(rel).display()),
        )
    })?;
    let sha = tebako_resolve::sha256_hex(&bytes);
    let mut members = vec![
        ("path", s(rel)),
        ("role", s(role)),
        ("sha256", s(&sha)),
        ("size", jnum(bytes.len() as u64)),
    ];
    if let Some(source) = source {
        members.push(("source", s(source)));
    }
    Ok(obj(members))
}

fn stage_bundle(
    req: &BundleRequest,
    home: &Path,
    staging: &Path,
) -> Result<StageMeta, TebakoError> {
    let generated_at = crate::reproducible_stamp();
    let planned = plan_subjects(req, home, staging)?;

    // -- parse the emitted SBOMs for subject identity and components
    let mut sbom_subjects: Vec<SbomSubject> = Vec::new();
    let mut inventory = Inventory::default();
    for plan in &planned {
        let text = read_text(&staging.join(&plan.sbom_rel))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{}: {e}", plan.sbom_rel)))?;
        let (subject, components) = parse_sbom_doc(&doc, EX_TEBAKO_MANIFEST, &plan.sbom_rel)?;
        inventory
            .add(&subject.name, &subject.version, &subject.purl)
            .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
        for component in &components {
            inventory
                .add(&component.name, &component.version, &component.purl)
                .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
        }
        sbom_subjects.push(subject);
    }

    let subjects: Vec<SubjectSummary> = planned
        .iter()
        .zip(&sbom_subjects)
        .map(|(plan, subject)| SubjectSummary {
            role: plan.role.to_string(),
            name: subject.name.clone(),
            version: subject.version.clone(),
            purl: subject.purl.clone(),
            sha256: plan.sha256.clone(),
            file: plan.file_name.clone(),
            sbom: plan.sbom_rel.clone(),
            sidecar: plan.sidecar_rel.clone(),
        })
        .collect();

    // -- the CBOM (spec 15 §8b): the cryptography bill of materials of
    //    the primary subject, always emitted beside the SBOMs. The
    //    profile recorded is the hybrid default — the bundle's own
    //    signing lanes are the spec 09 §5b arms.
    let primary = &planned[0];
    let cbom = tebako_sbom::cbom::Cbom::for_subject(
        &subjects[0].name,
        &subjects[0].version,
        &subjects[0].purl,
        Some(&primary.sha256),
        tpkg::pqc_profile::HYBRID_PROFILE,
        tebako_sbom::SerialMode::ContentDerived,
        None,
    );
    let cbom_text = cbom
        .emit()
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("cbom.cdx.json: {e}")))?;
    write_bytes(&staging.join("cbom.cdx.json"), cbom_text.as_bytes())?;

    // -- the advisory ledger snapshot
    let (ledger, advisories_source) = match &req.advisories {
        Some(path) => {
            let text = read_text(path)?;
            let ledger = Ledger::from_yaml(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("advisory ledger {}: {e}", path.display()),
                )
            })?;
            write_bytes(
                &staging.join("advisories/advisory-ledger.yaml"),
                text.as_bytes(),
            )?;
            (ledger, "supplied")
        }
        None => {
            let ledger = Ledger::empty();
            let yaml = ledger.to_yaml().map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("cannot render the empty advisory ledger: {e}"),
                )
            })?;
            write_bytes(
                &staging.join("advisories/advisory-ledger.yaml"),
                yaml.as_bytes(),
            )?;
            (ledger, "empty")
        }
    };

    // -- the provenance statement
    let (provenance_text, provenance_source) = match &req.provenance {
        Some(path) => {
            let text = read_text(path)?;
            let doc = tebako_json::parse(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("provenance {}: {e}", path.display()),
                )
            })?;
            let digests =
                validate_provenance(&doc, EX_TEBAKO_MANIFEST, "supplied provenance statement")?;
            for subject in &subjects {
                if !digests.contains(&subject.sha256) {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "the supplied provenance statement does not cover subject '{}' (sha256 {})",
                            subject.file, subject.sha256
                        ),
                    ));
                }
            }
            (text, "supplied")
        }
        None => {
            let primary = &subjects[0];
            let release = req
                .release
                .clone()
                .or_else(|| req.tag.clone())
                .unwrap_or_else(|| "local".to_string());
            let input = crate::provenance::ProvenanceInput {
                name: primary.name.clone(),
                version: primary.version.clone(),
                release,
                source: None,
                recipe: None,
                registry: None,
                subjects: subjects
                    .iter()
                    .map(|subject| (subject.file.clone(), subject.sha256.clone()))
                    .collect(),
                timestamp: Some(generated_at.clone()),
            };
            (crate::provenance::render(&input)?, "synthesized")
        }
    };
    write_bytes(
        &staging.join("provenance.intoto.json"),
        provenance_text.as_bytes(),
    )?;

    // -- the optional reproducibility verdict
    let mut reproducibility_value = obj(vec![
        ("included", Value::Bool(false)),
        (
            "note",
            s("no reproducibility verdict supplied at bundle time (--reproducibility)"),
        ),
    ]);
    if let Some(path) = &req.reproducibility {
        let bytes = std::fs::read(path)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("reproducibility verdict {} is not UTF-8", path.display()),
            )
        })?;
        tebako_json::parse(text).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("reproducibility verdict {}: {e}", path.display()),
            )
        })?;
        let sha = tebako_resolve::sha256_hex(&bytes);
        write_bytes(&staging.join("reproducibility.json"), &bytes)?;
        reproducibility_value = obj(vec![
            ("included", Value::Bool(true)),
            ("path", s("reproducibility.json")),
            ("sha256", s(&sha)),
        ]);
    }

    // -- the mechanically derived VEX
    let statements = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_MANIFEST)?;
    let vex = vex_document(statements.clone(), &generated_at);
    write_json(&staging.join("vex.json"), &vex)?;

    // -- the CSAF 2.0 advisory export (spec 53 §4): the same ledger +
    //    inventory as a CSAF 2.0 VEX profile document beside the OpenVEX
    //    twin — one advisory derivation, two standard serializations
    let csaf = csaf_document_for_inventory(
        &ledger,
        &inventory,
        &generated_at,
        CSAF_TITLE,
        CSAF_PUBLISHER,
        CSAF_NAMESPACE,
    )?;
    write_json(&staging.join("csaf.json"), &csaf)?;
    let mut status_counts = BTreeMap::new();
    for statement in &statements {
        if let Some(status) = statement.find("status").and_then(Value::as_string) {
            *status_counts.entry(status).or_insert(0u64) += 1;
        }
    }
    let count_of = |name: &str| -> u64 { *status_counts.get(name).unwrap_or(&0) };

    let signed_requested = req.signing_requested();
    let readme = render_readme(
        req,
        &subjects,
        advisories_source,
        ledger.entries.len(),
        provenance_source,
        req.reproducibility.is_some(),
        signed_requested,
    );
    write_bytes(&staging.join("README.txt"), readme.as_bytes())?;

    // -- the evidence table (every non-manifest, non-signature file)
    let mut evidence_paths: Vec<(String, &str, Option<&str>)> = vec![
        ("README.txt".to_string(), "readme", None),
        (
            "provenance.intoto.json".to_string(),
            "provenance",
            Some(provenance_source),
        ),
        (
            "advisories/advisory-ledger.yaml".to_string(),
            "advisories",
            Some(advisories_source),
        ),
        ("vex.json".to_string(), "vex", None),
        ("csaf.json".to_string(), "csaf", None),
        ("cbom.cdx.json".to_string(), "cbom", None),
    ];
    for plan in &planned {
        evidence_paths.push((plan.sbom_rel.clone(), "sbom", None));
    }
    if req.reproducibility.is_some() {
        evidence_paths.push((
            "reproducibility.json".to_string(),
            "reproducibility",
            Some("supplied"),
        ));
    }
    evidence_paths.sort_by(|a, b| a.0.cmp(&b.0));
    let evidence_values: Vec<Value> = evidence_paths
        .iter()
        .map(|(rel, role, source)| evidence_entry(staging, rel, role, *source))
        .collect::<Result<_, _>>()?;

    // -- signing: the evidence files + the subject sidecars first
    struct ArmEntry {
        path: String,
        arm: &'static str,
        keyid: String,
        covers: String,
    }
    let mut arms: Vec<ArmEntry> = Vec::new();
    let mut signer_keyid: Option<String> = None;
    let mut signer_pqc_keyid: Option<String> = None;
    if signed_requested {
        let mut artifacts: Vec<PathBuf> = evidence_paths
            .iter()
            .map(|(rel, _, _)| staging.join(rel))
            .collect();
        artifacts.extend(planned.iter().map(|plan| staging.join(&plan.sidecar_rel)));
        let outcome = sign_paths(home, req, &artifacts)?;
        if req.pqc_requested() && outcome.pqc_keyid.is_none() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "a PQC signing key was supplied but this build cannot serve the PQC arm ({}) — refusing to emit a classical-only bundle",
                    tebako_signer::pqc::compiled_out_reason()
                ),
            ));
        }
        let pqc_used = outcome.pqc_keyid.is_some();
        for (rel, _, _) in &evidence_paths {
            move_signature_pair(staging, rel, pqc_used)?;
        }
        let mut covered: Vec<String> = evidence_paths
            .iter()
            .map(|(rel, _, _)| rel.clone())
            .collect();
        covered.push("compliance.json".to_string());
        covered.extend(planned.iter().map(|plan| plan.sidecar_rel.clone()));
        covered.sort();
        for target in &covered {
            arms.push(ArmEntry {
                path: signature_path_for(target, false),
                arm: "classical",
                keyid: outcome.keyid.clone(),
                covers: target.clone(),
            });
            if let Some(pqc_keyid) = &outcome.pqc_keyid {
                arms.push(ArmEntry {
                    path: signature_path_for(target, true),
                    arm: "pqc",
                    keyid: pqc_keyid.clone(),
                    covers: target.clone(),
                });
            }
        }
        signer_keyid = Some(outcome.keyid.clone());
        signer_pqc_keyid = outcome.pqc_keyid.clone();
    }

    // -- compliance.json
    let subject_values: Vec<Value> = planned
        .iter()
        .zip(&sbom_subjects)
        .zip(&subjects)
        .map(|((plan, sbom_subject), summary)| {
            obj(vec![
                ("role", s(&summary.role)),
                ("name", s(&summary.name)),
                ("version", s(&summary.version)),
                ("purl", s(&summary.purl)),
                ("sha256", s(&summary.sha256)),
                (
                    "kind",
                    sbom_subject.kind.as_deref().map(s).unwrap_or(Value::Null),
                ),
                (
                    "triplet",
                    sbom_subject
                        .triplet
                        .as_deref()
                        .map(s)
                        .unwrap_or(Value::Null),
                ),
                ("file", s(&plan.file_name)),
                ("sbom", s(&plan.sbom_rel)),
                ("sidecar", s(&plan.sidecar_rel)),
            ])
        })
        .collect();
    let sidecar_values: Vec<Value> = subjects
        .iter()
        .map(|subject| {
            obj(vec![
                ("path", s(&subject.sidecar)),
                ("artifact", s(&subject.file)),
                ("sha256", s(&subject.sha256)),
            ])
        })
        .collect();
    let arm_values: Vec<Value> = arms
        .iter()
        .map(|arm| {
            obj(vec![
                ("path", s(&arm.path)),
                ("arm", s(arm.arm)),
                ("keyid", s(&arm.keyid)),
                ("covers", s(&arm.covers)),
            ])
        })
        .collect();
    let signer_value = match (&signer_keyid, &signer_pqc_keyid) {
        (Some(keyid), pqc) => obj(vec![
            ("keyid", s(keyid)),
            ("pqc_keyid", pqc.as_deref().map(s).unwrap_or(Value::Null)),
        ]),
        _ => Value::Null,
    };
    let mut manifest_members: Vec<(&str, Value)> = vec![
        ("compliance_bundle_schema", jnum(SCHEMA_VERSION)),
        ("generated_at", s(&generated_at)),
        (
            "generator",
            obj(vec![
                ("name", s("tebako")),
                ("version", s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        ("tag", req.tag.as_deref().map(s).unwrap_or(Value::Null)),
        (
            "release",
            req.release.as_deref().map(s).unwrap_or(Value::Null),
        ),
        ("signed", Value::Bool(signed_requested)),
        ("signer", signer_value),
    ];
    if !signed_requested {
        manifest_members.push((
            "unsigned_note",
            s("UNSIGNED — no signing key supplied (--key/--key-file); no signature arms were emitted"),
        ));
    }
    manifest_members.push(("subjects", Value::Array(subject_values)));
    manifest_members.push(("evidence", Value::Array(evidence_values)));
    manifest_members.push(("provenance_source", s(provenance_source)));
    manifest_members.push(("reproducibility", reproducibility_value));
    manifest_members.push((
        "vex_summary",
        obj(vec![
            ("statements", jnum(statements.len() as u64)),
            ("affected", jnum(count_of("affected"))),
            ("not_affected", jnum(count_of("not_affected"))),
            ("under_investigation", jnum(count_of("under_investigation"))),
        ]),
    ));
    manifest_members.push((
        "signatures",
        obj(vec![
            ("arms", Value::Array(arm_values)),
            ("sidecars", Value::Array(sidecar_values)),
        ]),
    ));
    write_json(&staging.join("compliance.json"), &obj(manifest_members))?;

    // -- sign the manifest itself (the arms list already names the paths)
    if signed_requested {
        let outcome = sign_paths(home, req, &[staging.join("compliance.json")])?;
        if Some(&outcome.keyid) != signer_keyid.as_ref() || outcome.pqc_keyid != signer_pqc_keyid {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                "the manifest signature used a different key than the evidence signatures",
            ));
        }
        move_signature_pair(staging, "compliance.json", outcome.pqc_keyid.is_some())?;
    }

    Ok(StageMeta {
        signed: signed_requested,
        keyid: signer_keyid,
        pqc_keyid: signer_pqc_keyid,
        subjects,
        evidence_files: evidence_paths.len(),
        vex_statements: statements.len(),
    })
}

/// `tebako compliance bundle` — build the bundle directory (and optional
/// deterministic tar.gz archive).
pub fn bundle(req: &BundleRequest, home: &Path) -> Result<BundleOutcome, TebakoError> {
    validate_request(req)?;
    let output = &req.out;
    if output.exists() {
        return Err(err(
            EX_USAGE,
            format!(
                "compliance bundle output {} already exists — choose an empty path (a bundle never overwrites)",
                output.display()
            ),
        ));
    }
    let parent = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&parent).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", parent.display()),
        )
    })?;
    let staging = parent.join(format!(
        ".compliance-bundle-staging-{}-{}",
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", staging.display()),
        )
    })?;
    let result = stage_bundle(req, home, &staging);
    match result {
        Ok(meta) => {
            if let Err(e) = std::fs::rename(&staging, output) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(err(
                    EX_TEBAKO_IO,
                    format!(
                        "cannot move the staged compliance bundle into {}: {e}",
                        output.display()
                    ),
                ));
            }
            let archive = match req.archive {
                Some(ArchiveFormat::TarGz) => Some(pack_deterministic(output)?),
                _ => None,
            };
            Ok(BundleOutcome {
                dir: output.clone(),
                archive,
                signed: meta.signed,
                keyid: meta.keyid,
                pqc_keyid: meta.pqc_keyid,
                subjects: meta.subjects,
                evidence_files: meta.evidence_files,
                vex_statements: meta.vex_statements,
            })
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------
// Deterministic tar.gz packing
// ---------------------------------------------------------------------

fn source_date_epoch() -> u64 {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn collect_pack_entries(
    dir: &Path,
    base: &str,
    out: &mut Vec<(String, PathBuf, bool)>,
) -> Result<(), TebakoError> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{base}/{name}");
        let file_type = entry
            .file_type()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot stat {}: {e}", path.display())))?;
        if file_type.is_dir() {
            out.push((rel.clone(), path.clone(), true));
            collect_pack_entries(&path, &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, path, false));
        } else {
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "cannot pack {}: only regular files and directories are allowed",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Pack the bundle directory next to itself (`<out>.tar.gz`) with fixed
/// metadata: sorted entries, mtime = SOURCE_DATE_EPOCH (0 when unset),
/// uid/gid 0, fixed modes, gzip mtime 0 — two packs of unchanged bytes
/// are byte-identical.
fn pack_deterministic(dir: &Path) -> Result<PathBuf, TebakoError> {
    let archive = PathBuf::from(format!("{}.tar.gz", dir.display()));
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "compliance-bundle".to_string());
    pack_deterministic_at(dir, &base, &archive)?;
    Ok(archive)
}

/// The shared deterministic packer: pack `dir` under the tar root
/// `base` into the archive at `archive` (the compliance bundle's own
/// `--archive tar.gz` and the CRA pack's embedded compliance bundle).
pub(crate) fn pack_deterministic_at(
    dir: &Path,
    base: &str,
    archive: &Path,
) -> Result<(), TebakoError> {
    let file = std::fs::File::create(archive).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", archive.display()),
        )
    })?;
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    let mut entries: Vec<(String, PathBuf, bool)> =
        vec![(base.to_string(), dir.to_path_buf(), true)];
    collect_pack_entries(dir, base, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let epoch = source_date_epoch();
    for (name, path, is_dir) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(epoch);
        header.set_uid(0);
        header.set_gid(0);
        if is_dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            let dir_name = format!("{name}/");
            builder
                .append_data(&mut header, &dir_name, std::io::empty())
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot pack {dir_name}: {e}")))?;
        } else {
            let bytes = std::fs::read(&path)
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, &name, bytes.as_slice())
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot pack {name}: {e}")))?;
        }
    }
    let enc = builder.into_inner().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", archive.display()),
        )
    })?;
    enc.finish().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", archive.display()),
        )
    })?;
    Ok(())
}

// ---------------------------------------------------------------------
// The CLI surface
// ---------------------------------------------------------------------

fn value_of<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, TebakoError> {
    let value = args
        .get(*i + 1)
        .map(String::as_str)
        .ok_or_else(|| err(EX_USAGE, format!("{flag} needs a value\n{USAGE}")))?;
    *i += 2;
    Ok(value)
}

fn parse_bundle_args(args: &[String]) -> Result<BundleRequest, TebakoError> {
    let mut req = BundleRequest::default();
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--payload" => req.payload = Some(value_of(args, &mut i, flag)?.to_string()),
            "--closure" => req.closure = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--ecosystem" => req.ecosystem = Some(value_of(args, &mut i, flag)?.to_string()),
            "--triplet" => req.triplet = Some(value_of(args, &mut i, flag)?.to_string()),
            "--runtime-image" => {
                req.runtime_image = Some(PathBuf::from(value_of(args, &mut i, flag)?))
            }
            "--runtime-exe" => req.runtime_exe = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--release-assets" => {
                req.release_assets = Some(PathBuf::from(value_of(args, &mut i, flag)?))
            }
            "--sbom-payload-only" => {
                req.sbom_payload_only = true;
                i += 1;
            }
            "--crates" => req.crates = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--name" => req.exe_name = Some(value_of(args, &mut i, flag)?.to_string()),
            "--version" => req.exe_version = Some(value_of(args, &mut i, flag)?.to_string()),
            "--engine" => req.exe_engine = Some(value_of(args, &mut i, flag)?.to_string()),
            "--engine-version" => {
                req.exe_engine_version = Some(value_of(args, &mut i, flag)?.to_string())
            }
            "--tag" => req.tag = Some(value_of(args, &mut i, flag)?.to_string()),
            "--release" => req.release = Some(value_of(args, &mut i, flag)?.to_string()),
            "--advisories" => req.advisories = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--provenance" => req.provenance = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--reproducibility" => {
                req.reproducibility = Some(PathBuf::from(value_of(args, &mut i, flag)?))
            }
            "--key" => req.keyid = Some(value_of(args, &mut i, flag)?.to_string()),
            "--key-file" => req.key_file = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--pqc-key" => req.pqc_keyid = Some(value_of(args, &mut i, flag)?.to_string()),
            "--pqc-key-file" => {
                req.pqc_key_file = Some(PathBuf::from(value_of(args, &mut i, flag)?))
            }
            "--out" => out = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--archive" => {
                let value = value_of(args, &mut i, flag)?;
                req.archive = Some(ArchiveFormat::parse(value)?);
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown compliance bundle option '{other}'\n{USAGE}"),
                ))
            }
            other => {
                return Err(err(
                    EX_USAGE,
                    format!(
                    "unexpected argument '{other}' — compliance bundle takes options only\n{USAGE}"
                ),
                ))
            }
        }
    }
    req.out = out.ok_or_else(|| err(EX_USAGE, format!("--out <dir> is required\n{USAGE}")))?;
    Ok(req)
}

fn run_bundle(args: &[String]) -> Result<(), TebakoError> {
    let req = parse_bundle_args(args)?;
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot resolve $TEBAKO_HOME: {}", e.message),
        )
    })?;
    let outcome = bundle(&req, &home)?;
    println!(
        "compliance bundle: {} ({})",
        outcome.dir.display(),
        if outcome.signed { "signed" } else { "UNSIGNED" }
    );
    for subject in &outcome.subjects {
        println!(
            "  subject {} {} {} sha256:{}",
            subject.role, subject.name, subject.version, subject.sha256
        );
    }
    println!(
        "  {} evidence file(s), {} VEX statement(s)",
        outcome.evidence_files, outcome.vex_statements
    );
    if outcome.signed {
        println!(
            "  signed: yes — classical keyid {}{}",
            outcome.keyid.as_deref().unwrap_or("-"),
            outcome
                .pqc_keyid
                .as_deref()
                .map(|pqc| format!(", pqc keyid {pqc}"))
                .unwrap_or_default()
        );
    } else {
        println!(
            "compliance bundle: WARNING: UNSIGNED — no signing key supplied (--key/--key-file); compliance.json records \"signed\": false"
        );
        eprintln!(
            "tebako: WARNING: compliance bundle {} is UNSIGNED (no --key/--key-file supplied)",
            outcome.dir.display()
        );
    }
    if let Some(archive) = &outcome.archive {
        println!("  archive {}", archive.display());
    }
    Ok(())
}

fn run_verify(args: &[String]) -> Result<(), TebakoError> {
    let mut target: Option<PathBuf> = None;
    for arg in args {
        if arg.starts_with('-') {
            return Err(err(
                EX_USAGE,
                format!("unknown compliance verify option '{arg}'\n{USAGE}"),
            ));
        }
        if target.is_some() {
            return Err(err(
                EX_USAGE,
                format!("compliance verify takes exactly one bundle path\n{USAGE}"),
            ));
        }
        target = Some(PathBuf::from(arg));
    }
    let Some(target) = target else {
        return Err(err(EX_USAGE, USAGE));
    };
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot resolve $TEBAKO_HOME: {}", e.message),
        )
    })?;
    let report = verify(&target, &home)?;
    if let Some(cra) = &report.cra_pack {
        println!(
            "compliance verify: OK — CRA technical-documentation pack {}",
            target.display()
        );
        println!(
            "  {} Annex VII section(s), {} Annex I requirement(s) ({} satisfied / {} attested / {} not applicable)",
            cra.sections, cra.requirements, cra.satisfied, cra.attested, cra.not_applicable
        );
        println!(
            "  CE readiness: {} item(s), {} open (manufacturer-side)",
            cra.ce_items, cra.ce_open
        );
        println!(
            "  Article 14: {} incident(s); embedded compliance bundle: {} subject(s), {} SBOM component(s), {} bundle arm(s) verified ({})",
            cra.incidents,
            cra.bundle_subjects,
            cra.bundle_components,
            cra.bundle_signatures_verified,
            if cra.bundle_signed { "signed" } else { "UNSIGNED" }
        );
        println!(
            "  signed: yes — {} pack signature arm(s) verified against the trusted keyring",
            report.signatures_verified
        );
        return Ok(());
    }
    println!("compliance verify: OK — {}", target.display());
    println!(
        "  {} evidence file(s), {} subject(s), {} SBOM component(s), {} VEX statement(s) ({} affected / {} not_affected / {} under_investigation)",
        report.evidence_files,
        report.subjects,
        report.components,
        report.vex_statements,
        report.affected,
        report.not_affected,
        report.under_investigation
    );
    if report.signed {
        println!(
            "  signed: yes — {} signature arm(s) verified against the trusted keyring",
            report.signatures_verified
        );
    } else {
        println!("  signed: no — bundle is UNSIGNED (no signature arms)");
    }
    println!(
        "  provenance: {}; advisories: {} entr{}; sidecars: {}",
        report.provenance_source,
        report.advisories,
        if report.advisories == 1 { "y" } else { "ies" },
        report.sidecars
    );
    Ok(())
}

/// `tebako compliance <bundle|verify> ...` — the argv surface.
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let Some(subcommand) = args.first() else {
        return Err(err(EX_USAGE, USAGE));
    };
    match subcommand.as_str() {
        "bundle" => run_bundle(&args[1..]),
        "verify" => run_verify(&args[1..]),
        "cra" => crate::cra::run(&args[1..]),
        other => Err(err(
            EX_USAGE,
            format!(
                "unknown compliance subcommand '{other}' (expected bundle, cra or verify)\n{USAGE}"
            ),
        )),
    }
}
