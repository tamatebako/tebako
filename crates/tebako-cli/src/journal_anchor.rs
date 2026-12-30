//! Journal checkpoint anchoring (spec 40 §4.4–4.5).
//!
//! The seal beside a journal detects edits, but a re-seal is itself a new
//! record: an operator (or anyone with write access) can rewrite the
//! journal and seal it again. Deep hermeticity adds an opt-in, append-only
//! anchor log — a plain file path supplied with `--anchor <log>`, no
//! default service and no resolution dependency — to which journal
//! checkpoints (the seal's chain head + line count + timestamp) are
//! appended.
//!
//! The anchor log reuses spec 41's head-record shape and RFC 6962 tree
//! (spec 41 §3–4):
//!
//! - each checkpoint is a head record `<seq> ts=… root=… lines=… head=…
//!   prev=… key=… sig=…`, chained by `seq` and `prev` (the previous head's
//!   `root`);
//! - `root` is the RFC 6962 Merkle root over the journal's first `lines`
//!   raw line bytes, so an auditor recomputes it from the journal in hand;
//! - `head` is spec 40 §4.1's chain digest over the same prefix;
//! - `key`/`sig` sign the canonical payload
//!   `tebako-journal-anchor-1\n<seq>\n<ts>\n<root>\n<lines>\n<head>\n<prev>\n`
//!   with the same press-local key that signs the seal (`-`/`-` when
//!   unsigned).

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::TebakoError;

const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_SIGNATURE: i32 = 71;
/// A ledger finding (spec 40 §6). The constant's owner is `tpkg`.
pub const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

/// The anchor head payload's first line (spec 40 §4.4).
const ANCHOR_PAYLOAD_TAG: &str = "tebako-journal-anchor-1";

/// Named findings (spec 40 §4.5): the vocabulary the anchored verifier
/// reports in `finding` (and that error messages carry).
pub const FINDING_ALTERED: &str = "altered";
pub const FINDING_REMOVED: &str = "removed";
pub const FINDING_ANCHOR_EMPTY: &str = "anchor-empty";
pub const FINDING_ANCHOR_MALFORMED: &str = "anchor-malformed";
pub const FINDING_ANCHOR_TRUNCATED: &str = "anchor-truncated";
pub const FINDING_ANCHOR_SEQ_GAP: &str = "anchor-seq-gap";
pub const FINDING_ANCHOR_FORK: &str = "anchor-fork";
pub const FINDING_ANCHOR_ROLLBACK: &str = "anchor-rollback";
pub const FINDING_ANCHOR_SIGNATURE_INVALID: &str = "anchor-signature-invalid";

/// One anchor-log head record (spec 40 §4.4): a journal checkpoint bound
/// to spec 41's head-record shape and RFC 6962 tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorHead {
    pub seq: u64,
    pub ts: u64,
    /// RFC 6962 root over the journal's first `lines` raw line bytes.
    pub root: String,
    /// Journal lines this checkpoint covers.
    pub lines: usize,
    /// Spec 40 §4.1 chain head over the same prefix.
    pub head: String,
    /// The previous head's root, or `-` for seq 0.
    pub prev: String,
    /// The signer's keyid in hex, or `-` for an unsigned head.
    pub key: String,
    /// The detached armored signature, hex-encoded, or `-`.
    pub sig: String,
    /// The log file's 1-based line this record came from.
    pub line: usize,
}

impl AnchorHead {
    pub fn signed(&self) -> bool {
        self.key != "-" && self.sig != "-"
    }

    /// Exactly one signature field is present: a torn slot is damage,
    /// never an unsigned head.
    pub fn signature_torn(&self) -> bool {
        (self.key != "-") != (self.sig != "-")
    }

    /// The canonical signed payload (spec 40 §4.4) — byte-exact, so a
    /// verifier reconstructs it instead of parsing the head's own line.
    pub fn payload(&self) -> String {
        format!(
            "{ANCHOR_PAYLOAD_TAG}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.seq, self.ts, self.root, self.lines, self.head, self.prev
        )
    }

    pub fn render(&self) -> String {
        format!(
            "{} ts={} root={} lines={} head={} prev={} key={} sig={}",
            self.seq, self.ts, self.root, self.lines, self.head, self.prev, self.key, self.sig
        )
    }
}

/// Lowercase hex — the one rendering every digest in this document uses.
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

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parse an anchor log. Every line must parse: a damaged anchor log is a
/// finding, never a line to skip past (corrupting the anchor is an
/// attacker's first move, so damage there is never noise).
pub fn parse_anchor_heads(text: &str) -> Result<Vec<AnchorHead>, (usize, String)> {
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
                format!("anchor head {line_no} has no readable seq: {raw}"),
            )
        })?;
        let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
        for token in tokens {
            if let Some((k, v)) = token.split_once('=') {
                fields.entry(k).or_insert(v);
            }
        }
        let need = |k: &str| {
            fields.get(k).copied().ok_or_else(|| {
                (
                    line_no,
                    format!("anchor head {line_no} is missing '{k}': {raw}"),
                )
            })
        };
        let root = need("root")?;
        if !is_sha256_hex(root) {
            return Err((
                line_no,
                format!("anchor head {line_no} carries a malformed root '{root}'"),
            ));
        }
        let head = need("head")?;
        if !is_sha256_hex(head) {
            return Err((
                line_no,
                format!("anchor head {line_no} carries a malformed head '{head}'"),
            ));
        }
        let prev = need("prev")?;
        if !is_sha256_hex(prev) && prev != "-" {
            return Err((
                line_no,
                format!("anchor head {line_no} carries a malformed prev '{prev}'"),
            ));
        }
        let lines: usize = need("lines")?.parse().map_err(|_| {
            (
                line_no,
                format!("anchor head {line_no} has an unreadable lines count: {raw}"),
            )
        })?;
        heads.push(AnchorHead {
            seq,
            ts: need("ts")?.parse().map_err(|_| {
                (
                    line_no,
                    format!("anchor head {line_no} has an unreadable ts: {raw}"),
                )
            })?,
            root: root.to_ascii_lowercase(),
            lines,
            head: head.to_ascii_lowercase(),
            prev: prev.to_ascii_lowercase(),
            key: need("key")?.to_string(),
            sig: need("sig")?.to_string(),
            line: line_no,
        });
    }
    Ok(heads)
}

/// One named finding from the anchor log's chain walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorProblem {
    pub finding: &'static str,
    pub detail: String,
}

/// What an anchor-log chain verification found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnchorChainReport {
    pub heads: usize,
    pub problems: Vec<AnchorProblem>,
    /// The newest head's signature verdict: `valid` | `unknown-key` |
    /// `invalid` | `unsigned`.
    pub signature: &'static str,
}

impl AnchorChainReport {
    pub fn sound(&self) -> bool {
        self.problems.is_empty()
    }

    /// The first named finding, if any.
    pub fn finding(&self) -> Option<&'static str> {
        self.problems.first().map(|p| p.finding)
    }
}

/// Structural chain checks: `seq` contiguous from 0, `prev` links to the
/// previous `root`, and `lines` non-decreasing (a decline is a rollback,
/// or a rotation that must start a new anchor log).
fn structural_problems(heads: &[AnchorHead]) -> Vec<AnchorProblem> {
    let mut problems = Vec::new();
    if heads.is_empty() {
        problems.push(AnchorProblem {
            finding: FINDING_ANCHOR_EMPTY,
            detail: "the anchor log holds no checkpoints — nothing to verify".to_string(),
        });
        return problems;
    }
    for (i, head) in heads.iter().enumerate() {
        if i == 0 {
            if head.prev != "-" {
                problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_TRUNCATED,
                    detail: format!(
                        "checkpoint {} starts the anchor log but names prev={} — the log was truncated",
                        head.seq, head.prev
                    ),
                });
            }
            if head.seq != 0 {
                problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_SEQ_GAP,
                    detail: format!(
                        "the anchor log starts at checkpoint {} rather than 0 — the log was truncated",
                        head.seq
                    ),
                });
            }
        } else {
            let before = &heads[i - 1];
            if head.seq != before.seq + 1 {
                problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_SEQ_GAP,
                    detail: format!(
                        "checkpoint {} follows checkpoint {} — the seq must be contiguous (a gap is an edited anchor log)",
                        head.seq, before.seq
                    ),
                });
            }
            if head.prev != before.root {
                problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_FORK,
                    detail: format!(
                        "FORK: checkpoint {} names prev={} but checkpoint {}'s root is {} — the anchor log diverged",
                        head.seq, head.prev, before.seq, before.root
                    ),
                });
            }
            if head.lines < before.lines {
                problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_ROLLBACK,
                    detail: format!(
                        "checkpoint {} covers {} line(s), down from {} at checkpoint {} — the journal was rolled back (or rotated: start a new anchor log)",
                        head.seq, head.lines, before.lines, before.seq
                    ),
                });
            }
        }
    }
    problems
}

/// Walk the anchor chain and verify the newest head's signature
/// (mirroring spec 41 §4–5's chain law and signature class).
pub fn verify_chain(heads: &[AnchorHead], keyring: &[u8]) -> AnchorChainReport {
    let mut report = AnchorChainReport {
        heads: heads.len(),
        problems: structural_problems(heads),
        signature: if heads.last().map(AnchorHead::signed).unwrap_or(false) {
            "unknown-key"
        } else {
            "unsigned"
        },
    };
    for (i, head) in heads.iter().enumerate() {
        let newest = i + 1 == heads.len();
        if head.signature_torn() {
            if newest {
                report.signature = "invalid";
            }
            report.problems.push(AnchorProblem {
                finding: FINDING_ANCHOR_SIGNATURE_INVALID,
                detail: format!(
                    "checkpoint {}: the signature slot is torn — key and sig come as a pair or not at all",
                    head.seq
                ),
            });
            continue;
        }
        if !head.signed() {
            continue;
        }
        let sig = match from_hex(&head.sig) {
            Ok(sig) => sig,
            Err(_) => {
                if newest {
                    report.signature = "invalid";
                }
                report.problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_SIGNATURE_INVALID,
                    detail: format!("checkpoint {}: the signature is not hex", head.seq),
                });
                continue;
            }
        };
        match tebako_signer::verify_detached_full(keyring, head.payload().as_bytes(), &sig) {
            Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                if newest {
                    report.signature = "invalid";
                }
                report.problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_SIGNATURE_INVALID,
                    detail: format!(
                        "checkpoint {}: the SIGNATURE DOES NOT VALIDATE — the anchor head was re-written",
                        head.seq
                    ),
                });
            }
            Ok(tebako_signer::VerifyOutcome::Trusted(_)) if newest => report.signature = "valid",
            Ok(tebako_signer::VerifyOutcome::Untrusted(_)) if newest => {
                report.signature = "unknown-key"
            }
            Err(_) => {
                if newest {
                    report.signature = "invalid";
                }
                report.problems.push(AnchorProblem {
                    finding: FINDING_ANCHOR_SIGNATURE_INVALID,
                    detail: format!(
                        "checkpoint {}: the signature could not be checked",
                        head.seq
                    ),
                });
            }
            _ => {}
        }
    }
    report
}

/// Read and parse an anchor log. A missing log is a named IO error with
/// the remedy; a damaged log is a ledger finding (exit 80).
pub fn read_anchor_log(path: &Path) -> Result<Vec<AnchorHead>, TebakoError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_anchor_heads(&text).map_err(|(_, msg)| {
            TebakoError::new(
                format!(
                    "{FINDING_ANCHOR_MALFORMED}: {msg} — the anchor log {} is damaged; refusing to verify against it",
                    path.display()
                ),
                EX_TEBAKO_LEDGER,
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TebakoError::new(
            format!(
                "no anchor log at {} — run 'tebako audit --seal --anchor {}' on the host that sealed it",
                path.display(),
                path.display()
            ),
            EX_TEBAKO_IO,
        )),
        Err(e) => Err(TebakoError::new(
            format!("cannot read the anchor log {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )),
    }
}

/// Append one checkpoint head to the anchor log (creating it when absent),
/// signing the canonical payload with `key` when one is available.
///
/// Refuses a damaged, forked, gapped or rolled-back log by name: an
/// append-only log that silently extends damage is no anchor at all.
pub fn append_checkpoint(
    log_path: &Path,
    ts: u64,
    lines: usize,
    head: &str,
    root: &str,
    key: Option<&tebako_signer::PressKey>,
) -> Result<AnchorHead, TebakoError> {
    let existing = match std::fs::read_to_string(log_path) {
        Ok(text) => parse_anchor_heads(&text).map_err(|(_, msg)| {
            TebakoError::new(
                format!(
                    "{FINDING_ANCHOR_MALFORMED}: {msg} — refusing to append to the damaged anchor log {}",
                    log_path.display()
                ),
                EX_TEBAKO_LEDGER,
            )
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            return Err(TebakoError::new(
                format!("cannot read the anchor log {}: {e}", log_path.display()),
                EX_TEBAKO_IO,
            ))
        }
    };
    let structural = if existing.is_empty() {
        Vec::new()
    } else {
        structural_problems(&existing)
    };
    if let Some(problem) = structural.first() {
        return Err(TebakoError::new(
            format!(
                "{}: {} — refusing to append to the anchor log {}",
                problem.finding,
                problem.detail,
                log_path.display()
            ),
            EX_TEBAKO_LEDGER,
        ));
    }
    if let Some(last) = existing.last() {
        if lines < last.lines {
            return Err(TebakoError::new(
                format!(
                    "{FINDING_ANCHOR_ROLLBACK}: the journal covers {lines} line(s), down from {} at checkpoint {} — a journal cannot shrink under one anchor log (start a new log after rotation)",
                    last.lines, last.seq
                ),
                EX_TEBAKO_LEDGER,
            ));
        }
    }

    let (seq, prev) = match existing.last() {
        None => (0u64, "-".to_string()),
        Some(last) => (last.seq + 1, last.root.clone()),
    };
    let mut anchor = AnchorHead {
        seq,
        ts,
        root: root.to_ascii_lowercase(),
        lines,
        head: head.to_ascii_lowercase(),
        prev,
        key: "-".to_string(),
        sig: "-".to_string(),
        line: existing.len() + 1,
    };
    if let Some(key) = key {
        let sig = tebako_signer::sign_detached(
            anchor.payload().as_bytes(),
            &key.secret_key,
            &key.fingerprint,
        )
        .map_err(|e| {
            TebakoError::new(
                format!(
                    "cannot sign the anchor checkpoint with key {}: {e} (press 'tebako keys' to inspect the key store)",
                    key.keyid_hex()
                ),
                EX_TEBAKO_SIGNATURE,
            )
        })?;
        anchor.key = key.keyid_hex();
        anchor.sig = hex(&sig);
    }
    if let Some(dir) = log_path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| {
                TebakoError::new(
                    format!("cannot create {}: {e}", dir.display()),
                    EX_TEBAKO_IO,
                )
            })?;
        }
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|e| {
            TebakoError::new(
                format!("cannot open the anchor log {}: {e}", log_path.display()),
                EX_TEBAKO_IO,
            )
        })?;
    use std::io::Write as _;
    writeln!(file, "{}", anchor.render()).map_err(|e| {
        TebakoError::new(
            format!("cannot write the anchor log {}: {e}", log_path.display()),
            EX_TEBAKO_IO,
        )
    })?;
    Ok(anchor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(seq: u64, ts: u64, root: &str, lines: usize, head: &str, prev: &str) -> AnchorHead {
        AnchorHead {
            seq,
            ts,
            root: root.to_string(),
            lines,
            head: head.to_string(),
            prev: prev.to_string(),
            key: "-".to_string(),
            sig: "-".to_string(),
            line: (seq + 1) as usize,
        }
    }

    #[test]
    fn an_anchor_head_round_trips_through_its_rendered_line() {
        let r = "a".repeat(64);
        let h = head(3, 1_761_000_003, &r, 9, &"b".repeat(64), &"c".repeat(64));
        let text = format!("{}\n", h.render());
        let parsed = parse_anchor_heads(&text).expect("parses");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].line, 1);
        assert_eq!(parsed[0].seq, h.seq);
        assert_eq!(parsed[0].ts, h.ts);
        assert_eq!(parsed[0].root, h.root);
        assert_eq!(parsed[0].lines, h.lines);
        assert_eq!(parsed[0].head, h.head);
        assert_eq!(parsed[0].prev, h.prev);
        assert_eq!(parsed[0].key, h.key);
        assert_eq!(parsed[0].sig, h.sig);
        assert_eq!(parsed[0].payload(), h.payload());
        assert!(!parsed[0].signed());
    }

    #[test]
    fn a_sound_anchor_chain_verifies_and_a_fork_is_named() {
        let r0 = "a".repeat(64);
        let r1 = "b".repeat(64);
        let chain = vec![
            head(0, 1, &r0, 2, &"1".repeat(64), "-"),
            head(1, 2, &r1, 4, &"2".repeat(64), &r0),
        ];
        let report = verify_chain(&chain, b"");
        assert!(report.sound(), "{:?}", report.problems);
        assert_eq!(report.signature, "unsigned");

        let mut forked = chain.clone();
        forked[1].prev = "c".repeat(64);
        let report = verify_chain(&forked, b"");
        assert_eq!(report.finding(), Some(FINDING_ANCHOR_FORK));
    }

    #[test]
    fn a_seq_gap_a_truncated_log_and_a_rollback_are_named() {
        let r = "a".repeat(64);
        let gap = vec![
            head(0, 1, &r, 2, &"1".repeat(64), "-"),
            head(2, 2, &r, 4, &"2".repeat(64), &r),
        ];
        assert_eq!(
            verify_chain(&gap, b"").finding(),
            Some(FINDING_ANCHOR_SEQ_GAP)
        );

        let truncated = vec![head(0, 1, &r, 2, &"1".repeat(64), &r)];
        assert_eq!(
            verify_chain(&truncated, b"").finding(),
            Some(FINDING_ANCHOR_TRUNCATED)
        );

        let rollback = vec![
            head(0, 1, &r, 4, &"1".repeat(64), "-"),
            head(1, 2, &r, 2, &"2".repeat(64), &r),
        ];
        assert_eq!(
            verify_chain(&rollback, b"").finding(),
            Some(FINDING_ANCHOR_ROLLBACK)
        );

        assert_eq!(verify_chain(&[], b"").finding(), Some(FINDING_ANCHOR_EMPTY));
    }

    #[test]
    fn a_damaged_anchor_line_is_a_finding_not_a_skip() {
        let err =
            parse_anchor_heads("0 ts=1 root=zz lines=1 head=aa prev=- key=- sig=-\n").unwrap_err();
        assert!(err.1.contains("malformed root"), "{}", err.1);
        let err = parse_anchor_heads(
            "0 ts=1 root=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa lines=1 head=zz prev=- key=- sig=-\n",
        )
        .unwrap_err();
        assert!(err.1.contains("malformed head"), "{}", err.1);
        let err = parse_anchor_heads("nonsense\n").unwrap_err();
        assert!(err.1.contains("seq"), "{}", err.1);
    }

    #[test]
    fn a_signed_anchor_head_verifies_and_a_forged_one_is_the_signature_class() {
        let dir =
            std::env::temp_dir().join(format!("tebako-journal-anchor-sig-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = tebako_signer::press_local_key(&dir).expect("a press-local key");
        tebako_signer::register_trusted(&dir, &key.public_key).expect("registered");
        let keyring = tebako_signer::verification_keyring(&dir).expect("keyring");

        let log = dir.join("anchor.log");
        let root = "a".repeat(64);
        let journal_head = "b".repeat(64);
        let appended = append_checkpoint(&log, 10, 3, &journal_head, &root, Some(&key)).unwrap();
        assert_eq!(appended.seq, 0);
        assert!(appended.signed());

        let heads = read_anchor_log(&log).unwrap();
        let report = verify_chain(&heads, &keyring);
        assert!(report.sound(), "{:?}", report.problems);
        assert_eq!(report.signature, "valid");

        // Editing any covered field after signing breaks the signature.
        let mut forged = heads;
        forged[0].head = "c".repeat(64);
        let report = verify_chain(&forged, &keyring);
        assert_eq!(report.signature, "invalid");
        assert_eq!(report.finding(), Some(FINDING_ANCHOR_SIGNATURE_INVALID));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appending_chains_seq_and_prev_and_refuses_a_damaged_log() {
        let dir = std::env::temp_dir().join(format!(
            "tebako-journal-anchor-append-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("nested").join("anchor.log");
        let r0 = "a".repeat(64);
        let r1 = "b".repeat(64);
        let h0 = append_checkpoint(&log, 1, 2, &"1".repeat(64), &r0, None).unwrap();
        assert_eq!(h0.seq, 0);
        assert_eq!(h0.prev, "-");
        let h1 = append_checkpoint(&log, 2, 4, &"2".repeat(64), &r1, None).unwrap();
        assert_eq!(h1.seq, 1);
        assert_eq!(h1.prev, r0);

        // A shrinking journal cannot be appended under the same log.
        let err =
            append_checkpoint(&log, 3, 3, &"3".repeat(64), &"c".repeat(64), None).unwrap_err();
        assert!(
            err.message.contains(FINDING_ANCHOR_ROLLBACK),
            "{}",
            err.message
        );

        // A damaged log is refused, never silently extended.
        std::fs::write(&log, "garbage\n").unwrap();
        let err =
            append_checkpoint(&log, 3, 5, &"3".repeat(64), &"c".repeat(64), None).unwrap_err();
        assert!(
            err.message.contains(FINDING_ANCHOR_MALFORMED),
            "{}",
            err.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
