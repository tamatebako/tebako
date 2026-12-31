//! tebako-signer — the OpenPGP half of the tpkg chain of trust (item 29).
//!
//! One signature mechanism for the whole project (OpenPGP via
//! [rnp-rs](https://github.com/rnpgp/rnp-rs) over librnp):
//!
//! - **press-local key** ([`press_local_key`]): an Ed25519 key generated
//!   once per machine and cached under `$TEBAKO_HOME/keys`; every package
//!   is signed with it, and the tools auto-register it locally so dev
//!   iteration never produces or accepts unsigned artifacts.
//! - **trusted keyring** ([`keyring` module]): `$TEBAKO_HOME/keyring/
//!   trusted.pgp`, a binary GPG keyring; additional signer keys are
//!   TOFU-registered with named outcomes ([`keyring::RegisterOutcome`]).
//! - **pinned-key trust store** ([`trust` module]): `$TEBAKO_HOME/trust/
//!   <FINGERPRINT>.pub`, one armored public key per file — the
//!   add-registry TOFU pin layout (spec 09 §9.1). A verification input on
//!   par with the keyring ([`verification_keyring`] concatenates both),
//!   per-key addressable for list/remove.
//! - **sign/verify** ([`sign_detached`], [`verify_detached`]): detached
//!   OpenPGP signatures over byte strings; verification classifies into
//!   [`VerifyOutcome::Trusted`] / [`VerifyOutcome::Untrusted`] /
//!   [`VerifyOutcome::Invalid`] — the named trust errors of item 29 map
//!   onto these.

#![deny(unsafe_code)]
// (was forbid: forbid forbids scoped overrides, and bz_shim is the one
// documented exception — a Rust-2024 unsafe-attribute extern "C" export.
// deny keeps unsafe a hard error everywhere else in the crate.)

pub mod bz_shim;
pub mod cnsa2;
pub mod envelope;
mod error;
pub mod keyless;
pub mod keyless_client;
pub mod keyring;
mod keys;
pub mod pqc;
pub mod retrieve;
mod root;
mod sign;
pub mod trust;

pub use envelope::{
    envelope_recipients, public_key_from_secret, public_key_keyid, unwrap_dek, wrap_dek,
};
pub use error::SignerError;
pub use keyless::{
    adjudicate, check_attestation_binding, parse_attestation, sign_attestation, verify_attestation,
    verify_keyless_artifact, ArmSignature, Attestation, KeylessVerdict, OidcClaims, Policy,
    PolicyEntry, SignRequest, ATTESTATION_FORMAT, REQUEST_FORMAT,
};
pub use keyless_client::{
    fetch_actions_oidc_token, fetch_oidc_token, fresh_nonce, oidc_token_url, sign_keyless,
    AuthorityConfig, HttpAnswer, KeylessSignOutcome, KeylessSignRequest, KeylessTransport,
    AUDIENCE_ENV, AUTHORITY_ENV, OIDC_REQUEST_TOKEN_ENV, OIDC_REQUEST_URL_ENV, SIGN_PATH,
};
pub use keyring::{
    primary_keyid_of, public_key_binary, register_trusted, trusted_keyring_bytes,
    trusted_keyring_path, RegisterOutcome,
};
pub use keys::{
    default_home, hex_lower, keyid_bytes_from_fingerprint, press_key_from_secret_bytes,
    press_local_key, secret_key_by_keyid, KeyPassphrase, PressKey, PASSPHRASE_ENV,
    PASSPHRASE_FILE_ENV,
};
pub use retrieve::{
    anchor_base, anchor_key_url, anchor_successor_url, retrieve_signer_key,
    retrieve_signer_key_with_base, verify_with_retrieval, Fetch, KeyRetrieval, RetrievalBasis,
    VerifyReport, ANCHOR_BASE, ANCHOR_BASE_ENV, MAX_CHAIN_HOPS,
};
pub use root::{
    apply_successor_chain, is_embedded_root, parse_revocation_statement, parse_successor_statement,
    predecessor_roots, root_fingerprint, root_public_key, short_fingerprint,
    sign_successor_statement, successor_chain_path, trusted_root_override_key, v6_anchor_readable,
    verification_keyring, verify_successor_statement, RevocationReason, RevocationStatement,
    SuccessorStatement, REVOCATION_FORMAT, STATEMENT_FORMAT, V4_ROOT_FINGERPRINT,
    V4_ROOT_PUBLIC_KEY, V6_ROOT_FINGERPRINT, V6_ROOT_PUBLIC_KEY,
};
pub use sign::{
    dearmor_bytes, sign_detached, sign_detached_as, sign_detached_with_hash,
    sign_detached_with_passphrase, signature_issuer_fingerprint, verify_detached,
    verify_detached_full, VerifyOutcome,
};
pub use trust::{
    is_trusted, list_trusted, pin_path, pin_trusted, pinned_public_keys, public_key_fingerprint,
    remove_trusted, untrusted_signer_message, PinOutcome, RemovalOutcome, TrustedKey, PIN_SUFFIX,
};
