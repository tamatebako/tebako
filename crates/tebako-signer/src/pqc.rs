//! PQC capability and the dual-mode anchor machinery (spec 09 §2's
//! dual-mode anchor, §5b's hybrid wire form).
//!
//! The dual-mode anchor is minted here: one primary identity carrying a
//! classical signing arm (the Ed25519 signing subkey) and the PQC arm
//! (the composite ML-DSA-65+Ed25519 signing subkey of RFC 9980). The
//! successor statement from the executed classical root forwards trust
//! to it (spec 09 §2's rotation). This module is the machinery: the
//! capability probe, the dual-mode mint, and the declared-arms
//! adjudication rule for hybrid verification.
//!
//! Feature discipline (spec 14's optional-capability rule): built with
//! the crate's `pqc` feature compiled OUT, every OPERATION returns the named
//! [`SignerError::PqcCompiledOut`] instead of skipping silently. The one
//! exception is the probe ([`pqc_arm_fingerprint`]): the classical
//! librnp ships in every build and a v4 key provably carries no
//! composite arm (RFC 9580 §10.1.1 + RFC 9980 — the composite exists
//! only at v6, and the classical build cannot parse v6), so a key that
//! loads classically answers `Ok(None)` and classical signing proceeds;
//! a dual-mode (v6) key fails the load with the named error. Built with
//! the feature ON but with a librnp lacking `ENABLE_PQC`, operations
//! return [`SignerError::PqcUnsupported`] — a runtime probe, never a
//! silent downgrade.

use crate::error::SignerError;

/// The RFC 9980 composite signing algorithm of the PQC arm.
pub const PQC_SIGN_ALGORITHM: &str = "ML-DSA-65+ED25519";
/// The RFC 9980 composite encryption algorithm (the spec-10 arc's
/// runbook material; declared here so the grammar has one owner).
pub const PQC_ENC_ALGORITHM: &str = "ML-KEM-768+X25519";

/// The consumer's PQC capability state — the three-way distinction the
/// hybrid adjudication rule needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The `pqc` feature is compiled in and the linked librnp was built
    /// with `ENABLE_PQC=ON`. PQC operations run.
    Enabled,
    /// The `pqc` feature is compiled in but the linked librnp lacks
    /// `ENABLE_PQC` (a system-librnp build). PQC operations are the
    /// named `PqcUnsupported` error.
    Unsupported,
    /// The `pqc` feature is compiled out of this build. PQC operations
    /// are the named `PqcCompiledOut` error.
    CompiledOut,
}

/// The reason text for the compiled-out named errors — each windows
/// build names its platform cause; everywhere else the feature was
/// simply not selected.
pub fn compiled_out_reason() -> String {
    "tebako-signer was built without the pqc feature".into()
}

/// The runtime probe. With the feature compiled in this answers the
/// linked librnp's capability; compiled out it always answers false.
pub fn supports_pqc() -> bool {
    #[cfg(feature = "pqc")]
    {
        rnp::librnp_supports_pqc()
    }
    #[cfg(not(feature = "pqc"))]
    {
        false
    }
}

/// The capability state of this build + link.
pub fn capability() -> Capability {
    #[cfg(feature = "pqc")]
    {
        if supports_pqc() {
            Capability::Enabled
        } else {
            Capability::Unsupported
        }
    }
    #[cfg(not(feature = "pqc"))]
    {
        Capability::CompiledOut
    }
}

/// Gate a PQC operation on the capability, with the named errors.
pub fn ensure_pqc() -> Result<(), SignerError> {
    match capability() {
        Capability::Enabled => Ok(()),
        Capability::Unsupported => Err(SignerError::PqcUnsupported(
            "the linked librnp was built without ENABLE_PQC".into(),
        )),
        Capability::CompiledOut => Err(SignerError::PqcCompiledOut(compiled_out_reason())),
    }
}

/// The result of adding the PQC signing arm to an existing key.
#[derive(Debug, Clone)]
pub struct PqcArmResult {
    /// Armored secret key export carrying the new subkey (the full key,
    /// primary + all subkeys).
    pub secret_key: Vec<u8>,
    /// Armored public key export carrying the new subkey.
    pub public_key: Vec<u8>,
    /// The new subkey's full OpenPGP fingerprint (uppercase hex).
    pub subkey_fingerprint: String,
    /// The new subkey's keyid (low 64 bits) as raw bytes.
    pub subkey_keyid: [u8; 8],
}

/// Attach the composite ML-DSA-65+Ed25519 signing subkey (RFC 9980) to
/// an existing primary via rnp-rs's [`rnp::SubkeyBuilder`] PQC form —
/// the typed op_generate route the pinned crate's own PQC suite
/// exercises. `secret_key` is the armored (or binary) secret export;
/// `fingerprint` selects the primary. The result carries the full key
/// re-exported in both halves.
///
/// The primary MUST be a v6 key: a new subkey takes its primary's
/// packet version (RFC 9580 §10.1.1/§10.1.3), and the composite
/// algorithms exist only at v6 — on a v4 primary the attach would mint
/// an unloadable key, so it is refused up front with
/// [`SignerError::PqcVersionMismatch`] (the remedy is the fresh
/// dual-mode mint, spec 09 §7).
#[cfg(feature = "pqc")]
pub(crate) fn attach_composite_subkey(
    ctx: &rnp::Context,
    secret_key: &[u8],
    fingerprint: &str,
    alg: rnp::PqcAlgorithm,
    alg_name: &str,
) -> Result<PqcArmResult, SignerError> {
    use rnp::{ExportFlags, KeyringFormat, LoadSaveFlags};

    ctx.load_keys(
        KeyringFormat::Gpg,
        secret_key,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| SignerError::Keygen(format!("cannot load the secret key: {e}")))?;

    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
        .map_err(|e| SignerError::Keygen(e.to_string()))?
        .ok_or_else(|| SignerError::Keygen("the primary key was not found".into()))?;
    let version = primary
        .version()
        .map_err(|e| SignerError::Keygen(e.to_string()))?;
    if version != 6 {
        return Err(SignerError::PqcVersionMismatch(format!(
            "the primary {fingerprint} is a v{version} key — the composite arm \
             exists only at v6 and a subkey takes its primary's version; mint a \
             fresh dual-mode anchor and rotate trust via the successor statement \
             (spec 09 §7)"
        )));
    }

    rnp::SubkeyBuilder::new_pqc(alg)
        .add_usage(rnp::KeyUsage::Sign)
        .build(ctx, &primary)
        .map_err(|e| SignerError::Keygen(format!("composite arm attach failed: {e}")))?;

    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
        .map_err(|e| SignerError::Keygen(e.to_string()))?
        .ok_or_else(|| SignerError::Keygen("the primary key was not found after attach".into()))?;
    let pqc_sub = primary
        .subkeys()
        .map_err(|e| SignerError::Keygen(e.to_string()))?
        .into_iter()
        .find(|s| s.alg().map(|a| a == alg_name).unwrap_or(false))
        .ok_or_else(|| {
            SignerError::Keygen("the composite subkey is missing after attach".into())
        })?;
    let subkey_fingerprint = pqc_sub
        .fingerprint()
        .map_err(|e| SignerError::Keygen(e.to_string()))?;
    let subkey_keyid = crate::keys::keyid_bytes_from_fingerprint(&subkey_fingerprint)?;

    let public_key = primary
        .export(ExportFlags::ARMORED | ExportFlags::PUBLIC | ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("public re-export failed: {e}")))?;
    let secret_key = primary
        .export(ExportFlags::ARMORED | ExportFlags::SECRET | ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("secret re-export failed: {e}")))?;

    Ok(PqcArmResult {
        secret_key,
        public_key,
        subkey_fingerprint,
        subkey_keyid,
    })
}

/// Add the composite ML-DSA-65+Ed25519 signing subkey (RFC 9980) to an
/// existing primary key — the dual-mode realization of spec 09 §7 for
/// an existing v6 identity: the key gains the PQC arm, so pins and the
/// embedded fingerprint carry over unchanged (§9's primary-vs-subkey
/// rule covers both arms). The primary must be v6 (a v4 key is refused
/// with [`SignerError::PqcVersionMismatch`] — the executed classical
/// root's shape; its dual-mode path is the fresh mint plus the
/// successor statement). `secret_key` is the armored (or binary) secret
/// export of the key; `fingerprint` selects the primary within it.
#[cfg(feature = "pqc")]
pub fn add_pqc_signing_subkey(
    secret_key: &[u8],
    fingerprint: &str,
) -> Result<PqcArmResult, SignerError> {
    ensure_pqc()?;
    let ctx = rnp::Context::new().map_err(|e| SignerError::Keygen(e.to_string()))?;
    attach_composite_subkey(
        &ctx,
        secret_key,
        fingerprint,
        rnp::PqcAlgorithm::MlDsa65Ed25519,
        PQC_SIGN_ALGORITHM,
    )
}

/// Compiled-out form: the named error, never a skip.
#[cfg(not(feature = "pqc"))]
pub fn add_pqc_signing_subkey(
    _secret_key: &[u8],
    _fingerprint: &str,
) -> Result<PqcArmResult, SignerError> {
    Err(SignerError::PqcCompiledOut(compiled_out_reason()))
}

/// The result of minting a fresh dual-mode key (spec 09 §7's dual-mode
/// realization for a new anchor mint).
#[derive(Debug, Clone)]
pub struct DualModeKeyResult {
    /// Armored secret key export (primary + both signing subkeys).
    pub secret_key: Vec<u8>,
    /// Armored public key export (primary + both signing subkeys).
    pub public_key: Vec<u8>,
    /// The primary's full OpenPGP fingerprint (uppercase hex) — the
    /// pinned identity for both arms (spec 09 §9's primary-vs-subkey
    /// rule).
    pub primary_fingerprint: String,
    /// The classical arm's fingerprint (the Ed25519 signing subkey).
    pub classical_sub_fingerprint: String,
    /// The PQC arm's fingerprint (the composite ML-DSA-65+Ed25519
    /// signing subkey).
    pub pqc_sub_fingerprint: String,
    /// The PQC arm's keyid (low 64 bits) as raw bytes.
    pub pqc_sub_keyid: [u8; 8],
}

/// Mint a fresh dual-mode key: a certify-only Ed25519 primary carrying
/// a classical signing arm (Ed25519 subkey) and the PQC arm (the
/// composite ML-DSA-65+Ed25519 signing subkey of RFC 9980). `userid` is
/// the key's user ID. Every packet is v6 — the only version the
/// composite arm can live at, and RFC 9580 §10.1.1/§10.1.3 pin the
/// whole key to one version: the primary is minted at v6 explicitly
/// (rnp-rs's [`rnp::KeyBuilder::v6`]), and each subkey takes its
/// primary's version at attach. The composite arm goes on first, the
/// classical arm second; both use the typed builder route the pinned
/// rnp-rs's own PQC suite exercises.
#[cfg(feature = "pqc")]
pub fn generate_dual_mode_key(userid: &str) -> Result<DualModeKeyResult, SignerError> {
    use rnp::{Algorithm, Context, Hash, KeyBuilder, KeyUsage, PqcAlgorithm, SubkeyBuilder};

    ensure_pqc()?;
    let ctx = Context::new().map_err(|e| SignerError::Keygen(e.to_string()))?;

    let primary = KeyBuilder::new(Algorithm::Eddsa)
        .userid(userid)
        .hash(Hash::Sha256)
        .add_usage(KeyUsage::Certify)
        .v6()
        .build(&ctx)
        .map_err(|e| SignerError::Keygen(format!("dual-mode primary mint failed: {e}")))?;
    let primary_fingerprint = primary
        .fingerprint()
        .map_err(|e| SignerError::Keygen(e.to_string()))?;

    SubkeyBuilder::new_pqc(PqcAlgorithm::MlDsa65Ed25519)
        .add_usage(KeyUsage::Sign)
        .build(&ctx, &primary)
        .map_err(|e| SignerError::Keygen(format!("dual-mode pqc arm mint failed: {e}")))?;
    SubkeyBuilder::new(Algorithm::Eddsa)
        .add_usage(KeyUsage::Sign)
        .build(&ctx, &primary)
        .map_err(|e| SignerError::Keygen(format!("dual-mode classical arm mint failed: {e}")))?;

    // Re-locate the key after the attaches (the shape the pinned
    // rnp-rs's own export probes use) so the classification and the
    // exports see the key as the keyring now holds it.
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fingerprint))
        .map_err(|e| SignerError::Keygen(e.to_string()))?
        .ok_or_else(|| SignerError::Keygen("the primary key was not found after mint".into()))?;
    let mut classical_sub_fingerprint = None;
    let mut pqc_sub: Option<(String, [u8; 8])> = None;
    for sub in primary
        .subkeys()
        .map_err(|e| SignerError::Keygen(e.to_string()))?
    {
        let fp = sub
            .fingerprint()
            .map_err(|e| SignerError::Keygen(e.to_string()))?;
        let alg = sub.alg().map(|a| a.to_string()).unwrap_or_default();
        if alg == PQC_SIGN_ALGORITHM {
            pqc_sub = Some((fp.clone(), crate::keys::keyid_bytes_from_fingerprint(&fp)?));
        } else if alg.eq_ignore_ascii_case("ed25519") || alg.eq_ignore_ascii_case("eddsa") {
            classical_sub_fingerprint = Some(fp);
        }
    }
    let classical_sub_fingerprint = classical_sub_fingerprint
        .ok_or_else(|| SignerError::Keygen("the classical subkey is missing after mint".into()))?;
    let (pqc_sub_fingerprint, pqc_sub_keyid) = pqc_sub
        .ok_or_else(|| SignerError::Keygen("the composite subkey is missing after mint".into()))?;

    let public_key = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("public export failed: {e}")))?;
    let secret_key = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::Keygen(format!("secret export failed: {e}")))?;

    Ok(DualModeKeyResult {
        secret_key,
        public_key,
        primary_fingerprint,
        classical_sub_fingerprint,
        pqc_sub_fingerprint,
        pqc_sub_keyid,
    })
}

/// Compiled-out form of the machinery: the named error, never a skip.
#[cfg(not(feature = "pqc"))]
pub fn generate_dual_mode_key(_userid: &str) -> Result<DualModeKeyResult, SignerError> {
    Err(SignerError::PqcCompiledOut(compiled_out_reason()))
}

/// The fingerprint of the key's composite (RFC 9980) signing subkey, if
/// it carries one — the selector the hybrid sign flow needs to emit the
/// PQC arm (`<asset>.pqc.asc`, spec 09 §5b). `secret_key` is the armored
/// (or binary) secret export. `Ok(None)` means the key has no composite
/// signing subkey (a purely classical key — the hybrid emission is
/// skipped, never an error).
#[cfg(feature = "pqc")]
pub fn pqc_arm_fingerprint(secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    ensure_pqc()?;
    composite_arm_fingerprint(secret_key, PQC_SIGN_ALGORITHM)
}

/// The fingerprint of the signing subkey carrying composite algorithm
/// `alg_name` (`ML-DSA-65+ED25519` for the hybrid PQC arm,
/// `ML-DSA-87+ED448` for the CNSA 2.0 profile arm), if the key carries
/// one. The algorithm name is the selector: a key may carry both arms.
#[cfg(feature = "pqc")]
pub(crate) fn composite_arm_fingerprint(
    secret_key: &[u8],
    alg_name: &str,
) -> Result<Option<String>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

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
    for sub in primary
        .subkeys()
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
    {
        if sub.alg().map(|a| a == alg_name).unwrap_or(false) {
            let fp = sub
                .fingerprint()
                .map_err(|e| SignerError::KeyStore(e.to_string()))?;
            return Ok(Some(fp));
        }
    }
    Ok(None)
}

/// Whether the key carries ANY classical signing arm: the primary itself
/// is a signing key (the press-local shape) or a signing subkey over
/// Ed25519/EdDSA exists. The signing lanes use it to tell "a single-arm
/// classical key signs with itself" from "the key has no classical arm
/// at all" (the cnsa2 mint) — the PQC-only policy and the cnsa2 profile
/// emit no classical `.asc` for the latter instead of signing it with a
/// key that cannot sign.
pub fn classical_signing_arm_present(secret_key: &[u8]) -> Result<bool, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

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
    // A signing primary is a classical arm only when its own key
    // algorithm is classical — a CNSA 2.0 primary (ML-DSA-87+Ed448,
    // Certify+Sign) is the PQC arm itself, never a classical arm.
    let primary_alg = primary.alg().map(|a| a.to_string()).unwrap_or_default();
    let primary_is_pqc = primary_alg.contains("ML-DSA")
        || primary_alg.contains("SLH-DSA")
        || primary_alg.contains("ML-KEM");
    if !primary_is_pqc && primary.allows_usage(rnp::KeyUsage::Sign).unwrap_or(false) {
        return Ok(true);
    }
    let has_classical_subkey = primary
        .subkeys()
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
        .into_iter()
        .any(|sub| {
            let alg = sub.alg().map(|a| a.to_string()).unwrap_or_default();
            sub.allows_usage(rnp::KeyUsage::Sign).unwrap_or(false)
                && (alg.eq_ignore_ascii_case("ed25519") || alg.eq_ignore_ascii_case("eddsa"))
        });
    Ok(has_classical_subkey)
}

/// The fingerprint of the key's CLASSICAL signing arm (the Ed25519
/// subkey) — the selector the hybrid sign flow uses for `<asset>.asc`,
/// so the emission never depends on which subkey librnp would pick.
///
/// - A dual-mode key (a composite arm is visible to this build): the
///   Ed25519 arm is selected, always. A primary handed to librnp signs
///   with ITSELF when its secret is present, and two signing subkeys
///   leave the choice ambiguous.
/// - A single-arm key whose primary carries no secret (a CI instrument
///   — `export_signing_instrument`'s cut): the one Ed25519 arm is
///   selected. librnp does not fall back from a public primary to a
///   subkey; without the selection the sign fails `No suitable key`.
/// - Any other single-arm key: `Ok(None)` — the caller's existing
///   selection already names the signing key.
///
/// Flavor-independent (v4 and v6 keys alike, with or without the PQC
/// capability): on a build that cannot parse the composite arm the key
/// reads as single-arm, and its one visible arm is the classical one.
pub fn classical_arm_fingerprint(secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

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
    classical_arm_of(&primary)
}

/// The key that signs when `requested` is requested: the classical arm's
/// fingerprint when `requested` names a primary whose arm
/// [`classical_arm_of`] selects, else `requested` unchanged (a subkey —
/// the PQC arm's own fingerprint — is always taken literally).
pub(crate) fn resolve_signing_fingerprint(
    ctx: &rnp::Context,
    requested: &str,
) -> Result<String, SignerError> {
    let key = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(requested))
        .map_err(|e| SignerError::Sign(e.to_string()))?
        .ok_or_else(|| SignerError::Sign("signing key not found after load".into()))?;
    let is_primary = key
        .is_primary()
        .map_err(|e| SignerError::Sign(e.to_string()))?;
    if !is_primary {
        return Ok(requested.to_string());
    }
    Ok(classical_arm_of(&key)?.unwrap_or_else(|| requested.to_string()))
}

/// [`classical_arm_fingerprint`]'s verdict for an already-loaded primary.
fn classical_arm_of(primary: &rnp::Key) -> Result<Option<String>, SignerError> {
    let mut classical = None;
    let mut classical_arms = 0usize;
    let mut dual_mode = false;
    for sub in primary
        .subkeys()
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
    {
        let alg = sub.alg().map(|a| a.to_string()).unwrap_or_default();
        if alg == PQC_SIGN_ALGORITHM {
            dual_mode = true;
        } else if alg.eq_ignore_ascii_case("ed25519") || alg.eq_ignore_ascii_case("eddsa") {
            classical_arms += 1;
            if classical.is_none() {
                classical = Some(
                    sub.fingerprint()
                        .map_err(|e| SignerError::KeyStore(e.to_string()))?,
                );
            }
        }
    }
    if dual_mode {
        // A signing primary IS the classical arm (the intra-key shape:
        // a v6 Certify+Sign primary that grew a composite arm); a
        // certify-only primary without an Ed25519 arm has nothing to
        // sign a classical signature with.
        if classical.is_none() && !primary.allows_usage(rnp::KeyUsage::Sign).unwrap_or(false) {
            return Err(SignerError::KeyStore(
                "the dual-mode key carries no classical (Ed25519) signing arm".into(),
            ));
        }
        return Ok(classical);
    }
    let primary_is_public = !primary
        .have_secret()
        .map_err(|e| SignerError::KeyStore(e.to_string()))?;
    if primary_is_public && classical_arms == 1 {
        return Ok(classical);
    }
    Ok(None)
}

/// Compiled-out form (the `pqc` feature off): the probe still answers
/// for the classical sign path. A librnp without the crypto refresh
/// cannot parse a v6 packet at all — a key that LOADS is a v4 key, and
/// a v4 key provably carries no composite arm (RFC 9580 §10.1.1/§10.1.3
/// + RFC 9980): `Ok(None)`, the classical sign proceeds. A v6 key fails
/// the load with the named error: the key declares something this build
/// cannot read. The built-in flavors all carry the crypto refresh
/// (tebako-signer requests `pqc` on every target); this arm covers the
/// `--no-default-features` build and any classical system librnp.
#[cfg(not(feature = "pqc"))]
pub fn pqc_arm_fingerprint(secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

    let ctx = Context::new().map_err(|e| SignerError::KeyStore(e.to_string()))?;
    ctx.load_keys(
        KeyringFormat::Gpg,
        secret_key,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| {
        SignerError::PqcCompiledOut(format!(
            "cannot load the key in this build ({e}). A dual-mode (v6) key needs \
             the pqc capability — {}",
            compiled_out_reason()
        ))
    })?;
    Ok(None)
}

// ---------------------------------------------------------------------
// The CI signing instrument: subkey secrets, the primary left public.
// ---------------------------------------------------------------------

/// The packet tags this module walks (RFC 9580 §4.3): the primary's
/// public and secret key packets, and a subkey's secret key packet.
const TAG_SECRET_KEY: u8 = 5;
const TAG_PUBLIC_KEY: u8 = 6;
const TAG_SECRET_SUBKEY: u8 = 7;

/// The probe message of the instrument's self-check (never published).
const INSTRUMENT_PROBE: &[u8] = b"tebako-signer: the instrument must not sign with the primary";

/// One OpenPGP packet's extent in a binary stream: `(header length,
/// body length)`. Old- and new-format packet headers (RFC 9580 §4.2);
/// indeterminate and partial body lengths are a named error — a librnp
/// export writes definite lengths.
fn packet_extent(stream: &[u8]) -> Result<(usize, usize), SignerError> {
    let malformed =
        |what: &str| SignerError::KeyStore(format!("malformed OpenPGP packet stream: {what}"));
    let need = |n: usize| -> Result<(), SignerError> {
        if stream.len() < n {
            Err(malformed("truncated header"))
        } else {
            Ok(())
        }
    };
    let first = *stream.first().ok_or_else(|| malformed("empty"))?;
    if first & 0x80 == 0 {
        return Err(malformed("not a packet header"));
    }
    if first & 0x40 == 0 {
        match first & 0x03 {
            0 => {
                need(2)?;
                Ok((2, stream[1] as usize))
            }
            1 => {
                need(3)?;
                Ok((3, u16::from_be_bytes([stream[1], stream[2]]) as usize))
            }
            2 => {
                need(5)?;
                Ok((
                    5,
                    u32::from_be_bytes([stream[1], stream[2], stream[3], stream[4]]) as usize,
                ))
            }
            _ => Err(malformed("an indeterminate-length packet")),
        }
    } else {
        need(2)?;
        match stream[1] {
            b if b < 192 => Ok((2, b as usize)),
            192..=223 => {
                need(3)?;
                Ok((
                    3,
                    ((stream[1] as usize - 192) << 8) + stream[2] as usize + 192,
                ))
            }
            255 => {
                need(6)?;
                Ok((
                    6,
                    u32::from_be_bytes([stream[2], stream[3], stream[4], stream[5]]) as usize,
                ))
            }
            _ => Err(malformed("a partial-body-length packet")),
        }
    }
}

/// The packet tags of a binary stream, in order (diagnostics; a packet
/// that cannot be read ends the list with `0`).
fn packet_tags(stream: &[u8]) -> Vec<u8> {
    let mut tags = Vec::new();
    let mut rest = stream;
    while !rest.is_empty() {
        match packet_extent(rest) {
            Ok((header, body)) if header + body <= rest.len() => {
                tags.push(packet_tag(rest[0]));
                rest = &rest[header + body..];
            }
            _ => {
                tags.push(0);
                break;
            }
        }
    }
    tags
}

fn packet_tag(header: u8) -> u8 {
    if header & 0x40 == 0 {
        (header >> 2) & 0x0F
    } else {
        header & 0x3F
    }
}

/// Copy `stream`'s packets, dropping those whose tag `drop` accepts.
/// Headers only — no packet body is ever parsed or rewritten.
fn packets_without(
    stream: &[u8],
    drop: impl Fn(u8) -> bool,
    kept: &mut [usize; 16],
) -> Result<Vec<u8>, SignerError> {
    let malformed =
        |what: &str| SignerError::KeyStore(format!("malformed OpenPGP packet stream: {what}"));
    let mut out = Vec::with_capacity(stream.len());
    let mut rest = stream;
    while !rest.is_empty() {
        let (header, body) = packet_extent(rest)?;
        let end = header
            .checked_add(body)
            .filter(|e| *e <= rest.len())
            .ok_or_else(|| malformed("a packet runs past the end of the stream"))?;
        let tag = packet_tag(rest[0]);
        if !drop(tag) {
            out.extend_from_slice(&rest[..end]);
            kept[tag as usize & 0x0F] += 1;
        }
        rest = &rest[end..];
    }
    Ok(out)
}

/// The CI signing instrument of a key: an armored export carrying every
/// subkey SECRET with the primary left PUBLIC — the material a CI secret
/// may hold. The arms sign; nothing in the instrument can certify,
/// rotate, or add a subkey, so a CI compromise never yields the root.
///
/// librnp has no secret-subkeys-only export (every flag combination
/// either carries the primary's secret along or fails once it is
/// stripped), so the instrument is assembled at the packet level, from
/// two librnp exports and without parsing any packet body: the secret
/// export of the whole key with its primary secret-key packet replaced
/// by the primary's public-key packet — the layout GnuPG calls
/// `--export-secret-subkeys`. The userids, self-signatures, subkey
/// secrets and binding signatures are copied byte for byte.
/// Fail-closed self-check before anything is returned: the result
/// loads, it carries a subkey secret, and the primary cannot sign with
/// it.
pub fn export_signing_instrument(secret_key: &[u8]) -> Result<Vec<u8>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

    let bin = rnp::dearmor_bytes(secret_key).unwrap_or_else(|_| secret_key.to_vec());
    let ctx = Context::new().map_err(|e| SignerError::KeyStore(e.to_string()))?;
    ctx.load_keys(
        KeyringFormat::Gpg,
        &bin,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| SignerError::KeyStore(format!("cannot load the key: {e}")))?;
    let mut fingerprints = ctx
        .identifiers(rnp::IdentifierKind::Fingerprint)
        .map_err(|e| SignerError::KeyStore(e.to_string()))?;
    let primary_fp = fingerprints
        .next()
        .ok_or_else(|| SignerError::KeyStore("the key contains no primary".into()))?;
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
        .ok_or_else(|| SignerError::KeyStore("the primary key was not found".into()))?;
    let public = primary
        .export(rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::KeyStore(format!("the public export failed: {e}")))?;
    let secret = primary
        .export(rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .map_err(|e| SignerError::KeyStore(format!("the secret export failed: {e}")))?;

    // The primary's public packet, then everything of the secret export
    // except the primary's packets (its secret packet is the cut; its
    // public twin would repeat the one just written).
    let mut kept = [0usize; 16];
    let mut out = packets_without(&public, |tag| tag != TAG_PUBLIC_KEY, &mut kept)?;
    out.extend_from_slice(&packets_without(
        &secret,
        |tag| tag == TAG_SECRET_KEY || tag == TAG_PUBLIC_KEY,
        &mut kept,
    )?);
    if kept[(TAG_SECRET_SUBKEY as usize) & 0x0F] == 0 {
        return Err(SignerError::KeyStore(
            "the export carries no subkey secret — the instrument could sign nothing".into(),
        ));
    }
    let armored = rnp::armor_bytes(&out, rnp::ops::ArmorType::SecretKey)
        .map_err(|e| SignerError::KeyStore(format!("cannot armor the instrument: {e}")))?;

    // The self-check: the instrument loads, and its primary cannot sign.
    let ctx = Context::new().map_err(|e| SignerError::KeyStore(e.to_string()))?;
    ctx.load_keys(
        KeyringFormat::Gpg,
        &out,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| {
        SignerError::KeyStore(format!(
            "the instrument does not load: {e} (packets: {:?}, {} bytes)",
            packet_tags(&out),
            out.len()
        ))
    })?;
    let check = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(primary_fp.as_str()))
        .map_err(|e| SignerError::KeyStore(e.to_string()))?
        .ok_or_else(|| SignerError::KeyStore("the instrument's primary was not found".into()))?;
    if rnp::sign_detached(&ctx, INSTRUMENT_PROBE, &check).is_ok() {
        return Err(SignerError::KeyStore(
            "the instrument still signs with the primary — refusing to export it".into(),
        ));
    }
    Ok(armored)
}

/// Which signing arm a verdict belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arm {
    /// The classical arm (`<asset>.asc`, the Ed25519 subkey).
    Classical,
    /// The PQC arm (`<asset>.pqc.asc`, the composite ML-DSA-65+Ed25519
    /// subkey).
    Pqc,
}

impl Arm {
    /// The arm's wire name for error text.
    pub fn name(self) -> &'static str {
        match self {
            Arm::Classical => "classical",
            Arm::Pqc => "pqc",
        }
    }
}

/// One arm's verification verdict — the per-arm projection of
/// [`crate::VerifyOutcome`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmVerdict {
    /// The arm's signature is valid and the signer resolves to a trusted
    /// key. Payload is the issuer keyid (lowercase hex).
    Trusted(String),
    /// The arm's signature is well-formed but the signer is not in the
    /// trusted keyring. Payload is the issuer keyid when known.
    Untrusted(String),
    /// The arm's signature does not validate. Payload is the issuer
    /// keyid when the signature carries one.
    Invalid(Option<String>),
}

impl ArmVerdict {
    fn trusted_keyid(&self) -> Option<&str> {
        match self {
            ArmVerdict::Trusted(k) => Some(k),
            _ => None,
        }
    }

    fn untrusted_keyid(&self) -> Option<&str> {
        match self {
            ArmVerdict::Untrusted(k) => Some(k),
            _ => None,
        }
    }
}

/// Which arms a shard declares (spec 09 §5b's declared-arms rule).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclaredArms {
    /// The shard's `signature:` block exists (the classical arm).
    pub classical: bool,
    /// The shard's `pqc_signature:` key exists (the PQC arm).
    pub pqc: bool,
}

/// The adjudicated outcome of the hybrid rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridOutcome {
    /// Only the classical arm is declared, and it verified.
    AuthenticatedClassical {
        /// Issuer keyid of the verifying arm.
        keyid: String,
        /// True when a PQC arm was declared but could not be verified
        /// because the capability is missing — the caller journals the
        /// loud note (the artifact authenticates in the classical mode;
        /// this is never a failure).
        pqc_arm_unverified: bool,
    },
    /// Only the PQC arm is declared, and it verified.
    AuthenticatedPqc {
        /// Issuer keyid of the verifying arm.
        keyid: String,
    },
    /// Both arms are declared and both verified (strict consistency).
    AuthenticatedHybrid {
        /// Issuer keyid of the PQC arm (the stronger mode's report).
        keyid: String,
    },
    /// A declared arm's signature does not validate — the §5b
    /// invalid-signing-state (exit 71 at the tool boundary), naming the
    /// arm. Never a silent downgrade to the other arm.
    InvalidArm {
        /// Which declared arm failed.
        arm: Arm,
        /// The issuer keyid when the signature carries one.
        keyid: Option<String>,
    },
    /// No arm verified because the signer is not in the trusted keyring
    /// (exit 72 at the tool boundary) — the hybrid form of the existing
    /// untrusted-signer class.
    UntrustedSigner {
        /// The issuer keyid when known.
        keyid: String,
    },
    /// The only declared arm is the PQC arm and this build lacks the
    /// capability to verify it — the §5b UNVERIFIED class: loud warning
    /// plus audit journal, sha256 enforced as integrity-only, exit 71
    /// under `TEBAKO_REQUIRE_SIGNED=1`.
    UnverifiedPqcCapabilityMissing,
    /// Neither arm is declared — the caller applies the unsigned rules
    /// (spec 09 §4), unchanged.
    UnsignedArtifact,
}

/// The declared-arms adjudication rule (spec 09 §5b).
///
/// `declared` — which arms the shard declares; `results` — the per-arm
/// verification verdicts as (classical, pqc); a declared PQC arm whose
/// verification was skipped for capability reasons carries `None`. A
/// declared arm with NO verdict while the capability is `Enabled` is an
/// invalid signing state (defensive strictness: the caller verifies
/// every declared arm whose asset it fetched, so a missing verdict
/// means a skipped check — never tolerated).
///
/// Both arms declared ⇒ both must reach `Trusted` — strict
/// consistency, never a silent fallback.
pub fn adjudicate(
    declared: &DeclaredArms,
    results: &(Option<ArmVerdict>, Option<ArmVerdict>),
    capability: Capability,
) -> HybridOutcome {
    let capable = matches!(capability, Capability::Enabled);
    let (classical, pqc) = results;
    if !declared.classical && !declared.pqc {
        return HybridOutcome::UnsignedArtifact;
    }
    let c_res = if declared.classical {
        classical.as_ref()
    } else {
        None
    };
    let p_res = if declared.pqc { pqc.as_ref() } else { None };

    // A declared arm with no verdict while the capability is enabled is
    // an invalid signing state — a skipped check, never tolerated.
    if declared.classical && c_res.is_none() {
        return HybridOutcome::InvalidArm {
            arm: Arm::Classical,
            keyid: None,
        };
    }
    if declared.pqc && capable && p_res.is_none() {
        return HybridOutcome::InvalidArm {
            arm: Arm::Pqc,
            keyid: None,
        };
    }

    // Invalid is fatal wherever it appears (strict consistency).
    if let Some(ArmVerdict::Invalid(k)) = c_res {
        return HybridOutcome::InvalidArm {
            arm: Arm::Classical,
            keyid: k.clone(),
        };
    }
    if let Some(ArmVerdict::Invalid(k)) = p_res {
        return HybridOutcome::InvalidArm {
            arm: Arm::Pqc,
            keyid: k.clone(),
        };
    }

    let c_trusted = c_res.and_then(ArmVerdict::trusted_keyid);
    let p_trusted = p_res.and_then(ArmVerdict::trusted_keyid);
    match (c_trusted, p_trusted) {
        (Some(_c), Some(p)) => HybridOutcome::AuthenticatedHybrid {
            keyid: p.to_string(),
        },
        (Some(c), None) => HybridOutcome::AuthenticatedClassical {
            keyid: c.to_string(),
            pqc_arm_unverified: declared.pqc && !capable,
        },
        (None, Some(p)) => HybridOutcome::AuthenticatedPqc {
            keyid: p.to_string(),
        },
        (None, None) => {
            if declared.pqc && !declared.classical && !capable {
                return HybridOutcome::UnverifiedPqcCapabilityMissing;
            }
            // No arm authenticated: untrusted signer (the named 72
            // class) — the keyid comes from whichever declared arm is
            // merely untrusted.
            let keyid = c_res
                .and_then(ArmVerdict::untrusted_keyid)
                .or_else(|| p_res.and_then(ArmVerdict::untrusted_keyid))
                .unwrap_or_default()
                .to_string();
            HybridOutcome::UntrustedSigner { keyid }
        }
    }
}
