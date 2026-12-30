//! `certificate` — the offline verifier of a package **completion
//! certificate**: the receiving-side attestation that the government /
//! air-gap checklist was run against a delivered bundle.
//!
//! Layout (directory, or a deterministic `tar.gz` of one):
//!
//! ```text
//! <certificate>/
//!   completion.json      the schema-versioned certificate document
//!   <evidence files>     every file listed in completion.json `evidence`
//!   signatures/
//!     <path>.asc         classical detached arm over completion.json,
//!                        each evidence file and each sidecar
//!     <path>.pqc.asc     PQC arm (ML-DSA-65+Ed25519) when declared
//!     <name>.sha256      optional per-asset sidecars
//! ```
//!
//! `completion.json` (canonical key set; additive-only evolution):
//!
//! | key | type | meaning |
//! |---|---|---|
//! | `completion_certificate_schema` | int | 1 forever; anything else is refused (65) |
//! | `generated_at` | string | RFC 3339 creation stamp |
//! | `generator` | `{name, version}` | the producing tool |
//! | `bundle` | `{payload, version, platform, sha256?}` | the attested bundle identity |
//! | `checklist` | `{id, sha256}` | the checklist that was run |
//! | `verdict` | `"pass"` | the aggregate verdict (anything else is refused, 65) |
//! | `checks` | `[{id, status, detail}]` | every checklist item; every status MUST be `pass` |
//! | `evidence` | `[{path, sha256, size?, role?}]` | files carried in the certificate |
//! | `signed` | bool | whether signature arms were emitted |
//! | `signer` | `{keyid, pqc_keyid?}` or null | the signer identities |
//! | `arms` | `[{arm, covers, path, keyid}]` | the declared signature arms |
//! | `sidecars` | `[{path, artifact, sha256}]` (optional) | per-asset `.sha256` sidecars |
//!
//! Verification is strictly offline: every evidence digest, sidecar and
//! signature arm is checked against the trusted key set; a missing or
//! unexpected file, a digest mismatch, an incomplete arm set or a
//! tampered signature fails closed with a named code and finding.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::bundle::{walk_tree, TreeKind};
use crate::error::{VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_SIGNATURE, EX_USAGE};
use crate::sig::{KeyringSource, SigVerdict, SignatureVerifier};

/// The certificate schema version this verifier speaks.
pub const CERTIFICATE_SCHEMA_VERSION: u64 = 1;

/// The certificate document's file name.
pub const CERTIFICATE_FILE: &str = "completion.json";

const USAGE: &str =
    "usage: tebako-verify certificate <dir|archive> [--anchors <file|dir>] [--json]";

fn err(code: i32, message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, code)
}

fn finding(code: i32, path: &str, finding: &str, detail: impl AsRef<str>) -> VerifyError {
    VerifyError::finding(code, path, finding, detail)
}

fn get_string(v: &Value, key: &str, code: i32, ctx: &str) -> Result<String, VerifyError> {
    v.find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(code, format!("{ctx}: missing string field '{key}'")))
}

fn get_array<'a>(
    v: &'a Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<&'a Vec<Value>, VerifyError> {
    match v.find(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(err(code, format!("{ctx}: missing array field '{key}'"))),
    }
}

fn get_u64(v: &Value, key: &str, code: i32, ctx: &str) -> Result<u64, VerifyError> {
    v.find(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| err(code, format!("{ctx}: missing integer field '{key}'")))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_keyid_hex(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn safe_rel_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The success summary of a verified completion certificate.
#[derive(Debug, Clone)]
pub struct CertificateReport {
    pub root: PathBuf,
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub checklist_id: String,
    pub checklist_sha256: String,
    pub checks: usize,
    pub evidence_files: usize,
    pub sidecars: usize,
    pub signature_arms: usize,
    pub signatures_verified: usize,
    pub signed: bool,
    pub signer_keyid: Option<String>,
    pub signer_pqc_keyid: Option<String>,
}

impl CertificateReport {
    pub fn to_json(&self) -> Value {
        let opt = |v: &Option<String>| match v {
            Some(s) => Value::String(s.clone()),
            None => Value::Null,
        };
        Value::Object(vec![
            ("payload".to_string(), Value::String(self.payload.clone())),
            ("version".to_string(), Value::String(self.version.clone())),
            ("platform".to_string(), Value::String(self.platform.clone())),
            (
                "checklist_id".to_string(),
                Value::String(self.checklist_id.clone()),
            ),
            (
                "checklist_sha256".to_string(),
                Value::String(self.checklist_sha256.clone()),
            ),
            ("checks".to_string(), Value::Number(self.checks.to_string())),
            (
                "evidence_files".to_string(),
                Value::Number(self.evidence_files.to_string()),
            ),
            (
                "sidecars".to_string(),
                Value::Number(self.sidecars.to_string()),
            ),
            (
                "signature_arms".to_string(),
                Value::Number(self.signature_arms.to_string()),
            ),
            (
                "signatures_verified".to_string(),
                Value::Number(self.signatures_verified.to_string()),
            ),
            ("signed".to_string(), Value::Bool(self.signed)),
            ("signer_keyid".to_string(), opt(&self.signer_keyid)),
            ("signer_pqc_keyid".to_string(), opt(&self.signer_pqc_keyid)),
        ])
    }
}

struct EvidenceEntry {
    path: String,
    sha256: String,
}

struct SidecarEntry {
    path: String,
}

struct ArmEntry {
    arm: String,
    covers: String,
    path: String,
    keyid: String,
}

/// Extract a `tar.gz` certificate archive to a temp dir (path-traversal
/// safe — the same extraction the bundle verifier uses) and return the
/// root holding `completion.json`.
fn unpack_archive(archive: &Path) -> Result<(PathBuf, tempfile::TempDir), VerifyError> {
    let temp = tempfile::Builder::new()
        .prefix("tebako-verify-certificate-")
        .tempdir()
        .map_err(|e| err(EX_IO, format!("cannot create a temp dir: {e}")))?;
    crate::archive::extract_tar_gz_safely(archive, temp.path(), crate::archive::Symlinks::Refuse)?;
    let root = locate_root(temp.path())?;
    Ok((root, temp))
}

fn locate_root(dir: &Path) -> Result<PathBuf, VerifyError> {
    if dir.join(CERTIFICATE_FILE).is_file() {
        return Ok(dir.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?;
    let mut candidates = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.is_dir() && path.join(CERTIFICATE_FILE).is_file() {
            candidates.push(path);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(err(
            EX_MANIFEST,
            format!(
                "{} does not contain a completion certificate (no {CERTIFICATE_FILE} at the root or inside a single top-level directory)",
                dir.display()
            ),
        )),
    }
}

/// `tebako-verify certificate <dir|archive>` — verify a package
/// completion certificate offline.
pub fn verify(
    target: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<CertificateReport, VerifyError> {
    let meta = std::fs::symlink_metadata(target)
        .map_err(|e| err(EX_IO, format!("{}: cannot access: {e}", target.display())))?;
    let (_temp, root) = if meta.is_dir() && !meta.file_type().is_symlink() {
        (None, target.to_path_buf())
    } else if meta.is_file() {
        let (root, temp) = unpack_archive(target)?;
        (Some(temp), root)
    } else {
        return Err(err(
            EX_USAGE,
            format!(
                "{} is neither a certificate directory nor a .tar.gz archive\n{USAGE}",
                target.display()
            ),
        ));
    };
    verify_dir(&root, keyring, verifier)
}

/// Verify an already-materialized certificate directory.
pub fn verify_dir(
    root: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<CertificateReport, VerifyError> {
    let manifest_path = root.join(CERTIFICATE_FILE);
    if !manifest_path.is_file() {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{}: {CERTIFICATE_FILE} is missing — not a completion certificate",
                root.display()
            ),
        ));
    }
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read {}: {e}", manifest_path.display()),
        )
    })?;
    let doc = tebako_json::parse(&text).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("{CERTIFICATE_FILE}: cannot parse: {e}"),
        )
    })?;
    verify_document(&doc, root, keyring, verifier)
}

fn verify_document(
    doc: &Value,
    root: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<CertificateReport, VerifyError> {
    let ctx = CERTIFICATE_FILE;
    let schema = get_u64(doc, "completion_certificate_schema", EX_MANIFEST, ctx)?;
    if schema != CERTIFICATE_SCHEMA_VERSION {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{ctx}: completion_certificate_schema is {schema} — this verifier reads {CERTIFICATE_SCHEMA_VERSION}"
            ),
        ));
    }
    let generated_at = get_string(doc, "generated_at", EX_MANIFEST, ctx)?;
    if generated_at.trim().is_empty() {
        return Err(err(EX_MANIFEST, format!("{ctx}: generated_at is empty")));
    }
    let generator = doc.find("generator").ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{ctx}: missing object field 'generator'"),
        )
    })?;
    let _generator_name = get_string(generator, "name", EX_MANIFEST, "generator")?;
    let _generator_version = get_string(generator, "version", EX_MANIFEST, "generator")?;

    let bundle = doc
        .find("bundle")
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing object field 'bundle'")))?;
    let payload = get_string(bundle, "payload", EX_MANIFEST, "bundle")?;
    let version = get_string(bundle, "version", EX_MANIFEST, "bundle")?;
    let platform = get_string(bundle, "platform", EX_MANIFEST, "bundle")?;
    if payload.trim().is_empty() || version.trim().is_empty() || platform.trim().is_empty() {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: bundle identity carries an empty field"),
        ));
    }
    if let Some(sha) = bundle.find("sha256") {
        let sha = sha.as_string().ok_or_else(|| {
            err(
                EX_MANIFEST,
                format!("{ctx}: bundle.sha256 must be a string"),
            )
        })?;
        if !is_sha256_hex(&sha) {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: bundle.sha256 is not a 64-hex sha256"),
            ));
        }
    }

    let checklist = doc.find("checklist").ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{ctx}: missing object field 'checklist'"),
        )
    })?;
    let checklist_id = get_string(checklist, "id", EX_MANIFEST, "checklist")?;
    let checklist_sha256 = get_string(checklist, "sha256", EX_MANIFEST, "checklist")?;
    if !is_sha256_hex(&checklist_sha256) {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: checklist.sha256 is not a 64-hex sha256"),
        ));
    }

    let verdict = get_string(doc, "verdict", EX_MANIFEST, ctx)?;
    if verdict != "pass" {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: verdict is '{verdict}' — a completion certificate is only accepted with verdict 'pass'"),
        ));
    }

    let checks = get_array(doc, "checks", EX_MANIFEST, ctx)?;
    if checks.is_empty() {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: checks[] is empty — a completion certificate without checks attests nothing"),
        ));
    }
    let mut check_ids = BTreeSet::new();
    for (i, check) in checks.iter().enumerate() {
        let cctx = format!("{ctx} checks[{i}]");
        let id = get_string(check, "id", EX_MANIFEST, &cctx)?;
        if !check_ids.insert(id.clone()) {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: duplicate check id '{id}'"),
            ));
        }
        let status = get_string(check, "status", EX_MANIFEST, &cctx)?;
        let _detail = get_string(check, "detail", EX_MANIFEST, &cctx)?;
        if status != "pass" {
            return Err(finding(
                EX_MANIFEST,
                &format!("checks.{id}"),
                "check-failed",
                format!("the certificate records check '{id}' with status '{status}' — a completion certificate must record every required check as pass"),
            ));
        }
    }

    // -- evidence files
    let evidence = get_array(doc, "evidence", EX_MANIFEST, ctx)?;
    let mut evidence_entries: Vec<EvidenceEntry> = Vec::new();
    let mut evidence_paths = BTreeSet::new();
    for (i, item) in evidence.iter().enumerate() {
        let ectx = format!("{ctx} evidence[{i}]");
        let path = get_string(item, "path", EX_MANIFEST, &ectx)?;
        if !safe_rel_path(&path) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: evidence path '{path}' is not a safe certificate-relative path"),
            ));
        }
        if path == CERTIFICATE_FILE {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: evidence must not list {CERTIFICATE_FILE} itself"),
            ));
        }
        if !evidence_paths.insert(path.clone()) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: duplicate evidence path '{path}'"),
            ));
        }
        let sha256 = get_string(item, "sha256", EX_MANIFEST, &ectx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: sha256 is not a 64-hex digest"),
            ));
        }
        let size = match item.find("size") {
            Some(Value::Number(n)) => Some(n.parse::<u64>().map_err(|_| {
                err(
                    EX_MANIFEST,
                    format!("{ectx}: size is not an unsigned integer"),
                )
            })?),
            Some(_) => return Err(err(EX_MANIFEST, format!("{ectx}: size must be an integer"))),
            None => None,
        };
        let file = root.join(&path);
        let bytes = std::fs::read(&file).map_err(|_| {
            finding(
                EX_EVIDENCE,
                &path,
                "evidence-missing",
                format!("evidence file '{path}' is missing from the certificate"),
            )
        })?;
        let actual = sha256_hex(&bytes);
        if actual != sha256 {
            return Err(finding(
                EX_EVIDENCE,
                &path,
                "evidence-digest-mismatch",
                format!(
                    "evidence file '{path}' digest mismatch: completion.json records {sha256}, actual bytes are {actual}"
                ),
            ));
        }
        if let Some(expected_size) = size {
            if bytes.len() as u64 != expected_size {
                return Err(finding(
                    EX_EVIDENCE,
                    &path,
                    "evidence-size-mismatch",
                    format!(
                        "evidence file '{path}' size mismatch: completion.json records {expected_size}, actual size is {}",
                        bytes.len()
                    ),
                ));
            }
        }
        evidence_entries.push(EvidenceEntry { path, sha256 });
    }

    // -- per-asset sidecars (optional key)
    let mut sidecars: Vec<SidecarEntry> = Vec::new();
    if let Some(value) = doc.find("sidecars") {
        let items = match value {
            Value::Array(items) => items,
            _ => {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: sidecars must be an array"),
                ))
            }
        };
        let mut sidecar_paths = BTreeSet::new();
        for (i, item) in items.iter().enumerate() {
            let sctx = format!("{ctx} sidecars[{i}]");
            let path = get_string(item, "path", EX_MANIFEST, &sctx)?;
            let artifact = get_string(item, "artifact", EX_MANIFEST, &sctx)?;
            let sha256 = get_string(item, "sha256", EX_MANIFEST, &sctx)?;
            if !safe_rel_path(&path) || !safe_rel_path(&artifact) {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "{sctx}: sidecar path or artifact is not a safe certificate-relative path"
                    ),
                ));
            }
            if !is_sha256_hex(&sha256) {
                return Err(err(
                    EX_MANIFEST,
                    format!("{sctx}: sha256 is not a 64-hex digest"),
                ));
            }
            if !sidecar_paths.insert(path.clone()) {
                return Err(err(
                    EX_MANIFEST,
                    format!("{sctx}: duplicate sidecar path '{path}'"),
                ));
            }
            if !evidence_paths.contains(artifact.as_str()) {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "{sctx}: sidecar '{path}' names artifact '{artifact}' which is not an evidence file (a sidecar anchors an evidence file; {CERTIFICATE_FILE} is anchored by its signature arms)"
                    ),
                ));
            }
            let text = std::fs::read_to_string(root.join(&path)).map_err(|_| {
                finding(
                    EX_EVIDENCE,
                    &path,
                    "sidecar-missing",
                    format!("sidecar '{path}' is missing from the certificate"),
                )
            })?;
            let mut tokens = text.split_whitespace();
            let declared_sha = tokens.next().unwrap_or("");
            let declared_name = tokens.next().unwrap_or("");
            if !is_sha256_hex(declared_sha) || declared_name != artifact || declared_sha != sha256 {
                return Err(finding(
                    EX_EVIDENCE,
                    &path,
                    "sidecar-malformed",
                    format!(
                        "sidecar '{path}' is malformed: expected '<{sha256}>  {artifact}' but the file says '{}'",
                        text.trim()
                    ),
                ));
            }
            // The sidecar's digest must also match the artifact's declared digest.
            let artifact_sha = evidence_entries
                .iter()
                .find(|e| e.path == artifact)
                .map(|e| e.sha256.clone())
                .unwrap_or_default();
            if sha256 != artifact_sha {
                return Err(finding(
                    EX_EVIDENCE,
                    &path,
                    "sidecar-mismatch",
                    format!("sidecar '{path}' pins {sha256} but '{artifact}' is {artifact_sha}"),
                ));
            }
            sidecars.push(SidecarEntry { path });
        }
    }

    // -- signature declaration
    let signed = match doc.find("signed") {
        Some(Value::Bool(b)) => *b,
        _ => {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: missing boolean field 'signed'"),
            ))
        }
    };
    let signer_keyid = match doc.find("signer") {
        None | Some(Value::Null) => None,
        Some(signer) => {
            let keyid = get_string(signer, "keyid", EX_MANIFEST, "signer")?;
            if !is_keyid_hex(&keyid) {
                return Err(err(
                    EX_MANIFEST,
                    format!("signer.keyid '{keyid}' must be 16 hex chars"),
                ));
            }
            Some(keyid.to_ascii_lowercase())
        }
    };
    let signer_pqc_keyid = match doc.find("signer") {
        Some(signer) if signer.find("pqc_keyid").is_some() => {
            let keyid = get_string(signer, "pqc_keyid", EX_MANIFEST, "signer")?;
            if !is_keyid_hex(&keyid) {
                return Err(err(
                    EX_MANIFEST,
                    format!("signer.pqc_keyid '{keyid}' must be 16 hex chars"),
                ));
            }
            Some(keyid.to_ascii_lowercase())
        }
        _ => None,
    };
    let mut arms: Vec<ArmEntry> = Vec::new();
    for (i, item) in get_array(doc, "arms", EX_MANIFEST, ctx)?.iter().enumerate() {
        let actx = format!("{ctx} arms[{i}]");
        let arm = get_string(item, "arm", EX_MANIFEST, &actx)?;
        if arm != "classical" && arm != "pqc" {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: unknown arm '{arm}' (expected classical or pqc)"),
            ));
        }
        let covers = get_string(item, "covers", EX_MANIFEST, &actx)?;
        let path = get_string(item, "path", EX_MANIFEST, &actx)?;
        let keyid = get_string(item, "keyid", EX_MANIFEST, &actx)?;
        if !is_keyid_hex(&keyid) {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: keyid '{keyid}' must be 16 hex chars"),
            ));
        }
        if !safe_rel_path(&covers) || !safe_rel_path(&path) {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: covers/path is not a safe certificate-relative path"),
            ));
        }
        arms.push(ArmEntry {
            arm,
            covers,
            path,
            keyid: keyid.to_ascii_lowercase(),
        });
    }

    // -- every file in the certificate is accounted for
    let walked = walk_tree(root, None)?;
    let mut expected: BTreeSet<String> = BTreeSet::new();
    expected.insert(CERTIFICATE_FILE.to_string());
    for e in &evidence_entries {
        expected.insert(e.path.clone());
    }
    for s in &sidecars {
        expected.insert(s.path.clone());
    }
    for a in &arms {
        expected.insert(a.path.clone());
    }
    let mut arm_files: BTreeMap<String, &ArmEntry> = BTreeMap::new();
    for a in &arms {
        arm_files.insert(a.path.clone(), a);
    }
    for (path, kind) in &walked {
        match kind {
            TreeKind::Dir => {}
            TreeKind::Symlink { .. } => {
                return Err(finding(
                    EX_EVIDENCE,
                    path,
                    "unexpected-file",
                    format!("certificate carries a symlink '{path}' — certificates carry regular files only"),
                ))
            }
            TreeKind::File { .. } => {
                if !expected.contains(path) {
                    return Err(finding(
                        EX_EVIDENCE,
                        path,
                        "unexpected-file",
                        format!("unexpected file '{path}' in the certificate — not listed in {CERTIFICATE_FILE}"),
                    ));
                }
            }
        }
    }

    // -- signed/unsigned discipline
    if !signed {
        for (path, _) in &walked {
            if path.ends_with(".asc") {
                return Err(finding(
                    EX_SIGNATURE,
                    path,
                    "unexpected-signature",
                    format!(
                        "bundle claims signed: false but carries signature file '{path}' — refusing to ignore a signature"
                    ),
                ));
            }
        }
        if signer_keyid.is_some() || signer_pqc_keyid.is_some() {
            return Err(err(
                EX_SIGNATURE,
                format!("{ctx}: claims signed: false but records a signer"),
            ));
        }
        if !arms.is_empty() {
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "{ctx}: claims signed: false but declares {} signature arm(s)",
                    arms.len()
                ),
            ));
        }
        if std::env::var("TEBAKO_REQUIRE_SIGNED").is_ok_and(|v| !v.is_empty() && v != "0") {
            return Err(finding(
                EX_SIGNATURE,
                ctx,
                "unsigned-refused",
                "the certificate is unsigned and TEBAKO_REQUIRE_SIGNED=1 is set — refusing an unverified certificate",
            ));
        }
    } else {
        let Some(signer_keyid) = &signer_keyid else {
            return Err(err(
                EX_SIGNATURE,
                format!("{ctx}: claims signed: true but records no signer"),
            ));
        };
        if arms.is_empty() {
            return Err(err(
                EX_SIGNATURE,
                format!("{ctx}: claims signed: true but declares no signature arms"),
            ));
        }
        let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
        for a in &arms {
            if !seen.insert((a.arm.as_str(), a.covers.as_str())) {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "{ctx}: duplicate {} signature arm for '{}'",
                        a.arm, a.covers
                    ),
                ));
            }
        }
        let mut required: Vec<String> = vec![CERTIFICATE_FILE.to_string()];
        required.extend(evidence_entries.iter().map(|e| e.path.clone()));
        required.extend(sidecars.iter().map(|s| s.path.clone()));
        for target in &required {
            let has = |arm: &str| {
                arms.iter()
                    .any(|entry| entry.arm == arm && entry.covers == *target)
            };
            if !has("classical") {
                return Err(finding(
                    EX_SIGNATURE,
                    target,
                    "signature-missing",
                    format!(
                        "{ctx}: claims signed: true but '{target}' has no classical signature arm"
                    ),
                ));
            }
            if signer_pqc_keyid.is_some() && !has("pqc") {
                return Err(finding(
                    EX_SIGNATURE,
                    target,
                    "signature-missing",
                    format!("{ctx}: records a PQC signer but '{target}' has no PQC signature arm"),
                ));
            }
        }
        for a in &arms {
            let expected_keyid = if a.arm == "classical" {
                Some(signer_keyid.as_str())
            } else {
                signer_pqc_keyid.as_deref()
            };
            match expected_keyid {
                Some(keyid) if a.keyid == keyid.to_ascii_lowercase() => {}
                Some(keyid) => {
                    return Err(err(
                        EX_MANIFEST,
                        format!(
                            "signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                            a.path, a.keyid, a.arm
                        ),
                    ))
                }
                None => {
                    return Err(err(
                        EX_MANIFEST,
                        format!(
                            "signature arm '{}' is a PQC arm but {ctx} records no PQC signer",
                            a.path
                        ),
                    ))
                }
            }
            if !required.contains(&a.covers) {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "signature arm '{}' covers '{}' which is not {CERTIFICATE_FILE}, an evidence file, or a sidecar",
                        a.path, a.covers
                    ),
                ));
            }
            if !arm_files.contains_key(&a.path) {
                return Err(err(EX_MANIFEST, "unreachable arm map state"));
            }
        }
        let keyring = keyring.keyring().map_err(|e| {
            err(
                EX_SIGNATURE,
                format!("cannot load the trusted keyring: {e}"),
            )
        })?;
        for a in &arms {
            let target = std::fs::read(root.join(&a.covers)).map_err(|e| {
                err(
                    EX_EVIDENCE,
                    format!("cannot read '{}' for signature verification: {e}", a.covers),
                )
            })?;
            let signature = std::fs::read(root.join(&a.path)).map_err(|e| {
                finding(
                    EX_SIGNATURE,
                    &a.path,
                    "signature-missing",
                    format!(
                        "{ctx}: claims signed: true but signature file '{}' is unreadable: {e}",
                        a.path
                    ),
                )
            })?;
            match verifier.verify_detached(&keyring, &target, &signature) {
                Ok(SigVerdict::Trusted { .. }) => {}
                Ok(SigVerdict::Untrusted(keyid)) => {
                    return Err(finding(
                        EX_SIGNATURE,
                        &a.path,
                        "signature-untrusted",
                        format!(
                            "signature '{}' over '{}' is signed by an untrusted key (keyid {keyid}) — add the signer's public key as a trusted anchor (`--anchors`)",
                            a.path, a.covers
                        ),
                    ))
                }
                Ok(SigVerdict::Invalid(_)) => {
                    return Err(finding(
                        EX_SIGNATURE,
                        &a.path,
                        "signature-invalid",
                        format!(
                            "signature '{}' over '{}' is invalid (forged or the covered bytes changed)",
                            a.path, a.covers
                        ),
                    ))
                }
                Err(e) => {
                    return Err(finding(
                        EX_SIGNATURE,
                        &a.path,
                        "signature-invalid",
                        format!(
                            "signature '{}' over '{}' cannot be checked: {e}",
                            a.path, a.covers
                        ),
                    ))
                }
            }
        }
    }

    Ok(CertificateReport {
        root: root.to_path_buf(),
        payload,
        version,
        platform,
        checklist_id,
        checklist_sha256,
        checks: check_ids.len(),
        evidence_files: evidence_entries.len(),
        sidecars: sidecars.len(),
        signature_arms: arms.len(),
        signatures_verified: if signed { arms.len() } else { 0 },
        signed,
        signer_keyid,
        signer_pqc_keyid,
    })
}
