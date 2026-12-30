//! The librnp-backed implementation of the shared verification seam
//! (`tebako_verify::sig`). The full toolchain verifies through
//! `tebako-signer` (librnp); the size-gated standalone `tebako-verify`
//! binary verifies through the pure-Rust engine. Both feed the same
//! digest/arm rules in `tebako-verify` (spec 14: one rule set).

use std::path::Path;

use tebako_verify::sig::{KeyringSource, SigVerdict, SignatureVerifier};

/// The store keyring: the user's trusted keyring, the pinned-key trust
/// store, and the embedded roots (the spec 09 §9 zero-interaction rule).
pub struct StoreKeyring<'a>(pub &'a Path);

impl KeyringSource for StoreKeyring<'_> {
    fn keyring(&self) -> Result<Vec<u8>, String> {
        tebako_signer::verification_keyring(self.0).map_err(|e| e.to_string())
    }
}

/// A fixed keyring (for callers that already hold the bytes).
pub struct FixedKeyring(pub Vec<u8>);

impl KeyringSource for FixedKeyring {
    fn keyring(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

/// The librnp verifier.
#[derive(Debug, Default, Clone, Copy)]
pub struct RnpVerifier;

impl SignatureVerifier for RnpVerifier {
    fn verify_detached(
        &self,
        keyring: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<SigVerdict, String> {
        rnp_verify_detached(keyring, data, signature)
    }
}

/// Verify one detached signature arm through librnp with the
/// Trusted/Untrusted/Invalid classification and the issuer→primary
/// keyid resolution (a v6 signature reports an all-zero keyid from
/// librnp; the issuer fingerprint subpacket carries the identity).
pub fn rnp_verify_detached(
    keyring: &[u8],
    data: &[u8],
    signature: &[u8],
) -> Result<SigVerdict, String> {
    let outcome = match tebako_signer::verify_detached_full(keyring, data, signature) {
        Ok(outcome) => outcome,
        Err(first_err) => {
            let dearmored = tebako_signer::dearmor_bytes(signature)
                .ok()
                .filter(|bytes| bytes.as_slice() != signature);
            match dearmored {
                Some(bytes) => tebako_signer::verify_detached_full(keyring, data, &bytes)
                    .map_err(|e| e.to_string())?,
                None => return Err(first_err.to_string()),
            }
        }
    };
    match outcome {
        tebako_signer::VerifyOutcome::Trusted(keyid) => {
            let issuer = if keyid.is_empty() || keyid.bytes().all(|b| b == b'0') {
                tebako_signer::signature_issuer_fingerprint(signature)
                    .ok()
                    .and_then(|fp| tebako_signer::keyid_bytes_from_fingerprint(&fp).ok())
                    .map(|bytes| tebako_signer::hex_lower(&bytes))
                    .unwrap_or_else(|| keyid.to_ascii_lowercase())
            } else {
                keyid.to_ascii_lowercase()
            };
            let primary = tebako_signer::primary_keyid_of(keyring, &issuer)
                .ok()
                .flatten()
                .map(|id| id.to_ascii_lowercase())
                .unwrap_or_else(|| issuer.clone());
            Ok(SigVerdict::Trusted {
                keyid: issuer,
                primary_keyid: primary,
            })
        }
        tebako_signer::VerifyOutcome::Untrusted(keyid) => Ok(SigVerdict::Untrusted(keyid)),
        tebako_signer::VerifyOutcome::Invalid(keyid) => Ok(SigVerdict::Invalid(keyid)),
    }
}
