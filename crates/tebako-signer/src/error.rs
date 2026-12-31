//! Named errors for the tebako-signer crate.

use std::fmt;

/// Every fallible signer operation fails with one of these kinds; the
/// Display strings are meant to land in tool stderr output unwrapped.
#[derive(Debug)]
pub enum SignerError {
    /// Press-local key generation failed.
    Keygen(String),
    /// Reading/writing the cached key material failed.
    KeyStore(String),
    /// Producing a signature failed.
    Sign(String),
    /// Running a verification failed (a *bad* signature is a VerifyOutcome,
    /// not an error; this is for operational failures).
    Verify(String),
    /// DEK envelope wrap/unwrap failed (spec 10 §2): the EKEY-class named
    /// error — a recipient slot that does not open is this, never garbage.
    Envelope(String),
    /// Trusted-keyring loading/registration failed.
    Trust(String),
    /// Trust-anchor key retrieval failed (spec 09 §10's
    /// `KeyRetrievalFailed` — the trust-failure class, exit 72 at the
    /// tool boundary).
    KeyRetrieval(String),
    /// A PQC operation was requested but the linked librnp was built
    /// without `ENABLE_PQC` (spec 09 §5b's capability negotiation —
    /// never a silent downgrade).
    PqcUnsupported(String),
    /// A PQC operation was requested but this build compiled the
    /// tebako-signer `pqc` feature out (spec 14's optional-capability
    /// rule — the named error, never a skip).
    PqcCompiledOut(String),
    /// The composite PQC arm was requested on a key whose primary's
    /// packet version cannot carry it: RFC 9580 §10.1.1/§10.1.3 pin
    /// every subkey to its primary's version and the RFC 9980 composite
    /// algorithms exist only at v6, so a v4 identity cannot grow the
    /// arm. The remedy is a fresh dual-mode anchor (spec 09 §7), never
    /// a forced downgrade.
    PqcVersionMismatch(String),
    /// A PQC signing profile this tool does not know, or a profile whose
    /// arm the key cannot produce (spec 09 §5c: the CNSA 2.0 lane).
    /// Named, never a silent fallback to another profile.
    PqcProfile(String),
    /// The PQC-only policy (spec 09 §5c): `--require-pqc-only` /
    /// `TEBAKO_REQUIRE_PQC_ONLY=1` forbids the classical arm — a signing
    /// lane that cannot produce a PQC arm, or a classical-only bundle,
    /// is refused by name.
    PqcOnly(String),
    /// Keyless (OIDC-backed) signing refusal (spec 09 §11): a token or
    /// identity the authority policy does not admit, a malformed
    /// request/attestation, or a binding mismatch. Never a silent
    /// fallback to the long-lived key path.
    Keyless(String),
    /// A passphrase-protected signing key could not be unlocked (spec 09
    /// §11.7): the passphrase is missing (`passphrase-missing`), wrong
    /// (`passphrase-invalid`), or the non-argv passphrase source itself
    /// is unusable. Never a silent bypass.
    Passphrase(String),
    /// Plain i/o failure with path context.
    Io(String),
}

impl fmt::Display for SignerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SignerError::Keygen(m) => write!(f, "key generation failed: {m}"),
            SignerError::KeyStore(m) => write!(f, "key store error: {m}"),
            SignerError::Sign(m) => write!(f, "signing failed: {m}"),
            SignerError::Verify(m) => write!(f, "verification failed: {m}"),
            SignerError::Envelope(m) => write!(f, "key envelope error: {m}"),
            SignerError::Trust(m) => write!(f, "trusted keyring error: {m}"),
            SignerError::KeyRetrieval(m) => write!(f, "key retrieval failed: {m}"),
            SignerError::PqcUnsupported(m) => write!(f, "pqc unsupported: {m}"),
            SignerError::PqcCompiledOut(m) => write!(f, "pqc compiled out: {m}"),
            SignerError::PqcVersionMismatch(m) => write!(f, "pqc version mismatch: {m}"),
            SignerError::PqcProfile(m) => write!(f, "pqc profile: {m}"),
            SignerError::PqcOnly(m) => write!(f, "pqc-only policy: {m}"),
            SignerError::Keyless(m) => write!(f, "keyless signing refused: {m}"),
            SignerError::Passphrase(m) => write!(f, "signing key passphrase: {m}"),
            SignerError::Io(m) => write!(f, "i/o error: {m}"),
        }
    }
}

impl std::error::Error for SignerError {}

pub(crate) fn io_err(path: &std::path::Path, e: &std::io::Error) -> SignerError {
    SignerError::Io(format!("{}: {e}", path.display()))
}
