//! A pure-Rust OpenPGP detached-signature verifier (RFC 9580 + RFC 9980).
//!
//! RNP is the sole OpenPGP implementation in the product; this module is
//! its ONE documented exemption — the verify-only pure-Rust subset of
//! spec 09 §12.2 and spec 49 §3. It parses and verifies, never signs.
//!
//! The size-gated `tebako-verify` binary must verify classical and PQC
//! OpenPGP signatures WITHOUT linking librnp/Botan (that chain is why
//! `tebako-pkg` is ~15 MB), so this module carries the verification
//! subset of OpenPGP the tebako chain of trust uses:
//!
//! - armor decoding (radix64 + CRC-24) and old/new-format packet framing;
//! - v4 and v6 public key packets and their fingerprints/keyids (RFC 9580
//!   §5.5.4) — Ed25519Legacy (alg 22), Ed25519 (alg 27), the composite
//!   ML-DSA-65+Ed25519 (alg 30, RFC 9980 §5.2) and the CNSA 2.0
//!   ML-DSA-87+Ed448 (alg 31, spec 09 §5c);
//! - v4 and v6 signature packets (binary document 0x00, subkey binding
//!   0x18, primary key binding 0x19) including the v6 salt;
//! - detached-signature verification with a Trusted / Untrusted /
//!   Invalid classification equivalent to `tebako-signer::verify_detached_full`.
//!
//! The engine's parity with librnp is proven by the crate's tests, which
//! sign fixtures through rnp-rs (dev-dependency, POSIX-only like the
//! bootstrap's chain tests) and verify them through this module.
//!
//! Cryptographic primitives: `ring` (Ed25519, SHA-1/256/384/512),
//! `fips204` (ML-DSA-65/87, pure Rust FIPS 204) and `ed448-goldilocks` +
//! `sha3` (Ed448/SHAKE256) — no new crypto family enters the build.

mod armor;
mod ed448;
pub mod keyset;
pub mod packet;
pub mod verify;

pub use armor::{crc24, dearmor};
pub use keyset::{KeyRecord, KeySet};
pub use verify::{signature_issuer_fingerprint, verify_detached, Outcome};

use std::fmt;

/// Named failure classes of the OpenPGP engine. Every failure is named
/// (spec 14: named errors, never a silent fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgpError {
    /// Armor framing / base64 / CRC failure.
    Armor(String),
    /// Packet framing failure (truncated, unknown length form, ...).
    Packet(String),
    /// A structurally invalid signature/key packet.
    Malformed(String),
    /// A well-formed packet whose algorithm/hash this verifier does not
    /// implement — refused by name, never reported as "invalid".
    Unsupported(String),
    /// No signature packet was found in the signature input.
    NoSignature,
}

impl fmt::Display for PgpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PgpError::Armor(m) => write!(f, "armor: {m}"),
            PgpError::Packet(m) => write!(f, "packet: {m}"),
            PgpError::Malformed(m) => write!(f, "malformed: {m}"),
            PgpError::Unsupported(m) => write!(f, "unsupported: {m}"),
            PgpError::NoSignature => write!(f, "no signature packet found"),
        }
    }
}

impl std::error::Error for PgpError {}
