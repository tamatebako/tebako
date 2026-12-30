//! `tebako bundle attest` and `tebako completion verify` — the package
//! completion certificate (spec 48 §2, tebako#1393): an offline
//! completeness checklist evaluated against a delivered bundle, emitted
//! as a signed, schema-versioned certificate directory: `completion.json`,
//! a deterministic `COMPLETION.txt` (plus optional HTML), embedded
//! evidence copies, per-asset `.sha256` sidecars and classical/PQC
//! detached arms.
//!
//! Fail-closed by construction: every missing or invalid required item
//! is a named finding (exit 83), a missing/invalid signature arm is 71,
//! an untrusted signer is 72, a malformed checklist/certificate is 65,
//! and usage errors are 64. Verification is strictly offline — no
//! transport is constructed, no network configuration is read.
//!
//! The schema SSOT is `docs/spec/schemas/completion-certificate.yaml`
//! (certificate + checklist grammar).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tebako_json::Value;

use crate::bundle;
use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_MANIFEST: i32 = 65;
const EX_SIGNATURE: i32 = 71;
const EX_TRUST: i32 = 72;
const EX_IO: i32 = 74;
/// The completion finding class (a required checklist item missing or
/// invalid, a tampered evidence copy, a certificate consistency failure).
pub const EX_COMPLETION: i32 = 83;

/// The certificate schema version this tool speaks.
pub const CERTIFICATE_SCHEMA_VERSION: u64 = 1;
/// The checklist schema version this tool speaks.
pub const CHECKLIST_SCHEMA_VERSION: u64 = 1;
/// The `completion verify --json` document version.
pub const VERIFY_DOCUMENT_KEY: &str = "completion_verify_schema";
pub const VERIFY_DOCUMENT_VERSION: u64 = 1;

const CERT_FILE: &str = "completion.json";
const HUMAN_FILE: &str = "COMPLETION.txt";
const HTML_FILE: &str = "COMPLETION.html";
const EVIDENCE_PREFIX: &str = "evidence/bundle/";
const SIGNATURES_PREFIX: &str = "signatures/";

const USAGE_ATTEST: &str = "usage: tebako bundle attest <bundle-dir-or-archive.tar.gz> --checklist <file.yaml> [--out <dir>] [--archive tar.gz] [--html] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>]";
const USAGE_VERIFY: &str = "usage: tebako completion verify <certificate-dir-or-archive.tar.gz> [--anchors <file-or-dir>]... [--json]";

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

// --------------------------------------------------------------- helpers

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

fn jnum(n: u64) -> Value {
    Value::Number(n.to_string())
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", parent.display())))?;
    }
    std::fs::write(path, bytes)
        .map_err(|e| err(EX_IO, format!("cannot write {}: {e}", path.display())))
}

fn write_json(path: &Path, value: &Value) -> Result<(), TebakoError> {
    let mut text = tebako_json::to_string(value);
    text.push('\n');
    write_bytes(path, text.as_bytes())
}

fn read_text(path: &Path) -> Result<String, TebakoError> {
    std::fs::read_to_string(path)
        .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_rel_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && !value.contains(':')
        && !value.contains('\0')
        && value
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

// -------------------------------------------------------------- dates

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parse_date_days(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn source_date_epoch() -> Option<u64> {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
}

/// The evaluation day (days since the Unix epoch): `SOURCE_DATE_EPOCH`
/// pinned when set (deterministic evaluation), else the wall clock.
fn today_days() -> i64 {
    let secs = source_date_epoch().unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });
    (secs / 86_400) as i64
}

fn rfc3339_now() -> String {
    let secs = source_date_epoch().unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

// ------------------------------------------------------------ checklist

/// One declarative completeness check (schema `completion-certificate.yaml`
/// §checklist).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct CheckSpec {
    pub kind: String,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default)]
    pub arms: Vec<String>,
    #[serde(default)]
    pub keyid: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub pqc_keyid: Option<String>,
    #[serde(default)]
    pub pqc_fingerprint: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub max_age_days: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub require_deny_default: Option<bool>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub locales: Vec<String>,
    #[serde(default)]
    pub licenses: Vec<String>,
    #[serde(default)]
    pub evidence: Option<String>,
    #[serde(default)]
    pub sbom: Option<String>,
    #[serde(default)]
    pub forbid_magic: Vec<String>,
    #[serde(default)]
    pub allow_prefixes: Vec<String>,
    #[serde(default)]
    pub deny_names: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, serde::Deserialize)]
struct ChecklistDoc {
    #[serde(default)]
    schema_version: Option<u32>,
    id: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    checks: Vec<CheckSpec>,
}

/// The checklist kinds (the closed vocabulary — an unknown kind is a
/// named refusal, never skipped).
pub const CHECK_KINDS: &[&str] = &[
    "bundle-integrity",
    "signature-arms",
    "trust-binding",
    "sbom",
    "advisories",
    "provenance",
    "reproducibility",
    "profile-digest",
    "jail-policy",
    "required-files",
    "required-locales",
    "required-licenses",
    "forbidden-binaries",
];

/// A validated completeness checklist.
#[derive(Debug, Clone)]
pub struct Checklist {
    pub id: String,
    pub sha256: String,
    pub description: Option<String>,
    pub checks: Vec<CheckSpec>,
}

impl Checklist {
    pub fn load(path: &Path) -> Result<Self, TebakoError> {
        let raw = std::fs::read(path).map_err(|e| {
            err(
                EX_IO,
                format!("cannot read checklist {}: {e}", path.display()),
            )
        })?;
        Self::parse(&raw, path)
    }

    pub fn parse(raw: &[u8], path: &Path) -> Result<Self, TebakoError> {
        let text = std::str::from_utf8(raw).map_err(|e| {
            err(
                EX_MANIFEST,
                format!("checklist {} is not UTF-8: {e}", path.display()),
            )
        })?;
        let doc: ChecklistDoc = serde_norway::from_str(text).map_err(|e| {
            err(
                EX_MANIFEST,
                format!("checklist {} does not parse: {e}", path.display()),
            )
        })?;
        let Some(version) = doc.schema_version else {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "checklist {} carries no schema_version — this tebako reads checklist schema_version {CHECKLIST_SCHEMA_VERSION}",
                    path.display()
                ),
            ));
        };
        if version as u64 != CHECKLIST_SCHEMA_VERSION {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "checklist {} carries schema_version {version} — this tebako speaks {CHECKLIST_SCHEMA_VERSION}; upgrade",
                    path.display()
                ),
            ));
        }
        if !tebako_shim::config::valid_profile_id(&doc.id) {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "checklist {}: id \"{}\" is malformed — the grammar is [A-Za-z0-9._-]+",
                    path.display(),
                    doc.id
                ),
            ));
        }
        if doc.checks.is_empty() {
            return Err(err(
                EX_MANIFEST,
                format!("checklist {} declares no checks — a checklist with nothing to verify is refused", path.display()),
            ));
        }
        for check in &doc.checks {
            validate_check(check, path)?;
        }
        Ok(Checklist {
            id: doc.id,
            sha256: tebako_resolve::sha256_hex(raw),
            description: doc.description,
            checks: doc.checks,
        })
    }

    fn required_arms(&self) -> Vec<String> {
        let mut arms: Vec<String> = Vec::new();
        for c in &self.checks {
            if c.kind == "signature-arms" {
                for arm in &c.arms {
                    if !arms.contains(arm) {
                        arms.push(arm.clone());
                    }
                }
            }
        }
        arms
    }

    fn trust_binding(&self) -> Option<&CheckSpec> {
        self.checks.iter().find(|c| c.kind == "trust-binding")
    }
}

fn validate_check(check: &CheckSpec, path: &Path) -> Result<(), TebakoError> {
    let ctx = format!("checklist {}: check '{}'", path.display(), check.kind);
    if !CHECK_KINDS.contains(&check.kind.as_str()) {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{ctx}: unknown check kind — expected one of {}",
                CHECK_KINDS.join(", ")
            ),
        ));
    }
    let bad_path = |p: &str| {
        err(
            EX_MANIFEST,
            format!("{ctx}: path \"{p}\" is not a safe bundle-relative path"),
        )
    };
    let need_path = |slot: Option<&str>| -> Result<(), TebakoError> {
        match slot {
            Some(p) if safe_rel_path(p) => Ok(()),
            Some(p) => Err(bad_path(p)),
            None => Err(err(
                EX_MANIFEST,
                format!("{ctx}: missing required field 'path'"),
            )),
        }
    };
    match check.kind.as_str() {
        "signature-arms" => {
            if check.arms.is_empty() {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: missing required field 'arms'"),
                ));
            }
            for arm in &check.arms {
                if !matches!(arm.as_str(), "classical" | "pqc") {
                    return Err(err(
                        EX_MANIFEST,
                        format!("{ctx}: arm \"{arm}\" is unknown — expected classical or pqc"),
                    ));
                }
            }
        }
        "trust-binding" => {
            for (field, value) in [
                ("keyid", check.keyid.as_deref()),
                ("pqc_keyid", check.pqc_keyid.as_deref()),
            ] {
                if let Some(v) = value {
                    let ok = v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit());
                    if !ok {
                        return Err(err(
                            EX_MANIFEST,
                            format!("{ctx}: {field} \"{v}\" is not 16 hex characters"),
                        ));
                    }
                }
            }
            for (field, value) in [
                ("fingerprint", check.fingerprint.as_deref()),
                ("pqc_fingerprint", check.pqc_fingerprint.as_deref()),
            ] {
                if let Some(v) = value {
                    let ok = (v.len() == 40 || v.len() == 64)
                        && v.bytes().all(|b| b.is_ascii_hexdigit());
                    if !ok {
                        return Err(err(
                            EX_MANIFEST,
                            format!("{ctx}: {field} \"{v}\" is not 40 or 64 hex characters"),
                        ));
                    }
                }
            }
        }
        "sbom" | "provenance" | "reproducibility" => need_path(check.path.as_deref())?,
        "advisories" => {
            need_path(check.path.as_deref())?;
            if check.max_age_days.unwrap_or(0) == 0 {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: required field 'max_age_days' must be a positive day count"),
                ));
            }
        }
        "profile-digest" => {
            if let Some(sha) = &check.sha256 {
                if !is_sha256_hex(sha) {
                    return Err(err(
                        EX_MANIFEST,
                        format!("{ctx}: sha256 \"{sha}\" is not 64 hex characters"),
                    ));
                }
            }
        }
        "required-files" => {
            if check.paths.is_empty() {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: missing required field 'paths'"),
                ));
            }
            for p in &check.paths {
                if !safe_rel_path(p) {
                    return Err(bad_path(p));
                }
            }
        }
        "required-locales" => {
            if check.locales.is_empty() {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: missing required field 'locales'"),
                ));
            }
        }
        "required-licenses" => {
            if check.licenses.is_empty() {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: missing required field 'licenses'"),
                ));
            }
        }
        "forbidden-binaries" => {
            for magic in &check.forbid_magic {
                if !matches!(magic.as_str(), "elf" | "macho" | "pe") {
                    return Err(err(
                        EX_MANIFEST,
                        format!("{ctx}: forbid_magic \"{magic}\" is unknown — expected elf, macho or pe"),
                    ));
                }
            }
            for prefix in &check.allow_prefixes {
                if prefix.starts_with('/') || prefix.contains("..") {
                    return Err(err(
                        EX_MANIFEST,
                        format!("{ctx}: allow_prefixes entry \"{prefix}\" is not a safe prefix"),
                    ));
                }
            }
            for p in [check.evidence.as_deref(), check.sbom.as_deref()]
                .into_iter()
                .flatten()
            {
                if !safe_rel_path(p) {
                    return Err(bad_path(p));
                }
            }
        }
        _ => {}
    }
    if let Some(p) = check.evidence.as_deref() {
        if !safe_rel_path(p) {
            return Err(bad_path(p));
        }
    }
    if let Some(p) = check.sbom.as_deref() {
        if !safe_rel_path(p) {
            return Err(bad_path(p));
        }
    }
    Ok(())
}

// ----------------------------------------------------------- attestation

/// The inputs of one `tebako bundle attest` run.
#[derive(Debug, Clone)]
pub struct AttestRequest {
    pub source: PathBuf,
    pub checklist: PathBuf,
    pub out: Option<PathBuf>,
    pub archive: bool,
    pub html: bool,
    pub keyid: Option<String>,
    pub key_file: Option<PathBuf>,
    pub pqc_keyid: Option<String>,
    pub pqc_key_file: Option<PathBuf>,
    pub home: PathBuf,
}

/// What `bundle attest` produced.
#[derive(Debug, Clone)]
pub struct AttestOutcome {
    pub dir: PathBuf,
    pub archive: Option<PathBuf>,
    pub checklist_id: String,
    pub checks: usize,
    pub evidence: usize,
    pub keyid: String,
    pub fingerprint: String,
    pub pqc_keyid: Option<String>,
    pub arms: usize,
}

/// One evidence item copied into the certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceItem {
    pub bundle_path: String,
    pub path: String,
    pub role: String,
    pub sha256: String,
    pub size: u64,
}

/// The verified signature-arm / outcome rows and the evaluated checklist
/// row are owned by `tebako-verify::certificate` (the shared completion
/// verification rules).
pub use tebako_verify::certificate::{ArmRow, CheckRow, VerifyOutcome};

struct SignerBinding {
    keyid: String,
    /// The primary key's full fingerprint (the checklist trust-binding
    /// identity, spec 09 §9's primary rule).
    fingerprint: String,
    /// The classical signature's issuer fingerprint (the signing subkey
    /// on a dual-mode key; the primary key otherwise).
    arm_fingerprint: String,
    pqc_keyid: Option<String>,
    /// The PQC signature's issuer fingerprint (the composite subkey).
    pqc_fingerprint: Option<String>,
}

fn resolve_signer(req: &AttestRequest) -> Result<SignerBinding, TebakoError> {
    let press = tebako_pkg::sign::resolve_signing_key(
        req.keyid.as_deref(),
        req.key_file.as_deref(),
        &req.home,
    )
    .map_err(|e| err(EX_SIGNATURE, format!("cannot resolve the signing key: {e}")))?;
    let pqc_press = match (req.pqc_keyid.as_deref(), req.pqc_key_file.as_deref()) {
        (None, None) => None,
        (keyid, key_file) => Some(
            tebako_pkg::sign::resolve_signing_key(keyid, key_file, &req.home).map_err(|e| {
                err(
                    EX_SIGNATURE,
                    format!("cannot resolve the PQC signing key: {e}"),
                )
            })?,
        ),
    };
    let (pqc_keyid, pqc_fingerprint) = match &pqc_press {
        Some(pqc) => {
            let fp = tebako_signer::pqc::pqc_arm_fingerprint(&pqc.secret_key)
                .map_err(|e| err(EX_SIGNATURE, format!("cannot inspect the PQC key: {e}")))?;
            (
                fp.as_ref().map(|_| pqc.keyid_hex()),
                fp.map(|f| f.to_uppercase()),
            )
        }
        None => {
            let fp = tebako_signer::pqc::pqc_arm_fingerprint(&press.secret_key)
                .map_err(|e| err(EX_SIGNATURE, format!("cannot inspect the signing key: {e}")))?;
            let fingerprint = fp.map(|f| f.to_uppercase());
            let keyid = fingerprint.as_ref().map(|_| press.keyid_hex());
            (keyid, fingerprint)
        }
    };
    let arm_fingerprint = tebako_signer::pqc::classical_arm_fingerprint(&press.secret_key)
        .map_err(|e| err(EX_SIGNATURE, format!("cannot inspect the signing key: {e}")))?
        .unwrap_or_else(|| press.fingerprint.clone())
        .to_uppercase();
    Ok(SignerBinding {
        keyid: press.keyid_hex(),
        fingerprint: press.fingerprint.to_uppercase(),
        arm_fingerprint,
        pqc_keyid,
        pqc_fingerprint,
    })
}

struct EvalContext<'a> {
    root: &'a Path,
    verified: &'a bundle::Verified,
    signer: &'a SignerBinding,
    today: i64,
    evidence: BTreeMap<String, EvidenceItem>,
}

impl<'a> EvalContext<'a> {
    fn add_evidence(
        &mut self,
        bundle_path: &str,
        role: &str,
        outcome: &mut Vec<String>,
    ) -> Result<EvidenceItem, TebakoError> {
        if let Some(existing) = self.evidence.get(bundle_path) {
            outcome.push(existing.path.clone());
            return Ok(existing.clone());
        }
        if !safe_rel_path(bundle_path) {
            return Err(err(
                EX_MANIFEST,
                format!("evidence path \"{bundle_path}\" is not a safe bundle-relative path"),
            ));
        }
        let path = self.root.join(bundle_path);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            err(
                EX_COMPLETION,
                format!("evidence-missing: {bundle_path} is not present in the bundle ({e})"),
            )
        })?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err(err(
                EX_COMPLETION,
                format!("evidence-missing: {bundle_path} is not a regular file in the bundle"),
            ));
        }
        let bytes = std::fs::read(&path)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))?;
        let item = EvidenceItem {
            bundle_path: bundle_path.to_string(),
            path: format!("{EVIDENCE_PREFIX}{bundle_path}"),
            role: role.to_string(),
            sha256: tebako_resolve::sha256_hex(&bytes),
            size: bytes.len() as u64,
        };
        self.evidence.insert(bundle_path.to_string(), item.clone());
        outcome.push(item.path.clone());
        Ok(item)
    }
}

fn eval_check(spec: &CheckSpec, ctx: &mut EvalContext<'_>) -> CheckRow {
    let mut ev: Vec<String> = Vec::new();
    let result: Result<String, (String, String)> = (|| match spec.kind.as_str() {
        "bundle-integrity" => {
            let r = &ctx.verified.report;
            Ok(format!(
                "{} files verified against BUNDLE.files.yaml; payload {} {}; {} runtime(s)",
                r.files, r.payload, r.version, r.runtimes
            ))
        }
        "signature-arms" => {
            let mut missing: Vec<String> = Vec::new();
            for arm in &spec.arms {
                match arm.as_str() {
                    "classical" if ctx.signer.keyid.is_empty() => missing.push("classical".into()),
                    "pqc" if ctx.signer.pqc_keyid.is_none() => missing.push("pqc".into()),
                    _ => {}
                }
            }
            if !missing.is_empty() {
                return Err((
                    "signature-arm-unavailable".to_string(),
                    format!(
                        "the signing key cannot serve the required arm(s): {} (use a dual-mode composite key or --pqc-key)",
                        missing.join(", ")
                    ),
                ));
            }
            Ok(format!(
                "required arms [{}] are served by the signing key",
                spec.arms.join(", ")
            ))
        }
        "trust-binding" => {
            if let Some(want) = &spec.keyid {
                if !want.eq_ignore_ascii_case(&ctx.signer.keyid) {
                    return Err((
                        "trust-keyid-mismatch".to_string(),
                        format!(
                            "signer keyid is {}, the checklist pins {}",
                            ctx.signer.keyid,
                            want.to_ascii_lowercase()
                        ),
                    ));
                }
            }
            if let Some(want) = &spec.fingerprint {
                if !want.eq_ignore_ascii_case(&ctx.signer.fingerprint) {
                    return Err((
                        "trust-fingerprint-mismatch".to_string(),
                        format!(
                            "signer fingerprint is {}, the checklist pins {}",
                            ctx.signer.fingerprint,
                            want.to_ascii_uppercase()
                        ),
                    ));
                }
            }
            if let Some(want) = &spec.pqc_keyid {
                match &ctx.signer.pqc_keyid {
                    Some(k) if k.eq_ignore_ascii_case(want) => {}
                    other => {
                        return Err((
                            "trust-pqc-keyid-mismatch".to_string(),
                            format!(
                                "PQC signer keyid is {}, the checklist pins {}",
                                other.as_deref().unwrap_or("absent"),
                                want.to_ascii_lowercase()
                            ),
                        ))
                    }
                }
            }
            if let Some(want) = &spec.pqc_fingerprint {
                match &ctx.signer.pqc_fingerprint {
                    Some(fp) if fp.eq_ignore_ascii_case(want) => {}
                    other => {
                        return Err((
                            "trust-pqc-fingerprint-mismatch".to_string(),
                            format!(
                                "PQC signer fingerprint is {}, the checklist pins {}",
                                other.as_deref().unwrap_or("absent"),
                                want.to_ascii_uppercase()
                            ),
                        ))
                    }
                }
            }
            let root = if tebako_signer::is_embedded_root(&ctx.signer.fingerprint) {
                "embedded-root"
            } else {
                "operator-key"
            };
            Ok(format!(
                "classical keyid {} fingerprint {} ({}); pqc {} {}",
                ctx.signer.keyid,
                ctx.signer.fingerprint,
                root,
                ctx.signer.pqc_keyid.as_deref().unwrap_or("absent"),
                ctx.signer.pqc_fingerprint.as_deref().unwrap_or("absent")
            ))
        }
        "sbom" => {
            let path = spec.path.as_deref().unwrap();
            let item = match ctx.add_evidence(path, "sbom", &mut ev) {
                Ok(i) => i,
                Err(e) => return Err((finding_token(&e).to_string(), e.message)),
            };
            let text = match read_text(&ctx.root.join(path)) {
                Ok(t) => t,
                Err(e) => return Err(("sbom-unreadable".to_string(), e.message)),
            };
            let doc = match tebako_json::parse(&text) {
                Ok(d) => d,
                Err(e) => {
                    return Err((
                        "sbom-malformed".to_string(),
                        format!("{path} is not valid JSON: {e}"),
                    ))
                }
            };
            let format = doc.find("bomFormat").and_then(Value::as_string);
            if format.as_deref() != Some("CycloneDX") {
                return Err((
                    "sbom-malformed".to_string(),
                    format!("{path} is not a CycloneDX document (bomFormat)"),
                ));
            }
            if doc.find("specVersion").and_then(Value::as_string).is_none() {
                return Err((
                    "sbom-malformed".to_string(),
                    format!("{path} carries no specVersion"),
                ));
            }
            let components = doc
                .find("components")
                .and_then(|v| match v {
                    Value::Array(items) => Some(items.len()),
                    _ => None,
                })
                .unwrap_or(0);
            let subject = doc
                .find("metadata")
                .and_then(|m| m.find("component"))
                .and_then(|c| c.find("name"))
                .and_then(Value::as_string)
                .unwrap_or_default();
            Ok(format!(
                "CycloneDX SBOM {path} (sha256 {}, subject {subject}, {components} component(s))",
                item.sha256
            ))
        }
        "advisories" => {
            let path = spec.path.as_deref().unwrap();
            let item = match ctx.add_evidence(path, "advisories", &mut ev) {
                Ok(i) => i,
                Err(e) => return Err((finding_token(&e).to_string(), e.message)),
            };
            let text = match read_text(&ctx.root.join(path)) {
                Ok(t) => t,
                Err(e) => return Err(("advisory-snapshot-unreadable".to_string(), e.message)),
            };
            let ledger = match tebako_advisory::Ledger::from_yaml(&text) {
                Ok(l) => l,
                Err(e) => {
                    return Err((
                        "advisory-snapshot-malformed".to_string(),
                        format!("{path}: {e}"),
                    ))
                }
            };
            let doc: serde_norway::Value = match serde_norway::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    return Err((
                        "advisory-snapshot-malformed".to_string(),
                        format!("{path}: {e}"),
                    ))
                }
            };
            let snapshot = doc
                .get("snapshot_date")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or_default();
            let Some(snapshot_day) = parse_date_days(snapshot) else {
                return Err((
                    "advisory-snapshot-undated".to_string(),
                    format!(
                        "{path} carries no valid top-level snapshot_date (YYYY-MM-DD) — an undated advisory snapshot cannot be age-checked"
                    ),
                ));
            };
            let max_age = spec.max_age_days.unwrap_or(0) as i64;
            let age = ctx.today - snapshot_day;
            if age < 0 {
                return Err((
                    "advisory-snapshot-future".to_string(),
                    format!("{path} snapshot_date {snapshot} is in the future"),
                ));
            }
            if age > max_age {
                return Err((
                    "advisory-snapshot-stale".to_string(),
                    format!(
                        "{path} snapshot_date {snapshot} is {age} day(s) old — the checklist allows at most {max_age}"
                    ),
                ));
            }
            Ok(format!(
                "advisory snapshot {path} (sha256 {}, {} entry(ies), dated {snapshot}, {age} day(s) old <= {max_age})",
                item.sha256,
                ledger.entries.len()
            ))
        }
        "provenance" => {
            let path = spec.path.as_deref().unwrap();
            let item = match ctx.add_evidence(path, "provenance", &mut ev) {
                Ok(i) => i,
                Err(e) => return Err((finding_token(&e).to_string(), e.message)),
            };
            let text = match read_text(&ctx.root.join(path)) {
                Ok(t) => t,
                Err(e) => return Err(("provenance-unreadable".to_string(), e.message)),
            };
            let doc = match tebako_json::parse(&text) {
                Ok(d) => d,
                Err(e) => {
                    return Err((
                        "provenance-malformed".to_string(),
                        format!("{path} is not valid JSON: {e}"),
                    ))
                }
            };
            match crate::compliance::validate_provenance(&doc, EX_COMPLETION, path) {
                Ok(digests) => Ok(format!(
                    "in-toto/SLSA provenance {path} (sha256 {}, {} subject(s))",
                    item.sha256,
                    digests.len()
                )),
                Err(e) => Err(("provenance-malformed".to_string(), e.message)),
            }
        }
        "reproducibility" => {
            let path = spec.path.as_deref().unwrap();
            let item = match ctx.add_evidence(path, "reproducibility", &mut ev) {
                Ok(i) => i,
                Err(e) => return Err((finding_token(&e).to_string(), e.message)),
            };
            let text = match read_text(&ctx.root.join(path)) {
                Ok(t) => t,
                Err(e) => return Err(("reproducibility-unreadable".to_string(), e.message)),
            };
            let doc = match tebako_json::parse(&text) {
                Ok(d) => d,
                Err(e) => {
                    return Err((
                        "reproducibility-malformed".to_string(),
                        format!("{path} is not valid JSON: {e}"),
                    ))
                }
            };
            let verdict_pass = doc
                .find("result")
                .and_then(|r| r.find("status"))
                .and_then(Value::as_string)
                .map(|st| st == "pass")
                .unwrap_or(false)
                || doc
                    .find("status")
                    .and_then(Value::as_string)
                    .map(|st| st == "pass")
                    .unwrap_or(false)
                || doc
                    .find("verdict")
                    .and_then(Value::as_string)
                    .map(|v| v == "reproduced" || v == "pass" || v == "reproducible")
                    .unwrap_or(false);
            if !verdict_pass {
                return Err((
                    "reproducibility-failed".to_string(),
                    format!("{path} carries no passing reproducibility verdict"),
                ));
            }
            Ok(format!(
                "reproducibility verdict {path} passed (sha256 {})",
                item.sha256
            ))
        }
        "profile-digest" => {
            let Some(profile) = ctx.verified.manifest.profile.as_ref() else {
                return Err((
                    "profile-missing".to_string(),
                    "the bundle carries no applied configuration profile".to_string(),
                ));
            };
            if let Some(want) = &spec.sha256 {
                if !want.eq_ignore_ascii_case(&profile.sha256) {
                    return Err((
                        "profile-digest-mismatch".to_string(),
                        format!(
                            "the bundle's profile digest is {}, the checklist pins {}",
                            profile.sha256,
                            want.to_ascii_lowercase()
                        ),
                    ));
                }
            }
            if let Err(e) = ctx.add_evidence(&profile.path, "profile", &mut ev) {
                return Err((finding_token(&e).to_string(), e.message));
            }
            Ok(format!(
                "profile {} sha256 {} at {}",
                profile.id, profile.sha256, profile.path
            ))
        }
        "jail-policy" => {
            let cfg = match tebako_shim::config::load_config(&ctx.root.join("home")) {
                Ok(c) => c,
                Err(e) => return Err(("jail-config-unreadable".to_string(), e.message)),
            };
            let Some(jail) = cfg.jail else {
                return Err((
                    "jail-default-missing".to_string(),
                    "the bundle's config.yaml declares no jail default".to_string(),
                ));
            };
            let require_deny = spec.require_deny_default.unwrap_or(true);
            if require_deny && jail.default_open {
                return Err((
                    "jail-default-open".to_string(),
                    "the bundle's jail default is open — the checklist requires default: deny"
                        .to_string(),
                ));
            }
            if let Err(e) = ctx.add_evidence("home/config.yaml", "config", &mut ev) {
                return Err((finding_token(&e).to_string(), e.message));
            }
            Ok(format!("jail default {}", jail.to_env_spec(&[])))
        }
        "required-files" => {
            for path in &spec.paths {
                if let Err(e) = ctx.add_evidence(path, "required-file", &mut ev) {
                    return Err((
                        "required-file-missing".to_string(),
                        format!("{path}: {}", e.message),
                    ));
                }
            }
            Ok(format!(
                "{} required file(s) present: {}",
                spec.paths.len(),
                spec.paths.join(", ")
            ))
        }
        "required-locales" => {
            let cfg = match tebako_shim::config::load_config(&ctx.root.join("home")) {
                Ok(c) => c,
                Err(e) => return Err(("locales-config-unreadable".to_string(), e.message)),
            };
            for locale in &spec.locales {
                let declared = ["LANG", "LC_ALL", "LC_MESSAGES"].iter().any(|k| {
                    cfg.environment
                        .get(*k)
                        .map(|v| v == locale || v.split('.').next() == Some(locale.as_str()))
                        .unwrap_or(false)
                });
                let locale_file = ctx
                    .root
                    .join(format!("home/profile/files/locales/{locale}"))
                    .is_file();
                if !declared && !locale_file {
                    return Err((
                        "required-locale-missing".to_string(),
                        format!(
                            "locale {locale} is neither declared in the profile environment (LANG/LC_ALL/LC_MESSAGES) nor staged at home/profile/files/locales/{locale}"
                        ),
                    ));
                }
            }
            Ok(format!(
                "{} required locale(s) present: {}",
                spec.locales.len(),
                spec.locales.join(", ")
            ))
        }
        "required-licenses" => {
            let mut available: BTreeSet<String> = BTreeSet::new();
            if let Some(path) = spec.evidence.as_deref() {
                if let Err(e) = ctx.add_evidence(path, "licenses", &mut ev) {
                    return Err((finding_token(&e).to_string(), e.message));
                }
                let text = match read_text(&ctx.root.join(path)) {
                    Ok(t) => t,
                    Err(e) => return Err(("licenses-unreadable".to_string(), e.message)),
                };
                for line in text.lines() {
                    let line = line.trim();
                    if !line.is_empty() && !line.starts_with('#') {
                        available.insert(line.to_ascii_lowercase());
                    }
                }
            }
            if let Some(sbom_path) = spec.sbom.as_deref() {
                if let Err(e) = ctx.add_evidence(sbom_path, "sbom", &mut ev) {
                    return Err((finding_token(&e).to_string(), e.message));
                }
                if let Ok(text) = read_text(&ctx.root.join(sbom_path)) {
                    if let Ok(doc) = tebako_json::parse(&text) {
                        collect_sbom_licenses(&doc, &mut available);
                    }
                }
            }
            for want in &spec.licenses {
                if !available.contains(&want.to_ascii_lowercase()) {
                    return Err((
                        "required-license-missing".to_string(),
                        format!("license {want} is named by no license evidence or SBOM component"),
                    ));
                }
            }
            Ok(format!(
                "{} required license(s) present: {}",
                spec.licenses.len(),
                spec.licenses.join(", ")
            ))
        }
        "forbidden-binaries" => {
            let mut scanned = 0usize;
            match scan_forbidden_binaries(ctx.root, ctx.root, spec, &mut scanned) {
                Ok(()) => Ok(format!(
                    "scanned {scanned} file(s); no forbidden binary found"
                )),
                Err((token, detail)) => Err((token, detail)),
            }
        }
        other => Err((
            "unknown-check".to_string(),
            format!("unknown check kind '{other}'"),
        )),
    })();
    let (status, finding_token, detail) = match result {
        Ok(detail) => ("pass".to_string(), "ok".to_string(), detail),
        Err((token, detail)) => {
            if spec.required {
                ("fail".to_string(), token, detail)
            } else {
                ("skip".to_string(), token, detail)
            }
        }
    };
    CheckRow {
        kind: spec.kind.clone(),
        required: spec.required,
        status,
        finding: finding_token,
        detail,
        evidence: ev,
    }
}

/// The `token:` prefix of a named error message (the finding vocabulary
/// is the error message's first segment).
fn finding_token(e: &TebakoError) -> &str {
    e.message
        .split_once(':')
        .map(|(t, _)| t.trim())
        .unwrap_or("finding")
}

fn collect_sbom_licenses(doc: &Value, out: &mut BTreeSet<String>) {
    let mut visit = |item: &Value| {
        if let Some(choices) = item.find("licenses").and_then(|v| match v {
            Value::Array(items) => Some(items),
            _ => None,
        }) {
            for choice in choices {
                for key in ["id", "name"] {
                    if let Some(v) = choice
                        .find("license")
                        .and_then(|l| l.find(key))
                        .and_then(Value::as_string)
                    {
                        out.insert(v.to_ascii_lowercase());
                    }
                }
                if let Some(v) = choice.find("expression").and_then(Value::as_string) {
                    out.insert(v.to_ascii_lowercase());
                }
            }
        }
        if let Some(v) = item.find("license").and_then(Value::as_string) {
            out.insert(v.to_ascii_lowercase());
        }
    };
    if let Some(meta) = doc.find("metadata") {
        if let Some(component) = meta.find("component") {
            visit(component);
        }
    }
    if let Some(Value::Array(components)) = doc.find("components") {
        for component in components {
            visit(component);
        }
    }
}

fn magic_matches(bytes: &[u8], magic: &str) -> bool {
    match magic {
        "elf" => bytes.starts_with(b"\x7fELF"),
        "macho" => {
            bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xce])
                || bytes.starts_with(&[0xce, 0xfa, 0xed, 0xfe])
                || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
                || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
                || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
                || bytes.starts_with(&[0xbe, 0xba, 0xfe, 0xca])
        }
        "pe" => {
            if !bytes.starts_with(b"MZ") || bytes.len() < 64 {
                return false;
            }
            let off =
                u32::from_le_bytes([bytes[0x3c], bytes[0x3d], bytes[0x3e], bytes[0x3f]]) as usize;
            off.checked_add(4)
                .map(|end| end <= bytes.len() && bytes[off..].starts_with(b"PE\0\0"))
                .unwrap_or(false)
        }
        _ => false,
    }
}

fn name_denied(name: &str, patterns: &[String]) -> bool {
    for pat in patterns {
        if let Some((pre, suf)) = pat.split_once('*') {
            if name.starts_with(pre) && name.ends_with(suf) {
                return true;
            }
        } else if name == pat {
            return true;
        }
    }
    false
}

fn scan_forbidden_binaries(
    root: &Path,
    dir: &Path,
    spec: &CheckSpec,
    scanned: &mut usize,
) -> Result<(), (String, String)> {
    let magics: Vec<String> = if spec.forbid_magic.is_empty() {
        vec!["elf".to_string(), "macho".to_string(), "pe".to_string()]
    } else {
        spec.forbid_magic.clone()
    };
    let allow: Vec<String> = if spec.allow_prefixes.is_empty() {
        vec![
            "bin/".to_string(),
            "home/runtimes/".to_string(),
            "home/payloads/".to_string(),
        ]
    } else {
        spec.allow_prefixes.clone()
    };
    let read = std::fs::read_dir(dir).map_err(|e| {
        (
            "binary-scan-failed".to_string(),
            format!("cannot read {}: {e}", dir.display()),
        )
    })?;
    let mut children: Vec<_> = read.flatten().collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let path = child.path();
        let meta = std::fs::symlink_metadata(&path).map_err(|e| {
            (
                "binary-scan-failed".to_string(),
                format!("cannot stat {}: {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            scan_forbidden_binaries(root, &path, spec, scanned)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        *scanned += 1;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if name_denied(&name, &spec.deny_names) {
            return Err((
                "forbidden-binary-name".to_string(),
                format!("{rel} matches the checklist's deny_names"),
            ));
        }
        if allow.iter().any(|prefix| rel.starts_with(prefix)) {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| {
            (
                "binary-scan-failed".to_string(),
                format!("cannot read {}: {e}", path.display()),
            )
        })?;
        for magic in &magics {
            if magic_matches(&bytes, magic) {
                return Err((
                    "forbidden-binary".to_string(),
                    format!("{rel} carries a forbidden {magic} binary header outside the allowed prefixes"),
                ));
            }
        }
    }
    Ok(())
}

fn render_completion_txt(
    generated_at: &str,
    checklist: &Checklist,
    verified: &bundle::Verified,
    signer: &SignerBinding,
    rows: &[CheckRow],
    evidence: &[EvidenceItem],
) -> String {
    let mut out = String::new();
    out.push_str("TEBAKO PACKAGE COMPLETION CERTIFICATE\n");
    out.push_str(&format!(
        "completion_certificate_schema: {CERTIFICATE_SCHEMA_VERSION}\n"
    ));
    out.push_str(&format!("generated_at: {generated_at}\n"));
    out.push_str(&format!(
        "generator: tebako {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push('\n');
    out.push_str("BUNDLE\n");
    out.push_str(&format!(
        "  payload: {} {}\n  platform: {}\n  tebako: {}\n  files: {}\n",
        verified.descriptor.payload,
        verified.descriptor.version,
        verified.descriptor.platform,
        verified.descriptor.tebako,
        verified.report.files
    ));
    if let Some(profile) = &verified.manifest.profile {
        out.push_str(&format!(
            "  profile: {} (sha256 {})\n",
            profile.id, profile.sha256
        ));
    } else {
        out.push_str("  profile: none\n");
    }
    out.push('\n');
    out.push_str("CHECKLIST\n");
    out.push_str(&format!(
        "  id: {}\n  sha256: {}\n",
        checklist.id, checklist.sha256
    ));
    out.push('\n');
    out.push_str("CHECKS\n");
    for row in rows {
        out.push_str(&format!(
            "  [{}] {} ({}) — {}\n",
            row.status.to_uppercase(),
            row.kind,
            row.finding,
            row.detail
        ));
    }
    out.push('\n');
    out.push_str("SIGNER\n");
    out.push_str(&format!("  classical keyid: {}\n", signer.keyid));
    out.push_str(&format!(
        "  classical fingerprint: {}\n",
        signer.fingerprint
    ));
    out.push_str(&format!(
        "  pqc keyid: {}\n  pqc fingerprint: {}\n",
        signer.pqc_keyid.as_deref().unwrap_or("absent"),
        signer.pqc_fingerprint.as_deref().unwrap_or("absent")
    ));
    out.push('\n');
    out.push_str("EVIDENCE\n");
    for item in evidence {
        out.push_str(&format!(
            "  {}  {}  ({}, {} bytes)\n",
            item.sha256, item.path, item.role, item.size
        ));
    }
    out.push('\n');
    out.push_str("VERIFY OFFLINE\n");
    out.push_str("  tebako completion verify <this-directory-or-archive>\n");
    out.push_str("  (verifies every sha256 sidecar, every signature arm and the trust binding;\n");
    out.push_str("   pass --anchors <signer-public-key> when the signer key is not in the\n");
    out.push_str("   verifier's trusted keyring)\n");
    out
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

fn render_completion_html(txt: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Tebako package completion certificate</title>\n</head>\n<body>\n<pre>\n{}\n</pre>\n</body>\n</html>\n",
        escape_html(txt)
    )
}

fn sidecar_text(sha256: &str, artifact: &str) -> String {
    let base = artifact.rsplit('/').next().unwrap_or(artifact);
    format!("{sha256}  {base}\n")
}

fn signature_rel(rel: &str, pqc: bool) -> String {
    format!(
        "{SIGNATURES_PREFIX}{rel}{}",
        if pqc { ".pqc.asc" } else { ".asc" }
    )
}

fn move_signature(staging: &Path, rel: &str, pqc: bool) -> Result<(), TebakoError> {
    let suffix = if pqc { ".pqc.asc" } else { ".asc" };
    let src = staging.join(format!("{rel}{suffix}"));
    let dst = staging.join(signature_rel(rel, pqc));
    if !src.is_file() {
        return Err(err(
            EX_SIGNATURE,
            format!(
                "signature-arm-missing: signing did not emit the expected signature file {}",
                src.display()
            ),
        ));
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", parent.display())))?;
    }
    std::fs::rename(&src, &dst).map_err(|e| {
        err(
            EX_IO,
            format!("cannot move {} to {}: {e}", src.display(), dst.display()),
        )
    })
}

fn collect_pack_entries(
    dir: &Path,
    base: &str,
    out: &mut Vec<(String, PathBuf, bool)>,
) -> Result<(), TebakoError> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{base}/{name}");
        let file_type = entry
            .file_type()
            .map_err(|e| err(EX_IO, format!("cannot stat {}: {e}", path.display())))?;
        if file_type.is_dir() {
            out.push((rel.clone(), path.clone(), true));
            collect_pack_entries(&path, &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, path, false));
        } else {
            return Err(err(
                EX_IO,
                format!(
                    "cannot pack {}: only regular files and directories are allowed",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Deterministic tar.gz of the certificate directory (`<out>.tar.gz`),
/// entries sorted, mtime = SOURCE_DATE_EPOCH (0 when unset), uid/gid 0,
/// gzip mtime 0.
fn pack_deterministic(dir: &Path) -> Result<PathBuf, TebakoError> {
    let archive = PathBuf::from(format!("{}.tar.gz", dir.display()));
    let file = std::fs::File::create(&archive)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", archive.display())))?;
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "completion".to_string());
    let mut entries: Vec<(String, PathBuf, bool)> = vec![(base.clone(), dir.to_path_buf(), true)];
    collect_pack_entries(dir, &base, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let epoch = source_date_epoch().unwrap_or(0);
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
                .map_err(|e| err(EX_IO, format!("cannot pack {dir_name}: {e}")))?;
        } else {
            let bytes = std::fs::read(&path)
                .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, &name, bytes.as_slice())
                .map_err(|e| err(EX_IO, format!("cannot pack {name}: {e}")))?;
        }
    }
    let enc = builder
        .into_inner()
        .map_err(|e| err(EX_IO, format!("cannot finish {}: {e}", archive.display())))?;
    enc.finish()
        .map_err(|e| err(EX_IO, format!("cannot finish {}: {e}", archive.display())))?;
    Ok(archive)
}

/// `tebako bundle attest <bundle-dir|archive> --checklist <file.yaml>`
pub fn attest(req: &AttestRequest) -> Result<AttestOutcome, TebakoError> {
    let checklist = Checklist::load(&req.checklist)?;
    let staged = bundle::stage_source(&req.source)?;
    let verified = bundle::verify_root(&staged.root)?;
    let signer = resolve_signer(req)?;
    let out = req.out.clone().unwrap_or_else(|| default_out(&req.source));
    if out.exists() {
        return Err(err(
            EX_USAGE,
            format!(
                "completion certificate output {} already exists — choose an empty path (a certificate is write-once)",
                out.display()
            ),
        ));
    }
    let parent = out
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&parent)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", parent.display())))?;
    let staging = parent.join(format!(
        ".completion-staging-{}-{}",
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", staging.display())))?;
    let result = stage_certificate(req, &checklist, &verified, &staged.root, &signer, &staging);
    match result {
        Ok(meta) => {
            if let Err(e) = std::fs::rename(&staging, &out) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(err(
                    EX_IO,
                    format!(
                        "cannot move the staged certificate into {}: {e}",
                        out.display()
                    ),
                ));
            }
            let archive = if req.archive {
                Some(pack_deterministic(&out)?)
            } else {
                None
            };
            Ok(AttestOutcome {
                dir: out,
                archive,
                checklist_id: checklist.id.clone(),
                checks: meta.checks,
                evidence: meta.evidence,
                keyid: signer.keyid.clone(),
                fingerprint: signer.fingerprint.clone(),
                pqc_keyid: signer.pqc_keyid.clone(),
                arms: meta.arms,
            })
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

fn default_out(source: &Path) -> PathBuf {
    let text = source.to_string_lossy();
    let stem = text
        .strip_suffix(".tar.gz")
        .or_else(|| text.strip_suffix(".tgz"))
        .unwrap_or(&text);
    PathBuf::from(format!("{stem}.completion"))
}

struct CertMeta {
    checks: usize,
    evidence: usize,
    arms: usize,
}

fn stage_certificate(
    req: &AttestRequest,
    checklist: &Checklist,
    verified: &bundle::Verified,
    bundle_root: &Path,
    signer: &SignerBinding,
    staging: &Path,
) -> Result<CertMeta, TebakoError> {
    // Base evidence: the bundle's own identity surfaces always ride the
    // certificate (the descriptor, the integrity manifest, config.yaml,
    // the applied profile).
    let mut ctx = EvalContext {
        root: bundle_root,
        verified,
        signer,
        today: today_days(),
        evidence: BTreeMap::new(),
    };
    let mut base_ev = Vec::new();
    ctx.add_evidence("BUNDLE.yaml", "descriptor", &mut base_ev)?;
    let manifest_rel = verified
        .descriptor
        .manifest
        .clone()
        .unwrap_or_else(|| "BUNDLE.files.yaml".to_string());
    ctx.add_evidence(&manifest_rel, "integrity-manifest", &mut base_ev)?;
    if bundle_root.join("home/config.yaml").is_file() {
        ctx.add_evidence("home/config.yaml", "config", &mut base_ev)?;
    }
    if let Some(p) = &verified.manifest.profile {
        ctx.add_evidence(&p.path, "profile", &mut base_ev)?;
    }

    let mut rows = Vec::new();
    for spec in &checklist.checks {
        rows.push(eval_check(spec, &mut ctx));
    }
    let failed: Vec<&CheckRow> = rows.iter().filter(|r| r.status == "fail").collect();
    if !failed.is_empty() {
        let list: Vec<String> = failed
            .iter()
            .map(|r| format!("{}: {} ({})", r.kind, r.finding, r.detail))
            .collect();
        return Err(err(
            EX_COMPLETION,
            format!(
                "completion checklist '{}' failed {} required check(s): {}",
                checklist.id,
                failed.len(),
                list.join("; ")
            ),
        ));
    }
    // Copy evidence files into the certificate, write per-asset sidecars.
    let evidence: Vec<EvidenceItem> = ctx.evidence.values().cloned().collect();
    for item in &evidence {
        let src = bundle_root.join(&item.bundle_path);
        let dst = staging.join(&item.path);
        let bytes = std::fs::read(&src)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", src.display())))?;
        if tebako_resolve::sha256_hex(&bytes) != item.sha256 {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "evidence-changed: {} changed during attestation",
                    item.bundle_path
                ),
            ));
        }
        write_bytes(&dst, &bytes)?;
        let sidecar = format!("{}.sha256", item.path);
        write_bytes(
            &staging.join(&sidecar),
            sidecar_text(&item.sha256, &item.path).as_bytes(),
        )?;
    }

    let generated_at = rfc3339_now();
    let txt = render_completion_txt(&generated_at, checklist, verified, signer, &rows, &evidence);
    write_bytes(&staging.join(HUMAN_FILE), txt.as_bytes())?;
    let txt_sha = tebako_resolve::sha256_hex(txt.as_bytes());
    write_bytes(
        &staging.join(format!("{HUMAN_FILE}.sha256")),
        sidecar_text(&txt_sha, HUMAN_FILE).as_bytes(),
    )?;
    let mut human_pairs: Vec<(&str, Value)> =
        vec![("path", s(HUMAN_FILE)), ("sha256", s(&txt_sha))];
    if req.html {
        let html = render_completion_html(&txt);
        write_bytes(&staging.join(HTML_FILE), html.as_bytes())?;
        let html_sha = tebako_resolve::sha256_hex(html.as_bytes());
        write_bytes(
            &staging.join(format!("{HTML_FILE}.sha256")),
            sidecar_text(&html_sha, HTML_FILE).as_bytes(),
        )?;
        human_pairs.push((
            "html",
            obj(vec![("path", s(HTML_FILE)), ("sha256", s(&html_sha))]),
        ));
    } else {
        human_pairs.push(("html", Value::Null));
    }

    // The signed-asset set: completion.json, the human summary (+html),
    // every evidence copy, every evidence/human sidecar, and the
    // completion.json sidecar (all fixed paths known before signing).
    let mut targets: Vec<String> = vec![CERT_FILE.to_string(), HUMAN_FILE.to_string()];
    if req.html {
        targets.push(HTML_FILE.to_string());
    }
    for item in &evidence {
        targets.push(item.path.clone());
        targets.push(format!("{}.sha256", item.path));
    }
    targets.push(format!("{HUMAN_FILE}.sha256"));
    if req.html {
        targets.push(format!("{HTML_FILE}.sha256"));
    }
    targets.push(format!("{CERT_FILE}.sha256"));
    targets.sort();
    targets.dedup();

    let mut arms: Vec<(String, String, String, String)> = Vec::new(); // path, arm, keyid, covers
    for rel in &targets {
        arms.push((
            signature_rel(rel, false),
            "classical".to_string(),
            signer.keyid.clone(),
            rel.clone(),
        ));
        if let Some(pqc) = &signer.pqc_keyid {
            arms.push((
                signature_rel(rel, true),
                "pqc".to_string(),
                pqc.clone(),
                rel.clone(),
            ));
        }
    }

    // The manifest's JSON (deterministic order).
    let checklist_arms = checklist.required_arms();
    let tb = checklist.trust_binding();
    let trust_binding = obj(vec![
        (
            "keyid",
            tb.and_then(|c| c.keyid.clone())
                .map(|v| s(&v.to_ascii_lowercase()))
                .unwrap_or(Value::Null),
        ),
        (
            "fingerprint",
            tb.and_then(|c| c.fingerprint.clone())
                .map(|v| s(&v.to_ascii_uppercase()))
                .unwrap_or(Value::Null),
        ),
        (
            "pqc_keyid",
            tb.and_then(|c| c.pqc_keyid.clone())
                .map(|v| s(&v.to_ascii_lowercase()))
                .unwrap_or(Value::Null),
        ),
        (
            "pqc_fingerprint",
            tb.and_then(|c| c.pqc_fingerprint.clone())
                .map(|v| s(&v.to_ascii_uppercase()))
                .unwrap_or(Value::Null),
        ),
    ]);
    let manifest_sha = evidence
        .iter()
        .find(|e| e.bundle_path == manifest_rel)
        .map(|e| e.sha256.clone())
        .unwrap_or_default();
    let descriptor_sha = evidence
        .iter()
        .find(|e| e.bundle_path == "BUNDLE.yaml")
        .map(|e| e.sha256.clone())
        .unwrap_or_default();
    let profile_json = match &verified.manifest.profile {
        Some(p) => obj(vec![("id", s(&p.id)), ("sha256", s(&p.sha256))]),
        None => Value::Null,
    };
    let bundle_json = obj(vec![
        ("payload", s(&verified.descriptor.payload)),
        ("version", s(&verified.descriptor.version)),
        ("platform", s(&verified.descriptor.platform)),
        ("tebako", s(&verified.descriptor.tebako)),
        ("manifest_sha256", s(&manifest_sha)),
        ("descriptor_sha256", s(&descriptor_sha)),
        ("files", jnum(verified.report.files as u64)),
        ("profile", profile_json),
    ]);
    let signer_json = obj(vec![
        ("keyid", s(&signer.keyid)),
        ("fingerprint", s(&signer.fingerprint)),
        ("arm_fingerprint", s(&signer.arm_fingerprint)),
        (
            "pqc_keyid",
            signer.pqc_keyid.as_deref().map(s).unwrap_or(Value::Null),
        ),
        (
            "pqc_fingerprint",
            signer
                .pqc_fingerprint
                .as_deref()
                .map(s)
                .unwrap_or(Value::Null),
        ),
    ]);
    let checks_json = Value::Array(
        rows.iter()
            .map(|row| {
                obj(vec![
                    ("kind", s(&row.kind)),
                    ("required", Value::Bool(row.required)),
                    ("status", s(&row.status)),
                    ("finding", s(&row.finding)),
                    ("detail", s(&row.detail)),
                    (
                        "evidence",
                        Value::Array(row.evidence.iter().map(|e| s(e)).collect()),
                    ),
                ])
            })
            .collect(),
    );
    let evidence_json = Value::Array(
        evidence
            .iter()
            .map(|item| {
                obj(vec![
                    ("path", s(&item.path)),
                    ("bundle_path", s(&item.bundle_path)),
                    ("role", s(&item.role)),
                    ("sha256", s(&item.sha256)),
                    ("size", jnum(item.size)),
                    ("sidecar", s(&format!("{}.sha256", item.path))),
                ])
            })
            .collect(),
    );
    let arms_json = Value::Array(
        arms.iter()
            .map(|(path, arm, keyid, covers)| {
                obj(vec![
                    ("path", s(path)),
                    ("arm", s(arm)),
                    ("keyid", s(keyid)),
                    ("covers", s(covers)),
                ])
            })
            .collect(),
    );
    let mut sidecars_json: Vec<Value> = Vec::new();
    for item in &evidence {
        sidecars_json.push(obj(vec![
            ("path", s(&format!("{}.sha256", item.path))),
            ("artifact", s(&item.path)),
            ("sha256", s(&item.sha256)),
        ]));
    }
    sidecars_json.push(obj(vec![
        ("path", s(&format!("{HUMAN_FILE}.sha256"))),
        ("artifact", s(HUMAN_FILE)),
        ("sha256", s(&txt_sha)),
    ]));
    if req.html {
        let html_bytes = std::fs::read(staging.join(HTML_FILE))
            .map_err(|e| err(EX_IO, format!("cannot read {HTML_FILE}: {e}")))?;
        sidecars_json.push(obj(vec![
            ("path", s(&format!("{HTML_FILE}.sha256"))),
            ("artifact", s(HTML_FILE)),
            ("sha256", s(&tebako_resolve::sha256_hex(&html_bytes))),
        ]));
    }

    let manifest = obj(vec![
        (
            "completion_certificate_schema",
            jnum(CERTIFICATE_SCHEMA_VERSION),
        ),
        ("generated_at", s(&generated_at)),
        (
            "generator",
            obj(vec![
                ("name", s("tebako")),
                ("version", s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        (
            "checklist",
            obj(vec![
                ("id", s(&checklist.id)),
                ("sha256", s(&checklist.sha256)),
                (
                    "required_arms",
                    Value::Array(checklist_arms.iter().map(|a| s(a)).collect()),
                ),
                ("trust_binding", trust_binding),
            ]),
        ),
        ("bundle", bundle_json),
        ("signer", signer_json),
        ("checks", checks_json),
        ("evidence", evidence_json),
        ("human", obj(human_pairs)),
        (
            "signatures",
            obj(vec![
                ("arms", arms_json),
                ("sidecars", Value::Array(sidecars_json)),
            ]),
        ),
        ("signed", Value::Bool(true)),
    ]);
    let manifest_path = staging.join(CERT_FILE);
    write_json(&manifest_path, &manifest)?;
    let cert_bytes = std::fs::read(&manifest_path)
        .map_err(|e| err(EX_IO, format!("cannot read {CERT_FILE}: {e}")))?;
    let cert_sha = tebako_resolve::sha256_hex(&cert_bytes);
    write_bytes(
        &staging.join(format!("{CERT_FILE}.sha256")),
        sidecar_text(&cert_sha, CERT_FILE).as_bytes(),
    )?;

    // Sign every target through the one signing lane (tebako-pkg::sign),
    // then move the arms into signatures/.
    let to_sign: Vec<PathBuf> = targets.iter().map(|rel| staging.join(rel)).collect();
    let outcome = tebako_pkg::sign::sign_files(
        &req.home,
        &tebako_pkg::sign::SignSpec {
            keyid: req.keyid.as_deref(),
            key_file: req.key_file.as_deref(),
            pqc_keyid: req.pqc_keyid.as_deref(),
            pqc_key_file: req.pqc_key_file.as_deref(),
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: &to_sign,
        },
    )
    .map_err(|e| err(EX_SIGNATURE, format!("signing failed: {e}")))?;
    if signer.pqc_keyid.is_some() && outcome.pqc_keyid.is_none() {
        return Err(err(
            EX_SIGNATURE,
            "signature-arm-missing: the PQC signing key was resolved but no PQC arm was emitted",
        ));
    }
    for rel in &targets {
        move_signature(staging, rel, false)?;
        if signer.pqc_keyid.is_some() {
            move_signature(staging, rel, true)?;
        }
    }
    Ok(CertMeta {
        checks: rows.len(),
        evidence: evidence.len(),
        arms: arms.len(),
    })
}

// ----------------------------------------------------------- verification

/// The inputs of one `tebako completion verify` run.
#[derive(Debug, Clone)]
pub struct VerifyRequest {
    pub target: PathBuf,
    pub home: PathBuf,
    pub anchors: Vec<PathBuf>,
}

fn build_keyring(home: &Path, anchors: &[PathBuf]) -> Result<Vec<u8>, TebakoError> {
    let mut ring = tebako_signer::verification_keyring(home)
        .map_err(|e| err(EX_TRUST, format!("cannot load the trusted keyring: {e}")))?;
    for anchor in anchors {
        let meta = std::fs::symlink_metadata(anchor).map_err(|e| {
            err(
                EX_IO,
                format!("cannot read anchor {}: {e}", anchor.display()),
            )
        })?;
        let files: Vec<PathBuf> = if meta.is_dir() {
            let mut list: Vec<PathBuf> = std::fs::read_dir(anchor)
                .map_err(|e| {
                    err(
                        EX_IO,
                        format!("cannot list anchors {}: {e}", anchor.display()),
                    )
                })?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect();
            list.sort();
            list
        } else {
            vec![anchor.clone()]
        };
        for file in files {
            let bytes = std::fs::read(&file)
                .map_err(|e| err(EX_IO, format!("cannot read anchor {}: {e}", file.display())))?;
            let binary = tebako_signer::public_key_binary(&bytes).map_err(|e| {
                err(
                    EX_MANIFEST,
                    format!("anchor {} is not a usable public key: {e}", file.display()),
                )
            })?;
            ring.extend_from_slice(&binary);
        }
    }
    Ok(ring)
}

/// `tebako completion verify <certificate-dir|archive> [--anchors ...]` —
/// strictly offline re-verification of a completion certificate. The
/// verification rules live in `tebako-verify::certificate` (shared with
/// the standalone `tebako-verify` binary); the CLI supplies the librnp
/// engine and the store + anchors keyring.
pub fn verify(req: &VerifyRequest) -> Result<VerifyOutcome, TebakoError> {
    let keyring = build_keyring(&req.home, &req.anchors)?;
    tebako_verify::certificate::verify(
        &req.target,
        &tebako_verify::sig::StaticKeyring(keyring),
        &crate::rnp_verify::RnpVerifier,
    )
    .map_err(TebakoError::from)
}

// ----------------------------------------------------------------- CLI

fn value_of<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, TebakoError> {
    let value = args.get(*i + 1).ok_or_else(|| {
        err(
            EX_USAGE,
            format!("option '{flag}' requires a value\n{USAGE_ATTEST}"),
        )
    })?;
    *i += 1;
    Ok(value.as_str())
}

fn parse_attest_args(args: &[String]) -> Result<AttestRequest, TebakoError> {
    let mut source: Option<String> = None;
    let mut checklist: Option<String> = None;
    let mut out: Option<String> = None;
    let mut archive = false;
    let mut html = false;
    let mut keyid: Option<String> = None;
    let mut key_file: Option<String> = None;
    let mut pqc_keyid: Option<String> = None;
    let mut pqc_key_file: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--checklist" | "--out" | "--archive" | "--key" | "--key-file" | "--pqc-key"
            | "--pqc-key-file" => {
                let flag = args[i].as_str();
                let value = value_of(args, &mut i, flag)?;
                match flag {
                    "--checklist" => checklist = Some(value.to_string()),
                    "--out" => out = Some(value.to_string()),
                    "--archive" => {
                        if value != "tar.gz" && value != "tgz" {
                            return Err(err(
                                EX_USAGE,
                                format!(
                                    "unknown --archive format \"{value}\" — expected `tar.gz`\n{USAGE_ATTEST}"
                                ),
                            ));
                        }
                        archive = true;
                    }
                    "--key" => keyid = Some(value.to_string()),
                    "--key-file" => key_file = Some(value.to_string()),
                    "--pqc-key" => pqc_keyid = Some(value.to_string()),
                    _ => pqc_key_file = Some(value.to_string()),
                }
            }
            "--html" => html = true,
            other if source.is_none() && !other.starts_with('-') => {
                source = Some(other.to_string())
            }
            _ => return Err(err(EX_USAGE, USAGE_ATTEST)),
        }
        i += 1;
    }
    let (Some(source), Some(checklist)) = (source, checklist) else {
        return Err(err(
            EX_USAGE,
            format!(
                "bundle attest needs a bundle source and --checklist <file.yaml>\n{USAGE_ATTEST}"
            ),
        ));
    };
    if pqc_keyid.is_some() || pqc_key_file.is_some() {
        // A PQC arm always rides a classical arm too.
        if keyid.is_none() && key_file.is_none() {
            return Err(err(
                EX_USAGE,
                format!("--pqc-key/--pqc-key-file requires --key or --key-file\n{USAGE_ATTEST}"),
            ));
        }
    }
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env).map_err(|e| err(EX_IO, e.message))?;
    Ok(AttestRequest {
        source: PathBuf::from(source),
        checklist: PathBuf::from(checklist),
        out: out.map(PathBuf::from),
        archive,
        html,
        keyid,
        key_file: key_file.map(PathBuf::from),
        pqc_keyid,
        pqc_key_file: pqc_key_file.map(PathBuf::from),
        home,
    })
}

fn parse_verify_args(args: &[String]) -> Result<VerifyRequest, TebakoError> {
    let mut target: Option<String> = None;
    let mut anchors: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--anchors" | "--anchor" => {
                let value = value_of(args, &mut i, "--anchors")?;
                anchors.push(PathBuf::from(value));
            }
            "--json" => {}
            other if target.is_none() && !other.starts_with('-') => {
                target = Some(other.to_string())
            }
            _ => return Err(err(EX_USAGE, USAGE_VERIFY)),
        }
        i += 1;
    }
    let Some(target) = target else {
        return Err(err(EX_USAGE, USAGE_VERIFY));
    };
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env).map_err(|e| err(EX_IO, e.message))?;
    Ok(VerifyRequest {
        target: PathBuf::from(target),
        home,
        anchors,
    })
}

/// `tebako bundle attest ...` CLI surface.
pub fn run_attest(args: &[String]) -> Result<(), TebakoError> {
    let req = parse_attest_args(args)?;
    let outcome = attest(&req)?;
    println!(
        "attested — checklist {} ({} check(s), {} evidence file(s)), signer {} ({}){}",
        outcome.checklist_id,
        outcome.checks,
        outcome.evidence,
        outcome.keyid,
        &outcome.fingerprint[..outcome.fingerprint.len().min(16)],
        match &outcome.pqc_keyid {
            Some(k) => format!(" + pqc {k}"),
            None => String::new(),
        }
    );
    println!("  certificate {}", outcome.dir.display());
    println!("  signature arms {}", outcome.arms);
    if let Some(archive) = &outcome.archive {
        println!("  archive {}", archive.display());
    }
    println!(
        "  verify offline: tebako completion verify {}",
        outcome.dir.display()
    );
    Ok(())
}

/// `tebako completion verify ...` CLI surface.
pub fn run_verify(args: &[String]) -> Result<(), TebakoError> {
    let json = args.iter().any(|a| a == "--json");
    let req = parse_verify_args(args)?;
    let outcome = verify(&req)?;
    if json {
        let mut text = tebako_json::to_string(&outcome.to_json());
        text.push('\n');
        print!("{text}");
    } else {
        println!("{}", outcome.summary());
        for row in &outcome.checks {
            println!(
                "  [{}] {} ({}) — {}",
                row.status.to_uppercase(),
                row.kind,
                row.finding,
                row.detail
            );
        }
    }
    Ok(())
}
