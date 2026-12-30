//! `certificate` — the offline verifier of a package completion
//! certificate (spec 48 §2/§3, tebako#1393): the receiving-side
//! attestation that the government / air-gap checklist was run against a
//! delivered bundle.
//!
//! The verification rules live HERE once: `tebako completion verify`
//! (the full CLI, librnp engine + store keyring) and the standalone
//! `tebako-verify certificate` (pure-Rust engine + embedded roots +
//! `--anchors`) share them (spec 14: no duplicated verification rules).
//!
//! The certificate (`completion.json`, schema 1) is always signed: the
//! manifest, the deterministic human summary (`COMPLETION.txt`, optional
//! `COMPLETION.html`), every embedded evidence copy, every `.sha256`
//! sidecar and the certificate's own sidecar each carry a classical arm
//! (and a PQC arm when the certificate records a `pqc_keyid` /
//! `required_arms` names `pqc`); the recorded signer identity must be
//! the identity that signed `completion.json`, and every checklist
//! `trust_binding` pin must match. Any missing or invalid item fails
//! closed: evidence findings are 83 (`EX_COMPLETION`), malformed shape is
//! 65, an invalid or missing arm is 71, an untrusted signer is 72.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::error::{
    VerifyError, EX_EVIDENCE as EX_COMPLETION, EX_IO, EX_MANIFEST, EX_SIGNATURE, EX_TRUST, EX_USAGE,
};
use crate::sig::{KeyringSource, SigVerdict, SignatureVerifier};

/// The completion certificate schema version this verifier speaks.
pub const CERTIFICATE_SCHEMA_VERSION: u64 = 1;
/// The `--json` document's schema key and version (`completion_verify_schema`).
pub const VERIFY_DOCUMENT_KEY: &str = "completion_verify_schema";
pub const VERIFY_DOCUMENT_VERSION: u64 = 1;

const CERT_FILE: &str = "completion.json";
const HUMAN_FILE: &str = "COMPLETION.txt";
const HTML_FILE: &str = "COMPLETION.html";
const EVIDENCE_PREFIX: &str = "evidence/bundle/";
const SIGNATURES_PREFIX: &str = "signatures/";

fn err(code: i32, message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, code)
}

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

fn read_text(path: &Path) -> Result<String, VerifyError> {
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
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn get_string(v: &Value, key: &str, code: i32, ctx: &str) -> Result<String, VerifyError> {
    match v.find(key) {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(err(code, format!("{ctx}: field '{key}' must be a string"))),
        None => Err(err(code, format!("{ctx}: missing field '{key}'"))),
    }
}

fn get_opt_string(
    v: &Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<Option<String>, VerifyError> {
    match v.find(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(err(
            code,
            format!("{ctx}: field '{key}' must be a string or null"),
        )),
    }
}

fn get_bool(v: &Value, key: &str, code: i32, ctx: &str) -> Result<bool, VerifyError> {
    match v.find(key) {
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(err(code, format!("{ctx}: field '{key}' must be a bool"))),
        None => Err(err(code, format!("{ctx}: missing field '{key}'"))),
    }
}

fn get_u64(v: &Value, key: &str, code: i32, ctx: &str) -> Result<u64, VerifyError> {
    match v.find(key) {
        Some(Value::Number(n)) => n.parse::<u64>().map_err(|_| {
            err(
                code,
                format!("{ctx}: field '{key}' must be an unsigned integer"),
            )
        }),
        Some(_) => Err(err(code, format!("{ctx}: field '{key}' must be a number"))),
        None => Err(err(code, format!("{ctx}: missing field '{key}'"))),
    }
}

fn get_array<'a>(
    v: &'a Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<&'a [Value], VerifyError> {
    match v.find(key) {
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(err(code, format!("{ctx}: field '{key}' must be an array"))),
        None => Err(err(code, format!("{ctx}: missing field '{key}'"))),
    }
}

fn signature_rel(rel: &str, pqc: bool) -> String {
    format!(
        "{SIGNATURES_PREFIX}{rel}{}",
        if pqc { ".pqc.asc" } else { ".asc" }
    )
}

/// One verified signature-arm row (rendered by `--json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmRow {
    pub path: String,
    pub arm: String,
    pub keyid: String,
    pub covers: String,
    pub state: String,
}

/// One evaluated checklist row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRow {
    pub kind: String,
    pub required: bool,
    pub status: String,
    pub finding: String,
    pub detail: String,
    pub evidence: Vec<String>,
}

/// What `completion verify` checked.
#[derive(Debug, Clone)]
pub struct VerifyOutcome {
    pub target: PathBuf,
    pub checklist_id: String,
    pub checks: Vec<CheckRow>,
    pub evidence: usize,
    pub keyid: String,
    pub fingerprint: String,
    pub pqc_keyid: Option<String>,
    pub arms: Vec<ArmRow>,
}

impl VerifyOutcome {
    pub fn summary(&self) -> String {
        format!(
            "tebako completion verify: OK — {}, checklist {}, {} check(s) passed, {} evidence file(s), signer {} (fingerprint {}){}, {} signature arm(s) verified",
            self.target.display(),
            self.checklist_id,
            self.checks.len(),
            self.evidence,
            self.keyid,
            self.fingerprint,
            match &self.pqc_keyid {
                Some(k) => format!(" + pqc {k}"),
                None => String::new(),
            },
            self.arms.len()
        )
    }

    pub fn to_json(&self) -> Value {
        obj(vec![
            (VERIFY_DOCUMENT_KEY, jnum(VERIFY_DOCUMENT_VERSION)),
            ("target", s(&self.target.to_string_lossy())),
            ("verified", Value::Bool(true)),
            ("checklist_id", s(&self.checklist_id)),
            ("checks", jnum(self.checks.len() as u64)),
            ("evidence", jnum(self.evidence as u64)),
            (
                "signer",
                obj(vec![
                    ("keyid", s(&self.keyid)),
                    ("fingerprint", s(&self.fingerprint)),
                    (
                        "pqc_keyid",
                        self.pqc_keyid.as_deref().map(s).unwrap_or(Value::Null),
                    ),
                ]),
            ),
            (
                "arms",
                Value::Array(
                    self.arms
                        .iter()
                        .map(|a| {
                            obj(vec![
                                ("path", s(&a.path)),
                                ("arm", s(&a.arm)),
                                ("keyid", s(&a.keyid)),
                                ("covers", s(&a.covers)),
                                ("state", s(&a.state)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "check_rows",
                Value::Array(
                    self.checks
                        .iter()
                        .map(|r| {
                            obj(vec![
                                ("kind", s(&r.kind)),
                                ("required", Value::Bool(r.required)),
                                ("status", s(&r.status)),
                                ("finding", s(&r.finding)),
                                ("detail", s(&r.detail)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

/// Verify one detached signature arm through the supplied engine.
fn verify_signature(
    verifier: &dyn SignatureVerifier,
    keyring: &[u8],
    target_path: &Path,
    sig_path: &Path,
) -> Result<String, VerifyError> {
    let target = std::fs::read(target_path).map_err(|e| {
        err(
            EX_COMPLETION,
            format!("evidence-missing: {}: {e}", target_path.display()),
        )
    })?;
    let signature = std::fs::read(sig_path).map_err(|e| {
        err(
            EX_SIGNATURE,
            format!(
                "signature-arm-missing: cannot read {}: {e}",
                sig_path.display()
            ),
        )
    })?;
    match verifier.verify_detached(keyring, &target, &signature) {
        Ok(SigVerdict::Trusted { keyid, .. }) => Ok(keyid),
        Ok(SigVerdict::Untrusted(keyid)) => Err(err(
            EX_TRUST,
            format!(
                "signature-untrusted: '{}' is signed by an untrusted key (keyid {keyid}) — import the signer's public key into the trusted keyring or pass --anchors <public-key>",
                sig_path.display()
            ),
        )),
        Ok(SigVerdict::Invalid(_)) => Err(err(
            EX_SIGNATURE,
            format!(
                "signature-invalid: '{}' is invalid (forged or the covered bytes changed)",
                sig_path.display()
            ),
        )),
        Err(e) => Err(err(
            EX_SIGNATURE,
            format!(
                "signature-invalid: '{}' cannot be checked: {e}",
                sig_path.display()
            ),
        )),
    }
}

fn signature_issuer_fingerprint(signature: &[u8]) -> Result<String, String> {
    crate::openpgp::signature_issuer_fingerprint(signature).map_err(|e| e.to_string())
}

/// A certificate source materialized in a directory: the directory
/// itself or a `.tar.gz` extracted to a temp dir that lives as long as
/// this guard.
struct StagedCert {
    root: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

fn stage_certificate_source(target: &Path) -> Result<StagedCert, VerifyError> {
    let meta = std::fs::symlink_metadata(target).map_err(|e| {
        err(
            EX_IO,
            format!(
                "certificate target {} is not accessible: {e}",
                target.display()
            ),
        )
    })?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        return Ok(StagedCert {
            root: target.to_path_buf(),
            _temp: None,
        });
    }
    if !meta.is_file() {
        return Err(err(
            EX_USAGE,
            format!(
                "certificate target {} is neither a certificate directory nor a .tar.gz archive",
                target.display()
            ),
        ));
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !(name.ends_with(".tar.gz") || name.ends_with(".tgz")) {
        return Err(err(
            EX_USAGE,
            format!(
                "unsupported certificate archive {} — expected a directory or a .tar.gz archive",
                target.display()
            ),
        ));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-completion-")
        .tempdir()
        .map_err(|e| {
            err(
                EX_IO,
                format!("cannot create a temp dir for the certificate: {e}"),
            )
        })?;
    crate::archive::extract_tar_gz_safely(target, temp.path(), crate::archive::Symlinks::Refuse)?;
    let root = if temp.path().join(CERT_FILE).is_file() {
        temp.path().to_path_buf()
    } else {
        let candidates: Vec<PathBuf> = std::fs::read_dir(temp.path())
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", temp.path().display())))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join(CERT_FILE).is_file())
            .collect();
        if candidates.len() != 1 {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "{} does not contain a completion certificate (no {CERT_FILE} at the root or inside a single top-level directory)",
                    target.display()
                ),
            ));
        }
        candidates.into_iter().next().unwrap()
    };
    Ok(StagedCert {
        root,
        _temp: Some(temp),
    })
}

pub fn verify(
    target: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<VerifyOutcome, VerifyError> {
    let staged = stage_certificate_source(target)?;
    let root = &staged.root;
    let cert_path = root.join(CERT_FILE);
    let cert_text = read_text(&cert_path).map_err(|_| {
        err(
            EX_MANIFEST,
            format!(
                "completion certificate {} carries no {CERT_FILE} — not a certificate directory or archive",
                target.display()
            ),
        )
    })?;
    let doc = tebako_json::parse(&cert_text)
        .map_err(|e| err(EX_MANIFEST, format!("{CERT_FILE} is not valid JSON: {e}")))?;
    let ctx = "completion.json";
    let schema = get_u64(&doc, "completion_certificate_schema", EX_MANIFEST, ctx)?;
    if schema != CERTIFICATE_SCHEMA_VERSION {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{CERT_FILE} carries completion_certificate_schema {schema} — this tebako speaks {CERTIFICATE_SCHEMA_VERSION}; upgrade"
            ),
        ));
    }
    if !get_bool(&doc, "signed", EX_MANIFEST, ctx)? {
        return Err(err(
            EX_SIGNATURE,
            format!("{CERT_FILE} claims signed: false — a completion certificate is always signed"),
        ));
    }
    let checklist = doc.find("checklist").ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{CERT_FILE}: missing field 'checklist'"),
        )
    })?;
    let checklist_id = get_string(checklist, "id", EX_MANIFEST, ctx)?;
    let required_arms: Vec<String> = get_array(checklist, "required_arms", EX_MANIFEST, ctx)?
        .iter()
        .map(|v| {
            v.as_string().ok_or_else(|| {
                err(
                    EX_MANIFEST,
                    format!("{CERT_FILE}: checklist.required_arms must be strings"),
                )
            })
        })
        .collect::<Result<_, _>>()?;
    let signer = doc
        .find("signer")
        .ok_or_else(|| err(EX_MANIFEST, format!("{CERT_FILE}: missing field 'signer'")))?;
    let keyid = get_string(signer, "keyid", EX_MANIFEST, ctx)?;
    let fingerprint = get_string(signer, "fingerprint", EX_MANIFEST, ctx)?.to_uppercase();
    let arm_fingerprint = get_string(signer, "arm_fingerprint", EX_MANIFEST, ctx)?.to_uppercase();
    let pqc_keyid = get_opt_string(signer, "pqc_keyid", EX_MANIFEST, ctx)?;
    let pqc_fingerprint =
        get_opt_string(signer, "pqc_fingerprint", EX_MANIFEST, ctx)?.map(|v| v.to_uppercase());

    // -- checks: every required row must be pass; no row may fail.
    let check_values = get_array(&doc, "checks", EX_MANIFEST, ctx)?;
    if check_values.is_empty() {
        return Err(err(
            EX_COMPLETION,
            format!("{CERT_FILE} records no check rows — nothing to verify"),
        ));
    }
    let mut checks: Vec<CheckRow> = Vec::new();
    for (i, row) in check_values.iter().enumerate() {
        let rctx = format!("{CERT_FILE} checks[{i}]");
        let kind = get_string(row, "kind", EX_MANIFEST, &rctx)?;
        let required = get_bool(row, "required", EX_MANIFEST, &rctx)?;
        let status = get_string(row, "status", EX_MANIFEST, &rctx)?;
        let finding = get_string(row, "finding", EX_MANIFEST, &rctx)?;
        let detail = get_string(row, "detail", EX_MANIFEST, &rctx)?;
        let ev: Vec<String> = row
            .find("evidence")
            .and_then(|v| match v {
                Value::Array(items) => Some(
                    items
                        .iter()
                        .filter_map(Value::as_string)
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        if status == "fail" {
            return Err(err(
                EX_COMPLETION,
                format!("check-failed: {kind} ({finding}) — {detail}"),
            ));
        }
        if required && status != "pass" {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "check-not-passed: required check {kind} is '{status}' ({finding}) — {detail}"
                ),
            ));
        }
        if !matches!(status.as_str(), "pass" | "skip" | "fail") {
            return Err(err(
                EX_MANIFEST,
                format!("{rctx}: unknown status '{status}'"),
            ));
        }
        checks.push(CheckRow {
            kind,
            required,
            status,
            finding,
            detail,
            evidence: ev,
        });
    }

    // -- evidence copies + per-asset sidecars + completeness.
    let evidence_values = get_array(&doc, "evidence", EX_MANIFEST, ctx)?;
    let mut evidence_paths: BTreeSet<String> = BTreeSet::new();
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    allowed.insert(CERT_FILE.to_string());
    allowed.insert(format!("{CERT_FILE}.sha256"));
    for (i, item) in evidence_values.iter().enumerate() {
        let ectx = format!("{CERT_FILE} evidence[{i}]");
        let path = get_string(item, "path", EX_MANIFEST, &ectx)?;
        let bundle_path = get_string(item, "bundle_path", EX_MANIFEST, &ectx)?;
        let sha256 = get_string(item, "sha256", EX_MANIFEST, &ectx)?;
        let size = get_u64(item, "size", EX_MANIFEST, &ectx)?;
        if !safe_rel_path(&path) || !path.starts_with(EVIDENCE_PREFIX) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: evidence path '{path}' is not under {EVIDENCE_PREFIX}"),
            ));
        }
        if !safe_rel_path(&bundle_path) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: bundle_path '{bundle_path}' is not a safe relative path"),
            ));
        }
        if !is_sha256_hex(&sha256) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: sha256 '{sha256}' is malformed"),
            ));
        }
        if !evidence_paths.insert(path.clone()) {
            return Err(err(
                EX_MANIFEST,
                format!("{ectx}: evidence path '{path}' is listed twice"),
            ));
        }
        let full = root.join(&path);
        let bytes = std::fs::read(&full).map_err(|_| {
            err(
                EX_COMPLETION,
                format!("evidence-missing: certificate evidence file '{path}' is absent"),
            )
        })?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(&sha256) {
            return Err(err(
                EX_COMPLETION,
                format!("evidence-digest-mismatch: '{path}' — recorded {sha256}, actual {actual}"),
            ));
        }
        if bytes.len() as u64 != size {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "evidence-size-mismatch: '{path}' — recorded {size}, actual {}",
                    bytes.len()
                ),
            ));
        }
        let sidecar_rel = format!("{path}.sha256");
        let sidecar = read_text(&root.join(&sidecar_rel)).map_err(|_| {
            err(
                EX_COMPLETION,
                format!("sidecar-missing: '{sidecar_rel}' is absent"),
            )
        })?;
        verify_sidecar(&sidecar_rel, &sidecar, &path, &sha256)?;
        allowed.insert(path.clone());
        allowed.insert(sidecar_rel);
    }

    // -- human summary (+ optional html).
    let human = doc
        .find("human")
        .ok_or_else(|| err(EX_MANIFEST, format!("{CERT_FILE}: missing field 'human'")))?;
    let txt_path = get_string(human, "path", EX_MANIFEST, ctx)?;
    let txt_sha = get_string(human, "sha256", EX_MANIFEST, ctx)?;
    if txt_path != HUMAN_FILE {
        return Err(err(
            EX_MANIFEST,
            format!("{CERT_FILE}: human.path is '{txt_path}', expected {HUMAN_FILE}"),
        ));
    }
    let txt_bytes = std::fs::read(root.join(&txt_path)).map_err(|_| {
        err(
            EX_COMPLETION,
            format!("human-summary-missing: '{txt_path}' is absent"),
        )
    })?;
    let actual = sha256_hex(&txt_bytes);
    if !actual.eq_ignore_ascii_case(&txt_sha) {
        return Err(err(
            EX_COMPLETION,
            format!("human-digest-mismatch: '{txt_path}' — recorded {txt_sha}, actual {actual}"),
        ));
    }
    let human_sidecar_rel = format!("{txt_path}.sha256");
    let human_sidecar = read_text(&root.join(&human_sidecar_rel)).map_err(|_| {
        err(
            EX_COMPLETION,
            format!("sidecar-missing: '{human_sidecar_rel}' is absent"),
        )
    })?;
    verify_sidecar(&human_sidecar_rel, &human_sidecar, &txt_path, &txt_sha)?;
    allowed.insert(txt_path);
    allowed.insert(human_sidecar_rel);
    if let Some(html) = human.find("html").filter(|v| !matches!(v, Value::Null)) {
        let html_path = get_string(html, "path", EX_MANIFEST, ctx)?;
        let html_sha = get_string(html, "sha256", EX_MANIFEST, ctx)?;
        if html_path != HTML_FILE {
            return Err(err(
                EX_MANIFEST,
                format!("{CERT_FILE}: human.html.path is '{html_path}', expected {HTML_FILE}"),
            ));
        }
        let bytes = std::fs::read(root.join(&html_path)).map_err(|_| {
            err(
                EX_COMPLETION,
                format!("human-html-missing: '{html_path}' is absent"),
            )
        })?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(&html_sha) {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "human-digest-mismatch: '{html_path}' — recorded {html_sha}, actual {actual}"
                ),
            ));
        }
        let sc_rel = format!("{html_path}.sha256");
        let sc = read_text(&root.join(&sc_rel)).map_err(|_| {
            err(
                EX_COMPLETION,
                format!("sidecar-missing: '{sc_rel}' is absent"),
            )
        })?;
        verify_sidecar(&sc_rel, &sc, &html_path, &html_sha)?;
        allowed.insert(html_path);
        allowed.insert(sc_rel);
    }

    // -- completion.json's own sidecar.
    let cert_bytes =
        std::fs::read(&cert_path).map_err(|e| err(EX_IO, format!("{CERT_FILE}: {e}")))?;
    let cert_sha = sha256_hex(&cert_bytes);
    let cert_sidecar_rel = format!("{CERT_FILE}.sha256");
    let cert_sidecar = read_text(&root.join(&cert_sidecar_rel)).map_err(|_| {
        err(
            EX_COMPLETION,
            format!("sidecar-missing: '{cert_sidecar_rel}' is absent"),
        )
    })?;
    verify_sidecar(&cert_sidecar_rel, &cert_sidecar, CERT_FILE, &cert_sha)?;

    // -- bundle identity bindings against the embedded manifest/descriptor.
    let bundle_doc = doc
        .find("bundle")
        .ok_or_else(|| err(EX_MANIFEST, format!("{CERT_FILE}: missing field 'bundle'")))?;
    let manifest_sha = get_string(bundle_doc, "manifest_sha256", EX_MANIFEST, ctx)?;
    let descriptor_sha = get_string(bundle_doc, "descriptor_sha256", EX_MANIFEST, ctx)?;
    let manifest_item = find_evidence(evidence_values, "BUNDLE.files.yaml", EX_COMPLETION)?;
    if !manifest_item.eq_ignore_ascii_case(&manifest_sha) {
        return Err(err(
            EX_COMPLETION,
            format!(
                "bundle-manifest-mismatch: bundle.manifest_sha256 is {manifest_sha}, the embedded BUNDLE.files.yaml hashes to {manifest_item}"
            ),
        ));
    }
    let descriptor_item = find_evidence(evidence_values, "BUNDLE.yaml", EX_COMPLETION)?;
    if !descriptor_item.eq_ignore_ascii_case(&descriptor_sha) {
        return Err(err(
            EX_COMPLETION,
            format!(
                "bundle-descriptor-mismatch: bundle.descriptor_sha256 is {descriptor_sha}, the embedded BUNDLE.yaml hashes to {descriptor_item}"
            ),
        ));
    }
    if let Some(profile) = bundle_doc
        .find("profile")
        .filter(|v| !matches!(v, Value::Null))
    {
        let pid = get_string(profile, "id", EX_MANIFEST, ctx)?;
        let psha = get_string(profile, "sha256", EX_MANIFEST, ctx)?;
        let embedded = find_evidence(evidence_values, "home/profile/profile.yaml", EX_COMPLETION)?;
        if !embedded.eq_ignore_ascii_case(&psha) {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "profile-digest-mismatch: bundle.profile.sha256 ({pid}) is {psha}, the embedded profile hashes to {embedded}"
                ),
            ));
        }
    }

    // -- signature arms + trust binding, against the trusted keyring
    // (embedded roots + $TEBAKO_HOME + --anchors).
    let signatures = doc.find("signatures").ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{CERT_FILE}: missing field 'signatures'"),
        )
    })?;
    let arm_values = get_array(signatures, "arms", EX_MANIFEST, ctx)?;
    let sidecar_values = get_array(signatures, "sidecars", EX_MANIFEST, ctx)?;
    let mut arms: Vec<(String, String, String, String)> = Vec::new(); // path, arm, keyid, covers
    let mut seen_arms: BTreeSet<(String, String)> = BTreeSet::new();
    for (i, arm) in arm_values.iter().enumerate() {
        let actx = format!("{CERT_FILE} signatures.arms[{i}]");
        let path = get_string(arm, "path", EX_MANIFEST, &actx)?;
        let kind = get_string(arm, "arm", EX_MANIFEST, &actx)?;
        let arm_keyid = get_string(arm, "keyid", EX_MANIFEST, &actx)?;
        let covers = get_string(arm, "covers", EX_MANIFEST, &actx)?;
        if !matches!(kind.as_str(), "classical" | "pqc") {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: arm '{kind}' is unknown — expected classical or pqc"),
            ));
        }
        if !safe_rel_path(&path) || !path.starts_with(SIGNATURES_PREFIX) {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: path '{path}' is not under {SIGNATURES_PREFIX}"),
            ));
        }
        if !safe_rel_path(&covers) {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: covers '{covers}' is not a safe path"),
            ));
        }
        let expected_path = signature_rel(&covers, kind == "pqc");
        if path != expected_path {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: arm path '{path}' does not match its covers '{covers}' (expected {expected_path})"),
            ));
        }
        if !seen_arms.insert((kind.clone(), covers.clone())) {
            return Err(err(
                EX_MANIFEST,
                format!("{actx}: duplicate {kind} arm for '{covers}'"),
            ));
        }
        let want_keyid = if kind == "classical" {
            keyid.clone()
        } else {
            pqc_keyid.clone().ok_or_else(|| {
                err(
                    EX_MANIFEST,
                    format!("{actx}: PQC arm present but the certificate records no pqc_keyid"),
                )
            })?
        };
        if !arm_keyid.eq_ignore_ascii_case(&want_keyid) {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "signature-keyid-mismatch: arm '{path}' declares keyid {arm_keyid}, the signer is {want_keyid}"
                ),
            ));
        }
        allowed.insert(path.clone());
        arms.push((path, kind, arm_keyid, covers));
    }
    // Every sidecar listed must exist and verify; its arm is required.
    for (i, item) in sidecar_values.iter().enumerate() {
        let sctx = format!("{CERT_FILE} signatures.sidecars[{i}]");
        let path = get_string(item, "path", EX_MANIFEST, &sctx)?;
        let artifact = get_string(item, "artifact", EX_MANIFEST, &sctx)?;
        let sha256 = get_string(item, "sha256", EX_MANIFEST, &sctx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(EX_MANIFEST, format!("{sctx}: sha256 is malformed")));
        }
        let text = read_text(&root.join(&path)).map_err(|_| {
            err(
                EX_COMPLETION,
                format!("sidecar-missing: '{path}' is absent"),
            )
        })?;
        verify_sidecar(&path, &text, &artifact, &sha256)?;
        if !allowed.contains(&artifact) {
            return Err(err(
                EX_MANIFEST,
                format!("{sctx}: sidecar artifact '{artifact}' is not a declared certificate file"),
            ));
        }
        allowed.insert(path);
    }
    // Required targets: completion.json, the human summary (+html), every
    // evidence copy, every sidecar.
    let mut required_targets: BTreeSet<String> = BTreeSet::new();
    required_targets.insert(CERT_FILE.to_string());
    required_targets.insert(format!("{CERT_FILE}.sha256"));
    required_targets.insert(HUMAN_FILE.to_string());
    required_targets.insert(format!("{HUMAN_FILE}.sha256"));
    if human
        .find("html")
        .filter(|v| !matches!(v, Value::Null))
        .is_some()
    {
        required_targets.insert(HTML_FILE.to_string());
        required_targets.insert(format!("{HTML_FILE}.sha256"));
    }
    for path in &evidence_paths {
        required_targets.insert(path.clone());
        required_targets.insert(format!("{path}.sha256"));
    }
    let pqc_required = pqc_keyid.is_some() || required_arms.iter().any(|a| a == "pqc");
    if required_arms.iter().any(|a| a == "pqc") && pqc_keyid.is_none() {
        return Err(err(
            EX_SIGNATURE,
            "signature-arm-missing: the checklist requires a PQC arm but the certificate records no pqc_keyid",
        ));
    }
    for target in &required_targets {
        let has_classical = arms
            .iter()
            .any(|(_, kind, _, covers)| kind == "classical" && covers == target);
        if !has_classical {
            return Err(err(
                EX_SIGNATURE,
                format!("signature-arm-missing: '{target}' has no classical signature arm"),
            ));
        }
        if pqc_required
            && !arms
                .iter()
                .any(|(_, kind, _, covers)| kind == "pqc" && covers == target)
        {
            return Err(err(
                EX_SIGNATURE,
                format!("signature-arm-missing: '{target}' has no PQC signature arm"),
            ));
        }
    }
    // Completeness: no undeclared file, no missing arm file.
    let disk_files = collect_cert_files(root)?;
    for file in &disk_files {
        if !allowed.contains(file) {
            return Err(err(
                EX_COMPLETION,
                format!("unexpected-file: '{file}' is not declared in {CERT_FILE}"),
            ));
        }
    }
    for (path, _, _, _) in &arms {
        if !disk_files.contains(path) {
            return Err(err(
                EX_SIGNATURE,
                format!("signature-arm-missing: '{path}' is absent"),
            ));
        }
    }
    let keyring = keyring
        .keyring()
        .map_err(|e| err(EX_TRUST, format!("cannot load the trusted keyring: {e}")))?;
    let mut arm_rows = Vec::new();
    let mut classical_sig: Option<Vec<u8>> = None;
    let mut pqc_sig: Option<Vec<u8>> = None;
    for (path, kind, _arm_keyid, covers) in &arms {
        let target_path = root.join(covers);
        let sig_path = root.join(path);
        let verified_keyid = verify_signature(verifier, &keyring, &target_path, &sig_path)?;
        if covers == CERT_FILE {
            let bytes = std::fs::read(&sig_path)
                .map_err(|e| err(EX_IO, format!("cannot read {path}: {e}")))?;
            if kind == "classical" {
                classical_sig = Some(bytes);
            } else {
                pqc_sig = Some(bytes);
            }
        }
        arm_rows.push(ArmRow {
            path: path.clone(),
            arm: kind.clone(),
            keyid: verified_keyid,
            covers: covers.clone(),
            state: "trusted".to_string(),
        });
    }
    // Trust binding: the certificate's recorded signer identity must be
    // the identity that actually signed completion.json, and any pins the
    // checklist declares must match.
    let classical_sig = classical_sig.ok_or_else(|| {
        err(
            EX_SIGNATURE,
            "signature-arm-missing: no classical signature arm covers completion.json",
        )
    })?;
    let issuer = signature_issuer_fingerprint(&classical_sig).map_err(|e| {
        err(
            EX_SIGNATURE,
            format!("cannot read the classical signature's issuer fingerprint: {e}"),
        )
    })?;
    if !issuer.eq_ignore_ascii_case(&arm_fingerprint) {
        return Err(err(
            EX_COMPLETION,
            format!(
                "trust-fingerprint-mismatch: the classical arm's issuer fingerprint is {issuer}, the certificate records arm_fingerprint {arm_fingerprint}"
            ),
        ));
    }
    if let Some(pqc_sig) = &pqc_sig {
        let pqc_issuer = signature_issuer_fingerprint(pqc_sig).map_err(|e| {
            err(
                EX_SIGNATURE,
                format!("cannot read the PQC signature's issuer fingerprint: {e}"),
            )
        })?;
        match &pqc_fingerprint {
            Some(want) if want.eq_ignore_ascii_case(&pqc_issuer) => {}
            Some(want) => {
                return Err(err(
                    EX_COMPLETION,
                    format!(
                        "trust-pqc-fingerprint-mismatch: the PQC arm's issuer fingerprint is {pqc_issuer}, the certificate records {want}"
                    ),
                ))
            }
            None => {
                return Err(err(
                    EX_COMPLETION,
                    "trust-binding-missing: a PQC arm is present but the certificate records no pqc_fingerprint",
                ))
            }
        }
    }
    let tb = checklist.find("trust_binding").ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{CERT_FILE}: missing checklist.trust_binding"),
        )
    })?;
    if let Some(want) = get_opt_string(tb, "keyid", EX_MANIFEST, ctx)? {
        if !want.eq_ignore_ascii_case(&keyid) {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "trust-keyid-mismatch: the checklist pins keyid {want}, the signer is {keyid}"
                ),
            ));
        }
    }
    if let Some(want) = get_opt_string(tb, "fingerprint", EX_MANIFEST, ctx)? {
        if !want.eq_ignore_ascii_case(&fingerprint) {
            return Err(err(
                EX_COMPLETION,
                format!(
                    "trust-fingerprint-mismatch: the checklist pins fingerprint {want}, the signer is {fingerprint}"
                ),
            ));
        }
    }
    if let Some(want) = get_opt_string(tb, "pqc_keyid", EX_MANIFEST, ctx)? {
        match &pqc_keyid {
            Some(k) if k.eq_ignore_ascii_case(&want) => {}
            _ => {
                return Err(err(
                    EX_COMPLETION,
                    format!("trust-pqc-keyid-mismatch: the checklist pins PQC keyid {want}"),
                ))
            }
        }
    }
    if let Some(want) = get_opt_string(tb, "pqc_fingerprint", EX_MANIFEST, ctx)? {
        match &pqc_fingerprint {
            Some(fp) if fp.eq_ignore_ascii_case(&want) => {}
            _ => {
                return Err(err(
                    EX_COMPLETION,
                    format!(
                        "trust-pqc-fingerprint-mismatch: the checklist pins PQC fingerprint {want}"
                    ),
                ))
            }
        }
    }

    Ok(VerifyOutcome {
        target: target.to_path_buf(),
        checklist_id,
        checks,
        evidence: evidence_paths.len(),
        keyid,
        fingerprint,
        pqc_keyid,
        arms: arm_rows,
    })
}

fn find_evidence(evidence: &[Value], bundle_path: &str, code: i32) -> Result<String, VerifyError> {
    for item in evidence {
        if item
            .find("bundle_path")
            .and_then(Value::as_string)
            .as_deref()
            == Some(bundle_path)
        {
            return item
                .find("sha256")
                .and_then(Value::as_string)
                .ok_or_else(|| {
                    err(
                        code,
                        format!("evidence row for {bundle_path} carries no sha256"),
                    )
                });
        }
    }
    Err(err(
        code,
        format!("evidence-missing: the certificate carries no copy of {bundle_path}"),
    ))
}

fn verify_sidecar(
    sidecar_rel: &str,
    text: &str,
    artifact: &str,
    expected_sha: &str,
) -> Result<(), VerifyError> {
    let first = text.lines().next().unwrap_or_default().trim();
    let mut parts = first.split_whitespace();
    let sha = parts.next().unwrap_or_default();
    let name = parts.next().unwrap_or_default().trim_start_matches('*');
    let base = artifact.rsplit('/').next().unwrap_or(artifact);
    if !is_sha256_hex(sha) {
        return Err(err(
            EX_COMPLETION,
            format!("sidecar-malformed: '{sidecar_rel}' carries no 64-hex digest"),
        ));
    }
    if name != base {
        return Err(err(
            EX_COMPLETION,
            format!("sidecar-malformed: '{sidecar_rel}' names '{name}', expected '{base}'"),
        ));
    }
    if !sha.eq_ignore_ascii_case(expected_sha) {
        return Err(err(
            EX_COMPLETION,
            format!(
                "sidecar-mismatch: '{sidecar_rel}' records {sha}, the artifact hashes to {expected_sha}"
            ),
        ));
    }
    Ok(())
}

fn collect_cert_files(root: &Path) -> Result<BTreeSet<String>, VerifyError> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) -> Result<(), VerifyError> {
        let read = std::fs::read_dir(dir)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", dir.display())))?;
        for entry in read.flatten() {
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| err(EX_IO, format!("cannot stat {}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(err(
                    EX_COMPLETION,
                    format!(
                        "unexpected-file: '{}' is a symlink — a certificate carries regular files only",
                        path.display()
                    ),
                ));
            }
            if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(base)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                out.insert(rel);
            }
        }
        Ok(())
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out)?;
    Ok(out)
}
