//! OpenPGP signature verification (RFC 9580 §5.2.4 + RFC 9980 §5.2):
//! the sig hash computation, the classical Ed25519 and the composite
//! ML-DSA-65+Ed25519 verification arms, and the detached-signature
//! classification against a key set.

use fips204::traits::{SerDes as _, Verifier as _};
use ring::digest;
use ring::signature::{UnparsedPublicKey, ED25519};

use super::keyset::KeySet;
use super::packet::{
    parse_ed25519_legacy_sig, parse_packets, PublicKey, Signature, SigningKey, TAG_SIGNATURE,
};
use super::PgpError;

/// The verified classification of a detached signature — the same
/// three-way vocabulary as `tebako_signer::VerifyOutcome` so callers can
/// map either engine onto the same findings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The signature is valid and its issuer is in the trusted key set.
    Trusted {
        /// The issuer key's keyid (lowercase hex, 16 octets).
        keyid: String,
        /// The primary key's keyid (lowercase hex).
        primary_keyid: String,
        /// The issuer key's full fingerprint (uppercase hex).
        fingerprint: String,
        /// The signature algorithm's name (`EdDSALegacy`, `Ed25519`,
        /// `ML-DSA-65+Ed25519`).
        algorithm: String,
    },
    /// The signature is well-formed but the issuer is not in the key set.
    Untrusted(String),
    /// The signature does not validate (tampered data or signature, or
    /// an invalid subkey binding). Payload is the issuer keyid when known.
    Invalid(Option<String>),
}

/// The hash algorithm ids (RFC 9580 §9.5) this verifier implements.
fn digest_algorithm(hash_alg: u8) -> Result<&'static digest::Algorithm, PgpError> {
    match hash_alg {
        2 => Ok(&digest::SHA1_FOR_LEGACY_USE_ONLY),
        8 => Ok(&digest::SHA256),
        9 => Ok(&digest::SHA384),
        10 => Ok(&digest::SHA512),
        other => Err(PgpError::Unsupported(format!(
            "hash algorithm {other} (implemented: SHA-1, SHA-256, SHA-384, SHA-512)"
        ))),
    }
}

/// Compute the signature's digest over `data` with the RFC 9580 §5.2.4
/// trailer (and, for v6 signatures, the salt hashed first).
pub fn signature_digest(sig: &Signature, data: &[u8]) -> Result<Vec<u8>, PgpError> {
    let alg = digest_algorithm(sig.hash_alg)?;
    let mut ctx = digest::Context::new(alg);
    if sig.version == 6 {
        ctx.update(&sig.salt);
    }
    ctx.update(data);
    ctx.update(&sig.trailer());
    Ok(ctx.finish().as_ref().to_vec())
}

/// The RFC 9580 §5.2.4 key-bound digest: salt (v6), the primary key
/// prefix, the subkey prefix, then the trailer.
pub fn key_bound_digest(
    sig: &Signature,
    primary: &PublicKey,
    subkey: &PublicKey,
) -> Result<Vec<u8>, PgpError> {
    let alg = digest_algorithm(sig.hash_alg)?;
    let mut ctx = digest::Context::new(alg);
    if sig.version == 6 {
        ctx.update(&sig.salt);
    }
    ctx.update(&primary.hash_prefixed());
    ctx.update(&subkey.hash_prefixed());
    ctx.update(&sig.trailer());
    Ok(ctx.finish().as_ref().to_vec())
}

fn algorithm_name(alg: u8) -> Result<&'static str, PgpError> {
    match alg {
        22 => Ok("EdDSALegacy"),
        27 => Ok("Ed25519"),
        30 => Ok("ML-DSA-65+Ed25519"),
        31 => Ok("ML-DSA-87+Ed448"),
        other => Err(PgpError::Unsupported(format!(
            "signature algorithm {other} is not a signing algorithm this verifier implements"
        ))),
    }
}

fn verify_ed25519(public: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, public.as_slice())
        .verify(message, signature)
        .is_ok()
}

/// Verify a signature's digest against the key material (both arms of a
/// composite signature MUST verify — RFC 9980 §5.2.3).
fn verify_digest(
    key: &SigningKey,
    sig_alg: u8,
    digest_value: &[u8],
    material: &[u8],
) -> Result<bool, PgpError> {
    // Every implemented algorithm requires a hash digest of at least 256
    // bits (RFC 9580 §5.2.3.4, RFC 9980 §5.3.1).
    if digest_value.len() < 32 {
        return Err(PgpError::Malformed(format!(
            "{} signature over a {}-bit hash — 256 bits or more are required",
            algorithm_name(sig_alg)?,
            digest_value.len() * 8
        )));
    }
    match (sig_alg, key) {
        (22, SigningKey::Ed25519Legacy(public)) => {
            let sig = parse_ed25519_legacy_sig(material)?;
            Ok(verify_ed25519(public, digest_value, &sig))
        }
        (27, SigningKey::Ed25519(public)) => {
            if material.len() != 64 {
                return Err(PgpError::Malformed(format!(
                    "Ed25519 signature material is {} bytes, expected 64",
                    material.len()
                )));
            }
            Ok(verify_ed25519(public, digest_value, material))
        }
        (30, SigningKey::MlDsa65Ed25519 { ed25519, ml_dsa }) => {
            if material.len() != 64 + 3309 {
                return Err(PgpError::Malformed(format!(
                    "ML-DSA-65+Ed25519 signature material is {} bytes, expected 3373",
                    material.len()
                )));
            }
            let ed_ok = verify_ed25519(ed25519, digest_value, &material[..64]);
            let sig_bytes: [u8; 3309] = material[64..]
                .try_into()
                .map_err(|_| PgpError::Malformed("ML-DSA signature is not 3309 bytes".into()))?;
            let public = fips204::ml_dsa_65::PublicKey::try_from_bytes(**ml_dsa)
                .map_err(|e| PgpError::Malformed(format!("invalid ML-DSA-65 public key: {e}")))?;
            let mldsa_ok = public.verify(digest_value, &sig_bytes, b"");
            Ok(ed_ok && mldsa_ok)
        }
        (31, SigningKey::MlDsa87Ed448 { ed448, ml_dsa }) => {
            if material.len() != 114 + 4627 {
                return Err(PgpError::Malformed(format!(
                    "ML-DSA-87+Ed448 signature material is {} bytes, expected 4741",
                    material.len()
                )));
            }
            let ed_ok = super::ed448::verify(ed448, digest_value, &material[..114]);
            let sig_bytes: [u8; 4627] = material[114..]
                .try_into()
                .map_err(|_| PgpError::Malformed("ML-DSA-87 signature is not 4627 bytes".into()))?;
            let public = fips204::ml_dsa_87::PublicKey::try_from_bytes(**ml_dsa)
                .map_err(|e| PgpError::Malformed(format!("invalid ML-DSA-87 public key: {e}")))?;
            let mldsa_ok = public.verify(digest_value, &sig_bytes, b"");
            Ok(ed_ok && mldsa_ok)
        }
        _ => Err(PgpError::Malformed(format!(
            "signature algorithm {} does not match the key material",
            sig_alg
        ))),
    }
}

fn hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    hex_upper(bytes).to_ascii_lowercase()
}

/// Verify the subkey binding signature (type 0x18) made by `primary`
/// over `primary` + `subkey`. When the binding carries an embedded
/// primary-key-binding signature (type 0x19) it must verify under the
/// subkey's own key material (RFC 9580 §5.2.1.8).
pub fn verify_subkey_binding(
    primary: &PublicKey,
    subkey: &PublicKey,
    binding: &Signature,
) -> Result<bool, PgpError> {
    if binding.sig_type != 0x18 {
        return Err(PgpError::Malformed(format!(
            "subkey binding signature has type {:#04x}, expected 0x18",
            binding.sig_type
        )));
    }
    if subkey.version != binding.version {
        return Err(PgpError::Malformed(
            "subkey binding signature version disagrees with the subkey version".into(),
        ));
    }
    let primary_key = primary
        .signing_key()?
        .ok_or_else(|| PgpError::Malformed("primary key carries no signing material".into()))?;
    let digest = key_bound_digest(binding, primary, subkey)?;
    if digest[..2] != binding.hash_prefix {
        return Ok(false);
    }
    if !verify_digest(&primary_key, binding.pk_alg, &digest, &binding.material)? {
        return Ok(false);
    }
    let subkey_key = match subkey.signing_key()? {
        Some(key) => key,
        None => return Ok(true),
    };
    for embedded in &binding.embedded {
        if embedded.sig_type != 0x19 {
            continue;
        }
        if embedded.version != subkey.version {
            return Ok(false);
        }
        let digest = key_bound_digest(embedded, primary, subkey)?;
        if digest[..2] != embedded.hash_prefix {
            return Ok(false);
        }
        if !verify_digest(&subkey_key, embedded.pk_alg, &digest, &embedded.material)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Verify a detached signature packet over `data` against `keys`.
pub fn verify_detached(keys: &KeySet, data: &[u8], signature: &[u8]) -> Result<Outcome, PgpError> {
    let binary = super::dearmor(signature)?;
    let packets = parse_packets(&binary)?;
    let sig_body = packets
        .iter()
        .find(|p| p.tag == TAG_SIGNATURE)
        .ok_or(PgpError::NoSignature)?;
    let sig = Signature::parse(&sig_body.body)?;
    verify_signature_packet(keys, data, &sig)
}

/// Verify an already-parsed signature packet over `data`.
pub fn verify_signature_packet(
    keys: &KeySet,
    data: &[u8],
    sig: &Signature,
) -> Result<Outcome, PgpError> {
    if sig.sig_type != 0x00 {
        return Err(PgpError::Unsupported(format!(
            "detached signature type {:#04x} (a binary document signature 0x00 is required)",
            sig.sig_type
        )));
    }
    let issuer_keyid = sig.issuer_keyid_resolved();
    let issuer_hex = issuer_keyid.map(|id| hex_lower(&id));
    let record = match (&sig.issuer_fingerprint, issuer_keyid) {
        (Some(fp), _) => keys.find_by_fingerprint(fp),
        (None, Some(id)) => keys.find_by_keyid(&id),
        (None, None) => None,
    };
    let Some(record) = record else {
        return Ok(Outcome::Untrusted(issuer_hex.unwrap_or_default()));
    };

    // A subkey signs only through a valid binding by its primary.
    if !record.is_primary {
        let (Some(primary), Some(binding)) = (&record.primary, &record.binding) else {
            return Ok(Outcome::Invalid(issuer_hex));
        };
        if !verify_subkey_binding(primary, &record.key, binding)? {
            return Ok(Outcome::Invalid(issuer_hex));
        }
    }
    // The signature's version must match the issuer key's version.
    if sig.version != record.key.version {
        return Ok(Outcome::Invalid(issuer_hex));
    }
    let Some(key) = record.key.signing_key()? else {
        return Ok(Outcome::Invalid(issuer_hex));
    };
    let algorithm = algorithm_name(sig.pk_alg)?;
    let digest = signature_digest(sig, data)?;
    if digest[..2] != sig.hash_prefix {
        return Ok(Outcome::Invalid(issuer_hex));
    }
    if !verify_digest(&key, sig.pk_alg, &digest, &sig.material)? {
        return Ok(Outcome::Invalid(issuer_hex));
    }
    let issuer_id = record.key.keyid();
    Ok(Outcome::Trusted {
        keyid: hex_lower(&issuer_id),
        primary_keyid: hex_lower(&record.primary_keyid),
        fingerprint: hex_upper(&record.key.fingerprint()),
        algorithm: algorithm.to_string(),
    })
}

/// The issuer fingerprint of a detached signature (uppercase hex: 40-hex
/// v4 / 64-hex v6), read from the Issuer Fingerprint subpacket — the
/// keyring-free parse the certificate trust binding compares against the
/// recorded `arm_fingerprint` / `pqc_fingerprint`.
pub fn signature_issuer_fingerprint(signature: &[u8]) -> Result<String, PgpError> {
    let binary = super::dearmor(signature)?;
    let packets = parse_packets(&binary)?;
    let body = packets
        .iter()
        .find(|p| p.tag == TAG_SIGNATURE)
        .ok_or(PgpError::NoSignature)?;
    let sig = Signature::parse(&body.body)?;
    let fp = sig.issuer_fingerprint.ok_or_else(|| {
        PgpError::Malformed("no issuer fingerprint subpacket in the signature".into())
    })?;
    Ok(fp.iter().map(|b| format!("{b:02X}")).collect())
}
