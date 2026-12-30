//! `tebako compliance bundle` and `tebako compliance verify` (spec 45):
//! one self-contained, offline-verifiable CRA/VEX evidence bundle.
//!
//! `compliance bundle` composes the evidence tebako already owns — the
//! CycloneDX 1.6 SBOM (`crate::sbom`, one document per subject artifact),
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

use tebako_advisory::{AdvisoryEntry, AdvisoryStatus, Ledger};
use tebako_json::Value;

use crate::bundle::ArchiveFormat;
use crate::error::TebakoError;

pub const SCHEMA_VERSION: u64 = 1;
/// The spec 45 verify-finding exit class: a digest mismatch, a missing or
/// unexpected bundle file, or an SBOM/VEX/provenance consistency failure.
pub const EX_TEBAKO_COMPLIANCE: i32 = 83;
/// The signature-failure class (the publish lane's own code).
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_IO: i32 = 74;

const USAGE: &str = "usage: tebako compliance bundle (--payload <image.tfs | name[@version]> | --runtime-image <tfs> | --runtime-exe <exe> --crates <crate-inventory.json> --version <ver> | --release-assets <dir>) [--closure <path>] [--ecosystem <e>] [--triplet <t>] [--tag <tag>] [--release <ref>] [--advisories <ledger.yaml>] [--provenance <statement.json>] [--reproducibility <verdict.json>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] --out <dir> [--archive tar.gz]\n       tebako compliance verify <bundle-dir-or-archive>";

const OPENVEX_CONTEXT: &str = "https://openvex.dev/ns/v0.2.0";

const JUSTIFICATIONS: [&str; 5] = [
    "component_not_present",
    "vulnerable_code_not_present",
    "vulnerable_code_not_in_execute_path",
    "vulnerable_code_cannot_be_controlled_by_adversary",
    "inline_mitigations_already_exist",
];

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

// ---------------------------------------------------------------------
// JSON helpers (tebako-json, the house document owner)
// ---------------------------------------------------------------------

fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

fn jnum(n: u64) -> Value {
    Value::Number(n.to_string())
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn get_string(v: &Value, key: &str, code: i32, ctx: &str) -> Result<String, TebakoError> {
    v.find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(code, format!("{ctx}: missing string field '{key}'")))
}

fn get_array<'a>(
    v: &'a Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<&'a Vec<Value>, TebakoError> {
    match v.find(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(err(code, format!("{ctx}: missing array field '{key}'"))),
    }
}

fn get_bool(v: &Value, key: &str, code: i32, ctx: &str) -> Result<bool, TebakoError> {
    match v.find(key) {
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(err(code, format!("{ctx}: missing boolean field '{key}'"))),
    }
}

fn get_u64(v: &Value, key: &str, code: i32, ctx: &str) -> Result<u64, TebakoError> {
    v.find(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| err(code, format!("{ctx}: missing integer field '{key}'")))
}

fn write_json(path: &Path, value: &Value) -> Result<(), TebakoError> {
    let mut text = tebako_json::to_string(value);
    text.push('\n');
    write_bytes(path, text.as_bytes())
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", parent.display()),
            )
        })?;
    }
    std::fs::write(path, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", path.display()),
        )
    })
}

fn read_text(path: &Path) -> Result<String, TebakoError> {
    std::fs::read_to_string(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_rel_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn safe_basename(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
}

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
// SBOM parsing + the component inventory
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SbomSubject {
    name: String,
    version: String,
    purl: String,
    sha256: String,
    kind: Option<String>,
    triplet: Option<String>,
}

#[derive(Debug, Clone)]
struct SbomComponent {
    name: String,
    version: String,
    purl: String,
}

/// Parse an emitted CycloneDX 1.6 document: its metadata subject and the
/// full component list. The inventory is the VEX derivation's ground
/// truth — a VEX statement may only name a component that appears here.
fn parse_sbom_doc(
    doc: &Value,
    code: i32,
    ctx: &str,
) -> Result<(SbomSubject, Vec<SbomComponent>), TebakoError> {
    parse_sbom_doc_impl(doc, code, ctx, false)
}

fn parse_sbom_doc_impl(
    doc: &Value,
    code: i32,
    ctx: &str,
    allow_empty_components: bool,
) -> Result<(SbomSubject, Vec<SbomComponent>), TebakoError> {
    let bom_format = get_string(doc, "bomFormat", code, ctx)?;
    if bom_format != "CycloneDX" {
        return Err(err(
            code,
            format!("{ctx}: bomFormat is '{bom_format}', expected 'CycloneDX'"),
        ));
    }
    let spec_version = get_string(doc, "specVersion", code, ctx)?;
    if spec_version != "1.6" {
        return Err(err(
            code,
            format!("{ctx}: specVersion is '{spec_version}', expected '1.6'"),
        ));
    }
    let metadata = doc
        .find("metadata")
        .ok_or_else(|| err(code, format!("{ctx}: missing metadata object")))?;
    let subject_component = metadata
        .find("component")
        .ok_or_else(|| err(code, format!("{ctx}: missing metadata.component")))?;
    let name = get_string(subject_component, "name", code, ctx)?;
    let version = get_string(subject_component, "version", code, ctx)?;
    let purl = get_string(subject_component, "purl", code, ctx)?;
    let hashes = get_array(subject_component, "hashes", code, ctx)?;
    let sha256 = hashes
        .iter()
        .find(|h| h.find("alg").and_then(Value::as_string).as_deref() == Some("SHA-256"))
        .and_then(|h| h.find("content").and_then(Value::as_string))
        .ok_or_else(|| {
            err(
                code,
                format!("{ctx}: metadata.component carries no SHA-256 hash"),
            )
        })?;
    let mut kind = None;
    let mut triplet = None;
    if let Some(Value::Array(properties)) = subject_component.find("properties") {
        for property in properties {
            let Some(prop_name) = property.find("name").and_then(Value::as_string) else {
                continue;
            };
            let Some(prop_value) = property.find("value").and_then(Value::as_string) else {
                continue;
            };
            match prop_name.as_str() {
                "tebako:payload:kind" => kind = Some(prop_value),
                "tebako:triplet" => triplet = Some(prop_value),
                _ => {}
            }
        }
    }
    let components = get_array(doc, "components", code, ctx)?;
    if components.is_empty() && !allow_empty_components {
        return Err(err(code, format!("{ctx}: components[] is empty")));
    }
    let mut parsed = Vec::with_capacity(components.len());
    for component in components {
        let cname = get_string(component, "name", code, ctx)?;
        let cversion = get_string(component, "version", code, ctx)?;
        let cpurl = get_string(component, "purl", code, ctx)?;
        parsed.push(SbomComponent {
            name: cname,
            version: cversion,
            purl: cpurl,
        });
    }
    Ok((
        SbomSubject {
            name,
            version,
            purl,
            sha256,
            kind,
            triplet,
        },
        parsed,
    ))
}

#[derive(Debug, Default)]
struct Inventory {
    purls: BTreeSet<String>,
    by_name_version: BTreeMap<(String, String), String>,
    versions_by_name: BTreeMap<String, BTreeSet<String>>,
    component_count: usize,
}

impl Inventory {
    fn add(&mut self, name: &str, version: &str, purl: &str) -> Result<(), String> {
        if let Some(existing) = self
            .by_name_version
            .get(&(name.to_string(), version.to_string()))
        {
            if existing != purl {
                return Err(format!(
                    "the SBOMs describe '{name}@{version}' by two different purls ('{existing}' and '{purl}') — ambiguous VEX product identity"
                ));
            }
        } else {
            self.by_name_version
                .insert((name.to_string(), version.to_string()), purl.to_string());
        }
        self.versions_by_name
            .entry(name.to_string())
            .or_default()
            .insert(version.to_string());
        if self.purls.insert(purl.to_string()) {
            self.component_count += 1;
        }
        Ok(())
    }

    fn resolve(&self, entry: &AdvisoryEntry) -> Result<String, String> {
        if let Some(purl) = self
            .by_name_version
            .get(&(entry.component.clone(), entry.pin.clone()))
        {
            return Ok(purl.clone());
        }
        match self.versions_by_name.get(&entry.component) {
            Some(versions) => Err(format!(
                "advisory entry '{}' pins component '{}' at '{}' but the SBOM carries version(s): {}",
                entry.id,
                entry.component,
                entry.pin,
                versions.iter().cloned().collect::<Vec<_>>().join(", ")
            )),
            None => Err(format!(
                "advisory entry '{}' names component '{}' which is not present in the SBOM",
                entry.id, entry.component
            )),
        }
    }
}

// ---------------------------------------------------------------------
// VEX derivation (spec 45 §5) — mechanical, never free-text-only
// ---------------------------------------------------------------------

fn vulnerability_url(id: &str) -> Option<String> {
    if id.starts_with("CVE-") {
        Some(format!("https://nvd.nist.gov/vuln/detail/{id}"))
    } else if id.starts_with("GHSA-") {
        Some(format!("https://github.com/advisories/{id}"))
    } else if id.starts_with("OSV-") {
        Some(format!("https://osv.dev/vulnerability/{id}"))
    } else {
        None
    }
}

fn vulnerability_json(entry: &AdvisoryEntry) -> Value {
    let mut members = vec![("name", s(&entry.id))];
    if let Some(url) = vulnerability_url(&entry.id) {
        members.push(("@id", s(&url)));
    }
    if !entry.aliases.is_empty() {
        members.push((
            "aliases",
            Value::Array(entry.aliases.iter().map(|a| s(a)).collect()),
        ));
    }
    if let Some(summary) = &entry.summary {
        members.push(("description", s(summary)));
    }
    obj(members)
}

/// Map the advisory's structured evidence text to the OpenVEX
/// justification vocabulary. The rule is a fixed keyword precedence
/// (documented in spec 45 §5.2), so the same evidence always derives the
/// same justification.
fn derive_justification(evidence: &str) -> &'static str {
    let text = evidence.to_ascii_lowercase();
    let has_any = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if has_any(&[
        "not linked",
        "not present",
        "absent",
        "not shipped",
        "not included",
        "outside every affected",
    ]) {
        "component_not_present"
    } else if has_any(&[
        "unreachable",
        "not reachable",
        "not in execute",
        "not called",
        "not invoked",
        "not used",
        "execute path",
    ]) {
        "vulnerable_code_not_in_execute_path"
    } else if has_any(&["mitigat", "disabled", "patched", "not enabled"]) {
        "inline_mitigations_already_exist"
    } else if has_any(&[
        "cannot be controlled",
        "not controllable",
        "adversary",
        "attacker",
    ]) {
        "vulnerable_code_cannot_be_controlled_by_adversary"
    } else {
        "vulnerable_code_not_present"
    }
}

fn derive_vex_statements(
    ledger: &Ledger,
    inventory: &Inventory,
    code: i32,
) -> Result<Vec<Value>, TebakoError> {
    let mut entries: Vec<&AdvisoryEntry> = ledger.entries.iter().collect();
    entries.sort_by(|a, b| a.id.cmp(&b.id).then(a.component.cmp(&b.component)));
    let mut statements = Vec::with_capacity(entries.len());
    for entry in entries {
        let purl = inventory.resolve(entry).map_err(|m| err(code, m))?;
        let mut members: Vec<(&str, Value)> = vec![
            ("vulnerability", vulnerability_json(entry)),
            ("products", Value::Array(vec![obj(vec![("@id", s(&purl))])])),
        ];
        match entry.status {
            AdvisoryStatus::Open | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                members.push(("status", s("affected")));
                members.push(("action_statement", s(&entry.remediation)));
            }
            AdvisoryStatus::FixedInPin => {
                members.push(("status", s("not_affected")));
                members.push(("justification", s("vulnerable_code_not_present")));
                let fixed_in = entry.fixed_in.clone().unwrap_or_default();
                let impact = format!(
                    "component {} at pin {} is at or past the fix boundary {}; the advisory's affected range does not include the shipped version (advisory ledger status fixed-in-pin; rule fixed-in-pin)",
                    entry.component, entry.pin, fixed_in
                );
                members.push(("impact_statement", s(&impact)));
            }
            AdvisoryStatus::NotApplicable => {
                let evidence = entry.evidence.clone().unwrap_or_default();
                let justification = derive_justification(&evidence);
                let impact = format!(
                    "{evidence} (component {} at pin {}; advisory ledger status not-applicable; rule {justification})",
                    entry.component, entry.pin
                );
                members.push(("status", s("not_affected")));
                members.push(("justification", s(justification)));
                members.push(("impact_statement", s(&impact)));
            }
            AdvisoryStatus::UnderInvestigation => {
                let impact = format!(
                    "under investigation: component {} at pin {} — {}",
                    entry.component, entry.pin, entry.remediation
                );
                members.push(("status", s("under_investigation")));
                members.push(("impact_statement", s(&impact)));
            }
        }
        statements.push(obj(members));
    }
    statements.sort_by_key(vex_statement_key);
    Ok(statements)
}

fn vex_statement_key(statement: &Value) -> (String, String) {
    let vuln = statement
        .find("vulnerability")
        .and_then(|v| v.find("name"))
        .and_then(Value::as_string)
        .unwrap_or_default();
    let product = statement
        .find("products")
        .and_then(|p| match p {
            Value::Array(items) => items.first(),
            _ => None,
        })
        .and_then(|p| p.find("@id"))
        .and_then(Value::as_string)
        .unwrap_or_default();
    (vuln, product)
}

fn vex_document(statements: Vec<Value>, timestamp: &str) -> Value {
    let digest = tebako_resolve::sha256_hex(
        tebako_json::to_line(&Value::Array(statements.clone())).as_bytes(),
    );
    obj(vec![
        ("@context", s(OPENVEX_CONTEXT)),
        (
            "@id",
            s(&format!("https://tebako.org/compliance/vex/{digest}")),
        ),
        (
            "author",
            s(&format!(
                "tebako compliance bundle {}",
                env!("CARGO_PKG_VERSION")
            )),
        ),
        ("timestamp", s(timestamp)),
        ("version", jnum(1)),
        (
            "tooling",
            s(&format!("tebako {}", env!("CARGO_PKG_VERSION"))),
        ),
        ("statements", Value::Array(statements)),
    ])
}

/// Render an OpenVEX 0.2.0 document for one SBOM's component inventory
/// against an optional advisory ledger — the publish attachment mirror's
/// VEX owner (spec 38 §3/§13, spec 45 §5). An absent ledger is a valid
/// empty VEX (`statements: []`), never an error.
pub fn render_vex_attachment(
    sbom_text: &str,
    advisories: Option<&Path>,
    timestamp: &str,
) -> Result<Vec<u8>, TebakoError> {
    let doc = tebako_json::parse(sbom_text)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("SBOM document: {e}")))?;
    let (subject, components) =
        parse_sbom_doc_impl(&doc, EX_TEBAKO_MANIFEST, "SBOM document", true)?;
    let mut inventory = Inventory::default();
    inventory
        .add(&subject.name, &subject.version, &subject.purl)
        .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    for component in &components {
        inventory
            .add(&component.name, &component.version, &component.purl)
            .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    }
    let ledger = match advisories {
        Some(path) => {
            let text = read_text(path)?;
            Ledger::from_yaml(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("advisory ledger {}: {e}", path.display()),
                )
            })?
        }
        None => Ledger::empty(),
    };
    let statements = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_MANIFEST)?;
    let vex = vex_document(statements, timestamp);
    let mut out = tebako_json::to_string(&vex);
    out.push('\n');
    Ok(out.into_bytes())
}

// ---------------------------------------------------------------------
// Provenance validation
// ---------------------------------------------------------------------

pub(crate) fn validate_provenance(
    doc: &Value,
    code: i32,
    ctx: &str,
) -> Result<Vec<String>, TebakoError> {
    let statement_type = get_string(doc, "_type", code, ctx)?;
    if statement_type != crate::provenance::STATEMENT_TYPE {
        return Err(err(
            code,
            format!(
                "{ctx}: _type is '{statement_type}', expected '{}'",
                crate::provenance::STATEMENT_TYPE
            ),
        ));
    }
    let predicate_type = get_string(doc, "predicateType", code, ctx)?;
    if predicate_type != crate::provenance::PREDICATE_TYPE {
        return Err(err(
            code,
            format!(
                "{ctx}: predicateType is '{predicate_type}', expected '{}'",
                crate::provenance::PREDICATE_TYPE
            ),
        ));
    }
    let predicate = doc
        .find("predicate")
        .ok_or_else(|| err(code, format!("{ctx}: missing predicate")))?;
    let build_definition = predicate
        .find("buildDefinition")
        .ok_or_else(|| err(code, format!("{ctx}: missing predicate.buildDefinition")))?;
    get_string(build_definition, "buildType", code, ctx)?;
    let subjects = get_array(doc, "subject", code, ctx)?;
    if subjects.is_empty() {
        return Err(err(code, format!("{ctx}: subject[] is empty")));
    }
    let mut digests = Vec::with_capacity(subjects.len());
    for subject in subjects {
        get_string(subject, "name", code, ctx)?;
        let digest = subject
            .find("digest")
            .ok_or_else(|| err(code, format!("{ctx}: a subject carries no digest")))?;
        let sha = get_string(digest, "sha256", code, ctx)?;
        if !is_sha256_hex(&sha) {
            return Err(err(
                code,
                format!("{ctx}: a subject's digest.sha256 '{sha}' is not 64 hex characters"),
            ));
        }
        digests.push(sha);
    }
    Ok(digests)
}

// ---------------------------------------------------------------------
// Signing helpers (tebako-pkg::sign, the one signing lane)
// ---------------------------------------------------------------------

fn sign_paths(
    home: &Path,
    req: &BundleRequest,
    paths: &[PathBuf],
) -> Result<tebako_pkg::sign::SignOutcome, TebakoError> {
    tebako_pkg::sign::sign_files(
        home,
        &tebako_pkg::sign::SignSpec {
            keyid: req.keyid.as_deref(),
            key_file: req.key_file.as_deref(),
            pqc_keyid: req.pqc_keyid.as_deref(),
            pqc_key_file: req.pqc_key_file.as_deref(),
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: paths,
        },
    )
    .map_err(|e| err(EX_TEBAKO_SIGNATURE, e))
}

fn signature_path_for(covered: &str, pqc: bool) -> String {
    let suffix = if pqc { ".pqc.asc" } else { ".asc" };
    if covered.starts_with("signatures/") {
        format!("{covered}{suffix}")
    } else {
        format!("signatures/{covered}{suffix}")
    }
}

/// Move the sidecars `sign_files` wrote beside an evidence file into
/// `signatures/<relative path>.asc` (the bundle's signature layout).
fn move_signature_pair(staging: &Path, rel: &str, pqc: bool) -> Result<(), TebakoError> {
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
    let file = std::fs::File::create(&archive).map_err(|e| {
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
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "compliance-bundle".to_string());
    let mut entries: Vec<(String, PathBuf, bool)> = vec![(base.clone(), dir.to_path_buf(), true)];
    collect_pack_entries(dir, &base, &mut entries)?;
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
    Ok(archive)
}

// ---------------------------------------------------------------------
// Verification (strictly offline, spec 45 §6)
// ---------------------------------------------------------------------

/// The verify success summary.
#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub root: PathBuf,
    pub evidence_files: usize,
    pub subjects: usize,
    pub components: usize,
    pub sidecars: usize,
    pub signatures_verified: usize,
    pub signed: bool,
    pub vex_statements: usize,
    pub affected: usize,
    pub not_affected: usize,
    pub under_investigation: usize,
    pub provenance_source: String,
    pub advisories: usize,
}

#[derive(Debug, Clone)]
struct EvidenceRef {
    path: String,
    role: String,
    sha256: String,
    size: u64,
    source: Option<String>,
}

#[derive(Debug, Clone)]
struct SubjectRef {
    role: String,
    name: String,
    version: String,
    purl: String,
    sha256: String,
    file: String,
    sbom: String,
    sidecar: String,
}

#[derive(Debug, Clone)]
struct SidecarRef {
    path: String,
    artifact: String,
    sha256: String,
}

#[derive(Debug, Clone)]
struct ArmRef {
    path: String,
    arm: String,
    keyid: String,
    covers: String,
}

#[derive(Debug)]
struct ParsedManifest {
    signed: bool,
    signer_keyid: Option<String>,
    signer_pqc_keyid: Option<String>,
    provenance_source: String,
    reproducibility_included: bool,
    reproducibility_path: Option<String>,
    reproducibility_sha256: Option<String>,
    vex_summary: BTreeMap<String, u64>,
    subjects: Vec<SubjectRef>,
    evidence: Vec<EvidenceRef>,
    sidecars: Vec<SidecarRef>,
    arms: Vec<ArmRef>,
}

fn parse_manifest(doc: &Value, code: i32) -> Result<ParsedManifest, TebakoError> {
    let ctx = "compliance.json";
    let schema = get_u64(doc, "compliance_bundle_schema", code, ctx)?;
    if schema != SCHEMA_VERSION {
        return Err(err(
            code,
            format!(
                "compliance.json: compliance_bundle_schema is {schema}; this tool speaks {SCHEMA_VERSION} — upgrade the tooling"
            ),
        ));
    }
    let signed = get_bool(doc, "signed", code, ctx)?;
    let (signer_keyid, signer_pqc_keyid) = match doc.find("signer") {
        Some(Value::Null) | None => (None, None),
        Some(signer) => {
            let keyid = get_string(signer, "keyid", code, "compliance.json signer")?;
            let pqc = match signer.find("pqc_keyid") {
                Some(Value::Null) | None => None,
                Some(v) => Some(v.as_string().ok_or_else(|| {
                    err(
                        code,
                        "compliance.json signer: pqc_keyid must be a string or null",
                    )
                })?),
            };
            (Some(keyid), pqc)
        }
    };
    let provenance_source = get_string(doc, "provenance_source", code, ctx)?;
    let reproducibility = doc
        .find("reproducibility")
        .ok_or_else(|| err(code, "compliance.json: missing reproducibility object"))?;
    let reproducibility_included = get_bool(
        reproducibility,
        "included",
        code,
        "compliance.json reproducibility",
    )?;
    let (reproducibility_path, reproducibility_sha256) = if reproducibility_included {
        (
            Some(get_string(
                reproducibility,
                "path",
                code,
                "compliance.json reproducibility",
            )?),
            Some(get_string(
                reproducibility,
                "sha256",
                code,
                "compliance.json reproducibility",
            )?),
        )
    } else {
        (None, None)
    };
    let vex_summary_value = doc
        .find("vex_summary")
        .ok_or_else(|| err(code, "compliance.json: missing vex_summary object"))?;
    let mut vex_summary = BTreeMap::new();
    for key in [
        "statements",
        "affected",
        "not_affected",
        "under_investigation",
    ] {
        vex_summary.insert(
            key.to_string(),
            get_u64(vex_summary_value, key, code, "compliance.json vex_summary")?,
        );
    }
    let mut subjects = Vec::new();
    for (i, item) in get_array(doc, "subjects", code, ctx)?.iter().enumerate() {
        let ictx = format!("compliance.json subjects[{i}]");
        let role = get_string(item, "role", code, &ictx)?;
        if !matches!(
            role.as_str(),
            "payload" | "runtime-image" | "runtime-exe" | "release-asset"
        ) {
            return Err(err(code, format!("{ictx}: unknown subject role '{role}'")));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        let file = get_string(item, "file", code, &ictx)?;
        let sbom = get_string(item, "sbom", code, &ictx)?;
        let sidecar = get_string(item, "sidecar", code, &ictx)?;
        for (field, value) in [("file", &file), ("sbom", &sbom), ("sidecar", &sidecar)] {
            if field != "file" && !safe_rel_path(value) {
                return Err(err(
                    code,
                    format!("{ictx}: {field} '{value}' is not a safe relative path in the bundle"),
                ));
            }
        }
        subjects.push(SubjectRef {
            role,
            name: get_string(item, "name", code, &ictx)?,
            version: get_string(item, "version", code, &ictx)?,
            purl: get_string(item, "purl", code, &ictx)?,
            sha256,
            file,
            sbom,
            sidecar,
        });
    }
    if subjects.is_empty() {
        return Err(err(
            code,
            "compliance.json: subjects[] is empty — a compliance bundle describes at least one subject",
        ));
    }
    let mut evidence = Vec::new();
    for (i, item) in get_array(doc, "evidence", code, ctx)?.iter().enumerate() {
        let ictx = format!("compliance.json evidence[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || path == "compliance.json" || path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' is not a valid evidence path"),
            ));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        let source = match item.find("source") {
            Some(Value::Null) | None => None,
            Some(v) => Some(
                v.as_string()
                    .ok_or_else(|| err(code, format!("{ictx}: source must be a string")))?,
            ),
        };
        let role = get_string(item, "role", code, &ictx)?;
        if !matches!(
            role.as_str(),
            "sbom" | "provenance" | "vex" | "advisories" | "readme" | "reproducibility"
        ) {
            return Err(err(code, format!("{ictx}: unknown evidence role '{role}'")));
        }
        evidence.push(EvidenceRef {
            path,
            role,
            sha256,
            size: get_u64(item, "size", code, &ictx)?,
            source,
        });
    }
    let signatures = doc
        .find("signatures")
        .ok_or_else(|| err(code, "compliance.json: missing signatures object"))?;
    let mut sidecars = Vec::new();
    for (i, item) in get_array(signatures, "sidecars", code, "compliance.json signatures")?
        .iter()
        .enumerate()
    {
        let ictx = format!("compliance.json signatures.sidecars[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || !path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' must be under signatures/"),
            ));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        sidecars.push(SidecarRef {
            path,
            artifact: get_string(item, "artifact", code, &ictx)?,
            sha256,
        });
    }
    let mut arms = Vec::new();
    for (i, item) in get_array(signatures, "arms", code, "compliance.json signatures")?
        .iter()
        .enumerate()
    {
        let ictx = format!("compliance.json signatures.arms[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || !path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' must be under signatures/"),
            ));
        }
        let arm = get_string(item, "arm", code, &ictx)?;
        if arm != "classical" && arm != "pqc" {
            return Err(err(
                code,
                format!("{ictx}: arm '{arm}' is not classical or pqc"),
            ));
        }
        let covers = get_string(item, "covers", code, &ictx)?;
        if !safe_rel_path(&covers) {
            return Err(err(
                code,
                format!("{ictx}: covers '{covers}' is not a safe relative path"),
            ));
        }
        arms.push(ArmRef {
            path,
            arm,
            keyid: get_string(item, "keyid", code, &ictx)?,
            covers,
        });
    }
    Ok(ParsedManifest {
        signed,
        signer_keyid,
        signer_pqc_keyid,
        provenance_source,
        reproducibility_included,
        reproducibility_path,
        reproducibility_sha256,
        vex_summary,
        subjects,
        evidence,
        sidecars,
        arms,
    })
}

fn collect_bundle_files(root: &Path, code: i32) -> Result<Vec<String>, TebakoError> {
    fn recurse(
        root: &Path,
        dir: &Path,
        code: i32,
        out: &mut Vec<String>,
    ) -> Result<(), TebakoError> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            let file_type = entry
                .file_type()
                .map_err(|e| err(code, format!("cannot stat '{rel}': {e}")))?;
            if file_type.is_symlink() {
                return Err(err(
                    code,
                    format!("bundle contains a symlink '{rel}' — every bundle file must be a regular file"),
                ));
            }
            if file_type.is_dir() {
                recurse(root, &path, code, out)?;
            } else if file_type.is_file() {
                out.push(rel);
            } else {
                return Err(err(
                    code,
                    format!("bundle contains a non-regular file '{rel}'"),
                ));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    recurse(root, root, code, &mut out)?;
    out.sort();
    Ok(out)
}

pub(crate) fn extract_archive(archive: &Path, dest: &Path) -> Result<(), TebakoError> {
    let file = std::fs::File::open(archive).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot open {}: {e}", archive.display()),
        )
    })?;
    let gz = omnizip::archive_core::formats::gzip::gzip_reader(file);
    let mut tar = tar::Archive::new(gz);
    let entries = tar.entries().map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("cannot read {}: {e}", archive.display()),
        )
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("cannot read {}: {e}", archive.display()),
            )
        })?;
        let entry_type = entry.header().entry_type();
        if !(entry_type.is_file() || entry_type.is_dir()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{}: archive entry is not a regular file or directory",
                    archive.display()
                ),
            ));
        }
        let unpacked = entry.unpack_in(dest).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("cannot extract {}: {e}", archive.display()),
            )
        })?;
        if !unpacked {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{}: archive entry escapes the bundle root",
                    archive.display()
                ),
            ));
        }
    }
    Ok(())
}

fn locate_bundle_root(dir: &Path) -> Result<PathBuf, TebakoError> {
    if dir.join("compliance.json").is_file() {
        return Ok(dir.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    let mut candidates = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.is_dir() && path.join("compliance.json").is_file() {
            candidates.push(path);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} does not contain a compliance bundle (no compliance.json at the root or inside a single top-level directory)",
                dir.display()
            ),
        )),
    }
}

/// `tebako compliance verify` — strictly offline verification of a bundle
/// directory or packed archive.
pub fn verify(target: &Path, home: &Path) -> Result<VerifyReport, TebakoError> {
    if !target.exists() {
        return Err(err(
            EX_TEBAKO_IO,
            format!("{} does not exist", target.display()),
        ));
    }
    let (_guard, root) = if target.is_dir() {
        (None, target.to_path_buf())
    } else {
        let temp = tempfile::Builder::new()
            .prefix("tebako-compliance-verify-")
            .tempdir()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
        extract_archive(target, temp.path())?;
        let root = locate_bundle_root(temp.path())?;
        (Some(temp), root)
    };
    verify_dir(&root, home)
}

fn verify_dir(root: &Path, home: &Path) -> Result<VerifyReport, TebakoError> {
    let manifest_path = root.join("compliance.json");
    if !manifest_path.is_file() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{}: compliance.json is missing — not a compliance bundle",
                root.display()
            ),
        ));
    }
    let manifest_text = read_text(&manifest_path)?;
    let manifest_doc = tebako_json::parse(&manifest_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("compliance.json: cannot parse: {e}"),
        )
    })?;
    let manifest = parse_manifest(&manifest_doc, EX_TEBAKO_MANIFEST)?;
    let files = collect_bundle_files(root, EX_TEBAKO_COMPLIANCE)?;
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();

    // -- evidence digests and required roles
    let mut evidence_by_path: BTreeMap<&str, &EvidenceRef> = BTreeMap::new();
    let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
    for evidence in &manifest.evidence {
        if evidence_by_path.insert(&evidence.path, evidence).is_some() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "compliance.json: duplicate evidence path '{}'",
                    evidence.path
                ),
            ));
        }
        *roles.entry(evidence.role.as_str()).or_insert(0) += 1;
        let path = root.join(&evidence.path);
        let bytes = std::fs::read(&path).map_err(|_| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "evidence file '{}' is missing from the bundle",
                    evidence.path
                ),
            )
        })?;
        let actual = tebako_resolve::sha256_hex(&bytes);
        if actual != evidence.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "evidence file '{}' digest mismatch: compliance.json records {}, actual bytes are {actual}",
                    evidence.path, evidence.sha256
                ),
            ));
        }
        if bytes.len() as u64 != evidence.size {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "evidence file '{}' size mismatch: compliance.json records {}, actual size is {}",
                    evidence.path,
                    evidence.size,
                    bytes.len()
                ),
            ));
        }
    }
    let count_role = |role: &str| -> usize { *roles.get(role).unwrap_or(&0) };
    if count_role("sbom") == 0 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "bundle carries no sbom evidence file",
        ));
    }
    for (role, exactly_one) in [
        ("provenance", true),
        ("vex", true),
        ("advisories", true),
        ("readme", true),
        ("reproducibility", false),
    ] {
        let count = count_role(role);
        if (exactly_one && count != 1) || (!exactly_one && count > 1) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("bundle carries {count} '{role}' evidence file(s)"),
            ));
        }
    }
    let sbom_paths: Vec<&str> = manifest
        .evidence
        .iter()
        .filter(|e| e.role == "sbom")
        .map(|e| e.path.as_str())
        .collect();
    if !sbom_paths.contains(&"sbom.cdx.json") {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "bundle carries no sbom.cdx.json — the primary SBOM evidence file is required",
        ));
    }

    // -- parse every SBOM: the subject identity and the component inventory
    let mut inventory = Inventory::default();
    let mut sbom_summary: BTreeMap<&str, (String, String, String, String)> = BTreeMap::new();
    for path in &sbom_paths {
        let text = read_text(&root.join(path))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("SBOM '{path}': {e}")))?;
        let (subject, components) = parse_sbom_doc(&doc, EX_TEBAKO_COMPLIANCE, path)?;
        inventory
            .add(&subject.name, &subject.version, &subject.purl)
            .map_err(|m| err(EX_TEBAKO_COMPLIANCE, m))?;
        for component in &components {
            inventory
                .add(&component.name, &component.version, &component.purl)
                .map_err(|m| err(EX_TEBAKO_COMPLIANCE, m))?;
        }
        sbom_summary.insert(
            path,
            (subject.name, subject.version, subject.purl, subject.sha256),
        );
    }

    // -- subjects: identity matches the SBOM subject; sidecars are linked
    let mut subject_files: BTreeSet<&str> = BTreeSet::new();
    let mut subject_roles: BTreeSet<&str> = BTreeSet::new();
    let mut referenced_sboms: BTreeSet<&str> = BTreeSet::new();
    for subject in &manifest.subjects {
        // The release-asset lane carries one subject per released part,
        // so its role repeats by construction; the single-artifact roles
        // stay unique (spec 45 §3).
        if subject.role != "release-asset" && !subject_roles.insert(&subject.role) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "compliance.json declares more than one subject with role '{}'",
                    subject.role
                ),
            ));
        }
        if !subject_files.insert(&subject.file) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "two subjects carry the file name '{}' — sidecars cannot be disambiguated",
                    subject.file
                ),
            ));
        }
        let Some((sbom_name, sbom_version, sbom_purl, sbom_sha)) =
            sbom_summary.get(subject.sbom.as_str())
        else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' names SBOM '{}' which is not a bundle SBOM evidence file",
                    subject.file, subject.sbom
                ),
            ));
        };
        if !referenced_sboms.insert(subject.sbom.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "SBOM '{}' is claimed by more than one subject entry",
                    subject.sbom
                ),
            ));
        }
        if subject.name != *sbom_name
            || subject.version != *sbom_version
            || subject.purl != *sbom_purl
            || subject.sha256 != *sbom_sha
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' identity ({}/{} {} sha256 {}) disagrees with its SBOM '{}' metadata.component ({}/{} {} sha256 {})",
                    subject.file,
                    subject.name,
                    subject.version,
                    subject.purl,
                    subject.sha256,
                    subject.sbom,
                    sbom_name,
                    sbom_version,
                    sbom_purl,
                    sbom_sha
                ),
            ));
        }
        let Some(sidecar) = manifest
            .sidecars
            .iter()
            .find(|sidecar| sidecar.path == subject.sidecar)
        else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' names sidecar '{}' which is not listed under signatures.sidecars",
                    subject.file, subject.sidecar
                ),
            ));
        };
        if sidecar.artifact != subject.file || sidecar.sha256 != subject.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' disagrees with subject '{}' (artifact '{}', sha256 {})",
                    sidecar.path, subject.file, sidecar.artifact, sidecar.sha256
                ),
            ));
        }
    }
    for path in &sbom_paths {
        if !referenced_sboms.contains(path) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("SBOM evidence file '{path}' is not covered by any subject entry"),
            ));
        }
    }

    // -- sidecar files: content must name the artifact and its exact digest
    for sidecar in &manifest.sidecars {
        if !file_set.contains(sidecar.path.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("sidecar '{}' is missing from the bundle", sidecar.path),
            ));
        }
        let text = read_text(&root.join(&sidecar.path))?;
        let mut tokens = text.split_whitespace();
        let sha = tokens.next().unwrap_or("");
        let artifact = tokens.next().unwrap_or("");
        if !is_sha256_hex(sha) || artifact != sidecar.artifact || sha != sidecar.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' is malformed: expected '<{}>  {}' but the file says '{}'",
                    sidecar.path,
                    sidecar.sha256,
                    sidecar.artifact,
                    text.trim()
                ),
            ));
        }
        if !manifest
            .subjects
            .iter()
            .any(|subject| subject.file == sidecar.artifact && subject.sha256 == sidecar.sha256)
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' names artifact '{}' which is not a bundle subject",
                    sidecar.path, sidecar.artifact
                ),
            ));
        }
    }
    if manifest.sidecars.len() != manifest.subjects.len() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json records {} subject(s) but {} sidecar(s) — every subject needs exactly one .sha256 sidecar",
                manifest.subjects.len(),
                manifest.sidecars.len()
            ),
        ));
    }

    // -- provenance: attestation shape + coverage of every subject
    let provenance = manifest
        .evidence
        .iter()
        .find(|e| e.role == "provenance")
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "bundle carries no provenance evidence",
            )
        })?;
    if provenance.source.as_deref() != Some(manifest.provenance_source.as_str())
        || !matches!(
            manifest.provenance_source.as_str(),
            "synthesized" | "supplied"
        )
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json provenance_source '{}' disagrees with the provenance evidence entry (source {:?})",
                manifest.provenance_source, provenance.source
            ),
        ));
    }
    let provenance_text = read_text(&root.join(&provenance.path))?;
    let provenance_doc = tebako_json::parse(&provenance_text).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("provenance '{}': {e}", provenance.path),
        )
    })?;
    let digests = validate_provenance(&provenance_doc, EX_TEBAKO_COMPLIANCE, "provenance")?;
    for subject in &manifest.subjects {
        if !digests.contains(&subject.sha256) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "provenance statement '{}' does not cover subject '{}' (sha256 {})",
                    provenance.path, subject.file, subject.sha256
                ),
            ));
        }
    }

    // -- the advisory snapshot + VEX derivation consistency
    let advisories = manifest
        .evidence
        .iter()
        .find(|e| e.role == "advisories")
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "bundle carries no advisories evidence",
            )
        })?;
    let advisories_text = read_text(&root.join(&advisories.path))?;
    let ledger = Ledger::from_yaml(&advisories_text).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "advisory snapshot '{}' does not parse: {e}",
                advisories.path
            ),
        )
    })?;
    match advisories.source.as_deref() {
        Some("supplied") => {}
        Some("empty") => {
            if !ledger.entries.is_empty() {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "advisory snapshot '{}' is marked source=empty but carries {} entries",
                        advisories.path,
                        ledger.entries.len()
                    ),
                ));
            }
        }
        other => {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "advisory snapshot '{}' has source {other:?}; expected supplied or empty",
                    advisories.path
                ),
            ));
        }
    }
    let vex_ev = manifest
        .evidence
        .iter()
        .find(|e| e.role == "vex")
        .ok_or_else(|| err(EX_TEBAKO_COMPLIANCE, "bundle carries no vex evidence"))?;
    let vex_text = read_text(&root.join(&vex_ev.path))?;
    let vex_doc = tebako_json::parse(&vex_text)
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("VEX '{}': {e}", vex_ev.path)))?;
    let context = get_string(&vex_doc, "@context", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    if context != OPENVEX_CONTEXT {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("vex.json: @context is '{context}', expected '{OPENVEX_CONTEXT}'"),
        ));
    }
    let vex_version = get_u64(&vex_doc, "version", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    if vex_version != 1 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("vex.json: version is {vex_version}, this verifier speaks 1"),
        ));
    }
    for field in ["@id", "author", "timestamp", "tooling"] {
        get_string(&vex_doc, field, EX_TEBAKO_COMPLIANCE, "vex.json")?;
    }
    let statements = get_array(&vex_doc, "statements", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    let mut status_counts: BTreeMap<String, u64> = BTreeMap::new();
    for (i, statement) in statements.iter().enumerate() {
        let ctx = format!("vex.json statements[{i}]");
        let vulnerability = statement.find("vulnerability").ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ctx}: missing vulnerability"),
            )
        })?;
        let vuln_name = get_string(vulnerability, "name", EX_TEBAKO_COMPLIANCE, &ctx)?;
        let products = get_array(statement, "products", EX_TEBAKO_COMPLIANCE, &ctx)?;
        if products.is_empty() {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ctx}: products[] is empty"),
            ));
        }
        for product in products {
            let purl = get_string(product, "@id", EX_TEBAKO_COMPLIANCE, &ctx)?;
            if !inventory.purls.contains(&purl) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "VEX statement '{vuln_name}' references component '{purl}' not present in the SBOM"
                    ),
                ));
            }
        }
        let status = get_string(statement, "status", EX_TEBAKO_COMPLIANCE, &ctx)?;
        *status_counts.entry(status.clone()).or_insert(0) += 1;
        match status.as_str() {
            "affected" => {
                get_string(statement, "action_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if statement.find("justification").is_some() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!("{ctx}: status affected must not carry a justification"),
                    ));
                }
            }
            "not_affected" => {
                let justification =
                    get_string(statement, "justification", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if !JUSTIFICATIONS.contains(&justification.as_str()) {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "{ctx}: justification '{justification}' is not an OpenVEX justification"
                        ),
                    ));
                }
                get_string(statement, "impact_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
            }
            "under_investigation" => {
                get_string(statement, "impact_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if statement.find("justification").is_some() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!("{ctx}: status under_investigation must not carry a justification"),
                    ));
                }
            }
            other => {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "{ctx}: unknown VEX status '{other}' (expected affected, not_affected, or under_investigation)"
                    ),
                ));
            }
        }
    }
    let count_status = |name: &str| -> u64 { status_counts.get(name).copied().unwrap_or(0) };
    let summary_statements = manifest
        .vex_summary
        .get("statements")
        .copied()
        .unwrap_or_default();
    let summary_affected = manifest
        .vex_summary
        .get("affected")
        .copied()
        .unwrap_or_default();
    let summary_not_affected = manifest
        .vex_summary
        .get("not_affected")
        .copied()
        .unwrap_or_default();
    let summary_under = manifest
        .vex_summary
        .get("under_investigation")
        .copied()
        .unwrap_or_default();
    if statements.len() as u64 != summary_statements
        || count_status("affected") != summary_affected
        || count_status("not_affected") != summary_not_affected
        || count_status("under_investigation") != summary_under
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json vex_summary ({} statements: {} affected / {} not_affected / {} under_investigation) disagrees with vex.json ({} statements: {} affected / {} not_affected / {} under_investigation)",
                summary_statements,
                summary_affected,
                summary_not_affected,
                summary_under,
                statements.len(),
                count_status("affected"),
                count_status("not_affected"),
                count_status("under_investigation")
            ),
        ));
    }
    let expected = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_COMPLIANCE)?;
    if *statements != expected {
        let detail = statements
            .iter()
            .find(|statement| !expected.contains(statement))
            .map(|statement| vex_statement_key(statement).0)
            .filter(|name| !name.is_empty())
            .map(|name| format!(" (statement for '{name}' differs)"))
            .unwrap_or_default();
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "VEX statements do not match the mechanical derivation from the advisory ledger and SBOM{detail}"
            ),
        ));
    }

    // -- the optional reproducibility verdict
    let repro_evidence: Vec<&EvidenceRef> = manifest
        .evidence
        .iter()
        .filter(|e| e.role == "reproducibility")
        .collect();
    if manifest.reproducibility_included {
        if repro_evidence.len() != 1 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                "compliance.json records a reproducibility verdict but the bundle carries no reproducibility.json evidence",
            ));
        }
        let repro = repro_evidence[0];
        if manifest.reproducibility_path.as_deref() != Some(repro.path.as_str())
            || manifest.reproducibility_sha256.as_deref() != Some(repro.sha256.as_str())
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                "compliance.json reproducibility reference disagrees with the reproducibility evidence entry",
            ));
        }
        let text = read_text(&root.join(&repro.path))?;
        tebako_json::parse(&text).map_err(|e| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("reproducibility verdict '{}': {e}", repro.path),
            )
        })?;
    } else if !repro_evidence.is_empty() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "compliance.json says no reproducibility verdict was included but the bundle carries one",
        ));
    }

    // -- signatures: allowed files, the signed/unsigned claim, both arms
    let mut allowed: BTreeSet<&str> = BTreeSet::new();
    allowed.insert("compliance.json");
    for evidence in &manifest.evidence {
        allowed.insert(evidence.path.as_str());
    }
    for sidecar in &manifest.sidecars {
        allowed.insert(sidecar.path.as_str());
    }
    for arm in &manifest.arms {
        allowed.insert(arm.path.as_str());
    }
    if !manifest.signed {
        for file in &files {
            if file.ends_with(".asc") {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "bundle claims signed: false but carries signature file '{file}' — refusing to call an unsigned bundle signed or ignore a signature"
                    ),
                ));
            }
        }
        if manifest.signer_keyid.is_some() || manifest.signer_pqc_keyid.is_some() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                "compliance.json claims signed: false but records a signer",
            ));
        }
        if !manifest.arms.is_empty() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "compliance.json claims signed: false but declares {} signature arm(s)",
                    manifest.arms.len()
                ),
            ));
        }
    }
    for file in &files {
        if !allowed.contains(file.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("unexpected file '{file}' in the bundle"),
            ));
        }
    }
    let mut signatures_verified = 0usize;
    if manifest.signed {
        let Some(signer_keyid) = &manifest.signer_keyid else {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                "compliance.json claims signed: true but records no signer",
            ));
        };
        if signer_keyid.trim().is_empty() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                "compliance.json claims signed: true but the signer keyid is empty",
            ));
        }
        if manifest.arms.is_empty() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                "compliance.json claims signed: true but declares no signature arms",
            ));
        }
        // duplicate (arm, covers) pairs are a manifest error
        let mut seen_arms: BTreeSet<(&str, &str)> = BTreeSet::new();
        for arm in &manifest.arms {
            if !seen_arms.insert((arm.arm.as_str(), arm.covers.as_str())) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "compliance.json: duplicate {} signature arm for '{}'",
                        arm.arm, arm.covers
                    ),
                ));
            }
        }
        let mut required: Vec<String> = vec!["compliance.json".to_string()];
        required.extend(manifest.evidence.iter().map(|e| e.path.clone()));
        required.extend(manifest.sidecars.iter().map(|s| s.path.clone()));
        for target in &required {
            let has = |arm: &str| {
                manifest
                    .arms
                    .iter()
                    .any(|entry| entry.arm == arm && entry.covers == *target)
            };
            if !has("classical") {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "compliance.json claims signed: true but '{target}' has no classical signature arm"
                    ),
                ));
            }
            if manifest.signer_pqc_keyid.is_some() && !has("pqc") {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "compliance.json records a PQC signer but '{target}' has no PQC signature arm"
                    ),
                ));
            }
        }
        for arm in &manifest.arms {
            let expected_keyid = if arm.arm == "classical" {
                Some(signer_keyid.as_str())
            } else {
                manifest.signer_pqc_keyid.as_deref()
            };
            match expected_keyid {
                Some(keyid) if arm.keyid.eq_ignore_ascii_case(keyid) => {}
                Some(keyid) => {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                            arm.path, arm.keyid, arm.arm
                        ),
                    ))
                }
                None => {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                        "signature arm '{}' is a PQC arm but compliance.json records no PQC signer",
                        arm.path
                    ),
                    ))
                }
            }
            if !required.contains(&arm.covers) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "signature arm '{}' covers '{}' which is not a manifest, evidence, or sidecar file",
                        arm.path, arm.covers
                    ),
                ));
            }
            if !file_set.contains(arm.path.as_str()) {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "compliance.json claims signed: true but signature file '{}' is missing",
                        arm.path
                    ),
                ));
            }
        }
        let keyring = tebako_signer::verification_keyring(home).map_err(|e| {
            err(
                EX_TEBAKO_SIGNATURE,
                format!("cannot load the trusted keyring: {e}"),
            )
        })?;
        for arm in &manifest.arms {
            let target = std::fs::read(root.join(&arm.covers)).map_err(|e| {
                err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "cannot read '{}' for signature verification: {e}",
                        arm.covers
                    ),
                )
            })?;
            let signature = std::fs::read(root.join(&arm.path)).map_err(|e| {
                err(
                    EX_TEBAKO_SIGNATURE,
                    format!("cannot read signature '{}': {e}", arm.path),
                )
            })?;
            match tebako_signer::verify_detached_full(&keyring, &target, &signature) {
                Ok(tebako_signer::VerifyOutcome::Trusted(_)) => signatures_verified += 1,
                Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) => {
                    return Err(err(
                        EX_TEBAKO_SIGNATURE,
                        format!(
                            "signature '{}' over '{}' is signed by an untrusted key (keyid {keyid}) — import the signer's public key into $TEBAKO_HOME's trusted keyring (tebako keys import)",
                            arm.path, arm.covers
                        ),
                    ))
                }
                Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                    return Err(err(
                        EX_TEBAKO_SIGNATURE,
                        format!(
                            "signature '{}' over '{}' is invalid (forged or the covered bytes changed)",
                            arm.path, arm.covers
                        ),
                    ))
                }
                Err(e) => {
                    return Err(err(
                        EX_TEBAKO_SIGNATURE,
                        format!(
                            "signature '{}' over '{}' cannot be checked: {e}",
                            arm.path, arm.covers
                        ),
                    ))
                }
            }
        }
    }

    Ok(VerifyReport {
        root: root.to_path_buf(),
        evidence_files: manifest.evidence.len(),
        subjects: manifest.subjects.len(),
        components: inventory.component_count,
        sidecars: manifest.sidecars.len(),
        signatures_verified,
        signed: manifest.signed,
        vex_statements: statements.len(),
        affected: count_status("affected") as usize,
        not_affected: count_status("not_affected") as usize,
        under_investigation: count_status("under_investigation") as usize,
        provenance_source: manifest.provenance_source,
        advisories: ledger.entries.len(),
    })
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
        other => Err(err(
            EX_USAGE,
            format!("unknown compliance subcommand '{other}' (expected bundle or verify)\n{USAGE}"),
        )),
    }
}
