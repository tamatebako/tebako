//! Registry transparency (spec 41): the RFC 6962-shaped tree over a
//! registry's canonical rows, and the signed head log that proves the
//! public fabric only ever grew.
//!
//! A signature over a registry proves who wrote *those bytes*; it says
//! nothing about what was there last month. Yanking a row and re-signing
//! is indistinguishable from the row never existing, and no mirror can
//! tell. The tree answers the missing question — COMPLETENESS — with the
//! construction third-party tooling already implements:
//!
//! - every row is a leaf (`SHA-256(0x00 ‖ line)`), interior nodes are
//!   `SHA-256(0x01 ‖ left ‖ right)`, and the fold is RFC 6962's (split at
//!   the largest power of two strictly smaller than the leaf count, an odd
//!   tail carried up, never padded);
//! - one row's presence is provable in `log2(n)` hashes without shipping
//!   the log;
//! - a chain of heads (`prev` = the previous root) proves the log only
//!   grew, and a fork is named at the head where it happens.
//!
//! This module owns the math and the head wire format. The registry
//! document → canonical lines mapping lives in the verb layer, so the tree
//! never depends on the registry model (and can be tested against
//! fixtures).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;

/// A transparency finding (spec 40 §6's ledger class, reused: both streams
/// are record streams whose integrity findings are one kind of event).
pub const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

/// The head payload's first line (spec 41 §4).
const HEAD_PAYLOAD_TAG: &str = "tebako-registry-log-1";

// ------------------------------------------------------------------- tree

/// `SHA-256(0x00 ‖ line)` — the domain separator makes a leaf hash
/// unforgeable as an interior node.
pub fn leaf_hash(line: &[u8]) -> [u8; 32] {
    let mut d = Sha256::new();
    d.update([0x00u8]);
    d.update(line);
    d.finalize().into()
}

/// `SHA-256(0x01 ‖ left ‖ right)`.
pub fn node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut d = Sha256::new();
    d.update([0x01u8]);
    d.update(left);
    d.update(right);
    d.finalize().into()
}

/// The Merkle Tree Hash of `lines` (RFC 6962 §2.1). An empty registry has
/// the defined root `SHA-256("")` — named, never a panic, because a
/// registry with no rows is a legitimate state and its root must still be
/// a value the log can chain.
pub fn tree_root<T: AsRef<[u8]>>(lines: &[T]) -> [u8; 32] {
    match lines.len() {
        0 => Sha256::digest([]).into(),
        1 => leaf_hash(lines[0].as_ref()),
        n => {
            let k = largest_pow2_lt(n);
            node_hash(&tree_root(&lines[..k]), &tree_root(&lines[k..]))
        }
    }
}

/// The largest power of two strictly smaller than `n` (`n > 1`).
fn largest_pow2_lt(n: usize) -> usize {
    let mut k = 1usize;
    while k << 1 < n {
        k <<= 1;
    }
    k
}

/// The inclusion proof for `index` (RFC 6962 §2.1.1), leaf-to-root: the
/// sibling hash of each level, innermost first.
pub fn inclusion_proof<T: AsRef<[u8]>>(
    lines: &[T],
    index: usize,
) -> Result<Vec<[u8; 32]>, TebakoError> {
    if lines.is_empty() {
        return Err(TebakoError::new(
            "an empty registry has no rows to prove — publish the snapshot first",
            EX_TEBAKO_LEDGER,
        ));
    }
    if index >= lines.len() {
        return Err(TebakoError::new(
            format!(
                "row {index} does not exist: the tree holds {} rows (0-based)",
                lines.len()
            ),
            EX_USAGE,
        ));
    }
    Ok(path(lines, index))
}

fn path<T: AsRef<[u8]>>(lines: &[T], m: usize) -> Vec<[u8; 32]> {
    let n = lines.len();
    if n == 1 {
        return Vec::new();
    }
    let k = largest_pow2_lt(n);
    let mut proof;
    if m < k {
        proof = path(&lines[..k], m);
        proof.push(tree_root(&lines[k..]));
    } else {
        proof = path(&lines[k..], m - k);
        proof.push(tree_root(&lines[..k]));
    }
    proof
}

/// Recompute the root from a line, its index, the tree's leaf count and
/// the proof. Any mismatch is the proof's own failure, named.
///
/// The fold follows RFC 6962 §2.1.2's recursion exactly: the LAST proof
/// element belongs to the OUTERMOST split, so an unbalanced tree's
/// orientation comes from the level being combined, never from the leaf's
/// position at the root. The proof's LENGTH is per-leaf in such a tree
/// (`proof_len` is the expected count), so a short or long proof is caught
/// where it runs out or runs over, never by a global constant.
pub fn verify_inclusion(
    line: &[u8],
    index: usize,
    total: usize,
    proof: &[[u8; 32]],
) -> Result<[u8; 32], TebakoError> {
    if total == 0 || index >= total {
        return Err(TebakoError::new(
            format!("row {index} cannot exist in a tree of {total} rows"),
            EX_USAGE,
        ));
    }
    fold(line, index, total, proof)
}

fn fold(line: &[u8], index: usize, n: usize, proof: &[[u8; 32]]) -> Result<[u8; 32], TebakoError> {
    if n == 1 {
        if !proof.is_empty() {
            return Err(TebakoError::new(
                format!(
                    "the proof carries {} hash(es) more than this row's path — a long proof proves nothing",
                    proof.len()
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
        return Ok(leaf_hash(line));
    }
    let (last, rest) = proof.split_last().ok_or_else(|| {
        TebakoError::new(
            "the proof is short: it ran out before the root (a short proof proves nothing)"
                .to_string(),
            EX_TEBAKO_LEDGER,
        )
    })?;
    let k = largest_pow2_lt(n);
    if index < k {
        Ok(node_hash(&fold(line, index, k, rest)?, last))
    } else {
        Ok(node_hash(last, &fold(line, index - k, n - k, rest)?))
    }
}

/// How many siblings row `index` has in a tree of `n` leaves. Unbalanced
/// trees give different lengths per leaf (n=3: two for leaves 0–1, one for
/// leaf 2), which is exactly why this is a function of the index.
pub fn proof_len(n: usize, index: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let k = largest_pow2_lt(n);
    if index < k {
        proof_len(k, index) + 1
    } else {
        proof_len(n - k, index - k) + 1
    }
}

// --------------------------------------------------- consistency proofs

/// RFC 6962 §2.1.2's consistency proof from tree size `m` to tree size
/// `n` over `lines` (0 ≤ m ≤ n ≤ lines.len()): proves the first `m`
/// leaves are a prefix of the first `n` leaves. Empty when `m == 0` or
/// `m == n`. This is the construction the snapshot tree cannot provide
/// (its leaves are sorted) and the head-record tree of spec 41 §8 does:
/// its leaves are appended in `seq` order.
pub fn consistency_proof<T: AsRef<[u8]>>(
    lines: &[T],
    m: usize,
    n: usize,
) -> Result<Vec<[u8; 32]>, TebakoError> {
    if m > n || n > lines.len() {
        return Err(TebakoError::new(
            format!(
                "cannot prove consistency from size {m} to size {n}: the tree holds {} leaves and sizes must be non-decreasing",
                lines.len()
            ),
            EX_USAGE,
        ));
    }
    if m == 0 || m == n {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    subproof(&lines[..n], m, true, &mut out);
    Ok(out)
}

fn subproof<T: AsRef<[u8]>>(lines: &[T], m: usize, b: bool, out: &mut Vec<[u8; 32]>) {
    let n = lines.len();
    if m == n {
        if !b {
            out.push(tree_root(lines));
        }
        return;
    }
    let k = largest_pow2_lt(n);
    if m <= k {
        subproof(&lines[..k], m, b, out);
        out.push(tree_root(&lines[k..]));
    } else {
        subproof(&lines[k..], m - k, false, out);
        out.push(tree_root(&lines[..k]));
    }
}

/// Verify an RFC 6962 §2.1.2 consistency proof from tree size `m` (root
/// `root_m`) to tree size `n` (root `root_n`). A failed proof, a truncated
/// or trailing proof, and rebuilt-root mismatch are each named.
pub fn verify_consistency(
    m: usize,
    n: usize,
    root_m: &[u8; 32],
    root_n: &[u8; 32],
    proof: &[[u8; 32]],
) -> Result<(), TebakoError> {
    let fail = |why: String| TebakoError::new(why, EX_TEBAKO_LEDGER);
    if m > n {
        return Err(fail(format!(
            "inconsistent sizes: cannot prove a tree of {n} leaves extends one of {m} leaves"
        )));
    }
    if m == 0 {
        if *root_m != empty_tree_root() {
            return Err(fail(format!(
                "the old root for size 0 is {}, but the empty tree's defined root is {} — a different old root at size 0 is a ledger finding",
                hex(root_m),
                hex(&empty_tree_root())
            )));
        }
        if n == 0 && *root_n != empty_tree_root() {
            return Err(fail(format!(
                "the new root for size 0 is {}, but the empty tree's defined root is {}",
                hex(root_n),
                hex(&empty_tree_root())
            )));
        }
        if !proof.is_empty() {
            return Err(fail(format!(
                "the empty tree (size 0) is consistent with any tree without a proof; {} proof hash(es) were supplied",
                proof.len()
            )));
        }
        return Ok(());
    }
    let mut cursor = proof;
    let (prefix, full) = check_subproof(m, n, true, &mut cursor, root_m).map_err(|why| {
        fail(format!(
            "consistency proof from size {m} to size {n}: {why}"
        ))
    })?;
    if !cursor.is_empty() {
        return Err(fail(format!(
            "consistency proof from size {m} to size {n} carries {} hash(es) more than the proof needs",
            cursor.len()
        )));
    }
    if &prefix != root_m {
        return Err(fail(format!(
            "consistency proof from size {m} to size {n} does not rebuild the old root — the old tree is not a prefix of the new one"
        )));
    }
    if &full != root_n {
        return Err(fail(format!(
            "consistency proof from size {m} to size {n} does not rebuild the new root"
        )));
    }
    Ok(())
}

/// Replay `SUBPROOF(m, D[n], b)` (RFC 6962 §2.1.2) over a proof cursor,
/// returning `(MTH(D[0:m]), MTH(D[0:n]))`. The base case `m == n` with
/// `b` true is the original tree's prefix — always `MTH(D[0:m])`.
fn check_subproof(
    m: usize,
    n: usize,
    b: bool,
    proof: &mut &[[u8; 32]],
    known_m: &[u8; 32],
) -> Result<([u8; 32], [u8; 32]), String> {
    if m == n {
        if b {
            return Ok((*known_m, *known_m));
        }
        let (hash, rest) = proof
            .split_first()
            .ok_or_else(|| "the proof is short: it ran out before a subtree hash".to_string())?;
        *proof = rest;
        return Ok((*hash, *hash));
    }
    let k = largest_pow2_lt(n);
    if m <= k {
        let (prefix, left) = check_subproof(m, k, b, proof, known_m)?;
        let (right, rest) = proof
            .split_first()
            .ok_or_else(|| "the proof is short: it ran out before a subtree hash".to_string())?;
        *proof = rest;
        Ok((prefix, node_hash(&left, right)))
    } else {
        let (sub_prefix, right) = check_subproof(m - k, n - k, false, proof, known_m)?;
        let (left, rest) = proof
            .split_first()
            .ok_or_else(|| "the proof is short: it ran out before a subtree hash".to_string())?;
        *proof = rest;
        Ok((node_hash(left, &sub_prefix), node_hash(left, &right)))
    }
}

/// The empty tree's defined root (`SHA-256("")`, spec 41 §3).
pub fn empty_tree_root() -> [u8; 32] {
    Sha256::digest([]).into()
}

/// The head-record tree's leaves (spec 41 §8): each head's canonical signed
/// payload bytes, in `seq` order. Appending a head appends one leaf, so
/// RFC 6962 consistency proofs exist between any two tree sizes.
pub fn head_record_leaves(heads: &[Head]) -> Vec<Vec<u8>> {
    heads
        .iter()
        .map(|h| h.payload().into_bytes())
        .collect::<Vec<_>>()
}

/// The head-record tree's root at `heads.len()` leaves (spec 41 §8).
pub fn head_record_root(heads: &[Head]) -> [u8; 32] {
    tree_root(&head_record_leaves(heads))
}

// ------------------------------------------------------------------ heads

/// One log head (spec 41 §4): the snapshot's root, its leaf count, and the
/// chain to the head before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub seq: u64,
    pub ts: u64,
    pub root: String,
    pub rows: usize,
    /// The previous head's root, or `-` for `seq 0`.
    pub prev: String,
    /// The registry's declared head keyid, or `-` for an unsigned head.
    pub key: String,
    /// The detached armored signature, hex-encoded, or `-`.
    pub sig: String,
    /// The witness keyid (spec 41 §4's countersignature slot, tebako#1103)
    /// — a second key under a separate org's custody, or `-` when the head
    /// is unwitnessed.
    pub wkey: String,
    /// The detached armored countersignature over the same canonical
    /// payload, hex-encoded, or `-`.
    pub wsig: String,
    /// The log file's 1-based line this head came from.
    pub line: usize,
}

impl Head {
    pub fn signed(&self) -> bool {
        self.key != "-" && self.sig != "-"
    }

    /// The countersignature slot is whole: BOTH fields present. A torn
    /// slot (one present, one `-`) is not "no witness" — it is damage,
    /// named by the verifier.
    pub fn witnessed(&self) -> bool {
        self.wkey != "-" && self.wsig != "-"
    }

    /// Exactly one of the slot's fields is present: the stripped-
    /// countersignature shape that must never read as a quiet
    /// single-signature checkpoint (spec 41 §4).
    pub fn countersignature_torn(&self) -> bool {
        (self.wkey != "-") != (self.wsig != "-")
    }

    /// The canonical signed payload (spec 41 §4) — byte-exact, so a
    /// verifier reconstructs it instead of parsing the head's own line.
    /// BOTH signatures sign this one payload: the witness attests "I saw
    /// this checkpoint", and the payload tag stays
    /// `tebako-registry-log-1` so a pre-amendment reader verifies a
    /// witnessed head's primary signature unchanged.
    pub fn payload(&self) -> String {
        format!(
            "{HEAD_PAYLOAD_TAG}\n{}\n{}\n{}\n{}\n{}\n",
            self.seq, self.ts, self.root, self.rows, self.prev
        )
    }

    /// Sign the checkpoint with the head key (the producer side of spec 41
    /// §4): fills `key`/`sig` from `signer`. A signing failure is a named
    /// error, never a silently unsigned head.
    pub fn sign(&mut self, signer: &tebako_signer::PressKey) -> Result<(), TebakoError> {
        let sig = tebako_signer::sign_detached(
            self.payload().as_bytes(),
            &signer.secret_key,
            &signer.fingerprint,
        )
        .map_err(|e| {
            TebakoError::new(
                format!(
                    "cannot sign head {} with key {}: {e}",
                    self.seq,
                    signer.keyid_hex()
                ),
                EX_TEBAKO_SIGNATURE,
            )
        })?;
        self.key = signer.keyid_hex();
        self.sig = hex(&sig);
        Ok(())
    }

    /// Countersign the checkpoint with the witness key (spec 41 §4's
    /// countersignature slot, tebako#1103): fills `wkey`/`wsig` over the
    /// SAME payload the primary signed. The witness countersigns only a
    /// checkpoint it has itself seen — callers sign first, countersign
    /// second; a countersigning failure is a named error, never a quietly
    /// absent slot.
    pub fn countersign(&mut self, witness: &tebako_signer::PressKey) -> Result<(), TebakoError> {
        let wsig = tebako_signer::sign_detached(
            self.payload().as_bytes(),
            &witness.secret_key,
            &witness.fingerprint,
        )
        .map_err(|e| {
            TebakoError::new(
                format!(
                    "cannot countersign head {} with witness key {}: {e}",
                    self.seq,
                    witness.keyid_hex()
                ),
                EX_TEBAKO_SIGNATURE,
            )
        })?;
        self.wkey = witness.keyid_hex();
        self.wsig = hex(&wsig);
        Ok(())
    }

    pub fn render(&self) -> String {
        format!(
            "{} ts={} root={} rows={} prev={} key={} sig={} wkey={} wsig={}",
            self.seq,
            self.ts,
            self.root,
            self.rows,
            self.prev,
            self.key,
            self.sig,
            self.wkey,
            self.wsig
        )
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn from_hex(s: &str) -> Result<Vec<u8>, ()> {
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in s.as_bytes().chunks(2) {
        let hi = (pair[0] as char).to_digit(16).ok_or(())?;
        let lo = (pair[1] as char).to_digit(16).ok_or(())?;
        out.push((hi * 16 + lo) as u8);
    }
    Ok(out)
}

/// Parse a log file. Every line must parse: a damaged log is a finding,
/// never a line to skip past.
pub fn parse_heads(text: &str) -> Result<Vec<Head>, (usize, String)> {
    let mut heads = Vec::new();
    for (idx, raw) in text.split('\n').enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line_no = idx + 1;
        let mut tokens = raw.split(' ');
        let seq: u64 = tokens.next().and_then(|t| t.parse().ok()).ok_or_else(|| {
            (
                line_no,
                format!("head {line_no} has no readable seq: {raw}"),
            )
        })?;
        let mut fields: std::collections::BTreeMap<&str, &str> = std::collections::BTreeMap::new();
        for token in tokens {
            if let Some((k, v)) = token.split_once('=') {
                fields.entry(k).or_insert(v);
            }
        }
        let need = |k: &str| {
            fields
                .get(k)
                .copied()
                .ok_or_else(|| (line_no, format!("head {line_no} is missing '{k}': {raw}")))
        };
        let root = need("root")?;
        if root.len() != 64 || !root.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err((
                line_no,
                format!("head {line_no} carries a malformed root '{root}'"),
            ));
        }
        let prev = need("prev")?;
        if prev.len() != 64 && prev != "-" {
            return Err((
                line_no,
                format!("head {line_no} carries a malformed prev '{prev}'"),
            ));
        }
        heads.push(Head {
            seq,
            ts: need("ts")?.parse().map_err(|_| {
                (
                    line_no,
                    format!("head {line_no} has an unreadable ts: {raw}"),
                )
            })?,
            root: root.to_ascii_lowercase(),
            rows: need("rows")?.parse().map_err(|_| {
                (
                    line_no,
                    format!("head {line_no} has an unreadable rows count: {raw}"),
                )
            })?,
            prev: prev.to_ascii_lowercase(),
            key: need("key")?.to_string(),
            sig: need("sig")?.to_string(),
            // The countersignature slot (tebako#1103) rides as optional
            // trailing tokens: a pre-witness log has none and reads `-`,
            // and tokens this reader does not know stay ignored — format
            // version 1 forever (spec 41 §4).
            wkey: fields.get("wkey").copied().unwrap_or("-").to_string(),
            wsig: fields.get("wsig").copied().unwrap_or("-").to_string(),
            line: line_no,
        });
    }
    Ok(heads)
}

/// What a chain verification found.
#[derive(Debug, Clone, Default)]
pub struct ChainReport {
    /// The head count the log holds.
    pub heads: usize,
    /// Every problem found, in log order. Empty = the chain is sound.
    pub problems: Vec<String>,
    /// A row-count decrease between heads — the mass-yank alarm (spec 41
    /// §6): a tombstone keeps the row in the snapshot as `withdrawn`, so
    /// the count never falls legally. `log_verify` treats any drop as a
    /// ledger finding (exit 80).
    pub row_drops: Vec<String>,
    /// The signature verdict of the newest head.
    pub signature: &'static str,
    /// The witness verdict of the newest head (spec 41 §5, tebako#1103):
    /// `witnessed` / `single-signature` / `unknown-key` / `invalid` /
    /// `unsigned`. A single-signature checkpoint is NAMED AS SUCH — the
    /// honest state of a pre-witness log, never silently read as
    /// witnessed, never a failure by itself.
    pub witness: &'static str,
}

impl ChainReport {
    pub fn sound(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Walk the chain: `seq` continuity, the `prev` link, and the newest
/// head's signature. Row monotonicity is reported separately
/// (`row_drops`) so the finding names the head pair; a drop is always
/// the mass-yank alarm (a tombstone keeps the row and its count), and
/// `log_verify` fails on it with exit 80 — never silently accepted.
pub fn verify_chain(heads: &[Head], keyring: &[u8]) -> ChainReport {
    let mut report = ChainReport {
        heads: heads.len(),
        // A head is signed only when both fields are present; the
        // verdict is upgraded below when a signature verifies.
        signature: if heads.last().map(Head::signed).unwrap_or(false) {
            "unknown-key"
        } else {
            "unsigned"
        },
        // The witness verdict (tebako#1103) mirrors the signature
        // verdict's shape: signed-and-witnessed starts at `unknown-key`
        // and upgrades only when the countersignature verifies; a signed
        // head without the slot is a single-signature checkpoint, NAMED.
        witness: match heads.last() {
            Some(h) if h.signed() && h.witnessed() => "unknown-key",
            Some(h) if h.signed() => "single-signature",
            _ => "unsigned",
        },
        ..ChainReport::default()
    };
    if heads.is_empty() {
        report
            .problems
            .push("the log holds no heads — nothing to verify".to_string());
        return report;
    }

    for (i, head) in heads.iter().enumerate() {
        if i == 0 {
            if head.seq != 0 {
                report.problems.push(format!(
                    "head {} starts the log at seq {} — the chain must start at seq 0 (a leading gap is an edited or truncated log)",
                    head.seq, head.seq
                ));
            }
            if head.prev != "-" {
                report.problems.push(format!(
                    "head {} starts the log but names prev={} — the log was truncated",
                    head.seq, head.prev
                ));
            }
        } else {
            let before = &heads[i - 1];
            if head.seq != before.seq + 1 {
                report.problems.push(format!(
                    "head {} follows head {} — the seq must be contiguous (a gap is an edited log)",
                    head.seq, before.seq
                ));
            }
            if head.prev != before.root {
                report.problems.push(format!(
                    "FORK: head {} names prev={} but head {}'s root is {} — the log diverged",
                    head.seq, head.prev, before.seq, before.root
                ));
            }
        }
        if let Some(before) = i.checked_sub(1).map(|j| &heads[j]) {
            if head.rows < before.rows {
                report.row_drops.push(format!(
                    "head {} holds {} rows, down from {} at head {} — a row disappeared without a tombstone (status: withdrawn): the mass-yank alarm (spec 41 §6)",
                    head.seq, head.rows, before.rows, before.seq
                ));
            }
        }
        if let Ok(sig) = from_hex(&head.sig) {
            match tebako_signer::verify_detached_full(keyring, head.payload().as_bytes(), &sig) {
                Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                    // The signature class keeps its own exit (spec 41 §7):
                    // a forged head is a different finding from a broken
                    // chain, and a script must be able to tell them apart.
                    if i + 1 == heads.len() {
                        report.signature = "invalid";
                    }
                    report.problems.push(format!(
                        "head {}: the SIGNATURE DOES NOT VALIDATE — the head was re-written",
                        head.seq
                    ));
                }
                Ok(tebako_signer::VerifyOutcome::Trusted(_)) if i + 1 == heads.len() => {
                    report.signature = "valid"
                }
                Ok(tebako_signer::VerifyOutcome::Untrusted(_)) if i + 1 == heads.len() => {
                    report.signature = "unknown-key"
                }
                _ => {}
            }
        } else if head.signed() {
            report
                .problems
                .push(format!("head {}: the signature is not hex", head.seq));
        }
        // The countersignature (spec 41 §4, tebako#1103): verified WITH
        // the primary, never instead of it. A forged second signature is
        // a forgery finding in its own right — named as the
        // COUNTERSIGNATURE so a script tells it apart from a forged
        // primary — and it never degrades to `single-signature`: a torn
        // or tampered slot is evidence, not absence.
        if head.countersignature_torn() {
            report.problems.push(format!(
                "head {}: the countersignature slot is torn — wkey and wsig come as a pair or not at all (a stripped countersignature is a finding, never a quiet single-signature read)",
                head.seq
            ));
        } else if head.witnessed() {
            if let Ok(wsig) = from_hex(&head.wsig) {
                match tebako_signer::verify_detached_full(keyring, head.payload().as_bytes(), &wsig)
                {
                    Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                        if i + 1 == heads.len() {
                            report.witness = "invalid";
                        }
                        report.problems.push(format!(
                            "head {}: the COUNTERSIGNATURE DOES NOT VALIDATE — the witness seal is forged or was re-written after witnessing",
                            head.seq
                        ));
                    }
                    Ok(tebako_signer::VerifyOutcome::Trusted(_)) if i + 1 == heads.len() => {
                        report.witness = "witnessed"
                    }
                    Ok(tebako_signer::VerifyOutcome::Untrusted(_)) if i + 1 == heads.len() => {
                        report.witness = "unknown-key"
                    }
                    _ => {}
                }
            } else {
                report.problems.push(format!(
                    "head {}: the countersignature is not hex",
                    head.seq
                ));
            }
        }
    }
    report
}

// ------------------------------------------------------- canonical rows

/// One registry row, rendered canonically (spec 41 §2): the sort key and
/// the line are the same string, so the order is a pure function of the
/// row set — an author may reindent, reorder or re-comment the YAML and
/// the snapshot does not move.
///
/// ```text
/// <kind> <name>@<version> <platform> <sha256|-> <state> <keyid|->
/// ```
pub fn canonical_lines(
    registry: &tebako_resolve::registry::Registry,
) -> Result<Vec<String>, TebakoError> {
    let mut rows: Vec<String> = Vec::new();
    for payload in &registry.payloads {
        let kind = kind_str(&payload.kind);
        for version in &payload.versions {
            let state = version
                .status
                .clone()
                .unwrap_or_else(|| "active".to_string());
            let keyid = version
                .signature
                .as_ref()
                .map(|s| s.keyid.clone())
                .unwrap_or_else(|| "-".to_string());
            let head = format!("{kind} {}@{} ", payload.name, version.version);
            match (&version.platforms, &version.variants) {
                (Some(platforms), None) => match platforms {
                    tebako_resolve::registry::RegistryPlatforms::Universal => {
                        rows.push(format!("{head}universal {} {state} {keyid}", "-"));
                    }
                    tebako_resolve::registry::RegistryPlatforms::PerTriplet(map) => {
                        for (triplet, artifact) in map {
                            rows.push(format!(
                                "{head}{triplet} {} {state} {keyid}",
                                artifact.sha256
                            ));
                        }
                    }
                },
                (None, Some(variants)) => {
                    for arm in variants {
                        let id = tebako_resolve::registry::variant_id(
                            arm.runtime_requirement.as_ref(),
                        )
                        .map_err(|e| {
                            TebakoError::new(
                                format!(
                                    "the variant arm of {} {} has no derivable id: {e}",
                                    payload.name, version.version
                                ),
                                EX_TEBAKO_LEDGER,
                            )
                        })?;
                        match &arm.platforms {
                            // The arm id never stands alone: `<id>:<universal
                            // |triplet>` keeps one reading of the platform
                            // column across both forms, so a universal arm is
                            // never mistaken for a triplet.
                            tebako_resolve::registry::RegistryPlatforms::Universal => {
                                rows.push(format!("{head}{id}:universal {} {state} {keyid}", "-"));
                            }
                            tebako_resolve::registry::RegistryPlatforms::PerTriplet(map) => {
                                for (triplet, artifact) in map {
                                    rows.push(format!(
                                        "{head}{id}:{triplet} {} {state} {keyid}",
                                        artifact.sha256
                                    ));
                                }
                            }
                        }
                    }
                }
                // The registry validator refuses both/neither (spec 28 §10);
                // reaching here means a document bypassed validation.
                _ => {
                    return Err(TebakoError::new(
                        format!(
                            "{} {} carries neither exactly one of platforms:/variants: — the registry is not validated",
                            payload.name, version.version
                        ),
                        EX_TEBAKO_LEDGER,
                    ))
                }
            }
        }
    }
    rows.sort();
    Ok(rows)
}

fn kind_str(kind: &tpkg::PayloadKind) -> &'static str {
    match kind {
        tpkg::PayloadKind::App => "app",
        tpkg::PayloadKind::Data => "data",
        tpkg::PayloadKind::Toolkit => "toolkit",
        tpkg::PayloadKind::Runtime => "runtime",
        tpkg::PayloadKind::Language => "language",
    }
}

// ------------------------------------------------- registry vs. the log

/// What `registry log verify --registry <path>` reports (spec 41 §5): the
/// registry in hand either IS the row set the newest head sealed, or the
/// difference is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryCheck {
    /// Rows the registry document holds.
    pub registry_rows: usize,
    /// Rows the newest head was sealed over.
    pub sealed_rows: usize,
    /// The recomputed root equals the newest head's root.
    pub root_match: bool,
    /// One sentence a human can act on.
    pub detail: String,
}

/// Compare a registry document against a log. Recomputing the tree from
/// the document's canonical rows and comparing the ROOT is both the
/// membership check and the completeness check in one number: if the roots
/// agree, the row set is exactly what was sealed, and no row could have
/// been added or removed without moving it.
pub fn verify_registry_against_log(
    registry: &tebako_resolve::registry::Registry,
    heads: &[Head],
) -> Result<RegistryCheck, TebakoError> {
    let lines = canonical_lines(registry)?;
    let registry_rows = lines.len();
    let Some(newest) = heads.last() else {
        return Err(TebakoError::new(
            "the log holds no heads — publish a snapshot before verifying a registry against it"
                .to_string(),
            EX_TEBAKO_LEDGER,
        ));
    };
    let root = hex(&tree_root(&lines));
    let root_match = root == newest.root;
    let detail = if root_match && registry_rows == newest.rows {
        format!(
            "the registry IS head {}: {registry_rows} rows, root {root}",
            newest.seq
        )
    } else if root_match {
        // Same tree, different declared count: the head's own number is
        // wrong, which is a producer bug rather than a yank — say which.
        format!(
            "the roots agree but head {} declares {} rows while the registry holds {registry_rows} — the head's count is wrong",
            newest.seq, newest.rows
        )
    } else {
        format!(
            "the registry is NOT what head {} sealed: it holds {registry_rows} rows (root {root}) but the head was sealed over {} rows (root {}) — a row was added, removed or edited after the seal",
            newest.seq, newest.rows, newest.root
        )
    };
    Ok(RegistryCheck {
        registry_rows,
        sealed_rows: newest.rows,
        root_match,
        detail,
    })
}

// -------------------------------------------------------------- the verbs

const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;

/// `tebako registry snapshot <alias|path> [--json] [--out <path>]`.
pub fn snapshot(input: &str, json: bool, out: Option<&str>) -> Result<(String, i32), TebakoError> {
    let registry = crate::registry::load(input)?;
    let lines = canonical_lines(&registry)?;
    let root = hex(&tree_root(&lines));

    if let Some(path) = out {
        let body = format!(
            "# tebako registry snapshot — {} row(s), root {}\n{}\n",
            lines.len(),
            root,
            lines.join("\n")
        );
        std::fs::write(path, body)
            .map_err(|e| TebakoError::new(format!("cannot write {path}: {e}"), EX_TEBAKO_IO))?;
    }

    if json {
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "registry".to_string(),
                tebako_json::Value::String(input.to_string()),
            ),
            (
                "rows".to_string(),
                tebako_json::Value::Number(lines.len().to_string()),
            ),
            ("root".to_string(), tebako_json::Value::String(root)),
            (
                "lines".to_string(),
                tebako_json::Value::Array(
                    lines
                        .iter()
                        .map(|l| tebako_json::Value::String(l.clone()))
                        .collect(),
                ),
            ),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    let mut out_text = String::new();
    for line in &lines {
        out_text.push_str(line);
        out_text.push('\n');
    }
    Ok((
        format!("{out_text}snapshot: {} row(s), root {root}\n", lines.len()),
        0,
    ))
}

/// `tebako registry log verify <log> [--registry <path>] [--json]`.
pub fn log_verify(
    log: &str,
    registry: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let heads = read_heads(log)?;
    let keyring = match tfs::journal::tebako_home_dir() {
        Some(home) => tebako_signer::verification_keyring(&home).unwrap_or_default(),
        None => Vec::new(),
    };
    let chain = verify_chain(&heads, &keyring);
    let check = match registry {
        Some(path) => Some(verify_registry_against_log(
            &crate::registry::load(path)?,
            &heads,
        )?),
        None => None,
    };
    // A row-count drop is a ledger finding in its own right (spec 41 §7):
    // the chain may be internally sound and the newest registry may match
    // its head, yet a row left the snapshot without a tombstone.
    let chain_sound = chain.sound() && chain.row_drops.is_empty();
    let ok = chain_sound && check.as_ref().map(|c| c.root_match).unwrap_or(true);
    let code = if chain.signature == "invalid" || chain.witness == "invalid" {
        // A forged primary and a forged countersignature share the
        // signature class (spec 41 §7): the message says WHICH, the exit
        // says the class — a forged second signature is a forgery
        // finding in its own right, never a downgrade to single-signature.
        EX_TEBAKO_SIGNATURE
    } else if ok {
        0
    } else {
        EX_TEBAKO_LEDGER
    };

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
                "heads".to_string(),
                tebako_json::Value::Number(chain.heads.to_string()),
            ),
            ("sound".to_string(), tebako_json::Value::Bool(chain_sound)),
            (
                "signature".to_string(),
                tebako_json::Value::String(chain.signature.to_string()),
            ),
            (
                "witness".to_string(),
                tebako_json::Value::String(chain.witness.to_string()),
            ),
            (
                "problems".to_string(),
                tebako_json::Value::Array(
                    chain
                        .problems
                        .iter()
                        .map(|p| tebako_json::Value::String(p.clone()))
                        .collect(),
                ),
            ),
            (
                "row_drops".to_string(),
                tebako_json::Value::Array(
                    chain
                        .row_drops
                        .iter()
                        .map(|p| tebako_json::Value::String(p.clone()))
                        .collect(),
                ),
            ),
        ];
        if let Some(c) = &check {
            members.push((
                "registry".to_string(),
                tebako_json::Value::Object(vec![
                    (
                        "rows".to_string(),
                        tebako_json::Value::Number(c.registry_rows.to_string()),
                    ),
                    (
                        "sealed_rows".to_string(),
                        tebako_json::Value::Number(c.sealed_rows.to_string()),
                    ),
                    (
                        "root_match".to_string(),
                        tebako_json::Value::Bool(c.root_match),
                    ),
                    (
                        "detail".to_string(),
                        tebako_json::Value::String(c.detail.clone()),
                    ),
                ]),
            ));
        }
        return Ok((
            format!(
                "{}\n",
                tebako_json::to_string(&tebako_json::Value::Object(members))
            ),
            code,
        ));
    }

    let mut out = String::new();
    out.push_str(&format!(
        "{log}: {} head(s), signature {}, witness {}\n",
        chain.heads, chain.signature, chain.witness
    ));
    for problem in &chain.problems {
        out.push_str(&format!("  {problem}\n"));
    }
    for drop in &chain.row_drops {
        out.push_str(&format!("  row drop: {drop}\n"));
    }
    if chain.witness == "single-signature" {
        // The named note (spec 41 §5, tebako#1103): the honest state of a
        // pre-witness log — never silently read as witnessed, never a
        // failure by itself.
        out.push_str(&format!(
            "  witness: head {} is a SINGLE-SIGNATURE checkpoint — sealed by the head key alone; the second-org countersignature is absent\n",
            heads.last().map(|h| h.seq).unwrap_or(0)
        ));
    }
    if let Some(c) = &check {
        out.push_str(&format!("  {}\n", c.detail));
    }
    out.push_str(if ok {
        "log verify: sound\n"
    } else {
        "log verify: PROBLEMS (see above)\n"
    });
    Ok((out, code))
}

/// `tebako registry log prove <log> --registry <path> --row <name>@<version>
/// [--json] [--verify-root <hex>]`.
pub fn log_prove(
    log: &str,
    registry: &str,
    row: &str,
    json: bool,
    verify_root: Option<&str>,
) -> Result<(String, i32), TebakoError> {
    let heads = read_heads(log)?;
    let document = crate::registry::load(registry)?;
    let lines = canonical_lines(&document)?;
    let indices: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.split(' ').nth(1) == Some(row))
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return Err(TebakoError::new(
            format!("the registry holds no row named {row}"),
            EX_USAGE,
        ));
    }
    // The root the proof speaks for: the newest head, or the caller's own
    // (a root obtained out of band — the whole point of a proof).
    let (root, trust) = match verify_root {
        Some(hex_root) => (hex_root.to_ascii_lowercase(), "caller-supplied"),
        None => {
            let newest = heads.last().ok_or_else(|| {
                TebakoError::new(
                    "the log holds no heads — nothing to prove against".to_string(),
                    EX_TEBAKO_LEDGER,
                )
            })?;
            (newest.root.clone(), "newest head")
        }
    };

    let mut proofs = Vec::new();
    for index in &indices {
        let proof = inclusion_proof(&lines, *index)?;
        let rebuilt = hex(&verify_inclusion(
            lines[*index].as_bytes(),
            *index,
            lines.len(),
            &proof,
        )?);
        proofs.push((index, proof, rebuilt));
    }
    let ok = proofs.iter().all(|(_, _, rebuilt)| *rebuilt == root);
    let code = if ok { 0 } else { EX_TEBAKO_LEDGER };

    if json {
        let rows: Vec<tebako_json::Value> = proofs
            .iter()
            .map(|(index, proof, rebuilt)| {
                tebako_json::Value::Object(vec![
                    (
                        "line".to_string(),
                        tebako_json::Value::String(lines[**index].clone()),
                    ),
                    (
                        "index".to_string(),
                        tebako_json::Value::Number(index.to_string()),
                    ),
                    (
                        "total".to_string(),
                        tebako_json::Value::Number(lines.len().to_string()),
                    ),
                    (
                        "proof".to_string(),
                        tebako_json::Value::Array(
                            proof
                                .iter()
                                .map(|h| tebako_json::Value::String(hex(h)))
                                .collect(),
                        ),
                    ),
                    (
                        "root".to_string(),
                        tebako_json::Value::String(rebuilt.clone()),
                    ),
                    (
                        "verifies".to_string(),
                        tebako_json::Value::Bool(*rebuilt == root),
                    ),
                ])
            })
            .collect();
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(log.to_string()),
            ),
            (
                "row".to_string(),
                tebako_json::Value::String(row.to_string()),
            ),
            (
                "against".to_string(),
                tebako_json::Value::String(trust.to_string()),
            ),
            (
                "expected_root".to_string(),
                tebako_json::Value::String(root),
            ),
            ("proofs".to_string(), tebako_json::Value::Array(rows)),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), code));
    }

    let mut out = String::new();
    for (index, proof, rebuilt) in &proofs {
        out.push_str(&format!(
            "{}: {} level(s), root {rebuilt}{}\n",
            lines[**index],
            proof.len(),
            if *rebuilt == root {
                ""
            } else {
                " — DOES NOT MATCH"
            }
        ));
    }
    out.push_str(&format!(
        "proof against the {trust} root {root}: {}\n",
        if ok { "verified" } else { "FAILED" }
    ));
    Ok((out, code))
}

// ------------------------------------------------------- witness memory

/// One registry's remembered head (spec 41 §4, tebako#1294): the last head
/// the witness countersigned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessRecord {
    pub last_seq: u64,
    pub last_root: String,
    pub wkey: String,
}

/// The witness's memory document (spec 41 §4, tebako#1294): one remembered
/// head per registry, keyed by registry id. It lives on the witness machine
/// only (`$TEBAKO_HOME/witness/<registry-id>.yaml` by default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WitnessMemory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub registries: BTreeMap<String, WitnessRecord>,
}

/// The registry identity the witness memory is scoped by (spec 41 §4):
/// `--registry-id` when given, else the log file's basename without `.log`.
pub fn default_registry_id(log: &str) -> String {
    let base = Path::new(log)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(log);
    base.strip_suffix(".log").unwrap_or(base).to_string()
}

fn valid_registry_id(id: &str) -> Result<(), TebakoError> {
    if id.is_empty()
        || id.starts_with('.')
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
    {
        return Err(TebakoError::new(
            format!(
                "'{id}' is not a usable registry id — it names the witness memory entry and its file (one path component, no '/' or '..', not starting with '.')"
            ),
            EX_USAGE,
        ));
    }
    Ok(())
}

fn load_witness_memory(path: &Path) -> Result<WitnessMemory, TebakoError> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(WitnessMemory::default()),
        Ok(text) => serde_norway::from_str::<WitnessMemory>(&text).map_err(|e| {
            TebakoError::new(
                format!("cannot parse the witness memory {}: {e}", path.display()),
                EX_TEBAKO_LEDGER,
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(WitnessMemory::default()),
        Err(e) => Err(TebakoError::new(
            format!("cannot read the witness memory {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )),
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8], private: bool) -> Result<(), TebakoError> {
    let _ = private;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| {
        TebakoError::new(
            format!("cannot create {}: {e}", parent.display()),
            EX_TEBAKO_IO,
        )
    })?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("out");
    let tmp = parent.join(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| {
        TebakoError::new(format!("cannot write {}: {e}", tmp.display()), EX_TEBAKO_IO)
    })?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            TebakoError::new(
                format!("cannot set permissions on {}: {e}", tmp.display()),
                EX_TEBAKO_IO,
            )
        })?;
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        TebakoError::new(
            format!("cannot replace {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )
    })
}

fn load_witness_key(
    home: &Path,
    keyid: Option<&str>,
    key_file: Option<&str>,
) -> Result<tebako_signer::PressKey, TebakoError> {
    if let Some(path) = key_file {
        let bytes = std::fs::read(path).map_err(|e| {
            TebakoError::new(
                format!("cannot read the witness key file {path}: {e}"),
                EX_TEBAKO_IO,
            )
        })?;
        return tebako_signer::press_key_from_secret_bytes(&bytes).map_err(|e| {
            TebakoError::new(
                format!("cannot load the witness key from {path}: {e}"),
                EX_TEBAKO_SIGNATURE,
            )
        });
    }
    let Some(keyid) = keyid else {
        return Err(TebakoError::new(
            "log countersign needs the witness key: --witness-key <keyid> or --witness-key-file <path>"
                .to_string(),
            EX_USAGE,
        ));
    };
    match tebako_signer::secret_key_by_keyid(home, keyid).map_err(|e| {
        TebakoError::new(
            format!("cannot read the key store: {e}"),
            EX_TEBAKO_SIGNATURE,
        )
    })? {
        Some(key) => Ok(key),
        None => Err(TebakoError::new(
            format!(
                "no secret key with keyid {keyid} under {}/keys — export the witness key into the store or pass --witness-key-file",
                home.display()
            ),
            EX_TEBAKO_SIGNATURE,
        )),
    }
}

fn already_other_witness(head: &Head) -> TebakoError {
    TebakoError::new(
        format!(
            "head {} is already countersigned by a different witness key ({}) — this slot carries one witness (spec 41 §4)",
            head.seq, head.wkey
        ),
        EX_TEBAKO_LEDGER,
    )
}

/// Plan the countersignature pass from the witness memory (spec 41 §4,
/// tebako#1294): which heads to sign and which already carry this
/// witness's valid seal. Extracted so every refusal shape — SPLIT VIEW,
/// STALE, GAP, NOT THE DIRECT SUCCESSOR — is unit-testable without
/// crafting a chain that bypasses `verify_chain`.
pub(crate) fn plan_countersign(
    heads: &[Head],
    remembered: Option<&WitnessRecord>,
    witness_keyid_hex: &str,
) -> Result<(Vec<usize>, Vec<u64>), TebakoError> {
    let newest_seq = heads
        .last()
        .ok_or_else(|| {
            TebakoError::new(
                "the log holds no heads — nothing to countersign".to_string(),
                EX_TEBAKO_LEDGER,
            )
        })?
        .seq;
    let by_this_witness =
        |h: &Head| h.witnessed() && h.wkey.eq_ignore_ascii_case(witness_keyid_hex);
    let mut to_sign: Vec<usize> = Vec::new();
    let mut already: Vec<u64> = Vec::new();

    match remembered {
        None => {
            // TOFU bootstrap (spec 41 §4): anchor on the newest head.
            let idx = heads.len() - 1;
            let head = &heads[idx];
            if head.witnessed() {
                if by_this_witness(head) {
                    already.push(head.seq);
                } else {
                    return Err(already_other_witness(head));
                }
            } else {
                to_sign.push(idx);
            }
        }
        Some(rec) => {
            if let Some(head) = heads.iter().find(|h| h.seq == rec.last_seq) {
                if !head.root.eq_ignore_ascii_case(&rec.last_root) {
                    return Err(TebakoError::new(
                        format!(
                            "SPLIT VIEW: the log's head {} has root {}, but the witness memory remembers root {} — the log shows a conflicting history and the witness refuses to countersign it (spec 41 §4)",
                            rec.last_seq, head.root, rec.last_root
                        ),
                        EX_TEBAKO_LEDGER,
                    ));
                }
            }
            if newest_seq < rec.last_seq {
                return Err(TebakoError::new(
                    format!(
                        "STALE: the log's newest head is seq {newest_seq}, behind the witness memory's seq {} — a rollback is refused (spec 41 §4)",
                        rec.last_seq
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            if newest_seq == rec.last_seq {
                let idx = heads.len() - 1;
                let head = &heads[idx];
                if head.witnessed() {
                    if by_this_witness(head) {
                        already.push(head.seq);
                    } else {
                        return Err(already_other_witness(head));
                    }
                } else {
                    to_sign.push(idx);
                }
            } else {
                let expected_next = rec.last_seq + 1;
                let Some(start) = heads.iter().position(|h| h.seq >= expected_next) else {
                    return Err(TebakoError::new(
                        format!(
                            "GAP: the witness memory remembers seq {}, but the log holds no head at seq {expected_next} to advance the chain (spec 41 §4)",
                            rec.last_seq
                        ),
                        EX_TEBAKO_LEDGER,
                    ));
                };
                let mut expected_prev = rec.last_root.clone();
                for (offset, head) in heads[start..].iter().enumerate() {
                    let expected_seq = expected_next + offset as u64;
                    if head.seq != expected_seq {
                        return Err(TebakoError::new(
                            format!(
                                "GAP: the witness must countersign seq {expected_seq} next, but the log has head {} — the witness refuses to skip unobserved heads (spec 41 §4)",
                                head.seq
                            ),
                            EX_TEBAKO_LEDGER,
                        ));
                    }
                    if !head.prev.eq_ignore_ascii_case(&expected_prev) {
                        return Err(TebakoError::new(
                            format!(
                                "NOT THE DIRECT SUCCESSOR: head {} names prev={}, but the witness remembers root {expected_prev} at seq {} — the log forked away from the history the witness countersigned (spec 41 §4)",
                                head.seq,
                                head.prev,
                                expected_seq - 1
                            ),
                            EX_TEBAKO_LEDGER,
                        ));
                    }
                    if head.witnessed() {
                        if by_this_witness(head) {
                            already.push(head.seq);
                        } else {
                            return Err(already_other_witness(head));
                        }
                    } else {
                        to_sign.push(start + offset);
                    }
                    expected_prev = head.root.clone();
                }
            }
        }
    }
    Ok((to_sign, already))
}

/// `tebako registry log countersign <log>` — the witness side (spec 41 §4,
/// tebako#1294): verify the primary chain, enforce the witness memory
/// (direct successor only; split view, stale head and gap refused), then
/// countersign every un-witnessed catch-up head with the witness key and
/// persist the memory atomically.
pub fn log_countersign(
    log: &str,
    witness_keyid: Option<&str>,
    witness_key_file: Option<&str>,
    registry_id: Option<&str>,
    memory_path: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env)
        .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
    let witness = load_witness_key(&home, witness_keyid, witness_key_file)?;
    log_countersign_in(&home, &witness, log, registry_id, memory_path, json)
}

/// The witness countersign flow with the store and the witness key already
/// resolved — the unit-testable core of [`log_countersign`].
pub fn log_countersign_in(
    home: &Path,
    witness: &tebako_signer::PressKey,
    log: &str,
    registry_id: Option<&str>,
    memory_path: Option<&str>,
    json: bool,
) -> Result<(String, i32), TebakoError> {
    let witness_keyid_hex = witness.keyid_hex();
    let mut heads = read_heads(log)?;
    if heads.is_empty() {
        return Err(TebakoError::new(
            format!("{log} holds no heads — nothing to countersign"),
            EX_TEBAKO_LEDGER,
        ));
    }
    let newest_seq = heads.last().expect("non-empty").seq;
    let newest_root = heads.last().expect("non-empty").root.clone();

    let mut keyring = tebako_signer::verification_keyring(home).unwrap_or_default();
    // The witness verifies its own existing countersignature on an
    // idempotent re-run even if its public half is not separately pinned:
    // the public half travels in the secret export. The concatenated
    // keyring is binary OpenPGP packets, so dearmor first.
    if let Ok(binary) = tebako_signer::dearmor_bytes(&witness.public_key) {
        keyring.extend_from_slice(&binary);
    }

    let chain = verify_chain(&heads, &keyring);
    if chain.signature == "invalid" || chain.witness == "invalid" {
        return Err(TebakoError::new(
            format!("{log}: {}", chain.problems.join("; ")),
            EX_TEBAKO_SIGNATURE,
        ));
    }
    if !chain.sound() || !chain.row_drops.is_empty() {
        let mut problems = chain.problems.clone();
        problems.extend(chain.row_drops.iter().cloned());
        return Err(TebakoError::new(
            format!("{log}: {}", problems.join("; ")),
            EX_TEBAKO_LEDGER,
        ));
    }

    // Every head's primary signature must verify `valid` against the trust
    // store: the witness never countersigns a checkpoint it cannot verify.
    for head in &heads {
        if !head.signed() {
            return Err(TebakoError::new(
                format!(
                    "head {} is unsigned — the witness never countersigns an unverified checkpoint (spec 41 §4)",
                    head.seq
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        }
        let sig = from_hex(&head.sig).map_err(|_| {
            TebakoError::new(
                format!("head {}: the signature is not hex", head.seq),
                EX_TEBAKO_SIGNATURE,
            )
        })?;
        match tebako_signer::verify_detached_full(&keyring, head.payload().as_bytes(), &sig) {
            Ok(tebako_signer::VerifyOutcome::Trusted(_)) => {}
            Ok(tebako_signer::VerifyOutcome::Untrusted(_)) => {
                return Err(TebakoError::new(
                    format!(
                        "head {}: the signer key {} is not in the trust store — the witness never countersigns an unverified checkpoint (spec 41 §4)",
                        head.seq, head.key
                    ),
                    EX_TEBAKO_TRUST,
                ))
            }
            Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                return Err(TebakoError::new(
                    format!(
                        "head {}: the SIGNATURE DOES NOT VALIDATE — the witness never countersigns a forged head",
                        head.seq
                    ),
                    EX_TEBAKO_SIGNATURE,
                ))
            }
            Err(e) => {
                return Err(TebakoError::new(
                    format!("head {}: cannot verify the signature: {e}", head.seq),
                    EX_TEBAKO_SIGNATURE,
                ))
            }
        }
    }

    let registry_id = match registry_id {
        Some(id) => id.to_string(),
        None => default_registry_id(log),
    };
    valid_registry_id(&registry_id)?;
    let mem_path = match memory_path {
        Some(path) => PathBuf::from(path),
        None => home.join("witness").join(format!("{registry_id}.yaml")),
    };
    let mut memory = load_witness_memory(&mem_path)?;
    let remembered = memory.registries.get(&registry_id).cloned();

    let (to_sign, already) = plan_countersign(&heads, remembered.as_ref(), &witness_keyid_hex)?;

    let mut countersigned: Vec<u64> = Vec::new();
    for &idx in &to_sign {
        let seq = heads[idx].seq;
        heads[idx].countersign(witness)?;
        countersigned.push(seq);
    }
    if !countersigned.is_empty() {
        let mut text = String::new();
        for head in &heads {
            text.push_str(&head.render());
            text.push('\n');
        }
        write_atomic(Path::new(log), text.as_bytes(), false)?;
    }

    let next_record = WitnessRecord {
        last_seq: newest_seq,
        last_root: newest_root.clone(),
        wkey: witness_keyid_hex.clone(),
    };
    if remembered.as_ref() != Some(&next_record) {
        memory.schema_version = Some(1);
        memory.registries.insert(registry_id.clone(), next_record);
        let text = serde_norway::to_string(&memory).map_err(|e| {
            TebakoError::new(
                format!("cannot render the witness memory: {e}"),
                EX_TEBAKO_LEDGER,
            )
        })?;
        write_atomic(&mem_path, text.as_bytes(), true)?;
    }

    if json {
        let seqs = |v: &[u64]| {
            tebako_json::Value::Array(
                v.iter()
                    .map(|s| tebako_json::Value::Number(s.to_string()))
                    .collect(),
            )
        };
        let doc = tebako_json::Value::Object(vec![
            (
                "registry_log_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(log.to_string()),
            ),
            (
                "registry_id".to_string(),
                tebako_json::Value::String(registry_id.clone()),
            ),
            (
                "witness_key".to_string(),
                tebako_json::Value::String(witness_keyid_hex.clone()),
            ),
            ("countersigned".to_string(), seqs(&countersigned)),
            ("already_witnessed".to_string(), seqs(&already)),
            (
                "last_seq".to_string(),
                tebako_json::Value::Number(newest_seq.to_string()),
            ),
            (
                "last_root".to_string(),
                tebako_json::Value::String(newest_root.clone()),
            ),
            (
                "memory".to_string(),
                tebako_json::Value::String(mem_path.display().to_string()),
            ),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }

    let mut out = String::new();
    if countersigned.is_empty() {
        let list = already
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "{log}: head {list} already countersigned by witness key {witness_keyid_hex} (registry {registry_id})\n"
        ));
    } else {
        let list = countersigned
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "{log}: countersigned head {list} with witness key {witness_keyid_hex} (registry {registry_id})\n"
        ));
    }
    out.push_str(&format!(
        "witness memory: {registry_id} at head {newest_seq} root {newest_root} ({})\n",
        mem_path.display()
    ));
    Ok((out, 0))
}

pub(crate) fn read_heads(log: &str) -> Result<Vec<Head>, TebakoError> {
    match std::fs::read_to_string(log) {
        Ok(text) => parse_heads(&text).map_err(|(_, msg)| TebakoError::new(msg, EX_TEBAKO_LEDGER)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TebakoError::new(
            format!("no log at {log} — a registry publishes one beside it (spec 41 §5)"),
            EX_TEBAKO_IO,
        )),
        Err(e) => Err(TebakoError::new(
            format!("cannot read the log {log}: {e}"),
            EX_TEBAKO_IO,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize) -> Vec<Vec<u8>> {
        (0..n)
            .map(|i| format!("app app@{i}.0 universal {i:064x} active -").into_bytes())
            .collect()
    }

    #[test]
    fn the_empty_tree_has_its_defined_root() {
        let none: [Vec<u8>; 0] = [];
        assert_eq!(tree_root(&none), {
            let d: [u8; 32] = Sha256::digest([]).into();
            d
        });
    }

    #[test]
    fn a_single_leaf_is_its_own_root_and_needs_no_proof() {
        let l = lines(1);
        assert_eq!(tree_root(&l), leaf_hash(&l[0]));
        let proof = inclusion_proof(&l, 0).unwrap();
        assert!(proof.is_empty());
        assert_eq!(
            verify_inclusion(&l[0], 0, 1, &proof).unwrap(),
            tree_root(&l)
        );
    }

    #[test]
    fn every_row_of_every_tree_to_sixteen_leaves_proves_against_its_root() {
        for n in 1..=16usize {
            let l = lines(n);
            let root = tree_root(&l);
            for i in 0..n {
                let proof = inclusion_proof(&l, i).unwrap();
                let got = verify_inclusion(&l[i], i, n, &proof).unwrap();
                assert_eq!(got, root, "n={n} i={i}: proof does not rebuild the root");
            }
        }
    }

    #[test]
    fn a_wrong_line_index_or_total_fails() {
        let l = lines(5);
        let proof = inclusion_proof(&l, 2).unwrap();
        let root = tree_root(&l);
        // Another row's bytes do not verify at this index.
        assert_ne!(
            verify_inclusion(&l[3], 2, 5, &proof).unwrap_or([0; 32]),
            root
        );
        // The same proof at another index does not rebuild the root.
        assert_ne!(
            verify_inclusion(&l[2], 3, 5, &proof).unwrap_or([0; 32]),
            root
        );
        // A short proof is named, not silently accepted.
        let short = &proof[..proof.len() - 1];
        let err = verify_inclusion(&l[2], 2, 5, short).unwrap_err();
        assert!(err.message.contains("short"), "{}", err.message);
    }

    #[test]
    fn proofs_are_log_depth_and_per_leaf_in_unbalanced_trees() {
        for n in [1usize, 2, 3, 5, 8, 9, 16, 17] {
            let l = lines(n);
            for i in 0..n {
                let proof = inclusion_proof(&l, i).unwrap();
                assert_eq!(proof.len(), proof_len(n, i), "n={n} i={i}");
                assert!(proof.len() <= 5, "n={n} i={i}: {} levels", proof.len());
            }
        }
        // The unbalanced case that broke a global-depth assumption.
        assert_eq!(proof_len(3, 0), 2);
        assert_eq!(proof_len(3, 2), 1);
    }

    fn head(seq: u64, root: &str, rows: usize, prev: &str) -> Head {
        Head {
            seq,
            ts: 1_761_000_000 + seq,
            root: root.to_string(),
            rows,
            prev: prev.to_string(),
            key: "-".to_string(),
            sig: "-".to_string(),
            wkey: "-".to_string(),
            wsig: "-".to_string(),
            line: (seq + 1) as usize,
        }
    }

    #[test]
    fn a_sound_chain_verifies_and_a_fork_is_named() {
        let r0 = hex(&tree_root(&lines(1)));
        let r1 = hex(&tree_root(&lines(2)));
        let chain = vec![head(0, &r0, 1, "-"), head(1, &r1, 2, &r0)];
        let report = verify_chain(&chain, b"");
        assert!(report.sound(), "{:?}", report.problems);
        assert!(report.row_drops.is_empty());

        // A fork: the second head names a prev that is not the first root.
        let forked = vec![head(0, &r0, 1, "-"), head(1, &r1, 2, &hex(&[9u8; 32]))];
        let report = verify_chain(&forked, b"");
        assert!(!report.sound());
        assert!(report.problems[0].contains("FORK"), "{:?}", report.problems);
    }

    #[test]
    fn a_seq_gap_is_named() {
        let r0 = hex(&tree_root(&lines(1)));
        let chain = vec![head(0, &r0, 1, "-"), head(2, &r0, 1, &r0)];
        let report = verify_chain(&chain, b"");
        assert!(report.problems.iter().any(|p| p.contains("contiguous")));
    }

    #[test]
    fn a_log_that_does_not_start_at_seq_zero_is_a_leading_gap() {
        // A fabricated chain starting at seq 2 with prev `-` must not read
        // sound: the chain law starts at seq 0 (spec 41 §4).
        let r = hex(&tree_root(&lines(1)));
        let report = verify_chain(&[head(2, &r, 1, "-")], b"");
        assert!(!report.sound(), "{:?}", report.problems);
        assert!(
            report
                .problems
                .iter()
                .any(|p| p.contains("starts the log at seq 2") && p.contains("leading gap")),
            "{:?}",
            report.problems
        );
    }

    #[test]
    fn a_row_drop_is_reported_not_accepted() {
        let r = hex(&tree_root(&lines(2)));
        let chain = vec![head(0, &r, 2, "-"), head(1, &r, 1, &r)];
        let report = verify_chain(&chain, b"");
        assert!(report.sound(), "the chain itself is sound");
        assert_eq!(report.row_drops.len(), 1);
        assert!(report.row_drops[0].contains("tombstone"));
        assert!(report.row_drops[0].contains("mass-yank"));
    }

    #[test]
    fn a_row_drop_fails_log_verify_even_when_the_chain_is_sound() {
        let dir =
            std::env::temp_dir().join(format!("tebako-registry-log-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("registry.log");
        let root = "a".repeat(64);
        std::fs::write(
            &log,
            format!(
                "0 ts=1761000000 root={root} rows=2 prev=- key=- sig=- wkey=- wsig=-\n\
                 1 ts=1761000001 root={root} rows=1 prev={root} key=- sig=- wkey=- wsig=-\n"
            ),
        )
        .unwrap();
        let (text, code) = log_verify(log.to_str().unwrap(), None, false).unwrap();
        assert_eq!(code, EX_TEBAKO_LEDGER, "{text}");
        assert!(text.contains("mass-yank"), "{text}");
        assert!(text.contains("PROBLEMS"), "{text}");

        // --json: `sound` is false and row_drops carries the finding.
        let (json, code) = log_verify(log.to_str().unwrap(), None, true).unwrap();
        assert_eq!(code, EX_TEBAKO_LEDGER, "{json}");
        let doc = tebako_json::parse(&json).unwrap();
        assert_eq!(
            doc.find("sound"),
            Some(&tebako_json::Value::Bool(false)),
            "{json}"
        );
        assert!(json.contains("mass-yank"), "{json}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn registry(yaml: &str) -> tebako_resolve::registry::Registry {
        tebako_resolve::registry::Registry::from_yaml(yaml)
            .unwrap_or_else(|e| panic!("fixture must validate: {e}"))
    }

    #[test]
    fn canonical_rows_are_a_pure_function_of_the_row_set() {
        let yaml = "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:1.0.0\"}
        entrypoints: [hello]
    default: 1.0.0
";
        let rows = canonical_lines(&registry(yaml)).unwrap();
        // A universal row carries no digest of its own: the release's
        // SHA256SUMS anchors the bytes, this log anchors the row set.
        assert_eq!(rows, vec!["app hello@1.0.0 universal - active -"]);
    }

    #[test]
    fn per_triplet_rows_render_their_triplet_and_digest_and_sort() {
        let digest = "a".repeat(64);
        let yaml = format!(
            "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms:
          x86_64-linux-gnu: {{artifact: hello.tfs, sha256: \"{digest}\"}}
          aarch64-macos: {{artifact: hello.tfs, sha256: \"{digest}\"}}
        release: {{ref: \"tfs:github:acme/hello:1.0.0\"}}
        entrypoints: [hello]
    default: 1.0.0
"
        );
        let rows = canonical_lines(&registry(&yaml)).unwrap();
        assert_eq!(
            rows,
            vec![
                format!("app hello@1.0.0 aarch64-macos {digest} active -"),
                format!("app hello@1.0.0 x86_64-linux-gnu {digest} active -"),
            ]
        );
    }

    #[test]
    fn a_withdrawn_row_keeps_its_place_with_the_status_verbatim() {
        let yaml = "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:1.0.0\"}
        entrypoints: [hello]
        status: withdrawn
    default: 1.0.0
";
        let rows = canonical_lines(&registry(yaml)).unwrap();
        assert_eq!(rows, vec!["app hello@1.0.0 universal - withdrawn -"]);
    }

    #[test]
    fn a_variant_arm_renders_its_derived_id_and_triplet() {
        let digest = "b".repeat(64);
        // The id derives from implementation + ABI line (spec 28 §2): a
        // pure-language requirement does not fork a variant at all, which
        // is why the fixture carries two implementations.
        let yaml = format!(
            "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    default_variant: java-temurin-21.0
    versions:
      - version: 1.0.0
        variants:
          - runtime_requirement: {{engine: java, implementation: temurin, constraint: \"~> 21.0\"}}
            platforms: universal
          - runtime_requirement: {{engine: java, implementation: graalvm, constraint: \"~> 24.0\"}}
            platforms:
              x86_64-linux-gnu: {{artifact: hello.tfs, sha256: \"{digest}\"}}
        release: {{ref: \"tfs:github:acme/hello:1.0.0\"}}
        entrypoints: [hello]
    default: 1.0.0
"
        );
        let rows = canonical_lines(&registry(&yaml)).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(
            rows.iter()
                .any(|r| r.contains("java-graalvm-24.0:x86_64-linux-gnu ")),
            "{rows:?}"
        );
        assert!(
            rows.iter()
                .any(|r| r.contains("java-temurin-21.0:universal - active -")),
            "{rows:?}"
        );
        // A snapshot that collapsed the two arms would hide one build.
        assert_ne!(rows[0].split(' ').nth(2), rows[1].split(' ').nth(2));
    }

    fn head_over(registry: &tebako_resolve::registry::Registry, seq: u64) -> Head {
        let lines = canonical_lines(registry).unwrap();
        Head {
            seq,
            ts: 1_761_000_000,
            root: hex(&tree_root(&lines)),
            rows: lines.len(),
            prev: if seq == 0 {
                "-".to_string()
            } else {
                "0".repeat(64)
            },
            key: "-".to_string(),
            sig: "-".to_string(),
            wkey: "-".to_string(),
            wsig: "-".to_string(),
            line: 1,
        }
    }

    #[test]
    fn a_registry_verifies_against_the_head_that_sealed_it() {
        let yaml = "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:1.0.0\"}
        entrypoints: [hello]
    default: 1.0.0
";
        let reg = registry(yaml);
        let head = head_over(&reg, 0);
        let check = verify_registry_against_log(&reg, std::slice::from_ref(&head)).unwrap();
        assert!(check.root_match);
        assert_eq!(check.registry_rows, 1);
        assert!(check.detail.contains("IS head 0"), "{}", check.detail);
    }

    #[test]
    fn a_yank_after_the_seal_is_named_not_shrugged_off() {
        let one = "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:1.0.0\"}
        entrypoints: [hello]
    default: 1.0.0
";
        let two = "\
schema_version: 1
payloads:
  - name: hello
    kind: app
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:1.0.0\"}
        entrypoints: [hello]
      - version: 2.0.0
        platforms: universal
        release: {ref: \"tfs:github:acme/hello:2.0.0\"}
        entrypoints: [hello]
    default: 2.0.0
";
        // The head sealed the TWO-row registry; the file in hand has one.
        let head = head_over(&registry(two), 4);
        let check =
            verify_registry_against_log(&registry(one), std::slice::from_ref(&head)).unwrap();
        assert!(!check.root_match);
        assert_eq!(check.registry_rows, 1);
        assert_eq!(check.sealed_rows, 2);
        assert!(check.detail.contains("NOT what head 4 sealed"));
    }

    #[test]
    fn a_signed_head_verifies_and_a_forged_one_is_the_signature_class() {
        // A real key store: the verdict for a KNOWN signer can only be
        // reached with the key in the keyring.
        let dir =
            std::env::temp_dir().join(format!("tebako-registry-log-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = tebako_signer::press_local_key(&dir).expect("a press-local key");
        tebako_signer::register_trusted(&dir, &key.public_key).expect("registered");
        let keyring = tebako_signer::verification_keyring(&dir).expect("keyring");

        let lines = lines(3);
        let mut head = Head {
            seq: 0,
            ts: 1_761_000_000,
            root: hex(&tree_root(&lines)),
            rows: 3,
            prev: "-".to_string(),
            key: "-".to_string(),
            sig: "-".to_string(),
            wkey: "-".to_string(),
            wsig: "-".to_string(),
            line: 1,
        };
        head.sign(&key).expect("signed");
        let report = verify_chain(std::slice::from_ref(&head), &keyring);
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        // A signed-but-unwitnessed head is named, never silently read as
        // witnessed — and never a failure by itself.
        assert_eq!(report.witness, "single-signature");
        assert!(report.sound(), "{:?}", report.problems);

        // Any edit after signing breaks the signature: the chain is what
        // the head SAYS, and the signature is what makes saying it cost
        // something. This is the 71 class, not the 80 one.
        let mut forged = head.clone();
        forged.rows = 1;
        let report = verify_chain(std::slice::from_ref(&forged), &keyring);
        assert_eq!(report.signature, "invalid");
        assert!(report
            .problems
            .iter()
            .any(|p| p.contains("DOES NOT VALIDATE")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two custodies, honestly: the head key lives in one org's home, the
    /// witness key in another (spec 41 §4, tebako#1103 —
    /// docs/registry-witness-custody.md). Returns the two PressKeys plus a
    /// verification keyring holding BOTH public halves (the verifier pins
    /// both; the secrets never share a home).
    fn two_org_custody(
        tag: &str,
    ) -> (
        std::path::PathBuf,
        tebako_signer::PressKey,
        tebako_signer::PressKey,
        Vec<u8>,
    ) {
        let root = std::env::temp_dir().join(format!(
            "tebako-registry-log-witness-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        // tamatebako holds the head key, tebako-packages holds the
        // witness — two homes, never one.
        let head_org = root.join("tamatebako");
        let witness_org = root.join("tebako-packages");
        std::fs::create_dir_all(&head_org).unwrap();
        std::fs::create_dir_all(&witness_org).unwrap();
        let head_key = tebako_signer::press_local_key(&head_org).expect("head key");
        let witness_key = tebako_signer::press_local_key(&witness_org).expect("witness key");
        assert_ne!(
            head_key.keyid_hex(),
            witness_key.keyid_hex(),
            "two keys in two orgs must be two keys"
        );
        // The verifier's store: both public halves pinned, no secrets.
        let verifier = root.join("verifier");
        std::fs::create_dir_all(&verifier).unwrap();
        tebako_signer::register_trusted(&verifier, &head_key.public_key).expect("head pinned");
        tebako_signer::register_trusted(&verifier, &witness_key.public_key)
            .expect("witness pinned");
        let keyring = tebako_signer::verification_keyring(&verifier).expect("keyring");
        (root, head_key, witness_key, keyring)
    }

    fn checkpoint(seq: u64, rows: usize) -> Head {
        let lines = lines(rows);
        Head {
            seq,
            ts: 1_761_000_000,
            root: hex(&tree_root(&lines)),
            rows,
            prev: "-".to_string(),
            key: "-".to_string(),
            sig: "-".to_string(),
            wkey: "-".to_string(),
            wsig: "-".to_string(),
            line: 1,
        }
    }

    #[test]
    fn a_witnessed_checkpoint_verifies_both_signatures() {
        let (root, head_key, witness_key, keyring) = two_org_custody("both");
        let mut head = checkpoint(0, 3);
        head.sign(&head_key).expect("signed by the head key");
        head.countersign(&witness_key)
            .expect("countersigned by the witness key");
        assert!(head.signed());
        assert!(head.witnessed());
        // Both signatures ride the ONE payload — the witness attests the
        // same checkpoint the head key sealed.
        let report = verify_chain(std::slice::from_ref(&head), &keyring);
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        assert_eq!(report.witness, "witnessed", "{:?}", report.problems);
        assert!(report.sound(), "{:?}", report.problems);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_forged_countersignature_is_named_and_never_a_downgrade() {
        let (root, head_key, witness_key, keyring) = two_org_custody("forged");
        let mut head = checkpoint(0, 3);
        head.sign(&head_key).expect("signed");
        head.countersign(&witness_key).expect("countersigned");
        // The forge: the checkpoint is edited AFTER witnessing — the
        // primary re-signed over the edit (a compromised head key), but
        // the witness seal still covers the checkpoint as it was.
        let mut forged = head.clone();
        forged.rows = 1;
        forged.sig = {
            let mut re_sign = forged.clone();
            re_sign.sign(&head_key).expect("re-signed over the edit");
            re_sign.sig
        };
        let report = verify_chain(std::slice::from_ref(&forged), &keyring);
        // The primary validates against the edited payload; the witness
        // seal does not — the second org's key is exactly what stops the
        // fork from reading as clean.
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        assert_eq!(report.witness, "invalid", "{:?}", report.problems);
        assert!(
            report
                .problems
                .iter()
                .any(|p| p.contains("COUNTERSIGNATURE DOES NOT VALIDATE")),
            "{:?}",
            report.problems
        );
        // Named as a forgery, never degraded to `single-signature` —
        // that degradation is the silent downgrade tebako#1103 forbids.
        assert_ne!(report.witness, "single-signature");
        assert!(!report.sound());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unknown_witness_key_is_reported_never_trusted() {
        let (root, head_key, witness_key, _) = two_org_custody("unknown");
        let mut head = checkpoint(0, 3);
        head.sign(&head_key).expect("signed");
        head.countersign(&witness_key).expect("countersigned");
        // The verifier pins ONLY the head key: the countersignature is
        // well-formed, but its signer is nobody the machine knows.
        let verifier = root.join("verifier-half");
        std::fs::create_dir_all(&verifier).unwrap();
        tebako_signer::register_trusted(&verifier, &head_key.public_key).expect("head pinned");
        let keyring = tebako_signer::verification_keyring(&verifier).expect("keyring");
        let report = verify_chain(std::slice::from_ref(&head), &keyring);
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        assert_eq!(report.witness, "unknown-key", "{:?}", report.problems);
        // Reported, never upgraded — the chain still reads sound, exactly
        // like the primary's unknown-key.
        assert!(report.sound(), "{:?}", report.problems);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_torn_countersignature_slot_is_a_finding() {
        let (root, head_key, witness_key, keyring) = two_org_custody("torn");
        let mut head = checkpoint(0, 3);
        head.sign(&head_key).expect("signed");
        head.countersign(&witness_key).expect("countersigned");
        // A stripped wsig must not read as a quiet single-signature
        // checkpoint: the pair comes whole or not at all.
        let mut torn = head.clone();
        torn.wsig = "-".to_string();
        assert!(torn.countersignature_torn());
        let report = verify_chain(std::slice::from_ref(&torn), &keyring);
        assert!(
            report.problems.iter().any(|p| p.contains("slot is torn")),
            "{:?}",
            report.problems
        );
        assert!(!report.sound());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn heads_round_trip_through_their_rendered_line() {
        let r = "a".repeat(64);
        let h = head(3, &r, 9, &"b".repeat(64));
        let text = format!("{}\n", h.render());
        let parsed = parse_heads(&text).expect("parses");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].seq, 3);
        assert_eq!(parsed[0].rows, 9);
        assert_eq!(parsed[0].payload(), h.payload());
        assert!(!parsed[0].signed());
        assert!(!parsed[0].witnessed());
        assert!(!parsed[0].countersignature_torn());
    }

    #[test]
    fn the_countersignature_slot_round_trips_and_pre_witness_lines_read_bare() {
        // A witnessed head: every field survives render → parse, and the
        // payload — what BOTH signatures cover — is untouched by the slot.
        let r = "c".repeat(64);
        let mut h = head(0, &r, 1, "-");
        h.wkey = "0123456789abcdef".to_string();
        h.wsig = "deadbeef".repeat(8);
        let parsed = parse_heads(&format!("{}\n", h.render())).expect("parses");
        assert_eq!(parsed[0], h);
        assert!(parsed[0].witnessed());
        assert_eq!(parsed[0].payload(), h.payload());

        // A pre-witness log line carries no wkey/wsig tokens at all: the
        // reader defaults the slot to `-`/`-` — format version 1 forever,
        // so yesterday's log parses on today's build (spec 41 §4).
        let line = format!("0 ts=1 root={} rows=1 prev=- key=- sig=-\n", "a".repeat(64));
        let parsed = parse_heads(&line).expect("a pre-witness head parses");
        assert_eq!(parsed[0].wkey, "-");
        assert_eq!(parsed[0].wsig, "-");
        assert!(!parsed[0].witnessed());
    }

    #[test]
    fn a_damaged_head_line_is_a_finding() {
        assert!(parse_heads("0 ts=1 root=zz rows=1 prev=- key=- sig=-\n")
            .unwrap_err()
            .1
            .contains("malformed root"));
        assert!(parse_heads("nonsense\n").unwrap_err().1.contains("seq"));
    }

    // ------------------------------------------------ witness memory (tebako#1294)

    fn write_log(path: &std::path::Path, heads: &[Head]) {
        let mut text = String::new();
        for h in heads {
            text.push_str(&h.render());
            text.push('\n');
        }
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_witness_registry_id_defaults_from_the_log_name() {
        assert_eq!(
            default_registry_id("/tmp/a/tpkg-registry.log"),
            "tpkg-registry"
        );
        assert_eq!(default_registry_id("registry.log"), "registry");
        assert_eq!(default_registry_id("foo/bar"), "bar");
        assert!(valid_registry_id("tpkg-registry").is_ok());
        assert!(valid_registry_id("../escape").is_err());
        assert!(valid_registry_id("a/b").is_err());
        assert!(valid_registry_id(".hidden").is_err());
    }

    #[test]
    fn countersign_bootstraps_advances_and_is_idempotent() {
        let (root, head_key, witness_key, keyring) = two_org_custody("cs-flow");
        // The witness machine's own store: the head key pinned, the witness
        // key in hand. The witness's own public half need not be pinned.
        let machine = root.join("witness-machine");
        std::fs::create_dir_all(&machine).unwrap();
        tebako_signer::register_trusted(&machine, &head_key.public_key).expect("head pinned");
        let log = root.join("tpkg-registry.log");
        let memory = root.join("witness").join("tpkg-registry.yaml");

        // Head 0, signed by the head key, unwitnessed: TOFU bootstrap.
        let mut h0 = checkpoint(0, 3);
        h0.sign(&head_key).expect("signed");
        write_log(&log, &[h0.clone()]);
        let (out, code) = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect("bootstrap countersigns");
        assert_eq!(code, 0);
        assert!(out.contains("countersigned head 0"), "{out}");
        let heads = parse_heads(&std::fs::read_to_string(&log).unwrap()).unwrap();
        assert!(heads[0].witnessed());
        assert_eq!(heads[0].wkey, witness_key.keyid_hex());
        let report = verify_chain(&heads, &keyring);
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        assert_eq!(report.witness, "witnessed", "{:?}", report.problems);
        let mem = load_witness_memory(&memory).unwrap();
        let rec = mem.registries.get("tpkg-registry").expect("memory record");
        assert_eq!(rec.last_seq, 0);
        assert_eq!(rec.last_root, h0.root);
        assert_eq!(rec.wkey, witness_key.keyid_hex());

        // Head 1 is the direct successor: countersigned and memory advanced.
        let mut h1 = checkpoint(1, 4);
        h1.prev = h0.root.clone();
        h1.sign(&head_key).expect("signed");
        write_log(&log, &[heads[0].clone(), h1.clone()]);
        let (out, code) = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect("countersigns the successor");
        assert_eq!(code, 0);
        assert!(out.contains("countersigned head 1"), "{out}");
        let heads = parse_heads(&std::fs::read_to_string(&log).unwrap()).unwrap();
        let report = verify_chain(&heads, &keyring);
        assert_eq!(report.signature, "valid", "{:?}", report.problems);
        assert_eq!(report.witness, "witnessed", "{:?}", report.problems);
        let mem = load_witness_memory(&memory).unwrap();
        assert_eq!(mem.registries["tpkg-registry"].last_seq, 1);
        assert_eq!(mem.registries["tpkg-registry"].last_root, h1.root);

        // Re-running on the same head is an idempotent success — the log
        // bytes are not rewritten.
        let before = std::fs::read(&log).unwrap();
        let (out, _) = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect("idempotent re-run");
        assert!(out.contains("already countersigned"), "{out}");
        assert_eq!(std::fs::read(&log).unwrap(), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn countersign_refuses_a_split_view_and_a_stale_head() {
        let (root, head_key, witness_key, _keyring) = two_org_custody("cs-split");
        let machine = root.join("witness-machine");
        std::fs::create_dir_all(&machine).unwrap();
        tebako_signer::register_trusted(&machine, &head_key.public_key).unwrap();
        let log = root.join("tpkg-registry.log");
        let memory = root.join("witness").join("tpkg-registry.yaml");

        let mut h0 = checkpoint(0, 3);
        h0.sign(&head_key).unwrap();
        write_log(&log, &[h0.clone()]);
        log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect("bootstrap");

        // A conflicting head at the remembered seq, validly signed by the
        // head key: the head key presents a different history.
        let mut conflicting = checkpoint(0, 5);
        conflicting.sign(&head_key).unwrap();
        assert_ne!(conflicting.root, h0.root);
        write_log(&log, &[conflicting]);
        let err = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect_err("a split view must be refused");
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("SPLIT VIEW"), "{}", err.message);
        assert!(
            !parse_heads(&std::fs::read_to_string(&log).unwrap()).unwrap()[0].witnessed(),
            "a refused head is never rewritten"
        );

        // Advance the memory to head 1, then hand the witness the older log:
        // a rollback is refused.
        let mut h1 = checkpoint(1, 4);
        h1.prev = h0.root.clone();
        h1.sign(&head_key).unwrap();
        write_log(&log, &[h0.clone(), h1]);
        log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect("countersigns head 1");
        write_log(&log, &[h0]);
        let err = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect_err("a stale head must be refused");
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("STALE"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn countersign_refuses_an_unknown_or_unsigned_primary() {
        let (root, head_key, witness_key, _keyring) = two_org_custody("cs-trust");
        let machine = root.join("witness-machine");
        std::fs::create_dir_all(&machine).unwrap();
        let log = root.join("tpkg-registry.log");
        let memory = root.join("witness").join("tpkg-registry.yaml");

        // No pin for the head key: the witness cannot verify the primary.
        let mut h0 = checkpoint(0, 3);
        h0.sign(&head_key).unwrap();
        write_log(&log, &[h0]);
        let err = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect_err("an unknown primary key must be refused");
        assert_eq!(err.code, EX_TEBAKO_TRUST);
        assert!(
            err.message.contains("not in the trust store"),
            "{}",
            err.message
        );

        // The pin is added, and an unsigned head is refused in the
        // signature class.
        tebako_signer::register_trusted(&machine, &head_key.public_key).unwrap();
        write_log(&log, &[checkpoint(0, 3)]);
        let err = log_countersign_in(
            &machine,
            &witness_key,
            log.to_str().unwrap(),
            None,
            Some(memory.to_str().unwrap()),
            false,
        )
        .expect_err("an unsigned head must be refused");
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE);
        assert!(err.message.contains("unsigned"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_witness_memory_refuses_every_non_successor_shape_and_catches_up() {
        let mut h0 = checkpoint(0, 3);
        h0.key = "aa".repeat(8);
        h0.sig = "00".to_string();
        let mut h1 = checkpoint(1, 4);
        h1.prev = h0.root.clone();
        let mut h2 = checkpoint(2, 5);
        h2.prev = h1.root.clone();
        let heads = vec![h0.clone(), h1.clone(), h2.clone()];
        let by_me = "aa".repeat(8);

        // TOFU: no memory -> sign only the newest head.
        let (to_sign, already) = plan_countersign(&heads, None, &by_me).unwrap();
        assert_eq!(to_sign, vec![2]);
        assert!(already.is_empty());

        // Catch-up: a run of direct successors is signed in order.
        let rec = WitnessRecord {
            last_seq: 0,
            last_root: h0.root.clone(),
            wkey: by_me.clone(),
        };
        let (to_sign, already) = plan_countersign(&heads, Some(&rec), &by_me).unwrap();
        assert_eq!(to_sign, vec![1, 2]);
        assert!(already.is_empty());

        // Same size, different root: SPLIT VIEW.
        let mut split = rec.clone();
        split.last_root = "f".repeat(64);
        let err = plan_countersign(&heads, Some(&split), &by_me).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("SPLIT VIEW"), "{}", err.message);

        // Newest behind the memory: STALE.
        let mut stale = rec.clone();
        stale.last_seq = 2;
        stale.last_root = h2.root.clone();
        let err = plan_countersign(&heads[..2], Some(&stale), &by_me).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("STALE"), "{}", err.message);

        // The memory remembers seq 0, the next head in the log is seq 2: GAP.
        let gap_heads = vec![h0.clone(), h2.clone()];
        let err = plan_countersign(&gap_heads, Some(&rec), &by_me).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("GAP"), "{}", err.message);

        // Seq 1 does not name the remembered root as its prev: not the
        // direct successor.
        let mut fork = h1.clone();
        fork.prev = "9".repeat(64);
        let fork_heads = vec![h0.clone(), fork];
        let err = plan_countersign(&fork_heads, Some(&rec), &by_me).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(
            err.message.contains("NOT THE DIRECT SUCCESSOR"),
            "{}",
            err.message
        );

        // A head already countersigned by another witness is refused.
        let mut other = h1.clone();
        other.wkey = "bb".repeat(8);
        other.wsig = "00".to_string();
        let other_heads = vec![h0.clone(), other];
        let err = plan_countersign(&other_heads, Some(&rec), &by_me).unwrap_err();
        assert!(
            err.message.contains("different witness key"),
            "{}",
            err.message
        );

        // A head already sealed by this witness is recorded, not re-signed.
        let mut mine = h1.clone();
        mine.wkey = by_me.clone();
        mine.wsig = "00".to_string();
        let mine_heads = vec![h0, mine];
        let (to_sign, already) = plan_countersign(&mine_heads, Some(&rec), &by_me).unwrap();
        assert!(to_sign.is_empty());
        assert_eq!(already, vec![1]);
    }

    // -------------------------------------------- consistency proofs (tebako#1295)

    #[test]
    fn every_consistency_proof_pair_proves_and_rebuilds_both_roots() {
        for n in 1..=17usize {
            let l = lines(n);
            let root_n = tree_root(&l);
            for m in 0..=n {
                let proof = consistency_proof(&l, m, n).expect("consistency proof");
                if m == 0 || m == n {
                    assert!(proof.is_empty(), "m={m} n={n}: empty proof");
                } else {
                    assert!(!proof.is_empty(), "m={m} n={n}: a non-empty proof");
                }
                let root_m = if m == 0 {
                    empty_tree_root()
                } else {
                    tree_root(&l[..m])
                };
                verify_consistency(m, n, &root_m, &root_n, &proof)
                    .unwrap_or_else(|e| panic!("m={m} n={n}: {}", e.message));
            }
        }
    }

    #[test]
    fn a_consistency_proof_that_is_tampered_short_long_or_wrong_root_fails() {
        let l = lines(7);
        let root_m = tree_root(&l[..3]);
        let root_n = tree_root(&l[..7]);
        let proof = consistency_proof(&l, 3, 7).unwrap();
        assert!(proof.len() >= 2);

        // A flipped bit in a proof hash.
        let mut bad = proof.clone();
        bad[0][0] ^= 1;
        let err = verify_consistency(3, 7, &root_m, &root_n, &bad).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("does not rebuild"), "{}", err.message);

        // A truncated proof.
        let short = &proof[..proof.len() - 1];
        let err = verify_consistency(3, 7, &root_m, &root_n, short).unwrap_err();
        assert!(err.message.contains("short"), "{}", err.message);

        // A proof with a trailing extra hash.
        let mut long = proof.clone();
        long.push([9u8; 32]);
        let err = verify_consistency(3, 7, &root_m, &root_n, &long).unwrap_err();
        assert!(
            err.message.contains("more than the proof needs"),
            "{}",
            err.message
        );

        // The right proof against a different old root (the old tree is not
        // a prefix of the new one).
        let other_m = tree_root(&l[..2]);
        let err = verify_consistency(3, 7, &other_m, &root_n, &proof).unwrap_err();
        assert!(err.message.contains("old root"), "{}", err.message);

        // The right proof against a different new root.
        let other_n = tree_root(&l[..6]);
        let err = verify_consistency(3, 7, &root_m, &other_n, &proof).unwrap_err();
        assert!(err.message.contains("new root"), "{}", err.message);

        // Sizes that are not non-decreasing.
        let err = verify_consistency(7, 3, &root_n, &root_m, &proof).unwrap_err();
        assert!(err.message.contains("non-decreasing") || err.message.contains("extends"));
        assert!(consistency_proof(&l, 7, 3).is_err());

        // The empty tree is consistent with any tree only with an empty proof,
        // and the old root at size 0 must be the defined empty-tree root.
        assert!(verify_consistency(0, 7, &empty_tree_root(), &root_n, &[]).is_ok());
        assert!(verify_consistency(0, 7, &empty_tree_root(), &root_n, &proof).is_err());
        let err = verify_consistency(0, 7, &root_m, &root_n, &[]).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_LEDGER);
        assert!(err.message.contains("empty tree"), "{}", err.message);
        assert!(verify_consistency(0, 0, &empty_tree_root(), &root_m, &[]).is_err());
    }

    #[test]
    fn the_head_record_tree_appends_one_leaf_per_head() {
        let mut h0 = checkpoint(0, 3);
        h0.key = "0000000000000000".to_string();
        h0.sig = "aa".to_string();
        let mut h1 = checkpoint(1, 4);
        h1.prev = h0.root.clone();
        h1.key = "0000000000000000".to_string();
        h1.sig = "bb".to_string();
        let leaves1 = head_record_leaves(std::slice::from_ref(&h0));
        let leaves2 = head_record_leaves(&[h0.clone(), h1.clone()]);
        assert_eq!(leaves1.len(), 1);
        assert_eq!(leaves2.len(), 2);
        assert_eq!(leaves2[0], leaves1[0]);
        assert_eq!(leaves2[1], h1.payload().into_bytes());
        assert_eq!(
            head_record_root(&[h0.clone(), h1.clone()]),
            tree_root(&leaves2)
        );
        assert_ne!(
            head_record_root(std::slice::from_ref(&h0)),
            tree_root(&leaves2)
        );
        // The head-record proof from 1 to 2 leaves verifies.
        let proof = consistency_proof(&leaves2, 1, 2).unwrap();
        verify_consistency(
            1,
            2,
            &head_record_root(std::slice::from_ref(&h0)),
            &head_record_root(&[h0, h1]),
            &proof,
        )
        .unwrap();
    }
}
