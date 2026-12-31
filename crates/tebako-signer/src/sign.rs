//! Detached OpenPGP sign/verify over byte strings (the tpkg v2 trailer's
//! signature block is produced and checked here).

use rnp::{Context, KeyringFormat, LoadSaveFlags};

use crate::error::SignerError;
use crate::keys::KeyPassphrase;

/// Produce a detached OpenPGP signature over `data` with the given
/// (armored or binary) secret key. `fingerprint` selects the signing
/// key — with ONE rule, applied here because this is the single owner
/// of artifact signing: a PRIMARY fingerprint resolves to the key's
/// classical signing arm whenever
/// [`pqc::classical_arm_fingerprint`](crate::pqc::classical_arm_fingerprint)
/// names one (a dual-mode key, or a CI instrument whose primary is
/// public). A primary handed to librnp signs with itself when its
/// secret is present, and a public one answers `No suitable key` —
/// neither is ever what an artifact signature wants. A subkey
/// fingerprint (the PQC arm's, a subkey's own) passes through
/// unchanged.
pub fn sign_detached(
    data: &[u8],
    secret_key: &[u8],
    fingerprint: &str,
) -> Result<Vec<u8>, SignerError> {
    sign_detached_with_passphrase(data, secret_key, fingerprint, None)
}

/// [`sign_detached`] with the passphrase that unlocks a passphrase-protected
/// signing key (spec 09 §11.7). An unprotected key needs none; a protected
/// key without one is the named `passphrase-missing` error, and a wrong one
/// `passphrase-invalid` — never a silent bypass or an unnamed librnp error.
pub fn sign_detached_with_passphrase(
    data: &[u8],
    secret_key: &[u8],
    fingerprint: &str,
    passphrase: Option<&KeyPassphrase>,
) -> Result<Vec<u8>, SignerError> {
    let ctx = load_signing_key(secret_key)?;
    let fingerprint = crate::pqc::resolve_signing_fingerprint(&ctx, fingerprint)?;
    sign_with(&ctx, data, &fingerprint, passphrase, true, None)
}

/// [`sign_detached_with_passphrase`] with an explicit hash algorithm: the
/// CNSA 2.0 profile lane signs over SHA-512 (spec 09 §5c). The fingerprint
/// is taken literally — the cnsa2 lane names its arm's subkey, never a
/// primary whose arm selection would silently pick a different key.
pub fn sign_detached_with_hash(
    data: &[u8],
    secret_key: &[u8],
    fingerprint: &str,
    hash: rnp::Hash,
    passphrase: Option<&KeyPassphrase>,
) -> Result<Vec<u8>, SignerError> {
    let ctx = load_signing_key(secret_key)?;
    sign_with(&ctx, data, fingerprint, passphrase, true, Some(hash))
}

/// The explicit-key form: the NAMED key signs, whatever it is. For the
/// ceremony's own certification acts only — a successor statement is
/// the root primary's signature (spec 09 §2) — never for artifacts.
pub fn sign_detached_as(
    data: &[u8],
    secret_key: &[u8],
    fingerprint: &str,
) -> Result<Vec<u8>, SignerError> {
    let ctx = load_signing_key(secret_key)?;
    sign_with(&ctx, data, fingerprint, None, false, None)
}

fn load_signing_key(secret_key: &[u8]) -> Result<Context, SignerError> {
    let ctx = Context::new().map_err(|e| SignerError::Sign(e.to_string()))?;
    // PUBLIC|SECRET: a secret export that carries composite (RFC 9980)
    // subkeys parses only when the public half is accepted as well —
    // the SECRET-only load of the same bytes is a bare Bad format on the
    // pinned HEAD librnp (spec 09 §7's dual-mode machinery evidence).
    ctx.load_keys(
        KeyringFormat::Gpg,
        secret_key,
        LoadSaveFlags::PUBLIC | LoadSaveFlags::SECRET,
    )
    .map_err(|e| SignerError::Sign(format!("cannot load the signing key: {e}")))?;
    Ok(ctx)
}

fn sign_with(
    ctx: &Context,
    data: &[u8],
    fingerprint: &str,
    passphrase: Option<&KeyPassphrase>,
    artifact: bool,
    hash: Option<rnp::Hash>,
) -> Result<Vec<u8>, SignerError> {
    let key = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(fingerprint))
        .map_err(|e| SignerError::Sign(e.to_string()))?
        .ok_or_else(|| SignerError::Sign("signing key not found after load".into()))?;
    match passphrase {
        Some(passphrase) => {
            unlock_signing_key(&key, passphrase)?;
            detached_signature(ctx, data, &key, hash).map_err(|e| SignerError::Sign(e.to_string()))
        }
        None if artifact => sign_without_passphrase(ctx, data, &key, hash),
        None => {
            detached_signature(ctx, data, &key, hash).map_err(|e| SignerError::Sign(e.to_string()))
        }
    }
}

/// One detached signature from `key`, over `hash` when the lane names one
/// (the CNSA 2.0 profile: SHA-512) and librnp's default hash otherwise.
fn detached_signature(
    ctx: &Context,
    data: &[u8],
    key: &rnp::Key<'_>,
    hash: Option<rnp::Hash>,
) -> rnp::Result<Vec<u8>> {
    match hash {
        Some(hash) => rnp::Signer::new(ctx, data, rnp::Mode::Detached)
            .add_signer_with_hash(key, hash)
            .build_to_memory(),
        None => rnp::sign_detached(ctx, data, key),
    }
}

/// No passphrase was supplied on an ARTIFACT signing path: sign with
/// whatever secret material the key file carries, and let the ENGINE decide
/// whether the key is locked.
///
/// Probing the handle's protection flags first (the #1386 shape) refused the
/// org's release signing key as `passphrase-missing` — its protected primary
/// is a stub and the signature is made by an unprotected signing subkey
/// (`gpg --export-secret-subkeys`), so every factory publish on v2.8.112's
/// `tebako-pkg` died at the first signature. The attempt order here is:
/// sign with the requested key; if the engine answers a password error, sign
/// with its unprotected, unlocked signing subkey when one exists; only a
/// key with no usable signing secret is refused, named `passphrase-missing`.
fn sign_without_passphrase(
    ctx: &Context,
    data: &[u8],
    key: &rnp::Key,
    hash: Option<rnp::Hash>,
) -> Result<Vec<u8>, SignerError> {
    match detached_signature(ctx, data, key, hash) {
        Ok(signature) => Ok(signature),
        Err(e) if is_password_error(&e) => {
            if let Some(subkey) = unprotected_signing_subkey(ctx, key) {
                return detached_signature(ctx, data, &subkey, hash)
                    .map_err(|e| SignerError::Sign(e.to_string()));
            }
            Err(passphrase_missing())
        }
        Err(e) => Err(SignerError::Sign(e.to_string())),
    }
}

/// The first Sign-capable subkey that needs no passphrase (neither protected
/// nor locked). The signing secret of a `gpg --export-secret-subkeys`
/// export, whose protected primary carries no signature.
fn unprotected_signing_subkey<'ctx>(
    ctx: &'ctx Context,
    key: &rnp::Key<'_>,
) -> Option<rnp::Key<'ctx>> {
    if !matches!(key.is_primary(), Ok(true)) {
        return None;
    }
    for sub in key.subkeys().ok()? {
        if !sub.allows_usage(rnp::KeyUsage::Sign).unwrap_or(false) {
            continue;
        }
        if !matches!(sub.is_protected(), Ok(false)) || !matches!(sub.is_locked(), Ok(false)) {
            continue;
        }
        let fingerprint = sub.fingerprint().ok()?;
        if let Ok(Some(found)) = ctx.find_key(rnp::KeyIdentifier::Fingerprint(&fingerprint)) {
            return Some(found);
        }
    }
    None
}

/// `passphrase-missing` — the named refusal for a key the engine cannot
/// unlock without a passphrase (spec 09 §11.7).
fn passphrase_missing() -> SignerError {
    SignerError::Passphrase(format!(
        "passphrase-missing: the signing key is passphrase-protected; set {} or {} (spec 09 §11.7)",
        crate::keys::PASSPHRASE_ENV,
        crate::keys::PASSPHRASE_FILE_ENV
    ))
}

/// True when the handle reports a protected, locked key.
fn key_is_protected_and_locked(key: &rnp::Key) -> bool {
    matches!(key.is_protected(), Ok(true)) && matches!(key.is_locked(), Ok(true))
}

/// The engine's answer for a locked secret key: the typed `BadPassword`
/// class, or any message that names the password/lock.
fn is_password_error(e: &rnp::Error) -> bool {
    if e.kind() == rnp::ErrorKind::BadPassword {
        return true;
    }
    let message = e.to_string().to_lowercase();
    message.contains("password") || message.contains("passphrase") || message.contains("locked")
}

/// Unlock a protected signing key with the supplied passphrase (spec 09
/// §11.7). An unprotected key passes through; a wrong passphrase is
/// `passphrase-invalid`; any other unlock failure is `passphrase-unlock-failed`.
fn unlock_signing_key(key: &rnp::Key, passphrase: &KeyPassphrase) -> Result<(), SignerError> {
    if !key_is_protected_and_locked(key) {
        return Ok(());
    }
    key.unlock(Some(passphrase.as_str())).map_err(|e| {
        if e.kind() == rnp::ErrorKind::BadPassword {
            SignerError::Passphrase(
                "passphrase-invalid: the passphrase does not unlock the signing key (spec 09 §11.7)"
                    .into(),
            )
        } else {
            SignerError::Passphrase(format!("passphrase-unlock-failed: {e}"))
        }
    })
}

/// The outcome of a detached-signature verification against the trusted
/// keyring. A verification that ran is never an error — the outcome
/// carries the classification (item 29's named trust errors map onto
/// these).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyOutcome {
    /// The signature is valid and the signer's key is in the trusted
    /// keyring. Payload is the signer keyid (hex).
    Trusted(String),
    /// The signature is well-formed but the signer's key is NOT in the
    /// trusted keyring (TOFU candidates: register the key, then re-verify).
    Untrusted(String),
    /// The signature does not validate (tampered data or signature).
    /// Payload is the signer keyid when the signature carries one.
    Invalid(Option<String>),
}

/// Dearmor an armored OpenPGP block (detached signatures, key material).
pub fn dearmor_bytes(data: &[u8]) -> Result<Vec<u8>, SignerError> {
    rnp::dearmor_bytes(data).map_err(|e| SignerError::Verify(e.to_string()))
}

/// Extract the issuer fingerprint (40-hex v4 / 64-hex v6, uppercase) of a detached
/// signature, via the OpenPGP packet dump — no keyring needed.
pub fn signature_issuer_fingerprint(signature: &[u8]) -> Result<String, SignerError> {
    let json = rnp::dump_packets_bytes_to_json(signature, Default::default())
        .map_err(|e| SignerError::Verify(format!("cannot parse the signature: {e}")))?;
    let needle = "\"issuer fingerprint\"";
    let pos = json.find(needle).ok_or_else(|| {
        SignerError::Verify("no issuer fingerprint subpacket in the signature".into())
    })?;
    let rest = &json[pos..];
    let tag = "\"fingerprint\":\"";
    let fp_pos = rest
        .find(tag)
        .ok_or_else(|| SignerError::Verify("no fingerprint value in the signature".into()))?;
    let fp = &rest[fp_pos + tag.len()..];
    let end = fp.find('"').ok_or_else(|| {
        SignerError::Verify("malformed fingerprint value in the signature".into())
    })?;
    Ok(fp[..end].to_uppercase())
}

/// Verify a detached signature with the full Trusted/Untrusted/Invalid
/// classification, self-hinting from the signature's issuer fingerprint:
/// a signature from a key that IS in the keyring but does not validate is
/// `Invalid`; a signature from a key NOT in the keyring is `Untrusted`.
pub fn verify_detached_full(
    trusted_keyring: &[u8],
    data: &[u8],
    signature: &[u8],
) -> Result<VerifyOutcome, SignerError> {
    let hint = signature_issuer_fingerprint(signature)
        .ok()
        .and_then(|fp| crate::keys::keyid_bytes_from_fingerprint(&fp).ok())
        .unwrap_or([0; 8]);
    verify_detached(trusted_keyring, data, signature, &hint)
}
/// bytes (empty = trust nobody). `signer_keyid_hint` is the signer keyid
/// recorded alongside the signature (the tpkg v2 trailer carries it);
/// pass all-zero when unknown — it is used to classify an unknown signer
/// (`Untrusted`) apart from a bad signature (`Invalid`) when librnp only
/// reports a bare "invalid signature".
pub fn verify_detached(
    trusted_keyring: &[u8],
    data: &[u8],
    signature: &[u8],
    signer_keyid_hint: &[u8; 8],
) -> Result<VerifyOutcome, SignerError> {
    let ctx = Context::new().map_err(|e| SignerError::Verify(e.to_string()))?;
    if !trusted_keyring.is_empty() {
        ctx.load_keys(KeyringFormat::Gpg, trusted_keyring, LoadSaveFlags::PUBLIC)
            .map_err(|e| SignerError::Verify(format!("cannot load the trusted keyring: {e}")))?;
    }

    let hint_hex = if *signer_keyid_hint == [0; 8] {
        String::new()
    } else {
        crate::keys::hex_lower(signer_keyid_hint)
    };

    let verified = rnp::verify_detached(&ctx, data, signature);
    match verified {
        Ok(result) => {
            let signatures = result
                .signatures()
                .map_err(|e| SignerError::Verify(e.to_string()))?;
            let Some(sig) = signatures.first() else {
                return Ok(VerifyOutcome::Invalid(None));
            };
            // librnp reports keyids upper-case; tebako's keyid grammar is
            // lower-case hex everywhere (registry pins, the journal, the
            // hint path below) — canonicalize at the boundary.
            let keyid = sig.keyid().unwrap_or_default().to_ascii_lowercase();
            match sig.status() {
                rnp::SignatureStatus::Valid => Ok(VerifyOutcome::Trusted(keyid)),
                rnp::SignatureStatus::Unknown => {
                    // "Unknown" is librnp's could-not-validate class —
                    // a tampered composite (RFC 9980) signature reports
                    // here, not under Invalid. An unknown signer and a
                    // failing signature from a KNOWN signer look alike
                    // at this point; the keyring membership of the
                    // reported keyid tells them apart (the same rule
                    // the SignatureInvalid error arm applies).
                    let id = if keyid.is_empty() { hint_hex } else { keyid };
                    if !id.is_empty() && keyring_has_keyid(&ctx, &id)? {
                        Ok(VerifyOutcome::Invalid(Some(id)))
                    } else {
                        Ok(VerifyOutcome::Untrusted(id))
                    }
                }
                _ => Ok(VerifyOutcome::Invalid(if keyid.is_empty() {
                    None
                } else {
                    Some(keyid)
                })),
            }
        }
        Err(e) => {
            use rnp::ErrorKind;
            match e.kind() {
                // librnp knows the signer is missing from the keyring
                ErrorKind::SigNoSignerKey
                | ErrorKind::SigNoSignerId
                | ErrorKind::SignatureUnknown => Ok(VerifyOutcome::Untrusted(hint_hex)),
                // bare "invalid signature": an unknown signer and a tampered
                // message look alike to librnp — the keyring membership of
                // the hinted keyid tells them apart
                ErrorKind::SignatureInvalid => {
                    if !hint_hex.is_empty() && keyring_has_keyid(&ctx, &hint_hex)? {
                        Ok(VerifyOutcome::Invalid(Some(hint_hex)))
                    } else {
                        Ok(VerifyOutcome::Untrusted(hint_hex))
                    }
                }
                ErrorKind::NoSignaturesFound => Ok(VerifyOutcome::Invalid(None)),
                _ => Err(SignerError::Verify(e.to_string())),
            }
        }
    }
}

/// Whether the keyring attached to `ctx` holds a key with this keyid.
fn keyring_has_keyid(ctx: &Context, keyid_hex: &str) -> Result<bool, SignerError> {
    let mut ids = ctx
        .identifiers(rnp::IdentifierKind::Keyid)
        .map_err(|e| SignerError::Verify(e.to_string()))?;
    let want = keyid_hex.to_uppercase();
    Ok(ids.any(|id| id.to_uppercase() == want))
}
