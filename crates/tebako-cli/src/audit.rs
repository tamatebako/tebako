//! `tebako audit` — the audit ledger's reader and its anchor (spec 40).
//!
//! The ledger itself is written by everyone else: the bootstrap records the
//! loader's fetch/verify/mount/exec decisions, `tfs::journal` records the
//! driver's and preload's policy/VFS/overlay/decrypt decisions, the shim
//! records dispatch. This module reads that one file, answers questions
//! about it, and anchors it:
//!
//! - **queries** (`--since`, `--until`, `--event`, `--artifact`, `--tail`)
//!   are read-only end to end — no store stamp, no network-config install,
//!   no journal write (spec 40 §1's read-only law: an auditor runs this on
//!   a host whose store may predate the binary in their hand);
//! - **`--seal`** appends one chained-digest record to `<journal>.seal`,
//!   signed with the press-local key unless the run opted out; with
//!   `--anchor <log>` it also appends a checkpoint head to an opt-in,
//!   append-only transparency log (spec 40 §4.4);
//! - **`--verify`** recomputes the chain and compares it to the last seal
//!   (or, with `--anchor <log>`, to the anchored checkpoints without
//!   trusting the local seal file), naming the record interval that no
//!   longer matches and the named finding (`altered`, `removed`, or an
//!   `anchor-*` finding; spec 40 §4.5).
//!
//! Damage is surfaced, never swallowed (spec 40 §2.2): an unparseable line
//! is reported with its line number and raw bytes, and `--strict` turns it
//! into exit 80.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Seek as _, Write as _};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::audit_event::{self, EventRecord, RedactionPolicy};
use crate::error::TebakoError;
use crate::journal_anchor::{self, AnchorHead};

const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;
/// A forged/re-written anchor head signature (spec 41 §7's signature class).
const EX_TEBAKO_SIGNATURE: i32 = 71;
/// A ledger finding (spec 40 §6). The constant's owner is `tpkg`.
pub const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

/// The chain's domain separator (spec 40 §4.1).
const CHAIN_SEED: &str = "tebako-ledger-v1\n";

/// The seal payload's first line (spec 40 §4.2).
const SEAL_PAYLOAD_TAG: &str = "tebako-ledger-seal-v1";

/// The JSON document's version key and value (spec 40 §5).
const SCHEMA_KEY: &str = "audit_schema";
const SCHEMA_VERSION: u64 = 1;

const USAGE: &str = "usage: tebako audit [--since <t>] [--until <t>] [--event <e,…>] [--artifact <needle>] [--tail <n>] [--journal <path>] [--count] [--json [--follow] | --json-doc] [--strict] [--seal] [--verify] [--anchor <log>] [--max-age <days>] | tebako audit export [filters] [--journal <path>] [--format jsonl|otlp-json|cef] [--out <file>] [--send] [--otel-endpoint <url>] [--strict] | tebako audit verify [--journal <path>] [--json] [--strict] [--anchor <log>] | tebako audit evidence verify <verdict-file-or-dir|ref> [--json] | tebako audit report [--format json|html|txt] [--since <t>] [--until <t>] [--agent <id>] [--anchor <log>] [--out <file>] [--journal <path>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>]";
// ---------------------------------------------------------------- records

/// One parsed ledger record. `raw` keeps the exact bytes (newline
/// excluded) so line-mode output is the ledger's own text, not a
/// re-rendering of it — the property that lets a reader pipe an excerpt
/// to a digest and compare it with a seal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub line: usize,
    pub ts: u64,
    pub event: String,
    pub fields: BTreeMap<String, String>,
    pub raw: String,
}

/// A line the grammar cannot read, kept with its position so the report
/// can point at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed {
    pub line: usize,
    pub raw: String,
}

/// The whole ledger: the raw lines (the chain's input), the records they
/// parse into, and the damage among them.
///
/// `lines` holds BYTES, not strings: the chain must hash exactly what the
/// file holds (spec 40 §4.1's "exact bytes" is the whole anchor — hashing
/// a lossy UTF-8 rendering would let two different non-UTF-8 paths collide
/// to the same `U+FFFD` and change without detection). The parsed records
/// carry a lossy string for display and filtering, which is all a reader
/// needs.
#[derive(Debug, Clone, Default)]
pub struct Ledger {
    pub lines: Vec<Vec<u8>>,
    pub records: Vec<Record>,
    pub malformed: Vec<Malformed>,
}

impl Ledger {
    /// Parse a file's bytes. A final line without a terminating newline is
    /// still a record: the bytes are the record.
    pub fn parse(text: &[u8]) -> Ledger {
        let mut lines: Vec<Vec<u8>> = text.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
        // A file ending with its newline yields one trailing empty piece:
        // that is the terminator, not a record. Interior blank lines stay
        // — they are damage the auditor must see.
        if lines.last().map(Vec::is_empty).unwrap_or(false) {
            lines.pop();
        }
        let mut records = Vec::new();
        let mut malformed = Vec::new();
        for (idx, raw) in lines.iter().enumerate() {
            match parse_record(idx + 1, &String::from_utf8_lossy(raw)) {
                Ok(r) => records.push(r),
                Err(bad) => malformed.push(bad),
            }
        }
        Ledger {
            lines,
            records,
            malformed,
        }
    }

    /// Read and parse a journal file. A missing file is a named error
    /// carrying the path and the remedy — never an empty ledger, which
    /// would make "no records" and "no file" indistinguishable.
    pub fn read(path: &Path) -> Result<Ledger, TebakoError> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Ledger::parse(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(TebakoError::new(
                format!(
                    "no audit journal at {} — this host has run no tebako loads yet (set TEBAKO_HOME if the store lives elsewhere)",
                    path.display()
                ),
                EX_TEBAKO_IO,
            )),
            Err(e) => Err(TebakoError::new(
                format!("cannot read the audit journal {}: {e}", path.display()),
                EX_TEBAKO_IO,
            )),
        }
    }
}

/// Parse one line into a record (spec 40 §2.1). A token without `=` is a
/// continuation of the previous value, so a path containing spaces stays
/// one value instead of turning a legitimate record into damage.
pub fn parse_record(line: usize, raw: &str) -> Result<Record, Malformed> {
    let bad = || Malformed {
        line,
        raw: raw.to_string(),
    };
    if raw.trim().is_empty() {
        return Err(bad());
    }
    let mut tokens = raw.split(' ');
    let ts: u64 = tokens.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut last: Option<String> = None;
    for token in tokens {
        if token.is_empty() {
            continue;
        }
        match token.split_once('=') {
            Some((k, v)) => {
                // First wins (spec 40 §5's fields_map_rule): the writer's
                // first statement stands.
                fields.entry(k.to_string()).or_insert_with(|| v.to_string());
                last = Some(k.to_string());
            }
            None => match last.clone() {
                Some(k) => {
                    let joined = format!("{} {token}", fields.get(&k).cloned().unwrap_or_default());
                    fields.insert(k, joined);
                }
                None => return Err(bad()),
            },
        }
    }
    let event = fields.get("event").cloned().ok_or_else(bad)?;
    Ok(Record {
        line,
        ts,
        event,
        fields,
        raw: raw.to_string(),
    })
}

// ------------------------------------------------------------------ chain

/// The chain's seed digest (spec 40 §4.1).
pub fn chain_seed() -> [u8; 32] {
    Sha256::digest(CHAIN_SEED.as_bytes()).into()
}

/// The chain over `lines`, as hex. Each link hashes the previous RAW
/// 32-byte digest with the line's EXACT bytes plus its terminator, so the
/// terminator is normalized (a file whose final newline an editor added or
/// stripped is the same ledger) and nothing else is: a byte changed
/// anywhere shifts every following digest.
pub fn chain_head<'a, I>(lines: I) -> String
where
    I: IntoIterator<Item = &'a Vec<u8>>,
{
    let mut head = chain_seed();
    for line in lines {
        let mut d = Sha256::new();
        d.update(head);
        d.update(line);
        d.update(b"\n");
        head = d.finalize().into();
    }
    hex(&head)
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

/// The chain over a prefix of the ledger.
fn chain_prefix(ledger: &Ledger, count: usize) -> String {
    chain_head(ledger.lines.iter().take(count))
}

// ------------------------------------------------------------------ seals

/// One seal record (spec 40 §4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seal {
    pub ts: u64,
    pub head: String,
    pub lines: usize,
    /// The signer's keyid in hex, or `-` for an unsigned seal.
    pub key: String,
    /// The detached armored signature, hex-encoded, or `-`.
    pub sig: String,
    /// The seal file's 1-based line this record came from.
    pub line: usize,
}

impl Seal {
    pub fn signed(&self) -> bool {
        self.key != "-" && self.sig != "-"
    }

    /// The canonical signed payload (spec 40 §4.2) — byte-exact, so a
    /// verifier reconstructs it rather than parsing the seal's own line.
    pub fn payload(&self) -> String {
        format!(
            "{SEAL_PAYLOAD_TAG}\n{}\n{}\n{}\n",
            self.head, self.lines, self.ts
        )
    }

    /// Render the line this seal is stored as.
    pub fn render(&self) -> String {
        format!(
            "{} head={} lines={} key={} sig={}",
            self.ts, self.head, self.lines, self.key, self.sig
        )
    }
}

/// Parse the seal file. Every line must parse: a seal file with damage is
/// a ledger finding, not something to skip past (corrupting the anchor is
/// an attacker's first move, so damage there is never noise).
pub fn parse_seals(text: &str) -> Result<Vec<Seal>, (usize, String)> {
    let mut seals = Vec::new();
    for (idx, raw) in text.split('\n').enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line_no = idx + 1;
        let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
        let mut tokens = raw.split(' ');
        let ts: u64 = tokens.next().and_then(|t| t.parse().ok()).ok_or_else(|| {
            (
                line_no,
                format!("seal line {line_no} has no readable timestamp: {raw}"),
            )
        })?;
        for token in tokens {
            if let Some((k, v)) = token.split_once('=') {
                fields.entry(k).or_insert(v);
            }
        }
        let need = |k: &str| {
            fields.get(k).copied().ok_or_else(|| {
                (
                    line_no,
                    format!("seal line {line_no} is missing '{k}': {raw}"),
                )
            })
        };
        let head = need("head")?;
        if head.len() != 64 || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err((
                line_no,
                format!("seal line {line_no} carries a malformed head '{head}'"),
            ));
        }
        let lines: usize = need("lines")?.parse().map_err(|_| {
            (
                line_no,
                format!("seal line {line_no} has an unreadable 'lines' count: {raw}"),
            )
        })?;
        seals.push(Seal {
            ts,
            head: head.to_ascii_lowercase(),
            lines,
            key: need("key")?.to_string(),
            sig: need("sig")?.to_string(),
            line: line_no,
        });
    }
    Ok(seals)
}

// ----------------------------------------------------------- verification

/// The three outcomes of spec 40 §4.3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Sealed,
    Tampered,
    Unsealed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Sealed => "sealed",
            Outcome::Tampered => "tampered",
            Outcome::Unsealed => "unsealed",
        }
    }
}

/// What a verification found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    pub outcome: Outcome,
    pub seal_ts: u64,
    pub sealed_lines: usize,
    pub head: String,
    /// The unsealed tail's record count.
    pub tail: usize,
    /// The record interval no longer covered by its seal, 1-based and
    /// inclusive. `None` when the outcome is `Sealed`.
    pub divergence: Option<(usize, usize)>,
    /// The seal's signer keyid (hex) when signed.
    pub signer: Option<String>,
    /// `valid` | `unknown-key` | `invalid` | `unsigned`.
    pub signature: &'static str,
    /// The named finding (spec 40 §4.5): `null` when sealed; `altered`
    /// (a covered segment edited or inserted); `removed` (records gone);
    /// or an `anchor-*` finding when the anchor log itself is damaged,
    /// forked, truncated, rolled back, or forged.
    pub finding: Option<&'static str>,
    /// One sentence a human can act on.
    pub detail: String,
}

/// Recompute the chain and compare it to the seals. The LAST seal speaks
/// for the file; earlier seals locate the damage: the newest seal that
/// still matches marks the end of the known-good prefix, and the first
/// seal after it names the interval that changed.
pub fn verify(ledger: &Ledger, seals: &[Seal], keyring: &[u8]) -> Verification {
    let total = ledger.lines.len();
    let Some(last) = seals.last() else {
        return Verification {
            outcome: Outcome::Unsealed,
            seal_ts: 0,
            sealed_lines: 0,
            head: String::new(),
            tail: total,
            divergence: None,
            signer: None,
            signature: "unsigned",
            finding: None,
            detail: format!(
                "no seal covers this journal yet — {total} record(s), none anchored; run 'tebako audit --seal'"
            ),
        };
    };

    let mut known_good = 0usize;
    let mut first_failure: Option<&Seal> = None;
    for seal in seals {
        let matches = seal.lines <= total && chain_prefix(ledger, seal.lines) == seal.head;
        if matches {
            known_good = known_good.max(seal.lines);
        } else if first_failure.is_none() {
            first_failure = Some(seal);
        }
    }

    let signature = check_signature(last, keyring);
    let signer = last.signed().then(|| last.key.clone());

    match first_failure {
        None => Verification {
            outcome: Outcome::Sealed,
            seal_ts: last.ts,
            sealed_lines: last.lines,
            head: last.head.clone(),
            tail: total - last.lines,
            divergence: None,
            signer,
            signature,
            finding: None,
            detail: if signature == "invalid" {
                format!(
                    "the chain matches the seal of {} over {} record(s), but the seal's SIGNATURE DOES NOT VALIDATE — the seal was re-written",
                    last.ts, last.lines
                )
            } else if signature == "unknown-key" {
                format!(
                    "the chain matches the seal of {} over {} record(s); the signer key {} is not in the trusted keyring — authenticity unproven",
                    last.ts, last.lines, last.key
                )
            } else if last.signed() {
                format!(
                    "the chain matches the signed seal of {} over {} record(s) (signer {})",
                    last.ts, last.lines, last.key
                )
            } else {
                format!(
                    "the chain matches the UNSIGNED seal of {} over {} record(s) — edits are detected, forgery is not",
                    last.ts, last.lines
                )
            },
        },
        Some(failing) => {
            let removed = failing.lines > total;
            let from = if removed { total + 1 } else { known_good + 1 };
            let to = failing.lines;
            let detail = if removed {
                format!(
                    "records {from}–{to} are GONE: the seal of {} covers {} record(s) but the journal holds only {total}",
                    failing.ts, failing.lines
                )
            } else if known_good > 0 {
                format!(
                    "records {from}–{to} were altered: the seal of {} covers {} record(s) and no longer matches; the newest earlier seal still matching covers through record {known_good}, so the change is inside this interval",
                    failing.ts, failing.lines
                )
            } else {
                format!(
                    "records {from}–{to} were altered: the seal of {} covers {} record(s) and no longer matches (no earlier seal narrows it further)",
                    failing.ts, failing.lines
                )
            };
            Verification {
                outcome: Outcome::Tampered,
                seal_ts: failing.ts,
                sealed_lines: failing.lines,
                head: failing.head.clone(),
                tail: total.saturating_sub(failing.lines),
                divergence: Some((from, to)),
                signer,
                signature,
                finding: Some(if removed {
                    journal_anchor::FINDING_REMOVED
                } else {
                    journal_anchor::FINDING_ALTERED
                }),
                detail,
            }
        }
    }
}

/// Classify the last seal's signature. A signed seal whose signature does
/// not validate is a tamper finding, not a warning (spec 40 §4.3).
fn check_signature(seal: &Seal, keyring: &[u8]) -> &'static str {
    if !seal.signed() {
        return "unsigned";
    }
    let Ok(sig) = from_hex(&seal.sig) else {
        return "invalid";
    };
    match tebako_signer::verify_detached_full(keyring, seal.payload().as_bytes(), &sig) {
        Ok(tebako_signer::VerifyOutcome::Trusted(_)) => "valid",
        Ok(tebako_signer::VerifyOutcome::Untrusted(_)) => "unknown-key",
        Ok(tebako_signer::VerifyOutcome::Invalid(_)) => "invalid",
        Err(_) => "invalid",
    }
}

// ------------------------------------------------------ anchored verification

/// The anchored verify report's extra state (spec 40 §4.5): the anchor
/// log's own chain verdict plus the newest checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AnchorCheck {
    heads: usize,
    newest: AnchorHead,
    sound: bool,
    signature: &'static str,
    finding: Option<&'static str>,
    detail: String,
    problems: Vec<journal_anchor::AnchorProblem>,
}

/// Verify the journal against an anchor log's checkpoints (spec 40 §4.5).
/// The local seal file is never consulted: the anchor log is the trust
/// root, and each checkpoint binds both the spec 40 chain head and the
/// RFC 6962 root over the journal's first `lines` raw lines. `None` when
/// the anchor log holds no checkpoints.
fn verify_with_anchor(
    ledger: &Ledger,
    heads: &[AnchorHead],
    keyring: &[u8],
) -> Option<(Verification, AnchorCheck)> {
    let newest = heads.last()?.clone();
    let total = ledger.lines.len();
    let chain = journal_anchor::verify_chain(heads, keyring);

    let mut known_good = 0usize;
    let mut first_failure: Option<&AnchorHead> = None;
    let mut contradiction = false;
    for head in heads {
        let matches = head.lines <= total
            && chain_prefix(ledger, head.lines) == head.head
            && hex(&crate::registry_log::tree_root(&ledger.lines[..head.lines])) == head.root;
        if first_failure.is_none() {
            if matches {
                known_good = known_good.max(head.lines);
            } else {
                first_failure = Some(head);
            }
        } else if matches {
            // An earlier checkpoint disagrees with a later one that matches
            // the journal: the anchor log contradicts itself.
            contradiction = true;
        }
    }
    if let Some(failing) = first_failure {
        if failing.lines <= total && known_good >= failing.lines {
            contradiction = true;
        }
    }

    let (journal_outcome, divergence, journal_finding, journal_detail) = if contradiction {
        (
            Outcome::Tampered,
            None,
            Some(journal_anchor::FINDING_ANCHOR_FORK),
            "the anchor log is internally inconsistent: an earlier checkpoint disagrees with a later checkpoint that matches the journal (or with another checkpoint over the same lines) — the log diverged".to_string(),
        )
    } else if let Some(failing) = first_failure {
        let removed = failing.lines > total;
        let from = if removed { total + 1 } else { known_good + 1 };
        let to = failing.lines;
        if removed {
            (
                Outcome::Tampered,
                Some((from, to)),
                Some(journal_anchor::FINDING_REMOVED),
                format!(
                    "records {from}–{to} are GONE: anchored checkpoint {} covers {} record(s) but the journal holds only {total}",
                    failing.seq, failing.lines
                ),
            )
        } else {
            let chain_ok = chain_prefix(ledger, failing.lines) == failing.head;
            let root_ok = hex(&crate::registry_log::tree_root(
                &ledger.lines[..failing.lines],
            )) == failing.root;
            let bind = match (chain_ok, root_ok) {
                (false, false) => "the chain head and the RFC 6962 root no longer match",
                (false, true) => "the RFC 6962 root still matches but the chain head does not",
                (true, false) => "the chain head still matches but the RFC 6962 root does not",
                (true, true) => "the checkpoint no longer matches",
            };
            let detail = if known_good > 0 {
                format!(
                    "records {from}–{to} were altered: anchored checkpoint {} covers {} record(s) and {bind}; the newest earlier checkpoint still matching covers through record {known_good}, so the change is inside this interval",
                    failing.seq, failing.lines
                )
            } else {
                format!(
                    "records {from}–{to} were altered: anchored checkpoint {} covers {} record(s) and {bind} (no earlier checkpoint narrows it further)",
                    failing.seq, failing.lines
                )
            };
            (
                Outcome::Tampered,
                Some((from, to)),
                Some(journal_anchor::FINDING_ALTERED),
                detail,
            )
        }
    } else {
        (
            Outcome::Sealed,
            None,
            None,
            format!(
                "the journal matches anchored checkpoint {} of {} over {} record(s) (chain head and RFC 6962 root agree; signature {})",
                newest.seq, newest.ts, newest.lines, chain.signature
            ),
        )
    };

    let (outcome, finding, detail, anchor_finding, anchor_detail) = if chain.sound() {
        (
            journal_outcome,
            journal_finding,
            journal_detail.clone(),
            journal_finding,
            journal_detail,
        )
    } else {
        let first = &chain.problems[0];
        (
            Outcome::Tampered,
            Some(first.finding),
            first.detail.clone(),
            Some(first.finding),
            first.detail.clone(),
        )
    };

    let v = Verification {
        outcome,
        seal_ts: newest.ts,
        sealed_lines: newest.lines,
        head: newest.head.clone(),
        tail: total.saturating_sub(newest.lines),
        divergence,
        signer: newest.signed().then(|| newest.key.clone()),
        signature: chain.signature,
        finding,
        detail,
    };
    let check = AnchorCheck {
        heads: heads.len(),
        newest,
        sound: chain.sound(),
        signature: chain.signature,
        finding: anchor_finding,
        detail: anchor_detail,
        problems: chain.problems,
    };
    Some((v, check))
}

/// The report-facing anchor verification block (same data as the verify
/// document's `anchor` object, as plain Rust for the report renderer).
#[derive(Debug, Clone)]
pub struct ReportAnchor {
    pub log: std::path::PathBuf,
    pub heads: usize,
    pub newest: AnchorHead,
    pub sound: bool,
    pub signature: &'static str,
    pub finding: Option<&'static str>,
    pub detail: String,
    pub problems: Vec<journal_anchor::AnchorProblem>,
}

/// What `verify_for_report` found: the chain verdict plus the anchor block
/// when an anchor log was supplied.
#[derive(Debug, Clone)]
pub struct ReportVerification {
    pub verification: Verification,
    pub anchor: Option<ReportAnchor>,
}

/// Compute the ledger verification without printing or deciding an exit
/// code — `tebako audit report` renders it into the report and then fails
/// the command by name on a tamper finding.
pub fn verify_for_report(
    journal: &Path,
    ledger: &Ledger,
    anchor_log: Option<&Path>,
) -> Result<ReportVerification, TebakoError> {
    let keyring = match tfs::journal::tebako_home_dir() {
        Some(home) => tebako_signer::verification_keyring(&home).unwrap_or_default(),
        None => Vec::new(),
    };
    match anchor_log {
        Some(path) => {
            let heads = journal_anchor::read_anchor_log(path)?;
            if heads.is_empty() {
                return Err(TebakoError::new(
                    format!(
                        "{}: {}: the anchor log {} holds no checkpoints — nothing to verify (run 'tebako audit --seal --anchor {}' on the host that sealed it)",
                        journal.display(),
                        journal_anchor::FINDING_ANCHOR_EMPTY,
                        path.display(),
                        path.display()
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            let (v, check) =
                verify_with_anchor(ledger, &heads, &keyring).expect("non-empty anchor heads");
            Ok(ReportVerification {
                verification: v,
                anchor: Some(ReportAnchor {
                    log: path.to_path_buf(),
                    heads: check.heads,
                    newest: check.newest,
                    sound: check.sound,
                    signature: check.signature,
                    finding: check.finding,
                    detail: check.detail,
                    problems: check.problems,
                }),
            })
        }
        None => {
            let seal_path = tfs::journal::seal_file_of(journal);
            let seals = match std::fs::read_to_string(&seal_path) {
                Ok(text) => parse_seals(&text)
                    .map_err(|(_, msg)| TebakoError::new(msg, EX_TEBAKO_LEDGER))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => {
                    return Err(TebakoError::new(
                        format!("cannot read the seal {}: {e}", seal_path.display()),
                        EX_TEBAKO_IO,
                    ))
                }
            };
            Ok(ReportVerification {
                verification: verify(ledger, &seals, &keyring),
                anchor: None,
            })
        }
    }
}

// --------------------------------------------------------------- filters

/// The query filters (spec 40 §3.1).
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub events: BTreeSet<String>,
    pub artifact: Option<String>,
    pub tail: Option<usize>,
}

impl Query {
    /// Any filter set? `--seal` refuses them: an anchor covers the whole
    /// file or it is not an anchor.
    pub fn any(&self) -> bool {
        self.since.is_some()
            || self.until.is_some()
            || !self.events.is_empty()
            || self.artifact.is_some()
            || self.tail.is_some()
    }

    pub fn matches(&self, r: &Record) -> bool {
        if let Some(since) = self.since {
            if r.ts < since {
                return false;
            }
        }
        if let Some(until) = self.until {
            if r.ts > until {
                return false;
            }
        }
        if !self.events.is_empty() && !self.events.contains(&r.event) {
            return false;
        }
        if let Some(needle) = &self.artifact {
            // The body is everything after the timestamp: the artifact
            // reference as the writer recorded it (a name, a version, a
            // sha256, a URL fragment).
            let body = r.raw.split_once(' ').map_or("", |(_, b)| b);
            if !body.contains(needle.as_str()) {
                return false;
            }
        }
        true
    }

    /// Apply the filters in file order, then `--tail`. The order is never
    /// re-sorted: a ledger's order IS evidence.
    pub fn select<'a>(&self, ledger: &'a Ledger) -> Vec<&'a Record> {
        let mut out: Vec<&Record> = ledger.records.iter().filter(|r| self.matches(r)).collect();
        if let Some(n) = self.tail {
            if out.len() > n {
                out = out.split_off(out.len() - n);
            }
        }
        out
    }
}

/// Parse a time filter: unix seconds, or RFC 3339 UTC
/// (`YYYY-MM-DDTHH:MM:SSZ`). Nothing else — a local-time guess would
/// silently shift a window.
pub fn parse_time(raw: &str) -> Result<u64, TebakoError> {
    if let Ok(n) = raw.parse::<u64>() {
        return Ok(n);
    }
    let bad = || {
        TebakoError::new(
            format!(
                "unreadable time '{raw}' — use unix seconds or RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)"
            ),
            EX_USAGE,
        )
    };
    let b = raw.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return Err(bad());
    }
    let num = |from: usize, to: usize| -> Result<i64, TebakoError> {
        raw.get(from..to)
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(bad)
    };
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi, s) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return Err(bad());
    }
    Ok((days_from_civil(y, mo, d) * 86_400 + h * 3_600 + mi * 60 + s) as u64)
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm —
/// the standard closed form, valid for every proleptic Gregorian date).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// ------------------------------------------------------------- argv → run

/// Does this invocation ask for a machine document? (main.rs moves the
/// banner to stderr so stdout stays the document alone.) The export
/// subcommand is always a machine contract; `--json`/`--json-doc` make a
/// query or verify one too.
pub fn wants_json(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("export")
        || args.iter().any(|a| a == "--json" || a == "--json-doc")
        || (args.first().map(String::as_str) == Some("report")
            && args.iter().any(|a| {
                a == "--format=json"
                    || args
                        .windows(2)
                        .any(|w| w[0].as_str() == "--format" && w[1].as_str() == "json")
            }))
}

/// Does this invocation WRITE? Only `--seal` does (spec 40 §1's
/// read-only law); every other form must leave the store untouched, so
/// main.rs skips the store-stamp and network-config preflight.
pub fn writes(args: &[String]) -> bool {
    args.iter().any(|a| a == "--seal")
}

/// The value of a flag, or the named usage error.
fn value_of(args: &[String], i: &mut usize, name: &str) -> Result<String, TebakoError> {
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| TebakoError::new(format!("{name} needs a value ({USAGE})"), EX_USAGE))
}

/// The audit journal path: the explicit `--journal` override, else the
/// process's store journal (spec 40 §1). A missing resolution is a named
/// IO error, never an empty ledger.
pub(crate) fn resolve_journal(
    override_path: Option<std::path::PathBuf>,
) -> Result<std::path::PathBuf, TebakoError> {
    if let Some(path) = override_path {
        return Ok(path);
    }
    tfs::journal::journal_file().ok_or_else(|| {
        TebakoError::new(
            "no tebako home resolves, so there is no audit journal to read (set TEBAKO_HOME or TEBAKO_JAIL_JOURNAL, or pass --journal <path>)",
            EX_TEBAKO_IO,
        )
    })
}

/// Project the selected journal records into structured event records
/// (spec 40 §5.2).
fn project_records(
    selected: &[&Record],
    ledger: &Ledger,
    policy: &RedactionPolicy,
) -> Vec<EventRecord> {
    selected
        .iter()
        .map(|r| {
            let raw = ledger
                .lines
                .get(r.line.saturating_sub(1))
                .map(Vec::as_slice)
                .unwrap_or(r.raw.as_bytes());
            EventRecord::project(r, raw, policy)
        })
        .collect()
}

/// `tebako audit [filters] [--count] [--json [--follow] | --json-doc] [--strict] [--seal] [--verify]`
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    if let Some(first) = args.first() {
        match first.as_str() {
            "export" => return run_export(&args[1..]),
            "verify" => return run_verify_subcommand(&args[1..]),
            "report" => return crate::audit_report::run(&args[1..]),
            "evidence" => return crate::evidence::run(&args[1..]),
            _ => {}
        }
    }
    let mut query = Query::default();
    let mut count = false;
    let mut json = false;
    let mut json_doc = false;
    let mut follow = false;
    let mut strict = false;
    let mut seal_request = false;
    let mut verify_request = false;
    let mut anchor: Option<std::path::PathBuf> = None;
    let mut journal_override: Option<std::path::PathBuf> = None;
    let mut max_age: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--since" => query.since = Some(parse_time(&value_of(args, &mut i, "--since")?)?),
            "--until" => query.until = Some(parse_time(&value_of(args, &mut i, "--until")?)?),
            "--event" => {
                for name in value_of(args, &mut i, "--event")?.split(',') {
                    let name = name.trim();
                    if name.is_empty() {
                        return Err(TebakoError::new(
                            "--event got an empty event name",
                            EX_USAGE,
                        ));
                    }
                    query.events.insert(name.to_string());
                }
            }
            "--artifact" => query.artifact = Some(value_of(args, &mut i, "--artifact")?),
            "--tail" => {
                let raw = value_of(args, &mut i, "--tail")?;
                query.tail = Some(raw.parse().map_err(|_| {
                    TebakoError::new(format!("--tail needs a number, got '{raw}'"), EX_USAGE)
                })?);
            }
            "--journal" => {
                journal_override = Some(std::path::PathBuf::from(value_of(
                    args,
                    &mut i,
                    "--journal",
                )?))
            }
            "--count" => count = true,
            "--json" => json = true,
            "--json-doc" => json_doc = true,
            "--follow" => follow = true,
            "--strict" => strict = true,
            "--seal" => seal_request = true,
            "--verify" => verify_request = true,
            "--anchor" => {
                anchor = Some(std::path::PathBuf::from(value_of(
                    args, &mut i, "--anchor",
                )?))
            }
            "--max-age" => {
                let raw = value_of(args, &mut i, "--max-age")?;
                max_age = Some(raw.parse().map_err(|_| {
                    TebakoError::new(
                        format!("--max-age needs a whole number of days, got '{raw}'"),
                        EX_USAGE,
                    )
                })?);
            }
            other => {
                return Err(TebakoError::new(
                    format!("unknown audit option '{other}' ({USAGE})"),
                    EX_USAGE,
                ))
            }
        }
        i += 1;
    }

    if json && json_doc {
        return Err(TebakoError::new(
            "--json emits the JSONL record stream and --json-doc emits the audit_schema document — ask for one at a time",
            EX_USAGE,
        ));
    }
    if follow && (!json || json_doc || count || seal_request || verify_request) {
        return Err(TebakoError::new(
            "--follow streams the JSONL record stream: use it with --json on a query (not with --count, --seal, --verify or --json-doc)",
            EX_USAGE,
        ));
    }
    if seal_request && verify_request {
        return Err(TebakoError::new(
            "--seal writes an anchor and --verify checks one — ask for one at a time",
            EX_USAGE,
        ));
    }
    if anchor.is_some() && !seal_request && !verify_request {
        return Err(TebakoError::new(
            "--anchor attaches to --seal (append a checkpoint) or --verify (check against the anchor log) — a plain query takes no anchor",
            EX_USAGE,
        ));
    }

    // The --max-age freshness gate (spec 50 §5): the applied advisory
    // snapshot must exist and be within the window, else the audit fails
    // by name (EX_TEBAKO_ADVISORY, 84) — never a silent pass.
    if let Some(days) = max_age {
        let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
        let home = tebako_shim::tebako_home(&env).map_err(|e| {
            TebakoError::new(
                format!("cannot resolve $TEBAKO_HOME: {}", e.message),
                EX_USAGE,
            )
        })?;
        crate::advisory::enforce_freshness(&home, days)?;
    }

    let journal = resolve_journal(journal_override)?;

    if seal_request {
        return seal(&journal, &query, json, anchor.as_deref());
    }
    if verify_request {
        return verify_report(&journal, json, strict, anchor.as_deref());
    }

    if follow {
        let policy = RedactionPolicy::from_env();
        return follow_jsonl(&journal, &query, &policy, strict);
    }

    let ledger = Ledger::read(&journal)?;
    if strict && !ledger.malformed.is_empty() {
        return Err(malformed_error(&ledger));
    }
    let selected = query.select(&ledger);

    if json {
        let policy = RedactionPolicy::from_env();
        let records = project_records(&selected, &ledger, &policy);
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        for r in &records {
            writeln!(out, "{}", r.to_json_line()).map_err(|e| {
                TebakoError::new(
                    format!("cannot write the JSONL record stream: {e}"),
                    EX_TEBAKO_IO,
                )
            })?;
        }
        out.flush().map_err(|e| {
            TebakoError::new(
                format!("cannot write the JSONL record stream: {e}"),
                EX_TEBAKO_IO,
            )
        })?;
        if !ledger.malformed.is_empty() {
            eprintln!(
                "tebako: {} unparseable journal line(s) skipped (use --strict to fail)",
                ledger.malformed.len()
            );
        }
        return Ok(());
    }

    if json_doc {
        let doc = tebako_json::Value::Object(vec![
            (
                SCHEMA_KEY.to_string(),
                tebako_json::Value::Number(SCHEMA_VERSION.to_string()),
            ),
            (
                "journal".to_string(),
                tebako_json::Value::String(journal.display().to_string()),
            ),
            (
                "matched".to_string(),
                tebako_json::Value::Number(selected.len().to_string()),
            ),
            (
                "total".to_string(),
                tebako_json::Value::Number(ledger.lines.len().to_string()),
            ),
            ("records".to_string(), records_json(&selected)),
            ("malformed".to_string(), malformed_json(&ledger.malformed)),
            ("verify".to_string(), tebako_json::Value::Null),
        ]);
        println!("{}", tebako_json::to_string(&doc));
        return Ok(());
    }

    if count {
        println!("{}", selected.len());
        return Ok(());
    }

    let mut out = String::new();
    for r in &selected {
        out.push_str(&r.raw);
        out.push('\n');
    }
    print!("{out}");
    eprintln!(
        "{} of {} record(s) in {}",
        selected.len(),
        ledger.lines.len(),
        journal.display()
    );
    Ok(())
}

/// The follow poll interval (spec 40 §3.2): a 100 ms sleep between reads
/// — bounded CPU, no busy spin.
const FOLLOW_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// `tebako audit --json --follow`: stream the JSONL record projection as
/// lines are appended to the journal, until interrupted. Existing records
/// are emitted first (filters apply), then complete new lines as they
/// appear. A line is only emitted once its terminating newline is present,
/// so a half-written append never produces a torn record. If the journal
/// shrinks (rotation), the reader restarts from the top.
fn follow_jsonl(
    journal: &Path,
    query: &Query,
    policy: &RedactionPolicy,
    strict: bool,
) -> Result<(), TebakoError> {
    let mut offset: u64 = 0;
    let mut line_no: usize = 0;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    loop {
        let mut file = match std::fs::File::open(journal) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::thread::sleep(FOLLOW_POLL);
                continue;
            }
            Err(e) => {
                return Err(TebakoError::new(
                    format!("cannot read the audit journal {}: {e}", journal.display()),
                    EX_TEBAKO_IO,
                ))
            }
        };
        let len = file.metadata().map(|m| m.len()).map_err(|e| {
            TebakoError::new(
                format!("cannot stat the audit journal {}: {e}", journal.display()),
                EX_TEBAKO_IO,
            )
        })?;
        if len < offset {
            // The file shrank (rotation): restart from the top.
            offset = 0;
            line_no = 0;
        }
        if len > offset {
            file.seek(std::io::SeekFrom::Start(offset)).map_err(|e| {
                TebakoError::new(
                    format!("cannot seek the audit journal {}: {e}", journal.display()),
                    EX_TEBAKO_IO,
                )
            })?;
            let mut chunk = Vec::new();
            file.read_to_end(&mut chunk).map_err(|e| {
                TebakoError::new(
                    format!("cannot read the audit journal {}: {e}", journal.display()),
                    EX_TEBAKO_IO,
                )
            })?;
            if let Some(end) = chunk.iter().rposition(|b| *b == b'\n') {
                let complete = &chunk[..=end];
                let mut start = 0usize;
                for (pos, byte) in complete.iter().enumerate() {
                    if *byte != b'\n' {
                        continue;
                    }
                    let raw = &complete[start..pos];
                    line_no += 1;
                    start = pos + 1;
                    let text = String::from_utf8_lossy(raw);
                    match parse_record(line_no, &text) {
                        Ok(rec) => {
                            if query.matches(&rec) {
                                let event = EventRecord::project(&rec, raw, policy);
                                writeln!(out, "{}", event.to_json_line()).map_err(|e| {
                                    TebakoError::new(
                                        format!("cannot write the JSONL record stream: {e}"),
                                        EX_TEBAKO_IO,
                                    )
                                })?;
                                out.flush().map_err(|e| {
                                    TebakoError::new(
                                        format!("cannot write the JSONL record stream: {e}"),
                                        EX_TEBAKO_IO,
                                    )
                                })?;
                            }
                        }
                        Err(bad) => {
                            if strict {
                                return Err(malformed_error(&Ledger {
                                    lines: Vec::new(),
                                    records: Vec::new(),
                                    malformed: vec![bad],
                                }));
                            }
                            eprintln!(
                                "tebako: unparseable journal line {} skipped (use --strict to fail)",
                                bad.line
                            );
                        }
                    }
                }
                offset += complete.len() as u64;
            }
        }
        drop(file);
        std::thread::sleep(FOLLOW_POLL);
    }
}

/// The export format (spec 40 §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Jsonl,
    OtlpJson,
    Cef,
}

impl ExportFormat {
    fn parse(raw: &str) -> Result<ExportFormat, TebakoError> {
        match raw {
            "jsonl" => Ok(ExportFormat::Jsonl),
            "otlp-json" => Ok(ExportFormat::OtlpJson),
            "cef" => Ok(ExportFormat::Cef),
            other => Err(TebakoError::new(
                format!("unknown export format '{other}' — use jsonl, otlp-json or cef"),
                EX_USAGE,
            )),
        }
    }
}

/// `tebako audit export [filters] [--format jsonl|otlp-json] [--out <file>]
/// [--send] [--otel-endpoint <url>]` (spec 40 §5.3).
fn run_export(args: &[String]) -> Result<(), TebakoError> {
    let mut query = Query::default();
    let mut format: Option<ExportFormat> = None;
    let mut out_path: Option<std::path::PathBuf> = None;
    let mut send = false;
    let mut otel_endpoint: Option<String> = None;
    let mut journal_override: Option<std::path::PathBuf> = None;
    let mut strict = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--since" => query.since = Some(parse_time(&value_of(args, &mut i, "--since")?)?),
            "--until" => query.until = Some(parse_time(&value_of(args, &mut i, "--until")?)?),
            "--event" => {
                for name in value_of(args, &mut i, "--event")?.split(',') {
                    let name = name.trim();
                    if name.is_empty() {
                        return Err(TebakoError::new(
                            "--event got an empty event name",
                            EX_USAGE,
                        ));
                    }
                    query.events.insert(name.to_string());
                }
            }
            "--artifact" => query.artifact = Some(value_of(args, &mut i, "--artifact")?),
            "--tail" => {
                let raw = value_of(args, &mut i, "--tail")?;
                query.tail = Some(raw.parse().map_err(|_| {
                    TebakoError::new(format!("--tail needs a number, got '{raw}'"), EX_USAGE)
                })?);
            }
            "--journal" => {
                journal_override = Some(std::path::PathBuf::from(value_of(
                    args,
                    &mut i,
                    "--journal",
                )?))
            }
            "--format" => format = Some(ExportFormat::parse(&value_of(args, &mut i, "--format")?)?),
            "--out" => out_path = Some(std::path::PathBuf::from(value_of(args, &mut i, "--out")?)),
            "--send" => send = true,
            "--otel-endpoint" => otel_endpoint = Some(value_of(args, &mut i, "--otel-endpoint")?),
            "--strict" => strict = true,
            other => {
                return Err(TebakoError::new(
                    format!("unknown audit export option '{other}' ({USAGE})"),
                    EX_USAGE,
                ))
            }
        }
        i += 1;
    }

    let sending = send || otel_endpoint.is_some();
    let endpoint = match otel_endpoint {
        Some(url) => Some(url),
        None => std::env::var(audit_event::OTEL_ENDPOINT_ENV)
            .ok()
            .filter(|s| !s.is_empty()),
    };
    let format = match format {
        Some(f) => {
            if sending && f != ExportFormat::OtlpJson {
                return Err(TebakoError::new(
                    "--send and --otel-endpoint send the OTLP/HTTP JSON traces payload — use --format otlp-json (nothing was sent)",
                    EX_USAGE,
                ));
            }
            f
        }
        None => {
            if sending {
                ExportFormat::OtlpJson
            } else {
                ExportFormat::Jsonl
            }
        }
    };
    if sending && endpoint.is_none() {
        return Err(TebakoError::new(
            "--send needs an OTLP/HTTP traces endpoint — set TEBAKO_OTEL_ENDPOINT or pass --otel-endpoint <url> (nothing was sent; local export is the default)",
            EX_USAGE,
        ));
    }

    let journal = resolve_journal(journal_override)?;
    let ledger = Ledger::read(&journal)?;
    if strict && !ledger.malformed.is_empty() {
        return Err(malformed_error(&ledger));
    }
    let selected = query.select(&ledger);
    let policy = RedactionPolicy::from_env();
    let records = project_records(&selected, &ledger, &policy);
    let payload = match format {
        ExportFormat::Jsonl => {
            let mut text = String::new();
            for r in &records {
                text.push_str(&r.to_json_line());
                text.push('\n');
            }
            text
        }
        ExportFormat::OtlpJson => format!("{}\n", audit_event::otlp_json(&records)),
        ExportFormat::Cef => {
            let mut text = String::new();
            for r in &records {
                text.push_str(&audit_event::cef_line(r));
                text.push('\n');
            }
            text
        }
    };

    match &out_path {
        Some(path) => std::fs::write(path, payload.as_bytes()).map_err(|e| {
            TebakoError::new(
                format!("cannot write the audit export {}: {e}", path.display()),
                EX_TEBAKO_IO,
            )
        })?,
        None => {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(payload.as_bytes()).map_err(|e| {
                TebakoError::new(format!("cannot write the audit export: {e}"), EX_TEBAKO_IO)
            })?;
            stdout.flush().map_err(|e| {
                TebakoError::new(format!("cannot write the audit export: {e}"), EX_TEBAKO_IO)
            })?;
        }
    }
    if !ledger.malformed.is_empty() {
        eprintln!(
            "tebako: {} unparseable journal line(s) skipped (use --strict to fail)",
            ledger.malformed.len()
        );
    }

    if sending {
        let endpoint = endpoint.expect("endpoint presence checked above");
        send_otlp(&endpoint, payload.as_bytes())?;
        eprintln!(
            "tebako: sent {} OTLP span(s) to {}",
            records.len(),
            endpoint
        );
    } else if let Some(path) = &out_path {
        eprintln!(
            "tebako: exported {} record(s) to {}",
            records.len(),
            path.display()
        );
    }
    Ok(())
}

/// POST an OTLP/HTTP JSON payload to `endpoint` in-process (spec 40
/// §5.3; `tebako-http`, never a shell). A transport failure or non-2xx
/// answer is a named IO error; the local journal/export is untouched.
pub fn send_otlp(endpoint: &str, body: &[u8]) -> Result<(), TebakoError> {
    let response = tebako_http::post_raw(endpoint, body, Some("application/json"), None).map_err(
        |e| {
            TebakoError::new(
                format!(
                    "OTLP export to {endpoint} failed: {e} — the local records are unchanged (export without --send writes them locally)"
                ),
                EX_TEBAKO_IO,
            )
        },
    )?;
    if !(200..300).contains(&response.status) {
        return Err(TebakoError::new(
            format!(
                "OTLP export to {endpoint} failed: HTTP {} — the local records are unchanged (export without --send writes them locally)",
                response.status
            ),
            EX_TEBAKO_IO,
        ));
    }
    Ok(())
}

/// `tebako audit verify [--journal <path>] [--json] [--strict] [--anchor <log>]`
/// — the subcommand spelling of `--verify` (spec 40 §4.3–4.5).
fn run_verify_subcommand(args: &[String]) -> Result<(), TebakoError> {
    let mut json = false;
    let mut strict = false;
    let mut anchor: Option<std::path::PathBuf> = None;
    let mut journal_override: Option<std::path::PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--strict" => strict = true,
            "--anchor" => {
                anchor = Some(std::path::PathBuf::from(value_of(
                    args, &mut i, "--anchor",
                )?))
            }
            "--journal" => {
                journal_override = Some(std::path::PathBuf::from(value_of(
                    args,
                    &mut i,
                    "--journal",
                )?))
            }
            other => {
                return Err(TebakoError::new(
                    format!("unknown audit verify option '{other}' ({USAGE})"),
                    EX_USAGE,
                ))
            }
        }
        i += 1;
    }
    let journal = resolve_journal(journal_override)?;
    verify_report(&journal, json, strict, anchor.as_deref())
}

fn malformed_error(ledger: &Ledger) -> TebakoError {
    let first = &ledger.malformed[0];
    TebakoError::new(
        format!(
            "the audit journal holds {} unparseable line(s); the first is line {}: {}",
            ledger.malformed.len(),
            first.line,
            first.raw
        ),
        EX_TEBAKO_LEDGER,
    )
}

fn records_json(records: &[&Record]) -> tebako_json::Value {
    tebako_json::Value::Array(
        records
            .iter()
            .map(|r| {
                let fields = r
                    .fields
                    .iter()
                    .map(|(k, v)| (k.clone(), tebako_json::Value::String(v.clone())))
                    .collect();
                tebako_json::Value::Object(vec![
                    (
                        "line".to_string(),
                        tebako_json::Value::Number(r.line.to_string()),
                    ),
                    (
                        "ts".to_string(),
                        tebako_json::Value::Number(r.ts.to_string()),
                    ),
                    (
                        "event".to_string(),
                        tebako_json::Value::String(r.event.clone()),
                    ),
                    ("fields".to_string(), tebako_json::Value::Object(fields)),
                    ("raw".to_string(), tebako_json::Value::String(r.raw.clone())),
                ])
            })
            .collect(),
    )
}

fn malformed_json(malformed: &[Malformed]) -> tebako_json::Value {
    tebako_json::Value::Array(
        malformed
            .iter()
            .map(|m| {
                tebako_json::Value::Object(vec![
                    (
                        "line".to_string(),
                        tebako_json::Value::Number(m.line.to_string()),
                    ),
                    ("raw".to_string(), tebako_json::Value::String(m.raw.clone())),
                ])
            })
            .collect(),
    )
}

/// What [`seal_journal_at`] produced: the appended seal record, the seal
/// file's path, and the loud warning an unsigned (or unverifiable-on-
/// this-machine) seal carries. The warning is TEXT the caller renders —
/// the audit verb prints it to stderr, publish records it as a note.
pub struct SealOutcome {
    pub seal: Seal,
    pub seal_path: std::path::PathBuf,
    pub warning: Option<String>,
}

/// `tebako audit --seal`'s form: the journal and the key home both
/// resolve from the environment (spec 40 §4.2's press-local key rule).
pub fn seal_journal(journal: &Path) -> Result<SealOutcome, TebakoError> {
    seal_journal_at(journal, None)
}

/// The seal's writer half, shared by `tebako audit --seal` and the
/// publish flow (tebako#1165: a release seals the journal it just
/// appended to — the publish journal is signed by construction, not by
/// the operator remembering to anchor it). Reads the journal, chains
/// it, signs with the press-local key unless the run opted out
/// (`TEBAKO_SIGN=0` — spec 40 §4.2), registers the signer into the
/// store's trusted keyring so the machine verifies what it wrote, and
/// appends one seal record to `<journal>.seal`. `home` names the store
/// whose key signs (the publish flow's invocation home); `None`
/// resolves it from the environment.
pub fn seal_journal_at(journal: &Path, home: Option<&Path>) -> Result<SealOutcome, TebakoError> {
    seal_journal_at_with_anchor(journal, home, None).map(|(outcome, _)| outcome)
}

/// The seal writer with the opt-in transparency anchor (spec 40 §4.4):
/// when `anchor_log` is given, one checkpoint head covering the same
/// state (same `ts`, `head`, `lines`) is appended to that log after the
/// seal record is written. Returns the seal outcome and the appended
/// anchor head, if any.
pub fn seal_journal_at_with_anchor(
    journal: &Path,
    home: Option<&Path>,
    anchor_log: Option<&Path>,
) -> Result<(SealOutcome, Option<AnchorHead>), TebakoError> {
    let ledger = Ledger::read(journal)?;
    let mut seal = Seal {
        ts: unix_now(),
        head: chain_head(ledger.lines.iter()),
        lines: ledger.lines.len(),
        key: "-".to_string(),
        sig: "-".to_string(),
        line: 0,
    };
    let mut warning = None;
    let mut signing_key = None;
    match seal_signing_key(home)? {
        Some((home, key)) => {
            // The machine's own seal must VERIFY on the machine that wrote
            // it: register the press-local key into this store's trusted
            // keyring first (the same first-use pin press applies). A
            // keyring that refuses is a loud unsigned-quality warning, not
            // a failed seal — the signature is still produced and a
            // verifier reads exactly what happened.
            match tebako_signer::register_trusted(&home, &key.public_key) {
                Ok(_) => {}
                Err(e) => {
                    warning = Some(format!(
                        "tebako: WARNING: the seal was signed with key {} but that key could not be registered in this store's trusted keyring ({e}) — 'tebako audit --verify' will report the signer as unknown",
                        key.keyid_hex()
                    ));
                }
            }
            let sig = tebako_signer::sign_detached(
                seal.payload().as_bytes(),
                &key.secret_key,
                &key.fingerprint,
            )
            .map_err(|e| {
                TebakoError::new(
                    format!(
                        "cannot sign the ledger seal with key {}: {e} (press 'tebako keys' to inspect the key store)",
                        key.keyid_hex()
                    ),
                    EX_TEBAKO_IO,
                )
            })?;
            seal.key = key.keyid_hex();
            seal.sig = hex(&sig);
            signing_key = Some(key);
        }
        None => warning = Some(unsigned_warning()),
    }

    let seal_path = tfs::journal::seal_file_of(journal);
    if let Some(dir) = seal_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| {
            TebakoError::new(
                format!("cannot create {}: {e}", dir.display()),
                EX_TEBAKO_IO,
            )
        })?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&seal_path)
        .map_err(|e| {
            TebakoError::new(
                format!("cannot open the seal {}: {e}", seal_path.display()),
                EX_TEBAKO_IO,
            )
        })?;
    writeln!(file, "{}", seal.render()).map_err(|e| {
        TebakoError::new(
            format!("cannot write the seal {}: {e}", seal_path.display()),
            EX_TEBAKO_IO,
        )
    })?;

    let anchor_head = match anchor_log {
        Some(path) => {
            let root = hex(&crate::registry_log::tree_root(&ledger.lines));
            let head = journal_anchor::append_checkpoint(
                path,
                seal.ts,
                seal.lines,
                &seal.head,
                &root,
                signing_key.as_ref(),
            )?;
            if !head.signed() {
                let note = "tebako: WARNING: the checkpoint was anchored WITHOUT a signature — the journal edits are bound to the anchor, but the anchor log itself can be rewritten (configure a key with 'tebako keys')".to_string();
                warning = Some(match warning {
                    Some(existing) => format!("{existing}\n{note}"),
                    None => note,
                });
            }
            Some(head)
        }
        None => None,
    };
    Ok((
        SealOutcome {
            seal,
            seal_path,
            warning,
        },
        anchor_head,
    ))
}

/// `--seal`: anchor the current file state.
fn seal(
    journal: &Path,
    query: &Query,
    json: bool,
    anchor_log: Option<&Path>,
) -> Result<(), TebakoError> {
    if query.any() {
        return Err(TebakoError::new(
            "--seal anchors the WHOLE ledger, so it takes no filters",
            EX_USAGE,
        ));
    }
    let (outcome, anchor_head) = seal_journal_at_with_anchor(journal, None, anchor_log)?;
    let seal = outcome.seal;
    let seal_path = outcome.seal_path;
    if let Some(warning) = outcome.warning {
        eprintln!("{warning}");
    }

    let anchor_json = match (&anchor_head, anchor_log) {
        (Some(head), Some(path)) => tebako_json::Value::Object(vec![
            (
                "anchor_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            (
                "log".to_string(),
                tebako_json::Value::String(path.display().to_string()),
            ),
            (
                "seq".to_string(),
                tebako_json::Value::Number(head.seq.to_string()),
            ),
            (
                "ts".to_string(),
                tebako_json::Value::Number(head.ts.to_string()),
            ),
            (
                "root".to_string(),
                tebako_json::Value::String(head.root.clone()),
            ),
            (
                "lines".to_string(),
                tebako_json::Value::Number(head.lines.to_string()),
            ),
            (
                "head".to_string(),
                tebako_json::Value::String(head.head.clone()),
            ),
            (
                "prev".to_string(),
                tebako_json::Value::String(head.prev.clone()),
            ),
            (
                "signer".to_string(),
                if head.signed() {
                    tebako_json::Value::String(head.key.clone())
                } else {
                    tebako_json::Value::Null
                },
            ),
        ]),
        _ => tebako_json::Value::Null,
    };

    if json {
        let doc = tebako_json::Value::Object(vec![
            (
                SCHEMA_KEY.to_string(),
                tebako_json::Value::Number(SCHEMA_VERSION.to_string()),
            ),
            (
                "journal".to_string(),
                tebako_json::Value::String(journal.display().to_string()),
            ),
            (
                "seal".to_string(),
                tebako_json::Value::Object(vec![
                    (
                        "path".to_string(),
                        tebako_json::Value::String(seal_path.display().to_string()),
                    ),
                    (
                        "ts".to_string(),
                        tebako_json::Value::Number(seal.ts.to_string()),
                    ),
                    (
                        "head".to_string(),
                        tebako_json::Value::String(seal.head.clone()),
                    ),
                    (
                        "lines".to_string(),
                        tebako_json::Value::Number(seal.lines.to_string()),
                    ),
                    (
                        "signer".to_string(),
                        if seal.signed() {
                            tebako_json::Value::String(seal.key.clone())
                        } else {
                            tebako_json::Value::Null
                        },
                    ),
                ]),
            ),
            ("anchor".to_string(), anchor_json),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "sealed {} record(s) of {} at {} — head {}{}",
            seal.lines,
            journal.display(),
            seal.ts,
            seal.head,
            if seal.signed() {
                format!(" (signer {})", seal.key)
            } else {
                String::new()
            }
        );
        if let (Some(head), Some(path)) = (&anchor_head, anchor_log) {
            println!(
                "anchored checkpoint seq {} in {} — root {} prev {}{}",
                head.seq,
                path.display(),
                head.root,
                head.prev,
                if head.signed() {
                    format!(" (signer {})", head.key)
                } else {
                    String::new()
                }
            );
        }
    }
    Ok(())
}

/// The seal's signer, plus the store whose keyring its key belongs to: the
/// press-local key unless the run opted out with `TEBAKO_SIGN=0` (spec 40
/// §4.2). `home` names the store explicitly (the publish flow); `None`
/// resolves it from the environment. A key that cannot be produced is a
/// loud unsigned seal, never a failed seal: an unanchorable ledger is
/// worse than an unsigned anchor.
pub(crate) fn seal_signing_key(
    home: Option<&Path>,
) -> Result<Option<(std::path::PathBuf, tebako_signer::PressKey)>, TebakoError> {
    if let Some(raw) = tpkg::settings::SIGN.env_value() {
        match raw.as_str() {
            "0" | "false" | "no" | "off" => return Ok(None),
            "1" | "true" | "yes" | "on" => {}
            _ => {
                let msg = format!(
                    "TEBAKO_SIGN='{raw}' is not a boolean — set 1/0, true/false, yes/no or on/off"
                );
                return Err(TebakoError::new(msg, EX_USAGE));
            }
        }
    }
    let home = match home {
        Some(h) => h.to_path_buf(),
        None => match tfs::journal::tebako_home_dir() {
            Some(h) => h,
            None => return Ok(None),
        },
    };
    match tebako_signer::press_local_key(&home) {
        Ok(key) => Ok(Some((home, key))),
        Err(_) => Ok(None),
    }
}

fn unsigned_warning() -> String {
    "tebako: WARNING: ledger sealed WITHOUT a signature — this detects edits, not forgery (configure a key with 'tebako keys')".to_string()
}

/// `--verify`: recompute the chain and report against the last seal
/// (or, with `--anchor <log>`, against the anchor log's checkpoints).
fn verify_report(
    journal: &Path,
    json: bool,
    strict: bool,
    anchor_log: Option<&Path>,
) -> Result<(), TebakoError> {
    let ledger = Ledger::read(journal)?;
    let keyring = match tfs::journal::tebako_home_dir() {
        Some(home) => tebako_signer::verification_keyring(&home).unwrap_or_default(),
        None => Vec::new(),
    };

    let (v, anchor_check) = match anchor_log {
        Some(path) => {
            let heads = journal_anchor::read_anchor_log(path)?;
            if heads.is_empty() {
                return Err(TebakoError::new(
                    format!(
                        "{}: {}: the anchor log {} holds no checkpoints — nothing to verify (run 'tebako audit --seal --anchor {}' on the host that sealed it)",
                        journal.display(),
                        journal_anchor::FINDING_ANCHOR_EMPTY,
                        path.display(),
                        path.display()
                    ),
                    EX_TEBAKO_LEDGER,
                ));
            }
            let (v, check) = verify_with_anchor(&ledger, &heads, &keyring)
                .expect("the anchor log holds at least one checkpoint");
            (v, Some(check))
        }
        None => {
            let seal_path = tfs::journal::seal_file_of(journal);
            let seals = match std::fs::read_to_string(&seal_path) {
                Ok(text) => parse_seals(&text)
                    .map_err(|(_, msg)| TebakoError::new(msg, EX_TEBAKO_LEDGER))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => {
                    return Err(TebakoError::new(
                        format!("cannot read the seal {}: {e}", seal_path.display()),
                        EX_TEBAKO_IO,
                    ))
                }
            };
            (verify(&ledger, &seals, &keyring), None)
        }
    };

    if v.outcome == Outcome::Unsealed {
        return Err(TebakoError::new(
            format!("{}: {}", journal.display(), v.detail),
            EX_TEBAKO_IO,
        ));
    }
    if strict && !ledger.malformed.is_empty() {
        return Err(malformed_error(&ledger));
    }

    if json {
        let divergence = match v.divergence {
            Some((from, to)) => tebako_json::Value::Object(vec![
                (
                    "from_line".to_string(),
                    tebako_json::Value::Number(from.to_string()),
                ),
                (
                    "to_line".to_string(),
                    tebako_json::Value::Number(to.to_string()),
                ),
            ]),
            None => tebako_json::Value::Null,
        };
        let finding = match v.finding {
            Some(f) => tebako_json::Value::String(f.to_string()),
            None => tebako_json::Value::Null,
        };
        let anchor = match (&anchor_check, anchor_log) {
            (Some(c), Some(path)) => {
                let problems: Vec<tebako_json::Value> = c
                    .problems
                    .iter()
                    .map(|p| {
                        tebako_json::Value::Object(vec![
                            (
                                "finding".to_string(),
                                tebako_json::Value::String(p.finding.to_string()),
                            ),
                            (
                                "detail".to_string(),
                                tebako_json::Value::String(p.detail.clone()),
                            ),
                        ])
                    })
                    .collect();
                tebako_json::Value::Object(vec![
                    (
                        "anchor_schema".to_string(),
                        tebako_json::Value::Number("1".to_string()),
                    ),
                    (
                        "log".to_string(),
                        tebako_json::Value::String(path.display().to_string()),
                    ),
                    (
                        "checkpoints".to_string(),
                        tebako_json::Value::Number(c.heads.to_string()),
                    ),
                    (
                        "seq".to_string(),
                        tebako_json::Value::Number(c.newest.seq.to_string()),
                    ),
                    (
                        "ts".to_string(),
                        tebako_json::Value::Number(c.newest.ts.to_string()),
                    ),
                    (
                        "root".to_string(),
                        tebako_json::Value::String(c.newest.root.clone()),
                    ),
                    (
                        "lines".to_string(),
                        tebako_json::Value::Number(c.newest.lines.to_string()),
                    ),
                    (
                        "head".to_string(),
                        tebako_json::Value::String(c.newest.head.clone()),
                    ),
                    (
                        "prev".to_string(),
                        tebako_json::Value::String(c.newest.prev.clone()),
                    ),
                    ("sound".to_string(), tebako_json::Value::Bool(c.sound)),
                    (
                        "signature".to_string(),
                        tebako_json::Value::String(c.signature.to_string()),
                    ),
                    (
                        "finding".to_string(),
                        match c.finding {
                            Some(f) => tebako_json::Value::String(f.to_string()),
                            None => tebako_json::Value::Null,
                        },
                    ),
                    (
                        "detail".to_string(),
                        tebako_json::Value::String(c.detail.clone()),
                    ),
                    ("problems".to_string(), tebako_json::Value::Array(problems)),
                ])
            }
            _ => tebako_json::Value::Null,
        };
        let doc = tebako_json::Value::Object(vec![
            (
                SCHEMA_KEY.to_string(),
                tebako_json::Value::Number(SCHEMA_VERSION.to_string()),
            ),
            (
                "journal".to_string(),
                tebako_json::Value::String(journal.display().to_string()),
            ),
            (
                "total".to_string(),
                tebako_json::Value::Number(ledger.lines.len().to_string()),
            ),
            (
                "verify".to_string(),
                tebako_json::Value::Object(vec![
                    (
                        "outcome".to_string(),
                        tebako_json::Value::String(v.outcome.as_str().to_string()),
                    ),
                    (
                        "seal_ts".to_string(),
                        tebako_json::Value::Number(v.seal_ts.to_string()),
                    ),
                    (
                        "sealed_lines".to_string(),
                        tebako_json::Value::Number(v.sealed_lines.to_string()),
                    ),
                    (
                        "head".to_string(),
                        tebako_json::Value::String(v.head.clone()),
                    ),
                    (
                        "tail".to_string(),
                        tebako_json::Value::Number(v.tail.to_string()),
                    ),
                    ("divergence".to_string(), divergence),
                    ("finding".to_string(), finding),
                    (
                        "signer".to_string(),
                        match &v.signer {
                            Some(k) => tebako_json::Value::String(k.clone()),
                            None => tebako_json::Value::Null,
                        },
                    ),
                    (
                        "signature".to_string(),
                        tebako_json::Value::String(v.signature.to_string()),
                    ),
                    (
                        "detail".to_string(),
                        tebako_json::Value::String(v.detail.clone()),
                    ),
                    ("anchor".to_string(), anchor),
                ]),
            ),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        if v.outcome == Outcome::Sealed {
            println!(
                "OK: {}: sealed over {} record(s), {} unsealed (signature {})",
                journal.display(),
                v.sealed_lines,
                v.tail,
                v.signature
            );
        } else {
            println!("{}: {}", journal.display(), v.outcome.as_str());
        }
        println!("  {}", v.detail);
        println!(
            "  seal {} covers {} record(s); the journal holds {} now; {} unsealed",
            v.seal_ts,
            v.sealed_lines,
            ledger.lines.len(),
            v.tail
        );
        if let Some(f) = v.finding {
            println!("  finding: {f}");
        }
        println!("  signature: {}", v.signature);
        if let (Some(c), Some(path)) = (&anchor_check, anchor_log) {
            println!(
                "  anchor {}: {} checkpoint(s), newest seq {} — finding: {}",
                path.display(),
                c.heads,
                c.newest.seq,
                c.finding.unwrap_or("none")
            );
        }
    }

    let mut code = 0;
    if v.outcome == Outcome::Tampered || v.signature == "invalid" {
        let forged_anchor_head = anchor_check.is_some()
            && (v.signature == "invalid"
                || v.finding == Some(journal_anchor::FINDING_ANCHOR_SIGNATURE_INVALID));
        code = if forged_anchor_head {
            EX_TEBAKO_SIGNATURE
        } else {
            EX_TEBAKO_LEDGER
        };
    }
    if code != 0 {
        let finding = v.finding.unwrap_or("tampered");
        return Err(TebakoError::new(
            format!("{}: {}: {}", journal.display(), finding, v.detail),
            code,
        ));
    }
    Ok(())
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: [&str; 4] = [
        "1761000000 event=fetch origin=https://example.test/a.tfs sha256=abc",
        "1761000001 event=runtime-fetch-verified sha256=abc verdict=ok",
        "1761000002 event=jail-deny path=/etc/shadow op=read source=policy.yaml",
        "1761000003 event=payload-installed name=metanorma version=1.17.0",
    ];

    fn ledger_of(lines: &[&str]) -> Ledger {
        Ledger::parse(format!("{}\n", lines.join("\n")).as_bytes())
    }

    fn seal_over(ledger: &Ledger, ts: u64) -> Seal {
        Seal {
            ts,
            head: chain_head(ledger.lines.iter()),
            lines: ledger.lines.len(),
            key: "-".to_string(),
            sig: "-".to_string(),
            line: 1,
        }
    }

    #[test]
    fn a_record_splits_at_the_first_equals_and_keeps_values_intact() {
        let r = parse_record(1, "1761000000 event=fetch origin=https://x.test/a?b=c&d=e")
            .expect("parses");
        assert_eq!(r.ts, 1_761_000_000);
        assert_eq!(r.event, "fetch");
        assert_eq!(
            r.fields.get("origin").map(String::as_str),
            Some("https://x.test/a?b=c&d=e")
        );
    }

    #[test]
    fn a_token_without_equals_continues_the_previous_value() {
        // A path with a space must not turn a legitimate record into damage.
        let r = parse_record(1, "1761000000 event=jail-deny path=/a b/c op=read").expect("parses");
        assert_eq!(r.fields.get("path").map(String::as_str), Some("/a b/c"));
        assert_eq!(r.fields.get("op").map(String::as_str), Some("read"));
    }

    #[test]
    fn damage_is_reported_with_its_line_and_never_dropped() {
        let ledger =
            Ledger::parse(b"1761000000 event=fetch\ngarbage here\n\n1761000001 event=exec\n");
        assert_eq!(ledger.records.len(), 2);
        assert_eq!(ledger.malformed.len(), 2);
        assert_eq!(ledger.malformed[0].line, 2);
        assert_eq!(ledger.malformed[1].line, 3);
        assert_eq!(ledger.lines.len(), 4);
    }

    #[test]
    fn a_final_record_without_its_newline_is_still_a_record() {
        let ledger = Ledger::parse(b"1761000000 event=fetch");
        assert_eq!(ledger.records.len(), 1);
        assert_eq!(ledger.malformed.len(), 0);
    }

    #[test]
    fn the_chain_changes_when_any_byte_changes_and_preserves_order() {
        let a = ledger_of(&LINES);
        let base = chain_head(a.lines.iter());

        let mut edited = a.lines.clone();
        edited[1] = String::from_utf8(edited[1].clone())
            .unwrap()
            .replace("verdict=ok", "verdict=no")
            .into_bytes();
        assert_ne!(chain_head(edited.iter()), base);

        let mut reordered = a.lines.clone();
        reordered.swap(0, 1);
        assert_ne!(chain_head(reordered.iter()), base);

        let mut removed = a.lines.clone();
        removed.remove(2);
        assert_ne!(chain_head(removed.iter()), base);

        let appended =
            Ledger::parse(format!("{}\n1761000004 event=exec\n", LINES.join("\n")).as_bytes());
        assert_ne!(chain_head(appended.lines.iter()), base);
    }

    #[test]
    fn non_utf8_bytes_chain_distinctly_so_a_byte_swap_cannot_hide() {
        // Both lines render to the SAME replacement character; only the
        // bytes differ. Hashing a lossy rendering would make them equal —
        // and let an edit inside a non-UTF-8 path go unreported.
        let a = Ledger::parse(b"1761000000 event=jail-deny path=/\xff\n");
        let b = Ledger::parse(b"1761000000 event=jail-deny path=/\xfe\n");
        assert_eq!(
            String::from_utf8_lossy(&a.lines[0]),
            String::from_utf8_lossy(&b.lines[0]),
            "the two lines must be indistinguishable as TEXT"
        );
        assert_ne!(
            chain_head(a.lines.iter()),
            chain_head(b.lines.iter()),
            "the chain must still tell the BYTES apart"
        );
    }

    #[test]
    fn a_terminator_only_change_is_not_a_tamper_finding() {
        // The chain normalizes the record terminator: an editor that adds
        // a final newline did not alter the ledger.
        let with = Ledger::parse(format!("{}\n", LINES.join("\n")).as_bytes());
        let without = Ledger::parse(LINES.join("\n").as_bytes());
        assert_eq!(
            chain_head(with.lines.iter()),
            chain_head(without.lines.iter())
        );
    }

    #[test]
    fn a_sealed_ledger_verifies_and_reports_its_unsealed_tail() {
        let mut ledger = ledger_of(&LINES);
        let seal = seal_over(&ledger, 1_761_000_100);
        ledger
            .lines
            .push(b"1761000004 event=exec argv=metanorma".to_vec());
        let v = verify(&ledger, &[seal], b"");
        assert_eq!(v.outcome, Outcome::Sealed);
        assert_eq!(v.sealed_lines, 4);
        assert_eq!(v.tail, 1);
        assert!(v.divergence.is_none());
        assert_eq!(v.signature, "unsigned");
    }

    #[test]
    fn an_altered_record_names_the_interval_that_changed() {
        let ledger = ledger_of(&LINES);
        let seal = seal_over(&ledger, 1_761_000_100);
        let mut tampered = ledger_of(&LINES);
        tampered.lines[2] =
            b"1761000002 event=jail-allow path=/etc/shadow op=read source=policy.yaml".to_vec();
        tampered.records = Ledger::parse(&tampered.lines.concat()).records;
        let v = verify(&tampered, &[seal], b"");
        assert_eq!(v.outcome, Outcome::Tampered);
        // No earlier seal survives, so the whole covered range is named.
        assert_eq!(v.divergence, Some((1, 4)));
        assert!(v.detail.contains("altered"), "{}", v.detail);
    }

    #[test]
    fn an_earlier_seal_still_matching_narrows_the_interval() {
        let ledger = ledger_of(&LINES);
        let early = Seal {
            ts: 1_761_000_050,
            head: chain_head(ledger.lines.iter().take(2)),
            lines: 2,
            key: "-".to_string(),
            sig: "-".to_string(),
            line: 1,
        };
        let late = seal_over(&ledger, 1_761_000_100);
        let mut tampered = ledger_of(&LINES);
        tampered.lines[3] =
            b"1761000003 event=payload-installed name=metanorma version=9.9.9".to_vec();
        let v = verify(&tampered, &[early, late], b"");
        assert_eq!(v.outcome, Outcome::Tampered);
        // Records 1–2 still match the early seal, so the damage starts at 3.
        assert_eq!(v.divergence, Some((3, 4)));
    }

    #[test]
    fn removed_records_are_gone_not_merely_altered() {
        let ledger = ledger_of(&LINES);
        let seal = seal_over(&ledger, 1_761_000_100);
        let shrunk = Ledger::parse(format!("{}\n", LINES[..2].join("\n")).as_bytes());
        let v = verify(&shrunk, &[seal], b"");
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.divergence, Some((3, 4)));
        assert!(v.detail.contains("GONE"), "{}", v.detail);
    }

    #[test]
    fn no_seal_is_unsealed_and_names_the_remedy() {
        let ledger = ledger_of(&LINES);
        let v = verify(&ledger, &[], b"");
        assert_eq!(v.outcome, Outcome::Unsealed);
        assert!(v.detail.contains("--seal"), "{}", v.detail);
    }

    #[test]
    fn a_seal_round_trips_through_its_rendered_line() {
        let seal = Seal {
            ts: 1_761_000_100,
            head: "a".repeat(64),
            lines: 7,
            key: "0123456789abcdef".to_string(),
            sig: "deadbeef".to_string(),
            line: 1,
        };
        let text = format!("{}\n", seal.render());
        let parsed = parse_seals(&text).expect("parses");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].head, seal.head);
        assert_eq!(parsed[0].lines, 7);
        assert_eq!(parsed[0].key, "0123456789abcdef");
        assert!(parsed[0].signed());
        assert_eq!(parsed[0].payload(), seal.payload());
    }

    #[test]
    fn a_damaged_seal_file_is_a_finding_not_a_skip() {
        let err = parse_seals("1761000000 head=nothex lines=1 key=- sig=-\n").unwrap_err();
        assert!(err.1.contains("malformed head"), "{}", err.1);
        let err = parse_seals("nonsense\n").unwrap_err();
        assert!(err.1.contains("timestamp"), "{}", err.1);
    }

    #[test]
    fn filters_compose_with_and_and_events_with_or() {
        let ledger = ledger_of(&LINES);
        let mut q = Query {
            since: Some(1_761_000_001),
            until: Some(1_761_000_003),
            ..Query::default()
        };
        q.events.insert("jail-deny".to_string());
        q.events.insert("payload-installed".to_string());
        let picked = q.select(&ledger);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].event, "jail-deny");
        assert_eq!(picked[1].event, "payload-installed");
    }

    #[test]
    fn the_artifact_filter_reads_the_body_not_the_timestamp() {
        let ledger = ledger_of(&LINES);
        let q = Query {
            artifact: Some("metanorma".to_string()),
            ..Query::default()
        };
        let picked = q.select(&ledger);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].line, 4);
        // The timestamp is not part of the searched body.
        let q = Query {
            artifact: Some("761000002".to_string()),
            ..Query::default()
        };
        assert!(q.select(&ledger).is_empty());
    }

    #[test]
    fn tail_keeps_the_last_matches_in_file_order() {
        let ledger = ledger_of(&LINES);
        let q = Query {
            tail: Some(2),
            ..Query::default()
        };
        let picked = q.select(&ledger);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].line, 3);
        assert_eq!(picked[1].line, 4);
    }

    #[test]
    fn time_filters_read_unix_seconds_and_rfc3339_utc() {
        assert_eq!(parse_time("1761000000").unwrap(), 1_761_000_000);
        assert_eq!(parse_time("2025-10-20T22:40:00Z").unwrap(), 1_761_000_000);
        assert_eq!(parse_time("1970-01-01T00:00:00Z").unwrap(), 0);
        assert!(parse_time("2025-10-21 00:00").is_err());
        assert!(parse_time("2025-13-01T00:00:00Z").is_err());
        assert!(parse_time("yesterday").is_err());
    }

    fn anchor_head_over(
        ledger: &Ledger,
        lines: usize,
        ts: u64,
        seq: u64,
        prev: &str,
    ) -> AnchorHead {
        AnchorHead {
            seq,
            ts,
            root: hex(&crate::registry_log::tree_root(&ledger.lines[..lines])),
            lines,
            head: chain_head(ledger.lines.iter().take(lines)),
            prev: prev.to_string(),
            key: "-".to_string(),
            sig: "-".to_string(),
            line: (seq + 1) as usize,
        }
    }

    #[test]
    fn an_anchored_journal_verifies_and_reports_its_unsealed_tail() {
        let mut ledger = ledger_of(&LINES);
        let anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        ledger
            .lines
            .push(b"1761000004 event=exec argv=metanorma".to_vec());
        let (v, check) = verify_with_anchor(&ledger, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Sealed);
        assert_eq!(v.finding, None);
        assert_eq!(v.sealed_lines, 4);
        assert_eq!(v.tail, 1);
        assert!(check.sound);
        assert_eq!(check.finding, None);
    }

    #[test]
    fn an_edited_record_against_an_anchor_is_the_altered_finding() {
        let ledger = ledger_of(&LINES);
        let anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        let mut tampered = ledger_of(&LINES);
        tampered.lines[2] =
            b"1761000002 event=jail-allow path=/etc/shadow op=read source=policy.yaml".to_vec();
        let (v, check) = verify_with_anchor(&tampered, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ALTERED));
        assert_eq!(v.divergence, Some((1, 4)));
        assert!(v.detail.contains("altered"), "{}", v.detail);
        assert_eq!(check.finding, Some(journal_anchor::FINDING_ALTERED));
    }

    #[test]
    fn a_deleted_record_against_an_anchor_is_the_removed_finding() {
        let ledger = ledger_of(&LINES);
        let anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        let shrunk = Ledger::parse(format!("{}\n", LINES[..2].join("\n")).as_bytes());
        let (v, check) = verify_with_anchor(&shrunk, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_REMOVED));
        assert_eq!(v.divergence, Some((3, 4)));
        assert!(v.detail.contains("GONE"), "{}", v.detail);
        assert_eq!(check.finding, Some(journal_anchor::FINDING_REMOVED));
    }

    #[test]
    fn an_inserted_record_against_an_anchor_is_detected() {
        let ledger = ledger_of(&LINES);
        let anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        let mut tampered = ledger_of(&LINES);
        tampered
            .lines
            .insert(1, b"1760999999 event=exec argv=nothing".to_vec());
        let (v, _check) = verify_with_anchor(&tampered, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ALTERED));
        assert_eq!(v.divergence, Some((1, 4)));
    }

    #[test]
    fn an_earlier_anchor_checkpoint_narrows_the_interval() {
        let ledger = ledger_of(&LINES);
        let early = anchor_head_over(&ledger, 2, 1_761_000_050, 0, "-");
        let late = anchor_head_over(&ledger, 4, 1_761_000_100, 1, &early.root);
        let mut tampered = ledger_of(&LINES);
        tampered.lines[3] =
            b"1761000003 event=payload-installed name=metanorma version=9.9.9".to_vec();
        let (v, _check) = verify_with_anchor(&tampered, &[early, late], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ALTERED));
        assert_eq!(v.divergence, Some((3, 4)));
    }

    #[test]
    fn a_matching_root_with_a_wrong_chain_head_is_still_altered() {
        let ledger = ledger_of(&LINES);
        let mut anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        anchor.head = "0".repeat(64);
        let (v, _check) = verify_with_anchor(&ledger, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ALTERED));
        assert!(v.detail.contains("chain head does not"), "{}", v.detail);

        let mut anchor = anchor_head_over(&ledger, 4, 1_761_000_100, 0, "-");
        anchor.root = "0".repeat(64);
        let (v, _check) = verify_with_anchor(&ledger, &[anchor], b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert!(v.detail.contains("RFC 6962 root does not"), "{}", v.detail);
    }

    #[test]
    fn a_tampered_anchor_chain_is_a_named_anchor_finding() {
        let ledger = ledger_of(&LINES);
        let early = anchor_head_over(&ledger, 2, 1_761_000_050, 0, "-");
        let late = anchor_head_over(&ledger, 4, 1_761_000_100, 1, &early.root);
        let mut forked = vec![early, late];
        forked[1].prev = "f".repeat(64);
        let (v, check) = verify_with_anchor(&ledger, &forked, b"").unwrap();
        assert_eq!(v.outcome, Outcome::Tampered);
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ANCHOR_FORK));
        assert!(!check.sound);

        let mut gapped = forked;
        gapped[1].prev = gapped[0].root.clone();
        gapped[1].seq = 7;
        let (v, _check) = verify_with_anchor(&ledger, &gapped, b"").unwrap();
        assert_eq!(v.finding, Some(journal_anchor::FINDING_ANCHOR_SEQ_GAP));
    }

    #[test]
    fn writes_is_true_only_for_the_seal() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!writes(&args(&["--since", "0"])));
        assert!(!writes(&args(&["--verify"])));
        assert!(writes(&args(&["--verify", "--seal"])));
        assert!(wants_json(&args(&["--json"])));
        assert!(wants_json(&args(&["--json-doc"])));
        assert!(wants_json(&args(&["export", "--format", "jsonl"])));
        assert!(!wants_json(&args(&["--count"])));
    }

    #[test]
    fn follow_needs_json_and_json_doc_is_exclusive_with_json() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let err = run(&args(&["--follow"])).unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(err.message.contains("--follow"), "{}", err.message);
        let err = run(&args(&["--json", "--json-doc"])).unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(err.message.contains("--json-doc"), "{}", err.message);
        let err = run(&args(&["export", "--format", "nope"])).unwrap_err();
        assert_eq!(err.code, EX_USAGE);
        assert!(
            err.message.contains("unknown export format"),
            "{}",
            err.message
        );
    }
}
