//! Registry checkpoint notes (spec 41 §9, tebako#1295): the append-only
//! head-record tree, C2SP signed notes / tlog checkpoints, and timestamped
//! Ed25519 checkpoint cosignatures — the plural-witness layer.
//!
//! The snapshot tree of spec 41 §3 commits to the row set at one head and
//! is not append-only (its leaves are sorted). The head-record tree is:
//! its leaves are the head payloads (`tebako-registry-log-1\n<seq>\n…`) in
//! `seq` order, so appending a head appends a leaf, RFC 6962 consistency
//! proofs exist between any two sizes, and a checkpoint can be published
//! as a C2SP signed note (`c2sp.org/tlog-checkpoint`) that any C2SP
//! witness can cosign (`c2sp.org/tlog-cosignature`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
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

/// Em dash + space: the fixed prefix of a C2SP signed-note signature line.
const SIGNATURE_PREFIX: &str = "\u{2014} ";
/// The domain-separation tag of the Ed25519 checkpoint cosignature input.
const COSIGNATURE_TAG: &str = "cosignature/v1";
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
                format!(
                    "unknown note key role '{other}' — expected 'log' (signature type 0x01) or 'cosigner' (0x04)"
                ),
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

    fn signature_type(self) -> u8 {
        match self {
            NoteRole::Log => SIG_TYPE_ED25519,
            NoteRole::Cosigner => SIG_TYPE_ED25519_COSIG,
        }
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

/// The on-disk Ed25519 note key (one small YAML document, mode 0600):
///
/// ```yaml
/// schema_version: 1
/// name: example.com/registry-log
/// role: log            # log (signature type 0x01) | cosigner (0x04)
/// seed: <base64 32-byte Ed25519 seed>
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteKeyFile {
    pub schema_version: u32,
    pub name: String,
    pub role: String,
    pub seed: String,
}

/// A loaded Ed25519 note key with its role-derived C2SP signature type.
#[derive(Debug, Clone)]
pub struct NoteKey {
    pub name: String,
    pub signature_type: u8,
    seed: [u8; 32],
}

impl NoteKey {
    pub fn new(name: &str, role: NoteRole, seed: [u8; 32]) -> Result<Self, TebakoError> {
        valid_note_name(name)?;
        Ok(NoteKey {
            name: name.to_string(),
            signature_type: role.signature_type(),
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
        let seed_bytes = decode_b64(&doc.seed).map_err(|e| {
            TebakoError::new(
                format!("the note key {} carries a bad seed: {e}", path.display()),
                EX_TEBAKO_LEDGER,
            )
        })?;
        if seed_bytes.len() != 32 {
            return Err(TebakoError::new(
                format!(
                    "the note key {} seed is {} byte(s); an Ed25519 seed is 32",
                    path.display(),
                    seed_bytes.len()
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        let mut seed = [0u8; 32];
        seed.copy_from_slice(&seed_bytes);
        Self::new(&doc.name, role, seed)
    }

    fn keypair(&self) -> Result<Ed25519KeyPair, TebakoError> {
        Ed25519KeyPair::from_seed_unchecked(&self.seed).map_err(|e| {
            TebakoError::new(
                format!("cannot load the Ed25519 note key '{}': {e}", self.name),
                EX_TEBAKO_SIGNATURE,
            )
        })
    }

    pub fn public_key(&self) -> Result<[u8; 32], TebakoError> {
        let keypair = self.keypair()?;
        let bytes = keypair.public_key().as_ref();
        let mut out = [0u8; 32];
        out.copy_from_slice(bytes);
        Ok(out)
    }

    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, TebakoError> {
        Ok(self.keypair()?.sign(message).as_ref().to_vec())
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
}

fn keyid_for(name: &str, sig_type: u8, pubkey: &[u8; 32]) -> [u8; 4] {
    let mut d = Sha256::new();
    d.update(name.as_bytes());
    d.update(b"\n");
    d.update([sig_type]);
    d.update(pubkey);
    let digest = d.finalize();
    [digest[0], digest[1], digest[2], digest[3]]
}

fn verify_ed25519(pubkey: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    UnparsedPublicKey::new(&ED25519, pubkey.as_slice())
        .verify(message, signature)
        .is_ok()
}

/// A C2SP verifier key: `<name>+<keyid hex>+base64(signature type || pubkey)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vkey {
    pub name: String,
    pub keyid: [u8; 4],
    pub sig_type: u8,
    pub pubkey: [u8; 32],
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
        if raw.len() != 33 {
            return Err(TebakoError::new(
                format!(
                    "the verifier key '{text}' decodes to {} byte(s); want 1 signature-type byte + 32-byte Ed25519 public key",
                    raw.len()
                ),
                EX_USAGE,
            ));
        }
        let sig_type = raw[0];
        if sig_type != SIG_TYPE_ED25519 && sig_type != SIG_TYPE_ED25519_COSIG {
            return Err(TebakoError::new(
                format!(
                    "the verifier key '{text}' names signature type 0x{sig_type:02x}; this build verifies 0x01 (Ed25519 note signature) and 0x04 (Ed25519 checkpoint cosignature)"
                ),
                EX_USAGE,
            ));
        }
        let mut pubkey = [0u8; 32];
        pubkey.copy_from_slice(&raw[1..]);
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
        let mut raw = Vec::with_capacity(33);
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

/// A parsed C2SP tlog-checkpoint signed note (spec 41 §9).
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

/// A signature value is the Ed25519 signature over the note text.
pub fn sign_note_text(key: &NoteKey, note_text: &str) -> Result<NoteSignatureLine, TebakoError> {
    let sig = key.sign(note_text.as_bytes())?;
    Ok(NoteSignatureLine {
        name: key.name.clone(),
        keyid: key.keyid()?,
        value: sig,
    })
}

/// Render a signature line: `— <name> <base64(keyid || value)>\n`.
fn render_signature_line(sig: &NoteSignatureLine) -> String {
    let mut raw = Vec::with_capacity(4 + sig.value.len());
    raw.extend_from_slice(&sig.keyid);
    raw.extend_from_slice(&sig.value);
    format!("{SIGNATURE_PREFIX}{} {}\n", sig.name, B64.encode(&raw))
}

/// Build a signed checkpoint note for `origin` at `size` with `root`
/// (spec 41 §9): the tlog-checkpoint note text signed by the log's
/// Ed25519 note key (signature type 0x01, key name = origin).
pub fn build_checkpoint_note(
    key: &NoteKey,
    size: u64,
    root: &[u8; 32],
) -> Result<String, TebakoError> {
    if key.signature_type != SIG_TYPE_ED25519 {
        return Err(TebakoError::new(
            format!(
                "the checkpoint note is signed by a log-role key (signature type 0x01); '{}' is a cosigner key (0x{:02x})",
                key.name, key.signature_type
            ),
            EX_USAGE,
        ));
    }
    let text = format!("{}\n{}\n{}\n", key.name, size, B64.encode(root));
    let sig = sign_note_text(key, &text)?;
    Ok(format!("{text}\n{}", render_signature_line(&sig)))
}

/// The Ed25519 checkpoint-cosignature message (spec 41 §9,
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

fn verify_cosignature_value(note: &CheckpointNote, pubkey: &[u8; 32], value: &[u8]) -> bool {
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
                            "the note signature from {} ({}) does not validate — the note was rewritten or the signature is forged (spec 41 §9)",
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
                            "the checkpoint cosignature from {} ({}) does not validate — the cosigner seal is forged or was re-written after cosigning (spec 41 §9)",
                            sig.name,
                            hex4(&sig.keyid)
                        ),
                        EX_TEBAKO_SIGNATURE,
                    ));
                }
                cosigners.push(key.clone());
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
            .filter(|k| k.sig_type == SIG_TYPE_ED25519 && k.name == note.origin)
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

// ---------------------------------------------------------- witness memory

/// The note witness's per-origin memory (spec 41 §9): the last checkpoint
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
    out: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let role = NoteRole::parse(role_text)?;
    valid_note_name(name)?;
    let home = tebako_home()?;
    let path = match out {
        Some(path) => PathBuf::from(path),
        None => home.join("note-keys").join(format!(
            "{}-{}.key",
            &sha256_hex(name.as_bytes())[..12],
            role.as_str()
        )),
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
        seed: B64.encode(seed),
    };
    let text = serde_norway::to_string(&doc).map_err(|e| {
        TebakoError::new(
            format!("cannot render the note key document: {e}"),
            EX_TEBAKO_IO,
        )
    })?;
    write_atomic(&path, text.as_bytes(), true)?;
    let key = NoteKey::new(name, role, seed)?;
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
                "signature_type".to_string(),
                tebako_json::Value::Number(role.signature_type().to_string()),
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
            "wrote note key {} ({} {}): keyid {keyid}\nvkey: {}\n",
            path.display(),
            name,
            role.as_str(),
            vkey.render()
        ),
        0,
    ))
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
    if key.signature_type != SIG_TYPE_ED25519 {
        return Err(TebakoError::new(
            format!(
                "the checkpoint note is signed by a log-role key (signature type 0x01); '{}' is a cosigner key",
                key.name
            ),
            EX_USAGE,
        ));
    }
    let heads = read_heads(log)?;
    require_contiguous_from_zero(&heads)?;
    let leaves = head_record_leaves(&heads);
    let root = tree_root(&leaves);
    let size = heads.len() as u64;
    let note = build_checkpoint_note(&key, size, &root)?;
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
        .map(|k| format!("{} ({})", k.name, hex4(&k.keyid)))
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
        "checkpoint {}: size {}, root {}\n  log signature: valid ({}, keyid {})\n  {cosig_line}\n  the log matches the checkpoint\n",
        note.origin,
        note.size,
        note.root_b64(),
        log_signer.name,
        hex4(&log_signer.keyid),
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
    pub timestamp: u64,
    pub already: bool,
    pub proof_hashes: usize,
    pub memory_path: PathBuf,
    pub note: String,
}

fn origin_slug(origin: &str) -> String {
    sha256_hex(origin.as_bytes())[..12].to_string()
}

/// The witness side of a checkpoint note (spec 41 §9): verify the log's
/// signature, enforce the per-origin memory (consistent or direct
/// extension; split view, stale checkpoint refused), and append a C2SP
/// timestamped Ed25519 cosignature line.
pub fn cosign_note_in(
    note_input: &str,
    cosigner: &NoteKey,
    tlog_keys: &[Vkey],
    memory_path: &Path,
    proof: Option<&[[u8; 32]]>,
    timestamp: u64,
) -> Result<CosignOutcome, TebakoError> {
    if cosigner.signature_type != SIG_TYPE_ED25519_COSIG {
        return Err(TebakoError::new(
            format!(
                "a checkpoint cosigner key has role 'cosigner' (signature type 0x04); '{}' is a log key (0x01)",
                cosigner.name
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
                    "STALE: the checkpoint is size {}, behind the witness memory's size {} for origin '{}' — a rollback is refused (spec 41 §9)",
                    note.size, mem.last_size, note.origin
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        if note.size == mem.last_size {
            if note.root != old_root {
                return Err(TebakoError::new(
                    format!(
                        "SPLIT VIEW: checkpoint size {} for origin '{}' has root {}, but the witness memory remembers root {} — the log is showing a conflicting history (spec 41 §9)",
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
        let root_b64 = note.root_b64();
        let message = cosignature_message(
            &note.origin,
            note.size,
            &root_b64,
            &note.extensions,
            timestamp,
        );
        let signature = cosigner.sign(message.as_bytes())?;
        let mut value = Vec::with_capacity(8 + 64);
        value.extend_from_slice(&timestamp.to_be_bytes());
        value.extend_from_slice(&signature);
        out_note.signatures.push(NoteSignatureLine {
            name: cosigner.name.clone(),
            keyid: cosigner_keyid,
            value,
        });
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
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let outcome = cosign_note_in(
        &note_input,
        &cosigner,
        &tlog_keys,
        &memory_file,
        proof.as_deref(),
        timestamp,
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
            "checkpoint {} (size {}, root {}): {verb} by {} ({}) at {}\n",
            outcome.origin,
            outcome.size,
            B64.encode(outcome.root),
            outcome.cosigner,
            outcome.keyid,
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
            seed: B64.encode([5u8; 32]),
        };
        std::fs::write(&path, serde_norway::to_string(&doc).unwrap()).unwrap();
        let key = NoteKey::from_file(&path).expect("the key file loads");
        assert_eq!(key.name, "example.com/registry-log");
        assert_eq!(key.signature_type, SIG_TYPE_ED25519);
        let same = NoteKey::new("example.com/registry-log", NoteRole::Log, [5u8; 32]).unwrap();
        assert_eq!(key.vkey().unwrap(), same.vkey().unwrap());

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
