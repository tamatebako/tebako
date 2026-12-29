//! Keyless (OIDC-backed) CI signing tests (spec 09 §11, tebako#1276):
//! the request/attestation grammars, the identity policy, and the proof
//! that a keyless-produced signature verifies through the UNCHANGED
//! consumer path.

use std::sync::{Arc, Mutex};

use tebako_signer::keyless::{
    adjudicate, base64url_nopad, check_attestation_binding, glob_match, parse_attestation,
    parse_sign_refusal, parse_sign_response, request_from_header, request_header_value, sha256_hex,
    sign_attestation, verify_attestation, verify_keyless_artifact, ArmSignature, Attestation,
    Identity, OidcClaims, Policy, PolicyEntry, SignRequest, ATTESTATION_FORMAT,
    ATTESTATION_MARKER_BEGIN, CLASSICAL_ARM, OIDC_ISSUER, PQC_ARM, REFUSAL_ARM_UNAVAILABLE,
    REFUSAL_ARTIFACT_TOO_LARGE, REFUSAL_BINDING_MISMATCH, REFUSAL_IDENTITY_NOT_AUTHORIZED,
    REFUSAL_OIDC_TOKEN_INVALID, REFUSAL_REQUEST_MALFORMED, REFUSAL_RESPONSE_MALFORMED,
    REFUSAL_UNTRUSTED_SIGNER, REQUEST_FORMAT, SIGNATURE_MARKER_BEGIN,
};
use tebako_signer::{
    keyid_bytes_from_fingerprint, register_trusted, sign_detached, trusted_keyring_bytes,
    verify_detached_full, VerifyOutcome,
};

const SCHEMA_CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/sign-attestation.yaml"
));

const NONCE: &str = "0123456789abcdef0123456789abcdef";
const NOW: u64 = 1_800_000_030;
const IAT: u64 = 1_800_000_000;

fn home(name: &str) -> std::path::PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-keyless-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone)]
struct RootLike {
    /// The `export_signing_instrument` cut: subkey secrets, primary public.
    instrument: Vec<u8>,
    /// The primary's armored public key (subkeys included).
    public: Vec<u8>,
    /// The primary fingerprint.
    primary_fp: String,
    /// The primary's 16-hex keyid (the registry pin identity).
    primary_keyid: String,
    /// The signing subkey's 16-hex keyid (the issuer).
    subkey_keyid: String,
}

/// A root-shaped key: a certify-only Ed25519 primary carrying an Ed25519
/// signing subkey, the shape the executed root and the dual-mode anchor
/// both have (spec 09 §2).
fn make_root_like(userid: &str) -> RootLike {
    let ctx = rnp::Context::new().unwrap();
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid(userid)
        .add_usage(rnp::KeyUsage::Certify)
        .build(&ctx)
        .unwrap();
    let primary_fp = primary.fingerprint().unwrap();
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .unwrap();
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .unwrap()
        .unwrap();
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let instrument = tebako_signer::pqc::export_signing_instrument(&secret).unwrap();
    let subkey_fp = primary
        .subkeys()
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .fingerprint()
        .unwrap();
    RootLike {
        instrument,
        public,
        primary_keyid: tebako_signer::hex_lower(
            &keyid_bytes_from_fingerprint(&primary_fp).unwrap(),
        ),
        subkey_keyid: tebako_signer::hex_lower(&keyid_bytes_from_fingerprint(&subkey_fp).unwrap()),
        primary_fp,
    }
}

fn keyring_of(public: &[u8], tag: &str) -> Vec<u8> {
    let home = home(tag);
    register_trusted(&home, public).unwrap();
    trusted_keyring_bytes(&home).unwrap()
}

fn armor(sig: &[u8]) -> Vec<u8> {
    rnp::armor_bytes(sig, rnp::ops::ArmorType::Signature).unwrap()
}

/// The authority's artifact signature: the instrument signs the bytes
/// (`sign_detached` resolves the primary fingerprint to the classical
/// signing arm — spec 09 §9's one-arm rule).
fn authority_sign(root: &RootLike, data: &[u8]) -> Vec<u8> {
    let sig = sign_detached(data, &root.instrument, &root.primary_fp).unwrap();
    armor(&sig)
}

fn identity() -> Identity {
    Identity {
        issuer: OIDC_ISSUER.into(),
        subject: "repo:tamatebako/tebako-runtime-ruby:ref:refs/tags/v0.17.0".into(),
        repository: "tamatebako/tebako-runtime-ruby".into(),
        repository_id: "939148746".into(),
        repository_owner_id: "87628837".into(),
        workflow_ref:
            "tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main".into(),
        job_workflow_ref:
            "tamatebako/tebako-runtime-ruby/.github/workflows/_build-platform.yml@refs/heads/main"
                .into(),
        ref_name: "refs/tags/v0.17.0".into(),
        sha: "0123456789abcdef0123456789abcdef01234567".into(),
        event_name: "push".into(),
        run_id: "1234567890".into(),
        run_attempt: "1".into(),
        environment: String::new(),
        runner_environment: "github-hosted".into(),
    }
}

fn claims_json(aud: &str, exp: u64) -> String {
    format!(
        r#"{{
  "iss": "{OIDC_ISSUER}",
  "sub": "repo:tamatebako/tebako-runtime-ruby:ref:refs/tags/v0.17.0",
  "aud": "{aud}",
  "repository": "tamatebako/tebako-runtime-ruby",
  "repository_id": "939148746",
  "repository_owner_id": "87628837",
  "workflow_ref": "tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main",
  "job_workflow_ref": "tamatebako/tebako-runtime-ruby/.github/workflows/_build-platform.yml@refs/heads/main",
  "ref": "refs/tags/v0.17.0",
  "sha": "0123456789abcdef0123456789abcdef01234567",
  "event_name": "push",
  "run_id": "1234567890",
  "run_attempt": "1",
  "runner_environment": "github-hosted",
  "iat": {IAT},
  "nbf": {IAT},
  "exp": {exp}
}}"#
    )
}

fn claims() -> OidcClaims {
    OidcClaims::from_claims_json(&claims_json("tebako-signing-authority", IAT + 300)).unwrap()
}

fn entry() -> PolicyEntry {
    PolicyEntry {
        repository_id: "939148746".into(),
        repository_owner_id: "87628837".into(),
        workflow_refs: vec![
            "tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main".into(),
        ],
        job_workflow_refs: vec![
            "tamatebako/tebako-runtime-ruby/.github/workflows/_build-platform.yml@refs/heads/main"
                .into(),
        ],
        refs: vec!["refs/tags/v*".into()],
        event_names: vec!["push".into()],
        environments: vec![],
        runner_environments: vec!["github-hosted".into()],
        artifacts: vec!["tebako-runtime-*".into()],
        arms: vec![CLASSICAL_ARM.into()],
    }
}

fn policy() -> Policy {
    Policy::new("tebako-signing-authority", vec![entry()])
}

fn request_for(data: &[u8], arms: &[&str]) -> SignRequest {
    SignRequest::new(
        "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64",
        data,
        arms,
        NONCE,
    )
    .unwrap()
}

fn attestation(root: &RootLike, req: &SignRequest, asc: &[u8]) -> Attestation {
    Attestation {
        artifact: req.artifact.clone(),
        digest: req.digest.clone(),
        request_sha256: sha256_hex(&req.render().unwrap()),
        signer_keyid: root.primary_keyid.clone(),
        signing_subkey_keyid: root.subkey_keyid.clone(),
        arms: vec![ArmSignature {
            arm: CLASSICAL_ARM.into(),
            signature_sha256: sha256_hex(asc),
        }],
        identity: identity(),
        issued_at: IAT,
        nonce: req.nonce.clone(),
    }
}

fn assert_refusal(err: &tebako_signer::SignerError, code: &str) {
    assert!(
        matches!(err, tebako_signer::SignerError::Keyless(_)),
        "{err}"
    );
    assert!(
        err.to_string().contains(code),
        "expected refusal `{code}`, got: {err}"
    );
}

// ---------------------------------------------------------------------
// The consumer path is unchanged
// ---------------------------------------------------------------------

/// A signature the keyless authority produces (the instrument signs the
/// artifact bytes) verifies Trusted through the UNCHANGED consumer
/// verification path against a keyring of the root's public key — and a
/// signature from the existing full-secret path still verifies as before.
#[test]
fn keyless_signature_verifies_against_root_unchanged() {
    let root = make_root_like("root-keyless");
    let keyring = keyring_of(&root.public, "consumer");
    let data = b"tebako-runtime bytes";

    let asc = authority_sign(&root, data);
    let dearmored = rnp::dearmor_bytes(&asc).unwrap();
    match verify_detached_full(&keyring, data, &dearmored).unwrap() {
        VerifyOutcome::Trusted(keyid) => assert_eq!(keyid, root.subkey_keyid),
        other => panic!("the keyless signature must verify Trusted: {other:?}"),
    }

    // Existing signatures (the full-secret path) verify unchanged.
    let ctx = rnp::Context::new().unwrap();
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("legacy-key")
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx)
        .unwrap();
    let legacy_secret = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let legacy_public = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let legacy_fp = key.fingerprint().unwrap();
    let legacy_keyring = keyring_of(&legacy_public, "legacy");
    let legacy_sig = sign_detached(data, &legacy_secret, &legacy_fp).unwrap();
    assert!(matches!(
        verify_detached_full(&legacy_keyring, data, &legacy_sig).unwrap(),
        VerifyOutcome::Trusted(_)
    ));
}

// ---------------------------------------------------------------------
// Request grammar
// ---------------------------------------------------------------------

#[test]
fn request_round_trip_and_canonical_shape() {
    let data = b"artifact bytes";
    let req = request_for(data, &[CLASSICAL_ARM]);
    let body = req.render().unwrap();
    let text = String::from_utf8(body.clone()).unwrap();
    assert!(text.starts_with(&format!("format: {REQUEST_FORMAT}\n")));
    assert!(text.contains(&format!("artifact: {}\n", req.artifact)));
    assert!(text.contains(&format!("digest: sha256:{}\n", sha256_hex(data))));
    assert!(text.contains(&format!("size: {}\n", data.len())));
    assert!(text.contains("arms: classical\n"));
    assert!(text.contains(&format!("nonce: {NONCE}\n")));
    assert_eq!(SignRequest::parse(&body).unwrap(), req);
    req.check_bytes(data).unwrap();

    // The authority recomputes the digest: other bytes are a named refusal.
    let err = req.check_bytes(b"tampered bytes").unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_DIGEST_MISMATCH);
}

#[test]
fn request_malformed_shapes_are_named_refusals() {
    let req = request_for(b"artifact bytes", &[CLASSICAL_ARM]);
    let body = String::from_utf8(req.render().unwrap()).unwrap();

    let cases = [
        body.replacen(REQUEST_FORMAT, "TEBAKO-SIGN-REQUEST-V0", 1),
        body.replacen("nonce: ", "nonce ", 1),
        body.replacen("arms: classical", "arms: classical,classical", 1),
        body.replacen("arms: classical", "arms: pqc,classical", 1),
        body.replacen("arms: classical", "arms: quantum", 1),
        body.replacen("nonce: 0123", "nonce: 0123\n", 1),
        format!("{body}extra: line\n"),
        body.split_once("size: ").unwrap().0.to_string(),
    ];
    for (i, case) in cases.iter().enumerate() {
        let err = SignRequest::parse(case.as_bytes()).unwrap_err();
        assert_refusal(&err, REFUSAL_REQUEST_MALFORMED);
        assert!(
            err.to_string().contains("request-malformed"),
            "case {i}: {err}"
        );
    }

    // Both arms, canonical order, round-trips.
    let both = request_for(b"artifact bytes", &[CLASSICAL_ARM, PQC_ARM]);
    let body = both.render().unwrap();
    assert!(String::from_utf8(body.clone())
        .unwrap()
        .contains("arms: classical,pqc"));
    assert_eq!(SignRequest::parse(&body).unwrap(), both);
}

// ---------------------------------------------------------------------
// Attestation grammar and evidence verification
// ---------------------------------------------------------------------

#[test]
fn attestation_round_trip_verifies_trusted() {
    let root = make_root_like("att-root");
    let keyring = keyring_of(&root.public, "att");
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);
    let asc = authority_sign(&root, data);
    let att = attestation(&root, &req, &asc);

    let envelope = sign_attestation(&att, &root.instrument, &root.primary_fp).unwrap();
    let text = String::from_utf8(envelope.clone()).unwrap();
    assert!(text.starts_with(ATTESTATION_MARKER_BEGIN));
    assert!(text.contains(SIGNATURE_MARKER_BEGIN));
    assert!(text.contains(&format!("format: {ATTESTATION_FORMAT}")));

    let (parsed, body, sig) = parse_attestation(&envelope).unwrap();
    assert_eq!(parsed, att);
    assert_eq!(body, att.canonical_body().unwrap());
    assert!(!sig.is_empty());

    let (verified, outcome) = verify_attestation(&keyring, &envelope).unwrap();
    assert_eq!(verified, att);
    match outcome {
        VerifyOutcome::Trusted(keyid) => assert_eq!(keyid, root.subkey_keyid),
        other => panic!("the attestation must verify Trusted: {other:?}"),
    }
    check_attestation_binding(&att, &req, &asc).unwrap();

    // The full evidence check: the artifact signature takes the UNCHANGED
    // consumer path, the attestation verifies against the same keyring,
    // and the binding ties them to the bytes.
    let verdict = verify_keyless_artifact(&keyring, data, &asc, &envelope).unwrap();
    assert!(matches!(
        verdict.artifact_signature,
        VerifyOutcome::Trusted(_)
    ));
    assert!(matches!(
        verdict.attestation_signature,
        VerifyOutcome::Trusted(_)
    ));
    assert_eq!(verdict.attestation, att);
}

#[test]
fn attestation_tampered_or_untrusted_is_classified() {
    let root = make_root_like("att-tamper");
    let keyring = keyring_of(&root.public, "att-tamper");
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);
    let asc = authority_sign(&root, data);
    let att = attestation(&root, &req, &asc);
    let envelope = sign_attestation(&att, &root.instrument, &root.primary_fp).unwrap();

    // Tampered body (a digit in issued_at keeps the body parseable): Invalid.
    let text = String::from_utf8(envelope.clone()).unwrap();
    let needle = format!("issued_at: {}", att.issued_at);
    let tampered = text.replacen(&needle, &format!("issued_at: {}", att.issued_at + 1), 1);
    let (_att, outcome) = verify_attestation(&keyring, tampered.as_bytes()).unwrap();
    assert!(
        matches!(outcome, VerifyOutcome::Invalid(_)),
        "got {outcome:?}"
    );

    // Unknown signer keyring: Untrusted.
    let other = make_root_like("other-root");
    let other_keyring = keyring_of(&other.public, "other");
    let (_att, outcome) = verify_attestation(&other_keyring, &envelope).unwrap();
    assert!(
        matches!(outcome, VerifyOutcome::Untrusted(_)),
        "got {outcome:?}"
    );

    // Missing marker / broken body: named verification errors.
    assert!(verify_attestation(&keyring, b"garbage").is_err());
    let no_sig = text.replacen(SIGNATURE_MARKER_BEGIN, "-----BEGIN OTHER-----", 1);
    assert!(verify_attestation(&keyring, no_sig.as_bytes()).is_err());
}

#[test]
fn attestation_binding_mismatches_are_named() {
    let root = make_root_like("bind");
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);
    let asc = authority_sign(&root, data);
    let att = attestation(&root, &req, &asc);

    // Wrong artifact name.
    let mut bad = att.clone();
    bad.artifact = "another-artifact".into();
    assert_refusal(
        &check_attestation_binding(&bad, &req, &asc).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );

    // Wrong nonce.
    let mut bad = att.clone();
    bad.nonce = "f".repeat(32);
    assert_refusal(
        &check_attestation_binding(&bad, &req, &asc).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );

    // Wrong request digest.
    let mut bad = att.clone();
    bad.request_sha256 = "0".repeat(64);
    assert_refusal(
        &check_attestation_binding(&bad, &req, &asc).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );

    // A different signature's bytes do not match the attested sha256.
    let other_asc = authority_sign(&root, b"other bytes");
    assert_refusal(
        &check_attestation_binding(&att, &req, &other_asc).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );

    // The signature's issuer keyid must be the attested signing_subkey_keyid.
    let mut bad = att.clone();
    bad.signing_subkey_keyid = root.primary_keyid.clone();
    assert_refusal(
        &check_attestation_binding(&bad, &req, &asc).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );

    // The evidence check rejects a tampered artifact by binding.
    let envelope = sign_attestation(&att, &root.instrument, &root.primary_fp).unwrap();
    let keyring = keyring_of(&root.public, "bind");
    assert_refusal(
        &verify_keyless_artifact(&keyring, b"tampered artifact", &asc, &envelope).unwrap_err(),
        REFUSAL_BINDING_MISMATCH,
    );
}

// ---------------------------------------------------------------------
// Identity claim parsing and the authority policy (spec 09 §11.4)
// ---------------------------------------------------------------------

#[test]
fn claims_json_parses_and_refuses_malformed() {
    let c = claims();
    assert_eq!(c.issuer, OIDC_ISSUER);
    assert_eq!(c.audience, "tebako-signing-authority");
    assert_eq!(c.repository_id, "939148746");
    assert_eq!(c.expires_at, IAT + 300);

    // A single-element `aud` array is accepted (GitHub's token shape).
    let array = claims_json("tebako-signing-authority", IAT + 300).replacen(
        "\"aud\": \"tebako-signing-authority\"",
        "\"aud\": [\"tebako-signing-authority\"]",
        1,
    );
    assert_eq!(
        OidcClaims::from_claims_json(&array).unwrap().audience,
        "tebako-signing-authority"
    );

    let err = OidcClaims::from_claims_json("not json").unwrap_err();
    assert_refusal(&err, REFUSAL_OIDC_TOKEN_INVALID);
    let missing = claims_json("tebako-signing-authority", IAT + 300)
        .replace("\"aud\": \"tebako-signing-authority\",", "");
    assert_refusal(
        &OidcClaims::from_claims_json(&missing).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );
}

#[test]
fn policy_admits_the_allowlisted_identity() {
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);
    adjudicate(&claims(), &policy(), &req, NOW).unwrap();
}

#[test]
fn policy_refuses_every_token_defect_by_name() {
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);

    // Wrong audience.
    let wrong_aud = OidcClaims::from_claims_json(&claims_json("someone-else", IAT + 300)).unwrap();
    assert_refusal(
        &adjudicate(&wrong_aud, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );

    // Expired.
    assert_refusal(
        &adjudicate(&claims(), &policy(), &req, IAT + 300).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );

    // Lifetime beyond the authority maximum.
    let long =
        OidcClaims::from_claims_json(&claims_json("tebako-signing-authority", IAT + 3600)).unwrap();
    assert_refusal(
        &adjudicate(&long, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );

    // Wrong issuer.
    let mut bad_iss = claims();
    bad_iss.issuer = "https://accounts.google.com".into();
    assert_refusal(
        &adjudicate(&bad_iss, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );

    // nbf too far in the future.
    let mut bad_nbf = claims();
    bad_nbf.not_before = NOW + 600;
    assert_refusal(
        &adjudicate(&bad_nbf, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_OIDC_TOKEN_INVALID,
    );
}

#[test]
fn policy_refuses_every_identity_or_request_miss_by_name() {
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);

    // The immutable repository IDs anchor identity: a renamed repository
    // with the same IDs is admitted; the original name with a different
    // ID is refused.
    let mut renamed = claims();
    renamed.repository = "tamatebako/tebako-runtime-ruby-renamed".into();
    adjudicate(&renamed, &policy(), &req, NOW).unwrap();
    let mut other_id = claims();
    other_id.repository_id = "999999999".into();
    assert_refusal(
        &adjudicate(&other_id, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );
    let mut other_owner = claims();
    other_owner.repository_owner_id = "111111".into();
    assert_refusal(
        &adjudicate(&other_owner, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Wrong workflow_ref.
    let mut bad_workflow = claims();
    bad_workflow.workflow_ref = "evil/evil/.github/workflows/evil.yml@refs/heads/main".into();
    assert_refusal(
        &adjudicate(&bad_workflow, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Wrong reusable workflow.
    let mut bad_job_workflow = claims();
    bad_job_workflow.job_workflow_ref =
        "tamatebako/tebako-runtime-ruby/.github/workflows/other.yml@refs/heads/main".into();
    assert_refusal(
        &adjudicate(&bad_job_workflow, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Ref outside the allowed glob.
    let mut bad_ref = claims();
    bad_ref.ref_name = "refs/heads/main".into();
    assert_refusal(
        &adjudicate(&bad_ref, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Event not allowed.
    let mut bad_event = claims();
    bad_event.event_name = "pull_request".into();
    assert_refusal(
        &adjudicate(&bad_event, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Runner environment not allowed.
    let mut bad_runner = claims();
    bad_runner.runner_environment = "self-hosted".into();
    assert_refusal(
        &adjudicate(&bad_runner, &policy(), &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Artifact name outside the allowed glob.
    let bad_artifact =
        SignRequest::new("tebako-pkg-1.0-macos-arm64", data, &[CLASSICAL_ARM], NONCE).unwrap();
    assert_refusal(
        &adjudicate(&claims(), &policy(), &bad_artifact, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // A requested arm the entry does not allow.
    let wants_pqc = request_for(data, &[CLASSICAL_ARM, PQC_ARM]);
    assert_refusal(
        &adjudicate(&claims(), &policy(), &wants_pqc, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );

    // Over the authority's size limit.
    let mut small = policy();
    small.max_artifact_bytes = 4;
    assert_refusal(
        &adjudicate(&claims(), &small, &req, NOW).unwrap_err(),
        REFUSAL_ARTIFACT_TOO_LARGE,
    );

    // An environment claim must match when the entry lists environments.
    let mut env_entry = entry();
    env_entry.environments = vec!["release".into()];
    let env_policy = Policy::new("tebako-signing-authority", vec![env_entry]);
    assert_refusal(
        &adjudicate(&claims(), &env_policy, &req, NOW).unwrap_err(),
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
    );
}

#[test]
fn glob_match_semantics() {
    assert!(glob_match("refs/tags/v*", "refs/tags/v0.17.0"));
    assert!(!glob_match("refs/tags/v*", "refs/heads/main"));
    assert!(glob_match(
        "tebako-runtime-*",
        "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64"
    ));
    assert!(!glob_match("tebako-runtime-*", "tebako-pkg-1.0"));
    assert!(glob_match("*", ""));
    assert!(glob_match("a?c", "abc"));
    assert!(!glob_match("a?c", "ac"));
    assert!(glob_match("refs/tags/v?.?.?", "refs/tags/v1.2.3"));
}

// ---------------------------------------------------------------------
// The HTTP envelopes and the request header spelling
// ---------------------------------------------------------------------

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[test]
fn response_and_refusal_envelopes_parse() {
    let root = make_root_like("resp");
    let data = b"the signed artifact";
    let req = request_for(data, &[CLASSICAL_ARM]);
    let asc = authority_sign(&root, data);
    let att = attestation(&root, &req, &asc);
    let envelope = sign_attestation(&att, &root.instrument, &root.primary_fp).unwrap();

    let response = format!(
        "{{\"format\":\"TEBAKO-SIGN-RESPONSE-V1\",\"signatures\":[{{\"arm\":\"classical\",\"asc\":{}}}],\"attestation\":{}}}",
        json_string(&String::from_utf8(asc.clone()).unwrap()),
        json_string(&String::from_utf8(envelope.clone()).unwrap()),
    );
    let parsed = parse_sign_response(&response).unwrap();
    assert_eq!(parsed.signatures.len(), 1);
    assert_eq!(parsed.signatures[0].arm, CLASSICAL_ARM);
    assert_eq!(parsed.signatures[0].asc, asc);
    assert_eq!(parsed.attestation, envelope);
    let keyring = keyring_of(&root.public, "resp");
    let verdict = verify_keyless_artifact(
        &keyring,
        data,
        &parsed.signatures[0].asc,
        &parsed.attestation,
    )
    .unwrap();
    assert!(matches!(
        verdict.artifact_signature,
        VerifyOutcome::Trusted(_)
    ));
    assert!(matches!(
        verdict.attestation_signature,
        VerifyOutcome::Trusted(_)
    ));

    // Malformed response shapes are named client-side refusals.
    for bad in [
        "not json".to_string(),
        "{\"format\":\"TEBAKO-SIGN-RESPONSE-V0\",\"signatures\":[]}".to_string(),
        "{\"format\":\"TEBAKO-SIGN-RESPONSE-V1\",\"signatures\":[]}".to_string(),
        "{\"format\":\"TEBAKO-SIGN-RESPONSE-V1\",\"signatures\":[{\"arm\":\"quantum\",\"asc\":\"x\"}]}".to_string(),
    ] {
        assert_refusal(&parse_sign_response(&bad).unwrap_err(), REFUSAL_RESPONSE_MALFORMED);
    }

    let refusal = parse_sign_refusal(
        "{\"format\":\"TEBAKO-SIGN-REFUSAL-V1\",\"code\":\"identity-not-authorized\",\"detail\":\"no entry\"}",
    )
    .unwrap();
    assert_eq!(refusal.code, REFUSAL_IDENTITY_NOT_AUTHORIZED);
    assert_eq!(refusal.detail, "no entry");
    assert_refusal(
        &parse_sign_refusal("{\"format\":\"TEBAKO-SIGN-REFUSAL-V1\"}").unwrap_err(),
        REFUSAL_RESPONSE_MALFORMED,
    );
}

#[test]
fn request_header_round_trip_and_base64url() {
    assert_eq!(base64url_nopad(b""), "");
    assert_eq!(base64url_nopad(b"f"), "Zg");
    assert_eq!(base64url_nopad(b"fo"), "Zm8");
    assert_eq!(base64url_nopad(b"foobar"), "Zm9vYmFy");
    assert_eq!(base64url_nopad(&[0xfb, 0xff]), "-_8");

    let req = request_for(b"artifact bytes", &[CLASSICAL_ARM]);
    let header = request_header_value(&req).unwrap();
    assert!(header
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    assert_eq!(request_from_header(&header).unwrap(), req);
    assert_refusal(
        &request_from_header("!!!not-base64!!!").unwrap_err(),
        REFUSAL_REQUEST_MALFORMED,
    );
}

// ---------------------------------------------------------------------
// The schema card matches the decoder
// ---------------------------------------------------------------------

fn yaml(text: &str) -> serde_norway::Value {
    serde_norway::from_str(text).expect("schema card parses")
}

fn at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a serde_norway::Value {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(*key)
            .unwrap_or_else(|| panic!("missing {key} in {path:?}"));
    }
    cur
}

fn text_at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a str {
    at(v, path)
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} is not a string"))
}

fn strings_at(v: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    at(v, path)
        .as_sequence()
        .unwrap_or_else(|| panic!("{path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_str().expect("sequence item string").to_string())
        .collect()
}

fn field_at<'a>(
    v: &'a serde_norway::Value,
    path: &[&str],
    index: usize,
) -> &'a serde_norway::Value {
    at(v, path)
        .get(index)
        .unwrap_or_else(|| panic!("missing index {index} in {path:?}"))
}

#[test]
fn schema_card_matches_the_decoder() {
    let card = yaml(SCHEMA_CARD);
    assert_eq!(text_at(&card, &["schema"]), "sign-attestation");
    assert_eq!(at(&card, &["schema_version"]).as_u64(), Some(1));
    assert_eq!(text_at(&card, &["status"]), "normative");
    for key in [
        "major_minor",
        "unknown_fields",
        "unknown_major",
        "missing_schema_version",
        "type_changes",
        "deprecation_window",
        "critical_flag",
        "lists_stay_lists",
        "statement_versioning",
    ] {
        assert!(
            at(&card, &["evolution"]).get(key).is_some(),
            "evolution key {key:?}"
        );
    }

    let g = &card["grammar"];
    assert_eq!(text_at(g, &["http", "method"]), "POST");
    assert_eq!(text_at(g, &["http", "path"]), "/v1/sign");
    assert_eq!(
        text_at(g, &["http", "request_headers", "content_type"]),
        "application/octet-stream"
    );

    let req = at(g, &["request", "document"]);
    assert_eq!(
        strings_at(req, &["body_fields_order"]),
        vec!["format", "artifact", "digest", "size", "arms", "nonce"]
    );
    assert_eq!(
        field_at(g, &["request", "document", "fields"], 0)
            .get("const")
            .and_then(|v| v.as_str()),
        Some(REQUEST_FORMAT)
    );
    assert_eq!(
        at(g, &["request", "document", "fields"])
            .as_sequence()
            .unwrap()
            .len(),
        6
    );
    assert_eq!(
        text_at(g, &["request", "document", "canonical_body_template"]),
        "format: TEBAKO-SIGN-REQUEST-V1\nartifact: <artifact>\ndigest: sha256:<64 lowercase hex>\nsize: <bytes>\narms: <classical[,pqc]>\nnonce: <hex>\n"
    );

    let att = at(g, &["attestation", "document"]);
    assert_eq!(
        text_at(att, &["marker_attestation_begin"]),
        ATTESTATION_MARKER_BEGIN
    );
    assert_eq!(
        text_at(att, &["marker_signature_begin"]),
        SIGNATURE_MARKER_BEGIN
    );
    assert_eq!(
        field_at(g, &["attestation", "document", "fields"], 0)
            .get("const")
            .and_then(|v| v.as_str()),
        Some(ATTESTATION_FORMAT)
    );
    assert_eq!(
        strings_at(att, &["optional_fields"]),
        vec!["arm_pqc", "job_workflow_ref", "environment"]
    );
    let order = strings_at(att, &["body_fields_order"]);
    assert_eq!(
        &order[..9],
        &[
            "format",
            "artifact",
            "digest",
            "request_sha256",
            "signer_keyid",
            "signing_subkey_keyid",
            "arm_classical",
            "arm_pqc",
            "identity_issuer"
        ]
    );
    assert_eq!(order.last().map(String::as_str), Some("nonce"));
    assert_eq!(
        at(g, &["attestation", "document", "fields"])
            .as_sequence()
            .unwrap()
            .len(),
        order.len()
    );

    assert_eq!(
        text_at(g, &["response", "document", "format"]),
        "TEBAKO-SIGN-RESPONSE-V1"
    );
    assert_eq!(
        text_at(g, &["refusal", "document", "format"]),
        "TEBAKO-SIGN-REFUSAL-V1"
    );
    let codes = strings_at(g, &["refusal", "document", "codes"]);
    for code in [
        REFUSAL_OIDC_TOKEN_INVALID,
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
        REFUSAL_REQUEST_MALFORMED,
        tebako_signer::keyless::REFUSAL_DIGEST_MISMATCH,
        REFUSAL_ARTIFACT_TOO_LARGE,
        REFUSAL_ARM_UNAVAILABLE,
    ] {
        assert!(codes.iter().any(|c| c == code), "refusal code {code:?}");
    }
    let client_codes = strings_at(g, &["refusal", "document", "client_only_codes"]);
    for code in [
        tebako_signer::keyless::REFUSAL_AUTHORITY_UNAVAILABLE,
        tebako_signer::keyless::REFUSAL_RESPONSE_MALFORMED,
        tebako_signer::keyless::REFUSAL_OIDC_TOKEN_UNAVAILABLE,
        REFUSAL_UNTRUSTED_SIGNER,
        tebako_signer::keyless::REFUSAL_SIGNATURE_INVALID,
        REFUSAL_BINDING_MISMATCH,
        REFUSAL_MISSING_AUTHORITY,
        REFUSAL_MISSING_AUDIENCE,
    ] {
        assert!(
            client_codes.iter().any(|c| c == code),
            "client code {code:?}"
        );
    }

    let policy_fields = at(g, &["policy", "document", "fields"]);
    let field = |key: &str| -> &serde_norway::Value {
        policy_fields
            .as_sequence()
            .unwrap()
            .iter()
            .find(|f| f.get("key").and_then(|v| v.as_str()) == Some(key))
            .unwrap_or_else(|| panic!("policy field {key:?}"))
    };
    assert_eq!(
        field("audience").get("required").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        field("max_token_lifetime_secs")
            .get("default")
            .and_then(|v| v.as_u64()),
        Some(tebako_signer::keyless::MAX_TOKEN_LIFETIME_SECS)
    );
    assert_eq!(
        field("clock_skew_secs")
            .get("default")
            .and_then(|v| v.as_u64()),
        Some(tebako_signer::keyless::CLOCK_SKEW_SECS)
    );
    assert_eq!(
        field("max_artifact_bytes")
            .get("default")
            .and_then(|v| v.as_u64()),
        Some(tebako_signer::keyless::MAX_ARTIFACT_BYTES)
    );
}

// ---------------------------------------------------------------------
// The keyless signing client — the leg's half of the exchange (spec 09
// §11.2/§11.4/§11.8): OIDC token acquisition, the canonical request
// header, the POST, response/refusal classification and the fail-closed
// verification of the returned arms and attestation.
// ---------------------------------------------------------------------

use tebako_signer::keyless_client::{
    fetch_actions_oidc_token, fetch_oidc_token, fresh_nonce, oidc_token_url, sign_keyless,
    AuthorityConfig, HttpAnswer, KeylessSignRequest, KeylessTransport, AUDIENCE_ENV, AUTHORITY_ENV,
    REFUSAL_MISSING_AUDIENCE, REFUSAL_MISSING_AUTHORITY,
};

const SCRIPT_JWT: &str = "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ0ZXN0In0.c2ln";

type ScriptHandler = Box<dyn Fn(&str, &str, &[(&str, &str)], &[u8]) -> Result<HttpAnswer, String>>;

struct ScriptedTransport {
    handler: ScriptHandler,
}

impl ScriptedTransport {
    fn new<F>(handler: F) -> Self
    where
        F: Fn(&str, &str, &[(&str, &str)], &[u8]) -> Result<HttpAnswer, String> + 'static,
    {
        Self {
            handler: Box::new(handler),
        }
    }
}

impl KeylessTransport for ScriptedTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpAnswer, String> {
        (self.handler)("GET", url, headers, &[])
    }

    fn post(&self, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpAnswer, String> {
        (self.handler)("POST", url, headers, body)
    }
}

fn header<'a>(headers: &'a [(&str, &str)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

fn refusal_json(code: &str, detail: &str) -> String {
    format!(
        "{{\"format\":\"TEBAKO-SIGN-REFUSAL-V1\",\"code\":{},\"detail\":{}}}",
        json_string(code),
        json_string(detail)
    )
}

fn response_json(signatures: &[(&str, &[u8])], attestation: &[u8]) -> String {
    let sigs: Vec<String> = signatures
        .iter()
        .map(|(arm, asc)| {
            format!(
                "{{\"arm\":{},\"asc\":{}}}",
                json_string(arm),
                json_string(&String::from_utf8_lossy(asc))
            )
        })
        .collect();
    format!(
        "{{\"format\":\"TEBAKO-SIGN-RESPONSE-V1\",\"signatures\":[{}],\"attestation\":{}}}",
        sigs.join(","),
        json_string(&String::from_utf8_lossy(attestation))
    )
}

/// A scripted signing authority: it holds the root-shaped key, serves the
/// OIDC token endpoint, checks the request header and the posted bytes,
/// signs the requested arms and returns the response or refusal envelope
/// the test programs. `heard` records every answer it gave.
struct ScriptedAuthority {
    root: RootLike,
    /// The instrument signing the pqc arm (the dual-mode key's cut).
    pqc: Option<(Vec<u8>, String)>,
    /// The arms the authority can serve.
    serves: Vec<&'static str>,
    /// A programmed override: when set, the authority answers this status
    /// and body instead of signing.
    override_reply: Option<(u16, String)>,
    /// A programmed attestation tamper: the signed envelope is edited
    /// before it is returned.
    tamper: Option<Tamper>,
    /// How the token endpoint answers.
    oidc_reply: Option<(u16, String)>,
    /// The JWT the token endpoint hands out.
    jwt: String,
    /// The request bearer the token endpoint expects.
    request_token: String,
    /// The authority base URL.
    base: String,
    heard: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone, Copy)]
enum Tamper {
    /// Edit the attestation body without re-signing (breaks the
    /// attestation signature, bindings intact).
    EditBody,
    /// Re-sign the attestation with a different key (unknown signer).
    ForeignSigner,
    /// Return a valid attestation whose nonce is not the request's.
    WrongNonce,
    /// Return a valid attestation naming a different classical sha.
    WrongClassicalSha,
}

impl ScriptedAuthority {
    fn new(root: RootLike, base: &str) -> Self {
        Self {
            root,
            pqc: None,
            serves: vec![CLASSICAL_ARM],
            override_reply: None,
            tamper: None,
            oidc_reply: None,
            jwt: SCRIPT_JWT.to_string(),
            request_token: "the-request-token".to_string(),
            base: base.to_string(),
            heard: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn transcript(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    fn transport(&self) -> ScriptedTransport {
        let authority = self.snapshot();
        ScriptedTransport::new(move |method, url, headers, body| {
            authority.handle(method, url, headers, body)
        })
    }

    fn snapshot(&self) -> AuthoritySnapshot {
        AuthoritySnapshot {
            root: self.root.clone(),
            pqc: self.pqc.clone(),
            serves: self.serves.clone(),
            override_reply: self.override_reply.clone(),
            tamper: self.tamper,
            oidc_reply: self.oidc_reply.clone(),
            jwt: self.jwt.clone(),
            request_token: self.request_token.clone(),
            base: self.base.clone(),
            heard: Arc::clone(&self.heard),
        }
    }
}

struct AuthoritySnapshot {
    root: RootLike,
    pqc: Option<(Vec<u8>, String)>,
    serves: Vec<&'static str>,
    override_reply: Option<(u16, String)>,
    tamper: Option<Tamper>,
    oidc_reply: Option<(u16, String)>,
    jwt: String,
    request_token: String,
    base: String,
    heard: Arc<Mutex<Vec<String>>>,
}

impl AuthoritySnapshot {
    fn handle(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HttpAnswer, String> {
        self.heard.lock().unwrap().push(format!(
            "{method} {url} auth={}",
            header(headers, "Authorization").unwrap_or("<none>")
        ));
        if method == "GET" {
            if let Some((status, body)) = &self.oidc_reply {
                return Ok(HttpAnswer {
                    status: *status,
                    body: body.clone().into_bytes(),
                });
            }
            if !url.contains("audience=") {
                return Ok(HttpAnswer {
                    status: 400,
                    body: b"{\"error\":\"no audience\"}".to_vec(),
                });
            }
            if header(headers, "Authorization") != Some(&format!("Bearer {}", self.request_token)) {
                return Ok(HttpAnswer {
                    status: 401,
                    body: b"{\"error\":\"bad request token\"}".to_vec(),
                });
            }
            return Ok(HttpAnswer {
                status: 200,
                body: format!("{{\"value\":{}}}", json_string(&self.jwt)).into_bytes(),
            });
        }

        if url != format!("{}/v1/sign", self.base) {
            return Err(format!("scripted authority: unknown URL {url}"));
        }
        if header(headers, "Authorization") != Some(&format!("Bearer {}", self.jwt)) {
            return Ok(HttpAnswer {
                status: 401,
                body: refusal_json(REFUSAL_OIDC_TOKEN_INVALID, "bad bearer").into_bytes(),
            });
        }
        if let Some((status, body)) = &self.override_reply {
            return Ok(HttpAnswer {
                status: *status,
                body: body.clone().into_bytes(),
            });
        }
        let request = request_from_header(header(headers, "X-Tebako-Sign-Request").unwrap_or(""))
            .map_err(|e| format!("scripted authority: request header: {e}"))?;
        request
            .check_bytes(body)
            .map_err(|e| format!("scripted authority: {e}"))?;

        let mut signatures: Vec<(&str, Vec<u8>)> = Vec::new();
        for arm in &request.arms {
            if !self.serves.iter().any(|s| s == arm) {
                return Ok(HttpAnswer {
                    status: 403,
                    body: refusal_json(REFUSAL_ARM_UNAVAILABLE, "arm not served").into_bytes(),
                });
            }
            match arm.as_str() {
                a if a == CLASSICAL_ARM => {
                    signatures.push((CLASSICAL_ARM, authority_sign(&self.root, body)));
                }
                a if a == PQC_ARM => {
                    let (instrument, fp) = self
                        .pqc
                        .as_ref()
                        .ok_or_else(|| "scripted authority: no pqc key".to_string())?;
                    let sig = sign_detached(body, instrument, fp).map_err(|e| e.to_string())?;
                    signatures.push((PQC_ARM, armor(&sig)));
                }
                other => return Err(format!("scripted authority: unknown arm {other}")),
            }
        }
        let arms_ref: Vec<(&str, &[u8])> = signatures
            .iter()
            .map(|(arm, asc)| (*arm, asc.as_slice()))
            .collect();
        let mut att = attestation_for(&self.root, &request, &arms_ref, &self.root.subkey_keyid);
        if let Some(Tamper::WrongNonce) = self.tamper {
            att.nonce = "f".repeat(32);
        }
        if let Some(Tamper::WrongClassicalSha) = self.tamper {
            for arm in &mut att.arms {
                if arm.arm == CLASSICAL_ARM {
                    arm.signature_sha256 = "0".repeat(64);
                }
            }
        }
        let envelope = match self.tamper {
            Some(Tamper::ForeignSigner) => {
                let foreign = make_root_like("foreign-authority");
                let body = att.canonical_body().unwrap();
                let sig = sign_detached(&body, &foreign.instrument, &foreign.primary_fp).unwrap();
                let sig = armor(&sig);
                let mut out = Vec::new();
                out.extend_from_slice(ATTESTATION_MARKER_BEGIN.as_bytes());
                out.push(b'\n');
                out.extend_from_slice(&body);
                out.extend_from_slice(SIGNATURE_MARKER_BEGIN.as_bytes());
                out.push(b'\n');
                out.extend_from_slice(&sig);
                out
            }
            _ => {
                let signed =
                    sign_attestation(&att, &self.root.instrument, &self.root.primary_fp).unwrap();
                if let Some(Tamper::EditBody) = self.tamper {
                    // A parseable body edit that breaks the signature while
                    // leaving every binding field intact: the attestation
                    // signature is Invalid.
                    let text = String::from_utf8(signed).unwrap();
                    text.replacen(
                        &format!("issued_at: {}", att.issued_at),
                        &format!("issued_at: {}", att.issued_at + 1),
                        1,
                    )
                    .into_bytes()
                } else {
                    signed
                }
            }
        };
        let sig_refs: Vec<(&str, &[u8])> = signatures
            .iter()
            .map(|(arm, asc)| (*arm, asc.as_slice()))
            .collect();
        Ok(HttpAnswer {
            status: 200,
            body: response_json(&sig_refs, &envelope).into_bytes(),
        })
    }
}

fn attestation_for(
    root: &RootLike,
    req: &SignRequest,
    arms: &[(&str, &[u8])],
    subkey_keyid: &str,
) -> Attestation {
    Attestation {
        artifact: req.artifact.clone(),
        digest: req.digest.clone(),
        request_sha256: sha256_hex(&req.render().unwrap()),
        signer_keyid: root.primary_keyid.clone(),
        signing_subkey_keyid: subkey_keyid.to_string(),
        arms: arms
            .iter()
            .map(|(arm, asc)| ArmSignature {
                arm: (*arm).to_string(),
                signature_sha256: sha256_hex(asc),
            })
            .collect(),
        identity: identity(),
        issued_at: IAT,
        nonce: req.nonce.clone(),
    }
}

const OIDC_URL: &str = "http://127.0.0.1:1/oidc?api-version=2.0";
const AUTHORITY_BASE: &str = "https://authority.test";

fn authority_config() -> AuthorityConfig {
    AuthorityConfig::resolve(Some(AUTHORITY_BASE), Some("tebako-release"), &|_| None).unwrap()
}

#[test]
fn client_signs_classical_through_the_scripted_authority() {
    let root = make_root_like("client-classical");
    let keyring = keyring_of(&root.public, "client-classical");
    let authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
    let transport = authority.transport();
    let config = authority_config();

    let jwt = fetch_oidc_token(&transport, OIDC_URL, "the-request-token", &config.audience)
        .expect("the job's OIDC token");
    assert_eq!(jwt, SCRIPT_JWT);
    assert!(
        authority.transcript().iter().any(|h| h
            .starts_with("GET http://127.0.0.1:1/oidc?api-version=2.0&audience=tebako-release")),
        "{:?}",
        authority.transcript()
    );

    let data = b"tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64";
    let nonce = NONCE;
    let outcome = sign_keyless(
        &transport,
        &config,
        &jwt,
        &KeylessSignRequest {
            artifact: "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64",
            bytes: data,
            arms: &[CLASSICAL_ARM],
            nonce,
            keyring: &keyring,
        },
    )
    .expect("the keyless exchange");

    assert_eq!(outcome.arms.len(), 1);
    assert_eq!(outcome.arms[0].arm, CLASSICAL_ARM);
    assert_eq!(
        outcome.attestation.artifact,
        "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64"
    );
    assert_eq!(outcome.attestation.signer_keyid, root.primary_keyid);
    assert_eq!(outcome.attestation.signing_subkey_keyid, root.subkey_keyid);
    assert_eq!(outcome.attestation.nonce, nonce);
    assert_eq!(
        outcome.attestation.digest,
        format!("sha256:{}", sha256_hex(data))
    );
    assert!(matches!(
        outcome.artifact_signature,
        VerifyOutcome::Trusted(_)
    ));
    assert!(matches!(
        outcome.attestation_signature,
        VerifyOutcome::Trusted(_)
    ));
    // The POST carried the three spec headers and the artifact bytes.
    assert!(
        authority
            .transcript()
            .iter()
            .any(|h| h.starts_with(&format!("POST {AUTHORITY_BASE}/v1/sign auth=Bearer eyJ"))),
        "{:?}",
        authority.transcript()
    );
    // The attestation envelope's signature verifies against the root keyring.
    let (parsed, _outcome) =
        verify_attestation(&keyring, &outcome.attestation_envelope).expect("envelope verifies");
    assert_eq!(parsed, outcome.attestation);

    // The evidence lines (spec 09 §11.5): the identity summary + the
    // event=keyless-sign journal row.
    let identity_line = outcome.attestation.identity_line();
    assert!(
        identity_line.starts_with(
            "identity: repository=tamatebako/tebako-runtime-ruby repository_id=939148746"
        ),
        "{identity_line}"
    );
    assert!(identity_line.contains(
        "workflow_ref=tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main"
    ));
    let journal = outcome.attestation.journal_line();
    assert!(
        journal.starts_with(
            "event=keyless-sign artifact=tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64 "
        ),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("digest=sha256:{}", sha256_hex(data))),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("signer_keyid={}", root.primary_keyid)),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("signing_subkey_keyid={}", root.subkey_keyid)),
        "{journal}"
    );
    assert!(journal.contains(&format!("nonce={nonce}")), "{journal}");
    assert!(
        journal.contains(&format!(
            "arm_classical={}",
            sha256_hex(&outcome.arms[0].asc)
        )),
        "{journal}"
    );
    assert!(
        journal
            .contains("identity_subject=repo:tamatebako/tebako-runtime-ruby:ref:refs/tags/v0.17.0"),
        "{journal}"
    );
}

#[test]
fn client_signs_both_arms_when_the_authority_returns_pqc() {
    let dm =
        tebako_signer::pqc::generate_dual_mode_key("client-dual <dual@tebako.invalid>").unwrap();
    let instrument = tebako_signer::pqc::export_signing_instrument(&dm.secret_key).unwrap();
    let root = RootLike {
        instrument,
        public: dm.public_key.clone(),
        primary_keyid: tebako_signer::hex_lower(
            &keyid_bytes_from_fingerprint(&dm.primary_fingerprint).unwrap(),
        ),
        subkey_keyid: tebako_signer::hex_lower(
            &keyid_bytes_from_fingerprint(&dm.classical_sub_fingerprint).unwrap(),
        ),
        primary_fp: dm.primary_fingerprint.clone(),
    };
    let keyring = keyring_of(&root.public, "client-dual");
    let mut authority = ScriptedAuthority::new(root, AUTHORITY_BASE);
    authority.pqc = Some((dm.secret_key.clone(), dm.pqc_sub_fingerprint.clone()));
    authority.serves = vec![CLASSICAL_ARM, PQC_ARM];
    let transport = authority.transport();
    let config = authority_config();
    let jwt =
        fetch_oidc_token(&transport, OIDC_URL, "the-request-token", &config.audience).unwrap();

    let data = b"dual-mode runtime bytes";
    let outcome = sign_keyless(
        &transport,
        &config,
        &jwt,
        &KeylessSignRequest {
            artifact: "tebako-runtime-dual",
            bytes: data,
            arms: &[CLASSICAL_ARM, PQC_ARM],
            nonce: NONCE,
            keyring: &keyring,
        },
    )
    .expect("the two-arm exchange");
    assert_eq!(outcome.arms.len(), 2);
    assert_eq!(outcome.arms[0].arm, CLASSICAL_ARM);
    assert_eq!(outcome.arms[1].arm, PQC_ARM);
    assert!(outcome
        .attestation
        .arm_signature_sha256(CLASSICAL_ARM)
        .is_some());
    assert_eq!(
        outcome.attestation.arm_signature_sha256(PQC_ARM),
        Some(sha256_hex(&outcome.arms[1].asc).as_str())
    );
    // Both returned arms verify Trusted through the unchanged path.
    for arm in &outcome.arms {
        let dearmored = rnp::dearmor_bytes(&arm.asc).unwrap();
        assert!(matches!(
            verify_detached_full(&keyring, data, &dearmored).unwrap(),
            VerifyOutcome::Trusted(_)
        ));
    }
}

#[test]
fn client_treats_every_authority_refusal_as_a_named_error() {
    let root = make_root_like("client-refusal");
    let keyring = keyring_of(&root.public, "client-refusal");
    let data = b"artifact bytes";
    for code in [
        REFUSAL_OIDC_TOKEN_INVALID,
        REFUSAL_IDENTITY_NOT_AUTHORIZED,
        REFUSAL_REQUEST_MALFORMED,
        tebako_signer::keyless::REFUSAL_DIGEST_MISMATCH,
        REFUSAL_ARTIFACT_TOO_LARGE,
        REFUSAL_ARM_UNAVAILABLE,
    ] {
        let mut authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
        authority.override_reply = Some((403, refusal_json(code, "scripted refusal")));
        let transport = authority.transport();
        let err = sign_keyless(
            &transport,
            &authority_config(),
            SCRIPT_JWT,
            &KeylessSignRequest {
                artifact: "artifact",
                bytes: data,
                arms: &[CLASSICAL_ARM],
                nonce: NONCE,
                keyring: &keyring,
            },
        )
        .unwrap_err();
        assert_refusal(&err, code);
        assert!(err.to_string().contains("scripted refusal"), "{err}");
    }
}

#[test]
fn client_rejects_malformed_answers_and_transport_failures_named() {
    let root = make_root_like("client-malformed");
    let keyring = keyring_of(&root.public, "client-malformed");
    let data = b"artifact bytes";
    let cases: Vec<(u16, Option<String>)> = vec![
        (200, Some("not json".into())),
        (200, Some("{\"format\":\"TEBAKO-SIGN-RESPONSE-V0\"}".into())),
        (500, Some("internal error".into())),
        (400, Some("{\"format\":\"TEBAKO-SIGN-REFUSAL-V0\"}".into())),
    ];
    for (status, reply) in cases {
        let mut authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
        authority.override_reply = reply.map(|b| (status, b));
        let transport = authority.transport();
        let err = sign_keyless(
            &transport,
            &authority_config(),
            SCRIPT_JWT,
            &KeylessSignRequest {
                artifact: "artifact",
                bytes: data,
                arms: &[CLASSICAL_ARM],
                nonce: NONCE,
                keyring: &keyring,
            },
        )
        .unwrap_err();
        assert_refusal(&err, REFUSAL_RESPONSE_MALFORMED);
    }

    // A transport failure is the named authority-unavailable.
    let unreachable = ScriptedTransport::new(|_, _, _, _| Err("connection refused".to_string()));
    let err = sign_keyless(
        &unreachable,
        &authority_config(),
        SCRIPT_JWT,
        &KeylessSignRequest {
            artifact: "artifact",
            bytes: data,
            arms: &[CLASSICAL_ARM],
            nonce: NONCE,
            keyring: &keyring,
        },
    )
    .unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_AUTHORITY_UNAVAILABLE);
    assert!(err.to_string().contains("connection refused"), "{err}");
}

#[test]
fn client_rejects_attestation_tamper_and_binding_mismatches_named() {
    let root = make_root_like("client-tamper");
    let keyring = keyring_of(&root.public, "client-tamper");
    let data = b"the signed bytes";
    let cases = [
        (
            Tamper::EditBody,
            tebako_signer::keyless::REFUSAL_SIGNATURE_INVALID,
        ),
        (Tamper::ForeignSigner, REFUSAL_UNTRUSTED_SIGNER),
        (Tamper::WrongNonce, REFUSAL_BINDING_MISMATCH),
        (Tamper::WrongClassicalSha, REFUSAL_BINDING_MISMATCH),
    ];
    for (tamper, wanted) in cases {
        let mut authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
        authority.tamper = Some(tamper);
        let transport = authority.transport();
        let err = sign_keyless(
            &transport,
            &authority_config(),
            SCRIPT_JWT,
            &KeylessSignRequest {
                artifact: "artifact",
                bytes: data,
                arms: &[CLASSICAL_ARM],
                nonce: NONCE,
                keyring: &keyring,
            },
        )
        .unwrap_err();
        assert_refusal(&err, wanted);
    }

    // A well-formed, correctly bound answer from an authority whose key
    // is not in the trusted keyring: `untrusted-signer`.
    let authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
    let other_keyring = keyring_of(&make_root_like("other-key").public, "other-key");
    let transport = authority.transport();
    let err = sign_keyless(
        &transport,
        &authority_config(),
        SCRIPT_JWT,
        &KeylessSignRequest {
            artifact: "artifact",
            bytes: data,
            arms: &[CLASSICAL_ARM],
            nonce: NONCE,
            keyring: &other_keyring,
        },
    )
    .unwrap_err();
    assert_refusal(&err, REFUSAL_UNTRUSTED_SIGNER);
}

#[test]
fn client_requires_exactly_the_requested_arms() {
    let root = make_root_like("client-arms");
    let keyring = keyring_of(&root.public, "client-arms");
    let data = b"arm bytes";
    // A two-arm request answered with one arm is `arm-unavailable`.
    let mut authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
    authority.serves = vec![CLASSICAL_ARM];
    let transport = authority.transport();
    let err = sign_keyless(
        &transport,
        &authority_config(),
        SCRIPT_JWT,
        &KeylessSignRequest {
            artifact: "artifact",
            bytes: data,
            arms: &[CLASSICAL_ARM, PQC_ARM],
            nonce: NONCE,
            keyring: &keyring,
        },
    )
    .unwrap_err();
    assert_refusal(&err, REFUSAL_ARM_UNAVAILABLE);

    // A classical-only request must name the classical arm.
    let err = sign_keyless(
        &transport,
        &authority_config(),
        SCRIPT_JWT,
        &KeylessSignRequest {
            artifact: "artifact",
            bytes: data,
            arms: &[PQC_ARM],
            nonce: NONCE,
            keyring: &keyring,
        },
    )
    .unwrap_err();
    assert_refusal(&err, REFUSAL_REQUEST_MALFORMED);

    // A response with an unrequested arm is a malformed answer.
    let mut authority = ScriptedAuthority::new(root.clone(), AUTHORITY_BASE);
    let response = {
        let req = request_for(data, &[CLASSICAL_ARM]);
        let asc = authority_sign(&root, data);
        let att = attestation(&root, &req, &asc);
        let envelope = sign_attestation(&att, &root.instrument, &root.primary_fp).unwrap();
        // The response claims a pqc arm the request never asked for.
        response_json(&[(CLASSICAL_ARM, &asc), (PQC_ARM, &asc)], &envelope)
    };
    authority.override_reply = Some((200, response));
    let transport = authority.transport();
    let err = sign_keyless(
        &transport,
        &authority_config(),
        SCRIPT_JWT,
        &KeylessSignRequest {
            artifact: "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64",
            bytes: data,
            arms: &[CLASSICAL_ARM],
            nonce: NONCE,
            keyring: &keyring,
        },
    )
    .unwrap_err();
    assert_refusal(&err, REFUSAL_RESPONSE_MALFORMED);
}

#[test]
fn oidc_token_acquisition_fails_closed_named() {
    let root = make_root_like("client-oidc");
    let authority = ScriptedAuthority::new(root, AUTHORITY_BASE);
    let transport = authority.transport();
    let env_none = |_: &str| None;
    let err = fetch_actions_oidc_token(&transport, &env_none, "aud").unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_OIDC_TOKEN_UNAVAILABLE);
    assert!(err.to_string().contains("id-token: write"), "{err}");

    // A token endpoint that answers non-200 is the same named failure.
    let mut authority = ScriptedAuthority::new(make_root_like("client-oidc-2"), AUTHORITY_BASE);
    authority.oidc_reply = Some((500, "nope".into()));
    let transport = authority.transport();
    let err = fetch_oidc_token(&transport, OIDC_URL, "the-request-token", "aud").unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_OIDC_TOKEN_UNAVAILABLE);

    // An answer without a token, or a non-JWT value, is the same failure.
    let bad = ScriptedTransport::new(|_, _, _, _| {
        Ok(HttpAnswer {
            status: 200,
            body: b"{\"value\":\"not-a-jwt\"}".to_vec(),
        })
    });
    let err = fetch_oidc_token(&bad, OIDC_URL, "the-request-token", "aud").unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_OIDC_TOKEN_UNAVAILABLE);
    let empty = ScriptedTransport::new(|_, _, _, _| {
        Ok(HttpAnswer {
            status: 200,
            body: b"{}".to_vec(),
        })
    });
    let err = fetch_oidc_token(&empty, OIDC_URL, "the-request-token", "aud").unwrap_err();
    assert_refusal(&err, tebako_signer::keyless::REFUSAL_OIDC_TOKEN_UNAVAILABLE);

    // The audience is URL-encoded into the token request.
    assert_eq!(
        oidc_token_url(
            "http://127.0.0.1:1/oidc?api-version=2.0",
            "https://a.example/x y"
        ),
        "http://127.0.0.1:1/oidc?api-version=2.0&audience=https%3A%2F%2Fa.example%2Fx%20y"
    );
    assert_eq!(
        oidc_token_url("http://127.0.0.1:1/oidc", "aud"),
        "http://127.0.0.1:1/oidc?audience=aud"
    );
}

#[test]
fn authority_config_is_explicit_with_an_env_fallback() {
    let none = |_: &str| None;
    let env = |k: &str| match k {
        AUTHORITY_ENV => Some("https://authority.test/".to_string()),
        AUDIENCE_ENV => Some("tebako-release".to_string()),
        _ => None,
    };
    let config = AuthorityConfig::resolve(None, None, &env).unwrap();
    assert_eq!(config.base_url, "https://authority.test");
    assert_eq!(config.audience, "tebako-release");
    assert_eq!(config.sign_url(), "https://authority.test/v1/sign");

    let flagged =
        AuthorityConfig::resolve(Some("http://127.0.0.1:9"), Some("flag-aud"), &env).unwrap();
    assert_eq!(flagged.sign_url(), "http://127.0.0.1:9/v1/sign");
    assert_eq!(flagged.audience, "flag-aud");

    let err = AuthorityConfig::resolve(None, Some("aud"), &none).unwrap_err();
    assert_refusal(&err, REFUSAL_MISSING_AUTHORITY);
    let err = AuthorityConfig::resolve(Some("https://a"), None, &none).unwrap_err();
    assert_refusal(&err, REFUSAL_MISSING_AUDIENCE);
    let err = AuthorityConfig::resolve(Some("authority.test"), Some("aud"), &none).unwrap_err();
    assert_refusal(&err, REFUSAL_MISSING_AUTHORITY);
}

#[test]
fn fresh_nonce_is_32_lowercase_hex_and_distinct() {
    let a = fresh_nonce().unwrap();
    let b = fresh_nonce().unwrap();
    assert_eq!(a.len(), 32);
    assert!(a
        .bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    assert!(b
        .bytes()
        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)));
    assert_ne!(a, b);
}
