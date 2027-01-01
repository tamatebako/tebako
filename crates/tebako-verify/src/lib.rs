//! tebako-verify — the standalone offline verifier library.
//!
//! No store, no `TEBAKO_HOME`, no network, no shell-outs: every surface
//! verifies from the bytes it is handed plus the embedded first-party
//! roots and optional out-of-band `--anchors`.
//!
//! The verification rules live here once and are shared with the full
//! `tebako` CLI (bundle and compliance verification, verdict
//! verification), which supplies the librnp signature engine and the
//! store keyring; the standalone binary supplies the pure-Rust OpenPGP
//! engine and the embedded-roots + anchors key set.

#![deny(unsafe_code)]

pub mod archive;
pub mod bundle;
pub mod certificate;
pub mod compliance;
pub mod cra;
pub mod error;
pub mod evidence;
pub mod openpgp;
pub mod policy;
pub mod provenance;
pub mod reproduce;
pub mod sbom;
pub mod sig;
pub mod signature;
pub mod sigstore;
pub mod trust;

pub use error::{
    VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_SHA, EX_SIGNATURE, EX_TRUST, EX_USAGE,
};
