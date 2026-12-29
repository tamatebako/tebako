//! Registry checkpoint notes (spec 41 §8, tebako#1295): the append-only
//! head-record tree, C2SP signed notes / tlog checkpoints, and timestamped
//! checkpoint cosignatures — the plural-witness layer.
//!
//! The snapshot tree of spec 41 §3 commits to the row set at one head and
//! is not append-only (its leaves are sorted). The head-record tree is:
//! its leaves are the head payloads (`tebako-registry-log-1\n<seq>\n…`) in
//! `seq` order, so appending a head appends a leaf, RFC 6962 consistency
//! proofs exist between any two sizes, and a checkpoint can be published
//! as a C2SP signed note (`c2sp.org/tlog-checkpoint`) that any C2SP
//! witness can cosign (`c2sp.org/tlog-cosignature`).
//!
//! Two signature algorithms are implemented: Ed25519 (note signature type
//! 0x01, checkpoint cosignature type 0x04) and ML-DSA-44 (FIPS 204, note
//! cosignature type 0x06 — the C2SP-recommended algorithm, usable by both
//! a log authenticating itself and an arbitrary cosigner, bounded by a
//! `CosignedSubtree` message that does not cover extension lines).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use fips204::ml_dsa_44;
use fips204::traits::{KeyGen as _, SerDes as _, Signer as _, Verifier as _};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::TebakoError;
use crate::registry_log::{
    consistency_proof, head_record_leaves, head_record_root, read_heads, tree_root,
    verify_consistency, write_atomic, Head,
};

const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;
const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

/// C2SP signed-note signature type: Ed25519 over the note text (the log's
/// own signature, `c2sp.org/signed-note`).
pub const SIG_TYPE_ED25519: u8 = 0x01;
/// C2SP signed-note signature type: timestamped Ed25519 checkpoint
/// cosignature (`c2sp.org/tlog-cosignature`).
pub const SIG_TYPE_ED25519_COSIG: u8 = 0x04;
/// C2SP signed-note signature type: timestamped ML-DSA-44 checkpoint
/// cosignature (`c2sp.org/tlog-checkpoint` / `c2sp.org/tlog-cosignature`).
/// The same type serves a log authenticating itself (cosigner name = the
/// log origin) and an arbitrary cosigner (`c2sp.org/tlog-checkpoint`).
/// Type 0x05 is RFC 6962 `TreeHeadSignature` (static-ct-api), not a note
/// signature, and is not implemented here.
pub const SIG_TYPE_ML_DSA_44_COSIG: u8 = 0x06;

/// FIPS 204 ML-DSA-44 public key length (the vkey's key material).
pub const ML_DSA_44_PUBLIC_KEY_LEN: usize = ml_dsa_44::PK_LEN;
/// FIPS 204 ML-DSA-44 signature length.
pub const ML_DSA_44_SIGNATURE_LEN: usize = ml_dsa_44::SIG_LEN;
/// The ML-DSA-44 checkpoint cosignature value: 8-byte big-endian timestamp
/// ‖ the 2420-byte signature.
pub const ML_DSA_44_COSIGNATURE_LEN: usize = 8 + ML_DSA_44_SIGNATURE_LEN;

/// Em dash + space: the fixed prefix of a C2SP signed-note signature line.
const SIGNATURE_PREFIX: &str = "\u{2014} ";
/// The domain-separation tag of the Ed25519 checkpoint cosignature input.
const COSIGNATURE_TAG: &str = "cosignature/v1";
/// The fixed 12-byte label of the ML-DSA-44 `CosignedSubtree` input
/// (`c2sp.org/tlog-cosignature`): `"subtree/v1\n\0"`.
const SUBTREE_LABEL: &[u8; 12] = b"subtree/v1\n\0";
/// The C2SP signed-note recommendations require accepting at least 16; the
/// verifier caps at 64 to bound a hostile note.
const MAX_NOTE_SIGNATURES: usize = 64;

// ----------------------------------------------------------- small codecs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteRole {
    Log,
    Cosigner,
}

impl NoteRole {
    fn parse(role: &str) -> Result<Self, TebakoError> {
        match role {
            "log" => Ok(NoteRole::Log),
            "cosigner" => Ok(NoteRole::Cosigner),
            other => Err(TebakoError::new(
                format!("unknown note key role '{other}' — expected 'log' or 'cosigner'"),
                EX_USAGE,
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            NoteRole::Log => "log",
            NoteRole::Cosigner => "cosigner",
        }
    }
}

/// The note key's signature algorithm (spec 41 §8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteAlgorithm {
    Ed25519,
    MlDsa44,
}

impl NoteAlgorithm {
    fn parse(algorithm: &str) -> Result<Self, TebakoError> {
        match algorithm {
            "ed25519" => Ok(NoteAlgorithm::Ed25519),
            "ml-dsa-44" => Ok(NoteAlgorithm::MlDsa44),
            other => Err(TebakoError::new(
                format!(
                    "unknown note key algorithm '{other}' — expected 'ed25519' (signature types 0x01 / 0x04) or 'ml-dsa-44' (0x06)"
                ),
                EX_USAGE,
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            NoteAlgorithm::Ed25519 => "ed25519",
            NoteAlgorithm::MlDsa44 => "ml-dsa-44",
        }
    }
}

/// The C2SP signature type a (role, algorithm) pair produces: Ed25519 log
/// keys are 0x01, Ed25519 cosigner keys 0x04, and ML-DSA-44 keys are 0x06
/// for both roles (`c2sp.org/tlog-checkpoint` — type 0x06 "can be used
/// either by the log to authenticate itself, or by an arbitrary cosigner
/// role").
fn signature_type_for(role: NoteRole, algorithm: NoteAlgorithm) -> u8 {
    match (role, algorithm) {
        (NoteRole::Log, NoteAlgorithm::Ed25519) => SIG_TYPE_ED25519,
        (NoteRole::Cosigner, NoteAlgorithm::Ed25519) => SIG_TYPE_ED25519_COSIG,
        (_, NoteAlgorithm::MlDsa44) => SIG_TYPE_ML_DSA_44_COSIG,
    }
}

/// The algorithm name a signature type belongs to.
fn sig_type_alg(sig_type: u8) -> &'static str {
    match sig_type {
        SIG_TYPE_ED25519 | SIG_TYPE_ED25519_COSIG => "ed25519",
        SIG_TYPE_ML_DSA_44_COSIG => "ml-dsa-44",
        _ => "unknown",
    }
}

fn hex4(bytes: &[u8; 4]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    )
}

fn from_hex4(text: &str) -> Result<[u8; 4], TebakoError> {
    if text.len() != 8 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(TebakoError::new(
            format!("a note key id is 8 hex characters (got '{text}')"),
            EX_USAGE,
        ));
    }
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| {
            TebakoError::new(
                format!("a note key id is 8 hex characters (got '{text}')"),
                EX_USAGE,
            )
        })?;
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Decode canonical standard base64 (RFC 4648 §4 with `=` padding; the
/// encoder's output is re-compared so non-canonical spellings are rejected
/// as `c2sp.org/signed-note` requires).
fn decode_b64(text: &str) -> Result<Vec<u8>, String> {
    let bytes = B64
        .decode(text)
        .map_err(|e| format!("not standard base64: {e}"))?;
    if B64.encode(&bytes) != text {
        return Err("non-canonical base64".to_string());
    }
    Ok(bytes)
}

fn decode_hash32(text: &str, what: &str) -> Result<[u8; 32], TebakoError> {
    let bytes = decode_b64(text)
        .map_err(|e| TebakoError::new(format!("{what} '{text}': {e}"), EX_TEBAKO_LEDGER))?;
    if bytes.len() != 32 {
        return Err(TebakoError::new(
            format!(
                "{what} is not a 32-byte hash: '{}' decodes to {} byte(s)",
                text,
                bytes.len()
            ),
            EX_TEBAKO_LEDGER,
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// C2SP's cosigner/origin name grammar: non-empty UTF-8, at most 255 bytes,
//  no Unicode whitespace, no '+', no control characters.
fn valid_note_name(name: &str) -> Result<(), TebakoError> {
    if name.is_empty() {
        return Err(TebakoError::new(
            "a note key name (origin / cosigner name) may not be empty".to_string(),
            EX_USAGE,
        ));
    }
    if name.len() > 255 {
        return Err(TebakoError::new(
            format!(
                "the note key name is {} bytes — the C2SP limit is 255",
                name.len()
            ),
            EX_USAGE,
        ));
    }
    if let Some(ch) = name
        .chars()
        .find(|c| *c == '+' || c.is_control() || c.is_whitespace())
    {
        return Err(TebakoError::new(
            format!(
                "the note key name '{name}' contains {}, which the C2SP name grammar forbids (no whitespace, no '+', no control characters)",
                if ch == '+' {
                    "'+'".to_string()
                } else if ch.is_control() {
                    format!("a control character U+{:04X}", ch as u32)
                } else {
                    format!("a space character U+{:04X}", ch as u32)
                }
            ),
            EX_USAGE,
        ));
    }
    Ok(())
}

// ------------------------------------------------------------- note keys

/// The on-disk note key (one small YAML document, mode 0600):
///
/// ```yaml
/// schema_version: 1
/// name: example.com/registry-log
/// role: log            # log | cosigner
/// algorithm: ed25519   # ed25519 (0x01/0x04) | ml-dsa-44 (0x06)
/// seed: <base64 32-byte seed>
/// ```
///
/// A key file written before the algorithm field existed carries no
/// `algorithm:` line and is an Ed25519 key (the amendment's original
/// profile); new keygen output always names the algorithm explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteKeyFile {
    pub schema_version: u32,
    pub name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    pub seed: String,
}

/// A loaded note key with its role, algorithm and C2SP signature type.
#[derive(Debug, Clone)]
pub struct NoteKey {
    pub name: String,
    pub role: NoteRole,
    pub algorithm: NoteAlgorithm,
    pub signature_type: u8,
    seed: [u8; 32],
}

impl NoteKey {
    /// An Ed25519 note key (the default algorithm; signature type 0x01 for
    /// a log key, 0x04 for a cosigner key).
    pub fn new(name: &str, role: NoteRole, seed: [u8; 32]) -> Result<Self, TebakoError> {
        Self::with_algorithm(name, role, NoteAlgorithm::Ed25519, seed)
    }

    /// A note key for an explicit algorithm (signature type per
    /// [`signature_type_for`]: ML-DSA-44 is type 0x06 for both roles).
    pub fn with_algorithm(
        name: &str,
        role: NoteRole,
        algorithm: NoteAlgorithm,
        seed: [u8; 32],
    ) -> Result<Self, TebakoError> {
        valid_note_name(name)?;
        Ok(NoteKey {
            name: name.to_string(),
            role,
            algorithm,
            signature_type: signature_type_for(role, algorithm),
            seed,
        })
    }

    pub fn from_file(path: &Path) -> Result<Self, TebakoError> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            TebakoError::new(
                format!("cannot read the note key {}: {e}", path.display()),
                EX_TEBAKO_IO,
            )
        })?;
        let doc: NoteKeyFile = serde_norway::from_str(&text).map_err(|e| {
            TebakoError::new(
                format!("cannot parse the note key {}: {e}", path.display()),
                EX_TEBAKO_LEDGER,
            )
        })?;
        if doc.schema_version != 1 {
            return Err(TebakoError::new(
                format!(
                    "the note key {} has schema_version {} — this build reads schema_version 1",
                    path.display(),
                    doc.schema_version
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        let role = NoteRole::parse(&doc.role)?;
        let algorithm = match doc.algorithm.as_deref() {
            None | Some("ed25519") => NoteAlgorithm::Ed25519,
            Some(other) => NoteAlgorithm::parse(other)?,
        };
        let seed_bytes = decode_b64(&doc.seed).map_err(|e| {
            TebakoError::new(
                format!("the note key {} carries a bad seed: {e}", path.display()),
                EX_TEBAKO_LEDGER,
            )
        })?;
        if seed_bytes.len() != 32 {
            return Err(TebakoError::new(
                format!(
                    "the note key {} seed is {} byte(s); a {} seed is 32",
                    path.display(),
                    seed_bytes.len(),
                    algorithm.as_str()
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&seed_bytes);
        Self::with_algorithm(&doc.name, role, algorithm, seed)
    }

    fn keypair(&self) -> Result<Ed25519KeyPair, TebakoError> {
        Ed25519KeyPair::from_seed_unchecked(&self.seed).map_err(|e| {
            TebakoError::new(
                format!("cannot load the Ed25519 note key '{}': {e}", self.name),
                EX_TEBAKO_SIGNATURE,
            )
        })
    }

    /// The public key bytes for the key's algorithm: 32 bytes for Ed25519,
    /// 1312 bytes for ML-DSA-44 (FIPS 204 ML-DSA.KeyGen from the seed).
    pub fn public_key(&self) -> Result<Vec<u8>, TebakoError> {
        match self.algorithm {
            NoteAlgorithm::Ed25519 => {
                let keypair = self.keypair()?;
                Ok(keypair.public_key().as_ref().to_vec())
            }
            NoteAlgorithm::MlDsa44 => Ok(ml_dsa44_public_key(&self.seed)),
        }
    }

    /// Ed25519: RFC 8032 over `message`. ML-DSA-44: FIPS 204 (deterministic
    /// variant, empty context) over `message` — callers pass the algorithm's
    /// own signed structure, never a raw note text for 0x06.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, TebakoError> {
        match self.algorithm {
            NoteAlgorithm::Ed25519 => Ok(self.keypair()?.sign(message).as_ref().to_vec()),
            NoteAlgorithm::MlDsa44 => ml_dsa44_sign(&self.seed, message),
        }
    }

    pub fn keyid(&self) -> Result<[u8; 4], TebakoError> {
        Ok(keyid_for(
            &self.name,
            self.signature_type,
            &self.public_key()?,
        ))
    }

    pub fn vkey(&self) -> Result<Vkey, TebakoError> {
        Ok(Vkey {
            name: self.name.clone(),
            keyid: self.keyid()?,
            sig_type: self.signature_type,
            pubkey: self.public_key()?,
        })
    }

    /// Produce this key's checkpoint cosignature line over `note`: type
    /// 0x04 (Ed25519 over the `cosignature/v1` message, extension lines
    /// included) or type 0x06 (ML-DSA-44 over `CosignedSubtree`, which
    /// does not cover extension lines — refused when the checkpoint
    /// carries any).
    pub fn cosign_checkpoint(
        &self,
        note: &CheckpointNote,
        timestamp: u64,
    ) -> Result<NoteSignatureLine, TebakoError> {
        let value = self.cosignature_value(note, timestamp)?;
        Ok(NoteSignatureLine {
            name: self.name.clone(),
            keyid: self.keyid()?,
            value,
        })
    }

    fn cosignature_value(
        &self,
        note: &CheckpointNote,
        timestamp: u64,
    ) -> Result<Vec<u8>, TebakoError> {
        match self.signature_type {
            SIG_TYPE_ED25519_COSIG => {
                let root_b64 = note.root_b64();
                let message = cosignature_message(
                    &note.origin,
                    note.size,
                    &root_b64,
                    &note.extensions,
                    timestamp,
                );
                let signature = self.sign(message.as_bytes())?;
                let mut value = Vec::with_capacity(8 + 64);
                value.extend_from_slice(&timestamp.to_be_bytes());
                value.extend_from_slice(&signature);
                Ok(value)
            }
            SIG_TYPE_ML_DSA_44_COSIG => {
                if !note.extensions.is_empty() {
                    return Err(TebakoError::new(
                        format!(
                            "EXTENSIONS: the checkpoint '{}' carries {} extension line(s), which ML-DSA-44 cosignatures (type 0x06) do not cover — a checkpoint with extension lines cannot be cosigned by an ML-DSA-44 key (c2sp.org/tlog-checkpoint)",
                            note.origin,
                            note.extensions.len()
                        ),
                        EX_TEBAKO_LEDGER,
                    ));
                }
                let message = ml_dsa44_cosignature_message(
                    &self.name,
                    timestamp,
                    &note.origin,
                    note.size,
                    &note.root,
                )?;
                let signature = self.sign(&message)?;
                let mut value = Vec::with_capacity(ML_DSA_44_COSIGNATURE_LEN);
                value.extend_from_slice(&timestamp.to_be_bytes());
                value.extend_from_slice(&signature);
                Ok(value)
            }
            other => Err(TebakoError::new(
                format!(
                    "note key '{}' has signature type 0x{other:02x}, which is not a checkpoint cosignature type (0x04 or 0x06)",
                    self.name
                ),
                EX_USAGE,
            )),
        }
    }

    /// Sign the note text itself: the log's own type-0x01 Ed25519
    /// signature only (an ML-DSA-44 log key signs with type 0x06 over
    /// `CosignedSubtree` instead, see [`build_checkpoint_note_at`]).
    pub fn sign_note_text_line(&self, note_text: &str) -> Result<NoteSignatureLine, TebakoError> {
        if self.signature_type != SIG_TYPE_ED25519 {
            return Err(TebakoError::new(
                format!(
                    "a type-0x01 note signature is an Ed25519 log signature; note key '{}' is a {} (type 0x{:02x})",
                    self.name,
                    self.algorithm.as_str(),
                    self.signature_type
                ),
                EX_USAGE,
            ));
        }
        let sig = self.sign(note_text.as_bytes())?;
        Ok(NoteSignatureLine {
            name: self.name.clone(),
            keyid: self.keyid()?,
            value: sig,
        })
    }
}

/// The C2SP key id: `SHA-256(name ‖ "\n" ‖ signature type ‖ public key)[:4]`.
fn keyid_for(name: &str, sig_type: u8, pubkey: &[u8]) -> [u8; 4] {
    let mut d = Sha256::new();
    d.update(name.as_bytes());
    d.update(b"\n");
    d.update([sig_type]);
    d.update(pubkey);
    let digest = d.finalize();
    [digest[0], digest[1], digest[2], digest[3]]
}

fn verify_ed25519(pubkey: &[u8], message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, pubkey)
        .verify(message, signature)
        .is_ok()
}

// ------------------------------------------------------------ ML-DSA-44

/// The ML-DSA-44 public key derived from a 32-byte keygen seed
/// (FIPS 204 ML-DSA.KeyGen).
fn ml_dsa44_public_key(seed: &[u8; 32]) -> Vec<u8> {
    let (pk, _) = ml_dsa_44::KG::keygen_from_seed(seed);
    pk.into_bytes().to_vec()
}

/// An ML-DSA-44 signature over `message` with the empty context: FIPS 204
/// ML-DSA.Sign, deterministic variant (zero randomness — the same form the
/// Go reference note implementation signs with, so one seed + message
/// yields byte-identical signatures).
fn ml_dsa44_sign(seed: &[u8; 32], message: &[u8]) -> Result<Vec<u8>, TebakoError> {
    let (_, sk) = ml_dsa_44::KG::keygen_from_seed(seed);
    sk.try_sign_with_seed(&[0u8; 32], message, &[])
        .map(|sig| sig.to_vec())
        .map_err(|e| {
            TebakoError::new(
                format!("cannot sign with the ML-DSA-44 note key: {e}"),
                EX_TEBAKO_SIGNATURE,
            )
        })
}

/// The C2SP `tlog-cosignature` `CosignedSubtree` message an ML-DSA-44
/// checkpoint cosignature (type 0x06) signs (TLS presentation language,
/// RFC 9846 §3), for a checkpoint (`start = 0`, `end = tree size`):
///
/// ```text
/// uint8 label[12] = "subtree/v1\n\0";
/// opaque cosigner_name<1..2^8-1>;
/// uint64 timestamp;
/// opaque log_origin<1..2^8-1>;
/// uint64 start;        // 0
/// uint64 end;          // tree size
/// uint8 hash[32];      // raw root hash
/// ```
///
/// Extension lines are not part of the message: a checkpoint carrying
/// extension lines cannot be signed or verified with type 0x06.
pub fn ml_dsa44_cosignature_message(
    cosigner_name: &str,
    timestamp: u64,
    log_origin: &str,
    size: u64,
    root: &[u8; 32],
) -> Result<Vec<u8>, TebakoError> {
    if cosigner_name.is_empty() || cosigner_name.len() > 255 {
        return Err(TebakoError::new(
            format!(
                "the ML-DSA-44 cosigner name is {} byte(s) — c2sp.org/tlog-cosignature requires 1..=255",
                cosigner_name.len()
            ),
            EX_USAGE,
        ));
    }
    if log_origin.is_empty() || log_origin.len() > 255 {
        return Err(TebakoError::new(
            format!(
                "the log origin is {} byte(s) — c2sp.org/tlog-cosignature requires 1..=255",
                log_origin.len()
            ),
            EX_USAGE,
        ));
    }
    if timestamp > i64::MAX as u64 {
        return Err(TebakoError::new(
            format!(
                "the ML-DSA-44 cosignature timestamp {timestamp} does not fit in 63 bits — c2sp.org/tlog-cosignature encodes a POSIX timestamp"
            ),
            EX_TEBAKO_LEDGER,
        ));
    }
    let mut message =
        Vec::with_capacity(12 + 1 + cosigner_name.len() + 8 + 1 + log_origin.len() + 8 + 8 + 32);
    message.extend_from_slice(SUBTREE_LABEL);
    message.push(cosigner_name.len() as u8);
    message.extend_from_slice(cosigner_name.as_bytes());
    message.extend_from_slice(&timestamp.to_be_bytes());
    message.push(log_origin.len() as u8);
    message.extend_from_slice(log_origin.as_bytes());
    message.extend_from_slice(&0u64.to_be_bytes());
    message.extend_from_slice(&size.to_be_bytes());
    message.extend_from_slice(root);
    Ok(message)
}

/// Verify an ML-DSA-44 checkpoint cosignature value (8-byte big-endian
/// timestamp ‖ 2420-byte signature) over `note`, with the cosigner name
/// `key_name` (the verified key's name — the message commits to it).
/// Returns the embedded timestamp or a named refusal.
fn verify_ml_dsa44_cosignature(
    note: &CheckpointNote,
    key_name: &str,
    pubkey: &[u8],
    value: &[u8],
) -> Result<u64, String> {
    if !note.extensions.is_empty() {
        return Err(format!(
            "the checkpoint carries {} extension line(s), which ML-DSA-44 cosignatures (type 0x06) do not cover — refused",
            note.extensions.len()
        ));
    }
    if value.len() != ML_DSA_44_COSIGNATURE_LEN {
        return Err(format!(
            "the ML-DSA-44 cosignature carries {} byte(s); a type-0x06 cosignature carries {ML_DSA_44_COSIGNATURE_LEN} (8-byte timestamp + {ML_DSA_44_SIGNATURE_LEN}-byte ML-DSA-44 signature)",
            value.len()
        ));
    }
    let mut ts_bytes = [0u8; 8];
    ts_bytes.copy_from_slice(&value[..8]);
    let timestamp = u64::from_be_bytes(ts_bytes);
    if timestamp > i64::MAX as u64 {
        return Err(format!(
            "the ML-DSA-44 cosignature timestamp {timestamp} does not fit in 63 bits — c2sp.org/tlog-cosignature encodes a POSIX timestamp"
        ));
    }
    if pubkey.len() != ML_DSA_44_PUBLIC_KEY_LEN {
        return Err(format!(
            "the ML-DSA-44 public key is {} byte(s); want {ML_DSA_44_PUBLIC_KEY_LEN}",
            pubkey.len()
        ));
    }
    let message =
        ml_dsa44_cosignature_message(key_name, timestamp, &note.origin, note.size, &note.root)
            .map_err(|e| e.message)?;
    let mut key_bytes = [0u8; ML_DSA_44_PUBLIC_KEY_LEN];
    key_bytes.copy_from_slice(pubkey);
    let key = ml_dsa_44::PublicKey::try_from_bytes(key_bytes)
        .map_err(|e| format!("the ML-DSA-44 public key does not parse: {e}"))?;
    let mut sig = [0u8; ML_DSA_44_SIGNATURE_LEN];
    sig.copy_from_slice(&value[8..]);
    if key.verify(&message, &sig, &[]) {
        Ok(timestamp)
    } else {
        Err(
            "the ML-DSA-44 signature does not validate — the checkpoint or the cosignature was rewritten after signing"
                .to_string(),
        )
    }
}

/// The public key length the vkey grammar expects for a signature type.
fn vkey_pubkey_len(sig_type: u8) -> Option<usize> {
    match sig_type {
        SIG_TYPE_ED25519 | SIG_TYPE_ED25519_COSIG => Some(32),
        SIG_TYPE_ML_DSA_44_COSIG => Some(ML_DSA_44_PUBLIC_KEY_LEN),
        _ => None,
    }
}

/// The public key algorithm name a signature type carries.
fn vkey_pubkey_alg(sig_type: u8) -> &'static str {
    match sig_type {
        SIG_TYPE_ED25519 | SIG_TYPE_ED25519_COSIG => "Ed25519",
        SIG_TYPE_ML_DSA_44_COSIG => "ML-DSA-44",
        _ => "unknown",
    }
}

/// A C2SP verifier key: `<name>+<keyid hex>+base64(signature type || pubkey)`.
/// The public key material is 32 bytes for types 0x01 / 0x04 and 1312 bytes
/// for type 0x06 (ML-DSA-44).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vkey {
    pub name: String,
    pub keyid: [u8; 4],
    pub sig_type: u8,
    pub pubkey: Vec<u8>,
}

impl Vkey {
    pub fn parse(text: &str) -> Result<Self, TebakoError> {
        let text = text.trim();
        // Split into three parts from the LEFT: the name and the hex key
        // id never contain '+', while the standard-base64 key blob can.
        let mut parts = text.splitn(3, '+');
        let (Some(name), Some(keyid_text), Some(key_text)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(TebakoError::new(
                format!(
                    "'{text}' is not a C2SP verifier key (want <name>+<8-hex key id>+<base64(type||pubkey)>)"
                ),
                EX_USAGE,
            ));
        };
        if name.is_empty() || keyid_text.is_empty() {
            return Err(TebakoError::new(
                format!(
                    "'{text}' is not a C2SP verifier key (want <name>+<8-hex key id>+<base64(type||pubkey)>)"
                ),
                EX_USAGE,
            ));
        }
        valid_note_name(name)?;
        let keyid = from_hex4(keyid_text)?;
        let raw = decode_b64(key_text).map_err(|e| {
            TebakoError::new(
                format!("the verifier key '{text}' carries bad base64: {e}"),
                EX_USAGE,
            )
        })?;
        if raw.is_empty() {
            return Err(TebakoError::new(
                format!("the verifier key '{text}' carries no signature-type byte"),
                EX_USAGE,
            ));
        }
        let sig_type = raw[0];
        let Some(expected) = vkey_pubkey_len(sig_type) else {
            return Err(TebakoError::new(
                format!(
                    "the verifier key '{text}' names signature type 0x{sig_type:02x}; this build verifies 0x01 (Ed25519 note signature), 0x04 (Ed25519 checkpoint cosignature) and 0x06 (ML-DSA-44 checkpoint cosignature)"
                ),
                EX_USAGE,
            ));
        };
        if raw.len() != 1 + expected {
            return Err(TebakoError::new(
                format!(
                    "the verifier key '{text}' decodes to {} byte(s); a type-0x{sig_type:02x} key is 1 signature-type byte + {expected}-byte {} public key ({} byte(s) total)",
                    raw.len(),
                    vkey_pubkey_alg(sig_type),
                    1 + expected
                ),
                EX_USAGE,
            ));
        }
        let pubkey = raw[1..].to_vec();
        let derived = keyid_for(name, sig_type, &pubkey);
        if derived != keyid {
            return Err(TebakoError::new(
                format!(
                    "the verifier key '{text}' carries key id {keyid_text} but the name, signature type and public key hash to {}",
                    hex4(&derived)
                ),
                EX_USAGE,
            ));
        }
        Ok(Vkey {
            name: name.to_string(),
            keyid,
            sig_type,
            pubkey,
        })
    }

    pub fn render(&self) -> String {
        let mut raw = Vec::with_capacity(1 + self.pubkey.len());
        raw.push(self.sig_type);
        raw.extend_from_slice(&self.pubkey);
        format!("{}+{}+{}", self.name, hex4(&self.keyid), B64.encode(&raw))
    }
}

// ------------------------------------------------------- checkpoint notes

/// One signature line of a C2SP signed note: the name, the 4-byte key id
/// and the signature value (the bytes after the key id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSignatureLine {
    pub name: String,
    pub keyid: [u8; 4],
    pub value: Vec<u8>,
}

/// A parsed C2SP tlog-checkpoint signed note (spec 41 §8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointNote {
    pub origin: String,
    pub size: u64,
    pub root: [u8; 32],
    pub extensions: Vec<String>,
    /// The note text (the checkpoint lines, each ending in newline).
    pub text: String,
    pub signatures: Vec<NoteSignatureLine>,
}

/// A signature value is the log's type-0x01 Ed25519 signature over the
/// note text.
pub fn sign_note_text(key: &NoteKey, note_text: &str) -> Result<NoteSignatureLine, TebakoError> {
    key.sign_note_text_line(note_text)
}

/// Render a signature line: `— <name> <base64(keyid || value)>\n`.
fn render_signature_line(sig: &NoteSignatureLine) -> String {
    let mut raw = Vec::with_capacity(4 + sig.value.len());
    raw.extend_from_slice(&sig.keyid);
    raw.extend_from_slice(&sig.value);
    format!("{SIGNATURE_PREFIX}{} {}\n", sig.name, B64.encode(&raw))
}

/// Build a signed checkpoint note for `origin` at `size` with `root`
/// (spec 41 §8): the tlog-checkpoint note text signed by the log's note
/// key. An Ed25519 log key signs the note text (type 0x01); an ML-DSA-44
/// log key signs a `CosignedSubtree` cosignature with its name as the
/// cosigner name (type 0x06, timestamp 0 here — use
/// [`build_checkpoint_note_at`] to stamp the publication time).
pub fn build_checkpoint_note(
    key: &NoteKey,
    size: u64,
    root: &[u8; 32],
) -> Result<String, TebakoError> {
    build_checkpoint_note_at(key, size, root, 0)
}

/// [`build_checkpoint_note`] with the timestamp an ML-DSA-44 log
/// signature (type 0x06) embeds; ignored by an Ed25519 log signature.
pub fn build_checkpoint_note_at(
    key: &NoteKey,
    size: u64,
    root: &[u8; 32],
    timestamp: u64,
) -> Result<String, TebakoError> {
    if key.role != NoteRole::Log {
        return Err(TebakoError::new(
            format!(
                "`note` signs the checkpoint with a log-role key; '{}' is a cosigner key (role: cosigner, {})",
                key.name,
                key.algorithm.as_str()
            ),
            EX_USAGE,
        ));
    }
    let text = format!("{}\n{}\n{}\n", key.name, size, B64.encode(root));
    let sig = match key.signature_type {
        SIG_TYPE_ED25519 => sign_note_text(key, &text)?,
        SIG_TYPE_ML_DSA_44_COSIG => {
            let note = CheckpointNote {
                origin: key.name.clone(),
                size,
                root: *root,
                extensions: Vec::new(),
                text: text.clone(),
                signatures: Vec::new(),
            };
            key.cosign_checkpoint(&note, timestamp)?
        }
        other => {
            return Err(TebakoError::new(
                format!(
                    "note key '{}' has signature type 0x{other:02x}, which cannot sign a checkpoint note",
                    key.name
                ),
                EX_USAGE,
            ))
        }
    };
    Ok(format!("{text}\n{}", render_signature_line(&sig)))
}

/// The Ed25519 checkpoint-cosignature message (spec 41 §8,
/// `c2sp.org/tlog-cosignature`): five newline-terminated lines (plus any
/// checkpoint extension lines, in order).
pub fn cosignature_message(
    origin: &str,
    size: u64,
    root_b64: &str,
    extensions: &[String],
    timestamp: u64,
) -> String {
    let mut message =
        format!("{COSIGNATURE_TAG}\ntime {timestamp}\n{origin}\n{size}\n{root_b64}\n");
    for ext in extensions {
        message.push_str(ext);
        message.push('\n');
    }
    message
}

impl CheckpointNote {
    pub fn root_b64(&self) -> String {
        B64.encode(self.root)
    }

    /// Parse a C2SP signed note whose text is a tlog-checkpoint: strict
    /// UTF-8/control-character checks, the last blank line separates the
    /// text from the signature lines, canonical base64, no duplicate
    /// (name, key id) pair, at least three non-empty checkpoint lines.
    pub fn parse(input: &str) -> Result<Self, TebakoError> {
        let err = |msg: String| TebakoError::new(msg, EX_TEBAKO_LEDGER);
        if !input.ends_with('\n') {
            return Err(err("a signed note must end in a newline".to_string()));
        }
        if let Some(ch) = input.chars().find(|c| *c != '\n' && (*c as u32) < 0x20) {
            return Err(err(format!(
                "a signed note may not contain control characters other than newline (found U+{:04X})",
                ch as u32
            )));
        }

        let body = input.strip_suffix('\n').unwrap_or(input);
        let lines: Vec<&str> = body.split('\n').collect();
        let sep = lines
            .iter()
            .rposition(|line| line.is_empty())
            .ok_or_else(|| {
                err(
                    "the signed note has no blank line separating its text from its signatures"
                        .to_string(),
                )
            })?;
        let sig_lines = &lines[sep + 1..];
        if sig_lines.is_empty() {
            return Err(err("the signed note carries no signature lines".to_string()));
        }
        if sig_lines.len() > MAX_NOTE_SIGNATURES {
            return Err(err(format!(
                "the signed note carries {} signature lines — the limit is {MAX_NOTE_SIGNATURES}",
                sig_lines.len()
            )));
        }

        let mut signatures: Vec<NoteSignatureLine> = Vec::new();
        for (index, line) in sig_lines.iter().enumerate() {
            let n = index + 1;
            if line.is_empty() {
                return Err(err(format!("signature line {n} is empty")));
            }
            let rest = line.strip_prefix(SIGNATURE_PREFIX).ok_or_else(|| {
                err(format!(
                    "signature line {n} does not begin with an em dash and a space"
                ))
            })?;
            let (name, b64) = rest.split_once(' ').ok_or_else(|| {
                err(format!(
                    "signature line {n} carries a name but no signature"
                ))
            })?;
            valid_note_name(name).map_err(|e| err(format!("signature line {n}: {}", e.message)))?;
            let raw =
                decode_b64(b64).map_err(|e| err(format!("signature line {n} ({name}): {e}")))?;
            if raw.len() < 4 {
                return Err(err(format!(
                    "signature line {n} ({name}) carries no key id"
                )));
            }
            let keyid = [raw[0], raw[1], raw[2], raw[3]];
            if signatures
                .iter()
                .any(|s| s.name == name && s.keyid == keyid)
            {
                return Err(err(format!(
                    "the signed note carries two signature lines for {name} and key id {}",
                    hex4(&keyid)
                )));
            }
            signatures.push(NoteSignatureLine {
                name: name.to_string(),
                keyid,
                value: raw[4..].to_vec(),
            });
        }

        let mut text = lines[..sep].join("\n");
        text.push('\n');
        let text_body = text.strip_suffix('\n').unwrap_or(&text);
        let text_lines: Vec<&str> = text_body.split('\n').collect();
        if text_lines.len() < 3 {
            return Err(err(format!(
                "a checkpoint note text needs at least three lines (origin, size, root); this note has {}",
                text_lines.len()
            )));
        }
        let origin = text_lines[0];
        valid_note_name(origin).map_err(|e| err(format!("checkpoint origin: {}", e.message)))?;
        let size_text = text_lines[1];
        if size_text.is_empty()
            || !size_text.bytes().all(|b| b.is_ascii_digit())
            || (size_text.len() > 1 && size_text.starts_with('0'))
        {
            return Err(err(format!(
                "checkpoint size '{size_text}' is not an ASCII decimal with no leading zeroes"
            )));
        }
        let size: u64 = size_text
            .parse()
            .map_err(|_| err(format!("checkpoint size '{size_text}' does not parse")))?;
        let root = decode_hash32(text_lines[2], "checkpoint root")?;
        if size == 0 && root != crate::registry_log::empty_tree_root() {
            return Err(err(
                "checkpoint size 0 must carry the defined empty-tree root SHA-256(\"\")"
                    .to_string(),
            ));
        }
        let extensions: Vec<String> = text_lines[3..].iter().map(|s| s.to_string()).collect();
        if extensions.iter().any(|s| s.is_empty()) {
            return Err(err(
                "checkpoint extension lines must be non-empty".to_string()
            ));
        }

        Ok(CheckpointNote {
            origin: origin.to_string(),
            size,
            root,
            extensions,
            text,
            signatures,
        })
    }

    pub fn render(&self) -> String {
        let mut out = self.text.clone();
        out.push('\n');
        for sig in &self.signatures {
            out.push_str(&render_signature_line(sig));
        }
        out
    }
}

/// What verifying a note's signatures against a set of trusted vkeys found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteVerification {
    /// The trusted type-0x01 key whose signature over the note text
    /// verified and whose name equals the checkpoint origin.
    pub log_signer: Option<Vkey>,
    /// The trusted type-0x04 cosigner keys whose cosignatures verified.
    pub cosigners: Vec<Vkey>,
    /// Signature lines from keys not in the trusted set (C2SP: ignored).
    pub unknown: Vec<(String, [u8; 4])>,
}

fn verify_cosignature_value(note: &CheckpointNote, pubkey: &[u8], value: &[u8]) -> bool {
    if value.len() != 8 + 64 {
        return false;
    }
    let mut ts_bytes = [0u8; 8];
    ts_bytes.copy_from_slice(&value[..8]);
    let timestamp = u64::from_be_bytes(ts_bytes);
    let message = cosignature_message(
        &note.origin,
        note.size,
        &note.root_b64(),
        &note.extensions,
        timestamp,
    );
    verify_ed25519(pubkey, message.as_bytes(), &value[8..])
}

/// Verify every signature line whose (name, keyid) matches a trusted key,
/// per `c2sp.org/signed-note`: unknown signatures are ignored, a signature
/// from a known key that fails to verify rejects the note (exit 71), and a
/// note with no trusted log signature fails as unknown-key (exit 72).
///
/// A trusted type-0x06 (ML-DSA-44) key whose name equals the checkpoint
/// origin is the log authenticating itself (`c2sp.org/tlog-checkpoint`:
/// the cosigner name SHOULD be the log origin in that role) and counts as
/// the log signature; any other type-0x06 key counts as a cosigner.
pub fn verify_note_signatures(
    note: &CheckpointNote,
    trusted: &[Vkey],
) -> Result<NoteVerification, TebakoError> {
    let mut log_signer: Option<Vkey> = None;
    let mut cosigners: Vec<Vkey> = Vec::new();
    let mut unknown: Vec<(String, [u8; 4])> = Vec::new();

    for sig in &note.signatures {
        let Some(key) = trusted
            .iter()
            .find(|k| k.name == sig.name && k.keyid == sig.keyid)
        else {
            unknown.push((sig.name.clone(), sig.keyid));
            continue;
        };
        match key.sig_type {
            SIG_TYPE_ED25519 => {
                if sig.value.len() != 64
                    || !verify_ed25519(&key.pubkey, note.text.as_bytes(), &sig.value)
                {
                    return Err(TebakoError::new(
                        format!(
                            "the note signature from {} ({}) does not validate — the note was rewritten or the signature is forged (spec 41 §8)",
                            sig.name,
                            hex4(&sig.keyid)
                        ),
                        EX_TEBAKO_SIGNATURE,
                    ));
                }
                if sig.name == note.origin && log_signer.is_none() {
                    log_signer = Some(key.clone());
                }
            }
            SIG_TYPE_ED25519_COSIG => {
                if !verify_cosignature_value(note, &key.pubkey, &sig.value) {
                    return Err(TebakoError::new(
                        format!(
                            "the checkpoint cosignature from {} ({}) does not validate — the cosigner seal is forged or was re-written after cosigning (spec 41 §8)",
                            sig.name,
                            hex4(&sig.keyid)
                        ),
                        EX_TEBAKO_SIGNATURE,
                    ));
                }
                cosigners.push(key.clone());
            }
            SIG_TYPE_ML_DSA_44_COSIG => {
                verify_ml_dsa44_cosignature(note, &key.name, &key.pubkey, &sig.value).map_err(
                    |reason| {
                        TebakoError::new(
                            format!(
                                "the ML-DSA-44 checkpoint cosignature from {} ({}) is refused: {reason} (spec 41 §8.3)",
                                sig.name,
                                hex4(&sig.keyid)
                            ),
                            EX_TEBAKO_SIGNATURE,
                        )
                    },
                )?;
                if sig.name == note.origin {
                    if log_signer.is_none() {
                        log_signer = Some(key.clone());
                    }
                } else {
                    cosigners.push(key.clone());
                }
            }
            other => {
                return Err(TebakoError::new(
                    format!("unsupported note signature type 0x{other:02x}"),
                    EX_USAGE,
                ))
            }
        }
    }

    if log_signer.is_none() {
        let origin_keys = trusted
            .iter()
            .filter(|k| {
                k.name == note.origin
                    && (k.sig_type == SIG_TYPE_ED25519 || k.sig_type == SIG_TYPE_ML_DSA_44_COSIG)
            })
            .count();
        return Err(TebakoError::new(
            if origin_keys == 0 {
                format!(
                    "no trusted log key for origin '{}' — pin the log's vkey (tebako registry log trust-note <vkey>) or pass --key <vkey>",
                    note.origin
                )
            } else {
                format!(
                    "the checkpoint origin '{}' carries no signature from the trusted key(s) for it — unknown-key",
                    note.origin
                )
            },
            EX_TEBAKO_TRUST,
        ));
    }

    Ok(NoteVerification {
        log_signer,
        cosigners,
        unknown,
    })
}

/// Verify a C2SP checkpoint cosignature line over `note` and return the
/// embedded timestamp (the caller checks the key id/name against the
/// trusted cosigner).
fn cosignature_timestamp_and_valid(
    note: &CheckpointNote,
    key: &NoteKey,
    sig: &NoteSignatureLine,
) -> Result<u64, TebakoError> {
    match key.signature_type {
        SIG_TYPE_ED25519_COSIG => {
            if sig.value.len() != 8 + 64 {
                return Err(TebakoError::new(
                    format!(
                        "the cosignature line for {} carries {} byte(s); a timestamped Ed25519 cosignature carries 72 (8-byte timestamp + 64-byte signature)",
                        sig.name,
                        sig.value.len()
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            let mut ts_bytes = [0u8; 8];
            ts_bytes.copy_from_slice(&sig.value[..8]);
            let timestamp = u64::from_be_bytes(ts_bytes);
            if !verify_cosignature_value(note, &key.public_key()?, &sig.value) {
                return Err(TebakoError::new(
                    format!(
                        "the note already carries a cosignature line for {} ({}) that does not validate",
                        sig.name,
                        hex4(&sig.keyid)
                    ),
                    EX_TEBAKO_SIGNATURE,
                ));
            }
            Ok(timestamp)
        }
        SIG_TYPE_ML_DSA_44_COSIG => {
            let pubkey = key.public_key()?;
            verify_ml_dsa44_cosignature(note, &key.name, &pubkey, &sig.value).map_err(|reason| {
                TebakoError::new(
                    format!(
                        "the note already carries an ML-DSA-44 cosignature line for {} ({}) that is refused: {reason}",
                        sig.name,
                        hex4(&sig.keyid)
                    ),
                    EX_TEBAKO_LEDGER,
                )
            })
        }
        other => Err(TebakoError::new(
            format!(
                "note key '{}' has signature type 0x{other:02x}, not a checkpoint cosignature type",
                key.name
            ),
            EX_USAGE,
        )),
    }
}

// ---------------------------------------------------------- witness memory

/// The note witness's per-origin memory (spec 41 §8): the last checkpoint
/// it cosigned. The C2SP tlog-witness protocol keeps the same one value
/// per origin ("the latest checkpoint it observed and verified").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteWitnessMemory {
    pub schema_version: u32,
    pub origin: String,
    pub last_size: u64,
    /// The root as canonical base64 (the checkpoint spelling).
    pub last_root: String,
    /// The cosigner key id (8 hex) that set this record.
    pub keyid: String,
}

fn load_note_memory(path: &Path) -> Result<Option<NoteWitnessMemory>, TebakoError> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(None),
        Ok(text) => {
            let memory: NoteWitnessMemory = serde_norway::from_str(&text).map_err(|e| {
                TebakoError::new(
                    format!(
                        "cannot parse the note witness memory {}: {e}",
                        path.display()
                    ),
                    EX_TEBAKO_LEDGER,
                )
            })?;
            if memory.schema_version != 1 {
                return Err(TebakoError::new(
                    format!(
                        "the note witness memory {} has schema_version {} — this build reads schema_version 1",
                        path.display(),
                        memory.schema_version
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            Ok(Some(memory))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(TebakoError::new(
            format!(
                "cannot read the note witness memory {}: {e}",
                path.display()
            ),
            EX_TEBAKO_IO,
        )),
    }
}

// ------------------------------------------------------------- proof files

/// Parse a consistency-proof file: one canonical-base64 32-byte hash per
/// line (empty file = empty proof; trailing newline optional).
pub fn parse_proof_text(text: &str) -> Result<Vec<[u8; 32]>, TebakoError> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() {
            return Err(TebakoError::new(
                format!(
                    "consistency proof line {} is empty — a proof is one base64 hash per line",
                    index + 1
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        out.push(decode_hash32(
            line,
            &format!("consistency proof line {}", index + 1),
        )?);
    }
    Ok(out)
}

fn read_proof_file(path: &Path) -> Result<Vec<[u8; 32]>, TebakoError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        TebakoError::new(
            format!("cannot read the consistency proof {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )
    })?;
    parse_proof_text(&text)
}

/// Render a proof as the proof-file grammar: one base64 hash per line.
pub fn render_proof_lines(proof: &[[u8; 32]]) -> String {
    let mut out = String::new();
    for hash in proof {
        out.push_str(&B64.encode(hash));
        out.push('\n');
    }
    out
}

// ------------------------------------------------------------ head records

/// The head log's seq shape for a checkpoint note: at least one head and
/// `seq` must be 0..n-1 (the note's tree size is `seq + 1`, so a leading
/// gap would make the size a lie).
pub(crate) fn require_contiguous_from_zero(heads: &[Head]) -> Result<(), TebakoError> {
    if heads.is_empty() {
        return Err(TebakoError::new(
            "the log holds no heads — publish a snapshot before building a checkpoint note"
                .to_string(),
            EX_TEBAKO_LEDGER,
        ));
    }
    for (index, head) in heads.iter().enumerate() {
        if head.seq != index as u64 {
            return Err(TebakoError::new(
                format!(
                    "the log's head at line {} has seq {} — a checkpoint note's head-record tree needs seq 0, 1, 2, … (the note's size is seq + 1)",
                    head.line, head.seq
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- keygen

pub fn keygen_cli(
    name: &str,
    role_text: &str,
    algorithm_text: &str,
    out: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let role = NoteRole::parse(role_text)?;
    let algorithm = NoteAlgorithm::parse(algorithm_text)?;
    valid_note_name(name)?;
    let home = tebako_home()?;
    let path = match out {
        Some(path) => PathBuf::from(path),
        None => {
            let suffix = match algorithm {
                NoteAlgorithm::Ed25519 => String::new(),
                NoteAlgorithm::MlDsa44 => format!("-{}", algorithm.as_str()),
            };
            home.join("note-keys").join(format!(
                "{}-{}{suffix}.key",
                &sha256_hex(name.as_bytes())[..12],
                role.as_str()
            ))
        }
    };
    if path.exists() {
        return Err(TebakoError::new(
            format!(
                "{} already exists — refusing to overwrite a note key; pass a new --out <path>",
                path.display()
            ),
            EX_TEBAKO_IO,
        ));
    }
    let rng = SystemRandom::new();
    let mut seed = [0u8; 32];
    rng.fill(&mut seed).map_err(|_| {
        TebakoError::new(
            "the system RNG failed to generate a note key seed".to_string(),
            EX_TEBAKO_IO,
        )
    })?;
    let doc = NoteKeyFile {
        schema_version: 1,
        name: name.to_string(),
        role: role.as_str().to_string(),
        algorithm: Some(algorithm.as_str().to_string()),
        seed: B64.encode(seed),
    };
    let text = serde_norway::to_string(&doc).map_err(|e| {
        TebakoError::new(
            format!("cannot render the note key document: {e}"),
            EX_TEBAKO_IO,
        )
    })?;
    write_atomic(&path, text.as_bytes(), true)?;
    let key = NoteKey::with_algorithm(name, role, algorithm, seed)?;
    let vkey = key.vkey()?;
    let keyid = hex4(&vkey.keyid);
    if json {
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "path".to_string(),
                tebako_json::Value::String(path.display().to_string()),
            ),
            (
                "name".to_string(),
                tebako_json::Value::String(name.to_string()),
            ),
            (
                "role".to_string(),
                tebako_json::Value::String(role.as_str().to_string()),
            ),
            (
                "algorithm".to_string(),
                tebako_json::Value::String(algorithm.as_str().to_string()),
            ),
            (
                "signature_type".to_string(),
                tebako_json::Value::Number(key.signature_type.to_string()),
            ),
            ("keyid".to_string(), tebako_json::Value::String(keyid)),
            (
                "vkey".to_string(),
                tebako_json::Value::String(vkey.render()),
            ),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    Ok((
        format!(
            "wrote note key {} ({} {} {}): keyid {keyid}\nvkey: {}\n",
            path.display(),
            name,
            role.as_str(),
            algorithm.as_str(),
            vkey.render()
        ),
        0,
    ))
}

fn now_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .min(i64::MAX as u64)
}

// ------------------------------------------------------------------ note

/// `tebako registry log note <log> --key-file <path> [--out <path>] [--json]`:
/// publish the C2SP tlog-checkpoint signed note over the head-record tree.
pub fn note_cli(
    log: &str,
    key_file: &str,
    out: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let key = NoteKey::from_file(Path::new(key_file))?;
    if key.role != NoteRole::Log {
        return Err(TebakoError::new(
            format!(
                "`note` signs the checkpoint with a log-role key; '{}' is a cosigner key (role: cosigner, {})",
                key.name,
                key.algorithm.as_str()
            ),
            EX_USAGE,
        ));
    }
    let heads = read_heads(log)?;
    require_contiguous_from_zero(&heads)?;
    let leaves = head_record_leaves(&heads);
    let root = tree_root(&leaves);
    let size = heads.len() as u64;
    let note = build_checkpoint_note_at(&key, size, &root, now_timestamp())?;
    if let Some(path) = out {
        write_atomic(Path::new(path), note.as_bytes(), false)?;
    }
    let vkey = key.vkey()?;
    if json {
        let mut members = vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(log.to_string()),
            ),
            (
                "origin".to_string(),
                tebako_json::Value::String(key.name.clone()),
            ),
            (
                "size".to_string(),
                tebako_json::Value::Number(size.to_string()),
            ),
            (
                "root".to_string(),
                tebako_json::Value::String(B64.encode(root)),
            ),
            (
                "algorithm".to_string(),
                tebako_json::Value::String(key.algorithm.as_str().to_string()),
            ),
            (
                "signature_type".to_string(),
                tebako_json::Value::Number(key.signature_type.to_string()),
            ),
            (
                "keyid".to_string(),
                tebako_json::Value::String(hex4(&vkey.keyid)),
            ),
            (
                "vkey".to_string(),
                tebako_json::Value::String(vkey.render()),
            ),
            ("note".to_string(), tebako_json::Value::String(note.clone())),
        ];
        if let Some(path) = out {
            members.push((
                "path".to_string(),
                tebako_json::Value::String(path.to_string()),
            ));
        }
        return Ok((
            format!(
                "{}\n",
                tebako_json::to_string(&tebako_json::Value::Object(members))
            ),
            0,
        ));
    }
    match out {
        Some(path) => Ok((
            format!(
                "checkpoint note for {}: size {size}, root {} ({path})\n",
                key.name,
                B64.encode(root)
            ),
            0,
        )),
        // stdout is the artifact itself
        None => Ok((note, 0)),
    }
}

// --------------------------------------------------------- trusted vkeys

fn trusted_note_keys(home: &Path, cli_keys: &[String]) -> Result<Vec<Vkey>, TebakoError> {
    let mut keys: Vec<Vkey> = Vec::new();
    let mut push = |key: Vkey| {
        if !keys
            .iter()
            .any(|k| k.name == key.name && k.keyid == key.keyid && k.sig_type == key.sig_type)
        {
            keys.push(key);
        }
    };
    for text in cli_keys {
        push(Vkey::parse(text)?);
    }
    let dir = home.join("note-trust");
    match std::fs::read_dir(&dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| {
                    TebakoError::new(format!("cannot read {}: {e}", dir.display()), EX_TEBAKO_IO)
                })?;
                let path = entry.path();
                if !path.is_file() || !path.to_string_lossy().ends_with(".vkey") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).map_err(|e| {
                    TebakoError::new(
                        format!("cannot read the pinned note key {}: {e}", path.display()),
                        EX_TEBAKO_IO,
                    )
                })?;
                let key = Vkey::parse(text.trim()).map_err(|e| {
                    TebakoError::new(
                        format!(
                            "the pinned note key {} does not parse: {} — replace or remove the pin",
                            path.display(),
                            e.message
                        ),
                        EX_TEBAKO_TRUST,
                    )
                })?;
                push(key);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(TebakoError::new(
                format!("cannot read {}: {e}", dir.display()),
                EX_TEBAKO_IO,
            ))
        }
    }
    Ok(keys)
}

// ------------------------------------------------------------ verify-note

/// `tebako registry log verify-note <note> --log <log> [--key <vkey>]...
/// [--require-cosignatures <n>] [--json]`.
pub fn verify_note_cli(
    note_path: &str,
    log: &str,
    cli_keys: &[String],
    require_cosignatures: usize,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let home = tebako_home()?;
    let note_text = std::fs::read_to_string(note_path).map_err(|e| {
        TebakoError::new(
            format!("cannot read the note {note_path}: {e}"),
            EX_TEBAKO_IO,
        )
    })?;
    let note = CheckpointNote::parse(&note_text)?;
    let trusted = trusted_note_keys(&home, cli_keys)?;
    let verification = verify_note_signatures(&note, &trusted)?;

    let heads = read_heads(log)?;
    require_contiguous_from_zero(&heads)?;
    let log_root = head_record_root(&heads);
    let log_size = heads.len() as u64;
    if note.size != log_size || note.root != log_root {
        return Err(TebakoError::new(
            format!(
                "checkpoint note {} does not match the log {log}: the note says size {} root {}, the log holds {log_size} head(s) with head-record root {}",
                note.origin,
                note.size,
                note.root_b64(),
                B64.encode(log_root)
            ),
            EX_TEBAKO_LEDGER,
        ));
    }
    if verification.cosigners.len() < require_cosignatures {
        return Err(TebakoError::new(
            format!(
                "checkpoint {} (size {}) carries {} trusted cosignature(s); {require_cosignatures} required",
                note.origin,
                note.size,
                verification.cosigners.len()
            ),
            EX_TEBAKO_TRUST,
        ));
    }
    let log_signer = verification
        .log_signer
        .as_ref()
        .expect("verify_note_signatures guarantees a log signer");
    let cosigner_names: Vec<String> = verification
        .cosigners
        .iter()
        .map(|k| {
            format!(
                "{} ({}, {})",
                k.name,
                hex4(&k.keyid),
                sig_type_alg(k.sig_type)
            )
        })
        .collect();
    if json {
        let strings = |items: &[String]| {
            tebako_json::Value::Array(
                items
                    .iter()
                    .map(|s| tebako_json::Value::String(s.clone()))
                    .collect(),
            )
        };
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "note".to_string(),
                tebako_json::Value::String(note_path.to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(log.to_string()),
            ),
            (
                "origin".to_string(),
                tebako_json::Value::String(note.origin.clone()),
            ),
            (
                "size".to_string(),
                tebako_json::Value::Number(note.size.to_string()),
            ),
            (
                "root".to_string(),
                tebako_json::Value::String(note.root_b64()),
            ),
            (
                "log_signature".to_string(),
                tebako_json::Value::String("valid".to_string()),
            ),
            (
                "log_signer".to_string(),
                tebako_json::Value::String(log_signer.render()),
            ),
            (
                "log_signer_algorithm".to_string(),
                tebako_json::Value::String(sig_type_alg(log_signer.sig_type).to_string()),
            ),
            (
                "cosignatures".to_string(),
                tebako_json::Value::Number(verification.cosigners.len().to_string()),
            ),
            ("cosigners".to_string(), strings(&cosigner_names)),
            (
                "unknown_signatures".to_string(),
                tebako_json::Value::Number(verification.unknown.len().to_string()),
            ),
            ("log_matches".to_string(), tebako_json::Value::Bool(true)),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    let cosig_line = if cosigner_names.is_empty() {
        "cosignatures: 0 (none)".to_string()
    } else {
        format!(
            "cosignatures: {} ({})",
            cosigner_names.len(),
            cosigner_names.join(", ")
        )
    };
    let out = format!(
        "checkpoint {}: size {}, root {}\n  log signature: valid ({}, keyid {}, {})\n  {cosig_line}\n  the log matches the checkpoint\n",
        note.origin,
        note.size,
        note.root_b64(),
        log_signer.name,
        hex4(&log_signer.keyid),
        sig_type_alg(log_signer.sig_type),
    );
    Ok((out, 0))
}

// ----------------------------------------------------------- cosign-note

/// The outcome of the witness cosigning one checkpoint note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CosignOutcome {
    pub origin: String,
    pub size: u64,
    pub root: [u8; 32],
    pub cosigner: String,
    pub keyid: String,
    pub algorithm: &'static str,
    pub timestamp: u64,
    pub already: bool,
    pub proof_hashes: usize,
    pub memory_path: PathBuf,
    pub note: String,
}

fn origin_slug(origin: &str) -> String {
    sha256_hex(origin.as_bytes())[..12].to_string()
}

/// The witness side of a checkpoint note (spec 41 §8): verify the log's
/// signature, enforce the per-origin memory (consistent or direct
/// extension; split view, stale checkpoint refused), and append a C2SP
/// timestamped cosignature line — type 0x04 for an Ed25519 cosigner key,
/// type 0x06 for an ML-DSA-44 cosigner key.
pub fn cosign_note_in(
    note_input: &str,
    cosigner: &NoteKey,
    tlog_keys: &[Vkey],
    memory_path: &Path,
    proof: Option<&[[u8; 32]]>,
    timestamp: u64,
) -> Result<CosignOutcome, TebakoError> {
    if cosigner.role != NoteRole::Cosigner {
        return Err(TebakoError::new(
            format!(
                "a checkpoint cosigner key has role 'cosigner'; '{}' is a log key (role: log, {})",
                cosigner.name,
                cosigner.algorithm.as_str()
            ),
            EX_USAGE,
        ));
    }
    let note = CheckpointNote::parse(note_input)?;
    let verification = verify_note_signatures(&note, tlog_keys)?;
    let _log_signer = verification.log_signer.as_ref().ok_or_else(|| {
        TebakoError::new(
            format!(
                "the checkpoint origin '{}' is not signed by any supplied --tlog-key — the cosigner never cosigns an unverified checkpoint",
                note.origin
            ),
            EX_TEBAKO_TRUST,
        )
    })?;

    let cosigner_keyid = cosigner.keyid()?;
    let existing = note
        .signatures
        .iter()
        .find(|s| s.name == cosigner.name && s.keyid == cosigner_keyid);
    let (already, effective_timestamp) = match existing {
        Some(sig) => {
            let ts = cosignature_timestamp_and_valid(&note, cosigner, sig)?;
            (true, ts)
        }
        None => (false, timestamp),
    };

    let mut proof_hashes = 0usize;
    let memory = load_note_memory(memory_path)?;
    if let Some(mem) = &memory {
        if mem.origin != note.origin {
            return Err(TebakoError::new(
                format!(
                    "the note witness memory {} is for origin '{}', but the checkpoint is for '{}' — one memory file holds one origin",
                    memory_path.display(),
                    mem.origin,
                    note.origin
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        let old_root = decode_hash32(&mem.last_root, "the note witness memory's last_root")?;
        if note.size < mem.last_size {
            return Err(TebakoError::new(
                format!(
                    "STALE: the checkpoint is size {}, behind the witness memory's size {} for origin '{}' — a rollback is refused (spec 41 §8)",
                    note.size, mem.last_size, note.origin
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        if note.size == mem.last_size {
            if note.root != old_root {
                return Err(TebakoError::new(
                    format!(
                        "SPLIT VIEW: checkpoint size {} for origin '{}' has root {}, but the witness memory remembers root {} — the log is showing a conflicting history (spec 41 §8)",
                        note.size,
                        note.origin,
                        note.root_b64(),
                        mem.last_root
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
        } else {
            let Some(proof) = proof else {
                return Err(TebakoError::new(
                    format!(
                        "a consistency proof is required to advance origin '{}' from size {} to size {} — produce one with `tebako registry log consistency-proof <log> --from {} --to {}` and pass --proof <path>",
                        note.origin, mem.last_size, note.size, mem.last_size, note.size
                    ),
                    EX_USAGE,
                ));
            };
            proof_hashes = proof.len();
            verify_consistency(
                mem.last_size as usize,
                note.size as usize,
                &old_root,
                &note.root,
                proof,
            )?;
        }
    }

    let mut out_note = note.clone();
    if !already {
        out_note
            .signatures
            .push(cosigner.cosign_checkpoint(&note, timestamp)?);
    }
    let rendered = if already {
        note_input.to_string()
    } else {
        out_note.render()
    };

    let record = NoteWitnessMemory {
        schema_version: 1,
        origin: note.origin.clone(),
        last_size: note.size,
        last_root: note.root_b64(),
        keyid: hex4(&cosigner_keyid),
    };
    if memory.as_ref() != Some(&record) {
        let text = serde_norway::to_string(&record).map_err(|e| {
            TebakoError::new(
                format!("cannot render the note witness memory: {e}"),
                EX_TEBAKO_IO,
            )
        })?;
        write_atomic(memory_path, text.as_bytes(), true)?;
    }

    Ok(CosignOutcome {
        origin: note.origin.clone(),
        size: note.size,
        root: note.root,
        cosigner: cosigner.name.clone(),
        keyid: hex4(&cosigner_keyid),
        algorithm: cosigner.algorithm.as_str(),
        timestamp: effective_timestamp,
        already,
        proof_hashes,
        memory_path: memory_path.to_path_buf(),
        note: rendered,
    })
}

/// `tebako registry log cosign-note <note> --key-file <path> --tlog-key <vkey>
/// [--memory <path>] [--proof <path>] [--out <path>] [--json]`.
pub fn cosign_note_cli(
    note_path: &str,
    key_file: &str,
    tlog_key_args: &[String],
    memory_path: Option<&str>,
    proof_path: Option<&str>,
    out: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    if tlog_key_args.is_empty() {
        return Err(TebakoError::new(
            "cosign-note needs the log's vkey: --tlog-key <vkey>".to_string(),
            EX_USAGE,
        ));
    }
    let home = tebako_home()?;
    let note_input = std::fs::read_to_string(note_path).map_err(|e| {
        TebakoError::new(
            format!("cannot read the note {note_path}: {e}"),
            EX_TEBAKO_IO,
        )
    })?;
    let cosigner = NoteKey::from_file(Path::new(key_file))?;
    let tlog_keys: Vec<Vkey> = tlog_key_args
        .iter()
        .map(|k| Vkey::parse(k))
        .collect::<Result<_, _>>()?;
    let note = CheckpointNote::parse(&note_input)?;
    let memory_file = match memory_path {
        Some(path) => PathBuf::from(path),
        None => home
            .join("note-witness")
            .join(format!("{}.yaml", origin_slug(&note.origin))),
    };
    let proof = match proof_path {
        Some(path) => Some(read_proof_file(Path::new(path))?),
        None => None,
    };
    let outcome = cosign_note_in(
        &note_input,
        &cosigner,
        &tlog_keys,
        &memory_file,
        proof.as_deref(),
        now_timestamp(),
    )?;
    if let Some(path) = out {
        write_atomic(Path::new(path), outcome.note.as_bytes(), false)?;
    }
    if json {
        let mut members = vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "origin".to_string(),
                tebako_json::Value::String(outcome.origin.clone()),
            ),
            (
                "size".to_string(),
                tebako_json::Value::Number(outcome.size.to_string()),
            ),
            (
                "root".to_string(),
                tebako_json::Value::String(B64.encode(outcome.root)),
            ),
            (
                "cosigner".to_string(),
                tebako_json::Value::String(outcome.cosigner.clone()),
            ),
            (
                "keyid".to_string(),
                tebako_json::Value::String(outcome.keyid.clone()),
            ),
            (
                "algorithm".to_string(),
                tebako_json::Value::String(outcome.algorithm.to_string()),
            ),
            (
                "timestamp".to_string(),
                tebako_json::Value::Number(outcome.timestamp.to_string()),
            ),
            (
                "already_cosigned".to_string(),
                tebako_json::Value::Bool(outcome.already),
            ),
            (
                "consistency_proof_hashes".to_string(),
                tebako_json::Value::Number(outcome.proof_hashes.to_string()),
            ),
            (
                "memory".to_string(),
                tebako_json::Value::String(outcome.memory_path.display().to_string()),
            ),
            (
                "note".to_string(),
                tebako_json::Value::String(outcome.note.clone()),
            ),
        ];
        if let Some(path) = out {
            members.push((
                "path".to_string(),
                tebako_json::Value::String(path.to_string()),
            ));
        }
        return Ok((
            format!(
                "{}\n",
                tebako_json::to_string(&tebako_json::Value::Object(members))
            ),
            0,
        ));
    }
    if out.is_none() {
        return Ok((outcome.note, 0));
    }
    let verb = if outcome.already {
        "already cosigned"
    } else {
        "cosigned"
    };
    Ok((
        format!(
            "checkpoint {} (size {}, root {}): {verb} by {} ({}, {}) at {}\n",
            outcome.origin,
            outcome.size,
            B64.encode(outcome.root),
            outcome.cosigner,
            outcome.keyid,
            outcome.algorithm,
            outcome.timestamp
        ),
        0,
    ))
}

// ---------------------------------------------------- consistency proof

/// `tebako registry log consistency-proof <log> --from <m> --to <n>
/// [--old-root <base64>] [--new-root <base64>] [--out <path>] [--json]`.
pub fn consistency_proof_cli(
    log: &str,
    from: usize,
    to: usize,
    old_root: Option<&str>,
    new_root: Option<&str>,
    out: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let heads = read_heads(log)?;
    require_contiguous_from_zero(&heads)?;
    let leaves = head_record_leaves(&heads);
    let proof = consistency_proof(&leaves, from, to)?;
    let mut verified: Option<bool> = None;
    match (old_root, new_root) {
        (Some(o), Some(n)) => {
            let old = decode_hash32(o, "--old-root")?;
            let new = decode_hash32(n, "--new-root")?;
            if from == 0 && old != crate::registry_log::empty_tree_root() {
                return Err(TebakoError::new(
                    format!(
                        "--old-root {} is not the defined empty-tree root for size 0",
                        B64.encode(crate::registry_log::empty_tree_root())
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            verify_consistency(from, to, &old, &new, &proof)?;
            verified = Some(true);
        }
        (None, None) => {}
        _ => {
            return Err(TebakoError::new(
                "consistency-proof takes --old-root and --new-root together or neither".to_string(),
                EX_USAGE,
            ))
        }
    }
    let lines = render_proof_lines(&proof);
    if let Some(path) = out {
        write_atomic(Path::new(path), lines.as_bytes(), false)?;
    }
    if json {
        let mut members = vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(log.to_string()),
            ),
            (
                "from".to_string(),
                tebako_json::Value::Number(from.to_string()),
            ),
            ("to".to_string(), tebako_json::Value::Number(to.to_string())),
            (
                "proof".to_string(),
                tebako_json::Value::Array(
                    proof
                        .iter()
                        .map(|h| tebako_json::Value::String(B64.encode(h)))
                        .collect(),
                ),
            ),
            (
                "count".to_string(),
                tebako_json::Value::Number(proof.len().to_string()),
            ),
        ];
        if let Some(path) = out {
            members.push((
                "path".to_string(),
                tebako_json::Value::String(path.to_string()),
            ));
        }
        if let Some(ok) = verified {
            members.push(("verified".to_string(), tebako_json::Value::Bool(ok)));
        }
        return Ok((
            format!(
                "{}\n",
                tebako_json::to_string(&tebako_json::Value::Object(members))
            ),
            0,
        ));
    }
    match out {
        Some(path) => Ok((
            format!(
                "consistency proof from size {from} to size {to}: {} hash(es) ({path})\n",
                proof.len()
            ),
            0,
        )),
        None => Ok((lines, 0)),
    }
}

// ------------------------------------------------------------- trust-note

/// `tebako registry log trust-note <vkey>`: pin a C2SP verifier key under
/// `$TEBAKO_HOME/note-trust/` (idempotent; never overwrites a different
/// key at the same pin path).
pub fn trust_note_cli(vkey_text: &str, json: bool) -> Result<(String, i32), TebakoError> {
    let key = Vkey::parse(vkey_text)?;
    let home = tebako_home()?;
    let dir = home.join("note-trust");
    let name_hash = sha256_hex(key.name.as_bytes());
    let path = dir.join(format!("{}-{}.vkey", &name_hash[..8], hex4(&key.keyid)));
    let rendered = key.render();
    let already = match std::fs::read_to_string(&path) {
        Ok(existing) if existing.trim() == rendered => true,
        Ok(_) => {
            return Err(TebakoError::new(
                format!(
                    "a different note key is pinned at {} — remove it before pinning '{}'",
                    path.display(),
                    rendered
                ),
                EX_TEBAKO_TRUST,
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => {
            return Err(TebakoError::new(
                format!("cannot read the pinned note key {}: {e}", path.display()),
                EX_TEBAKO_IO,
            ))
        }
    };
    if !already {
        write_atomic(&path, format!("{rendered}\n").as_bytes(), false)?;
    }
    if json {
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "name".to_string(),
                tebako_json::Value::String(key.name.clone()),
            ),
            (
                "keyid".to_string(),
                tebako_json::Value::String(hex4(&key.keyid)),
            ),
            ("vkey".to_string(), tebako_json::Value::String(rendered)),
            (
                "path".to_string(),
                tebako_json::Value::String(path.display().to_string()),
            ),
            (
                "already_trusted".to_string(),
                tebako_json::Value::Bool(already),
            ),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    Ok((
        format!(
            "{} note key {} ({}) at {}\n",
            if already { "already trusted" } else { "pinned" },
            key.name,
            hex4(&key.keyid),
            path.display()
        ),
        0,
    ))
}

fn tebako_home() -> Result<PathBuf, TebakoError> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    tebako_shim::tebako_home(&env).map_err(|e| TebakoError::new(e.message, i32::from(e.code)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed_seed(tag: u8) -> [u8; 32] {
        [tag; 32]
    }

    fn log_key() -> NoteKey {
        NoteKey::new("example.com/registry-log", NoteRole::Log, fixed_seed(1)).unwrap()
    }

    fn cosigner_key() -> NoteKey {
        NoteKey::new("example.com/witness", NoteRole::Cosigner, fixed_seed(2)).unwrap()
    }

    fn vkeys_for(keys: &[&NoteKey]) -> Vec<Vkey> {
        keys.iter().map(|k| k.vkey().unwrap()).collect()
    }

    #[test]
    fn the_c2sp_signed_note_example_verifies() {
        // The worked example from c2sp.org/signed-note: our vkey parse
        // (key id derivation) and Ed25519 verification must accept it.
        let vkey =
            Vkey::parse("example.com/foo+530d903a+AekyeRrm56hApGFkyQR4ZCbV54Id2LKaANYcrnKv3U2k")
                .expect("the C2SP example vkey parses");
        assert_eq!(hex4(&vkey.keyid), "530d903a");
        assert_eq!(vkey.sig_type, SIG_TYPE_ED25519);
        let note_text = "This is an example message.\n";
        let raw = decode_b64(
            "Uw2QOkn8srV1yJGh2VYRlL1Tnagv1YEq6TfXppzi2ONncAlTgK7Ztg1ERYNZXsYjOBH3mFXmRKuwHjG1Yu72IneyaQM=",
        )
        .unwrap();
        assert_eq!(raw.len(), 4 + 64);
        assert_eq!(&raw[..4], &vkey.keyid);
        assert!(verify_ed25519(
            &vkey.pubkey,
            note_text.as_bytes(),
            &raw[4..]
        ));
        // A one-byte edit breaks it.
        assert!(!verify_ed25519(
            &vkey.pubkey,
            "This is an example message!\n".as_bytes(),
            &raw[4..]
        ));
    }

    #[test]
    fn vkey_grammar_is_strict() {
        let key = log_key();
        let vkey = key.vkey().unwrap();
        let rendered = vkey.render();
        assert_eq!(Vkey::parse(&rendered).unwrap(), vkey);
        // Wrong key id.
        let bad_id = rendered.replacen(&hex4(&vkey.keyid), "00000000", 1);
        let err = Vkey::parse(&bad_id).unwrap_err();
        assert!(err.message.contains("hash to"), "{}", err.message);
        // Bad signature type byte.
        let mut raw = vec![0x05u8];
        raw.extend_from_slice(&vkey.pubkey);
        let bad_type = format!("{}+{}+{}", key.name, hex4(&vkey.keyid), B64.encode(&raw));
        let err = Vkey::parse(&bad_type).unwrap_err();
        assert!(err.message.contains("signature type"), "{}", err.message);
        // Two '+' parts is not a vkey.
        assert!(Vkey::parse("a+b").is_err());
        // Non-canonical base64 in the key blob.
        let non_canonical = format!(
            "{}+{}+{}",
            key.name,
            hex4(&vkey.keyid),
            B64.encode([vkey.sig_type])
        );
        assert!(Vkey::parse(&non_canonical).is_err());
    }

    #[test]
    fn note_names_follow_the_c2sp_grammar() {
        assert!(valid_note_name("example.com/registry-log").is_ok());
        assert!(valid_note_name("").is_err());
        assert!(valid_note_name("has space").is_err());
        assert!(valid_note_name("has+plus").is_err());
        assert!(valid_note_name("has\ttab").is_err());
        assert!(valid_note_name(&"a".repeat(256)).is_err());
    }

    #[test]
    fn a_signed_checkpoint_note_round_trips_and_tampering_is_named() {
        let key = log_key();
        let root = [7u8; 32];
        let note_text = build_checkpoint_note(&key, 3, &root).unwrap();
        let note = CheckpointNote::parse(&note_text).expect("the note parses");
        assert_eq!(note.origin, key.name);
        assert_eq!(note.size, 3);
        assert_eq!(note.root, root);
        assert_eq!(note.signatures.len(), 1);
        assert_eq!(note.render(), note_text);
        let verification = verify_note_signatures(&note, &vkeys_for(&[&key])).unwrap();
        assert_eq!(verification.log_signer.unwrap().name, key.name);
        assert!(verification.cosigners.is_empty());

        // An edit after signing breaks the signature: 71, named.
        let tampered = note_text.replace("\n3\n", "\n4\n");
        let tampered_note = CheckpointNote::parse(&tampered).unwrap();
        let err = verify_note_signatures(&tampered_note, &vkeys_for(&[&key])).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(err.message.contains("does not validate"), "{}", err.message);

        // A note signed by a key nobody trusts is unknown-key: 72.
        let untrusted = verify_note_signatures(&note, &vkeys_for(&[&cosigner_key()])).unwrap_err();
        assert_eq!(untrusted.code, EX_TEBAKO_TRUST);
        assert!(
            untrusted.message.contains("no trusted log key"),
            "{}",
            untrusted.message
        );
    }

    #[test]
    fn note_parsing_rejects_malformed_notes() {
        let key = log_key();
        let good = build_checkpoint_note(&key, 1, &[3u8; 32]).unwrap();
        assert!(CheckpointNote::parse(&good).is_ok());
        // No trailing newline.
        assert!(CheckpointNote::parse(good.trim_end_matches('\n')).is_err());
        // Control character in the text.
        let with_ctrl = good.replace("example.com/registry-log", "example.com/registry\x07log");
        assert!(CheckpointNote::parse(&with_ctrl).is_err());
        // No separator blank line.
        let no_sep = good.replacen("\n\n", "\n", 1);
        assert!(CheckpointNote::parse(&no_sep).is_err());
        // Leading-zero size.
        let mut no_lead = good.replace("\n1\n", "\n01\n");
        if no_lead == good {
            no_lead = "example.com/registry-log\n01\n7wAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n\n— example.com/registry-log AAAAAA==\n".to_string();
        }
        assert!(CheckpointNote::parse(&no_lead).is_err());
        // Only two checkpoint lines (no root).
        let two_lines =
            "example.com/registry-log\n1\n\n— example.com/registry-log AAAAAA==\n".to_string();
        assert!(CheckpointNote::parse(&two_lines).is_err());
        // A signature line without the em-dash prefix.
        let bad_line = good.replace('\u{2014}', "-");
        assert!(CheckpointNote::parse(&bad_line).is_err());
        // Duplicate (name, key id) signature line.
        let sig_line = good.lines().last().unwrap();
        let dup = format!("{good}{sig_line}\n");
        let err = CheckpointNote::parse(&dup).unwrap_err();
        assert!(
            err.message.contains("two signature lines"),
            "{}",
            err.message
        );
        // A note with no signature lines.
        let no_sig = format!(
            "{}\n",
            "example.com/registry-log\n1\n7wAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        );
        assert!(CheckpointNote::parse(&no_sig).is_err());
    }

    #[test]
    fn a_cosignature_verifies_and_is_timestamped_over_the_checkpoint() {
        let log = log_key();
        let cosigner = cosigner_key();
        let root = [9u8; 32];
        let note_text = build_checkpoint_note(&log, 5, &root).unwrap();
        let dir =
            std::env::temp_dir().join(format!("tebako-note-unit-cosig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.yaml");
        let outcome = cosign_note_in(
            &note_text,
            &cosigner,
            &vkeys_for(&[&log]),
            &memory,
            None,
            1_761_000_000,
        )
        .expect("TOFU cosign");
        assert!(!outcome.already);
        assert_eq!(outcome.size, 5);
        assert_eq!(outcome.timestamp, 1_761_000_000);
        let note = CheckpointNote::parse(&outcome.note).unwrap();
        assert_eq!(note.signatures.len(), 2);
        let verification = verify_note_signatures(&note, &vkeys_for(&[&log, &cosigner])).unwrap();
        assert_eq!(verification.cosigners.len(), 1);
        assert_eq!(verification.cosigners[0].name, cosigner.name);
        let mem = load_note_memory(&memory).unwrap().expect("memory written");
        assert_eq!(mem.origin, log.name);
        assert_eq!(mem.last_size, 5);
        assert_eq!(mem.last_root, B64.encode(root));
        assert_eq!(mem.keyid, hex4(&cosigner.keyid().unwrap()));

        // The timestamp is covered by the signature: flipping a byte of the
        // cosignature value fails verification.
        let mut tampered = note.clone();
        let last = tampered.signatures.len() - 1;
        tampered.signatures[last].value[7] ^= 1;
        let rendered = tampered.render();
        let reparsed = CheckpointNote::parse(&rendered).unwrap();
        let err = verify_note_signatures(&reparsed, &vkeys_for(&[&log, &cosigner])).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(err.message.contains("cosignature"), "{}", err.message);

        // Idempotent re-run: already cosigned, note unchanged, memory unchanged.
        let again = cosign_note_in(
            &outcome.note,
            &cosigner,
            &vkeys_for(&[&log]),
            &memory,
            None,
            1_761_000_100,
        )
        .unwrap();
        assert!(again.already);
        assert_eq!(again.note, outcome.note);
        assert_eq!(again.timestamp, 1_761_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_witness_memory_refuses_split_views_stale_and_unproved_extensions() {
        let log = log_key();
        let cosigner = cosigner_key();
        let dir =
            std::env::temp_dir().join(format!("tebako-note-unit-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.yaml");
        let tlogs = vkeys_for(&[&log]);

        // Three append-only head payloads: the head-record tree sizes 2, 3.
        let leaves: Vec<&[u8]> = vec![
            b"head-0-payload\n",
            b"head-1-payload\n",
            b"head-2-payload\n",
        ];
        let root2 = tree_root(&leaves[..2]);
        let root3 = tree_root(&leaves);

        let note2 = build_checkpoint_note(&log, 2, &root2).unwrap();
        cosign_note_in(&note2, &cosigner, &tlogs, &memory, None, 10).expect("cosign size 2");

        // Same size, different root: SPLIT VIEW.
        let note2_other = build_checkpoint_note(&log, 2, &[8u8; 32]).unwrap();
        let err = cosign_note_in(&note2_other, &cosigner, &tlogs, &memory, None, 11)
            .expect_err("split view must be refused");
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("SPLIT VIEW"), "{}", err.message);

        // Smaller size: STALE.
        let note1 = build_checkpoint_note(&log, 1, &tree_root(&leaves[..1])).unwrap();
        let err = cosign_note_in(&note1, &cosigner, &tlogs, &memory, None, 12)
            .expect_err("stale must be refused");
        assert!(err.message.contains("STALE"), "{}", err.message);

        // Bigger size without a proof: usage (64).
        let note3 = build_checkpoint_note(&log, 3, &root3).unwrap();
        let err = cosign_note_in(&note3, &cosigner, &tlogs, &memory, None, 13)
            .expect_err("a proof is required");
        assert_eq!(err.code, EX_USAGE);
        assert!(
            err.message.contains("consistency proof is required"),
            "{}",
            err.message
        );

        // Wrong proof: ledger (80).
        let bad_proof = consistency_proof(&leaves, 2, 3).unwrap();
        let mut bad = bad_proof.clone();
        bad[0][0] ^= 1;
        let err = cosign_note_in(&note3, &cosigner, &tlogs, &memory, Some(&bad), 14)
            .expect_err("a wrong proof must be refused");
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("does not rebuild"), "{}", err.message);

        // The real proof advances the memory to size 3.
        let good_proof = consistency_proof(&leaves, 2, 3).unwrap();
        let outcome = cosign_note_in(&note3, &cosigner, &tlogs, &memory, Some(&good_proof), 15)
            .expect("a consistent extension cosigns");
        assert_eq!(outcome.proof_hashes, good_proof.len());
        let mem = load_note_memory(&memory).unwrap().unwrap();
        assert_eq!(mem.last_size, 3);
        assert_eq!(mem.last_root, B64.encode(root3));
        let note = CheckpointNote::parse(&outcome.note).unwrap();
        let verification = verify_note_signatures(&note, &vkeys_for(&[&log, &cosigner])).unwrap();
        assert_eq!(verification.cosigners.len(), 1);

        // A log key offered as the cosigner key is refused.
        let err = cosign_note_in(&note3, &log, &tlogs, &memory, Some(&good_proof), 16)
            .expect_err("a log key cannot cosign");
        assert_eq!(err.code, EX_USAGE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checkpoint_extensions_are_signed_and_bad_ones_rejected() {
        let log = log_key();
        let cosigner = cosigner_key();
        let root = [4u8; 32];
        let root_b64 = B64.encode(root);
        let text = format!("{}\n1\n{root_b64}\nextension=1\n", log.name);
        let sig = sign_note_text(&log, &text).unwrap();
        let note_text = format!("{text}\n{}", render_signature_line(&sig));
        let note = CheckpointNote::parse(&note_text).expect("extension line parses");
        assert_eq!(note.extensions, vec!["extension=1".to_string()]);
        // The tlog-checkpoint example-style log signature covers the note text.
        let verification = verify_note_signatures(&note, &vkeys_for(&[&log])).unwrap();
        assert!(verification.log_signer.is_some());
        // A cosignature covers the extension lines too.
        let dir = std::env::temp_dir().join(format!("tebako-note-unit-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.yaml");
        let outcome =
            cosign_note_in(&note_text, &cosigner, &vkeys_for(&[&log]), &memory, None, 5).unwrap();
        let reparsed = CheckpointNote::parse(&outcome.note).unwrap();
        let verification =
            verify_note_signatures(&reparsed, &vkeys_for(&[&log, &cosigner])).unwrap();
        assert_eq!(verification.cosigners.len(), 1);
        // An empty extension line is not a valid checkpoint.
        let bad = format!("{text}\n\n{}", render_signature_line(&sig));
        assert!(CheckpointNote::parse(&bad).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn note_keys_load_from_their_documented_yaml() {
        let dir = std::env::temp_dir().join(format!("tebako-note-unit-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note-key.yaml");
        let doc = NoteKeyFile {
            schema_version: 1,
            name: "example.com/registry-log".to_string(),
            role: "log".to_string(),
            algorithm: None,
            seed: B64.encode([5u8; 32]),
        };
        std::fs::write(&path, serde_norway::to_string(&doc).unwrap()).unwrap();
        let key = NoteKey::from_file(&path).expect("the key file loads");
        assert_eq!(key.name, "example.com/registry-log");
        assert_eq!(key.role, NoteRole::Log);
        assert_eq!(key.algorithm, NoteAlgorithm::Ed25519);
        assert_eq!(key.signature_type, SIG_TYPE_ED25519);
        let same = NoteKey::new("example.com/registry-log", NoteRole::Log, [5u8; 32]).unwrap();
        assert_eq!(key.vkey().unwrap(), same.vkey().unwrap());

        // The pre-algorithm YAML spelling (no `algorithm:` line) loads as
        // Ed25519; an explicit ml-dsa-44 key loads as type 0x06.
        let legacy = dir.join("legacy.yaml");
        std::fs::write(
            &legacy,
            format!(
                "schema_version: 1\nname: example.com/legacy\nrole: cosigner\nseed: {}\n",
                B64.encode([7u8; 32])
            ),
        )
        .unwrap();
        let legacy_key = NoteKey::from_file(&legacy).expect("a legacy key file loads");
        assert_eq!(legacy_key.algorithm, NoteAlgorithm::Ed25519);
        assert_eq!(legacy_key.signature_type, SIG_TYPE_ED25519_COSIG);

        let mldsa = dir.join("mldsa.yaml");
        let mldsa_doc = NoteKeyFile {
            schema_version: 1,
            name: "example.com/witness".to_string(),
            role: "cosigner".to_string(),
            algorithm: Some("ml-dsa-44".to_string()),
            seed: B64.encode(fixed_seed(9)),
        };
        std::fs::write(&mldsa, serde_norway::to_string(&mldsa_doc).unwrap()).unwrap();
        let mldsa_key = NoteKey::from_file(&mldsa).expect("the ML-DSA-44 key file loads");
        assert_eq!(mldsa_key.algorithm, NoteAlgorithm::MlDsa44);
        assert_eq!(mldsa_key.signature_type, SIG_TYPE_ML_DSA_44_COSIG);
        assert_eq!(
            mldsa_key.public_key().unwrap().len(),
            ML_DSA_44_PUBLIC_KEY_LEN
        );
        // The serialized file names the algorithm explicitly.
        let rendered = std::fs::read_to_string(&mldsa).unwrap();
        assert!(rendered.contains("algorithm: ml-dsa-44"), "{rendered}");

        // An unknown algorithm is a named refusal (64).
        let unknown = dir.join("unknown.yaml");
        std::fs::write(
            &unknown,
            "schema_version: 1\nname: example.com/x\nrole: log\nalgorithm: dilithium2\nseed: AAAA\n",
        )
        .unwrap();
        let err = NoteKey::from_file(&unknown).unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(
            err.message.contains("unknown note key algorithm"),
            "{}",
            err.message
        );

        // Bad seed length is named.
        let bad = dir.join("bad.yaml");
        std::fs::write(
            &bad,
            "schema_version: 1\nname: example.com/x\nrole: log\nseed: AAAA\n",
        )
        .unwrap();
        let err = NoteKey::from_file(&bad).unwrap_err();
        assert!(err.message.contains("seed is 3 byte"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------- C2SP type 0x06

    fn fixture_field(name: &str) -> String {
        let fixture = include_str!("../tests/fixtures/registry-log/mldsa44-c2sp-vector.txt");
        fixture
            .lines()
            .filter(|line| !line.starts_with('#'))
            .find_map(|line| {
                let (key, value) = line.split_once(" = ")?;
                (key == name).then(|| value.to_string())
            })
            .unwrap_or_else(|| panic!("the C2SP ML-DSA-44 vector has no '{name}' field"))
    }

    fn hex_decode(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn cosigner_key_mldsa44(seed_tag: u8) -> NoteKey {
        NoteKey::with_algorithm(
            "example.com/witness",
            NoteRole::Cosigner,
            NoteAlgorithm::MlDsa44,
            fixed_seed(seed_tag),
        )
        .unwrap()
    }

    fn log_key_mldsa44(seed_tag: u8) -> NoteKey {
        NoteKey::with_algorithm(
            "example.com/registry-log",
            NoteRole::Log,
            NoteAlgorithm::MlDsa44,
            fixed_seed(seed_tag),
        )
        .unwrap()
    }

    #[test]
    fn mldsa44_c2sp_vector_from_the_go_reference_round_trips() {
        // The vector fixture was produced by Go 1.27.4's standard-library
        // crypto/mldsa over the C2SP `CosignedSubtree` message (see the
        // fixture header). Every derived value here must match it exactly:
        // the FIPS 204 keygen, the key id derivation, the vkey rendering,
        // the message encoding and the deterministic signature bytes.
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&hex_decode(&fixture_field("seed_hex")));
        let key = NoteKey::with_algorithm(
            &fixture_field("name"),
            NoteRole::Log,
            NoteAlgorithm::MlDsa44,
            seed,
        )
        .unwrap();
        assert_eq!(key.signature_type, SIG_TYPE_ML_DSA_44_COSIG);

        let pubkey = key.public_key().unwrap();
        assert_eq!(pubkey.len(), ML_DSA_44_PUBLIC_KEY_LEN);
        assert_eq!(sha256_hex(&pubkey), fixture_field("pub_sha256"));

        // Key id = SHA-256(name || "\n" || 0x06 || public key)[:4], derived
        // independently of keyid_for here.
        let mut d = Sha256::new();
        d.update(fixture_field("name").as_bytes());
        d.update(b"\n");
        d.update([SIG_TYPE_ML_DSA_44_COSIG]);
        d.update(&pubkey);
        let digest = d.finalize();
        assert_eq!(
            hex4(&[digest[0], digest[1], digest[2], digest[3]]),
            fixture_field("keyid")
        );

        let vkey = key.vkey().unwrap();
        assert_eq!(vkey.sig_type, SIG_TYPE_ML_DSA_44_COSIG);
        assert_eq!(vkey.render(), fixture_field("vkey"));
        assert_eq!(Vkey::parse(&fixture_field("vkey")).unwrap(), vkey);

        let size: u64 = fixture_field("size").parse().unwrap();
        let timestamp: u64 = fixture_field("timestamp").parse().unwrap();
        let root_bytes = decode_b64(&fixture_field("root_b64")).unwrap();
        let mut root = [0u8; 32];
        root.copy_from_slice(&root_bytes);

        // CosignedSubtree message: label || len||name || ts || len||origin
        // || start(0) || end(size) || hash.
        let message = ml_dsa44_cosignature_message(
            &key.name,
            timestamp,
            &fixture_field("origin"),
            size,
            &root,
        )
        .unwrap();
        assert_eq!(
            message
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            fixture_field("msg_hex")
        );

        let note = CheckpointNote {
            origin: fixture_field("origin"),
            size,
            root,
            extensions: Vec::new(),
            text: format!(
                "{}\n{size}\n{}\n",
                fixture_field("origin"),
                fixture_field("root_b64")
            ),
            signatures: Vec::new(),
        };
        let line = key.cosign_checkpoint(&note, timestamp).unwrap();
        assert_eq!(line.value.len(), ML_DSA_44_COSIGNATURE_LEN);
        assert_eq!(
            line.value,
            decode_b64(&fixture_field("value_b64")).unwrap(),
            "the deterministic FIPS 204 signature must match the Go reference byte-for-byte"
        );

        // The Go-signed note verifies as the log's own type-0x06 signature
        // (cosigner name = origin).
        let note_text = format!(
            "{}\n{}",
            note.text,
            render_signature_line(&NoteSignatureLine {
                name: key.name.clone(),
                keyid: vkey.keyid,
                value: decode_b64(&fixture_field("value_b64")).unwrap(),
            })
        );
        let parsed = CheckpointNote::parse(&note_text).expect("the vector note parses");
        let verification = verify_note_signatures(&parsed, std::slice::from_ref(&vkey)).unwrap();
        let signer = verification
            .log_signer
            .expect("type 0x06 authenticates the log");
        assert_eq!(signer.sig_type, SIG_TYPE_ML_DSA_44_COSIG);
        assert!(verification.cosigners.is_empty());
        assert!(verification.unknown.is_empty());

        // A hedged (randomized) FIPS 204 signature — Go's default Sign
        // variant, which the C2SP Go reference note package emits — must
        // verify as well: ML-DSA validation is variant-agnostic.
        let hedged = decode_b64(&fixture_field("hedged_value_b64")).unwrap();
        assert_eq!(hedged.len(), ML_DSA_44_COSIGNATURE_LEN);
        assert_ne!(hedged, decode_b64(&fixture_field("value_b64")).unwrap());
        assert_eq!(
            verify_ml_dsa44_cosignature(&note, &key.name, &vkey.pubkey, &hedged).unwrap(),
            timestamp
        );
    }

    #[test]
    fn mldsa44_cosignature_verifies_and_tampering_is_named() {
        let log = log_key();
        let cosigner = cosigner_key_mldsa44(3);
        let root = [9u8; 32];
        let note_text = build_checkpoint_note(&log, 5, &root).unwrap();
        let dir = std::env::temp_dir().join(format!(
            "tebako-note-unit-mldsa-cosig-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.yaml");

        let outcome = cosign_note_in(
            &note_text,
            &cosigner,
            &vkeys_for(&[&log]),
            &memory,
            None,
            1_761_000_000,
        )
        .expect("TOFU ML-DSA-44 cosign");
        assert!(!outcome.already);
        assert_eq!(outcome.algorithm, "ml-dsa-44");
        assert_eq!(outcome.timestamp, 1_761_000_000);
        let note = CheckpointNote::parse(&outcome.note).unwrap();
        assert_eq!(note.signatures.len(), 2);
        assert_eq!(note.signatures[1].value.len(), ML_DSA_44_COSIGNATURE_LEN);
        assert_eq!(note.signatures[1].keyid, cosigner.keyid().unwrap());

        let trusted = vkeys_for(&[&log, &cosigner]);
        let verification = verify_note_signatures(&note, &trusted).unwrap();
        assert_eq!(verification.log_signer.unwrap().sig_type, SIG_TYPE_ED25519);
        assert_eq!(verification.cosigners.len(), 1);
        assert_eq!(verification.cosigners[0].sig_type, SIG_TYPE_ML_DSA_44_COSIG);
        assert_eq!(verification.cosigners[0].name, cosigner.name);

        // Idempotent re-run: already cosigned, note unchanged.
        let again = cosign_note_in(
            &outcome.note,
            &cosigner,
            &vkeys_for(&[&log]),
            &memory,
            None,
            1_761_000_100,
        )
        .unwrap();
        assert!(again.already);
        assert_eq!(again.note, outcome.note);
        assert_eq!(again.timestamp, 1_761_000_000);

        // A flipped signature byte fails named in the signature class.
        let mut tampered = note.clone();
        let last = tampered.signatures.len() - 1;
        let sig_len = tampered.signatures[last].value.len();
        tampered.signatures[last].value[sig_len - 1] ^= 1;
        let reparsed = CheckpointNote::parse(&tampered.render()).unwrap();
        let err = verify_note_signatures(&reparsed, &trusted).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(
            err.message.contains("ML-DSA-44 checkpoint cosignature"),
            "{}",
            err.message
        );
        assert!(err.message.contains("does not validate"), "{}", err.message);

        // A flipped timestamp byte is covered by the signature too.
        let mut ts_tampered = note.clone();
        ts_tampered.signatures[last].value[7] ^= 1;
        let reparsed = CheckpointNote::parse(&ts_tampered.render()).unwrap();
        let err = verify_note_signatures(&reparsed, &trusted).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(err.message.contains("does not validate"), "{}", err.message);

        // Wrong signature width (short / long) is a named refusal.
        for width in [ML_DSA_44_COSIGNATURE_LEN - 1, ML_DSA_44_COSIGNATURE_LEN + 1] {
            let mut wrong = note.clone();
            wrong.signatures[last].value.resize(width, 0);
            let reparsed = CheckpointNote::parse(&wrong.render()).unwrap();
            let err = verify_note_signatures(&reparsed, &trusted).unwrap_err();
            assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
            assert!(
                err.message.contains(&format!("carries {width} byte(s)")),
                "{}",
                err.message
            );
            assert!(
                err.message
                    .contains(&format!("carries {ML_DSA_44_COSIGNATURE_LEN}")),
                "{}",
                err.message
            );
        }

        // An Ed25519-shaped 64-byte value on the 0x06 key is the same
        // named width refusal (wrong key type / algorithm mismatch).
        let mut wrong_type = note.clone();
        wrong_type.signatures[last].value = vec![1u8; 64];
        let reparsed = CheckpointNote::parse(&wrong_type.render()).unwrap();
        let err = verify_note_signatures(&reparsed, &trusted).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(
            err.message.contains("carries 64 byte(s)"),
            "{}",
            err.message
        );

        // A timestamp outside the 63-bit POSIX range is refused before the
        // signature check, named.
        let mut future = note.clone();
        future.signatures[last].value[..8].copy_from_slice(&u64::MAX.to_be_bytes());
        let reparsed = CheckpointNote::parse(&future.render()).unwrap();
        let err = verify_note_signatures(&reparsed, &trusted).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(
            err.message.contains("does not fit in 63 bits"),
            "{}",
            err.message
        );

        // Trusting the 0x06 cosigner's name under a different key type
        // (an Ed25519 cosigner vkey with the same name) makes its line an
        // unknown key: the note still has the log signature but no trusted
        // cosignature.
        let ed_cosigner = cosigner_key();
        let typed_wrong: Vec<Vkey> = vec![log.vkey().unwrap(), ed_cosigner.vkey().unwrap()];
        let verification = verify_note_signatures(&note, &typed_wrong).unwrap();
        assert!(verification.cosigners.is_empty());
        assert_eq!(verification.unknown.len(), 1);

        // An ML-DSA-44 cosigner without the log's trusted key fails as
        // unknown-key (72): type 0x06 does not authenticate another name.
        let err = verify_note_signatures(&note, &vkeys_for(&[&cosigner])).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_TRUST);
        assert!(
            err.message.contains("no trusted log key"),
            "{}",
            err.message
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mldsa44_log_self_authentication_and_extension_refusals() {
        let log = log_key_mldsa44(4);
        let cosigner = cosigner_key_mldsa44(5);
        let root = [6u8; 32];
        let note_text = build_checkpoint_note_at(&log, 3, &root, 1_761_000_000).unwrap();
        let note = CheckpointNote::parse(&note_text).expect("an ML-DSA-44 checkpoint parses");
        assert_eq!(note.signatures.len(), 1);
        assert_eq!(note.signatures[0].value.len(), ML_DSA_44_COSIGNATURE_LEN);
        let verification = verify_note_signatures(&note, &vkeys_for(&[&log])).unwrap();
        assert_eq!(
            verification.log_signer.unwrap().sig_type,
            SIG_TYPE_ML_DSA_44_COSIG
        );
        assert!(verification.cosigners.is_empty());

        // A second 0x06 cosigner (distinct name) adds a witness line and
        // verifies over the same note.
        let dir =
            std::env::temp_dir().join(format!("tebako-note-unit-mldsa-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let memory = dir.join("memory.yaml");
        let outcome = cosign_note_in(
            &note_text,
            &cosigner,
            &vkeys_for(&[&log]),
            &memory,
            None,
            1_761_000_100,
        )
        .expect("ML-DSA-44 cosign over an ML-DSA-44 log signature");
        let reparsed = CheckpointNote::parse(&outcome.note).unwrap();
        let verification =
            verify_note_signatures(&reparsed, &vkeys_for(&[&log, &cosigner])).unwrap();
        assert_eq!(verification.cosigners.len(), 1);
        assert_eq!(verification.cosigners[0].sig_type, SIG_TYPE_ML_DSA_44_COSIG);

        // A log-role key cannot cosign; a cosigner-role key cannot sign
        // the checkpoint note.
        let err = cosign_note_in(
            &note_text,
            &log,
            &vkeys_for(&[&log]),
            &dir.join("other.yaml"),
            None,
            1_761_000_200,
        )
        .unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(err.message.contains("role 'cosigner'"), "{}", err.message);
        let err = build_checkpoint_note(&cosigner, 3, &root).unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(err.message.contains("log-role key"), "{}", err.message);

        // ML-DSA-44 cosignatures do not cover checkpoint extension lines:
        // cosign-note refuses to cosign such a checkpoint, and the
        // verifier refuses a type-0x06 line over one.
        let log_ed = log_key();
        let root_b64 = B64.encode(root);
        let ext_text = format!("{}\n3\n{root_b64}\nextension=1\n", log_ed.name);
        let sig = sign_note_text(&log_ed, &ext_text).unwrap();
        let ext_note = format!("{ext_text}\n{}", render_signature_line(&sig));
        let err = cosign_note_in(
            &ext_note,
            &cosigner,
            &vkeys_for(&[&log_ed]),
            &dir.join("ext.yaml"),
            None,
            1_761_000_300,
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("EXTENSIONS"), "{}", err.message);

        let mut with_ext = note.clone();
        with_ext.extensions = vec!["extension=1".to_string()];
        let err = verify_note_signatures(&with_ext, &vkeys_for(&[&log])).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(err.message.contains("do not cover"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mldsa44_vkey_grammar_is_strict() {
        let key = log_key_mldsa44(6);
        let vkey = key.vkey().unwrap();
        let rendered = vkey.render();
        assert_eq!(Vkey::parse(&rendered).unwrap(), vkey);
        assert_eq!(vkey.pubkey.len(), ML_DSA_44_PUBLIC_KEY_LEN);
        // ML-DSA-44 keys are type 0x06 for both roles.
        assert_eq!(key.signature_type, SIG_TYPE_ML_DSA_44_COSIG);
        assert_eq!(
            cosigner_key_mldsa44(6).signature_type,
            SIG_TYPE_ML_DSA_44_COSIG
        );

        // Wrong key id.
        let bad_id = rendered.replacen(&hex4(&vkey.keyid), "00000000", 1);
        let err = Vkey::parse(&bad_id).unwrap_err();
        assert!(err.message.contains("hash to"), "{}", err.message);

        // Type 0x06 with a 32-byte Ed25519-sized key is refused, naming the
        // expected 1312-byte ML-DSA-44 public key.
        let mut short = vec![SIG_TYPE_ML_DSA_44_COSIG];
        short.extend_from_slice(&[3u8; 32]);
        let err =
            Vkey::parse(&format!("{}+00000000+{}", key.name, B64.encode(&short))).unwrap_err();
        assert!(
            err.message.contains("1312-byte ML-DSA-44"),
            "{}",
            err.message
        );
        assert!(err.message.contains("33 byte(s)"), "{}", err.message);

        // An Ed25519 type carrying an ML-DSA-44-sized key is refused too.
        let mut long = vec![SIG_TYPE_ED25519_COSIG];
        long.extend_from_slice(&vkey.pubkey);
        let err = Vkey::parse(&format!("{}+00000000+{}", key.name, B64.encode(&long))).unwrap_err();
        assert!(err.message.contains("32-byte Ed25519"), "{}", err.message);

        // Unknown signature types (0x05 is RFC 6962 TreeHeadSignature, not
        // a note signature) are refused and the message names what is
        // verified here, 0x06 included.
        let mut tree_head = vec![0x05u8];
        tree_head.extend_from_slice(&[1u8; 32]);
        let err =
            Vkey::parse(&format!("{}+00000000+{}", key.name, B64.encode(&tree_head))).unwrap_err();
        assert!(
            err.message.contains("signature type 0x05"),
            "{}",
            err.message
        );
        assert!(err.message.contains("0x06"), "{}", err.message);

        // An unknown algorithm is a usage refusal.
        let err = NoteAlgorithm::parse("ml-dsa-65").unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(
            err.message.contains("unknown note key algorithm"),
            "{}",
            err.message
        );
    }

    #[test]
    fn proof_text_round_trips_and_rejects_malformed_lines() {
        let proof = vec![[1u8; 32], [2u8; 32]];
        let text = render_proof_lines(&proof);
        assert_eq!(parse_proof_text(&text).unwrap(), proof);
        assert!(parse_proof_text("").unwrap().is_empty());
        assert!(parse_proof_text("not-base64!!\n").is_err());
        assert!(parse_proof_text("AAAA\n").is_err()); // decodes to 3 bytes
        assert!(parse_proof_text(&format!(
            "{}\n\n{}",
            B64.encode([1u8; 32]),
            B64.encode([2u8; 32])
        ))
        .is_err());
    }
}
