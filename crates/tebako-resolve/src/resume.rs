//! Resume state for interrupted pulls.
//!
//! A pull that dies mid-transfer keeps its bytes today nowhere: the staged
//! `tmp/` file is discarded, and the next attempt restarts from zero. This
//! module owns the state that makes the remainder fetchable — where the
//! part lives, how it is named, how its prefix re-enters the digest, and
//! what range the next attempt asks for.
//!
//! The rules the state obeys:
//!
//! - **Only transports that can answer a range resume.** `https` and
//!   `oci` can; `file://` and the GitHub contents API are whole-object by
//!   nature, so a pull from them never leaves resumable state.
//! - **Only a pull with a digest anchor resumes.** Without a pin there is
//!   nothing to verify the join against, and a spliced file from two
//!   responses is worse than a restart.
//! - **The part is named for the artifact, not the process** — a stable
//!   name across runs is the whole point (the ordinary tmp name carries
//!   the pid and a plan sequence, which is exactly what resume must not).
//! - **A resumed pull re-verifies the WHOLE object at the end.** The
//!   completed part is digested over its full length — the prefix
//!   re-enters the hash — and the digest is checked against the pin
//!   exactly as a fresh fetch is; a corrupt part fails named and is
//!   discarded, never healed.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// `TEBAKO_RESUME=1` opts in; anything else (including unset) keeps the
/// current restart-from-zero behavior.
pub fn enabled() -> bool {
    std::env::var("TEBAKO_RESUME").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Whether a reference of this kind can carry resumable state. Kept next
/// to [`enabled`] so the one policy question has one home.
pub fn transport_resumes(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("tfs+oci:")
}

/// The part this item's interrupted bytes stand at, when the pull can
/// resume at all — the ONE gate every resume decision (the stream arm's
/// read side and the executor's preserve-on-failure write side) shares,
/// so the two never drift: resume opted in, a digest anchor to verify
/// the join against, and a reference class whose transport can answer a
/// range (https and OCI can; `file://` and the git blob arm are
/// whole-object by nature).
pub fn part_for(
    reference: &crate::reference::Reference,
    tmp_dir: &Path,
    display: &str,
    pin: Option<&str>,
) -> Option<PathBuf> {
    let pin = pin?;
    if !enabled() {
        return None;
    }
    let resumable = match reference {
        crate::reference::Reference::Https { url, .. } => transport_resumes(url),
        crate::reference::Reference::Oci { .. } => true,
        _ => false,
    };
    resumable.then(|| part_path(tmp_dir, display, pin))
}

/// What a resumed pull asks for next, computed from the part's length
/// (`have`) and the object's published total. This is the BOUNDED
/// computer: a caller that cannot state the total gets the named refusal
/// ([`ResumeRangeError::UnboundedAsk`]) — the open-ended ask
/// (`bytes=<have>-`, whose total the 206's Content-Range states) is the
/// streaming seam's door, never a guess at an end here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeRange {
    /// Nothing is held (`have == 0`): the pull restarts from zero — a
    /// range ask for a zero-length prefix is no resume at all.
    Restart,
    /// The part already IS the object (`have == total`): digest it and
    /// land it — no fetch. A pull interrupted between the last byte and
    /// the rename takes this arm, and without it the ask
    /// `bytes=<total>-` would draw an unsatisfiable answer forever.
    Complete,
    /// The bounded remainder `bytes=<have>-</<total-1>` (`0 < have < total`).
    Tail(tebako_http::ByteRange),
}

/// Every way the bounded resume decision refuses. Both arms are named:
/// a part that cannot produce a sound range ask is a caller bug or a
/// corrupt file, never a silent restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumeRangeError {
    /// The total is unknown (`have > 0`): the remainder has no end, so
    /// the ask would be unbounded. The caller routes to the open-ended
    /// seam (`RangeAsk::Open` — the 206's Content-Range states the
    /// total) or fetches whole; this function never guesses an end.
    UnboundedAsk {
        /// The bytes the part holds.
        have: u64,
    },
    /// The part holds MORE than the object (`have > total`): corrupt —
    /// the bytes changed under the pin, or the file was spliced. The
    /// caller discards the part and restarts; a longer-than-the-object
    /// prefix can never join.
    Overshot {
        /// The bytes the part holds.
        have: u64,
        /// The object's published total.
        total: u64,
    },
}

impl std::fmt::Display for ResumeRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResumeRangeError::UnboundedAsk { have } => write!(
                f,
                "the resume part holds {have} bytes but the object's total is unknown — \
                 a bounded range ask cannot be computed (the open-ended ask \
                 bytes={have}- is the streaming seam's, with the 206's Content-Range \
                 stating the total)"
            ),
            ResumeRangeError::Overshot { have, total } => write!(
                f,
                "the resume part holds {have} bytes but the object is {total} — the part \
                 is corrupt (longer than the object it claims to prefix); discard it and \
                 refetch from zero"
            ),
        }
    }
}

impl std::error::Error for ResumeRangeError {}

/// The bounded resume decision: given the part's length and the object's
/// total (when known), what the next attempt asks for. The decision
/// table is total:
///
/// - `have == 0` → [`ResumeRange::Restart`] (nothing to continue);
/// - `have == total` → [`ResumeRange::Complete`] (no fetch);
/// - `0 < have < total` → [`ResumeRange::Tail`] (the bounded remainder);
/// - total unknown, `have > 0` → [`ResumeRangeError::UnboundedAsk`];
/// - `have > total` → [`ResumeRangeError::Overshot`].
pub fn resume_range(have: u64, total: Option<u64>) -> Result<ResumeRange, ResumeRangeError> {
    if have == 0 {
        return Ok(ResumeRange::Restart);
    }
    match total {
        None => Err(ResumeRangeError::UnboundedAsk { have }),
        Some(total) => {
            if have < total {
                Ok(ResumeRange::Tail(tebako_http::ByteRange {
                    offset: have,
                    len: total - have,
                }))
            } else if have == total {
                Ok(ResumeRange::Complete)
            } else {
                Err(ResumeRangeError::Overshot { have, total })
            }
        }
    }
}

/// The stable part path for one artifact: `<tmp_dir>/<display>.<pin8>.resume`.
/// The pin (the row's digest) is part of the NAME, so a part can never be
/// spliced onto a different artifact's bytes — a changed pin simply names
/// a different file, and the old part is collected by the tmp sweep.
pub fn part_path(tmp_dir: &Path, display: &str, pin: &str) -> PathBuf {
    let safe: String = display
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let pin8: String = pin.chars().take(8).collect();
    tmp_dir.join(format!("{safe}.{pin8}.resume"))
}

/// Re-enter the part's prefix into the digest: returns the hasher already
/// fed with the existing bytes and their count. Reading the prefix is the
/// price of never trusting a spliced file — it is O(part), not O(total),
/// and the alternative (persisting a mid-stream hasher state) would make
/// an interrupted program's crash points part of the wire format.
pub fn seed(part: &Path) -> std::io::Result<(Sha256, u64)> {
    use std::io::Read as _;
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(part)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hasher, total))
}

/// The digest of a completed part (and its byte count): one read of the
/// file, the same value a fresh stream's inline hash would have produced.
/// A resumed pull re-reads its whole object here — the prefix was never in
/// a live hasher, and persisting that hasher would make an interrupted
/// program's crash points part of the wire format.
pub fn digest_file(part: &Path) -> std::io::Result<(String, u64)> {
    let (hasher, total) = seed(part)?;
    Ok((crate::fetch::hex_digest(&hasher.finalize()), total))
}

/// Discard a part — the corrupt-join and abandoned-artifact path.
pub fn discard(part: &Path) {
    let _ = std::fs::remove_file(part);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-resume-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_part_is_named_for_the_artifact_and_its_pin_not_the_process() {
        let dir = scratch("name");
        let pin = "a".repeat(64);
        let path = part_path(&dir, "payload app@1.0", &pin);
        assert_eq!(path, dir.join("payload app@1.0.aaaaaaaa.resume"));
        // A different pin is a different file: a part can never be
        // spliced onto another artifact's bytes.
        let other = part_path(&dir, "payload app@1.0", &"b".repeat(64));
        assert_ne!(path, other);
        // Path separators in the display never escape the tmp dir.
        let nested = part_path(&dir, "a/b\\c", &pin);
        assert_eq!(nested.parent(), Some(dir.as_path()));
    }

    #[test]
    fn seeding_re_enters_the_prefix_into_the_digest() {
        let dir = scratch("seed");
        let part = dir.join("x.resume");
        let prefix = b"0123456789";
        std::fs::write(&part, prefix).unwrap();

        let (mut hasher, have) = seed(&part).unwrap();
        assert_eq!(have, prefix.len() as u64);
        hasher.update(b"abcdef");
        let joined = crate::fetch::hex_digest(&hasher.finalize());

        // The join hashes exactly the concatenation — one digest, no
        // second implementation of the stream.
        let mut whole = Sha256::new();
        whole.update(prefix);
        whole.update(b"abcdef");
        assert_eq!(joined, crate::fetch::hex_digest(&whole.finalize()));
    }

    #[test]
    fn a_completed_part_hashes_to_the_same_digest_as_the_whole_object() {
        let dir = scratch("digest");
        let part = dir.join("x.resume");
        let bytes = b"the whole object, byte for byte";
        std::fs::write(&part, bytes).unwrap();
        let (sha, size) = digest_file(&part).unwrap();
        assert_eq!(size, bytes.len() as u64);
        assert_eq!(sha, crate::fetch::sha256_hex(bytes));
    }

    #[test]
    fn an_absent_part_is_an_io_error_and_discard_is_idempotent() {
        let dir = scratch("absent");
        assert!(seed(&dir.join("missing.resume")).is_err());
        discard(&dir.join("missing.resume")); // never panics
    }

    #[test]
    fn only_range_capable_transports_resume() {
        assert!(transport_resumes("https://example/a.tfs"));
        assert!(transport_resumes("tfs+oci://ghcr.io/o/r:1.0"));
        assert!(!transport_resumes("file:///tmp/a.tfs"));
        assert!(!transport_resumes("tfs:github:o/r:1.0"));
    }

    #[test]
    fn resume_range_decides_the_whole_table() {
        // Nothing held: a restart, never a range ask.
        assert_eq!(resume_range(0, Some(100)), Ok(ResumeRange::Restart));
        assert_eq!(resume_range(0, None), Ok(ResumeRange::Restart));

        // The bounded remainder.
        assert_eq!(
            resume_range(40, Some(100)),
            Ok(ResumeRange::Tail(tebako_http::ByteRange {
                offset: 40,
                len: 60
            }))
        );

        // The part IS the object: no fetch, just the digest + landing.
        assert_eq!(resume_range(100, Some(100)), Ok(ResumeRange::Complete));

        // The unbounded ask dies by name: the bounded computer never
        // guesses an end.
        assert_eq!(
            resume_range(40, None),
            Err(ResumeRangeError::UnboundedAsk { have: 40 })
        );

        // Longer than the object: corrupt, named, never a clamp.
        assert_eq!(
            resume_range(120, Some(100)),
            Err(ResumeRangeError::Overshot {
                have: 120,
                total: 100
            })
        );
    }

    #[test]
    fn the_resume_refusals_name_themselves() {
        let unbounded = resume_range(40, None).unwrap_err();
        let text = unbounded.to_string();
        assert!(text.contains("40"), "{text}");
        assert!(text.contains("total is unknown"), "{text}");
        assert!(text.contains("bytes=40-"), "{text}");

        let overshot = resume_range(120, Some(100)).unwrap_err();
        let text = overshot.to_string();
        assert!(text.contains("120"), "{text}");
        assert!(text.contains("100"), "{text}");
        assert!(text.contains("corrupt"), "{text}");
    }

    #[test]
    fn the_part_gate_needs_the_opt_in_the_pin_and_a_range_capable_class() {
        // TEBAKO_RESUME is process-global: serialize with every other
        // env-touching test in the crate.
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = scratch("gate");
        let pin = "a".repeat(64);
        let https = crate::reference::Reference::parse("https://example.invalid/a.tfs").unwrap();
        let file = crate::reference::Reference::parse("file:///tmp/a.tfs").unwrap();
        let oci = crate::reference::Reference::parse("tfs+oci://reg.example/o/r:1.0").unwrap();

        // The opt-in gates everything.
        std::env::remove_var("TEBAKO_RESUME");
        assert!(part_for(&https, &dir, "a", Some(&pin)).is_none());

        std::env::set_var("TEBAKO_RESUME", "1");
        assert!(part_for(&https, &dir, "a", Some(&pin)).is_some());
        assert!(part_for(&oci, &dir, "a", Some(&pin)).is_some());
        assert!(part_for(&file, &dir, "a", Some(&pin)).is_none());
        // No pin: nothing to verify the join against, so nothing resumes.
        assert!(part_for(&https, &dir, "a", None).is_none());
        std::env::remove_var("TEBAKO_RESUME");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
