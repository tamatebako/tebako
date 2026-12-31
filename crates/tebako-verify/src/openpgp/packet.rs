//! OpenPGP packet framing and the packet bodies verification needs:
//! public keys, signatures, signature subpackets (RFC 9580 §4, §5.2,
//! §5.5).

use super::PgpError;

/// Packet type IDs (RFC 9580 §4.3).
pub const TAG_SIGNATURE: u8 = 2;
pub const TAG_PUBLIC_KEY: u8 = 6;
pub const TAG_USER_ID: u8 = 13;
pub const TAG_PUBLIC_SUBKEY: u8 = 14;

/// One framed packet.
#[derive(Debug, Clone)]
pub struct Packet {
    pub tag: u8,
    pub body: Vec<u8>,
}

/// Split a binary OpenPGP stream into packets (RFC 9580 §4.2). Partial
/// body lengths (new format) are joined into the definite packet body.
pub fn parse_packets(bytes: &[u8]) -> Result<Vec<Packet>, PgpError> {
    let mut packets = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let header = bytes[pos];
        pos += 1;
        if header & 0x80 == 0 {
            return Err(PgpError::Packet(format!(
                "octet {:#04x} at offset {} is not a packet header (bit 7 clear)",
                header,
                pos - 1
            )));
        }
        if header & 0x40 == 0 {
            // Legacy format: length type in bits 1..0.
            let tag = (header >> 2) & 0x0F;
            let body = match header & 0x03 {
                0 => {
                    let len = *bytes
                        .get(pos)
                        .ok_or_else(|| PgpError::Packet("truncated legacy length".into()))?
                        as usize;
                    pos += 1;
                    take(bytes, &mut pos, len)?
                }
                1 => {
                    let raw = bytes
                        .get(pos..pos + 2)
                        .ok_or_else(|| PgpError::Packet("truncated legacy length".into()))?;
                    pos += 2;
                    take(
                        bytes,
                        &mut pos,
                        u16::from_be_bytes([raw[0], raw[1]]) as usize,
                    )?
                }
                2 => {
                    let raw = bytes
                        .get(pos..pos + 4)
                        .ok_or_else(|| PgpError::Packet("truncated legacy length".into()))?;
                    pos += 4;
                    take(
                        bytes,
                        &mut pos,
                        u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize,
                    )?
                }
                _ => {
                    // Indeterminate length: the rest of the stream.
                    let body = bytes[pos..].to_vec();
                    pos = bytes.len();
                    body
                }
            };
            packets.push(Packet { tag, body });
            continue;
        }
        let tag = header & 0x3F;
        let mut body = Vec::new();
        loop {
            let first = *bytes
                .get(pos)
                .ok_or_else(|| PgpError::Packet("truncated new-format length".into()))?;
            pos += 1;
            if first < 192 {
                body.extend_from_slice(&take(bytes, &mut pos, first as usize)?);
                break;
            } else if first <= 223 {
                let second = *bytes
                    .get(pos)
                    .ok_or_else(|| PgpError::Packet("truncated two-octet length".into()))?;
                pos += 1;
                let len = ((first as usize - 192) << 8) + second as usize + 192;
                body.extend_from_slice(&take(bytes, &mut pos, len)?);
                break;
            } else if first == 255 {
                let raw = bytes
                    .get(pos..pos + 4)
                    .ok_or_else(|| PgpError::Packet("truncated five-octet length".into()))?;
                pos += 4;
                let len = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
                body.extend_from_slice(&take(bytes, &mut pos, len)?);
                break;
            } else {
                // Partial body length: a power-of-two chunk, then another length.
                let len = 1usize << (first & 0x1F);
                body.extend_from_slice(&take(bytes, &mut pos, len)?);
            }
        }
        packets.push(Packet { tag, body });
    }
    Ok(packets)
}

fn take(bytes: &[u8], pos: &mut usize, len: usize) -> Result<Vec<u8>, PgpError> {
    let end = pos
        .checked_add(len)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| {
            PgpError::Packet(format!("packet body runs past the stream ({len} bytes)"))
        })?;
    let body = bytes[*pos..end].to_vec();
    *pos = end;
    Ok(body)
}

// ------------------------------------------------------------- public keys

/// A public key (primary or subkey) packet body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey {
    /// 6 for a primary key, 14 for a subkey.
    pub tag: u8,
    pub version: u8,
    pub created: u32,
    pub alg: u8,
    /// The algorithm-specific public key material.
    pub material: Vec<u8>,
    /// The complete packet body (version through the key material) — the
    /// input of the fingerprint and the signature-hash key prefix.
    pub body: Vec<u8>,
}

impl PublicKey {
    pub fn parse(tag: u8, body: &[u8]) -> Result<Self, PgpError> {
        if tag != TAG_PUBLIC_KEY && tag != TAG_PUBLIC_SUBKEY {
            return Err(PgpError::Malformed(format!(
                "packet tag {tag} is not a public key"
            )));
        }
        let version = *body
            .first()
            .ok_or_else(|| PgpError::Malformed("empty public key packet".into()))?;
        match version {
            4 => {
                if body.len() < 6 {
                    return Err(PgpError::Malformed("truncated v4 public key".into()));
                }
                Ok(PublicKey {
                    tag,
                    version,
                    created: u32::from_be_bytes([body[1], body[2], body[3], body[4]]),
                    alg: body[5],
                    material: body[6..].to_vec(),
                    body: body.to_vec(),
                })
            }
            6 => {
                if body.len() < 10 {
                    return Err(PgpError::Malformed("truncated v6 public key".into()));
                }
                let len = u32::from_be_bytes([body[6], body[7], body[8], body[9]]) as usize;
                if body.len() != 10 + len {
                    return Err(PgpError::Malformed(format!(
                        "v6 public key material length {len} disagrees with the packet body ({} bytes)",
                        body.len()
                    )));
                }
                Ok(PublicKey {
                    tag,
                    version,
                    created: u32::from_be_bytes([body[1], body[2], body[3], body[4]]),
                    alg: body[5],
                    material: body[10..].to_vec(),
                    body: body.to_vec(),
                })
            }
            other => Err(PgpError::Unsupported(format!(
                "public key packet version {other} (only v4 and v6 are verified)"
            ))),
        }
    }

    /// The full fingerprint: SHA-1 for v4, SHA-256 for v6 (RFC 9580 §5.5.4).
    pub fn fingerprint(&self) -> Vec<u8> {
        if self.version == 4 {
            let mut ctx = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
            ctx.update(&[0x99]);
            ctx.update(&(self.body.len() as u16).to_be_bytes());
            ctx.update(&self.body);
            ctx.finish().as_ref().to_vec()
        } else {
            use sha2::Digest as _;
            let mut h = sha2::Sha256::new();
            h.update([0x9B]);
            h.update((self.body.len() as u32).to_be_bytes());
            h.update(&self.body);
            h.finalize().to_vec()
        }
    }

    /// The key ID: the low 64 bits of a v4 fingerprint, the high 64 bits
    /// of a v6 fingerprint (RFC 9580 §5.5.4).
    pub fn keyid(&self) -> [u8; 8] {
        let fp = self.fingerprint();
        let mut id = [0u8; 8];
        if self.version == 4 {
            id.copy_from_slice(&fp[fp.len() - 8..]);
        } else {
            id.copy_from_slice(&fp[..8]);
        }
        id
    }

    /// The key's hash input for key-bound signatures (0x99 for v4, 0x9B
    /// for v6), with the version length field.
    pub fn hash_prefixed(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.body.len() + 5);
        if self.version == 4 {
            out.push(0x99);
            out.extend_from_slice(&(self.body.len() as u16).to_be_bytes());
        } else {
            out.push(0x9B);
            out.extend_from_slice(&(self.body.len() as u32).to_be_bytes());
        }
        out.extend_from_slice(&self.body);
        out
    }
}

// --------------------------------------------------------------- signatures

/// Signature subpacket type IDs (RFC 9580 §5.2.3.8).
pub const SUB_CREATION_TIME: u8 = 2;
pub const SUB_ISSUER_KEYID: u8 = 16;
pub const SUB_KEY_FLAGS: u8 = 27;
pub const SUB_EMBEDDED_SIGNATURE: u8 = 32;
pub const SUB_ISSUER_FINGERPRINT: u8 = 33;

/// One parsed signature packet.
#[derive(Debug, Clone)]
pub struct Signature {
    pub version: u8,
    pub sig_type: u8,
    pub pk_alg: u8,
    pub hash_alg: u8,
    /// The hashed subpacket bytes (the trailing part of `hashed_section`).
    pub hashed_subpackets: Vec<u8>,
    pub unhashed_subpackets: Vec<u8>,
    /// The left 16 bits of the hash value.
    pub hash_prefix: [u8; 2],
    /// The v6 salt (empty for v4 signatures).
    pub salt: Vec<u8>,
    /// The algorithm-specific signature material.
    pub material: Vec<u8>,
    /// The packet body from the version octet through the hashed
    /// subpacket body: the trailer prefix of RFC 9580 §5.2.4.
    pub hashed_section: Vec<u8>,
    pub issuer_fingerprint: Option<Vec<u8>>,
    pub issuer_keyid: Option<[u8; 8]>,
    pub embedded: Vec<Signature>,
    pub key_flags: Option<u8>,
    pub creation_time: Option<u32>,
}

/// A parsed subpacket.
#[derive(Debug, Clone)]
pub struct Subpacket {
    pub kind: u8,
    pub critical: bool,
    pub data: Vec<u8>,
}

impl Signature {
    /// Parse a signature packet body (v4 or v6; v3 is unsupported).
    pub fn parse(body: &[u8]) -> Result<Self, PgpError> {
        if body.len() < 4 {
            return Err(PgpError::Malformed("truncated signature packet".into()));
        }
        let version = body[0];
        let (hashed_len, hashed_at, hashed_len_size) = match version {
            4 => {
                if body.len() < 6 {
                    return Err(PgpError::Malformed("truncated v4 signature".into()));
                }
                (
                    u16::from_be_bytes([body[4], body[5]]) as usize,
                    6usize,
                    2usize,
                )
            }
            6 => {
                if body.len() < 8 {
                    return Err(PgpError::Malformed("truncated v6 signature".into()));
                }
                (
                    u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize,
                    8usize,
                    4usize,
                )
            }
            other => {
                return Err(PgpError::Unsupported(format!(
                    "signature packet version {other} (only v4 and v6 are verified)"
                )))
            }
        };
        let sig_type = body[1];
        let pk_alg = body[2];
        let hash_alg = body[3];
        let hashed_end = hashed_at + hashed_len;
        if body.len() < hashed_end + hashed_len_size {
            return Err(PgpError::Malformed(
                "signature hashed subpacket area runs past the packet".into(),
            ));
        }
        let hashed_subpackets = body[hashed_at..hashed_end].to_vec();
        let hashed_section = body[..hashed_end].to_vec();
        let mut pos = hashed_end;
        let unhashed_len = if version == 4 {
            let raw = body[pos..pos + 2].to_vec();
            pos += 2;
            u16::from_be_bytes([raw[0], raw[1]]) as usize
        } else {
            let raw = body[pos..pos + 4].to_vec();
            pos += 4;
            u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize
        };
        if body.len() < pos + unhashed_len + 2 {
            return Err(PgpError::Malformed(
                "signature unhashed subpacket area runs past the packet".into(),
            ));
        }
        let unhashed_subpackets = body[pos..pos + unhashed_len].to_vec();
        pos += unhashed_len;
        let hash_prefix = [body[pos], body[pos + 1]];
        pos += 2;
        let mut salt = Vec::new();
        if version == 6 {
            let salt_len = *body
                .get(pos)
                .ok_or_else(|| PgpError::Malformed("truncated v6 signature salt".into()))?
                as usize;
            pos += 1;
            if body.len() < pos + salt_len {
                return Err(PgpError::Malformed(
                    "v6 signature salt runs past the packet".into(),
                ));
            }
            salt = body[pos..pos + salt_len].to_vec();
            pos += salt_len;
        }
        let material = body[pos..].to_vec();
        let mut sig = Signature {
            version,
            sig_type,
            pk_alg,
            hash_alg,
            hashed_subpackets,
            unhashed_subpackets,
            hash_prefix,
            salt,
            material,
            hashed_section,
            issuer_fingerprint: None,
            issuer_keyid: None,
            embedded: Vec::new(),
            key_flags: None,
            creation_time: None,
        };
        sig.collect_subpackets()?;
        Ok(sig)
    }

    fn collect_subpackets(&mut self) -> Result<(), PgpError> {
        let mut embedded = Vec::new();
        for area in [&self.hashed_subpackets, &self.unhashed_subpackets] {
            for sp in parse_subpackets(area)? {
                if sp.critical && !is_known_subpacket(sp.kind) {
                    return Err(PgpError::Malformed(format!(
                        "unknown critical signature subpacket {}",
                        sp.kind
                    )));
                }
                match sp.kind {
                    SUB_CREATION_TIME if sp.data.len() == 4 => {
                        self.creation_time = Some(u32::from_be_bytes([
                            sp.data[0], sp.data[1], sp.data[2], sp.data[3],
                        ]));
                    }
                    SUB_ISSUER_KEYID if sp.data.len() == 8 => {
                        let mut id = [0u8; 8];
                        id.copy_from_slice(&sp.data);
                        self.issuer_keyid.get_or_insert(id);
                    }
                    SUB_ISSUER_FINGERPRINT if sp.data.len() >= 21 => {
                        let fp_version = sp.data[0];
                        let expected = match fp_version {
                            4 => 21,
                            6 => 33,
                            other => {
                                return Err(PgpError::Malformed(format!(
                                "issuer fingerprint subpacket carries unknown key version {other}"
                            )))
                            }
                        };
                        if sp.data.len() != expected {
                            return Err(PgpError::Malformed(
                                "issuer fingerprint subpacket length disagrees with its key version"
                                    .into(),
                            ));
                        }
                        if fp_version != self.version {
                            return Err(PgpError::Malformed(format!(
                                "issuer fingerprint version {fp_version} disagrees with signature version {}",
                                self.version
                            )));
                        }
                        self.issuer_fingerprint.get_or_insert(sp.data[1..].to_vec());
                    }
                    SUB_KEY_FLAGS if !sp.data.is_empty() => {
                        self.key_flags = Some(sp.data[0]);
                    }
                    SUB_EMBEDDED_SIGNATURE => {
                        embedded.push(Signature::parse(&sp.data)?);
                    }
                    _ => {}
                }
            }
        }
        self.embedded = embedded;
        Ok(())
    }

    /// The trailer of RFC 9580 §5.2.4: the hashed section, the version
    /// octet, 0xFF, and the 4-octet length of the hashed section.
    pub fn trailer(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.hashed_section.len() + 6);
        out.extend_from_slice(&self.hashed_section);
        out.push(self.version);
        out.push(0xFF);
        out.extend_from_slice(&(self.hashed_section.len() as u32).to_be_bytes());
        out
    }

    /// The issuer keyid: the issuer fingerprint's keyid when the
    /// fingerprint is present (v6 signatures carry no usable issuer
    /// keyid), else the issuer keyid subpacket.
    pub fn issuer_keyid_resolved(&self) -> Option<[u8; 8]> {
        if let Some(fp) = &self.issuer_fingerprint {
            let mut id = [0u8; 8];
            if fp.len() == 20 {
                id.copy_from_slice(&fp[12..20]);
            } else if fp.len() == 32 {
                id.copy_from_slice(&fp[..8]);
            } else {
                return None;
            }
            return Some(id);
        }
        self.issuer_keyid
    }
}

fn is_known_subpacket(kind: u8) -> bool {
    matches!(kind, 2 | 3 | 4 | 5 | 6 | 7 | 9 | 11 | 12 | 16 | 20..=39 | 40..=49)
}

/// Split a subpacket area into subpackets (RFC 9580 §5.2.3.7).
pub fn parse_subpackets(area: &[u8]) -> Result<Vec<Subpacket>, PgpError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < area.len() {
        let first = area[pos];
        let (len, header_len) = if first < 192 {
            (first as usize, 1usize)
        } else if first < 255 {
            let second = *area
                .get(pos + 1)
                .ok_or_else(|| PgpError::Malformed("truncated subpacket length".into()))?;
            (
                ((first as usize - 192) << 8) + second as usize + 192,
                2usize,
            )
        } else {
            let raw = area
                .get(pos + 1..pos + 5)
                .ok_or_else(|| PgpError::Malformed("truncated subpacket length".into()))?;
            (
                u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize,
                5usize,
            )
        };
        if len == 0 {
            return Err(PgpError::Malformed(
                "zero-length signature subpacket".into(),
            ));
        }
        let body_start = pos + header_len;
        let end = body_start
            .checked_add(len)
            .filter(|end| *end <= area.len())
            .ok_or_else(|| PgpError::Malformed("subpacket runs past its area".into()))?;
        let type_octet = area[body_start];
        out.push(Subpacket {
            kind: type_octet & 0x7F,
            critical: type_octet & 0x80 != 0,
            data: area[body_start + 1..end].to_vec(),
        });
        pos = end;
    }
    Ok(out)
}

// ----------------------------------------------------- algorithm material

/// Standard Ed25519Legacy curve OID (1.3.6.1.4.1.11591.15.1).
const ED25519_LEGACY_OID: [u8; 9] = [0x2B, 0x06, 0x01, 0x04, 0x01, 0xDA, 0x47, 0x0F, 0x01];

/// The Ed25519Legacy curve OID length (one octet prefix) + OID.
pub const ED25519_LEGACY_MATERIAL_PREFIX: usize = 1 + ED25519_LEGACY_OID.len();

/// Parse an MPI (RFC 9580 §3.2) at `pos`, returning its raw value bytes.
pub fn read_mpi(data: &[u8], pos: &mut usize) -> Result<Vec<u8>, PgpError> {
    if data.len() < *pos + 2 {
        return Err(PgpError::Malformed("truncated MPI".into()));
    }
    let bits = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize;
    *pos += 2;
    let bytes = bits.div_ceil(8);
    if data.len() < *pos + bytes {
        return Err(PgpError::Malformed("MPI runs past its packet".into()));
    }
    let value = data[*pos..*pos + bytes].to_vec();
    *pos += bytes;
    Ok(value)
}

/// The verification material of a signing key, derived from a public key
/// packet's algorithm-specific bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigningKey {
    /// Algorithm 22, EdDSALegacy over Ed25519Legacy (the tebako roots).
    Ed25519Legacy([u8; 32]),
    /// Algorithm 27, pure Ed25519 (RFC 9580 §5.5.5.9).
    Ed25519([u8; 32]),
    /// Algorithm 30, the RFC 9980 composite ML-DSA-65+Ed25519.
    MlDsa65Ed25519 {
        ed25519: [u8; 32],
        ml_dsa: Box<[u8; 1952]>,
    },
    /// Algorithm 31, the RFC 9980 composite ML-DSA-87+Ed448 — the CNSA
    /// 2.0 profile arm (spec 09 §5c).
    MlDsa87Ed448 {
        ed448: [u8; 57],
        ml_dsa: Box<[u8; 2592]>,
    },
}

impl PublicKey {
    /// The key's EdDSA verification material, or `None` when the key is
    /// not a signing key this verifier implements (an ECDH subkey, say).
    /// A signing algorithm this verifier should support but cannot parse
    /// is a named `Malformed` error.
    pub fn signing_key(&self) -> Result<Option<SigningKey>, PgpError> {
        match self.alg {
            22 => {
                // OID length + OID, then the MPI of 0x40 || point.
                if self.material.is_empty() {
                    return Err(PgpError::Malformed(
                        "EdDSALegacy key carries no curve OID".into(),
                    ));
                }
                let oid_len = self.material[0] as usize;
                if self.material.len() < 1 + oid_len {
                    return Err(PgpError::Malformed(
                        "truncated EdDSALegacy curve OID".into(),
                    ));
                }
                if self.material[1..1 + oid_len] != ED25519_LEGACY_OID {
                    return Err(PgpError::Unsupported(
                        "EdDSALegacy key over a curve other than Ed25519Legacy".into(),
                    ));
                }
                let mut pos = 1 + oid_len;
                let mpi = read_mpi(&self.material, &mut pos)?;
                if mpi.len() != 33 || mpi[0] != 0x40 {
                    return Err(PgpError::Malformed(
                        "Ed25519Legacy public key MPI is not 0x40 || 32-byte point".into(),
                    ));
                }
                let mut key = [0u8; 32];
                key.copy_from_slice(&mpi[1..]);
                Ok(Some(SigningKey::Ed25519Legacy(key)))
            }
            27 => {
                if self.material.len() != 32 {
                    return Err(PgpError::Malformed(format!(
                        "Ed25519 public key material is {} bytes, expected 32",
                        self.material.len()
                    )));
                }
                let mut key = [0u8; 32];
                key.copy_from_slice(&self.material);
                Ok(Some(SigningKey::Ed25519(key)))
            }
            30 => {
                if self.version != 6 {
                    return Err(PgpError::Malformed(
                        "the ML-DSA-65+Ed25519 composite is v6-only (RFC 9980 §5.3.2)".into(),
                    ));
                }
                if self.material.len() != 32 + 1952 {
                    return Err(PgpError::Malformed(format!(
                        "ML-DSA-65+Ed25519 public key material is {} bytes, expected 1984",
                        self.material.len()
                    )));
                }
                let mut ed = [0u8; 32];
                ed.copy_from_slice(&self.material[..32]);
                let mut mldsa = Box::new([0u8; 1952]);
                mldsa.copy_from_slice(&self.material[32..]);
                Ok(Some(SigningKey::MlDsa65Ed25519 {
                    ed25519: ed,
                    ml_dsa: mldsa,
                }))
            }
            31 => {
                if self.version != 6 {
                    return Err(PgpError::Malformed(
                        "the ML-DSA-87+Ed448 composite is v6-only (RFC 9980 §5.3.2)".into(),
                    ));
                }
                if self.material.len() != 57 + 2592 {
                    return Err(PgpError::Malformed(format!(
                        "ML-DSA-87+Ed448 public key material is {} bytes, expected 2649",
                        self.material.len()
                    )));
                }
                let mut ed = [0u8; 57];
                ed.copy_from_slice(&self.material[..57]);
                let mut mldsa = Box::new([0u8; 2592]);
                mldsa.copy_from_slice(&self.material[57..]);
                Ok(Some(SigningKey::MlDsa87Ed448 {
                    ed448: ed,
                    ml_dsa: mldsa,
                }))
            }
            18 | 25 => Ok(None),
            other => Err(PgpError::Unsupported(format!(
                "public key algorithm {other} is not a signing algorithm this verifier implements"
            ))),
        }
    }
}

/// The two EdDSA signature components of an Ed25519Legacy (alg 22)
/// signature: each MPI is a 32-octet native (little-endian) value with
/// leading zero octets elided by the MPI encoding, so left-padding the
/// MPI body to 32 octets restores the native bytes.
pub fn parse_ed25519_legacy_sig(material: &[u8]) -> Result<[u8; 64], PgpError> {
    let mut pos = 0usize;
    let r = read_mpi(material, &mut pos)?;
    let s = read_mpi(material, &mut pos)?;
    if pos != material.len() {
        return Err(PgpError::Malformed(
            "trailing octets after the EdDSA signature MPIs".into(),
        ));
    }
    let mut out = [0u8; 64];
    if r.len() > 32 || s.len() > 32 {
        return Err(PgpError::Malformed(
            "EdDSA signature MPI wider than 32 octets".into(),
        ));
    }
    out[32 - r.len()..32].copy_from_slice(&r);
    out[64 - s.len()..64].copy_from_slice(&s);
    Ok(out)
}
