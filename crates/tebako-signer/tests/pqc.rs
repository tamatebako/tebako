//! tebako-signer PQC tests: the capability probe, the dual-mode
//! machinery (spec 09 §7's dual-mode realization — the intra-key arm on
//! an existing key and the fresh mint), per-arm sign/verify round-trips,
//! and the declared-arms adjudication rule (spec 09 §5b).

use tebako_signer::pqc::{
    self, adjudicate, Arm, ArmVerdict, Capability, DeclaredArms, HybridOutcome,
};
use tebako_signer::{sign_detached, verify_detached_full, VerifyOutcome};

/// The subkeyed release-shape fixture (certify-only Ed25519 primary +
/// Ed25519 signing subkey) — the executed classical root's shape.
const PRIMARY_FP: &str = "58CF65380FB5C5A8FA7239DD50849A8E5658E47A";
const CLASSICAL_SUB_FP: &str = "2B09411497507C279F85F41E2D6DF607DFC5AAD5";

fn fixture_secret() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/subkeyed-release-shape.key.asc"
    ))
    .expect("fixture secret key")
}

fn fixture_public() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/subkeyed-release-shape.pub.asc"
    ))
    .expect("fixture public key")
}

const MSG: &[u8] = b"the canonical trailer bytes of a tebako package";

// ---------------------------------------------------------------------
// The capability probe (both build shapes).
// ---------------------------------------------------------------------

#[test]
fn capability_probe_matches_the_build_shape() {
    #[cfg(feature = "pqc")]
    {
        assert!(pqc::supports_pqc(), "vendored librnp has ENABLE_PQC");
        assert_eq!(pqc::capability(), Capability::Enabled);
        assert!(pqc::ensure_pqc().is_ok());
    }
    #[cfg(not(feature = "pqc"))]
    {
        assert!(!pqc::supports_pqc());
        assert_eq!(pqc::capability(), Capability::CompiledOut);
        let err = pqc::ensure_pqc().unwrap_err();
        assert!(matches!(
            err,
            tebako_signer::SignerError::PqcCompiledOut(_)
        ));
        let arm_err = pqc::add_pqc_signing_subkey(&fixture_secret(), PRIMARY_FP).unwrap_err();
        assert!(matches!(
            arm_err,
            tebako_signer::SignerError::PqcCompiledOut(_)
        ));
        let mint_err =
            pqc::generate_dual_mode_key("compiled-out test <c@tebako.invalid>").unwrap_err();
        assert!(matches!(
            mint_err,
            tebako_signer::SignerError::PqcCompiledOut(_)
        ));
    }
}

// ---------------------------------------------------------------------
// The intra-key realization: the PQC arm added to an existing v4 key —
// the executed root's shape (feature pqc only).
// ---------------------------------------------------------------------

#[cfg(feature = "pqc")]
#[test]
#[ignore = "rnpgp/rnp#2613: a composite-carrying key's exports do not round-trip (Bad format on reload), so the sign step can't load the updated secret; unignore when the upstream fix lands"]
fn add_pqc_arm_to_existing_v4_key() {
    let arm = pqc::add_pqc_signing_subkey(&fixture_secret(), PRIMARY_FP)
        .expect("composite arm attach");

    // A new subkey, distinct from the primary and the classical subkey.
    assert_ne!(arm.subkey_fingerprint, PRIMARY_FP);
    assert_ne!(arm.subkey_fingerprint, CLASSICAL_SUB_FP);
    assert_eq!(arm.subkey_fingerprint.len(), 40);

    // The classical arm still signs and verifies against the UPDATED key.
    let classical_sig = sign_detached(MSG, &arm.secret_key, CLASSICAL_SUB_FP)
        .expect("classical arm signs on the updated key");
    let outcome = verify_detached_full(&arm.public_key, MSG, &classical_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "classical arm verifies against the updated key: {outcome:?}"
    );

    // The PQC arm signs and verifies against the updated key.
    let pqc_sig = sign_detached(MSG, &arm.secret_key, &arm.subkey_fingerprint)
        .expect("pqc arm signs");
    let outcome = verify_detached_full(&arm.public_key, MSG, &pqc_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "pqc arm verifies against the updated key: {outcome:?}"
    );

    // Old-reader behavior: the classical arm verifies against the
    // PRE-arm public export too — a pre-hybrid consumer holding the old
    // key is untouched (spec 00 invariant 7).
    let outcome = verify_detached_full(&fixture_public(), MSG, &classical_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "classical arm verifies against the pre-arm export: {outcome:?}"
    );

    // Tamper: the PQC arm's signature must fail loudly (the declared
    // arm is then InvalidArm under adjudicate).
    let tampered = b"tampered canonical trailer bytes of a tebako package";
    let outcome = verify_detached_full(&arm.public_key, tampered, &pqc_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid(_)),
        "tampered data fails the pqc arm: {outcome:?}"
    );
}

// ---------------------------------------------------------------------
// The fresh-mint realization (feature pqc only).
// ---------------------------------------------------------------------

#[cfg(feature = "pqc")]
#[test]
#[ignore = "rnpgp/rnp#2613: a composite-carrying key's exports do not round-trip (Bad format on reload), so the sign step can't load the updated secret; unignore when the upstream fix lands"]
fn mint_dual_mode_key_two_arms_one_identity() {
    let dm = pqc::generate_dual_mode_key("tebako-signer dual-mode test <dual@tebako.invalid>")
        .expect("dual-mode mint");

    // Three distinct identifiers: primary, classical arm, PQC arm.
    assert_ne!(dm.pqc_sub_fingerprint, dm.classical_sub_fingerprint);
    assert_ne!(dm.primary_fingerprint, dm.pqc_sub_fingerprint);
    assert_eq!(dm.primary_fingerprint.len(), 40);
    assert!(!dm.public_key.is_empty());
    assert!(!dm.secret_key.is_empty());

    // The classical arm signs and verifies against the minted key.
    let classical_sig = sign_detached(MSG, &dm.secret_key, &dm.classical_sub_fingerprint)
        .expect("classical arm signs");
    let outcome = verify_detached_full(&dm.public_key, MSG, &classical_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "classical arm verifies: {outcome:?}"
    );

    // The PQC arm signs and verifies against the minted key.
    let pqc_sig = sign_detached(MSG, &dm.secret_key, &dm.pqc_sub_fingerprint)
        .expect("pqc arm signs");
    let outcome = verify_detached_full(&dm.public_key, MSG, &pqc_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "pqc arm verifies: {outcome:?}"
    );

    // Tamper: the PQC arm's signature fails loudly.
    let tampered = b"tampered canonical trailer bytes of a tebako package";
    let outcome = verify_detached_full(&dm.public_key, tampered, &pqc_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Invalid(_)),
        "tampered data fails the pqc arm: {outcome:?}"
    );

    // Key-version evidence (records the minted primary's version so the
    // dual-mode shape's reader-compatibility is on record).
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        &dm.public_key,
        rnp::LoadSaveFlags::PUBLIC,
    )
    .expect("load minted key");
    let key = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&dm.primary_fingerprint))
        .expect("find")
        .expect("primary present");
    let version = key.version().expect("version");
    assert!(
        matches!(version, 4 | 6),
        "unexpected primary version {version}"
    );
    eprintln!(
        "dual-mode mint: primary version {version} {}, classical arm {}, pqc arm {}",
        dm.primary_fingerprint, dm.classical_sub_fingerprint, dm.pqc_sub_fingerprint
    );
}

// ---------------------------------------------------------------------
// The declared-arms adjudication rule (spec 09 §5b) — table-driven.
// ---------------------------------------------------------------------

fn declared(classical: bool, pqc: bool) -> DeclaredArms {
    DeclaredArms { classical, pqc }
}

#[test]
fn adjudicate_unsigned_artifact_when_neither_arm_declared() {
    let out = adjudicate(
        &declared(false, false),
        &(None, None),
        Capability::Enabled,
    );
    assert_eq!(out, HybridOutcome::UnsignedArtifact);
}

#[test]
fn adjudicate_classical_only() {
    let trusted = Some(ArmVerdict::Trusted("0123456789abcdef".into()));
    let out = adjudicate(
        &declared(true, false),
        &(trusted, None),
        Capability::Enabled,
    );
    assert_eq!(
        out,
        HybridOutcome::AuthenticatedClassical {
            keyid: "0123456789abcdef".into(),
            pqc_arm_unverified: false,
        }
    );
}

#[test]
fn adjudicate_pqc_only() {
    let trusted = Some(ArmVerdict::Trusted("fedcba9876543210".into()));
    let out = adjudicate(
        &declared(false, true),
        &(None, trusted),
        Capability::Enabled,
    );
    assert_eq!(
        out,
        HybridOutcome::AuthenticatedPqc {
            keyid: "fedcba9876543210".into(),
        }
    );
}

#[test]
fn adjudicate_hybrid_both_arms_trusted() {
    let c = Some(ArmVerdict::Trusted("0123456789abcdef".into()));
    let p = Some(ArmVerdict::Trusted("fedcba9876543210".into()));
    let out = adjudicate(&declared(true, true), &(c, p), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::AuthenticatedHybrid {
            keyid: "fedcba9876543210".into(),
        }
    );
}

#[test]
fn adjudicate_invalid_arm_is_fatal_never_a_fallback() {
    let c = Some(ArmVerdict::Trusted("0123456789abcdef".into()));
    let p = Some(ArmVerdict::Invalid(Some("fedcba9876543210".into())));
    let out = adjudicate(&declared(true, true), &(c, p), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::InvalidArm {
            arm: Arm::Pqc,
            keyid: Some("fedcba9876543210".into()),
        }
    );

    let c = Some(ArmVerdict::Invalid(None));
    let p = Some(ArmVerdict::Trusted("fedcba9876543210".into()));
    let out = adjudicate(&declared(true, true), &(c, p), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::InvalidArm {
            arm: Arm::Classical,
            keyid: None,
        }
    );
}

#[test]
fn adjudicate_untrusted_signer_when_no_arm_authenticates() {
    let c = Some(ArmVerdict::Untrusted("0123456789abcdef".into()));
    let out = adjudicate(&declared(true, false), &(c, None), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::UntrustedSigner {
            keyid: "0123456789abcdef".into(),
        }
    );
}

#[test]
fn adjudicate_declared_arm_without_verdict_is_invalid_when_capable() {
    // classical declared, no verdict, capability enabled → strictness.
    let out = adjudicate(&declared(true, false), &(None, None), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::InvalidArm {
            arm: Arm::Classical,
            keyid: None,
        }
    );
    // pqc declared, no verdict, capability enabled → strictness.
    let c = Some(ArmVerdict::Trusted("0123456789abcdef".into()));
    let out = adjudicate(&declared(true, true), &(c, None), Capability::Enabled);
    assert_eq!(
        out,
        HybridOutcome::InvalidArm {
            arm: Arm::Pqc,
            keyid: None,
        }
    );
}

#[test]
fn adjudicate_capability_missing_paths() {
    let trusted = Some(ArmVerdict::Trusted("0123456789abcdef".into()));
    for capability in [Capability::CompiledOut, Capability::Unsupported] {
        // pqc-only declared + missing capability → the UNVERIFIED class.
        let out = adjudicate(&declared(false, true), &(None, None), capability);
        assert_eq!(out, HybridOutcome::UnverifiedPqcCapabilityMissing);

        // classical trusted + pqc declared but unverifiable →
        // authenticated classical with the loud-note flag.
        let out = adjudicate(&declared(true, true), &(trusted.clone(), None), capability);
        assert_eq!(
            out,
            HybridOutcome::AuthenticatedClassical {
                keyid: "0123456789abcdef".into(),
                pqc_arm_unverified: true,
            }
        );
    }
}
