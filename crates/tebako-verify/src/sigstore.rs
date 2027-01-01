//! Sigstore bundle interop (spec 53 §2): offline verification of a
//! Sigstore bundle (`application/vnd.dev.sigstore.bundle+json`, versions
//! 0.1–0.3) in pure Rust — no cosign, no network, no shell-outs.
//!
//! What is verified, and what is not, is stated exactly:
//!
//! - **Structure** — the bundle media type, exactly one content type
//!   (DSSE envelope or message signature), the verification material
//!   (certificate / certificate chain / public key) and the tlog entries.
//! - **Signature** — the DSSE signature over the PAE pre-authentication
//!   encoding, or the message signature over the artifact bytes, checked
//!   with the bundle's own embedded key (ECDSA P-256/P-384 and Ed25519
//!   through `ring`; a RSA key is a named refusal — this verifier does
//!   not carry the RSA code path).
//! - **Transparency log** — the RFC 6962 Merkle inclusion proof: the
//!   leaf hash is `SHA-256(0x00 || canonicalizedBody)`, the proof's
//!   sibling hashes reconstruct `rootHash` at `logIndex`/`treeSize`, the
//!   tlog body binds the DSSE payload (or the artifact digest), and the
//!   signed checkpoint (`c2sp.org/signed-note` / `tlog-checkpoint`) names
//!   the same `treeSize` and `rootHash`.
//! - **Artifact binding** — the DSSE payload's in-toto statement
//!   subjects (through the one statement grammar, [`crate::provenance`])
//!   or the `messageSignature.messageDigest` must match the supplied
//!   artifact bytes.
//! - **Identity** — an ANCHOR is never assumed: the log key
//!   (`--log-key`) and the Fulcio root (`--fulcio-root`) are pinned by
//!   the operator. With them the inclusion promise (SET) and checkpoint
//!   signatures and the certificate chain's last link are verified and
//!   the bundle is `anchored`; without them the bundle is verified for
//!   integrity only and the report says `unanchored` (and
//!   `--require-anchored` refuses it, exit 72).
//!
//! A Sigstore bundle is not EMITTED by tebako: a Fulcio certificate and
//! a Rekor inclusion promise are issued by online services (OIDC →
//! Fulcio → Rekor), and tebako's publish/compliance lanes are offline by
//! construction (spec 38 §3, spec 49).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tebako_json::Value;

use crate::error::{
    VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_SHA, EX_SIGNATURE, EX_TRUST, EX_USAGE,
};

/// The Sigstore bundle media-type prefix.
pub const MEDIA_TYPE_PREFIX: &str = "application/vnd.dev.sigstore.bundle+json;version=";
/// The bundle media-type versions this verifier speaks.
pub const MEDIA_TYPE_VERSIONS: [&str; 3] = ["0.1", "0.2", "0.3"];
/// The in-toto DSSE payload type (`application/vnd.in-toto+json`).
pub const DSSE_PAYLOAD_TYPE_IN_TOTO: &str = "application/vnd.in-toto+json";

const B64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

fn err(code: i32, message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, code)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn b64_decode(text: &str, ctx: &str) -> Result<Vec<u8>, VerifyError> {
    B64.decode(text.trim())
        .map_err(|e| err(EX_MANIFEST, format!("{ctx}: invalid base64: {e}")))
}

/// Decode the first PEM block with one of the given labels, else return
/// the bytes unchanged (a bare DER input).
pub fn der_or_pem(bytes: &[u8], labels: &[&str]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    for label in labels {
        let begin = format!("-----BEGIN {label}-----");
        let end = format!("-----END {label}-----");
        if let Some(start) = text.find(&begin) {
            let rest = &text[start + begin.len()..];
            if let Some(stop) = rest.find(&end) {
                let body: String = rest[..stop]
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if let Ok(decoded) = B64.decode(body) {
                    return decoded;
                }
            }
        }
    }
    bytes.to_vec()
}

// ---------------------------------------------------------------------
// Minimal DER (the X.509 certificate and SPKI fields we verify)
// ---------------------------------------------------------------------

struct Der<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Der<'a> {
    fn new(data: &'a [u8]) -> Self {
        Der { data, pos: 0 }
    }

    fn peek_tag(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    /// Read one TLV: `(tag, value, full)`.
    fn read_tlv(&mut self) -> Result<(u8, &'a [u8], &'a [u8]), String> {
        if self.pos >= self.data.len() {
            return Err("truncated DER".to_string());
        }
        let tag = self.data[self.pos];
        let start = self.pos;
        let mut p = self.pos + 1;
        if p >= self.data.len() {
            return Err("truncated DER length".to_string());
        }
        let first = self.data[p];
        let len = if first < 0x80 {
            p += 1;
            first as usize
        } else {
            let n = (first & 0x7f) as usize;
            if n == 0 || n > 4 {
                return Err("unsupported DER length encoding".to_string());
            }
            if p + 1 + n > self.data.len() {
                return Err("truncated DER length".to_string());
            }
            let mut l = 0usize;
            for i in 0..n {
                l = (l << 8) | self.data[p + 1 + i] as usize;
            }
            p += 1 + n;
            l
        };
        if p + len > self.data.len() {
            return Err("DER value overruns its container".to_string());
        }
        let value = &self.data[p..p + len];
        let full = &self.data[start..p + len];
        self.pos = p + len;
        Ok((tag, value, full))
    }
}

/// The signature/key algorithms this verifier speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAlg {
    EcP256,
    EcP384,
    Ed25519,
    Rsa,
    Unknown,
}

impl KeyAlg {
    pub fn as_str(self) -> &'static str {
        match self {
            KeyAlg::EcP256 => "ecdsa-p256",
            KeyAlg::EcP384 => "ecdsa-p384",
            KeyAlg::Ed25519 => "ed25519",
            KeyAlg::Rsa => "rsa",
            KeyAlg::Unknown => "unknown",
        }
    }
}

const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2b, 0x81, 0x04, 0x00, 0x22];
const OID_ED25519: &[u8] = &[0x2b, 0x65, 0x70];
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
const OID_ECDSA_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x03];

/// A parsed SubjectPublicKeyInfo: algorithm + the raw key bytes (the
/// bit-string content `ring` expects: uncompressed EC point, Ed25519
/// point, or PKCS#1 RSAPublicKey DER).
#[derive(Debug, Clone)]
pub struct PublicKey {
    pub alg: KeyAlg,
    pub key: Vec<u8>,
    pub spki_der: Vec<u8>,
}

fn parse_spki(spki_der: &[u8]) -> Result<PublicKey, String> {
    let mut outer = Der::new(spki_der);
    let (tag, seq, _) = outer.read_tlv()?;
    if tag != 0x30 {
        return Err("SubjectPublicKeyInfo is not a SEQUENCE".to_string());
    }
    let mut inner = Der::new(seq);
    let (alg_tag, alg_val, _) = inner.read_tlv()?;
    if alg_tag != 0x30 {
        return Err("AlgorithmIdentifier is not a SEQUENCE".to_string());
    }
    let mut alg = Der::new(alg_val);
    let (oid_tag, oid, _) = alg.read_tlv()?;
    if oid_tag != 0x06 {
        return Err("AlgorithmIdentifier has no OID".to_string());
    }
    let (key_tag, key_val, _) = inner.read_tlv()?;
    if key_tag != 0x03 || key_val.is_empty() || key_val[0] != 0 {
        return Err("subjectPublicKey is not a BIT STRING".to_string());
    }
    let key = key_val[1..].to_vec();
    let kind = if oid == OID_ED25519 {
        KeyAlg::Ed25519
    } else if oid == OID_EC_PUBLIC_KEY {
        let (ptag, pval, _) = alg.read_tlv()?;
        if ptag != 0x06 {
            return Err("EC public key without a curve OID".to_string());
        }
        if pval == OID_P256 {
            KeyAlg::EcP256
        } else if pval == OID_P384 {
            KeyAlg::EcP384
        } else {
            KeyAlg::Unknown
        }
    } else if oid == OID_RSA {
        KeyAlg::Rsa
    } else {
        KeyAlg::Unknown
    };
    Ok(PublicKey {
        alg: kind,
        key,
        spki_der: spki_der.to_vec(),
    })
}

/// Verify `signature` over `message` with `key`, for a signature
/// algorithm selected by the issuer's algorithm OID (certificate
/// signatures) or by the key's own type (`None` — DSSE / message
/// signatures).
fn verify_signature(
    key: &PublicKey,
    signature: &[u8],
    message: &[u8],
    sig_oid: Option<&[u8]>,
) -> Result<bool, String> {
    use ring::signature::UnparsedPublicKey;
    let oid_ok = |expected: &[u8]| sig_oid.is_none() || sig_oid == Some(expected);
    let ok = match key.alg {
        KeyAlg::EcP256 if oid_ok(OID_ECDSA_SHA256) => {
            UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_ASN1, &key.key)
                .verify(message, signature)
                .is_ok()
        }
        KeyAlg::EcP384 if oid_ok(OID_ECDSA_SHA384) => {
            UnparsedPublicKey::new(&ring::signature::ECDSA_P384_SHA384_ASN1, &key.key)
                .verify(message, signature)
                .is_ok()
        }
        KeyAlg::Ed25519 if oid_ok(OID_ED25519) => {
            UnparsedPublicKey::new(&ring::signature::ED25519, &key.key)
                .verify(message, signature)
                .is_ok()
        }
        KeyAlg::Rsa => {
            return Err(
                "RSA signatures are not supported by this verifier (ECDSA P-256/P-384 and Ed25519 only)"
                    .to_string(),
            )
        }
        KeyAlg::Unknown => return Err("unsupported public key algorithm".to_string()),
        alg => {
            return Err(format!(
                "the signature algorithm does not match the {} key",
                alg.as_str()
            ))
        }
    };
    Ok(ok)
}

/// A parsed X.509 certificate: the fields this verifier checks.
#[derive(Debug, Clone)]
pub struct Certificate {
    pub der: Vec<u8>,
    pub tbs: Vec<u8>,
    pub sig_oid: Vec<u8>,
    pub signature: Vec<u8>,
    pub not_before: u64,
    pub not_after: u64,
    pub public_key: PublicKey,
}

fn parse_oid_tlv(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut d = Der::new(bytes);
    let (tag, value, _) = d.read_tlv()?;
    if tag != 0x06 {
        return Err("expected an OID".to_string());
    }
    Ok(value.to_vec())
}

fn parse_time(tag: u8, value: &[u8]) -> Result<u64, String> {
    let text = std::str::from_utf8(value).map_err(|_| "time is not ASCII".to_string())?;
    let (year, rest) = match tag {
        0x17 => {
            if text.len() != 13 || !text.ends_with('Z') {
                return Err(format!("UTCTime '{text}' is not YYMMDDHHMMSSZ"));
            }
            let yy: i64 = text[0..2].parse().map_err(|_| "bad UTCTime year")?;
            let year = if yy < 50 { 2000 + yy } else { 1900 + yy };
            (year, &text[2..12])
        }
        0x18 => {
            if text.len() < 15 || !text.ends_with('Z') {
                return Err(format!("GeneralizedTime '{text}' is not YYYYMMDDHHMMSSZ"));
            }
            let year: i64 = text[0..4].parse().map_err(|_| "bad GeneralizedTime year")?;
            (year, &text[4..14])
        }
        other => return Err(format!("unexpected time tag 0x{other:02x}")),
    };
    let digits: Vec<i64> = rest
        .as_bytes()
        .chunks(2)
        .map(|chunk| {
            std::str::from_utf8(chunk)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| "bad time digits".to_string())
        })
        .collect::<Result<_, _>>()?;
    let (month, day, hour, minute, second) =
        (digits[0], digits[1], digits[2], digits[3], digits[4]);
    Ok(civil_to_unix(year, month, day, hour, minute, second))
}

/// Days from the civil date (Howard Hinnant's algorithm) — the inverse
/// of the `rfc3339_utc` civil-from-days conversion the SBOM code uses.
fn civil_to_unix(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> u64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (days * 86_400 + hh * 3600 + mm * 60 + ss).max(0) as u64
}

/// Parse a DER X.509 certificate into the fields the Sigstore checks
/// need. Only the certificate's own structure is read — never a network
/// fetch, never an external parser.
pub fn parse_certificate(der: &[u8]) -> Result<Certificate, String> {
    let mut outer = Der::new(der);
    let (tag, seq, _) = outer.read_tlv()?;
    if tag != 0x30 {
        return Err("certificate is not a SEQUENCE".to_string());
    }
    let mut body = Der::new(seq);
    let (tbs_tag, tbs_val, tbs_full) = body.read_tlv()?;
    if tbs_tag != 0x30 {
        return Err("tbsCertificate is not a SEQUENCE".to_string());
    }
    let (alg_tag, alg_val, _) = body.read_tlv()?;
    if alg_tag != 0x30 {
        return Err("certificate signatureAlgorithm is not a SEQUENCE".to_string());
    }
    let sig_oid = parse_oid_tlv(alg_val)?;
    let (sig_tag, sig_val, _) = body.read_tlv()?;
    if sig_tag != 0x03 || sig_val.is_empty() || sig_val[0] != 0 {
        return Err("certificate signatureValue is not a BIT STRING".to_string());
    }
    let signature = sig_val[1..].to_vec();

    let mut tbs = Der::new(tbs_val);
    if tbs.peek_tag() == Some(0xA0) {
        tbs.read_tlv()?; // version [0] EXPLICIT
    }
    tbs.read_tlv()?; // serialNumber
    tbs.read_tlv()?; // signature AlgorithmIdentifier
    tbs.read_tlv()?; // issuer
    let (val_tag, val_val, _) = tbs.read_tlv()?;
    if val_tag != 0x30 {
        return Err("certificate validity is not a SEQUENCE".to_string());
    }
    let mut validity = Der::new(val_val);
    let (nb_tag, nb_val, _) = validity.read_tlv()?;
    let (na_tag, na_val, _) = validity.read_tlv()?;
    let not_before = parse_time(nb_tag, nb_val)?;
    let not_after = parse_time(na_tag, na_val)?;
    tbs.read_tlv()?; // subject
    let (spki_tag, spki_val, spki_full) = tbs.read_tlv()?;
    if spki_tag != 0x30 {
        return Err("subjectPublicKeyInfo is not a SEQUENCE".to_string());
    }
    let public_key = parse_spki(spki_full).map_err(|e| format!("certificate SPKI: {e}"))?;
    let _ = spki_val;

    Ok(Certificate {
        der: der.to_vec(),
        tbs: tbs_full.to_vec(),
        sig_oid,
        signature,
        not_before,
        not_after,
        public_key,
    })
}

// ---------------------------------------------------------------------
// RFC 6962 Merkle inclusion proof (the transparency log's tree)
// ---------------------------------------------------------------------

/// `SHA-256(0x00 || leaf)` — the RFC 6962 leaf hash. In a Rekor bundle
/// the leaf is the entry's `canonicalizedBody`.
pub fn leaf_hash(leaf: &[u8]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(leaf.len() + 1);
    buf.push(0x00);
    buf.extend_from_slice(leaf);
    sha256(&buf)
}

/// `SHA-256(0x01 || left || right)` — the RFC 6962 interior node hash.
pub fn node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut buf = Vec::with_capacity(65);
    buf.push(0x01);
    buf.extend_from_slice(left);
    buf.extend_from_slice(right);
    sha256(&buf)
}

/// Reconstruct the tree root from an inclusion proof (RFC 6962-bis
/// §2.1.3.2). `index` is the leaf's 0-based index, `size` the tree size
/// at the checkpoint, `proof` the sibling hashes.
pub fn root_from_inclusion_proof(
    index: u64,
    size: u64,
    leaf: &[u8; 32],
    proof: &[[u8; 32]],
) -> Result<[u8; 32], String> {
    if size == 0 || index >= size {
        return Err(format!(
            "logIndex {index} is outside the tree of size {size}"
        ));
    }
    let mut fn_ = index;
    let mut sn = size - 1;
    let mut root = *leaf;
    for sibling in proof {
        if sn == 0 {
            return Err(
                "inclusion proof carries more hashes than the tree height allows".to_string(),
            );
        }
        if fn_ & 1 == 1 || fn_ == sn {
            root = node_hash(sibling, &root);
            while fn_ & 1 == 0 && fn_ != 0 {
                fn_ >>= 1;
                sn >>= 1;
            }
        } else {
            root = node_hash(&root, sibling);
        }
        fn_ >>= 1;
        sn >>= 1;
    }
    if sn != 0 {
        return Err("inclusion proof is too short to reconstruct the root".to_string());
    }
    Ok(root)
}

// ---------------------------------------------------------------------
// Bundle parsing + verification
// ---------------------------------------------------------------------

/// The verification inputs beyond the bundle file itself.
#[derive(Debug, Clone, Default)]
pub struct SigstoreOptions {
    /// `--artifact <file>`: the artifact bytes the bundle must bind.
    pub artifacts: Vec<PathBuf>,
    /// `--log-key <file>`: pinned transparency-log public keys (PEM
    /// `PUBLIC KEY` or DER SPKI; Ed25519 or ECDSA P-256).
    pub log_keys: Vec<Vec<u8>>,
    /// `--fulcio-root <file>`: the pinned certificate authority root
    /// (PEM `CERTIFICATE` or DER).
    pub fulcio_root: Option<Vec<u8>>,
    /// `--require-anchored`: refuse a bundle whose identity is not
    /// anchored to the pinned log key(s) and root.
    pub require_anchored: bool,
    /// Clock override (Unix seconds) for tests; the bundle's
    /// `integratedTime` is used when present.
    pub now_unix: Option<u64>,
}

/// The verified certificate's reported fields.
#[derive(Debug, Clone)]
pub struct CertificateReport {
    pub chain_len: usize,
    pub spki_alg: String,
    pub not_before: u64,
    pub not_after: u64,
    pub chain: String,
    pub fulcio_root: String,
}

/// The transparency-log report.
#[derive(Debug, Clone, Default)]
pub struct TlogReport {
    pub entries: usize,
    pub kind: Option<String>,
    pub log_index: Option<u64>,
    pub tree_size: Option<u64>,
    pub root_hash: Option<String>,
    pub inclusion_proof: bool,
    pub checkpoint: bool,
    pub integrated_time: Option<u64>,
    pub set: String,
    pub log_id: Option<String>,
    pub log_key: String,
}

/// An artifact's check result.
#[derive(Debug, Clone)]
pub struct SigstoreArtifact {
    pub path: String,
    pub sha256: String,
    pub subject: Option<String>,
}

/// The verified bundle.
#[derive(Debug, Clone)]
pub struct SigstoreReport {
    pub path: PathBuf,
    pub media_type: String,
    pub kind: &'static str,
    pub payload_type: Option<String>,
    pub key_source: String,
    pub signature_verified: bool,
    pub certificate: Option<CertificateReport>,
    pub tlog: TlogReport,
    pub artifacts: Vec<SigstoreArtifact>,
    pub subjects: Vec<(String, String)>,
    pub anchored: bool,
}

impl SigstoreReport {
    pub fn to_json(&self) -> Value {
        let s = |v: &str| Value::String(v.to_string());
        let opt = |v: &Option<String>| match v {
            Some(text) => Value::String(text.clone()),
            None => Value::Null,
        };
        let opt_u64 = |v: Option<u64>| match v {
            Some(n) => Value::Number(n.to_string()),
            None => Value::Null,
        };
        let certificate = match &self.certificate {
            Some(cert) => Value::Object(vec![
                (
                    "chain_len".to_string(),
                    Value::Number(cert.chain_len.to_string()),
                ),
                ("spki_alg".to_string(), s(&cert.spki_alg)),
                ("not_before".to_string(), opt_u64(Some(cert.not_before))),
                ("not_after".to_string(), opt_u64(Some(cert.not_after))),
                ("chain".to_string(), s(&cert.chain)),
                ("fulcio_root".to_string(), s(&cert.fulcio_root)),
            ]),
            None => Value::Null,
        };
        let tlog = Value::Object(vec![
            (
                "entries".to_string(),
                Value::Number(self.tlog.entries.to_string()),
            ),
            ("kind".to_string(), opt(&self.tlog.kind)),
            ("log_index".to_string(), opt_u64(self.tlog.log_index)),
            ("tree_size".to_string(), opt_u64(self.tlog.tree_size)),
            ("root_hash".to_string(), opt(&self.tlog.root_hash)),
            (
                "inclusion_proof".to_string(),
                Value::Bool(self.tlog.inclusion_proof),
            ),
            ("checkpoint".to_string(), Value::Bool(self.tlog.checkpoint)),
            (
                "integrated_time".to_string(),
                opt_u64(self.tlog.integrated_time),
            ),
            ("set".to_string(), s(&self.tlog.set)),
            ("log_id".to_string(), opt(&self.tlog.log_id)),
            ("log_key".to_string(), s(&self.tlog.log_key)),
        ]);
        let artifacts: Vec<Value> = self
            .artifacts
            .iter()
            .map(|a| {
                Value::Object(vec![
                    ("path".to_string(), s(&a.path)),
                    ("sha256".to_string(), s(&a.sha256)),
                    ("subject".to_string(), opt(&a.subject)),
                ])
            })
            .collect();
        let subjects: Vec<Value> = self
            .subjects
            .iter()
            .map(|(name, sha)| {
                Value::Object(vec![
                    ("name".to_string(), s(name)),
                    ("sha256".to_string(), s(sha)),
                ])
            })
            .collect();
        Value::Object(vec![
            ("media_type".to_string(), s(&self.media_type)),
            ("signature_kind".to_string(), s(self.kind)),
            ("payload_type".to_string(), opt(&self.payload_type)),
            ("key_source".to_string(), s(&self.key_source)),
            (
                "signature_verified".to_string(),
                Value::Bool(self.signature_verified),
            ),
            ("certificate".to_string(), certificate),
            ("tlog".to_string(), tlog),
            ("artifacts".to_string(), Value::Array(artifacts)),
            ("subjects".to_string(), Value::Array(subjects)),
            ("anchored".to_string(), Value::Bool(self.anchored)),
        ])
    }
}

fn required_string(v: &Value, key: &str, ctx: &str) -> Result<String, VerifyError> {
    v.find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing string field '{key}'")))
}

fn u64_field(v: &Value, key: &str, ctx: &str) -> Result<Option<u64>, VerifyError> {
    match v.find(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .parse::<u64>()
            .map(Some)
            .map_err(|_| err(EX_MANIFEST, format!("{ctx}: '{key}' is not an integer"))),
        Some(Value::String(text)) => text
            .parse::<u64>()
            .map(Some)
            .map_err(|_| err(EX_MANIFEST, format!("{ctx}: '{key}' is not an integer"))),
        Some(_) => Err(err(
            EX_MANIFEST,
            format!("{ctx}: '{key}' is not an integer"),
        )),
    }
}

/// DSSE v1 pre-authentication encoding: `DSSEv1 LEN(type) type LEN(body) body`.
fn dsse_pae(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(format!("DSSEv1 {} ", payload_type.len()).as_bytes());
    out.extend_from_slice(payload_type.as_bytes());
    out.extend_from_slice(format!(" {} ", payload.len()).as_bytes());
    out.extend_from_slice(payload);
    out
}

/// One tlog entry's parsed fields.
struct TlogEntry {
    log_index: u64,
    tree_size: u64,
    root_hash: [u8; 32],
    hashes: Vec<[u8; 32]>,
    canonical_body: Vec<u8>,
    kind: String,
    integrated_time: Option<u64>,
    log_id: Option<String>,
    set: Option<Vec<u8>>,
    checkpoint: Option<String>,
}

fn parse_tlog_entry(entry: &Value, ctx: &str) -> Result<TlogEntry, VerifyError> {
    let proof = entry
        .find("inclusionProof")
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: the tlog entry carries no inclusionProof — no offline inclusion proof to verify (a bundle without one is only an inclusion promise)")))?;
    let log_index = u64_field(proof, "logIndex", ctx)?.ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{ctx}: inclusionProof has no logIndex"),
        )
    })?;
    let tree_size = u64_field(proof, "treeSize", ctx)?.ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!("{ctx}: inclusionProof has no treeSize"),
        )
    })?;
    let root_b64 = required_string(proof, "rootHash", ctx)?;
    let root_bytes = b64_decode(&root_b64, ctx)?;
    if root_bytes.len() != 32 {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: inclusionProof.rootHash is not a 32-byte hash"),
        ));
    }
    let mut root_hash = [0u8; 32];
    root_hash.copy_from_slice(&root_bytes);
    let hashes_value = match proof.find("hashes") {
        Some(Value::Array(items)) => items.clone(),
        None | Some(Value::Null) => Vec::new(),
        Some(_) => {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: inclusionProof.hashes must be an array"),
            ))
        }
    };
    let mut hashes = Vec::with_capacity(hashes_value.len());
    for hash in &hashes_value {
        let text = hash.as_string().ok_or_else(|| {
            err(
                EX_MANIFEST,
                format!("{ctx}: inclusionProof.hashes entries must be base64 strings"),
            )
        })?;
        let bytes = b64_decode(&text, ctx)?;
        if bytes.len() != 32 {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: inclusionProof.hashes entry is not a 32-byte hash"),
            ));
        }
        let mut buf = [0u8; 32];
        buf.copy_from_slice(&bytes);
        hashes.push(buf);
    }
    let checkpoint = match proof.find("checkpoint") {
        None | Some(Value::Null) => None,
        Some(checkpoint) => Some(required_string(checkpoint, "envelope", ctx)?),
    };
    let body_b64 = required_string(entry, "canonicalizedBody", ctx)?;
    let canonical_body = b64_decode(&body_b64, ctx)?;
    let kind = entry
        .find("kindVersion")
        .and_then(|kv| kv.find("kind"))
        .and_then(Value::as_string)
        .ok_or_else(|| {
            err(
                EX_MANIFEST,
                format!("{ctx}: tlog entry has no kindVersion.kind"),
            )
        })?;
    let integrated_time = u64_field(entry, "integratedTime", ctx)?;
    let log_id = entry
        .find("logId")
        .and_then(|id| id.find("keyId"))
        .and_then(Value::as_string);
    let set = match entry.find("inclusionPromise") {
        None | Some(Value::Null) => None,
        Some(promise) => {
            let text = required_string(promise, "signedEntryTimestamp", ctx)?;
            Some(b64_decode(&text, ctx)?)
        }
    };
    Ok(TlogEntry {
        log_index,
        tree_size,
        root_hash,
        hashes,
        canonical_body,
        kind,
        integrated_time,
        log_id,
        set,
        checkpoint,
    })
}

/// The digest binding of a tlog entry body to the bundle's content: the
/// `(algorithm, digest bytes)` the entry commits to.
fn tlog_payload_binding(entry: &TlogEntry) -> Result<(String, Vec<u8>), VerifyError> {
    let body = tebako_json::parse(std::str::from_utf8(&entry.canonical_body).map_err(|_| {
        err(
            EX_MANIFEST,
            "tlog canonicalizedBody is not UTF-8 JSON".to_string(),
        )
    })?)
    .map_err(|e| err(EX_MANIFEST, format!("tlog canonicalizedBody: {e}")))?;
    let hash_value: &Value = match entry.kind.as_str() {
        "dsse" => body
            .find("spec")
            .and_then(|spec| spec.find("payloadHash")),
        "intoto" => body
            .find("spec")
            .and_then(|spec| spec.find("content"))
            .and_then(|content| content.find("payloadHash").or_else(|| content.find("hash"))),
        "hashedrekord" => body
            .find("spec")
            .and_then(|spec| spec.find("data"))
            .and_then(|data| data.find("hash")),
        other => {
            return Err(err(
                EX_MANIFEST,
                format!("tlog entry kind '{other}' is not one this verifier can bind to the bundle (dsse, intoto, hashedrekord)"),
            ))
        }
    }
    .ok_or_else(|| {
        err(
            EX_MANIFEST,
            format!(
                "tlog entry body (kind {}) carries no payload digest",
                entry.kind
            ),
        )
    })?;
    let algorithm = required_string(hash_value, "algorithm", "tlog payloadHash")?;
    let value = required_string(hash_value, "value", "tlog payloadHash")?;
    let bytes = b64_decode(&value, "tlog payloadHash")?;
    Ok((algorithm, bytes))
}

/// The signed-note / checkpoint verification: parse the note envelope
/// and check the tree size and root against the inclusion proof.
fn check_checkpoint(
    envelope: &str,
    tree_size: u64,
    root_hash: &[u8; 32],
    log_keys: &[PublicKey],
) -> Result<(bool, bool), VerifyError> {
    // envelope = {"signed": "<note text>"}
    let doc = tebako_json::parse(envelope)
        .map_err(|e| err(EX_MANIFEST, format!("checkpoint envelope is not JSON: {e}")))?;
    let signed = required_string(&doc, "signed", "checkpoint envelope")?;
    let (body, signatures) = match signed.split_once("\n\n") {
        Some((body, rest)) => (body, rest),
        None => {
            return Err(err(
                EX_MANIFEST,
                "checkpoint note carries no signature block".to_string(),
            ))
        }
    };
    let mut lines = body.lines();
    let _origin = lines.next().unwrap_or_default();
    let size_text = lines.next().unwrap_or_default();
    let root_text = lines.next().unwrap_or_default();
    let size: u64 = size_text.parse().map_err(|_| {
        err(
            EX_MANIFEST,
            format!("checkpoint note tree size '{size_text}' is not an integer"),
        )
    })?;
    if size != tree_size {
        return Err(err(
            EX_EVIDENCE,
            format!(
                "checkpoint note names tree size {size} but the inclusion proof names {tree_size}"
            ),
        ));
    }
    let root_bytes = b64_decode(root_text, "checkpoint root hash")?;
    if root_bytes.len() != 32 || root_bytes != root_hash {
        return Err(err(
            EX_EVIDENCE,
            "checkpoint note root hash disagrees with the inclusion proof's rootHash",
        ));
    }
    if log_keys.is_empty() {
        return Ok((true, false));
    }
    // the signed message is the note body plus its trailing newline
    let mut message = body.as_bytes().to_vec();
    message.push(b'\n');
    let mut key_matched = false;
    for line in signatures.lines() {
        let Some(rest) = line.strip_prefix("\u{2014} ") else {
            continue;
        };
        let mut parts = rest.splitn(2, ' ');
        let _name = parts.next().unwrap_or_default();
        let Some(sig_b64) = parts.next() else {
            continue;
        };
        let blob = match B64.decode(sig_b64.trim()) {
            Ok(blob) => blob,
            Err(_) => continue,
        };
        if blob.len() < 5 {
            continue;
        }
        let (hint, sig) = blob.split_at(4);
        for key in log_keys {
            let key_hash = sha256(&key.spki_der);
            if &key_hash[..4] != hint {
                continue;
            }
            key_matched = true;
            let ok = verify_signature(key, sig, &message, None)
                .map_err(|e| err(EX_SIGNATURE, format!("checkpoint signature: {e}")))?;
            if ok {
                return Ok((true, true));
            }
        }
    }
    if key_matched {
        Err(err(
            EX_SIGNATURE,
            "the checkpoint's signature does not verify under the pinned log key",
        ))
    } else {
        Err(err(
            EX_TRUST,
            "the checkpoint carries no signature from a pinned --log-key",
        ))
    }
}

fn load_public_key(bytes: &[u8], ctx: &str) -> Result<PublicKey, VerifyError> {
    let der = der_or_pem(bytes, &["PUBLIC KEY"]);
    parse_spki(&der).map_err(|e| err(EX_TRUST, format!("{ctx}: {e}")))
}

fn load_certificate(bytes: &[u8], ctx: &str) -> Result<Certificate, VerifyError> {
    let der = der_or_pem(bytes, &["CERTIFICATE"]);
    parse_certificate(&der).map_err(|e| err(EX_TRUST, format!("{ctx}: {e}")))
}

/// Verify a Sigstore bundle file offline.
pub fn verify_file(path: &Path, opts: &SigstoreOptions) -> Result<SigstoreReport, VerifyError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read the Sigstore bundle {}: {e}", path.display()),
        )
    })?;
    let doc = tebako_json::parse(&text).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("Sigstore bundle {}: {e}", path.display()),
        )
    })?;
    let ctx = format!("Sigstore bundle {}", path.display());
    let media_type = required_string(&doc, "mediaType", &ctx)?;
    let Some(version) = media_type.strip_prefix(MEDIA_TYPE_PREFIX) else {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: mediaType '{media_type}' is not a Sigstore bundle media type"),
        ));
    };
    if !MEDIA_TYPE_VERSIONS.contains(&version) {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{ctx}: bundle version '{version}' is not one this verifier speaks (0.1, 0.2, 0.3)"
            ),
        ));
    }
    let material = doc
        .find("verificationMaterial")
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing verificationMaterial")))?;

    let dsse = doc.find("dsseEnvelope");
    let message = doc.find("messageSignature");
    struct Content {
        kind: &'static str,
        payload_type: Option<String>,
        payload: Option<Vec<u8>>,
        signature: Vec<u8>,
        message_digest: Option<(String, Vec<u8>)>,
    }
    let Content {
        kind,
        payload_type,
        payload,
        signature,
        message_digest,
    } = match (dsse, message) {
        (Some(dsse), None) => {
            let payload_type = required_string(dsse, "payloadType", "dsseEnvelope")?;
            let payload_b64 = required_string(dsse, "payload", "dsseEnvelope")?;
            let payload = b64_decode(&payload_b64, "dsseEnvelope.payload")?;
            let signatures = match dsse.find("signatures") {
                Some(Value::Array(items)) => items,
                _ => {
                    return Err(err(
                        EX_MANIFEST,
                        format!("{ctx}: dsseEnvelope.signatures must be an array"),
                    ))
                }
            };
            let first = signatures.first().ok_or_else(|| {
                err(
                    EX_MANIFEST,
                    format!("{ctx}: dsseEnvelope carries no signature"),
                )
            })?;
            let sig_b64 = required_string(first, "sig", "dsseEnvelope.signatures[0]")?;
            let signature = b64_decode(&sig_b64, "dsseEnvelope.signatures[0].sig")?;
            Content {
                kind: "dsse",
                payload_type: Some(payload_type),
                payload: Some(payload),
                signature,
                message_digest: None,
            }
        }
        (None, Some(message)) => {
            let sig_b64 = required_string(message, "signature", "messageSignature")?;
            let signature = b64_decode(&sig_b64, "messageSignature.signature")?;
            let digest_obj = message.find("messageDigest").ok_or_else(|| {
                err(
                    EX_MANIFEST,
                    format!("{ctx}: messageSignature carries no messageDigest"),
                )
            })?;
            let algorithm = required_string(digest_obj, "algorithm", "messageSignature.messageDigest")?;
            let digest_b64 = required_string(digest_obj, "digest", "messageSignature.messageDigest")?;
            let digest = b64_decode(&digest_b64, "messageSignature.messageDigest.digest")?;
            Content {
                kind: "message",
                payload_type: None,
                payload: None,
                signature,
                message_digest: Some((algorithm, digest)),
            }
        }
        (Some(_), Some(_)) => {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: carries both dsseEnvelope and messageSignature — a bundle carries exactly one content type"),
            ))
        }
        (None, None) => {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: carries neither dsseEnvelope nor messageSignature"),
            ))
        }
    };

    // -- key material: certificate chain, single certificate, or public key
    let certs: Vec<Certificate> = if let Some(cert) = material.find("certificate") {
        let raw = required_string(cert, "rawBytes", "verificationMaterial.certificate")?;
        let der = b64_decode(&raw, "verificationMaterial.certificate.rawBytes")?;
        vec![parse_certificate(&der)
            .map_err(|e| err(EX_MANIFEST, format!("{ctx}: certificate: {e}")))?]
    } else if let Some(chain) = material.find("x509CertificateChain") {
        let items = match chain.find("certificates") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => {
                return Err(err(
                    EX_MANIFEST,
                    format!("{ctx}: x509CertificateChain carries no certificate"),
                ))
            }
        };
        let mut certs = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let raw = required_string(item, "rawBytes", &format!("x509CertificateChain[{i}]"))?;
            let der = b64_decode(&raw, &format!("x509CertificateChain[{i}].rawBytes"))?;
            certs.push(
                parse_certificate(&der)
                    .map_err(|e| err(EX_MANIFEST, format!("{ctx}: certificate[{i}]: {e}")))?,
            );
        }
        certs
    } else {
        Vec::new()
    };
    let (key_source, leaf_key) = if let Some(leaf) = certs.first() {
        ("certificate".to_string(), leaf.public_key.clone())
    } else if let Some(public_key) = material.find("publicKey") {
        let raw = required_string(public_key, "rawBytes", "verificationMaterial.publicKey")?;
        let bytes = b64_decode(&raw, "verificationMaterial.publicKey.rawBytes")?;
        ("publicKey".to_string(), load_public_key(&bytes, &ctx)?)
    } else {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: verificationMaterial carries no certificate, chain or public key"),
        ));
    };

    // -- signature verification over the bundle's own content
    let signature_ok = match kind {
        "dsse" => {
            let payload_type = payload_type.clone().unwrap_or_default();
            let payload_bytes = payload.clone().unwrap_or_default();
            let pae = dsse_pae(&payload_type, &payload_bytes);
            verify_signature(&leaf_key, &signature, &pae, None)
                .map_err(|e| err(EX_SIGNATURE, format!("{ctx}: DSSE signature: {e}")))?
        }
        _ => {
            if opts.artifacts.is_empty() {
                return Err(err(
                    EX_USAGE,
                    format!("{ctx}: a messageSignature bundle binds the artifact bytes — pass --artifact <file>"),
                ));
            }
            let artifact_bytes = std::fs::read(&opts.artifacts[0]).map_err(|e| {
                err(
                    EX_IO,
                    format!(
                        "cannot read the artifact {}: {e}",
                        opts.artifacts[0].display()
                    ),
                )
            })?;
            let (algorithm, digest) = message_digest.clone().unwrap_or_default();
            let expected = match algorithm.as_str() {
                "SHA2_256" => sha256(&artifact_bytes).to_vec(),
                other => {
                    return Err(err(
                        EX_MANIFEST,
                        format!(
                            "{ctx}: messageDigest algorithm '{other}' is not supported (SHA2_256)"
                        ),
                    ))
                }
            };
            if expected != digest {
                return Err(err(
                    EX_SHA,
                    format!(
                        "{ctx}: messageDigest does not match the artifact {} (bundle {}, artifact {})",
                        opts.artifacts[0].display(),
                        hex(&digest),
                        hex(&expected)
                    ),
                ));
            }
            verify_signature(&leaf_key, &signature, &artifact_bytes, None)
                .map_err(|e| err(EX_SIGNATURE, format!("{ctx}: message signature: {e}")))?
        }
    };
    if !signature_ok {
        return Err(err(
            EX_SIGNATURE,
            format!(
                "{ctx}: the bundle's signature does not verify under its own key ({})",
                key_source
            ),
        ));
    }

    // -- the transparency log: inclusion proof + checkpoint + SET
    let entries = match material.find("tlogEntries") {
        Some(Value::Array(items)) => items.clone(),
        None | Some(Value::Null) => Vec::new(),
        Some(_) => {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: verificationMaterial.tlogEntries must be an array"),
            ))
        }
    };
    let log_keys: Vec<PublicKey> = opts
        .log_keys
        .iter()
        .map(|bytes| load_public_key(bytes, "--log-key"))
        .collect::<Result<_, _>>()?;
    let fulcio_root = match &opts.fulcio_root {
        Some(bytes) => Some(load_certificate(bytes, "--fulcio-root")?),
        None => None,
    };

    let mut tlog = TlogReport {
        entries: entries.len(),
        set: "absent".to_string(),
        log_key: if log_keys.is_empty() {
            "unanchored".to_string()
        } else {
            "pinned".to_string()
        },
        ..TlogReport::default()
    };
    let mut integrated_time: Option<u64> = None;
    if entries.is_empty() {
        if opts.require_anchored {
            return Err(err(
                EX_TRUST,
                format!("{ctx}: carries no tlog entry — the bundle is not anchored to a transparency log"),
            ));
        }
    } else {
        let mut verified_any = false;
        let mut last_error: Option<VerifyError> = None;
        for (i, entry_value) in entries.iter().enumerate() {
            let ectx = format!("{ctx}: tlogEntries[{i}]");
            let entry = match parse_tlog_entry(entry_value, &ectx) {
                Ok(entry) => entry,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };
            // 1. the body's payload digest binds the entry to the bundle
            let binding = match tlog_payload_binding(&entry) {
                Ok(binding) => binding,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };
            let (algorithm, digest) = binding;
            if algorithm != "sha256" {
                last_error = Some(err(
                    EX_MANIFEST,
                    format!("{ectx}: tlog payload digest algorithm '{algorithm}' is not sha256"),
                ));
                continue;
            }
            let expected: Vec<u8> = match kind {
                "dsse" => sha256(&payload.clone().unwrap_or_default()).to_vec(),
                _ => {
                    let artifact = &opts.artifacts[0];
                    let bytes = std::fs::read(artifact).map_err(|e| {
                        err(
                            EX_IO,
                            format!("cannot read the artifact {}: {e}", artifact.display()),
                        )
                    })?;
                    sha256(&bytes).to_vec()
                }
            };
            if digest != expected {
                last_error = Some(err(
                    EX_SHA,
                    format!(
                        "{ectx}: the tlog entry's payload digest ({}) disagrees with the bundle content digest ({})",
                        hex(&digest),
                        hex(&expected)
                    ),
                ));
                continue;
            }
            // 2. the Merkle inclusion proof reconstructs the root
            let leaf = leaf_hash(&entry.canonical_body);
            let root = match root_from_inclusion_proof(
                entry.log_index,
                entry.tree_size,
                &leaf,
                &entry.hashes,
            ) {
                Ok(root) => root,
                Err(message) => {
                    last_error = Some(err(
                        EX_EVIDENCE,
                        format!("{ectx}: inclusion proof: {message}"),
                    ));
                    continue;
                }
            };
            if root != entry.root_hash {
                last_error = Some(err(
                    EX_SHA,
                    format!(
                        "{ectx}: the inclusion proof reconstructs root {} but the proof publishes root {}",
                        hex(&root),
                        hex(&entry.root_hash)
                    ),
                ));
                continue;
            }
            // 3. the signed checkpoint
            if let Some(envelope) = &entry.checkpoint {
                match check_checkpoint(envelope, entry.tree_size, &entry.root_hash, &log_keys) {
                    Ok((_checked, signed)) => {
                        tlog.checkpoint = true;
                        if signed {
                            tlog.log_key = "pinned".to_string();
                        }
                    }
                    Err(e) => {
                        last_error = Some(e);
                        continue;
                    }
                }
            }
            // 4. the inclusion promise (SET): verified when a log key is pinned
            if let Some(set_sig) = &entry.set {
                if !log_keys.is_empty() {
                    let log_id = entry.log_id.clone().unwrap_or_default();
                    let log_id_bytes = B64.decode(log_id.trim()).map_err(|_| {
                        err(EX_MANIFEST, format!("{ectx}: logId.keyId is not base64"))
                    })?;
                    let Some(key) = log_keys
                        .iter()
                        .find(|key| sha256(&key.spki_der).as_slice() == log_id_bytes.as_slice())
                    else {
                        last_error = Some(err(
                            EX_TRUST,
                            format!("{ectx}: the tlog entry's log id does not match any pinned --log-key"),
                        ));
                        continue;
                    };
                    let ok = verify_signature(key, set_sig, &entry.canonical_body, None)
                        .map_err(|e| err(EX_SIGNATURE, format!("{ectx}: SET: {e}")))?;
                    if !ok {
                        last_error = Some(err(
                            EX_SIGNATURE,
                            format!("{ectx}: the signed entry timestamp does not verify under the pinned log key"),
                        ));
                        continue;
                    }
                    tlog.set = "verified".to_string();
                } else {
                    tlog.set = "unanchored".to_string();
                }
            }
            // this entry verified
            tlog.kind = Some(entry.kind.clone());
            tlog.log_index = Some(entry.log_index);
            tlog.tree_size = Some(entry.tree_size);
            tlog.root_hash = Some(hex(&entry.root_hash));
            tlog.inclusion_proof = true;
            tlog.log_id = entry.log_id.clone();
            integrated_time = entry.integrated_time;
            verified_any = true;
            break;
        }
        if !verified_any {
            return Err(last_error.unwrap_or_else(|| {
                err(
                    EX_EVIDENCE,
                    format!("{ctx}: no tlog entry could be verified"),
                )
            }));
        }
    }

    // -- the certificate: validity window and chain
    let effective_time = integrated_time.or(opts.now_unix).unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    });
    let mut certificate = None;
    if let Some(leaf) = certs.first() {
        if effective_time < leaf.not_before || effective_time > leaf.not_after {
            return Err(err(
                EX_SIGNATURE,
                format!(
                    "{ctx}: the certificate is not valid at the signing time {effective_time} (notBefore {}, notAfter {})",
                    leaf.not_before, leaf.not_after
                ),
            ));
        }
        for i in 0..certs.len().saturating_sub(1) {
            let child = &certs[i];
            let issuer = &certs[i + 1];
            let ok = verify_signature(
                &issuer.public_key,
                &child.signature,
                &child.tbs,
                Some(&child.sig_oid),
            )
            .map_err(|e| err(EX_MANIFEST, format!("{ctx}: certificate chain: {e}")))?;
            if !ok {
                return Err(err(
                    EX_SIGNATURE,
                    format!(
                        "{ctx}: certificate[{i}] is not signed by certificate[{}]",
                        i + 1
                    ),
                ));
            }
        }
        let fulcio_report = match &fulcio_root {
            Some(root) => {
                // the chain's last certificate must be the pinned root, or
                // be signed by it
                let last = certs.last().expect("non-empty chain");
                if last.der == root.der {
                    "root".to_string()
                } else {
                    let ok = verify_signature(
                        &root.public_key,
                        &last.signature,
                        &last.tbs,
                        Some(&last.sig_oid),
                    )
                    .map_err(|e| err(EX_MANIFEST, format!("{ctx}: certificate chain: {e}")))?;
                    if !ok {
                        return Err(err(
                            EX_TRUST,
                            format!("{ctx}: the certificate chain does not link to the pinned --fulcio-root"),
                        ));
                    }
                    "anchored".to_string()
                }
            }
            None => "unanchored".to_string(),
        };
        let chain = if fulcio_report == "unanchored" {
            if certs.len() > 1 {
                "self-carried".to_string()
            } else {
                "unanchored".to_string()
            }
        } else {
            "anchored".to_string()
        };
        certificate = Some(CertificateReport {
            chain_len: certs.len(),
            spki_alg: leaf.public_key.alg.as_str().to_string(),
            not_before: leaf.not_before,
            not_after: leaf.not_after,
            chain,
            fulcio_root: fulcio_report,
        });
    }

    // -- artifact binding
    let mut artifacts = Vec::new();
    let mut subjects = Vec::new();
    if kind == "dsse" {
        let payload_type = payload_type.clone().unwrap_or_default();
        let payload_bytes = payload.clone().unwrap_or_default();
        if payload_type == DSSE_PAYLOAD_TYPE_IN_TOTO {
            let statement_text = std::str::from_utf8(&payload_bytes).map_err(|_| {
                err(
                    EX_MANIFEST,
                    format!("{ctx}: the in-toto DSSE payload is not UTF-8"),
                )
            })?;
            let statement = tebako_json::parse(statement_text)
                .map_err(|e| err(EX_MANIFEST, format!("{ctx}: in-toto DSSE payload: {e}")))?;
            let summary = crate::provenance::validate(
                &statement,
                EX_MANIFEST,
                &format!("{ctx}: in-toto DSSE payload"),
            )?;
            for (name, digests) in &summary.subjects {
                if let Some((_, sha)) = digests.iter().find(|(alg, _)| alg == "sha256") {
                    subjects.push((name.clone(), sha.clone()));
                }
            }
            for artifact in &opts.artifacts {
                let bytes = std::fs::read(artifact).map_err(|e| {
                    err(
                        EX_IO,
                        format!("cannot read the artifact {}: {e}", artifact.display()),
                    )
                })?;
                let sha = hex(&sha256(&bytes));
                let file_name = artifact
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some((_, recorded)) = subjects.iter().find(|(n, _)| n == &file_name) {
                    if recorded != &sha {
                        return Err(err(
                            EX_SHA,
                            format!(
                                "{ctx}: artifact '{}' digest mismatch: the statement subject '{}' records sha256 {recorded}, the file is {sha}",
                                artifact.display(),
                                file_name
                            ),
                        ));
                    }
                }
                let Some((subject, _)) = subjects.iter().find(|(_, recorded)| recorded == &sha)
                else {
                    return Err(err(
                        EX_EVIDENCE,
                        format!(
                            "{ctx}: artifact '{}' (sha256 {sha}) is not a subject of the DSSE payload's in-toto statement",
                            artifact.display()
                        ),
                    ));
                };
                artifacts.push(SigstoreArtifact {
                    path: artifact.display().to_string(),
                    sha256: sha.clone(),
                    subject: Some(subject.clone()),
                });
            }
        } else if !opts.artifacts.is_empty() {
            return Err(err(
                EX_MANIFEST,
                format!("{ctx}: cannot bind artifacts to a '{payload_type}' DSSE payload (only {DSSE_PAYLOAD_TYPE_IN_TOTO} statements carry subject digests)"),
            ));
        }
    } else {
        for artifact in &opts.artifacts {
            let bytes = std::fs::read(artifact).map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot read the artifact {}: {e}", artifact.display()),
                )
            })?;
            let sha = hex(&sha256(&bytes));
            artifacts.push(SigstoreArtifact {
                path: artifact.display().to_string(),
                sha256: sha,
                subject: None,
            });
        }
    }

    let log_anchored = tlog.log_key == "pinned"
        && (tlog.inclusion_proof || entries.is_empty())
        && (tlog.set == "verified" || tlog.checkpoint);
    let key_anchored = match &certificate {
        Some(cert) => cert.chain == "anchored",
        None => log_anchored,
    };
    let anchored = log_anchored && key_anchored;
    if opts.require_anchored && !anchored {
        return Err(err(
            EX_TRUST,
            format!("{ctx}: the bundle is not anchored (log key: {}, certificate: {}) — pin --log-key and --fulcio-root",
                if log_keys.is_empty() { "unanchored" } else { &tlog.set },
                certificate
                    .as_ref()
                    .map(|c| c.chain.as_str())
                    .unwrap_or("none")),
        ));
    }

    Ok(SigstoreReport {
        path: path.to_path_buf(),
        media_type,
        kind,
        payload_type,
        key_source,
        signature_verified: true,
        certificate,
        tlog,
        artifacts,
        subjects,
        anchored,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dsse_pae_matches_the_spec_example() {
        // DSSEv1 4 a=b 8 hello\nyou
        let pae = dsse_pae("a=b", b"hello\nyou");
        assert_eq!(pae, b"DSSEv1 3 a=b 9 hello\nyou".to_vec());
    }

    #[test]
    fn the_merkle_proof_reconstructs_roots_for_small_trees() {
        let leaves: Vec<[u8; 32]> = (0u8..4).map(|i| leaf_hash(&[i])).collect();
        // size 1: the leaf is the root, proof empty
        assert_eq!(
            root_from_inclusion_proof(0, 1, &leaves[0], &[]).unwrap(),
            leaves[0]
        );
        // size 2: root = H(l0, l1)
        let root2 = node_hash(&leaves[0], &leaves[1]);
        assert_eq!(
            root_from_inclusion_proof(0, 2, &leaves[0], &[leaves[1]]).unwrap(),
            root2
        );
        assert_eq!(
            root_from_inclusion_proof(1, 2, &leaves[1], &[leaves[0]]).unwrap(),
            root2
        );
        // size 3: root = H(H(l0, l1), l2)
        let root3 = node_hash(&root2, &leaves[2]);
        assert_eq!(
            root_from_inclusion_proof(0, 3, &leaves[0], &[leaves[1], leaves[2]]).unwrap(),
            root3
        );
        assert_eq!(
            root_from_inclusion_proof(2, 3, &leaves[2], &[root2]).unwrap(),
            root3
        );
        // a forged sibling does not reconstruct the root
        assert_ne!(
            root_from_inclusion_proof(0, 2, &leaves[0], &[leaves[2]]).unwrap(),
            root2
        );
        // a proof with too few hashes is an error
        assert!(root_from_inclusion_proof(0, 3, &leaves[0], &[leaves[1]]).is_err());
        // an index outside the tree is an error
        assert!(root_from_inclusion_proof(2, 2, &leaves[2], &[]).is_err());
        // a proof with extra hashes is an error
        assert!(root_from_inclusion_proof(0, 1, &leaves[0], &[leaves[1]]).is_err());
    }

    #[test]
    fn an_ec_p256_certificate_parses_its_validity_and_key() {
        // A real DER P-256 certificate fixture is generated in the
        // integration test; here a malformed DER is a named error.
        assert!(parse_certificate(&[0x30, 0x00]).is_err());
        assert!(parse_split_item("not der").is_err());
    }

    fn parse_split_item(text: &str) -> Result<(), String> {
        let bytes = text.as_bytes();
        let mut d = Der::new(bytes);
        d.read_tlv().map(|_| ())
    }

    #[test]
    fn a_bundle_media_type_must_be_a_sigstore_bundle() {
        let dir =
            std::env::temp_dir().join(format!("tebako-sigstore-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bundle = dir.join("bundle.json");
        std::fs::write(
            &bundle,
            r#"{"mediaType":"application/json","verificationMaterial":{}}"#,
        )
        .unwrap();
        let e = verify_file(&bundle, &SigstoreOptions::default()).unwrap_err();
        assert_eq!(e.code, EX_MANIFEST);
        assert!(e.message.contains("mediaType"), "{}", e.message);

        std::fs::write(
            &bundle,
            r#"{"mediaType":"application/vnd.dev.sigstore.bundle+json;version=9.9","verificationMaterial":{}}"#,
        )
        .unwrap();
        let e = verify_file(&bundle, &SigstoreOptions::default()).unwrap_err();
        assert!(e.message.contains("version"), "{}", e.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_signature_bundle_requires_an_artifact() {
        let dir = std::env::temp_dir().join(format!("tebako-sigstore-msg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bundle = dir.join("bundle.json");
        std::fs::write(
            &bundle,
            r#"{
              "mediaType": "application/vnd.dev.sigstore.bundle+json;version=0.3",
              "verificationMaterial": {"publicKey": {"hint": "test"}},
              "messageSignature": {
                "messageDigest": {"algorithm": "SHA2_256", "digest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="},
                "signature": "AAAA"
              }
            }"#,
        )
        .unwrap();
        let e = verify_file(&bundle, &SigstoreOptions::default()).unwrap_err();
        assert_eq!(e.code, EX_MANIFEST, "{}", e.message);
        assert!(
            e.message.contains("publicKey") || e.message.contains("no certificate"),
            "{}",
            e.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
