//! Keyless (OIDC-backed) CI signing tests (spec 09 §11, tebako#1276):
//! the request/attestation grammars, the identity policy, and the proof
//! that a keyless-produced signature verifies through the UNCHANGED
//! consumer path.

use tebako_signer::keyless::{
    adjudicate, base64url_nopad, check_attestation_binding, glob_match, parse_attestation,
    parse_sign_refusal, parse_sign_response, request_from_header, request_header_value, sha256_hex,
    sign_attestation, verify_attestation, verify_keyless_artifact, ArmSignature, Attestation,
    Identity, OidcClaims, Policy, PolicyEntry, SignRequest, ATTESTATION_FORMAT,
    ATTESTATION_MARKER_BEGIN, CLASSICAL_ARM, OIDC_ISSUER, PQC_ARM, REFUSAL_ARM_UNAVAILABLE,
    REFUSAL_ARTIFACT_TOO_LARGE, REFUSAL_BINDING_MISMATCH, REFUSAL_IDENTITY_NOT_AUTHORIZED,
    REFUSAL_OIDC_TOKEN_INVALID, REFUSAL_REQUEST_MALFORMED, REFUSAL_RESPONSE_MALFORMED,
    REQUEST_FORMAT, SIGNATURE_MARKER_BEGIN,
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
    assert!(client_codes
        .iter()
        .any(|c| c == tebako_signer::keyless::REFUSAL_AUTHORITY_UNAVAILABLE));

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
