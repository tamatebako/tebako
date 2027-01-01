//! The caching remote byte source (spec 39 §3/§4) — the
//! `backend-remote` feature's core. A [`ByteSource`] whose bytes live
//! behind a range-fetch closure, seeded into the runtime store entry's
//! block directory group by group (the locked 4 MiB fetch unit), every
//! fetched group sha256-verified against the publisher-anchored blksum
//! sidecar BEFORE it enters the cache and before any byte is served.
//!
//! The trust law (spec 39 §3, applied): a group present in the block
//! directory is verified by construction and serves WITHOUT
//! re-verification — the cache is trusted once written, exactly like
//! today's sealed entries ("verification at fetch/install, never per
//! run"). A group whose digest mismatches is dropped, refetched once,
//! and on a second mismatch is the named integrity failure — the mount
//! fails closed, never a silent serve.
//!
//! The crash law (spec 39 §4): fetch → verify → write tmp → rename.
//! The tmp spelling is per-writer-unique (`tpkg::lazy::block_part_staged`),
//! and the FETCH runs outside the install lock — a stalled transport
//! must never park this source's other readers behind an unbounded,
//! unnamed wait (tebako#1153); the lock covers only the under-lock
//! re-check + write + rename, and duplicate installers publish
//! identical digest-verified bytes under an atomic rename. A `.part`
//! is never a seeded group, and the block-map scan NEVER removes one
//! (`tpkg::lazy::scan_blocks` leaves every off-grammar name alone) —
//! crash debris retires at the seal's block-directory removal.
//!
//! Transport-shaped, not URL-shaped (spec 39 §8): the source consumes
//! a [`RangeFetch`] closure — tebako-http's `get_range` today (the
//! caller adapts it, If-Range/ETag semantics included), an OCI blob
//! GET closure later, a test mock in the unit tiers. HTTPS-only and
//! the loopback/file carve-outs are the transport's enforcement, one
//! layer down — there is no insecure-source spelling here because
//! there is no URL here at all.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tpkg::lazy::{block_name, block_part_staged, scan_blocks, sha256_hex, Blksum};

use crate::prefetch::RangeScheduler;
use crate::source::{ByteSource, SourceError};

/// What one boot-set prefetch did (spec 39 §4 — the `boot-bytes`
/// reporting's data): the groups the burst asked for, how many it
/// seeded, how many were already cached, which ones it did NOT land,
/// and the wire bytes the burst itself pulled.
///
/// A failed group is NOT an error: the touching read demand-pages it
/// exactly as it would have without a boot set (the fallback law).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrefetchReport {
    /// The group indices the burst fetched (ascending, deduplicated;
    /// already-cached groups are excluded and counted in `cached`).
    pub groups: Vec<u64>,
    /// Groups already in the block cache when the prefetch started.
    pub cached: usize,
    /// Groups the burst installed into the block cache.
    pub seeded: usize,
    /// Groups the burst did not land (their touching reads demand-page
    /// them). Empty on a fully successful burst.
    pub failed: Vec<u64>,
    /// Wire bytes the burst pulled (the answers' payload lengths).
    pub bytes: u64,
    /// Wall time of the burst.
    pub elapsed: Duration,
}

/// One range fetch's answer, mirroring the transport's 206-vs-200
/// distinction (spec 39 §3's fallback signal): the requested window,
/// or the WHOLE representation (the server ignored the Range header,
/// or an `If-Range` validator mismatch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RangeFetchAnswer {
    /// The requested window (a 206; `etag` is the validator the
    /// response carried — the caller's later `If-Range` input).
    Partial {
        /// The window bytes (exactly the requested length).
        bytes: Vec<u8>,
        /// The response's ETag, when present.
        etag: Option<String>,
    },
    /// The whole representation (a 200) — the loud-eager-fallback
    /// signal. Never silently treated as the window.
    Full {
        /// The whole object's bytes.
        bytes: Vec<u8>,
        /// The response's ETag, when present.
        etag: Option<String>,
    },
}

/// The range-fetch closure the source consumes (spec 39 §8's closure
/// shape): `fetch(offset, len, if_range)` → the window or the whole
/// body. `if_range` carries the validator held from an earlier answer
/// (the transport answers a mismatch with `Full` — never stale window
/// bytes). The error is the transport's named cause, surfaced verbatim
/// in the source's log lines.
///
/// A blanket impl covers closures, so callers adapt any fetch surface
/// (`tebako_http::get_range` first) without a newtype.
pub trait RangeFetch: Send + Sync {
    /// Fetch `[offset, offset + len)` of the object.
    fn fetch(
        &self,
        offset: u64,
        len: usize,
        if_range: Option<&str>,
    ) -> Result<RangeFetchAnswer, String>;
}

impl<F> RangeFetch for F
where
    F: Fn(u64, usize, Option<&str>) -> Result<RangeFetchAnswer, String> + Send + Sync,
{
    fn fetch(
        &self,
        offset: u64,
        len: usize,
        if_range: Option<&str>,
    ) -> Result<RangeFetchAnswer, String> {
        self(offset, len, if_range)
    }
}

/// The test-only install seam's hook shape (see the `install_hook`
/// field).
#[cfg(test)]
type InstallHook = Box<dyn Fn(&Path) + Send + Sync>;

/// A [`ByteSource`] over a range-fetch closure with the spec 39 §4
/// block cache: verified group payloads under `<image>.blocks/`,
/// seeded on demand.
pub struct RemoteByteSource {
    /// The range transport (a closure — tebako-http's `get_range`
    /// adapted by the caller). `None` on a cache-only source (the
    /// TEBAKO_OFFLINE=1 arm): fetches are FORBIDDEN without the digest
    /// table — fail-closed, offline at group granularity (spec 39 §6).
    fetch: Option<Arc<dyn RangeFetch>>,
    /// The verified blksum sidecar (the group digests + the
    /// whole-image sha256 the Full fallback verifies against). `None`
    /// on a cache-only source — cached groups serve unverified (the
    /// per-run law: the cache is trusted once written).
    blksum: Option<Blksum>,
    /// The whole image's byte length (the blksum's, or the
    /// descriptor's on a cache-only source).
    size_bytes: u64,
    /// The entry's `<image>.blocks` directory.
    blocks: PathBuf,
    /// The origin's display name for log lines (a URL, a digest —
    /// whatever the caller serves; the source itself never parses it).
    origin: String,
    /// The validator held from the last answer (the next fetch's
    /// `If-Range`).
    etag: Mutex<Option<String>>,
    /// Serializes a group install's WRITE half: the under-lock re-check
    /// (a concurrent reader may have seeded this group while our fetch
    /// was in flight), the staged write, and the rename. NEVER held
    /// across a fetch — the transport may park on throttle windows, and
    /// every reader of this source would park behind it with no bound
    /// and no name (tebako#1153's unbounded-wait class; on-demand reads
    /// always preempt, spec 39 §5). v1's scheduling law (on-demand
    /// preempts the seal) is the driver's, one layer up.
    install_lock: Mutex<()>,
    /// Test-only seam: fired inside `install_group` after the staged
    /// `.part` write, before the rename — parks one installer
    /// mid-publish while a concurrent scan/seal runs (tebako#1153's
    /// race window).
    #[cfg(test)]
    install_hook: Mutex<Option<InstallHook>>,
    /// The sealed image path (`<image>.blocks` → `<image>`,
    /// `tpkg::lazy::sealed_image_for_blocks`). The seal commit renames
    /// the assembled, hash-verified image into place BEFORE retiring
    /// the block files — a live mount whose blocks vanish mid-run
    /// switches to serving from it (equal trust: the same bytes the
    /// sidecar pinned), never a refetch, never an EIO.
    sealed_path: Option<PathBuf>,
    /// The sealed image's handle, opened once on first use.
    sealed_file: Mutex<Option<std::fs::File>>,
    /// Set once the seal commit is observed (the sealed image serves
    /// from then on — the cheap gate for the read hot path).
    seal_seen: std::sync::atomic::AtomicBool,
    /// The wire-byte counter (spec 39 §4's `boot-bytes` measure): every
    /// fetched answer's payload length, added as the answer arrives —
    /// group fetches, refetches, the eager fallback's whole body, and
    /// the seal thread's fills alike. A consumer samples it to report
    /// "bytes fetched by this phase"; the counter itself never resets.
    fetched_bytes: AtomicU64,
}

impl RemoteByteSource {
    /// Open the source over `blocks` (created when missing; the block
    /// map IS the directory — `tpkg::lazy::scan_blocks` re-validates on
    /// every consult). `blksum` arrives ALREADY verified against its
    /// pin (the loader's step, spec 39 §3 — a mismatch there is
    /// `Sha256Mismatch` before any source exists). An entry whose seal
    /// already committed opens serving from the sealed image without
    /// touching the retired blocks directory.
    pub fn new(
        fetch: Arc<dyn RangeFetch>,
        blksum: Blksum,
        blocks: &Path,
        origin: impl Into<String>,
    ) -> Result<RemoteByteSource, SourceError> {
        let size_bytes = blksum.size_bytes;
        let mut source = RemoteByteSource::new_cache_only(size_bytes, blocks, origin)?;
        source.fetch = Some(fetch);
        source.blksum = Some(blksum);
        Ok(source)
    }

    /// Open a CACHE-ONLY source over `blocks` (spec 39 §6's
    /// TEBAKO_OFFLINE=1 arm): cached groups serve (trusted once
    /// written, unverified per run); a miss is the named fetch failure
    /// on the touching read — never a fetch without the digest table,
    /// never a fabricated zero-fill. A LATE open of an entry whose seal
    /// already committed never recreates or scans the retired blocks
    /// directory (tebako#1153: a reader mutating a sealed entry's
    /// state was the lazy-seal race's other half) — the sealed image
    /// serves every byte from the first read.
    pub fn new_cache_only(
        size_bytes: u64,
        blocks: &Path,
        origin: impl Into<String>,
    ) -> Result<RemoteByteSource, SourceError> {
        let origin = origin.into();
        let sealed_path = tpkg::lazy::sealed_image_for_blocks(blocks);
        // The seal committed before this open: the blocks directory is
        // retired — never recreate it; the sealed image serves.
        let sealed = sealed_path.as_ref().is_some_and(|p| p.is_file());
        if !sealed {
            std::fs::create_dir_all(blocks)
                .map_err(|e| SourceError::io(format!("create {}: {e}", blocks.display())))?;
        }
        Ok(RemoteByteSource {
            fetch: None,
            blksum: None,
            size_bytes,
            blocks: blocks.to_path_buf(),
            origin,
            etag: Mutex::new(None),
            install_lock: Mutex::new(()),
            #[cfg(test)]
            install_hook: Mutex::new(None),
            sealed_path,
            sealed_file: Mutex::new(None),
            seal_seen: std::sync::atomic::AtomicBool::new(sealed),
            fetched_bytes: AtomicU64::new(0),
        })
    }

    /// The seeded set (sorted group indices) — the progress surface's
    /// data (`sealing <image> … groups 831/1340`, spec 39 §7).
    pub fn seeded_groups(&self) -> Result<Vec<u64>, SourceError> {
        scan_blocks(&self.blocks, self.size_bytes).map_err(|e| SourceError::io(e.to_string()))
    }

    /// The missing group indices, in index order (the seal thread's
    /// work list — it fills gaps around demand, spec 39 §5).
    pub fn missing_groups(&self) -> Result<Vec<u64>, SourceError> {
        let present = self.seeded_groups()?;
        let mut cursor = 0u64;
        let mut out = Vec::new();
        for &g in &present {
            while cursor < g {
                out.push(cursor);
                cursor += 1;
            }
            cursor = g + 1;
        }
        let count = self.group_count();
        while cursor < count {
            out.push(cursor);
            cursor += 1;
        }
        Ok(out)
    }

    /// Seed group `index` on demand — the seal thread's fetch unit
    /// (spec 39 §5). Identical to a touching read's seed: re-check
    /// under the install lock (an on-demand read preempts), fetch →
    /// verify → install. On a cache-only source it is the named
    /// failure — the seal thread is never spawned there.
    pub fn seed_group(&self, index: u64) -> Result<(), SourceError> {
        self.ensure_group(index)
    }

    /// The whole image's byte length.
    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    /// The group count.
    pub fn group_count(&self) -> u64 {
        match &self.blksum {
            Some(blksum) => blksum.group_count(),
            None => tpkg::lazy::group_count_for(self.size_bytes),
        }
    }

    /// One cached group file's path.
    fn block_path(&self, index: u64) -> PathBuf {
        self.blocks.join(block_name(index))
    }

    /// Is group `index` seeded? (Presence + exact size — the scan's
    /// validity law at one index, without the directory walk.)
    fn group_cached(&self, index: u64) -> bool {
        let Some((_, want_len)) = tpkg::lazy::group_span(self.size_bytes, index) else {
            return false;
        };
        std::fs::metadata(self.block_path(index))
            .map(|m| m.is_file() && m.len() == want_len)
            .unwrap_or(false)
    }

    /// Record an answer's validator for the next fetch's `If-Range`.
    fn learn_etag(&self, etag: Option<String>) {
        if etag.is_some() {
            *self.etag.lock().unwrap_or_else(|e| e.into_inner()) = etag;
        }
    }

    /// The held validator.
    fn held_etag(&self) -> Option<String> {
        self.etag.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Write one verified group under the install lock: re-check the
    /// cache and the seal (a concurrent reader's install, or the seal
    /// commit, may have covered this group while our fetch was in
    /// flight), then staged tmp (`tpkg::lazy::block_part_staged` —
    /// writer-unique, so two installers of one group never share a tmp
    /// path, tebako#1153) → read-only (0444 — the store's
    /// read-only-artifacts rule) → rename (atomic; the bytes are
    /// digest-verified, so a duplicate publish is identical content).
    /// The lock is never held across a fetch.
    fn install_group(&self, index: u64, bytes: &[u8]) -> Result<(), SourceError> {
        let _guard = self.install_lock.lock().unwrap_or_else(|e| e.into_inner());
        // Re-check under the lock: a concurrent install may have landed
        // this group while our fetch was in flight (both fetched; the
        // duplicate's write is wasted bytes, never wrong bytes — skip
        // it). The seal commit is the same cover, one level up.
        if self.group_cached(index) || self.seal_committed() {
            return Ok(());
        }
        let part = self.blocks.join(block_part_staged(index));
        let final_path = self.block_path(index);
        std::fs::write(&part, bytes)
            .map_err(|e| SourceError::io(format!("write {}: {e}", part.display())))?;
        #[cfg(test)]
        {
            let hook = self.install_hook.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(hook) = hook.as_ref() {
                hook(&part);
            }
        }
        let mut perms = std::fs::metadata(&part)
            .map_err(|e| SourceError::io(format!("stat {}: {e}", part.display())))?
            .permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&part, perms)
            .map_err(|e| SourceError::io(format!("chmod {}: {e}", part.display())))?;
        std::fs::rename(&part, &final_path).map_err(|e| {
            SourceError::io(format!(
                "rename {} -> {}: {e}",
                part.display(),
                final_path.display()
            ))
        })?;
        Ok(())
    }

    /// One fetch of group `index`'s span (the transport's retry law
    /// rides inside the closure — a group is retried FROM ZERO, never
    /// resumed mid-body, spec 39 §6).
    fn fetch_group_once(
        &self,
        fetch: &dyn RangeFetch,
        index: u64,
    ) -> Result<RangeFetchAnswer, SourceError> {
        let Some((offset, len)) = tpkg::lazy::group_span(self.size_bytes, index) else {
            return Err(SourceError::fetch(format!(
                "group {index} is past the image's group count {}",
                self.group_count()
            )));
        };
        let len = usize::try_from(len)
            .map_err(|_| SourceError::fetch(format!("group {index} length exceeds usize")))?;
        let held = self.held_etag();
        let answer = fetch.fetch(offset, len, held.as_deref()).map_err(|why| {
            SourceError::fetch(format!("group {index} of {}: {why}", self.origin))
        })?;
        // The wire-byte counter (spec 39 §4's boot-bytes measure): the
        // answer's payload is what the wire served, whether or not its
        // digest later verifies.
        self.fetched_bytes.fetch_add(
            match &answer {
                RangeFetchAnswer::Partial { bytes, .. } | RangeFetchAnswer::Full { bytes, .. } => {
                    bytes.len() as u64
                }
            },
            Ordering::Relaxed,
        );
        Ok(answer)
    }

    /// The wire bytes this source has fetched since it opened (the
    /// `boot-bytes` counter, spec 39 §4): every range answer's payload
    /// length — demand fetches, the boot-set burst, refetches, the
    /// eager fallback, the seal thread. A consumer samples it at the
    /// point it wants to report (the driver: at the interpreter
    /// handoff, before any payload read).
    pub fn fetched_bytes(&self) -> u64 {
        self.fetched_bytes.load(Ordering::Relaxed)
    }

    /// The boot-set prefetch (spec 39 §4): fetch the groups `indices`
    /// name through the bounded-parallel `scheduler` in ONE burst and
    /// install each verified group into the block cache, in index
    /// order.
    ///
    /// Best-effort BY LAW: a group the burst could not land — a
    /// transport failure after the scheduler's attempts, or a digest
    /// mismatch the source's own refetch-once law did not clear — is
    /// recorded in the report and left to the demand path; the touching
    /// read demand-pages it exactly as it does without a boot set. No
    /// error ever escapes this call.
    ///
    /// A cache-only (offline) source, a sealed entry, or an index past
    /// the image's group count fetches nothing: the report names the
    /// cached/skipped groups and the caller proceeds to the demand path.
    pub fn prefetch_groups(&self, indices: &[u64], scheduler: &RangeScheduler) -> PrefetchReport {
        let started = Instant::now();
        let before = self.fetched_bytes();
        let mut report = PrefetchReport::default();
        let (Some(fetch), Some(blksum)) = (&self.fetch, &self.blksum) else {
            // Cache-only (TEBAKO_OFFLINE=1): there is nothing to fetch,
            // and a fetch without the digest table is forbidden (spec
            // 39 §6) — the touching read names the miss.
            report.elapsed = started.elapsed();
            return report;
        };
        if self.seal_committed() {
            report.elapsed = started.elapsed();
            return report;
        }
        let count = self.group_count();
        let mut wanted: Vec<u64> = Vec::new();
        for &index in indices {
            // A stale index past the image's end contributes nothing
            // (the fallback law — a rebuilt image's boot set is a
            // stale hint, never an error).
            if index >= count {
                continue;
            }
            if self.group_cached(index) || self.seal_committed() {
                report.cached += 1;
                continue;
            }
            wanted.push(index);
        }
        wanted.sort_unstable();
        wanted.dedup();
        report.groups = wanted.clone();
        if wanted.is_empty() {
            report.elapsed = started.elapsed();
            return report;
        }
        // The burst: at most `scheduler.concurrency()` group requests in
        // flight, each retried by the scheduler and (inside the
        // closure) by the transport's own retry law. The answers come
        // back in request order — the install loop below runs in
        // ascending group order.
        let answers = scheduler.fetch_all(&wanted, &|&index: &u64| {
            self.fetch_group_once(fetch.as_ref(), index)
                .map_err(|e| e.detail)
        });
        for (&index, answer) in wanted.iter().zip(answers) {
            match answer {
                Ok(answer) => match self.seed_from_answer(fetch.as_ref(), blksum, index, answer) {
                    Ok(()) => report.seeded += 1,
                    // A mid-burst seal commit retired the block directory
                    // under the install — the sealed image serves from
                    // here; the group is covered, not failed.
                    Err(_) if self.seal_committed() => report.seeded += 1,
                    Err(e) => {
                        tebako_log::log!(
                            tebako_log::Level::Warn,
                            "tfs",
                            "lazy: boot-set group {index} of {} did not land during the prefetch burst (the touching read demand-pages it): {e}",
                            self.origin
                        );
                        report.failed.push(index);
                    }
                },
                // The scheduler spent its attempts on this request. Do
                // not retry here — the touching read's demand fetch is
                // the next (and named) attempt.
                Err(why) => {
                    tebako_log::log!(
                        tebako_log::Level::Warn,
                        "tfs",
                        "lazy: boot-set group {index} of {} failed to fetch during the prefetch burst (the touching read demand-pages it): {why}",
                        self.origin
                    );
                    report.failed.push(index);
                }
            }
        }
        report.bytes = self.fetched_bytes().saturating_sub(before);
        report.elapsed = started.elapsed();
        report
    }

    /// Verify fetched window bytes against the group's sidecar digest.
    fn group_verified(&self, blksum: &Blksum, index: u64, bytes: &[u8]) -> bool {
        sha256_hex(bytes) == blksum.groups[index as usize]
    }

    /// True once the seal commit is observed: the sealed image file is
    /// in place (its rename precedes the block retirement, and the
    /// image it names was assembled from every group and hash-verified
    /// against the whole-image pin before the rename — serving from it
    /// is the same trust as serving from the blocks).
    fn seal_committed(&self) -> bool {
        if self.seal_seen.load(std::sync::atomic::Ordering::Relaxed) {
            return true;
        }
        let committed = self.sealed_path.as_ref().is_some_and(|p| p.is_file());
        if committed {
            self.seal_seen
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        committed
    }

    /// Serve `[offset, end)` from the sealed image (opened once): the
    /// live mount's answer after the seal commit retired the blocks
    /// under it. A short read is the named truncated-object failure,
    /// never a zero-fill.
    fn read_sealed(&self, offset: u64, end: u64) -> Result<Vec<u8>, SourceError> {
        let Some(path) = self.sealed_path.as_ref() else {
            return Err(SourceError::io(
                "the seal committed but the sealed image path is unknown".to_string(),
            ));
        };
        let mut guard = self.sealed_file.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(std::fs::File::open(path).map_err(|e| {
                SourceError::io(format!("open the sealed {}: {e}", path.display()))
            })?);
        }
        let file = guard.as_ref().expect("the sealed image opened above");
        let mut out = vec![0u8; (end - offset) as usize];
        let mut filled = 0usize;
        while filled < out.len() {
            match pread_at(file, offset + filled as u64, &mut out[filled..]) {
                Ok(0) => {
                    return Err(SourceError::io(format!(
                        "the sealed {} ended at {} of {} bytes requested (a truncated image)",
                        path.display(),
                        offset + filled as u64,
                        end
                    )))
                }
                Ok(n) => filled += n,
                Err(e) => {
                    return Err(SourceError::io(format!(
                        "read the sealed {}: {e}",
                        path.display()
                    )))
                }
            }
        }
        Ok(out)
    }

    /// Ensure group `index` is seeded: serve from the cache when
    /// present (NO re-verification — the per-run law), else fetch →
    /// verify → install. The fetch and the digest verification run
    /// OUTSIDE the install lock (tebako#1153: the lock is
    /// process-local, and a transport may park on its bounded
    /// Retry-After windows — holding the lock across the fetch parked
    /// every other reader of this source behind an unbounded, unnamed
    /// wait). A duplicate fetch between two racing readers wastes
    /// bytes, never correctness: both verify before either installs,
    /// and the install's under-lock re-check + atomic rename make the
    /// publish idempotent. A digest mismatch drops the bytes and
    /// refetches ONCE; a second mismatch is the named integrity
    /// failure (spec 39 §3 — fail closed, never a silent serve). A
    /// `Full` answer takes the loud eager fallback: the whole body
    /// verifies against the whole-image pin and seeds EVERY missing
    /// group (equal trust — every byte digest-verified; loud — warned
    /// on the log). On a cache-only source a miss is the named fetch
    /// failure (spec 39 §6's offline at group granularity) — named on
    /// the tebako-log with origin, group index, and cause either way.
    fn ensure_group(&self, index: u64) -> Result<(), SourceError> {
        if self.group_cached(index) {
            return Ok(());
        }
        // The seal committed: the block files retired — the read
        // switches to the sealed image, never a refetch of bytes the
        // commit already proved.
        if self.seal_committed() {
            return Ok(());
        }
        let (Some(fetch), Some(blksum)) = (&self.fetch, &self.blksum) else {
            let err = SourceError::fetch(format!(
                "group {index} of {} is not cached and this source is cache-only (offline at group granularity, spec 39 §6)",
                self.origin
            ));
            tebako_log::log!(tebako_log::Level::Warn, "tfs", "lazy: {err}");
            return Err(err);
        };
        let answer = match self.fetch_group_once(fetch.as_ref(), index) {
            Ok(answer) => answer,
            Err(err) => {
                tebako_log::log!(tebako_log::Level::Warn, "tfs", "lazy: fetch failed: {err}");
                return Err(err);
            }
        };
        match self.seed_from_answer(fetch.as_ref(), blksum, index, answer) {
            Ok(()) => Ok(()),
            // A mid-fetch seal commit retired the block directory under
            // the install — the sealed image serves from here; the
            // error (its home vanished) is the commit's shadow, not a
            // fetch/integrity fact.
            Err(e) if self.seal_committed() => {
                tebako_log::log!(
                    tebako_log::Level::Debug,
                    "tfs",
                    "lazy: group {index} of {} raced the seal commit — serving from the sealed image ({e})",
                    self.origin
                );
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Seed group `index` from one fetch answer: a `Partial` window
    /// verifies against its sidecar digest (a mismatch refetches ONCE;
    /// a second is the named integrity failure — fail closed, never a
    /// silent serve); a `Full` answer takes the loud eager fallback.
    fn seed_from_answer(
        &self,
        fetch: &dyn RangeFetch,
        blksum: &Blksum,
        index: u64,
        answer: RangeFetchAnswer,
    ) -> Result<(), SourceError> {
        match answer {
            RangeFetchAnswer::Partial { bytes, etag } => {
                self.learn_etag(etag);
                let (_, want_len) = tpkg::lazy::group_span(self.size_bytes, index)
                    .expect("an in-range group spans");
                if bytes.len() as u64 != want_len {
                    return Err(SourceError::fetch(format!(
                        "group {index} of {} arrived truncated ({} of {want_len} bytes)",
                        self.origin,
                        bytes.len()
                    )));
                }
                if self.group_verified(blksum, index, &bytes) {
                    return self.install_group(index, &bytes);
                }
                // First mismatch: drop, refetch once (spec 39 §3).
                tebako_log::log!(
                    tebako_log::Level::Warn,
                    "tfs",
                    "lazy: group {index} of {} failed its sidecar digest — refetching once",
                    self.origin
                );
                match self.fetch_group_once(fetch, index)? {
                    RangeFetchAnswer::Partial { bytes, etag } => {
                        self.learn_etag(etag);
                        if bytes.len() as u64 == want_len
                            && self.group_verified(blksum, index, &bytes)
                        {
                            return self.install_group(index, &bytes);
                        }
                        Err(SourceError::integrity(format!(
                            "group {index} of {} failed its sidecar digest on the refetch — the mount fails closed",
                            self.origin
                        )))
                    }
                    RangeFetchAnswer::Full { bytes, etag } => {
                        self.learn_etag(etag);
                        self.eager_seed(blksum, bytes, index)
                    }
                }
            }
            RangeFetchAnswer::Full { bytes, etag } => {
                self.learn_etag(etag);
                self.eager_seed(blksum, bytes, index)
            }
        }
    }

    /// The loud eager fallback (spec 39 §3's 200-answer law, one layer
    /// down): the whole body arrived — verify it against the
    /// whole-image pin (EQUAL trust strength, no downgrade), seed
    /// every missing group from it (each slice re-verified against its
    /// sidecar digest — a disagreement between a verified whole and
    /// the sidecar is evidence of a publisher-side fault and is
    /// reported, never healed), and warn LOUDLY.
    fn eager_seed(&self, blksum: &Blksum, bytes: Vec<u8>, touched: u64) -> Result<(), SourceError> {
        if sha256_hex(&bytes) != blksum.sha256 {
            return Err(SourceError::integrity(format!(
                "the whole body of {} does not match the whole-image sha256 pin — the fallback refuses it",
                self.origin
            )));
        }
        tebako_log::log!(
            tebako_log::Level::Warn,
            "tfs",
            "lazy: {} answered a Range GET with the whole body — seeding eagerly (the loud eager fallback, spec 39 §3)",
            self.origin
        );
        for index in 0..blksum.group_count() {
            if self.group_cached(index) {
                continue;
            }
            let (offset, len) =
                tpkg::lazy::group_span(self.size_bytes, index).expect("an in-range group spans");
            let slice = &bytes[offset as usize..(offset + len) as usize];
            if !self.group_verified(blksum, index, slice) {
                return Err(SourceError::integrity(format!(
                    "group {index} of the verified whole body of {} disagrees with its sidecar digest — a publisher-side fault, reported never healed",
                    self.origin
                )));
            }
            self.install_group(index, slice)?;
        }
        debug_assert!(
            self.group_cached(touched) || self.seal_committed(),
            "the eager seed installed the touching group (or the seal committed under it)"
        );
        Ok(())
    }
}

impl ByteSource for RemoteByteSource {
    /// Serve `[offset, offset + len)` (short only at the image's end):
    /// the covering groups seed on demand, then the window assembles
    /// from the cached group files. A group that cannot be seeded is
    /// the named failure on THIS read — the mount and every cached
    /// group remain valid; the next read resumes (spec 39 §6).
    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let size = self.size_bytes;
        if len == 0 || offset >= size {
            return Ok(Vec::new());
        }
        let end = (offset + len as u64).min(size);
        // The seal committed under this live mount: the block files are
        // retired — serve from the sealed image (the commit's image
        // rename precedes the retirement, so the bytes are final).
        if self.seal_seen.load(std::sync::atomic::Ordering::Relaxed) {
            return self.read_sealed(offset, end);
        }
        let first = offset / tpkg::lazy::LAZY_GROUP_SIZE;
        let last = (end - 1) / tpkg::lazy::LAZY_GROUP_SIZE;
        for index in first..=last {
            self.ensure_group(index)?;
            if self.seal_seen.load(std::sync::atomic::Ordering::Relaxed) {
                return self.read_sealed(offset, end);
            }
        }
        let mut out = Vec::with_capacity((end - offset) as usize);
        for index in first..=last {
            let group_offset = index * tpkg::lazy::LAZY_GROUP_SIZE;
            let file = match std::fs::read(self.block_path(index)) {
                Ok(file) => file,
                // The seal committed between the ensure and the read —
                // same switch, one level down.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.seal_committed() => {
                    return self.read_sealed(offset, end);
                }
                Err(e) => {
                    return Err(SourceError::io(format!(
                        "read the seeded {}: {e}",
                        self.block_path(index).display()
                    )))
                }
            };
            let lo = (offset.max(group_offset) - group_offset) as usize;
            let hi = (end.min(group_offset + tpkg::lazy::LAZY_GROUP_SIZE) - group_offset) as usize;
            if hi > file.len() {
                // The seeded file shrank under us (an operator's hand
                // in the store): refuse, never zero-fill.
                return Err(SourceError::io(format!(
                    "the seeded {} is shorter than its group span",
                    self.block_path(index).display()
                )));
            }
            out.extend_from_slice(&file[lo..hi]);
        }
        Ok(out)
    }

    fn len(&self) -> Option<u64> {
        Some(self.size_bytes)
    }
}

// ---------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------

/// One positioned read on the sealed image (the platform's pread).
#[cfg(unix)]
fn pread_at(file: &std::fs::File, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt as _;
    file.read_at(buf, offset)
}

/// One positioned read on the sealed image (the platform's pread).
#[cfg(windows)]
fn pread_at(file: &std::fs::File, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt as _;
    file.seek_read(buf, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic bytes: 2.5 groups.
    const SIZE: u64 = 2 * tpkg::lazy::LAZY_GROUP_SIZE + tpkg::lazy::LAZY_GROUP_SIZE / 2;

    fn image_bytes() -> Vec<u8> {
        (0..SIZE as usize)
            .map(|i| ((i * 2654435761) >> 13 & 0xFF) as u8)
            .collect()
    }

    /// A mock range transport over owned bytes: pread semantics, an
    /// ETag, a request log, an optional corruption plan (group
    /// index → how many fetches to corrupt before serving clean) and an
    /// optional failure plan (group index → how many fetches to refuse
    /// with a transport error), plus the in-flight high-water mark the
    /// concurrency tests read.
    struct Mock {
        bytes: Vec<u8>,
        requests: Mutex<Vec<(u64, usize, Option<String>)>>,
        corrupt: Mutex<std::collections::HashMap<u64, usize>>,
        fail: Mutex<std::collections::HashMap<u64, usize>>,
        in_flight: AtomicU64,
        peak_in_flight: AtomicU64,
        hold_ms: AtomicU64,
        whole_only: bool,
    }

    impl Mock {
        fn new(bytes: Vec<u8>) -> Mock {
            Mock {
                bytes,
                requests: Mutex::new(Vec::new()),
                corrupt: Mutex::new(std::collections::HashMap::new()),
                fail: Mutex::new(std::collections::HashMap::new()),
                in_flight: AtomicU64::new(0),
                peak_in_flight: AtomicU64::new(0),
                hold_ms: AtomicU64::new(0),
                whole_only: false,
            }
        }

        fn request_count(&self) -> usize {
            self.requests.lock().unwrap().len()
        }

        fn fetch_impl(
            &self,
            offset: u64,
            len: usize,
            if_range: Option<&str>,
        ) -> Result<RangeFetchAnswer, String> {
            self.requests
                .lock()
                .unwrap()
                .push((offset, len, if_range.map(str::to_string)));
            let in_flight = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak_in_flight.fetch_max(in_flight, Ordering::SeqCst);
            // An opt-in hold keeps overlapping requests overlapping
            // long enough for the high-water mark to observe them.
            let hold = self.hold_ms.load(Ordering::Relaxed);
            if hold > 0 {
                std::thread::sleep(std::time::Duration::from_millis(hold));
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            if self.whole_only {
                return Ok(RangeFetchAnswer::Full {
                    bytes: self.bytes.clone(),
                    etag: Some("\"v1\"".to_string()),
                });
            }
            let end = (offset + len as u64).min(self.bytes.len() as u64) as usize;
            let mut window = self.bytes[offset as usize..end].to_vec();
            let group = offset / tpkg::lazy::LAZY_GROUP_SIZE;
            {
                let mut fail = self.fail.lock().unwrap();
                if let Some(remaining) = fail.get_mut(&group) {
                    if *remaining > 0 {
                        *remaining -= 1;
                        return Err(format!("mock transport refused group {group}"));
                    }
                }
            }
            let mut corrupt = self.corrupt.lock().unwrap();
            if let Some(remaining) = corrupt.get_mut(&group) {
                if *remaining > 0 {
                    *remaining -= 1;
                    let at = window.len() / 2;
                    window[at] ^= 0xFF;
                }
            }
            Ok(RangeFetchAnswer::Partial {
                bytes: window,
                etag: Some("\"v1\"".to_string()),
            })
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tfs-lazy-remote-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn source(mock: Arc<Mock>, blocks: &Path) -> RemoteByteSource {
        let sum = Blksum::from_image_bytes(&mock.bytes);
        let fetch = Arc::new(move |o: u64, l: usize, v: Option<&str>| mock.fetch_impl(o, l, v));
        RemoteByteSource::new(fetch, sum, blocks, "mock://image.tfs").unwrap()
    }

    #[test]
    fn windows_spanning_groups_answer_the_original_bytes() {
        let dir = scratch("windows");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        // A window inside one group.
        let got = src.read_at(100, 4096).unwrap();
        assert_eq!(got, &mock.bytes[100..4196]);
        // A window spanning all three groups (incl. the short tail).
        let start = tpkg::lazy::LAZY_GROUP_SIZE - 10;
        let got = src.read_at(start, (SIZE - start) as usize).unwrap();
        assert_eq!(got, &mock.bytes[start as usize..]);
        // EOF clamp + past-end empty.
        assert_eq!(src.read_at(SIZE, 10).unwrap(), Vec::<u8>::new());
        assert_eq!(
            src.read_at(SIZE - 5, 10).unwrap(),
            &mock.bytes[(SIZE - 5) as usize..]
        );
        // All three groups seeded with exactly three fetches.
        assert_eq!(mock.request_count(), 3);
        assert_eq!(src.seeded_groups().unwrap(), vec![0, 1, 2]);
        // A re-read is served from the cache — no new fetch (the
        // per-run law: the cache is trusted once written).
        let got = src.read_at(100, 4096).unwrap();
        assert_eq!(got, &mock.bytes[100..4196]);
        assert_eq!(mock.request_count(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_seal_commit_under_a_live_mount_serves_from_the_sealed_image() {
        // The seal thread's commit (tpkg::lazy::seal_entry) retires the
        // block files while THIS source still serves the mount — reads
        // switch to the sealed image, never a refetch, never an EIO
        // (the bench's lazy cold-boot defect: the preload shim's
        // materialization raced the commit and died on the retired
        // blocks).
        let dir = scratch("seal-live");
        let entry = dir.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let blocks = entry.join("image.tfs.blocks");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &blocks);
        // Touch groups 0 and 1 (two fetches), leaving group 2 cold.
        let _ = src.read_at(0, 10).unwrap();
        let _ = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 10).unwrap();
        assert_eq!(mock.request_count(), 2);
        // The seal commits: the assembled image lands, the blocks
        // retire (seal_entry's exact order: image rename first).
        std::fs::write(entry.join("image.tfs"), &mock.bytes).unwrap();
        std::fs::remove_dir_all(&blocks).unwrap();
        // Every window serves the original bytes — the cold group too.
        let got = src.read_at(100, 4096).unwrap();
        assert_eq!(got, &mock.bytes[100..4196]);
        let start = tpkg::lazy::LAZY_GROUP_SIZE - 10;
        let got = src.read_at(start, (SIZE - start) as usize).unwrap();
        assert_eq!(got, &mock.bytes[start as usize..]);
        let tail = src.read_at(SIZE - 5, 10).unwrap();
        assert_eq!(tail, &mock.bytes[(SIZE - 5) as usize..]);
        // Not one refetch: the commit's bytes are the trust, already
        // paid for.
        assert_eq!(mock.request_count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_group_digest_mismatch_refetches_once_then_serves() {
        let dir = scratch("refetch");
        let mock = Arc::new(Mock::new(image_bytes()));
        mock.corrupt.lock().unwrap().insert(1, 1); // corrupt group 1 once
        let src = source(Arc::clone(&mock), &dir);
        let got = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 128).unwrap();
        assert_eq!(
            got,
            &mock.bytes[tpkg::lazy::LAZY_GROUP_SIZE as usize..][..128]
        );
        // Two fetches of the same span (the refetch-once law).
        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, requests[1].0);
        drop(requests);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_digest_mismatch_is_the_named_integrity_failure() {
        let dir = scratch("integrity");
        let mock = Arc::new(Mock::new(image_bytes()));
        mock.corrupt.lock().unwrap().insert(0, 2); // corrupt group 0 twice
        let src = source(Arc::clone(&mock), &dir);
        let err = src.read_at(0, 128).unwrap_err();
        assert_eq!(err.kind, crate::source::SourceErrorKind::Integrity);
        assert!(err.detail.contains("fails closed"), "{err}");
        // Nothing seeded: the group file never landed.
        assert_eq!(src.seeded_groups().unwrap(), Vec::<u64>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_if_range_validator_rides_the_next_fetch() {
        let dir = scratch("if-range");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        let _ = src.read_at(0, 8).unwrap();
        let _ = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 8).unwrap();
        let requests = mock.requests.lock().unwrap();
        assert_eq!(requests[0].2, None);
        assert_eq!(requests[1].2.as_deref(), Some("\"v1\""));
        drop(requests);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_whole_body_answer_seeds_eagerly_and_warns() {
        let dir = scratch("eager");
        let mut mock = Mock::new(image_bytes());
        mock.whole_only = true;
        let mock = Arc::new(mock);
        let src = source(Arc::clone(&mock), &dir);
        // One read: the whole body arrived once, every group seeded.
        let got = src.read_at(SIZE - 16, 16).unwrap();
        assert_eq!(got, &mock.bytes[(SIZE - 16) as usize..]);
        assert_eq!(mock.request_count(), 1);
        assert_eq!(src.seeded_groups().unwrap(), vec![0, 1, 2]);
        // Later reads are cache serves (no new fetches).
        let got = src.read_at(0, 4096).unwrap();
        assert_eq!(got, &mock.bytes[..4096]);
        assert_eq!(mock.request_count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_eager_fallback_refuses_a_body_off_the_pin() {
        let dir = scratch("eager-bad");
        let mut evil = image_bytes();
        evil[123] ^= 0xFF;
        let mut mock = Mock::new(evil);
        mock.whole_only = true;
        let mock = Arc::new(mock);
        // The blksum is computed over the CLEAN bytes (the pin the
        // loader anchored); the mock serves evil ones.
        let sum = Blksum::from_image_bytes(&image_bytes());
        let m = Arc::clone(&mock);
        let fetch = Arc::new(move |o: u64, l: usize, v: Option<&str>| m.fetch_impl(o, l, v));
        let src = RemoteByteSource::new(fetch, sum, &dir, "mock://evil.tfs").unwrap();
        let err = src.read_at(0, 8).unwrap_err();
        assert_eq!(err.kind, crate::source::SourceErrorKind::Integrity);
        assert!(err.detail.contains("whole-image sha256"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cache_only_source_serves_seeded_groups_and_names_the_miss() {
        let dir = scratch("cache-only");
        let bytes = image_bytes();
        let blocks = dir.join("blocks");
        // Seed group 1 through a fetching source, then open cache-only
        // (the TEBAKO_OFFLINE=1 arm).
        let mock = Arc::new(Mock::new(bytes.clone()));
        let src = source(Arc::clone(&mock), &blocks);
        let _ = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 128).unwrap();
        drop(src);
        let requests_before = mock.request_count();
        let offline = RemoteByteSource::new_cache_only(SIZE, &blocks, "mock://image.tfs").unwrap();
        assert_eq!(offline.size_bytes(), SIZE);
        assert_eq!(offline.group_count(), 3);
        // The seeded group serves without a fetch and without
        // re-verification (the per-run law: trusted once written).
        let got = offline.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 128).unwrap();
        assert_eq!(got, &bytes[tpkg::lazy::LAZY_GROUP_SIZE as usize..][..128]);
        assert_eq!(mock.request_count(), requests_before);
        // A miss is the named fetch failure — never a fetch without
        // the digest table, never a zero-fill.
        let err = offline.read_at(0, 8).unwrap_err();
        assert_eq!(err.kind, crate::source::SourceErrorKind::Fetch);
        assert!(err.detail.contains("cache-only"), "{err}");
        // seed_group on a cache-only source names the same refusal
        // (the seal thread is never spawned there).
        let err = offline.seed_group(2).unwrap_err();
        assert_eq!(err.kind, crate::source::SourceErrorKind::Fetch);
        assert_eq!(mock.request_count(), requests_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_groups_is_the_seeded_set_complement() {
        let dir = scratch("missing");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        assert_eq!(src.missing_groups().unwrap(), vec![0, 1, 2]);
        // Group 1 seeds via a touching read…
        let _ = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 8).unwrap();
        assert_eq!(src.missing_groups().unwrap(), vec![0, 2]);
        // …group 2 via the short tail…
        let _ = src.read_at(SIZE - 8, 8).unwrap();
        assert_eq!(src.missing_groups().unwrap(), vec![0]);
        // …and group 0 via the seal thread's unit.
        src.seed_group(0).unwrap();
        assert_eq!(src.missing_groups().unwrap(), Vec::<u64>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The seed descriptor matching the mock bytes (a publisher's
    /// pair, for the seal-side tests).
    fn seed_for(sum: &Blksum) -> tpkg::lazy::LazySeed {
        tpkg::lazy::LazySeed {
            source: "mock://image.tfs".to_string(),
            sha256: sum.sha256.clone(),
            blksum_sha256: sha256_hex(sum.render().as_bytes()),
            size_bytes: sum.size_bytes,
            group_count: sum.group_count(),
            startup: Vec::new(),
        }
    }

    #[test]
    fn a_concurrent_scan_never_drops_a_live_installs_part() {
        // tebako#1153's [74] signature, forced: an installer parked
        // mid-publish (its staged `.part` written, the rename pending)
        // while a bystander's scan/open runs — the pre-fix scan
        // deleted the in-flight `.part` as "crash debris" and the
        // installer's post-write stat died ENOENT. The scan now leaves
        // every off-grammar name alone.
        let dir = scratch("race-scan");
        let blocks = dir.join("image.tfs.blocks");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &blocks);
        let (parked_tx, parked_rx) = std::sync::mpsc::channel::<PathBuf>();
        let release = Arc::new(std::sync::Barrier::new(2));
        let hook_release = Arc::clone(&release);
        *src.install_hook.lock().unwrap() = Some(Box::new(move |part: &Path| {
            parked_tx.send(part.to_path_buf()).unwrap();
            hook_release.wait();
        }));
        let reader = std::thread::spawn(move || src.read_at(0, 8));
        let part = parked_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the install parks mid-publish");
        // The staged spelling is writer-unique and off the grammar.
        let name = part.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("000000.blk.") && name.ends_with(".part") && name != "000000.blk.part",
            "{name}"
        );
        assert!(part.is_file(), "the staged tmp is on disk");
        // The bystanders: a bare block-map scan (the seal thread's loop
        // head, another process's open) and a cache-only open over the
        // same entry. Neither may touch the live `.part`; neither
        // counts it as seeded.
        assert_eq!(scan_blocks(&blocks, SIZE).unwrap(), Vec::<u64>::new());
        let bystander =
            RemoteByteSource::new_cache_only(SIZE, &blocks, "mock://image.tfs").unwrap();
        assert_eq!(bystander.seeded_groups().unwrap(), Vec::<u64>::new());
        assert!(part.is_file(), "the bystanders left the live `.part` alone");
        release.wait();
        let got = reader.join().unwrap().expect("the install completes");
        assert_eq!(got, &image_bytes()[..8]);
        // The rename landed; no tmp debris remains.
        assert!(blocks.join(block_name(0)).is_file());
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_installers_of_one_group_never_share_a_tmp_path() {
        // tebako#1153's shared-tmp half, forced: with the pre-fix fixed
        // `<NNNNNN>.blk.part` spelling, a second installer of the SAME
        // group mid-publish renamed the first installer's tmp under it
        // — its post-write stat died ENOENT [74]. The staged spelling
        // is writer-unique; the second install lands, the first
        // publishes identical verified bytes over it (or
        // short-circuits on the under-lock re-check).
        let dir = scratch("two-installers");
        let blocks = dir.join("image.tfs.blocks");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &blocks);
        let hook_blocks = blocks.clone();
        let hook_mock = Arc::clone(&mock);
        // The hook runs the SECOND installer's whole install of the
        // same group mid-publish (another source — the other
        // process's shape).
        *src.install_hook.lock().unwrap() = Some(Box::new(move |_part: &Path| {
            let other_mock = Arc::clone(&hook_mock);
            let sum = Blksum::from_image_bytes(&other_mock.bytes);
            let fetch =
                Arc::new(move |o: u64, l: usize, v: Option<&str>| other_mock.fetch_impl(o, l, v));
            let other =
                RemoteByteSource::new(fetch, sum, &hook_blocks, "mock://image.tfs").unwrap();
            other.seed_group(0).unwrap();
        }));
        let got = src.read_at(0, 8).expect("the raced install completes");
        assert_eq!(got, &mock.bytes[..8]);
        assert!(blocks.join(block_name(0)).is_file());
        assert_eq!(src.seeded_groups().unwrap(), vec![0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stalled_fetch_never_parks_other_groups_reads() {
        // tebako#1153's unbounded-wait class, forced: the pre-fix
        // ensure_group held the install lock ACROSS the fetch, so one
        // group's stalled transport parked every other reader of the
        // source behind an unbounded, unnamed wait. The fetch now runs
        // lock-free; the lock covers only the re-check + write +
        // rename.
        let dir = scratch("no-park");
        let bytes = image_bytes();
        let sum = Blksum::from_image_bytes(&bytes);
        let entered = Arc::new(std::sync::Barrier::new(2));
        let release = Arc::new(std::sync::Barrier::new(2));
        let fetch = {
            let bytes = bytes.clone();
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            move |o: u64, l: usize, _v: Option<&str>| {
                if o / tpkg::lazy::LAZY_GROUP_SIZE == 0 {
                    // Group 0's transport stalls inside the fetch.
                    entered.wait();
                    release.wait();
                }
                let end = ((o + l as u64).min(bytes.len() as u64)) as usize;
                Ok(RangeFetchAnswer::Partial {
                    bytes: bytes[o as usize..end].to_vec(),
                    etag: None,
                })
            }
        };
        let src = Arc::new(
            RemoteByteSource::new(Arc::new(fetch), sum, &dir, "mock://stall.tfs").unwrap(),
        );
        // Thread A parks inside group 0's stalled fetch.
        let a = Arc::clone(&src);
        let stalled = std::thread::spawn(move || a.read_at(0, 8));
        entered.wait(); // A is inside the fetch now.
                        // Thread B reads group 1: it must complete while A is parked.
        let b = Arc::clone(&src);
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = tx.send(b.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 8));
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a stalled group-0 fetch parked group 1's reader — the unbounded wait (tebako#1153)")
            .expect("group 1 serves");
        assert_eq!(got, &bytes[tpkg::lazy::LAZY_GROUP_SIZE as usize..][..8]);
        reader.join().unwrap();
        // Free A; its read lands the golden bytes too.
        release.wait();
        let a_got = stalled
            .join()
            .unwrap()
            .expect("group 0 completes after the stall");
        assert_eq!(a_got, &bytes[..8]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seal_commit_mid_install_serves_the_reader_from_the_sealed_image() {
        // tebako#1153's full race, in-process: an installer parked
        // mid-publish (staged `.part` written, rename pending) while a
        // CONCURRENT installer of the same entry lands the final group
        // and the seal commits. The seal's scan must not touch the
        // live `.part`, its assembly reads only the grammar-owned
        // blocks, and the parked installer's post-seal failure (its
        // blocks home retired) resolves to the sealed image — never an
        // error on the read.
        let dir = scratch("seal-mid-install");
        let entry = dir.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let blocks = entry.join("image.tfs.blocks");
        let bytes = image_bytes();
        let mock = Arc::new(Mock::new(bytes.clone()));
        let sum = Blksum::from_image_bytes(&bytes);
        let seed = seed_for(&sum);
        tpkg::lazy::write_descriptor(&entry, "image.tfs", &seed).unwrap();
        let src = source(Arc::clone(&mock), &blocks);
        // Groups 0 and 1 seed by demand reads (no hook yet).
        let _ = src.read_at(0, 8).unwrap();
        let _ = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 8).unwrap();
        // Group 2's install parks after its staged write.
        let (parked_tx, parked_rx) = std::sync::mpsc::channel::<PathBuf>();
        let release = Arc::new(std::sync::Barrier::new(2));
        let hook_release = Arc::clone(&release);
        *src.install_hook.lock().unwrap() = Some(Box::new(move |part: &Path| {
            parked_tx.send(part.to_path_buf()).unwrap();
            hook_release.wait();
        }));
        let parked = std::thread::spawn(move || src.read_at(2 * tpkg::lazy::LAZY_GROUP_SIZE, 8));
        let part = parked_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the install parks mid-publish");
        assert!(part.is_file());
        // The concurrent installer (another source over the same
        // entry — the other process's shape) lands group 2…
        let other = source(Arc::clone(&mock), &blocks);
        other.seed_group(2).unwrap();
        // …and the seal commits: the assembly reads only the
        // grammar-owned blocks; the live `.part` retires with the
        // directory.
        let outcome = tpkg::lazy::seal_entry(&entry, "image.tfs").unwrap();
        assert!(
            matches!(outcome, tpkg::lazy::SealOutcome::Sealed { .. }),
            "{outcome:?}"
        );
        assert!(
            !part.exists(),
            "the seal retired the blocks directory whole"
        );
        // The parked installer resumes into the seal_committed arm; its
        // read serves the golden tail from the sealed image.
        release.wait();
        let got = parked
            .join()
            .unwrap()
            .expect("the raced install never errors the read");
        assert_eq!(
            got,
            &bytes[(2 * tpkg::lazy::LAZY_GROUP_SIZE) as usize..][..8]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -----------------------------------------------------------------
    // the boot-set prefetch (spec 39 §4)
    // -----------------------------------------------------------------

    #[test]
    fn a_boot_set_burst_seeds_every_named_group_and_its_reads_are_free() {
        let dir = scratch("bootset");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        // The burst: groups 0 and 2 (group 1 stays cold).
        let report = src.prefetch_groups(&[0, 2], &RangeScheduler::default());
        assert_eq!(report.groups, vec![0, 2]);
        assert_eq!(report.seeded, 2);
        assert_eq!(report.cached, 0);
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        assert_eq!(src.seeded_groups().unwrap(), vec![0, 2]);
        // One fetch per named group — the burst asked for nothing else.
        assert_eq!(mock.request_count(), 2);
        // The burst's byte account is the two groups' payloads, and the
        // source's counter agrees (the boot-bytes measure).
        let group = tpkg::lazy::LAZY_GROUP_SIZE;
        assert_eq!(report.bytes, group + group / 2);
        assert_eq!(src.fetched_bytes(), report.bytes);
        // The touching reads of the prefetched groups are cache serves:
        // the burst paid for them.
        let got = src.read_at(0, 64).unwrap();
        assert_eq!(got, &image_bytes()[..64]);
        let tail = src.read_at(2 * group, 64).unwrap();
        assert_eq!(tail, &image_bytes()[(2 * group) as usize..][..64]);
        assert_eq!(mock.request_count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_boot_set_burst_fetches_nothing_already_cached() {
        let dir = scratch("bootset-cached");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        let first = src.prefetch_groups(&[1], &RangeScheduler::default());
        assert_eq!(first.seeded, 1);
        let before = src.fetched_bytes();
        let second = src.prefetch_groups(&[1, 0], &RangeScheduler::default());
        // Group 1 was cached, group 0 was the only fetch.
        assert_eq!(second.groups, vec![0]);
        assert_eq!(second.cached, 1);
        assert_eq!(second.seeded, 1);
        assert_eq!(second.bytes, tpkg::lazy::LAZY_GROUP_SIZE);
        assert_eq!(mock.request_count(), 2);
        assert!(src.fetched_bytes() > before);
        // A burst over an entirely cached set fetches nothing at all.
        let before = src.fetched_bytes();
        let third = src.prefetch_groups(&[0, 1], &RangeScheduler::default());
        assert!(third.groups.is_empty());
        assert_eq!(third.cached, 2);
        assert_eq!(third.bytes, 0);
        assert_eq!(mock.request_count(), 2);
        assert_eq!(src.fetched_bytes(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_boot_set_index_is_skipped_never_an_error() {
        let dir = scratch("bootset-stale");
        let mock = Arc::new(Mock::new(image_bytes()));
        let src = source(Arc::clone(&mock), &dir);
        // Index 9 is past the three-group image (a stale boot set from
        // a rebuilt image): skipped, and the valid index seeds.
        let report = src.prefetch_groups(&[9, 1, 9], &RangeScheduler::default());
        assert_eq!(report.groups, vec![1]);
        assert_eq!(report.seeded, 1);
        assert!(report.failed.is_empty());
        assert_eq!(src.seeded_groups().unwrap(), vec![1]);
        // Out-of-range only: nothing fetched, nothing failed.
        let report = src.prefetch_groups(&[9], &RangeScheduler::default());
        assert!(report.groups.is_empty());
        assert!(report.failed.is_empty());
        assert_eq!(mock.request_count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_flaking_boot_set_request_is_retried_by_the_scheduler() {
        let dir = scratch("bootset-retry");
        let mock = Arc::new(Mock::new(image_bytes()));
        // Group 1's first fetch is refused by the transport; the
        // scheduler's second attempt answers.
        mock.fail.lock().unwrap().insert(1, 1);
        let src = source(Arc::clone(&mock), &dir);
        let report = src.prefetch_groups(&[0, 1], &RangeScheduler::default());
        assert_eq!(report.seeded, 2, "{report:?}");
        assert!(report.failed.is_empty());
        assert_eq!(src.seeded_groups().unwrap(), vec![0, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_boot_set_group_is_reported_not_raised_and_the_demand_path_resumes() {
        let dir = scratch("bootset-partial");
        let mock = Arc::new(Mock::new(image_bytes()));
        // Group 1 is refused for the whole burst (the scheduler's
        // attempts included), then the transport recovers.
        mock.fail.lock().unwrap().insert(1, 2);
        let src = source(Arc::clone(&mock), &dir);
        let report = src.prefetch_groups(&[0, 1], &RangeScheduler::default());
        assert_eq!(report.seeded, 1);
        assert_eq!(report.failed, vec![1]);
        assert_eq!(src.seeded_groups().unwrap(), vec![0]);
        // The burst never raised: the touching read demand-pages group 1
        // through the ordinary path and answers the golden bytes.
        let got = src.read_at(tpkg::lazy::LAZY_GROUP_SIZE, 64).unwrap();
        assert_eq!(
            got,
            &image_bytes()[tpkg::lazy::LAZY_GROUP_SIZE as usize..][..64]
        );
        assert_eq!(src.seeded_groups().unwrap(), vec![0, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_group_in_the_burst_takes_the_sources_refetch_law() {
        let dir = scratch("bootset-corrupt");
        let mock = Arc::new(Mock::new(image_bytes()));
        // Group 2's burst answer fails its sidecar digest once: the
        // source's refetch-once law clears it inside the prefetch.
        mock.corrupt.lock().unwrap().insert(2, 1);
        let src = source(Arc::clone(&mock), &dir);
        let report = src.prefetch_groups(&[2], &RangeScheduler::default());
        assert_eq!(report.seeded, 1, "{report:?}");
        assert!(report.failed.is_empty());
        assert_eq!(src.seeded_groups().unwrap(), vec![2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_boot_set_burst_runs_groups_concurrently() {
        let dir = scratch("bootset-parallel");
        let mock = Arc::new(Mock::new(image_bytes()));
        mock.hold_ms.store(2, Ordering::Relaxed);
        let src = source(Arc::clone(&mock), &dir);
        let report = src.prefetch_groups(&[0, 1, 2], &RangeScheduler::new(3, 1));
        assert_eq!(report.seeded, 3);
        let peak = mock.peak_in_flight.load(Ordering::SeqCst);
        assert!(
            peak >= 2,
            "the boot-set burst ran {peak} requests in flight — the wave is sequential"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cache_only_source_prefetches_nothing() {
        let dir = scratch("bootset-offline");
        let bytes = image_bytes();
        let blocks = dir.join("blocks");
        let mock = Arc::new(Mock::new(bytes.clone()));
        let src = source(Arc::clone(&mock), &blocks);
        let _ = src.read_at(0, 8).unwrap();
        drop(src);
        let before = mock.request_count();
        let offline = RemoteByteSource::new_cache_only(SIZE, &blocks, "mock://image.tfs").unwrap();
        let report = offline.prefetch_groups(&[0, 1, 2], &RangeScheduler::default());
        assert!(report.groups.is_empty());
        assert_eq!(report.seeded, 0);
        assert!(report.failed.is_empty());
        assert_eq!(offline.fetched_bytes(), 0);
        assert_eq!(mock.request_count(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_byte_counter_counts_demand_and_eager_answers() {
        let dir = scratch("bootset-count");
        let mut mock = Mock::new(image_bytes());
        mock.whole_only = true;
        let mock = Arc::new(mock);
        let src = source(Arc::clone(&mock), &dir);
        assert_eq!(src.fetched_bytes(), 0);
        // The 200 answer's whole body is what the wire served.
        let _ = src.read_at(0, 8).unwrap();
        assert_eq!(src.fetched_bytes(), SIZE);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proptest_arbitrary_windows_match_the_original_bytes() {
        use proptest::prelude::*;
        proptest!(|(start in 0..SIZE, len in 1usize..65536)| {
            let dir = scratch("prop");
            let mock = Arc::new(Mock::new(image_bytes()));
            let src = source(mock, &dir);
            let got = src.read_at(start, len).unwrap();
            let end = (start + len as u64).min(SIZE) as usize;
            let bytes = image_bytes();
            assert_eq!(got, &bytes[start as usize..end]);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
