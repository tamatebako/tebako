//! Keyless (OIDC-backed) CI signing — the signing-side exchange
//! (spec 09 §11, tebako#1276).
//!
//! A signing-enabled factory release leg holds no long-lived private
//! key: it asks the self-operated signing authority for the detached
//! signature, proving its identity per request with the GitHub Actions
//! OIDC token. This module is the exchange grammar and its verification:
//!
//! - [`SignRequest`] — the canonical request body (`TEBAKO-SIGN-REQUEST-V1`)
//!   the leg posts with the artifact bytes.
//! - [`Attestation`] — the signed identity attestation
//!   (`TEBAKO-SIGN-ATTESTATION-V1`) the authority returns beside the
//!   artifact's `.asc`: the verified OIDC claims, the digest, and the
//!   sha256 of each returned signature. An armored canonical-line
//!   statement in the §2/§8 shape; its detached signature verifies
//!   against the root keyring exactly like an artifact `.asc`.
//! - [`OidcClaims`] + [`Policy`] + [`adjudicate`] — the authority's
//!   identity check: token shape/issuer/audience/lifetime first, then
//!   the allow-list on the immutable GitHub IDs and the workflow, ref,
//!   event, environment, artifact and arm constraints.
//! - [`verify_keyless_artifact`] — the evidence check: the artifact's
//!   `.asc` verifies through the UNCHANGED consumer path
//!   (`verify_detached_full` against the root keyring — no new
//!   verification semantics), the attestation verifies against the same
//!   keyring, and the binding ties both to the bytes.
//!
//! The consumer verification path does not change in any detail: the
//! authority signs with the root-certified signing instrument, so every
//! reader of spec 09 §4/§5/§5b/§9/§10 accepts the signature with no
//! knowledge that the authority exists.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};
use tebako_json::Value as Json;

use crate::error::SignerError;
use crate::keys::keyid_bytes_from_fingerprint;
use crate::sign::{
    dearmor_bytes, sign_detached, signature_issuer_fingerprint, verify_detached_full, VerifyOutcome,
};

/// Request format identifier (spec 09 §11.3).
pub const REQUEST_FORMAT: &str = "TEBAKO-SIGN-REQUEST-V1";
/// Attestation format identifier.
pub const ATTESTATION_FORMAT: &str = "TEBAKO-SIGN-ATTESTATION-V1";
/// HTTP response envelope identifier.
pub const RESPONSE_FORMAT: &str = "TEBAKO-SIGN-RESPONSE-V1";
/// HTTP refusal envelope identifier.
pub const REFUSAL_FORMAT: &str = "TEBAKO-SIGN-REFUSAL-V1";
/// The attestation envelope's opening marker.
pub const ATTESTATION_MARKER_BEGIN: &str = "-----BEGIN TEBAKO SIGN ATTESTATION-----";
/// The detached-signature block's opening marker.
pub const SIGNATURE_MARKER_BEGIN: &str = "-----BEGIN PGP SIGNATURE-----";
/// The only accepted OIDC issuer (GitHub Actions).
pub const OIDC_ISSUER: &str = "https://token.actions.githubusercontent.com";
/// The classical arm token (spec 09 §5b's `<asset>.asc`).
pub const CLASSICAL_ARM: &str = "classical";
/// The PQC arm token (spec 09 §5b's `<asset>.pqc.asc`).
pub const PQC_ARM: &str = "pqc";
/// The default maximum token lifetime (`exp - iat`, seconds).
pub const MAX_TOKEN_LIFETIME_SECS: u64 = 900;
/// The default accepted clock skew on `nbf`/`iat` (seconds).
pub const CLOCK_SKEW_SECS: u64 = 60;
/// The default request-body size limit (bytes).
pub const MAX_ARTIFACT_BYTES: u64 = 256 * 1024 * 1024;

/// `oidc-token-invalid` — the presented token fails verification.
pub const REFUSAL_OIDC_TOKEN_INVALID: &str = "oidc-token-invalid";
/// `identity-not-authorized` — no policy entry admits the identity/request.
pub const REFUSAL_IDENTITY_NOT_AUTHORIZED: &str = "identity-not-authorized";
/// `request-malformed` — the request body is not the canonical shape.
pub const REFUSAL_REQUEST_MALFORMED: &str = "request-malformed";
/// `digest-mismatch` — the posted bytes are not the bytes the request names.
pub const REFUSAL_DIGEST_MISMATCH: &str = "digest-mismatch";
/// `artifact-too-large` — the posted bytes exceed the authority's limit.
pub const REFUSAL_ARTIFACT_TOO_LARGE: &str = "artifact-too-large";
/// `arm-unavailable` — a requested arm cannot be served.
pub const REFUSAL_ARM_UNAVAILABLE: &str = "arm-unavailable";
/// `authority-unavailable` — client-side transport failure.
pub const REFUSAL_AUTHORITY_UNAVAILABLE: &str = "authority-unavailable";
/// `binding-mismatch` — the attestation does not bind to the bytes/request.
pub const REFUSAL_BINDING_MISMATCH: &str = "binding-mismatch";
/// `response-malformed` — client-side: the authority's answer is not the
/// TEBAKO-SIGN-RESPONSE-V1 / TEBAKO-SIGN-REFUSAL-V1 shape.
pub const REFUSAL_RESPONSE_MALFORMED: &str = "response-malformed";
/// `oidc-token-unavailable` — client-side: the job carries no GitHub
/// Actions OIDC token endpoint (`ACTIONS_ID_TOKEN_REQUEST_URL` /
/// `ACTIONS_ID_TOKEN_REQUEST_TOKEN` unset — the workflow lacks
/// `id-token: write`) or the token request failed.
pub const REFUSAL_OIDC_TOKEN_UNAVAILABLE: &str = "oidc-token-unavailable";
/// `untrusted-signer` — client-side: a returned signature (or the
/// attestation) does not verify `Trusted` against the trusted keyring.
pub const REFUSAL_UNTRUSTED_SIGNER: &str = "untrusted-signer";
/// `signature-invalid` — client-side: a returned signature (or the
/// attestation) does not validate against the artifact/evidence bytes.
pub const REFUSAL_SIGNATURE_INVALID: &str = "signature-invalid";

fn refusal(code: &str, detail: impl AsRef<str>) -> SignerError {
    SignerError::Keyless(format!("{code}: {}", detail.as_ref()))
}

/// Lowercase hex sha256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::keys::hex_lower(&Sha256::digest(bytes))
}

fn is_lower_hex(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A canonical-line field value: non-empty and free of control
/// characters (a newline would open a second line in the signed body).
fn check_value(value: &str, what: &str, code: &str) -> Result<(), SignerError> {
    if value.is_empty() {
        return Err(refusal(code, format!("{what} is empty")));
    }
    if value.chars().any(|c| c.is_control()) {
        return Err(refusal(code, format!("{what} carries a control character")));
    }
    Ok(())
}

fn check_digest(value: &str, what: &str) -> Result<(), SignerError> {
    let ok = value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && is_lower_hex(hex));
    if ok {
        Ok(())
    } else {
        Err(refusal(
            REFUSAL_REQUEST_MALFORMED,
            format!("{what} is not `sha256:<64 lowercase hex>`: {value}"),
        ))
    }
}

fn check_arm(arm: &str) -> Result<(), SignerError> {
    if arm == CLASSICAL_ARM || arm == PQC_ARM {
        Ok(())
    } else {
        Err(refusal(
            REFUSAL_REQUEST_MALFORMED,
            format!("unknown arm `{arm}` (want {CLASSICAL_ARM} or {PQC_ARM})"),
        ))
    }
}

fn check_arms(arms: &[String], code: &str) -> Result<(), SignerError> {
    if arms.is_empty() {
        return Err(refusal(code, "arms is empty"));
    }
    let mut seen_pqc = false;
    for arm in arms {
        if arm != CLASSICAL_ARM && arm != PQC_ARM {
            return Err(refusal(
                code,
                format!("unknown arm `{arm}` (want {CLASSICAL_ARM} or {PQC_ARM})"),
            ));
        }
        if arm == PQC_ARM {
            seen_pqc = true;
        } else if seen_pqc {
            return Err(refusal(
                code,
                "arms out of canonical order (classical before pqc)",
            ));
        }
    }
    if arms.iter().filter(|a| a.as_str() == CLASSICAL_ARM).count() > 1
        || arms.iter().filter(|a| a.as_str() == PQC_ARM).count() > 1
    {
        return Err(refusal(code, "arms carries a duplicate"));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// The request body (TEBAKO-SIGN-REQUEST-V1)
// ---------------------------------------------------------------------

/// The canonical request body a keyless signing leg posts with the
/// artifact bytes (spec 09 §11.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignRequest {
    /// The asset name the signature is written beside (spec 09 §5).
    pub artifact: String,
    /// `sha256:<64 lowercase hex>` of the artifact bytes.
    pub digest: String,
    /// Byte count of the artifact bytes.
    pub size: u64,
    /// Requested arms, canonical order: `classical`, optionally `pqc`.
    pub arms: Vec<String>,
    /// Per-request nonce, bound into the attestation.
    pub nonce: String,
}

impl SignRequest {
    /// Build a request for `bytes` with the caller's fresh nonce.
    pub fn new(
        artifact: &str,
        bytes: &[u8],
        arms: &[&str],
        nonce: &str,
    ) -> Result<Self, SignerError> {
        let request = Self {
            artifact: artifact.to_string(),
            digest: format!("sha256:{}", sha256_hex(bytes)),
            size: bytes.len() as u64,
            arms: arms.iter().map(|a| a.to_string()).collect(),
            nonce: nonce.to_string(),
        };
        request.validate()?;
        Ok(request)
    }

    /// Structural validation (canonical shape).
    pub fn validate(&self) -> Result<(), SignerError> {
        let code = REFUSAL_REQUEST_MALFORMED;
        check_value(&self.artifact, "artifact", code)?;
        check_digest(&self.digest, "digest")?;
        check_arms(&self.arms, code)?;
        if !(32..=128).contains(&self.nonce.len()) || !is_lower_hex(&self.nonce) {
            return Err(refusal(
                code,
                format!(
                    "nonce is not 32..128 lowercase hex characters: {}",
                    self.nonce
                ),
            ));
        }
        Ok(())
    }

    /// The canonical body bytes (what the request header carries).
    pub fn render(&self) -> Result<Vec<u8>, SignerError> {
        self.validate()?;
        let mut body = String::new();
        let _ = writeln!(body, "format: {REQUEST_FORMAT}");
        let _ = writeln!(body, "artifact: {}", self.artifact);
        let _ = writeln!(body, "digest: {}", self.digest);
        let _ = writeln!(body, "size: {}", self.size);
        let _ = writeln!(body, "arms: {}", self.arms.join(","));
        let _ = writeln!(body, "nonce: {}", self.nonce);
        Ok(body.into_bytes())
    }

    /// Parse a canonical request body. Field order is fixed; anything
    /// else is the named refusal `request-malformed`.
    pub fn parse(bytes: &[u8]) -> Result<Self, SignerError> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| refusal(REFUSAL_REQUEST_MALFORMED, "request body is not UTF-8"))?;
        let lines: Vec<&str> = text.lines().collect();
        let mut cursor = 0usize;

        let format = take_field(&lines, &mut cursor, "request", "format")?;
        if format != REQUEST_FORMAT {
            return Err(refusal(
                REFUSAL_REQUEST_MALFORMED,
                format!("unknown request format `{format}` (want {REQUEST_FORMAT})"),
            ));
        }
        let artifact = take_field(&lines, &mut cursor, "request", "artifact")?;
        let digest = take_field(&lines, &mut cursor, "request", "digest")?;
        let size = take_field(&lines, &mut cursor, "request", "size")?;
        let arms = take_field(&lines, &mut cursor, "request", "arms")?;
        let nonce = take_field(&lines, &mut cursor, "request", "nonce")?;
        if cursor != lines.len() {
            return Err(refusal(
                REFUSAL_REQUEST_MALFORMED,
                "trailing lines after the canonical request body",
            ));
        }
        let size: u64 = size.parse().map_err(|_| {
            refusal(
                REFUSAL_REQUEST_MALFORMED,
                format!("size is not a byte count: {size}"),
            )
        })?;
        let arms: Vec<String> = arms.split(',').map(|a| a.trim().to_string()).collect();
        let request = Self {
            artifact,
            digest,
            size,
            arms,
            nonce,
        };
        request.validate()?;
        Ok(request)
    }

    /// The authority's pre-sign check: the posted bytes are the bytes the
    /// request names.
    pub fn check_bytes(&self, bytes: &[u8]) -> Result<(), SignerError> {
        let digest = format!("sha256:{}", sha256_hex(bytes));
        if digest != self.digest {
            return Err(refusal(
                REFUSAL_DIGEST_MISMATCH,
                format!(
                    "the posted bytes hash to {digest}, the request names {}",
                    self.digest
                ),
            ));
        }
        if bytes.len() as u64 != self.size {
            return Err(refusal(
                REFUSAL_DIGEST_MISMATCH,
                format!(
                    "the posted bytes are {} long, the request names {}",
                    bytes.len(),
                    self.size
                ),
            ));
        }
        Ok(())
    }

    /// The authority's size limit check.
    pub fn check_size(&self, max_bytes: u64) -> Result<(), SignerError> {
        if self.size > max_bytes {
            return Err(refusal(
                REFUSAL_ARTIFACT_TOO_LARGE,
                format!(
                    "{} bytes exceeds the authority limit {max_bytes}",
                    self.size
                ),
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The attestation (TEBAKO-SIGN-ATTESTATION-V1)
// ---------------------------------------------------------------------

/// One returned signature arm: its name and the sha256 of its armored
/// `.asc` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmSignature {
    /// `classical` or `pqc` (spec 09 §5b).
    pub arm: String,
    /// sha256 (64 lowercase hex) of the returned `.asc` bytes.
    pub signature_sha256: String,
}

/// The verified OIDC identity claims the attestation records (spec 09
/// §11.4): the immutable numeric GitHub IDs anchor identity, the names
/// ride alongside.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Identity {
    /// The token's `iss` claim.
    pub issuer: String,
    /// The token's `sub` claim.
    pub subject: String,
    /// The token's `repository` claim (`owner/repo`).
    pub repository: String,
    /// The token's `repository_id` claim (numeric GitHub ID).
    pub repository_id: String,
    /// The token's `repository_owner_id` claim (numeric GitHub ID).
    pub repository_owner_id: String,
    /// The token's `workflow_ref` claim.
    pub workflow_ref: String,
    /// The token's `job_workflow_ref` claim (empty when absent).
    pub job_workflow_ref: String,
    /// The token's `ref` claim.
    pub ref_name: String,
    /// The token's `sha` claim.
    pub sha: String,
    /// The token's `event_name` claim.
    pub event_name: String,
    /// The token's `run_id` claim.
    pub run_id: String,
    /// The token's `run_attempt` claim.
    pub run_attempt: String,
    /// The token's `environment` claim (empty when absent).
    pub environment: String,
    /// The token's `runner_environment` claim.
    pub runner_environment: String,
}

/// A parsed identity attestation (spec 09 §11.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attestation {
    /// The signed asset name.
    pub artifact: String,
    /// `sha256:<64 lowercase hex>` of the signed artifact bytes.
    pub digest: String,
    /// sha256 of the canonical request body.
    pub request_sha256: String,
    /// The PRIMARY keyid the registry signature pin names (spec 09 §9).
    pub signer_keyid: String,
    /// The signing arm's keyid (the instrument that signed).
    pub signing_subkey_keyid: String,
    /// The returned arms and their signature sha256s (`classical`, then
    /// `pqc` when returned).
    pub arms: Vec<ArmSignature>,
    /// The verified OIDC identity.
    pub identity: Identity,
    /// Attestation creation time (unix seconds).
    pub issued_at: u64,
    /// The request's nonce.
    pub nonce: String,
}

impl Attestation {
    /// Structural validation (canonical shape, grammars, consts).
    pub fn validate(&self) -> Result<(), SignerError> {
        let code = REFUSAL_REQUEST_MALFORMED;
        check_value(&self.artifact, "artifact", code)?;
        check_digest(&self.digest, "digest")?;
        if self.request_sha256.len() != 64 || !is_lower_hex(&self.request_sha256) {
            return Err(refusal(
                code,
                "request_sha256 is not 64 lowercase hex characters",
            ));
        }
        if self.signer_keyid.len() != 16 || !is_lower_hex(&self.signer_keyid) {
            return Err(refusal(
                code,
                "signer_keyid is not 16 lowercase hex characters",
            ));
        }
        if self.signing_subkey_keyid.len() != 16 || !is_lower_hex(&self.signing_subkey_keyid) {
            return Err(refusal(
                code,
                "signing_subkey_keyid is not 16 lowercase hex characters",
            ));
        }
        check_arms(
            &self.arms.iter().map(|a| a.arm.clone()).collect::<Vec<_>>(),
            code,
        )?;
        for arm in &self.arms {
            if arm.signature_sha256.len() != 64 || !is_lower_hex(&arm.signature_sha256) {
                return Err(refusal(
                    code,
                    format!(
                        "arm {} signature_sha256 is not 64 lowercase hex characters",
                        arm.arm
                    ),
                ));
            }
        }
        if self.arms.iter().all(|a| a.arm != CLASSICAL_ARM) {
            return Err(refusal(code, "attestation carries no classical arm"));
        }
        if self.identity.issuer != OIDC_ISSUER {
            return Err(refusal(
                code,
                format!(
                    "identity_issuer is not {OIDC_ISSUER}: {}",
                    self.identity.issuer
                ),
            ));
        }
        for (what, value) in [
            ("identity_subject", &self.identity.subject),
            ("repository", &self.identity.repository),
            ("repository_id", &self.identity.repository_id),
            ("repository_owner_id", &self.identity.repository_owner_id),
            ("workflow_ref", &self.identity.workflow_ref),
            ("ref", &self.identity.ref_name),
            ("sha", &self.identity.sha),
            ("event_name", &self.identity.event_name),
            ("run_id", &self.identity.run_id),
            ("run_attempt", &self.identity.run_attempt),
            ("runner_environment", &self.identity.runner_environment),
        ] {
            check_value(value, what, code)?;
        }
        for (what, value) in [
            ("job_workflow_ref", &self.identity.job_workflow_ref),
            ("environment", &self.identity.environment),
        ] {
            if !value.is_empty() {
                check_value(value, what, code)?;
            }
        }
        if !(32..=128).contains(&self.nonce.len()) || !is_lower_hex(&self.nonce) {
            return Err(refusal(
                code,
                "nonce is not 32..128 lowercase hex characters",
            ));
        }
        Ok(())
    }

    /// The canonical body bytes (the signed region).
    pub fn canonical_body(&self) -> Result<Vec<u8>, SignerError> {
        self.validate()?;
        let id = &self.identity;
        let mut body = String::new();
        let _ = writeln!(body, "format: {ATTESTATION_FORMAT}");
        let _ = writeln!(body, "artifact: {}", self.artifact);
        let _ = writeln!(body, "digest: {}", self.digest);
        let _ = writeln!(body, "request_sha256: {}", self.request_sha256);
        let _ = writeln!(body, "signer_keyid: {}", self.signer_keyid);
        let _ = writeln!(body, "signing_subkey_keyid: {}", self.signing_subkey_keyid);
        for arm in &self.arms {
            let _ = writeln!(body, "arm {}: {}", arm.arm, arm.signature_sha256);
        }
        let _ = writeln!(body, "identity_issuer: {}", id.issuer);
        let _ = writeln!(body, "identity_subject: {}", id.subject);
        let _ = writeln!(body, "repository: {}", id.repository);
        let _ = writeln!(body, "repository_id: {}", id.repository_id);
        let _ = writeln!(body, "repository_owner_id: {}", id.repository_owner_id);
        let _ = writeln!(body, "workflow_ref: {}", id.workflow_ref);
        if !id.job_workflow_ref.is_empty() {
            let _ = writeln!(body, "job_workflow_ref: {}", id.job_workflow_ref);
        }
        let _ = writeln!(body, "ref: {}", id.ref_name);
        let _ = writeln!(body, "sha: {}", id.sha);
        let _ = writeln!(body, "event_name: {}", id.event_name);
        let _ = writeln!(body, "run_id: {}", id.run_id);
        let _ = writeln!(body, "run_attempt: {}", id.run_attempt);
        if !id.environment.is_empty() {
            let _ = writeln!(body, "environment: {}", id.environment);
        }
        let _ = writeln!(body, "runner_environment: {}", id.runner_environment);
        let _ = writeln!(body, "issued_at: {}", self.issued_at);
        let _ = writeln!(body, "nonce: {}", self.nonce);
        Ok(body.into_bytes())
    }

    /// The sha256 of the returned arm's `.asc` bytes, when that arm was
    /// returned.
    pub fn arm_signature_sha256(&self, arm: &str) -> Option<&str> {
        self.arms
            .iter()
            .find(|a| a.arm == arm)
            .map(|a| a.signature_sha256.as_str())
    }

    /// The verified identity as `k=v` fields (spec 09 §11.5's journal
    /// row grammar): the claims the attestation records verbatim, the
    /// optional empty fields omitted.
    pub fn identity_fields(&self) -> String {
        let id = &self.identity;
        let mut out = format!(
            "repository={} repository_id={} repository_owner_id={} workflow_ref={}",
            id.repository, id.repository_id, id.repository_owner_id, id.workflow_ref
        );
        if !id.job_workflow_ref.is_empty() {
            let _ = write!(out, " job_workflow_ref={}", id.job_workflow_ref);
        }
        let _ = write!(
            out,
            " ref={} sha={} event_name={} run_id={} run_attempt={}",
            id.ref_name, id.sha, id.event_name, id.run_id, id.run_attempt
        );
        if !id.environment.is_empty() {
            let _ = write!(out, " environment={}", id.environment);
        }
        let _ = write!(
            out,
            " runner_environment={} identity_issuer={} identity_subject={}",
            id.runner_environment, id.issuer, id.subject
        );
        out
    }

    /// The identity summary line the CI leg prints (spec 09 §11.5):
    /// `identity: <k=v fields>`.
    pub fn identity_line(&self) -> String {
        format!("identity: {}", self.identity_fields())
    }

    /// The `event=keyless-sign` audit-journal line (spec 09 §11.5) for
    /// this attestation: the identity fields, the artifact and digest,
    /// the returned arms and their `.asc` sha256s, the instrument keyids
    /// and the request nonce — the same row the authority keeps.
    pub fn journal_line(&self) -> String {
        let mut out = format!(
            "event=keyless-sign artifact={} digest={} arms={} signer_keyid={} signing_subkey_keyid={}",
            self.artifact,
            self.digest,
            self.arms
                .iter()
                .map(|a| a.arm.as_str())
                .collect::<Vec<_>>()
                .join(","),
            self.signer_keyid,
            self.signing_subkey_keyid
        );
        for arm in &self.arms {
            let _ = write!(out, " arm_{}={}", arm.arm, arm.signature_sha256);
        }
        let _ = write!(
            out,
            " nonce={} issued_at={} {}",
            self.nonce,
            self.issued_at,
            self.identity_fields()
        );
        out
    }
}

/// Produce an attestation envelope: the canonical body framed by the
/// attestation markers and a detached OpenPGP signature over the body
/// (`sign_detached` — the primary fingerprint resolves to the classical
/// signing arm, spec 09 §9's one-arm rule).
pub fn sign_attestation(
    attestation: &Attestation,
    secret_key: &[u8],
    signer_fingerprint: &str,
) -> Result<Vec<u8>, SignerError> {
    let body = attestation.canonical_body()?;
    let signature = sign_detached(&body, secret_key, signer_fingerprint)?;
    let signature = rnp::armor_bytes(&signature, rnp::ops::ArmorType::Signature)
        .map_err(|e| SignerError::Sign(e.to_string()))?;
    let mut out = Vec::new();
    out.extend_from_slice(ATTESTATION_MARKER_BEGIN.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&body);
    out.extend_from_slice(SIGNATURE_MARKER_BEGIN.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&signature);
    Ok(out)
}

/// Parse an attestation envelope — no trust evaluation. Returns the
/// attestation, the canonical body bytes and the dearmored detached
/// signature (the §2/§8 statement shape).
pub fn parse_attestation(bytes: &[u8]) -> Result<(Attestation, Vec<u8>, Vec<u8>), SignerError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| SignerError::Verify("attestation is not UTF-8".into()))?;
    let Some(begin) = text.find(ATTESTATION_MARKER_BEGIN) else {
        return Err(SignerError::Verify(
            "no TEBAKO SIGN ATTESTATION marker".into(),
        ));
    };
    let after_begin = &text[begin + ATTESTATION_MARKER_BEGIN.len()..];
    let after_begin = after_begin.strip_prefix('\n').unwrap_or(after_begin);
    let Some(sig_at) = after_begin.find(SIGNATURE_MARKER_BEGIN) else {
        return Err(SignerError::Verify(
            "no PGP SIGNATURE marker in the attestation".into(),
        ));
    };
    let body = &after_begin[..sig_at];
    let sig_block = &after_begin[sig_at + SIGNATURE_MARKER_BEGIN.len()..];
    let signature = dearmor_bytes(sig_block.as_bytes())
        .map_err(|e| SignerError::Verify(format!("attestation signature does not dearmor: {e}")))?;
    let attestation = parse_attestation_body(body.as_bytes())?;
    Ok((attestation, body.as_bytes().to_vec(), signature))
}

fn parse_attestation_body(body: &[u8]) -> Result<Attestation, SignerError> {
    let text = std::str::from_utf8(body)
        .map_err(|_| refusal(REFUSAL_REQUEST_MALFORMED, "attestation body is not UTF-8"))?;
    let lines: Vec<&str> = text.lines().collect();
    let mut cursor = 0usize;
    let ctx = "attestation";

    let format = take_field(&lines, &mut cursor, ctx, "format")?;
    if format != ATTESTATION_FORMAT {
        return Err(refusal(
            REFUSAL_REQUEST_MALFORMED,
            format!("attestation: unknown format `{format}` (want {ATTESTATION_FORMAT})"),
        ));
    }
    let artifact = take_field(&lines, &mut cursor, ctx, "artifact")?;
    let digest = take_field(&lines, &mut cursor, ctx, "digest")?;
    let request_sha256 = take_field(&lines, &mut cursor, ctx, "request_sha256")?;
    let signer_keyid = take_field(&lines, &mut cursor, ctx, "signer_keyid")?;
    let signing_subkey_keyid = take_field(&lines, &mut cursor, ctx, "signing_subkey_keyid")?;

    let mut arms = Vec::new();
    while lines.get(cursor).is_some_and(|l| l.starts_with("arm ")) {
        let line = take_line(&lines, &mut cursor, ctx)?;
        let rest = line
            .strip_prefix("arm ")
            .ok_or_else(|| refusal(REFUSAL_REQUEST_MALFORMED, "attestation: bad arm line"))?;
        let (arm, sha) = rest.split_once(": ").ok_or_else(|| {
            refusal(
                REFUSAL_REQUEST_MALFORMED,
                "attestation: arm line is not `<arm>: <sha256>`",
            )
        })?;
        arms.push(ArmSignature {
            arm: arm.to_string(),
            signature_sha256: sha.to_string(),
        });
    }

    let issuer = take_field(&lines, &mut cursor, ctx, "identity_issuer")?;
    let subject = take_field(&lines, &mut cursor, ctx, "identity_subject")?;
    let repository = take_field(&lines, &mut cursor, ctx, "repository")?;
    let repository_id = take_field(&lines, &mut cursor, ctx, "repository_id")?;
    let repository_owner_id = take_field(&lines, &mut cursor, ctx, "repository_owner_id")?;
    let workflow_ref = take_field(&lines, &mut cursor, ctx, "workflow_ref")?;
    let job_workflow_ref = if peek_field(&lines, cursor, "job_workflow_ref") {
        take_field(&lines, &mut cursor, ctx, "job_workflow_ref")?
    } else {
        String::new()
    };
    let ref_name = take_field(&lines, &mut cursor, ctx, "ref")?;
    let sha = take_field(&lines, &mut cursor, ctx, "sha")?;
    let event_name = take_field(&lines, &mut cursor, ctx, "event_name")?;
    let run_id = take_field(&lines, &mut cursor, ctx, "run_id")?;
    let run_attempt = take_field(&lines, &mut cursor, ctx, "run_attempt")?;
    let environment = if peek_field(&lines, cursor, "environment") {
        take_field(&lines, &mut cursor, ctx, "environment")?
    } else {
        String::new()
    };
    let runner_environment = take_field(&lines, &mut cursor, ctx, "runner_environment")?;
    let issued_at = take_field(&lines, &mut cursor, ctx, "issued_at")?;
    let nonce = take_field(&lines, &mut cursor, ctx, "nonce")?;
    if cursor != lines.len() {
        return Err(refusal(
            REFUSAL_REQUEST_MALFORMED,
            "attestation: trailing lines after the canonical body",
        ));
    }
    let issued_at: u64 = issued_at.parse().map_err(|_| {
        refusal(
            REFUSAL_REQUEST_MALFORMED,
            format!("attestation: issued_at is not unix seconds: {issued_at}"),
        )
    })?;
    let attestation = Attestation {
        artifact,
        digest,
        request_sha256,
        signer_keyid,
        signing_subkey_keyid,
        arms,
        identity: Identity {
            issuer,
            subject,
            repository,
            repository_id,
            repository_owner_id,
            workflow_ref,
            job_workflow_ref,
            ref_name,
            sha,
            event_name,
            run_id,
            run_attempt,
            environment,
            runner_environment,
        },
        issued_at,
        nonce,
    };
    attestation.validate()?;
    Ok(attestation)
}

fn take_line<'a>(
    lines: &[&'a str],
    cursor: &mut usize,
    context: &str,
) -> Result<&'a str, SignerError> {
    let line = lines.get(*cursor).copied().ok_or_else(|| {
        refusal(
            REFUSAL_REQUEST_MALFORMED,
            format!("{context}: the body ends before its last field"),
        )
    })?;
    *cursor += 1;
    Ok(line)
}

fn take_field(
    lines: &[&str],
    cursor: &mut usize,
    context: &str,
    key: &str,
) -> Result<String, SignerError> {
    let line = take_line(lines, cursor, context)?;
    let prefix = format!("{key}: ");
    line.strip_prefix(&prefix)
        .map(str::to_string)
        .ok_or_else(|| {
            refusal(
                REFUSAL_REQUEST_MALFORMED,
                format!("{context}: expected `{prefix}`, got `{line}`"),
            )
        })
}

fn peek_field(lines: &[&str], cursor: usize, key: &str) -> bool {
    lines
        .get(cursor)
        .is_some_and(|l| l.starts_with(&format!("{key}: ")))
}

/// Verify an attestation envelope against the trusted keyring — the same
/// `verify_detached_full` classification an artifact `.asc` takes
/// (spec 09 §4). An attestation is evidence, never a trust gate.
pub fn verify_attestation(
    keyring: &[u8],
    bytes: &[u8],
) -> Result<(Attestation, VerifyOutcome), SignerError> {
    let (attestation, body, signature) = parse_attestation(bytes)?;
    let outcome = verify_detached_full(keyring, &body, &signature)?;
    Ok((attestation, outcome))
}

/// Check that the attestation binds to the request and the returned
/// signature bytes (and that `signing_subkey_keyid` names the signature's
/// actual issuer). A mismatch is the named refusal `binding-mismatch`.
pub fn check_attestation_binding(
    attestation: &Attestation,
    request: &SignRequest,
    classical_asc: &[u8],
) -> Result<(), SignerError> {
    if attestation.artifact != request.artifact {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            format!(
                "attestation artifact `{}` is not the request's `{}`",
                attestation.artifact, request.artifact
            ),
        ));
    }
    if attestation.digest != request.digest {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            format!(
                "attestation digest `{}` is not the request's `{}`",
                attestation.digest, request.digest
            ),
        ));
    }
    if attestation.nonce != request.nonce {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            "attestation nonce is not the request's nonce",
        ));
    }
    let request_sha = sha256_hex(&request.render()?);
    if attestation.request_sha256 != request_sha {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            "attestation request_sha256 is not sha256(canonical request body)",
        ));
    }
    for arm in &request.arms {
        if attestation.arm_signature_sha256(arm).is_none() {
            return Err(refusal(
                REFUSAL_BINDING_MISMATCH,
                format!("attestation carries no `{arm}` arm the request asked for"),
            ));
        }
    }
    let classical_sha = sha256_hex(classical_asc);
    match attestation.arm_signature_sha256(CLASSICAL_ARM) {
        Some(sha) if sha == classical_sha => {}
        _ => {
            return Err(refusal(
                REFUSAL_BINDING_MISMATCH,
                "attestation arm classical sha256 is not sha256(the returned .asc bytes)",
            ))
        }
    }
    let dearmored = dearmor_bytes(classical_asc)?;
    let issuer_fp = signature_issuer_fingerprint(&dearmored)?;
    let issuer_keyid = crate::keys::hex_lower(&keyid_bytes_from_fingerprint(&issuer_fp)?);
    if issuer_keyid != attestation.signing_subkey_keyid {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            format!(
                "the signature's issuer keyid {issuer_keyid} is not the attestation's signing_subkey_keyid {}",
                attestation.signing_subkey_keyid
            ),
        ));
    }
    Ok(())
}

/// The evidence verdict of a keyless-signed artifact.
#[derive(Debug, Clone)]
pub struct KeylessVerdict {
    /// The parsed attestation.
    pub attestation: Attestation,
    /// The artifact signature's classification through the UNCHANGED
    /// consumer verification path (`verify_detached_full`).
    pub artifact_signature: VerifyOutcome,
    /// The attestation signature's classification against the same keyring.
    pub attestation_signature: VerifyOutcome,
}

/// Verify a keyless-signed artifact's evidence: the artifact's detached
/// `.asc` verifies against the root keyring through the unchanged
/// consumer path, the attestation verifies against the same keyring,
/// and the attestation binds to the artifact's digest and signature
/// bytes. Evidence only — no consumer runs this.
pub fn verify_keyless_artifact(
    keyring: &[u8],
    artifact: &[u8],
    signature_asc: &[u8],
    attestation_bytes: &[u8],
) -> Result<KeylessVerdict, SignerError> {
    let (attestation, body, signature) = parse_attestation(attestation_bytes)?;
    let attestation_signature = verify_detached_full(keyring, &body, &signature)?;

    let dearmored = dearmor_bytes(signature_asc)?;
    let artifact_signature = verify_detached_full(keyring, artifact, &dearmored)?;

    let digest = format!("sha256:{}", sha256_hex(artifact));
    if attestation.digest != digest {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            format!(
                "the artifact hashes to {digest}, the attestation names {}",
                attestation.digest
            ),
        ));
    }
    let classical_sha = sha256_hex(signature_asc);
    match attestation.arm_signature_sha256(CLASSICAL_ARM) {
        Some(sha) if sha == classical_sha => {}
        _ => {
            return Err(refusal(
                REFUSAL_BINDING_MISMATCH,
                "attestation arm classical sha256 is not sha256(the .asc bytes)",
            ))
        }
    }
    let issuer_fp = signature_issuer_fingerprint(&dearmored)?;
    let issuer_keyid = crate::keys::hex_lower(&keyid_bytes_from_fingerprint(&issuer_fp)?);
    if issuer_keyid != attestation.signing_subkey_keyid {
        return Err(refusal(
            REFUSAL_BINDING_MISMATCH,
            format!(
                "the signature's issuer keyid {issuer_keyid} is not the attestation's signing_subkey_keyid {}",
                attestation.signing_subkey_keyid
            ),
        ));
    }
    Ok(KeylessVerdict {
        attestation,
        artifact_signature,
        attestation_signature,
    })
}

// ---------------------------------------------------------------------
// The HTTP envelopes (TEBAKO-SIGN-RESPONSE-V1 / TEBAKO-SIGN-REFUSAL-V1)
// and the request header spelling
// ---------------------------------------------------------------------

/// One returned signature arm: the arm token and the armored `.asc` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArmEnvelope {
    /// `classical` or `pqc`.
    pub arm: String,
    /// The armored detached signature the leg writes as
    /// `<artifact>.asc` / `<artifact>.pqc.asc`.
    pub asc: Vec<u8>,
}

/// The authority's success envelope (`TEBAKO-SIGN-RESPONSE-V1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignResponse {
    /// The returned signature arms.
    pub signatures: Vec<ArmEnvelope>,
    /// The armored `TEBAKO-SIGN-ATTESTATION-V1` envelope.
    pub attestation: Vec<u8>,
}

/// Parse the authority's success envelope (the JSON response body).
pub fn parse_sign_response(text: &str) -> Result<SignResponse, SignerError> {
    let code = REFUSAL_RESPONSE_MALFORMED;
    let doc = tebako_json::parse(text)
        .map_err(|e| refusal(code, format!("the response is not JSON: {e}")))?;
    let format = doc
        .find("format")
        .and_then(|v| v.as_string())
        .ok_or_else(|| refusal(code, "the response carries no `format`"))?;
    if format != RESPONSE_FORMAT {
        return Err(refusal(
            code,
            format!("unknown response format `{format}` (want {RESPONSE_FORMAT})"),
        ));
    }
    let items = match doc.find("signatures") {
        Some(Json::Array(items)) if !items.is_empty() => items.clone(),
        _ => return Err(refusal(code, "the response carries no signatures")),
    };
    let mut signatures = Vec::new();
    for item in &items {
        let arm = item
            .find("arm")
            .and_then(|v| v.as_string())
            .ok_or_else(|| refusal(code, "a signature carries no `arm`"))?;
        check_arm(&arm).map_err(|_| refusal(code, format!("unknown arm `{arm}`")))?;
        let asc = item
            .find("asc")
            .and_then(|v| v.as_string())
            .ok_or_else(|| refusal(code, format!("the `{arm}` signature carries no `asc`")))?;
        if !asc.contains(SIGNATURE_MARKER_BEGIN) {
            return Err(refusal(
                code,
                format!("the `{arm}` arm is not an armored detached signature"),
            ));
        }
        signatures.push(ArmEnvelope {
            arm,
            asc: asc.into_bytes(),
        });
    }
    let attestation = doc
        .find("attestation")
        .and_then(|v| v.as_string())
        .ok_or_else(|| refusal(code, "the response carries no `attestation`"))?;
    if !attestation.contains(ATTESTATION_MARKER_BEGIN) {
        return Err(refusal(
            code,
            "the response's attestation is not a TEBAKO SIGN ATTESTATION envelope",
        ));
    }
    Ok(SignResponse {
        signatures,
        attestation: attestation.into_bytes(),
    })
}

/// The authority's refusal envelope (`TEBAKO-SIGN-REFUSAL-V1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignRefusal {
    /// The named refusal code (spec 09 §11.4).
    pub code: String,
    /// The human detail.
    pub detail: String,
}

/// Parse the authority's refusal envelope (a 4xx response body).
pub fn parse_sign_refusal(text: &str) -> Result<SignRefusal, SignerError> {
    let code = REFUSAL_RESPONSE_MALFORMED;
    let doc = tebako_json::parse(text)
        .map_err(|e| refusal(code, format!("the refusal is not JSON: {e}")))?;
    let format = doc
        .find("format")
        .and_then(|v| v.as_string())
        .ok_or_else(|| refusal(code, "the refusal carries no `format`"))?;
    if format != REFUSAL_FORMAT {
        return Err(refusal(
            code,
            format!("unknown refusal format `{format}` (want {REFUSAL_FORMAT})"),
        ));
    }
    let refusal_code = doc
        .find("code")
        .and_then(|v| v.as_string())
        .filter(|c| !c.is_empty())
        .ok_or_else(|| refusal(code, "the refusal carries no `code`"))?;
    let detail = doc
        .find("detail")
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    Ok(SignRefusal {
        code: refusal_code,
        detail,
    })
}

/// `base64url` without padding — the `X-Tebako-Sign-Request` header
/// encoding (RFC 4648 §5).
pub fn base64url_nopad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(n & 0x3f) as usize] as char);
        }
    }
    out
}

/// Decode a `base64url` no-padding string.
pub fn base64url_decode(value: &str) -> Result<Vec<u8>, SignerError> {
    let code = REFUSAL_REQUEST_MALFORMED;
    let value = value.trim_end_matches('=');
    let mut out = Vec::with_capacity(value.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for c in value.chars() {
        let v = match c {
            'A'..='Z' => (c as u8) - b'A',
            'a'..='z' => (c as u8) - b'a' + 26,
            '0'..='9' => (c as u8) - b'0' + 52,
            '-' => 62,
            '_' => 63,
            _ => return Err(refusal(code, format!("invalid base64url character `{c}`"))),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Ok(out)
}

/// The `X-Tebako-Sign-Request` header value for a request: the canonical
/// body in `base64url` without padding.
pub fn request_header_value(request: &SignRequest) -> Result<String, SignerError> {
    Ok(base64url_nopad(&request.render()?))
}

/// Decode a request from the `X-Tebako-Sign-Request` header value and
/// parse its canonical body.
pub fn request_from_header(value: &str) -> Result<SignRequest, SignerError> {
    SignRequest::parse(&base64url_decode(value)?)
}

// ---------------------------------------------------------------------
// The OIDC identity and the authority policy
// ---------------------------------------------------------------------

/// The GitHub Actions OIDC token claims the authority evaluates
/// (spec 09 §11.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcClaims {
    /// `iss`
    pub issuer: String,
    /// `sub`
    pub subject: String,
    /// `aud` (a single audience string)
    pub audience: String,
    pub repository: String,
    pub repository_id: String,
    pub repository_owner_id: String,
    pub workflow_ref: String,
    pub job_workflow_ref: String,
    pub ref_name: String,
    pub sha: String,
    pub event_name: String,
    pub run_id: String,
    pub run_attempt: String,
    pub environment: String,
    pub runner_environment: String,
    /// `iat`
    pub issued_at: u64,
    /// `nbf`
    pub not_before: u64,
    /// `exp`
    pub expires_at: u64,
}

fn json_claim(claims: &Json, key: &str) -> Option<String> {
    match claims.find(key)? {
        Json::String(s) => Some(s.clone()),
        Json::Number(n) => Some(n.clone()),
        _ => None,
    }
}

fn json_claim_required(claims: &Json, key: &str) -> Result<String, SignerError> {
    json_claim(claims, key).ok_or_else(|| {
        refusal(
            REFUSAL_OIDC_TOKEN_INVALID,
            format!("the token carries no `{key}` claim"),
        )
    })
}

fn json_claim_u64(claims: &Json, key: &str) -> Result<u64, SignerError> {
    match claims.find(key) {
        Some(Json::Number(n)) => n.parse().map_err(|_| {
            refusal(
                REFUSAL_OIDC_TOKEN_INVALID,
                format!("the token's `{key}` claim is not a number"),
            )
        }),
        Some(Json::String(s)) => s.parse().map_err(|_| {
            refusal(
                REFUSAL_OIDC_TOKEN_INVALID,
                format!("the token's `{key}` claim is not a number"),
            )
        }),
        _ => Err(refusal(
            REFUSAL_OIDC_TOKEN_INVALID,
            format!("the token carries no `{key}` claim"),
        )),
    }
}

impl OidcClaims {
    /// Parse a token's payload JSON (the JWT's second segment, decoded).
    /// The JWT signature itself is the authority's check against GitHub's
    /// JWKS before this model is built.
    pub fn from_claims_json(text: &str) -> Result<Self, SignerError> {
        let claims = tebako_json::parse(text).map_err(|e| {
            refusal(
                REFUSAL_OIDC_TOKEN_INVALID,
                format!("the token payload is not JSON: {e}"),
            )
        })?;
        let audience = match claims.find("aud") {
            Some(Json::String(s)) => s.clone(),
            Some(Json::Array(items)) if items.len() == 1 => match &items[0] {
                Json::String(s) => s.clone(),
                _ => {
                    return Err(refusal(
                        REFUSAL_OIDC_TOKEN_INVALID,
                        "the token's `aud` claim is not a string",
                    ))
                }
            },
            _ => {
                return Err(refusal(
                    REFUSAL_OIDC_TOKEN_INVALID,
                    "the token carries no single `aud` claim",
                ))
            }
        };
        Ok(Self {
            issuer: json_claim_required(&claims, "iss")?,
            subject: json_claim_required(&claims, "sub")?,
            audience,
            repository: json_claim_required(&claims, "repository")?,
            repository_id: json_claim_required(&claims, "repository_id")?,
            repository_owner_id: json_claim_required(&claims, "repository_owner_id")?,
            workflow_ref: json_claim_required(&claims, "workflow_ref")?,
            job_workflow_ref: json_claim(&claims, "job_workflow_ref").unwrap_or_default(),
            ref_name: json_claim_required(&claims, "ref")?,
            sha: json_claim_required(&claims, "sha")?,
            event_name: json_claim_required(&claims, "event_name")?,
            run_id: json_claim_required(&claims, "run_id")?,
            run_attempt: json_claim_required(&claims, "run_attempt")?,
            environment: json_claim(&claims, "environment").unwrap_or_default(),
            runner_environment: json_claim_required(&claims, "runner_environment")?,
            issued_at: json_claim_u64(&claims, "iat")?,
            not_before: json_claim_u64(&claims, "nbf")?,
            expires_at: json_claim_u64(&claims, "exp")?,
        })
    }

    /// The attestation identity view of the claims.
    pub fn identity(&self) -> Identity {
        Identity {
            issuer: self.issuer.clone(),
            subject: self.subject.clone(),
            repository: self.repository.clone(),
            repository_id: self.repository_id.clone(),
            repository_owner_id: self.repository_owner_id.clone(),
            workflow_ref: self.workflow_ref.clone(),
            job_workflow_ref: self.job_workflow_ref.clone(),
            ref_name: self.ref_name.clone(),
            sha: self.sha.clone(),
            event_name: self.event_name.clone(),
            run_id: self.run_id.clone(),
            run_attempt: self.run_attempt.clone(),
            environment: self.environment.clone(),
            runner_environment: self.runner_environment.clone(),
        }
    }
}

/// One allow-list entry of the authority policy (spec 09 §11.4): the
/// immutable GitHub IDs anchor the identity; an empty list is
/// unconstrained.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PolicyEntry {
    pub repository_id: String,
    pub repository_owner_id: String,
    pub workflow_refs: Vec<String>,
    pub job_workflow_refs: Vec<String>,
    pub refs: Vec<String>,
    pub event_names: Vec<String>,
    pub environments: Vec<String>,
    pub runner_environments: Vec<String>,
    pub artifacts: Vec<String>,
    pub arms: Vec<String>,
}

/// The authority's own policy document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The exact `aud` every token must carry.
    pub audience: String,
    pub max_token_lifetime_secs: u64,
    pub clock_skew_secs: u64,
    pub max_artifact_bytes: u64,
    pub entries: Vec<PolicyEntry>,
}

impl Policy {
    /// A policy with the default limits.
    pub fn new(audience: &str, entries: Vec<PolicyEntry>) -> Self {
        Self {
            audience: audience.to_string(),
            max_token_lifetime_secs: MAX_TOKEN_LIFETIME_SECS,
            clock_skew_secs: CLOCK_SKEW_SECS,
            max_artifact_bytes: MAX_ARTIFACT_BYTES,
            entries,
        }
    }

    /// Structural validation of the authority's own configuration.
    pub fn validate(&self) -> Result<(), SignerError> {
        if self.audience.is_empty() {
            return Err(refusal(
                REFUSAL_IDENTITY_NOT_AUTHORIZED,
                "the policy carries no audience",
            ));
        }
        if self.entries.is_empty() {
            return Err(refusal(
                REFUSAL_IDENTITY_NOT_AUTHORIZED,
                "the policy carries no entries",
            ));
        }
        for entry in &self.entries {
            if entry.repository_id.is_empty()
                || !entry.repository_id.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(refusal(
                    REFUSAL_IDENTITY_NOT_AUTHORIZED,
                    format!(
                        "policy entry repository_id is not a numeric GitHub ID: `{}`",
                        entry.repository_id
                    ),
                ));
            }
            if entry.repository_owner_id.is_empty()
                || !entry
                    .repository_owner_id
                    .bytes()
                    .all(|b| b.is_ascii_digit())
            {
                return Err(refusal(
                    REFUSAL_IDENTITY_NOT_AUTHORIZED,
                    format!(
                        "policy entry repository_owner_id is not a numeric GitHub ID: `{}`",
                        entry.repository_owner_id
                    ),
                ));
            }
            if entry.workflow_refs.is_empty() {
                return Err(refusal(
                    REFUSAL_IDENTITY_NOT_AUTHORIZED,
                    "policy entry carries no workflow_refs",
                ));
            }
            if entry.artifacts.is_empty() {
                return Err(refusal(
                    REFUSAL_IDENTITY_NOT_AUTHORIZED,
                    "policy entry carries no artifacts",
                ));
            }
            if entry.arms.is_empty() {
                return Err(refusal(
                    REFUSAL_IDENTITY_NOT_AUTHORIZED,
                    "policy entry carries no arms",
                ));
            }
            for arm in &entry.arms {
                check_arm(arm).map_err(|_| {
                    refusal(
                        REFUSAL_IDENTITY_NOT_AUTHORIZED,
                        format!("policy entry allows unknown arm `{arm}`"),
                    )
                })?;
            }
        }
        Ok(())
    }
}

/// Glob match with `*` (any sequence, including empty) and `?` (one
/// character). Used for the `refs` and `artifacts` policy fields.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_ti = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn verify_token(claims: &OidcClaims, policy: &Policy, now_unix: u64) -> Result<(), SignerError> {
    let code = REFUSAL_OIDC_TOKEN_INVALID;
    if claims.issuer != OIDC_ISSUER {
        return Err(refusal(
            code,
            format!("issuer `{}` is not {OIDC_ISSUER}", claims.issuer),
        ));
    }
    if claims.audience != policy.audience {
        return Err(refusal(
            code,
            format!(
                "audience `{}` is not the authority's audience",
                claims.audience
            ),
        ));
    }
    if claims.expires_at <= now_unix {
        return Err(refusal(code, "the token is expired"));
    }
    let skew = policy.clock_skew_secs;
    if claims.not_before > now_unix.saturating_add(skew) {
        return Err(refusal(code, "the token is not valid yet (nbf)"));
    }
    if claims.issued_at > now_unix.saturating_add(skew) {
        return Err(refusal(code, "the token's iat is in the future"));
    }
    if claims.expires_at <= claims.issued_at {
        return Err(refusal(code, "the token's exp is not after its iat"));
    }
    if claims.expires_at - claims.issued_at > policy.max_token_lifetime_secs {
        return Err(refusal(
            code,
            format!(
                "the token lifetime {}s exceeds the authority maximum {}s",
                claims.expires_at - claims.issued_at,
                policy.max_token_lifetime_secs
            ),
        ));
    }
    if claims.subject.is_empty()
        || claims.repository_id.is_empty()
        || claims.repository_owner_id.is_empty()
    {
        return Err(refusal(
            code,
            "the token carries no subject or repository identity",
        ));
    }
    Ok(())
}

fn entry_admits(entry: &PolicyEntry, claims: &OidcClaims, request: &SignRequest) -> bool {
    if entry.repository_id != claims.repository_id
        || entry.repository_owner_id != claims.repository_owner_id
    {
        return false;
    }
    if !entry
        .workflow_refs
        .iter()
        .any(|w| w == &claims.workflow_ref)
    {
        return false;
    }
    if !entry.job_workflow_refs.is_empty()
        && !entry
            .job_workflow_refs
            .iter()
            .any(|w| w == &claims.job_workflow_ref)
    {
        return false;
    }
    if !entry.refs.is_empty() && !entry.refs.iter().any(|p| glob_match(p, &claims.ref_name)) {
        return false;
    }
    if !entry.event_names.is_empty() && !entry.event_names.iter().any(|e| e == &claims.event_name) {
        return false;
    }
    if !entry.environments.is_empty()
        && !entry.environments.iter().any(|e| e == &claims.environment)
    {
        return false;
    }
    if !entry.runner_environments.is_empty()
        && !entry
            .runner_environments
            .iter()
            .any(|e| e == &claims.runner_environment)
    {
        return false;
    }
    if !entry
        .artifacts
        .iter()
        .any(|p| glob_match(p, &request.artifact))
    {
        return false;
    }
    request
        .arms
        .iter()
        .all(|a| entry.arms.iter().any(|allowed| allowed == a))
}

/// The authority's adjudication (spec 09 §11.4): the token check first
/// (issuer, audience, lifetime, skew), then the policy allow-list on the
/// immutable GitHub IDs and the request constraints. Fail closed: any
/// miss is the named refusal and nothing is signed.
pub fn adjudicate(
    claims: &OidcClaims,
    policy: &Policy,
    request: &SignRequest,
    now_unix: u64,
) -> Result<(), SignerError> {
    policy.validate()?;
    verify_token(claims, policy, now_unix)?;
    request.validate()?;
    request.check_size(policy.max_artifact_bytes)?;
    if policy
        .entries
        .iter()
        .any(|entry| entry_admits(entry, claims, request))
    {
        return Ok(());
    }
    Err(refusal(
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
        format!(
            "no policy entry admits repository_id={} repository_owner_id={} workflow_ref={} ref={} event={} artifact={} arms={}",
            claims.repository_id,
            claims.repository_owner_id,
            claims.workflow_ref,
            claims.ref_name,
            claims.event_name,
            request.artifact,
            request.arms.join(",")
        ),
    ))
}
