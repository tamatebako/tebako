//! The CNSA 2.0 / federal PQC signing profile (spec 09 §5c).
//!
//! The CNSA 2.0 suite (CNSSP 15 / NSA CNSA 2.0 FAQ) requires ML-DSA-87
//! (FIPS 204, level 5) for signatures and SHA-384/512 for digests from
//! January 2027. The OpenPGP wire form of ML-DSA-87 is the RFC 9980
//! composite **ML-DSA-87+Ed448** (code point 31, librnp's algorithm name
//! `ML-DSA-87+ED448`): OpenPGP carries no standalone ML-DSA algorithm.
//! The profile therefore:
//!
//! - signs the profile arm with the ML-DSA-87+Ed448 subkey over SHA-512
//!   ([`sign_detached_cnsa2`]);
//! - names its arm's sidecar `.ml-dsa87.asc` (the suffix grammar lives in
//!   `tpkg::pqc_profile`, the one owner);
//! - mints a CNSA 2.0 key ([`generate_cnsa2_key`]): a v6 ML-DSA-87+Ed448
//!   primary (Certify + Sign) with NO classical key material (PQC-only by
//!   construction), and grows the arm on an existing v6 identity
//!   ([`add_cnsa2_signing_subkey`]) — the rotation path from the shipped
//!   dual-arm keys;
//! - gates its operations on the PQC capability exactly like the hybrid
//!   arm: compiled out → [`SignerError::PqcCompiledOut`], librnp without
//!   `ENABLE_PQC` → [`SignerError::PqcUnsupported`], never a silent
//!   downgrade.

use crate::error::SignerError;

pub use tpkg::pqc_profile::{
    ArmKind, PqcProfile, CNSA2_ARM_SUFFIX, CNSA2_PROFILE, CNSA2_SIGN_ALGORITHM, HYBRID_PROFILE,
    REQUIRE_PQC_ONLY_ENV,
};

/// The RFC 9980 composite encryption algorithm paired with the CNSA 2.0
/// signature profile (ML-KEM-1024, code point 36) — declared so the
/// grammar has one owner (the spec 10 arc's runbook material).
pub const CNSA2_ENC_ALGORITHM: &str = "ML-KEM-1024+X448";

/// The digest the CNSA 2.0 profile signs over (CNSA 2.0: SHA-384/512).
/// SHA-512 is the level-5 choice (ML-DSA-87 is a level-5 algorithm).
pub const CNSA2_HASH_NAME: &str = "SHA-512";

/// Parse a `--pqc-profile` value into a [`PqcProfile`]. Unparseable is a
/// named [`SignerError::PqcProfile`], never a guess.
pub fn parse_profile(name: &str) -> Result<PqcProfile, SignerError> {
    PqcProfile::parse(name).map_err(SignerError::PqcProfile)
}

/// The PQC-only policy from the environment lookup: `TEBAKO_REQUIRE_PQC_ONLY=1`.
/// An unparseable value is a named [`SignerError::PqcOnly`].
pub fn require_pqc_only_from_env(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<bool, SignerError> {
    tpkg::pqc_profile::require_pqc_only_from_env(env).map_err(SignerError::PqcOnly)
}

/// The CNSA 2.0 profile arm of a key: the fingerprint of its
/// ML-DSA-87+Ed448 key material — the key's own primary when the primary
/// IS the ML-DSA-87+Ed448 key (the [`generate_cnsa2_key`] mint), else
/// its ML-DSA-87+Ed448 signing subkey (the [`add_cnsa2_signing_subkey`]
/// rotation path). `Ok(None)` when the key carries neither. A build
/// without the PQC capability answers the named error (the arm cannot be
/// read, and the cnsa2 lane never silently downgrades).
#[cfg(feature = "pqc")]
pub fn cnsa2_arm_fingerprint(secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

    crate::pqc::ensure_pqc()?;
    let ctx = Context::new().map_err(|e| SignerError::KeyStore(e.to_string()))?;
    ctx.load_keys(
        KeyringFormat::Gpg,
        secret_key,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| SignerError::KeyStore(format!("cannot load the key: {e}")))?;
    let mut fingerprints = ctx
        .identifiers(rnp::IdentifierKind::Fingerprint)
        .map_err(|e| SignerError::KeyStore(e.to_string()))?;
    let Some(primary_fp) = fingerprints.next() else {
        return Err(SignerError::KeyStore("the key contains no primary".into()));
    };
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
        .ok_or_else(|| SignerError::KeyStore("the primary key was not found".into()))?;
    if primary
        .alg()
        .map(|a| a == CNSA2_SIGN_ALGORITHM)
        .unwrap_or(false)
    {
        return Ok(Some(primary_fp));
    }
    let arm = primary
        .subkeys()
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
        .into_iter()
        .find(|sub| {
            sub.alg()
                .map(|a| a == CNSA2_SIGN_ALGORITHM)
                .unwrap_or(false)
        });
    match arm {
        Some(sub) => Ok(Some(
            sub.fingerprint()
                .map_err(|e| SignerError::KeyStore(e.to_string()))?,
        )),
        None => Ok(None),
    }
}

/// Compiled-out form: the named error, never a skip.
#[cfg(not(feature = "pqc"))]
pub fn cnsa2_arm_fingerprint(_secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    Err(SignerError::PqcCompiledOut(
        crate::pqc::compiled_out_reason(),
    ))
}

/// One armored detached signature under the CNSA 2.0 profile: the named
/// arm's ML-DSA-87+Ed448 subkey over SHA-512 (spec 09 §5c).
pub fn sign_detached_cnsa2(
    data: &[u8],
    secret_key: &[u8],
    arm_fingerprint: &str,
    passphrase: Option<&crate::KeyPassphrase>,
) -> Result<Vec<u8>, SignerError> {
    #[cfg(feature = "pqc")]
    {
        crate::pqc::ensure_pqc()?;
        crate::sign_detached_with_hash(
            data,
            secret_key,
            arm_fingerprint,
            rnp::Hash::Sha512,
            passphrase,
        )
    }
    #[cfg(not(feature = "pqc"))]
    {
        let _ = (data, secret_key, arm_fingerprint, passphrase);
        Err(SignerError::PqcCompiledOut(
            crate::pqc::compiled_out_reason(),
        ))
    }
}

/// The result of minting a CNSA 2.0 key.
#[derive(Debug, Clone)]
pub struct Cnsa2KeyResult {
    /// Armored secret key export.
    pub secret_key: Vec<u8>,
    /// Armored public key export.
    pub public_key: Vec<u8>,
    /// The primary's full OpenPGP fingerprint (uppercase hex) — the
    /// pinned identity (spec 09 §9's primary-vs-subkey rule).
    pub primary_fingerprint: String,
    /// The CNSA 2.0 profile arm's fingerprint — for the minted key the
    /// arm IS the primary (the key's only key material is
    /// ML-DSA-87+Ed448).
    pub cnsa2_arm_fingerprint: String,
    /// The arm's keyid (low 64 bits) as raw bytes.
    pub cnsa2_arm_keyid: [u8; 8],
}

/// Mint a fresh CNSA 2.0 key: a v6 ML-DSA-87+Ed448 (RFC 9980, code point
/// 31) primary with Certify + Sign usage and NO classical key material —
/// every signature the key makes is a level-5 PQC signature (the profile
/// is PQC-only by construction). `userid` is the key's user ID.
#[cfg(feature = "pqc")]
pub fn generate_cnsa2_key(userid: &str) -> Result<Cnsa2KeyResult, SignerError> {
    use rnp::{Context, Hash, KeyBuilder, KeyUsage, PqcAlgorithm};

    crate::pqc::ensure_pqc()?;
    let ctx = Context::new().map_err(|e| SignerError::Keygen(e.to_string()))?;
    let primary = KeyBuilder::new_pqc(PqcAlgorithm::MlDsa87Ed448)
        .userid(userid)
        .hash(Hash::Sha512)
        .add_usage(KeyUsage::Certify)
        .add_usage(KeyUsage::Sign)
        .v6()
        .build(&ctx)
        .map_err(|e| SignerError::Keygen(format!("cnsa2 key mint failed: {e}")))?;
    let fingerprint = primary
        .fingerprint()
        .map_err(|e| SignerError::Keygen(e.to_string()))?;
    let keyid = crate::keys::keyid_bytes_from_fingerprint(&fingerprint)?;

    let public_key = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("public export failed: {e}")))?;
    let secret_key = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("secret export failed: {e}")))?;

    Ok(Cnsa2KeyResult {
        secret_key,
        public_key,
        primary_fingerprint: fingerprint.clone(),
        cnsa2_arm_fingerprint: fingerprint,
        cnsa2_arm_keyid: keyid,
    })
}

/// Compiled-out form of the mint: the named error, never a skip.
#[cfg(not(feature = "pqc"))]
pub fn generate_cnsa2_key(_userid: &str) -> Result<Cnsa2KeyResult, SignerError> {
    Err(SignerError::PqcCompiledOut(
        crate::pqc::compiled_out_reason(),
    ))
}

/// Attach the ML-DSA-87+Ed448 signing subkey to an existing v6 primary —
/// the rotation path from a dual-arm anchor (spec 09 §7/§5c): pins and
/// the embedded fingerprint carry over unchanged (the primary-vs-subkey
/// rule). The primary must be v6 ([`SignerError::PqcVersionMismatch`]).
#[cfg(feature = "pqc")]
pub fn add_cnsa2_signing_subkey(
    secret_key: &[u8],
    fingerprint: &str,
) -> Result<crate::pqc::PqcArmResult, SignerError> {
    crate::pqc::ensure_pqc()?;
    let ctx = rnp::Context::new().map_err(|e| SignerError::Keygen(e.to_string()))?;
    crate::pqc::attach_composite_subkey(
        &ctx,
        secret_key,
        fingerprint,
        rnp::PqcAlgorithm::MlDsa87Ed448,
        CNSA2_SIGN_ALGORITHM,
    )
}

/// Compiled-out form: the named error, never a skip.
#[cfg(not(feature = "pqc"))]
pub fn add_cnsa2_signing_subkey(
    _secret_key: &[u8],
    _fingerprint: &str,
) -> Result<crate::pqc::PqcArmResult, SignerError> {
    Err(SignerError::PqcCompiledOut(
        crate::pqc::compiled_out_reason(),
    ))
}
