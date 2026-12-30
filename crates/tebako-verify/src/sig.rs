//! The signature-verification seam shared by every verification surface.
//!
//! The digest/sidecar/arm rules of the bundle, compliance, verdict and
//! certificate verifiers are engine-independent; only the OpenPGP
//! primitive differs by build:
//!
//! - the full toolchain (`tebako-cli`, `tebako-pkg`) verifies through
//!   `tebako-signer`'s librnp engine;
//! - the size-gated `tebako-verify` binary verifies through this crate's
//!   pure-Rust engine (`openpgp`, ring + fips204), which never links
//!   librnp/Botan.
//!
//! A caller passes any [`SignatureVerifier`]; the shared verification
//! rules never depend on which one it is.

use crate::openpgp::{self, KeySet, Outcome};

/// The three-way classification every engine reduces to — the same
/// vocabulary as `tebako_signer::VerifyOutcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigVerdict {
    /// Valid and its signer is in the trusted key set.
    Trusted {
        /// Issuer keyid (lowercase hex).
        keyid: String,
        /// Primary key's keyid (lowercase hex).
        primary_keyid: String,
    },
    /// Well-formed but the signer is not in the trusted key set.
    Untrusted(String),
    /// The signature does not validate. Payload is the issuer keyid when known.
    Invalid(Option<String>),
}

impl SigVerdict {
    pub fn trusted_keyid(&self) -> Option<&str> {
        match self {
            SigVerdict::Trusted { keyid, .. } => Some(keyid),
            _ => None,
        }
    }

    pub fn primary_keyid(&self) -> Option<&str> {
        match self {
            SigVerdict::Trusted { primary_keyid, .. } => Some(primary_keyid),
            _ => None,
        }
    }
}

/// The source of the trusted binary keyring (the concatenated public-key
/// packets of the trusted keys). The CLI supplies the store keyring; the
/// standalone verifier supplies the embedded roots + anchors.
pub trait KeyringSource: Send + Sync {
    fn keyring(&self) -> Result<Vec<u8>, String>;
}

/// A fixed keyring (the trust set built once per run).
#[derive(Debug, Clone)]
pub struct StaticKeyring(pub Vec<u8>);

impl KeyringSource for StaticKeyring {
    fn keyring(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

/// A detached-signature verifier over a binary OpenPGP keyring (the
/// concatenated public-key packets of the trusted keys).
pub trait SignatureVerifier: Send + Sync {
    fn verify_detached(
        &self,
        keyring: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<SigVerdict, String>;
}

/// The pure-Rust engine (this crate's `openpgp` module).
#[derive(Debug, Default, Clone, Copy)]
pub struct PurePgpVerifier;

impl SignatureVerifier for PurePgpVerifier {
    fn verify_detached(
        &self,
        keyring: &[u8],
        data: &[u8],
        signature: &[u8],
    ) -> Result<SigVerdict, String> {
        let keys = KeySet::from_binary(keyring).map_err(|e| e.to_string())?;
        match openpgp::verify_detached(&keys, data, signature).map_err(|e| e.to_string())? {
            Outcome::Trusted {
                keyid,
                primary_keyid,
                ..
            } => Ok(SigVerdict::Trusted {
                keyid,
                primary_keyid,
            }),
            Outcome::Untrusted(keyid) => Ok(SigVerdict::Untrusted(keyid)),
            Outcome::Invalid(keyid) => Ok(SigVerdict::Invalid(keyid)),
        }
    }
}
