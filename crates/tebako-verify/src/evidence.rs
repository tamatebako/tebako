//! `audit evidence verify` — offline verification of signed
//! verification-run verdicts (spec 47).
//!
//! The verdict parse (strict shape validation), evidence digest checks,
//! subject digest checks, signature-arm verification (classical + PQC)
//! and the `audit_evidence_schema: 1` JSON rendering live HERE so the
//! full CLI (`tebako audit evidence verify`) and the standalone
//! size-gated `tebako-verify verdict` share ONE rule set. The
//! standalone verifier reads local files and directories only (no
//! network); the CLI adds the remote release-asset / URL sources.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tebako_json::Value;

use crate::error::{VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_SIGNATURE, EX_TRUST};
use crate::sig::{SigVerdict, SignatureVerifier};

pub const SCHEMA_VERSION: u64 = 1;
/// The `--json` document's version key and value.
pub const DOCUMENT_KEY: &str = "audit_evidence_schema";
pub const DOCUMENT_VERSION: u64 = 1;

/// The verdict `kind` vocabulary (spec 47 §2).
pub const VERDICT_KINDS: &[&str] = &[
    "reproducibility",
    "package-path",
    "jail-conformance",
    "compliance-scan",
    "benchmark",
];

/// The directory-scan verdict naming convention (spec 47 §3.1).
pub const VERDICT_SUFFIX: &str = ".verdict.json";
pub const VERDICT_NAME: &str = "verdict.json";

/// The mirror override for service references: `<mirror>/<tag>` replaces
/// the release download directory (the `TEBAKO_RUNTIME_MIRROR` shape).
pub const MIRROR_ENV: &str = "TEBAKO_EVIDENCE_MIRROR";

// ---------------------------------------------------------------- findings

pub fn finding(code: i32, path: &str, finding: &str, detail: impl AsRef<str>) -> VerifyError {
    VerifyError::new(format!("{path}: {finding}: {}", detail.as_ref()), code)
}

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn object<'a>(
    v: &'a Value,
    path: &str,
    display: &str,
) -> Result<&'a [(String, Value)], VerifyError> {
    match v {
        Value::Object(members) => Ok(members),
        other => Err(finding(
            EX_MANIFEST,
            path,
            "field-type",
            format!("`{display}` must be a JSON object, got {}", kind_of(other)),
        )),
    }
}

fn array<'a>(v: &'a Value, path: &str, display: &str) -> Result<&'a [Value], VerifyError> {
    match v {
        Value::Array(items) => Ok(items),
        other => Err(finding(
            EX_MANIFEST,
            path,
            "field-type",
            format!("`{display}` must be an array, got {}", kind_of(other)),
        )),
    }
}

fn field<'a>(
    obj: &'a [(String, Value)],
    path: &str,
    key: &str,
    display: &str,
) -> Result<&'a Value, VerifyError> {
    obj.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .ok_or_else(|| {
            finding(
                EX_MANIFEST,
                path,
                "field-missing",
                format!("required field `{display}` is missing"),
            )
        })
}

fn str_field(
    obj: &[(String, Value)],
    path: &str,
    key: &str,
    display: &str,
) -> Result<String, VerifyError> {
    match field(obj, path, key, display)? {
        Value::String(s) if !s.is_empty() => Ok(s.clone()),
        Value::String(_) => Err(finding(
            EX_MANIFEST,
            path,
            "field-empty",
            format!("field `{display}` must not be empty"),
        )),
        other => Err(finding(
            EX_MANIFEST,
            path,
            "field-type",
            format!("field `{display}` must be a string, got {}", kind_of(other)),
        )),
    }
}

fn opt_str_field(
    obj: &[(String, Value)],
    path: &str,
    key: &str,
    display: &str,
) -> Result<Option<String>, VerifyError> {
    match obj.iter().find(|(k, _)| k == key) {
        None | Some((_, Value::Null)) => Ok(None),
        Some((_, Value::String(s))) if !s.is_empty() => Ok(Some(s.clone())),
        Some((_, Value::String(_))) => Err(finding(
            EX_MANIFEST,
            path,
            "field-empty",
            format!("field `{display}` must not be empty when present"),
        )),
        Some((_, other)) => Err(finding(
            EX_MANIFEST,
            path,
            "field-type",
            format!("field `{display}` must be a string, got {}", kind_of(other)),
        )),
    }
}

fn bool_field(
    obj: &[(String, Value)],
    path: &str,
    key: &str,
    display: &str,
) -> Result<bool, VerifyError> {
    match field(obj, path, key, display)? {
        Value::Bool(b) => Ok(*b),
        other => Err(finding(
            EX_MANIFEST,
            path,
            "field-type",
            format!(
                "field `{display}` must be a boolean, got {}",
                kind_of(other)
            ),
        )),
    }
}

// --------------------------------------------------------------- grammars

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_commit_hex(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_keyid_hex(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_safe_bare_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', '\0'])
        && !s.chars().any(|c| c.is_control())
}

fn is_verdict_id(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_rfc3339_utc(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return false;
    }
    let num = |from: usize, to: usize| -> Option<i64> {
        s.get(from..to).and_then(|part| part.parse::<i64>().ok())
    };
    let (Some(_y), Some(mo), Some(d), Some(h), Some(mi), Some(sec)) = (
        num(0, 4),
        num(5, 7),
        num(8, 10),
        num(11, 13),
        num(14, 16),
        num(17, 19),
    ) else {
        return false;
    };
    (1..=12).contains(&mo)
        && (1..=31).contains(&d)
        && (0..=23).contains(&h)
        && (0..=59).contains(&mi)
        && (0..=60).contains(&sec)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// One coreutils `<64-hex>  <asset>` sidecar (`*` binary marker accepted).
/// A sidecar pinning another asset is malformed, never a guess.
pub fn parse_sha256_sidecar(text: &str, asset: &str) -> Option<String> {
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

// ------------------------------------------------------------------ model

#[derive(Debug, Clone)]
pub struct SubjectRow {
    pub kind: String,
    pub reference: String,
    pub commit: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Inputs {
    pub runner: String,
    pub toolchain: String,
    pub os: String,
    pub triplet: String,
    pub tebako_version: String,
    pub source_commit: String,
}

#[derive(Debug, Clone)]
pub struct CheckRow {
    pub name: String,
    pub status: String,
    pub detail: String,
    pub digest: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResultBlock {
    pub status: String,
    pub checks: Vec<CheckRow>,
}

#[derive(Debug, Clone)]
pub struct EvidenceRow {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct ArmDecl {
    pub asc: String,
    pub keyid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SignatureBlock {
    pub signed: bool,
    pub classical: Option<ArmDecl>,
    pub pqc: Option<ArmDecl>,
}

#[derive(Debug, Clone)]
pub struct Verdict {
    pub kind: String,
    pub id: String,
    pub created_at: String,
    pub subject: Vec<SubjectRow>,
    pub inputs: Inputs,
    pub result: ResultBlock,
    pub evidence: Vec<EvidenceRow>,
    pub signature: SignatureBlock,
}

pub fn parse_arm(
    obj: &[(String, Value)],
    path: &str,
    key: &str,
    display: &str,
) -> Result<Option<ArmDecl>, VerifyError> {
    match obj.iter().find(|(k, _)| k == key) {
        None | Some((_, Value::Null)) => Ok(None),
        Some((_, value)) => {
            let inner = object(value, path, display)?;
            let asc = str_field(inner, path, "asc", &format!("{display}.asc"))?;
            if !is_safe_bare_name(&asc) {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "evidence-path-unsafe",
                    format!(
                        "`{display}.asc` '{asc}' must be a bare file name (no path separators, not `.`/`..`)"
                    ),
                ));
            }
            let keyid = opt_str_field(inner, path, "keyid", &format!("{display}.keyid"))?;
            if let Some(k) = &keyid {
                if !is_keyid_hex(k) {
                    return Err(finding(
                        EX_MANIFEST,
                        path,
                        "field-invalid",
                        format!("`{display}.keyid` '{k}' must be 16 hex chars"),
                    ));
                }
            }
            Ok(Some(ArmDecl {
                asc,
                keyid: keyid.map(|k| k.to_ascii_lowercase()),
            }))
        }
    }
}

/// Parse and strictly validate one verdict document (spec 47 §2). Unknown
/// keys are ignored (the schema's additive-only evolution law); every
/// required key is present and typed.
pub fn parse_verdict(text: &str, path: &str) -> Result<Verdict, VerifyError> {
    let doc = tebako_json::parse(text).map_err(|e| {
        finding(
            EX_MANIFEST,
            path,
            "malformed-json",
            format!("not a JSON document: {e}"),
        )
    })?;
    let root = object(&doc, path, "verdict")?;

    match root.iter().find(|(k, _)| k == "schema_version") {
        None => {
            return Err(finding(
                EX_MANIFEST,
                path,
                "schema-version-missing",
                format!("required field `schema_version` is missing; this tool speaks version {SCHEMA_VERSION}"),
            ))
        }
        Some((_, Value::Number(raw))) => match raw.parse::<u64>() {
            Ok(v) if v == SCHEMA_VERSION => {}
            Ok(v) => {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "schema-version-unsupported",
                    format!(
                        "schema_version {v} is not supported; this tool speaks version {SCHEMA_VERSION} (upgrade tebako or regenerate the verdict)"
                    ),
                ))
            }
            Err(_) => {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "schema-version-invalid",
                    format!("schema_version `{raw}` is not an integer"),
                ))
            }
        },
        Some((_, other)) => {
            return Err(finding(
                EX_MANIFEST,
                path,
                "schema-version-invalid",
                format!(
                    "schema_version must be the integer {SCHEMA_VERSION}, got {}",
                    kind_of(other)
                ),
            ))
        }
    }

    let kind = str_field(root, path, "kind", "kind")?;
    if !VERDICT_KINDS.contains(&kind.as_str()) {
        return Err(finding(
            EX_MANIFEST,
            path,
            "kind-unknown",
            format!(
                "verdict kind `{kind}` is not one of {}",
                VERDICT_KINDS.join(", ")
            ),
        ));
    }
    let id = str_field(root, path, "id", "id")?;
    if !is_verdict_id(&id) {
        return Err(finding(
            EX_MANIFEST,
            path,
            "field-invalid",
            format!("verdict `id` '{id}' must match [A-Za-z0-9._-]+"),
        ));
    }
    let created_at = str_field(root, path, "created_at", "created_at")?;
    if !is_rfc3339_utc(&created_at) {
        return Err(finding(
            EX_MANIFEST,
            path,
            "field-invalid",
            format!("`created_at` '{created_at}' is not RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)"),
        ));
    }

    let subject_items = array(field(root, path, "subject", "subject")?, path, "subject")?;
    if subject_items.is_empty() {
        return Err(finding(
            EX_MANIFEST,
            path,
            "subject-empty",
            "`subject` must name at least one release, tag or artifact",
        ));
    }
    let mut subject = Vec::new();
    for (i, item) in subject_items.iter().enumerate() {
        let row = format!("subject[{i}]");
        let obj = object(item, path, &row)?;
        let s_kind = str_field(obj, path, "kind", &format!("{row}.kind"))?;
        if !matches!(s_kind.as_str(), "release" | "tag" | "artifact") {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-invalid",
                format!("`{row}.kind` '{s_kind}' must be release, tag or artifact"),
            ));
        }
        let reference = str_field(obj, path, "ref", &format!("{row}.ref"))?;
        if s_kind == "artifact" && !is_safe_bare_name(&reference) {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-invalid",
                format!("`{row}.ref` '{reference}' must be a bare artifact file name"),
            ));
        }
        let commit = opt_str_field(obj, path, "commit", &format!("{row}.commit"))?;
        if let Some(c) = &commit {
            if !is_commit_hex(c) {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "field-invalid",
                    format!("`{row}.commit` '{c}' must be 40 or 64 hex chars"),
                ));
            }
        }
        if s_kind == "tag" && commit.is_none() {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-missing",
                format!("`{row}.commit` is required for a tag subject"),
            ));
        }
        let sha = opt_str_field(obj, path, "sha256", &format!("{row}.sha256"))?;
        if let Some(s) = &sha {
            if !is_sha256_hex(s) {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "field-invalid",
                    format!("`{row}.sha256` must be 64 hex chars"),
                ));
            }
        }
        if s_kind == "artifact" && sha.is_none() {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-missing",
                format!("`{row}.sha256` is required for an artifact subject"),
            ));
        }
        subject.push(SubjectRow {
            kind: s_kind,
            reference,
            commit: commit.map(|c| c.to_ascii_lowercase()),
            sha256: sha.map(|s| s.to_ascii_lowercase()),
        });
    }

    let inputs_obj = object(field(root, path, "inputs", "inputs")?, path, "inputs")?;
    let source_commit = str_field(inputs_obj, path, "source_commit", "inputs.source_commit")?;
    if !is_commit_hex(&source_commit) {
        return Err(finding(
            EX_MANIFEST,
            path,
            "field-invalid",
            format!("`inputs.source_commit` '{source_commit}' must be 40 or 64 hex chars"),
        ));
    }
    let inputs = Inputs {
        runner: str_field(inputs_obj, path, "runner", "inputs.runner")?,
        toolchain: str_field(inputs_obj, path, "toolchain", "inputs.toolchain")?,
        os: str_field(inputs_obj, path, "os", "inputs.os")?,
        triplet: str_field(inputs_obj, path, "triplet", "inputs.triplet")?,
        tebako_version: str_field(inputs_obj, path, "tebako_version", "inputs.tebako_version")?,
        source_commit: source_commit.to_ascii_lowercase(),
    };

    let result_obj = object(field(root, path, "result", "result")?, path, "result")?;
    let status = str_field(result_obj, path, "status", "result.status")?;
    if !matches!(status.as_str(), "pass" | "fail" | "inconclusive") {
        return Err(finding(
            EX_MANIFEST,
            path,
            "field-invalid",
            format!("`result.status` '{status}' must be pass, fail or inconclusive"),
        ));
    }
    let check_items = array(
        field(result_obj, path, "checks", "result.checks")?,
        path,
        "result.checks",
    )?;
    let mut checks = Vec::new();
    for (i, item) in check_items.iter().enumerate() {
        let row = format!("result.checks[{i}]");
        let obj = object(item, path, &row)?;
        let name = str_field(obj, path, "name", &format!("{row}.name"))?;
        let c_status = str_field(obj, path, "status", &format!("{row}.status"))?;
        if !matches!(c_status.as_str(), "pass" | "fail" | "skip") {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-invalid",
                format!("`{row}.status` '{c_status}' must be pass, fail or skip"),
            ));
        }
        let detail = str_field(obj, path, "detail", &format!("{row}.detail"))?;
        let digest = opt_str_field(obj, path, "digest", &format!("{row}.digest"))?;
        if let Some(d) = &digest {
            if !is_sha256_hex(d) {
                return Err(finding(
                    EX_MANIFEST,
                    path,
                    "field-invalid",
                    format!("`{row}.digest` '{d}' must be 64 hex chars"),
                ));
            }
        }
        checks.push(CheckRow {
            name,
            status: c_status,
            detail,
            digest: digest.map(|d| d.to_ascii_lowercase()),
        });
    }
    if status == "pass" && checks.iter().any(|c| c.status == "fail") {
        return Err(finding(
            EX_MANIFEST,
            path,
            "result-inconsistent",
            "`result.status` is `pass` but a check row is `fail`",
        ));
    }
    let result = ResultBlock { status, checks };

    let evidence_items = array(field(root, path, "evidence", "evidence")?, path, "evidence")?;
    let mut evidence = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (i, item) in evidence_items.iter().enumerate() {
        let row = format!("evidence[{i}]");
        let obj = object(item, path, &row)?;
        let name = str_field(obj, path, "name", &format!("{row}.name"))?;
        if !is_safe_bare_name(&name) {
            return Err(finding(
                EX_MANIFEST,
                path,
                "evidence-path-unsafe",
                format!(
                    "`{row}.name` '{name}' must be a bare file name (no path separators, not `.`/`..`)"
                ),
            ));
        }
        let sha = str_field(obj, path, "sha256", &format!("{row}.sha256"))?;
        if !is_sha256_hex(&sha) {
            return Err(finding(
                EX_MANIFEST,
                path,
                "field-invalid",
                format!("`{row}.sha256` '{sha}' must be 64 hex chars"),
            ));
        }
        if !seen.insert(name.clone()) {
            return Err(finding(
                EX_MANIFEST,
                path,
                "evidence-duplicate",
                format!("evidence file `{name}` is listed more than once"),
            ));
        }
        evidence.push(EvidenceRow {
            name,
            sha256: sha.to_ascii_lowercase(),
        });
    }

    let sig_obj = object(
        field(root, path, "signature", "signature")?,
        path,
        "signature",
    )?;
    let signed = bool_field(sig_obj, path, "signed", "signature.signed")?;
    let classical = parse_arm(sig_obj, path, "classical", "signature.classical")?;
    let pqc = parse_arm(sig_obj, path, "pqc", "signature.pqc")?;
    let signature = SignatureBlock {
        signed,
        classical,
        pqc,
    };

    Ok(Verdict {
        kind,
        id,
        created_at,
        subject,
        inputs,
        result,
        evidence,
        signature,
    })
}
// ----------------------------------------------------------------- access

/// Where a verdict's sibling files (evidence, signatures, sidecar) live.
/// The standalone verifier reads local directories only; the full CLI
/// adds a remote (release-asset / URL) implementation.
pub trait SiblingSource {
    /// Read one sibling by bare file name. `Ok(None)` means the object
    /// does not exist; transport and filesystem failures are named IO
    /// errors.
    fn read_optional(&self, name: &str) -> Result<Option<Vec<u8>>, VerifyError>;
    /// The local directory holding the verdict, when it is read from
    /// disk (the subject-digest check reads the artifact beside it).
    fn local_dir(&self) -> Option<&Path> {
        None
    }
    /// The label the findings name.
    fn label(&self) -> &str;
}

/// A verdict read from a local directory.
pub struct LocalAccess {
    pub dir: PathBuf,
    pub label: String,
}

impl SiblingSource for LocalAccess {
    fn read_optional(&self, name: &str) -> Result<Option<Vec<u8>>, VerifyError> {
        let path = self.dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(finding(
                EX_IO,
                &self.label,
                "io-error",
                format!("cannot read `{}`: {e}", path.display()),
            )),
        }
    }

    fn local_dir(&self) -> Option<&Path> {
        Some(&self.dir)
    }

    fn label(&self) -> &str {
        &self.label
    }
}

/// `TEBAKO_REQUIRE_SIGNED=1`: refuse an unsigned verdict (spec 09 §3).
fn require_signed() -> bool {
    std::env::var("TEBAKO_REQUIRE_SIGNED").is_ok_and(|v| !v.is_empty() && v != "0")
}

// ----------------------------------------------------------- verification

pub struct ArmOutcome {
    pub asc: String,
    pub keyid: String,
}

pub struct VerifiedVerdict {
    pub path: String,
    pub source: &'static str,
    pub sidecar: &'static str,
    pub verdict: Verdict,
    pub classical: Option<ArmOutcome>,
    pub pqc: Option<ArmOutcome>,
    pub signature_state: &'static str,
    /// The verified verdict document's own text: the additive top-level
    /// blocks the spec 47 head does not carry (spec 51's
    /// `reproducibility` block) are parsed from it, never re-fetched.
    pub raw: String,
}

/// Verify one detached signature arm against the trusted keyring (spec 47
/// §4.3). Trusted returns the resolved PRIMARY keyid; untrusted is 72;
/// invalid or unreadable is 71.
fn verify_arm(
    verifier: &dyn SignatureVerifier,
    keyring: &[u8],
    data: &[u8],
    signature: &[u8],
    path: &str,
    arm: &str,
    asc: &str,
) -> Result<String, VerifyError> {
    match verifier.verify_detached(keyring, data, signature) {
        Ok(SigVerdict::Trusted { primary_keyid, .. }) => Ok(primary_keyid),
        Ok(SigVerdict::Untrusted(keyid)) => Err(finding(
            EX_TRUST,
            path,
            "signature-untrusted",
            format!(
                "{arm} arm `{asc}`: signer {keyid} is not in the trusted keyring — add the key as an anchor (`--anchors <file|dir>`) or register it with `tebako keys import <public-key>`, then re-verify"
            ),
        )),
        Ok(SigVerdict::Invalid(keyid)) => Err(finding(
            EX_SIGNATURE,
            path,
            "signature-invalid",
            format!(
                "{arm} arm `{asc}`: signature does not verify (issuer {}) — the verdict or its signature is corrupt",
                keyid.unwrap_or_else(|| "unknown".to_string())
            ),
        )),
        Err(e) => Err(finding(
            EX_SIGNATURE,
            path,
            "signature-invalid",
            format!("{arm} arm `{asc}`: cannot verify signature: {e}"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn verify_one(
    bytes: &[u8],
    asset_name: &str,
    path_label: &str,
    access: &dyn SiblingSource,
    source: &'static str,
    sidecar: &'static str,
    keyring: &[u8],
    verifier: &dyn SignatureVerifier,
) -> Result<VerifiedVerdict, VerifyError> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        finding(
            EX_MANIFEST,
            path_label,
            "malformed-json",
            format!("verdict is not UTF-8 text: {e}"),
        )
    })?;
    let verdict = parse_verdict(text, path_label)?;

    // Evidence digests: every declared evidence file must exist beside the
    // verdict and hash to the declared value.
    let evidence_by_name: BTreeMap<&str, &str> = verdict
        .evidence
        .iter()
        .map(|e| (e.name.as_str(), e.sha256.as_str()))
        .collect();
    for row in &verdict.evidence {
        match access.read_optional(&row.name)? {
            Some(bytes) => {
                let actual = sha256_hex(&bytes);
                if actual != row.sha256 {
                    return Err(finding(
                        EX_EVIDENCE,
                        path_label,
                        "evidence-digest-mismatch",
                        format!(
                            "evidence file `{}` hashes to {actual} but the verdict declares {} — the evidence was tampered",
                            row.name, row.sha256
                        ),
                    ));
                }
            }
            None => {
                return Err(finding(
                    EX_EVIDENCE,
                    path_label,
                    "evidence-missing",
                    format!(
                        "declared evidence file `{}` is missing beside {} — a verdict without its evidence is not verifiable",
                        row.name, path_label
                    ),
                ))
            }
        }
    }

    // Subject consistency: a subject digest disputes the evidence block
    // when the same name carries two digests; a subject file present beside
    // the verdict must match its declared digest.
    for row in &verdict.subject {
        if row.kind != "artifact" {
            continue;
        }
        let Some(declared) = row.sha256.as_deref() else {
            continue;
        };
        if let Some(evidence_digest) = evidence_by_name.get(row.reference.as_str()) {
            if *evidence_digest != declared {
                return Err(finding(
                    EX_EVIDENCE,
                    path_label,
                    "subject-evidence-mismatch",
                    format!(
                        "subject artifact `{}` declares sha256 {declared} but the evidence block declares {evidence_digest} — the verdict is internally inconsistent",
                        row.reference
                    ),
                ));
            }
        }
        if let Some(dir) = access.local_dir() {
            let label = access.label();
            let candidate = dir.join(&row.reference);
            match std::fs::read(&candidate) {
                Ok(bytes) => {
                    let actual = sha256_hex(&bytes);
                    if actual != declared {
                        return Err(finding(
                            EX_EVIDENCE,
                            label,
                            "subject-digest-mismatch",
                            format!(
                                "subject artifact `{}` hashes to {actual} but the verdict declares {declared} — the subject file was tampered",
                                row.reference
                            ),
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(finding(
                        EX_IO,
                        label,
                        "io-error",
                        format!(
                            "cannot read subject artifact `{}`: {e}",
                            candidate.display()
                        ),
                    ))
                }
            }
        }
    }

    // Signature arms: both classical and PQC are verified when declared or
    // present on disk / in the release directory.
    let default_classical = format!("{asset_name}.asc");
    let default_pqc = format!("{asset_name}.pqc.asc");
    let arms = [
        (
            "classical",
            verdict
                .signature
                .classical
                .as_ref()
                .map(|a| a.asc.clone())
                .unwrap_or(default_classical),
            verdict.signature.classical.is_some(),
            verdict
                .signature
                .classical
                .as_ref()
                .and_then(|a| a.keyid.clone()),
        ),
        (
            "pqc",
            verdict
                .signature
                .pqc
                .as_ref()
                .map(|a| a.asc.clone())
                .unwrap_or(default_pqc),
            verdict.signature.pqc.is_some(),
            verdict.signature.pqc.as_ref().and_then(|a| a.keyid.clone()),
        ),
    ];
    let mut classical = None;
    let mut pqc = None;
    for (arm, asc_name, declared, declared_keyid) in arms {
        let sig = match access.read_optional(&asc_name)? {
            Some(bytes) => bytes,
            None if declared => {
                return Err(finding(
                    EX_SIGNATURE,
                    path_label,
                    "signature-missing",
                    format!(
                        "the verdict declares the {arm} signature arm `{asc_name}` but the file is missing — a signed verdict must ship its signature arm(s) beside it"
                    ),
                ))
            }
            None => continue,
        };
        let keyid = verify_arm(verifier, keyring, bytes, &sig, path_label, arm, &asc_name)?;
        if let Some(declared_id) = declared_keyid {
            if !declared_id.eq_ignore_ascii_case(&keyid) {
                return Err(finding(
                    EX_SIGNATURE,
                    path_label,
                    "signature-keyid-mismatch",
                    format!(
                        "the {arm} arm `{asc_name}` is signed by {keyid} but the verdict declares keyid {declared_id}"
                    ),
                ));
            }
        }
        let outcome = ArmOutcome {
            asc: asc_name,
            keyid,
        };
        if arm == "classical" {
            classical = Some(outcome);
        } else {
            pqc = Some(outcome);
        }
    }

    let any_arm = classical.is_some() || pqc.is_some();
    if verdict.signature.signed && !any_arm {
        return Err(finding(
            EX_SIGNATURE,
            path_label,
            "signature-missing",
            format!(
                "the verdict claims signed: true but no valid signature arm is present (expected `{asset_name}.asc` or the declared asc path, plus `<asset>.pqc.asc` when dual-signed) — an unsigned verdict cannot claim to be signed"
            ),
        ));
    }
    if require_signed() && !any_arm {
        return Err(finding(
            EX_SIGNATURE,
            path_label,
            "unsigned-refused",
            "the verdict is unsigned and TEBAKO_REQUIRE_SIGNED=1 is set — refusing an unverified verdict; sign it with `tebako sign` and trust the signer with `tebako keys import`",
        ));
    }
    let signature_state = if any_arm { "signed" } else { "unsigned" };

    Ok(VerifiedVerdict {
        path: path_label.to_string(),
        source,
        sidecar,
        verdict,
        classical,
        pqc,
        signature_state,
        raw: text.to_string(),
    })
}
pub fn check_local_sidecar(
    access: &dyn SiblingSource,
    asset_name: &str,
    bytes: &[u8],
    label: &str,
) -> Result<&'static str, VerifyError> {
    let Some(raw) = access.read_optional(&format!("{asset_name}.sha256"))? else {
        return Ok("absent");
    };
    let text = std::str::from_utf8(&raw).map_err(|e| {
        finding(
            EX_EVIDENCE,
            label,
            "sidecar-malformed",
            format!("`{asset_name}.sha256` is not UTF-8: {e}"),
        )
    })?;
    let expected = parse_sha256_sidecar(text, asset_name).ok_or_else(|| {
        finding(
            EX_EVIDENCE,
            label,
            "sidecar-malformed",
            format!("`{asset_name}.sha256` is not `<64 hex>  {asset_name}` — a sidecar pinning another asset is malformed"),
        )
    })?;
    let actual = sha256_hex(bytes);
    if expected != actual {
        return Err(finding(
            EX_EVIDENCE,
            label,
            "sidecar-mismatch",
            format!(
                "verdict `{asset_name}` hashes to {actual} but its sidecar pins {expected} — the verdict was tampered"
            ),
        ));
    }
    Ok("verified")
}

pub fn verify_local(
    path: &Path,
    label: &str,
    pin: Option<&str>,
    keyring: &[u8],
    verifier: &dyn SignatureVerifier,
) -> Result<Vec<VerifiedVerdict>, VerifyError> {
    let meta = std::fs::metadata(path).map_err(|e| {
        finding(
            EX_IO,
            label,
            "not-found",
            format!("cannot open the verdict target `{}`: {e}", path.display()),
        )
    })?;
    if meta.is_dir() {
        let read = std::fs::read_dir(path).map_err(|e| {
            finding(
                EX_IO,
                label,
                "io-error",
                format!("cannot list `{}`: {e}", path.display()),
            )
        })?;
        let mut names: Vec<String> = Vec::new();
        for entry in read {
            let entry = entry.map_err(|e| {
                finding(
                    EX_IO,
                    label,
                    "io-error",
                    format!("cannot list `{}`: {e}", path.display()),
                )
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
            if is_file && (name == VERDICT_NAME || name.ends_with(VERDICT_SUFFIX)) {
                names.push(name);
            }
        }
        names.sort();
        if names.is_empty() {
            return Err(finding(
                EX_IO,
                label,
                "no-verdicts",
                format!(
                    "no verdict files (*{VERDICT_SUFFIX} or {VERDICT_NAME}) in `{}`",
                    path.display()
                ),
            ));
        }
        let mut out = Vec::new();
        for name in names {
            let file = path.join(&name);
            let file_label = file.display().to_string();
            let bytes = std::fs::read(&file).map_err(|e| {
                finding(
                    EX_IO,
                    &file_label,
                    "io-error",
                    format!("cannot read `{}`: {e}", file.display()),
                )
            })?;
            let access = LocalAccess {
                dir: path.to_path_buf(),
                label: file_label.clone(),
            };
            let sidecar = check_local_sidecar(&access, &name, &bytes, &file_label)?;
            out.push(verify_one(
                &bytes,
                &name,
                &file_label,
                &access,
                "local",
                sidecar,
                keyring,
                verifier,
            )?);
        }
        return Ok(out);
    }
    if !meta.is_file() {
        return Err(finding(
            EX_IO,
            label,
            "not-a-verdict",
            format!(
                "`{}` is neither a regular file nor a directory",
                path.display()
            ),
        ));
    }
    let asset_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            finding(
                EX_IO,
                label,
                "not-a-verdict",
                format!("`{}` has no usable file name", path.display()),
            )
        })?
        .to_string();
    let bytes = std::fs::read(path).map_err(|e| {
        finding(
            EX_IO,
            label,
            "io-error",
            format!("cannot read `{}`: {e}", path.display()),
        )
    })?;
    if let Some(expected) = pin {
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(finding(
                EX_EVIDENCE,
                label,
                "digest-pin-mismatch",
                format!(
                    "verdict `{asset_name}` hashes to {actual} but the reference pins {expected} — the verdict was tampered"
                ),
            ));
        }
    }
    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let access = LocalAccess {
        dir,
        label: label.to_string(),
    };
    let sidecar = check_local_sidecar(&access, &asset_name, &bytes, label)?;
    Ok(vec![verify_one(
        &bytes,
        &asset_name,
        label,
        &access,
        "local",
        sidecar,
        keyring,
        verifier,
    )?])
}
// ----------------------------------------------------------------- output

pub fn opt_string(value: Option<&str>) -> Value {
    match value {
        Some(s) => Value::String(s.to_string()),
        None => Value::Null,
    }
}

pub fn arm_json(arm: Option<&ArmOutcome>) -> Value {
    match arm {
        Some(arm) => Value::Object(vec![
            ("asc".to_string(), Value::String(arm.asc.clone())),
            ("state".to_string(), Value::String("trusted".to_string())),
            ("keyid".to_string(), Value::String(arm.keyid.clone())),
        ]),
        None => Value::Null,
    }
}

pub fn render_json(target: &str, verified: &[VerifiedVerdict]) -> Value {
    let verdicts = verified
        .iter()
        .map(|v| {
            let subjects = v
                .verdict
                .subject
                .iter()
                .map(|s| {
                    Value::Object(vec![
                        ("kind".to_string(), Value::String(s.kind.clone())),
                        ("ref".to_string(), Value::String(s.reference.clone())),
                        ("commit".to_string(), opt_string(s.commit.as_deref())),
                        ("sha256".to_string(), opt_string(s.sha256.as_deref())),
                    ])
                })
                .collect();
            let evidence = v
                .verdict
                .evidence
                .iter()
                .map(|e| {
                    Value::Object(vec![
                        ("name".to_string(), Value::String(e.name.clone())),
                        ("sha256".to_string(), Value::String(e.sha256.clone())),
                        ("state".to_string(), Value::String("verified".to_string())),
                    ])
                })
                .collect();
            let checks = v
                .verdict
                .result
                .checks
                .iter()
                .map(|c| {
                    Value::Object(vec![
                        ("name".to_string(), Value::String(c.name.clone())),
                        ("status".to_string(), Value::String(c.status.clone())),
                        ("detail".to_string(), Value::String(c.detail.clone())),
                        ("digest".to_string(), opt_string(c.digest.as_deref())),
                    ])
                })
                .collect();
            let inputs = Value::Object(vec![
                (
                    "runner".to_string(),
                    Value::String(v.verdict.inputs.runner.clone()),
                ),
                (
                    "toolchain".to_string(),
                    Value::String(v.verdict.inputs.toolchain.clone()),
                ),
                ("os".to_string(), Value::String(v.verdict.inputs.os.clone())),
                (
                    "triplet".to_string(),
                    Value::String(v.verdict.inputs.triplet.clone()),
                ),
                (
                    "tebako_version".to_string(),
                    Value::String(v.verdict.inputs.tebako_version.clone()),
                ),
                (
                    "source_commit".to_string(),
                    Value::String(v.verdict.inputs.source_commit.clone()),
                ),
            ]);
            let signature = Value::Object(vec![
                (
                    "signed".to_string(),
                    Value::Bool(v.verdict.signature.signed),
                ),
                (
                    "state".to_string(),
                    Value::String(v.signature_state.to_string()),
                ),
                ("classical".to_string(), arm_json(v.classical.as_ref())),
                ("pqc".to_string(), arm_json(v.pqc.as_ref())),
            ]);
            Value::Object(vec![
                ("path".to_string(), Value::String(v.path.clone())),
                ("source".to_string(), Value::String(v.source.to_string())),
                ("sidecar".to_string(), Value::String(v.sidecar.to_string())),
                ("id".to_string(), Value::String(v.verdict.id.clone())),
                ("kind".to_string(), Value::String(v.verdict.kind.clone())),
                (
                    "created_at".to_string(),
                    Value::String(v.verdict.created_at.clone()),
                ),
                (
                    "result".to_string(),
                    Value::String(v.verdict.result.status.clone()),
                ),
                ("inputs".to_string(), inputs),
                ("subject".to_string(), Value::Array(subjects)),
                ("evidence".to_string(), Value::Array(evidence)),
                ("checks".to_string(), Value::Array(checks)),
                ("signature".to_string(), signature),
            ])
        })
        .collect();
    Value::Object(vec![
        (
            DOCUMENT_KEY.to_string(),
            Value::Number(DOCUMENT_VERSION.to_string()),
        ),
        ("target".to_string(), Value::String(target.to_string())),
        (
            "verified".to_string(),
            Value::Number(verified.len().to_string()),
        ),
        ("verdicts".to_string(), Value::Array(verdicts)),
    ])
}

pub fn subject_summary(subject: &[SubjectRow]) -> String {
    subject
        .iter()
        .map(|s| {
            let mut text = format!("{} {}", s.kind, s.reference);
            if let Some(commit) = &s.commit {
                let short: String = commit.chars().take(12).collect();
                text.push_str(&format!("@{short}"));
            }
            if let Some(sha) = &s.sha256 {
                let short: String = sha.chars().take(12).collect();
                text.push_str(&format!(" sha256:{short}"));
            }
            text
        })
        .collect::<Vec<_>>()
        .join(", ")
}
