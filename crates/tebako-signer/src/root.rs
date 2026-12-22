//! Root-of-trust rotation: the successor-key statement.
//!
//! A successor statement binds the CURRENT root fingerprint to its
//! SUCCESSOR, signed by the current root key. Machines that trust the
//! current root can forward their trust through a chain of such
//! statements without any out-of-band step (item 29's rotation story):
//! starting from the embedded root fingerprint, each verified statement
//! moves the trusted root to its successor.
//!
//! Wire format (one file, canonical):
//!
//! ```text
//! -----BEGIN TEBAKO SUCCESSOR STATEMENT-----
//! format: TEBAKO-ROOT-SUCCESSOR-V1
//! predecessor: <40-hex (v4) or 64-hex (v6) fingerprint>
//! successor: <40-hex (v4) or 64-hex (v6) fingerprint>
//! created: <unix seconds>
//! -----BEGIN PGP SIGNATURE-----
//! <armored detached OpenPGP signature over the four body lines>
//! ```
//!
//! The successor's PUBLIC key is distributed through the normal public
//! channel (tebako.org, keyring updates); the statement only proves the
//! rotation is authorized, so the channel it travels by does not matter.
//!
//! The companion revocation statement (`TEBAKO-ROOT-REVOCATION-V1`,
//! spec 09 §8) is decoded by [`parse_revocation_statement`]: format,
//! revoked fingerprint, created time, and a `compromise | retired |
//! superseded` reason, with the detached signature over the same
//! canonical-line body shape. Both statement grammars are published as
//! versioned schema cards (`docs/spec/schemas/successor-statement.yaml`,
//! `docs/spec/schemas/revocation-statement.yaml`).

use std::fmt::Write as _;

use crate::error::SignerError;
use crate::keys::keyid_bytes_from_fingerprint;
use crate::sign::{sign_detached_as, verify_detached, VerifyOutcome};

/// Statement format identifier.
pub const STATEMENT_FORMAT: &str = "TEBAKO-ROOT-SUCCESSOR-V1";
const BEGIN_STATEMENT: &str = "-----BEGIN TEBAKO SUCCESSOR STATEMENT-----";
const BEGIN_SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----";

/// Revocation statement format identifier (spec 09 §8).
pub const REVOCATION_FORMAT: &str = "TEBAKO-ROOT-REVOCATION-V1";
const BEGIN_REVOCATION_STATEMENT: &str = "-----BEGIN TEBAKO REVOCATION STATEMENT-----";

/// The reason class of a root revocation statement (spec 09 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevocationReason {
    Compromise,
    Retired,
    Superseded,
}

impl RevocationReason {
    /// Parse the schema's `reason:` token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "compromise" => Some(Self::Compromise),
            "retired" => Some(Self::Retired),
            "superseded" => Some(Self::Superseded),
            _ => None,
        }
    }

    /// The canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compromise => "compromise",
            Self::Retired => "retired",
            Self::Superseded => "superseded",
        }
    }
}

/// A parsed revocation statement (spec 09 §8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevocationStatement {
    /// The revoked root fingerprint.
    pub fingerprint: String,
    /// Statement creation time (unix seconds, informational).
    pub created_unix: u64,
    /// Revocation reason class.
    pub reason: RevocationReason,
}

/// A parsed successor statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuccessorStatement {
    /// The current (signing) root fingerprint this statement rotates FROM.
    pub predecessor_fingerprint: String,
    /// The successor root fingerprint this statement rotates TO.
    pub successor_fingerprint: String,
    /// Statement creation time (unix seconds, informational).
    pub created_unix: u64,
}

fn canonical_body(
    predecessor_fingerprint: &str,
    successor_fingerprint: &str,
    created_unix: u64,
) -> Vec<u8> {
    format!(
        "format: {STATEMENT_FORMAT}\npredecessor: {predecessor_fingerprint}\nsuccessor: {successor_fingerprint}\ncreated: {created_unix}\n"
    )
    .into_bytes()
}

fn check_fingerprint(fp: &str, what: &str) -> Result<(), SignerError> {
    // The version-keyed grammar (spec 09 §9's anchor identity): a v4 key's
    // fingerprint is 40 hex (SHA-1), a v6 key's is 64 hex (SHA-256, RFC
    // 9580 §5.5.4) — the dual-mode anchor mints at v6 (spec 09 §7), so a
    // successor statement rotating TO it must carry the 64-hex form.
    let ok = matches!(fp.len(), 40 | 64) && fp.bytes().all(|b| b.is_ascii_hexdigit());
    if ok {
        Ok(())
    } else {
        Err(SignerError::Sign(format!(
            "invalid {what} fingerprint (want 40 hex (v4) or 64 hex (v6)): {fp}"
        )))
    }
}

/// Produce a successor statement: the current root (identified by
/// `predecessor_fingerprint`, whose secret key signs) certifies
/// `successor_fingerprint` as the next root.
pub fn sign_successor_statement(
    secret_key: &[u8],
    predecessor_fingerprint: &str,
    successor_fingerprint: &str,
) -> Result<Vec<u8>, SignerError> {
    check_fingerprint(predecessor_fingerprint, "predecessor")?;
    check_fingerprint(successor_fingerprint, "successor")?;

    let created = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let body = canonical_body(predecessor_fingerprint, successor_fingerprint, created);
    // The root's PRIMARY signs its own rotation (spec 09 §2) — the
    // ceremony's certification act, not an artifact signature.
    let signature = sign_detached_as(&body, secret_key, predecessor_fingerprint)?;
    let signature = rnp::armor_bytes(&signature, rnp::ops::ArmorType::Signature)
        .map_err(|e| SignerError::Sign(e.to_string()))?;

    let mut out = Vec::new();
    out.extend_from_slice(BEGIN_STATEMENT.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&body);
    out.extend_from_slice(BEGIN_SIGNATURE.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(&signature);
    Ok(out)
}

/// Parse a successor statement (format, fields, dearmored signature) —
/// no trust evaluation. Returns the statement, the canonical body bytes,
/// and the dearmored detached signature.
pub fn parse_successor_statement(
    statement: &[u8],
) -> Result<(SuccessorStatement, Vec<u8>, Vec<u8>), SignerError> {
    let text = std::str::from_utf8(statement)
        .map_err(|_| SignerError::Verify("successor statement is not UTF-8".into()))?;
    let Some(begin) = text.find(BEGIN_STATEMENT) else {
        return Err(SignerError::Verify(
            "no TEBAKO SUCCESSOR STATEMENT marker".into(),
        ));
    };
    let body_start = begin + BEGIN_STATEMENT.len();
    let Some(sig_start) = text.find(BEGIN_SIGNATURE) else {
        return Err(SignerError::Verify("no PGP SIGNATURE marker".into()));
    };
    if sig_start <= body_start {
        return Err(SignerError::Verify("malformed successor statement".into()));
    }
    let body = &text[body_start..sig_start];
    let body = body.strip_prefix('\n').unwrap_or(body);
    let signature = &text[sig_start + BEGIN_SIGNATURE.len()..];
    let signature = signature.as_bytes();

    let mut format = "";
    let mut predecessor = "";
    let mut successor = "";
    let mut created = 0u64;
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("format: ") {
            format = v.trim();
        } else if let Some(v) = line.strip_prefix("predecessor: ") {
            predecessor = v.trim();
        } else if let Some(v) = line.strip_prefix("successor: ") {
            successor = v.trim();
        } else if let Some(v) = line.strip_prefix("created: ") {
            created = v.trim().parse().unwrap_or(0);
        }
    }
    if format != STATEMENT_FORMAT {
        return Err(SignerError::Verify(format!(
            "unsupported successor statement format: {format:?}"
        )));
    }
    check_fingerprint(predecessor, "predecessor")
        .map_err(|e| SignerError::Verify(e.to_string()))?;
    check_fingerprint(successor, "successor").map_err(|e| SignerError::Verify(e.to_string()))?;

    let signature = rnp::dearmor_bytes(signature)
        .map_err(|e| SignerError::Verify(format!("signature block does not dearmor: {e}")))?;

    Ok((
        SuccessorStatement {
            predecessor_fingerprint: predecessor.to_uppercase(),
            successor_fingerprint: successor.to_uppercase(),
            created_unix: created,
        },
        body.as_bytes().to_vec(),
        signature,
    ))
}

/// Parse a revocation statement (format, fields, dearmored signature) —
/// no trust evaluation. Returns the statement, the canonical body bytes,
/// and the dearmored detached signature.
pub fn parse_revocation_statement(
    statement: &[u8],
) -> Result<(RevocationStatement, Vec<u8>, Vec<u8>), SignerError> {
    let text = std::str::from_utf8(statement)
        .map_err(|_| SignerError::Verify("revocation statement is not UTF-8".into()))?;
    let Some(begin) = text.find(BEGIN_REVOCATION_STATEMENT) else {
        return Err(SignerError::Verify(
            "no TEBAKO REVOCATION STATEMENT marker".into(),
        ));
    };
    let body_start = begin + BEGIN_REVOCATION_STATEMENT.len();
    let Some(sig_start) = text.find(BEGIN_SIGNATURE) else {
        return Err(SignerError::Verify("no PGP SIGNATURE marker".into()));
    };
    if sig_start <= body_start {
        return Err(SignerError::Verify("malformed revocation statement".into()));
    }
    let body = &text[body_start..sig_start];
    let body = body.strip_prefix('\n').unwrap_or(body);
    let signature = &text[sig_start + BEGIN_SIGNATURE.len()..];
    let signature = signature.as_bytes();

    let mut format = "";
    let mut fingerprint = "";
    let mut created: Option<u64> = None;
    let mut reason: Option<RevocationReason> = None;
    for line in body.lines() {
        if let Some(v) = line.strip_prefix("format: ") {
            format = v.trim();
        } else if let Some(v) = line.strip_prefix("fingerprint: ") {
            fingerprint = v.trim();
        } else if let Some(v) = line.strip_prefix("created: ") {
            let v = v.trim();
            let parsed = v.parse().map_err(|_| {
                SignerError::Verify(format!(
                    "malformed revocation statement: created is not a base-10 unsigned integer: {v:?}"
                ))
            })?;
            created = Some(parsed);
        } else if let Some(v) = line.strip_prefix("reason: ") {
            let v = v.trim();
            reason = Some(RevocationReason::parse(v).ok_or_else(|| {
                SignerError::Verify(format!(
                    "invalid revocation statement reason: {v:?} (want compromise | retired | superseded)"
                ))
            })?);
        }
    }
    if format != REVOCATION_FORMAT {
        return Err(SignerError::Verify(format!(
            "unsupported revocation statement format: {format:?}"
        )));
    }
    check_fingerprint(fingerprint, "fingerprint")
        .map_err(|e| SignerError::Verify(e.to_string()))?;
    let created = created.ok_or_else(|| {
        SignerError::Verify("malformed revocation statement: missing created".into())
    })?;
    let reason = reason.ok_or_else(|| {
        SignerError::Verify("malformed revocation statement: missing reason".into())
    })?;

    let signature = rnp::dearmor_bytes(signature)
        .map_err(|e| SignerError::Verify(format!("signature block does not dearmor: {e}")))?;

    Ok((
        RevocationStatement {
            fingerprint: fingerprint.to_uppercase(),
            created_unix: created,
            reason,
        },
        body.as_bytes().to_vec(),
        signature,
    ))
}

/// Parse + verify a successor statement against the trusted keyring.
/// Returns the statement and the signature's trust classification
/// ([`VerifyOutcome::Trusted`] when the predecessor's key is trusted and
/// the signature is valid).
pub fn verify_successor_statement(
    trusted_keyring: &[u8],
    statement: &[u8],
) -> Result<(SuccessorStatement, VerifyOutcome), SignerError> {
    let (stmt, body, signature) = parse_successor_statement(statement)?;
    let keyid = keyid_bytes_from_fingerprint(&stmt.predecessor_fingerprint)?;
    let outcome = verify_detached(trusted_keyring, &body, &signature, &keyid)?;
    Ok((stmt, outcome))
}

/// Evaluate a rotation chain: starting at `root_fingerprint`, walk the
/// statements by matching each hop's predecessor to the current root —
/// statements arrive in arbitrary order (directory scans, filename
/// sorting), so positional order is never assumed. The signature is
/// verified only for the statement taken at each hop; every statement is
/// consumed at most once, so gaps, misorderings, and cycles all
/// terminate in a named error. STRICT: any unclaimable or unverifiable
/// statement fails the whole chain. Returns the final root fingerprint
/// after the last verified rotation.
pub fn apply_successor_chain(
    root_fingerprint: &str,
    trusted_keyring: &[u8],
    statements: &[Vec<u8>],
) -> Result<String, SignerError> {
    let mut current = root_fingerprint.to_uppercase();
    check_fingerprint(&current, "root")?;
    let mut pending: Vec<(SuccessorStatement, Vec<u8>, Vec<u8>)> = statements
        .iter()
        .map(|s| parse_successor_statement(s))
        .collect::<Result<_, _>>()?;
    while !pending.is_empty() {
        let Some(idx) = pending
            .iter()
            .position(|(stmt, _, _)| stmt.predecessor_fingerprint == current)
        else {
            let available: Vec<&str> = pending
                .iter()
                .map(|(stmt, _, _)| stmt.predecessor_fingerprint.as_str())
                .collect();
            return Err(SignerError::Verify(format!(
                "successor chain broken: predecessors {available:?} does not match the current root {current}"
            )));
        };
        let (stmt, body, signature) = pending.swap_remove(idx);
        let keyid = keyid_bytes_from_fingerprint(&stmt.predecessor_fingerprint)?;
        match verify_detached(trusted_keyring, &body, &signature, &keyid)? {
            VerifyOutcome::Trusted(_) => {
                current = stmt.successor_fingerprint;
            }
            VerifyOutcome::Untrusted(keyid) => {
                return Err(SignerError::Trust(format!(
                    "successor statement signed by an untrusted key {keyid}"
                )));
            }
            VerifyOutcome::Invalid(_) => {
                return Err(SignerError::Verify(
                    "successor statement has an invalid signature".into(),
                ));
            }
        }
    }
    Ok(current)
}

/// Walk the rotation chain from `root_fingerprint` as far as it VERIFIES,
/// returning the verified trust path `[root, …, furthest reachable]`.
/// TOLERANT: the walk stops at the first hop that is unclaimed,
/// untrusted, or invalid — anything beyond a broken link is unreachable
/// anyway, and every fingerprint in the returned path was reached through
/// verified links only. Statements arrive in arbitrary order; each is
/// consumed at most once. This is the membership oracle for consumers
/// whose signer may be ANY link of the chain, not only its tip.
pub fn successor_chain_path(
    root_fingerprint: &str,
    trusted_keyring: &[u8],
    statements: &[Vec<u8>],
) -> Vec<String> {
    let mut current = root_fingerprint.to_uppercase();
    let mut path = vec![current.clone()];
    let mut pending: Vec<(SuccessorStatement, Vec<u8>, Vec<u8>)> = statements
        .iter()
        .map(|s| parse_successor_statement(s))
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    while let Some(idx) = pending
        .iter()
        .position(|(stmt, _, _)| stmt.predecessor_fingerprint == current)
    {
        let (stmt, body, signature) = pending.swap_remove(idx);
        let Ok(keyid) = keyid_bytes_from_fingerprint(&stmt.predecessor_fingerprint) else {
            break;
        };
        let Ok(outcome) = verify_detached(trusted_keyring, &body, &signature, &keyid) else {
            break;
        };
        match outcome {
            VerifyOutcome::Trusted(_) => {
                current = stmt.successor_fingerprint;
                path.push(current.clone());
            }
            VerifyOutcome::Untrusted(_) | VerifyOutcome::Invalid(_) => break,
        }
    }
    path
}

/// Format a fingerprint for display (first 8 + last 16 hex chars).
pub fn short_fingerprint(fp: &str) -> String {
    if fp.len() > 24 {
        let mut s = String::new();
        let _ = write!(s, "{}…{}", &fp[..8], &fp[fp.len() - 16..]);
        s
    } else {
        fp.to_string()
    }
}

// ---------------------------------------------------------------------
// The embedded first-party root (spec 09 §2 + §9)
// ---------------------------------------------------------------------

/// The dual-mode v6 anchor (spec 09 §2's root; RFC 9580, so a 64-hex
/// fingerprint), minted 2026-12-12: one identity carrying a classical
/// Ed25519 signing arm and the PQC ML-DSA-65+Ed25519 arm (RFC 9980).
/// The ceremony record's SSOT for the value the bootstrap carries as
/// `EMBEDDED_ROOT_FINGERPRINT` — the bootstrap keeps its own literal
/// (it builds WITHOUT this crate when `openpgp-verify` is off);
/// tebako-cli's tests assert the two agree. Byte-identical with
/// `https://www.tebako.org/.well-known/tebako-key.asc`.
pub const V6_ROOT_FINGERPRINT: &str =
    "35E2CD4C9786D6F6AD8A1C31C89A8F23E00AF6B48863E3C1F10D93409659298E";

/// The v6 anchor's armored public key (both arms).
pub const V6_ROOT_PUBLIC_KEY: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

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
-----END PGP PUBLIC KEY BLOCK-----"#;

/// The 2026-09-09 classical Ed25519 root (v4, 40-hex fingerprint) — the
/// root every build can read, and the v6 anchor's predecessor.
pub const V4_ROOT_FINGERPRINT: &str = "9E210CA8E9FDE9E6587740B2EFC3C250F7862A48";

/// The classical root's armored public key — byte-identical with
/// `https://www.tebako.org/.well-known/tebako-key-2026-09-09.asc`.
pub const V4_ROOT_PUBLIC_KEY: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEaqEttxYJKwYBBAHaRw8BAQdAQ9aJGss4ei8aArTRLHeUtOgAz1zlnw+JRu8Y
6HuGRcO0LXRhbWF0ZWJha28gcm9vdCAoY2xhc3NpY2FsKSA8cm9vdEB0ZWJha28u
b3JnPoivBBMWCgBXFiEEniEMqOn96eZYd0Cy78PCUPeGKkgFAmqhLbcbFIAAAAAA
BAAObWFudTIsMi41KzEuMTIsMCwzAhsBBQsJCAcCAiICBhUKCQgLAgQWAgMBAh4H
AheAAAoJEO/DwlD3hipIH1IA/j/VFOmgaiPQMVtioApA2MHywksYwEm+PTwlNGwB
QbGiAP41hDmHUQXhOKUFshzxjsA03R3eDwu8QoB6qtc71tY1DrgzBGqhLfsWCSsG
AQQB2kcPAQEHQJnJ/w917M45IsuTicHF8AUuoRlOS1lOG+NoLRZfpVn2iQELBBgW
CgA8FiEEniEMqOn96eZYd0Cy78PCUPeGKkgFAmqhLfsbFIAAAAAABAAObWFudTIs
Mi41KzEuMTIsMCwzAhsCAIEJEO/DwlD3hipIdiAEGRYKAB0WIQTkVZIau8Pn2blz
K/56Q31zgqPPWgUCaqEt+wAKCRB6Q31zgqPPWnXiAQC22wIPOaGgGuBvAytHmEwO
Phvhel6PktQUND+DYDcapAEA3GqCPkmH2xa9pFiuP9nWb15cmsQh2jFuuWB6OB6G
hQStsAD/SCuSbO/S9u0J4ubcBBAPZ0irYNHUWYMvBi0I47W0SbwA/RAcmoAyfDzr
wvm1aEaAkxZRXK4PsQw/u/RLwDPMpLwJuDgEaqEt/RIKKwYBBAGXVQEFAQEHQL+M
G3+rmdDRuAejNTXPYcHdg+Gk/Gvy0anBmhrjMzo2AwEIB4iUBBgWCgA8FiEEniEM
qOn96eZYd0Cy78PCUPeGKkgFAmqhLf0bFIAAAAAABAAObWFudTIsMi41KzEuMTIs
MCwzAhsMAAoJEO/DwlD3hipIW04A/303fBIF0M+48T9tzzTz/hXyqpzPgNxZV1JJ
6Yv2Bpg5AQC29iNf9hj7wp93ZMzIDOVyUFhtk5NGTwT5G66NxP/UCw==
=jH00
-----END PGP PUBLIC KEY BLOCK-----"#;

const PREDECESSORS: &[(&str, &str)] = &[(V4_ROOT_FINGERPRINT, V4_ROOT_PUBLIC_KEY)];

/// Whether this build's librnp can read the v6 anchor — PROBED once,
/// never assumed. Every shipped flavor carries the crypto refresh
/// (tebako-signer requests `pqc` on unix, windows-msvc and windows-gnu),
/// but a classical system librnp cannot parse a v6 packet at all, and
/// feeding it the anchor fails the WHOLE keyring load: such a build
/// keeps the classical root and never embeds the anchor. The flavor is
/// a link-time fact the crate cannot see at compile time, and a wrong
/// guess here is every verification on the build failing at once.
pub fn v6_anchor_readable() -> bool {
    static READABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *READABLE.get_or_init(|| {
        let Ok(anchor) = rnp::dearmor_bytes(V6_ROOT_PUBLIC_KEY.as_bytes()) else {
            return false;
        };
        let Ok(ctx) = rnp::Context::new() else {
            return false;
        };
        ctx.load_keys(rnp::KeyringFormat::Gpg, &anchor, rnp::LoadSaveFlags::PUBLIC)
            .is_ok()
    })
}

/// The root in effect on THIS build: the v6 anchor where the build's
/// librnp can read it, else the classical v4 root.
pub fn root_fingerprint() -> &'static str {
    if v6_anchor_readable() {
        V6_ROOT_FINGERPRINT
    } else {
        V4_ROOT_FINGERPRINT
    }
}

/// The root in effect's armored public key (see [`root_fingerprint`]).
pub fn root_public_key() -> &'static str {
    if v6_anchor_readable() {
        V6_ROOT_PUBLIC_KEY
    } else {
        V4_ROOT_PUBLIC_KEY
    }
}

/// The roots the current one superseded — `(fingerprint, armored public
/// key)`, trusted for VERIFICATION on every build: an artifact published
/// under the root of its day must never be orphaned by a rotation. A
/// predecessor never starts a successor chain. During a dual-signature
/// transition (spec 09 §5b) the predecessor's instrument still signs the
/// CLASSICAL arm wherever it is the root in effect. Empty where the
/// classical root is still the current one.
pub fn predecessor_roots() -> &'static [(&'static str, &'static str)] {
    if v6_anchor_readable() {
        PREDECESSORS
    } else {
        &[]
    }
}

/// Whether `fingerprint` (either case) is an embedded first-party root
/// on this build: the root in effect or one of its predecessors.
pub fn is_embedded_root(fingerprint: &str) -> bool {
    let want = fingerprint.trim().to_ascii_uppercase();
    want == root_fingerprint() || predecessor_roots().iter().any(|(fp, _)| *fp == want)
}

/// The keyring a payload-signature verification runs against (spec 09
/// §9's zero-interaction rule for first-party artifacts): the user's
/// trusted keyring, the pinned-key trust store (`trust/<FINGERPRINT>.pub`
/// — the add-registry TOFU pins, spec 09 §9.1), the embedded roots'
/// public keys (the root in effect first, then its predecessors), and
/// the `TEBAKO_TRUSTED_ROOT` dev override's bundled key when it names a
/// file. The SINGLE owner of the verification input — the CLI's install
/// leg and the shim's dispatch fetches both flow through here.
pub fn verification_keyring(home: &std::path::Path) -> Result<Vec<u8>, SignerError> {
    let mut ring = crate::keyring::trusted_keyring_bytes(home)?;
    for (_, bytes) in crate::trust::pinned_public_keys(home)? {
        ring.extend_from_slice(&bytes);
    }
    // The embedded consts are ours and the tests prove they dearmor; a
    // failure here can only be memory corruption — skip defensively,
    // never fail an install over it.
    if let Ok(root) = rnp::dearmor_bytes(root_public_key().as_bytes()) {
        ring.extend_from_slice(&root);
    }
    // Every key in the ring must be readable by this build: one
    // unreadable packet fails the whole ring's load. The root in effect
    // and its predecessors are exactly the readable set (the probe
    // above decides), so nothing else joins here.
    for (_, armored) in predecessor_roots() {
        if let Ok(predecessor) = rnp::dearmor_bytes(armored.as_bytes()) {
            ring.extend_from_slice(&predecessor);
        }
    }
    if let Some(extra) = trusted_root_override_key(std::env::var("TEBAKO_TRUSTED_ROOT").ok()) {
        ring.extend_from_slice(&extra);
    }
    Ok(ring)
}

pub fn trusted_root_override_key(value: Option<String>) -> Option<Vec<u8>> {
    let v = value?;
    let v = v.trim();
    if v.is_empty() {
        return None;
    }
    let path = std::path::Path::new(v);
    if !path.is_file() {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(rnp::dearmor_bytes(&bytes).unwrap_or(bytes))
}
