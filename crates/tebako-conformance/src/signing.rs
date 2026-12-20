//! Signing capability boundary (spec 09 §5/§5b): the kit's OpenPGP
//! verification is a cargo feature (`signing`, default ON). Compiled out,
//! every verification check fails closed with the named
//! `SigningCompiledOut` class rather than skipping silently.

use std::path::PathBuf;

use crate::error::ConformanceError;

/// The named refusal when the kit is built without `signing`.
pub const SIGNING_COMPILED_OUT: &str = "SigningCompiledOut";

#[derive(Debug, Clone)]
pub struct VerifyFailure {
    pub class: String,
    pub code: i32,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictInput {
    Trusted,
    Untrusted,
    Invalid,
    None,
}

#[derive(Debug, Clone)]
pub enum ArmResult {
    Ok(&'static str),
    Error {
        class: &'static str,
        exit_code: i32,
        detail: String,
    },
}

#[cfg(not(feature = "signing"))]
fn compiled_out_detail() -> String {
    "tebako-conformance was built without the `signing` feature; OpenPGP verification is compiled out (rebuild with --features signing)"
        .to_string()
}

/// Build the verification keyring: the supplied armored public key files,
/// or the embedded tamatebako roots (the root in effect + predecessors)
/// when no override is given.
fn append_key(ring: &mut Vec<u8>, key: &[u8]) {
    #[cfg(feature = "signing")]
    {
        if let Ok(binary) = tebako_signer::dearmor_bytes(key) {
            ring.extend_from_slice(&binary);
            return;
        }
    }
    ring.extend_from_slice(key);
    ring.push(b'\n');
}

pub fn build_keyring(trust_keys: &[PathBuf]) -> Result<Vec<u8>, ConformanceError> {
    if trust_keys.is_empty() {
        #[cfg(feature = "signing")]
        {
            let mut ring = Vec::new();
            append_key(&mut ring, tebako_signer::root_public_key().as_bytes());
            for (_, key) in tebako_signer::predecessor_roots() {
                append_key(&mut ring, key.as_bytes());
            }
            return Ok(ring);
        }
        #[cfg(not(feature = "signing"))]
        {
            return Ok(Vec::new());
        }
    }
    let mut ring = Vec::new();
    for path in trust_keys {
        let bytes = std::fs::read(path).map_err(|e| {
            ConformanceError::io(format!("cannot read trust key {}: {e}", path.display()))
        })?;
        append_key(&mut ring, &bytes);
    }
    Ok(ring)
}

/// Verify a detached signature over `data`. Returns the issuer keyid on a
/// Trusted outcome; an invalid arm is exit 71, an untrusted signer 72.
pub fn verify_detached(keyring: &[u8], data: &[u8], asc: &[u8]) -> Result<String, VerifyFailure> {
    #[cfg(feature = "signing")]
    {
        use tebako_signer::VerifyOutcome;
        let first = tebako_signer::verify_detached_full(keyring, data, asc);
        match first {
            Ok(VerifyOutcome::Trusted(keyid)) => Ok(keyid),
            Ok(VerifyOutcome::Invalid(keyid)) => Err(VerifyFailure {
                class: "DeclaredArmInvalid".to_string(),
                code: 71,
                detail: format!(
                    "invalid signature (issuer {})",
                    keyid.unwrap_or_else(|| "unknown".to_string())
                ),
            }),
            Ok(VerifyOutcome::Untrusted(keyid)) => Err(VerifyFailure {
                class: "UntrustedSigner".to_string(),
                code: 72,
                detail: format!("signer {keyid} is not in the trusted keyring"),
            }),
            Err(first_err) => {
                if let Ok(dearmored) = tebako_signer::dearmor_bytes(asc) {
                    if dearmored.as_slice() != asc {
                        return match tebako_signer::verify_detached_full(keyring, data, &dearmored)
                        {
                            Ok(VerifyOutcome::Trusted(keyid)) => Ok(keyid),
                            Ok(VerifyOutcome::Invalid(keyid)) => Err(VerifyFailure {
                                class: "DeclaredArmInvalid".to_string(),
                                code: 71,
                                detail: format!(
                                    "invalid signature (issuer {})",
                                    keyid.unwrap_or_else(|| "unknown".to_string())
                                ),
                            }),
                            Ok(VerifyOutcome::Untrusted(keyid)) => Err(VerifyFailure {
                                class: "UntrustedSigner".to_string(),
                                code: 72,
                                detail: format!("signer {keyid} is not in the trusted keyring"),
                            }),
                            Err(e) => Err(VerifyFailure {
                                class: "DeclaredArmInvalid".to_string(),
                                code: 71,
                                detail: format!("cannot verify signature: {e}"),
                            }),
                        };
                    }
                }
                Err(VerifyFailure {
                    class: "DeclaredArmInvalid".to_string(),
                    code: 71,
                    detail: format!("cannot verify signature: {first_err}"),
                })
            }
        }
    }
    #[cfg(not(feature = "signing"))]
    {
        let _ = (keyring, data, asc);
        Err(VerifyFailure {
            class: SIGNING_COMPILED_OUT.to_string(),
            code: 65,
            detail: compiled_out_detail(),
        })
    }
}

/// The armored-key fingerprint for the registry head signing block.
pub fn key_fingerprint(armored_key: &[u8]) -> Result<String, String> {
    #[cfg(feature = "signing")]
    {
        tebako_signer::public_key_fingerprint(armored_key).map_err(|e| e.to_string())
    }
    #[cfg(not(feature = "signing"))]
    {
        let _ = armored_key;
        Err(format!("{SIGNING_COMPILED_OUT}: {}", compiled_out_detail()))
    }
}

pub fn pqc_capability_enabled() -> bool {
    #[cfg(feature = "signing")]
    {
        matches!(
            tebako_signer::pqc::capability(),
            tebako_signer::pqc::Capability::Enabled
        )
    }
    #[cfg(not(feature = "signing"))]
    {
        false
    }
}

/// The spec 09 §5b declared-arms adjudication rule, expressed for the
/// resolver vectors without exposing the signer's types in the kit API.
pub fn adjudicate_arms(
    classical_declared: bool,
    pqc_declared: bool,
    classical_verdict: VerdictInput,
    pqc_verdict: VerdictInput,
    capability_enabled: bool,
) -> ArmResult {
    #[cfg(feature = "signing")]
    {
        use tebako_signer::pqc::{adjudicate, ArmVerdict, Capability, DeclaredArms, HybridOutcome};
        fn map_verdict(v: VerdictInput) -> Option<ArmVerdict> {
            match v {
                VerdictInput::Trusted => Some(ArmVerdict::Trusted("0123456789abcdef".into())),
                VerdictInput::Untrusted => Some(ArmVerdict::Untrusted("0123456789abcdef".into())),
                VerdictInput::Invalid => Some(ArmVerdict::Invalid(Some("0123456789abcdef".into()))),
                VerdictInput::None => None,
            }
        }
        let declared = DeclaredArms {
            classical: classical_declared,
            pqc: pqc_declared,
        };
        let capability = if capability_enabled {
            Capability::Enabled
        } else {
            Capability::CompiledOut
        };
        let outcome = adjudicate(
            &declared,
            &(map_verdict(classical_verdict), map_verdict(pqc_verdict)),
            capability,
        );
        match outcome {
            HybridOutcome::UnsignedArtifact => ArmResult::Ok("unsigned"),
            HybridOutcome::AuthenticatedClassical { .. } => {
                ArmResult::Ok("authenticated-classical")
            }
            HybridOutcome::AuthenticatedPqc { .. } => ArmResult::Ok("authenticated-pqc"),
            HybridOutcome::AuthenticatedHybrid { .. } => ArmResult::Ok("authenticated-hybrid"),
            HybridOutcome::InvalidArm { arm, keyid } => ArmResult::Error {
                class: "DeclaredArmInvalid",
                exit_code: 71,
                detail: format!(
                    "the declared {} arm is invalid (keyid {})",
                    arm.name(),
                    keyid.unwrap_or_else(|| "unknown".to_string())
                ),
            },
            HybridOutcome::UntrustedSigner { keyid } => ArmResult::Error {
                class: "UntrustedSigner",
                exit_code: 72,
                detail: format!("signer {keyid} is not in the trusted keyring"),
            },
            HybridOutcome::UnverifiedPqcCapabilityMissing => ArmResult::Error {
                class: "UnverifiedPqcCapabilityMissing",
                exit_code: 71,
                detail: "the only declared arm is the PQC arm and this build lacks the capability"
                    .to_string(),
            },
        }
    }
    #[cfg(not(feature = "signing"))]
    {
        let _ = (
            classical_declared,
            pqc_declared,
            classical_verdict,
            pqc_verdict,
            capability_enabled,
        );
        ArmResult::Error {
            class: SIGNING_COMPILED_OUT,
            exit_code: 65,
            detail: compiled_out_detail(),
        }
    }
}
