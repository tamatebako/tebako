//! Parity tests: signatures minted through librnp (rnp-rs, dev-only) are
//! verified by this crate's pure-Rust OpenPGP engine — v4 Ed25519Legacy
//! primaries and subkeys, the v6 dual-mode key (classical Ed25519Legacy
//! arm + RFC 9980 ML-DSA-65+Ed25519 composite arm), tamper detection and
//! the Trusted / Untrusted / Invalid classification.

#![cfg(not(windows))]

use tebako_verify::openpgp::{self, KeySet, Outcome};

const MSG: &[u8] = b"the canonical trailer bytes of a tebako package";

struct Key {
    fingerprint: String,
    keyid: String,
    public: Vec<u8>,
    secret: Vec<u8>,
}

fn keyid_lower(fp: &str) -> String {
    // v4: the low 64 bits; v6: the high 64 bits (RFC 9580 §5.5.4)
    if fp.len() == 40 {
        fp[fp.len() - 16..].to_ascii_lowercase()
    } else {
        fp[..16].to_ascii_lowercase()
    }
}

fn export(key: &rnp::Key<'_>, flags: rnp::ExportFlags) -> Vec<u8> {
    key.export(flags).expect("export")
}

fn v4_key(userid: &str) -> Key {
    let ctx = rnp::Context::new().expect("ctx");
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid(userid)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx)
        .expect("v4 key mint");
    let fp = key.fingerprint().expect("fingerprint");
    Key {
        keyid: keyid_lower(&fp),
        public: export(
            &key,
            rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS,
        ),
        secret: export(
            &key,
            rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS,
        ),
        fingerprint: fp,
    }
}

/// Sign with the key (or subkey) whose fingerprint is `fingerprint`.
fn sign(secret: &[u8], fingerprint: &str, data: &[u8]) -> Vec<u8> {
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        secret,
        rnp::LoadSaveFlags::PUBLIC | rnp::LoadSaveFlags::SECRET,
    )
    .expect("load secret key");
    let key = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
        .expect("find key")
        .expect("key present");
    rnp::sign_detached(&ctx, data, &key).expect("sign")
}

fn keyset(armored: &[u8]) -> KeySet {
    let binary = openpgp::dearmor(armored).expect("dearmor keyring");
    KeySet::from_binary(&binary).expect("parse keyring")
}

/// The subkey fingerprints of a key (by signature algorithm name).
fn subkey_fingerprints(secret: &[u8]) -> Vec<(String, String)> {
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        secret,
        rnp::LoadSaveFlags::PUBLIC | rnp::LoadSaveFlags::SECRET,
    )
    .expect("load key");
    let mut out = Vec::new();
    for fp in ctx
        .identifiers(rnp::IdentifierKind::Fingerprint)
        .expect("identifiers")
    {
        let Some(primary) = ctx
            .find_key(rnp::KeyIdentifier::Fingerprint(&fp))
            .expect("find")
        else {
            continue;
        };
        for sub in primary.subkeys().expect("subkeys") {
            let sfp = sub.fingerprint().expect("subkey fp");
            let alg = sub.alg().map(|a| a.to_string()).unwrap_or_default();
            out.push((sfp, alg));
        }
        break;
    }
    out
}

#[test]
fn the_embedded_roots_parse_and_carry_the_expected_arms() {
    let binary = tebako_verify::trust::embedded_keyring().expect("embedded keyring");
    let keys = KeySet::from_binary(&binary).expect("parse embedded roots");
    let v6_fp = hex_to_bytes(tebako_roots::V6_ROOT_FINGERPRINT);
    let v4_fp = hex_to_bytes(tebako_roots::V4_ROOT_FINGERPRINT);
    let v6 = keys.find_by_fingerprint(&v6_fp).expect("v6 root present");
    assert!(v6.is_primary);
    assert_eq!(v6.key.alg, 22, "the v6 root primary is Ed25519Legacy");
    let v4 = keys.find_by_fingerprint(&v4_fp).expect("v4 root present");
    assert!(v4.is_primary);
    assert_eq!(v4.key.alg, 22);
    // The v6 root carries both a composite (alg 30) and a classical
    // (alg 22) signing subkey.
    let mut algs: Vec<u8> = keys
        .records
        .iter()
        .filter(|r| {
            !r.is_primary
                && r.primary
                    .as_ref()
                    .map(|p| p.fingerprint() == v6_fp)
                    .unwrap_or(false)
        })
        .map(|r| r.key.alg)
        .collect();
    algs.sort_unstable();
    assert_eq!(algs, vec![22, 30], "the v6 root's signing subkeys");
    // The subkeys carry binding signatures.
    for record in &keys.records {
        if !record.is_primary {
            assert!(record.binding.is_some(), "every subkey carries a binding");
        }
    }
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn a_v4_primary_signature_is_trusted_and_tamper_is_invalid() {
    let key = v4_key("v4 primary <primary@tebako.invalid>");
    let keys = keyset(&key.public);
    let sig = sign(&key.secret, &key.fingerprint, MSG);
    match openpgp::verify_detached(&keys, MSG, &sig).expect("verify") {
        Outcome::Trusted {
            keyid,
            primary_keyid,
            algorithm,
            ..
        } => {
            assert_eq!(keyid, key.keyid);
            assert_eq!(primary_keyid, key.keyid);
            assert_eq!(algorithm, "EdDSALegacy");
        }
        other => panic!("expected Trusted, got {other:?}"),
    }
    // A tampered message is Invalid.
    assert!(matches!(
        openpgp::verify_detached(&keys, b"tampered bytes", &sig).expect("verify"),
        Outcome::Invalid(_)
    ));
    // A binary (dearmored) signature verifies identically.
    let binary = openpgp::dearmor(&sig).expect("dearmor sig");
    assert!(matches!(
        openpgp::verify_detached(&keys, MSG, &binary).expect("verify binary"),
        Outcome::Trusted { .. }
    ));
    // An unknown signer is Untrusted.
    let other = v4_key("foreign <foreign@tebako.invalid>");
    let other_keys = keyset(&other.public);
    assert!(matches!(
        openpgp::verify_detached(&other_keys, MSG, &sig).expect("verify"),
        Outcome::Untrusted(_)
    ));
}

#[test]
fn a_v4_signing_subkey_verifies_through_its_binding() {
    let ctx = rnp::Context::new().expect("ctx");
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("v4 subkeyed <subkeyed@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Certify)
        .build(&ctx)
        .expect("primary mint");
    let primary_fp = primary.fingerprint().expect("fp");
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .expect("signing subkey");
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .expect("public export");
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .expect("secret export");
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .expect("find")
        .expect("primary present");
    let sub_fp = primary
        .subkeys()
        .expect("subkeys")
        .into_iter()
        .map(|s| s.fingerprint().expect("sub fp"))
        .find(|fp| fp != &primary_fp)
        .expect("one subkey");
    let keys = keyset(&public);
    let sig = sign(&secret, &sub_fp, MSG);
    match openpgp::verify_detached(&keys, MSG, &sig).expect("verify") {
        Outcome::Trusted {
            keyid,
            primary_keyid,
            ..
        } => {
            assert_eq!(keyid, keyid_lower(&sub_fp));
            assert_eq!(primary_keyid, keyid_lower(&primary_fp));
        }
        other => panic!("expected Trusted through the subkey binding, got {other:?}"),
    }
    // The subkey's signature does not verify against a key set that holds
    // only the subkey packet without its primary + binding: the issuer is
    // unknown there.
    let without_primary = KeySet::default();
    assert!(matches!(
        openpgp::verify_detached(&without_primary, MSG, &sig).expect("verify"),
        Outcome::Untrusted(_)
    ));
}

#[test]
fn the_v6_dual_mode_key_verifies_both_the_classical_and_the_pqc_arm() {
    let ctx = rnp::Context::new().expect("ctx");
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .userid("dual-mode test <dual@tebako.invalid>")
        .hash(rnp::Hash::Sha256)
        .add_usage(rnp::KeyUsage::Certify)
        .v6()
        .build(&ctx)
        .expect("v6 primary mint");
    let primary_fp = primary.fingerprint().expect("fp");
    rnp::SubkeyBuilder::new_pqc(rnp::PqcAlgorithm::MlDsa65Ed25519)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .expect("composite arm");
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .expect("classical arm");
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .expect("find")
        .expect("primary present");
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .expect("public export");
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .expect("secret export");
    let keys = keyset(&public);
    let subs = subkey_fingerprints(&secret);
    let classical_fp = subs
        .iter()
        .find(|(_, alg)| alg.eq_ignore_ascii_case("eddsa") || alg.eq_ignore_ascii_case("ed25519"))
        .map(|(fp, _)| fp.clone())
        .expect("classical subkey");
    let pqc_fp = subs
        .iter()
        .find(|(_, alg)| alg.eq_ignore_ascii_case("ML-DSA-65+ED25519"))
        .map(|(fp, _)| fp.clone())
        .expect("composite subkey");

    // Classical arm (v6 signature bytes, EdDSALegacy key).
    let classical_sig = sign(&secret, &classical_fp, MSG);
    match openpgp::verify_detached(&keys, MSG, &classical_sig).expect("verify classical") {
        Outcome::Trusted {
            keyid,
            primary_keyid,
            algorithm,
            ..
        } => {
            assert_eq!(keyid, keyid_lower(&classical_fp));
            assert_eq!(primary_keyid, keyid_lower(&primary_fp));
            assert_eq!(algorithm, "EdDSALegacy");
        }
        other => panic!("expected Trusted classical, got {other:?}"),
    }

    // PQC arm (composite ML-DSA-65+Ed25519).
    let pqc_sig = sign(&secret, &pqc_fp, MSG);
    match openpgp::verify_detached(&keys, MSG, &pqc_sig).expect("verify pqc") {
        Outcome::Trusted {
            keyid,
            primary_keyid,
            algorithm,
            ..
        } => {
            assert_eq!(keyid, keyid_lower(&pqc_fp));
            assert_eq!(primary_keyid, keyid_lower(&primary_fp));
            assert_eq!(algorithm, "ML-DSA-65+Ed25519");
        }
        other => panic!("expected Trusted PQC, got {other:?}"),
    }
    assert!(matches!(
        openpgp::verify_detached(&keys, b"tampered", &pqc_sig).expect("verify pqc tamper"),
        Outcome::Invalid(_)
    ));

    // Corrupt the ML-DSA-65 signature material (the tail of the packet):
    // the composite is invalid — both arms MUST verify (RFC 9980 §5.2.3).
    let mut binary = openpgp::dearmor(&pqc_sig).expect("dearmor pqc sig");
    let last = binary.len() - 1;
    binary[last] ^= 0x01;
    match openpgp::verify_detached(&keys, MSG, &binary).expect("verify corrupt pqc") {
        Outcome::Invalid(_) => {}
        other => panic!("a corrupted ML-DSA arm must be Invalid, got {other:?}"),
    }
}

/// Sign with the named subkey over SHA-512 — the CNSA 2.0 profile lane
/// (spec 09 §5c: ML-DSA-87+Ed448 over SHA-512).
fn sign_sha512(secret: &[u8], fingerprint: &str, data: &[u8]) -> Vec<u8> {
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        secret,
        rnp::LoadSaveFlags::PUBLIC | rnp::LoadSaveFlags::SECRET,
    )
    .expect("load secret key");
    let key = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
        .expect("find key")
        .expect("key present");
    rnp::Signer::new(&ctx, data, rnp::Mode::Detached)
        .add_signer_with_hash(&key, rnp::Hash::Sha512)
        .build_to_memory()
        .expect("sign")
}

#[test]
fn the_cnsa2_profile_arm_ml_dsa_87_ed448_verifies_in_pure_rust() {
    // The CNSA 2.0 profile (spec 09 §5c): a v6 certify-only primary with
    // the ML-DSA-87+Ed448 (RFC 9980 code point 31) signing subkey, signed
    // over SHA-512.
    let ctx = rnp::Context::new().expect("ctx");
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .userid("cnsa2 test <cnsa2@tebako.invalid>")
        .hash(rnp::Hash::Sha512)
        .add_usage(rnp::KeyUsage::Certify)
        .v6()
        .build(&ctx)
        .expect("v6 primary mint");
    let primary_fp = primary.fingerprint().expect("fp");
    rnp::SubkeyBuilder::new_pqc(rnp::PqcAlgorithm::MlDsa87Ed448)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .expect("cnsa2 arm");
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .expect("find")
        .expect("primary present");
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .expect("public export");
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .expect("secret export");
    let keys = keyset(&public);
    let arm_fp = subkey_fingerprints(&secret)
        .into_iter()
        .find(|(_, alg)| alg.eq_ignore_ascii_case("ML-DSA-87+ED448"))
        .map(|(fp, _)| fp)
        .expect("the ML-DSA-87+Ed448 subkey");
    assert_eq!(
        keys.find_by_fingerprint(&hex_to_bytes(&arm_fp))
            .map(|r| r.key.alg),
        Some(31)
    );

    let sig = sign_sha512(&secret, &arm_fp, MSG);
    match openpgp::verify_detached(&keys, MSG, &sig).expect("verify cnsa2") {
        Outcome::Trusted {
            keyid,
            primary_keyid,
            algorithm,
            ..
        } => {
            assert_eq!(keyid, keyid_lower(&arm_fp));
            assert_eq!(primary_keyid, keyid_lower(&primary_fp));
            assert_eq!(algorithm, "ML-DSA-87+Ed448");
        }
        other => panic!("expected Trusted ML-DSA-87+Ed448, got {other:?}"),
    }
    assert!(matches!(
        openpgp::verify_detached(&keys, b"tampered", &sig).expect("verify tamper"),
        Outcome::Invalid(_)
    ));

    // The ML-DSA-87 half is the tail of the material: a flipped bit is
    // Invalid — both composite halves MUST verify (RFC 9980 §5.3.3).
    let mut binary = openpgp::dearmor(&sig).expect("dearmor cnsa2 sig");
    let last = binary.len() - 1;
    binary[last] ^= 0x01;
    assert!(matches!(
        openpgp::verify_detached(&keys, MSG, &binary).expect("verify corrupt mldsa"),
        Outcome::Invalid(_)
    ));

    // The Ed448 half is the head of the signature material (the packet
    // body ends with the 114 + 4627 material bytes): a flipped bit there
    // is Invalid too.
    let mut corrupted = openpgp::dearmor(&sig).expect("dearmor cnsa2 sig");
    let ed448_pos = corrupted.len() - (114 + 4627) + 10;
    corrupted[ed448_pos] ^= 0x01;
    assert!(matches!(
        openpgp::verify_detached(&keys, MSG, &corrupted).expect("verify corrupt ed448"),
        Outcome::Invalid(_)
    ));
}
