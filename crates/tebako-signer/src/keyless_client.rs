//! The keyless signing client — the leg's half of the exchange (spec 09
//! §11, tebako#1381).
//!
//! A signing-enabled factory release leg holds no long-lived private key:
//! it proves its identity per request with the GitHub Actions OIDC token
//! and asks the self-operated signing authority for the detached
//! signature. This module is the exchange:
//!
//! - [`AuthorityConfig`] — the authority's explicit configuration (base
//!   URL + exact audience; no default, no product binary carries either —
//!   spec 09 §11.1).
//! - [`fetch_oidc_token`] — the job's GitHub Actions OIDC token from the
//!   runner's token endpoint (`ACTIONS_ID_TOKEN_REQUEST_URL` /
//!   `ACTIONS_ID_TOKEN_REQUEST_TOKEN`, audience-scoped), failing named
//!   `oidc-token-unavailable` when the job carries none.
//! - [`sign_keyless`] — one artifact's exchange: the canonical request
//!   header ([`request_header_value`]), the `POST <authority>/v1/sign`
//!   with the artifact bytes, the response/refusal classification
//!   (`TEBAKO-SIGN-RESPONSE-V1` / `TEBAKO-SIGN-REFUSAL-V1`), and the
//!   verification of every returned arm and the attestation envelope
//!   against the trusted keyring through the UNCHANGED consumer path
//!   (spec 09 §11.6).
//!
//! The transport is a trait ([`KeylessTransport`]): the production
//! binding is `tebako-http` (in-process HTTP — spec 00's law 5: no
//! shell-outs), and tests bind a loopback authority or a scripted answer.

use crate::error::SignerError;
use crate::keyless::{
    check_attestation_binding, parse_sign_refusal, parse_sign_response, request_header_value,
    sha256_hex, verify_keyless_artifact, ArmEnvelope, Attestation, SignRequest, CLASSICAL_ARM,
    PQC_ARM, REFUSAL_ARM_UNAVAILABLE, REFUSAL_AUTHORITY_UNAVAILABLE, REFUSAL_BINDING_MISMATCH,
    REFUSAL_OIDC_TOKEN_UNAVAILABLE, REFUSAL_REQUEST_MALFORMED, REFUSAL_RESPONSE_MALFORMED,
    REFUSAL_SIGNATURE_INVALID, REFUSAL_UNTRUSTED_SIGNER,
};
use crate::sign::{dearmor_bytes, verify_detached_full, VerifyOutcome};

/// The environment variable naming the signing authority's base URL
/// (spec 09 §11.1 — explicit configuration, no default).
pub const AUTHORITY_ENV: &str = "TEBAKO_SIGNING_AUTHORITY";
/// The environment variable naming the exact OIDC audience (spec 09 §11.1).
pub const AUDIENCE_ENV: &str = "TEBAKO_SIGNING_AUDIENCE";
/// The runner-set OIDC token request URL (spec 09 §11.1).
pub const OIDC_REQUEST_URL_ENV: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";
/// The runner-set OIDC request bearer token (spec 09 §11.1).
pub const OIDC_REQUEST_TOKEN_ENV: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";
/// The authority's one verb (spec 09 §11.2).
pub const SIGN_PATH: &str = "/v1/sign";

fn refusal(code: &str, detail: impl AsRef<str>) -> SignerError {
    SignerError::Keyless(format!("{code}: {}", detail.as_ref()))
}

/// One HTTP answer from the exchange's endpoints: the status and the body
/// bytes, unclassified (the caller reads response / refusal envelopes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpAnswer {
    /// The HTTP status code.
    pub status: u16,
    /// The raw response body.
    pub body: Vec<u8>,
}

/// The HTTP transport the keyless exchange rides. The production binding
/// is `tebako-http` (`tebako-pkg`'s `keyless_sign::HttpTransport`); tests
/// bind a loopback authority or a scripted answer. The error is display
/// text for the named `authority-unavailable` / `oidc-token-unavailable`
/// failure.
pub trait KeylessTransport {
    /// GET `url` with the given headers.
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpAnswer, String>;
    /// POST `body` to `url` with the given headers.
    fn post(&self, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpAnswer, String>;
}

/// The signing authority's explicit configuration (spec 09 §11.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorityConfig {
    /// The authority base URL (no trailing slash).
    pub base_url: String,
    /// The exact `aud` every token must carry.
    pub audience: String,
}

impl AuthorityConfig {
    /// Resolve the configuration from explicit flag values with the
    /// `TEBAKO_SIGNING_AUTHORITY` / `TEBAKO_SIGNING_AUDIENCE` fallback.
    /// A missing or malformed value is the named `missing-authority` /
    /// `missing-audience` error — never a default.
    pub fn resolve(
        authority: Option<&str>,
        audience: Option<&str>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, SignerError> {
        let pick = |explicit: Option<&str>, name: &str| -> Option<String> {
            explicit
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    env(name)
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                })
        };
        let authority = pick(authority, AUTHORITY_ENV).ok_or_else(|| {
            refusal(
                REFUSAL_MISSING_AUTHORITY,
                format!(
                    "no signing authority is configured — pass --authority <url> or set {AUTHORITY_ENV} (spec 09 §11.1: explicit, no default)"
                ),
            )
        })?;
        let audience = pick(audience, AUDIENCE_ENV).ok_or_else(|| {
            refusal(
                REFUSAL_MISSING_AUDIENCE,
                format!(
                    "no audience is configured — pass --audience <aud> or set {AUDIENCE_ENV} (spec 09 §11.1: explicit, no default)"
                ),
            )
        })?;
        let base_url = authority.trim_end_matches('/').to_string();
        if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
            return Err(refusal(
                REFUSAL_MISSING_AUTHORITY,
                format!("the signing authority base URL is not an http(s) URL: {authority}"),
            ));
        }
        Ok(Self { base_url, audience })
    }

    /// The one verb's URL: `<authority-base>/v1/sign` (spec 09 §11.2).
    pub fn sign_url(&self) -> String {
        format!("{}{}", self.base_url, SIGN_PATH)
    }
}

/// `missing-authority` — client-side: no authority base URL is configured.
pub const REFUSAL_MISSING_AUTHORITY: &str = "missing-authority";
/// `missing-audience` — client-side: no OIDC audience is configured.
pub const REFUSAL_MISSING_AUDIENCE: &str = "missing-audience";

/// Percent-encode a query value (RFC 3986 unreserved characters pass
/// through; everything else is `%XX` uppercase).
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The token endpoint URL with the requested audience appended
/// (`&audience=<aud>`; the runner's URL already carries `api-version`).
pub fn oidc_token_url(request_url: &str, audience: &str) -> String {
    let sep = if request_url.contains('?') { '&' } else { '?' };
    format!("{request_url}{sep}audience={}", percent_encode(audience))
}

/// Fetch the job's GitHub Actions OIDC token (spec 09 §11.1/§11.4) from
/// the runner's token endpoint: `GET <request_url>&audience=<aud>` with
/// `Authorization: Bearer <request_token>`. Fail closed named
/// (`oidc-token-unavailable`) when the job carries no endpoint, the
/// request fails, or the answer carries no token.
pub fn fetch_oidc_token(
    transport: &dyn KeylessTransport,
    request_url: &str,
    request_token: &str,
    audience: &str,
) -> Result<String, SignerError> {
    let code = REFUSAL_OIDC_TOKEN_UNAVAILABLE;
    if request_url.is_empty() || request_token.is_empty() {
        return Err(refusal(
            code,
            format!(
                "the job carries no GitHub Actions OIDC token endpoint — {OIDC_REQUEST_URL_ENV} / {OIDC_REQUEST_TOKEN_ENV} are unset (the workflow needs `id-token: write`)"
            ),
        ));
    }
    let url = oidc_token_url(request_url, audience);
    let authorization = format!("Bearer {request_token}");
    let answer = transport
        .get(
            &url,
            &[
                ("Authorization", authorization.as_str()),
                ("Accept", "application/json"),
            ],
        )
        .map_err(|e| refusal(code, format!("the OIDC token request failed: {e}")))?;
    if answer.status != 200 {
        return Err(refusal(
            code,
            format!("the OIDC token endpoint answered HTTP {}", answer.status),
        ));
    }
    let text = std::str::from_utf8(&answer.body)
        .map_err(|_| refusal(code, "the OIDC token response is not UTF-8"))?;
    let doc = tebako_json::parse(text)
        .map_err(|e| refusal(code, format!("the OIDC token response is not JSON: {e}")))?;
    let token = doc
        .find("value")
        .and_then(|v| v.as_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| refusal(code, "the OIDC token response carries no `value`"))?;
    if token.split('.').count() != 3 || token.split('.').any(|s| s.is_empty()) {
        return Err(refusal(code, "the OIDC token response is not a JWT"));
    }
    Ok(token)
}

/// Resolve the OIDC token endpoint from the environment and fetch the
/// job's token (spec 09 §11.1). The environment is read through `env`.
pub fn fetch_actions_oidc_token(
    transport: &dyn KeylessTransport,
    env: &dyn Fn(&str) -> Option<String>,
    audience: &str,
) -> Result<String, SignerError> {
    let request_url = env(OIDC_REQUEST_URL_ENV).unwrap_or_default();
    let request_token = env(OIDC_REQUEST_TOKEN_ENV).unwrap_or_default();
    fetch_oidc_token(transport, &request_url, &request_token, audience)
}

/// A fresh per-request nonce: 16 random bytes as 32 lowercase hex
/// characters (spec 09 §11.3's `nonce` grammar).
pub fn fresh_nonce() -> Result<String, SignerError> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| {
        SignerError::Keyless(format!("nonce-rng: cannot generate the request nonce: {e}"))
    })?;
    Ok(crate::keys::hex_lower(&bytes))
}

/// One artifact's exchange input (spec 09 §11.2/§11.3).
pub struct KeylessSignRequest<'a> {
    /// The asset name the signatures are written beside (spec 09 §5).
    pub artifact: &'a str,
    /// The artifact bytes (the POST body).
    pub bytes: &'a [u8],
    /// The requested arms: `classical`, optionally `pqc` (spec 09 §5b).
    pub arms: &'a [&'a str],
    /// The per-request nonce ([`fresh_nonce`]).
    pub nonce: &'a str,
    /// The trusted keyring the returned signatures verify against.
    pub keyring: &'a [u8],
}

/// One keyless-signed artifact's verified evidence (spec 09 §11.6).
#[derive(Debug, Clone)]
pub struct KeylessSignOutcome {
    /// The verified identity attestation.
    pub attestation: Attestation,
    /// The armored `TEBAKO-SIGN-ATTESTATION-V1` envelope as returned.
    pub attestation_envelope: Vec<u8>,
    /// The returned signature arms (`classical` first, then `pqc` when
    /// requested).
    pub arms: Vec<ArmEnvelope>,
    /// The artifact signature's verdict through the UNCHANGED consumer
    /// verification path.
    pub artifact_signature: VerifyOutcome,
    /// The attestation signature's verdict against the same keyring.
    pub attestation_signature: VerifyOutcome,
}

impl KeylessSignOutcome {
    /// The returned signature for `arm`, when the authority sent it.
    pub fn arm(&self, arm: &str) -> Option<&ArmEnvelope> {
        self.arms.iter().find(|a| a.arm == arm)
    }
}

fn require_trusted(outcome: &VerifyOutcome, what: &str) -> Result<(), SignerError> {
    match outcome {
        VerifyOutcome::Trusted(_) => Ok(()),
        VerifyOutcome::Untrusted(keyid) => Err(refusal(
            REFUSAL_UNTRUSTED_SIGNER,
            format!("{what} is signed by {keyid}, which is not in the trusted keyring"),
        )),
        VerifyOutcome::Invalid(keyid) => Err(refusal(
            REFUSAL_SIGNATURE_INVALID,
            format!(
                "{what} does not validate against the artifact/evidence bytes (issuer {keyid:?})"
            ),
        )),
    }
}

/// Map a verification failure onto the exchange's named errors: the
/// grammar/binding failures keep their names; operational failures of the
/// returned evidence are the named `response-malformed`.
fn evidence_failure(e: SignerError) -> SignerError {
    match e {
        SignerError::Keyless(_) => e,
        other => refusal(
            REFUSAL_RESPONSE_MALFORMED,
            format!("the returned evidence is unusable: {other}"),
        ),
    }
}

/// Run the keyless exchange for one artifact (spec 09
/// §11.2–§11.4/§11.6): build the canonical request, POST the artifact
/// bytes to `<authority>/v1/sign` with the OIDC bearer and the
/// `X-Tebako-Sign-Request` header, classify the answer (response /
/// refusal envelope), verify every returned arm and the attestation
/// envelope against `keyring` through the unchanged consumer path, and
/// bind the attestation to the request. Any refusal, tamper or mismatch
/// is a named error — nothing is accepted silently.
pub fn sign_keyless(
    transport: &dyn KeylessTransport,
    authority: &AuthorityConfig,
    oidc_token: &str,
    input: &KeylessSignRequest<'_>,
) -> Result<KeylessSignOutcome, SignerError> {
    let request = SignRequest::new(input.artifact, input.bytes, input.arms, input.nonce)?;
    request.check_bytes(input.bytes)?;
    if !request.arms.iter().any(|a| a == CLASSICAL_ARM) {
        return Err(refusal(
            REFUSAL_REQUEST_MALFORMED,
            "the classical arm is required (arms: classical[,pqc], spec 09 §11.2)",
        ));
    }

    let header = request_header_value(&request)?;
    let authorization = format!("Bearer {oidc_token}");
    let headers = [
        ("Authorization", authorization.as_str()),
        ("X-Tebako-Sign-Request", header.as_str()),
        ("Content-Type", "application/octet-stream"),
    ];
    let url = authority.sign_url();
    let answer = transport.post(&url, &headers, input.bytes).map_err(|e| {
        refusal(
            REFUSAL_AUTHORITY_UNAVAILABLE,
            format!("{url} is unreachable: {e}"),
        )
    })?;

    if answer.status != 200 {
        let text = String::from_utf8_lossy(&answer.body);
        return match parse_sign_refusal(&text) {
            Ok(denied) => Err(refusal(
                &denied.code,
                format!(
                    "the signing authority refused the request: {}",
                    denied.detail
                ),
            )),
            Err(_) => Err(refusal(
                REFUSAL_RESPONSE_MALFORMED,
                format!(
                    "the signing authority answered HTTP {} without a TEBAKO-SIGN-REFUSAL-V1 envelope",
                    answer.status
                ),
            )),
        };
    }
    let text = std::str::from_utf8(&answer.body).map_err(|_| {
        refusal(
            REFUSAL_RESPONSE_MALFORMED,
            "the signing authority's answer is not UTF-8",
        )
    })?;
    let response = parse_sign_response(text)?;

    // The returned arms are exactly the requested ones — a missing arm is
    // `arm-unavailable` (never a silent one-arm answer to a two-arm
    // request, spec 09 §11.2), an extra arm is a malformed answer.
    let mut returned: Vec<ArmEnvelope> = Vec::with_capacity(response.signatures.len());
    for signature in &response.signatures {
        if returned.iter().any(|a| a.arm == signature.arm) {
            return Err(refusal(
                REFUSAL_RESPONSE_MALFORMED,
                format!(
                    "the signing authority returned the `{}` arm twice",
                    signature.arm
                ),
            ));
        }
        if !request.arms.iter().any(|a| a == &signature.arm) {
            return Err(refusal(
                REFUSAL_RESPONSE_MALFORMED,
                format!(
                    "the signing authority returned an unrequested `{}` arm",
                    signature.arm
                ),
            ));
        }
        returned.push(signature.clone());
    }
    for arm in &request.arms {
        if !returned.iter().any(|a| &a.arm == arm) {
            return Err(refusal(
                REFUSAL_ARM_UNAVAILABLE,
                format!("the signing authority returned no `{arm}` arm the request asked for"),
            ));
        }
    }
    let classical = returned
        .iter()
        .find(|a| a.arm == CLASSICAL_ARM)
        .ok_or_else(|| refusal(REFUSAL_ARM_UNAVAILABLE, "no classical arm was returned"))?;

    // The evidence check: every returned `.asc` verifies `Trusted`
    // through the UNCHANGED consumer path, the attestation verifies
    // against the same keyring, and the attestation binds to the request
    // and the returned signature bytes.
    let verdict = verify_keyless_artifact(
        input.keyring,
        input.bytes,
        &classical.asc,
        &response.attestation,
    )
    .map_err(evidence_failure)?;
    require_trusted(
        &verdict.artifact_signature,
        "the returned classical signature",
    )?;
    require_trusted(&verdict.attestation_signature, "the attestation signature")?;
    check_attestation_binding(&verdict.attestation, &request, &classical.asc)?;
    if let Some(pqc) = returned.iter().find(|a| a.arm == PQC_ARM) {
        let dearmored = dearmor_bytes(&pqc.asc).map_err(evidence_failure)?;
        let outcome = verify_detached_full(input.keyring, input.bytes, &dearmored)
            .map_err(evidence_failure)?;
        require_trusted(&outcome, "the returned pqc signature")?;
        let sha = sha256_hex(&pqc.asc);
        match verdict.attestation.arm_signature_sha256(PQC_ARM) {
            Some(attested) if attested == sha => {}
            _ => {
                return Err(refusal(
                    REFUSAL_BINDING_MISMATCH,
                    "attestation arm pqc sha256 is not sha256(the returned .pqc.asc bytes)",
                ))
            }
        }
    }

    Ok(KeylessSignOutcome {
        attestation: verdict.attestation,
        attestation_envelope: response.attestation,
        arms: returned,
        artifact_signature: verdict.artifact_signature,
        attestation_signature: verdict.attestation_signature,
    })
}
