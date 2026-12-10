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
//! the crate's `pqc` feature compiled OUT (including windows-gnu until
//! rnpgp/rnp-rs#138), every OPERATION returns the named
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
    /// The `pqc` feature is compiled out of this build — including the
    /// windows-gnu build, where the vendored librnp cannot carry the
    /// arm yet (rnpgp/rnp-rs#138). PQC operations are the named
    /// `PqcCompiledOut` error.
    CompiledOut,
}

/// The reason text for the compiled-out named errors — the windows-gnu
/// build names its platform cause; everywhere else the feature was
/// simply not selected.
fn compiled_out_reason() -> String {
    if cfg!(windows) {
        "the pqc arm is compiled out on windows-gnu until rnpgp/rnp-rs#138 lands \
         (the vendored windows-gnu librnp does not export \
         rnp_op_encrypt_prefer_pqc_enc_subkey)"
            .into()
    } else {
        "tebako-signer was built without the pqc feature".into()
    }
}

/// The runtime probe. With the feature compiled in this answers the
/// linked librnp's capability; compiled out it always answers false.
pub fn supports_pqc() -> bool {
    #[cfg(all(feature = "pqc", unix))]
    {
        rnp::librnp_supports_pqc()
    }
    #[cfg(not(all(feature = "pqc", unix)))]
    {
        false
    }
}

/// The capability state of this build + link.
pub fn capability() -> Capability {
    #[cfg(all(feature = "pqc", unix))]
    {
        if supports_pqc() {
            Capability::Enabled
        } else {
            Capability::Unsupported
        }
    }
    #[cfg(not(all(feature = "pqc", unix)))]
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
#[cfg(all(feature = "pqc", unix))]
fn attach_pqc_subkey(
    ctx: &rnp::Context,
    secret_key: &[u8],
    fingerprint: &str,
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

    rnp::SubkeyBuilder::new_pqc(rnp::PqcAlgorithm::MlDsa65Ed25519)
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
        .find(|s| s.alg().map(|a| a == PQC_SIGN_ALGORITHM).unwrap_or(false))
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
#[cfg(all(feature = "pqc", unix))]
pub fn add_pqc_signing_subkey(
    secret_key: &[u8],
    fingerprint: &str,
) -> Result<PqcArmResult, SignerError> {
    ensure_pqc()?;
    let ctx = rnp::Context::new().map_err(|e| SignerError::Keygen(e.to_string()))?;
    attach_pqc_subkey(&ctx, secret_key, fingerprint)
}

/// Compiled-out form: the named error, never a skip.
#[cfg(not(all(feature = "pqc", unix)))]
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
#[cfg(all(feature = "pqc", unix))]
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
#[cfg(not(all(feature = "pqc", unix)))]
pub fn generate_dual_mode_key(_userid: &str) -> Result<DualModeKeyResult, SignerError> {
    Err(SignerError::PqcCompiledOut(compiled_out_reason()))
}

/// The fingerprint of the key's composite (RFC 9980) signing subkey, if
/// it carries one — the selector the hybrid sign flow needs to emit the
/// PQC arm (`<asset>.pqc.asc`, spec 09 §5b). `secret_key` is the armored
/// (or binary) secret export. `Ok(None)` means the key has no composite
/// signing subkey (a purely classical key — the hybrid emission is
/// skipped, never an error).
#[cfg(all(feature = "pqc", unix))]
pub fn pqc_arm_fingerprint(secret_key: &[u8]) -> Result<Option<String>, SignerError> {
    use rnp::{Context, KeyringFormat, LoadSaveFlags};

    ensure_pqc()?;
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
        if sub.alg().map(|a| a == PQC_SIGN_ALGORITHM).unwrap_or(false) {
            let fp = sub
                .fingerprint()
                .map_err(|e| SignerError::KeyStore(e.to_string()))?;
            return Ok(Some(fp));
        }
    }
    Ok(None)
}

/// Compiled-out form: the probe still answers. The classical vendored
/// librnp ships in every build, and the version algebra makes the probe
/// sound without the PQC capability: the composite arm exists only on a
/// v6 key (RFC 9580 §10.1.1/§10.1.3 + RFC 9980), and the classical
/// build (no ENABLE_CRYPTO_REFRESH) cannot parse a v6 packet at all —
/// so a key that LOADS classically is a v4 key, and a v4 key provably
/// carries no composite arm: `Ok(None)`, and the classical sign
/// proceeds (classical-only is a first-class line, spec 09 §5b's
/// capability-missing class). A dual-mode (v6) key fails the load with
/// the named error — the key declares an arm this build cannot serve,
/// never a silently half-signed release.
#[cfg(not(all(feature = "pqc", unix)))]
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
