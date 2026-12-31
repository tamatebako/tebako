//! The CNSA 2.0 / federal PQC signing profile tests (spec 09 §5c): the
//! ML-DSA-87+Ed448 arm over SHA-512, the PQC-only key mint (no classical
//! arm), the rotation path from a dual-arm key, the named refusals, and
//! the PQC-only policy grammar.

use tebako_signer::cnsa2;
use tebako_signer::{verify_detached_full, VerifyOutcome};

const MSG: &[u8] = b"the canonical trailer bytes of a tebako package";

fn is_trusted(public_key: &[u8], data: &[u8], signature: &[u8]) -> bool {
    matches!(
        verify_detached_full(public_key, data, signature).expect("verify"),
        VerifyOutcome::Trusted(_)
    )
}

#[test]
fn profile_and_policy_grammar_is_named_never_guessed() {
    assert_eq!(
        cnsa2::parse_profile("cnsa2").unwrap(),
        tpkg::pqc_profile::PqcProfile::Cnsa2
    );
    assert_eq!(
        cnsa2::parse_profile("hybrid").unwrap(),
        tpkg::pqc_profile::PqcProfile::Hybrid
    );
    let err = cnsa2::parse_profile("cnsa-3").unwrap_err();
    assert!(
        err.to_string().contains("unknown PQC profile 'cnsa-3'"),
        "{err}"
    );
    assert!(!cnsa2::require_pqc_only_from_env(&|_| None).unwrap());
    assert!(cnsa2::require_pqc_only_from_env(&|_| Some("1".into())).unwrap());
    let err = cnsa2::require_pqc_only_from_env(&|_| Some("maybe".into())).unwrap_err();
    assert!(
        err.to_string().contains("TEBAKO_REQUIRE_PQC_ONLY='maybe'"),
        "{err}"
    );
    assert_eq!(cnsa2::CNSA2_SIGN_ALGORITHM, "ML-DSA-87+ED448");
    assert_eq!(cnsa2::CNSA2_ARM_SUFFIX, ".ml-dsa87.asc");
}

#[cfg(feature = "pqc")]
#[test]
fn a_cnsa2_key_is_pqc_only_by_construction_and_its_arm_verifies() {
    let key = cnsa2::generate_cnsa2_key("cnsa2 test <cnsa2@tebako.invalid>").expect("mint");
    assert_eq!(
        cnsa2::cnsa2_arm_fingerprint(&key.secret_key)
            .unwrap()
            .as_deref(),
        Some(key.cnsa2_arm_fingerprint.as_str()),
        "the ML-DSA-87+Ed448 arm is the key's profile arm"
    );
    assert_eq!(
        tebako_signer::pqc::pqc_arm_fingerprint(&key.secret_key).unwrap(),
        None,
        "a CNSA 2.0 key carries no ML-DSA-65+Ed25519 arm"
    );
    assert!(
        !tebako_signer::pqc::classical_signing_arm_present(&key.secret_key).unwrap(),
        "a CNSA 2.0 key carries no classical signing arm"
    );

    let sig = cnsa2::sign_detached_cnsa2(MSG, &key.secret_key, &key.cnsa2_arm_fingerprint, None)
        .expect("sign");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).unwrap();
    assert_eq!(issuer, key.cnsa2_arm_fingerprint);
    assert!(
        is_trusted(&key.public_key, MSG, &sig),
        "the ML-DSA-87+Ed448 arm verifies with librnp"
    );
    assert!(
        !is_trusted(&key.public_key, b"tampered", &sig),
        "a tampered message never verifies"
    );
}

#[cfg(feature = "pqc")]
#[test]
fn the_cnsa2_arm_joins_a_v6_dual_mode_key_beside_its_existing_arms() {
    let dm = tebako_signer::pqc::generate_dual_mode_key("rotation test <r@tebako.invalid>")
        .expect("dual-mode mint");
    let added = cnsa2::add_cnsa2_signing_subkey(&dm.secret_key, &dm.primary_fingerprint)
        .expect("attach the cnsa2 arm");
    assert_eq!(
        cnsa2::cnsa2_arm_fingerprint(&added.secret_key)
            .unwrap()
            .as_deref(),
        Some(added.subkey_fingerprint.as_str())
    );
    assert_eq!(
        tebako_signer::pqc::pqc_arm_fingerprint(&added.secret_key)
            .unwrap()
            .as_deref(),
        Some(dm.pqc_sub_fingerprint.as_str()),
        "the hybrid composite arm survives the attach"
    );
    assert!(
        tebako_signer::pqc::classical_signing_arm_present(&added.secret_key).unwrap(),
        "the classical arm survives the attach"
    );
    let sig = cnsa2::sign_detached_cnsa2(MSG, &added.secret_key, &added.subkey_fingerprint, None)
        .expect("sign");
    assert!(is_trusted(&added.public_key, MSG, &sig));
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).unwrap();
    assert_eq!(issuer, added.subkey_fingerprint);
}

#[cfg(not(feature = "pqc"))]
#[test]
fn the_cnsa2_operations_are_the_named_compiled_out_error() {
    let err = cnsa2::generate_cnsa2_key("compiled-out <c@tebako.invalid>").unwrap_err();
    assert!(matches!(err, tebako_signer::SignerError::PqcCompiledOut(_)));
    let err = cnsa2::cnsa2_arm_fingerprint(b"not a key").unwrap_err();
    assert!(matches!(err, tebako_signer::SignerError::PqcCompiledOut(_)));
    let err = cnsa2::sign_detached_cnsa2(MSG, b"not a key", "00", None).unwrap_err();
    assert!(matches!(err, tebako_signer::SignerError::PqcCompiledOut(_)));
}
