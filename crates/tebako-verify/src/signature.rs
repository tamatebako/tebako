//! `signature` — verify detached OpenPGP signatures over an artifact
//! against the trusted key set (embedded roots + `--keyring` /
//! `--anchors`), verifying every declared arm (classical `.asc`, PQC
//! `.pqc.asc`).
//!
//! The semantics mirror `tebako-pkg verify` (spec 09 §5b's declared-arms
//! rule): both arms declared (present) ⇒ both must verify Trusted; an
//! invalid arm never falls back to the other; an untrusted signer is the
//! 72 class; an invalid signature is 71; no arm at all is a missing
//! signature (71).

use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::error::{self, VerifyError};
use crate::openpgp::{self, KeySet, Outcome};

/// One arm's verification result.
#[derive(Debug, Clone)]
pub struct ArmReport {
    /// `classical` or `pqc`.
    pub arm: &'static str,
    /// The signature file.
    pub file: String,
    /// `trusted`, `untrusted` or `invalid`.
    pub state: &'static str,
    pub keyid: Option<String>,
    pub primary_keyid: Option<String>,
    pub fingerprint: Option<String>,
    pub algorithm: Option<String>,
    pub detail: Option<String>,
}

impl ArmReport {
    pub fn to_json(&self) -> Value {
        let opt = |v: &Option<String>| match v {
            Some(s) => Value::String(s.clone()),
            None => Value::Null,
        };
        Value::Object(vec![
            ("arm".to_string(), Value::String(self.arm.to_string())),
            ("file".to_string(), Value::String(self.file.clone())),
            ("state".to_string(), Value::String(self.state.to_string())),
            ("keyid".to_string(), opt(&self.keyid)),
            ("primary_keyid".to_string(), opt(&self.primary_keyid)),
            ("fingerprint".to_string(), opt(&self.fingerprint)),
            ("algorithm".to_string(), opt(&self.algorithm)),
            ("detail".to_string(), opt(&self.detail)),
        ])
    }
}

/// The aggregate verification result of one artifact.
#[derive(Debug, Clone)]
pub struct SignatureReport {
    pub artifact: String,
    pub artifact_sha256: String,
    pub arms: Vec<ArmReport>,
    /// `trusted`, `invalid`, `untrusted` or `missing`.
    pub state: &'static str,
}

impl SignatureReport {
    pub fn to_json(&self) -> Value {
        Value::Object(vec![
            ("artifact".to_string(), Value::String(self.artifact.clone())),
            (
                "artifact_sha256".to_string(),
                Value::String(self.artifact_sha256.clone()),
            ),
            ("state".to_string(), Value::String(self.state.to_string())),
            (
                "arms".to_string(),
                Value::Array(self.arms.iter().map(ArmReport::to_json).collect()),
            ),
        ])
    }

    /// The named exit code of the aggregate state.
    pub fn exit_code(&self) -> i32 {
        match self.state {
            "trusted" => 0,
            "untrusted" => error::EX_TRUST,
            _ => error::EX_SIGNATURE,
        }
    }

    /// The named findings of a non-trusted result.
    pub fn findings(&self) -> Vec<VerifyError> {
        if self.state == "trusted" {
            return Vec::new();
        }
        let mut out = Vec::new();
        for arm in &self.arms {
            match arm.state {
                "trusted" => {}
                "untrusted" => out.push(VerifyError::finding(
                    error::EX_TRUST,
                    &arm.file,
                    "signature-untrusted",
                    format!(
                        "{} arm is signed by key {} which is not in the trusted key set — supply the signer's public key through `--keyring` / `--anchors`",
                        arm.arm,
                        arm.keyid.clone().unwrap_or_else(|| "unknown".into())
                    ),
                )),
                _ => out.push(VerifyError::finding(
                    error::EX_SIGNATURE,
                    &arm.file,
                    "signature-invalid",
                    format!(
                        "{} arm does not verify{}",
                        arm.arm,
                        arm.detail
                            .as_ref()
                            .map(|d| format!(": {d}"))
                            .unwrap_or_default()
                    ),
                )),
            }
        }
        out
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Verify the detached signature(s) over `artifact`. `explicit` are the
/// signature files named on the command line (empty ⇒ the default
/// `<artifact>.asc` / `<artifact>.pqc.asc` siblings when present).
pub fn verify_artifact(
    artifact: &Path,
    explicit: &[PathBuf],
    keys: &KeySet,
) -> Result<SignatureReport, VerifyError> {
    let meta = std::fs::metadata(artifact)
        .map_err(|e| error::io(format!("cannot read artifact {}: {e}", artifact.display())))?;
    if !meta.is_file() {
        return Err(error::usage(format!(
            "{} is not a regular file",
            artifact.display()
        )));
    }
    let data = std::fs::read(artifact)
        .map_err(|e| error::io(format!("cannot read artifact {}: {e}", artifact.display())))?;
    let name = artifact
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut files: Vec<(PathBuf, &'static str)> = Vec::new();
    if explicit.is_empty() {
        let classical = artifact.with_file_name(format!("{name}.asc"));
        let pqc = artifact.with_file_name(format!("{name}.pqc.asc"));
        if classical.is_file() {
            files.push((classical, "classical"));
        }
        if pqc.is_file() {
            files.push((pqc, "pqc"));
        }
        if files.is_empty() {
            return Err(VerifyError::finding(
                error::EX_SIGNATURE,
                &artifact.display().to_string(),
                "signature-missing",
                format!(
                    "no signature file for {name} — expected `{name}.asc` and/or `{name}.pqc.asc` beside the artifact, or pass the signature paths explicitly"
                ),
            ));
        }
    } else {
        for path in explicit {
            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let arm = if fname.ends_with(".pqc.asc") {
                "pqc"
            } else {
                "classical"
            };
            files.push((path.clone(), arm));
        }
    }

    let mut arms = Vec::new();
    for (path, arm) in files {
        let label = path.display().to_string();
        let bytes = std::fs::read(&path).map_err(|e| {
            error::io(format!(
                "cannot read signature file {}: {e}",
                path.display()
            ))
        })?;
        match openpgp::verify_detached(keys, &data, &bytes) {
            Ok(Outcome::Trusted {
                keyid,
                primary_keyid,
                fingerprint,
                algorithm,
            }) => arms.push(ArmReport {
                arm,
                file: label,
                state: "trusted",
                keyid: Some(keyid),
                primary_keyid: Some(primary_keyid),
                fingerprint: Some(fingerprint),
                algorithm: Some(algorithm),
                detail: None,
            }),
            Ok(Outcome::Untrusted(keyid)) => arms.push(ArmReport {
                arm,
                file: label,
                state: "untrusted",
                keyid: if keyid.is_empty() { None } else { Some(keyid) },
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some("signer not in the trusted key set".to_string()),
            }),
            Ok(Outcome::Invalid(keyid)) => arms.push(ArmReport {
                arm,
                file: label,
                state: "invalid",
                keyid,
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some("signature does not verify".to_string()),
            }),
            Err(e) => arms.push(ArmReport {
                arm,
                file: label,
                state: "invalid",
                keyid: None,
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some(e.to_string()),
            }),
        }
    }
    let state = if arms.is_empty() {
        "missing"
    } else if arms.iter().any(|a| a.state == "invalid") {
        "invalid"
    } else if arms.iter().any(|a| a.state == "untrusted") {
        "untrusted"
    } else {
        "trusted"
    };
    Ok(SignatureReport {
        artifact: artifact.display().to_string(),
        artifact_sha256: sha256_hex(&data),
        arms,
        state,
    })
}
