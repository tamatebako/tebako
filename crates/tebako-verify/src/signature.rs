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
use tpkg::pqc_profile::{require_pqc_only_from_env, ArmKind, PqcProfile};

use crate::error::{self, VerifyError};
use crate::openpgp::{self, KeySet, Outcome, PgpError};

/// The PQC-only verification policy (spec 09 §5c): `--require-pqc-only` or
/// `TEBAKO_REQUIRE_PQC_ONLY=1` refuses a classical-only signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PqcPolicy {
    /// Any declared arm may authenticate the artifact (the shipped default).
    #[default]
    Any,
    /// At least one PQC-class arm (`pqc` or `ml-dsa87`) must be declared
    /// and verify; a classical-only artifact is refused by name.
    RequirePqcOnly,
}

impl PqcPolicy {
    /// The policy from the command-line flag and the environment
    /// (`TEBAKO_REQUIRE_PQC_ONLY`). An unparseable env value is the named
    /// usage error, never a guess.
    pub fn from_flag_and_env(
        require_pqc_only_flag: bool,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, VerifyError> {
        let env_on = require_pqc_only_from_env(env).map_err(error::usage)?;
        Ok(if require_pqc_only_flag || env_on {
            PqcPolicy::RequirePqcOnly
        } else {
            PqcPolicy::Any
        })
    }

    /// True when the policy is [`PqcPolicy::RequirePqcOnly`].
    pub fn is_pqc_only(self) -> bool {
        matches!(self, PqcPolicy::RequirePqcOnly)
    }
}

/// One arm's verification result.
#[derive(Debug, Clone)]
pub struct ArmReport {
    /// `classical`, `pqc` or `ml-dsa87` (the arm's wire name, owned by
    /// `tpkg::pqc_profile`).
    pub arm: &'static str,
    /// The PQC profile the arm belongs to: `hybrid` for the `pqc` arm,
    /// `cnsa2` for the `ml-dsa87` (CNSA 2.0) arm; `None` for the
    /// classical arm.
    pub profile: Option<&'static str>,
    /// The signature file.
    pub file: String,
    /// `trusted`, `untrusted`, `invalid` or `unsupported` (a well-formed
    /// signature whose algorithm this verifier does not implement).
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
            (
                "profile".to_string(),
                match self.profile {
                    Some(p) => Value::String(p.to_string()),
                    None => Value::Null,
                },
            ),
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
    /// `trusted`, `invalid`, `untrusted`, `unsupported`, `pqc-only-refused`
    /// or `missing`.
    pub state: &'static str,
    /// True when the PQC-only policy governed this verification.
    pub pqc_only: bool,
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
            ("pqc_only".to_string(), Value::Bool(self.pqc_only)),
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
        if self.state == "pqc-only-refused" {
            return vec![VerifyError::finding(
                error::EX_SIGNATURE,
                &self.artifact,
                "pqc-only-classical-refused",
                format!(
                    "pqc-only policy ({}): {} carries only the classical signature arm — a classical-only signature is refused under --require-pqc-only / TEBAKO_REQUIRE_PQC_ONLY=1 (spec 09 §5c); sign it with a PQC arm (tebako sign --pqc-profile cnsa2 --require-pqc-only)",
                    tpkg::pqc_profile::REQUIRE_PQC_ONLY_ENV,
                    self.artifact
                ),
            )];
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
                "unsupported" => out.push(VerifyError::finding(
                    error::EX_SIGNATURE,
                    &arm.file,
                    "signature-algorithm-unsupported",
                    format!(
                        "the {} arm{} is well-formed but its signature algorithm is not one this verifier implements{}",
                        arm.arm,
                        arm.profile
                            .map(|p| format!(" (profile {p})"))
                            .unwrap_or_default(),
                        arm.detail
                            .as_ref()
                            .map(|d| format!(": {d}"))
                            .unwrap_or_default()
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

/// The profile an arm belongs to (`None` for the classical arm).
fn arm_profile(arm: ArmKind) -> Option<&'static str> {
    match arm {
        ArmKind::Classical => None,
        ArmKind::Pqc => Some(PqcProfile::Hybrid.name()),
        ArmKind::MlDsa87 => Some(PqcProfile::Cnsa2.name()),
    }
}

/// Verify the detached signature(s) over `artifact`. `explicit` are the
/// signature files named on the command line (empty ⇒ the default
/// `<artifact>.asc` / `<artifact>.pqc.asc` / `<artifact>.ml-dsa87.asc`
/// siblings when present).
pub fn verify_artifact(
    artifact: &Path,
    explicit: &[PathBuf],
    keys: &KeySet,
) -> Result<SignatureReport, VerifyError> {
    verify_artifact_with_policy(artifact, explicit, keys, PqcPolicy::Any)
}

/// [`verify_artifact`] under a PQC-only policy (spec 09 §5c): a bundle
/// whose only declared arm is classical is refused by name.
pub fn verify_artifact_with_policy(
    artifact: &Path,
    explicit: &[PathBuf],
    keys: &KeySet,
    policy: PqcPolicy,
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
    let mut files: Vec<(PathBuf, ArmKind)> = Vec::new();
    if explicit.is_empty() {
        for arm in [ArmKind::Classical, ArmKind::Pqc, ArmKind::MlDsa87] {
            let path = artifact.with_file_name(format!("{name}{}", arm.suffix()));
            if path.is_file() {
                files.push((path, arm));
            }
        }
        if files.is_empty() {
            return Err(VerifyError::finding(
                error::EX_SIGNATURE,
                &artifact.display().to_string(),
                "signature-missing",
                format!(
                    "no signature file for {name} — expected `{name}.asc`, `{name}.pqc.asc` and/or `{name}.ml-dsa87.asc` beside the artifact, or pass the signature paths explicitly"
                ),
            ));
        }
    } else {
        for path in explicit {
            let fname = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let arm = ArmKind::of_sidecar(&fname).unwrap_or(ArmKind::Classical);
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
                arm: arm.name(),
                profile: arm_profile(arm),
                file: label,
                state: "trusted",
                keyid: Some(keyid),
                primary_keyid: Some(primary_keyid),
                fingerprint: Some(fingerprint),
                algorithm: Some(algorithm),
                detail: None,
            }),
            Ok(Outcome::Untrusted(keyid)) => arms.push(ArmReport {
                arm: arm.name(),
                profile: arm_profile(arm),
                file: label,
                state: "untrusted",
                keyid: if keyid.is_empty() { None } else { Some(keyid) },
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some("signer not in the trusted key set".to_string()),
            }),
            Ok(Outcome::Invalid(keyid)) => arms.push(ArmReport {
                arm: arm.name(),
                profile: arm_profile(arm),
                file: label,
                state: "invalid",
                keyid,
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some("signature does not verify".to_string()),
            }),
            Err(PgpError::Unsupported(detail)) => arms.push(ArmReport {
                arm: arm.name(),
                profile: arm_profile(arm),
                file: label,
                state: "unsupported",
                keyid: None,
                primary_keyid: None,
                fingerprint: None,
                algorithm: None,
                detail: Some(detail),
            }),
            Err(e) => arms.push(ArmReport {
                arm: arm.name(),
                profile: arm_profile(arm),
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
    let has_pqc_arm = arms
        .iter()
        .any(|a| ArmKind::parse(a.arm).map(ArmKind::is_pqc).unwrap_or(false));
    let state = if arms.is_empty() {
        "missing"
    } else if policy.is_pqc_only() && !has_pqc_arm {
        "pqc-only-refused"
    } else if arms.iter().any(|a| a.state == "invalid") {
        "invalid"
    } else if arms.iter().any(|a| a.state == "unsupported") {
        "unsupported"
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
        pqc_only: policy.is_pqc_only(),
    })
}
