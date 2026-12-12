//! tebako-signer PQC tests: the capability probe, the dual-mode
//! machinery (spec 09 §7's dual-mode realization — the intra-key arm on
//! an existing key and the fresh mint), per-arm sign/verify round-trips,
//! and the declared-arms adjudication rule (spec 09 §5b).

use tebako_signer::pqc::{
    self, adjudicate, Arm, ArmVerdict, Capability, DeclaredArms, HybridOutcome,
};
use tebako_signer::{sign_detached, verify_detached_full, VerifyOutcome};

/// The subkeyed release-shape fixture (certify-only Ed25519 primary +
/// Ed25519 signing subkey) — the executed classical root's shape, a v4
/// key: the PQC arm refuses it (spec 09 §7 routes v4 identities to the
/// fresh dual-mode mint).
const PRIMARY_FP: &str = "58CF65380FB5C5A8FA7239DD50849A8E5658E47A";

fn fixture_secret() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/subkeyed-release-shape.key.asc"
    ))
    .expect("fixture secret key")
}

const MSG: &[u8] = b"the canonical trailer bytes of a tebako package";

// ---------------------------------------------------------------------
// The capability probe (both build shapes).
// ---------------------------------------------------------------------

#[test]
fn capability_probe_matches_the_build_shape() {
    #[cfg(all(feature = "pqc", unix))]
    {
        assert!(pqc::supports_pqc(), "vendored librnp has ENABLE_PQC");
        assert_eq!(pqc::capability(), Capability::Enabled);
        assert!(pqc::ensure_pqc().is_ok());
    }
    #[cfg(not(all(feature = "pqc", unix)))]
    {
        assert!(!pqc::supports_pqc());
        assert_eq!(pqc::capability(), Capability::CompiledOut);
        let err = pqc::ensure_pqc().unwrap_err();
        assert!(matches!(err, tebako_signer::SignerError::PqcCompiledOut(_)));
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
        // The probe is the exception to the named-error rule: a v4
        // classical key provably carries no composite arm (RFC 9580
        // §10.1.1 + RFC 9980), so it answers None and classical signing
        // proceeds — the windows-gnu press path (rnpgp/rnp-rs#138).
        let probe = pqc::pqc_arm_fingerprint(&fixture_secret()).expect("classical probe");
        assert_eq!(probe, None);
    }
}

// ---------------------------------------------------------------------
// The intra-key realization (feature pqc only). The composite arm can
// only join a v6 identity: RFC 9580 §10.1.1/§10.1.3 pin every subkey to
// its primary's packet version and the RFC 9980 composite algorithms
// exist only at v6. A v4 primary — the executed classical root's shape
// — is therefore refused with the named PqcVersionMismatch error (its
// dual-mode path is the fresh mint plus the successor statement, spec
// 09 §7); a v6 identity takes the arm and keeps every prior arm live.
// ---------------------------------------------------------------------

#[cfg(all(feature = "pqc", unix))]
#[test]
fn add_pqc_arm_to_a_v4_key_is_refused() {
    let err = pqc::add_pqc_signing_subkey(&fixture_secret(), PRIMARY_FP).unwrap_err();
    assert!(
        matches!(err, tebako_signer::SignerError::PqcVersionMismatch(_)),
        "a v4 primary is refused with the named error, not a downgrade: {err:?}"
    );
}

#[cfg(all(feature = "pqc", unix))]
#[test]
fn add_pqc_arm_to_a_v6_key() {
    // A v6 classical identity: certify+sign Ed25519 primary, minted via
    // rnp-rs's KeyBuilder v6 form.
    let ctx = rnp::Context::new().expect("ctx");
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .userid("tebako-signer v6 arm test <v6@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Certify)
        .add_usage(rnp::KeyUsage::Sign)
        .v6()
        .build(&ctx)
        .expect("v6 primary mint");
    let primary_fp = primary.fingerprint().expect("fingerprint");
    assert_eq!(primary_fp.len(), 64, "a v6 fingerprint is the SHA-256 form");
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET)
        .expect("secret export");
    let pre_arm_public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC)
        .expect("public export");

    let arm = pqc::add_pqc_signing_subkey(&secret, &primary_fp).expect("composite arm attach");

    // A new subkey, distinct from the primary, in the v6 fingerprint form.
    assert_ne!(arm.subkey_fingerprint, primary_fp);
    assert_eq!(arm.subkey_fingerprint.len(), 64);

    // The classical arm (the signing primary) still signs and verifies
    // against the UPDATED key.
    let classical_sig =
        sign_detached(MSG, &arm.secret_key, &primary_fp).expect("classical arm signs");
    let outcome = verify_detached_full(&arm.public_key, MSG, &classical_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "classical arm verifies against the updated key: {outcome:?}"
    );

    // The PQC arm signs and verifies against the updated key.
    let pqc_sig =
        sign_detached(MSG, &arm.secret_key, &arm.subkey_fingerprint).expect("pqc arm signs");
    let outcome = verify_detached_full(&arm.public_key, MSG, &pqc_sig).expect("verify");
    assert!(
        matches!(outcome, VerifyOutcome::Trusted(_)),
        "pqc arm verifies against the updated key: {outcome:?}"
    );

    // Old-reader behavior: the classical arm verifies against the
    // PRE-arm public export too — a pre-hybrid consumer holding the old
    // key is untouched (spec 00 invariant 7).
    let outcome = verify_detached_full(&pre_arm_public, MSG, &classical_sig).expect("verify");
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

#[cfg(all(feature = "pqc", unix))]
#[test]

fn mint_dual_mode_key_two_arms_one_identity() {
    let dm = pqc::generate_dual_mode_key("tebako-signer dual-mode test <dual@tebako.invalid>")
        .expect("dual-mode mint");

    // Three distinct identifiers: primary, classical arm, PQC arm. The
    // mint is v6 by construction (the composite arm exists only at v6
    // and the key carries one version), so the fingerprints are the
    // 64-hex SHA-256 form.
    assert_ne!(dm.pqc_sub_fingerprint, dm.classical_sub_fingerprint);
    assert_ne!(dm.primary_fingerprint, dm.pqc_sub_fingerprint);
    assert_eq!(dm.primary_fingerprint.len(), 64);
    assert_eq!(dm.classical_sub_fingerprint.len(), 64);
    assert_eq!(dm.pqc_sub_fingerprint.len(), 64);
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
    let pqc_sig =
        sign_detached(MSG, &dm.secret_key, &dm.pqc_sub_fingerprint).expect("pqc arm signs");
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

    // Key-version evidence: the dual-mode anchor is v6 by construction
    // (the composite arm exists only at v6 and the key carries one
    // version) — recorded so the shape's reader-compatibility is on
    // record.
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
    assert_eq!(version, 6, "the dual-mode anchor mints at v6");
    eprintln!(
        "dual-mode mint: primary version {version} {}, classical arm {}, pqc arm {}",
        dm.primary_fingerprint, dm.classical_sub_fingerprint, dm.pqc_sub_fingerprint
    );
}

#[cfg(all(feature = "pqc", unix))]
#[test]
fn classical_arm_selection_is_explicit_on_a_dual_mode_key() {
    // The hybrid sign flow SELECTS the Ed25519 arm: a dual-mode key
    // carries two signing subkeys, and a primary handed to librnp signs
    // with itself when its secret is present — never the arm the
    // `.asc` is supposed to issue from.
    let dm = pqc::generate_dual_mode_key("tebako-signer arm-select test <dual@tebako.invalid>")
        .expect("dual-mode mint");
    assert_eq!(
        pqc::classical_arm_fingerprint(&dm.secret_key).unwrap(),
        Some(dm.classical_sub_fingerprint.clone())
    );
    let fp = pqc::classical_arm_fingerprint(&dm.secret_key)
        .unwrap()
        .expect("the dual-mode key selects");
    let sig = sign_detached(MSG, &dm.secret_key, &fp).expect("the selected arm signs");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
    assert!(
        issuer.eq_ignore_ascii_case(&dm.classical_sub_fingerprint),
        "the .asc issues from the classical arm, got {issuer}"
    );
    // A single-arm (classical-only) key answers None — the caller's
    // existing selection already names the one arm.
    assert_eq!(
        pqc::classical_arm_fingerprint(&fixture_secret()).unwrap(),
        None
    );
}

// ---------------------------------------------------------------------
// The CI signing instrument: subkey secrets, the primary left public.
// ---------------------------------------------------------------------

fn load(bytes: &[u8]) -> rnp::Context {
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        bytes,
        rnp::LoadSaveFlags::PUBLIC | rnp::LoadSaveFlags::SECRET,
    )
    .expect("load");
    ctx
}

#[test]
fn the_signing_instrument_leaves_the_primary_public() {
    // Any build shape: the instrument carries the arm's secret and a
    // public primary — it signs with the arm and CANNOT sign with the
    // primary, so a CI secret never holds the power to rotate the root.
    let instrument = pqc::export_signing_instrument(&fixture_secret()).expect("instrument");
    assert!(
        String::from_utf8_lossy(&instrument).contains("BEGIN PGP PRIVATE KEY BLOCK"),
        "the instrument is armored"
    );
    let ctx = load(&instrument);
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(PRIMARY_FP))
        .expect("find")
        .expect("the primary is present, public");
    assert!(
        rnp::sign_detached(&ctx, MSG, &primary).is_err(),
        "the primary cannot sign with the instrument"
    );
    let arm_fp = primary
        .subkeys()
        .expect("subkeys")
        .into_iter()
        .next()
        .expect("the arm")
        .fingerprint()
        .expect("arm fp");
    let arm = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(arm_fp.as_str()))
        .expect("find")
        .expect("the arm is present, secret");
    let sig = rnp::sign_detached(&ctx, MSG, &arm).expect("the arm signs");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
    assert!(issuer.eq_ignore_ascii_case(&arm_fp), "issuer {issuer}");

    // The sign flow's rule, on every build shape: a PRIMARY fingerprint
    // resolves to the one arm. (librnp itself answers No suitable key
    // for a public primary — it does not fall back.)
    assert_eq!(
        pqc::classical_arm_fingerprint(&instrument).unwrap(),
        Some(arm_fp.clone())
    );
    let sig = sign_detached(MSG, &instrument, PRIMARY_FP).expect("the primary fp names the arm");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
    assert!(issuer.eq_ignore_ascii_case(&arm_fp), "issuer {issuer}");
}

#[cfg(all(feature = "pqc", unix))]
#[test]
fn the_dual_mode_instrument_signs_both_arms_and_never_the_primary() {
    let dm = pqc::generate_dual_mode_key("tebako-signer instrument test <dual@tebako.invalid>")
        .expect("dual-mode mint");
    let instrument = pqc::export_signing_instrument(&dm.secret_key).expect("instrument");

    // both arms resolve through the selectors, exactly as on the full key
    assert_eq!(
        pqc::classical_arm_fingerprint(&instrument).unwrap(),
        Some(dm.classical_sub_fingerprint.clone())
    );
    assert_eq!(
        pqc::pqc_arm_fingerprint(&instrument).unwrap(),
        Some(dm.pqc_sub_fingerprint.clone())
    );
    for arm in [&dm.classical_sub_fingerprint, &dm.pqc_sub_fingerprint] {
        let sig = sign_detached(MSG, &instrument, arm).expect("the arm signs");
        let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
        assert!(issuer.eq_ignore_ascii_case(arm), "issuer {issuer}");
        assert!(
            matches!(
                verify_detached_full(&dm.public_key, MSG, &sig).expect("verify"),
                VerifyOutcome::Trusted(_)
            ),
            "the arm verifies against the anchor"
        );
    }
    // the primary's secret did not make the cut: nothing can sign with
    // it, and the primary fingerprint routes to the classical arm
    assert!(tebako_signer::sign_detached_as(MSG, &instrument, &dm.primary_fingerprint).is_err());
    let sig = sign_detached(MSG, &instrument, &dm.primary_fingerprint).expect("routes to the arm");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
    assert!(
        issuer.eq_ignore_ascii_case(&dm.classical_sub_fingerprint),
        "issuer {issuer}"
    );
    // ...and on the FULL key the primary's own secret never signs an
    // artifact either: the arm is selected before librnp is asked.
    let sig = sign_detached(MSG, &dm.secret_key, &dm.primary_fingerprint).expect("the full key");
    let issuer = tebako_signer::signature_issuer_fingerprint(&sig).expect("issuer");
    assert!(
        issuer.eq_ignore_ascii_case(&dm.classical_sub_fingerprint),
        "issuer {issuer}"
    );
    // garbage never produces an instrument
    assert!(pqc::export_signing_instrument(b"not a key").is_err());
}

// ---------------------------------------------------------------------
// The declared-arms adjudication rule (spec 09 §5b) — table-driven.
// ---------------------------------------------------------------------

fn declared(classical: bool, pqc: bool) -> DeclaredArms {
    DeclaredArms { classical, pqc }
}

#[test]
fn adjudicate_unsigned_artifact_when_neither_arm_declared() {
    let out = adjudicate(&declared(false, false), &(None, None), Capability::Enabled);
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
